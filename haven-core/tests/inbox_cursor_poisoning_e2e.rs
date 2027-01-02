//! Inbox (`kind:1059`) sync-cursor integrity against UNAUTHENTICATED input: the
//! companion to `cursor_poisoning_e2e.rs`, which covers the `kind:445` group
//! stream.
//!
//! # What a gift wrap says about itself
//!
//! A gift wrap is routed by a `#p` tag carrying the recipient's public key,
//! which is public by design, and is authored by a throwaway ephemeral key *by
//! construction* (NIP-59). **Nothing binds the outer `created_at` to the
//! payload**, so the date of a wrap that reaches this device is whatever its
//! sender wrote, whoever that is.
//!
//! # What these gates assert
//!
//! The inbox cursor advances on exactly one signal: the inbox REQ's own
//! `EOSE`, redeemed against the LOCAL clock reading taken when that REQ was
//! issued (`live_sync::anchor::InboxAnchor`). A gift wrap's `created_at` enters
//! in NO direction — it is not even carried across the FFI boundary.
//!
//! [`since_for_stream`] caps the derived REQ floor at `now`, so a cursor above
//! the wall clock would pin every later inbox floor at `now` — and NIP-59
//! *requires* gift wraps to be backdated (by up to 48 h), so a floor at `now`
//! admits none of them. So the gates come in matched pairs, as in the group
//! file:
//!
//! * a future-dated wrap moves the cursor nowhere near its own timestamp; and
//! * the plane still advances on its own trusted signal, so the first half is
//!   the anchor refusing a remote number and not a cursor that never advances.
//!
//! Plus two durable properties: the anchored cursor survives a restart, and a
//! cursor that reads ahead of the local clock — a clock set back is enough to
//! leave one — is REPAIRED on the next session start rather than left pinned.
//!
//! # The other half: the floor must stay LOW ENOUGH
//!
//! Everything above is about a floor pushed too HIGH. The bounded re-subscribe
//! lookback (`INBOX_RESUBSCRIBE_LOOKBACK_SECS`) moves the floor deliberately
//! upward — a re-anchor asks for 96 h, not 7 days — so the last gates in this
//! file assert the opposite direction: what the narrowed window must still
//! reach. They are in this file because the two directions have to be read
//! together.

mod catchup_world;
mod helpers;

use std::future::Future;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use catchup_world::{world, OnlyLoopback};
use haven_core::circle::CircleManager;
use haven_core::relay::cursor::{
    since_for_stream, SubscribePhase, INBOX_GIFTWRAP_LOOKBACK_SECS,
    INBOX_RESUBSCRIBE_LOOKBACK_SECS, STREAM_INBOX_1059,
};
use haven_core::relay::live_sync::{Claim, LiveSyncCore, LiveSyncEvent, StopOutcome};
use haven_core::relay::scripted_relay::ScriptedRelay;
use haven_core::util::unix_now_secs as now_secs;
use helpers::signals::{signed_at, until_welcome, within};
use helpers::CircleMember;
use nostr::prelude::{
    Event, EventBuilder, EventId, Filter, Keys, Kind, PublicKey, RelayUrl, Tag, Timestamp,
};
use nostr_memory::prelude::{MemoryDatabase, NostrDatabase as _};
use nostr_sdk::local_relay::{LocalRelay, QueryPolicy, QueryPolicyResult};
use nostr_sdk::prelude::Client;
use tokio::sync::{broadcast, Notify};

/// A day before `start`'s own clock read, which the EOSE anchor — the REQ's
/// open time — clears by a day: the cursor's first write is that anchor
/// (`start` seeds no inbox cursor), and a reading above this bound can only
/// be it.
const COLD_SEED_LOOKBACK_SECS: i64 = 86_400;

/// A device with no circle, and the identity its inbox is asked for. Nothing it
/// does may reach a host but loopback.
fn device() -> (CircleMember, OnlyLoopback) {
    let _ = world();
    (CircleMember::running(), OnlyLoopback)
}

/// A live session over `device`'s stores.
fn session(device: &CircleMember) -> LiveSyncCore {
    LiveSyncCore::new_local(Arc::clone(&device.circle))
}

fn inbox_cursor(circle: &CircleManager) -> Option<i64> {
    circle
        .read_sync_cursor(STREAM_INBOX_1059)
        .expect("cursor read")
}

/// A `kind:1059` routed at `recipient`'s `#p` tag, minted by a throwaway key
/// that belongs to nobody, at a `created_at` of the caller's choosing.
///
/// Deliberately NOT a real NIP-59 wrap: nothing in the receive path being
/// gated here looks at the ciphertext. The relay routes on `#p` and the kind,
/// the live worker hands the JSON to the consumer, and the cursor question —
/// the only thing under test — is settled before any peel is attempted. Using
/// an opaque body keeps the fixture to the two fields a sender actually
/// controls: the routing tag and the timestamp.
fn routed_giftwrap_at(recipient: PublicKey, created_at_secs: i64) -> Event {
    signed_at(
        EventBuilder::new(Kind::GiftWrap, "b3BhcXVl").tags([Tag::public_key(recipient)]),
        &Keys::generate(),
        Timestamp::from(u64::try_from(created_at_secs).unwrap()),
    )
}

