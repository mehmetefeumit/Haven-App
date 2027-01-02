//! The cursor-anchored catch-up sweep (M7), end-to-end over in-process relays.
//!
//! The sweep is what a background wake (`run_catchup_in_background`) and a
//! foreground resume (`run_catchup_in_foreground`) run: fetch whatever a
//! circle's relays hold since the persisted cursor, feed it to the engine,
//! persist any decrypted peer location, and advance the cursor to the fetch
//! window's own open time (held back at anything the window could not apply).
//! What a hold of the sweep's may send is its caller's: a wake with no
//! permission stages nothing, a sweep in front of the user sends what it
//! stages.
//!
//! # What these tests assert against, and why not the counters
//!
//! [`CatchupOutcome`] is a presence-only tally, and one of its fields cannot
//! carry the weight an assertion would put on it: `cursors_advanced` counts a
//! cursor WRITE that returned `Ok`, and the write is monotonic, so it returns
//! `Ok` while changing nothing when the new value would move the cursor
//! backwards. So the tests below read the cursor back with `read_sync_cursor`
//! and assert its VALUE. The counters are asserted only where they are the
//! thing being described (a relay that did not respond, a deadline that was
//! hit).
//!
//! # What a cursor VALUE may be asserted against, and what it may never be
//!
//! Never an event's `created_at`, nor anything derived from one. The outer
//! `kind:445` envelope is signed by a throwaway ephemeral key and its
//! `created_at` is bound to nothing the engine authenticates, so an advance read
//! off it is remotely writable in the one direction that strands legitimate
//! history permanently. The sweep therefore anchors every advance on a LOCAL
//! clock reading taken before the fetch window's REQ went out, and lets event
//! timestamps only HOLD IT BACK — see
//! [`haven_core::relay::cursor::cursor_ms_for_window`], which carries the full
//! argument.
//!
//! So an "it advanced" assertion here brackets the sweep with two readings of
//! the SAME clock the sweep uses (`haven_core::util::unix_now_secs()`, whole
//! seconds) and asserts the cursor lands in that closed interval. An
//! implementation that read the event's timestamp could not satisfy it, because
//! every event a relay holds here is [`dated`] well before the sweep. A "it
//! held" assertion bounds the cursor from ABOVE by the held event instead, which
//! is the only direction a remote timestamp is allowed to appear in.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod catchup_world;
mod helpers;

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use catchup_world::{
    circle_of, dated, owes_again, resolve, strand, sweep, sweep_over, Admits, Answer, OnlyLoopback,
    Relay, SeededRelay, AMPLE_SECS, MAY_NOT_SEND,
};
use cgka_traits::app_components::{
    encode_nostr_routing_v1, NostrRoutingV1, NOSTR_ROUTING_COMPONENT_ID,
};
use cgka_traits::storage::{GroupStorage as _, MessageStorage as _};
use haven_core::circle::{CircleConfig, DriveHold, LastKnownLocation};
use haven_core::location::LocationMessage;
use haven_core::nostr::mls::types::{AppComponentData, GroupId, SendIntent};
use haven_core::nostr::mls::MAX_REFUSED_IDS_PER_GROUP;
use haven_core::relay::catchup::{
    run_catchup_in_background, run_catchup_in_foreground, run_refused_refetch, CatchupOutcome,
    CATCHUP_MAX_EVENTS_PER_PAGE as PAGE_LIMIT,
};
use haven_core::relay::fanout::{EvolutionStatus, LeaveStatus, ResumeOutcome, LEAVE_BOUND_MS};
use haven_core::relay::live_sync::{group_cursor_stream, CircleSpec, Claim, LiveSyncCore};
use haven_core::relay::negentropy::NEG_SET_LIMIT;
use haven_core::relay::retick::RECEIVE_RETICK_HORIZON;
use haven_core::relay::runtime_transport::BackgroundSends;
use haven_core::relay::scripted_relay::{Frame, ScriptedRelay};
use haven_core::relay::{RelayError, RelayFetchOutcome, RelayManager};
use haven_core::test_seams::{FanoutRead, FanoutStanding, SILENT_RESEND_BASE};
use helpers::drive::{
    epoch, eviction_due_in, finishes, group_messages, make_a_departure_due, ngid, roster,
    sealed_by, staged, stored_fix, takes_in,
};
use helpers::neg_wire::{Dir, NegPolicy, NegWire};
use helpers::signals::within;
use helpers::stranded::mls_db;
use helpers::{invitable, joins, CircleFixture, CircleMember};
use nostr::prelude::{
    Event, EventBuilder, EventId, Filter, FinalizeEvent as _, Keys, Kind, RelayUrl,
    SingleLetterTag, Tag, Timestamp,
};
use storage_sqlite::{TransportReconciliationItem, TransportReconciliationRoute};
use tokio::sync::watch;

/// A wake whose own time is spent when the sweep ends: its closing hold
/// advances nothing, so what moved a circle is the sweep.
const WINDOW_SPENT: BackgroundSends = BackgroundSends {
    window: Some(Duration::ZERO),
    ..MAY_NOT_SEND
};

/// Alice (admin) + Bob as real co-members, each with their own MLS store, with
/// the circle's stored relays pointed wherever the test needs them — that relay
/// set is what the sweep fetches from. Both members' convergence windows end by
/// themselves, as a device's do: a sweep waits them out.
struct TwoMemberCircle {
    alice: CircleMember,
    bob: CircleMember,
    group: GroupId,
    nostr_group_id: [u8; 32],
    _loopback: OnlyLoopback,
}

impl TwoMemberCircle {
    fn cursor_stream(&self) -> String {
        group_cursor_stream(&hex::encode(self.nostr_group_id))
    }

    /// `member`'s persisted cursor for this circle, or `None` while unseeded.
    fn cursor_of(&self, member: &CircleMember) -> Option<i64> {
        member
            .circle
            .read_sync_cursor(&self.cursor_stream())
            .expect("cursor read")
    }

    fn alice_cursor(&self) -> Option<i64> {
        self.cursor_of(&self.alice)
    }

    fn bob_cursor(&self) -> Option<i64> {
        self.cursor_of(&self.bob)
    }

    /// Where Alice's catch-up chase has to resume, or `None` when no sweep has
    /// run out of budget on this circle.
    fn alice_floor(&self) -> Option<i64> {
        self.alice
            .circle
            .read_backfill_floor(&self.cursor_stream())
            .expect("floor read")
    }

    /// The peer locations Alice has actually decrypted and stored for this
    /// circle — the only end-to-end evidence that a given event was REACHED.
    fn alice_peer_locations(&self) -> Vec<LastKnownLocation> {
        self.alice
            .circle
            .snapshot_last_known_for_circle(&self.nostr_group_id, now_secs())
            .expect("snapshot")
    }

    /// Alice's next commit: one that keeps the circle where it is, as she
    /// would have sent it at `at`.
    async fn commit_at(&self, at: i64) -> Event {
        let here = self
            .alice
            .circle
            .get_circle(&self.group)
            .expect("the circle store is read")
            .expect("the circle exists")
            .circle
            .relays;
        let commit = self
            .alice
            .circle
            .update_relays_for_test(&self.group, &here)
            .await
            .expect("alice makes a relay-list commit");
        dated(&commit, stamp(at))
    }
}

fn now_secs() -> i64 {
    haven_core::util::unix_now_secs()
}

fn stamp(secs: i64) -> Timestamp {
    Timestamp::from(u64::try_from(secs).expect("a date after 1970"))
}

async fn build_two_member_circle(relays: Vec<String>) -> TwoMemberCircle {
    let relays: Vec<&str> = relays.iter().map(String::as_str).collect();
    let CircleFixture { members, group } = circle_of(
        vec![CircleMember::running(), CircleMember::running()],
        &relays,
    )
    .await;
    let [alice, bob] =
        <[CircleMember; 2]>::try_from(members).unwrap_or_else(|_| panic!("two members"));
    TwoMemberCircle {
        nostr_group_id: ngid(&alice, &group),
        alice,
        bob,
        group,
        _loopback: OnlyLoopback,
    }
}

/// A location `sender` seals at this place, as it would have sent it at `at`.
async fn fix_at(fx: &TwoMemberCircle, sender: &CircleMember, lat: f64, lon: f64, at: i64) -> Event {
    let (sealed, _, _) = sender
        .circle
        .seal_location_for_test(&fx.group, &LocationMessage::new(lat, lon))
        .await
        .expect("the member seals a location");
    dated(&sealed, stamp(at))
}

/// The sweep's whole job on the receive side: fetch a peer's `kind:445`, apply
/// it, persist the decrypted location, and advance the cursor to the FETCH
/// WINDOW's own open time — never to the event's remotely-chosen `created_at`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_peer_location_is_applied_persisted_and_moves_the_cursor() {
    let relay = SeededRelay::run().await;
    let relay_mgr = RelayManager::new();
    let fx = build_two_member_circle(vec![relay.url.clone()]).await;

    assert_eq!(
        fx.alice_cursor(),
        None,
        "precondition: the cursor is unseeded, so a later Some() is this sweep's \
         doing and not a leftover"
    );

    let created_secs = now_secs() - 60;
    relay
        .hold_only(&[fix_at(&fx, &fx.bob, 52.370_216, 4.895_168, created_secs).await])
        .await;

    // The bracket. Both readings come from the SAME clock and the SAME
    // precision as the sweep's own anchor and clamp
    // (`haven_core::util::unix_now_secs()`), so the interval below is exact and
    // carries no rounding slack in either direction.
    let swept_from = now_secs();
    let out = sweep_over(&fx.alice, &relay_mgr).await;
    let swept_to = now_secs();

    assert_eq!(out.circles_swept, 1);
    assert_eq!(
        out.events_applied, 1,
        "the peer location must be applied, not deferred"
    );
    assert_eq!(out.events_deferred, 0);
    assert_eq!(
        out.windows_truncated, 0,
        "a one-event window is nowhere near the per-circle cap"
    );

    // Persisted, and attributed to Bob rather than to whoever swept.
    let rows = fx.alice_peer_locations();
    assert_eq!(rows.len(), 1, "exactly one peer row");
    assert!(rows[0].sender_pubkey == fx.bob.pubkey_hex(), "bob's");
    assert!((rows[0].latitude - 52.370_216).abs() < 1e-9);
    assert!((rows[0].longitude - 4.895_168).abs() < 1e-9);
    assert!(
        rows[0].purge_after > rows[0].timestamp,
        "the retention horizon must be derived by the upsert, never the 0 the \
         sweep passes in — a 0 would make the row read as already purged"
    );

    // The cursor VALUE, not the counter (see this file's header): the fetch
    // window's own open time, a local clock reading no remote party can write.
    let cursor = fx.alice_cursor().expect("the sweep wrote a cursor");
    assert!(
        cursor >= swept_from * 1000 && cursor <= swept_to * 1000,
        "the cursor must land on the fetch window's own open time, so the next \
         sweep resumes from where this one asked rather than re-ingesting or \
         skipping ahead"
    );
    assert!(
        cursor > created_secs * 1000,
        "and strictly ABOVE the applied event's created_at — which is what proves \
         the advance is not being read off the event, whose outer envelope is \
         signed by a throwaway key and bound to nothing the engine authenticates"
    );

    // Monotonic-max and the clamp, at this call site rather than only in the
    // storage layer's unit tests. A second sweep over the same relay contents
    // re-fetches the same event (the next `since` keeps a lookback buffer below
    // the cursor) and must never hand the write a smaller number — a regression
    // here would re-open a window the device had already closed. Nor may
    // repeated sweeps ever park the cursor above the local wall clock, where
    // `since_for_stream` pins every subsequent REQ floor at `now`.
    let _ = sweep_over(&fx.alice, &relay_mgr).await;
    let again_to = now_secs();
    let cursor_again = fx.alice_cursor().expect("the cursor is still readable");
    assert!(
        cursor_again >= cursor,
        "monotonic-max: a re-sweep must never LOWER the persisted cursor"
    );
    assert!(
        cursor_again <= again_to * 1000,
        "and the clamp holds across sweeps: no advance may park the cursor above \
         the local clock"
    );
}

/// The sweep must not persist the sweeper's OWN location as a peer row: a
/// self-echo would render the user twice on their own map, once at a stale
/// position.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_own_echo_is_never_persisted_as_a_peer_row() {
    let relay = SeededRelay::run().await;
    let fx = build_two_member_circle(vec![relay.url.clone()]).await;

    // Hers goes out to the circle's relay, which serves it back to her.
    let own = sealed_by(&fx.alice, &fx.group, 1.0).await;
    assert!(
        relay.group_messages().await == [own],
        "premise: alice's own location reached the relay, and nothing else did"
    );

    let out = sweep(&fx.alice).await;

    assert_eq!(
        (out.circles_swept, out.relay_errors, out.windows_truncated),
        (1, 0, 0),
        "premise: the window that holds it was read whole"
    );
    assert!(
        fx.alice_peer_locations().is_empty(),
        "the sweeper's own echo must never become a last-known row"
    );
}

/// A relay that cannot be reached is TALLIED and never fatal — and, critically,
/// never advances the cursor: a silent advance over a window that was never
/// fetched would skip that backlog permanently.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unreachable_relay_is_tallied_and_holds_the_cursor() {
    let fx = build_two_member_circle(vec![DEAD.to_string()]).await;

    let out = sweep(&fx.alice).await;

    assert_eq!(out.circles_swept, 1, "the circle was attempted");
    assert!(
        out.relay_errors >= 1,
        "a relay that did not respond must be tallied"
    );
    assert_eq!(out.events_applied, 0);
    assert_eq!(
        fx.alice_cursor(),
        None,
        "nothing was fetched, so nothing may be marked as caught up"
    );
}

/// A loopback address that refuses at once: it passes URL validation, so the
/// fetch path is what runs, and it cannot hang on a connect timeout.
const DEAD: &str = "ws://127.0.0.1:1";

/// A sweep whose top-down pass a relay answered to the end leaves its circle
/// caught up in this session; one no relay answered does not, and forgets
/// an earlier mark.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sweep_answered_to_the_end_leaves_its_circle_caught_up() {
    let dead = build_two_member_circle(vec![DEAD.to_string()]).await;
    // Caught up once, earlier: a sweep's own pass is what says so now.
    dead.alice.host().mark_caught_up(&dead.group);
    let _ = sweep(&dead.alice).await;
    assert!(
        !dead.alice.host().is_caught_up(&dead.group),
        "a circle no relay answered was taken as caught up, or kept an earlier mark",
    );
    let relay = SeededRelay::run().await;
    let fx = build_two_member_circle(vec![relay.url.clone()]).await;
    let _ = sweep(&fx.alice).await;
    assert!(
        fx.alice.host().is_caught_up(&fx.group),
        "a circle whose sweep a relay answered to the end was not taken as caught up",
    );
}

/// A sweep that fetched an event it held back — here everything the circle
/// sends is parked behind a commit of this device's own, still pending —
/// does not leave its circle caught up.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sweep_that_held_an_event_back_leaves_its_circle_not_caught_up() {
    let (relay, beside) = (Relay::start().await, Relay::start().await);
    relay.behind.serve_kept();
    let fx = build_two_member_circle(vec![relay.url().to_owned()]).await;
    relay.answers(Answer::Busy);
    let _ = fx
        .alice
        .circle
        .update_circle_relays_driven(
            &fx.group,
            &[relay.url().to_owned(), beside.url().to_owned()],
        )
        .await
        .expect("alice asks for a change, and no relay settles it");
    let _ = sealed_by(&fx.bob, &fx.group, 52.37).await;

    let out = sweep(&fx.alice).await;

    assert!(
        out.events_deferred == 1 && staged(&fx.alice, &fx.group).await.is_some(),
        "premise: bob's fix was fetched and is held behind the pending commit",
    );
    assert!(
        !fx.alice.host().is_caught_up(&fx.group),
        "a sweep that held back what it fetched left its circle caught up",
    );
}

/// The one circle a live plane of `member`'s carries.
fn spec_of(member: &CircleMember, group: &GroupId, relay: &str) -> CircleSpec {
    CircleSpec {
        group_id_hex: hex::encode(ngid(member, group)),
        relays: vec![relay.to_owned()],
    }
}

/// Resolves once an end of stored events has left `group` caught up: the wait
/// is on the mark the relay's answer makes, never on a clock.
async fn until_caught_up(core: &LiveSyncCore, member: &CircleMember, group: &GroupId) {
    within(
        "the circle's end of stored events",
        core.settles_until_for_test(|| member.host().is_caught_up(group)),
    )
    .await;
}

/// Every relay of the live plane's subscription sending its end of stored
/// events leaves the circle caught up in this session, until that plane
/// stops.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_live_planes_end_of_stored_events_leaves_its_circle_caught_up() {
    let relay = SeededRelay::run().await;
    let fx = build_two_member_circle(vec![relay.url.clone()]).await;
    let core = LiveSyncCore::new_local(Arc::clone(&fx.alice.circle));
    let caught_up = || fx.alice.host().is_caught_up(&fx.group);
    assert!(
        !caught_up(),
        "premise: not caught up before the subscription"
    );
    core.start(&[spec_of(&fx.alice, &fx.group, &relay.url)], &[])
        .await
        .expect("the session starts");
    until_caught_up(&core, &fx.alice, &fx.group).await;
    // A plane that pauses hears nothing more: what it established goes.
    core.pause_subscriptions()
        .await
        .expect("the subscriptions pause");
    assert!(
        !caught_up(),
        "a circle stayed caught up after the live plane that caught it up paused",
    );
    core.resume_after_background(Claim::Foreground)
        .await
        .expect("the plane resumes");
    until_caught_up(&core, &fx.alice, &fx.group).await;
    let _ = core.stop().await;
    assert!(
        !caught_up(),
        "a circle stayed caught up after the live plane that caught it up stopped",
    );
}

/// A REQ issued for a circle again — a re-anchor, a reconnect, a change of
/// its relays — forgets that the circle is caught up until that REQ's own end
/// of stored events: here the relay sends none, and the mark stays gone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_req_issued_again_forgets_the_mark_until_its_own_end_of_stored_events() {
    let relay = ScriptedRelay::start();
    let fx = build_two_member_circle(vec![relay.url().to_owned()]).await;
    let core = LiveSyncCore::new_local(Arc::clone(&fx.alice.circle));
    core.start(&[spec_of(&fx.alice, &fx.group, relay.url())], &[])
        .await
        .expect("the session starts");
    until_caught_up(&core, &fx.alice, &fx.group).await;
    // From now on the relay answers every REQ with nothing, not even an end
    // of stored events.
    relay.answer(|_| true, Vec::new());
    core.resume_after_background(Claim::Foreground)
        .await
        .expect("the plane re-anchors");
    assert!(
        !fx.alice.host().is_caught_up(&fx.group),
        "a circle stayed caught up across a REQ issued for it again that no relay has answered",
    );
    let _ = core.stop().await;
}

/// An already-expired deadline stops the sweep before any circle, and says so.
/// The wake paths call this with a budget; exceeding it must degrade to "did
/// less", never to "claimed to have caught up".
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_expired_deadline_sweeps_nothing_and_reports_it() {
    let relay = SeededRelay::run().await;
    let fx = build_two_member_circle(vec![relay.url.clone()]).await;

    let out =
        run_catchup_in_background(&fx.alice.circle, &RelayManager::new(), 0, MAY_NOT_SEND).await;

    assert!(out.deadline_hit, "a zero budget is an immediate deadline");
    assert_eq!(out.circles_swept, 0);
    assert_eq!(out.events_applied, 0);
    assert_eq!(
        fx.alice_cursor(),
        None,
        "a sweep that did nothing must not move the cursor"
    );
}

/// With no circles there is nothing to sweep and no relay traffic at all — the
/// shape a wake takes on a fresh install, which must be a clean no-op rather
/// than an error.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_circles_is_a_clean_no_op() {
    let _ = catchup_world::world();
    let fresh = CircleMember::running();

    assert_eq!(sweep(&fresh).await, CatchupOutcome::default());
}

/// The sweep the app in front of `member`'s user makes.
async fn foreground(member: &CircleMember) -> CatchupOutcome {
    run_catchup_in_foreground(&member.circle, &RelayManager::new(), AMPLE_SECS).await
}

/// The app in front of `member`'s user: its catch-up sweep, then its drive,
/// which is what carries a leave on.
async fn in_front(member: &CircleMember) -> ResumeOutcome {
    let _ = foreground(member).await;
    drives(member).await
}

/// The drive the app in front makes, at the user's own time.
async fn drives(member: &CircleMember) -> ResumeOutcome {
    let now_ms = u64::try_from(now_secs()).expect("a date after 1970") * 1_000;
    let drive = member
        .circle
        .drive_foreground(now_ms)
        .await
        .expect("a hold");
    assert!(!drive.resumed.errored, "the drive erred");
    drive.resumed
}

/// Bob's leave proposal, as the circle's relay would hold it a minute later.
async fn bob_leaves(fx: &TwoMemberCircle) -> Event {
    let proposal = fx
        .bob
        .circle
        .propose_leave(&fx.group)
        .await
        .expect("bob proposes leave")
        .expect("a first leave in this epoch proposes");
    // His circle's own route again, for what he sends from here.
    let _ = drives(&fx.bob).await;
    dated(&proposal, stamp(now_secs() - 60))
}

