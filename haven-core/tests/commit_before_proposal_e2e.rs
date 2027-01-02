//! A member catching up after a `SelfRemove` must never hand MDK the eviction
//! commit before the leave proposal it commits.
//!
//! MDK drops such a commit for good and keeps its transport id as processed
//! (`docs/MDK_UPSTREAM_TRACKER.md` T-COMMIT-BEFORE-PROPOSAL, pinned by
//! `live_sync_burst_e2e::mdk_drops_for_good_a_commit_taken_in_before_the_proposal_it_commits`).
//! The member is then left with the leaver's eviction due, makes a rival of
//! its own, and the circle can end permanently split. Haven orders every
//! stored batch it hands the engine so that a proposal at the circle's
//! current epoch goes first: on the catch-up pager, the refetch by id and the
//! live plane's stored replay, including a background burst.
//!
//! Each test ends on the promise itself: the member is on ONE branch with the
//! committer (the same epoch, and a location each seals is one the other
//! reads), and its next full advance stages no rival eviction.
//!
//! The late member reads the leave and its eviction under envelopes the test
//! dates ([`dated`]); one whose leave is dated after its eviction is that of
//! a leaver whose clock runs ahead of the committer's, and puts the proposal
//! after its commit in any order by `created_at`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod catchup_world;
mod helpers;

use std::collections::HashSet;
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use catchup_world::{
    capped, circle_of, dated, only_loopback_was_dialled, owes_again, resolve, sweep, took_in,
    Admits, SeededRelay, AMPLE_SECS,
};
use haven_core::location::LocationMessage;
use haven_core::nostr::mls::order_for_ingest;
use haven_core::nostr::mls::types::GroupId;
use haven_core::relay::catchup::{run_refused_refetch, CATCHUP_MAX_EVENTS_PER_PAGE};
use haven_core::relay::fanout::{DriveMode, LocationSeal, RecoveryCause, SendHeld};
use haven_core::relay::live_sync::{
    group_cursor_stream, BacklogOutcome, CircleSpec, LiveSyncCore, LiveSyncEvent,
};
use haven_core::relay::scripted_relay::{Frame, ScriptedRelay};
use haven_core::relay::RelayManager;
use helpers::drive::{
    epoch, eviction_due_in, group_messages, leave_of, make_a_departure_due, ngid, reads, roster,
    sealed_by, staged, stored_fix, HOUR_MS,
};
use helpers::signals::{until_location, within};
use helpers::stranded::newest_commit_row;
use helpers::{CircleFixture, CircleMember};
use nostr::prelude::{
    Event, EventBuilder, EventId, Filter, FinalizeEvent as _, Keys, Kind, RelayUrl, Tag, Timestamp,
};
use tokio::sync::broadcast::Receiver;
use tokio::sync::watch;

const ALICE: usize = 0;
const BOB: usize = 1;
const CAROL: usize = 2;

// ═══════════════════════════════════════════════════════════════════════════
// Harness
// ═══════════════════════════════════════════════════════════════════════════

/// Alice, Bob, and Carol, whose convergence window ends by itself as a
/// device's does, in a circle on `relays`.
async fn circle_on(relays: &[&str]) -> CircleFixture {
    circle_of(
        vec![
            CircleMember::new(),
            CircleMember::new(),
            CircleMember::running(),
        ],
        relays,
    )
    .await
}

/// Bob's leave and Alice's eviction of him, applied on her side, each in an
/// envelope dated in the past, and the leave in another dated after the
/// eviction's.
struct Departure {
    leave: Event,
    eviction: Event,
    late_leave: Event,
}

/// `sent` is what the circle's relay holds of it: where Alice's eviction is
/// read.
async fn depart<F: Future<Output = Vec<Event>>>(
    fx: &CircleFixture,
    sent: impl Fn() -> F,
) -> Departure {
    let admin = fx.admin();
    let leave = leave_of(fx, BOB).await;
    make_a_departure_due(admin, &fx.group, &leave).await;
    let before: HashSet<EventId> = sent().await.iter().map(|event| event.id).collect();
    let stood = epoch(admin, &fx.group);
    let drive = admin.circle.drive_foreground(0).await.expect("a hold");
    assert!(!drive.resumed.errored, "the drive was refused");
    assert_eq!(
        epoch(admin, &fx.group),
        stood + 1,
        "premise: the eviction is applied on the admin's side"
    );
    let mut made = sent().await;
    made.retain(|event| !before.contains(&event.id));
    assert_eq!(made.len(), 1, "premise: the eviction alone is sent");

    // What Carol seals before she has taken any of it in: the later "cannot
    // read" of the member who left is the eviction's work, not his own.
    let readable = sealed_by(&fx.members[CAROL], &fx.group, 1.0).await;
    assert!(
        reads(&fx.members[BOB], &readable).await,
        "premise: the member who left reads what is sealed before his eviction"
    );

    let now = Timestamp::now();
    Departure {
        leave: dated(&leave, now - 30_u64),
        eviction: dated(&made[0], now - 20_u64),
        late_leave: dated(&leave, now - 10_u64),
    }
}

/// [`depart`] on a seeded relay, which then holds nothing.
async fn depart_from(fx: &CircleFixture, relay: &SeededRelay) -> Departure {
    let departure = depart(fx, || relay.group_messages()).await;
    relay.hold_only(&[]).await;
    departure
}

