//! The publish-before-apply window must not eat what the engine replays out of
//! it.
//!
//! While a commit is staged, `cgka-engine` BUFFERS everything that arrives for
//! that group. The runtime's resolution of the commit — its confirm on a relay's
//! acknowledgement, or its rollback when every relay proved it refused the
//! commit — ends in `replay_buffered_messages`, which re-ingests the lot. Three
//! things come back through that door, and none may be dropped:
//!
//! * **peer locations.** The engine delivers `GroupEvent::MessageReceived` AT
//!   MOST ONCE and writes the content row `Processed` in the same breath, with
//!   no application-acknowledgement boundary. A resolution that folds the batch
//!   without persisting loses that fix for good — no redelivery, no retry, no
//!   later sweep recovers it.
//! * **`pending_convergence`.** A replayed peer `SelfRemove` proposal produces
//!   an EMPTY `publish` and a pending group; the eviction auto-commit only
//!   materialises on the following `advance_convergence`. Dropping the pending
//!   group is how a leave gets stuck with nobody committing it.
//! * **the local user's own re-proposed leave.** A peer commit landing while a
//!   leave request stands re-mints the `SelfRemove` for the accepted epoch.
//!   Dropping it leaves this device behind the engine's leave send gate with no
//!   proposal in flight.
//!
//! # Which rung replays WHAT
//!
//! The two rungs are not symmetric, and the asymmetry decides which scenario
//! each test can use:
//!
//! * The confirm merges first, so the replay runs at epoch N+1. An
//!   application message from epoch N still decrypts (the engine retains past
//!   epochs), so a buffered peer LOCATION comes back. A buffered `SelfRemove`
//!   PROPOSAL does not: a proposal is valid only in its source epoch.
//! * The rollback discards the staged commit and replays at the ORIGINAL
//!   epoch, so a buffered proposal is still applicable — which makes it the rung
//!   where a replayed peer leave reaches its auto-commit.
//!
//! The gap itself is a change Alice asks for while none of its relays can be
//! reached, which settles nothing; what resolves it is their answer to the
//! next drive's send of the same commit.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod catchup_world;
mod helpers;

use std::collections::BTreeSet;
use std::future::Future;
use std::time::Duration;

use catchup_world::{circle_of, only_loopback_was_dialled, world, Answer, Relay};
use haven_core::circle::{LastKnownLocation, Result as CircleResult};
use haven_core::location::LocationMessage;
use haven_core::nostr::mls::still_owes_advance;
use haven_core::nostr::mls::storage::set_stored_message_write_fault_for_test;
use haven_core::nostr::mls::types::{GroupId, LocationMessageResult};
use haven_core::relay::fanout::{
    DriveMode, EvolutionOutcome, EvolutionStatus, LocationSeal, ResumeOutcome, SendHeld,
};
use haven_core::relay::retick::MAX_CONVERGENCE_RETICKS;
use haven_core::relay::scripted_relay::Verdict;
use haven_core::relay::RelayStatus;
use haven_core::test_seams::FanoutStanding;
use helpers::drive::{
    epoch, eviction_due_in, make_a_departure_due, ngid, roster, staged, takes_in, MINUTE_MS,
};
use helpers::signals::within;
use helpers::stranded::{mls_db, parks};
use helpers::{
    assert_no_needles, assert_some_line_from, capture_haven_log, found_circle, haven_core_lines,
    CircleFixture, CircleMember,
};
use nostr::prelude::Event;

// ============================================================================
// Fixture
// ============================================================================

/// Alice, the admin, and her peers in a circle on `relays[0]`, with a second
/// and a third relay her changes move it onto.
struct Fixture {
    circle: CircleFixture,
    relays: [Relay; 3],
}

/// The first relay and the second: what the first window moves the circle to.
const SECOND: &[usize] = &[0, 1];
/// The first relay and the third.
const THIRD: &[usize] = &[0, 2];

impl Fixture {
    async fn of(peers: usize) -> Self {
        let relays = [
            Relay::start().await,
            Relay::start().await,
            Relay::start().await,
        ];
        let members = (0..=peers).map(|_| CircleMember::new()).collect();
        let circle = circle_of(members, &[relays[0].url()]).await;
        Self { circle, relays }
    }

    fn alice(&self) -> &CircleMember {
        self.circle.admin()
    }

    fn bob(&self) -> &CircleMember {
        &self.circle.members[1]
    }

    fn carol(&self) -> &CircleMember {
        &self.circle.members[2]
    }

    const fn group(&self) -> &GroupId {
        &self.circle.group
    }