/// The sweep `member`'s app makes in front, with a departure on the relay.
///
/// MDK draws how long an eviction waits from ids no test chooses, and a sweep
/// waits in place only for a deadline within [`RECEIVE_RETICK_HORIZON`]: one
/// left further off is brought within it, and the app's next sweep meets it.
async fn foreground_through_a_departure(member: &CircleMember, group: &GroupId) -> CatchupOutcome {
    let out = foreground(member).await;
    let Some(due) = eviction_due_in(member, group).await else {
        return out;
    };
    let due = Duration::from_millis(due);
    member
        .clocks
        .step_the_window(due.saturating_sub(RECEIVE_RETICK_HORIZON / 2));
    foreground(member).await
}

/// Rule 13 on the foreground sweep: it does not merely READ. Ingesting a
/// peer's `SelfRemove` proposal leaves a jitter-delayed eviction due, which the
/// sweep run in front of the user makes under a record, sends to the circle's
/// relays and applies only on an ack — so the rest of the group receives the
/// eviction instead of the sweeper forking. (The wake sweep
/// makes no commit: `the_wake_sweep_leaves_the_leave_for_the_first_full_advance`.)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_peer_leave_is_committed_and_re_broadcast_by_the_foreground_sweep() {
    let relay = SeededRelay::run().await;
    let fx = build_two_member_circle(vec![relay.url.clone()]).await;
    let epoch_before = epoch(&fx.alice, &fx.group);
    let proposal = bob_leaves(&fx).await;
    relay.hold_only(std::slice::from_ref(&proposal)).await;

    let out = foreground_through_a_departure(&fx.alice, &fx.group).await;

    assert!(out.events_applied >= 1, "the proposal itself is applied");
    assert!(!out.drive_errored, "the drive of the sweep erred");
    assert!(
        !roster(&fx.alice, &fx.group).contains(&fx.bob.pubkey_hex()),
        "the sweep must drive the eviction to completion, not leave the leaver \
         in the roster until the app is next opened"
    );
    assert_eq!(
        epoch(&fx.alice, &fx.group),
        epoch_before + 1,
        "the epoch advances exactly once, on the confirmed eviction commit"
    );

    // The commit really went out: the relay holds one 445 that is not the
    // proposal Bob published. Without the publish half, Alice would have
    // evicted Bob locally and nobody else would ever know (the fork).
    let held = relay.group_messages().await;
    assert!(
        held.len() == 2 && held.contains(&proposal),
        "the eviction commit must have been PUBLISHED to the circle's relays, \
         not just applied locally (Rule 13 / the roster fork)"
    );

    // Idempotence: a second sweep over the same relay contents must not
    // re-apply anything or move the epoch again.
    let again = foreground(&fx.alice).await;
    assert_eq!(again.events_deferred, 0, "nothing should be left pending");
    assert_eq!(
        (
            epoch(&fx.alice, &fx.group),
            relay.group_messages().await.len()
        ),
        (epoch_before + 1, 2),
        "re-sweeping already-seen events must be inert"
    );
}

/// One envelope no group key can open must not pin the circle's cursor.
///
/// MDK reports it `TransportDeferred` and keeps it for its own re-peel (the
/// per-group deferred-peel store), so relay redelivery is not its way back
/// and Rule 12 is met by the engine. Holding the cursor for it instead would let
/// one hostile or confused relay freeze a circle's catch-up for good, the same
/// garbage re-fetched on every wake. An object the engine could NOT keep still
/// holds (`a_resource_refused_445_holds_the_cursor`).
///
/// The envelope is dated an hour back, below any clock-skew margin the advance
/// keeps, so a cursor held at it and one that moved past it cannot coincide.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_undecryptable_envelope_cannot_pin_the_cursor() {
    let relay = SeededRelay::run().await;
    let relay_mgr = RelayManager::new();
    let fx = build_two_member_circle(vec![relay.url.clone()]).await;

    // A well-formed, correctly-addressed `kind:445` that no group key can open:
    // exactly what a hostile or confused relay can inject into the window.
    let junk_secs = now_secs() - 3600;
    let like = sealed_by(&fx.bob, &fx.group, 1.0).await;
    let junk = helpers::stranded::unopenable_at(&like, 0, stamp(junk_secs));
    relay.hold_only(std::slice::from_ref(&junk)).await;

    let out = sweep_over(&fx.alice, &relay_mgr).await;

    assert_eq!(
        (
            out.circles_swept,
            out.events_applied,
            out.events_rejected_pre_auth
        ),
        (1, 1, 0),
        "premise: the engine was handed the envelope"
    );
    assert_eq!(
        out.events_deferred, 0,
        "an envelope the engine kept for its own re-peel is not a deferral"
    );
    let cursor = fx.alice_cursor().expect("the window advanced");
    assert!(
        cursor > junk_secs * 1000,
        "the cursor must move past an envelope the engine retained",
    );

    let again = sweep_over(&fx.alice, &relay_mgr).await;
    assert_eq!(again.events_deferred, 0, "nor may it hold a later sweep");
}

// ─────────────────────────────────────────────────────────────────────────────
// Backward paging: a window larger than one page (Security Rule 12)
//
// NIP-01 `limit: n` serves the NEWEST n, so a circle holding more than the
// sweep's page limit gets its window truncated at the BOTTOM. Holding the cursor
// there stops the silent loss but retrieves nothing; the sweep therefore pages
// backwards, bounded above by the oldest event it has been served, until every
// responding relay answers short.
//
// These drive the real `sweep` against relays holding more
// than one page: the happy path (everything retrieved, cursor advances), a
// poisoned paging boundary (must not curtail an honest relay's chase), a relay
// that CLAMPS our `limit` the way every strfry deployment does (the truncation
// signal must still fire), a relay that clamps BELOW our page size (the same
// hiding place, one step further down), a chase whose second page is never
// served (a failed read must not read as "drained"), a fetch cut off by its own
// timeout (a partial delivery must not read as a short page), a relay that
// answers only a LATER page (its unrequested top must not be waved through), a
// flood of future-dated events (must not freeze the cursor), an unpageable
// window (must terminate, and must NOT claim to have caught up), and a chase
// that spends the whole wake budget (must still apply what it fetched).
// ─────────────────────────────────────────────────────────────────────────────

/// A TCP endpoint in front of a running relay that REFUSES its first connection
/// and proxies every later one — one relay, reached on the second attempt.
///
/// Accepting and immediately dropping the socket produces the same
/// `RelayFetchOutcome` a connection timeout does (`responded == false`, no
/// events) without spending the timeout. `Relay::try_connect` makes exactly ONE
/// attempt per fetch and schedules no retry of its own, so "first connection =
/// first page" holds by construction rather than by timing.
struct ColdFirstConnect {
    url: String,
}

impl ColdFirstConnect {
    async fn in_front_of(relay_url: &str) -> Self {
        let (url, listener, target) = proxy_endpoint(relay_url, "the cold endpoint").await;
        tokio::spawn(async move {
            if let Ok((first, _)) = listener.accept().await {
                drop(first);
            }
            while let Ok((mut inbound, _)) = listener.accept().await {
                let Ok(mut outbound) = tokio::net::TcpStream::connect(&target).await else {
                    continue;
                };
                tokio::spawn(async move {
                    let _ = tokio::io::copy_bidirectional(&mut inbound, &mut outbound).await;
                });
            }
        });
        Self { url }
    }
}

/// Binds a loopback endpoint in front of `relay_url`, returning the `ws://` URL
/// to point a circle at, the listener to accept on, and the relay address to
/// dial.
///
/// Shared by both proxy fixtures below, which differ only in what they do with
/// the connections — not in how they stand in front of a relay.
async fn proxy_endpoint(relay_url: &str, what: &str) -> (String, tokio::net::TcpListener, String) {
    let target = relay_url
        .trim_start_matches("ws://")
        .trim_end_matches('/')
        .to_string();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap_or_else(|e| panic!("bind {what}: {e}"));
    let url = format!("ws://{}", listener.local_addr().expect("local addr"));
    (url, listener, target)
}

/// What [`TamperedRelay`] does to the relay's side of the wire.
#[derive(Clone)]
enum Tamper {
    /// Forward everything unchanged. What a one-shot tamper becomes once it has
    /// fired.
    Verbatim,
    /// Forward this many of the relay's `EOSE`s, then drop the connection on the
    /// next one instead of passing it on.
    ///
    /// `forward_first` picks WHICH round of a chase gets cut, and one sweep
    /// spends one connection, so it is a per-connection count and needs no
    /// timing. Cutting a CONFIRMING round (`CutAtEose(1)`) is the sharp case: a
    /// confirming round is what licenses the cursor to advance, and its page is
    /// one we have already seen — so nothing about its CONTENT distinguishes
    /// "the relay confirmed there is nothing below" from "the relay died on the
    /// way to saying so".
    CutAtEose { forward_first: usize },
    /// Send every `EVENT` twice, so the relay answers with more events than the
    /// REQ's own `limit` permits — the NIP-01 violation the per-REQ intake cap
    /// exists to bound (Security Rule 12).
    DoubleEveryEvent,
    /// Swallow every `EOSE` and leave the socket open, so the read ends on its
    /// own fetch timeout with a page the relay never said was whole.
    ///
    /// The cut-off shape [`Tamper::CutAtEose`] cannot stage: there the socket
    /// dies and the read ends on the disconnect. Here nothing breaks — the relay
    /// simply never finishes — which is what a stalled upstream looks like.
    SwallowEose,
    /// Both of the above at once: more events than the REQ asked for, and no
    /// `EOSE` ever. The read gives up on its own intake cap while the relay is
    /// still mid-answer — the one shape where nothing else will close the REQ
    /// until the subscription's own timeout expires.
    FloodWithoutFinishing,
    /// Announce an `EOSE` for a subscription nobody asked for, before the
    /// relay's own answer.
    ///
    /// One pooled connection carries every REQ, so an `EOSE` for another
    /// subscription is an ordinary sight — including a late one for a REQ this
    /// device already gave up on.
    EoseForAnotherSubscription,
    /// Hold the relay's `EVENT`s back until its `EOSE` and then release them in
    /// REVERSE, so the delivery order is the opposite of the relay's.
    ///
    /// Delivery order is the relay's to choose and NIP-01 fixes none, so this is
    /// a conformant relay — one whose choice must not survive into what a caller
    /// reads.
    ReverseEveryPage,
    /// Once [`Injected`] holds an event, answer the next page with it as one
    /// more `EVENT`, filed under the page's own subscription, just before its
    /// `EOSE`. A hostile relay is not bound by the REQ's filter.
    InjectBeforeEose(Injected),
}

/// The event JSON [`Tamper::InjectBeforeEose`] slips in, until it has.
type Injected = Arc<Mutex<Option<String>>>;

/// A frame of the client's, as far as a test reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Said {
    Req,
    Close,
}

/// A TCP endpoint in front of a running relay that forwards every WebSocket
/// frame verbatim except where [`Tamper`] says otherwise.
///
/// This stages the shapes no other fixture here can, chiefly: a relay that hands
/// over a real page and is then cut off mid-answer. The client receives every
/// `EVENT` the relay sent — the page is byte-for-byte the page a healthy relay
/// of the same size serves — and never receives the `EOSE` that would say the
/// page was all of it. `a_short_page_is_only_drained_when_the_relay_said_so`
/// runs the same relay both ways and asserts exactly that: same events,
/// different verdict.
///
/// Frame-accurate rather than byte-accurate: every edit lands on a frame
/// boundary chosen by CONTENT, so nothing here depends on how the kernel
/// happened to segment the stream. Server→client frames are never masked
/// (RFC 6455 §5.1), so the header is two bytes plus the extended length and
/// needs no unmasking.
struct TamperedRelay {
    url: String,
    /// What the CLIENT said, in the order it reached this endpoint. Read by
    /// the test that asserts a read which gave up early closes its own REQ.
    said: Arc<Mutex<Vec<Said>>>,
}

impl TamperedRelay {
    async fn in_front_of(relay_url: &str, tamper: Tamper) -> Self {
        let (url, listener, target) = proxy_endpoint(relay_url, "the tampering endpoint").await;
        let said = Arc::default();
        let hears = Arc::clone(&said);
        tokio::spawn(async move {
            while let Ok((inbound, _)) = listener.accept().await {
                let Ok(outbound) = tokio::net::TcpStream::connect(&target).await else {
                    continue;
                };
                tokio::spawn(pipe_tampered(
                    inbound,
                    outbound,
                    tamper.clone(),
                    Arc::clone(&hears),
                ));
            }
        });
        Self { url, said }
    }
}