/// [`depart`] on scripted relays, which answer a `REQ` only as scripted. What
/// any of them holds was sent: the first to take a commit confirms it.
async fn depart_scripted(fx: &CircleFixture, relays: &[&ScriptedRelay]) -> Departure {
    depart(fx, || async {
        let mut held: Vec<Event> = relays.iter().flat_map(|one| group_messages(one)).collect();
        held.sort_by_key(|event| event.id);
        held.dedup();
        held
    })
    .await
}

/// Carol ended on Alice's branch: Bob is gone at Alice's epoch, Carol's next
/// full advance stages no eviction of her own, and a location each of them
/// seals is one the other reads.
async fn assert_on_the_committers_branch(fx: &CircleFixture, plane: &str) {
    let (alice, carol) = (&fx.members[ALICE], &fx.members[CAROL]);
    resolve(carol, &fx.group).await;
    assert_eq!(
        epoch(carol, &fx.group),
        epoch(alice, &fx.group),
        "{plane}: the member is not at the committer's epoch: the eviction was dropped"
    );
    assert!(
        !roster(carol, &fx.group).contains(&fx.members[BOB].pubkey_hex()),
        "{plane}: the leaver is still on the member's roster"
    );
    // A full advance once the engine's own deadlines are due, as the next
    // foreground drive makes: it stages the leave's eviction if the member
    // still owes one.
    let owed = eviction_due_in(carol, &fx.group).await;
    carol
        .clocks
        .step_the_window(Duration::from_millis(owed.unwrap_or_default()) + Duration::from_secs(10));
    let commits = newest_commit_row(carol, &fx.group);
    let mut drive = carol.host().drive().await.expect("a hold");
    let advanced = carol
        .circle
        .receive_state()
        .advance(&mut drive, carol.host(), &fx.group, Duration::from_secs(5))
        .await;
    assert!(
        matches!(advanced, Ok(Ok(_))),
        "the member's engine advances"
    );
    drop(drive);
    assert!(
        staged(carol, &fx.group).await.is_none() && newest_commit_row(carol, &fx.group) == commits,
        "{plane}: the member stages an eviction of its own: a rival of the committer's"
    );
    let from_alice = sealed_by(alice, &fx.group, 11.0).await;
    let from_carol = sealed_by(carol, &fx.group, 12.0).await;
    assert!(
        reads(carol, &from_alice).await && reads(alice, &from_carol).await,
        "{plane}: the member and the committer do not read each other: two branches"
    );
}

/// Alice reads `sealed` and Bob, whom she removed, does not: `what` says
/// where the seal was made.
async fn assert_sealed_past_the_removal(fx: &CircleFixture, sealed: &Event, what: &str) {
    assert!(
        !reads(&fx.members[BOB], sealed).await && reads(&fx.members[ALICE], sealed).await,
        "{what} is readable by the member it removed, or not by the one who removed him"
    );
}

/// What the app's send answers for `member`'s circle `group` now: the sealed
/// event, or why there is none.
async fn seal(member: &CircleMember, group: &GroupId, latitude: f64) -> Result<Event, SendHeld> {
    match member
        .circle
        .seal_location_driven(
            group,
            &LocationMessage::new(latitude, 2.0),
            DriveMode::Full,
            0,
        )
        .await
        .expect("the seal runs")
        .seal
    {
        LocationSeal::Sealed { event, .. } => Ok(*event.expect("the sealed event is read")),
        LocationSeal::Deferred(held) => Err(held),
        LocationSeal::Stopped => panic!("nothing stopped the send"),
    }
}

/// What Carol seals once `after` is done: the removal is applied by then,
/// and nothing holds her circle any more but MDK's timer for the departure,
/// which outlives the commit that settled it until an advance finds the timer
/// run out.
async fn seal_after(fx: &CircleFixture, latitude: f64, after: &str) -> Event {
    let carol = &fx.members[CAROL];
    assert_eq!(
        epoch(carol, &fx.group),
        epoch(&fx.members[ALICE], &fx.group),
        "the removal is not applied after {after}"
    );
    let timer = eviction_due_in(carol, &fx.group).await.unwrap_or_default();
    carol.clocks.step_the_window(Duration::from_millis(timer));
    seal(carol, &fx.group, latitude)
        .await
        .unwrap_or_else(|held| panic!("the seal is held after {after}: {held:?}"))
}

/// Serves one event a page, and refuses, while `refusing`, every page of a
/// backward chase below the first: any `REQ` whose `until` is older than
/// `serve_above`.
struct CutChase {
    relay: SeededRelay,
    serve_above: Arc<Mutex<Timestamp>>,
    refusing: Arc<AtomicBool>,
}

impl CutChase {
    /// On a relay that does not speak NIP-77: where a chase that halts is the
    /// circle's only catch-up, which is what the tests that use it grade. On
    /// one that speaks it the pass recovers what the chase could not reach,
    /// proposal first
    /// (`a_buried_proposal_and_its_commit_are_taken_in_proposal_first`).
    async fn run() -> Self {
        let serve_above = Arc::new(Mutex::new(Timestamp::from(u64::MAX)));
        let refusing = Arc::new(AtomicBool::new(true));
        let (bound, refuses) = (Arc::clone(&serve_above), Arc::clone(&refusing));
        let relay = SeededRelay::judging(move |query| {
            capped(query, 1);
            let below = query
                .until
                .is_some_and(|until| until < *bound.lock().expect("the bound"));
            if below && refuses.load(Ordering::SeqCst) {
                Admits::Refuse
            } else {
                Admits::Serve
            }
        })
        .await
        .without_negentropy()
        .await;
        Self {
            relay,
            serve_above,
            refusing,
        }
    }