    fn rows(&self) -> Vec<LastKnownLocation> {
        rows_of(self.alice(), self.group())
    }

    fn answer(&self, answer: Answer) {
        for relay in &self.relays {
            relay.answers(answer);
        }
    }

    fn taken(&self) -> Vec<Event> {
        self.relays.iter().flat_map(Relay::taken).collect()
    }

    /// Leaves `change`'s commit staged and recorded, no relay reached: the
    /// publish-before-apply window everything below arrives into, which
    /// either answer can still end. The commit, as its record holds it.
    async fn open_gap(
        &self,
        change: impl Future<Output = CircleResult<EvolutionOutcome>>,
    ) -> Event {
        let _ = self.taken();
        self.answer(Answer::Unreachable);
        within("the end of every connection", self.until_cut_off()).await;
        let made = change.await.expect("the change is asked for");
        self.answer(Answer::Accepted);
        assert!(
            made.status == EvolutionStatus::Unresolved && self.taken().is_empty(),
            "premise: the commit is unresolved and no relay was sent it"
        );
        let [commit] = <[Event; 1]>::try_from(recorded(self).await)
            .unwrap_or_else(|_| panic!("premise: the commit is staged and recorded"));
        commit
    }

    /// Resolves once Alice's pool has seen each of her connections end: a
    /// commit written to one that is ending is one its relay may hold.
    async fn until_cut_off(&self) {
        let pool = self.alice().circle.drive_pool();
        while pool
            .get_relay_status()
            .await
            .iter()
            .any(|relay| matches!(relay.status, RelayStatus::Connected))
        {
            tokio::task::yield_now().await;
        }
    }

    /// The gap a move of the circle onto `relays` opens.
    async fn stage_gap(&self, relays: &[usize]) -> Event {
        let onto: Vec<String> = relays
            .iter()
            .map(|at| self.relays[*at].url().to_owned())
            .collect();
        self.open_gap(
            self.alice()
                .circle
                .update_circle_relays_driven(self.group(), &onto),
        )
        .await
    }

    /// The app comes to the front once every relay's wait has passed, and
    /// each answers the commit `answer`: `Accepted` confirms it and `Refused`
    /// rolls it back.
    async fn resolve(&self, answer: Answer) -> ResumeOutcome {
        self.answer(answer);
        let resumed = self.drives().await;
        self.answer(Answer::Accepted);
        resumed
    }

    async fn drives(&self) -> ResumeOutcome {
        self.alice()
            .clocks
            .advance(Duration::from_millis(5 * MINUTE_MS));
        self.alice()
            .circle
            .drive_foreground(0)
            .await
            .expect("a hold")
            .resumed
    }

    /// [`resolve`](Self::resolve) and that it resolved: applied, or undone.
    async fn resolves(&self, answer: Answer) -> ResumeOutcome {
        let before = epoch(self.alice(), self.group());
        let resumed = self.resolve(answer).await;
        assert!(!resumed.errored, "the drive was refused");
        assert_eq!(
            epoch(self.alice(), self.group()) - before,
            u64::from(matches!(answer, Answer::Accepted)),
            "premise: the commit was resolved the way its relays answered"
        );
        resumed
    }

    /// The window's commit refused by every relay, and everything after it
    /// acknowledged, the eviction its rollback replays into existence among
    /// it: driven at each time MDK names for that eviction until Bob is out,
    /// and once more. What the relays were sent after the rollback.
    async fn roll_back_then_evict(&self) -> Vec<Event> {
        let _ = self.resolves(Answer::Refused).await;
        assert!(
            staged(self.alice(), self.group()).await.is_none(),
            "premise: the window's commit is undone"
        );
        let _ = self.taken();
        for _ in 0..MAX_CONVERGENCE_RETICKS {
            self.pass_the_evictions_wait().await;
            assert!(!self.drives().await.errored, "the drive was refused");
            if !self.holds(self.bob()) {
                break;
            }
        }
        self.pass_the_evictions_wait().await;
        assert!(!self.drives().await.errored, "the drive was refused");
        self.taken()
    }

    /// Steps Alice's convergence clock to the time MDK named for an eviction
    /// she owes, past her window when it named none.
    async fn pass_the_evictions_wait(&self) {
        match eviction_due_in(self.alice(), self.group()).await {
            Some(wait) => self
                .alice()
                .clocks
                .step_the_window(Duration::from_millis(wait)),
            None => self.alice().clocks.pass_the_window(),
        }
    }

    /// Whether `member` is on Alice's roster.
    fn holds(&self, member: &CircleMember) -> bool {
        roster(self.alice(), self.group()).contains(&member.pubkey_hex())
    }
}