/// Sends `event` to the relay at `url` over a socket, which hands it to every
/// live subscription it matches.
async fn publish(url: &str, event: &Event) {
    let publisher = Client::builder().build();
    publisher.add_relay(url).await.unwrap();
    publisher.connect().await;
    let sent = publisher.send_event(event).await.expect("publish");
    assert!(
        !sent.success.is_empty(),
        "premise: the relay took the event"
    );
}

/// Waits until every wrap in `expected` has surfaced as a `Welcome`.
///
/// Plural because a fixture set that differs only in `created_at` is exactly how
/// a lookback WIDTH is probed: one arrival cannot tell "both were fetched" from
/// "the shallower one was".
async fn until_welcomes(bus: &mut broadcast::Receiver<LiveSyncEvent>, expected: &[EventId]) {
    let mut missing = expected.to_vec();
    within("every expected gift wrap", async {
        while !missing.is_empty() {
            let said = bus.recv().await.expect("the bus drops and loses nothing");
            if let LiveSyncEvent::Welcome { gift_wrap_json } = said {
                let wrap = Event::from_json(&gift_wrap_json).expect("a gift wrap");
                missing.retain(|id| *id != wrap.id);
            }
        }
    })
    .await;
}

/// The inbox cursor once an inbox REQ's end of stored events has written one
/// above `floor`.
async fn anchored_above(engine: &LiveSyncCore, circle: &CircleManager, floor: i64) -> i64 {
    within(
        "the inbox REQ's end of stored events advancing the cursor",
        engine.settles_until_for_test(|| inbox_cursor(circle).is_some_and(|ms| ms > floor)),
    )
    .await;
    inbox_cursor(circle).expect("a cursor above the floor")
}

/// THE GATE. A gift wrap dated far in the future is delivered on the inbox
/// subscription; the persisted cursor must land on the REQ's own local open
/// time, nowhere near the wrapper's timestamp — and the derived REQ floor must
/// keep its full per-phase lookback rather than collapsing to `now`.
///
/// Both halves matter. The first is the anchor refusing the remote number; the
/// second is the consequence, asserted directly, so a
/// future change that keeps the cursor "small enough" but still ahead of the
/// clock cannot pass.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_future_dated_gift_wrap_never_pushes_the_inbox_cursor_past_the_local_clock() {
    let relay = InboxRelay::run().await;
    let url = relay.url.clone();

    let (device, _loopback) = device();
    let circle = Arc::clone(&device.circle);
    let own = device.keys.public_key();

    // A year ahead: far enough that no clock-skew tolerance anywhere could
    // excuse it, and far enough that `cursor - 7d` is still in the future.
    let forged_secs = now_secs() + 365 * 86_400;
    let forged = routed_giftwrap_at(own, forged_secs);
    relay.seed(&forged).await;

    let opened_at = now_secs();
    let engine = session(&device);
    // Subscribe BEFORE start so the stored replay cannot be missed.
    let mut bus = engine.bus().subscribe();
    engine
        .start(&[], std::slice::from_ref(&url))
        .await
        .expect("start session");
    let after_start = now_secs();

    // Anti-vacuity, the load-bearing one: the forged wrap must actually reach
    // the receive path. If the relay never served it (or the `#p` filter never
    // matched), every cursor assertion below would hold for the trivial reason
    // that nothing was delivered.
    until_welcome(&mut bus, &forged.id).await;

    // The EOSE anchor writes the inbox cursor at the REQ's open time, at or
    // after `opened_at`; comparing against a fixed bound a day below the clock
    // read once `start` returned, rather than a read-back, keeps the
    // anti-vacuity check race-free — by the time the welcome above surfaced,
    // the EOSE may already have landed.
    let max_cold_seed_ms = (after_start - COLD_SEED_LOOKBACK_SECS) * 1000;
    let advanced = anchored_above(&engine, &circle, max_cold_seed_ms).await;

    // That it came at all is the anti-vacuity: the advance still happens on its
    // own trusted signal. Without it the assertions below would pass just as
    // well if the inbox advance had been deleted outright.

    // THE INVARIANT.
    let settled = now_secs();
    assert!(
        advanced <= settled * 1000,
        "the inbox cursor must never sit above the local wall clock: got \
         {advanced} ms against a clock of {settled} s, with a delivered wrap \
         dated {forged_secs} s"
    );
    assert!(
        advanced >= opened_at * 1000,
        "and it must land on the REQ's own local open time ({opened_at} s), \
         not below it: {advanced} ms"
    );
    assert!(
        advanced < forged_secs * 1000,
        "the wrapper's remotely-chosen created_at ({forged_secs} s) must not \
         appear in the cursor at all: {advanced} ms"
    );

    // THE CONSEQUENCE, asserted directly, in BOTH phases. A cursor ahead of the
    // clock collapses the inbox lookback to nothing, and NIP-59 backdates every
    // genuine wrap by up to 48h — so a floor at `now` hides even one published
    // this second. The two phases buy different widths, and each
    // has to keep its own: a `Resubscribe`-only check would
    // leave every cold start unguarded, and vice versa.
    for (phase, lookback) in [
        (SubscribePhase::Initial, INBOX_GIFTWRAP_LOOKBACK_SECS),
        (SubscribePhase::Resubscribe, INBOX_RESUBSCRIBE_LOOKBACK_SECS),
    ] {
        let floor = since_for_stream(STREAM_INBOX_1059, advanced, phase, settled);
        assert!(
            floor <= settled - lookback + 60,
            "the derived inbox REQ floor must keep {phase:?}'s full {lookback} s \
             lookback (expected ≈ {}, got {floor}); a floor pinned at {settled} \
             would filter out every NIP-59-backdated invitation, permanently",
            settled - lookback,
        );
    }

    let _ = engine.stop().await;
}