    /// Holds Bob's leave and its eviction, the eviction's page the last
    /// served.
    async fn cut_between(&self, departure: &Departure) {
        *self.serve_above.lock().expect("the bound") = departure.eviction.created_at + 1_u64;
        self.relay
            .seed(&[departure.leave.clone(), departure.eviction.clone()])
            .await;
    }

    fn serves_every_page(&self) {
        self.refusing.store(false, Ordering::SeqCst);
    }
}

fn group_req(filter: &Filter) -> bool {
    filter
        .kinds
        .as_ref()
        .is_some_and(|kinds| kinds.contains(&Kind::MlsGroupMessage))
}

fn url_of(relay: &ScriptedRelay) -> RelayUrl {
    RelayUrl::parse(relay.url()).expect("a relay url")
}

/// Carol's live engine over `relays`, started and settled, then paused: the
/// next open is a background burst.
async fn paused_engine(fx: &CircleFixture, relays: &[&str]) -> LiveSyncCore {
    let carol = &fx.members[CAROL];
    let core = LiveSyncCore::new_local(Arc::clone(&carol.circle));
    core.start(
        &[CircleSpec {
            group_id_hex: hex::encode(ngid(carol, &fx.group)),
            relays: relays.iter().map(ToString::to_string).collect(),
        }],
        &[],
    )
    .await
    .expect("carol's engine starts");
    // `start` follows the circle's routing before it returns: a REQ issued
    // anywhere else is moved off at once, racing that relay's EOSE, and what
    // a test scripts there is never asked.
    let wanted: HashSet<RelayUrl> = relays
        .iter()
        .map(|relay| RelayUrl::parse(relay).expect("a relay url"))
        .collect();
    assert!(
        core.relays_in_pool_for_test()
            .await
            .into_iter()
            .collect::<HashSet<_>>()
            == wanted,
        "the harness starts carol's engine on the relays her circle routes to"
    );
    assert_eq!(
        core.wait_backlog_settled().await,
        BacklogOutcome::Settled,
        "the harness starts from a settled engine"
    );
    core.pause_subscriptions().await.expect("pause");
    core
}

/// Waits until `core`'s worker has read `count` group events.
async fn taken_in(core: &LiveSyncCore, count: usize, what: &str) {
    within(what, async {
        while core.group_events_taken_in_for_test().len() < count {
            tokio::task::yield_now().await;
        }
    })
    .await;
}

/// Waits until `relay`'s `EOSE` was taken, and what it sent before it.
async fn settled(core: &LiveSyncCore, relay: &ScriptedRelay, what: &str) {
    let relay = url_of(relay);
    within(
        what,
        core.settles_until_for_test(|| core.endpoint_settled_for_test(&relay)),
    )
    .await;
}

// ═══════════════════════════════════════════════════════════════════════════
// The planes
// ═══════════════════════════════════════════════════════════════════════════

/// The catch-up pager: one page holding the eviction and its leave, the leave
/// dated later. Sorted by `created_at` alone the eviction goes first.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_member_catching_up_through_the_pager_ends_on_the_committers_branch() {
    let relay = SeededRelay::run().await;
    let fx = circle_on(&[relay.url.as_str()]).await;
    let departure = depart_from(&fx, &relay).await;
    relay
        .seed(&[departure.eviction.clone(), departure.late_leave.clone()])
        .await;

    let out = sweep(&fx.members[CAROL]).await;
    assert_eq!(out.relay_errors, 0, "premise: the relay answered");

    assert_on_the_committers_branch(&fx, "pager").await;
    only_loopback_was_dialled();
}

/// The refetch by id: both ids owed, one REQ brings both back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_member_catching_up_through_a_refetch_by_id_ends_on_the_committers_branch() {
    let relay = SeededRelay::run().await;
    let fx = circle_on(&[relay.url.as_str()]).await;
    let departure = depart_from(&fx, &relay).await;
    relay
        .seed(&[departure.eviction.clone(), departure.late_leave.clone()])
        .await;
    let carol = &fx.members[CAROL];
    let ids = [departure.eviction.id, departure.late_leave.id];
    owes_again(carol, &fx.group, &ids);

    run_refused_refetch(&carol.circle, &RelayManager::new(), AMPLE_SECS).await;
    for id in &ids {
        assert!(
            took_in(carol, &fx.group, id).await,
            "premise: the refetch brought both owed ids back to the engine"
        );
    }

    assert_on_the_committers_branch(&fx, "refetch by id").await;
    only_loopback_was_dialled();
}

