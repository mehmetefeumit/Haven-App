//! The background burst (P4): open → ingest → publish → settle → close, over
//! real in-process relays.
//!
//! While backgrounded on iOS with sharing on, the engine holds NO standing REQ
//! and NO socket between publish ticks. Each tick is one bounded burst on the
//! SAME [`LiveSyncCore`] (Rule 14: one session, one salt, one supervisor task
//! set, one router object, one set of anchors — a core per burst would rotate
//! the sub-id salt every couple of minutes and re-spawn the Rule-14 task set on
//! every publish).
//!
//! # What these tests attack
//!
//! The pause is the only place in the engine that closes a socket while events
//! may still be in flight, so it is the only place that can lose a cursor's
//! meaning. Each test here is one attack on that:
//!
//! * **Rule 13** — a pause must never disconnect a commit between SEND and OK.
//! * **Rule 12** — the marker must DRAIN before the router is cleared, and it
//!   must `note_delivery_gap`, never `forget_*` (which drops hold-backs).
//! * **cursor safety** — a late `EOSE`, a queued `CLOSED`, a hold-back, a stale
//!   relay-side REQ, and a fast relay's `EOSE` settling a burst while a slow one
//!   is still replaying.
//!
//! The pure clock arithmetic (`settle_before_pause_with`, `wait_backlog_settled`
//! timeouts) and everything needing a private seam live in `session.rs`'s own
//! unit tests; this file is the relay-backed half.
//!
//! # Entry point
//!
//! Every burst here is opened by [`LiveSyncCore::open_background_burst`] or by
//! the entry the app's bridge calls,
//! [`LiveSyncCore::open_background_burst_within`], with no permission to send:
//! the two share one body, and both decide the inbox fold on the BACKGROUND
//! burst counter. `resume_after_background` is the FOREGROUND re-anchor (app
//! resume, health tick), which always carries the inbox REQ and consumes no fold
//! position; it is used here only where the foreground is the subject.
//!
//! # Test-reliability contract
//!
//! No wait here is a sleep standing in for a duration. Every one is a bounded
//! wait on a CONDITION — `wait_backlog_settled` (the engine's own settle), a
//! signal (`helpers::signals`) or [`poll_until`] — so a slow machine lengthens a
//! wait and can never flip a verdict. A "never" is watched for
//! [`PAST_A_RETRY`]: too short a watch could only miss a fault.
//!
//! Every relay is on loopback, and so is every list the crate falls back to
//! (`catchup_world`).

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod catchup_world;
mod helpers;

use std::collections::HashSet;
use std::future::{Future, IntoFuture as _};
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use catchup_world::{circle_of, only_loopback_was_dialled, resolve, took_in, Admits, SeededRelay};
use cgka_traits::TransportDeliveryPlane;
use haven_core::nostr::mls::ingest;
use haven_core::nostr::mls::types::{IngestOutcome, InputRejectionCategory, ScreenedIngest};
use haven_core::relay::fanout::EvolutionStatus;
use haven_core::relay::live_sync::{
    group_cursor_stream, BacklogOutcome, CircleSpec, Claim, LiveSyncCore, LiveSyncEvent,
    SyncStatusReason,
};
use haven_core::relay::recording_front::RecordingFront;
use haven_core::relay::retick::RECEIVE_RETICK_HORIZON;
use haven_core::relay::runtime_transport::DriveMode;
use haven_core::relay::scripted_relay::ScriptedRelay;
use haven_core::relay::VerifiedEvent;
use helpers::drive::{
    epoch, eviction_due_in, group_messages, is_at, leave_of, make_a_departure_due, ngid, reads,
    records_of, roster, sealed_by, settle, staged, takes_in,
};
use helpers::signals::{until_location, within};
use helpers::{CircleFixture, CircleMember};
use nostr::prelude::{Event, EventId, Filter, Kind, RelayUrl, SingleLetterTag, Timestamp};
use nostr_sdk::local_relay::{
    LocalRelay, QueryPolicy, QueryPolicyResult, WritePolicy, WritePolicyResult,
};
use nostr_sdk::prelude::{Client, RelayStatus};
use tokio::runtime::Handle;
use tokio::sync::watch;

const ALICE: usize = 0;
const BOB: usize = 1;
const CAROL: usize = 2;

/// Refuses a dial at once: an address no test serves anything at.
const REFUSES: &str = "ws://127.0.0.1:1";

/// How long a "never" is watched: a full wait of the relay pool's own retry
/// (10 s, moved by at most 3 s either way), so a connection task that
/// outlived a pause would dial again inside it.
const PAST_A_RETRY: Duration = Duration::from_secs(20);

// ═══════════════════════════════════════════════════════════════════════════
// Harness
// ═══════════════════════════════════════════════════════════════════════════

/// Whether `cond` holds at some point within `window`, read on a short
/// interval.
async fn holds_within<F>(window: Duration, mut cond: impl FnMut() -> F) -> bool
where
    F: Future<Output = bool>,
{
    let deadline = tokio::time::Instant::now() + window;
    loop {
        if cond().await {
            return true;
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Waits (bounded) until `cond` holds, and returns whether it did.
///
/// The interval is a POLL, never a proxy for a duration: the verdict is decided
/// by `cond` alone, so a slow machine only lengthens the wait.
async fn poll_until(mut cond: impl FnMut() -> bool) -> bool {
    poll_until_async(|| std::future::ready(cond())).await
}

/// Same, for an async condition.
async fn poll_until_async<F>(cond: impl FnMut() -> F) -> bool
where
    F: Future<Output = bool>,
{
    holds_within(Duration::from_mins(1), cond).await
}

/// Waits until the wall clock crosses into the next whole second, and returns
/// it.
///
/// Cursor values are second-granular, so a test that needs "strictly later than
/// that event" has to cross a second boundary to be able to SEE the difference.
/// The wait is on the clock reading itself — the quantity under test — never a
/// stand-in for something else happening.
async fn wait_for_next_second() -> i64 {
    let start = Timestamp::now().as_secs();
    poll_until(|| Timestamp::now().as_secs() > start).await;
    secs(Timestamp::now())
}

fn secs(at: Timestamp) -> i64 {
    i64::try_from(at.as_secs()).expect("a wall clock second fits in i64")
}

/// Whether `filter` is a circle's standing REQ. The other two asks a burst
/// makes of a relay name their window's end or the ids they want: its NIP-77
/// session, and the fetch of what that reported.
fn standing(filter: &Filter) -> bool {
    filter.ids.is_none()
        && filter.until.is_none()
        && filter
            .kinds
            .as_ref()
            .is_some_and(|kinds| kinds.contains(&Kind::MlsGroupMessage))
}

/// The standing REQs a relay was asked, in arrival order — what the relay
/// ACTUALLY saw, not what the session believes it sent.
#[derive(Clone, Default)]
struct Asked(Arc<Mutex<Vec<Filter>>>);

impl Asked {
    /// Notes `filter` when it is a standing REQ, and answers whether it is.
    fn note(&self, filter: &Filter) -> bool {
        let noted = standing(filter);
        if noted {
            self.0.lock().expect("record a REQ").push(filter.clone());
        }
        noted
    }

    fn count(&self) -> usize {
        self.0.lock().expect("the asks read").len()
    }

    /// Whether a REQ's `#h` carried `routing_id`.
    fn names(&self, routing_id: &str) -> bool {
        self.0.lock().expect("the asks read").iter().any(|filter| {
            filter
                .generic_tags
                .get(&SingleLetterTag::LOWERCASE_H)
                .is_some_and(|ids| ids.contains(routing_id))
        })
    }

    fn since(&self, nth: usize) -> Option<i64> {
        self.0.lock().expect("the asks read")[nth].since.map(secs)
    }
}

/// How many standing REQs reached `front`, whether or not the relay behind it
/// has read them.
fn standing_reqs(front: &RecordingFront) -> usize {
    front
        .frames()
        .iter()
        .filter_map(|frame| serde_json::from_str::<serde_json::Value>(&frame.text).ok())
        .filter(|frame| frame[0] == "REQ")
        .filter_map(|frame| serde_json::from_value::<Filter>(frame[2].clone()).ok())
        .filter(standing)
        .count()
}

/// An in-process relay that records every standing REQ it serves.
async fn recording_relay() -> (SeededRelay, Asked) {
    let asked = Asked::default();
    let seen = asked.clone();
    let relay = SeededRelay::judging(move |query| {
        seen.note(query);
        Admits::Serve
    })
    .await;
    (relay, asked)
}

/// An in-process relay that records every standing REQ and, while its gate is
/// closed, answers nothing it is asked: neither an `EOSE` nor a `CLOSED`, which
/// is the one shape a co-bucketed relay can take that leaves its window
/// unserved while the burst's other relay finishes.
async fn gated_relay(open: bool) -> (SeededRelay, Asked, watch::Sender<bool>) {
    let (gate, gated) = watch::channel(open);
    let asked = Asked::default();
    let seen = asked.clone();
    let relay = SeededRelay::judging(move |query| {
        seen.note(query);
        Admits::Once(gated.clone())
    })
    .await;
    (relay, asked, gate)
}

/// Accepts a `kind:445` the test passed by id at once, and withholds the OK of
/// every other until the switch opens.
///
/// The others are the ENGINE's own commits — the events Security Rule 13 is
/// about. Withholding by construction, released on an OBSERVED condition, is
/// what makes the race real: a wall-clock hold near the sender's own OK bound
/// would be a CI timing race, not a test.
#[derive(Debug)]
struct WithholdOks {
    passed: Arc<Mutex<HashSet<EventId>>>,
    released: watch::Receiver<bool>,
    held: watch::Sender<usize>,
}

/// Answers a standing REQ while the switch is open, or once it opens, and any
/// other ask at once.
#[derive(Debug)]
struct ReplaysOnce(watch::Receiver<bool>);

impl QueryPolicy for ReplaysOnce {
    fn admit_query<'a>(
        &'a self,
        query: &'a mut Filter,
        _addr: &'a SocketAddr,
    ) -> Pin<Box<dyn Future<Output = QueryPolicyResult> + Send + 'a>> {
        let held = standing(query);
        Box::pin(async move {
            if held {
                let _ = self.0.clone().wait_for(|open| *open).await;
            }
            QueryPolicyResult::Accept
        })
    }
}

impl WritePolicy for WithholdOks {
    fn admit_event<'a>(
        &'a self,
        event: &'a Event,
        _addr: &'a SocketAddr,
    ) -> Pin<Box<dyn Future<Output = WritePolicyResult> + Send + 'a>> {
        Box::pin(async move {
            let passed = self.passed.lock().expect("the ids").contains(&event.id);
            if event.kind == Kind::MlsGroupMessage && !passed {
                self.held.send_modify(|held| *held += 1);
                let _ = self.released.clone().wait_for(|open| *open).await;
            }
            WritePolicyResult::Accept
        })
    }
}