/// A gift wrap delivered LIVE — after this generation's EOSE has been redeemed
/// — must move the cursor nowhere.
///
/// The generation's one advance is already spent, and a live delivery carries no
/// completeness claim of its own: every arriving wrap re-raising the cursor to
/// its own timestamp would let any sender move it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_live_gift_wrap_after_eose_moves_the_inbox_cursor_nowhere() {
    let relay = InboxRelay::run().await;
    let url = relay.url.clone();

    let (device, _loopback) = device();
    let circle = Arc::clone(&device.circle);
    let own = device.keys.public_key();

    let engine = session(&device);
    engine
        .start(&[], std::slice::from_ref(&url))
        .await
        .expect("start session");
    let after_start = now_secs();

    // Against a fixed bound, not a read-back: a read-back taken after the
    // EOSE has already landed would sample the advanced value and make the
    // precondition trivially false. See the first test.
    let max_cold_seed_ms = (after_start - COLD_SEED_LOOKBACK_SECS) * 1000;
    let _ = anchored_above(&engine, &circle, max_cold_seed_ms).await;
    // An hour below the clock, so that an advance to any reading of it shows,
    // whatever second the wrap arrives in. This session's one advance is
    // spent: nothing but a delivery is left to raise it.
    let lowered = (now_secs() - 3600) * 1000;
    assert!(
        circle
            .clamp_sync_cursor_down_to(STREAM_INBOX_1059, lowered)
            .expect("the cursor is lowered"),
        "premise: the anchored cursor stood above the lowered one"
    );
    let live_secs = now_secs() + 86_400;
    assert!(
        now_secs() * 1000 >= lowered + 1000 && live_secs * 1000 > lowered,
        "precondition: the clock and the live wrap's date must both stand above \
         the cursor, or a per-event advance to either would be invisible here"
    );
    let mut bus = engine.bus().subscribe();
    let live = routed_giftwrap_at(own, live_secs);
    publish(&url, &live).await;
    // The worker is serial: once a wrap published after the live one has
    // surfaced, the live one's handling has ended, so a cursor it moved has
    // already moved. A window of wall clock would pass if it moved late.
    until_welcome(&mut bus, &live.id).await;
    let sentinel = routed_giftwrap_at(own, live_secs);
    publish(&url, &sentinel).await;
    until_welcome(&mut bus, &sentinel.id).await;

    assert_eq!(
        inbox_cursor(&circle),
        Some(lowered),
        "a delivered gift wrap must move the inbox cursor NOWHERE: its outer \
         created_at ({live_secs} s) is chosen by whoever wrapped it, and a wrap \
         that reaches this subscription costs one encryption to a published npub"
    );

    let _ = engine.stop().await;
}

/// The anchored advance persists across a session restart and never regresses —
/// and a second session does not re-advance past what it earned.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_anchored_inbox_cursor_survives_a_restart() {
    let relay = InboxRelay::run().await;
    let url = relay.url.clone();

    let (device, _loopback) = device();
    let circle = Arc::clone(&device.circle);
    let own = device.keys.public_key();

    relay
        .seed(&routed_giftwrap_at(own, now_secs() + 365 * 86_400))
        .await;

    let engine1 = session(&device);
    engine1
        .start(&[], std::slice::from_ref(&url))
        .await
        .expect("start session 1");
    // A day below the clock read once `start` returned — see the first test.
    let max_cold_seed_ms = (now_secs() - COLD_SEED_LOOKBACK_SECS) * 1000;
    let advanced = anchored_above(&engine1, &circle, max_cold_seed_ms).await;
    // Rule 14 (single live session per MLS DB): session 2 re-opens the SAME
    // store, so session 1's supervisor tasks must be joined first.
    assert_ne!(
        engine1.stop().await,
        StopOutcome::TimedOut,
        "session 1 must be fully drained before session 2 opens the same store"
    );
    assert_eq!(
        inbox_cursor(&circle),
        Some(advanced),
        "the anchored cursor must persist across a session teardown"
    );

    // Reopen the STORE, not just the session: the persisted value has to come
    // back off disk. The engine holds its own `Arc<CircleManager>`, so it has to
    // go too before the Rule-14 single-session guard lets the file be reopened.
    drop(engine1);
    drop(circle);
    let device = device.reopen();
    let reopened = Arc::clone(&device.circle);
    assert_eq!(
        inbox_cursor(&reopened),
        Some(advanced),
        "and across a full process restart"
    );

    let engine2 = session(&device);
    engine2
        .start(&[], std::slice::from_ref(&url))
        .await
        .expect("start session 2");
    // Its EOSE is taken in after every wrap it replayed, the future-dated one
    // included: whatever the replay could do to the cursor is done by then.
    let relay_url = RelayUrl::parse(&url).expect("a relay url");
    within(
        "the end of session 2's inbox REQ",
        engine2.settles_until_for_test(|| engine2.endpoint_settled_for_test(&relay_url)),
    )
    .await;
    let after_restart = inbox_cursor(&reopened).expect("cursor present");
    assert!(
        after_restart >= advanced,
        "a restart must never regress the persisted cursor: {after_restart} ms \
         < {advanced} ms"
    );
    assert!(
        after_restart <= now_secs() * 1000,
        "and the replayed future-dated wrap must not drag it above the clock on \
         the second pass either: {after_restart} ms"
    );

    let _ = engine2.stop().await;
}