/// The live plane, in a background burst: relay A serves the eviction and
/// relay B the leave, both before A's `EOSE`, and A's `EOSE` comes first.
/// Held per REQ and ordered at that `EOSE`, the pair reaches the engine as
/// one batch, the leave first; held per relay, A's batch would be the
/// eviction alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_catching_up_through_the_live_plane_from_two_relays_ends_on_the_committers_branch()
{
    let a = ScriptedRelay::start();
    let b = ScriptedRelay::start();
    let fx = circle_on(&[a.url(), b.url()]).await;
    let departure = depart_scripted(&fx, &[&a, &b]).await;
    let core = paused_engine(&fx, &[a.url(), b.url()]).await;

    let (open_b, b_opens) = watch::channel(false);
    let (end_a, a_ends) = watch::channel(false);
    let (end_b, b_ends) = watch::channel(false);
    a.answer(
        group_req,
        vec![
            Frame::Event(departure.eviction.clone()),
            Frame::Hold(a_ends),
            Frame::Eose,
        ],
    );
    b.answer(
        group_req,
        vec![
            Frame::Hold(b_opens),
            Frame::Event(departure.late_leave.clone()),
            Frame::Hold(b_ends),
            Frame::Eose,
        ],
    );

    let taken = core.group_events_taken_in_for_test().len();
    core.open_background_burst().await.expect("burst opens");
    taken_in(&core, taken + 1, "relay A's eviction").await;
    open_b.send_replace(true);
    taken_in(&core, taken + 2, "relay B's leave, behind the eviction").await;
    end_a.send_replace(true);
    settled(&core, &a, "relay A's EOSE").await;
    end_b.send_replace(true);
    assert_eq!(core.wait_backlog_settled().await, BacklogOutcome::Settled);
    let _ = core.stop().await;

    assert_on_the_committers_branch(&fx, "live plane").await;
    only_loopback_was_dialled();
}

/// A page cut between the leave and its eviction: a relay that serves one
/// event a page, newest first, hands the pager the eviction a page ahead of
/// the leave. The eviction is held until a later page has brought something,
/// so the leave reaches the engine first.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_cut_between_a_leave_and_its_eviction_still_ends_on_the_committers_branch() {
    let relay = SeededRelay::with_cap(1).await;
    let fx = circle_on(&[relay.url.as_str()]).await;
    let departure = depart_from(&fx, &relay).await;
    assert!(
        departure.leave.created_at < departure.eviction.created_at,
        "premise: newest first, the eviction is the first page"
    );
    relay
        .seed(&[departure.leave.clone(), departure.eviction.clone()])
        .await;

    let out = sweep(&fx.members[CAROL]).await;
    assert_eq!(
        out.relay_errors, 0,
        "premise: the relay answered every page"
    );

    assert_on_the_committers_branch(&fx, "page cut").await;
    only_loopback_was_dialled();
}

/// A page cut inside the one second both are dated: the eviction's id sorts
/// before the leave's, so the page that brings the leave brings it behind the
/// eviction the chase holds. The pair reaches the engine as one batch, the
/// leave first.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_cut_inside_the_second_of_a_leave_and_its_eviction_hands_the_leave_in_first() {
    let relay = SeededRelay::with_cap(2).await;
    let fx = circle_on(&[relay.url.as_str()]).await;
    let departure = depart_from(&fx, &relay).await;
    let eviction = departure.eviction;
    let leave = std::iter::repeat_with(|| dated(&departure.leave, eviction.created_at))
        .find(|leave| leave.id > eviction.id)
        .expect("an id sorts after the eviction's");
    let routing = hex::encode(ngid(&fx.members[CAROL], &fx.group));
    let above = stranger_445(&[&routing], eviction.created_at + 1_u64, "cGlsZQ");
    relay.seed(&[above, eviction, leave]).await;

    let out = sweep(&fx.members[CAROL]).await;
    assert_eq!(
        out.relay_errors, 0,
        "premise: the relay answered every page"
    );

    assert_on_the_committers_branch(&fx, "second cut").await;
    only_loopback_was_dialled();
}

/// A chase that halts at the cut, the next page never served: the held
/// eviction is not handed to the engine and holds the cursor, and the next
/// sweep, served in full, ends on the committer's branch. Handed over at the
/// halt, the eviction would be dropped for good before its leave arrived.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_eviction_a_halted_chase_never_paged_past_is_deferred_to_the_next_sweep() {
    let cut = CutChase::run().await;
    let fx = circle_on(&[cut.relay.url.as_str()]).await;
    let departure = depart_from(&fx, &cut.relay).await;
    cut.cut_between(&departure).await;
    let carol = &fx.members[CAROL];
    let before = epoch(carol, &fx.group);
    let stream = group_cursor_stream(&hex::encode(ngid(carol, &fx.group)));

    let out = sweep(carol).await;
    assert_eq!(
        out.windows_truncated, 1,
        "premise: the chase halted at the page it was refused"
    );
    assert!(
        !took_in(carol, &fx.group, &departure.eviction.id).await
            && epoch(carol, &fx.group) == before,
        "the eviction held at the cut was handed to the engine although the chase never \
         paged past it"
    );
    assert_eq!(
        out.events_deferred, 1,
        "the held eviction is not recorded as deferred"
    );
    assert_eq!(
        carol.circle.read_sync_cursor(&stream).expect("cursor read"),
        None,
        "a held eviction the sweep never handed over must hold the cursor"
    );

    cut.serves_every_page();
    let again = sweep(carol).await;
    assert_eq!(
        again.relay_errors, 0,
        "premise: the relay answered every page"
    );

    assert_on_the_committers_branch(&fx, "halted chase").await;
    only_loopback_was_dialled();
}

// ═══════════════════════════════════════════════════════════════════════════
// Rule 10: what is held is applied before the burst seals
// ═══════════════════════════════════════════════════════════════════════════