fn rows_of(member: &CircleMember, group: &GroupId) -> Vec<LastKnownLocation> {
    member
        .circle
        .snapshot_last_known_for_circle(&ngid(member, group), now_secs())
        .expect("last-known snapshot")
}

fn now_secs() -> i64 {
    haven_core::util::unix_now_secs()
}

/// Arms or disarms the stored-message write fault on `member`'s MLS database:
/// any call that updates a stored message row fails with `Err`.
fn write_fault(member: &CircleMember, armed: bool) {
    let (db, key) = mls_db(member.dir.path());
    set_stored_message_write_fault_for_test(&db, &key, armed)
        .expect("set the stored-message write fault");
}

/// A location message with an explicit age, so freshness and expiry are pinned
/// to values rather than to when the test happens to run.
fn aged_location(lat: f64, lon: f64, age_secs: i64, ttl_secs: i64) -> LocationMessage {
    let mut msg = LocationMessage::new(lat, lon);
    msg.timestamp = jiff::Timestamp::now() - jiff::SignedDuration::from_secs(age_secs);
    msg.expires_at = msg.timestamp + jiff::SignedDuration::from_secs(ttl_secs);
    msg
}

/// `sender` encrypts one location into `group`, ready to be handed to Alice.
async fn peer_location(sender: &CircleMember, group: &GroupId, msg: &LocationMessage) -> Event {
    sender
        .circle
        .seal_location_for_test(group, msg)
        .await
        .expect("the peer must encrypt rather than queue")
        .0
}

async fn proposes_leave(member: &CircleMember, group: &GroupId) -> Event {
    member
        .circle
        .propose_leave(group)
        .await
        .expect("the member proposes its leave")
        .expect("a first leave in this epoch proposes")
}

/// Hands `event` to Alice's engine and requires the gap to have BUFFERED it —
/// the precondition without which every assertion below would be about an
/// ordinary delivery.
async fn buffered_by_alice(fx: &Fixture, event: &Event) {
    assert!(
        parks(fx.alice(), event).await,
        "precondition: the staged commit must really have buffered this event, \
         or the replay under test never happens"
    );
}

/// What holds the location `member` asks to send now, or `None` when it was
/// sealed.
async fn seal_held(member: &CircleMember, group: &GroupId) -> Option<SendHeld> {
    match member
        .circle
        .seal_location_driven(group, &LocationMessage::new(1.0, 2.0), DriveMode::Full, 0)
        .await
        .expect("the send runs")
        .seal
    {
        LocationSeal::Sealed { .. } => None,
        LocationSeal::Deferred(held) => Some(held),
        LocationSeal::Stopped => panic!("nothing stopped the send"),
    }
}

fn row_for(rows: &[LastKnownLocation], sender: &CircleMember) -> Option<LastKnownLocation> {
    rows.iter()
        .find(|row| row.sender_pubkey == sender.pubkey_hex())
        .cloned()
}

fn located(results: &[LocationMessageResult], sender: &CircleMember) -> bool {
    results.iter().any(|r| {
        matches!(
            r,
            LocationMessageResult::Location { sender_pubkey, .. }
                if *sender_pubkey == sender.pubkey_hex()
        )
    })
}

/// A tokio clock no wait of the session's moves, however slow the machine is:
/// a paused clock does not advance while a blocking task is outstanding. A
/// wait made on it is over once the real-time limit lets it run, and has
/// then moved it.
struct StillClock {
    _running: std::sync::mpsc::Sender<()>,
    from: tokio::time::Instant,
}

impl StillClock {
    fn hold() -> Self {
        let (running, ended) = std::sync::mpsc::channel::<()>();
        tokio::task::spawn_blocking(move || ended.recv_timeout(Duration::from_mins(1)));
        tokio::time::pause();
        Self {
            _running: running,
            from: tokio::time::Instant::now(),
        }
    }

    /// Whether anything moved it while it was held; it runs on from here.
    fn moved(self) -> bool {
        let moved = self.from.elapsed() != Duration::ZERO;
        tokio::time::resume();
        moved
    }
}

// ============================================================================
// 1-3. The location itself
// ============================================================================

