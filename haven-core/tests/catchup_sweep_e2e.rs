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
use haven_core::circle::{CircleConfig, LastKnownLocation};
use haven_core::location::LocationMessage;
use haven_core::nostr::mls::types::{AppComponentData, GroupId, SendIntent};
use haven_core::nostr::mls::MAX_REFUSED_IDS_PER_GROUP;
use haven_core::relay::catchup::{
    run_catchup_in_background, run_catchup_in_foreground, run_refused_refetch, CatchupOutcome,
    CATCHUP_MAX_EVENTS_PER_PAGE as PAGE_LIMIT,
};
use haven_core::relay::fanout::{EvolutionStatus, ResumeOutcome};
use haven_core::relay::live_sync::{group_cursor_stream, CircleSpec, Claim, LiveSyncCore};
use haven_core::relay::negentropy::NEG_SET_LIMIT;
use haven_core::relay::retick::RECEIVE_RETICK_HORIZON;
use haven_core::relay::runtime_transport::BackgroundSends;
use haven_core::relay::scripted_relay::{Frame, ScriptedRelay};
use haven_core::relay::{RelayError, RelayFetchOutcome, RelayManager};
use haven_core::test_seams::{FanoutRead, FanoutStanding, SILENT_RESEND_BASE};
use helpers::drive::{
    epoch, eviction_due_in, finishes, group_messages, make_a_departure_due, ngid, roster,
    sealed_by, staged, stored_fix,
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