/// Pipes one client connection to `relay`, applying `tamper` to the relay's
/// frames on the way back and noting what the client says on the way out.
async fn pipe_tampered(
    client: tokio::net::TcpStream,
    relay: tokio::net::TcpStream,
    mut tamper: Tamper,
    said: Arc<Mutex<Vec<Said>>>,
) {
    use tokio::io::AsyncWriteExt;

    let (from_client, mut to_client) = client.into_split();
    let (mut from_relay, to_relay) = relay.into_split();
    tokio::spawn(note_client_frames(from_client, to_relay, said));

    // The HTTP 101 upgrade is not framed, so it is forwarded verbatim; framing
    // starts immediately after the blank line that ends it.
    if forward_http_head(&mut from_relay, &mut to_client)
        .await
        .is_err()
    {
        return;
    }
    let mut held: Vec<Vec<u8>> = Vec::new();
    while let Ok((frame, payload_at)) = read_server_frame(&mut from_relay).await {
        let payload = &frame[payload_at..];
        match &mut tamper {
            Tamper::CutAtEose { forward_first } if payload.starts_with(br#"["EOSE""#) => {
                let Some(remaining) = forward_first.checked_sub(1) else {
                    return;
                };
                *forward_first = remaining;
            }
            Tamper::DoubleEveryEvent | Tamper::FloodWithoutFinishing
                if payload.starts_with(br#"["EVENT""#) =>
            {
                if to_client.write_all(&frame).await.is_err() {
                    return;
                }
            }
            Tamper::SwallowEose | Tamper::FloodWithoutFinishing
                if payload.starts_with(br#"["EOSE""#) =>
            {
                continue
            }
            Tamper::EoseForAnotherSubscription => {
                tamper = Tamper::Verbatim;
                if to_client
                    .write_all(&text_frame(br#"["EOSE","a-subscription-we-never-opened"]"#))
                    .await
                    .is_err()
                {
                    return;
                }
            }
            Tamper::ReverseEveryPage if payload.starts_with(br#"["EVENT""#) => {
                held.push(frame);
                continue;
            }
            Tamper::InjectBeforeEose(slipped) if payload.starts_with(br#"["EOSE""#) => {
                let json = slipped.lock().expect("the injected event").take();
                if let Some(json) = json {
                    let (_, subscription): (String, String) =
                        serde_json::from_slice(payload).expect("an EOSE names its subscription");
                    let subscription = serde_json::json!(subscription);
                    let injected = format!(r#"["EVENT",{subscription},{json}]"#);
                    if to_client
                        .write_all(&long_text_frame(injected.as_bytes()))
                        .await
                        .is_err()
                    {
                        return;
                    }
                }
            }
            Tamper::ReverseEveryPage if payload.starts_with(br#"["EOSE""#) => {
                for buffered in std::mem::take(&mut held).into_iter().rev() {
                    if to_client.write_all(&buffered).await.is_err() {
                        return;
                    }
                }
            }
            _ => {}
        }
        if to_client.write_all(&frame).await.is_err() {
            return;
        }
    }
}

/// Forwards the client's frames verbatim, noting every NIP-01 `REQ` and
/// `CLOSE` before it goes on.
///
/// Client→server frames ARE masked (RFC 6455 §5.1), so the payload is unmasked
/// into a scratch copy to be read and the ORIGINAL bytes are what gets
/// forwarded.
async fn note_client_frames(
    mut from_client: tokio::net::tcp::OwnedReadHalf,
    mut to_relay: tokio::net::tcp::OwnedWriteHalf,
    said: Arc<Mutex<Vec<Said>>>,
) {
    use tokio::io::AsyncWriteExt;

    // The client opens with an HTTP upgrade REQUEST, which is not framed either.
    if forward_http_head(&mut from_client, &mut to_relay)
        .await
        .is_err()
    {
        return;
    }
    while let Ok((frame, payload_at, mask)) = read_client_frame(&mut from_client).await {
        let payload: Vec<u8> = frame[payload_at..]
            .iter()
            .enumerate()
            .map(|(i, byte)| byte ^ mask[i % 4])
            .collect();
        let heard = if payload.starts_with(br#"["REQ""#) {
            Some(Said::Req)
        } else if payload.starts_with(br#"["CLOSE""#) {
            Some(Said::Close)
        } else {
            None
        };
        said.lock().expect("what was said").extend(heard);
        if to_relay.write_all(&frame).await.is_err() {
            return;
        }
    }
}

/// One unmasked text frame carrying `payload`.
fn text_frame(payload: &[u8]) -> Vec<u8> {
    assert!(
        payload.len() < 126,
        "a longer payload needs an extended length header this helper does not \
         write, and a silently malformed frame would prove nothing"
    );
    let mut frame = vec![0x81, u8::try_from(payload.len()).expect("payload fits")];
    frame.extend_from_slice(payload);
    frame
}

/// One unmasked text frame carrying `payload`, of any length up to 64 KiB.
fn long_text_frame(payload: &[u8]) -> Vec<u8> {
    let len = u16::try_from(payload.len()).expect("payload under 64 KiB");
    let mut frame = vec![0x81, 126];
    frame.extend_from_slice(&len.to_be_bytes());
    frame.extend_from_slice(payload);
    frame
}

/// Copies one side's HTTP upgrade head through, up to and including the blank
/// line that terminates its headers.
///
/// Read a byte at a time so the copy stops EXACTLY on the header terminator and
/// the first WebSocket frame stays unread for the framing loop; written in one
/// go, so the peer's handshake sees the head as it was sent rather than as 130
/// one-byte arrivals.
async fn forward_http_head(
    from: &mut tokio::net::tcp::OwnedReadHalf,
    to: &mut tokio::net::tcp::OwnedWriteHalf,
) -> std::io::Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let mut head: Vec<u8> = Vec::new();
    loop {
        let mut byte = [0u8; 1];
        from.read_exact(&mut byte).await?;
        head.push(byte[0]);
        if head.ends_with(b"\r\n\r\n") {
            return to.write_all(&head).await;
        }
    }
}

/// Reads ONE masked client→server WebSocket frame, returning its bytes
/// verbatim, the offset at which its payload begins, and the masking key needed
/// to read that payload.
async fn read_client_frame(
    from_client: &mut tokio::net::tcp::OwnedReadHalf,
) -> std::io::Result<(Vec<u8>, usize, [u8; 4])> {
    use tokio::io::AsyncReadExt;

    let (mut frame, len) = read_frame_head(from_client).await?;
    assert_eq!(
        frame[1] & 0x80,
        0x80,
        "a client→server frame must be masked, or this proxy is misreading the \
         stream and every assertion behind it is meaningless"
    );
    let mut mask = [0u8; 4];
    from_client.read_exact(&mut mask).await?;
    frame.extend_from_slice(&mask);
    let payload_at = frame.len();
    frame.resize(payload_at + len, 0);
    from_client.read_exact(&mut frame[payload_at..]).await?;
    Ok((frame, payload_at, mask))
}

/// Reads ONE unmasked WebSocket frame, returning its bytes verbatim and the
/// offset at which its payload begins.
async fn read_server_frame(
    from_relay: &mut tokio::net::tcp::OwnedReadHalf,
) -> std::io::Result<(Vec<u8>, usize)> {
    use tokio::io::AsyncReadExt;

    let (mut frame, len) = read_frame_head(from_relay).await?;
    assert_eq!(
        frame[1] & 0x80,
        0,
        "a server→client frame must not be masked, or this proxy is misreading \
         the stream and every assertion behind it is meaningless"
    );
    let payload_at = frame.len();
    frame.resize(payload_at + len, 0);
    from_relay.read_exact(&mut frame[payload_at..]).await?;
    Ok((frame, payload_at))
}

/// Reads a frame's two-byte header plus any extended length, returning the
/// bytes read verbatim and the payload length they announce.
async fn read_frame_head(
    from: &mut tokio::net::tcp::OwnedReadHalf,
) -> std::io::Result<(Vec<u8>, usize)> {
    use tokio::io::AsyncReadExt;

    let mut head = [0u8; 2];
    from.read_exact(&mut head).await?;
    let mut frame = head.to_vec();
    let len = match head[1] & 0x7F {
        126 => {
            let mut ext = [0u8; 2];
            from.read_exact(&mut ext).await?;
            frame.extend_from_slice(&ext);
            usize::from(u16::from_be_bytes(ext))
        }
        127 => {
            let mut ext = [0u8; 8];
            from.read_exact(&mut ext).await?;
            frame.extend_from_slice(&ext);
            usize::try_from(u64::from_be_bytes(ext)).expect("frame length fits")
        }
        short => usize::from(short),
    };
    Ok((frame, len))
}

/// `count` `kind:445`s addressed to `h`, dated one second apart ending at
/// `newest_secs`, that every sweep classifies as `NoEvidence`.
///
/// Two `#h` tags: a conformant relay serves such an event to a `#h` REQ for
/// either value, and Haven's pure pre-engine parse then refuses it ("exactly one
/// h tag") without touching key material. That is deliberate — `NoEvidence`
/// contributes NOTHING in either cursor direction, so a window built from it
/// isolates the paging property under test from every hold-back. Junk the engine
/// takes instead would defer, and a deferral pins the cursor at the oldest event
/// whether or not paging works, making the advance assertion vacuous.
fn unparseable_window(h: &str, count: usize, newest_secs: i64) -> Vec<Event> {
    let signer = Keys::generate();
    (0..count)
        .map(|i| {
            let age = i64::try_from(count - 1 - i).expect("window size fits i64");
            let secs = newest_secs - age;
            EventBuilder::new(Kind::MlsGroupMessage, format!("b3BhcXVl-{i}"))
                .tags(vec![
                    Tag::parse(["h", h]).unwrap(),
                    Tag::parse(["h", &hex::encode([0x11u8; 32])]).unwrap(),
                ])
                .custom_created_at(stamp(secs))
                .finalize(&signer)
                .unwrap()
        })
        .collect()
}

/// `layers` copies of the same `span`-second window, so a band can be filled
/// deeper than one event per second without spanning more wall-clock time.
///
/// Each layer is signed by its own throwaway key, so the ids differ and the
/// relay stores every one of them.
fn stacked_window(h: &str, span: usize, layers: usize, newest_secs: i64) -> Vec<Event> {
    (0..layers)
        .flat_map(|_| unparseable_window(h, span, newest_secs))
        .collect()
}

/// A window bigger than one page must be retrieved WHOLE, and only then may the
/// cursor advance.
///
/// Before backward paging this circle was stuck: the first page came back
/// saturated, the oldest events below it were never delivered, and the cursor
/// was held (correctly — advancing would have dropped them) sweep after sweep,
/// re-fetching a window that only grew.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_window_larger_than_one_page_is_retrieved_whole_and_then_advances() {
    let relay = SeededRelay::run().await;
    let relay_mgr = RelayManager::new();
    let fx = build_two_member_circle(vec![relay.url.clone()]).await;

    let backlog = PAGE_LIMIT + 88;
    let newest_secs = now_secs() - 60;
    let window = unparseable_window(&hex::encode(fx.nostr_group_id), backlog, newest_secs);
    let oldest_secs = i64::try_from(window[0].created_at.as_secs()).expect("created_at fits");
    relay.seed(&window).await;

    let swept_from = now_secs();
    let out = sweep_over(&fx.alice, &relay_mgr).await;
    let swept_to = now_secs();

    assert!(
        swept_from > newest_secs,
        "precondition: the whole backlog must predate the window that fetches \
         it, so an advance read off an event could not land in the bracket below"
    );
    assert_eq!(out.circles_swept, 1);
    assert_eq!(
        out.events_rejected_pre_auth,
        backlog,
        "every event in the window must be retrieved and ingested — a single \
         page would have delivered only the newest {PAGE_LIMIT}, leaving the \
         oldest {} stranded below a floor no later sweep would ever lower",
        backlog - PAGE_LIMIT,
    );
    assert_eq!(out.events_applied, 0);
    assert_eq!(out.events_deferred, 0);
    assert_eq!(
        out.windows_truncated, 0,
        "the chase finished, so the window is complete — reporting it as \
         truncated would freeze this circle's cursor forever"
    );

    let cursor = fx.alice_cursor().expect("the completed window advanced");
    assert!(
        cursor >= swept_from * 1000 && cursor <= swept_to * 1000,
        "and the advance is still the fetch window's own open time, taken ONCE \
         before the first page rather than re-read per page (between \
         {swept_from} s and {swept_to} s); got {cursor} ms"
    );
    assert!(
        cursor > oldest_secs * 1000,
        "which is above the retrieved tail ({oldest_secs} s) — legitimate only \
         because that tail really was retrieved; got {cursor} ms"
    );
}

/// A relay that proposes an ANCIENT paging boundary must not curtail the chase
/// of the relay that is still visibly holding a backlog.
///
/// The next page's `until` is the one remotely-written number steering a
/// request: it is the oldest `created_at` of a page the relay itself cut short.
/// A relay whose full page bottoms out at an ancient timestamp therefore
/// proposes an ancient `until`, at which the following page legitimately comes
/// back SHORT. If "short page ⇒ window complete" were the rule, the sweep would
/// conclude the window was complete and advance the cursor past a backlog it
/// never retrieved — the silent loss Rule 12 forbids, re-introduced through the
/// termination condition.
///
/// The boundary is therefore the MAXIMUM across the relays that truncated, so
/// the chain descends only as fast as the slowest-draining relay allows. This
/// stages exactly that: a poisoned relay holding one page that bottoms out a day
/// ago, alongside an honest relay holding a page and a half of recent events.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_ancient_paging_boundary_cannot_curtail_another_relays_backlog() {
    let poisoned = SeededRelay::run().await;
    let honest = SeededRelay::run().await;
    let relay_mgr = RelayManager::new();
    let fx = build_two_member_circle(vec![poisoned.url.clone(), honest.url.clone()]).await;
    let h = hex::encode(fx.nostr_group_id);

    let now = now_secs();
    // The honest relay: more than one page of recent events, so its own page
    // comes back truncated with a RECENT bottom.
    let honest_backlog = PAGE_LIMIT + 88;
    let honest_window = unparseable_window(&h, honest_backlog, now - 60);
    honest.seed(&honest_window).await;

    // The poisoned relay: EXACTLY one page, so all of it is served at once and
    // its bottom is the ancient event — a full page proposing a boundary 23
    // hours below where the honest relay's tail actually starts.
    let mut poisoned_window = unparseable_window(&h, PAGE_LIMIT - 1, now - 30);
    poisoned_window.push(
        unparseable_window(&h, 1, now - 23 * 3600)
            .pop()
            .expect("the ancient event"),
    );
    assert_eq!(poisoned_window.len(), PAGE_LIMIT);
    poisoned.seed(&poisoned_window).await;

    let out = sweep_over(&fx.alice, &relay_mgr).await;

    assert_eq!(
        out.events_rejected_pre_auth,
        honest_backlog + PAGE_LIMIT,
        "the honest relay's oldest {} events must still be retrieved: a paging \
         boundary is a claim about ONE relay's page, and the ancient one must \
         not be allowed to end the chase for the other",
        honest_backlog - PAGE_LIMIT,
    );
    assert_eq!(out.events_deferred, 0);
    assert_eq!(
        out.windows_truncated, 0,
        "both relays did drain, so the window really is complete here — the \
         defect this guards is a window called complete while short, not a \
         window needlessly held"
    );
    // The advance is what makes the count above load-bearing rather than
    // cosmetic: this sweep DOES move the cursor past the honest relay's tail,
    // and that is legitimate only because the tail was actually retrieved. Under
    // a boundary that followed the ancient proposal, the very same advance would
    // have happened over 88 events nobody ever fetched.
    assert!(
        fx.alice_cursor().is_some(),
        "a completed window advances, so the count above is the only thing \
         standing between this advance and a silent drop"
    );
}

/// A relay that CLAMPS our `limit` must not be able to hide its own backlog.
///
/// Truncation is detected as "the relay returned as many events as we asked
/// for", and NIP-11 lets a relay clamp a larger `limit` down to its
/// `limitation.max_limit` instead of rejecting the REQ. strfry ships that cap at
/// 500 — and all three of Haven's default relays run strfry, as does the E2E
/// harness. Ask for more than the cap and every page comes back one short of our
/// own limit however much backlog remains: the signal never fires, the chase
/// never starts, and the cursor sails over the tail. That is the Rule-12 silent
/// drop arrived at through the REQUEST rather than the response, and it is
/// invisible to every other test here, all of which run against an unclamped
/// relay.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_relay_that_clamps_our_limit_still_gets_fully_drained() {
    // Exactly the strfry default, and exactly `tooling/e2e/strfry.conf`.
    let relay = SeededRelay::with_cap(500).await;
    let relay_mgr = RelayManager::new();
    let fx = build_two_member_circle(vec![relay.url.clone()]).await;

    let backlog = PAGE_LIMIT + 100;
    let window = unparseable_window(&hex::encode(fx.nostr_group_id), backlog, now_secs() - 60);
    let oldest_secs = i64::try_from(window[0].created_at.as_secs()).expect("created_at fits");
    relay.seed(&window).await;

    let out = sweep_over(&fx.alice, &relay_mgr).await;

    assert_eq!(
        out.events_rejected_pre_auth, backlog,
        "a page that came back at the relay's cap is a page that was cut short, \
         and the sweep must chase it like any other — asking for more than a \
         relay serves cannot be allowed to turn every truncated page into a \
         'complete' one"
    );
    assert!(
        fx.alice_cursor()
            .is_some_and(|cursor| cursor > oldest_secs * 1000),
        "and only then may the cursor pass the tail at {oldest_secs} s; got {:?}",
        fx.alice_cursor(),
    );
}

/// A relay that serves the FIRST page and then fails to answer the second must
/// not be read as drained.
///
/// The blocking hole this closes needs no attacker: `fetch_events_per_relay`
/// reports a post-handshake fetch failure (a read that errors, or the SDK's
/// 10 s fetch timeout elapsing) as `responded == true` with zero events, which
/// is byte-for-byte what a relay holding nothing looks like. Mid-chase that is
/// catastrophic in a way it is not on the first page: page 1 already PROVED the
/// relay has a tail below the boundary, so treating page 2's silence as "nothing
/// left" advances the cursor over a backlog we have local proof exists, and the
/// next sweep's floor sits only `GROUP_RESUBSCRIBE_BUFFER_SECS` below the
/// cursor — a stranded COMMIT there breaks the epoch chain for good.
///
/// A relay that refuses every bounded-below REQ stages exactly that: the
/// first page (which asks only for `until = window open`) is served in full, and
/// the chase's second page (`until = boundary`, strictly older) is closed
/// unanswered.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chase_page_that_is_never_served_holds_the_cursor() {
    let now = now_secs();
    let newest_secs = now - 60;
    // Refuses any REQ whose `until` is older than every seeded event, i.e. every
    // page of a backward chase but not the first.
    let serve_above = stamp(newest_secs);
    let relay = SeededRelay::judging(move |query| {
        if query.until.is_some_and(|until| until < serve_above) {
            Admits::Refuse
        } else {
            Admits::Serve
        }
    })
    .await
    .without_negentropy()
    .await;
    let relay_mgr = RelayManager::new();
    let fx = build_two_member_circle(vec![relay.url.clone()]).await;

    let backlog = PAGE_LIMIT + 88;
    let window = unparseable_window(&hex::encode(fx.nostr_group_id), backlog, newest_secs);
    relay.seed(&window).await;

    let out = sweep_over(&fx.alice, &relay_mgr).await;

    assert_eq!(
        out.events_rejected_pre_auth, PAGE_LIMIT,
        "precondition: the first page must have been served in full and the \
         chase page not at all — otherwise this asserts nothing about a failed \
         read"
    );
    assert_eq!(
        out.windows_truncated, 1,
        "a chase that produced nothing from the relay it was draining is an \
         unfinished window, not a finished one"
    );
    assert_eq!(
        fx.alice_cursor(),
        None,
        "and the cursor must not move: the {} events below the boundary are \
         reachable only while `since` stays below them",
        backlog - PAGE_LIMIT,
    );
}

/// Future-dated events must not be able to freeze a circle's cursor.
///
/// A circle's `#h` is its PUBLIC `nostr_group_id`, so any observer can mint
/// `kind:445`s at a `created_at` of its choosing. Were the first page unbounded
/// above, a page-full of future-dated forgeries would fill it, put the paging
/// boundary at or above the band's ceiling, and halt the chase on arrival — the
/// cursor frozen for the price of one publish, and re-frozen on every wake for
/// as long as the relay serves them. Bounding every page by the window's own
/// open time puts them outside the request entirely.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_flood_of_future_dated_events_cannot_freeze_the_cursor() {
    let relay = SeededRelay::run().await;
    let relay_mgr = RelayManager::new();
    let fx = build_two_member_circle(vec![relay.url.clone()]).await;
    let h = hex::encode(fx.nostr_group_id);

    let now = now_secs();
    // A full page of forgeries dated an hour ahead, plus three genuine events in
    // the window that must still be delivered and applied.
    relay
        .seed(&unparseable_window(&h, PAGE_LIMIT, now + 3600))
        .await;
    relay.seed(&unparseable_window(&h, 3, now - 120)).await;

    let swept_from = now_secs();
    let out = sweep_over(&fx.alice, &relay_mgr).await;
    let swept_to = now_secs();

    assert_eq!(
        out.events_rejected_pre_auth, 3,
        "only the three events inside the window may be fetched; the future-\
         dated page is outside the band the anchor can vouch for"
    );
    assert_eq!(
        out.windows_truncated, 0,
        "and no page was truncated, so nothing freezes"
    );
    let cursor = fx.alice_cursor().expect("the window still advances");
    assert!(
        cursor >= swept_from * 1000 && cursor <= swept_to * 1000,
        "the cursor advances to the window's own open time (between \
         {swept_from} s and {swept_to} s) rather than stalling at the forgeries \
         or being dragged up to them; got {cursor} ms"
    );
}

/// A window the pager CANNOT finish must terminate the sweep and hold the
/// cursor — never quietly report itself as caught up.
///
/// A full page of events all sharing one `created_at` is the shape that breaks
/// the `until` chain: the next page can only be requested at that same second,
/// and a relay is free to answer it with the same events forever. Real or
/// hostile, the answer must be the same — stop asking, keep what was fetched,
/// and leave the cursor exactly where it was so the next sweep re-opens the same
/// window rather than skipping over it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_window_the_pager_cannot_finish_holds_the_cursor_and_says_so() {
    let relay = SeededRelay::run().await.without_negentropy().await;
    let relay_mgr = RelayManager::new();
    let fx = build_two_member_circle(vec![relay.url.clone()]).await;

    // One second, more than one page of events in it.
    let pileup = PAGE_LIMIT + 88;
    let at_secs = now_secs() - 300;
    let window = unparseable_window(&hex::encode(fx.nostr_group_id), pileup, at_secs)
        .into_iter()
        .map(|ev| {
            EventBuilder::new(ev.kind, ev.content.clone())
                .tags(ev.tags.to_vec())
                .custom_created_at(stamp(at_secs))
                .finalize(&Keys::generate())
                .unwrap()
        })
        .collect::<Vec<_>>();
    relay.seed(&window).await;

    assert_eq!(
        fx.alice_cursor(),
        None,
        "precondition: the cursor is unseeded, so a Some() below would be this \
         sweep's doing"
    );

    // Terminating at all is half the property: an `until` chain that trusted the
    // relay to descend would re-request this same second forever.
    let out = sweep_over(&fx.alice, &relay_mgr).await;

    assert_eq!(
        out.windows_truncated, 1,
        "an unfinished chase must be REPORTED as unfinished, not rounded down \
         to a clean sweep"
    );
    assert!(
        out.events_rejected_pre_auth >= PAGE_LIMIT,
        "ingest still runs on what was fetched, so the engine makes progress \
         even on a window that cannot complete; got {}",
        out.events_rejected_pre_auth,
    );
    assert!(
        out.events_rejected_pre_auth < pileup,
        "precondition: this window must really be unfinishable — if the whole \
         pileup came back, the assertion above proves nothing about holding"
    );
    assert_eq!(
        fx.alice_cursor(),
        None,
        "and the cursor must not move one millisecond: the un-retrieved \
         remainder is only reachable while `since` still sits below it"
    );
}

/// A relay that caps its `limit` BELOW our page size must not be able to hide a
/// backlog either.
///
/// `a_relay_that_clamps_our_limit_still_gets_fully_drained` above covers the cap
/// we ask AT (strfry's 500): the page comes back at our own limit, so "the relay
/// returned as many events as I asked for" still fires. One relay configured a
/// single step lower defeats that count outright — every page arrives short of
/// our limit no matter how much is left behind it, so the chase never starts and
/// the cursor sails over the tail. That is the same Rule-12 silent drop, and
/// nothing about 500 makes it special: the sweep must not be relying on knowing
/// any relay's cap.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_relay_that_caps_below_our_page_size_still_gets_fully_drained() {
    // Well under `PAGE_LIMIT`, so no page can ever reach our own limit.
    let relay = SeededRelay::with_cap(100).await;
    let relay_mgr = RelayManager::new();
    let fx = build_two_member_circle(vec![relay.url.clone()]).await;

    let backlog = 250;
    let window = unparseable_window(&hex::encode(fx.nostr_group_id), backlog, now_secs() - 60);
    let oldest_secs = i64::try_from(window[0].created_at.as_secs()).expect("created_at fits");
    relay.seed(&window).await;

    let out = sweep_over(&fx.alice, &relay_mgr).await;

    assert_eq!(
        out.events_rejected_pre_auth, backlog,
        "every event must be retrieved from a relay that serves only 100 at a \
         time: a page that came back SHORT of our limit while the relay still \
         held more is indistinguishable from a drained one by count alone, so \
         the chase has to be driven by what the pages still CONTRIBUTE"
    );
    assert_eq!(
        out.windows_truncated, 0,
        "and the chase must still finish, or the fix would have traded a silent \
         drop for a permanently frozen cursor"
    );
    assert!(
        fx.alice_cursor()
            .is_some_and(|cursor| cursor > oldest_secs * 1000),
        "only a drained window may pass the tail at {oldest_secs} s; got {:?}",
        fx.alice_cursor(),
    );
}

/// A delivery the fetch timeout cut off must not be read as "the relay had
/// nothing more".
///
/// A relay that hands over part of a page and then goes quiet is reachable, and
/// what arrives is a page — a shorter one, byte-for-byte indistinguishable from
/// a complete short answer. Read as an ANSWER, it licenses the advance and the
/// cursor sails over the rest of what that relay is still visibly holding, with
/// the next sweep's floor sitting above it for good.
///
/// It is not an answer, because the relay never said it had finished: only its
/// NIP-01 `EOSE` says that, and this one never sends one. A SECOND, healthy
/// relay answers the same window in full, so "at least one relay finished" is
/// satisfied and cannot be what holds the window — the hold is attributable to
/// the cut-off delivery and to nothing else.
///
/// An endpoint that forwards every `EVENT` and swallows the `EOSE` stages
/// exactly that, over a socket that never breaks. It costs this test the fetch
/// timeout in wall-clock, which is the price of driving the real primitive
/// rather than asserting against a mock of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fetch_cut_off_by_its_own_timeout_is_not_read_as_a_complete_window() {
    let honest = SeededRelay::run().await.without_negentropy().await;
    let backing = SeededRelay::run().await.without_negentropy().await;
    let stalled = TamperedRelay::in_front_of(&backing.url, Tamper::SwallowEose).await;
    let relay_mgr = RelayManager::new();
    let fx = build_two_member_circle(vec![honest.url.clone(), stalled.url.clone()]).await;
    let h = hex::encode(fx.nostr_group_id);

    // Disjoint stores at the SAME timestamps: read in full, this window is
    // complete, which is what makes the hold below the cut-off's doing.
    let each = 3;
    let newest_secs = now_secs() - 60;
    honest
        .seed(&unparseable_window(&h, each, newest_secs))
        .await;
    backing
        .seed(&unparseable_window(&h, each, newest_secs))
        .await;

    let out = sweep_over(&fx.alice, &relay_mgr).await;

    assert_eq!(
        out.events_rejected_pre_auth,
        each * 2,
        "precondition: BOTH relays handed over their whole store, so this is a \
         cut-off DELIVERY and not a relay that answered nothing"
    );
    assert!(
        out.relay_errors >= 1,
        "a relay that never finished answering is a failed read, tallied like \
         one — being reachable is not the same as having answered"
    );
    assert_eq!(
        out.windows_truncated, 1,
        "a fetch that ran out its own timeout retrieved an unknown fraction of \
         what the relay holds, so the window is INCOMPLETE — the one thing it \
         must not be is silently complete"
    );
    assert_eq!(
        fx.alice_cursor(),
        None,
        "and the cursor must not move: whatever that relay had not sent when the \
         timeout expired is reachable only while `since` stays below it"
    );
}

/// THE INVARIANT, at the primitive: a page is `drained` only when the relay
/// itself said it had served everything it stores for that REQ.
///
/// One relay, one store, one filter, reached two ways — straight, and through an
/// endpoint that ends the connection on the relay's `EOSE` frame instead of
/// forwarding it. Every `EVENT` is delivered identically in both runs, so the
/// two pages are the same page; the ONLY difference on the wire is whether the
/// relay's "that was all of it" arrived. Anything that reads a page's CONTENT to
/// decide whether the relay is drained cannot tell these two apart, which is
/// exactly why the flag has to come from somewhere else.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_short_page_is_only_drained_when_the_relay_said_so() {
    let relay = SeededRelay::run().await;
    let cut = TamperedRelay::in_front_of(&relay.url, Tamper::CutAtEose { forward_first: 0 }).await;
    let h = hex::encode([0x7Au8; 32]);
    let window = unparseable_window(&h, 4, now_secs() - 60);
    relay.seed(&window).await;

    let filter = Filter::new()
        .kind(Kind::MlsGroupMessage)
        .custom_tag(SingleLetterTag::LOWERCASE_H, h)
        .limit(500);
    let relay_mgr = RelayManager::new();

    let straight = relay_mgr
        .fetch_events_per_relay(filter.clone(), std::slice::from_ref(&relay.url))
        .await
        .expect("the per-relay fetch never fails as a whole");
    let severed = relay_mgr
        .fetch_events_per_relay(filter, std::slice::from_ref(&cut.url))
        .await
        .expect("the per-relay fetch never fails as a whole");

    let ids = |outcomes: &[RelayFetchOutcome]| {
        let mut ids: Vec<_> = outcomes
            .iter()
            .flat_map(|o| o.events.iter().map(|e| e.id))
            .collect();
        ids.sort_unstable();
        ids
    };
    let mut expected: Vec<_> = window.iter().map(|e| e.id).collect();
    expected.sort_unstable();
    assert_eq!(
        ids(&straight),
        expected,
        "precondition: the relay really does serve the whole window"
    );
    assert_eq!(
        ids(&severed),
        expected,
        "precondition: cutting at the EOSE must not cost a single EVENT — if it \
         did, the two pages would differ in CONTENT and the assertion below \
         would be provable the easy way"
    );

    assert!(
        straight[0].responded && severed[0].responded,
        "both reachable"
    );
    assert!(
        straight[0].drained,
        "the relay signalled end-of-stored-events, which is the only thing that \
         makes a page the whole of what a relay holds"
    );
    assert!(
        !severed[0].drained,
        "and it did not reach us here, so this identical page is a PREFIX of an \
         unknown whole — the tail of which a cursor advance would step over \
         permanently"
    );
}