/// An in-process relay behind [`WithholdOks`] and [`ReplaysOnce`].
struct WithholdingRelay {
    _relay: LocalRelay,
    url: String,
    passed: Arc<Mutex<HashSet<EventId>>>,
    serve_standing: watch::Sender<bool>,
    release: watch::Sender<bool>,
    held: watch::Receiver<usize>,
}

impl WithholdingRelay {
    async fn run() -> Self {
        let _ = haven_core::relay::allow_ws_loopback_for_test();
        let passed: Arc<Mutex<HashSet<EventId>>> = Arc::default();
        let (serve_standing, served) = watch::channel(true);
        let (release, released) = watch::channel(false);
        let (holding, held) = watch::channel(0);
        let relay = LocalRelay::builder()
            .write_policy(WithholdOks {
                passed: Arc::clone(&passed),
                released,
                held: holding,
            })
            .query_policy(ReplaysOnce(served))
            .build();
        relay.run().await.expect("local relay runs");
        let url = relay.url().await.to_string();
        Self {
            _relay: relay,
            url,
            passed,
            serve_standing,
            release,
            held,
        }
    }

    /// Publishes `event`, which this relay acknowledges at once.
    async fn publish(&self, event: &Event) {
        self.passed.lock().expect("the ids").insert(event.id);
        publish_to(&self.url, event).await;
    }

    /// Resolves once the OK of an event of the engine's own is withheld.
    async fn withholds_an_ok(&self) {
        let mut held = self.held.clone();
        let _ = within("the engine's own commit", held.wait_for(|held| *held > 0))
            .await
            .expect("the relay runs");
    }
}

/// Publishes an already-built event to `url` over a throwaway client.
async fn publish_to(url: &str, event: &Event) {
    let publisher = Client::builder().build();
    publisher.add_relay(url).await.expect("add relay");
    publisher.connect().await;
    let sent = within("the relay's OK", publisher.send_event(event).into_future())
        .await
        .expect("the in-process relay is sent the event");
    assert!(
        !sent.success.is_empty(),
        "the in-process relay accepts the event"
    );
    publisher.shutdown().await;
}

/// A circle of `size` real co-members on `relays`, each with a real MLS store
/// of its own. Every convergence window ends by itself, as a device's does:
/// the live plane waits it out in place.
async fn build_circle(size: usize, relays: &[&str]) -> CircleFixture {
    circle_of((0..size).map(|_| CircleMember::running()).collect(), relays).await
}

/// The circle's routing id, as its relays name it.
fn hex_of(fx: &CircleFixture) -> String {
    hex::encode(ngid(fx.admin(), &fx.group))
}

fn spec(fx: &CircleFixture, relays: &[&str]) -> CircleSpec {
    CircleSpec {
        group_id_hex: hex_of(fx),
        relays: relays.iter().map(ToString::to_string).collect(),
    }
}

/// Starts `member`'s engine over `relays` for the circle.
async fn start_engine(fx: &CircleFixture, member: usize, relays: &[&str]) -> LiveSyncCore {
    let core = LiveSyncCore::new_local(Arc::clone(&fx.members[member].circle));
    core.start(&[spec(fx, relays)], &[])
        .await
        .expect("the member's engine starts");
    core
}

/// [`start_engine`], its first backlog settled, so the test starts from a
/// known state.
async fn settled_engine(fx: &CircleFixture, member: usize, relays: &[&str]) -> LiveSyncCore {
    let core = start_engine(fx, member, relays).await;
    assert_settled(&core, "the harness starts from a settled engine").await;
    core
}

async fn assert_settled(core: &LiveSyncCore, what: &str) {
    assert!(
        core.wait_backlog_settled().await == BacklogOutcome::Settled,
        "{what}"
    );
}

fn relay_url(url: &str) -> RelayUrl {
    RelayUrl::parse(url).expect("a relay url")
}

/// Where `member`'s cursor of the circle stands.
fn cursor(fx: &CircleFixture, member: usize) -> Option<i64> {
    fx.members[member]
        .circle
        .read_sync_cursor(&group_cursor_stream(&hex_of(fx)))
        .expect("cursor read")
}

/// The floor `relay` owes `member` for the circle.
fn floor(fx: &CircleFixture, member: usize, relay: &str) -> Option<i64> {
    fx.members[member]
        .circle
        .relay_floor_for_test(&hex_of(fx), relay_url(relay).as_str())
}

/// Alice's commit that moves the circle onto `relays`, confirmed on her side
/// and sent to none of the circle's relays.
async fn commit_to(fx: &CircleFixture, relays: &[&str]) -> Event {
    let relays: Vec<String> = relays.iter().map(ToString::to_string).collect();
    fx.admin()
        .circle
        .update_relays_for_test(&fx.group, &relays)
        .await
        .expect("alice makes a routing commit")
}

/// Whether Alice's engine has the eviction of a member who left due now.
async fn eviction_is_due(fx: &CircleFixture) -> bool {
    eviction_due_in(fx.admin(), &fx.group).await == Some(0)
}

/// Whether Alice's circle no longer holds Bob, on a commit that is confirmed.
async fn bob_is_evicted(fx: &CircleFixture) -> bool {
    !roster(fx.admin(), &fx.group).contains(&fx.members[BOB].pubkey_hex())
        && staged(fx.admin(), &fx.group).await.is_none()
}

// ═══════════════════════════════════════════════════════════════════════════
// The promise: no standing REQ, no socket, between bursts
// ═══════════════════════════════════════════════════════════════════════════

/// A pause leaves NO subscription in the pool and every relay disconnected.
///
/// The whole battery claim, stated as the two things a client can observe. The
/// control arm — the same reads WHILE LIVE — is what stops this passing for an
/// engine that never subscribed or never connected in the first place.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pause_subscriptions_leaves_no_subscription_in_the_pool() {
    let relay = SeededRelay::run().await;
    let fx = build_circle(2, &[&relay.url]).await;
    let core = settled_engine(&fx, ALICE, &[&relay.url]).await;

    // Control: while LIVE there is a REQ and a connected relay.
    assert!(
        core.pool_subscription_count().await > 0,
        "a live engine holds a standing REQ — without this the pause assertion below \
         would pass for an engine that never subscribed"
    );
    let live = core.relay_health().await;
    assert_eq!(
        (live.connected, live.disconnected),
        (1, 0),
        "a live engine holds an open socket"
    );

    core.pause_subscriptions().await.expect("pause");

    assert_eq!(
        core.pool_subscription_count().await,
        0,
        "a paused engine must hold NO standing subscription: that is the promise"
    );
    let paused = core.relay_health().await;
    assert_eq!(
        (paused.connected, paused.disconnected),
        (0, 1),
        "...and no open socket: with reconnection off a disconnected relay's connection \
         task waits to be asked, so neither its 55 s pinger nor a retry is left to wake \
         the radio"
    );
    assert!(core.is_paused());

    let _ = core.stop().await;
    only_loopback_was_dialled();
}

/// Between bursts the engine holds nothing, however many bursts have run.
///
/// The repeated form of the promise: a burst that leaked a REQ or a socket would
/// show up on the second or third cycle, not the first.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn background_burst_holds_no_standing_req() {
    let relay = SeededRelay::run().await;
    let fx = build_circle(2, &[&relay.url]).await;
    let core = settled_engine(&fx, ALICE, &[&relay.url]).await;

    for burst in 0..3 {
        core.pause_subscriptions().await.expect("pause");
        assert_eq!(
            core.pool_subscription_count().await,
            0,
            "burst {burst}: no standing REQ may survive a pause"
        );
        assert_eq!(
            core.relay_health().await.connected,
            0,
            "burst {burst}: no socket may survive a pause"
        );

        core.open_background_burst().await.expect("burst opens");
        assert_settled(
            &core,
            "the burst must reach a settled backlog — a burst that could not even connect \
             would satisfy the 'nothing standing' assertions above vacuously",
        )
        .await;
        assert!(
            core.pool_subscription_count().await > 0,
            "burst {burst}: ...and it must really re-open its REQ"
        );
    }

    let _ = core.stop().await;
    only_loopback_was_dialled();
}