/// A removal a fast relay serves is applied by the time that relay's `EOSE`
/// is taken, while a second relay never answers, and the location the burst
/// seals after its wait is one the removed member cannot read.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_removal_a_fast_relay_serves_is_applied_at_its_eose_while_a_slow_relay_stalls() {
    let fast = ScriptedRelay::start();
    let slow = ScriptedRelay::start();
    let fx = circle_on(&[fast.url(), slow.url()]).await;
    let departure = depart_scripted(&fx, &[&fast, &slow]).await;
    let core = paused_engine(&fx, &[fast.url(), slow.url()]).await;

    let (_never, stalls) = watch::channel(false);
    fast.answer(
        group_req,
        vec![
            Frame::Event(departure.eviction.clone()),
            Frame::Event(departure.leave.clone()),
            Frame::Eose,
        ],
    );
    slow.answer(group_req, vec![Frame::Hold(stalls)]);

    core.open_background_burst().await.expect("burst opens");
    settled(&core, &fast, "the fast relay's EOSE").await;
    let carol = &fx.members[CAROL];
    assert_eq!(
        epoch(carol, &fx.group),
        epoch(&fx.members[ALICE], &fx.group),
        "the removal the fast relay served was not applied when its EOSE was taken"
    );
    assert_eq!(
        core.wait_backlog_settled().await,
        BacklogOutcome::TimedOut,
        "premise: the slow relay never answers"
    );
    let sealed = seal_after(&fx, 21.0, "the burst's wait").await;
    assert_sealed_past_the_removal(&fx, &sealed, "the burst's location").await;
    let _ = core.stop().await;
    only_loopback_was_dialled();
}

/// A removal a relay serves before it stalls, after the other relay's `EOSE`,
/// is applied when the burst's wait releases that relay — before the seal —
/// and what the released relay serves after that is taken in as it comes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_removal_a_relay_serves_before_it_stalls_is_applied_before_the_burst_seals() {
    let fast = ScriptedRelay::start();
    let slow = ScriptedRelay::start();
    let fx = circle_on(&[fast.url(), slow.url()]).await;
    let departure = depart_scripted(&fx, &[&fast, &slow]).await;
    let core = paused_engine(&fx, &[fast.url(), slow.url()]).await;
    let (alice, carol) = (&fx.members[ALICE], &fx.members[CAROL]);
    let later_fix = sealed_by(alice, &fx.group, 31.0).await;

    let (send_removal, removal_held) = watch::channel(false);
    let (send_fix, fix_held) = watch::channel(false);
    let (_never, stalls) = watch::channel(false);
    fast.answer(group_req, vec![Frame::Eose]);
    slow.answer(
        group_req,
        vec![
            Frame::Hold(removal_held),
            Frame::Event(departure.eviction.clone()),
            Frame::Event(departure.leave.clone()),
            Frame::Hold(fix_held),
            Frame::Event(later_fix.clone()),
            Frame::Hold(stalls),
        ],
    );

    let taken = core.group_events_taken_in_for_test().len();
    core.open_background_burst().await.expect("burst opens");
    settled(&core, &fast, "the fast relay's EOSE").await;
    send_removal.send_replace(true);
    taken_in(&core, taken + 2, "the slow relay's removal").await;
    assert_eq!(
        core.wait_backlog_settled().await,
        BacklogOutcome::TimedOut,
        "premise: the slow relay never ends its stored events"
    );
    let sealed = seal_after(&fx, 22.0, "the burst's wait").await;
    assert_sealed_past_the_removal(&fx, &sealed, "the burst's location").await;

    let mut bus: Receiver<LiveSyncEvent> = core.bus().subscribe();
    assert!(
        !stored_fix(carol, &fx.group, alice, 31.0),
        "premise: the later location is not in yet"
    );
    send_fix.send_replace(true);
    // No `EOSE` of the released relay's follows it: held, it would never come.
    let _ = until_location(&mut bus, alice, 31.0).await;
    assert!(
        stored_fix(carol, &fx.group, alice, 31.0),
        "what a released relay served was handed on and not stored"
    );
    let _ = core.stop().await;
    only_loopback_was_dialled();
}

/// A chase that halts with a fetched removal held back, not taken in: no
/// location is sealed for the circle until it is, for the member it removes
/// would read it (Security Rule 10). The next sweep, served in full, takes
/// the removal in, and the seal it then allows is one that member cannot
/// read.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_location_is_sealed_while_a_halted_chase_holds_a_fetched_commit() {
    let (cut, fx, departure) = halted_with_the_eviction_held().await;
    let carol = &fx.members[CAROL];
    assert!(
        !took_in(carol, &fx.group, &departure.eviction.id).await,
        "premise: the removal was held back, not taken in"
    );
    assert_eq!(
        seal(carol, &fx.group, 41.0).await.err(),
        Some(SendHeld::StoredInput),
        "a location was sealed while a fetched removal was held back"
    );

    cut.serves_every_page();
    let _ = sweep(carol).await;
    resolve(carol, &fx.group).await;
    let sealed = seal_after(&fx, 42.0, "the removal was taken in").await;
    assert_sealed_past_the_removal(&fx, &sealed, "the seal the next sweep allowed").await;
    only_loopback_was_dialled();
}