/// A relay that sends MORE than the REQ asked for is throttled at the REQ's own
/// limit, and the throttled page is not mistaken for a finished one
/// (Security Rule 12).
///
/// Reading a relay's own message stream is a place an unbounded intake could
/// appear: NIP-01 says a relay must respect `limit`, and nothing but the client
/// makes it. An endpoint that sends every `EVENT` twice stages a relay that does
/// not, and the read must stop at the limit rather than growing with whatever a
/// relay feels like sending to a device on a background wake.
///
/// Stopping is throttling and NOT a drop: the read ends short of the relay's
/// `EOSE`, so the page is reported unfinished, the cursor holds, and the next
/// sweep asks for the same window again. Rule 12's other half — never silently
/// discard legitimate backlog — is what that buys.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_relay_that_overruns_the_req_limit_is_capped_and_not_called_finished() {
    let relay = SeededRelay::run().await;
    let doubled = TamperedRelay::in_front_of(&relay.url, Tamper::DoubleEveryEvent).await;
    let h = hex::encode([0x6Cu8; 32]);
    relay
        .seed(&unparseable_window(&h, 6, now_secs() - 60))
        .await;

    let asked_for = 4;
    let filter = Filter::new()
        .kind(Kind::MlsGroupMessage)
        .custom_tag(SingleLetterTag::LOWERCASE_H, h)
        .limit(asked_for);
    let relay_mgr = RelayManager::new();
    let overrun = relay_mgr
        .fetch_events_per_relay(filter.clone(), std::slice::from_ref(&doubled.url))
        .await
        .expect("the per-relay fetch never fails as a whole")
        .remove(0);

    // The cap counts ARRIVALS, not events kept, and this relay sends each event
    // twice — so the exact boundary is half the limit, reached on the arrival
    // that would have been the (limit + 1)th. Asserting the boundary and not
    // merely "fewer than we asked for" is what makes an off-by-one in the cap
    // visible: one extra admitted arrival is one more event here.
    assert_eq!(
        overrun.events.len(),
        asked_for / 2,
        "the read must stop on the arrival that spends the REQ's own limit, \
         however much the relay keeps sending"
    );
    assert!(
        !overrun.drained,
        "and a page cut short by our own cap is not the relay's whole answer — \
         calling it one would advance a cursor over the part we refused to take"
    );

    // The control: the same relay behaving, so the assertions above are about
    // the overrun and not about the cap firing on every read.
    let behaving = relay_mgr
        .fetch_events_per_relay(filter, std::slice::from_ref(&relay.url))
        .await
        .expect("the per-relay fetch never fails as a whole")
        .remove(0);
    assert_eq!(behaving.events.len(), asked_for);
    assert!(behaving.drained);
}

/// An `EOSE` for SOMEBODY ELSE'S subscription does not end this read.
///
/// One pooled connection carries every REQ this device issues, and its
/// notification stream carries every relay message on it — including the `EOSE`
/// for a REQ that ended early and whose auto-close handler is still running, so
/// this needs no attacker and no exotic relay. Read as our own, it ends the read
/// wherever it lands: the page comes back short and, worse, comes back DRAINED
/// — the one flag that licenses a cursor to advance over whatever had not
/// arrived yet.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_eose_for_another_subscription_does_not_finish_this_read() {
    let relay = SeededRelay::run().await;
    let confusing =
        TamperedRelay::in_front_of(&relay.url, Tamper::EoseForAnotherSubscription).await;
    let h = hex::encode([0x4Eu8; 32]);
    let window = unparseable_window(&h, 4, now_secs() - 60);
    relay.seed(&window).await;

    let filter = Filter::new()
        .kind(Kind::MlsGroupMessage)
        .custom_tag(SingleLetterTag::LOWERCASE_H, h)
        .limit(500);
    let outcome = RelayManager::new()
        .fetch_events_per_relay(filter, std::slice::from_ref(&confusing.url))
        .await
        .expect("the per-relay fetch never fails as a whole")
        .remove(0);

    assert_eq!(
        outcome.events.len(),
        window.len(),
        "the read must keep going: the whole page arrived AFTER the stray \
         end-of-stored-events, so a read that stopped at it would have thrown \
         away every event this relay served"
    );
    assert!(
        outcome.drained,
        "and the relay's OWN end-of-stored-events is what finishes it, which \
         arrived last"
    );
}

/// A page comes back in an order this device chose, whatever order the relay
/// served it in.
///
/// NIP-01 fixes no delivery order, so arrival order is the relay's to pick — and
/// a caller that resolves an ambiguity positionally (the `KeyPackage` probe
/// takes the FIRST entry for a `d` slot) would then be letting the relay pick
/// which of two events a maintenance decision reads. One relay, one store, two
/// deliveries: straight, and through an endpoint that releases the same page
/// backwards.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_is_ordered_by_this_device_and_not_by_the_relay() {
    let relay = SeededRelay::run().await;
    let backwards = TamperedRelay::in_front_of(&relay.url, Tamper::ReverseEveryPage).await;
    let h = hex::encode([0x5Du8; 32]);
    relay
        .seed(&unparseable_window(&h, 5, now_secs() - 60))
        .await;

    let filter = Filter::new()
        .kind(Kind::MlsGroupMessage)
        .custom_tag(SingleLetterTag::LOWERCASE_H, h)
        .limit(500);
    let relay_mgr = RelayManager::new();
    let straight = relay_mgr
        .fetch_events_per_relay(filter.clone(), std::slice::from_ref(&relay.url))
        .await
        .expect("the per-relay fetch never fails as a whole")
        .remove(0);
    let reversed = relay_mgr
        .fetch_events_per_relay(filter, std::slice::from_ref(&backwards.url))
        .await
        .expect("the per-relay fetch never fails as a whole")
        .remove(0);

    let order = |o: &RelayFetchOutcome| {
        o.events
            .iter()
            .map(|e| (e.created_at.as_secs(), e.id))
            .collect::<Vec<_>>()
    };
    let mut newest_first = order(&straight);
    assert!(
        newest_first.len() > 1,
        "precondition: a one-event page has no order to get wrong"
    );
    newest_first.sort_by(|a, b| b.cmp(a));
    assert_eq!(
        order(&straight),
        newest_first,
        "a page is handed back newest first, by created_at and then by id"
    );
    assert_eq!(
        order(&reversed),
        newest_first,
        "...and the relay reversing its delivery changes nothing, because the \
         order is not the relay's to choose"
    );
}

/// A read that gives up before the relay finishes CLOSES its own REQ.
///
/// The auto-closing subscription's handler is a separate task with its own
/// receiver: it learns nothing from this read stopping, and closes only when its
/// own 10-second timeout expires. Until then the relay keeps streaming a REQ
/// nobody is reading into a bounded broadcast channel the NEXT page's read
/// shares — which is how that read gets pushed into `Lagged`, reported
/// unfinished, and made to hold the very cursor it was fetching for. Paid in
/// battery and data on a background wake, and self-inflicted.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_read_that_gives_up_early_closes_its_own_req() {
    let relay = SeededRelay::run().await;
    let doubled = TamperedRelay::in_front_of(&relay.url, Tamper::FloodWithoutFinishing).await;
    let h = hex::encode([0x3Fu8; 32]);
    relay
        .seed(&unparseable_window(&h, 6, now_secs() - 60))
        .await;

    let filter = Filter::new()
        .kind(Kind::MlsGroupMessage)
        .custom_tag(SingleLetterTag::LOWERCASE_H, h)
        .limit(4);
    // One manager, so both reads are made on its one connection.
    let relay_mgr = RelayManager::new();
    for _ in 1..=2 {
        let capped = relay_mgr
            .fetch_events_per_relay(filter.clone(), std::slice::from_ref(&doubled.url))
            .await
            .expect("the per-relay fetch never fails as a whole")
            .remove(0);
        assert!(
            !capped.drained && !capped.events.is_empty(),
            "precondition: this read really did give up before the relay finished"
        );
    }

    // The second read got events, so its REQ has been heard: the first read's
    // CLOSE comes before it, or this device left that REQ open when it stopped
    // reading it.
    let said = doubled.said.lock().expect("what was said").clone();
    assert_eq!(
        said.get(..3),
        Some(&[Said::Req, Said::Close, Said::Req][..]),
        "a read this device gave up on was not closed before the next one"
    );
}

/// The same cut, driven through the real sweep, on the round that DECIDES: a
/// confirming page nobody said was finished must hold the circle's cursor, where
/// the identical page WITH its `EOSE` advances it.
///
/// This is the loss the flag exists to prevent, stated end to end, and the
/// confirming round is where it bites hardest. A chase ends when a round brings
/// back nothing new — so the page that licenses the advance is, by construction,
/// a page of events we ALREADY HOLD, and a relay that died on the way to saying
/// "there is nothing below this" serves a byte-identical one. Every other guard
/// in the sweep is looking at content and sees no difference. It needs no
/// attacker either: a dropped radio, a relay restart, an overloaded upstream.
///
/// Both circles run against the SAME relay process holding the SAME events, and
/// the cut lands on the SAME round of the SAME chase, so the only variable left
/// is whether that round's `EOSE` arrived.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_confirming_page_cut_off_before_the_relay_finished_holds_the_cursor() {
    let relay = SeededRelay::run().await.without_negentropy().await;
    // Round 1 (the page) is confirmed; round 2 (the confirmation) is cut.
    let cut = TamperedRelay::in_front_of(&relay.url, Tamper::CutAtEose { forward_first: 1 }).await;
    let relay_mgr = RelayManager::new();

    let severed_fx = build_two_member_circle(vec![cut.url.clone()]).await;
    let whole_fx = build_two_member_circle(vec![relay.url.clone()]).await;
    let backlog = 4;
    let newest = now_secs() - 60;
    for ngid in [severed_fx.nostr_group_id, whole_fx.nostr_group_id] {
        relay
            .seed(&unparseable_window(&hex::encode(ngid), backlog, newest))
            .await;
    }

    let severed = sweep_over(&severed_fx.alice, &relay_mgr).await;
    assert_eq!(
        severed.events_rejected_pre_auth, backlog,
        "precondition: the whole window really was retrieved, so the cut landed \
         on the CONFIRMING round and the sweep held for that reason alone"
    );
    assert_eq!(
        severed.windows_truncated, 1,
        "the round that would have completed this window never finished, so the \
         sweep must report that it could not establish it drained the circle"
    );
    assert_eq!(
        severed_fx.alice_cursor(),
        None,
        "and the cursor must hold: whatever the relay had not sent when the \
         connection died is reachable only while `since` stays below it"
    );

    // The control, without which the assertions above would pass just as well
    // for an implementation that never advances anything.
    let opened_at = now_secs();
    let whole = sweep_over(&whole_fx.alice, &relay_mgr).await;
    let closed_at = now_secs();
    assert_eq!(
        whole.events_rejected_pre_auth, backlog,
        "the same window, over an uncut connection"
    );
    assert_eq!(whole.windows_truncated, 0);
    let advanced = whole_fx.alice_cursor().expect("the whole window advances");
    assert!(
        (opened_at * 1000..=closed_at * 1000).contains(&advanced),
        "and it advances to the window's own open time, not to any event: got \
         {advanced} ms outside [{opened_at}, {closed_at}] s",
    );
}

/// A relay that DID finish answering cannot vouch for one that did not.
///
/// The gap between the sweep's two rules, which this is the only test to sit in.
/// A healthy relay finishes every round here, so "at least one relay answered"
/// is satisfied and cannot be what holds the window; only the OTHER relay's
/// unfinished confirming page can. A circle's relay list is user-editable and
/// most circles carry several, so "one good relay makes the round good" would
/// let a single flaky entry silently cost the circle whatever only it held.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_relay_that_finished_cannot_vouch_for_one_that_was_cut_off() {
    let honest = SeededRelay::run().await.without_negentropy().await;
    let flaky = SeededRelay::run().await.without_negentropy().await;
    let cut = TamperedRelay::in_front_of(&flaky.url, Tamper::CutAtEose { forward_first: 1 }).await;
    let relay_mgr = RelayManager::new();
    let fx = build_two_member_circle(vec![honest.url.clone(), cut.url.clone()]).await;
    let h = hex::encode(fx.nostr_group_id);

    // Disjoint stores at the SAME timestamps, so both relays bottom out at the
    // same second and the chase's confirming round asks both of them the same
    // question. Read in full, that round completes the window; that is what
    // makes the hold below attributable to the cut and to nothing else.
    let newest = now_secs() - 60;
    let each = 3;
    honest.seed(&unparseable_window(&h, each, newest)).await;
    flaky.seed(&unparseable_window(&h, each, newest)).await;

    let out = sweep_over(&fx.alice, &relay_mgr).await;

    assert_eq!(
        out.events_rejected_pre_auth,
        each * 2,
        "precondition: BOTH relays handed over their whole store, so the window \
         is held on the strength of one missing end-of-stored-events alone"
    );
    assert_eq!(out.windows_truncated, 1);
    assert_eq!(
        fx.alice_cursor(),
        None,
        "one relay finishing says nothing about what the other still had to send"
    );
}

/// A relay whose delivery is cut off on EVERY sweep holds the cursor for the
/// sweep it happened in — and must not hold it for ever.
///
/// The freeze needs neither an adversary nor an exotic relay: a page that never
/// reaches its `EOSE` is what this device's own intake cap produces against a
/// relay that overruns a REQ's `limit`, what a relay behind a lossy link
/// produces, and what one entry in a user-editable relay list produces by
/// omitting six bytes. The evidence then repeats on the next sweep, and the one
/// after: the cursor never moves, the window only grows, and the circle is out
/// of service permanently — strictly worse than the residual the hold was
/// protecting, and free to cause.
///
/// So the hold is a delay: after enough consecutive sweeps held on nothing but
/// that evidence, the offending relay is treated as UNREACHED, which is the
/// treatment a relay that answered nothing at all already gets. Both halves are
/// asserted here, because either alone is satisfied by a broken implementation
/// — one by a sweep that never holds, the other by a sweep that never advances.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_relay_cut_off_on_every_sweep_holds_the_cursor_but_not_for_ever() {
    let honest = SeededRelay::run().await;
    let backing = SeededRelay::run().await;
    // Sends every EVENT twice, so it answers with more than the REQ's own limit
    // and trips THIS device's intake cap. The read then stops short of the
    // relay's `EOSE` — a cut-off delivery with no adversary, no dropped socket,
    // and nothing that varies between sweeps.
    let broken = TamperedRelay::in_front_of(&backing.url, Tamper::DoubleEveryEvent).await;
    let relay_mgr = RelayManager::new();
    let fx = build_two_member_circle(vec![honest.url.clone(), broken.url.clone()]).await;
    let h = hex::encode(fx.nostr_group_id);

    // Dated inside the resubscribe buffer, so an advanced cursor still asks for
    // them: the cut-off recurs on every sweep instead of ageing out of the
    // window, which is what makes "not for ever" a property of the rule rather
    // than of the calendar. Deep enough that DOUBLING the page overruns a
    // 500-event REQ; if that page limit ever grows, the first assertion below
    // fails loudly rather than quietly staging nothing.
    let newest = now_secs() - 5;
    honest.seed(&unparseable_window(&h, 3, newest)).await;
    backing.seed(&stacked_window(&h, 5, 51, newest)).await;

    // The wake budget a background catch-up actually gets: a tolerance that only
    // works when a sweep may run for a minute would not work at all, because one
    // relay that never answers costs a fetch timeout per round.
    let mut advanced_on: Option<usize> = None;
    let mut still_unfinished = false;
    for sweep in 1..=6 {
        let out = sweep_over(&fx.alice, &relay_mgr).await;
        if sweep == 1 {
            assert_eq!(
                fx.alice_cursor(),
                None,
                "a page nobody said was finished is a prefix of an unknown \
                 whole, so the sweep it arrived in must hold: whatever that \
                 relay had not sent is reachable only while `since` stays below \
                 it"
            );
        }
        if advanced_on.is_none() && fx.alice_cursor().is_some() {
            advanced_on = Some(sweep);
            // The relay is still being cut off on the sweep that advanced, so
            // the advance is the tolerance running out and not the relay
            // quietly healing.
            still_unfinished = out.relay_errors >= 1;
        }
    }

    let advanced_on = advanced_on.unwrap_or_else(|| {
        panic!(
            "six sweeps and the cursor never moved: one relay that omits its \
             end-of-stored-events has frozen this circle, and every later sweep \
             will re-fetch a window that only grows"
        )
    });
    assert!(
        advanced_on > 1,
        "...but not on the first sweep either, or the hold is not real"
    );
    assert!(
        still_unfinished,
        "precondition: that relay had still not finished a read when the sweep \
         advanced, so the advance is the bounded tolerance and not the fixture \
         healing itself"
    );
}

/// A relay that answers only a LATER page of the chase must not be counted
/// towards completeness.
///
/// Every page but the first is bounded above by the previous page's boundary, so
/// a relay that produced nothing for the first page and then answers a chase
/// page was never asked for anything ABOVE that boundary. Reading its short
/// answer as "drained" advances the cursor over the part of its store nobody
/// requested — reachable inside a single chain, and needing no attacker: one
/// relay slow to answer the first REQ is enough.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_relay_that_answers_only_a_later_page_cannot_complete_the_window() {
    let now = now_secs();
    let honest = SeededRelay::run().await;
    // Serves anything the chase asks for, nothing the opening page does.
    // (Refuses a REQ whose `until` is at or above this: the window's
    // unbounded-looking FIRST page, and nothing beneath it.)
    let serve_below = stamp(now - 30);
    let late = SeededRelay::judging(move |query| {
        if query.until.is_some_and(|until| until < serve_below) {
            Admits::Serve
        } else {
            Admits::Refuse
        }
    })
    .await;
    let relay_mgr = RelayManager::new();
    let fx = build_two_member_circle(vec![honest.url.clone(), late.url.clone()]).await;
    let h = hex::encode(fx.nostr_group_id);

    // The honest relay holds a page and a half, so the first page is truncated
    // and the chase's boundary lands at its bottom, `PAGE_LIMIT - 1` s below its
    // newest event.
    let honest_backlog = PAGE_LIMIT + 88;
    let honest_newest = now - 60;
    honest
        .seed(&unparseable_window(&h, honest_backlog, honest_newest))
        .await;
    let boundary_secs = honest_newest - i64::try_from(PAGE_LIMIT - 1).unwrap();

    // The late relay holds events on BOTH sides of that boundary: three below it
    // (which the chase page reaches, so it speaks) and three above it (which
    // only the first page would have covered, so they are never requested at
    // all — this is the loss).
    let below = unparseable_window(&h, 3, boundary_secs - 40);
    let above = unparseable_window(&h, 3, now - 100);
    late.seed(&below).await;
    late.seed(&above).await;

    let out = sweep_over(&fx.alice, &relay_mgr).await;

    assert_eq!(
        out.events_rejected_pre_auth,
        honest_backlog + below.len(),
        "precondition: exactly the honest backlog plus the late relay's three \
         events BELOW the boundary may have been retrieved — its three above it \
         were requested by nobody, which is the whole point"
    );
    assert_eq!(
        out.windows_truncated, 1,
        "a relay that was silent for the opening page and then answers a chase \
         page has given an answer about a range narrower than the window; the \
         window cannot be called complete on the strength of it"
    );
    assert_eq!(
        fx.alice_cursor(),
        None,
        "and the cursor must hold, so the next sweep asks this relay for the \
         whole window again"
    );
}