/// A burst opened immediately after a pause connects at once.
///
/// A connection ended by the pause is never dialled again: the open puts a
/// fresh relay object in its place and dials that, so it owes nothing to how
/// far the old one's task has got. A burst that had to wait for the old one
/// would report `TimedOut`, publish at a possibly stale epoch, and hand its
/// backlog to the next burst.
///
/// Back-to-back pause/open with no delay at all is the worst case, so it is
/// what this drives.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_burst_opened_immediately_after_a_pause_does_not_wait_out_the_crates_retry() {
    let relay = SeededRelay::run().await;
    let fx = build_circle(2, &[&relay.url]).await;
    let core = settled_engine(&fx, ALICE, &[&relay.url]).await;

    for _ in 0..4 {
        core.pause_subscriptions().await.expect("pause");
        core.open_background_burst().await.expect("burst opens");
        assert_settled(
            &core,
            "a burst must settle within its own budget: one that waited out a 10 s \
             reconnect interval would time out whenever it opened soon after a pause",
        )
        .await;
    }

    let _ = core.stop().await;
    only_loopback_was_dialled();
}

// ═══════════════════════════════════════════════════════════════════════════
// Cursor safety
// ═══════════════════════════════════════════════════════════════════════════

/// An `EOSE` arriving after the pause cannot advance a cursor.
///
/// The pause CLOSEs every REQ and clears the router. A relay that sends its
/// `EOSE` a moment later names a subscription the router no longer resolves, so
/// the worker drops it — and even if it did not, the generation's advance was
/// burned by `note_delivery_gap`. Either way the persisted cursor must not move.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_late_eose_after_pause_never_advances_a_cursor() {
    let (relay, asked, gate) = gated_relay(true).await;
    let fx = build_circle(2, &[&relay.url]).await;
    let core = settled_engine(&fx, ALICE, &[&relay.url]).await;
    core.pause_subscriptions().await.expect("pause");

    // A burst in a LATER second, whose REQ the relay has read and not answered
    // when the pause comes: an advance to that burst's open would show.
    wait_for_next_second().await;
    gate.send_replace(false);
    let served = asked.count();
    core.open_background_burst().await.expect("burst opens");
    assert!(
        poll_until(|| asked.count() > served).await,
        "premise: the relay was asked the burst's REQ and owes it an EOSE"
    );
    core.pause_subscriptions().await.expect("pause");
    let after_pause = cursor(&fx, ALICE);
    assert!(
        after_pause.is_some(),
        "premise: the settled start advanced the cursor"
    );
    assert_eq!(
        core.pool_subscription_count().await,
        0,
        "the pause must have closed every REQ"
    );

    gate.send_replace(true);
    assert!(
        !holds_within(PAST_A_RETRY, || std::future::ready(
            cursor(&fx, ALICE) != after_pause
        ))
        .await,
        "no signal arriving after a pause may advance a cursor: the generation's \
         advance is burned and the router resolves nothing"
    );

    let _ = core.stop().await;
    only_loopback_was_dialled();
}

/// A hold-back survives the pause and bounds the NEXT burst's advance.
///
/// An event the engine could not APPLY holds its generation's advance at or
/// below its own `created_at`. The pause must SUPPRESS the pending advance
/// (`note_delivery_gap`) and never `forget` the anchor: `forget` DROPS the
/// hold-back, so the next burst's `EOSE` would advance the cursor straight over
/// an event this device never applied — and nothing would ever ask for it again.
///
/// This is the test that goes red if the pause path ever grows a `forget_*`.
///
/// The un-appliable state is a genuine publish-before-apply transition: Alice
/// sends a commit no relay ever acknowledges, so it stays pending and her
/// circle's inbound traffic is held. The control arm — the same sequence with no
/// pending commit — is what proves the cursor WOULD otherwise have advanced.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_hold_back_survives_pause_and_is_re_requested_by_the_next_burst() {
    let relay = WithholdingRelay::run().await;
    let fx = build_circle(2, &[&relay.url]).await;
    let core = settled_engine(&fx, ALICE, &[&relay.url]).await;

    // ── Control: with nothing held back, a burst's EOSE advances the cursor to
    //    that burst's own open time. Without this the assertion below would pass
    //    for a cursor that simply never moves.
    let control_open = wait_for_next_second().await;
    core.pause_subscriptions().await.expect("pause");
    core.open_background_burst().await.expect("burst opens");
    assert_settled(&core, "control: the burst settles").await;
    assert!(
        poll_until(|| cursor(&fx, ALICE).is_some_and(|ms| ms >= control_open.saturating_mul(1000)))
            .await,
        "control: an unobstructed burst advances the cursor to its own open time"
    );

    // ── Arm the hold-back: the relay never acknowledges Alice's commit, so her
    //    circle is mid publish-before-apply and its inbound traffic is held.
    let made = fx
        .admin()
        .circle
        .update_circle_relays_driven(&fx.group, &[REFUSES.to_owned()])
        .await
        .expect("the change is asked for");
    assert!(
        made.status == EvolutionStatus::Unresolved
            && *relay.held.borrow() > 0
            && staged(fx.admin(), &fx.group).await.is_some(),
        "premise: alice's commit was sent, not acknowledged, and is pending"
    );

    // The relay withholds the OK of Bob's own send as well, and keeps the
    // event once the test hands it over.
    let held = sealed_by(&fx.members[BOB], &fx.group, 3.0).await;
    let held_at = secs(held.created_at);
    relay.publish(&held).await;

    // The engine has it (and cannot apply it) before the pause.
    assert!(
        poll_until(|| core.group_events_taken_in_for_test().contains(&held.id)).await,
        "premise: the live REQ delivered the un-appliable event"
    );

    // The next burst opens STRICTLY LATER than the held event, so an advance to
    // the burst's open time is distinguishable from one bounded by the hold-back.
    let burst_open = wait_for_next_second().await;
    assert!(burst_open > held_at);

    core.pause_subscriptions().await.expect("pause");
    core.open_background_burst().await.expect("burst opens");
    assert_settled(&core, "the burst settles on the relay's answer").await;

    assert!(
        staged(fx.admin(), &fx.group).await.is_some()
            && !took_in(fx.admin(), &fx.group, &held.id).await,
        "premise: the event is still one this device could not apply"
    );
    assert!(
        cursor(&fx, ALICE).expect("cursor present") < burst_open.saturating_mul(1000),
        "the next burst's EOSE must NOT advance the cursor to the burst's open time \
         while an event this device could not apply sits below it. `forget`ting the \
         anchor at pause drops that hold-back and the advance sails over the event — \
         which is then re-requested by no plane at all (Security Rule 12)"
    );

    let _ = core.stop().await;
    only_loopback_was_dialled();
}

/// A `CLOSED` queued before the pause cannot re-open a REQ while paused.
///
/// A relay ending a REQ schedules a repair. The pause DRAINS the repair queue,
/// because a repair firing after a burst opened would replace a live REQ and
/// reset its generation mid-burst — the anchor would then vouch for a window the
/// burst's own REQ never asked for. And while paused, `run_repair` returns
/// BEFORE `take_due`, so the pending re-issue is deferred rather than consumed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_closed_queued_before_pause_does_not_reopen_a_req_while_paused() {
    // A relay that ends every REQ it is given.
    let relay = SeededRelay::judging(|_| Admits::Refuse).await;
    let fx = build_circle(2, &[&relay.url]).await;
    let core = start_engine(&fx, ALICE, &[&relay.url]).await;

    // The relay CLOSEs the REQ, so a repair is scheduled and the pool has lost
    // the subscription.
    assert!(
        poll_until_async(|| async {
            core.repairs_pending_for_test() > 0 && core.pool_subscription_count().await == 0
        })
        .await,
        "the relay must actually end the REQ, or there is no repair to defer"
    );

    core.pause_subscriptions().await.expect("pause");

    // Nothing may re-open while paused, however long the repair backoff runs —
    // neither a REQ nor a SOCKET, and both are read as part of the condition, so
    // one that opens is caught at the moment it does rather than in whatever
    // state it happens to be in when the window ends.
    assert!(
        !holds_within(PAST_A_RETRY, || async {
            core.pool_subscription_count().await > 0 || core.relay_health().await.connected > 0
        })
        .await,
        "a repair must never re-open a REQ while the session is paused: that puts a \
         standing subscription back on the wire between publish ticks and re-opens a \
         socket the pause closed"
    );
    let health = core.relay_health().await;
    assert_eq!(
        (health.connected, health.still_connecting),
        (0, 0),
        "and at the end of a full retry interval the radio is still off \
         (`unrequested_connections` = {}: how often the radio-off watch had to cut a \
         socket)",
        core.unrequested_connections()
    );

    let _ = core.stop().await;
    only_loopback_was_dialled();
}