/// A cursor that reads ahead of the local clock — a clock set back is enough to
/// leave one — is repaired on the next session start.
///
/// The advance path is monotonic-max, so nothing in it can ever bring such a
/// value back down: without this repair every later REQ floor stays at `now`
/// until the clock catches up.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cursor_ahead_of_the_local_clock_is_repaired_on_the_next_start() {
    let relay = InboxRelay::run().await;
    let url = relay.url.clone();

    let (device, _loopback) = device();
    let circle = Arc::clone(&device.circle);

    // A year ahead.
    let ahead_secs = now_secs() + 365 * 86_400;
    circle
        .advance_sync_cursor(STREAM_INBOX_1059, ahead_secs * 1000)
        .expect("plant a cursor ahead of the clock");

    // Precondition: this really is the failure mode. With the cursor a year
    // ahead, the derived REQ floor collapses onto `now` — and NIP-59 backdates
    // every genuine wrap, so a floor at `now` filters all of them out.
    let before = now_secs();
    assert_eq!(
        since_for_stream(
            STREAM_INBOX_1059,
            ahead_secs * 1000,
            SubscribePhase::Initial,
            before
        ),
        before,
        "precondition: a future cursor must pin the floor at `now`, or there is \
         nothing to repair"
    );

    let engine = session(&device);
    engine
        .start(&[], std::slice::from_ref(&url))
        .await
        .expect("start session");

    let repaired = inbox_cursor(&circle).expect("cursor present");
    let after = now_secs();
    assert!(
        repaired <= after * 1000,
        "the cursor must be clamped back to the local clock on start: \
         got {repaired} ms against a clock of {after} s"
    );
    assert!(
        repaired < ahead_secs * 1000,
        "precondition: the clamp must actually have moved it off {ahead_secs} s"
    );
    for (phase, lookback) in [
        (SubscribePhase::Initial, INBOX_GIFTWRAP_LOOKBACK_SECS),
        (SubscribePhase::Resubscribe, INBOX_RESUBSCRIBE_LOOKBACK_SECS),
    ] {
        let floor = since_for_stream(STREAM_INBOX_1059, repaired, phase, after);
        assert!(
            floor <= after - lookback + 60,
            "and the repaired cursor must restore {phase:?}'s full {lookback} s \
             lookback (expected ≈ {}, got {floor})",
            after - lookback,
        );
    }

    let _ = engine.stop().await;
}

/// A session start never LOWERS a healthy inbox cursor.
///
/// The complement of the test above, and the reason the repair is a conditional
/// UPDATE rather than a reset: "re-floor the inbox cursor on every start" would
/// also undo a cursor ahead of the clock, and would silently re-open a window the device had
/// already closed on every launch — the same availability failure from the
/// other side, self-inflicted every time the app opens.
///
/// The narrower "conditional, not unconditional" property is pinned at the
/// storage layer (`sync_cursor_clamp_lowers_only_a_cursor_above_the_bound`),
/// where it is observable: end-to-end, an unconditional clamp to `now` and the
/// legitimate EOSE advance to `now` land on the same value.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_start_never_lowers_a_healthy_inbox_cursor() {
    let relay = InboxRelay::run().await;
    let url = relay.url.clone();

    let (device, _loopback) = device();
    let circle = Arc::clone(&device.circle);

    // A perfectly ordinary cursor: an hour old, comfortably below the clock.
    let healthy_ms = (now_secs() - 3600) * 1000;
    circle
        .advance_sync_cursor(STREAM_INBOX_1059, healthy_ms)
        .expect("plant a healthy cursor");

    let engine = session(&device);
    engine
        .start(&[], std::slice::from_ref(&url))
        .await
        .expect("start session");

    // Read it immediately, before the EOSE anchor can legitimately raise it.
    let after_start = inbox_cursor(&circle).expect("cursor present");
    assert!(
        after_start >= healthy_ms,
        "the future-cursor repair must leave a healthy cursor alone: \
         {after_start} ms < {healthy_ms} ms"
    );

    let _ = engine.stop().await;
}