/// Two DEPENDENT commits split across pages: the later one arrives FIRST, and
/// what the sweep does with it.
///
/// Pages descend, so a chase hands the engine a chain of commits backwards. That
/// is the ordering cost the per-page ingest pays (`fetch_and_ingest` argues why
/// it is worth paying), and nothing else drives it: every other paging test here
/// uses envelopes the pre-engine parse refuses, which can have no predecessor at
/// all.
///
/// A `kind:445`'s OUTER layer is keyed by the MLS exporter of the epoch it was
/// SENT in, so a commit authored one epoch ahead of the receiver does not reach
/// the inner MLS layer: it fails to peel, and the engine retains it
/// (`TransportDeferred`). The sweep therefore does NOT hold the cursor at it —
/// holding would freeze every client temporarily unable to decrypt.
///
/// MDK retries that row only inside an advance and schedules none for it,
/// so the predecessor landing a page later is what has to re-drive it: its epoch
/// change owes the group an advance, and the pair converges inside the sweep
/// that fetched it (C7, `docs/MDK_UPSTREAM_TRACKER.md`). The wake's own time is
/// spent when the sweep ends, so no advance of its closing hold can be what
/// converges them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_dependent_commits_split_across_pages_converge_in_the_sweep_that_fetched_them() {
    // Two events per page, so the two commits land in pages of their own below
    // two filler events.
    let relay = SeededRelay::with_cap(2).await;
    let relay_mgr = RelayManager::new();
    let fx = build_two_member_circle(vec![relay.url.clone()]).await;
    let bob_epoch_before = epoch(&fx.bob, &fx.group);

    // Alice adds Charlie and then removes him: a chain of two, dated seconds
    // apart so that which one the relay serves first is a fact about their
    // dates rather than a tie-break.
    let charlie = CircleMember::new();
    let (add, _) = fx
        .alice
        .circle
        .add_members_for_test(&fx.group, &[invitable(&charlie).await])
        .await
        .expect("alice adds charlie");
    relay.hold_only(&[]).await;
    let removed = fx
        .alice
        .circle
        .remove_members_driven(&fx.group, &[charlie.pubkey_hex()])
        .await
        .expect("alice removes charlie");
    assert_eq!(removed.status, EvolutionStatus::Confirmed, "premise");
    let remove = relay.group_messages().await.remove(0);
    let second_secs = now_secs() - 40;
    // Two filler events above both commits, so page 1 is spent on them, page 2
    // delivers the SECOND commit alone and page 3 its predecessor.
    relay
        .hold_only(&[
            dated(&add, stamp(second_secs - 1)),
            dated(&remove, stamp(second_secs)),
        ])
        .await;
    relay
        .seed(&unparseable_window(
            &hex::encode(fx.nostr_group_id),
            2,
            second_secs + 2,
        ))
        .await;

    let out = run_catchup_in_background(&fx.bob.circle, &relay_mgr, AMPLE_SECS, WINDOW_SPENT).await;

    assert_eq!(out.circles_swept, 1);
    assert_eq!(
        out.events_rejected_pre_auth, 2,
        "precondition: both fillers must have been retrieved, or the commits \
         were never split across pages and nothing below is about ordering"
    );
    assert_eq!(
        out.events_applied, 2,
        "precondition: both commits reached the engine and got a verdict from it"
    );
    assert_eq!(
        epoch(&fx.bob, &fx.group),
        bob_epoch_before + 2,
        "the later commit cannot peel on arrival — its outer layer is keyed by \
         an epoch Bob had not reached — so the predecessor's epoch change a page \
         later must re-drive it inside this sweep"
    );
    assert!(
        !roster(&fx.bob, &fx.group).contains(&charlie.pubkey_hex()),
        "which is visible in the roster: the removal has taken effect"
    );
    assert_eq!(
        out.events_deferred, 0,
        "and it is NOT a deferral: the sweep deliberately does not hold the \
         cursor at an envelope the engine retains"
    );
    assert_eq!(
        out.windows_truncated, 0,
        "the chase itself finished, so the out-of-order delivery cost the window \
         nothing"
    );
    assert!(
        fx.bob_cursor().is_some_and(|ms| ms > second_secs * 1000),
        "so the cursor passes both commits, both of them applied",
    );
}

/// A relay the FIRST page could not REACH must not freeze the window when a
/// later page reaches it.
///
/// This is the complement of
/// `a_relay_that_answers_only_a_later_page_cannot_complete_the_window`, and what
/// separates them is whether the relay was ASKED. A relay that answered "nothing
/// in this range" about the whole window and then speaks about a narrower one
/// has contradicted itself, and must not help call the window complete. A relay
/// the fetch never got a socket to answered nothing about anything: it is the
/// unreachable relay `cursor_advance_ms` deliberately advances past, and reading
/// its later answer as a contradiction turns one slow connect into a frozen
/// circle.
///
/// That needs no attacker and no exotic relay. `fetch_events_per_relay` reports
/// a handshake that did not complete inside its connection timeout exactly like
/// an empty answer — `responded == false`, no events — and the background wake
/// builds a FRESH relay pool every time it runs, so page 1 is always that pool's
/// first connect to a relay and page 2 is a retry. A relay whose first connect
/// reliably needs longer than the timeout (a cold DNS lookup, a radio still
/// leaving idle) is then silent on page 1 and speaks on page 2 on EVERY wake:
/// the window never completes, the cursor never advances, and the backlog grows
/// unfinishable — a self-inflicted outage, permanent, and nobody's doing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_relay_unreachable_for_the_first_page_does_not_freeze_the_window() {
    let relay = SeededRelay::run().await;
    // The SAME relay behind a cold front door, so the two entries hold the same
    // events and the only difference between them is that one missed page 1.
    let cold = ColdFirstConnect::in_front_of(&relay.url).await;
    let relay_mgr = RelayManager::new();
    let fx = build_two_member_circle(vec![relay.url.clone(), cold.url.clone()]).await;

    // Dated a minute back so the first round has somewhere to descend TO: a
    // window whose whole content sits in the sweep's opening second cannot be
    // completed by any relay (see the module docs' paging section), which would
    // make the assertions below unreachable for a reason this test is not about.
    let newest_secs = now_secs() - 60;
    let window = unparseable_window(&hex::encode(fx.nostr_group_id), 3, newest_secs);
    relay.seed(&window).await;

    let out = sweep_over(&fx.alice, &relay_mgr).await;

    assert_eq!(
        out.relay_errors, 1,
        "precondition: exactly one fetch must have gone unanswered — the cold \
         relay's FIRST page — or this test is not driving the sequence it \
         describes"
    );
    assert_eq!(
        out.events_rejected_pre_auth,
        window.len(),
        "precondition: the window itself must have been retrieved in full, so \
         nothing below is explained by an empty fetch"
    );
    assert_eq!(
        out.windows_truncated, 0,
        "a relay that could not be REACHED for the opening page has said nothing \
         to contradict; the window it never entered must still be able to \
         complete"
    );
    assert!(
        fx.alice_cursor()
            .is_some_and(|cursor| cursor > newest_secs * 1000),
        "and the cursor must advance past the window it did retrieve — holding \
         here would repeat on every wake, because every wake's first page is a \
         cold connect; got {:?}",
        fx.alice_cursor(),
    );
}

/// A chase that spends the whole wake budget must still APPLY the pages it
/// managed to fetch.
///
/// The deadline is the real bound on a long chase (eight sequential rounds do
/// not fit a 20–25 s wake), so a badly backlogged circle routinely runs out of
/// time mid-chase. Fetching every page before ingesting any turns that into a
/// livelock: the deadline lands during the chase, the ingest loop then defers
/// every fetched event without touching one of them, and the next wake — with
/// the cursor untouched and the same backlog waiting — repeats it. The circle
/// never converges, so a stranded commit stays stranded however many wakes go by.
///
/// The relay serves the first page and never answers the second, so the
/// budget runs out mid-chase on any machine.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chase_that_spends_the_wake_budget_still_applies_what_it_fetched() {
    let newest_secs = now_secs() - 60;
    let (_never, unanswered) = watch::channel(false);
    let serve_above = stamp(newest_secs);
    let relay = SeededRelay::judging(move |query| {
        if query.until.is_some_and(|until| until < serve_above) {
            Admits::Once(unanswered.clone())
        } else {
            Admits::Serve
        }
    })
    .await;
    let relay_mgr = RelayManager::new();
    let fx = build_two_member_circle(vec![relay.url.clone()]).await;

    let backlog = 5 * PAGE_LIMIT;
    let window = unparseable_window(&hex::encode(fx.nostr_group_id), backlog, newest_secs);
    relay.seed(&window).await;

    let out = run_catchup_in_background(&fx.alice.circle, &relay_mgr, 3, MAY_NOT_SEND).await;

    assert!(
        out.deadline_hit,
        "precondition: the wake budget must really have run out mid-chase"
    );
    // Deliberately "> 0" and not a page count. What the livelock was is
    // "applied NOTHING", and this counter can only be reached by an event that
    // really went through the sweep's ingest. A floor of one whole page would
    // instead be asserting that this machine can ingest 500 events inside the
    // budget the fetch left over.
    assert!(
        out.events_rejected_pre_auth > 0,
        "a sweep that spent its budget fetching must still have ingested what it \
         fetched — applying nothing at all means the next wake starts exactly \
         here and the circle never converges"
    );
    assert!(
        out.events_rejected_pre_auth < backlog,
        "precondition: the chase must really have been cut short, or this proves \
         nothing about a deadline landing mid-chase"
    );
    assert_eq!(
        out.windows_truncated, 1,
        "the window is still incomplete, so progress on the ingest side must not \
         have bought it a cursor advance"
    );
    assert_eq!(fx.alice_cursor(), None, "and the cursor holds");
}

/// A sweep whose OPENING fetch outlives the entire wake budget still applies one
/// event.
///
/// The test above places the deadline mid-chase. Starve the budget further — a
/// loaded phone, a slow relay — and the opening fetch alone spends the whole
/// wake. The ingest loop then reaches its very first event already out of time;
/// were it to defer the page it just paid for, the next wake would re-fetch the
/// same page and repeat it, so the circle would never converge however many
/// wakes pass.
///
/// The relay answers the page only once the budget, counted from its own
/// receipt of the REQ, is over: the sweep's deadline was set before it sent
/// that REQ, so it has passed on any machine.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fetch_that_outlives_the_whole_budget_still_applies_one_event() {
    const BUDGET_SECS: u64 = 1;
    let relay = SeededRelay::judging(|_| Admits::OnceIn(Duration::from_secs(BUDGET_SECS))).await;
    let relay_mgr = RelayManager::new();
    let fx = build_two_member_circle(vec![relay.url.clone()]).await;

    let backlog = 4;
    let window = unparseable_window(&hex::encode(fx.nostr_group_id), backlog, now_secs() - 60);
    relay.seed(&window).await;

    let out =
        run_catchup_in_background(&fx.alice.circle, &relay_mgr, BUDGET_SECS, MAY_NOT_SEND).await;

    assert!(
        out.deadline_hit,
        "precondition: the budget must really have expired during the fetch"
    );
    assert_eq!(
        out.events_rejected_pre_auth, 1,
        "the sweep spent its whole budget fetching this page, so it must apply \
         one of it — applying none leaves the next wake starting exactly here, \
         re-fetching exactly this, forever"
    );
    assert_eq!(
        out.events_deferred,
        backlog - 1,
        "and exactly one: the floor redeems the fetch, it does not license \
         ingesting the rest of the page past the deadline"
    );
    assert_eq!(
        fx.alice_cursor(),
        None,
        "the tail it did NOT reach still holds the advance"
    );
}

/// A genuine peer location that lands in a LATER page is still applied, still
/// persisted, and still leaves a completed window behind it.
///
/// Every other paging test here is built from envelopes the pre-engine parse
/// refuses, which isolates the paging rule but never puts a real MLS message
/// through a chase. Two things need it. The chase now feeds the engine page by
/// page, newest page first, so a genuine event in the OLDEST page is delivered
/// after events that are newer than it — the ordering cost of ingesting as we go
/// rather than banking the whole union. And a relay serving two events at a time
/// is the clamped shape that a size-driven chase never chases at all: it hands
/// back the newest two, looks drained, and the location three pages down is
/// never fetched by this or any later sweep.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_genuine_location_in_a_later_page_is_still_applied_and_persisted() {
    // Two events per page, so four events make a four-round chase — no
    // 500-event seeding needed to reach one.
    let relay = SeededRelay::with_cap(2).await;
    let fx = build_two_member_circle(vec![relay.url.clone()]).await;

    // Three unparseable events, one per second, all NEWER than the location, so
    // the location is the OLDEST thing in the window and the chase reaches it
    // only on its third page.
    let loc_secs = now_secs() - 60;
    let newest_junk = loc_secs + 3;
    relay
        .hold_only(&[fix_at(&fx, &fx.bob, 48.858_37, 2.294_481, loc_secs).await])
        .await;
    relay
        .seed(&unparseable_window(
            &hex::encode(fx.nostr_group_id),
            3,
            newest_junk,
        ))
        .await;

    let out = sweep(&fx.alice).await;

    assert_eq!(
        out.events_applied, 1,
        "the genuine location must reach the engine even though three newer \
         events were handed over before it"
    );
    assert_eq!(
        out.events_rejected_pre_auth, 3,
        "precondition: all three newer events must have been retrieved too, or \
         the location was not in a later page at all"
    );
    assert_eq!(out.events_deferred, 0);
    assert_eq!(
        out.windows_truncated, 0,
        "and the chase finished, so the out-of-order delivery cost the window \
         nothing"
    );

    let rows = fx.alice_peer_locations();
    assert_eq!(rows.len(), 1, "exactly one peer row");
    assert!(rows[0].sender_pubkey == fx.bob.pubkey_hex(), "bob's");
    assert!((rows[0].latitude - 48.858_37).abs() < 1e-9);
    assert!((rows[0].longitude - 2.294_481).abs() < 1e-9);

    assert!(
        fx.alice_cursor()
            .is_some_and(|cursor| cursor > newest_junk * 1000),
        "and the completed window advances past everything it retrieved",
    );
}

// ─────────────────────────────────────────────────────────────────────────────
// Resuming the descent across sweeps (Security Rule 12)
//
// The page budget bounds one sweep's chase, so a circle holding more backlog
// than that budget can retrieve has an oldest tail that a sweep restarting at
// the newest end would fetch on no wake at all. Nothing is dropped — the cursor
// holds — but nothing reaches it either, and the circle quietly stops
// converging. A halted chase therefore persists the `until` it stopped at, and
// the next sweep spends a SECOND pass resuming there.
//
// These drive the real `sweep` over successive sweeps: the
// backlog is walked down to its oldest event, the same backlog with the floor
// thrown away never is, and a relay serving forged timestamps cannot move the
// floor out of the band this device asked in.
// ─────────────────────────────────────────────────────────────────────────────

/// A sweep count no scenario below needs, so exhausting it is a failure rather
/// than a shrug. The deepest descent here finishes in three.
const MAX_SWEEPS: usize = 8;

/// A backlog `span` seconds deep holding TWO events per second, all strictly
/// newer than `oldest_secs` and none of them newer than `oldest_secs + span`.
///
/// Two per second rather than one: the chase descends by SECONDS, not by
/// events, so the same page budget binds over half the span.
fn packed_window(h: &str, span: usize, oldest_secs: i64) -> Vec<Event> {
    stacked_window(
        h,
        span,
        2,
        oldest_secs + i64::try_from(span).expect("span fits i64"),
    )
}

/// A circle whose relay holds a backlog deeper than one sweep's page budget,
/// with the PEER'S LOCATION as its oldest event.
///
/// "Reached" is then not a counter: it is the peer's decrypted coordinates
/// appearing in Alice's store, which can only happen once a sweep has paged all
/// the way down to it. The relay clamps every `limit` to four, so the budget
/// binds over a few seconds of history.
struct BackloggedCircle {
    _relay: SeededRelay,
    relay_mgr: RelayManager,
    fx: TwoMemberCircle,
    /// The newest second the backlog occupies, already in the past.
    newest_secs: i64,
}

impl BackloggedCircle {
    async fn build() -> Self {
        let relay = SeededRelay::with_cap(4).await.without_negentropy().await;
        let fx = build_two_member_circle(vec![relay.url.clone()]).await;
        let loc_secs = now_secs() - 60;
        let span = 15;
        relay
            .hold_only(&[fix_at(&fx, &fx.bob, -33.856_78, 151.215_28, loc_secs).await])
            .await;
        relay
            .seed(&packed_window(
                &hex::encode(fx.nostr_group_id),
                span,
                loc_secs,
            ))
            .await;
        Self {
            _relay: relay,
            relay_mgr: RelayManager::new(),
            fx,
            newest_secs: loc_secs + i64::try_from(span).expect("span fits i64"),
        }
    }
}

/// A window bigger than one sweep can retrieve is walked DOWN to its oldest
/// event over successive sweeps.
///
/// The stall this closes: every sweep restarted the chase at the newest end of
/// the same `since`, so the newest pages were fetched over and over while the
/// oldest tail was fetched by nobody. The cursor correctly refused to advance
/// over it, which is what kept it reachable — and also what kept the window from
/// ever shrinking, so the circle stopped converging without a single error.
///
/// Bob's location is the OLDEST thing in the window, under a backlog deeper than
/// one sweep's page budget. So "reached" is not a counter here: it is the peer's
/// decrypted coordinates appearing in Alice's store, which can only happen once
/// a sweep has actually paged all the way down to it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_backlog_bigger_than_one_sweep_is_walked_down_to_its_oldest_event() {
    let backlogged = BackloggedCircle::build().await;
    let (fx, relay_mgr, newest_secs) = (
        &backlogged.fx,
        &backlogged.relay_mgr,
        backlogged.newest_secs,
    );

    let mut floors: Vec<i64> = Vec::new();
    let mut reached_on: Option<usize> = None;
    let mut finished_at: Option<i64> = None;
    for sweep in 1..=MAX_SWEEPS {
        let resumed_at = fx.alice_floor();
        sweep_over(&fx.alice, relay_mgr).await;
        if reached_on.is_none() && !fx.alice_peer_locations().is_empty() {
            reached_on = Some(sweep);
        }
        if let Some(floor) = fx.alice_floor() {
            floors.push(floor);
        } else {
            // No floor left: this sweep's descent reached the bottom of the band
            // it resumed into, which is the only thing that clears one.
            finished_at = resumed_at;
            break;
        }
    }

    let reached_on = reached_on.unwrap_or_else(|| {
        panic!(
            "the oldest event must be reached: {MAX_SWEEPS} sweeps left it \
             unfetched, which is the descent never resuming"
        )
    });
    assert!(
        reached_on > 1,
        "precondition: one sweep's budget must NOT be enough for this backlog, \
         or the resumption is doing no work and every assertion here is vacuous"
    );
    assert!(
        floors.windows(2).all(|pair| pair[1] < pair[0]),
        "each sweep must resume BELOW where the last one stopped — a floor that \
         does not descend is a circle re-fetching the same band forever; got \
         {floors:?}"
    );

    let rows = fx.alice_peer_locations();
    assert_eq!(rows.len(), 1, "exactly one peer row");
    assert!(rows[0].sender_pubkey == fx.bob.pubkey_hex(), "bob's");
    assert!((rows[0].latitude - -33.856_78).abs() < 1e-9);
    assert!((rows[0].longitude - 151.215_28).abs() < 1e-9);

    // And the sweep that finished a descent claimed ONLY the band it drained. A
    // resumed pass covers `[since, floor]`, not the whole window, so the cursor
    // may not land on the sweep's own open time: everything above the floor
    // still has to be asked for again. Landing there instead would step over
    // whatever the top-down pass ran out of budget before reaching.
    let resumed_at = finished_at.expect("a descent that reached the bottom");
    let cursor = fx
        .alice_cursor()
        .expect("a drained band advances the cursor");
    assert!(
        cursor <= resumed_at * 1000,
        "the advance must not exceed the band the pass resumed into \
         ({resumed_at} s); got {cursor} ms",
    );
    assert!(
        resumed_at < newest_secs,
        "precondition: that band really is a strict subset of the window, so \
         the bound above is a restriction and not a tautology"
    );

    // ...AND THE CIRCLE THEN CATCHES UP. Reaching the oldest event is only half
    // the promise: a sweep that keeps re-fetching the same window for ever has
    // not caught the circle up, it has paid for it repeatedly.
    //
    // The completing descent above could claim no more than the band it resumed
    // into, which sits inside the backlog — so `since` comes back below the
    // whole of it, the next top-down pass runs out of budget in the same place,
    // and a sweep counting only what ONE pass finished has nothing left to
    // learn. That is a limit cycle, not convergence: byte-for-byte the same
    // three sweeps, for ever, with the cursor pinned where it is now.
    //
    // What breaks it is composition — a sweep's own passes retrieving a
    // contiguous band that comes down to meet the cursor covers the whole
    // window between them, even though neither did alone. The cursor then rises
    // ABOVE every event in the backlog, which no event's own timestamp could
    // ever license and the cycle can never reach.
    assert!(
        cursor <= newest_secs * 1000,
        "precondition: the descent has NOT caught the circle up yet, so the \
         convergence below is this loop's doing and not already true"
    );
    let mut caught_up = false;
    for _ in 1..=MAX_SWEEPS {
        sweep_over(&fx.alice, relay_mgr).await;
        if fx.alice_cursor().is_some_and(|ms| ms > newest_secs * 1000) {
            caught_up = true;
            break;
        }
    }
    assert!(
        caught_up,
        "the circle must converge, not cycle: {MAX_SWEEPS} further sweeps left \
         the cursor at {:?} ms, at or below the backlog's newest event \
         ({newest_secs} s), so every one of them re-fetched and re-ingested the \
         whole window for nothing",
        fx.alice_cursor()
    );
}

/// The negative control: the SAME backlog, with the resume point thrown away
/// between sweeps, is never reached however many sweeps run.
///
/// Without this, the test above would pass for an implementation that simply got
/// lucky with budgets — it pins that the persisted resume point is what does the
/// work, and it is the stall itself, stated as a failing behaviour.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_same_backlog_is_never_reached_when_the_resume_point_is_discarded() {
    let backlogged = BackloggedCircle::build().await;
    let (fx, relay_mgr) = (&backlogged.fx, &backlogged.relay_mgr);

    for _ in 0..MAX_SWEEPS {
        sweep_over(&fx.alice, relay_mgr).await;
        fx.alice
            .circle
            .clear_backfill_floor(&fx.cursor_stream())
            .expect("discard the resume point");
    }

    assert!(
        fx.alice_peer_locations().is_empty(),
        "a sweep that always restarts at the newest end re-fetches the same top \
         of the window forever: {MAX_SWEEPS} of them must leave the oldest event \
         exactly where it was"
    );
    assert_eq!(
        fx.alice_cursor(),
        None,
        "and the cursor must hold throughout — the tail is reachable only while \
         `since` stays below it, which is what makes the stall a stall and not a \
         loss"
    );
}