#[tokio::test(flavor = "multi_thread")]
async fn peer_location_during_a_staged_commit_surfaces_on_confirm() {
    let fx = Fixture::of(1).await;
    fx.stage_gap(SECOND).await;
    let event = peer_location(fx.bob(), fx.group(), &LocationMessage::new(51.5, -0.12)).await;
    buffered_by_alice(&fx, &event).await;
    assert!(
        fx.rows().is_empty(),
        "precondition: nothing is in the store before the window resolves"
    );

    let resumed = fx.resolves(Answer::Accepted).await;

    assert!(
        located(&resumed.replayed, fx.bob()),
        "the replayed peer location must reach the caller, not be folded away"
    );
    let row = row_for(&fx.rows(), fx.bob())
        .expect("and it must be in the last-known store, because it is delivered exactly once");
    assert!((row.latitude - 51.5).abs() < 1e-9);
    assert!((row.longitude - (-0.12)).abs() < 1e-9);
    only_loopback_was_dialled();
}

#[tokio::test(flavor = "multi_thread")]
async fn the_same_on_a_rollback() {
    let fx = Fixture::of(1).await;
    fx.stage_gap(SECOND).await;
    let event = peer_location(fx.bob(), fx.group(), &LocationMessage::new(48.85, 2.35)).await;
    buffered_by_alice(&fx, &event).await;

    let resumed = fx.resolves(Answer::Refused).await;

    assert!(
        staged(fx.alice(), fx.group()).await.is_none(),
        "premise: the commit no relay took is undone"
    );
    assert!(
        located(&resumed.replayed, fx.bob()),
        "a commit no relay acked still replays what arrived behind it"
    );
    assert!(
        row_for(&fx.rows(), fx.bob()).is_some(),
        "and the fix is persisted on this rung too"
    );
    assert!(
        !resumed
            .replayed
            .iter()
            .any(|r| matches!(r, LocationMessageResult::GroupUpdate { .. })),
        "a rollback prepends no epoch event: the group is back where it started, \
         and reporting an epoch change here would park the repair gate for a day"
    );
    only_loopback_was_dialled();
}

#[tokio::test(flavor = "multi_thread")]
async fn the_persisted_row_exists_the_instant_confirm_returns() {
    let fx = Fixture::of(1).await;
    fx.stage_gap(SECOND).await;
    let event = peer_location(fx.bob(), fx.group(), &LocationMessage::new(35.68, 139.69)).await;
    buffered_by_alice(&fx, &event).await;

    // NOTHING runs between the confirm and the read: a process killed here has
    // already lost its chance at a redelivery, so "persisted later" is not a
    // weaker promise, it is a different one.
    let _resumed = fx.resolve(Answer::Accepted).await;
    let rows = fx.rows();

    assert!(
        row_for(&rows, fx.bob()).is_some(),
        "the durable write happens inside the confirm, before it returns"
    );
    only_loopback_was_dialled();
}

// ============================================================================
// 4-5. The convergence the batch leaves pending
// ============================================================================

/// A peer's leave buffered behind a staged commit is replayed by the commit's
/// rollback — the rung that replays at the original epoch, where the proposal
/// is still applicable — and the eviction it brings is made by the drive's
/// own schedule, sent once and applied. Nothing is left pending: the
/// convergence the replayed batch opened was not dropped, and no commit was
/// made of it twice.
#[tokio::test(flavor = "multi_thread")]
async fn a_peer_self_remove_replayed_by_a_rollback_reaches_a_sent_eviction_once() {
    let fx = Fixture::of(2).await;
    let gap = fx.stage_gap(SECOND).await;
    let proposal = proposes_leave(fx.bob(), fx.group()).await;
    buffered_by_alice(&fx, &proposal).await;

    let sent = fx.roll_back_then_evict().await;
    assert!(
        sent.len() == 1 && sent[0].id != gap.id,
        "the eviction the replayed leave brought was not sent exactly once"
    );
    assert!(!fx.holds(fx.bob()), "the leaver is not out");
    assert_eq!(
        seal_held(fx.alice(), fx.group()).await,
        None,
        "and the circle can send again, which only a merged commit allows"
    );
    let owing = {
        let mut rx = fx
            .alice()
            .host()
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        still_owes_advance(&mut rx, fx.group())
    };
    assert!(
        !owing
            && staged(fx.alice(), fx.group()).await.is_none()
            && eviction_due_in(fx.alice(), fx.group()).await.is_none(),
        "the resolution left a pending convergence group behind"
    );
    only_loopback_was_dialled();
}

// ============================================================================
// 6-7. Retention and per-event keying
// ============================================================================