// ---------------------------------------------------------------------------
// The bounded re-subscribe lookback: what the narrowed floor must still reach.
// ---------------------------------------------------------------------------

/// NIP-59's maximum backdate, read from the PINNED CRATE, not written down: a
/// sender subtracts a uniform offset below it from the wrapper's build time, so
/// this is the largest gap a conformant sender can put between a wrap's ARRIVAL
/// and its `created_at`. A bump that widens it makes the fixtures below reach
/// past the bound and these gates go red — which is the whole point of not
/// hard-coding 172 800.
fn max_nip59_backdate_secs() -> i64 {
    i64::try_from(transport_nostr_adapter::NIP59_TIMESTAMP_TWEAK_SECS)
        .expect("the tweak range fits in i64")
}

/// Records the `since` of every `kind:1059` REQ the relay is asked to serve.
///
/// A `QueryPolicy` runs on the REQ itself, before any event is matched, so it
/// observes the FILTER this device actually put on the wire — the only place
/// the derived floor is observable from outside `haven-core`. Reading the
/// delivered events instead could not tell "asked for 96 h" from "asked for 7
/// days and the extra five days happened to be empty".
#[derive(Debug, Default)]
struct InboxReqs {
    /// One entry per inbox REQ, in arrival order. `None` = a REQ with no
    /// `since` at all, i.e. the forbidden "send all history" window.
    seen: Mutex<Vec<Option<i64>>>,
    heard: Notify,
}

impl InboxReqs {
    /// Records `query` when it asks for gift wraps, and says whether it does.
    fn hear(&self, query: &Filter) -> bool {
        let inbox = query
            .kinds
            .as_ref()
            .is_some_and(|kinds| kinds.contains(&Kind::GiftWrap));
        if inbox {
            let since = query
                .since
                .map(|t| i64::try_from(t.as_secs()).unwrap_or(i64::MAX));
            self.seen.lock().expect("recorder mutex").push(since);
            self.heard.notify_waiters();
        }
        inbox
    }

    /// The inbox REQ floors recorded, oldest first, once there are `count`.
    async fn until(&self, count: usize) -> Vec<Option<i64>> {
        within("the inbox REQs", async {
            loop {
                // Armed before the read, so a REQ recorded in between still
                // wakes it.
                let heard = self.heard.notified();
                tokio::pin!(heard);
                heard.as_mut().enable();
                let seen = self.seen.lock().expect("recorder mutex").clone();
                if seen.len() >= count {
                    return seen;
                }
                heard.await;
            }
        })
        .await
    }
}

#[derive(Debug)]
struct RecordInboxSince(Arc<InboxReqs>);

impl QueryPolicy for RecordInboxSince {
    fn admit_query<'a>(
        &'a self,
        query: &'a mut Filter,
        _addr: &'a SocketAddr,
    ) -> Pin<Box<dyn Future<Output = QueryPolicyResult> + Send + 'a>> {
        self.0.hear(query);
        Box::pin(async { QueryPolicyResult::Accept })
    }
}

/// An inbox relay whose store the test seeds DIRECTLY and whose inbox REQ
/// floors it records.
///
/// Seeding through the shared `MemoryDatabase` rather than over a socket is
/// what makes these gates about the REQ FLOOR: a relay pushes an event to a
/// live subscription when a client hands it one over the wire, so an event that
/// never crossed a socket has no live-delivery path at all. The only way it can
/// reach the device is a REQ whose `since` admits it — which is exactly the
/// number under test. (Same construction as `catchup_sweep_e2e::SeededRelay`.)
struct InboxRelay {
    _relay: LocalRelay,
    url: String,
    db: Arc<MemoryDatabase>,
    reqs: Arc<InboxReqs>,
}

impl InboxRelay {
    async fn run() -> Self {
        let _ = haven_core::relay::allow_ws_loopback_for_test();
        let reqs = Arc::new(InboxReqs::default());
        let db = Arc::new(MemoryDatabase::unbounded());
        let relay = LocalRelay::builder()
            .database(Arc::clone(&db))
            .query_policy(RecordInboxSince(Arc::clone(&reqs)))
            .build();
        relay.run().await.expect("local relay runs");
        let url = relay.url().await.to_string();
        Self {
            _relay: relay,
            url,
            db,
            reqs,
        }
    }

    /// Stores `event` verbatim, bypassing the socket. A rejected save would
    /// make every assertion below hold for the wrong reason, so it is asserted.
    async fn seed(&self, event: &Event) {
        assert!(
            self.db.save_event(event).await.expect("seed").is_success(),
            "the relay must really hold the seeded wrap, or the fetch under \
             test has nothing to fetch"
        );
    }
}