/// A relay serving forged timestamps cannot move the persisted floor out of the
/// band this device asked in.
///
/// The floor is the one piece of new state that survives a sweep, so the first
/// question about it is what a remote party can do to its value. Two shapes are
/// free to any observer of the circle's PUBLIC `#h`:
///
/// * a FUTURE-dated event, which as a resume point would sit above the window and
///   strand everything under it; and
/// * an ANCIENT one padding a page, which proposes a paging boundary far below
///   where the honest relays' backlogs actually stop — and, taken as the resume
///   point, would send the next sweep straight past them.
///
/// Neither reaches the floor. Every page is bounded above by the window's own
/// open time, so the future event is never in an answer at all; and the paging
/// boundary is the MAXIMUM across contributing relays, so the honest relay's
/// bottom is what the chain descends by. The floor is then the `until` this
/// device ISSUED — always inside `[since, window open]`, never a number a relay
/// handed us.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_forged_timestamp_cannot_drag_the_backfill_floor_out_of_our_own_band() {
    let poisoned = SeededRelay::with_cap(2).await.without_negentropy().await;
    let honest = SeededRelay::with_cap(2).await.without_negentropy().await;
    let relay_mgr = RelayManager::new();
    let fx = build_two_member_circle(vec![poisoned.url.clone(), honest.url.clone()]).await;
    let h = hex::encode(fx.nostr_group_id);

    let now = now_secs();
    let newest_secs = now - 60;
    honest.seed(&unparseable_window(&h, 21, newest_secs)).await;

    // One event an hour old — inside the window, an hour below where the honest
    // relay's backlog stops — and one a day in the future.
    let ancient_secs = now - 3600;
    poisoned
        .seed(&unparseable_window(&h, 1, ancient_secs))
        .await;
    poisoned
        .seed(&unparseable_window(&h, 1, now + 86_400))
        .await;

    let first = sweep_over(&fx.alice, &relay_mgr).await;

    assert_eq!(
        first.events_rejected_pre_auth, 10,
        "precondition: exactly the honest relay's newest nine plus the ancient \
         event may come back — the future-dated one is outside the band every \
         page is bounded by, so it is never served, never ingested, and can \
         never be anything's boundary"
    );
    let floor = fx
        .alice_floor()
        .expect("a halted chase leaves a resume point");
    assert!(
        floor > ancient_secs,
        "the resume point must not be dragged to the forged bottom at \
         {ancient_secs} s: a sweep resuming there would page straight past the \
         honest relay's remaining backlog; got {floor} s"
    );
    assert!(
        floor <= newest_secs,
        "and it must sit inside the band we asked in, at or below the window's \
         newest event ({newest_secs} s); got {floor} s"
    );
    assert_eq!(
        fx.alice_cursor(),
        None,
        "precondition: this window is not finished, so nothing here is explained \
         by an advance"
    );

    // The second sweep resumes, and the forged bottom is no more able to pull the
    // floor down on a resumed pass than on the first one.
    sweep_over(&fx.alice, &relay_mgr).await;
    let resumed = fx
        .alice_floor()
        .expect("the descent is still unfinished, so it still has a resume point");
    assert!(
        resumed < floor,
        "the descent must have progressed past {floor} s; got {resumed} s"
    );
    assert!(
        resumed > ancient_secs,
        "and it must still be walking the honest relay's backlog rather than \
         having jumped to the forged bottom at {ancient_secs} s; got {resumed} s"
    );
}

/// A resume point the cursor has since risen past is not resumed into — and is
/// REPAIRED, so the backfill is not switched off for that circle for good.
///
/// Nothing exotic gets a floor into that state: live sync writes the same cursor
/// stream this sweep reads, so a foreground session can raise the cursor above a
/// floor a background wake left behind. What is left is a request ceiling BELOW
/// the band anybody will ask about again.
///
/// Resuming there would be a claim about nothing: the pass would ask
/// `[since, floor]` with the ceiling under the floor, be handed an empty answer,
/// call the chase finished and report that it drained the circle. And leaving
/// the value alone is no better — the storage write only ever LOWERS a floor, so
/// every later sweep would refuse the same stale number and this circle would
/// never resume a descent again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_resume_point_the_cursor_has_passed_is_refused_and_repaired() {
    let relay = SeededRelay::with_cap(4).await.without_negentropy().await;
    let relay_mgr = RelayManager::new();
    let fx = build_two_member_circle(vec![relay.url.clone()]).await;
    let h = hex::encode(fx.nostr_group_id);
    let stream = fx.cursor_stream();

    // A backlog no single pass can drain, so the sweep below really does halt
    // and really does have a resume point to record.
    let span = 20;
    let newest_secs = now_secs() - 5;
    relay
        .seed(&packed_window(
            &h,
            span,
            newest_secs - i64::try_from(span).expect("span fits i64"),
        ))
        .await;

    // A cursor well above the whole backlog's bottom, and a floor beneath the
    // REQ floor that cursor derives — exactly what a foreground session leaves
    // behind when it advances past a background wake's resume point.
    let cursor_secs = newest_secs - 300;
    let stale_floor = cursor_secs - 400;
    fx.alice
        .circle
        .advance_sync_cursor(&stream, cursor_secs * 1000)
        .expect("seed a cursor a live session could have written");
    fx.alice
        .circle
        .lower_backfill_floor(&stream, stale_floor)
        .expect("a resume point from an earlier, lower cursor");

    let out = sweep_over(&fx.alice, &relay_mgr).await;

    assert_eq!(
        out.windows_truncated, 1,
        "the sweep must not read a floor below its own REQ floor as a band it \
         drained: the empty answer to a request whose ceiling sits under its \
         floor says nothing about this circle at all"
    );
    let repaired = fx
        .alice_floor()
        .expect("a halted chase still leaves a resume point");
    assert!(
        repaired > stale_floor,
        "and the spent floor must be replaced rather than kept: the write can \
         only ever LOWER one, so a stale value left in place refuses every later \
         resume and disables this circle's backfill permanently; got \
         {repaired} s, still at or below the stale {stale_floor} s"
    );

    // The repair is what the next sweep needs: it resumes into the fresh point
    // and drives the descent below it, which is the behaviour the stale floor
    // had been blocking.
    sweep_over(&fx.alice, &relay_mgr).await;
    let descended = fx.alice_floor();
    assert!(
        descended.is_none_or(|f| f < repaired),
        "the descent must have resumed at {repaired} s and gone below it (or \
         reached the bottom and cleared it); got {descended:?}"
    );
}

/// A relay that CLAMPS our `limit` and holds a one-second pile-up at the chase's
/// boundary must not be able to hide everything beneath it.
///
/// The hiding place `drained` and the contribution rule between them still left
/// open, and it needs no attacker. NIP-11 `limitation.max_limit` lets a relay
/// clamp our `limit` to its own, and `limit: n` serves the NEWEST n — so a relay
/// whose cap sits at or below the number of events sharing the boundary second
/// answers the identical page every round. Every event in it is one we already
/// hold, so nothing CONTRIBUTES; the page never reaches OUR limit, so nothing
/// looks truncated either. Read as "the relays are drained", the sweep declared
/// the window COMPLETE and advanced the cursor over the entire backlog
/// underneath — the Rule-12 silent drop, with the next sweep's floor then
/// sitting above everything it lost.
///
/// Two events share the boundary second against a relay capping at two, so the
/// repeat is exact, and six more sit below where no page would ever have been
/// issued.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_clamped_pile_up_at_the_boundary_cannot_hide_the_backlog_under_it() {
    let relay = SeededRelay::with_cap(2).await.without_negentropy().await;
    let relay_mgr = RelayManager::new();
    let fx = build_two_member_circle(vec![relay.url.clone()]).await;
    let h = hex::encode(fx.nostr_group_id);

    let boundary_secs = now_secs() - 60;
    let beneath = 6;
    // Exactly the relay's cap, sharing one second: the page it serves for
    // `until = boundary` is the page it already served, to the byte.
    relay.seed(&unparseable_window(&h, 1, boundary_secs)).await;
    relay.seed(&unparseable_window(&h, 1, boundary_secs)).await;
    relay
        .seed(&unparseable_window(&h, beneath, boundary_secs - 1))
        .await;

    let out = sweep_over(&fx.alice, &relay_mgr).await;

    assert_eq!(
        out.events_rejected_pre_auth,
        2 + beneath,
        "every event beneath the pile-up must still be retrieved: a page of \
         nothing but events we already hold is a relay that is drained OR one \
         clamping at a pile-up, and the two are the same bytes — so the chase \
         has to ASK one second lower rather than assume the first"
    );
    assert_eq!(
        fx.alice_cursor(),
        None,
        "and until it has, nothing may claim the window: an advance here would \
         put the next sweep's floor above the {beneath} events below the pile-up, \
         permanently"
    );

    // The second sweep resumes below where this one ran out of budget and
    // finishes the band, which is what turns the hold above into a delay rather
    // than a stall.
    let again = sweep_over(&fx.alice, &relay_mgr).await;
    assert_eq!(again.windows_truncated, 0, "the resumed descent finished");
    assert!(
        fx.alice_cursor().is_some(),
        "so the circle converges instead of holding forever"
    );
}

// ============================================================================
// C7 — a chained commit backlog (`docs/MDK_UPSTREAM_TRACKER.md` row C7)
// ============================================================================

/// Bob stranded half way through a chain of two commits of Alice's
/// ([`strand`]) and his process started again, over a relay that holds
/// nothing. The epoch he began at.
///
/// Every sweep below is a wake's whose own time is spent when it ends, so an
/// advance is the sweep's, never one of its closing hold's.
async fn strand_bob_across_a_restart(
    fx: TwoMemberCircle,
    home: &SeededRelay,
    beside: &SeededRelay,
) -> (TwoMemberCircle, u64) {
    let mut chain = Vec::new();
    for relays in [
        vec![home.url.clone(), beside.url.clone()],
        vec![home.url.clone()],
    ] {
        chain.push(
            fx.alice
                .circle
                .update_relays_for_test(&fx.group, &relays)
                .await
                .expect("alice makes a relay-list commit"),
        );
    }
    let chain = <[Event; 2]>::try_from(chain).expect("two commits");
    let n = strand(&fx.bob, &fx.group, &chain).await;
    home.hold_only(&[]).await;
    beside.hold_only(&[]).await;
    let bob = fx.bob.reopen();
    assert_eq!(
        epoch(&bob, &fx.group),
        n + 1,
        "precondition: opening the session drains nothing by itself"
    );
    (TwoMemberCircle { bob, ..fx }, n)
}

async fn sweep_out_of_window(member: &CircleMember, budget_secs: u64) -> CatchupOutcome {
    run_catchup_in_background(
        &member.circle,
        &RelayManager::new(),
        budget_secs,
        WINDOW_SPENT,
    )
    .await
}

/// The first sweep of a freshly opened session drains a row an earlier process
/// retained, over a relay holding nothing. (The epoch-change edge is pinned by
/// `two_dependent_commits_split_across_pages_converge_in_the_sweep_that_fetched_them`.)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_first_sweep_of_a_session_drains_a_backlog_an_earlier_process_retained() {
    let (relay, beside) = (SeededRelay::run().await, SeededRelay::run().await);
    let fx = build_two_member_circle(vec![relay.url.clone()]).await;
    let (fx, n) = strand_bob_across_a_restart(fx, &relay, &beside).await;

    let out = sweep_out_of_window(&fx.bob, AMPLE_SECS).await;

    assert_eq!(
        (out.events_applied, out.events_deferred),
        (0, 0),
        "precondition: the relay holds nothing, so no inbound event moved Bob"
    );
    assert_eq!(
        epoch(&fx.bob, &fx.group),
        n + 2,
        "the session's first sweep must advance every circle the engine named"
    );
}

/// A sweep whose deadline has already passed advances nothing — a short wake
/// budget is never spent on the open-time advance before any circle is swept —
/// and hands the advance back, so the next sweep in the session still owes it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sweep_out_of_budget_hands_the_open_advance_back() {
    let (relay, beside) = (SeededRelay::run().await, SeededRelay::run().await);
    let fx = build_two_member_circle(vec![relay.url.clone()]).await;
    let (fx, n) = strand_bob_across_a_restart(fx, &relay, &beside).await;

    let spent = sweep_out_of_window(&fx.bob, 0).await;
    assert!(spent.deadline_hit, "precondition: the budget was spent");
    assert_eq!(
        epoch(&fx.bob, &fx.group),
        n + 1,
        "a sweep with no budget left must not advance anything"
    );

    let _ = sweep_out_of_window(&fx.bob, AMPLE_SECS).await;
    assert_eq!(
        epoch(&fx.bob, &fx.group),
        n + 2,
        "and the next sweep must still owe, and run, the open-time advance"
    );
}

/// An advance is owed once per naming: a sweep drains what the engine named,
/// and the sweep after it advances nothing nobody has named since — which is
/// what keeps a quiet circle's cost to nothing per sweep.
///
/// An advance of the second sweep would show: Bob is given a commit whose
/// window has passed, which the next advance, whoever makes it, applies.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_open_advance_runs_once_per_session() {
    let (relay, beside) = (SeededRelay::run().await, SeededRelay::run().await);
    let fx = build_two_member_circle(vec![relay.url.clone()]).await;
    let (fx, n) = strand_bob_across_a_restart(fx, &relay, &beside).await;
    let _ = sweep_out_of_window(&fx.bob, AMPLE_SECS).await;
    assert_eq!(
        epoch(&fx.bob, &fx.group),
        n + 2,
        "premise: the first sweep drained what the engine named"
    );
    let bait = fx.commit_at(now_secs()).await;
    let _ = fx
        .bob
        .circle
        .ingest_for_test(&bait)
        .await
        .expect("the engine takes the commit");
    fx.bob.clocks.pass_the_window();
    let _ = fx.bob.circle.receive_state().take_owed_advance();

    let _ = sweep_out_of_window(&fx.bob, AMPLE_SECS).await;

    assert_eq!(
        epoch(&fx.bob, &fx.group),
        n + 2,
        "a sweep advanced a circle nobody had named since the last one drained it",
    );
    resolve(&fx.bob, &fx.group).await;
    assert_eq!(
        epoch(&fx.bob, &fx.group),
        n + 3,
        "premise: an advance would have shown"
    );
}

/// The sweep a wake runs applies the commit and sends nothing of its own: a
/// proposal no relay was sent waits for a hold that may send one. The leave is
/// not lost by it: the first full drive once the send the wake declined is due
/// again sends the leave for the epoch the circle is at.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_wake_sweep_leaves_the_leave_for_the_first_full_advance() {
    let relay = SeededRelay::run().await;
    let fx = build_two_member_circle(vec![relay.url.clone()]).await;
    let _superseded = bob_leaves(&fx).await;
    let commit = fx.commit_at(now_secs() - 30).await;
    relay.hold_only(std::slice::from_ref(&commit)).await;
    let before = epoch(&fx.bob, &fx.group);

    let _ = sweep(&fx.bob).await;

    assert_eq!(
        epoch(&fx.bob, &fx.group),
        before + 1,
        "premise: the sweep applied the commit",
    );
    assert!(
        relay.group_messages().await == [commit.clone()],
        "the wake's sweep published something of its own",
    );

    fx.bob.clocks.advance(PAST_THE_WAIT);
    let _ = drives(&fx.bob).await;
    let mut sent = relay.group_messages().await;
    sent.retain(|event| event.id != commit.id);
    assert_eq!(
        sent.len(),
        1,
        "the leave the wake's sweep did not send was lost: the first full advance \
         sent none",
    );
    assert!(
        is_bobs_leave(&fx, &sent[0]).await,
        "what the first full advance sent is not the leave",
    );
}

/// Whether Alice's engine reads `event` as a member's leave: it owes that
/// member's eviction once it has taken it in.
async fn is_bobs_leave(fx: &TwoMemberCircle, event: &Event) -> bool {
    assert!(
        eviction_due_in(&fx.alice, &fx.group).await.is_none(),
        "premise: no leave has reached alice"
    );
    let _ = fx
        .alice
        .circle
        .ingest_for_test(event)
        .await
        .expect("alice takes the proposal");
    eviction_due_in(&fx.alice, &fx.group).await.is_some()
}

/// A relay can answer a circle's catch-up page with anything: here, a
/// gift-wrapped Welcome to a group a stranger made with Bob's public
/// `KeyPackage`, which Bob never accepted. The page is ingested, but the screen
/// refuses everything that is not group traffic before the engine sees it — so
/// Bob joins nothing, gains no circle that would be sent his location, and owes
/// nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_welcome_a_relay_slips_into_a_catchup_page_joins_nothing() {
    let relay = SeededRelay::run().await;
    let slipped = Injected::default();
    let hostile =
        TamperedRelay::in_front_of(&relay.url, Tamper::InjectBeforeEose(Arc::clone(&slipped)))
            .await;
    let fx = build_two_member_circle(vec![hostile.url.clone()]).await;

    let mallory = CircleMember::new();
    let lure = mallory
        .circle
        .create_circle(
            &mallory.keys,
            vec![invitable(&fx.bob).await],
            &CircleConfig::new("Lure").with_relays([relay.url.clone()]),
        )
        .await
        .expect("a stranger founds a group with bob in it");
    *slipped.lock().expect("the injected event") = Some(lure.welcome_events[0].event.as_json());

    let _ = sweep(&fx.bob).await;

    assert!(
        slipped.lock().expect("the injected event").is_none(),
        "anti-vacuity: the Welcome reached bob in a catch-up page"
    );
    let lure_group = &lure.circle.mls_group_id;
    assert!(
        fx.bob.host().view(lure_group).is_none(),
        "the engine never saw the Welcome, so bob joined nothing"
    );
    assert!(fx
        .bob
        .circle
        .get_circle(lure_group)
        .expect("the store is read")
        .is_none());
    let bob = fx.bob.closed();
    assert!(
        closed_store(&bob)
            .list_pending_application_events()
            .expect("the store is read")
            .is_empty(),
        "bob's session was left owing something for it"
    );
}

/// The MLS store of a member whose process ended.
fn closed_store(member: &helpers::ClosedMember) -> storage_sqlite::SqliteAccountStorage {
    let (db, key) = mls_db(member.dir.path());
    haven_core::sqlcipher_init::ensure().expect("SQLite initialises");
    storage_sqlite::SqliteAccountStorage::open_encrypted_with_options(
        db,
        &key,
        haven_core::nostr::mls::StorageConfig::test_storage_options(),
    )
    .expect("the closed store opens")
}

// ── The sweep that drives ────────────────────────────────────────────────────
//
// The foreground sweep stages what it surfaces under durable records and the
// session's own transport sends them, to relays that tell what they were
// handed. What a relay's wait is measured on is the sweeping member's clock.

/// Longer than any relay's wait after the first few calls that went
/// unanswered.
const PAST_THE_WAIT: Duration = Duration::from_mins(5);

/// The records `member` keeps for the circle of what it still sends.
async fn records_of(member: &CircleMember, group: &GroupId) -> Vec<FanoutRead> {
    member
        .circle
        .stored_reads_for_test(group, &[])
        .await
        .expect("the store is read")
        .fanouts
}

/// The circle on one relay that serves what it keeps and answers as told.
async fn circle_on_a_telling_relay() -> (Relay, TwoMemberCircle) {
    let relay = Relay::start().await;
    relay.behind.serve_kept();
    let fx = build_two_member_circle(vec![relay.url().to_owned()]).await;
    (relay, fx)
}

/// Has `relay` keep `event`, as if its sender had just published it.
async fn keeps(relay: &Relay, event: &Event) {
    relay.answers(Answer::Accepted);
    RelayManager::new()
        .publish_event(event, &[relay.url().to_owned()])
        .await
        .expect("the relay takes it");
    let _ = relay.taken();
}

/// The one event `relay` was handed since it was last asked, however often.
fn the_one_handed(relay: &Relay) -> Event {
    let handed = relay.taken();
    let first = handed.first().expect("the relay was handed an event");
    assert!(
        handed.iter().all(|event| event == first),
        "the relay was handed more than one event"
    );
    first.clone()
}

/// Whether the relay layer refuses `event` as one a record owns.
async fn only_the_record_sends(event: &Event, relay: &Relay) -> bool {
    matches!(
        RelayManager::new()
            .publish_event(event, &[relay.url().to_owned()])
            .await,
        Err(RelayError::FanoutOwned)
    )
}

/// An owed removal is published from the sweep that surfaces it, and
/// survives a kill there. The eviction of a member who left is recorded as a
/// durable fanout in the hold that stages it and sent by the runtime: a
/// relay that never answers leaves it staged and awaiting — never applied,
/// never rolled back — and the next session's sweep sends the same bytes
/// again. While the record stands, no other publisher of this device will
/// send that event.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_removal_owed_after_a_departure_is_published_promptly_from_catchup() {
    let (relay, fx) = circle_on_a_telling_relay().await;
    let (bob_hex, group) = (fx.bob.pubkey_hex(), fx.group.clone());
    let epoch_before = epoch(&fx.alice, &group);
    let proposal = bob_leaves(&fx).await;
    keeps(&relay, &proposal).await;

    relay.answers(Answer::HangUp);
    let _ = foreground_through_a_departure(&fx.alice, &fx.group).await;

    let eviction = the_one_handed(&relay);
    assert!(eviction.id != proposal.id, "premise: it is alice's own");
    let records = records_of(&fx.alice, &group).await;
    assert!(
        records.len() == 1
            && records[0].event == eviction
            && records[0].standing == FanoutStanding::Pending
            && records[0].relays == [(relay.url().to_owned(), false)],
        "the eviction has exactly one record, for its one relay",
    );
    assert!(
        staged(&fx.alice, &group).await.is_some(),
        "an unanswered eviction was applied or rolled back",
    );
    assert!(
        only_the_record_sends(&eviction, &relay).await && relay.taken().is_empty(),
        "another publisher of this device sent the recorded eviction",
    );

    // Killed before any relay answered. The next session resumes the record.
    let alice = fx.alice.reopen();
    alice.clocks.advance(PAST_THE_WAIT);
    relay.answers(Answer::Accepted);
    let out = foreground(&alice).await;

    assert!(
        relay.taken() == [eviction],
        "the resumed record did not send the same bytes, once",
    );
    assert!(!roster(&alice, &group).contains(&bob_hex));
    assert_eq!(epoch(&alice, &group), epoch_before + 1);
    assert!(
        staged(&alice, &group).await.is_none() && !out.drive_errored,
        "an eviction its one relay acknowledged left an obligation behind"
    );
}