/// A live REQ holding a relay's stored replay, a removal among it, until an
/// `EOSE` the relay never sends: no location is sealed for the circle
/// meanwhile. Once the wait releases the relay and the replay is taken in,
/// the seal is one the removed member cannot read.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_location_is_sealed_while_a_live_req_holds_its_stored_replay() {
    let relay = ScriptedRelay::start();
    let fx = circle_on(&[relay.url()]).await;
    let departure = depart_scripted(&fx, &[&relay]).await;
    let core = paused_engine(&fx, &[relay.url()]).await;
    let carol = &fx.members[CAROL];
    let (_never, stalls) = watch::channel(false);
    relay.answer(
        group_req,
        vec![
            Frame::Event(departure.eviction.clone()),
            Frame::Event(departure.leave.clone()),
            Frame::Hold(stalls),
        ],
    );

    let taken = core.group_events_taken_in_for_test().len();
    core.open_background_burst().await.expect("burst opens");
    taken_in(&core, taken + 2, "the relay's replay").await;
    assert_eq!(
        seal(carol, &fx.group, 51.0).await.err(),
        Some(SendHeld::StoredInput),
        "a location was sealed while a live REQ held a removal unread"
    );

    assert_eq!(
        core.wait_backlog_settled().await,
        BacklogOutcome::TimedOut,
        "premise: the relay never ends its stored events"
    );
    let sealed = seal_after(&fx, 52.0, "the replay was taken in").await;
    assert_sealed_past_the_removal(&fx, &sealed, "the seal after the release").await;
    let _ = core.stop().await;
    only_loopback_was_dialled();
}

/// A relay serving one event a page whose pages below the eviction are
/// refused, holding Bob's leave and its eviction; Carol's sweep over it halts
/// with the eviction held back.
async fn halted_with_the_eviction_held() -> (CutChase, CircleFixture, Departure) {
    let cut = CutChase::run().await;
    let fx = circle_on(&[cut.relay.url.as_str()]).await;
    let departure = depart_from(&fx, &cut.relay).await;
    cut.cut_between(&departure).await;
    let carol = &fx.members[CAROL];
    let out = sweep(carol).await;
    assert_eq!(
        out.windows_truncated, 1,
        "premise: the chase halted at the cut"
    );
    assert_eq!(
        seal(carol, &fx.group, 61.0).await.err(),
        Some(SendHeld::StoredInput),
        "premise: the held eviction holds the circle's seals"
    );
    (cut, fx, departure)
}

/// Another plane taking the held commit in ends the hold: the live plane,
/// on the circle's relay, serves the leave and its eviction as the session
/// starts, and the seal that follows is allowed and unreadable by the member
/// removed, although no pager pass of the circle has completed since.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_held_commit_the_live_plane_takes_in_ends_the_hold() {
    let (cut, fx, _departure) = halted_with_the_eviction_held().await;
    let core = paused_engine(&fx, &[cut.relay.url.as_str()]).await;
    core.open_background_burst().await.expect("burst opens");
    assert_eq!(
        core.wait_backlog_settled().await,
        BacklogOutcome::Settled,
        "premise: the live plane took its replay in"
    );

    let sealed = seal_after(&fx, 62.0, "the live plane took the commit in").await;
    assert_sealed_past_the_removal(&fx, &sealed, "the seal after the live plane's ingest").await;
    let _ = core.stop().await;
    only_loopback_was_dialled();
}

/// Hands `member` the leave and its eviction, one call each, as a caller
/// decrypting one event does, and has its engine apply them.
async fn ingest_one_by_one(member: &CircleMember, group: &GroupId, departure: &Departure) {
    for event in [&departure.leave, &departure.eviction] {
        let _ = member
            .circle
            .ingest_for_test(event)
            .await
            .expect("the engine takes the event");
    }
    assert!(
        !member
            .circle
            .receive_state()
            .holds_unread_input(member.host(), group),
        "a commit the engine took in is still held as unread"
    );
    resolve(member, group).await;
}

/// The plain ingest (what a caller decrypting one event makes) taking the
/// held commit in ends the hold too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_commit_a_plain_ingest_takes_in_ends_the_hold() {
    let (_cut, fx, departure) = halted_with_the_eviction_held().await;
    let carol = &fx.members[CAROL];
    ingest_one_by_one(carol, &fx.group, &departure).await;

    let sealed = seal_after(&fx, 67.0, "an ingest took the commit in").await;
    assert_sealed_past_the_removal(&fx, &sealed, "the seal after the ingest").await;
    only_loopback_was_dialled();
}

/// A pass of the circle that completes without taking the held commit in
/// does not end the hold: here the relay serves nothing on the next sweep,
/// and the circle's seals are still held, for the commit is still fetched
/// and not in.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pass_that_completes_without_the_held_commit_never_ends_the_hold() {
    let (cut, fx, _departure) = halted_with_the_eviction_held().await;
    let carol = &fx.members[CAROL];
    cut.relay.hold_only(&[]).await;

    let again = sweep(carol).await;
    assert!(
        again.windows_truncated == 0 && again.relay_errors == 0,
        "premise: the next pass completed"
    );
    assert_eq!(
        seal(carol, &fx.group, 63.0).await.err(),
        Some(SendHeld::StoredInput),
        "a pass that never took the held removal in ended its hold"
    );
    only_loopback_was_dialled();
}