/// Starts an engine on `relays` with no circles and waits for the inbox anchor
/// to redeem its first EOSE and for every relay's own EOSE, returning the
/// engine and the cursor (ms) it landed on.
///
/// `planted_cursor_secs` is written first so the FIRST REQ's floor is an exact
/// number the caller chose, rather than one derived from `start`'s own clock
/// read.
async fn engine_anchored_on(
    device: &CircleMember,
    relays: &[String],
    planted_cursor_secs: i64,
) -> (LiveSyncCore, i64) {
    let planted_ms = planted_cursor_secs * 1000;
    let circle = &device.circle;
    circle
        .advance_sync_cursor(STREAM_INBOX_1059, planted_ms)
        .expect("plant a healthy cursor");

    let engine = session(device);
    engine.start(&[], relays).await.expect("start session");

    let anchored = anchored_above(&engine, circle, planted_ms).await;
    // The first EOSE advances the cursor; every other relay owes the inbox the
    // `since` it was asked until its own EOSE (Security Rule 12), and the next
    // REQ asks a relay still owing from there.
    let every_relay_answered = || {
        relays.iter().all(|url| {
            let key = RelayUrl::parse(url).expect("a relay url");
            circle.inbox_floor_for_test(key.as_str()).is_none()
        })
    };
    within(
        "every inbox relay's end of the first REQ",
        engine.settles_until_for_test(every_relay_answered),
    )
    .await;
    (engine, anchored)
}

/// THE BOUND. A re-anchor asks for 4 days; only a store with no inbox
/// cursor at all asks for seven days
/// (`a_first_ever_start_with_no_cursor_asks_for_seven_days`).
///
/// Asserted at the RELAY, on the filter this device put on the wire, and by
/// EXACT VALUE — "narrower than before" would pass just as well for a bound of
/// one second, which would drop every conformant invitation.
///
/// Why it matters beyond bytes: the foreground resume, every relay-`CLOSED`
/// repair and the 15-minute health tick all re-anchor, so at 7 days this device
/// re-advertises the one query that links its npub to itself — and replays a
/// week of gift wraps — several times an hour.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_resubscribe_asks_for_ninety_six_hours_never_seven_days() {
    let relay = InboxRelay::run().await;

    let (device, _loopback) = device();

    let planted_secs = now_secs() - 600;
    let (engine, anchored_ms) =
        engine_anchored_on(&device, std::slice::from_ref(&relay.url), planted_secs).await;

    engine
        .resume_after_background(Claim::Foreground)
        .await
        .expect("re-anchor succeeds");
    let seen = relay.reqs.until(2).await;

    assert_eq!(
        seen.len(),
        2,
        "precondition: exactly two inbox REQs — the start's and the re-anchor's \
         — must have reached the relay; got {seen:?}"
    );
    // Against LITERAL widths, deliberately. An expectation written as
    // `cursor - INBOX_RESUBSCRIBE_LOOKBACK_SECS` moves with the constant, so it
    // would keep passing for a bound of zero — the value that drops every
    // conformant invitation.
    assert_eq!(
        seen[0],
        Some(planted_secs - 345_600),
        "a start over an ALREADY-KNOWN cursor is a re-anchor too: the cursor \
         outlives the process, so it — not the freshness of the engine — is \
         what decides the width"
    );
    assert_eq!(
        seen[1],
        Some(anchored_ms.div_euclid(1000) - 345_600),
        "and the RE-ANCHOR asks from its own anchored cursor minus 96 h — \
         exactly, not approximately"
    );

    let seven_day_floor = anchored_ms.div_euclid(1000) - 604_800;
    assert!(
        seen[1].expect("a since is always present") > seven_day_floor,
        "the re-anchor must NOT replay seven days ({seven_day_floor}); that \
         replay rode every foreground resume, every CLOSED repair and every \
         health tick"
    );

    let _ = engine.stop().await;
}

/// The seven days, where they are actually spent: a store with NO inbox cursor.
///
/// This is the one width that can recover a wrap backdated further than 96 h,
/// and it is the width `CircleStorage::PROCESSED_GIFT_WRAP_RETENTION_SECS` is
/// derived from, so it needs its own wire-level gate rather than riding on the
/// first REQ of a fixture that plants a cursor.
///
/// A two-sided bound, not an equality: the floor is `start`'s OWN clock read
/// minus the lookback, and the two readings taken around `start` bracket that
/// read exactly, so a 96-hour floor misses the window by three days.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_first_ever_start_with_no_cursor_asks_for_seven_days() {
    let relay = InboxRelay::run().await;

    let (device, _loopback) = device();
    let circle = Arc::clone(&device.circle);
    assert_eq!(
        inbox_cursor(&circle),
        None,
        "precondition: the store must carry no inbox cursor, or this asserts \
         the wrong phase"
    );

    let before = now_secs();
    let engine = session(&device);
    engine
        .start(&[], std::slice::from_ref(&relay.url))
        .await
        .expect("start session");
    let after = now_secs();

    let seen = relay.reqs.until(1).await;
    let floor = seen
        .first()
        .copied()
        .flatten()
        .expect("the cold start must put a since on the wire, never send-all-history");
    let lowest = before - 604_800;
    let highest = after - 604_800;
    assert!(
        (lowest..=highest).contains(&floor),
        "a store with no inbox cursor must ask for the full seven days, i.e. \
         within [{lowest}, {highest}]; got {floor}"
    );

    let _ = engine.stop().await;
}