/// The same `CLOSED`, seen from the next burst: its repair is not still armed.
///
/// The pause clears the repair queue precisely so a deferred re-issue cannot
/// land on top of the burst's own REQ. The observable is the standing REQs the
/// relay records inside the burst: exactly one.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_closed_queued_before_pause_does_not_fire_after_the_next_burst_opens() {
    let closing = Arc::new(AtomicBool::new(true));
    let asked = Asked::default();
    let relay = {
        let (closing, asked) = (Arc::clone(&closing), asked.clone());
        SeededRelay::judging(move |query| {
            if asked.note(query) && closing.load(Ordering::SeqCst) {
                Admits::Refuse
            } else {
                Admits::Serve
            }
        })
        .await
    };
    let fx = build_circle(2, &[&relay.url]).await;
    let core = start_engine(&fx, ALICE, &[&relay.url]).await;

    // The first close is repaired at once; the repair's own close waits out a
    // backoff, and that wait is what the pause finds queued.
    assert!(
        poll_until(|| asked.count() >= 2 && core.repairs_pending_for_test() > 0).await,
        "premise: the relay ended the REQ and its re-issue, and another is queued"
    );
    core.pause_subscriptions().await.expect("pause");
    closing.store(false, Ordering::SeqCst);
    let before = asked.count();

    core.open_background_burst().await.expect("burst opens");
    assert_settled(&core, "the burst settles on the relay's answer").await;

    // Let any deferred repair have its chance: it must never arrive.
    assert!(
        !holds_within(PAST_A_RETRY, || std::future::ready(
            asked.count() > before + 1
        ))
        .await,
        "exactly ONE REQ may reach the relay in a burst. A repair surviving the pause \
         would replace the burst's live REQ and reset its generation mid-burst, so the \
         anchor would vouch for a window the burst never asked for"
    );
    assert_eq!(asked.count(), before + 1, "the burst asked its own REQ");

    let _ = core.stop().await;
    only_loopback_was_dialled();
}

/// A circle subscribed while paused is LIVE after the next burst.
///
/// Its relay was never added to the pool (a paused session has no socket to add
/// one to), so the burst open must register the relay UNION of the active set
/// before `connect()`. Without that, the REQ is issued to a relay the pool does
/// not hold, the bucket's `?` fails the WHOLE open, and the circle receives
/// nothing in the background — silently.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_circle_added_while_paused_is_live_after_the_next_burst() {
    let first = SeededRelay::run().await;
    // The added circle lives on a DIFFERENT relay, so the union is load-bearing.
    let (second, asked) = recording_relay().await;

    let fx = build_circle(2, &[&first.url]).await;
    let core = settled_engine(&fx, ALICE, &[&first.url]).await;

    let added = "5a".repeat(32);
    // A session lists the ids of circles its manager holds.
    fx.admin().circle.keep_circle_row_for_test([0x5a; 32]);
    core.pause_subscriptions().await.expect("pause");
    core.subscribe_circle(&CircleSpec {
        group_id_hex: added.clone(),
        relays: vec![second.url.clone()],
    })
    .await
    .expect("subscribing while paused stages the circle");

    core.open_background_burst()
        .await
        .expect("the burst open must NOT fail because of a relay the pool did not hold");
    assert_settled(&core, "the burst settles on both relays").await;

    assert!(
        asked.names(&added),
        "the burst must issue a REQ whose `#h` carries the circle added while paused, \
         to the relay that circle named — otherwise that circle is silent in the \
         background forever and nothing reports it"
    );

    let _ = core.stop().await;
    only_loopback_was_dialled();
}

/// The crate premise the pause's re-assert rests on, pinned against a bump.
///
/// `LiveSyncCore::terminate_all_relays` calls `disconnect()` again on a relay
/// that reads up after the first call — a dial asked for behind it — and that
/// ends the relay for exactly one reason: `disconnect` returns early ONLY on a
/// status that is already `Idle` or terminal. Anywhere else it ends the attempt
/// under way and wakes the connection task out of whatever it waits for, a retry
/// included.
///
/// If a future `nostr-sdk` made a second `disconnect` a no-op, or stopped
/// waking a task that waits out its retry, the re-assert would do nothing and a
/// pause could leave a socket open with nothing to say so. The crate is PINNED,
/// so a bump is the moment this can change; this test is what makes that bump
/// loud.
///
/// Two relays, with the crate's own options, so the stronger half holds too:
/// one that is dialled again after its first disconnect, and one whose dial was
/// refused and whose task waits to retry.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_second_disconnect_still_terminates_a_relay_the_first_left_behind() {
    let live = SeededRelay::run().await;
    let client = Client::default();
    client.add_relay(&live.url).await.expect("add relay");
    client.add_relay(REFUSES).await.expect("add relay");
    let relays = client.relays().await;
    let up = &relays[&relay_url(&live.url)];
    let refused = &relays[&relay_url(REFUSES)];

    client.connect().await;
    assert!(
        poll_until(|| up.status() == RelayStatus::Connected).await,
        "premise: the relay is up"
    );
    client.disconnect().await;
    client.connect().await;
    assert!(
        poll_until(|| up.status() == RelayStatus::Connected
            && refused.status() == RelayStatus::Disconnected)
        .await,
        "premise: a dial asked for after the first disconnect brought one relay up \
         again, and the other's was refused and waits to retry"
    );

    client.disconnect().await;
    assert!(
        up.status() == RelayStatus::Idle && refused.status() == RelayStatus::Idle,
        "a second `disconnect` must end a relay that reads up again, and one that waits \
         to retry: a no-op on either is a no-op on exactly the relays the pause's \
         re-assert exists for"
    );

    // And the task must really have been woken, not merely relabelled: one still
    // waiting dials when its interval ends. The observable is the crate's own
    // attempt counter, which only a real dial moves.
    let attempts = || up.stats().attempts() + refused.stats().attempts();
    let dialled = attempts();
    assert!(
        !holds_within(PAST_A_RETRY, || std::future::ready(attempts() > dialled)).await,
        "a disconnected relay must make no further connection attempt: one here is a \
         socket re-opening mid-gap, which is what the pause exists to prevent"
    );
}

/// A burst open that fails half-way leaves the session PAUSED, silent, and
/// REPORTED paused.
///
/// The open clears the paused state before it touches a socket, because every
/// gate reads that flag and a burst running behind a closed gate would have its
/// own repairs and health tick refuse to act. There is no `finally` in Rust and
/// no coordinator above this that supplies one, so an open that cleared the flag,
/// connected, and then fails to issue its REQs must itself put back what it
/// changed: otherwise sockets stay up over zero or partial subscriptions, with
/// every gate open, until the next tick.
///
/// "Silent" is not enough on its own. The open lowers the radio-off flag before
/// `connect()`, so the monitor has already put `Connecting`/`Connected` on the
/// bus by the time the subscribe fails; emitting nothing afterwards would leave a
/// consumer holding a status that says the receive plane is serving. So the
/// failed open emits the same single `Paused` a deliberate pause does.
///
/// The failure is real, not simulated: a circle is added while paused whose
/// relay entry names no address, so its bucket is never accepted and the open
/// short-circuits.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_burst_open_that_fails_to_subscribe_leaves_the_session_paused_and_silent() {
    let relay = SeededRelay::run().await;
    let fx = build_circle(2, &[&relay.url]).await;
    let core = settled_engine(&fx, ALICE, &[&relay.url]).await;

    core.pause_subscriptions().await.expect("pause");
    assert!(core.is_paused(), "the pause is where this open starts from");

    // A malformed relay entry (the port is out of range) is the deterministic
    // form of the failure the open's own contract names: a REQ issued to a relay
    // the pool does not hold, the same exit an unusable persisted relay list
    // takes in the field.
    fx.admin().circle.keep_circle_row_for_test([0x3f; 32]);
    core.subscribe_circle(&CircleSpec {
        group_id_hex: "3f".repeat(32),
        relays: vec!["ws://127.0.0.1:99999".to_string()],
    })
    .await
    .expect("subscribing while paused only stages the circle");

    // Subscribed AFTER the deliberate pause, so the only `Paused` this receiver
    // can see is the failed open's own.
    let mut bus = core.bus().subscribe();
    assert!(
        core.open_background_burst().await.is_err(),
        "a bucket whose relay the pool does not hold must fail the open — if it silently \
         succeeded there would be no error path left to test"
    );

    // No wait: `EventBus::send` is synchronous and this task awaited the open to
    // completion, so everything the open emitted is already buffered.
    let mut paused = 0usize;
    let mut resumed = 0usize;
    while let Ok(event) = bus.try_recv() {
        match event {
            LiveSyncEvent::Status {
                reason: SyncStatusReason::Paused,
            } => paused += 1,
            LiveSyncEvent::Status {
                reason: SyncStatusReason::BackgroundResumed,
            } => resumed += 1,
            _ => {}
        }
    }
    assert_eq!(
        paused, 1,
        "a failed open must report the state it leaves — exactly one Paused, as a \
         deliberate pause emits. Without it the last status on the bus is this open's \
         own Connecting/Connected, which says a session subscribed to nothing is served"
    );
    assert_eq!(
        resumed, 0,
        "and it must NOT report a resume: BackgroundResumed is the happy path's signal \
         that every REQ is back on the wire, which is the one thing this open did not do"
    );

    assert!(
        core.is_paused(),
        "a failed open must leave the session paused. Otherwise `run_repair`, the health \
         tick and the delta ops all believe a burst is live and act on a session that \
         holds no REQ"
    );
    assert_eq!(
        core.pool_subscription_count().await,
        0,
        "and hold no subscription: the buckets that DID subscribe before the failing one \
         must not be left standing on the wire for the whole gap"
    );
    assert_eq!(
        core.relay_health().await.connected,
        0,
        "and no socket: the open already called `connect()`, so the error path is the only \
         thing that can put the radio back"
    );
    // And it must still be off a full retry interval later, which is when a
    // connection task the failure left armed would dial.
    assert!(
        !holds_within(PAST_A_RETRY, || async {
            core.pool_subscription_count().await > 0 || core.relay_health().await.connected > 0
        })
        .await,
        "no REQ may go back on the wire, and no socket open, after a failed open"
    );
    let health = core.relay_health().await;
    assert_eq!(
        (health.connected, health.still_connecting),
        (0, 0),
        "and no dial may be under way at the window's end (`unrequested_connections` = {}: \
         how many sockets the radio-off watch had to cut inside the window)",
        core.unrequested_connections()
    );

    let _ = core.stop().await;
    only_loopback_was_dialled();
}