/// A hold set after another plane already took the commit in — the late
/// insertion a pager or a live sink makes for a commit it classified before
/// that ingest — waits on nothing: the engine records the commit, so no
/// seal and no recovery read is held by it, and the seal is one the member
/// the commit removed cannot read.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hold_set_after_another_plane_took_the_commit_in_never_holds_the_circle() {
    let relay = SeededRelay::run().await;
    let fx = circle_on(&[relay.url.as_str()]).await;
    let departure = depart_from(&fx, &relay).await;
    let carol = &fx.members[CAROL];
    ingest_one_by_one(carol, &fx.group, &departure).await;
    assert!(
        took_in(carol, &fx.group, &departure.eviction.id).await,
        "premise: another plane took the removal in"
    );

    carol
        .circle
        .receive_state()
        .hold_pager_commits(&fx.group, [&departure.eviction.id]);
    let sealed = seal_after(&fx, 68.0, "the commit was taken in").await;
    assert_sealed_past_the_removal(&fx, &sealed, "the seal").await;
    assert_eq!(
        carol
            .circle
            .circle_recovery_for_test(&fx.group, true)
            .await
            .expect("the recovery read"),
        None,
        "a hold on a commit already taken in is reported as holding the circle"
    );
    only_loopback_was_dialled();
}

/// A held commit no ingest took in, which the engine does not record, holds
/// every seal and every recovery read however long it stands — days on the
/// member's clocks — and only its ingest ends the hold, with a seal the
/// member it removes cannot read (Security Rule 12: fail closed, never on
/// time).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_commit_no_ingest_took_in_still_holds_every_seal_and_recovery_read() {
    let (_cut, fx, departure) = halted_with_the_eviction_held().await;
    let carol = &fx.members[CAROL];
    assert!(
        !took_in(carol, &fx.group, &departure.eviction.id).await,
        "premise: the removal was held back, not taken in"
    );
    for _ in 1..=3 {
        for member in &fx.members {
            member.clocks.advance(Duration::from_millis(25 * HOUR_MS));
        }
        assert_eq!(
            seal(carol, &fx.group, 69.0).await.err(),
            Some(SendHeld::StoredInput),
            "a location was sealed past a held removal no ingest took in"
        );
        assert_eq!(
            carol
                .circle
                .circle_recovery_for_test(&fx.group, true)
                .await
                .expect("the recovery read"),
            Some(RecoveryCause::StoredInput),
            "the recovery read does not name the held removal"
        );
    }

    ingest_one_by_one(carol, &fx.group, &departure).await;
    let sealed = seal_after(&fx, 70.0, "an ingest took the commit in").await;
    assert_sealed_past_the_removal(&fx, &sealed, "the seal after the ingest").await;
    only_loopback_was_dialled();
}

/// A held commit is what the circle's recovery read names, in the
/// foreground and out of it: the circle's card tells the user why it is not
/// sharing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_commit_is_read_as_stored_input_by_the_circles_recovery() {
    let (_cut, fx, _departure) = halted_with_the_eviction_held().await;
    let carol = &fx.members[CAROL];
    for foreground in [true, false] {
        assert_eq!(
            carol
                .circle
                .circle_recovery_for_test(&fx.group, foreground)
                .await
                .expect("the recovery read"),
            Some(RecoveryCause::StoredInput),
            "the recovery read (foreground: {foreground}) does not name the held removal"
        );
    }
    only_loopback_was_dialled();
}

/// A commit held at one page of a chase holds the circle's seals while the
/// next page is still on its way, not only once the chase halts: a seal made
/// meanwhile is held, and the one made after the chase completed is
/// unreadable by the member removed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_seal_racing_the_next_page_of_a_chase_is_held() {
    let serve_above = Arc::new(Mutex::new(Timestamp::from(u64::MAX)));
    let bound = Arc::clone(&serve_above);
    let (asked, mut asks) = watch::channel(false);
    let (open, opened) = watch::channel(false);
    let relay = SeededRelay::judging(move |query| {
        capped(query, 1);
        let bound = *bound.lock().expect("the bound");
        if query.until.is_some_and(|until| until < bound) {
            asked.send_replace(true);
            Admits::Once(opened.clone())
        } else {
            Admits::Serve
        }
    })
    .await;
    let fx = circle_on(&[relay.url.as_str()]).await;
    let departure = depart_from(&fx, &relay).await;
    *serve_above.lock().expect("the bound") = departure.eviction.created_at + 1_u64;
    relay
        .seed(&[departure.leave.clone(), departure.eviction.clone()])
        .await;
    let carol = &fx.members[CAROL];

    let (out, ()) = tokio::join!(sweep(carol), async {
        within("the chase's next page", asks.wait_for(|asked| *asked))
            .await
            .expect("the relay runs");
        assert!(
            !took_in(carol, &fx.group, &departure.eviction.id).await,
            "premise: the eviction is held back, not taken in"
        );
        assert_eq!(
            seal(carol, &fx.group, 64.0).await.err(),
            Some(SendHeld::StoredInput),
            "a location was sealed while a chase held a fetched removal for its next page"
        );
        open.send_replace(true);
    });
    assert_eq!(out.windows_truncated, 0, "premise: the chase completed");
    resolve(carol, &fx.group).await;
    let sealed = seal_after(&fx, 65.0, "the chase took the removal in").await;
    assert_sealed_past_the_removal(&fx, &sealed, "the seal after the chase").await;
    only_loopback_was_dialled();
}