#[tokio::test(flavor = "multi_thread")]
async fn an_expired_replayed_location_is_persisted_and_cannot_overwrite_a_fresher_row() {
    let fx = Fixture::of(1).await;

    // Already past its freshness window when it is replayed. The post-decrypt
    // path applies no expiry filter at all — Haven's NIP-40 screen is a
    // pre-ingest screen over the OUTER event — and dropping it here would throw
    // away the only fix a peer who has since gone offline will ever send.
    let stale = aged_location(59.33, 18.07, 3_600, 600);
    fx.stage_gap(SECOND).await;
    let event = peer_location(fx.bob(), fx.group(), &stale).await;
    buffered_by_alice(&fx, &event).await;
    let _ = fx.resolves(Answer::Accepted).await;

    let row = row_for(&fx.rows(), fx.bob())
        .expect("an expired fix is still the last place that peer was known to be");
    assert_eq!(row.timestamp, stale.timestamp.as_second());

    // A fresher row already in the store survives an older replayed fix: the
    // upsert ranks a fix by `min(timestamp, ceiling)`, so arriving late does
    // not make a replay fresh — and a replay is by definition late.
    let fresh = aged_location(10.0, 20.0, 0, 900);
    fx.alice()
        .circle
        .upsert_last_known_location(&LastKnownLocation {
            nostr_group_id: ngid(fx.alice(), fx.group()),
            sender_pubkey: fx.bob().pubkey_hex(),
            latitude: fresh.latitude,
            longitude: fresh.longitude,
            geohash: fresh.geohash.clone(),
            display_name: None,
            timestamp: fresh.timestamp.as_second(),
            expires_at: fresh.expires_at.as_second(),
            purge_after: 0,
            updated_at: now_secs(),
        })
        .expect("seed a fresher row");

    let older = aged_location(59.33, 18.07, 1_800, 600);
    fx.stage_gap(THIRD).await;
    let event = peer_location(fx.bob(), fx.group(), &older).await;
    buffered_by_alice(&fx, &event).await;
    let resumed = fx.resolves(Answer::Accepted).await;

    assert!(
        located(&resumed.replayed, fx.bob()),
        "premise: the older fix was replayed"
    );
    let row = row_for(&fx.rows(), fx.bob()).expect("the row is still there");
    assert_eq!(
        row.timestamp,
        fresh.timestamp.as_second(),
        "a late replay must not drag the map back to where the peer used to be"
    );
    only_loopback_was_dialled();
}

// One batch persisting each location under its own circle is pinned in
// `circle::manager::tests::one_batch_persists_each_location_under_its_own_circle`:
// no public call returns two circles' locations in one batch, so the fold is
// driven there directly with real events from both.

// ============================================================================
// 8. The error path
// ============================================================================

/// A storage fault mid-call fails the engine call with nothing half-emitted:
/// MDK writes a message's durable rows before it hands the message back, so
/// the aborted ingest delivers no location and leaves nothing for a later
/// call to hand back. The confirm the fault fails is never a rollback, which
/// would discard a commit the group may already have.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_resolution_resolves_nothing_and_strands_nothing() {
    let fx = Fixture::of(1).await;
    let alice = fx.alice();
    // A second circle in Alice's own store: the engine's effect buffers are
    // global, so a batch really can span circles.
    let peer = CircleMember::new();
    let sibling = found_circle(alice, &[&peer], &[fx.relays[0].url()]).await;
    fx.stage_gap(SECOND).await;
    let before = epoch(alice, fx.group());

    let sibling_event = peer_location(&peer, &sibling, &LocationMessage::new(41.9, 12.49)).await;
    write_fault(alice, true);
    assert!(
        alice.circle.ingest_for_test(&sibling_event).await.is_err(),
        "precondition (the seam's canary): the write fault really aborts the ingest"
    );
    let outcome = fx.resolve(Answer::Accepted).await;
    write_fault(alice, false);

    assert!(
        outcome.errored,
        "precondition: the fault must really have failed the confirm"
    );
    assert!(
        staged(alice, fx.group()).await.is_some()
            && epoch(alice, fx.group()) == before
            && seal_held(alice, fx.group()).await.is_some(),
        "the failed confirm resolved nothing: the commit is still staged"
    );
    let later = fx.drives().await;
    assert!(
        !outcome
            .replayed
            .iter()
            .chain(&later.replayed)
            .any(|result| matches!(result, LocationMessageResult::Location { .. })),
        "nothing the aborted calls began is left for a later call to hand back"
    );
    assert!(
        row_for(&rows_of(alice, &sibling), &peer).is_none(),
        "and no half-ingested fix was written"
    );
    only_loopback_was_dialled();
}

// ============================================================================
// 9. The re-proposed leave
// ============================================================================
//
// A `SelfRemove` proposal is valid only in its source epoch, so a peer commit
// landing while a leave request stands re-mints it. That re-proposal does not
// reach a resolution's batch: a device cannot hold a durable leave request AND
// a staged commit at once (a leaver stages no peer's eviction, and the engine
// takes no leave while the circle is not stable). What a resolution's fold
// does with a proposal is pinned from the send path, where the user's own
// leave comes back through the same arm
// (`circle::manager::tests::a_drained_proposal_is_handed_back_never_dropped`).