// ═══════════════════════════════════════════════════════════════════════════
// Ingest before publish, and Rule 13
// ═══════════════════════════════════════════════════════════════════════════

/// A burst applies a peer's commit BEFORE the location is encrypted.
///
/// TWO relays carry the circle, and only the SLOW one holds Alice's commit. A
/// per-CIRCLE settle would call the burst settled on the first relay's `EOSE`,
/// while the relay holding the commit was still replaying — and the burst would
/// encrypt one epoch behind, every time. Waiting per ENDPOINT is what makes
/// "ingest, then publish" true.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn burst_ingests_a_peer_commit_before_the_location_is_encrypted() {
    let fast = SeededRelay::run().await;
    let slow = SeededRelay::run().await;
    let fx = build_circle(2, &[&fast.url, &slow.url]).await;
    // BOB runs the burst engine; ALICE is the circle's admin, so she is the one
    // who can make a routing commit.
    let core = settled_engine(&fx, BOB, &[&fast.url, &slow.url]).await;
    let (alice, bob) = (&fx.members[ALICE], &fx.members[BOB]);
    let before = epoch(bob, &fx.group);

    core.pause_subscriptions().await.expect("pause");

    // Alice commits while Bob is paused, and publishes ONLY to the slow relay —
    // so the burst settles only if it waited on THAT endpoint. The commit
    // keeps the circle on a relay it already listens at: the follow it sets
    // off in the burst moves no REQ, so the burst's endpoints are the two it
    // opened.
    let commit = commit_to(&fx, &[&slow.url]).await;
    publish_to(&slow.url, &commit).await;

    core.open_background_burst().await.expect("burst opens");
    assert_settled(
        &core,
        "the burst must wait for EVERY endpoint, including the slow relay that is the \
         only one holding the commit",
    )
    .await;

    assert!(
        poll_until(|| epoch(bob, &fx.group) > before).await,
        "the commit the burst downloaded must be APPLIED before the burst publishes: a \
         location encrypted at the old epoch is one peers decrypt only from past-epoch \
         keys"
    );
    // Equal epoch NUMBERS do not prove one branch; a location the other reads does.
    let sealed = sealed_by(bob, &fx.group, 40.12).await;
    assert!(
        epoch(alice, &fx.group) == epoch(bob, &fx.group) && reads(alice, &sealed).await,
        "and the location encrypted after that settle must decrypt for the committer at \
         the epoch she committed to"
    );

    let _ = core.stop().await;
    only_loopback_was_dialled();
}

/// A chained pair of commits that lands while the member is paused is served
/// in one background burst: the commit that could not peel until its
/// predecessor was applied is retried on the engine's own deadline inside
/// the burst, and the admin's fix at the chain's tip is delivered before the
/// burst says its backlog is settled — with no come-back and no foreground.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_deferred_peel_drains_on_its_cutoff_inside_one_burst() {
    let relay = SeededRelay::run().await;
    // The chain takes a relay out of the circle's list and puts it back. A
    // relay a circle left within the day is still asked, so neither commit
    // moves the circle's REQ, and the burst's endpoints stay the ones it opened.
    let fx = build_circle(2, &[&relay.url, REFUSES]).await;
    let (alice, bob) = (&fx.members[ALICE], &fx.members[BOB]);
    let core = settled_engine(&fx, BOB, &[&relay.url, REFUSES]).await;
    core.pause_subscriptions().await.expect("pause");
    let mut bus = core.bus().subscribe();

    let older = commit_to(&fx, &[&relay.url]).await;
    let newer = commit_to(&fx, &[&relay.url, REFUSES]).await;
    // Sealing sends it to the circle's relays; the commits went to none.
    let _ = sealed_by(alice, &fx.group, 52.3712).await;
    for event in [&newer, &older] {
        publish_to(&relay.url, event).await;
    }

    core.open_background_burst().await.expect("burst opens");
    assert_settled(&core, "the burst settles on the relay's answer").await;

    assert!(
        epoch(bob, &fx.group) == epoch(alice, &fx.group),
        "the burst said its backlog was settled with the chain unapplied",
    );
    let mut delivered = false;
    while let Ok(event) = bus.try_recv() {
        if let LiveSyncEvent::Location { content, .. } = event {
            delivered |= is_at(&content, 52.3712);
        }
    }
    assert!(
        delivered,
        "the fix at the chain's tip was not delivered in the burst that fetched it",
    );
    let _ = core.stop().await;
    only_loopback_was_dialled();
}

/// A peer `SelfRemove` auto-commit is NOT made inside a background burst whose
/// caller may not send — and the FOREGROUND that follows makes and publishes
/// it, so a third member converges off the relay.
///
/// # Why the burst does not make it (owner decision OD4-c, option (iv))
///
/// A process the OS may end between bursts must not stand between the SEND and
/// the OK of a commit it was not permitted to make. So the burst receives in the
/// mode that makes no commit: the eviction comes due in the engine and stays
/// due, with nothing staged, recorded or sent. (A burst whose caller may send
/// makes it in its own opening drive:
/// `session::tests::a_burst_that_may_send_opens_with_its_own_drive_before_any_other`.)
///
/// The eviction must NOT be on the relay after the burst NOR after a second one
/// (bursts repeat, and a later background open must not make what an earlier
/// one left due), it MUST be on the relay after the foreground has it, and a
/// third member reading the relay converges only then. The second burst is
/// opened as the app's bridge opens one, its caller not permitted to send.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_self_remove_auto_commit_is_not_made_by_a_burst_and_is_made_by_the_foreground() {
    let relay = SeededRelay::run().await;
    let fx = build_circle(3, &[&relay.url]).await;
    let (alice, carol) = (&fx.members[ALICE], &fx.members[CAROL]);
    let core = settled_engine(&fx, ALICE, &[&relay.url]).await;
    let before = epoch(alice, &fx.group);

    core.pause_subscriptions().await.expect("pause");
    let proposal = leave_of(&fx, BOB).await;
    publish_to(&relay.url, &proposal).await;

    core.open_background_burst().await.expect("burst opens");
    assert_settled(&core, "the burst settles on the relay's answer").await;

    // The burst ingested the proposal and the eviction came due — and the
    // burst made nothing of it. The WIRE is the last oracle: Bob's proposal is
    // the only kind-445 on this circle's stream, and a burst that published the
    // eviction would add a second.
    assert!(
        poll_until_async(|| eviction_is_due(&fx)).await,
        "premise: the burst ingested the leave, and its eviction came due"
    );
    assert_nothing_made(&fx, &relay, &proposal, "a burst").await;

    // Nor can a LATER burst: bursts repeat every few minutes, so a background
    // open must not make what an earlier one left due.
    core.pause_subscriptions().await.expect("pause");
    core.open_background_burst_within(60_000, false, 0)
        .await
        .expect("second burst opens");
    assert_settled(&core, "the second burst settles on the relay's answer").await;
    // Taking the proposal in again starts its timer anew: still owed, due a
    // moment later.
    assert!(
        poll_until_async(|| eviction_is_due(&fx)).await,
        "a background open must never make the eviction an earlier one left due"
    );
    assert_nothing_made(&fx, &relay, &proposal, "a second burst").await;

    // The FOREGROUND makes it: recorded, sent through the session's own drive
    // and confirmed on the relay's OK.
    core.resume_after_background(Claim::Foreground)
        .await
        .expect("foreground re-anchor");
    assert!(
        poll_until_async(|| bob_is_evicted(&fx)).await,
        "the foreground must make the eviction a burst left due and confirm it on the \
         relay's OK — a removal that never lands leaves a member who asked to leave \
         still in the circle"
    );
    assert!(
        epoch(alice, &fx.group) == before + 1,
        "an epoch that moved is an epoch a relay acked (Rule 13)"
    );

    // And it really went out: a SECOND event is now on the wire, and the third
    // member converges from it off the relay. In the order they were sent: a
    // commit taken in ahead of its proposal is dropped for good, pinned by
    // `mdk_drops_for_good_a_commit_taken_in_before_the_proposal_it_commits`.
    let mut feed = relay.group_messages().await;
    assert_eq!(
        feed.len(),
        2,
        "the eviction commit must be ON the relay, not merely applied locally"
    );
    feed.sort_by_key(|event| event.id != proposal.id);
    let _ = takes_in(carol, &fx.group, &feed).await;
    resolve(carol, &fx.group).await;
    assert!(
        !roster(carol, &fx.group).contains(&fx.members[BOB].pubkey_hex()),
        "a third member reading the relay must converge on the post-eviction roster"
    );

    let _ = core.stop().await;
    only_loopback_was_dialled();
}