// ═══════════════════════════════════════════════════════════════════════════
// The ordering fails open
// ═══════════════════════════════════════════════════════════════════════════

/// A `kind:445` under the routing ids `h`, signed by a stranger, dated `at`,
/// with `content`: nothing a member's exporter opens.
fn stranger_445(h: &[&str], at: Timestamp, content: &str) -> Event {
    EventBuilder::new(Kind::MlsGroupMessage, content)
        .tags(h.iter().map(|id| Tag::parse(["h", id]).expect("an h tag")))
        .custom_created_at(at)
        .finalize(&Keys::generate())
        .expect("signed")
}

/// The ids of `events` in the order `member`'s planes would hand them in.
async fn ordered(member: &CircleMember, group: &GroupId, events: &[Event]) -> Vec<EventId> {
    let mut rx = member
        .host()
        .receive(DriveMode::FinishOnly)
        .await
        .expect("a hold");
    order_for_ingest(
        &mut rx,
        member.circle.receive_state(),
        group,
        events.to_vec(),
    )
    .into_iter()
    .map(|(_, event)| event.id)
    .collect()
}

/// The ordering drops nothing and errs on nothing: an event no exporter
/// opens keeps its place by `(created_at, id)` while the leave still goes
/// first; and a circle the engine cannot read, or a classification that
/// panics, leaves the batch exactly as given.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_ordering_keeps_every_event_and_falls_back_to_the_order_given() {
    let relay = ScriptedRelay::start();
    let fx = circle_on(&[relay.url()]).await;
    let departure = depart_scripted(&fx, &[&relay]).await;
    let carol = &fx.members[CAROL];
    let h = hex::encode(ngid(carol, &fx.group));
    let ids = |events: &[Event]| events.iter().map(|event| event.id).collect::<Vec<_>>();
    let garbage = stranger_445(
        &[&h],
        departure.late_leave.created_at + 1_u64,
        "bm90IGEgbWVzc2FnZQ==",
    );

    let given = [
        garbage.clone(),
        departure.eviction.clone(),
        departure.late_leave.clone(),
    ];
    assert_eq!(
        ordered(carol, &fx.group, &given).await,
        vec![departure.late_leave.id, departure.eviction.id, garbage.id],
        "the leave goes first, and an event nothing opens keeps its sorted place"
    );

    let unreadable = GroupId::new(vec![0x42; 32]);
    assert_eq!(
        ordered(carol, &unreadable, &given).await,
        ids(&given),
        "a circle whose exporter cannot be read must leave the batch as given, whole"
    );

    let panics = stranger_445(
        &[&h],
        departure.eviction.created_at,
        haven_core::nostr::mls::ORDER_PANIC_FOR_TEST,
    );
    let given = [
        departure.eviction.clone(),
        panics,
        departure.late_leave.clone(),
    ];
    assert_eq!(
        ordered(carol, &fx.group, &given).await,
        ids(&given),
        "a classification that panics must leave the batch as given, whole"
    );
    only_loopback_was_dialled();
}

// ═══════════════════════════════════════════════════════════════════════════
// NIP-77: a buried leave and its eviction (`relay::negentropy`)
// ═══════════════════════════════════════════════════════════════════════════

/// The leave, wrapped again after its eviction, and the eviction, both under a
/// full page of junk in the second above them that no page of the pager steps
/// below. A relay that speaks NIP-77 reports both; the pass fetches them by id
/// in one ask and hands the engine the leave first. While that ask is out, a
/// seal for the circle is held (Security Rule 10); afterwards Carol is on the
/// committer's branch, and the seal she then makes the leaver cannot read.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_buried_proposal_and_its_commit_are_taken_in_proposal_first() {
    let (asked, mut asks) = watch::channel(false);
    let (open, opened) = watch::channel(false);
    let relay = SeededRelay::judging(move |query| {
        if query.ids.as_ref().is_some_and(|ids| !ids.is_empty()) {
            asked.send_replace(true);
            Admits::Once(opened.clone())
        } else {
            Admits::Serve
        }
    })
    .await;
    let fx = circle_on(&[relay.url.as_str()]).await;
    let departure = depart_from(&fx, &relay).await;
    let carol = &fx.members[CAROL];
    let routing = hex::encode(ngid(carol, &fx.group));
    let other = hex::encode([0x11_u8; 32]);
    let above = departure.late_leave.created_at + 1_u64;
    let pile: Vec<Event> = (0..CATCHUP_MAX_EVENTS_PER_PAGE)
        .map(|i| stranger_445(&[&routing, &other], above, &format!("cGlsZQ-{i}")))
        .collect();
    relay
        .seed(&[departure.late_leave.clone(), departure.eviction.clone()])
        .await;
    relay.seed(&pile).await;

    let (_, ()) = tokio::join!(sweep(carol), async {
        within("the pass's ask by id", asks.wait_for(|asked| *asked))
            .await
            .expect("the relay runs");
        assert_eq!(
            seal(carol, &fx.group, 66.0).await.err(),
            Some(SendHeld::StoredInput),
            "a location was sealed while a pass held fetched input not yet taken in"
        );
        open.send_replace(true);
    });

    assert_on_the_committers_branch(&fx, "reconciliation").await;
    let sealed = seal_after(&fx, 67.0, "the pass took both in").await;
    assert_sealed_past_the_removal(&fx, &sealed, "the seal after the pass").await;
    only_loopback_was_dialled();
}