// ============================================================================
// 14. The departed member
// ============================================================================

/// Bob's fix is sealed at epoch N and buffered behind Alice's staged commit —
/// which REMOVES him. By the time the replay runs he has no leaf, so the
/// engine cannot attribute the message and never delivers it, and Haven's own
/// roster filter stands behind that. Either way the promise is the same and it
/// is the promise that matters: a departed member gets no pin.
#[tokio::test(flavor = "multi_thread")]
async fn a_replayed_location_for_a_member_removed_at_the_next_epoch_is_not_persisted() {
    let fx = Fixture::of(2).await;
    let (alice, bob) = (fx.alice(), fx.bob());
    let event = peer_location(bob, fx.group(), &LocationMessage::new(55.75, 37.62)).await;
    let removed = [bob.pubkey_hex()];
    let removal = fx
        .open_gap(alice.circle.remove_members_driven(fx.group(), &removed))
        .await;
    buffered_by_alice(&fx, &event).await;

    let _ = fx.resolves(Answer::Accepted).await;

    assert!(!fx.holds(bob), "premise: he is removed");
    assert!(
        row_for(&fx.rows(), bob).is_none(),
        "a departed member gets no pin"
    );
    // The control: the SAME window, for a member who is still in the circle,
    // does land — so the absence above is the filter and not a dead path.
    let carol = fx.carol();
    let _ = takes_in(carol, fx.group(), &[removal]).await;
    fx.stage_gap(SECOND).await;
    let carol_event = peer_location(carol, fx.group(), &LocationMessage::new(41.39, 2.17)).await;
    buffered_by_alice(&fx, &carol_event).await;
    let _ = fx.resolves(Answer::Accepted).await;
    assert!(
        row_for(&fx.rows(), carol).is_some(),
        "precondition: a remaining member's replayed fix DOES land"
    );
    only_loopback_was_dialled();
}

// ============================================================================
// 16. The obligation a confirm's own replay records
// ============================================================================

/// The changes Alice has recorded and not resolved.
async fn recorded(fx: &Fixture) -> Vec<Event> {
    fx.alice()
        .circle
        .stored_reads_for_test(fx.group(), &[])
        .await
        .expect("the records are read")
        .fanouts
        .into_iter()
        .filter(|record| record.standing == FanoutStanding::Pending)
        .map(|record| record.event)
        .collect()
}

/// Two leavers, one after the other. The drive that sends the FIRST eviction
/// confirms it on its relay's acknowledgement, and that confirm's own replay
/// applies the SECOND leaver's proposal, whose eviction the drive's schedule
/// then makes under a record of its own. A relay that does not answer it
/// leaves that record standing — staged, recorded, and the circle's sends
/// waiting behind it — never erased by the pass that made it.
#[tokio::test(flavor = "multi_thread")]
async fn a_drives_confirm_that_brings_the_next_eviction_leaves_it_recorded() {
    let fx = Fixture::of(2).await;
    let (alice, bob, carol) = (fx.alice(), fx.bob(), fx.carol());
    let bob_leave = proposes_leave(bob, fx.group()).await;
    // The first eviction is recorded and sent, and its relay is busy.
    make_a_departure_due(alice, fx.group(), &bob_leave).await;
    let _ = fx.taken();
    fx.answer(Answer::Busy);
    assert!(!fx.drives().await.errored, "the drive was refused");
    let [first] = <[Event; 1]>::try_from(recorded(&fx).await)
        .unwrap_or_else(|_| panic!("premise: the first eviction is recorded"));
    assert!(
        fx.taken() == [first.clone()],
        "premise: it was sent once and nothing resolved it"
    );

    // Carol applies the first eviction, reaching the epoch the confirm is about
    // to reach, and proposes her own leave THERE — so the proposal Alice buffers
    // is applicable the moment her replay runs.
    let _ = takes_in(carol, fx.group(), &[bob_leave, first.clone()]).await;
    assert!(
        !roster(carol, fx.group()).contains(&bob.pubkey_hex()),
        "premise: carol applied the first eviction"
    );
    let carol_leave = proposes_leave(carol, fx.group()).await;
    buffered_by_alice(&fx, &carol_leave).await;

    // The first send is acknowledged; the second is not answered.
    let acknowledged = first.id;
    for relay in &fx.relays {
        relay.decides(move |event| {
            if event.id == acknowledged {
                Verdict::Keep
            } else {
                Verdict::HangUp
            }
        });
    }
    let mut second = Vec::new();
    for _ in 0..=MAX_CONVERGENCE_RETICKS {
        assert!(!fx.drives().await.errored, "the drive was refused");
        second = recorded(&fx).await;
        if !second.is_empty() {
            break;
        }
        fx.pass_the_evictions_wait().await;
    }

    let [second] = <[Event; 1]>::try_from(second)
        .unwrap_or_else(|_| panic!("the second eviction does not survive the pass that made it"));
    assert!(
        fx.taken() == [first.clone(), second.clone()] && first.id != second.id,
        "the first eviction and then the one its confirm brought were not each sent once"
    );
    assert!(!fx.holds(bob), "the acknowledged eviction was not applied");
    assert!(
        staged(alice, fx.group()).await.is_some()
            && seal_held(alice, fx.group()).await == Some(SendHeld::AwaitingRelays),
        "the record describes a REAL staged commit: the circle cannot send while \
         it stands"
    );
    only_loopback_was_dialled();
}