/// The foreground sweep's eviction is sent through the session's own
/// transport to the circle's relay, applied on that relay's acknowledgement,
/// and is on the relay afterwards for the rest of the circle to read: a
/// member who stayed applies it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_foreground_sweep_sends_an_owed_removal_through_the_apps_own_transport() {
    let relay = SeededRelay::run().await;
    let fx = build_two_member_circle(vec![relay.url.clone()]).await;
    let carol = CircleMember::running();
    joins_the_circle(&fx, &carol).await;
    let proposal = bob_leaves(&fx).await;
    relay.hold_only(std::slice::from_ref(&proposal)).await;

    let out = foreground_through_a_departure(&fx.alice, &fx.group).await;

    assert!(
        !roster(&fx.alice, &fx.group).contains(&fx.bob.pubkey_hex()),
        "the member who left is still in the circle after a foreground sweep",
    );
    assert!(
        staged(&fx.alice, &fx.group).await.is_none() && !out.drive_errored,
        "an eviction its one relay acknowledged left an obligation behind",
    );
    let _ = sweep(&carol).await;
    assert!(
        !roster(&carol, &fx.group).contains(&fx.bob.pubkey_hex()),
        "the eviction was applied and no member who stayed could read it on the relay",
    );
}

/// Alice invites `member`, who joins; Bob follows.
async fn joins_the_circle(fx: &TwoMemberCircle, member: &CircleMember) {
    let (commit, welcomes) = fx
        .alice
        .circle
        .add_members_for_test(&fx.group, &[invitable(member).await])
        .await
        .expect("alice invites a third member");
    joins(member, &welcomes[0]).await;
    let _ = fx
        .bob
        .circle
        .ingest_for_test(&commit)
        .await
        .expect("bob takes the commit");
    resolve(&fx.bob, &fx.group).await;
    assert_eq!(
        epoch(&fx.bob, &fx.group),
        epoch(&fx.alice, &fx.group),
        "premise: bob followed"
    );
}

/// Relay respect: the sweep calls a relay for a record only when that relay's
/// schedule says so. With nothing recorded it makes no call at all; a relay
/// that did not answer is left alone by a sweep made at once and by one
/// inside its wait, and is called once when the wait is over.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sweep_calls_a_relay_for_a_record_only_when_its_schedule_says_so() {
    let (relay, fx) = circle_on_a_telling_relay().await;
    let out = foreground(&fx.alice).await;
    assert!(
        relay.taken().is_empty() && out.retry_after_ms.is_none(),
        "a sweep with nothing recorded called a relay, or asked to be woken",
    );

    keeps(&relay, &bob_leaves(&fx).await).await;
    relay.answers(Answer::HangUp);
    let _ = foreground_through_a_departure(&fx.alice, &fx.group).await;
    let eviction = the_one_handed(&relay);
    // The wait after the first call, and twice that after the second.
    for (steps, calls) in [(0, 0), (1, 1), (0, 0), (1, 0), (1, 1)] {
        fx.alice.clocks.advance(SILENT_RESEND_BASE * steps);
        let out = foreground(&fx.alice).await;
        assert!(
            relay.taken() == vec![eviction.clone(); calls],
            "calls to the relay that the schedule did not ask for, or asked for and not made",
        );
        assert!(
            out.retry_after_ms.is_some_and(|wait| wait >= 5_000),
            "a sweep that left a record awaiting its relay gave no time to come back, \
             or one that would have its caller spin",
        );
    }
}

/// A leave the engine proposes again rides a record and is redriven. The
/// proposal is recorded in the hold that mints it, with nothing to confirm;
/// a relay that does not answer is sent the same bytes again when its wait is
/// over, and nothing more once the relay holds it. No other publisher will
/// send the recorded event.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_re_proposed_leave_rides_a_fanout_and_is_redriven() {
    let (relay, fx, leave) = a_leave_recorded_and_unanswered().await;
    let records = records_of(&fx.bob, &fx.group).await;
    assert!(
        records.len() == 1
            && records[0].event == leave
            && records[0].standing == FanoutStanding::NoChange
            && records[0].relays == [(relay.url().to_owned(), false)],
        "the leave has exactly one record, for its one relay, and nothing to confirm",
    );
    assert!(
        only_the_record_sends(&leave, &relay).await && relay.taken().is_empty(),
        "another publisher of this device sent the recorded leave",
    );
    assert!(
        is_bobs_leave(&fx, &leave).await,
        "alice's engine does not owe bob's eviction from it: it is not the leave"
    );

    // At once nothing is due; when the relay's wait is over the same bytes go
    // again, and the relay's word ends the calls.
    let _ = in_front(&fx.bob).await;
    assert!(relay.taken().is_empty(), "a call inside the relay's wait");
    relay.answers(Answer::Accepted);
    fx.bob.clocks.advance(PAST_THE_WAIT);
    let _ = in_front(&fx.bob).await;
    assert!(
        relay.taken() == [leave],
        "the relay was not sent the same bytes once its wait was over"
    );
    fx.bob.clocks.advance(PAST_THE_WAIT);
    let out = in_front(&fx.bob).await;
    assert!(
        relay.taken().is_empty() && out.retry_after_ms.is_none(),
        "a proposal its relay holds is still sent, or still asks for a wake",
    );
}

/// Bob with a leave recorded for the epoch his circle is at, sent to a relay
/// that answered nothing: what a record that is still useful looks like.
/// Returns the relay, still answering nothing, the circle, and the leave.
async fn a_leave_recorded_and_unanswered() -> (Relay, TwoMemberCircle, Event) {
    let (relay, fx) = circle_on_a_telling_relay().await;
    // Alice commits without having seen the proposal, which supersedes it.
    let superseded = bob_leaves(&fx).await;
    let commit = fx.commit_at(now_secs() - 30).await;
    keeps(&relay, &commit).await;
    relay.answers(Answer::HangUp);
    let before = epoch(&fx.bob, &fx.group);
    let _ = in_front(&fx.bob).await;
    let leave = the_one_handed(&relay);
    assert!(
        epoch(&fx.bob, &fx.group) == before + 1
            && leave.content != superseded.content
            && leave.id != commit.id,
        "premise: bob took the commit in and proposed his leave again"
    );
    (relay, fx, leave)
}

/// A device that has been removed from a circle sends nothing more to it:
/// the leave it had recorded for that circle makes no further call and its
/// record goes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_leave_recorded_for_a_circle_this_device_is_no_longer_in_is_not_sent_again() {
    let (relay, fx, leave) = a_leave_recorded_and_unanswered().await;

    // Alice takes the leave and commits the eviction; Bob learns of it.
    make_a_departure_due(&fx.alice, &fx.group, &leave).await;
    relay.answers(Answer::Accepted);
    let _ = drives(&fx.alice).await;
    let eviction = the_one_handed(&relay);
    relay.answers(Answer::HangUp);
    let _ = fx.bob.circle.ingest_for_test(&eviction).await;
    resolve(&fx.bob, &fx.group).await;
    assert!(
        fx.bob
            .host()
            .read_groups(|groups| groups.recovery(&fx.group))
            .is_none_or(|recovery| recovery.removed),
        "premise: bob's copy of the circle is no longer live",
    );

    sends_nothing_once_the_wait_is_over(&relay, &fx.bob).await;
}

/// `member` is driven past its relay's wait as a wake drives it and as the app
/// in front does, and `relay` is handed nothing by either.
async fn sends_nothing_once_the_wait_is_over(relay: &Relay, member: &CircleMember) {
    member.clocks.advance(PAST_THE_WAIT);
    assert!(!finishes(member).await.errored);
    member.clocks.advance(PAST_THE_WAIT);
    let _ = drives(member).await;
    assert!(
        relay.taken().is_empty(),
        "a device that is no longer in a circle sent its leave to that circle's relay again",
    );
}

/// The same when the copy is marked removed and nothing else says so: the
/// circle is still at the epoch the leave was proposed for. Written into the
/// closed store as the engine writes it when a removal is realized.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_leave_recorded_for_a_copy_marked_removed_is_not_sent_again_at_its_own_epoch() {
    let (relay, fx, leave) = a_leave_recorded_and_unanswered().await;
    let bob = fx.bob.closed();
    {
        let store = closed_store(&bob);
        let mut copy = store.get_group(&fx.group).expect("bob's copy");
        copy.removed = true;
        store
            .put_group_keeping_roster(&copy)
            .expect("marked removed");
    }
    let bob = bob.opened();
    assert!(
        records_of(&bob, &fx.group)
            .await
            .iter()
            .any(|record| record.event.id == leave.id),
        "premise: the leave is still recorded"
    );

    sends_nothing_once_the_wait_is_over(&relay, &bob).await;
}

/// A leave is proposed for one epoch. Once its circle has left that epoch no
/// member there can use it, and the leave is proposed again for the epoch the
/// circle is at: the earlier one's record makes no further call — a relay
/// that answers nothing is not shown the leaver's address again for it — and
/// goes, whether a wake that may send nothing new comes first or the app in
/// front.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_leave_proposed_for_an_epoch_its_circle_has_left_is_not_sent_again() {
    let (relay, fx, leave) = a_leave_recorded_and_unanswered().await;

    // Alice commits again, and Bob takes it on a plane that proposes nothing.
    let before = epoch(&fx.bob, &fx.group);
    let next = fx.commit_at(now_secs() - 20).await;
    let _ = takes_in(&fx.bob, &fx.group, std::slice::from_ref(&next)).await;
    resolve(&fx.bob, &fx.group).await;
    assert!(
        epoch(&fx.bob, &fx.group) == before + 1 && relay.taken().is_empty(),
        "premise: bob followed alice, and sent nothing inside the relay's wait",
    );

    // The relay's wait is over: a record still useful would be sent now.
    fx.bob.clocks.advance(PAST_THE_WAIT);
    assert!(!finishes(&fx.bob).await.errored);
    assert!(
        relay.taken().is_empty(),
        "a leave for an epoch its circle had left was sent again",
    );

    fx.bob.clocks.advance(PAST_THE_WAIT);
    let _ = drives(&fx.bob).await;
    assert!(
        the_one_handed(&relay).id != leave.id,
        "the app in front sent the leave of an epoch its circle had left",
    );
    assert!(
        records_of(&fx.bob, &fx.group)
            .await
            .iter()
            .all(|record| record.event.id != leave.id),
        "the record of a leave for an epoch its circle had left was kept",
    );
}

/// A leave proposed again for a later epoch replaces the earlier one: the
/// newer takes its first send at once, only it is sent from then on, by one
/// call once the relay's wait is over, and the earlier one's record goes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_leave_proposed_again_replaces_the_record_of_the_earlier_one() {
    let (relay, fx, earlier) = a_leave_recorded_and_unanswered().await;

    // Alice commits again; the sweep in front takes it, and the engine
    // proposes Bob's leave for the new epoch.
    let before = epoch(&fx.bob, &fx.group);
    keeps(&relay, &fx.commit_at(now_secs() - 20).await).await;
    relay.answers(Answer::HangUp);
    let _ = in_front(&fx.bob).await;
    assert_eq!(
        epoch(&fx.bob, &fx.group),
        before + 1,
        "premise: bob followed"
    );
    let newer: Vec<Event> = records_of(&fx.bob, &fx.group)
        .await
        .into_iter()
        .map(|record| record.event)
        .filter(|event| event.id != earlier.id)
        .collect();
    assert!(
        newer.len() == 1 && relay.taken() == newer,
        "the leave was not recorded again once, or its first send was not the only call",
    );

    // The relay's wait is over: one call, and it carries the newer leave.
    relay.answers(Answer::Accepted);
    fx.bob.clocks.advance(PAST_THE_WAIT);
    let _ = in_front(&fx.bob).await;
    assert!(
        relay.taken() == newer,
        "the relay was not sent the newer leave, once, when its wait was over",
    );
    fx.bob.clocks.advance(PAST_THE_WAIT);
    let _ = in_front(&fx.bob).await;
    assert!(
        relay.taken().is_empty(),
        "a relay that holds the newer leave was called again",
    );
    assert!(
        records_of(&fx.bob, &fx.group)
            .await
            .iter()
            .all(|record| record.event.id != earlier.id),
        "a replaced leave's record was kept",
    );
}

/// Alice commits again on top of the leave Bob recorded, and Bob takes it in
/// on a plane that proposes nothing.
async fn the_circle_moves_on(fx: &TwoMemberCircle) {
    let before = epoch(&fx.bob, &fx.group);
    let next = fx.commit_at(now_secs() - 20).await;
    let _ = takes_in(&fx.bob, &fx.group, std::slice::from_ref(&next)).await;
    resolve(&fx.bob, &fx.group).await;
    assert_eq!(
        epoch(&fx.bob, &fx.group),
        before + 1,
        "premise: bob followed alice"
    );
}

/// A relay that took the leave changes nothing for the one that did not: once
/// the circle has left the epoch it was proposed for, the other relay is not
/// sent it — not by a wake that may send again what a relay answered before,
/// nor by the app in front, which sends the leave for the circle's epoch.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_leave_one_relay_took_is_not_sent_to_the_other_once_its_circle_has_moved_on() {
    let (takes, silent) = (Relay::start().await, Relay::start().await);
    takes.behind.serve_kept();
    let fx = build_two_member_circle(vec![takes.url().to_owned(), silent.url().to_owned()]).await;
    let _superseded = bob_leaves(&fx).await;
    keeps(&takes, &fx.commit_at(now_secs() - 30).await).await;
    for relay in [&takes, &silent] {
        relay.answers(Answer::HangUp);
    }
    let _ = in_front(&fx.bob).await;
    let leave = the_one_handed(&takes);
    assert!(
        the_one_handed(&silent) == leave,
        "premise: neither answered"
    );
    // Shut for this pass, so nothing of it is still under way to that relay.
    takes.answers(Answer::Accepted);
    silent.answers(Answer::Unreachable);
    fx.bob.clocks.advance(PAST_THE_WAIT);
    let _ = in_front(&fx.bob).await;
    assert!(
        takes.taken() == [leave.clone()]
            && matches!(
                &records_of(&fx.bob, &fx.group).await[..],
                [record] if record.event == leave
                    && record.relays.len() == 2
                    && record.relays.iter().all(|(at, took)| *took == (at == takes.url()))
            ),
        "premise: one relay took the leave, and the other is still owed it",
    );
    silent.answers(Answer::HangUp);

    the_circle_moves_on(&fx).await;
    fx.bob.clocks.advance(PAST_THE_WAIT);
    assert!(!finishes(&fx.bob).await.errored);
    assert!(
        takes.taken().is_empty() && silent.taken().is_empty(),
        "a wake that may send nothing new sent a leave for an epoch its circle had left",
    );
    assert!(
        records_of(&fx.bob, &fx.group)
            .await
            .iter()
            .all(|record| record.event.id != leave.id),
        "the record of a leave for an epoch its circle had left was kept",
    );

    silent.answers(Answer::Accepted);
    fx.bob.clocks.advance(PAST_THE_WAIT);
    let _ = drives(&fx.bob).await;
    let sent: Vec<Event> = [takes.taken(), silent.taken()].concat();
    let newer = sent.first().expect("the leave was not proposed again");
    assert!(
        sent.iter().all(|event| event == newer) && newer.id != leave.id,
        "the app in front sent the leave of an epoch its circle had left",
    );
    assert!(
        is_bobs_leave(&fx, newer).await,
        "what was sent is not the leave at the circle's epoch",
    );
}

/// Where Bob's leave stands, asked as the app in front asks it at `now_ms`.
async fn leave_status(fx: &TwoMemberCircle, now_ms: u64) -> LeaveStatus {
    fx.bob
        .circle
        .resume_leave_driven(&fx.group, now_ms, DriveHold::Foreground)
        .await
        .expect("the leave is carried on")
        .status
}

/// When the user pressed Leave, as the circle's row keeps it.
fn pressed_at_ms(fx: &TwoMemberCircle) -> u64 {
    let secs = fx
        .bob
        .circle
        .leave_intent_at(&fx.group)
        .expect("the row is read")
        .expect("the leave stands");
    u64::try_from(secs).expect("a date after 1970") * 1_000
}

/// The user's leave goes on when the record of its earlier proposal goes, and
/// ends as any leave does: pending until a relay takes the proposal for the
/// circle's epoch, proposed from then, and over when a member who stayed
/// commits it. The instant of the press stands throughout.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_leave_proposed_again_for_a_later_epoch_ends_when_a_member_commits_it() {
    let (relay, fx, leave) = a_leave_recorded_and_unanswered().await;
    let pressed = pressed_at_ms(&fx);
    assert_eq!(leave_status(&fx, pressed).await, LeaveStatus::Pending);
    the_circle_moves_on(&fx).await;
    fx.bob.clocks.advance(PAST_THE_WAIT);
    assert!(!finishes(&fx.bob).await.errored);

    // No relay has taken the leave for this epoch yet.
    fx.bob.clocks.advance(PAST_THE_WAIT);
    let _ = drives(&fx.bob).await;
    assert_eq!(leave_status(&fx, pressed).await, LeaveStatus::Pending);
    let newer = the_one_handed(&relay);
    assert!(newer.id != leave.id, "the earlier leave was sent");
    relay.answers(Answer::Accepted);
    fx.bob.clocks.advance(PAST_THE_WAIT);
    let _ = drives(&fx.bob).await;
    assert!(the_one_handed(&relay) == newer, "the leave was made again");
    assert_eq!(leave_status(&fx, pressed).await, LeaveStatus::Proposed);
    assert_eq!(pressed_at_ms(&fx), pressed, "the press was moved");

    make_a_departure_due(&fx.alice, &fx.group, &newer).await;
    let _ = drives(&fx.alice).await;
    let eviction = the_one_handed(&relay);
    let _ = fx
        .bob
        .circle
        .ingest_for_test(&eviction)
        .await
        .expect("bob takes the eviction");
    resolve(&fx.bob, &fx.group).await;
    let _ = drives(&fx.bob).await;
    assert!(
        fx.bob
            .circle
            .get_circle(&fx.group)
            .expect("the circle store is read")
            .is_none(),
        "the leave a member committed did not end",
    );
    assert!(!roster(&fx.alice, &fx.group).contains(&fx.bob.pubkey_hex()));
}

/// The day a leave is bounded to counts from the press, whatever became of
/// its records: a leave whose earlier record went is neither ended before it
/// nor held past it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_leave_whose_earlier_record_went_still_ends_a_day_after_the_press() {
    let (relay, fx, leave) = a_leave_recorded_and_unanswered().await;
    let bound = pressed_at_ms(&fx) + LEAVE_BOUND_MS;
    the_circle_moves_on(&fx).await;
    fx.bob.clocks.advance(PAST_THE_WAIT);
    assert!(!finishes(&fx.bob).await.errored);
    assert!(
        records_of(&fx.bob, &fx.group)
            .await
            .iter()
            .all(|record| record.event.id != leave.id),
        "premise: the earlier leave's record went",
    );

    fx.bob.clocks.advance(PAST_THE_WAIT);
    let _ = drives(&fx.bob).await;
    assert_eq!(
        leave_status(&fx, bound - 1_000).await,
        LeaveStatus::Pending,
        "the leave ended before its day was over",
    );
    let newer = the_one_handed(&relay);
    fx.bob.clocks.advance(PAST_THE_WAIT);
    assert_eq!(
        leave_status(&fx, bound).await,
        LeaveStatus::Completed,
        "the leave was held past its day",
    );
    assert!(
        the_one_handed(&relay) == newer && newer.id != leave.id,
        "the leave ended without its last try, or with the earlier proposal",
    );
}