/// A start cut before its inbox REQ's end of stored events leaves the next
/// start the cold-start seven days: nothing confirmed that window, so no
/// cursor is written to narrow the next one to 96 hours.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_cut_before_its_inbox_end_leaves_the_next_start_seven_days() {
    let _ = haven_core::relay::allow_ws_loopback_for_test();
    let relay = ScriptedRelay::start();
    let url = relay.url().to_owned();
    let reqs = Arc::new(InboxReqs::default());
    let recorded = Arc::clone(&reqs);
    // Takes the inbox REQ and never ends it.
    relay.answer(move |filter| recorded.hear(filter), Vec::new());
    let (device, _loopback) = device();
    let first_before = now_secs();
    let first = session(&device);
    first
        .start(&[], std::slice::from_ref(&url))
        .await
        .expect("start session 1");
    let first_after = now_secs();
    assert_eq!(
        reqs.until(1).await.len(),
        1,
        "premise: the inbox was asked for"
    );
    assert_ne!(
        first.stop().await,
        StopOutcome::TimedOut,
        "session 1 drains"
    );

    let second = session(&device);
    second
        .start(&[], std::slice::from_ref(&url))
        .await
        .expect("start session 2");
    let after = now_secs();
    let sinces = reqs.until(2).await;
    let since_of = |at: usize| {
        sinces
            .get(at)
            .copied()
            .flatten()
            .expect("each start put a since on the wire")
    };
    let (first_since, floor) = (since_of(0), since_of(1));
    assert!(
        (first_before - 604_800..=first_after - 604_800).contains(&first_since),
        "premise: the first start asked the cold-start seven days: {first_since}",
    );
    // The relay never ended the first REQ, so it still owes the inbox from
    // where that REQ asked (Security Rule 12): never less than seven days
    // back, and exactly where the first start asked.
    assert!(
        floor <= after - 604_800 && floor == first_since,
        "a start after one cut before its inbox end of stored events asked for less than \
         the cold-start seven days, or not from where the relay still owes: {floor}",
    );
    assert_ne!(
        second.stop().await,
        StopOutcome::TimedOut,
        "session 2 drains"
    );

    // Both starts may fall in one second, where seven days back from either is
    // the same date. Beside a cursor of now, only the floor asks that far back.
    assert!(
        inbox_cursor(&device.circle).is_none(),
        "a start cut before its inbox end of stored events wrote a cursor"
    );
    device
        .circle
        .advance_sync_cursor(STREAM_INBOX_1059, now_secs() * 1000)
        .expect("the cursor another relay's end of stored events would write");
    let third = session(&device);
    third
        .start(&[], std::slice::from_ref(&url))
        .await
        .expect("start session 3");
    assert_eq!(
        reqs.until(3).await.get(2).copied().flatten(),
        Some(first_since),
        "a cursor another relay moved erased what this one still owes the inbox"
    );
    let _ = third.stop().await;
}

/// THE RESTART GATE. A fresh engine over a store that ALREADY has an inbox
/// cursor asks 96 hours — not the seven days a cold start pays.
///
/// The engine is no longer a process-lifetime thing: turning background sharing
/// off stops it, and the next foreground glance builds a new core and calls
/// `start` again. Keying the inbox width on "is this core fresh" rather than
/// "is the cursor known" would buy a seven-day gift-wrap replay, keyed on this
/// device's `#p`, on every one of those cycles — and undebounced, because the
/// 60 s resume gate guards `resume_after_background`, which no-ops on a stopped
/// engine.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_on_a_known_cursor_asks_for_ninety_six_hours_not_seven_days() {
    let relay = InboxRelay::run().await;

    let (device, _loopback) = device();
    let circle = Arc::clone(&device.circle);

    let (engine1, _) =
        engine_anchored_on(&device, std::slice::from_ref(&relay.url), now_secs() - 600).await;

    // Rule 14 (single live session per MLS DB): session 1's supervisor tasks
    // must be joined before a second core runs against the same store.
    assert_ne!(
        engine1.stop().await,
        StopOutcome::TimedOut,
        "session 1 must be fully drained before session 2 starts"
    );
    let carried_secs = inbox_cursor(&circle)
        .expect("session 1 anchored a cursor")
        .div_euclid(1000);

    let engine2 = session(&device);
    engine2
        .start(&[], std::slice::from_ref(&relay.url))
        .await
        .expect("start session 2");

    let seen = relay.reqs.until(2).await;
    assert_eq!(
        seen.len(),
        2,
        "precondition: exactly two inbox REQs — one per session — must have \
         reached the relay; got {seen:?}"
    );
    assert_eq!(
        seen[1],
        Some(carried_secs - 345_600),
        "the RESTART must ask from the persisted cursor minus 96 h. A literal, \
         so a bound that slides with the constant cannot hide here"
    );

    let _ = engine2.stop().await;
}