// ============================================================================
// 18 / 22 / 23 / 24. The fold's own rules
// ============================================================================

/// The epoch-rotation repair declines while a peer might commit at the same
/// epoch. A peer message replayed out of the window is MLS-authenticated
/// evidence that a peer IS active — indistinguishable from the same message
/// arriving a moment later — so it stamps. This device's own commit being
/// applied is not, and stamping on it would let every local repair hold the
/// gate shut for itself.
#[tokio::test(flavor = "multi_thread")]
async fn a_replayed_message_received_stamps_the_quiescence_gate_but_the_own_epoch_change_does_not()
{
    let fx = Fixture::of(1).await;
    let rotation = || {
        fx.alice()
            .circle
            .circle_rotation_state(&ngid(fx.alice(), fx.group()))
            .expect("rotation state")
    };
    assert!(
        rotation().last_inbound_event_at_ms.is_none(),
        "precondition: nothing inbound has been observed yet"
    );

    // A resolution carrying ONLY this device's own epoch change.
    fx.stage_gap(SECOND).await;
    let _ = fx.resolves(Answer::Accepted).await;
    assert!(
        rotation().last_inbound_event_at_ms.is_none(),
        "our own applied commit is not inbound traffic"
    );
    assert!(
        rotation().last_epoch_change_seen_at_ms.is_some(),
        "precondition: the epoch change WAS recorded, so the absence above is \
         the split and not a dead write site"
    );

    // …and the same resolution carrying a replayed peer message.
    fx.stage_gap(THIRD).await;
    let event = peer_location(fx.bob(), fx.group(), &LocationMessage::new(52.37, 4.89)).await;
    buffered_by_alice(&fx, &event).await;
    assert!(
        rotation().last_inbound_event_at_ms.is_none(),
        "precondition: what is buffered has shown nothing yet"
    );
    let _ = fx.resolves(Answer::Accepted).await;
    assert!(
        rotation().last_inbound_event_at_ms.is_some(),
        "a replayed peer message is peer activity and holds the repair gate"
    );
    only_loopback_was_dialled();
}

/// Neither resolution waits in place. A circle with nothing pending must pay
/// no delay at all: this runs on every confirm, on battery. Nor does one that
/// brings a leave back, whose eviction falls due later: a wait for it would
/// be made in the foreground's own drive, and a cascade would multiply it.
#[tokio::test]
async fn a_quiet_confirm_performs_zero_sleeps_and_a_leave_pays_one_budget() {
    let fx = Fixture::of(2).await;

    let gap = fx.stage_gap(SECOND).await;
    let event = peer_location(fx.bob(), fx.group(), &LocationMessage::new(43.7, 7.26)).await;
    buffered_by_alice(&fx, &event).await;
    let still = StillClock::hold();
    let _ = fx.resolves(Answer::Accepted).await;
    assert!(!still.moved(), "a confirm with nothing pending waited");

    // Bob catches up to the epoch Alice's rollback will return to, so the leave
    // he proposes is applicable the moment her replay runs.
    let _ = takes_in(fx.bob(), fx.group(), &[gap]).await;
    fx.stage_gap(THIRD).await;
    let proposal = proposes_leave(fx.bob(), fx.group()).await;
    buffered_by_alice(&fx, &proposal).await;
    let still = StillClock::hold();
    let _ = fx.resolves(Answer::Refused).await;
    let waited = still.moved();
    assert!(
        eviction_due_in(fx.alice(), fx.group()).await.is_some(),
        "precondition: the replay really brought the leave back, so the call \
         had convergence to do"
    );
    assert!(!waited, "a resolution waited for the eviction it owes");
    only_loopback_was_dialled();
}