/// One schedule per relay, whatever is waiting on it. A commit of one
/// circle and a leave proposed in ANOTHER both owe the same relay, which
/// answers nothing. A new event's first send waits for nothing; from then on
/// neither makes a call of its own inside the relay's wait, and when a wait is
/// over the relay gets one call, not one for each. Once the relay takes what
/// it is sent, it has both.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_proposal_and_a_commit_owing_one_relay_share_its_schedule() {
    let (relay, fx) = circle_on_a_telling_relay().await;
    let elsewhere = Relay::start().await;
    let solo = fx
        .bob
        .circle
        .create_circle(
            &fx.bob.keys,
            Vec::new(),
            &CircleConfig::new("Solo").with_relays([relay.url().to_owned()]),
        )
        .await
        .expect("a second circle on the same relay")
        .circle
        .mls_group_id;

    // The leave is superseded by a commit of alice's the relay holds.
    let _superseded = bob_leaves(&fx).await;
    keeps(&relay, &fx.commit_at(now_secs() - 30).await).await;
    // The commit: a relay change in the second circle, unanswered.
    relay.answers(Answer::HangUp);
    let change = fx
        .bob
        .circle
        .update_circle_relays_driven(&solo, &[relay.url().to_owned(), elsewhere.url().to_owned()])
        .await
        .expect("accepted");
    assert_eq!(change.status, EvolutionStatus::Unresolved);
    let commit = the_one_handed(&relay).id;

    // The leave, proposed again once the sweep has taken alice's commit in.
    let _ = in_front(&fx.bob).await;
    let [leave] = <[FanoutRead; 1]>::try_from(records_of(&fx.bob, &fx.group).await)
        .unwrap_or_else(|_| panic!("premise: the leave is recorded"));
    let leave = leave.event.id;
    assert!(
        relay.taken().iter().map(|event| event.id).eq([leave]),
        "a new event's first send waited for another event's relay, or was not the only call",
    );

    // Two calls unanswered: the relay is left alone for a minute, then for two.
    // Most of each wait brings no call, for either event.
    let wait = SILENT_RESEND_BASE * 2;
    fx.bob.clocks.advance(wait / 4);
    let _ = in_front(&fx.bob).await;
    assert!(
        relay.taken().is_empty(),
        "a call to the shared relay inside its wait"
    );
    fx.bob.clocks.advance(wait);
    let _ = in_front(&fx.bob).await;
    assert!(
        matches!(&relay.taken()[..], [one] if [commit, leave].contains(&one.id)),
        "a relay whose wait was over was not called once for the two it is owed",
    );
    fx.bob.clocks.advance(wait);
    let _ = in_front(&fx.bob).await;
    assert!(
        relay.taken().is_empty(),
        "a call to the shared relay inside its wait"
    );

    // The relay takes what it is sent: the other follows at once.
    relay.answers(Answer::Accepted);
    fx.bob.clocks.advance(wait * 2);
    let _ = in_front(&fx.bob).await;
    let taken: Vec<EventId> = relay.taken().iter().map(|event| event.id).collect();
    assert!(
        taken == [leave, commit] || taken == [commit, leave],
        "the relay was not sent both it was owed, each once, in one pass",
    );
}

// ── A circle whose routing id another client rotated ─────────────────────────

/// Every filter a relay was asked with, as JSON.
#[derive(Clone, Default)]
struct AskedFilters(Arc<Mutex<Vec<String>>>);

impl AskedFilters {
    /// A relay that tells this what it is asked.
    async fn told_by_a_relay(&self) -> SeededRelay {
        let asked = self.clone();
        SeededRelay::judging(move |query| {
            asked.filters().push(query.as_json());
            Admits::Serve
        })
        .await
    }

    fn filters(&self) -> std::sync::MutexGuard<'_, Vec<String>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn any_names(&self, routing_id: &[u8; 32]) -> bool {
        let hex = hex::encode(routing_id);
        self.filters().iter().any(|filter| filter.contains(&hex))
    }

    fn forget(&self) {
        self.filters().clear();
    }
}

/// Alice rotates the circle's routing id to `to` on `relays`, straight on
/// her engine as another client's admin would — Haven never rotates one
/// itself — and her circle's relay acknowledges the commit, sealed under the
/// id it rotates away from.
async fn rotate_as_another_client(fx: &TwoMemberCircle, to: [u8; 32], relays: &[&str]) {
    let routing = NostrRoutingV1::new(to, relays.iter().map(ToString::to_string).collect())
        .expect("a routing state");
    let before = epoch(&fx.alice, &fx.group);
    let mut drive = fx.alice.host().drive().await.expect("a hold");
    let made = drive
        .send_host_change(SendIntent::UpdateAppComponents {
            group_id: fx.group.clone(),
            updates: vec![AppComponentData {
                component_id: NOSTR_ROUTING_COMPONENT_ID,
                data: encode_nostr_routing_v1(&routing).expect("the component encodes"),
            }],
        })
        .await;
    drop(drive);
    assert!(matches!(made, Ok(Ok(_))), "alice rotates the routing id");
    resolve(&fx.alice, &fx.group).await;
    assert_eq!(
        epoch(&fx.alice, &fx.group),
        before + 1,
        "premise: alice applied the rotation"
    );
}

/// Bob applies `rotation` as it reached him before.
async fn bob_applies(fx: &TwoMemberCircle, rotation: &Event, rotated: [u8; 32]) {
    let _ = fx
        .bob
        .circle
        .ingest_for_test(rotation)
        .await
        .expect("bob takes the rotation");
    resolve(&fx.bob, &fx.group).await;
    assert!(
        ngid(&fx.bob, &fx.group) == rotated,
        "premise: bob's circle follows the rotation"
    );
}

/// A day and a second: past the time a prior routing is listened at.
const PAST_THE_DAY_SECS: i64 = 86_401;

/// Another client's admin rotates the circle's routing id: the sweep takes
/// the commit in under the prior id, and from then on asks for the circle
/// under the new one — a fix sent there alone is delivered — and under the
/// prior one for a day only: a fix sent under it within the day is
/// delivered, and past the day the prior id is in no request at all.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rotated_routing_id_is_swept_and_the_prior_one_for_a_day_only() {
    let asked = AskedFilters::default();
    let relay = asked.told_by_a_relay().await;
    let fx = build_two_member_circle(vec![relay.url.clone()]).await;
    let prior = fx.nostr_group_id;
    let within_the_day = sealed_by(&fx.alice, &fx.group, 10.0).await;
    let past_the_day = sealed_by(&fx.alice, &fx.group, 20.0).await;
    let reached = |latitude| stored_fix(&fx.bob, &fx.group, &fx.alice, latitude);

    relay.hold_only(&[]).await;
    let rotated: [u8; 32] = rand::random();
    rotate_as_another_client(&fx, rotated, &[&relay.url]).await;
    let _ = sweep(&fx.bob).await;
    assert!(
        ngid(&fx.bob, &fx.group) == rotated,
        "premise: the sweep took the rotation in and the row followed",
    );

    relay.seed(&[within_the_day]).await;
    let _ = sweep(&fx.bob).await;
    assert!(
        reached(10.0),
        "a fix sent under the prior routing id within the day was not delivered",
    );

    fx.bob
        .circle
        .date_prior_routing_for_test(&fx.group, now_secs() - PAST_THE_DAY_SECS);
    asked.forget();
    relay.seed(&[past_the_day]).await;
    let _ = sealed_by(&fx.alice, &fx.group, 30.0).await;
    let out = sweep(&fx.bob).await;
    assert!(
        reached(30.0),
        "a fix sent under the new routing id alone was not delivered",
    );
    assert!(
        asked.any_names(&rotated) && !asked.any_names(&prior),
        "past the day the prior routing id was still asked for",
    );
    assert_eq!(
        out.events_applied, 1,
        "past the day something sent under the prior routing id was delivered",
    );
}

/// A circle whose routing id was rotated, and whose prior routing's relay
/// no sweep reaches, is not caught up when only its new routing was swept to
/// the end: a commit sealed under the prior id by a member that had not yet
/// taken the rotation in is a branch at the circle's epoch like any other.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sweep_that_could_not_reach_a_prior_routing_leaves_its_circle_not_caught_up() {
    let (left, fresh) = (ScriptedRelay::start(), SeededRelay::run().await);
    let fx = build_two_member_circle(vec![left.url().to_owned()]).await;
    let rotated: [u8; 32] = rand::random();
    rotate_as_another_client(&fx, rotated, &[&fresh.url]).await;
    bob_applies(&fx, &group_messages(&left)[0], rotated).await;
    // The relay the circle left is gone for good.
    drop(left);

    let out = sweep(&fx.bob).await;

    assert!(
        out.relay_errors == 1 && out.windows_truncated == 1,
        "premise: the new routing was swept to its end and the prior one was not"
    );
    assert!(
        !fx.bob.host().is_caught_up(&fx.group),
        "a circle was taken as caught up while its prior routing was not swept to the end",
    );
}

/// Whether a filter asks for `routing_id`.
fn asks_for(routing_id: [u8; 32]) -> impl Fn(&Filter) -> bool + Send + Sync + 'static {
    let hex = hex::encode(routing_id);
    move |filter| filter.as_json().contains(&hex)
}

/// Bob's circle, rotated by another client, over a relay that answers no REQ
/// for the prior routing id, and his live plane not yet started.
struct RotatedLive {
    relay: ScriptedRelay,
    fx: TwoMemberCircle,
    core: LiveSyncCore,
}

impl RotatedLive {
    async fn build() -> Self {
        let relay = ScriptedRelay::start();
        let fx = build_two_member_circle(vec![relay.url().to_owned()]).await;
        let rotated: [u8; 32] = rand::random();
        rotate_as_another_client(&fx, rotated, &[relay.url()]).await;
        bob_applies(&fx, &group_messages(&relay)[0], rotated).await;
        relay.answer(asks_for(fx.nostr_group_id), Vec::new());
        let core = LiveSyncCore::new_local(Arc::clone(&fx.bob.circle));
        Self { relay, fx, core }
    }

    async fn start(&self) {
        let seen = self.core.follows_for_test();
        self.core
            .start(
                &[spec_of(&self.fx.bob, &self.fx.group, self.relay.url())],
                &[],
            )
            .await
            .expect("the session starts");
        within("the start's follow", self.core.follows_ended_for_test(seen)).await;
        self.until_the_new_id_ended().await;
    }

    /// Resolves once a REQ of this opening has ended its stored events and
    /// been anchored: the new routing id's, the only one the relay ends.
    async fn until_the_new_id_ended(&self) {
        let relay = RelayUrl::parse(self.relay.url()).expect("the relay's url");
        within(
            "the new routing id's end of stored events",
            self.core
                .settles_until_for_test(|| self.core.endpoint_settled_for_test(&relay)),
        )
        .await;
    }

    fn caught_up(&self) -> bool {
        self.fx.bob.host().is_caught_up(&self.fx.group)
    }
}

/// The live plane listens for a rotated circle under its prior routing id
/// for a day as well, and the circle is caught up only once that REQ has
/// ended its stored events too — not on the new id's end alone, in whichever
/// order the two REQs were issued.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_live_circle_listed_under_a_prior_routing_id_is_caught_up_when_both_reqs_end() {
    let live = RotatedLive::build().await;
    let prior = live.fx.nostr_group_id;
    live.start().await;
    assert!(
        !live.caught_up(),
        "a circle was taken as caught up while its prior routing id's REQ had not ended",
    );
    // Read before the answer below is scripted, or that answer would end
    // it too, and its late end would be taken for the next REQ's.
    within(
        "the prior routing id's REQ",
        live.relay.until_answered(asks_for(prior), 1),
    )
    .await;
    live.relay.answer(|_| true, vec![Frame::Eose]);
    live.core
        .resume_after_background(Claim::Foreground)
        .await
        .expect("the plane re-issues both REQs");
    until_caught_up(&live.core, &live.fx.bob, &live.fx.group).await;

    // Both REQs issued again at once, and only the new id's ended.
    live.relay.answer(asks_for(prior), Vec::new());
    live.core
        .resume_after_background(Claim::Foreground)
        .await
        .expect("the plane re-issues both REQs");
    live.until_the_new_id_ended().await;
    assert!(
        !live.caught_up(),
        "re-issued together, the circle was taken as caught up on the new routing id's end alone",
    );
    let _ = live.core.stop().await;
}

/// A circle that waited on its prior routing id's REQ — which never ended its
/// stored events — is caught up once that id's day ends and the follow
/// unlists it: the circle is read again on what is still listed, not left
/// waiting for its next end of stored events.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_circle_waiting_on_a_prior_id_is_caught_up_when_that_id_is_unlisted() {
    let live = RotatedLive::build().await;
    live.start().await;
    assert!(
        !live.caught_up(),
        "premise: the circle waits on its prior id's REQ",
    );
    let before = live.core.pool_subscription_count().await;
    live.fx
        .bob
        .circle
        .date_prior_routing_for_test(&live.fx.group, now_secs() - PAST_THE_DAY_SECS);
    // This follow, or one the session ran by itself since the dating, has
    // unlisted the prior id by the time it returns: both hold the lock.
    let _ = live.core.follow_routing().await.expect("followed");
    assert!(
        live.core.pool_subscription_count().await < before,
        "premise: the follow unlisted the prior id",
    );
    assert!(
        live.caught_up(),
        "a circle stayed not caught up after the id it waited on was unlisted",
    );
    let _ = live.core.stop().await;
}

/// A history range reaching back across a rotation that moved the circle's
/// routing id and its relays together asks each id only at the relays it was
/// used with: the relay the circle left is never told its new id, and the
/// new relays are asked for the new id.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_history_range_never_tells_a_relay_the_circle_left_its_new_id() {
    let (left_asked, new_asked) = (AskedFilters::default(), AskedFilters::default());
    let left = left_asked.told_by_a_relay().await;
    let fresh = new_asked.told_by_a_relay().await;
    let fx = build_two_member_circle(vec![left.url.clone()]).await;
    let prior = fx.nostr_group_id;
    let rotated: [u8; 32] = rand::random();
    rotate_as_another_client(&fx, rotated, &[&fresh.url]).await;
    bob_applies(&fx, &left.group_messages().await[0], rotated).await;
    left_asked.forget();
    new_asked.forget();
    let refused: Vec<EventId> = (0..=MAX_REFUSED_IDS_PER_GROUP)
        .map(|_| EventId::from_byte_array(rand::random()))
        .collect();
    owes_again(&fx.bob, &fx.group, &refused);
    assert!(
        fx.bob
            .circle
            .receive_state()
            .refused_range(&fx.group)
            .is_some(),
        "premise: the circle owes a range of its history",
    );

    let _ = run_refused_refetch(&fx.bob.circle, &RelayManager::new(), AMPLE_SECS).await;

    assert!(
        left_asked.any_names(&prior) && new_asked.any_names(&rotated),
        "premise: each id's range was asked at its own relays",
    );
    assert!(
        !left_asked.any_names(&rotated),
        "the relay the circle left with its prior id was told the new one",
    );
}

// ============================================================================
// NIP-77 — a window the pager cannot finish (`relay::negentropy`)
// ============================================================================

/// A full page of junk in the second `above`: the pager's first page is all
/// junk and cannot step below that second (C10).
fn pile_at(fx: &TwoMemberCircle, above: i64) -> Vec<Event> {
    stacked_window(&hex::encode(fx.nostr_group_id), 1, PAGE_LIMIT, above)
}

/// When the commit under each pile is dated; the pile is a second above.
fn under_the_pile() -> i64 {
    now_secs() - 60
}

/// A page of junk dated in one second fills the pager's page, and a genuine
/// commit sits one second below it: no `until` reaches it. A relay that speaks
/// NIP-77 reports it; the first sweep fetches it by id and applies it, and with
/// every id the relay reported resolved, the window completes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn same_second_events_across_a_page_boundary_are_all_recovered() {
    let relay = SeededRelay::run().await;
    let fx = build_two_member_circle(vec![relay.url.clone()]).await;
    let at = under_the_pile();
    relay.hold_only(&[fx.commit_at(at).await]).await;
    relay.seed(&pile_at(&fx, at + 1)).await;
    let before = epoch(&fx.bob, &fx.group);

    let first = sweep(&fx.bob).await;

    assert_eq!(
        epoch(&fx.bob, &fx.group),
        before + 1,
        "the first sweep applies the commit under the pile"
    );
    let second = sweep(&fx.bob).await;
    assert!(
        first.windows_truncated == 0 || second.windows_truncated == 0,
        "the circle's window completes by that sweep or the next"
    );
    assert!(fx.bob_cursor().is_some(), "and its cursor moves");
}

/// The same pile, on a routing whose second relay answers a NIP-77 session as
/// `declines` says: what every test of a pass that could not cover the routing
/// asks. The first relay speaks NIP-77, and it alone holds the commit.
async fn a_pass_one_relay_of_two_leaves_uncovered(declines: NegPolicy) {
    let (speaks, other) = (SeededRelay::run().await, SeededRelay::run().await);
    let declines = NegWire::in_front_of(&other.url, declines).await;
    let fx = build_two_member_circle(vec![speaks.url.clone(), declines.url.clone()]).await;
    let at = under_the_pile();
    let pile = pile_at(&fx, at + 1);
    speaks.hold_only(&[fx.commit_at(at).await]).await;
    speaks.seed(&pile).await;
    other.hold_only(&pile).await;
    let before = epoch(&fx.bob, &fx.group);

    let out = sweep(&fx.bob).await;

    assert!(
        !declines.frames_of(Dir::ToRelay, "NEG-OPEN").is_empty(),
        "premise: the second relay was asked for a session"
    );
    assert_eq!(
        epoch(&fx.bob, &fx.group),
        before + 1,
        "the relay that speaks NIP-77 still gives the commit up"
    );
    assert_eq!(out.windows_truncated, 1, "and the window stays held");
    assert_eq!(fx.bob_cursor(), None, "the cursor does not move");
}

/// The same pile, on a routing with a second relay that does not speak NIP-77:
/// the commit is still recovered from the relay that does, and the window
/// stays held — a relay that cannot say what it holds leaves the pager's rule
/// in force (the recorded residual, `T-NIP77-FALLBACK`).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_routing_with_a_relay_without_negentropy_keeps_the_frozen_window_held() {
    a_pass_one_relay_of_two_leaves_uncovered(NegPolicy::Notice(
        "ERROR: bad msg: unknown cmd".into(),
    ))
    .await;
}

/// A routing whose second relay never answers its session: the commit is
/// still recovered from the relay that speaks NIP-77, and the window stays
/// held — an unanswered session says nothing of what that relay holds.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_relay_that_never_answers_its_session_keeps_the_window_held() {
    a_pass_one_relay_of_two_leaves_uncovered(NegPolicy::Silent).await;
}

/// A relay that applies the session's `limit` returns the newest ids of a
/// larger set and says nothing of the rest: here the answer is capped, and
/// every id in it is one Bob already holds, so nothing is missing from it —
/// and still the window is held, because the commit under the backlog is in
/// no capped answer. The pager's own backfill then walks down to it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_capped_answer_never_completes_the_window() {
    let relay = SeededRelay::run().await;
    let capped: Vec<[u8; 32]> = (0..NEG_SET_LIMIT).map(|_| rand::random()).collect();
    let wire = NegWire::in_front_of(&relay.url, NegPolicy::Answer(capped.clone())).await;
    let fx = build_two_member_circle(vec![wire.url.clone()]).await;
    let base = now_secs() - 60;
    relay.hold_only(&[fx.commit_at(base).await]).await;
    // Nine seconds of junk above the commit, a page short of full in each, so
    // the pager descends a second a page and needs more than one sweep's pages.
    for second in 1..=9 {
        relay
            .seed(&stacked_window(
                &hex::encode(fx.nostr_group_id),
                1,
                PAGE_LIMIT - 1,
                base + second,
            ))
            .await;
    }
    let route = TransportReconciliationRoute::Group(fx.nostr_group_id);
    let held: Vec<TransportReconciliationItem> = capped
        .into_iter()
        .map(|event_id| TransportReconciliationItem {
            event_id,
            created_at: u64::try_from(base).expect("a date after 1970"),
        })
        .collect();
    let bob = fx.bob.closed();
    closed_store(&bob)
        .app_storage()
        .record_reconciliation_items(held.iter().map(|item| (&route, item)))
        .expect("bob holds what the relay names");
    let fx = TwoMemberCircle {
        bob: bob.opened(),
        ..fx
    };
    let before = epoch(&fx.bob, &fx.group);

    let first = sweep(&fx.bob).await;

    assert!(
        !wire.frames_of(Dir::ToClient, "NEG-MSG").is_empty(),
        "premise: the capped answer was given"
    );
    assert!(
        wire.frames_of(Dir::ToRelay, "REQ")
            .iter()
            .all(|frame| !frame.text.contains("\"ids\"")),
        "premise: nothing was missing from it"
    );
    assert_eq!(
        epoch(&fx.bob, &fx.group),
        before,
        "premise: one sweep's pages do not reach the commit"
    );
    assert_eq!(
        first.windows_truncated, 1,
        "a capped answer held nothing back"
    );
    assert_eq!(
        fx.bob_cursor(),
        None,
        "the cursor passed a commit it never fetched"
    );
    for _ in 0..MAX_SWEEPS {
        if epoch(&fx.bob, &fx.group) > before {
            break;
        }
        let _ = sweep(&fx.bob).await;
    }
    assert_eq!(
        epoch(&fx.bob, &fx.group),
        before + 1,
        "the pager's backfill walks down to the commit"
    );
}

/// A relay whose by-id answer never finishes: what it reported missing was
/// asked for and not shown to be all of its answer, so the window stays held.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_by_id_answer_cut_before_its_end_keeps_the_window_held() {
    let relay = SeededRelay::run().await;
    let wire = NegWire::in_front_of(&relay.url, NegPolicy::Forward).await;
    wire.leave_by_id_answers_unfinished();
    let fx = build_two_member_circle(vec![wire.url.clone()]).await;
    let at = under_the_pile();
    let commit = fx.commit_at(at).await;
    relay.hold_only(std::slice::from_ref(&commit)).await;
    relay.seed(&pile_at(&fx, at + 1)).await;

    let out = sweep(&fx.bob).await;

    assert!(
        wire.frames_of(Dir::ToRelay, "REQ")
            .iter()
            .any(|frame| frame.text.contains(&commit.id.to_hex())),
        "premise: the pass asked for the commit by id"
    );
    assert_eq!(
        out.windows_truncated, 1,
        "an unfinished answer completed the window"
    );
    assert_eq!(fx.bob_cursor(), None, "the cursor does not move");
}