/// Asserts that `what` left Alice's circle with nothing staged or recorded for
/// the departure `proposal` asks for, and the relay with nothing but it.
async fn assert_nothing_made(
    fx: &CircleFixture,
    relay: &SeededRelay,
    proposal: &Event,
    what: &str,
) {
    assert!(
        staged(fx.admin(), &fx.group).await.is_none()
            && records_of(fx.admin(), &fx.group).await.is_empty(),
        "{what} staged or recorded the eviction commit"
    );
    let sent = relay.group_messages().await;
    assert!(
        sent.len() == 1 && sent[0].id == proposal.id,
        "{what} put something on the relay beside the proposal: a commit published in a \
         burst that may not send is the publish-before-apply window OD4-c keeps out of one"
    );
}

/// A commit a member takes in before the proposal it commits — what a relay
/// serving stored events newest-first hands a member catching up after a
/// `SelfRemove` — is dropped by MDK for good, and its redelivery is a
/// duplicate: the member stays at the old epoch with the eviction due.
///
/// Pinned because nothing on Haven's side can revive it: MDK drops the commit
/// as invalid against the candidate state at its pass's close, whether or not
/// the proposal was taken in before that close, and keeps its transport id as
/// processed (`docs/MDK_UPSTREAM_TRACKER.md` T-COMMIT-BEFORE-PROPOSAL). When
/// MDK retains such a commit until its proposal arrives, this test fails and
/// the row ends.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn mdk_drops_for_good_a_commit_taken_in_before_the_proposal_it_commits() {
    let relay = ScriptedRelay::start();
    let fx = circle_of(
        (0..3).map(|_| CircleMember::new()).collect(),
        &[relay.url()],
    )
    .await;
    let (alice, carol) = (&fx.members[ALICE], &fx.members[CAROL]);
    let before = epoch(carol, &fx.group);

    let proposal = leave_of(&fx, BOB).await;
    make_a_departure_due(alice, &fx.group, &proposal).await;
    let _ = alice.circle.drive_foreground(0).await.expect("a hold");
    assert!(
        bob_is_evicted(&fx).await,
        "premise: alice's foreground made the eviction and a relay acknowledged it"
    );
    let sent = group_messages(&relay);
    assert!(
        sent.len() == 1,
        "premise: the eviction commit is on the relay"
    );
    let commit = &sent[0];

    // Each is taken in on its own, and settled before the next.
    for event in [commit, &proposal] {
        let _ = takes_in(carol, &fx.group, std::slice::from_ref(event)).await;
        resolve(carol, &fx.group).await;
        assert!(
            took_in(carol, &fx.group, &event.id).await,
            "premise: both reach the engine, which keeps their ids as processed"
        );
    }
    let stands_where_it_was = || async {
        epoch(carol, &fx.group) == before
            && roster(carol, &fx.group).contains(&fx.members[BOB].pubkey_hex())
            && eviction_due_in(carol, &fx.group).await.is_some()
    };
    assert!(
        stands_where_it_was().await,
        "MDK applied a commit that reached the member before its proposal"
    );

    // The proposal is there now; the commit is handed over again.
    let answer = {
        let verified = VerifiedEvent::verify(commit.clone()).expect("a validly signed event");
        let mut hold = carol
            .host()
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        ingest(
            &mut hold,
            carol.host(),
            carol.circle.receive_state(),
            &verified,
            TransportDeliveryPlane::Group,
            false,
        )
        .await
        .unwrap_or_else(|_| panic!("the redelivery is answered"))
    };
    assert!(
        matches!(
            answer,
            ScreenedIngest::Ingested(ref taken) if matches!(
                taken.outcome,
                IngestOutcome::Ignored {
                    category: InputRejectionCategory::Duplicate
                }
            )
        ),
        "MDK no longer answers the redelivery of a commit it dropped as a duplicate"
    );
    resolve(carol, &fx.group).await;
    let _ = settle(carol, &fx.group).await;
    assert!(
        stands_where_it_was().await,
        "MDK took in again a commit it had dropped"
    );
    only_loopback_was_dialled();
}

/// Alice's foreground engine on `relay`, which withholds the OK of any commit
/// of her own, with no drive or NIP-77 pass under way and none asked for.
///
/// The start, the end of the stored replay and the claim each ask for one
/// drive, and two asked for before the first is taken up are one: each has
/// ended before the next is asked for, so the third to end is the last.
async fn foreground_on(fx: &CircleFixture, relay: &WithholdingRelay) -> Arc<LiveSyncCore> {
    const A_DRIVE: Duration = Duration::from_mins(1);

    relay.serve_standing.send_replace(false);
    let core = start_engine(fx, ALICE, &[&relay.url]).await;
    let drives = core.processor().for_test();
    assert!(
        drives.drives_ended(1, A_DRIVE).await,
        "premise: the start's drive ended"
    );
    relay.serve_standing.send_replace(true);
    assert_settled(&core, "the engine settles its first backlog").await;
    assert!(
        drives.drives_ended(2, A_DRIVE).await,
        "premise: the drive of a circle that is caught up ended"
    );
    // As the app does once a start returns: a session only started makes no
    // commit, so the eviction is the claimed foreground's to make.
    core.claim_foreground(Claim::Foreground).await;
    assert!(
        drives.drives_ended(3, A_DRIVE).await && drives.entry_pass_ended(A_DRIVE).await,
        "premise: the claim's drive and its NIP-77 pass ended"
    );
    assert!(
        core.processor().passes_under_way() == 0 && core.in_flight_publishes() == 0,
        "premise: the session is quiet"
    );
    Arc::new(core)
}

/// Which of the session's tasks sends the eviction. MDK draws its timer per
/// proposal: the intake waits in place for one no further off than
/// [`RECEIVE_RETICK_HORIZON`], and a later one is the next wake's.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SentBy {
    Intake,
    Drive,
}

/// Alice's foreground session with her eviction of Bob on the wire and its OK
/// withheld: the state Rule 13 forbids cutting.
struct AwaitingAnOk {
    fx: CircleFixture,
    relay: WithholdingRelay,
    core: Arc<LiveSyncCore>,
    /// Alice's epoch before the eviction.
    before: u64,
}

impl AwaitingAnOk {
    /// THROUGH THE INTAKE: Bob's leave arrives as a relay event, and `sender`
    /// sends the eviction commit it asks for. The timer is a property of the
    /// proposal, so another is drawn by a circle of its own.
    ///
    /// `settled`: a settle runs first, and the leave arrives in the window it
    /// has already passed and the pause has not yet reached its disconnect.
    async fn sent_by(sender: SentBy, settled: bool) -> Self {
        /// The timer is spread evenly over some 1.75 s and the horizon cuts
        /// that near its middle, so this many draws all on one side do not
        /// happen.
        const DRAWS: usize = 32;

        for _ in 0..DRAWS {
            let relay = WithholdingRelay::run().await;
            let fx = build_circle(3, &[&relay.url]).await;
            let core = foreground_on(&fx, &relay).await;
            let before = epoch(fx.admin(), &fx.group);
            // A QUIET settle: nothing has committed, so it returns at once and
            // pays zero.
            assert!(
                !settled
                    || tokio::time::timeout(Duration::ZERO, core.settle_before_pause())
                        .await
                        .is_ok(),
                "a quiet settle pays nothing: if it waited, the window this test is about \
                 never opened"
            );
            let proposal = leave_of(&fx, BOB).await;
            relay.publish(&proposal).await;
            if !is_sent_by(sender, &fx, &core, &relay).await {
                relay.release.send_replace(true);
                let _ = core.stop().await;
                continue;
            }
            assert!(
                core.in_flight_publishes() > 0,
                "the in-flight gauge must see the withheld commit: without the gauge the \
                 pause has nothing to block on"
            );
            assert!(
                (core.processor().passes_under_way() > 0) == (sender == SentBy::Drive),
                "premise: the commit is the other task's"
            );
            return Self {
                fx,
                relay,
                core,
                before,
            };
        }
        panic!("premise: no eviction was timed for the task under test");
    }
}