/// The self-echo filter compares the MLS-authenticated `sender` against
/// `identity_pubkey()`. They are the same 32 bytes, and this pins that both
/// sides render them the same way — a mismatch would file this device's own
/// fix as a peer's, on every circle.
#[tokio::test(flavor = "multi_thread")]
async fn the_sender_hex_comparison_is_lowercase_on_both_sides() {
    let fx = Fixture::of(1).await;
    let alice = fx.alice();
    let identity = alice.host().identity_pubkey().to_hex();
    let self_id = {
        let mut rx = alice
            .host()
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        rx.local(None, |rt| hex::encode(rt.self_id().as_slice()))
    };
    assert!(identity == self_id, "the two renderings differ");
    assert!(identity == identity.to_lowercase() && identity.len() == 64);

    fx.stage_gap(SECOND).await;
    let event = peer_location(fx.bob(), fx.group(), &LocationMessage::new(1.5, 2.5)).await;
    buffered_by_alice(&fx, &event).await;
    let _ = fx.resolves(Answer::Accepted).await;
    assert!(
        row_for(&fx.rows(), fx.bob()).is_some() && row_for(&fx.rows(), alice).is_none(),
        "and no row is ever written for this device itself"
    );
    only_loopback_was_dialled();
}

// ============================================================================
// 25. Rule 15
// ============================================================================

#[tokio::test(flavor = "multi_thread")]
async fn publish_resolution_leaks_no_identifier() {
    let _ = world();
    let mut needles: Vec<String> = Vec::new();
    let lines = Box::pin(capture_haven_log(async {
        let fx = Fixture::of(2).await;
        let (alice, bob, group) = (fx.alice(), fx.bob(), fx.group());
        needles.push(
            alice
                .circle
                .get_circle(group)
                .unwrap()
                .unwrap()
                .circle
                .display_name,
        );
        needles.push(hex::encode(group.as_slice()));
        needles.push(hex::encode(ngid(alice, group)));
        needles.extend(fx.circle.members.iter().map(CircleMember::pubkey_hex));
        needles.extend(fx.relays.iter().map(|relay| relay.url().to_owned()));

        // A confirm carrying a replayed peer location.
        let gap = fx.stage_gap(SECOND).await;
        needles.push(gap.id.to_hex());
        let event = peer_location(bob, group, &LocationMessage::new(64.135_666, -21.895_222)).await;
        needles.push("64.135666".to_string());
        needles.push("21.895222".to_string());
        buffered_by_alice(&fx, &event).await;
        let _ = fx.resolves(Answer::Accepted).await;

        // …a rollback whose drained batch surfaces an eviction…
        let _ = takes_in(bob, group, &[gap]).await;
        let gap = fx.stage_gap(THIRD).await;
        let proposal = proposes_leave(bob, group).await;
        buffered_by_alice(&fx, &proposal).await;
        needles.push(gap.id.to_hex());

        // …and the SEND, which runs on every publish cycle. The eviction the
        // rollback replays into existence has to be resolved first or the send
        // never reaches it at all — a staged commit makes the engine refuse it
        // outright — so it is made, sent and confirmed here, which also puts
        // the runtime's resolution of it under the capture.
        let sent = fx.roll_back_then_evict().await;
        assert!(
            sent.iter().any(|event| event.id != gap.id),
            "precondition: the drained-batch path really ran and made the eviction"
        );
        needles.extend(sent.iter().map(|event| event.id.to_hex()));
        let _ = peer_location(alice, group, &LocationMessage::new(64.135_666, -21.895_222)).await;
    }))
    .await;

    let refs: Vec<&str> = needles.iter().map(String::as_str).collect();
    assert_some_line_from(&lines, "haven_core");
    assert_no_needles(&haven_core_lines(&lines), &refs);

    // openmls renders its KDF labels — group id and all — at trace level, and the
    // WebSocket under every relay connection its frames. They are the known
    // third-party loggers on this path and the release log silencer is the only
    // lever over them, so the set is PINNED: a new third-party logger here must be
    // reviewed, never inherited.
    let roots: BTreeSet<&str> = lines
        .iter()
        .filter_map(|l| l.target.split("::").next())
        .filter(|root| *root != "haven_core")
        .collect();
    assert_eq!(
        roots,
        BTreeSet::from(["openmls", "tokio_tungstenite", "tungstenite"])
    );
    only_loopback_was_dialled();
}