/// A wrap that reached the relay AFTER the last EOSE, backdated by the NIP-59
/// maximum, is still fetched by the bounded re-anchor — and so are the same wrap
/// from a sender whose clock is nearly an hour slow, and one at the age a
/// Welcome is last sent again.
///
/// Three fixtures, because each depth buys a distinct guarantee:
///
/// * `cursor − 48 h` is what a CONFORMANT sender with an accurate clock
///   produces at the worst end of `NIP59_TIMESTAMP_TWEAK_SECS`.
/// * `cursor − 48 h − 59 m 59 s` is the same wrap from a sender whose clock is
///   slow: a bound of exactly 172 800 s drops it.
/// * `cursor − 95 h` is a Welcome sent again, byte for byte, as late as one is
///   (`relay::runtime_transport`), an hour inside the 96 h window.
///
/// All are seeded straight into the relay's store, so none ever crossed a
/// socket and none has a live-delivery path: a REQ whose floor admits them is
/// the only way any can arrive.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wrap_backdated_forty_eight_hours_published_after_the_last_open_is_still_delivered() {
    let relay = InboxRelay::run().await;

    let (device, _loopback) = device();
    let own = device.keys.public_key();

    let (engine, anchored_ms) =
        engine_anchored_on(&device, std::slice::from_ref(&relay.url), now_secs() - 600).await;
    let anchored_secs = anchored_ms.div_euclid(1000);

    let accurate_clock = routed_giftwrap_at(own, anchored_secs - max_nip59_backdate_secs());
    // Literal, not `INBOX_RESUBSCRIBE_LOOKBACK_SECS - 1`: an offset derived from
    // the constant slides with it and would still be delivered at any bound.
    let slow_clock = routed_giftwrap_at(own, anchored_secs - 176_399);
    assert!(
        slow_clock.created_at < accurate_clock.created_at,
        "precondition: the slow-clock fixture must sit BELOW the accurate one, \
         inside the hour of margin a slow clock is allowed"
    );
    let sent_again = routed_giftwrap_at(own, anchored_secs - 95 * 3600);

    let mut bus = engine.bus().subscribe();
    relay.seed(&accurate_clock).await;
    relay.seed(&slow_clock).await;
    relay.seed(&sent_again).await;

    engine
        .resume_after_background(Claim::Foreground)
        .await
        .expect("re-anchor succeeds");

    // Every conformant gift wrap at or above the re-anchor floor is delivered.
    until_welcomes(&mut bus, &[accurate_clock.id, slow_clock.id, sent_again.id]).await;

    // The floor is what let them through, stated as the wire fact.
    let seen = relay.reqs.until(2).await;
    assert_eq!(
        seen.last().copied().flatten(),
        Some(anchored_secs - 345_600),
    );

    let _ = engine.stop().await;
}

/// Residual 2, from its recoverable side: a wrap only ONE inbox relay ever held
/// is still fetched, because every inbox relay is asked from the SAME anchor —
/// and only while that anchor has not moved past it by more than the lookback.
///
/// There is one un-keyed inbox cursor for the whole inbox relay set, and the
/// first EOSE of a generation consumes its advance, so a relay that was away
/// while another kept answering does not get asked from ITS own last EOSE — it
/// gets asked from the shared floor, which by then has marched on. That is the
/// residual, and this stages its compressed form: a wrap that exists in exactly
/// one relay's store, dated a full 48 h below the shared cursor. It comes back,
/// and the two relays are provably asked the same question. Past 96 h below it
/// it would not come back, which is what the constant documents.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wrap_only_the_slow_inbox_relay_holds_is_fetched_within_the_lookback() {
    let answering = InboxRelay::run().await;
    let lagging = InboxRelay::run().await;

    let (device, _loopback) = device();
    let own = device.keys.public_key();

    let relays = vec![answering.url.clone(), lagging.url.clone()];
    let (engine, anchored_ms) = engine_anchored_on(&device, &relays, now_secs() - 600).await;
    let anchored_secs = anchored_ms.div_euclid(1000);

    let wrap = routed_giftwrap_at(own, anchored_secs - max_nip59_backdate_secs());
    lagging.seed(&wrap).await;
    assert!(
        answering
            .db
            .event_by_id(&wrap.id)
            .await
            .expect("store read")
            .is_none(),
        "precondition: ONLY the lagging relay may hold this wrap, or the test \
         does not distinguish the two relays at all"
    );

    let mut bus = engine.bus().subscribe();
    engine
        .resume_after_background(Claim::Foreground)
        .await
        .expect("re-anchor succeeds");

    // A wrap only the lagging inbox relay holds is fetched while it sits inside
    // the lookback below the shared floor.
    until_welcome(&mut bus, &wrap.id).await;

    // The un-keyed anchor, stated as the wire fact that makes the residual real:
    // the relay that was behind is asked from the SHARED floor, not from its own
    // last EOSE — so how far behind it may fall is decided by this constant
    // alone.
    let shared_floor = Some(anchored_secs - 345_600);
    let asked_answering = answering.reqs.until(2).await;
    let asked_lagging = lagging.reqs.until(2).await;
    assert_eq!(asked_answering.last().copied().flatten(), shared_floor);
    assert_eq!(asked_lagging.last().copied().flatten(), shared_floor);

    let _ = engine.stop().await;
}