/// Whether the timer drawn leaves the eviction to `sender`; if it does, its
/// commit's OK is withheld when this returns.
///
/// Reading the schedule waits for the session, which a send holds for as long
/// as its OK is withheld: each read is raced with the send.
async fn is_sent_by(
    sender: SentBy,
    fx: &CircleFixture,
    core: &LiveSyncCore,
    relay: &WithholdingRelay,
) -> bool {
    let horizon = u64::try_from(RECEIVE_RETICK_HORIZON.as_millis()).expect("a short horizon");
    let drawn = async {
        loop {
            if let Some(wait) = eviction_due_in(fx.admin(), &fx.group).await {
                break wait;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    let beyond = tokio::select! {
        () = relay.withholds_an_ok() => false,
        wait = within("the eviction's timer", drawn) => wait > horizon,
    };
    if sender == SentBy::Drive && !beyond {
        return false;
    }
    // The intake reads the timer for itself, and may still wait for one read
    // here just past the horizon: only one due and unsent was left to the next
    // wake.
    let left = tokio::select! {
        () = relay.withholds_an_ok() => false,
        due = poll_until_async(|| eviction_is_due(fx)) => {
            assert!(due, "premise: the eviction came due");
            true
        }
    };
    if sender == SentBy::Drive && left {
        // Premise, not proof: the wake that serves a timer past the intake's
        // horizon is asked for here, once (tracker T-SCHEDULER (d)).
        core.processor().for_test().request_drive();
        relay.withholds_an_ok().await;
    }
    left == (sender == SentBy::Drive)
}

/// Pauses `core` while its commit awaits the OK `relay` withholds, and
/// releases the OK only once the pause is seen to wait for it.
async fn pause_over_a_withheld_ok(core: &Arc<LiveSyncCore>, relay: &WithholdingRelay) {
    /// Far longer than a pause with nothing to wait for takes, so one that
    /// does not wait is caught. It can only miss a fault, never invent one.
    const A_PAUSE: Duration = Duration::from_millis(500);

    let pausing = Arc::clone(core);
    let mut pause = tokio::spawn(async move { pausing.pause_subscriptions().await });
    assert!(
        poll_until(|| core.is_paused()).await,
        "premise: the pause has begun"
    );
    assert!(
        tokio::time::timeout(A_PAUSE, &mut pause).await.is_err() && core.in_flight_publishes() > 0,
        "the pause ended, or gave the commit up, while its OK was still withheld"
    );
    relay.release.send_replace(true);
    within("the pause's end", pause)
        .await
        .expect("the pause task must not panic")
        .expect("the pause must succeed");
    assert_eq!(
        core.in_flight_publishes(),
        0,
        "the gauge is zero at the instant the pause disconnected — that is the check, \
         never a duration"
    );
    assert_eq!(
        core.pool_subscription_count().await,
        0,
        "and the pause really did complete"
    );
}

/// Rule 13, driven THROUGH the intake: a pause never disconnects while an
/// auto-commit is between SEND and OK.
///
/// Bob's `SelfRemove` proposal arrives as a RELAY EVENT, so the eviction commit
/// is staged and sent by the session's own drive, exactly as it is in the field.
/// The relay accepts the proposal at once and then WITHHOLDS the OK for the
/// engine's commit, releasing it only when the pause has observably begun and
/// waits. A wall-clock hold near the sender's own OK bound would be a CI timing
/// race instead of a test.
///
/// What must hold: the pause blocks on the in-flight publish gauge, the OK is
/// then released, the commit is CONFIRMED (never rolled back), and only after
/// that does the disconnect happen.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pause_never_disconnects_while_an_auto_commit_awaits_its_ok() {
    let AwaitingAnOk {
        fx,
        relay,
        core,
        before,
    } = AwaitingAnOk::sent_by(SentBy::Drive, false).await;
    pause_over_a_withheld_ok(&core, &relay).await;

    assert!(
        poll_until_async(|| bob_is_evicted(&fx)).await,
        "the commit must be CONFIRMED, never rolled back: the pause held the socket \
         open until the gauge reached zero, so the sender saw the relay's OK. Cut \
         before it, the commit is one the relay may already have served and this \
         device cannot say so — and nothing confirms it until a later hold"
    );
    assert!(
        epoch(fx.admin(), &fx.group) == before + 1,
        "and the epoch moved, which only an acked commit may do"
    );

    let _ = core.stop().await;
    only_loopback_was_dialled();
}

/// The same for a commit the intake sends itself, its timer having fired
/// inside the wait the intake makes in place: the pause's drain of the intake
/// waits for it, and the in-flight publish gauge behind that.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pause_never_disconnects_while_the_intakes_own_commit_awaits_its_ok() {
    let AwaitingAnOk {
        fx,
        relay,
        core,
        before,
    } = AwaitingAnOk::sent_by(SentBy::Intake, false).await;
    pause_over_a_withheld_ok(&core, &relay).await;

    assert!(
        poll_until_async(|| bob_is_evicted(&fx)).await,
        "the commit the intake sent must be CONFIRMED, never rolled back"
    );
    assert!(
        epoch(fx.admin(), &fx.group) == before + 1,
        "and the epoch moved, which only an acked commit may do"
    );

    let _ = core.stop().await;
    only_loopback_was_dialled();
}

/// A commit arriving between the settle and the pause is still confirmed.
///
/// `settle_before_pause` and `pause_subscriptions` are separate calls, and the
/// window between them is exactly where a live `SelfRemove` can be ingested and
/// its eviction SENT. The gauge is therefore re-checked INSIDE the pause, after
/// the marker ack and before the disconnect — this drives that window directly:
/// the settle runs first, on a quiet session, and only THEN does the proposal
/// arrive.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_commit_arriving_between_settle_and_pause_is_still_confirmed() {
    let AwaitingAnOk {
        fx,
        relay,
        core,
        before,
    } = AwaitingAnOk::sent_by(SentBy::Drive, true).await;
    pause_over_a_withheld_ok(&core, &relay).await;

    assert!(
        poll_until_async(|| bob_is_evicted(&fx)).await,
        "a commit made AFTER settle_before_pause returned must still be confirmed: the \
         settle is a separate call, so only the gauge check INSIDE the pause can cover \
         this window"
    );
    assert!(
        epoch(fx.admin(), &fx.group) == before + 1,
        "and the epoch moved, which only an acked commit may do"
    );

    let _ = core.stop().await;
    only_loopback_was_dialled();
}

/// A burst that did not settle every endpoint advances the circle past the
/// silent relay only with that relay's debt kept (P2, Security Rule 12).
///
/// A bucket REQ is one filter over several relays while the circle holds ONE
/// anchor generation. Once the burst's backlog wait is over, the relay still
/// silent is left out of the coverage, the fast relay's `EOSE` advances the
/// cursor — and the silent relay is recorded as owing the circle its history
/// from the `since` it was asked, so the next REQ to it asks from there, and
/// nothing only it holds is skipped by the advance.
///
/// Three arms, in order: the cursor moves, and the silent relay owes a floor
/// that reaches back past the commit only it holds; the commit is really
/// there and a held-open socket delivers it; and once that relay has answered
/// a REQ that reached back to its floor, the floor is gone.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_burst_that_did_not_settle_every_endpoint_advances_only_with_the_silent_relays_floor() {
    let fast = SeededRelay::run().await;
    let (slow, _asked, gate) = gated_relay(true).await;
    let fx = build_circle(2, &[&fast.url, &slow.url]).await;
    // BOB runs the burst engine; ALICE is the admin, so she is the one who can
    // make a routing commit.
    let core = settled_engine(&fx, BOB, &[&fast.url, &slow.url]).await;
    let bob = &fx.members[BOB];
    let before = epoch(bob, &fx.group);

    core.pause_subscriptions().await.expect("pause");
    let anchored = cursor(&fx, BOB).expect("the settled start advanced the cursor");
    // Cursor values are second-granular, so the burst below has to open in a
    // LATER second for an advance to be visible at all.
    wait_for_next_second().await;

    // The peer's commit is stored on the SLOW relay alone, and that relay stops
    // answering REQs before the burst opens. It keeps the circle on a relay it
    // already listens at, so the follow it sets off moves no REQ.
    let commit = commit_to(&fx, &[&slow.url]).await;
    publish_to(&slow.url, &commit).await;
    gate.send_replace(false);

    core.open_background_burst().await.expect("burst opens");
    assert!(
        core.wait_backlog_settled().await == BacklogOutcome::TimedOut,
        "precondition: with one endpoint silent the burst cannot settle"
    );

    // ── Arm 1: the advance, and the silent relay's debt.
    assert!(
        cursor(&fx, BOB).is_some_and(|ms| ms > anchored),
        "a relay silent past the burst's wait held the circle's advance"
    );
    assert!(
        floor(&fx, BOB, &slow.url).is_some_and(|floor| floor <= secs(commit.created_at)),
        "the relay left out of the coverage owes no floor reaching back past the commit only \
         it holds: the advance would skip it"
    );
    assert!(
        epoch(bob, &fx.group) == before,
        "premise: the silent relay has handed nothing over"
    );

    // ── Arm 2: the event was really there, and a held-open socket delivers it.
    gate.send_replace(true);
    assert!(
        poll_until(|| epoch(bob, &fx.group) > before).await,
        "the slow relay's replay must reach the engine once it answers — otherwise \
         arm 1 would pass for a fixture that never published anything"
    );

    // ── Arm 3: its answer to the end of a REQ that reached back to the floor
    //    ends the floor.
    assert!(
        poll_until(|| floor(&fx, BOB, &slow.url).is_none()).await,
        "a relay that answered a REQ reaching back to its floor still owes it"
    );

    let _ = core.stop().await;
    only_loopback_was_dialled();
}

/// Has `core`'s REQs wait out the EOSE wait, and a foreground health tick
/// release what is still silent.
async fn release_the_silent(core: &LiveSyncCore) {
    core.pass_the_eose_wait_for_test();
    let _ = core
        .maintain_subscription_health(Claim::Foreground)
        .await
        .expect("the tick answers");
}

/// A relay left out of a circle's coverage is asked, by the next REQ any
/// later session sends it, from the floor it owes — never from the cursor
/// the other relays advanced (Security Rule 12). The first session's REQ to
/// the silent relay is released by a foreground health tick once the EOSE
/// wait is over; the second session's REQ to it asks from the floor, and its
/// answer ends it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_relay_left_out_of_coverage_is_asked_from_its_floor_by_the_next_session() {
    let fast = SeededRelay::run().await;
    let (slow, asked, gate) = gated_relay(false).await;
    let fx = build_circle(2, &[&fast.url, &slow.url]).await;

    let first = start_engine(&fx, BOB, &[&fast.url, &slow.url]).await;
    assert!(
        poll_until(|| asked.count() == 1).await,
        "premise: the silent relay was asked"
    );
    release_the_silent(&first).await;
    let owed =
        floor(&fx, BOB, &slow.url).expect("the silent relay owes a floor once the wait is over");
    assert!(
        poll_until(|| cursor(&fx, BOB).is_some()).await,
        "the fast relay's EOSE did not advance the circle once the silent one was left out"
    );
    let _ = first.stop().await;
    let before = asked.count();
    wait_for_next_second().await;

    gate.send_replace(true);
    let second = start_engine(&fx, BOB, &[&fast.url, &slow.url]).await;
    assert!(
        poll_until(|| asked.count() > before).await,
        "premise: the second session asked the relay"
    );
    assert!(
        asked.since(before) == Some(owed),
        "the next REQ to a relay that owes a floor asked from somewhere else"
    );
    assert!(
        poll_until(|| floor(&fx, BOB, &slow.url).is_none()).await,
        "a relay that answered a REQ reaching back to its floor still owes it"
    );
    let _ = second.stop().await;
    only_loopback_was_dialled();
}

/// Security Rule 12 across a single relay's re-issue: one relay of a
/// two-relay bucket ends the circle's REQ and is re-issued alone while the
/// other is still replaying. The re-issued relay's end of stored events
/// completes nothing: the replaying relay stays in the REQ's coverage, so
/// past the wait it is released owing the circle a floor, and the next
/// session asks it from there and gets the event only it held.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_single_relays_reissue_keeps_the_buckets_other_relays_in_coverage() {
    let (slow, asked, gate) = gated_relay(false).await;
    // A relay reads nothing more on a connection whose REQ it is holding, so
    // what it was sent is counted in front of it.
    let slow_front = Arc::new(RecordingFront::start(&slow.url));
    // Ends the first REQ it is given, once the other relay has its own, and
    // serves every later one: what the other relay was asked by then is what
    // it was asked before any re-issue.
    let asked_of_the_closer = Asked::default();
    let asked_before_the_reissue = Arc::new(OnceLock::new());
    let closer = {
        let (asked, slow) = (asked_of_the_closer.clone(), Arc::clone(&slow_front));
        let before = Arc::clone(&asked_before_the_reissue);
        SeededRelay::judging(move |query| {
            if asked.note(query) && asked.count() == 1 {
                let slow_was_asked = tokio::task::block_in_place(|| {
                    Handle::current().block_on(poll_until(|| standing_reqs(&slow) > 0))
                });
                if slow_was_asked {
                    let _ = before.set(standing_reqs(&slow));
                }
                Admits::Refuse
            } else {
                Admits::Serve
            }
        })
        .await
    };
    let fx = build_circle(2, &[&closer.url, slow_front.url()]).await;
    let alice = &fx.members[ALICE];
    // The event only the replaying relay holds, and one the re-issued relay
    // serves on its replay. A seal is sent to every relay of the circle, so
    // what each of them holds is set once both are made.
    let only_slow = sealed_by(alice, &fx.group, 61.25).await;
    let replayed = sealed_by(alice, &fx.group, 62.25).await;
    slow.hold_only(std::slice::from_ref(&only_slow)).await;
    closer.hold_only(&[replayed]).await;

    let first = LiveSyncCore::new_local(Arc::clone(&fx.members[BOB].circle));
    let mut bus = first.bus().subscribe();
    first
        .start(&[spec(&fx, &[&closer.url, slow_front.url()])], &[])
        .await
        .expect("the first session starts");
    // The closing relay was re-issued and replayed. Then a live event after
    // that replay: one connection's frames are ingested in order, so once it is
    // delivered the re-issued REQ's end of stored events has been processed.
    let _ = until_location(&mut bus, alice, 62.25).await;
    assert!(
        asked_of_the_closer.count() >= 2,
        "premise: the closing relay was re-issued"
    );
    let _ = sealed_by(alice, &fx.group, 63.25).await;
    let _ = until_location(&mut bus, alice, 63.25).await;
    assert!(
        asked_before_the_reissue.get() == Some(&standing_reqs(&slow_front)),
        "the re-issue of the closing relay's REQ asked the other relay again"
    );

    release_the_silent(&first).await;
    let owed = floor(&fx, BOB, slow_front.url()).expect(
        "a relay still replaying when another was re-issued owes no floor: it was dropped \
         from the coverage",
    );
    let _ = first.stop().await;
    assert!(
        !took_in(&fx.members[BOB], &fx.group, &only_slow.id).await,
        "premise: the event only the replaying relay holds has not been handed over"
    );
    let before = asked.count();

    gate.send_replace(true);
    let second = LiveSyncCore::new_local(Arc::clone(&fx.members[BOB].circle));
    let mut bus = second.bus().subscribe();
    second
        .start(&[spec(&fx, &[&closer.url, slow_front.url()])], &[])
        .await
        .expect("the second session starts");
    let _ = until_location(&mut bus, alice, 61.25).await;
    assert!(
        asked.since(before) == Some(owed),
        "the next REQ to the relay that owes a floor asked from somewhere else"
    );
    let _ = second.stop().await;
    only_loopback_was_dialled();
}

/// The foreground releases a connected relay that never ends its replay
/// `EOSE_WAIT` after the REQ, with no burst and no health tick: the circle
/// advances and the relay owes it a floor (Security Rule 12), instead of the
/// silent relay holding the circle until the next tick.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_foreground_releases_a_silent_relay_after_the_eose_wait_without_a_tick() {
    let fast = SeededRelay::run().await;
    let (slow, asked, _gate) = gated_relay(false).await;
    let fx = build_circle(2, &[&fast.url, &slow.url]).await;
    let core = start_engine(&fx, BOB, &[&fast.url, &slow.url]).await;
    core.claim_foreground(Claim::Foreground).await;
    assert!(
        poll_until(|| asked.count() > 0).await,
        "premise: the silent relay was asked"
    );
    assert!(
        poll_until(|| floor(&fx, BOB, &slow.url).is_some()).await,
        "a silent relay held the foreground past the EOSE wait: nothing released it"
    );
    assert!(
        poll_until(|| cursor(&fx, BOB).is_some()).await,
        "the circle did not advance once the silent relay was released"
    );
    let _ = core.stop().await;
    only_loopback_was_dialled();
}

/// A background burst after a pause waits on no relay that is not connected:
/// with one live relay and one refused loopback port in the circle's list,
/// its backlog wait settles on the live relay's answer instead of running out
/// its whole budget on the other.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_burst_waits_on_no_relay_that_is_not_connected() {
    let live = SeededRelay::run().await;
    let fx = build_circle(2, &[&live.url, REFUSES]).await;
    let core = start_engine(&fx, BOB, &[&live.url, REFUSES]).await;
    core.pause_subscriptions().await.expect("pause");

    core.open_background_burst().await.expect("burst opens");
    assert_settled(&core, "a burst waited on a relay that is not connected").await;
    let _ = core.stop().await;
    only_loopback_was_dialled();
}

/// Nor on an inbox relay that is not connected: the inbox REQ a re-anchor
/// issues to a relay the pool only queued it for is waited on by nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_resume_waits_on_no_inbox_relay_that_is_not_connected() {
    let live = SeededRelay::run().await;
    let fx = build_circle(2, &[&live.url]).await;
    let core = LiveSyncCore::new_local(Arc::clone(&fx.members[BOB].circle));
    core.start(
        &[spec(&fx, &[&live.url])],
        &[live.url.clone(), REFUSES.to_owned()],
    )
    .await
    .expect("the engine starts");
    core.pause_subscriptions().await.expect("pause");

    core.resume_after_background(Claim::Foreground)
        .await
        .expect("the re-anchor opens");
    assert_settled(
        &core,
        "a re-anchor waited on an inbox relay that is not connected",
    )
    .await;
    let _ = core.stop().await;
    only_loopback_was_dialled();
}

/// A burst open racing a draining pause waits for the clear.
///
/// The pause holds the lifecycle lock for its WHOLE call — sweep, marker drain,
/// gauge, disconnect — so an open cannot slip in mid-pause and register entries
/// the marker then wipes on its way out. The observable is that the burst really
/// receives: a peer location published after the open reaches the engine.
///
/// The lock is only half of it, and only this half. A pause whose marker ack
/// TIMED OUT releases the lock with that marker still queued, and no lock can
/// order what happens then — that case is
/// `session::tests::a_marker_from_an_abandoned_pause_never_wipes_the_next_bursts_router`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_burst_open_racing_a_draining_pause_waits_for_the_clear() {
    let relay = SeededRelay::run().await;
    let fx = build_circle(2, &[&relay.url]).await;
    let core = Arc::new(settled_engine(&fx, ALICE, &[&relay.url]).await);

    // Start the pause and the open together, from separate tasks.
    let pausing = Arc::clone(&core);
    let pause = tokio::spawn(async move { pausing.pause_subscriptions().await });
    let opening = Arc::clone(&core);
    let open = tokio::spawn(async move { opening.open_background_burst().await });

    within("the pause's end", pause)
        .await
        .expect("pause task")
        .expect("the pause must succeed");
    within("the open's end", open)
        .await
        .expect("open task")
        .expect("the open must succeed");

    // Whichever won the lock, the engine must end in a state that RECEIVES: if
    // the open lost, the caller sees a paused engine and opens again; if it won,
    // its router entries must have survived the pause's marker.
    if core.is_paused() {
        core.open_background_burst()
            .await
            .expect("a burst opens after the pause completed");
    }
    assert_settled(&core, "the burst settles on the relay's answer").await;

    // An open whose router entries were wiped leaves an engine that believes it
    // is subscribed and receives nothing.
    let mut bus = core.bus().subscribe();
    let bob = &fx.members[BOB];
    let _ = sealed_by(bob, &fx.group, 7.0).await;
    let _ = until_location(&mut bus, bob, 7.0).await;

    let _ = core.stop().await;
    only_loopback_was_dialled();
}
