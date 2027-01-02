//! [`LiveSyncCore`] — the persistent receive engine's lifecycle and assembly.
//!
//! Owns the engine `Client` and the inbox socket's own, the shared settle
//! buffer + event bus + write gate, and the router; spawns the
//! [`super::supervisor`] receiver/worker tasks and issues the multiplexed `#h`
//! (group) subscriptions on the engine pool and the `#p` (inbox) subscription
//! on the inbox socket's.
//!
//! The engine `Client` is built WITHOUT `verify_subscriptions` (a silent drop
//! ahead of the cursor — see [`build_engine_client`];
//! [`super::supervisor::plane_wants_event`] holds the relay to the filter
//! instead), `automatic_authentication(false)` (never send a
//! NIP-42 AUTH on this socket — no nsec↔circle linkage), a generously-sized
//! notification channel (so a slow decrypt cannot lag the pool), a `Monitor`
//! (for reconnect re-anchoring), and **no** gossip (own-relays-only, PSI-8).
//! The inbox socket's ([`build_inbox_client`]) has the same options but one: it
//! answers a relay's NIP-42 challenge as the identity, and carries nothing but
//! the inbox REQ.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex as StdMutex, PoisonError};
use std::time::{Duration, Instant};

use futures::stream::{FuturesUnordered, StreamExt};
use nostr::prelude::{Filter, PublicKey, RelayUrl, SubscriptionId};
use nostr_sdk::prelude::{
    Client, ClientNotification, Monitor, MonitorNotification, NotificationStreamWithGaps,
    RelayNotification, RelayOptions, RelayStatus, ReqTarget,
};
use tokio::sync::{broadcast, watch, Mutex as TokioMutex, MutexGuard as TokioMutexGuard, RwLock};
use tokio::task::JoinHandle;
use zeroize::Zeroizing;

use crate::circle::CircleManager;
use crate::relay::circle_handle;
use crate::relay::cursor::{since_for_stream, SubscribePhase, STREAM_INBOX_1059};
use crate::relay::fanout::RESUME_BUDGET_MS;
use crate::relay::negentropy;
use crate::relay::nip42::Nip42Signer;
use crate::relay::runtime_transport::{BackgroundSends, FIRST_SEND_ROOM};
use crate::relay::send_pool::CloseUntil;
use crate::relay::verified::{identity_client, verified_client, VerifiedOptions};
use crate::relay::RelayManager;

use super::config::{
    burst_issues_inbox, delivery_silence_window_secs, BURST_BACKLOG_WAIT_SECS,
    BURST_SETTLE_CAP_SECS, BUS_CAP, COMMIT_SETTLE_WINDOW_SECS, INBOX_BURSTS_PER_REQ,
    POOL_NOTIF_CAP, RELAY_LIFECYCLE_OP_TIMEOUT_SECS, SUBSCRIBE_CONNECT_WAIT_SECS,
    SUBSCRIBE_MAX_ATTEMPTS, SUBSCRIBE_RETRY_WAIT_SECS, SUB_ID_PREFIX_BYTES,
};
use super::drive::{Claim, Lifecycle, LiveDriver};
use super::error::{LiveSyncError, LiveSyncResult};
use super::event::{LiveSyncEvent, SyncStatusReason};
use super::event_bus::EventBus;
use super::gate::generate_session_salt;
use super::health::{
    delivery_is_silent, health_needs_resubscribe, health_needs_targeted_reanchor, HealthAction,
    RelayHealthSnapshot, SubscriptionHealthOutcome,
};
use super::planes::{
    build_relay_set_subscriptions, canonical_relay_set, derive_dynamic_group_sub_id,
    group::group_filter, inbox::inbox_filter, CircleSpec, GroupSubscription, InboxSubscription,
    PlaneKind,
};
use super::processor::{group_cursor_stream, BacklogOutcome, BurstEnd, EngineProcessor};
use super::repair::{ClosedKind, RedialKey, RepairKey, RepairQueue};
use super::router::{Router, SubCtx, Wire};
use super::supervisor::{
    flush_stored, intake_queue, run_auth_watch, run_receiver, run_worker, RawSignal,
};

/// Cold-start cursor seed: on first subscription a circle's cursor is seeded to
/// `now − SEED_LOOKBACK_SECS` so the engine backfills the recent past without
/// re-fetching the circle's entire history.
const SEED_LOOKBACK_SECS: i64 = 86_400; // 24h

/// The cold-start cursor a stream is seeded with at `now` (seconds), in ms.
const fn seed_ms(now: i64) -> i64 {
    let ms = now.saturating_sub(SEED_LOOKBACK_SECS).saturating_mul(1000);
    if ms < 0 {
        0
    } else {
        ms
    }
}

/// Whether the engine may connect to `relay`: WSS only, except a debug-only
/// loopback opt-in — the one relay-scheme policy,
/// [`crate::relay::url_norm::may_dial`], which judges the PARSED scheme. A
/// plaintext relay would expose the engine socket's metadata, and a circle's
/// routing entry is another client's to spell: `WS://host` and `ws:host` are
/// plaintext too. A string that is no relay URL at all is not refused here;
/// the pool refuses it at `add_relay`, as before.
pub(crate) fn engine_relay_allowed(relay: &str) -> bool {
    nostr::prelude::RelayUrl::parse(relay)
        .map_or(true, |url| crate::relay::url_norm::may_dial(&url))
}

/// Builds the engine `Client` with the verified privacy-minimizing options.
///
/// # Why `verify_subscriptions` stays OFF
///
/// nostr-sdk's own filter re-check drops an `EVENT` that does not match a
/// registered filter silently, with no signal any caller can observe, while the
/// REQ's `EOSE` still lands and anchors the cursor, so an event it drops is
/// one this generation never asks for again.
///
/// Nothing is given up: [`super::supervisor::plane_wants_event`] re-checks the
/// same identity dimensions in the worker, where the router context is
/// registered BEFORE the REQ goes out. Turning this on would put a silent drop
/// back in front of it (guarded by `scripts/ci/check_engine_client_options.sh`).
///
/// The check is a property of each relay's options in nostr-sdk 0.45, and every
/// relay of the live pools is registered with [`live_relay_options`], which
/// leaves it off (`relay_options_leave_the_filter_recheck_off` pins it). No
/// authenticator is installed, so the pool never answers a NIP-42 challenge on
/// this socket.
fn build_engine_client() -> Client {
    // NO gossip — own-relays-only (PSI-8). The `Monitor` is consumed by
    // `run_monitor`, spawned with the supervisor tasks: it is the only place a
    // relay's connect/drop transition becomes a status the UI can show, and
    // without a consumer a dead socket was invisible to the user.
    verified_client(live_pool_options(), Some(Monitor::new(64)))
}

/// What both live pools are built with: a notification channel deep enough
/// that a slow decrypt cannot lag the pool.
const fn live_pool_options() -> VerifiedOptions {
    VerifiedOptions {
        notification_channel_size: std::num::NonZeroUsize::new(POOL_NOTIF_CAP),
    }
}

/// Builds the inbox socket's `Client`: the engine pool's options, on the one
/// constructor that answers a relay's NIP-42 challenge, as soon as it comes,
/// under the identity key (owner-directed 2026-11-16, as White Noise does).
///
/// A pool of its own, holding only the inbox relays and carrying only the
/// `kind:1059` `#p` REQ, so no circle's `#h` REQ ever rides an authenticated
/// socket: authentication is a property of a whole pool, never of one relay
/// or one REQ. It keeps the engine's ping and its own `Monitor`, so the
/// radio-off watch and the reconnect re-anchor see its relays apart from the
/// engine's even where both pools hold the same relay.
fn build_inbox_client(signer: Arc<Nip42Signer>) -> Client {
    identity_client(signer, live_pool_options(), Some(Monitor::new(64)))
}

/// Every relay of the engine and inbox pools: the SDK's defaults, with
/// `reconnect(false)`. A connection then makes one dial and goes `Idle` when
/// it ends, so none can sleep on a retry across a pause or a stop and dial
/// again behind it; the repair task re-dials instead
/// ([`RepairPlane::redial`]; tracker T-POOL-RETRY-ORPHAN). Ping stays on: it is
/// how a dead path is noticed.
fn live_relay_options() -> RelayOptions {
    RelayOptions::new().reconnect(false)
}

/// Puts `url` in `client`'s pool with [`live_relay_options`], which replace
/// every option the client would compose (`AddRelay::opts`): the one way a
/// relay enters either live pool. A url already there keeps its object and
/// its options.
async fn register_live(client: &Client, url: &str) {
    let _ = client.add_relay(url).opts(live_relay_options()).await;
}

/// Whether a relay object's connection has ended and it will not dial again
/// by itself: `Idle` after a connection or a dial ended, or after a
/// disconnect; `Shutdown` for good. `Disconnected` is a retry the pool has
/// scheduled, which [`live_relay_options`] never lets it make.
const fn has_ended(status: RelayStatus) -> bool {
    matches!(
        status,
        RelayStatus::Idle | RelayStatus::Shutdown | RelayStatus::Disconnected
    )
}

/// Dials each of `client`'s relay objects that is fresh: never `connect()` on
/// one used before, whose attempts and counters belong to the connection
/// that ended. A relay whose connection ended is rebuilt first
/// ([`rebuild_ended`]).
async fn dial_fresh(client: &Client) {
    for relay in client.relays().await.values() {
        if relay.status() == RelayStatus::Initialized {
            dial(relay);
        }
    }
}

/// Dials a fresh relay object: every dial of the live pools goes through here.
fn dial(relay: &nostr_sdk::prelude::Relay) {
    #[cfg(test)]
    if relay.status() != RelayStatus::Initialized {
        REUSED_DIALS.set(REUSED_DIALS.get() + 1);
    }
    relay.connect();
}

#[cfg(test)]
thread_local! {
    /// How many dials on this thread went to an object used before: what a
    /// test reads to prove there are none.
    static REUSED_DIALS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Replaces each of `client`'s relay objects whose connection ended with a
/// fresh one, for [`dial_fresh`] to dial; answers the urls rebuilt. A
/// connected object is a working socket, a connecting one a dial in flight,
/// and `Banned` is the pool's sticky verdict: each is left alone. The caller
/// holds the lifecycle lock (see [`LiveSyncCore::lifecycle`]).
async fn rebuild_ended(client: &Client) -> Vec<RelayUrl> {
    let ended: Vec<RelayUrl> = client
        .relays()
        .await
        .into_iter()
        .filter(|(_, relay)| has_ended(relay.status()))
        .map(|(url, _)| url)
        .collect();
    for url in &ended {
        let _ = client.remove_relay(url).force().await;
        register_live(client, url.as_str()).await;
    }
    ended
}

/// One live group REQ in the running session: either a base bucket (a
/// multiplexed `#h` over a shared relay set, assigned once at
/// [`LiveSyncCore::start`]) or a dynamic singleton (one circle added mid-session
/// via [`LiveSyncCore::subscribe_circle`], with its OWN sub-id and its OWN
/// `since`).
///
/// Stored so the delta ops and [`LiveSyncCore::resume_after_background`]
/// mutate / re-anchor the exact live set WITHOUT re-bucketing — re-bucketing a
/// mutated set would shift `build_relay_set_subscriptions`' positional sub-id
/// indices and orphan live REQs. The sub-id is frozen here and reused for the
/// whole session.
#[derive(Clone)]
struct LiveGroupSub {
    /// The subscription id this REQ was issued under (stable for the session).
    sub_id: SubscriptionId,
    /// The REQ's target relays (canonical set).
    relays: Vec<String>,
    /// The `hex(nostr_group_id)` values this REQ multiplexes (exactly one for a
    /// dynamic singleton).
    group_ids_hex: HashSet<String>,
}

/// The retained live session model: every live group REQ plus the inbox REQ, so
/// [`LiveSyncCore::resume_after_background`] and the delta ops re-anchor / mutate
/// the CURRENT set (never the stale start-time set).
#[derive(Clone)]
struct ActiveSession {
    /// The live group REQs (base buckets + dynamic singletons).
    group_subs: Vec<LiveGroupSub>,
    /// The inbox relay set (empty ⇒ no inbox REQ).
    inbox_relays: Vec<String>,
    /// The stable inbox sub-id (`derive_sub_id(salt, pk, Inbox, 0)`).
    inbox_sub_id: SubscriptionId,
}

/// Converts a stored [`LiveGroupSub`] back into a [`GroupSubscription`] for
/// re-issue on resume — same stored `sub_id` (NIP-01 replace), sorted `#h`, and
/// NO re-bucketing.
fn to_group_subscription(sub: &LiveGroupSub) -> GroupSubscription {
    let mut group_ids_hex: Vec<String> = sub.group_ids_hex.iter().cloned().collect();
    group_ids_hex.sort();
    GroupSubscription {
        relays: sub.relays.clone(),
        group_ids_hex,
        sub_id: sub.sub_id.clone(),
    }
}

/// One consumer of a session's [`EventBus`] ([`LiveSyncCore::events`]).
pub struct LiveEvents {
    rx: broadcast::Receiver<LiveSyncEvent>,
    core: std::sync::Weak<LiveSyncCore>,
}

impl LiveEvents {
    /// The next event, or `None` once the bus has closed.
    ///
    /// A lag is never fatal: the inbox is asked again
    /// ([`LiveSyncCore::note_consumer_lag`]), and the cursors and catch-up
    /// replay the rest. Holds no `Arc` between calls, so the bus still closes
    /// when the session's last owner drops it.
    pub async fn recv(&mut self) -> Option<LiveSyncEvent> {
        loop {
            match self.rx.recv().await {
                Ok(event) => return Some(event),
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    if let Some(core) = self.core.upgrade() {
                        core.note_consumer_lag().await;
                    }
                }
                Err(broadcast::error::RecvError::Closed) => return None,
            }
        }
    }
}

/// Whether [`LiveSyncCore::stop`] observed every supervisor task exit.
///
/// The distinction matters to exactly one caller: something reclaiming an
/// orphaned MLS session needs to know whether the engine's
/// `Arc<CircleManager>` clones — and with them the Rule-14
/// `LiveSessionGuard` — are actually gone by the time `stop` returned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
#[must_use = "a TimedOut stop left the manager Arc — and the Rule-14 guard — \
              possibly still held; discarding this reports a clean teardown \
              that did not happen"]
pub enum StopOutcome {
    /// No supervisor task is outstanding: either the session was never
    /// started, or a previous `stop` already joined every task. Both mean
    /// nothing this core spawned still holds an `Arc<CircleManager>`.
    NotStarted,
    /// Every supervisor task joined, and none of them holds the manager any
    /// more. It says nothing of a call still inside this core — a start or a
    /// pause a stop tore down beside — which keeps the core, and with it the
    /// manager and the Rule-14 guard, until it returns: `acquire` stays the
    /// authority.
    Drained,
    /// The join budget elapsed with a task still running. A caller relying on
    /// the `Arc` drop MUST treat this as "not released" and re-check rather
    /// than assume.
    TimedOut,
}

/// A test's relay map: the address dialled for a stored relay.
#[cfg(any(test, feature = "test-utils"))]
type DialMap = Arc<dyn Fn(&str) -> String + Send + Sync>;

pub struct LiveSyncCore {
    /// The engine pool: every circle's `#h` REQ, on sockets that never
    /// authenticate.
    client: Client,
    /// The inbox socket's pool: the `kind:1059` `#p` REQ alone, on sockets
    /// that answer a relay's NIP-42 challenge as the identity
    /// ([`build_inbox_client`]). Every lifecycle step the engine pool takes,
    /// this one takes too.
    inbox: Client,
    /// The pool every send of `circle`'s session rides, this session's
    /// drives and NIP-77 passes included: closed wherever the session cuts
    /// its own radio ([`Self::close_drive_pool`]). `None` when a test
    /// supplies the driver.
    drive_pool: Option<Arc<RelayManager>>,
    circle: Arc<CircleManager>,
    processor: Arc<EngineProcessor>,
    router: Arc<RwLock<Router>>,
    bus: EventBus,
    /// Subscribed at construction and handed to the first [`Self::events`],
    /// so an event the session put on the bus before its consumer attached —
    /// a gift wrap the first inbox REQ replayed, whose `EOSE` then advanced
    /// the inbox cursor past it — still reaches that consumer.
    startup_rx: StdMutex<Option<broadcast::Receiver<LiveSyncEvent>>>,
    own_pubkey: PublicKey,
    salt: Zeroizing<[u8; 16]>,
    /// The circle whose next own REQ a test makes fail
    /// ([`Self::fail_next_subscribe_of_for_test`]).
    #[cfg(any(test, feature = "test-utils"))]
    subscribe_fault: Arc<std::sync::Mutex<Option<String>>>,
    /// How many follows have ended, for a test to wait on one
    /// ([`Self::follows_ended_for_test`]).
    #[cfg(any(test, feature = "test-utils"))]
    follows: Arc<FollowsEnded>,
    /// The relay map a test's session dials through
    /// ([`Self::new_local_with_relay_map_for_test`]).
    #[cfg(any(test, feature = "test-utils"))]
    dial: Option<DialMap>,
    shutdown: Arc<AtomicBool>,
    /// Supervisor task handles from [`Self::start`], joined by [`Self::stop`].
    ///
    /// Retained so `stop` is a real happens-before edge for the `Arc`
    /// drops: a caller that needs the Rule-14 `LiveSessionGuard` released
    /// (the Android foreground service reclaiming an orphaned session) can
    /// only trust `stop`'s return if the tasks holding
    /// `Arc<EngineProcessor>` — and through it `Arc<CircleManager>` — are
    /// known to be gone.
    ///
    /// `std::sync::Mutex`, not the tokio one: it is only ever `take()`n
    /// synchronously and the guard is never held across an `.await` (which
    /// would also make the future non-`Send`). Shared with the repair task,
    /// which spawns the watch of an inbox relay it re-dials into it.
    tasks: Arc<StdMutex<Vec<JoinHandle<()>>>>,
    /// Sticky cancellation for the supervisor tasks.
    ///
    /// A `watch` rather than a `Notify` so a receiver created AFTER the send
    /// still observes it — see [`run_receiver`]'s use of `wait_for`.
    ///
    /// This exists because `shutdown` alone CANNOT wake the receiver: it is
    /// polled at the top of the loop, so a task parked in
    /// `notifications.recv().await` never sees it. The only other wake path
    /// was the relay pool's `Shutdown` notification, and that is not
    /// guaranteed to arrive (see [`Self::stop_inner`]).
    cancel_tx: watch::Sender<bool>,
    /// The generation of the inbox socket's auth watches
    /// ([`Self::watch_inbox_auth`]): moved on whenever they are all spawned
    /// again, after a pause, which ends the previous set.
    auth_watch: Arc<watch::Sender<u64>>,
    /// The live subscription model of the active session, retained so
    /// [`Self::resume_after_background`] and the delta ops
    /// ([`Self::subscribe_circle`] / [`Self::unsubscribe_circle`]) re-anchor /
    /// mutate the CURRENT set. `None` until [`Self::start`]. Read-modify-written
    /// only under the [`Self::lifecycle`] lock, so it never races a concurrent
    /// delta op or stop/resume.
    active: Arc<RwLock<Option<ActiveSession>>>,
    /// Serializes the connection-lifecycle operations — [`Self::start`],
    /// [`Self::stop`], and [`Self::resume_after_background`] — so a `stop`'s
    /// `client.shutdown()` (which shuts down and drops every relay of the
    /// engine pool) can never interleave between a `start`'s
    /// `add_relay` and its `subscribe`. Without this, a concurrent `stop_session`
    /// / replacing `start_session` (both act on the SAME `Arc<LiveSyncCore>` this
    /// core is installed as) empties the pool mid-start, so the in-flight
    /// `subscribe` fails, the relay it names not found in the pool — the
    /// iOS-lane live-sync-start failure. The lock forces a total order: a start
    /// runs to completion (pool intact) before any stop tears it down.
    ///
    /// RELAY-TRIGGERED ACQUIRER: [`run_repair`] takes this lock to re-issue a REQ
    /// a relay ended with `CLOSED`, so — unlike start/stop/resume — an acquisition
    /// can be provoked from off-device. Two things bound what that buys an
    /// adversary: the worker screens a `CLOSED` against the live router before it
    /// is ever scheduled, and [`super::repair`]'s per-`(relay, sub)` jittered
    /// backoff caps how often one endpoint can be re-issued. It takes it too
    /// when a relay's connection ends or comes up, which a relay can provoke
    /// once per dial, and the re-dial schedule paces those. What a provoked
    /// acquisition CAN still do is make a concurrent [`Self::stop`] wait, and that
    /// wait is bounded only by `reissue`'s own shutdown checks — one on entry and
    /// one per subscribe attempt — not by any timeout on the lock. The repair
    /// task's side of the same hazard (waiting for a lock `stop` holds across its
    /// task join) is closed by acquiring it under `cancel`; see [`run_repair`].
    ///
    /// INVARIANT this lock relies on: `client.shutdown()` (via [`Self::stop`]),
    /// the forced `remove_relay` of an open's rebuild ([`rebuild_ended`]) and of
    /// the repair task's re-dial ([`RepairPlane::redial`]), and the follow's
    /// `remove_relay` of a relay no listed REQ uses (`let_go_of_unused_relays`)
    /// are the ONLY operations that take a relay OUT of the engine client's
    /// pool, and all of them hold this lock. The rebuilds and the follow's
    /// removal are the narrower ones, but the window is the same hazard in
    /// another shape: the pool answers `Err(RelayNotFound)` for a url it does
    /// not hold, so a REQ issued in between fails outright. The lock does not
    /// serialise the WORKER, which issues no REQ, and nothing publishes on
    /// this pool — the session's drives go out on its own drive pool. Any
    /// further `client.remove_relay(...)` must hold this lock too, or it could
    /// empty the pool outside the start/stop order and re-introduce the
    /// emptied-pool race. Relatedly, `register_and_subscribe`
    /// is deliberately NOT `bounded()` (a subscribe bound regressed engine start
    /// in run b7dba45); under the pinned nostr-sdk 0.45 subscribe is local, so this
    /// is safe — but because a concurrent `stop` (logout) now WAITS for `start` to
    /// release this lock, that un-bounded subscribe is the sole thing that could
    /// delay logout. Revisit (bound the subscribe) only alongside an SDK upgrade
    /// where subscribe awaits relay confirmation (see `RELAY_LIFECYCLE_OP_TIMEOUT`).
    lifecycle: Arc<TokioMutex<()>>,
    /// Raised by [`run_receiver`] when the ingest worker has exited: the receive
    /// plane is down and cannot come back without a fresh session.
    ///
    /// Separate from `shutdown` because the two mean opposite things to a
    /// caller: `shutdown` is "we stopped it", this is "it died". Folded into
    /// [`Self::is_running`], which is what the Dart self-heal restarts on.
    wedged: Arc<AtomicBool>,
    /// Subscriptions a relay ended with `CLOSED`, awaiting re-issue by
    /// [`run_repair`]. Written by the worker, drained by the repair task.
    repair: Arc<RepairQueue>,
    /// Whether the session is PAUSED between background bursts: no standing REQ
    /// and no socket, but the same core, the same salt, the same supervisor
    /// tasks, the same router object and the same anchors.
    ///
    /// Distinct from `shutdown` in the way that matters: `shutdown` is terminal
    /// (the salt is zeroized, the pool emptied, a restart needs a fresh core),
    /// while this is a state the next burst leaves by re-issuing every REQ at
    /// its persisted cursor. Rebuilding the core per burst instead would rotate
    /// the sub-id salt every couple of minutes — a fresh relay-visible
    /// fingerprint (PSI-2 declares intra-session sub-id stability intentional) —
    /// and re-spawn the Rule-14 task set on every publish tick.
    ///
    /// Gates: `run_repair` (before `take_due`), `reissue`,
    /// `maintain_subscription_health`, `subscribe_circle`, `unsubscribe_circle`
    /// and `run_monitor`'s `Disconnected` suppression.
    paused: Arc<AtomicBool>,
    /// Whether the engine's radio is OFF: every relay has been terminated and
    /// the session wants NO socket at all until the next open.
    ///
    /// Deliberately NOT the same flag as `paused`. A pause raises `paused`
    /// first and only cuts the radio at its LAST step, because the steps in
    /// between — the `unsubscribe_all`, the drain marker, and above all the
    /// Rule-13 publish-gauge wait — need the sockets they are draining. A
    /// watchdog keyed on `paused` would therefore be licensed to close a socket
    /// with a commit between SEND and OK, which is precisely the cut Rule 13
    /// forbids. Keyed on THIS flag it is licensed only once the pause has
    /// already, deliberately, cut them all.
    ///
    /// Read by [`run_monitor`], which re-terminates any relay that is still up
    /// when it reports itself `Connecting`/`Connected` while this is set, or
    /// that a lagged stream may have announced (see
    /// [`Self::terminate_all_relays`] for the one way one can).
    radio_off: Arc<AtomicBool>,
    /// How many times [`run_monitor`] had to cut a relay connection that came
    /// up while the radio was off.
    ///
    /// Presence-only (a count, never a url — Rules 4/6). Non-zero means a
    /// dial was asked for after the pause cut the radio (see
    /// [`Self::terminate_all_relays`]) and opened a socket this session no
    /// longer wanted.
    unrequested_connections: Arc<AtomicUsize>,
    /// How many BACKGROUND bursts this session has opened, so the inbox REQ can
    /// be folded onto every [`INBOX_BURSTS_PER_REQ`]-th one.
    ///
    /// Background only. The foreground re-anchors ([`Self::maintain_subscription_health`]
    /// and the app-resume) go through the same open path but must not consume a
    /// fold position: they close the standing inbox REQ with their
    /// `unsubscribe_all` and would then leave it un-issued until something else
    /// re-anchored, i.e. no invitation could arrive while the app was open.
    background_bursts: AtomicU64,
    /// Whether the last open ISSUED an inbox REQ.
    ///
    /// The health tick's presence probe counts what the session actually has on
    /// the wire, so under a fold period > 1 it must not expect an inbox
    /// endpoint a non-fold burst deliberately did not open — that shortfall
    /// reads as "a relay deleted our REQ" and re-anchors the whole session every
    /// tick.
    inbox_req_open: Arc<AtomicBool>,
    /// What [`Self::wait_backlog_settled`] waits on: the endpoints of the last
    /// open that SUCCEEDED, or [`BurstWindow::Closed`] while no open vouches for
    /// any.
    ///
    /// Written under the lifecycle lock by whatever issued the REQs, so a burst
    /// open and the wait that follows it can never disagree about which
    /// endpoints were opened.
    burst_window: Arc<RwLock<BurstWindow>>,
    /// A clone of the ingest queue's `Sender`, so the pause can push its
    /// [`RawSignal::Pause`] marker in BEHIND everything already queued.
    ///
    /// **Dropped by [`Self::stop_inner`], and that is load-bearing.**
    /// `run_worker` exits when its channel closes, which happens only once every
    /// `Sender` is dropped; a clone parked here forever would keep the worker in
    /// `rx.recv()` after `stop`, so `join_tasks` would time out and the Rule-14
    /// `LiveSessionGuard` would read as still held.
    ///
    /// `std::sync::Mutex`: only ever cloned/taken synchronously, never held
    /// across an `.await`. Shared with the repair task, whose re-dial of an
    /// inbox relay reads it.
    intake: Arc<StdMutex<Option<tokio::sync::mpsc::Sender<RawSignal>>>>,
}

/// Upper bound on a single engine relay control-plane op before the engine gives
/// up on it (see [`RELAY_LIFECYCLE_OP_TIMEOUT_SECS`]).
const RELAY_LIFECYCLE_OP_TIMEOUT: Duration = Duration::from_secs(RELAY_LIFECYCLE_OP_TIMEOUT_SECS);

/// How many times [`LiveSyncCore::terminate_all_relays`] may re-assert a
/// disconnect before it gives up and leaves the rest to the radio-off watch.
///
/// Three, because the first round is the one that races and a re-assert lands
/// on a SLEEPING connection task, which breaks without re-reading any status —
/// so the second round is already the belt and the third the braces. A larger
/// bound would buy nothing and spend the pause's remaining budget on a
/// condition [`run_monitor`] handles for free.
const RELAY_TERMINATE_ROUNDS: u8 = 3;

/// Handshake grace after `connect()` before a REQ (see
/// [`SUBSCRIBE_CONNECT_WAIT_SECS`]).
const SUBSCRIBE_CONNECT_WAIT: Duration = Duration::from_secs(SUBSCRIBE_CONNECT_WAIT_SECS);

/// Per-retry connection wait between subscribe attempts (see
/// [`SUBSCRIBE_RETRY_WAIT_SECS`]).
const SUBSCRIBE_RETRY_WAIT: Duration = Duration::from_secs(SUBSCRIBE_RETRY_WAIT_SECS);

/// How long a background burst waits for its own REQs' backlog to drain before
/// publishing anyway (see [`BURST_BACKLOG_WAIT_SECS`]).
const BURST_BACKLOG_WAIT: Duration = Duration::from_secs(BURST_BACKLOG_WAIT_SECS);

/// How long the sockets stay open after the last commit activity (see
/// [`COMMIT_SETTLE_WINDOW_SECS`]).
const BURST_SETTLE_WINDOW: Duration = Duration::from_secs(COMMIT_SETTLE_WINDOW_SECS);

/// Total bound on a burst's settle, applying to idle follow-on activity only
/// (see [`BURST_SETTLE_CAP_SECS`]).
const BURST_SETTLE_CAP: Duration = Duration::from_secs(BURST_SETTLE_CAP_SECS);

/// How long a drive or NIP-77 pass runs before it is said to have outlived
/// its wake: the wake's whole budget, and one change send's more.
const PASS_OVERRUN: Duration =
    Duration::from_millis(RESUME_BUDGET_MS).saturating_add(FIRST_SEND_ROOM);

/// Awaits `fut` under `dur`, mapping an elapsed deadline to
/// [`LiveSyncError::Timeout`]. The caller decides whether a timeout is fatal
/// (start/subscribe) or best-effort (stop). Holds no lock. Private so
/// `clippy::missing_errors_doc` does not require an `# Errors` section.
async fn bounded<T>(dur: Duration, fut: impl Future<Output = T>) -> LiveSyncResult<T> {
    tokio::time::timeout(dur, fut)
        .await
        .map_err(|_| LiveSyncError::Timeout)
}

/// CLOSEs `sub_id` on the relays whose own subscription map holds it, and on
/// no other. The pool's `unsubscribe` sends the CLOSE to every relay it holds,
/// so one circle's subscription id would reach the inbox relay and every other
/// circle's relays: a handle joining those planes. A subscription lives in
/// each relay's own map (`Client::subscription` gathers them), so there is no
/// pool-level entry to remove. A relay's send error is ignored, as the pool
/// ignores it.
async fn close_where_held(client: &Client, sub_id: &SubscriptionId) {
    for url in client.subscription(sub_id).await.into_keys() {
        if let Ok(Some(relay)) = client.relay(url).await {
            let _ = relay.unsubscribe(sub_id).await;
        }
    }
}

/// An id for a REQ of `sub_id` never sent: `sub_id` with its digest prefix
/// replaced by as many random bytes, so it keeps its shape — and its place
/// at the redaction floor — and ties no two REQs of one subscription
/// together.
fn fresh_wire_id(sub_id: &SubscriptionId) -> SubscriptionId {
    use rand::RngCore;
    let mut prefix = [0u8; SUB_ID_PREFIX_BYTES];
    rand::rngs::OsRng.fill_bytes(&mut prefix);
    let rest = sub_id.as_str().split_once('_').map_or("", |(_, rest)| rest);
    SubscriptionId::new(format!("{}_{rest}", hex::encode(prefix)))
}

/// Waits until each relay `client` holds is connected or will not connect,
/// and no longer than `wait`. Only waits: `Client`'s own wait asks every relay
/// to connect first, which would dial an object used before ([`dial`]).
async fn wait_connected(client: &Client, wait: Duration) {
    let relays = client.relays().await;
    futures::future::join_all(relays.values().map(|relay| relay.wait_for_connection(wait))).await;
}

/// Retries an async subscribe `attempt` until at least one relay in the bucket
/// accepts the REQ, waiting `wait` between tries, up to `max_attempts`.
///
/// The `attempt` future reports:
/// - `Ok(accepted)` with a NON-EMPTY set — the subscribe's `Output.success` set
///   (>= 1 relay took the REQ; a partial success still multiplexes + delivers).
///   Returns that set.
/// - `Ok(accepted)` with an EMPTY set — EVERY relay dropped the REQ (e.g. a
///   relay still mid-handshake). Retryable: `wait`, then re-attempt.
/// - `Err` — a POOL-level failure (no relay named / a relay not found). Not
///   self-healing, so it propagates immediately without retrying.
///
/// The ACCEPTED set — not the requested one — is what comes back, because it is
/// what a background burst may wait on: a dead relay in a two-relay bucket never
/// answers, and expecting it would make every burst spend its whole backlog
/// budget forever.
///
/// After `max_attempts` empty results it returns [`LiveSyncError::Relay`] so the
/// caller can tear the session down VISIBLY rather than silently orphaning the
/// subscription. Bounded: at most `max_attempts` attempts with `max_attempts − 1`
/// `wait`s between them (no `wait` after the final attempt); holds no lock.
/// Private so `clippy::missing_errors_doc` does not require an `# Errors` section.
///
/// Extracted from [`LiveSyncCore::subscribe_bucket`] so the retry DECISION logic
/// is unit-testable against plain closures, with no `Client` or network.
async fn retry_until_accepted<A, AF, W, WF>(
    max_attempts: u32,
    mut attempt: A,
    mut wait: W,
) -> LiveSyncResult<Vec<RelayUrl>>
where
    A: FnMut() -> AF,
    AF: Future<Output = LiveSyncResult<Vec<RelayUrl>>>,
    W: FnMut() -> WF,
    WF: Future<Output = ()>,
{
    for i in 0..max_attempts {
        match attempt().await {
            Ok(accepted) if !accepted.is_empty() => return Ok(accepted),
            Ok(_) => {}
            Err(e) => return Err(e),
        }
        // Wait for the sockets to finish before the next attempt — but never
        // after the final one (no point waiting only to give up).
        if i + 1 < max_attempts {
            wait().await;
        }
    }
    Err(LiveSyncError::relay(
        "subscribe: every relay in the bucket dropped the REQ across all attempts",
    ))
}

/// Everything issuing one REQ touches, borrowed from whoever drives it.
///
/// Extracted so the repair task ([`run_repair`]) re-issues a subscription
/// through the SAME code the session's own start / resume / delta paths use. A
/// second REQ builder would be a second place for the cursor-anchor ordering
/// (open the generation BEFORE the REQ, at the same `now` the `since` is derived
/// from), the accept-retry, and the shutdown interruption points to drift out of
/// agreement — and the anchor ordering is the one whose drift is silent and
/// permanent.
struct SubscribeCtx<'a> {
    client: &'a Client,
    inbox: &'a Client,
    circle: &'a CircleManager,
    processor: &'a Arc<EngineProcessor>,
    router: &'a RwLock<Router>,
    shutdown: &'a AtomicBool,
    own_pubkey: PublicKey,
}

impl SubscribeCtx<'_> {
    /// The `since` of a still-multiplexed bucket re-issued without one of its
    /// circles: `MIN(remaining)` with the wider [`SubscribePhase::Resubscribe`]
    /// buffer. Never below `MIN(all)`, so removing one member only NARROWS the
    /// shared floor — it never skips a remaining circle's un-applied event.
    fn remove_reissue_since(&self, remaining_hex: &[String], now: i64) -> i64 {
        self.bucket_since(remaining_hex, SubscribePhase::Resubscribe, now)
    }

    /// Computes the bucket REQ `since` (seconds) as the minimum over the
    /// bucket's circles' per-circle cursors, so a multiplexed `#h` REQ never
    /// raises the `since` floor past any one circle's un-applied events.
    fn bucket_since(&self, group_ids_hex: &[String], phase: SubscribePhase, now: i64) -> i64 {
        group_ids_hex
            .iter()
            .map(|hex| {
                let key = group_cursor_stream(hex);
                let cursor = self
                    .circle
                    .read_sync_cursor(&key)
                    .ok()
                    .flatten()
                    .unwrap_or(0);
                since_for_stream(&key, cursor, phase, now)
            })
            .min()
            .unwrap_or(0)
    }

    /// Issues ONE bucket subscription (`sub_id` + `filter` over `relays`) with a
    /// BOUNDED accept-retry.
    ///
    /// [`nostr_sdk::Client::subscribe`] returns `Ok(Output)` even when
    /// a relay dropped the REQ mid-handshake — the drop lands in `Output.failed`,
    /// NOT in the `Result` — so a fire-and-forget `.await?` would proceed as
    /// SUBSCRIBED while the circle is silently orphaned (no events ever
    /// delivered). This inspects `Output.success`: a non-empty set (>= 1 relay
    /// took the REQ) is accepted; an empty set (every relay dropped it) retries
    /// after a short [`SUBSCRIBE_RETRY_WAIT`] connection wait, up to
    /// [`SUBSCRIBE_MAX_ATTEMPTS`]. Exhausting the attempts returns
    /// [`LiveSyncError::Relay`] so `start` tears the session down VISIBLY instead
    /// of leaving a half-started engine with an orphaned circle.
    ///
    /// It bounds a WAIT ([`wait_connected`], which returns early on connect),
    /// never the subscribe call itself.
    #[cfg(test)]
    async fn subscribe_bucket(
        &self,
        relays: Vec<String>,
        sub_id: SubscriptionId,
        filter: Filter,
    ) -> LiveSyncResult<Vec<RelayUrl>> {
        let targets = relays
            .iter()
            .filter_map(|relay| RelayUrl::parse(relay).ok())
            .map(|relay_url| (relay_url, filter.clone()))
            .collect();
        self.subscribe_targets(self.client, &sub_id, targets).await
    }

    /// [`Self::subscribe_bucket`] on `client`, with a filter of its own for
    /// each relay, each relay's REQ under the id it goes out under there
    /// ([`Router::wire_id`]).
    async fn subscribe_targets(
        &self,
        client: &Client,
        sub_id: &SubscriptionId,
        targets: Vec<(RelayUrl, Filter)>,
    ) -> LiveSyncResult<Vec<RelayUrl>> {
        let mut by_wire: Vec<(SubscriptionId, Vec<(RelayUrl, Filter)>)> = Vec::new();
        let router = self.router.read().await;
        for (relay_url, filter) in targets {
            let wire = router.wire_id(relay_url.as_str(), sub_id);
            match by_wire.iter_mut().find(|(id, _)| *id == wire) {
                Some((_, same)) => same.push((relay_url, filter)),
                None => by_wire.push((wire, vec![(relay_url, filter)])),
            }
        }
        drop(router);
        retry_until_accepted(
            SUBSCRIBE_MAX_ATTEMPTS,
            || async {
                // Interruptible (teardown promptness): once a concurrent `stop`
                // raises `shutdown`, abandon the subscribe AND its remaining retries
                // at once and fail closed, so this lifecycle-lock holder releases
                // the lock and `stop` proceeds. This is the "un-bounded subscribe"
                // the lifecycle doc calls out as the one thing that could delay
                // logout. Failing closed (never issuing the REQ) also cannot orphan
                // a subscription onto a pool `stop` is about to empty.
                if self.shutdown.load(Ordering::Acquire) {
                    return Err(LiveSyncError::NoSession);
                }
                let mut accepted = Vec::new();
                for (wire, targets) in &by_wire {
                    let output = client
                        .subscribe(ReqTarget::manual(targets.iter().map(
                            |(relay_url, filter)| (relay_url.clone(), vec![filter.clone()]),
                        )))
                        .with_id(wire.clone())
                        .await
                        // Fixed text: the pool's own error can name the relay.
                        .map_err(|_| LiveSyncError::relay("subscribe: the pool refused the REQ"))?;
                    accepted.extend(output.success.into_keys());
                }
                // >= 1 relay accepted the REQ ⇒ the bucket is subscribed (a shared
                // relay set multiplexes, so one live socket still delivers). The
                // ACCEPTING relays come back: they are the endpoints a burst may
                // expect an answer from.
                Ok(accepted)
            },
            || wait_connected(client, SUBSCRIBE_RETRY_WAIT),
        )
        .await
    }

    /// Readies each of `relays` on `client` for a REQ for `sub_id`
    /// ([`Router::ready`]). Where a REQ for it went out before, the id it went
    /// out under is retired, and closed where the relay's pool holds it, before
    /// anything records what the next REQ expects or asks: what answers the
    /// earlier REQ is then never redeemed against the next one, and the pool
    /// never sends the earlier one again once the relay authenticates or
    /// reconnects (Security Rule 12). A relay's send error is ignored, as the
    /// pool ignores it: the pool forgets the REQ before it sends the CLOSE.
    async fn ready(&self, client: &Client, relays: &[String], sub_id: &SubscriptionId) {
        for relay in relays {
            let Ok(relay_url) = RelayUrl::parse(relay) else {
                continue;
            };
            let retired = self
                .router
                .write()
                .await
                .ready(relay_url.as_str(), sub_id, || fresh_wire_id(sub_id));
            let Some(retired) = retired else {
                continue;
            };
            if let Ok(Some(relay)) = client.relay(&relay_url).await {
                if relay.subscription(&retired).await.is_some() {
                    let _ = relay.unsubscribe(&retired).await;
                }
            }
        }
    }

    /// [`close_where_held`] for `sub_id`'s REQ, under the id it went out
    /// under on each relay.
    async fn close_req(&self, client: &Client, sub_id: &SubscriptionId) {
        for (url, relay) in client.relays().await {
            let wire = self.router.read().await.wire_id(url.as_str(), sub_id);
            if relay.subscription(&wire).await.is_some() {
                let _ = relay.unsubscribe(&wire).await;
            }
        }
    }

    /// Starts the per-endpoint silence window for every relay this REQ is issued
    /// to, and returns them parsed.
    fn open_delivery_windows(
        &self,
        relays: &[String],
        sub_id: &SubscriptionId,
        now: i64,
    ) -> Vec<RelayUrl> {
        let urls: Vec<RelayUrl> = relays
            .iter()
            .filter_map(|relay| RelayUrl::parse(relay).ok())
            .collect();
        for relay_url in &urls {
            self.processor.open_delivery_window(
                &RepairKey {
                    relay_url: relay_url.clone(),
                    sub_id: sub_id.clone(),
                },
                now,
            );
        }
        urls
    }

    /// Registers the router, opens each circle's cursor-anchor generation, and
    /// issues ONE group REQ over `relays` under `sub_id`.
    ///
    /// The anchor generation is opened BEFORE the REQ goes out, at the same
    /// `now` the `since` is derived from, so the anchor is the local instant we
    /// asked — never later than the request it vouches for, and never a value
    /// any relay or event author can influence. Opening before the subscribe
    /// also means a stored event arriving while the accept-retry is still
    /// running already has a generation to hold back.
    async fn issue_group(
        &self,
        relays: &[String],
        sub_id: &SubscriptionId,
        group_ids_hex: &[String],
        phase: SubscribePhase,
        now: i64,
    ) -> LiveSyncResult<Vec<RepairKey>> {
        let group_ids: HashSet<String> = group_ids_hex.iter().cloned().collect();
        self.ready(self.client, relays, sub_id).await;
        self.router
            .write()
            .await
            .register_group(relays, sub_id, &group_ids);
        for hex in group_ids_hex {
            self.processor.reopen_generation(hex, now);
        }
        // One silence window per REQ ENDPOINT, so a single-relay repair re-seeds
        // only the relay it re-subscribed and the bucket's other relays keep
        // running out (see `EngineProcessor::open_delivery_window`).
        let issued = self.open_delivery_windows(relays, sub_id, now);
        // Provisionally, everyone this REQ goes to owes an EOSE. Recorded BEFORE
        // the subscribe, because a fast relay can answer while the call is still
        // returning and an empty expectation would let that one answer redeem
        // the whole bucket's advance.
        self.processor.expect_eose_from(sub_id, &issued, &issued);
        let since = self.bucket_since(group_ids_hex, phase, now);
        let accepted = self
            .subscribe_group(relays, sub_id, group_ids_hex, since)
            .await?;
        let covering = self.cover(sub_id, group_ids_hex, &issued, &accepted).await;
        Ok(endpoints(&covering, sub_id))
    }

    /// Issues ONE group REQ for `group_ids_hex` over `relays` under `sub_id`,
    /// each relay asked from `since` or from the floor it still owes one of
    /// those circles, whichever is earlier (Security Rule 12); the asked
    /// `since` is recorded per endpoint. The relays that accepted it come back.
    async fn subscribe_group(
        &self,
        relays: &[String],
        sub_id: &SubscriptionId,
        group_ids_hex: &[String],
        since: i64,
    ) -> LiveSyncResult<Vec<RelayUrl>> {
        let mut targets: Vec<(RelayUrl, Filter)> = Vec::with_capacity(relays.len());
        for relay in relays {
            let Ok(relay_url) = RelayUrl::parse(relay) else {
                continue;
            };
            let asked = group_ids_hex
                .iter()
                .filter_map(|hex| self.circle.relay_floor(hex, relay_url.as_str()))
                .fold(since, i64::min);
            self.processor.note_asked_from(
                &RepairKey {
                    relay_url: relay_url.clone(),
                    sub_id: sub_id.clone(),
                },
                asked,
            );
            targets.push((relay_url, group_filter(group_ids_hex, asked)));
        }
        self.subscribe_targets(self.client, sub_id, targets).await
    }

    /// Narrows `sub_id`'s coverage to the relays that accepted it while
    /// connected, and answers that set. Every other relay it was `issued` to —
    /// one that refused it, or one the pool only queued it for — is recorded
    /// as owing each of `group_ids_hex` its history from the `since` it was
    /// asked, and so cannot hold the circles' advance or caught-up mark; one
    /// whose debt could not be recorded stays in the coverage, as before.
    async fn cover(
        &self,
        sub_id: &SubscriptionId,
        group_ids_hex: &[String],
        issued: &[RelayUrl],
        accepted: &[RelayUrl],
    ) -> Vec<RelayUrl> {
        let mut covering = Vec::with_capacity(issued.len());
        for relay_url in issued {
            let connected = accepted.contains(relay_url) && connected(self.client, relay_url).await;
            if connected || !self.owe(sub_id, group_ids_hex, relay_url) {
                covering.push(relay_url.clone());
            } else {
                // Nothing would ever release its replay: what it sends is
                // taken in as it comes, and never holds a seal back.
                self.processor.leave_out_of_stored_replay(&RepairKey {
                    relay_url: relay_url.clone(),
                    sub_id: sub_id.clone(),
                });
            }
        }
        let completed = self.processor.narrow_eose_to(sub_id, issued, &covering);
        if self.processor.owes_no_eose(sub_id) {
            // No relay is left whose answer takes in what the REQ's replay
            // still holds, and holds its circles' sends with.
            flush_stored(self.processor, Some(sub_id)).await;
        }
        if completed {
            // Every relay still covering had answered before the narrowing, so
            // no further EOSE redeems the advance: redeemed here, as a release
            // redeems one. A REQ no relay covers has no end to redeem.
            for hex in group_ids_hex {
                let _ = self.processor.redeem_end_of_stored_events(hex);
            }
            self.processor.request_drive();
        }
        covering
    }

    /// Records that `relay_url` owes each of `group_ids_hex` its history from
    /// the `since` it was asked for `sub_id`. Whether every debt was written.
    fn owe(&self, sub_id: &SubscriptionId, group_ids_hex: &[String], relay_url: &RelayUrl) -> bool {
        let key = RepairKey {
            relay_url: relay_url.clone(),
            sub_id: sub_id.clone(),
        };
        let Some(since) = self.processor.asked_from(&key) else {
            return false;
        };
        group_ids_hex
            .iter()
            .all(|hex| self.circle.owe_relay_floor(hex, relay_url.as_str(), since))
    }

    /// Records that each of `ended` — a relay of a live pool whose connection
    /// ended while live — owes every REQ the router holds on it from the
    /// `since` it was last asked: its earlier `EOSE` still counts in that
    /// REQ's coverage, so another relay's `EOSE` can move the cursor past what
    /// only this one stored, and its next REQ must reach back to there
    /// (Security Rule 12). Only lowers a floor. Read from the router, never the
    /// model: a pause must not wait on `active`.
    async fn owe_ended(&self, ended: &[RedialKey]) {
        if ended.is_empty() {
            return;
        }
        let owed: Vec<(RelayUrl, SubscriptionId, SubCtx)> = {
            let router = self.router.read().await;
            router
                .entries()
                .filter_map(|(relay, sub_id, ctx)| {
                    let url = RelayUrl::parse(relay).ok()?;
                    ended
                        .iter()
                        .any(|(plane, at)| *plane == ctx.plane && *at == url)
                        .then(|| (url, sub_id.clone(), ctx.clone()))
                })
                .collect()
        };
        for (url, sub_id, ctx) in owed {
            if ctx.plane == PlaneKind::Group {
                let hexes: Vec<String> = ctx.group_ids_hex.into_iter().collect();
                let _ = self.owe(&sub_id, &hexes, &url);
            } else if let Some(since) = self.processor.asked_from(&RepairKey {
                relay_url: url.clone(),
                sub_id,
            }) {
                let recorded = self.circle.owe_inbox_floor(url.as_str(), since);
                self.processor.note_inbox_floor_recorded(&url, recorded);
            }
        }
    }

    /// [`Self::owe_ended`] for every relay of both live pools that reads
    /// ended.
    async fn owe_every_ended(&self) {
        let mut ended = Vec::new();
        for (plane, client) in [
            (PlaneKind::Group, self.client),
            (PlaneKind::Inbox, self.inbox),
        ] {
            for (url, relay) in client.relays().await {
                if has_ended(relay.status()) {
                    ended.push((plane, url));
                }
            }
        }
        self.owe_ended(&ended).await;
    }

    /// Registers the router, opens the inbox cursor-anchor generation, and
    /// issues the `kind:1059` REQ over `relays` under `sub_id`.
    ///
    /// The generation is opened on the SAME `now` the `since` is derived from,
    /// for the same reason as the group plane — and it matters more here: this
    /// is the ONLY input to the inbox advance, and no remote party can write it.
    /// A gift wrap's own `created_at` is chosen by whoever wrapped it, and a
    /// `#p`-routed wrap costs one NIP-44 encryption to a published npub (see
    /// [`super::anchor::InboxAnchor`]).
    async fn issue_inbox(
        &self,
        relays: &[String],
        sub_id: &SubscriptionId,
        phase: SubscribePhase,
        now: i64,
    ) -> LiveSyncResult<Vec<RepairKey>> {
        self.ready(self.inbox, relays, sub_id).await;
        {
            let mut router = self.router.write().await;
            for relay in relays {
                router.register(
                    relay,
                    sub_id,
                    SubCtx {
                        plane: PlaneKind::Inbox,
                        group_ids_hex: HashSet::new(),
                    },
                );
            }
        }
        self.processor.note_inbox_subscription_opened(now);
        let issued = self.open_delivery_windows(relays, sub_id, now);
        // No end of stored events heard yet: the cold-start width, from now,
        // whichever open asks.
        let since = self
            .circle
            .read_sync_cursor(STREAM_INBOX_1059)
            .ok()
            .flatten()
            .map_or_else(
                || {
                    since_for_stream(
                        STREAM_INBOX_1059,
                        now.saturating_mul(1000),
                        SubscribePhase::Initial,
                        now,
                    )
                },
                |cursor| since_for_stream(STREAM_INBOX_1059, cursor, phase, now),
            );
        // Each relay is asked from `since` or from the floor it still owes
        // the inbox, whichever is earlier, and owes from what it was asked
        // until its `EOSE` for this REQ says otherwise: written BEFORE the
        // REQ, so a relay that refuses it until this device authenticates,
        // is not connected, or never answers keeps owing across a restart,
        // and the cursor another relay's `EOSE` advances erases nothing it
        // owes (Security Rule 12). A floor the store would not take holds
        // the cursor instead.
        let mut targets: Vec<(RelayUrl, Filter)> = Vec::with_capacity(issued.len());
        for relay_url in issued {
            let asked = self
                .circle
                .inbox_floor(relay_url.as_str())
                .map_or(since, |floor| floor.min(since));
            let key = RepairKey {
                relay_url,
                sub_id: sub_id.clone(),
            };
            self.processor.note_asked_from(&key, asked);
            let recorded = self.circle.owe_inbox_floor(key.relay_url.as_str(), asked);
            self.processor
                .note_inbox_floor_recorded(&key.relay_url, recorded);
            targets.push((key.relay_url, inbox_filter(self.own_pubkey, asked)));
        }
        let accepted = self.subscribe_targets(self.inbox, sub_id, targets).await?;
        // A burst waits on the relays that can answer it.
        let mut waited = Vec::with_capacity(accepted.len());
        for relay_url in accepted {
            if connected(self.inbox, &relay_url).await {
                waited.push(relay_url);
            }
        }
        Ok(endpoints(&waited, sub_id))
    }
}

/// Whether `client`'s pool holds `relay_url` connected: a REQ it took for a
/// relay that is not was only queued (T-POOL-QUEUED-ACCEPT).
async fn connected(client: &Client, relay_url: &RelayUrl) -> bool {
    client
        .relay(relay_url)
        .await
        .is_ok_and(|relay| relay.is_some_and(|relay| relay.status() == RelayStatus::Connected))
}

/// Waits until `client`'s pool holds each of `relays` connected, and no later
/// than `by`. The pool's own per-relay wait, which ends as well for a relay
/// that will not connect (terminated, banned). Bounds a WAIT, never a
/// subscribe call.
async fn connected_by(client: &Client, relays: &[String], by: tokio::time::Instant) {
    let mut held = Vec::with_capacity(relays.len());
    for relay in relays {
        if let Ok(Some(relay)) = client.relay(relay.as_str()).await {
            held.push(relay);
        }
    }
    let left = by.saturating_duration_since(tokio::time::Instant::now());
    futures::future::join_all(held.iter().map(|relay| relay.wait_for_connection(left))).await;
}

/// What `client`'s pool holds: per subscription, the relays holding its REQ
/// under the id it now goes out under there — one a relay `CLOSED` and the
/// pool keeps to send again included — and its relays connected.
async fn pool_view(
    client: &Client,
    router: &RwLock<Router>,
) -> (
    HashMap<SubscriptionId, HashSet<RelayUrl>>,
    HashSet<RelayUrl>,
) {
    let live = held_reqs(client, router).await;
    let connected = client
        .relays()
        .await
        .into_iter()
        .filter(|(_, relay)| relay.status() == RelayStatus::Connected)
        .map(|(url, _)| url)
        .collect();
    (live, connected)
}

/// The REQs `client`'s pool holds: per subscription, the relays holding it
/// under the id it now goes out under there ([`Router::resolve`]). A REQ
/// under a retired id is no subscription's.
async fn held_reqs(
    client: &Client,
    router: &RwLock<Router>,
) -> HashMap<SubscriptionId, HashSet<RelayUrl>> {
    let pooled = client.subscriptions().await;
    let router = router.read().await;
    let mut held: HashMap<SubscriptionId, HashSet<RelayUrl>> = HashMap::new();
    for (wire, relays) in pooled {
        for url in relays.into_keys() {
            let (sub_id, standing) = router.resolve(url.as_str(), &wire);
            if standing == Wire::Standing {
                held.entry(sub_id).or_default().insert(url);
            }
        }
    }
    drop(router);
    held
}

/// Which caller opened a set of REQs.
///
/// The two share one open path but differ in exactly one decision: only a
/// background burst may fold the inbox REQ away, because only a background
/// burst is followed by a pause that closes every REQ anyway. A foreground
/// re-anchor that skipped the inbox would leave the standing inbox REQ closed
/// (its own `unsubscribe_all` closed it) and un-issued.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BurstKind {
    /// The app-resume re-anchor and the health tick's whole-session repair,
    /// for a claim made when the app had left `heard` times
    /// ([`LiveSyncCore::hear`]).
    Foreground { heard: u64 },
    /// One iOS background publish tick's burst.
    Background,
}

/// Whether an open has installed an endpoint set for
/// [`LiveSyncCore::wait_backlog_settled`] to wait on.
///
/// Two states rather than a bare `Vec`, because an empty vector is a
/// LEGITIMATE open — a non-fold burst on a session with no circles issues no
/// REQ and must settle immediately — so "the open failed / none has run" cannot
/// be spelled the same way without answering `Settled` for it. The wait reads
/// this instead of an endpoint list, so it can only ever claim a settle an open
/// vouches for; a caller that ignores a failed open's `Err` gets `TimedOut`, the
/// outcome that promises nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
enum BurstWindow {
    /// No open vouches for an endpoint set: none has run yet, the last one
    /// failed part-way (an open closes the window before it touches anything),
    /// or a pause has since closed the REQs the last one named.
    Closed,
    /// The `(relay, subscription)` endpoints the last SUCCESSFUL open issued AND
    /// that at least one relay accepted.
    Open(Vec<RepairKey>),
}

/// Every relay the active session's group REQs target: the engine pool's
/// relays. The inbox relays are the inbox socket's pool's alone.
///
/// A burst open registers this union in the pool BEFORE `connect()`. A circle
/// subscribed while paused pushed a `LiveGroupSub` into `active` but could not
/// add its relay to a pool that had no socket, so without the union its REQ
/// would be issued to a relay the pool does not hold — and the whole burst open
/// would fail on that one bucket's `?`, leaving the circle silent in the
/// background.
fn group_relays(active: &ActiveSession) -> HashSet<String> {
    let mut all: HashSet<String> = HashSet::new();
    for g in &active.group_subs {
        all.extend(g.relays.iter().cloned());
    }
    all
}

/// The `(relay, subscription)` endpoints one REQ opened, from the relays that
/// ACCEPTED it.
fn endpoints(accepted: &[RelayUrl], sub_id: &SubscriptionId) -> Vec<RepairKey> {
    accepted
        .iter()
        .map(|relay_url| RepairKey {
            relay_url: relay_url.clone(),
            sub_id: sub_id.clone(),
        })
        .collect()
}

impl LiveSyncCore {
    /// Builds an engine over `circle` for the identity `circle` was opened
    /// with, with a fresh ephemeral sub-id salt, a dedicated engine `Client`
    /// and the inbox socket's own. Does not connect or subscribe — call
    /// [`Self::start`].
    ///
    /// The session's NIP-77 passes and its by-id fetches run on the pool
    /// `circle` sends on ([`CircleManager::drive_pool`]): one pool, so the
    /// pause's close reaches the sockets the session transport's sends ride,
    /// between two of those sends and never during one
    /// (`relay::send_pool`).
    #[must_use]
    pub fn new_local(circle: Arc<CircleManager>) -> Self {
        let drive_pool = circle.drive_pool();
        let driver = LiveDriver::of(&circle);
        Self::assemble(circle, driver, Some(drive_pool))
    }

    /// [`Self::new_local`] with the driver a test scripts in the drive
    /// pool's place: no pool is held, and none is dialled or closed.
    #[cfg(any(test, feature = "test-utils"))]
    #[must_use]
    pub fn new_local_with_driver_for_test(circle: Arc<CircleManager>, driver: LiveDriver) -> Self {
        Self::assemble(circle, driver, None)
    }

    /// [`Self::new_local`], with every address the live pools dial passed
    /// through `map` first.
    ///
    /// Test-only. A harness that fronts one relay with a distinct address per
    /// device holds only its own address in the pool while storage names the
    /// relay's shared one. `map` changes the address the session's own pools
    /// dial and nothing else; what the session host sends goes through the
    /// transport it was opened with.
    #[cfg(any(test, feature = "test-utils"))]
    #[must_use]
    pub fn new_local_with_relay_map_for_test(
        circle: Arc<CircleManager>,
        map: impl Fn(&str) -> String + Send + Sync + 'static,
    ) -> Self {
        let mut core = Self::new_local(circle);
        core.dial = Some(Arc::new(map));
        core
    }

    fn assemble(
        circle: Arc<CircleManager>,
        driver: LiveDriver,
        drive_pool: Option<Arc<RelayManager>>,
    ) -> Self {
        let bus = EventBus::with_capacity(BUS_CAP);
        let client = build_engine_client();
        // The inbox `#p` is the key the inbox socket answers a challenge
        // under: a relay that serves gift wraps only to their recipient
        // refuses any other.
        let signer = circle.nip42_signer();
        let own_pubkey = signer.public_key();
        let inbox = build_inbox_client(signer);
        let shutdown = Arc::new(AtomicBool::new(false));
        let cancel_tx = watch::channel(false).0;
        let mut processor = EngineProcessor::with_driver(Arc::clone(&circle), bus.clone(), driver);
        processor.set_halt_signal(cancel_tx.subscribe());
        let processor = Arc::new(processor);
        Self {
            client,
            inbox,
            drive_pool,
            circle,
            processor,
            router: Arc::new(RwLock::new(Router::new())),
            startup_rx: StdMutex::new(Some(bus.subscribe())),
            bus,
            own_pubkey,
            salt: generate_session_salt(),
            #[cfg(any(test, feature = "test-utils"))]
            subscribe_fault: Arc::new(std::sync::Mutex::new(None)),
            #[cfg(any(test, feature = "test-utils"))]
            follows: Arc::new(FollowsEnded::default()),
            #[cfg(any(test, feature = "test-utils"))]
            dial: None,
            shutdown,
            tasks: Arc::new(StdMutex::new(Vec::new())),
            cancel_tx,
            auth_watch: Arc::new(watch::channel(0).0),
            active: Arc::new(RwLock::new(None)),
            lifecycle: Arc::new(TokioMutex::new(())),
            wedged: Arc::new(AtomicBool::new(false)),
            repair: Arc::new(RepairQueue::default()),
            paused: Arc::new(AtomicBool::new(false)),
            radio_off: Arc::new(AtomicBool::new(false)),
            unrequested_connections: Arc::new(AtomicUsize::new(0)),
            background_bursts: AtomicU64::new(0),
            inbox_req_open: Arc::new(AtomicBool::new(false)),
            burst_window: Arc::new(RwLock::new(BurstWindow::Closed)),
            intake: Arc::new(StdMutex::new(None)),
        }
    }

    /// The event bus a consumer subscribes to for decrypted locations, group
    /// updates, invitations, and status signals.
    #[must_use]
    pub const fn bus(&self) -> &EventBus {
        &self.bus
    }

    /// A consumer of [`Self::bus`]: the first one reads from this core's
    /// construction on, every later one from its own call on.
    #[must_use]
    pub fn events(self: &Arc<Self>) -> LiveEvents {
        let rx = self
            .startup_rx
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
            .unwrap_or_else(|| self.bus.subscribe());
        LiveEvents {
            rx,
            core: Arc::downgrade(self),
        }
    }

    /// A consumer fell behind the bus and lost events it will never see,
    /// gift wraps among them. Burns the inbox generation's pending advance and
    /// re-issues the inbox REQ, which asks the lookback again, on the gated
    /// schedule: anyone who knows the npub can flood wraps past the bus at
    /// will, and the 30 s cap would buy them a whole lookback re-download
    /// every half minute.
    async fn note_consumer_lag(&self) {
        self.processor.note_inbox_delivery_gap();
        let inbox: Vec<RepairKey> = self
            .active
            .read()
            .await
            .as_ref()
            .map(|active| {
                active
                    .inbox_relays
                    .iter()
                    .filter_map(|relay| RelayUrl::parse(relay).ok())
                    .map(|relay_url| RepairKey {
                        relay_url,
                        sub_id: active.inbox_sub_id.clone(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        for key in &inbox {
            self.repair.note_closed(key, ClosedKind::ReadGated);
        }
        log::warn!(
            "[live_sync] the event consumer fell behind the bus; the inbox REQ is re-issued \
             on the gated schedule"
        );
    }

    /// The shared MLS state owner — the SAME `Arc<CircleManager>` (one
    /// [`SessionHost`], Rule 14) the engine processor mutates. The engine owns
    /// convergence internally now, so all writes serialize through the host's
    /// single lock.
    ///
    /// [`SessionHost`]: crate::nostr::mls::SessionHost
    #[cfg(test)]
    #[must_use]
    pub(crate) const fn circle(&self) -> &Arc<CircleManager> {
        &self.circle
    }

    /// The engine processor this core drives.
    ///
    /// Test-only, and exposes nothing new in kind: [`EngineProcessor`] and its
    /// constructor are already public. A quiescence predicate needs the
    /// processor's own counters (`all_advances_consumed`,
    /// `commit_activity_count`, `in_flight_publishes`), and reconstructing a
    /// second processor over the same `CircleManager` would answer about a
    /// different object than the one receiving events.
    #[cfg(any(test, feature = "test-utils"))]
    #[must_use]
    pub fn processor(&self) -> &EngineProcessor {
        &self.processor
    }

    /// Whether the session is live: not stopped, and its ingest worker is still
    /// alive.
    ///
    /// The second term is the fix for a silent death. `run_receiver` used to
    /// match only `TrySendError::Full`, so a `Closed` channel — the worker
    /// having exited — fell through with no signal at all, and this method (a
    /// bare read of the shutdown flag) kept answering `true` for a session that
    /// could never ingest another event. The Dart self-heal short-circuits on
    /// exactly this value, so a dead engine reported itself healthy forever.
    ///
    /// Deliberately NOT folding in "every expected subscription is present". A
    /// missing REQ is repairable in place, and it is repaired by
    /// [`Self::maintain_subscription_health`] — which no-ops when this method
    /// answers `false`. Reporting a missing subscription here would therefore
    /// disable the one thing that heals it. It is reported through the health
    /// snapshot instead, where it belongs.
    #[must_use]
    pub fn is_running(&self) -> bool {
        !self.shutdown.load(Ordering::Acquire) && !self.wedged.load(Ordering::Acquire)
    }

    /// The lifecycle the session is serving, or `None` once it is not
    /// running ([`Self::is_running`]): stopped, or its worker gone.
    #[must_use]
    pub fn lifecycle(&self) -> Option<Lifecycle> {
        self.is_running().then(|| self.processor.lifecycle())
    }

    /// Clamps any cursor parked in the FUTURE back to `now_secs`, on every
    /// stream this session is about to REQ. Best-effort.
    ///
    /// # Why a future cursor cannot be waited out
    ///
    /// [`since_for_stream`] caps the derived REQ floor at `now`, so a cursor
    /// above the wall clock does not produce a future-dated filter — it pins
    /// EVERY floor at `now` for the duration of the skew. And the advance path
    /// is monotonic-max, so nothing in it can ever bring such a value back
    /// down: it has to be clamped explicitly, or it lasts exactly as long as
    /// the timestamp that produced it — forever, if that timestamp was chosen.
    ///
    /// The inbox stream is where this actually bit. A pre-fix build advanced
    /// `inbox_1059` from a `kind:1059` gift wrap's outer `created_at`, which
    /// anyone who knows this user's published npub can set to any value (see
    /// [`super::anchor::InboxAnchor`]). Deleting that write path stops new
    /// poisoning but does nothing for a device that already took one, and a
    /// pinned inbox floor is fatal rather than merely wasteful: NIP-59 mandates
    /// backdating, so a floor at `now` filters out even a wrap published this
    /// second.
    ///
    /// Applied to the group streams too, where it is a standing guard against a
    /// local clock that jumped forward and back rather than a migration. In
    /// both cases LOWERING a cursor is the safe direction — it only widens the
    /// next REQ — and the clamp is conditional, so a healthy cursor below the
    /// clock is left exactly where it is.
    fn repair_future_cursors(&self, circles: &[CircleSpec], has_inbox: bool, now_secs: i64) {
        let now_ms = now_secs.saturating_mul(1000).max(0);
        for c in circles {
            let _ = self
                .circle
                .clamp_sync_cursor_down_to(&group_cursor_stream(&c.group_id_hex), now_ms);
        }
        if has_inbox
            && self
                .circle
                .clamp_sync_cursor_down_to(STREAM_INBOX_1059, now_ms)
                .unwrap_or(false)
        {
            log::warn!("[live_sync] inbox cursor was ahead of the local clock; clamped to now");
        }
    }

    /// Borrows this session's REQ-issuing handles. The repair task builds the
    /// same view over owned clones, so both drive one implementation.
    fn ctx(&self) -> SubscribeCtx<'_> {
        SubscribeCtx {
            client: &self.client,
            inbox: &self.inbox,
            circle: &self.circle,
            processor: &self.processor,
            router: &self.router,
            shutdown: &self.shutdown,
            own_pubkey: self.own_pubkey,
        }
    }

    /// See [`SubscribeCtx::bucket_since`].
    #[cfg(test)]
    fn bucket_since(&self, group_ids_hex: &[String], phase: SubscribePhase, now: i64) -> i64 {
        self.ctx().bucket_since(group_ids_hex, phase, now)
    }

    /// Starts the session: seeds cold-start cursors, connects the relays, spawns
    /// the supervisor (BEFORE the first REQ — the no-loss ordering fix), then
    /// registers and issues the multiplexed group + inbox subscriptions.
    ///
    /// A start claims nothing: the session it leaves is only started
    /// ([`super::Lifecycle::Launched`]). It takes seconds — a connect wait, the
    /// open-time advance, every REQ — and a caller's word that the app is in
    /// front of its user, read when the start was asked, would be acted on
    /// here after all of that. The caller claims once the start has returned
    /// ([`Self::claim_foreground`]), from a fresh read.
    ///
    /// # Errors
    ///
    /// Returns [`LiveSyncError::NoSession`] if this core was already stopped (a
    /// stopped `Client` cannot be restarted — build a fresh [`Self::new_local`]),
    /// or [`LiveSyncError::Relay`] if a subscription fails.
    pub async fn start(
        &self,
        circles: &[CircleSpec],
        inbox_relays: &[String],
    ) -> LiveSyncResult<()> {
        self.start_in(circles, inbox_relays, false, None).await
    }

    /// [`Self::start`] for a background wake that finds no session (decision
    /// 190): the session it leaves is in a background burst — subscribed,
    /// making no commit, finishing only what is stored — whose window opens
    /// with its REQs, and the caller pauses it as it pauses any burst. It is
    /// counted as a burst, so the inbox fold goes on from it; the inbox REQ it
    /// issues has the start's lookback, so a device that has never heard an
    /// inbox EOSE replays the cold-start window, not a burst's narrower one.
    /// `budget_ms` is the burst's OS budget as its caller measured it, from
    /// now ([`Self::open_background_burst_within`]).
    ///
    /// # Errors
    ///
    /// As [`Self::start`].
    pub async fn start_into_burst(
        &self,
        circles: &[CircleSpec],
        inbox_relays: &[String],
        budget_ms: Option<u64>,
    ) -> LiveSyncResult<()> {
        let ends = self.processor.burst_end(budget_ms);
        self.start_in(circles, inbox_relays, true, ends).await
    }

    async fn start_in(
        &self,
        circles: &[CircleSpec],
        inbox_relays: &[String],
        burst: bool,
        ends: Option<BurstEnd>,
    ) -> LiveSyncResult<()> {
        // Serialize against `stop`/`resume`: hold the lifecycle lock for the whole
        // start so a concurrent `stop` (which shuts the engine `Client` down and
        // clears its relay pool) cannot land between the `add_relay`s and the
        // first `subscribe`. See [`Self::lifecycle`]. Under the lock, `shutdown`
        // is authoritative: a stop can only set it while ALSO holding this lock,
        // so this check + the subscribe below observe a consistent client.
        let _lifecycle = self.lifecycle.lock().await;
        if self.shutdown.load(Ordering::Acquire) {
            // A stop already ran (or won the lock first): the `Client` is shut
            // down and its pool cleared, so a subscribe here would return the
            // pool's "relay not found". Fail closed with a precise
            // error instead — the caller rebuilds a fresh core to restart.
            return Err(LiveSyncError::NoSession);
        }
        // Before any socket or REQ, as a burst open sets it: nothing this start
        // delivers is taken in under another lifecycle.
        if burst {
            self.enter_burst(BurstKind::Background, ends, self.processor.burst_token())?;
        }
        // A follow a kill or an error missed is made before anything is
        // issued, and each listed id is put on every relay it stands on: a
        // relay set it left is asked by the start's own REQ. The follow at
        // the end of the start lists what the app did not.
        self.circle.reconcile_routing().await;
        let circles = &self.repair_plane().listing(circles);
        let now = i64::try_from(nostr::prelude::Timestamp::now().as_secs()).unwrap_or(i64::MAX);
        let inbox_phase = self.seed_cursors(circles, inbox_relays, now);

        let own_pk_bytes = self.own_pubkey.to_bytes();
        let (group_subs, inbox_sub) =
            build_relay_set_subscriptions(&self.salt, &own_pk_bytes, circles, inbox_relays);

        // Connect every relay (group ∪ inbox) once.
        let mut all_relays: HashSet<String> = inbox_sub.relays.iter().cloned().collect();
        for g in &group_subs {
            all_relays.extend(g.relays.iter().cloned());
        }

        // WSS-only gate (mirrors `RelayManager::validate_relay_urls`): the
        // always-on engine must NOT open a plaintext `ws://` standing
        // connection, which would expose this socket's sub-ids, the multiplexed
        // `#h` circle hexes, the `#p` recipient pubkey, and exact timing to any
        // passive on-path observer. Fail closed (before spawning the supervisor,
        // so no teardown is needed) — release builds reject every `ws://`.
        if !all_relays.iter().all(|relay| engine_relay_allowed(relay)) {
            return Err(LiveSyncError::relay(
                "a relay is not one the live-sync engine may dial",
            ));
        }
        for g in &group_subs {
            for relay in &g.relays {
                register_live(&self.client, relay.as_str()).await;
            }
        }
        for relay in &inbox_sub.relays {
            register_live(&self.inbox, relay.as_str()).await;
        }
        // Before the dial, so a relay that challenges on connect is read from
        // its first frame.
        let watched = self.inbox_relay_notifications().await;
        // Dialled and not waited for: each REQ below waits for its own relays
        // (`register_and_subscribe`), so the handshakes run beside the
        // open-time advance. A relay that refuses now ends before anything
        // reads its pool's monitor: the repair task's first pass reads the
        // pools as they stand (`spawn_supervisor`).
        self.dial_both().await;

        // Interruptible: a concurrent `stop` may have raised `shutdown` since
        // the check above. Bail BEFORE spawning the supervisor / issuing any REQ
        // so the lifecycle lock is released promptly for the waiting stop, tearing
        // down what we opened (add_relay + connect) via the non-locking inner stop
        // (idempotent with the concurrent stop's own `stop_inner`). Fail closed —
        // the caller rebuilds a fresh core to restart.
        if self.shutdown.load(Ordering::Acquire) {
            self.stop_inner().await;
            return Err(LiveSyncError::NoSession);
        }

        self.reopen_drive_pool().await;
        // Before the worker exists, so the open-time advance never interleaves
        // with an inbound event's ingest and drain.
        self.processor.drain_open_advance().await;

        // Spawn the supervisor BEFORE the first subscribe so no event delivered
        // during the subscribe round-trip is missed (notifications() only yields
        // events seen after the receiver exists).
        let notifications = self.client.notifications().with_gaps();
        let (tx, rx) = intake_queue();
        // Keep a `Sender` clone so a pause can push its marker in BEHIND
        // everything already queued (drain-then-clear, Rule 12). `stop_inner`
        // drops it — see the `intake` field doc for why that is not optional.
        *self.intake.lock().unwrap_or_else(PoisonError::into_inner) = Some(tx.clone());
        self.watch_inbox_auth(watched, &tx);
        // The worker just drains events and feeds them to the engine (which owns
        // convergence + publish-before-apply internally); no per-circle gate /
        // settle buffer / converge task is needed anymore (plan §5.4).
        self.spawn_supervisor(notifications, tx, rx);

        // Register the router + issue every REQ. A failure mid-way must leave a
        // CLEANLY-STOPPED engine, not a half-started one (orphaned tasks, stale
        // router entries, un-CLOSEd REQs); so on any error we tear down before
        // returning, and the caller can retry with a fresh `new_local`.
        if burst {
            // Before any REQ goes out, as in `resume_burst`.
            self.processor.owe_come_back();
        }
        let issued_inbox =
            if burst && !self.issues_inbox(BurstKind::Background, INBOX_BURSTS_PER_REQ) {
                InboxSubscription {
                    relays: Vec::new(),
                    sub_id: inbox_sub.sub_id.clone(),
                }
            } else {
                inbox_sub.clone()
            };
        // The connect wait is counted from here and not from the dial: the
        // open-time advance and the supervisor, which no REQ may precede, are
        // behind it, so every relay has had the whole wait to be connected
        // by the time a REQ of its own goes out at the wait's end.
        match self
            .register_and_subscribe(
                &group_subs,
                &issued_inbox,
                now,
                SubscribePhase::Initial,
                inbox_phase,
                Some(tokio::time::Instant::now() + SUBSCRIBE_CONNECT_WAIT),
            )
            .await
        {
            Ok(opened) => *self.burst_window.write().await = BurstWindow::Open(opened),
            Err(e) => {
                // Already holding the lifecycle lock — tear down via the
                // non-locking inner stop (calling `self.stop()` here would
                // re-acquire and deadlock).
                self.stop_inner().await;
                return Err(e);
            }
        }

        // Retain the LIVE subscription model (frozen sub-ids) so a background
        // resume re-anchors — and the delta ops mutate — the CURRENT set without
        // re-bucketing (which would shift positional sub-ids and orphan REQs).
        let live_group_subs = group_subs
            .iter()
            .map(|g| LiveGroupSub {
                sub_id: g.sub_id.clone(),
                relays: g.relays.clone(),
                group_ids_hex: g.group_ids_hex.iter().cloned().collect(),
            })
            .collect();
        self.model(ActiveSession {
            group_subs: live_group_subs,
            inbox_relays: inbox_sub.relays.clone(),
            inbox_sub_id: inbox_sub.sub_id.clone(),
        })
        .await;

        self.bus.send(LiveSyncEvent::Status {
            reason: SyncStatusReason::Connected,
        });
        // The app lists each circle by its routing id now; a rotated id's
        // prior that still stands is listed here, not at the next routing
        // move. (A relay set a listed id left was listed before the first
        // REQ: `RepairPlane::listing`.)
        self.repair_plane().follow_routing_locked().await;
        // A session STARTS in no burst and in nobody's foreground: `start`
        // cannot tell a foreground launch from a background wake that
        // cold-launched the process, so it claims nothing. A session that is
        // only started takes what it receives in through the legacy entries,
        // which make no commit while it stands, and records none. What
        // IS stored it finishes: one drive in the mode that begins nothing
        // (`Lifecycle::drives`) is asked for here, so a commit a relay has
        // already acknowledged is applied however the process came up. The
        // foreground begins with a caller that claims it — `claim_foreground`
        // once this has returned, a foreground open (`resume_burst`) or the
        // health tick.
        //
        // Not behind a stop: it raised the flag and ended the foreground
        // before it waited for the lock this start holds, and `Launched`
        // written now would put back a lifecycle the stop has just ended.
        // A start into a burst drives as a burst open does: in the mode that
        // only finishes what is stored.
        if burst {
            self.processor.request_drive();
        } else if !self.shutdown.load(Ordering::Acquire) {
            self.begin_started();
        }
        Ok(())
    }

    /// Seeds a start's cold-start circle cursors and answers the inbox
    /// lookback the start has earned. The inbox cursor is not seeded: it is
    /// first written by an inbox end of stored events, so a start cut before
    /// one leaves the next start the cold-start width, not a narrower one
    /// off a seed nothing confirmed.
    fn seed_cursors(
        &self,
        circles: &[CircleSpec],
        inbox_relays: &[String],
        now: i64,
    ) -> SubscribePhase {
        // Decided BEFORE the seed below writes one. `Initial`'s 7-day replay is
        // the price of not knowing when this device last heard an inbox EOSE; a
        // persisted cursor IS that knowledge, and it outlives the process.
        // Keying the phase on "fresh core" instead would charge the cold-start
        // width on every engine restart — and the engine is restarted whenever
        // sharing is toggled off and the user glances at the app again, i.e.
        // several times an hour.
        let inbox_phase = if self
            .circle
            .read_sync_cursor(STREAM_INBOX_1059)
            .ok()
            .flatten()
            .is_some()
        {
            SubscribePhase::Resubscribe
        } else {
            SubscribePhase::Initial
        };
        // Best-effort: a storage error must not abort the session — an
        // unseeded cursor merely fetches a wider window.
        for c in circles {
            let _ = self
                .circle
                .seed_sync_cursor_if_unset(&group_cursor_stream(&c.group_id_hex), seed_ms(now));
        }
        self.repair_future_cursors(circles, !inbox_relays.is_empty(), now);
        inbox_phase
    }

    /// Leaves the session only started, and asks for the one drive that
    /// begins there: it only finishes what is stored.
    fn begin_started(&self) {
        self.processor.note_launched();
        self.processor.request_drive();
    }

    /// Puts a session that has only been started in the foreground on its
    /// caller's claim, and answers whether it did.
    ///
    /// Never for a session being stopped. `stop` raises the shutdown flag
    /// and ends the foreground BEFORE it waits for the lifecycle lock, so a
    /// claim it overtook is taken behind both; taken there it would put back
    /// what the stop has just ended.
    fn take_claim(&self, claimed: Option<BurstKind>) -> bool {
        matches!(
            claimed,
            Some(BurstKind::Foreground { heard })
                if !self.shutdown.load(Ordering::Acquire)
                    && self.processor.prove_foreground(heard)
        )
    }

    /// Says the app is not in front of its user: until a caller claims the
    /// foreground again, or a burst opens with a token of its own, every hold
    /// of the session that begins is held to `epoch`, the token the caller
    /// read before it read whether Haven may send (`u64::MAX`, the token of no
    /// end, when it may not). A burst under way keeps its own: told of another,
    /// it sends nothing more.
    ///
    /// For a start, before it is made, and for the pause that ends a
    /// foreground. It waits for nothing, the lifecycle lock included: a pause
    /// may queue behind an open that takes seconds, and the user may end
    /// background sends in them.
    pub fn leave_front(&self, epoch: u64) {
        self.processor.leave_front(epoch);
    }

    /// The foreground kind, for a caller that claims the foreground and for no
    /// other: the one way it is named. It carries how many times the app had
    /// left when the claim was made, read as the entry is asked: behind the
    /// lifecycle lock, a claim the app has since left behind would read as one
    /// made after it.
    fn hear(&self, claim: Claim) -> Option<BurstKind> {
        (claim == Claim::Foreground).then(|| BurstKind::Foreground {
            heard: self.processor.departures(),
        })
    }

    /// What a session owes the moment it is the foreground's, once for each
    /// time it becomes so: a drive of the stored records is asked for — the
    /// drive task's, which ends with the foreground it was asked for in. A
    /// circle MDK holds unrecoverable is read as such by every circle read
    /// (`CircleEngineState::Unrecoverable`), so nothing is named here.
    fn serve_the_foreground(&self) {
        self.processor.owe_negentropy();
        self.processor.owe_parked_retry();
        self.processor.request_drive();
    }

    /// Takes the caller's word that the app's lifecycle reads `resumed`, for
    /// a session that is only started — which every session is when its start
    /// returns. It becomes the foreground's, and is served as one
    /// ([`Self::serve_the_foreground`]): on Android, where a return to the
    /// foreground is a fresh start and this claim, never a foreground open,
    /// this is where that happens.
    ///
    /// Nothing at all for a session already in the foreground, for a
    /// background burst or a pause — each is ended by its own next open —
    /// and for a caller that claims nothing. No REQ is touched and no relay
    /// is waited for: the drive it asks for is made on the drive's task, so
    /// the call returns as soon as it has the lifecycle lock.
    pub async fn claim_foreground(&self, claim: Claim) {
        let claimed = self.hear(claim);
        let _lifecycle = self.lifecycle.lock().await;
        if self.take_claim(claimed) {
            self.serve_the_foreground();
        }
    }

    /// Spawns the session's five long-lived tasks and retains their handles so
    /// [`Self::stop`] joins them.
    ///
    /// Being in `tasks` is what makes `stop` a happens-before edge for the
    /// `Arc<CircleManager>` drops, and with them the Rule-14 `LiveSessionGuard`:
    /// the receiver, the worker, the repair task and the drive task each hold
    /// one. Anything that
    /// spawns such a task outside this vec re-creates the orphaned-MLS-session
    /// hazard (see the `tasks` field doc).
    fn spawn_supervisor(
        &self,
        notifications: NotificationStreamWithGaps<ClientNotification>,
        tx: tokio::sync::mpsc::Sender<super::supervisor::RawSignal>,
        rx: tokio::sync::mpsc::Receiver<super::supervisor::RawSignal>,
    ) {
        // The inbox socket's pool feeds the same intake: one worker, one
        // order, and the router tells the planes apart by relay and id.
        let inbox_receiver_task = tokio::spawn(run_receiver(
            self.inbox.notifications().with_gaps(),
            PlaneKind::Inbox,
            tx.clone(),
            Arc::clone(&self.processor),
            Arc::clone(&self.shutdown),
            Arc::clone(&self.wedged),
            self.cancel_tx.subscribe(),
        ));
        let receiver_task = tokio::spawn(run_receiver(
            notifications,
            PlaneKind::Group,
            tx,
            Arc::clone(&self.processor),
            Arc::clone(&self.shutdown),
            Arc::clone(&self.wedged),
            self.cancel_tx.subscribe(),
        ));
        let worker_task = tokio::spawn(run_worker(
            rx,
            Arc::clone(&self.router),
            Arc::clone(&self.processor),
            Arc::clone(&self.repair),
            self.own_pubkey,
        ));
        // The repair task re-issues a REQ a relay ended, and re-dials a relay
        // whose connection ended. It runs OUTSIDE the
        // worker on purpose: a re-issue takes the lifecycle lock, and a worker
        // parked on that lock during a start/resume would stall ingest for the
        // whole network round-trip. Its first pass reads the pools: a relay
        // the start dialled may have ended before any monitor below listened.
        self.repair.note_pools_changed();
        let repair_task = tokio::spawn(run_repair(self.repair_plane(), self.cancel_tx.subscribe()));
        // The drive task sends what the worker recorded. It runs OUTSIDE the
        // worker for the repair task's reason: a relay may take twenty seconds
        // to answer, and ingest must not wait on it.
        let drive_task = tokio::spawn(run_drive(
            Arc::clone(&self.processor),
            self.drive_pool.clone(),
            Arc::clone(&self.active),
            Arc::clone(&self.burst_window),
            self.cancel_tx.subscribe(),
        ));
        let follow_task = tokio::spawn(run_follow(self.repair_plane(), self.cancel_tx.subscribe()));
        let mut tasks = self.tasks.lock().unwrap_or_else(PoisonError::into_inner);
        tasks.push(receiver_task);
        tasks.push(inbox_receiver_task);
        tasks.push(worker_task);
        tasks.push(repair_task);
        tasks.push(drive_task);
        tasks.push(follow_task);
        // The pool `Monitor` had no consumer, so a relay dropping was invisible
        // to the user: `Disconnected` / `Reconnecting` were emitted by nothing.
        // This task is the consumer, and also the radio-off watch. It holds no
        // `Arc<CircleManager>`, so it adds no Rule-14 lifetime edge; the `Client`
        // clone is an `Arc` over the relay pool only, and this task is joined
        // here anyway so nothing outlives `stop`.
        // One per pool, each over its own `Monitor`: a relay both pools hold
        // is two sockets, and the watch must cut the one that came up.
        for client in self.pools() {
            if let Some(monitor) = client.monitor() {
                tasks.push(tokio::spawn(run_monitor(
                    monitor.subscribe(),
                    self.bus.clone(),
                    Arc::clone(&self.paused),
                    RadioOffWatch {
                        radio_off: Arc::clone(&self.radio_off),
                        repair: Arc::clone(&self.repair),
                        client: client.clone(),
                        cut: Arc::clone(&self.unrequested_connections),
                    },
                    self.cancel_tx.subscribe(),
                )));
            }
        }
    }

    /// The session's two pools: the engine's, and the inbox socket's.
    const fn pools(&self) -> [&Client; 2] {
        [&self.client, &self.inbox]
    }

    /// Dials every fresh relay of both pools ([`dial_fresh`]) and waits for
    /// none: `connect()` only SPAWNS the per-relay connect tasks.
    async fn dial_both(&self) {
        for client in self.pools() {
            dial_fresh(client).await;
        }
    }

    /// Dials both pools, then gives their handshakes one bounded,
    /// early-returning grace together: a REQ issued before a socket is up
    /// drops into `Output.failed`, or is only queued. Bounds a WAIT, not the
    /// subscribe call itself. Every re-open's; a start waits for each REQ's
    /// own relays instead ([`Self::register_and_subscribe`]).
    async fn connect_both(&self) {
        self.dial_both().await;
        tokio::join!(
            wait_connected(&self.client, SUBSCRIBE_CONNECT_WAIT),
            wait_connected(&self.inbox, SUBSCRIBE_CONNECT_WAIT),
        );
    }

    /// Each inbox relay's own notifications, taken now: the only channel its
    /// NIP-42 verdicts reach.
    async fn inbox_relay_notifications(
        &self,
    ) -> Vec<(RelayUrl, NotificationStreamWithGaps<RelayNotification>)> {
        self.inbox
            .relays()
            .await
            .into_iter()
            .map(|(url, relay)| (url, relay.notifications().with_gaps()))
            .collect()
    }

    /// Watches the inbox relays again after a rebuild: a rebuilt relay is a
    /// new relay object, whose notifications only a fresh receiver reads.
    async fn rewatch_inbox_auth(&self) {
        let tx = self
            .intake
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(tx) = tx {
            let watched = self.inbox_relay_notifications().await;
            self.watch_inbox_auth(watched, &tx);
        }
    }

    /// Spawns one [`run_auth_watch`] per inbox relay in `watched`, and ends
    /// every one an earlier call spawned: their relay objects are gone or
    /// read again here.
    fn watch_inbox_auth(
        &self,
        watched: Vec<(RelayUrl, NotificationStreamWithGaps<RelayNotification>)>,
        tx: &tokio::sync::mpsc::Sender<RawSignal>,
    ) {
        self.auth_watch.send_modify(|generation| *generation += 1);
        self.auth_watches().spawn(watched, tx);
    }

    /// Watches each inbox relay object in `rebuilt`, at the generation the
    /// watches of the others run at: an object still connected keeps its
    /// watch, and with it what that watch knows of a refusal.
    async fn watch_rebuilt_inbox_auth(&self, rebuilt: &[RelayUrl]) {
        let tx = self
            .intake
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let Some(tx) = tx else {
            return;
        };
        let mut watched = Vec::with_capacity(rebuilt.len());
        for url in rebuilt {
            if let Ok(Some(relay)) = self.inbox.relay(url).await {
                watched.push((url.clone(), relay.notifications().with_gaps()));
            }
        }
        self.auth_watches().spawn(watched, &tx);
    }

    /// What spawns an inbox relay object's auth watch.
    fn auth_watches(&self) -> AuthWatches {
        AuthWatches {
            tasks: Arc::clone(&self.tasks),
            generation: Arc::clone(&self.auth_watch),
            cancel: self.cancel_tx.subscribe(),
        }
    }

    /// Registers the router contexts and issues the multiplexed group + inbox
    /// REQs. `phase` drives the GROUP buffer (`Initial` on first start,
    /// `Resubscribe` on resume — a wider clock-skew buffer). A subscribe failure
    /// short-circuits; the caller tears the session down on error.
    ///
    /// `inbox_phase` is separate because the two planes read the phase for
    /// opposite reasons. The group buffer asks "how long was this socket down",
    /// which only the caller knows; the inbox lookback asks "do we know when we
    /// last heard an EOSE", which the PERSISTED cursor answers across process
    /// lifetimes. So a fresh core over a known inbox cursor is a group `Initial`
    /// and an inbox `Resubscribe`.
    ///
    /// `connect_by` is `None` for an open whose pools have had their wait
    /// together ([`Self::connect_both`]): every REQ goes out at once, the
    /// groups' in order and then the inbox's. A start, whose sockets are only
    /// dialled, passes the instant its connect wait ends
    /// ([`SUBSCRIBE_CONNECT_WAIT`]): each REQ then waits for its own relays,
    /// and for no other REQ's.
    async fn register_and_subscribe(
        &self,
        group_subs: &[GroupSubscription],
        inbox_sub: &InboxSubscription,
        now: i64,
        phase: SubscribePhase,
        inbox_phase: SubscribePhase,
        connect_by: Option<tokio::time::Instant>,
    ) -> LiveSyncResult<Vec<RepairKey>> {
        // Diagnostic (M11 e2e triage): HOW MANY circles this (re)subscribe anchors
        // onto, bucketed. It used to join one alias handle per circle, which made
        // the line's cardinality this account's exact circle count — a magnitude
        // Rule 15 forbids even at debug level, and one the handles cannot
        // anonymise because the number of them IS the disclosure. The bucket
        // keeps the signal the triage wanted ("did the fresh circle reach the
        // REQ at all"); WHICH circle each later per-circle line concerns is still
        // named by a handle there.
        let circle_count: usize = group_subs.iter().map(|g| g.group_ids_hex.len()).sum();
        // log-scan-ok: the only {:?} here are SubscribePhase, a fieldless enum whose Debug is a variant name
        log::debug!(
            "[live_sync::subscribe] register_and_subscribe phase={phase:?} \
             inbox_phase={inbox_phase:?}: circles={}",
            crate::log_alias::bucket(circle_count)
        );
        let ctx = self.ctx();
        // The endpoints this (re-)subscribe actually OPENED — taken by a
        // connected relay, not merely requested or queued. A background burst
        // waits on exactly this set, so a relay that refused the REQ or is not
        // connected can never make a burst spend its whole backlog budget, and
        // a burst that issued no inbox REQ expects no inbox endpoint.
        let mut opened: Vec<RepairKey> = Vec::new();
        // Each group REQ, and `None` for the inbox's.
        let reqs = group_subs.iter().map(Some).chain(std::iter::once(None));
        let Some(connect_by) = connect_by else {
            for req in reqs {
                opened.extend(
                    self.issue(&ctx, req, inbox_sub, now, phase, inbox_phase)
                        .await?,
                );
            }
            return Ok(opened);
        };
        // Each REQ goes out once its OWN relays are connected, or at
        // `connect_by` for one that is not, so a relay holds back only the
        // REQs it is asked and never the other pool's. A REQ still waits for
        // the SLOWEST of its relays, never the first: a relay still
        // connecting when the REQ goes out has it only queued, is left out
        // of the REQ's coverage, and what it then replays is taken in
        // unordered (Security Rule 12). One REQ is issued at a time, in the
        // order the waits end.
        let mut connected: FuturesUnordered<_> = reqs
            .map(|req| async move {
                match req {
                    Some(g) => connected_by(&self.client, &g.relays, connect_by).await,
                    None => connected_by(&self.inbox, &inbox_sub.relays, connect_by).await,
                }
                req
            })
            .collect();
        while let Some(req) = connected.next().await {
            // Interruptible: a `stop` raised during the wait is honoured
            // before anything of this REQ is recorded or issued.
            if self.shutdown.load(Ordering::Acquire) {
                return Err(LiveSyncError::NoSession);
            }
            opened.extend(
                self.issue(&ctx, req, inbox_sub, now, phase, inbox_phase)
                    .await?,
            );
        }
        Ok(opened)
    }

    /// Issues one REQ of an open: a group REQ, or for `None` the inbox's,
    /// which an open with no inbox relays does not issue.
    async fn issue(
        &self,
        ctx: &SubscribeCtx<'_>,
        req: Option<&GroupSubscription>,
        inbox_sub: &InboxSubscription,
        now: i64,
        phase: SubscribePhase,
        inbox_phase: SubscribePhase,
    ) -> LiveSyncResult<Vec<RepairKey>> {
        if let Some(g) = req {
            return ctx
                .issue_group(&g.relays, &g.sub_id, &g.group_ids_hex, phase, now)
                .await;
        }
        // What the health probe may expect on the wire: an inbox REQ this open
        // did not issue is not a REQ a relay deleted.
        self.inbox_req_open
            .store(!inbox_sub.relays.is_empty(), Ordering::Release);
        if inbox_sub.relays.is_empty() {
            return Ok(Vec::new());
        }
        self.processor.forget_unrecorded_inbox_floors();
        ctx.issue_inbox(&inbox_sub.relays, &inbox_sub.sub_id, inbox_phase, now)
            .await
    }

    /// See [`SubscribeCtx::subscribe_bucket`].
    #[cfg(test)]
    async fn subscribe_bucket(
        &self,
        relays: Vec<String>,
        sub_id: SubscriptionId,
        filter: Filter,
    ) -> LiveSyncResult<Vec<RelayUrl>> {
        self.ctx().subscribe_bucket(relays, sub_id, filter).await
    }

    /// Stops the session: signals shutdown, CLOSEs every REQ, shuts down the
    /// `Client`, and clears the router. Terminal for this `Client` — a fresh
    /// [`Self::new_local`] is required to restart (the salt is zeroized on drop).
    ///
    /// Serialized against [`Self::start`] / [`Self::resume_after_background`] via
    /// the lifecycle lock: a stop requested while a start is in flight waits for
    /// that start to finish (pool intact) before tearing the `Client` down, so
    /// the start's subscribe never observes an emptied pool (a relay not found).
    ///
    /// The `shutdown` flag is raised BEFORE contending for the lifecycle lock so a
    /// holder mid-flight in its (network-touching) connect + subscribe sequence
    /// observes it at its interruption points (`subscribe_bucket` and the
    /// post-`wait_for_connection` checks in start/resume/`subscribe_circle`) and
    /// bails, releasing the lock promptly instead of making this stop wait out the
    /// holder's full relay round-trip — the previously "un-bounded subscribe" the
    /// lifecycle doc flags as the sole thing that could delay logout.
    ///
    /// The no-relays invariant (commit 734a88a) holds for every stop whose
    /// holder lets go in time: the engine pool is emptied ONLY by
    /// [`Self::stop_inner`]'s `client.shutdown()`, which then runs UNDER the
    /// lifecycle lock — i.e. only after any in-flight start/subscribe has
    /// released it. So a concurrent start either finishes (or bails) with the
    /// pool still intact before this stop can clear it, or — if it has not yet
    /// taken the lock — observes `shutdown` on entry and fails closed
    /// ([`LiveSyncError::NoSession`]), never subscribing onto an emptied pool.
    /// Raising the flag early only lets a holder fail closed SOONER. Past the
    /// lock's budget the pool is shut beside the holder (above): a start then
    /// fails on it, in a session being stopped, which is the one place that is
    /// what is wanted.
    ///
    /// Bounded ([`Self::STOP_LOCK_BUDGET`]): a holder of the lifecycle lock
    /// that does not let go in time — a wedged relay call — does not hold a
    /// logout. The teardown then runs beside it, without the lock: the holder
    /// has already been told to bail (the flag above), and whatever it still
    /// asks of the pool after the pool is shut fails, which is what a stop
    /// wants of it. Every socket and REQ of this session is closed either way.
    pub async fn stop(&self) -> StopOutcome {
        self.stop_within(Self::STOP_LOCK_BUDGET).await
    }

    /// [`Self::stop`], waiting at most `budget` for the lifecycle lock.
    #[cfg(any(test, feature = "test-utils"))]
    pub async fn stop_within_for_test(&self, budget: Duration) -> StopOutcome {
        self.stop_within(budget).await
    }

    /// Makes the next own REQ of the circle `group_id_hex` fail, as a relay
    /// that took none would.
    #[cfg(any(test, feature = "test-utils"))]
    pub fn fail_next_subscribe_of_for_test(&self, group_id_hex: &str) {
        *self
            .subscribe_fault
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(group_id_hex.to_owned());
    }

    /// Has every REQ issued so far waited out the EOSE wait, as that much
    /// time passing would.
    #[cfg(any(test, feature = "test-utils"))]
    pub fn pass_the_eose_wait_for_test(&self) {
        self.processor.pass_the_eose_wait_for_test();
    }

    /// The group events the ingest worker has taken in, held or ingested,
    /// in the order they arrived — before any ordering of a held batch.
    #[cfg(any(test, feature = "test-utils"))]
    #[must_use]
    pub fn group_events_taken_in_for_test(&self) -> Vec<nostr::prelude::EventId> {
        self.processor.group_events_taken_in_for_test()
    }

    /// Whether an endpoint of `relay` has settled in its current generation:
    /// what it sent before its `EOSE` or `CLOSED` has been ingested.
    #[cfg(any(test, feature = "test-utils"))]
    #[must_use]
    pub fn endpoint_settled_for_test(&self, relay: &RelayUrl) -> bool {
        self.processor.endpoint_settled_for_test(relay)
    }

    /// Resolves once `done` holds, read now and again each time an endpoint
    /// settles — after its `EOSE` or `CLOSED` was taken in and anchored.
    /// Unbounded: the caller bounds it.
    #[cfg(any(test, feature = "test-utils"))]
    pub async fn settles_until_for_test(&self, done: impl Fn() -> bool) {
        self.processor.settles_until_for_test(done).await;
    }

    /// The relays the engine pool holds now.
    #[cfg(any(test, feature = "test-utils"))]
    pub async fn relays_in_pool_for_test(&self) -> Vec<RelayUrl> {
        self.client.relays().await.into_keys().collect()
    }

    /// How many REQ re-issues the repair task holds pending.
    #[cfg(any(test, feature = "test-utils"))]
    #[must_use]
    pub fn repairs_pending_for_test(&self) -> usize {
        self.repair.pending_len()
    }

    /// How many follows have ended so far ([`Self::follows_ended_for_test`]).
    #[cfg(any(test, feature = "test-utils"))]
    #[must_use]
    pub fn follows_for_test(&self) -> u64 {
        self.follows.count.load(Ordering::SeqCst)
    }

    /// Waits until more than `seen` follows have ended.
    #[cfg(any(test, feature = "test-utils"))]
    pub async fn follows_ended_for_test(&self, seen: u64) {
        loop {
            let ended = self.follows.ended.notified();
            tokio::pin!(ended);
            ended.as_mut().enable();
            if self.follows.count.load(Ordering::SeqCst) > seen {
                return;
            }
            ended.await;
        }
    }

    /// Holds the lifecycle lock as a wedged start or pause would.
    #[cfg(any(test, feature = "test-utils"))]
    pub async fn hold_lifecycle_for_test(&self) -> tokio::sync::OwnedMutexGuard<()> {
        Arc::clone(&self.lifecycle).lock_owned().await
    }

    async fn stop_within(&self, budget: Duration) -> StopOutcome {
        self.shutdown.store(true, Ordering::Release);
        // No drive begins a hold from here on.
        self.processor.leave_foreground();
        // Raise cancel with the flag, not later: the receiver may be parked in
        // `recv().await` where it can never observe `shutdown`, and the pool's
        // `Shutdown` notification is not a guaranteed wake (see `run_receiver`).
        //
        // `send_replace`, NOT `send`. `watch::Sender::send` returns `Err` and
        // DISCARDS THE VALUE when no receiver exists — and no receiver exists
        // for exactly the window this cancel is designed to cover: the channel
        // is built in `new_local` with its initial receiver dropped, so the
        // count is zero until `start` calls `subscribe`. A `stop` racing an
        // in-flight `start` would therefore have its cancel silently thrown
        // away, the receiver would subscribe to a `false`, and the whole
        // mechanism would fall back to the pool notification it exists to stop
        // trusting. `send_replace` always stores and cannot fail. (The
        // processor's own receiver exists from construction; the tasks' do
        // not.)
        self.cancel_tx.send_replace(true);
        // Before the lock, whose holder may be waiting for a relay's answer.
        self.circle.host().gate().stop_sends();
        // Diagnostic (teardown-hang triage): these bracket the two awaits `stop`
        // can park on — the lifecycle-lock acquire and `stop_inner` — so a drive
        // log pinpoints WHERE a teardown stalls (or, if none of these appear at
        // all, that `stop` was never entered → the hang is upstream at the FFI /
        // Dart stream-cancel boundary, not here). Pseudonymous, no key material.
        log::debug!("[live_sync] stop: shutdown flagged; awaiting lifecycle lock");
        let lifecycle = bounded(budget, self.lifecycle.lock()).await;
        if lifecycle.is_ok() {
            log::debug!("[live_sync] stop: lifecycle lock acquired");
        } else {
            log::warn!("[live_sync] stop: the lifecycle lock was not had in time; tearing down beside its holder");
        }
        self.stop_inner().await;
        drop(lifecycle);
        // Again, for a hold that was beginning as the first landed.
        self.circle.host().gate().stop_sends();
        self.join_tasks(Self::STOP_JOIN_BUDGET).await
    }

    /// How long [`Self::stop`] waits for the lifecycle lock before it tears
    /// down beside its holder: one relay control-plane op, the longest a
    /// holder that has seen the shutdown flag needs to bail.
    const STOP_LOCK_BUDGET: Duration = RELAY_LIFECYCLE_OP_TIMEOUT;

    /// Awaits the supervisor tasks spawned by [`Self::start`], bounded.
    ///
    /// This is what turns `stop` into a happens-before edge for the `Arc`
    /// drops. Without it `stop` returns while `run_worker` may still hold
    /// `Arc<EngineProcessor>` → `Arc<CircleManager>` → the Rule-14
    /// `LiveSessionGuard`, so a caller reclaiming an orphaned session could not
    /// tell a released guard from one about to be released.
    ///
    /// On timeout the tasks are deliberately NOT aborted. Aborting
    /// `run_worker` only stops it awaiting its inner panic-isolation spawn;
    /// that inner task holds its own `Arc<EngineProcessor>` and runs to
    /// completion regardless, so an abort buys no earlier drop and loses the
    /// task's own signalling. Reporting [`StopOutcome::TimedOut`] and letting
    /// the caller's `acquire` remain the authority is both simpler and honest.
    async fn join_tasks(&self, budget: Duration) -> StopOutcome {
        // Take the handles OUT under the lock, then drop the guard before the
        // first await — a `std::sync::MutexGuard` held across `.await` would
        // make this future non-`Send`.
        let handles: Vec<JoinHandle<()>> = {
            let mut tasks = self.tasks.lock().unwrap_or_else(PoisonError::into_inner);
            std::mem::take(&mut *tasks)
        };
        if handles.is_empty() {
            return StopOutcome::NotStarted;
        }

        // Join under one shared deadline, keeping every handle we did NOT get
        // to. `timeout` takes `&mut handle` (a `JoinHandle` is `Unpin`) so a
        // handle SURVIVES its own elapsed timeout instead of being consumed.
        //
        // Restoring the survivors is load-bearing, not tidiness. An earlier
        // version moved every handle into one timed future, so a timeout
        // dropped them all — detaching the tasks, since tokio never aborts on
        // drop — and left `self.tasks` empty forever. The next `stop` then took
        // an empty vec and answered `NotStarted`, which the FFI maps to
        // "drained": a fail-OPEN on the one invariant this type exists to
        // report, hit precisely by the caller the docs tell to re-check after a
        // `TimedOut`.
        let deadline = Instant::now() + budget;
        let mut pending: Vec<JoinHandle<()>> = Vec::new();
        for mut handle in handles {
            let remaining = deadline.saturating_duration_since(Instant::now());
            // Once the budget is gone, keep the rest without awaiting them.
            if pending.is_empty() && !remaining.is_zero() {
                // A panicked task is still a DROPPED task, which is all this
                // join asserts; `JoinError` is therefore not a failure here.
                if bounded(remaining, &mut handle).await.is_ok() {
                    continue;
                }
            }
            pending.push(handle);
        }

        if pending.is_empty() {
            return StopOutcome::Drained;
        }
        let outstanding = pending.len();
        {
            let mut tasks = self.tasks.lock().unwrap_or_else(PoisonError::into_inner);
            // A concurrent `start` may have spawned fresh tasks while we were
            // joining; append rather than overwrite so neither set is lost.
            tasks.extend(pending);
        }
        // Bucketed: an exact task count is one per subscribed plane/relay, so it
        // sizes this account's relay set (Security Rule 15).
        log::warn!(
            "[live_sync] stop: supervisor join timed out with {} task(s) \
             outstanding; the manager Arc may still be held",
            crate::log_alias::bucket(outstanding)
        );
        StopOutcome::TimedOut
    }

    /// Bound on the post-teardown supervisor join.
    ///
    /// Sized to let a healthy task that has already been signalled finish its
    /// current event, without waiting on one that is wedged.
    ///
    /// Note this is the SMALLEST term in `stop`, so shortening it is not what
    /// bounds a caller. `stop` first awaits the lifecycle lock (for at most
    /// [`Self::STOP_LOCK_BUDGET`]), then `stop_inner` spends up to five
    /// `RELAY_LIFECYCLE_OP_TIMEOUT`s: about seventy seconds in all, at worst.
    const STOP_JOIN_BUDGET: Duration = Duration::from_secs(5);

    /// The teardown body of [`Self::stop`], WITHOUT acquiring the lifecycle lock.
    ///
    /// Callers hold the lifecycle lock (via [`Self::stop`] or from within
    /// [`Self::start`]'s error path) — but a stop that could not have it in
    /// time, which runs this beside the holder it already told to bail, and
    /// every step here is bounded and safe to repeat. Setting the `shutdown` flag here —
    /// under the lifecycle lock — is what makes [`Self::start`]'s shutdown check
    /// authoritative (a stop can flip `shutdown` only while holding the lock, so
    /// a concurrent start either finishes first or observes the flag and fails
    /// closed).
    async fn stop_inner(&self) {
        // Signal shutdown FIRST so the supervisor/receiver tasks die, then tear
        // down. The engine owns convergence internally now, so there is no
        // detached converge task to drain (the old cross-core race close).
        // (`stop` already raised the flag before taking the lifecycle lock; this
        // re-raise covers `start`'s error path, which calls `stop_inner` directly.)
        log::debug!("[live_sync] stop_inner: entered");
        self.shutdown.store(true, Ordering::Release);

        // Drop the pause marker's `Sender` clone. `run_worker` exits when its
        // channel closes, which happens only once EVERY sender is gone; holding
        // this one would park the worker in `rx.recv()` forever, `join_tasks`
        // would report `TimedOut`, and the Rule-14 `LiveSessionGuard` would read
        // as still held by a session that has stopped.
        drop(
            self.intake
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take(),
        );

        // Best-effort, bounded teardown: the shutdown flag is already set, so the
        // supervisor/receiver tasks die regardless; a wedged pool op must not
        // block logout/teardown. `stop` returns (), so a timeout cannot propagate.
        if bounded(RELAY_LIFECYCLE_OP_TIMEOUT, self.unsubscribe_both())
            .await
            .is_err()
        {
            log::warn!("[live_sync] stop: unsubscribe_all timed out; proceeding");
        }
        log::debug!("[live_sync] stop_inner: unsubscribe_all returned");
        // Terminate BEFORE `shutdown`, and prove it. `shutdown` clears the pool
        // map, and `relay_health` can only report relays the pool still has: a
        // relay left up by then, by a dial asked for after the termination (see
        // [`Self::terminate_all_relays`]), would be invisible to it. Proving
        // every relay terminated while they are all still IN the pool is where
        // that is seen.
        if bounded(RELAY_LIFECYCLE_OP_TIMEOUT, self.terminate_all_relays())
            .await
            .is_err()
        {
            log::warn!("[live_sync] stop: relay termination timed out; proceeding");
        }
        if bounded(RELAY_LIFECYCLE_OP_TIMEOUT, async {
            self.client.shutdown().await;
            self.inbox.shutdown().await;
        })
        .await
        .is_err()
        {
            log::warn!("[live_sync] stop: client shutdown timed out; proceeding");
        }
        // Bounded like every step here, so a pool that will not close cannot
        // wedge a logout.
        let _ = bounded(RELAY_LIFECYCLE_OP_TIMEOUT, self.close_drive_pool()).await;
        log::debug!("[live_sync] stop_inner: client shutdown returned");
        // Bound the router clear too. `router.write()` is an in-memory `RwLock`
        // whose readers (the worker's per-event `lookup`) never hold the guard
        // across an await, so in steady state it acquires in << 1 ms — but this was
        // the ONE teardown step with neither a timeout nor a log, so a hypothetical
        // stuck reader could wedge logout INVISIBLY. Bounding + logging it means
        // teardown can never silently hang here; on timeout we warn and skip — a
        // stale router only drops events (which the cursor + catch-up re-fetch), it
        // never forks MLS state.
        if bounded(RELAY_LIFECYCLE_OP_TIMEOUT, async {
            self.router.write().await.clear();
        })
        .await
        .is_err()
        {
            log::warn!("[live_sync] stop: router clear timed out; proceeding");
        }
        // Every REQ is closed: drop the inbox anchor so a stray EOSE arriving
        // after teardown cannot redeem a generation for a subscription this
        // session no longer owns. (The per-circle group anchors are dropped by
        // `unsubscribe_circle`; a stopped session's router is cleared above, so
        // this is belt-and-braces on the one anchor that outlives no REQ.)
        self.processor.forget_inbox_subscription();
        self.processor.drop_caught_up_marks();
        log::debug!("[live_sync] stop_inner: router cleared; emitting SessionStopped");
        self.bus.send(LiveSyncEvent::Status {
            reason: SyncStatusReason::SessionStopped,
        });
    }

    /// Re-anchors the session after a background period / reconnect — and, in
    /// the burst model, OPENS one background burst.
    ///
    /// Reconnects any dropped relays, then re-issues every subscription with the
    /// **wider** `Resubscribe` clock-skew buffer anchored at each circle's
    /// persisted cursor, so events that arrived while the socket was down are
    /// re-fetched losslessly (the cursor advances only on applied events). The
    /// long-lived supervisor tasks and the notifications receiver are untouched,
    /// so there is no miss window. A no-op (other than a `BackgroundResumed`
    /// status) if the session was never started.
    ///
    /// This is the FOREGROUND re-anchor — the app-resume re-anchor and the
    /// health tick's whole-session repair — so it ALWAYS carries the inbox REQ,
    /// at any [`INBOX_BURSTS_PER_REQ`]. The fold is a background-burst
    /// behaviour and belongs to [`Self::open_background_burst`]; taking it here
    /// would let a foreground re-anchor CLOSE the standing inbox REQ (the
    /// `unsubscribe_all` above is unconditional) and then not re-issue it,
    /// leaving the device unable to receive an invitation for as long as the app
    /// is open.
    ///
    /// A foreground open, so only for a caller that claims the foreground:
    /// it leaves the session in the foreground lifecycle, names a circle that
    /// can no longer move and asks for a drive. On [`Claim::Nothing`] it is
    /// refused before it touches the session.
    ///
    /// See [`Self::resume_burst`] for the rest of what an open does.
    ///
    /// # Errors
    ///
    /// Returns [`LiveSyncError::NotForeground`] if the caller claims nothing
    /// or the app left ([`Self::leave_front`]) before the open took hold, or
    /// another [`LiveSyncError`] if a re-subscription fails.
    pub async fn resume_after_background(&self, claim: Claim) -> LiveSyncResult<()> {
        let Some(kind) = self.hear(claim) else {
            return Err(LiveSyncError::NotForeground);
        };
        let lifecycle = self.lifecycle.lock().await;
        self.resume_burst(&lifecycle, kind, INBOX_BURSTS_PER_REQ, None, None)
            .await
    }

    /// Re-dials both pools after the device's default network changed: the
    /// pause, then the foreground open, under one lifecycle acquisition.
    ///
    /// Not [`Self::resume_after_background`]: a socket the old network
    /// carried still reads `Connected` to the pool until a ping goes
    /// unanswered, up to two ping intervals later, and an open connects only
    /// what is not: the open rebuilds only a relay whose connection ended
    /// ([`Self::rebuild_ended_relays`]), and the pause ends every one. A
    /// session already paused needs only the open (tracker
    /// T-POOL-PING-BLIND). The pause forgets a network return the repair task
    /// had not acted on, so it is said again once the open has succeeded: a
    /// relay a stored record could not reach on the old network is called on
    /// this one at once, at most once a minute (`NETWORK_BACK_FLOOR_MS`).
    ///
    /// On [`Claim::Nothing`] it is refused before it touches the session.
    ///
    /// # Errors
    ///
    /// Returns [`LiveSyncError::NotForeground`] if the caller claims nothing
    /// or the app left ([`Self::leave_front`]) before the open took hold, or
    /// another [`LiveSyncError`] if the pause or a re-subscription fails.
    pub async fn reconnect_after_network_change(&self, claim: Claim) -> LiveSyncResult<()> {
        let Some(kind) = self.hear(claim) else {
            return Err(LiveSyncError::NotForeground);
        };
        let lifecycle = self.lifecycle.lock().await;
        self.still_asked(kind)?;
        log::info!("[live_sync] the network changed: re-dialling every live socket");
        if !self.paused.load(Ordering::Acquire) {
            self.pause_locked(&lifecycle).await?;
        }
        // The open withdraws the pause's close, and a send under way may hold
        // sockets of the old network: this one stays owed until it has ended.
        self.circle
            .host()
            .send_pool()
            .close_when_idle(CloseUntil::Closed)
            .await;
        self.resume_burst(&lifecycle, kind, INBOX_BURSTS_PER_REQ, None, None)
            .await?;
        self.repair.note_network_back();
        Ok(())
    }

    /// Opens ONE background burst: the same re-anchor, plus the two things that
    /// are true only between publish ticks — the inbox REQ is folded onto every
    /// [`INBOX_BURSTS_PER_REQ`]-th burst, and the burst counter that decides it
    /// advances.
    ///
    /// Separate from [`Self::resume_after_background`] because that function is
    /// ALSO the foreground's re-anchor, on two paths that must never consume a
    /// fold position: the app-resume re-anchor and the 15-minute health tick.
    ///
    /// # Errors
    ///
    /// Returns [`LiveSyncError`] if a re-subscription fails.
    pub async fn open_background_burst(&self) -> LiveSyncResult<()> {
        let lifecycle = self.lifecycle.lock().await;
        self.resume_burst(
            &lifecycle,
            BurstKind::Background,
            INBOX_BURSTS_PER_REQ,
            None,
            None,
        )
        .await
    }

    /// [`Self::open_background_burst`] for a caller that measured the OS
    /// budget the burst has, `budget_ms` from now: no pass of the burst begins
    /// a relay call it would not have the room to finish, so the OS cutting
    /// the process never strands one as possibly exposed. Measured from the
    /// call and set under the lock, as the burst is entered: a pause that has
    /// the lock first writes a lifecycle that would clear it.
    ///
    /// `sends_permitted` is whether Haven may restart sharing by itself, read
    /// after `sends_epoch`, the token of the process's sends latch (K1.4,
    /// K1.5). When permitted, the open's first drive is the burst's own
    /// background drive, before any other drive of the burst: what a circle
    /// owes — an eviction, a queued change — goes in the room the budget
    /// leaves for a first send, and none of it is declined first by a drive
    /// that may only receive. Permitted or not, every hold of the burst is
    /// cut once the latch has moved past `sends_epoch`: it then sends nothing,
    /// not even again what a relay was already sent.
    ///
    /// # Errors
    ///
    /// As [`Self::open_background_burst`].
    pub async fn open_background_burst_within(
        &self,
        budget_ms: u64,
        sends_permitted: bool,
        sends_epoch: u64,
    ) -> LiveSyncResult<()> {
        let ends = self.processor.burst_end(Some(budget_ms));
        let lifecycle = self.lifecycle.lock().await;
        self.resume_burst(
            &lifecycle,
            BurstKind::Background,
            INBOX_BURSTS_PER_REQ,
            ends,
            Some(BackgroundSends {
                permitted: sends_permitted,
                window: None,
                epoch: sends_epoch,
            }),
        )
        .await
    }

    /// A background burst's maintenance (K1.4), for its caller to ask after
    /// the burst's location pass: the `KeyPackage` and stored-send work of
    /// `run_maintenance`, in a hold whose window is what is left of the
    /// burst, when `sends_permitted` (read after `sends_epoch`, as at the
    /// open) lets the hold send and the room is there. Nothing outside a
    /// burst, or once it has been paused or the session stopped.
    pub async fn run_burst_maintenance(&self, sends_permitted: bool, sends_epoch: u64) {
        if sends_permitted {
            let _ran = self.processor.burst_maintenance(true, sends_epoch).await;
        }
    }

    /// [`Self::resume_after_background`] / [`Self::open_background_burst`] with
    /// the caller's kind and the inbox fold period injected, so the "one inbox
    /// REQ per `k` bursts" behaviour is testable at a `k` the shipped constant
    /// does not currently take.
    ///
    /// # What a burst open does beyond a plain re-anchor
    ///
    /// * **clears `paused` (and the radio-off flag) under the lock, before
    ///   `connect()`, and RESTORES both on every failure exit** — the gates
    ///   (`run_repair`, the health tick, the delta ops) must see a live session
    ///   for the whole open, and the lock serialises this open behind a pause
    ///   that is still draining. There is no `finally` here and no caller that
    ///   supplies one, so an open that cleared the flags and then failed would
    ///   leave the session gate-open with sockets up and REQs missing; each exit
    ///   below puts them back itself. The lock alone does NOT protect the router
    ///   entries this open registers: a pause whose marker ack timed out has
    ///   released the lock with that marker still queued, so what stops it
    ///   wiping this burst is the registration count the marker carries
    ///   ([`super::router::Router::clear_if_unchanged`]). The exit that already
    ///   opened sockets also emits [`SyncStatusReason::Paused`], because
    ///   lowering the radio-off flag let the monitor report this open's
    ///   `Connecting`/`Connected` and a consumer left on those would call a
    ///   session subscribed to nothing healthy;
    /// * **rebuilds every relay object whose connection ended** — a pause's
    ///   termination, or a drop the repair task has not re-dialled yet — so
    ///   its dial goes out now, on a fresh object ([`dial_fresh`]);
    /// * **registers the relay UNION of the active set** — a circle
    ///   subscribed while paused registered no relay in the pool (the pause has
    ///   no socket to add one to), so without this its REQ would be issued to a
    ///   relay the pool does not hold, `retry_until_accepted` would exhaust, and
    ///   the `?` below would fail the WHOLE open. The circle would then never
    ///   receive in the background, silently;
    /// * **re-sweeps `unsubscribe_all` when the pool view is non-empty** — a
    ///   partial pause sweep leaves ids REGISTERED, and an object this open does
    ///   not rebuild, up or with a dial in flight, replays those OLD REQs through
    ///   the relay pool's own `resubscribe()` AHEAD of the ones this burst is
    ///   about to issue. A stale REQ's `EOSE` would then consume
    ///   the new generation's advance for a window it never asked for. Sweeping
    ///   BEFORE `connect()` means the CLOSEs are flushed first.
    ///
    /// # Lifecycle lock
    ///
    /// **The caller holds it**, and the guard is taken by reference rather than
    /// merely documented (the contract [`RepairPlane::reissue`] states in prose)
    /// because one caller needs the acquisition to cover more than the open:
    /// [`Self::maintain_subscription_health`] reads `paused` under it, and
    /// re-taking the lock here would let a pause slip between that read and this
    /// open — which is the entire point of the read. Serializing against `stop`
    /// (and `start`, and a draining `pause`) is what the lock buys everyone
    /// else: an open re-issues subscriptions, so it must not race a `stop`'s
    /// pool-clearing shutdown, which would make the re-subscribe fail with the
    /// pool's "relay not found". Under the lock, the shutdown check below is
    /// authoritative.
    ///
    /// # Errors
    ///
    /// Returns [`LiveSyncError`] if a re-subscription fails.
    async fn resume_burst(
        &self,
        lifecycle: &TokioMutexGuard<'_, ()>,
        kind: BurstKind,
        inbox_every: u32,
        ends: Option<BurstEnd>,
        sends: Option<BackgroundSends>,
    ) -> LiveSyncResult<()> {
        self.still_asked(kind)?;
        // Close the window BEFORE anything that can fail. Everything below —
        // the shutdown checks, and `register_and_subscribe`'s short-circuit on
        // the first bucket no relay accepted — returns `Err` with REQs of the
        // PREVIOUS burst never re-issued, and each of those is still marked
        // settled by the burst that did open it. Leaving them standing would let
        // `wait_backlog_settled` answer `Settled` for an open that issued
        // nothing, and the caller would encrypt believing a peer commit had been
        // applied.
        *self.burst_window.write().await = BurstWindow::Closed;
        if self.shutdown.load(Ordering::Acquire) {
            return Err(LiveSyncError::NoSession);
        }
        self.reopen_drive_pool().await;
        // Leave the paused state BEFORE anything touches a socket: every gate
        // reads this flag, and a burst that connected while still flagged paused
        // would have its own repairs and health tick refuse to act. Whether it
        // WAS paused is what decides which inbox auth watches are spawned below.
        //
        // Lowering the radio-off flag with it is what LICENSES the sockets this
        // open is about to open: the watch would otherwise cut this burst's own
        // `connect()` as an unrequested one. It goes down first, and it goes
        // back up on every failure exit below — an open that clears these flags
        // and then fails would leave sockets up, zero or partial REQs, and every
        // gate that reads `paused` wide open, with nothing else in the engine to
        // re-raise them.
        // A circle whose routing moved, or whose prior relays' day is over,
        // is listed where it now lives before the open issues anything: while
        // paused that only moves the model, which this open then issues.
        if self.paused.load(Ordering::Acquire) {
            self.circle.reconcile_routing().await;
            self.repair_plane().follow_routing_locked().await;
        }
        // This burst's settle window is measured from THIS burst's commit
        // traffic, its own drive's below included; a commit the previous
        // burst already settled must not hold the radio open again.
        self.processor.reset_commit_activity();
        // The burst's own background drive, when it may send: before the
        // burst's lifecycle is written, so no drive of the burst — the drive
        // task's, a come-back — runs ahead of it and declines what it owes.
        // On the publish pool; this open's sockets are not needed for it.
        if let Some(sends) = sends.filter(|sends| sends.permitted) {
            self.processor
                .drive_burst_open(true, sends.epoch, ends)
                .await;
        }
        let was_paused = self.paused.swap(false, Ordering::AcqRel);
        self.radio_off.store(false, Ordering::Release);
        // The inbox fold, decided ONCE and only for a background burst. The
        // foreground re-anchors share this path and their `unsubscribe_all` is
        // unconditional, so one that folded the inbox away would close the
        // standing `kind:1059` REQ and not re-issue it — no invitation could
        // arrive for as long as the app stayed open. They neither read nor
        // advance the period.
        let issues_inbox = self.issues_inbox(kind, inbox_every);
        // Set before any REQ is issued, so no event this open delivers can be
        // resolved under the previous open's lifecycle.
        self.enter_burst(kind, ends, sends.map(|sends| sends.epoch))?;

        let active = self.active.read().await.clone();
        if let Some(active) = &active {
            for relay in group_relays(active) {
                register_live(&self.client, relay.as_str()).await;
            }
            for relay in &active.inbox_relays {
                register_live(&self.inbox, relay.as_str()).await;
            }
        }

        // An ended object is rebuilt below and takes its registrations with it,
        // but one with a dial in flight replays a leftover through the pool's
        // own `resubscribe()` once its socket is up — ahead of this burst's
        // REQs. Flush the CLOSEs first.
        if self.pool_subscription_count().await > 0
            && bounded(RELAY_LIFECYCLE_OP_TIMEOUT, self.unsubscribe_both())
                .await
                .is_err()
        {
            log::warn!("[live_sync] burst open: pre-connect unsubscribe_all timed out");
        }

        // Every relay whose connection ended is dialled again on a fresh
        // object. After a pause that is every relay, and every auth watch is
        // spawned again; in the foreground only a rebuilt inbox object needs
        // one, and the others keep theirs. One that ended while live owes its
        // REQs what it was asked, even if the repair task never read it.
        if !was_paused {
            self.ctx().owe_every_ended().await;
        }
        self.rebuild_ended_relays(was_paused).await;

        // Same fresh-reconnect race as `start`: let the sockets just dialled finish
        // their handshake (early-returning wait) before re-issuing the REQs, so a
        // re-subscribe does not drop into `Output.failed` and orphan the circle.
        self.connect_both().await;

        // Interruptible: a concurrent `stop` may have raised `shutdown` during the
        // connect wait. Bail (fail closed) before re-issuing any REQ so the
        // lifecycle lock is released promptly; the stop's `stop_inner` tears the
        // client down. Nothing to unwind here — resume re-uses the live supervisor
        // and has registered no new router state yet.
        //
        // The pause flag is restored, the radio is NOT re-cut: `stop_inner` is
        // already terminating every relay and its own drain is bounded, so a
        // second, uncapped Rule-13 wait on this exit could only wedge teardown.
        if self.shutdown.load(Ordering::Acquire) {
            self.repause();
            return Err(LiveSyncError::NoSession);
        }

        // Owed before any REQ goes out: the worker comes back at this open's
        // first relay `EOSE`, which a fast relay sends before the subscribe
        // returns.
        self.processor.owe_come_back();
        if let Some(active) = active {
            let now = i64::try_from(nostr::prelude::Timestamp::now().as_secs()).unwrap_or(i64::MAX);
            // Re-anchor the STORED live set (base buckets + any dynamic singletons)
            // under their frozen sub-ids — NO re-bucketing, so nothing is orphaned
            // and a dynamically-added circle is re-anchored too. `Resubscribe`
            // phase widens the group buffer for a lossless offline-gap backfill.
            let group_subs: Vec<GroupSubscription> = active
                .group_subs
                .iter()
                .map(to_group_subscription)
                .collect();
            // An inbox-only relay sees a `#p` REQ only on a fold burst; on every
            // other one this burst opens no inbox endpoint at all, and therefore
            // expects none.
            let inbox_sub = InboxSubscription {
                relays: if issues_inbox {
                    active.inbox_relays.clone()
                } else {
                    Vec::new()
                },
                sub_id: active.inbox_sub_id.clone(),
            };
            match self
                .register_and_subscribe(
                    &group_subs,
                    &inbox_sub,
                    now,
                    SubscribePhase::Resubscribe,
                    SubscribePhase::Resubscribe,
                    None,
                )
                .await
            {
                Ok(opened) => *self.burst_window.write().await = BurstWindow::Open(opened),
                // The burst is dead but the SESSION is not, and `connect()` has
                // already run: without this the engine sits with live sockets,
                // zero or partial REQs and open gates until the next tick — the
                // exact between-tick presence P4 promises does not happen. Put
                // it back by the pause itself, which also says `Paused` over
                // the `Connected` this open's sockets reported: the REQs the
                // buckets that did subscribe issued are answered until their
                // CLOSE lands, and only the pause's drain marker stops the
                // worker redeeming those answers before their coverage and
                // caught-up marks are forgotten — forgotten first, a relay's
                // `EOSE` would mark its circle caught up in a paused session.
                Err(err) => {
                    if self.pause_locked(lifecycle).await.is_err() {
                        // A stop overtook the open; its teardown cuts the radio.
                        self.repause();
                    }
                    return Err(err);
                }
            }
        }

        self.bus.send(LiveSyncEvent::Status {
            reason: SyncStatusReason::BackgroundResumed,
        });
        // A FOREGROUND open is where a circle that can no longer move is
        // named; only a foreground open: the verdict is one observation, and
        // a burst is not where the user is told.
        //
        // Either kind asks for a drive of the stored records, in the mode its
        // lifecycle gives: the full one in the foreground; in a burst the one
        // that only finishes what a relay has already decided. On the drive
        // task, never here: this holds the lifecycle lock.
        if matches!(kind, BurstKind::Foreground { .. }) {
            self.serve_the_foreground();
        } else {
            self.processor.request_drive();
        }
        Ok(())
    }

    /// Refuses a foreground open the app has left since it was asked, before it
    /// touches the session: the app may be back by now, and what its return
    /// entered, or the burst that runs, is not this open's to pause.
    fn still_asked(&self, kind: BurstKind) -> LiveSyncResult<()> {
        match kind {
            BurstKind::Foreground { heard } if self.processor.departures() != heard => {
                Err(LiveSyncError::NotForeground)
            }
            _ => Ok(()),
        }
    }

    /// Whether an open of `kind` issues the inbox REQ: every foreground one;
    /// a background one on its turn of the fold, which this counts.
    fn issues_inbox(&self, kind: BurstKind, inbox_every: u32) -> bool {
        match kind {
            BurstKind::Foreground { .. } => true,
            BurstKind::Background => burst_issues_inbox(
                self.background_bursts.fetch_add(1, Ordering::AcqRel),
                inbox_every,
            ),
        }
    }

    /// Writes the lifecycle an open of `kind` serves, from the SAME typed
    /// kind the inbox fold reads: a background open makes no commit and
    /// finishes only what is stored; a foreground open records what the
    /// engine stages and drives it in full.
    ///
    /// And reads `shutdown` again, AT the write. A stop raises its flag and
    /// ends the foreground without the lifecycle lock; one that landed
    /// between the open's first check and this write had what it ended
    /// written over, and the session read as the foreground's until the
    /// check after the connect wait. A foreground open the app has left since
    /// it was asked enters nothing either. The pause is put back here, before
    /// this open touches a socket; what a live session already had up is closed
    /// by the stop, or by the pause that follows a departure.
    fn enter_burst(
        &self,
        kind: BurstKind,
        ends: Option<BurstEnd>,
        token: Option<u64>,
    ) -> LiveSyncResult<()> {
        self.processor.set_burst_end(ends);
        let entered = match kind {
            BurstKind::Background => {
                self.processor.set_burst_token(token);
                self.processor.set_background_burst(true);
                true
            }
            BurstKind::Foreground { heard } => self.processor.enter_foreground(heard),
        };
        if self.shutdown.load(Ordering::Acquire) {
            self.repause();
            return Err(LiveSyncError::NoSession);
        }
        if !entered {
            self.repause();
            return Err(LiveSyncError::NotForeground);
        }
        Ok(())
    }

    /// Puts the pause flag back and ends the foreground, for an open that
    /// failed after it had cleared the one and may have claimed the other:
    /// paused is not the foreground, whichever kind the open was, and nothing
    /// may be recorded or driven until the next open that succeeds.
    fn repause(&self) {
        self.paused.store(true, Ordering::Release);
        self.processor.leave_foreground();
        self.processor.clear_eose_coverage();
    }

    /// Closes every socket of the pool the session's sends ride, now or as
    /// the last send under way on it ends, and behind every later send until
    /// the next open ([`Self::reopen_drive_pool`]).
    ///
    /// Called where the session cuts its own radio, after its lifecycle has
    /// ended. A pause calls it once the count of this session's own relay
    /// calls has drained; a change the user asked for is not in that count,
    /// and is not waited for: its relay's answer is still read, up to 15 s
    /// after (`relay::send_pool`). A stop has ended every send before it
    /// ([`Self::stop_within`]), and a start that failed ends none. The pool
    /// drops its relays, so the next drive registers and dials fresh ones.
    async fn close_drive_pool(&self) {
        if self.drive_pool.is_some() {
            self.circle
                .host()
                .send_pool()
                .close_when_idle(CloseUntil::Reopened)
                .await;
        }
    }

    /// Withdraws the close a pause or a stop left standing on the pool the
    /// session's sends ride, before an open uses it: it would cut the open's
    /// NIP-77 pass.
    async fn reopen_drive_pool(&self) {
        self.circle.host().send_pool().reopen().await;
    }

    /// Rebuilds every relay object of both pools whose connection ended
    /// ([`rebuild_ended`]), so this open's dial goes out at once on a fresh
    /// object, and watches each rebuilt inbox object's NIP-42 verdicts:
    /// every one again after a pause (`all_watches`), which ends the watches
    /// of the objects it replaced; else only the rebuilt ones.
    ///
    /// Rebuilding in the foreground races nothing: every REQ on these pools
    /// is issued under the lifecycle lock this holds, and no event is sent on
    /// them — the session's drives go out on its own drive pool.
    async fn rebuild_ended_relays(&self, all_watches: bool) {
        rebuild_ended(&self.client).await;
        let rebuilt = rebuild_ended(&self.inbox).await;
        if all_watches {
            self.rewatch_inbox_auth().await;
        } else {
            self.watch_rebuilt_inbox_auth(&rebuilt).await;
        }
    }

    /// How many pool relays are neither down nor out right now.
    ///
    /// Presence-only (a count, never a url). Down is `Idle`, where a
    /// disconnect leaves a relay; out is `Shutdown` or `Banned`, which the
    /// crate never connects again.
    async fn unterminated_relay_count(&self) -> usize {
        let mut count = 0;
        for client in self.pools() {
            count += client
                .relays()
                .await
                .values()
                .filter(|relay| {
                    !matches!(
                        relay.status(),
                        RelayStatus::Idle | RelayStatus::Shutdown | RelayStatus::Banned
                    )
                })
                .count();
        }
        count
    }

    /// Terminates every pool relay and PROVES it, re-asserting up to
    /// [`RELAY_TERMINATE_ROUNDS`] times.
    ///
    /// # Why one `disconnect()` is not always the end of it
    ///
    /// Every relay of these pools is registered with reconnection off
    /// ([`live_relay_options`]), so no connection retries behind the pause.
    /// A disconnect ends the attempt in flight under the relay's connection
    /// lock and writes `Idle` there, and a handshake of that attempt that
    /// completes afterwards is superseded and writes nothing (`nostr-sdk`
    /// 0.45 `relay/inner.rs` `accept_connection`, `stop_connection`). What
    /// one round cannot end is a dial asked for after it: a re-dial that read
    /// the session live just before the pause.
    ///
    /// # Why re-asserting works
    ///
    /// `disconnect` returns early only on a status that is already `Idle` or
    /// terminal, so a relay that reads up again is disconnected again.
    ///
    /// # The bound, and what happens when it is not enough
    ///
    /// BOUNDED, and it holds no timer: the Rule-13 publish-gauge wait that
    /// precedes the pause's call is already uncapped, so nothing after it may
    /// wait on the clock. Each round yields once — enough for a woken task to
    /// write the status that identifies it, and never a stand-in for a
    /// duration. Non-convergence does not fail the caller (a pause that
    /// refused to finish would wedge the background tick over a condition it
    /// cannot fix): it warns with a COUNT only, and [`run_monitor`]'s radio-off
    /// watch cuts and counts a socket that comes up after it.
    async fn terminate_all_relays(&self) {
        for _ in 0..RELAY_TERMINATE_ROUNDS {
            for client in self.pools() {
                client.disconnect().await;
            }
            // Let a woken connection task write whatever status it is going to
            // write before this round judges convergence. A yield, never a
            // sleep: convergence is decided by the status read, not by time.
            tokio::task::yield_now().await;
            if self.unterminated_relay_count().await == 0 {
                return;
            }
        }
        log::warn!(
            "[live_sync] radio off: some relay(s) still read up after every termination \
             round; the radio-off watch will cut any socket they open"
        );
    }

    /// Whether the session is PAUSED between background bursts.
    #[must_use]
    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Acquire)
    }

    /// How many relay connect transitions this session has had to cut because
    /// they happened while the radio was off — i.e. sockets it never asked for.
    ///
    /// Presence-only (a count, never a url — Rules 4/6), and cumulative for the
    /// life of the session. No relay of these pools retries
    /// ([`live_relay_options`]), and a disconnect ends the dial in flight, so
    /// non-zero means a dial was asked for after the termination: a re-dial
    /// that read the session live just before the pause
    /// ([`Self::terminate_all_relays`]). What is promised is that no such
    /// socket SURVIVES: the radio-off watch cuts every one it finds in the
    /// pool, and this is how many those were.
    ///
    /// Counts only transitions the pool still held up when they were HANDLED, so
    /// a burst's own `Connected` arriving behind the failure that cut the radio
    /// does not inflate it (see [`RadioOffWatch::is_up`]).
    #[must_use]
    pub fn unrequested_connections(&self) -> usize {
        self.unrequested_connections.load(Ordering::Acquire)
    }

    /// How many publishes this session has between SEND and OK right now.
    ///
    /// Presence-only (a count). The Rule-13 gauge the pause blocks on before
    /// `client.disconnect()`, exposed so a test can observe the state the rule
    /// forbids cutting — "a commit is on the wire" — rather than infer it from a
    /// duration.
    #[must_use]
    pub fn in_flight_publishes(&self) -> usize {
        self.processor.in_flight_publishes()
    }

    /// How many long-lived subscriptions the engine pool still holds, across
    /// every relay.
    ///
    /// The direct read of the burst promise "no standing REQ between publish
    /// ticks" — and the one `relay_health` cannot give, because that counts only
    /// the pairs the ACTIVE SESSION expects and would therefore miss a
    /// registration a partial `unsubscribe_all` left behind under an id the
    /// session no longer models. Presence-only: a count, never a sub-id or relay.
    pub async fn pool_subscription_count(&self) -> usize {
        let mut count = 0;
        for client in self.pools() {
            count += client
                .subscriptions()
                .await
                .values()
                .map(HashMap::len)
                .sum::<usize>();
        }
        count
    }

    /// `unsubscribe_all` on both pools.
    async fn unsubscribe_both(&self) {
        // What either leaves behind is swept by id after it.
        let _ = self.client.unsubscribe_all().await;
        let _ = self.inbox.unsubscribe_all().await;
    }

    /// How many of the drive pool's relays are connected right now, or `None`
    /// when this session holds no drive pool.
    ///
    /// The socket half of the burst promise: every NIP-77 session of a burst
    /// runs on this pool and the pause closes it ([`Self::close_drive_pool`]),
    /// so zero between bursts says no reconciliation stands. Presence-only: a
    /// count, never a relay.
    pub async fn drive_pool_connected_relays(&self) -> Option<usize> {
        let pool = self.drive_pool.as_ref()?;
        Some(
            pool.get_relay_status()
                .await
                .iter()
                .filter(|status| status.status == crate::relay::RelayStatus::Connected)
                .count(),
        )
    }

    /// Waits for every endpoint THIS burst opened to finish its stored replay,
    /// bounded by [`BURST_BACKLOG_WAIT`].
    ///
    /// Called between a burst open and the location encrypt, so a peer commit
    /// that landed while the engine was paused is APPLIED first and the location
    /// goes out at the current epoch. A [`BacklogOutcome::TimedOut`] does not
    /// stop the burst — the caller publishes anyway, exactly as the foreground
    /// does with a slow REQ — it is reported.
    ///
    /// With NO open window — no burst has opened yet, the last open failed
    /// part-way, it was the no-op resume of a session that was never started, or
    /// a pause has since closed every REQ — the answer is
    /// [`BacklogOutcome::TimedOut`] at once. That is the only honest one
    /// available: no REQ this session owns is one a burst is waiting on, and
    /// `Settled` would tell a caller that ignored the open's `Err` (or never
    /// opened at all) that a peer commit had been applied.
    pub async fn wait_backlog_settled(&self) -> BacklogOutcome {
        let expected = {
            let window = self.burst_window.read().await;
            match &*window {
                BurstWindow::Open(endpoints) => endpoints.clone(),
                BurstWindow::Closed => return BacklogOutcome::TimedOut,
            }
        };
        let outcome = self
            .processor
            .wait_backlog_settled(&expected, BURST_BACKLOG_WAIT)
            .await;
        // What the wait could not settle is a relay past the EOSE wait: its
        // circles advance without it, its debt kept as a floor.
        if outcome == BacklogOutcome::TimedOut {
            self.release_silent_relays().await;
        }
        // The burst's NIP-77 pass, before the caller seals: a commit a
        // relay holds below every REQ's floor is applied first (Security
        // Rule 10). Only in a burst; the foreground runs its own pass once,
        // at its entry.
        if let Some(pool) = &self.drive_pool {
            if self.processor.lifecycle() == Lifecycle::Burst {
                reconcile_live(
                    &self.processor,
                    &self.active,
                    pool,
                    Duration::from_millis(crate::relay::manager::LOCATION_SEND_MS),
                    Lifecycle::Burst,
                )
                .await;
            }
        }
        outcome
    }

    /// Leaves out of their REQs' coverage the relays still owing an `EOSE`
    /// past [`EOSE_WAIT`](super::processor::EOSE_WAIT), each recorded as owing
    /// its circles' history from
    /// the `since` it was asked (Security Rule 12), and advances the circles
    /// whose coverage that completes. A relay whose debt could not be
    /// written stays in the coverage.
    async fn release_silent_relays(&self) {
        release_silent_relays(&self.active, &self.circle, &self.processor).await;
    }

    /// Holds the sockets open until the engine's commit traffic has quiesced, so
    /// the pause that follows cannot cut a commit short.
    ///
    /// Two stages, in this order:
    ///
    /// 1. **the relay calls under way, with NO cap; then their passes, within
    ///    the wake.** A commit between SEND and OK may never be disconnected
    ///    (Security Rule 13): the relay may already have stored and served
    ///    that commit while the drive records the attempt as unanswered. That
    ///    wait is bounded by each call's own deadline, never by a clock this
    ///    method chose. The pass a call belongs to is then waited for too, so
    ///    a confirm due on an answer just in is made before the pause ends
    ///    the pass's lifecycle — but for no longer than what is left of the
    ///    wake ([`EngineProcessor::wait_passes_ended`]): a pass stalled in
    ///    local work holds no socket, and its retry is the next wake's.
    /// 2. **[`COMMIT_SETTLE_WINDOW_SECS`] after the LAST commit activity**, so
    ///    the convergence traffic a commit provokes lands on an open socket
    ///    instead of on the next re-anchor.
    ///
    /// # What "the last commit activity" spans
    ///
    /// The stamp is cleared at a BURST open
    /// ([`EngineProcessor::reset_commit_activity`]) and nowhere else, so stage 2
    /// reads everything since the most recent re-anchor: a burst's own traffic
    /// after a burst, and the FOREGROUND session's on a teardown no burst
    /// preceded (the coordinator tears down every background pause, including
    /// the ones that drive nothing). Both are the wanted reading — a commit
    /// whose convergence is still arriving deserves the socket whichever session
    /// sent it — and either way an engine quiet for the window pays ZERO, which
    /// is the common case.
    ///
    /// [`BURST_SETTLE_CAP_SECS`] bounds stage 2 only. It is measured from the
    /// moment stage 1 ended, and it is sized so a commit arriving late still
    /// gets its FULL window (`cap >= window + 10`, const-asserted).
    pub async fn settle_before_pause(&self) {
        self.settle_before_pause_with(BURST_SETTLE_WINDOW, BURST_SETTLE_CAP)
            .await;
    }

    /// [`Self::settle_before_pause`] with its two durations injected, so the
    /// window/cap arithmetic is unit-testable on tokio's virtual clock
    /// (`#[tokio::test(start_paused = true)]`) with no socket in sight.
    ///
    /// Uses [`tokio::time::Instant`] and [`tokio::time::sleep`] throughout — the
    /// same clock the paused runtime virtualises and the same one
    /// `EngineProcessor` stamps commit activity on — so the test drives exactly
    /// the production decision, not a copy of it.
    async fn settle_before_pause_with(&self, window: Duration, cap: Duration) {
        // Stage 1: the calls uncapped, by design (Rule 13); their passes
        // within the wake.
        self.processor.wait_publishes_drained().await;
        self.processor.wait_passes_ended().await;

        // Stage 2: quiesce. `started` is taken AFTER stage 1, so the cap
        // bounds follow-on activity only and never the publish it waited on.
        let started = tokio::time::Instant::now();
        loop {
            let Some(last) = self.processor.last_commit_activity_at() else {
                // Nothing has committed since the last re-anchor: pay zero.
                return;
            };
            let now = tokio::time::Instant::now();
            let elapsed = now.saturating_duration_since(started);
            if elapsed >= cap {
                log::debug!("[live_sync] settle: capped at {}s", cap.as_secs());
                return;
            }
            let quiet_for = now.saturating_duration_since(last);
            if quiet_for >= window {
                return;
            }
            // Never past the cap, so a group that keeps committing cannot hold
            // the radio open indefinitely. Both subtractions are guarded by the
            // two `>=` returns above, and `saturating_sub` keeps that true
            // without an `unwrap` that a future edit could make reachable.
            tokio::time::sleep(
                window
                    .saturating_sub(quiet_for)
                    .min(cap.saturating_sub(elapsed)),
            )
            .await;
        }
    }

    /// Pauses the session: CLOSEs every REQ, drains everything already
    /// downloaded, waits out any in-flight publish, and disconnects — leaving NO
    /// standing subscription and NO socket, but a session the next open
    /// re-anchors.
    ///
    /// That next open is a burst when a burst comes; when none does — the
    /// coordinator tears down a background pause it drove nothing from — it is
    /// the foreground re-anchor on the following resume. Nothing below assumes
    /// either, and nothing below assumes a burst PRECEDED this call.
    ///
    /// The lifecycle lock is held for the WHOLE call, which serialises a burst
    /// open behind a pause that is still draining.
    ///
    /// The lock is NOT what protects the next burst's router, and reading it
    /// that way was wrong: it orders the two CALLS, while the drain marker
    /// outlives the call that sent it. The ack wait in (b) is bounded, so a
    /// worker still draining when it expires leaves the marker queued while this
    /// call clears the router itself, returns, and releases the lock — and the
    /// marker then reaches the worker with a LATER burst's REQs registered. The
    /// marker therefore carries the registration count this pause observed, and
    /// clears only that state ([`super::router::Router::clear_if_unchanged`]).
    ///
    /// The order below is the correctness argument, in five steps:
    ///
    /// **(a) `unsubscribe_all`, then a post-condition sweep.**
    /// `InnerRelay::unsubscribe_all` `?`-propagates the FIRST per-relay send
    /// error, so on a relay whose socket is not operational every LATER id stays
    /// REGISTERED — and a dial in flight the pause has not ended replays those old
    /// REQs through the pool's own `resubscribe()` once its socket is up, ahead of
    /// anything the next burst issues. Sweeping the
    /// leftovers one by one is what stops a stale REQ's `EOSE` consuming a
    /// generation it never covered. The sockets stay OPEN here: nothing new
    /// arrives, but an in-flight OK still can.
    ///
    /// **(b) the [`RawSignal::Pause`] marker — drain, THEN clear.** The router is
    /// resolved at PROCESSING time, so clearing it from here would drop every
    /// stored event still queued ahead of the marker — a burst's replay, or the
    /// FOREGROUND session's when no burst preceded this call: the silent loss of
    /// legitimate offline backlog Security Rule 12 forbids. The marker goes in
    /// BEHIND that backlog, `send().await` (never `try_send` — a full intake
    /// would drop the marker and the router would never clear), and the worker
    /// clears + [`EngineProcessor::note_delivery_gap`]s + acks only once it has
    /// drained everything ahead of it. Both halves are bounded by [`RELAY_LIFECYCLE_OP_TIMEOUT`] and
    /// short-circuit on `wedged`: a dead worker never acks, and an unbounded wait
    /// here holds the lifecycle lock forever — i.e. hangs logout. On either
    /// fallback the router is cleared directly and the gap noted.
    ///
    /// `note_delivery_gap`, NEVER a `forget_*`: `forget` DROPS an un-applied
    /// hold-back, so a future-epoch event the queue was still carrying would stop
    /// bounding the next generation's advance and the cursor would move over it.
    /// Suppressing burns the advance and keeps the hold-back.
    ///
    /// **(c) the relay calls under way.** The authoritative Rule-13 check, at
    /// the instant of disconnect: `settle_before_pause` is a separate call, and
    /// the window between its return and this point is exactly where a live
    /// `SelfRemove` can be ingested and SENT. The calls only, never their
    /// passes: each call is bounded by its own deadline, while a pass's local
    /// work is not, and this wait holds the lifecycle lock every other entry
    /// needs. A pass the flip above overtook begins no call after it.
    ///
    /// **(d) `disconnect`, never `shutdown` — and verified.** Terminating leaves
    /// every relay `Idle` while the pool keeps its relays, so the next
    /// open rebuilds and dials them; `shutdown` would EMPTY the pool and that
    /// subscribe would fail, its relays not found. But ONE
    /// `disconnect()` does not end a dial already in flight at once: its
    /// handshake can still write `Connected` before the task closes it.
    /// [`Self::terminate_all_relays`] re-asserts until the pool proves quiet,
    /// and only after it returns does the radio-off watch arm.
    ///
    /// **(e) `repair.clear()`, and every REQ's coverage and caught-up mark
    /// forgotten.** Every REQ is re-issued under a fresh generation by the
    /// next open, so a repair firing after it would replace a live REQ and
    /// reset its generation mid-burst; and the repair task releases without
    /// the lifecycle lock, so what a closed REQ still owed would mark its
    /// circle caught up while a resume connects, before that circle's own REQ
    /// is out. Every re-dial goes too: nothing dials while paused, and the
    /// next open rebuilds every relay this pause ended.
    ///
    /// # Errors
    ///
    /// Returns [`LiveSyncError::NoSession`] if the session was already stopped.
    pub async fn pause_subscriptions(&self) -> LiveSyncResult<()> {
        let lifecycle = self.lifecycle.lock().await;
        self.pause_locked(&lifecycle).await
    }

    /// [`Self::pause_subscriptions`] under a lifecycle acquisition the caller
    /// holds.
    async fn pause_locked(&self, _lifecycle: &TokioMutexGuard<'_, ()>) -> LiveSyncResult<()> {
        if self.shutdown.load(Ordering::Acquire) {
            return Err(LiveSyncError::NoSession);
        }
        self.paused.store(true, Ordering::Release);
        // Before (e) forgets what each REQ asked: a relay whose connection
        // ended while live, which the repair task has not read, owes it.
        self.ctx().owe_every_ended().await;
        // The foreground, or the burst, this session was in ends here: what
        // the drain in (b) still ingests is taken in as a burst's is, with no
        // commit made; no drive begins, and the one under way takes no
        // further relay — (c) waits for the calls it has out.
        self.processor.leave_foreground();
        // The burst window names the REQs the wait expects an answer from, and
        // (a) below closes every one of them: past this point no endpoint set
        // this session holds is one a burst still owns, so nothing may vouch for
        // a settle until the next open installs its own.
        *self.burst_window.write().await = BurstWindow::Closed;

        // (a) CLOSE every REQ, then prove it.
        if bounded(RELAY_LIFECYCLE_OP_TIMEOUT, self.unsubscribe_both())
            .await
            .is_err()
        {
            log::warn!("[live_sync] pause: unsubscribe_all timed out; sweeping leftovers");
        }
        let mut swept = false;
        for client in self.pools() {
            let leftover: Vec<SubscriptionId> =
                bounded(RELAY_LIFECYCLE_OP_TIMEOUT, client.subscriptions())
                    .await
                    .map_or_else(
                        |_| {
                            log::warn!("[live_sync] pause: subscription probe timed out");
                            Vec::new()
                        },
                        |live| live.into_keys().collect(),
                    );
            for sub_id in &leftover {
                if bounded(RELAY_LIFECYCLE_OP_TIMEOUT, close_where_held(client, sub_id))
                    .await
                    .is_err()
                {
                    log::warn!("[live_sync] pause: a leftover unsubscribe timed out; proceeding");
                }
            }
            swept |= !leftover.is_empty();
        }
        if swept {
            log::warn!(
                "[live_sync] pause: swept the subscription(s) a partial unsubscribe_all \
                 left registered"
            );
        }

        // (b) Drain everything already downloaded, THEN clear the router.
        //
        // Inline, not behind a helper: these are the two facts the CI guard pins
        // (`note_delivery_gap`, never a `forget_*`), and a guard that accepted a
        // helper NAME would prove nothing about what the helper does.
        //
        // A worker that has already exited never acks, and an unbounded wait here
        // would hold the lifecycle lock — which `stop` also needs — forever, i.e.
        // hang logout with the Rule-14 guard held. So: short-circuit on `wedged`,
        // bound both halves, and fall back to clearing directly.
        let mut drained = false;
        if !self.wedged.load(Ordering::Acquire) {
            let tx = self
                .intake
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            if let Some(tx) = tx {
                let (ack_tx, ack_rx) = tokio::sync::oneshot::channel();
                // The marker may clear only the router state THIS pause
                // observed. The ack wait below is bounded and the marker is not
                // recallable, so an abandoned marker outlives this call and the
                // lifecycle lock with it — see `Router::clear_if_unchanged`.
                let registrations = self.router.read().await.registrations();
                // `send().await`, NEVER `try_send`: a full intake would drop the
                // marker outright and the router would never clear.
                let queued = bounded(
                    RELAY_LIFECYCLE_OP_TIMEOUT,
                    tx.send(RawSignal::Pause {
                        registrations,
                        ack: ack_tx,
                    }),
                )
                .await
                .is_ok_and(|sent| sent.is_ok());
                drained = queued
                    && bounded(RELAY_LIFECYCLE_OP_TIMEOUT, ack_rx)
                        .await
                        .is_ok_and(|acked| acked.is_ok());
            }
        }
        if !drained {
            log::warn!(
                "[live_sync] pause: the ingest worker did not ack the drain marker; \
                 clearing the router directly — the undrained backlog will be \
                 re-downloaded by the next re-anchor"
            );
            self.router.write().await.clear();
            // `note_delivery_gap`, never a `forget_*`: `forget` DROPS an
            // un-applied hold-back, so the next burst's EOSE would advance the
            // cursor past an event this device could not apply and no plane would
            // ever ask for it again (Security Rule 12).
            self.processor.note_delivery_gap();
        }

        // (c) Rule 13: never disconnect a commit between SEND and OK.
        self.processor.wait_publishes_drained().await;

        // (d) Radio off. `disconnect`, never `shutdown` — the pool keeps its
        //     relays so the next burst has something to rebuild. Verified and
        //     re-asserted, never fired once and assumed: a dial in flight can
        //     still bring its socket up over the pause's `Idle` (see
        //     [`Self::terminate_all_relays`]).
        self.terminate_all_relays().await;
        // And the pool the drives rode: (c) saw the last of their calls
        // answered, and a send it did not count closes the pool as it ends.
        self.close_drive_pool().await;
        // Only NOW may the radio-off watch cut a socket: every step above —
        // and the Rule-13 publish drain in particular — needed the sockets it
        // was draining.
        self.radio_off.store(true, Ordering::Release);

        // (e) The next burst re-issues every REQ under a fresh generation,
        //     and the repair task, which releases without the lifecycle lock,
        //     must find nothing the closed REQs owed while a resume connects.
        //     The caught-up marks go last: an `EOSE` drained in (b) marks its
        //     circle, and past the marker no `EOSE` finds a REQ to mark one.
        self.repair.clear();
        self.processor.clear_eose_coverage();
        self.processor.drop_caught_up_marks();

        self.bus.send(LiveSyncEvent::Status {
            reason: SyncStatusReason::Paused,
        });
        Ok(())
    }

    /// Subscribes the running session to ONE additional circle (delta only),
    /// leaving every existing circle's subscription — and its advanced `since`
    /// cursor — untouched.
    ///
    /// The circle is issued as its OWN dedicated REQ (a "dynamic singleton") at
    /// its OWN cursor/seed, NOT folded into an existing multiplexed bucket:
    /// folding would force the bucket's single `since` to `MIN(existing, the new
    /// circle's cold seed)` and collapse the whole bucket back to `now −
    /// SEED_LOOKBACK_SECS`, replaying every co-bucketed circle's history into the
    /// serial worker (the bug this fixes). A separate REQ over the already-open
    /// per-relay socket opens no new socket.
    ///
    /// Holds the [`Self::lifecycle`] lock for the whole body — no callee re-takes
    /// it — so a concurrent [`Self::stop`] cannot empty the pool mid-subscribe
    /// (the emptied-pool race). Idempotent: an already-subscribed circle is `Ok`.
    ///
    /// # Errors
    ///
    /// Returns [`LiveSyncError::NoSession`] if the session was stopped or never
    /// started, or [`LiveSyncError::Relay`] if a relay fails the WSS gate or the
    /// subscription fails (the router registration is rolled back on failure).
    pub async fn subscribe_circle(&self, circle: &CircleSpec) -> LiveSyncResult<()> {
        let _lifecycle = self.lifecycle.lock().await;
        let subscribed = if followed(&self.circle, std::slice::from_ref(circle)).is_empty() {
            Ok(())
        } else {
            self.repair_plane().subscribe_circle_locked(circle).await
        };
        // What the app listed may leave a standing routing of the circle's
        // unlisted, or list one no longer standing: the follow puts it right.
        self.circle.wake_routing_follow();
        subscribed
    }

    /// Unsubscribes the running session from ONE circle (delta only), dropping
    /// only its RECEIVE subscription.
    ///
    /// It never touches the settle window, the write gate, or an in-flight path-B
    /// converge (fork-safety), and never removes a relay from the pool (a relay
    /// may still serve other subs / an in-flight converge publish). A dynamic
    /// singleton (or the last member of a bucket) is closed outright; a
    /// still-multiplexed bucket is re-issued, each relay's REQ under an id never
    /// sent there, with the left circle's `#h` removed (dropping it from the
    /// wire filter) at `MIN(remaining)`
    /// `Resubscribe` `since` — which only NARROWS the shared floor, never skipping
    /// a remaining circle's un-applied event. The router is updated to the
    /// remaining set BEFORE the replace-REQ so a straggler `kind:445` for the left
    /// circle is dropped without decryption. Idempotent: an unknown circle / no
    /// active session is `Ok`.
    ///
    /// Holds the [`Self::lifecycle`] lock for the whole body (no callee re-takes
    /// it): `client.unsubscribe` empties no relay pool (only `client.shutdown`
    /// does), so this cannot re-introduce the emptied-pool race.
    ///
    /// # Errors
    ///
    /// Returns [`LiveSyncError`] only if a multiplexed-bucket re-issue's subscribe
    /// fails (the caller then falls back to a full restart).
    pub async fn unsubscribe_circle(&self, group_id_hex: &str) -> LiveSyncResult<()> {
        let _lifecycle = self.lifecycle.lock().await;
        let unsubscribed = self
            .repair_plane()
            .unsubscribe_circle_locked(group_id_hex)
            .await;
        self.circle.wake_routing_follow();
        unsubscribed
    }

    /// Moves each subscribed circle onto where its traffic is now sent
    /// ([`RepairPlane::follow_routing_locked`]), under the lifecycle lock:
    /// what every health tick a claimed foreground makes asks for. The
    /// session also follows by itself, whenever any plane moves a circle's
    /// row ([`run_follow`]), and at every burst open. Returns how many
    /// REQs moved.
    ///
    /// # Errors
    ///
    /// [`LiveSyncError::NoSession`] when no session is running.
    pub async fn follow_routing(&self) -> LiveSyncResult<usize> {
        let _lifecycle = self.lifecycle.lock().await;
        if self.shutdown.load(Ordering::Acquire) || self.active.read().await.is_none() {
            return Err(LiveSyncError::NoSession);
        }
        Ok(self.repair_plane().follow_routing_locked().await)
    }

    /// The `since` an [`Self::unsubscribe_circle`] re-issue of a multiplexed
    /// bucket uses for the REMAINING circles: `MIN` over their per-circle cursors
    /// with the wider [`SubscribePhase::Resubscribe`] buffer.
    ///
    /// Extracted so the losslessness invariant is unit-testable: the re-issue
    /// `since` is `MIN(remaining)`, never below `MIN(all)`, so removing one member
    /// only NARROWS the shared floor — it can never regress to a fresh `now` and
    /// skip a remaining circle's un-applied event.
    #[cfg(test)]
    fn remove_reissue_since(&self, remaining_hex: &[String], now: i64) -> i64 {
        self.ctx().remove_reissue_since(remaining_hex, now)
    }

    /// Retains the live subscription model, and wakes the repair task: a
    /// REQ's `EOSE_WAIT` it read while nothing was modelled is armed now.
    async fn model(&self, active: ActiveSession) {
        *self.active.write().await = Some(active);
        self.processor.note_modelled();
    }

    /// Builds the owned handle set the repair task drives (see [`RepairPlane`]).
    fn repair_plane(&self) -> RepairPlane {
        RepairPlane {
            client: self.client.clone(),
            inbox: self.inbox.clone(),
            circle: Arc::clone(&self.circle),
            processor: Arc::clone(&self.processor),
            router: Arc::clone(&self.router),
            shutdown: Arc::clone(&self.shutdown),
            paused: Arc::clone(&self.paused),
            active: Arc::clone(&self.active),
            lifecycle: Arc::clone(&self.lifecycle),
            repair: Arc::clone(&self.repair),
            inbox_req_open: Arc::clone(&self.inbox_req_open),
            intake: Arc::clone(&self.intake),
            auth: self.auth_watches(),
            own_pubkey: self.own_pubkey,
            salt: self.salt.clone(),
            #[cfg(any(test, feature = "test-utils"))]
            subscribe_fault: Arc::clone(&self.subscribe_fault),
            #[cfg(any(test, feature = "test-utils"))]
            follows: Arc::clone(&self.follows),
            #[cfg(any(test, feature = "test-utils"))]
            dial: self.dial.clone(),
        }
    }

    /// Probes the active session's REQs: how many the pool still holds, and
    /// which have gone silent.
    ///
    /// Returns `(expected, live, silent_keys)`, all empty when no session is
    /// active.
    ///
    /// Registration in the relay pool is LOCAL and survives a disconnect (the
    /// pool replays it on reconnect), so a shortfall between `expected` and
    /// `live` is not a relay that is merely mid-handshake — it is a REQ a
    /// `CLOSED` deleted, which `should_resubscribe` will never bring back.
    ///
    /// A relay string that does not parse never entered the pool either, so it
    /// is counted in neither: counting it as expected-but-missing would make the
    /// health tick re-anchor forever over a url no REQ was ever issued to.
    ///
    /// # Why only the GROUP plane is checked for silence
    ///
    /// A silent inbox REQ is the NORMAL state — invitations are rare, so on a
    /// typical device the inbox delivers nothing for weeks. Reading that as a
    /// reason to act would make the arm fire on essentially every tick forever,
    /// which is not a cheap no-op: it would re-issue the inbox REQ at `since =
    /// cursor − 96 h` (NIP-59 mandates backdating, hence the lookback), so the
    /// device would ask its relays to replay two days of gift wraps keyed on its
    /// own `#p` every quarter of an hour — battery, relay load, and a standing
    /// re-advertisement of "this npub is here, asking about itself".
    ///
    /// Nothing is given up. The inbox failure that actually matters is a relay
    /// ending the REQ, and that is caught by the PRESENCE arm above (the deleted
    /// subscription is gone from `client.subscriptions()`) and repaired by
    /// [`run_repair`] within seconds.
    async fn probe_subscriptions(&self) -> (usize, usize, Vec<RepairKey>) {
        let Some(active) = self.active.read().await.clone() else {
            return (0, 0, Vec::new());
        };
        let (live, connected) = pool_view(&self.client, &self.router).await;
        let (inbox_live, inbox_connected) = pool_view(&self.inbox, &self.router).await;
        let now = crate::util::unix_now_secs();
        let window = delivery_silence_window_secs();
        let is_live = |sub_id: &SubscriptionId, url: &RelayUrl| {
            live.get(sub_id).is_some_and(|m| m.contains(url))
        };
        // A REQ the pool does not hold for a relay it does not hold connected
        // is no shortfall to re-anchor for: the pool refused or never sent
        // it, and the relay is re-issued alone when it reconnects.
        let owed = |sub_id: &SubscriptionId, url: &RelayUrl| {
            is_live(sub_id, url) || connected.contains(url)
        };
        let inbox_is_live = |url: &RelayUrl| {
            inbox_live
                .get(&active.inbox_sub_id)
                .is_some_and(|m| m.contains(url))
        };

        let mut expected = 0usize;
        let mut present = 0usize;
        let mut silent: Vec<RepairKey> = Vec::new();
        for g in &active.group_subs {
            for relay in &g.relays {
                let Ok(url) = RelayUrl::parse(relay) else {
                    continue;
                };
                if !owed(&g.sub_id, &url) {
                    continue;
                }
                expected += 1;
                let key = RepairKey {
                    relay_url: url,
                    sub_id: g.sub_id.clone(),
                };
                if is_live(&key.sub_id, &key.relay_url) {
                    present += 1;
                    // Silence is only meaningful for a REQ the pool still holds;
                    // one it no longer holds is the presence arm's business, and
                    // counting it twice would re-anchor it twice.
                    if self
                        .processor
                        .last_delivery_secs(&key)
                        .is_some_and(|at| delivery_is_silent(at, now, window))
                    {
                        silent.push(key);
                    }
                }
            }
        }
        // Only when the last open actually issued the inbox REQ. Under a fold
        // period > 1 a burst deliberately opens none, and counting it as
        // expected-but-missing would make `health_needs_resubscribe` re-anchor
        // the whole session on every tick — closing the REQs it just counted.
        if self.inbox_req_open.load(Ordering::Acquire) {
            for relay in &active.inbox_relays {
                let Ok(url) = RelayUrl::parse(relay) else {
                    continue;
                };
                if !inbox_is_live(&url) && !inbox_connected.contains(&url) {
                    continue;
                }
                expected += 1;
                if inbox_is_live(&url) {
                    present += 1;
                }
            }
        }
        (expected, present, silent)
    }

    /// Presence-only snapshot of the engine pool's relay connectivity (M8-4).
    ///
    /// Folds nostr-sdk's [`RelayStatus`] variants into three disjoint buckets
    /// so a caller can tell "all good" from "some still connecting" from
    /// "some dropped":
    ///
    /// - **connected** — `Connected`.
    /// - **still-connecting** — `Initialized` / `Connecting`: the relay is
    ///   mid-setup. Transient, so it is neither a drop (no resubscribe) nor
    ///   healthy-subscribed yet (does not read as all-healthy).
    /// - **dropped** — `Disconnected` / `Idle` / `Shutdown` / `Banned`: the
    ///   connection ended, and none of the live pools retries it by itself;
    ///   this warrants a re-anchor.
    ///
    /// Returns only counts, never a relay url (Security Rule 4/6).
    ///
    /// `Sleeping` is deliberately in no bucket: [`build_engine_client`] never
    /// enables `sleep_when_idle` (it defaults off), so the engine pool cannot
    /// produce a `Sleeping` relay, and were one to appear it is an intentional
    /// idle state — not a drop to heal. If that option is ever enabled and
    /// sleeping relays must be re-woken, that logic would be added here.
    async fn health_probe(&self) -> (RelayHealthSnapshot, Vec<RepairKey>) {
        // Both pools' sockets: a relay both hold is two of them.
        let mut relays = self.client.relays().await.into_values().collect::<Vec<_>>();
        relays.extend(self.inbox.relays().await.into_values());
        let total = relays.len();
        let mut connected = 0usize;
        let mut still_connecting = 0usize;
        let mut disconnected = 0usize;
        for relay in &relays {
            match relay.status() {
                RelayStatus::Connected => connected += 1,
                RelayStatus::Initialized | RelayStatus::Connecting => {
                    still_connecting += 1;
                }
                // Intentional idle — counted in `total` only, never a drop.
                RelayStatus::Sleeping => {}
                // `Disconnected`, `Idle`, `Shutdown`, `Banned`, and whatever
                // a later crate adds: no socket, and nothing will open one.
                _ => disconnected += 1,
            }
        }
        let (subscriptions_expected, subscriptions_live, silent) = self.probe_subscriptions().await;
        (
            RelayHealthSnapshot {
                total,
                connected,
                still_connecting,
                disconnected,
                subscriptions_expected,
                subscriptions_live,
                subscriptions_silent: silent.len(),
            },
            silent,
        )
    }

    /// Presence-only snapshot of the engine pool's relay connectivity and
    /// subscription liveness. See [`Self::health_probe`] for the full contract.
    pub async fn relay_health(&self) -> RelayHealthSnapshot {
        self.health_probe().await.0
    }

    /// Re-issues exactly the REQ endpoints the delivery arm found silent.
    ///
    /// Routed through the repair schedule rather than calling
    /// [`RepairPlane::reissue`] directly, so a silent endpoint that is ALREADY
    /// being repaired after a `CLOSED` is not re-issued twice, and so the shared
    /// jittered backoff governs how often one stubbornly quiet endpoint can be
    /// re-issued (Security Rule 12). Draining the queue here rather than leaving
    /// it to [`run_repair`] keeps the tick's reported outcome honest — it says
    /// what it did, not what it hoped someone else would do. If the repair task
    /// wins the race for a key, `take_due` simply returns fewer keys and the
    /// re-issue still happens exactly once.
    ///
    /// The lifecycle lock [`RepairPlane::reissue`] requires is the caller's, and
    /// deliberately so: it is the same acquisition the tick's `paused` read is
    /// taken under, so this cannot arm a re-issue against a session that was
    /// paused between the probe and here.
    async fn reanchor_silent_subscriptions(
        &self,
        _lifecycle: &TokioMutexGuard<'_, ()>,
        silent: Vec<RepairKey>,
    ) {
        for key in &silent {
            self.repair.note_closed(key, ClosedKind::Dropped);
        }
        let due = self.repair.take_due();
        if due.is_empty() {
            return;
        }
        self.repair_plane().reissue_all(&due).await;
        log::info!("[live_sync::health] re-anchored the silent subscription(s)");
    }

    /// Runs one subscription-health maintenance tick (M8-4).
    ///
    /// A no-op ([`HealthAction::EngineOff`]) if the session has been stopped or
    /// its ingest worker has died (neither is repairable in place — the caller
    /// rebuilds the session). Otherwise it snapshots relay connectivity, live
    /// subscription presence and per-REQ delivery, and applies ONE OF TWO
    /// remedies:
    ///
    /// * a **dropped relay or a missing REQ** → the whole-session foreground
    ///   re-anchor ([`Self::resume_after_background`]'s body, run under this
    ///   tick's own lock acquisition): reconnect the pool and re-issue every
    ///   subscription at its persisted cursor (no miss window). Sockets are
    ///   involved, so nothing narrower would do. It
    ///   is a foreground open, so it is made on [`Claim::Foreground`] alone;
    ///   on [`Claim::Nothing`] the tick leaves the session as it found it and
    ///   answers [`HealthAction::AwaitingForeground`];
    /// * **delivery silence alone** → [`Self::reanchor_silent_subscriptions`],
    ///   which re-issues ONLY the `(relay, sub)` endpoints that went quiet. Every
    ///   socket is up and every REQ is registered, so a whole-session re-anchor
    ///   would be pure cost — including the inbox's 96-hour gift-wrap replay.
    ///
    /// The two report DIFFERENT actions — [`HealthAction::Resubscribed`] and
    /// [`HealthAction::TargetedReanchor`] — because they differ by orders of
    /// magnitude in cost and a targeted re-anchor is expected on an idle device;
    /// the outcome's subscription counters say what the tick saw.
    ///
    /// The presence and delivery arms are what make this a repair for a relay
    /// that keeps its socket open after deleting our REQ; connectivity alone
    /// reads that state as perfectly healthy (see [`super::health`]).
    ///
    /// The `SESSION`-empty "engine off" gate lives at the FFI boundary; this
    /// method additionally guards on [`Self::is_running`] so a stopped-but-still
    /// -referenced core also no-ops.
    ///
    /// # What the claim decides
    ///
    /// The probe, the paused gates and the re-issue of silent endpoints are
    /// the same for every caller: none of them reads or writes the session's
    /// lifecycle. Three things are the foreground's and happen on
    /// [`Claim::Foreground`] alone — the whole-session re-anchor above, the
    /// promotion of a session that had only been started, and the request
    /// for a drive of the stored records.
    ///
    /// # Errors
    ///
    /// Returns [`LiveSyncError`] if the re-anchor's re-subscription fails.
    pub async fn maintain_subscription_health(
        &self,
        claim: Claim,
    ) -> LiveSyncResult<SubscriptionHealthOutcome> {
        if !self.is_running() {
            return Ok(SubscriptionHealthOutcome::engine_off());
        }
        let claimed = self.hear(claim);
        // PAUSED: short-circuit BEFORE the probe, and this is the single most
        // important gate in the burst design. A paused pool is `Idle`
        // across the board, which `health_needs_resubscribe` reads as "dropped"
        // — so a tick that reached `health_probe` would call
        // `resume_after_background` and silently re-open standing REQs in the
        // background, undoing the pause on a timer. There is nothing to heal
        // either: the next burst re-subscribes every REQ at its persisted cursor
        // by construction.
        if self.paused.load(Ordering::Acquire) {
            return Ok(SubscriptionHealthOutcome::paused());
        }
        let (snapshot, silent) = self.health_probe().await;
        // And AGAIN, under the lifecycle lock, because the gate above cannot
        // stop a tick that was already inside `health_probe` when a pause began.
        // Such a tick sees the pause's own all-`Idle` pool, reads it as
        // "dropped", and re-opens the entire session — standing REQs, a socket,
        // the 55 s pinger and the 96-hour `#p` inbox REQ — at an instant that is
        // not a publish, with no burst left to close it again. Re-reading the
        // flag outside the lock would only narrow that: the pause could still
        // complete between the read and the open. So the read and the remedy
        // share ONE acquisition, and both remedies below inherit it.
        let lifecycle = self.lifecycle.lock().await;
        if self.paused.load(Ordering::Acquire) {
            return Ok(SubscriptionHealthOutcome::paused());
        }
        self.release_silent_relays().await;
        // A circle whose routing moved, or whose prior relays' day is over, is
        // listed where it now lives: a claimed foreground's tick only, as every
        // re-issue is. Under this acquisition, never ahead of the probe: a
        // follow that held the lock while it waited on the session's model
        // would hold a pause behind it. What it lists unissued, this tick's
        // repair or the next one's issues.
        if claimed.is_some() {
            self.repair_plane().follow_routing_locked().await;
        }
        let action = if health_needs_resubscribe(snapshot) {
            // A REQ missing from the pool — one a relay `CLOSED`: the whole
            // session needs re-anchoring, sockets included. A dropped relay is
            // re-dialled alone by the repair task (`health_needs_resubscribe`). The FOREGROUND kind, which
            // always carries the inbox REQ and consumes no fold position — see
            // [`Self::resume_after_background`] — and which only a caller
            // that claims the foreground may open.
            match claimed {
                Some(kind) => {
                    self.resume_burst(&lifecycle, kind, INBOX_BURSTS_PER_REQ, None, None)
                        .await?;
                    HealthAction::Resubscribed
                }
                None => HealthAction::AwaitingForeground,
            }
        } else if health_needs_targeted_reanchor(snapshot) {
            // Delivery silence only. Every socket is up and every REQ is
            // registered, so a full `resume_after_background` would be gross
            // overkill: it reconnects the pool and re-issues EVERY REQ on EVERY
            // relay, including the inbox at its 96-hour gift-wrap lookback. Only
            // the endpoints that went quiet are re-issued.
            self.reanchor_silent_subscriptions(&lifecycle, silent).await;
            HealthAction::TargetedReanchor
        } else {
            HealthAction::Healthy
        };
        // On the caller's claim, and on nothing else, a session that had only
        // been started is in the foreground from here — and served as one,
        // once — and this is one of the wakes a stored record is driven on:
        // under the same lock acquisition as the pause read above, so a pause
        // cannot fall between them. A tick that claims nothing leaves the
        // lifecycle as it found it and asks for no drive of its own; a release
        // above that completes a circle's coverage asks for the one an EOSE
        // would.
        if self.take_claim(claimed) {
            self.serve_the_foreground();
        } else if claimed.is_some() {
            self.processor.request_drive();
        }
        drop(lifecycle);
        Ok(SubscriptionHealthOutcome {
            action,
            relays_total: snapshot.total,
            relays_still_connecting: snapshot.still_connecting,
            relays_disconnected: snapshot.disconnected,
            subscriptions_expected: snapshot.subscriptions_expected,
            subscriptions_live: snapshot.subscriptions_live,
            subscriptions_silent: snapshot.subscriptions_silent,
        })
    }
}

/// The owned counterpart of [`SubscribeCtx`], for the task that outlives a
/// borrow of the core.
///
/// Every handle here is a CLONE of one the session already holds — `Client` is
/// internally `Arc`-backed, and the rest are `Arc`s — so this duplicates
/// handles, never state: the repair task and the session act on the same pool,
/// the same router, the same anchors and the same lifecycle lock.
///
/// **Rule 14.** It holds `Arc<CircleManager>` (directly and through the
/// processor), so the task it drives MUST be one `stop` joins. It is spawned in
/// [`LiveSyncCore::start`] and pushed onto `tasks` beside the receiver and the
/// worker; anything that spawns it elsewhere re-creates the orphaned-MLS-session
/// hazard the `tasks` field exists to close.
struct RepairPlane {
    client: Client,
    inbox: Client,
    circle: Arc<CircleManager>,
    processor: Arc<EngineProcessor>,
    router: Arc<RwLock<Router>>,
    shutdown: Arc<AtomicBool>,
    /// The session's pause flag: a paused session holds no REQ, so there is
    /// nothing to repair and a re-issue would re-open a socket the pause closed.
    paused: Arc<AtomicBool>,
    active: Arc<RwLock<Option<ActiveSession>>>,
    lifecycle: Arc<TokioMutex<()>>,
    repair: Arc<RepairQueue>,
    /// Whether the last open issued the inbox REQ.
    inbox_req_open: Arc<AtomicBool>,
    /// [`LiveSyncCore::intake`]: an inbox relay re-dialled after a stop gets
    /// no auth watch.
    intake: Arc<StdMutex<Option<tokio::sync::mpsc::Sender<RawSignal>>>>,
    /// What spawns a re-dialled inbox relay's auth watch.
    auth: AuthWatches,
    own_pubkey: PublicKey,
    /// The session's sub-id salt, for a circle's own REQ.
    salt: Zeroizing<[u8; 16]>,
    #[cfg(any(test, feature = "test-utils"))]
    subscribe_fault: Arc<std::sync::Mutex<Option<String>>>,
    #[cfg(any(test, feature = "test-utils"))]
    follows: Arc<FollowsEnded>,
    /// The relay map a test's session dials through: the follow compares a
    /// circle's stored relays with what is listed in the addresses dialled.
    #[cfg(any(test, feature = "test-utils"))]
    dial: Option<DialMap>,
}

/// What spawns an inbox relay object's NIP-42 watch ([`run_auth_watch`]): the
/// session's opens, and the repair task's re-dial.
struct AuthWatches {
    tasks: Arc<StdMutex<Vec<JoinHandle<()>>>>,
    /// [`LiveSyncCore::auth_watch`].
    generation: Arc<watch::Sender<u64>>,
    cancel: watch::Receiver<bool>,
}

impl AuthWatches {
    /// Spawns one watch per relay object in `watched`, at the current
    /// generation. Finished handles are let go first, so a session that
    /// re-dials holds no more of them than it has relays watched.
    fn spawn(
        &self,
        watched: Vec<(RelayUrl, NotificationStreamWithGaps<RelayNotification>)>,
        tx: &tokio::sync::mpsc::Sender<RawSignal>,
    ) {
        let mine = *self.generation.borrow();
        let mut tasks = self.tasks.lock().unwrap_or_else(PoisonError::into_inner);
        tasks.retain(|task| !task.is_finished());
        for (relay_url, notifications) in watched {
            tasks.push(tokio::spawn(run_auth_watch(
                relay_url,
                notifications,
                tx.clone(),
                self.generation.subscribe(),
                mine,
                self.cancel.clone(),
            )));
        }
    }
}

/// What one follow did: how many REQs it moved, whether a move failed, and
/// the routing ids it moved — an id two circles name is moved once.
#[derive(Default)]
struct Moves {
    moved: usize,
    failed: bool,
    done: HashSet<String>,
}

impl Moves {
    /// Counts what a REQ change answered; whether it was made.
    const fn count(&mut self, done: &LiveSyncResult<()>) -> bool {
        let made = done.is_ok();
        if made {
            self.moved += 1;
        } else {
            self.failed = true;
        }
        made
    }
}

/// A count of ended follows and the wake that goes with each, so a test can
/// wait for one with no sleep.
#[cfg(any(test, feature = "test-utils"))]
#[derive(Default)]
struct FollowsEnded {
    count: AtomicU64,
    ended: tokio::sync::Notify,
}

impl RepairPlane {
    /// The REQs of `relays` — each one that has just reconnected — the
    /// session models and the pool does not hold: refused, or never sent,
    /// while the relay was down; the inbox REQ only when the last open issued
    /// it. Each is re-issued alone, a group REQ from the floor its relay owes.
    /// `due`, and the REQs [`Self::unheld_on`] finds for `reconnected`, each
    /// once: a relay that ended a REQ and has reconnected since is in both.
    async fn reissues(
        &self,
        mut due: Vec<RepairKey>,
        reconnected: Vec<RelayUrl>,
    ) -> Vec<RepairKey> {
        due.extend(self.unheld_on(reconnected).await);
        let mut seen = HashSet::new();
        due.retain(|key| seen.insert(key.clone()));
        due
    }

    async fn unheld_on(&self, relays: Vec<RelayUrl>) -> Vec<RepairKey> {
        if relays.is_empty() {
            return Vec::new();
        }
        let Some(active) = self.active.read().await.clone() else {
            return Vec::new();
        };
        let live = held_reqs(&self.client, &self.router).await;
        let inbox_live = held_reqs(&self.inbox, &self.router).await;
        let held = |sub_id: &SubscriptionId, url: &RelayUrl| {
            live.get(sub_id).is_some_and(|m| m.contains(url))
        };
        let inbox_held = |url: &RelayUrl| {
            inbox_live
                .get(&active.inbox_sub_id)
                .is_some_and(|m| m.contains(url))
        };
        let mut unheld = Vec::new();
        for url in relays {
            for sub in &active.group_subs {
                if matching_relay(&sub.relays, &url).is_some() && !held(&sub.sub_id, &url) {
                    unheld.push(RepairKey {
                        relay_url: url.clone(),
                        sub_id: sub.sub_id.clone(),
                    });
                }
            }
            if self.inbox_req_open.load(Ordering::Acquire)
                && matching_relay(&active.inbox_relays, &url).is_some()
                && !inbox_held(&url)
            {
                unheld.push(RepairKey {
                    relay_url: url,
                    sub_id: active.inbox_sub_id.clone(),
                });
            }
        }
        unheld
    }

    /// Moves each subscribed circle onto where its traffic is now sent: its
    /// routing id at the circle's current relays, and for a day from its
    /// row's write each prior routing an epoch it can still fetch used — a
    /// prior relay set, or a routing id another client's admin rotated away
    /// from, at the relays it was used with
    /// ([`CircleManager::standing_routings`]); an id two circles name, at
    /// both circles' relays ([`Self::standing_by_circle`]). A routing id
    /// whose REQ is already on exactly its set is left alone; one that is not is taken out
    /// of its REQ and given a REQ of its own on the new set at its own
    /// cursor, and a listed id of the circle's that no longer stands is
    /// unsubscribed. A move that fails leaves the id LISTED on the set it
    /// wants with no REQ, which the health repair re-issues — the circle is
    /// never dropped from the session — and the others are moved all the
    /// same. A relay no listed REQ uses any longer is let go from the pool,
    /// so a relay a circle left keeps no socket either. The day is read here
    /// and nowhere else; [`run_follow`] wakes at its end. The caller holds the
    /// lifecycle lock. Returns how many REQs moved.
    async fn follow_routing_locked(&self) -> usize {
        let moved = self.follow_routing_inner().await;
        #[cfg(any(test, feature = "test-utils"))]
        {
            self.follows.count.fetch_add(1, Ordering::SeqCst);
            self.follows.ended.notify_waiters();
        }
        moved
    }

    async fn follow_routing_inner(&self) -> usize {
        let Some(listed) = self.listed_with_relays().await else {
            return 0;
        };
        let Ok(circles) = self.circle.routable_circles() else {
            return 0;
        };
        let now = crate::util::unix_now_secs();
        let standing = self.standing_by_circle(&circles, now);
        let mut moves = Moves::default();
        let mut claimed: HashSet<String> = HashSet::new();
        for (found, wanted) in circles.iter().zip(standing) {
            let ids = self
                .follow_circle(&found.circle, &listed, wanted, &mut moves)
                .await;
            claimed.extend(ids);
        }
        self.unlist_unrouted(&listed, &claimed, &mut moves).await;
        if moves.failed {
            log::warn!(
                "[live_sync] a circle was not moved to where its traffic is now sent; it stays \
                 listed for the health repair"
            );
        }
        self.let_go_of_unused_relays().await;
        if moves.moved > 0 {
            log::info!(
                "[live_sync] moved {} circle REQ(s) to where their traffic is now sent",
                crate::log_alias::bucket(moves.moved)
            );
        }
        moves.moved
    }

    /// Every listed routing id with the relay set it is listed on; `None`
    /// with no session.
    async fn listed_with_relays(&self) -> Option<Vec<(String, Vec<String>)>> {
        let guard = self.active.read().await;
        let listed = guard
            .as_ref()?
            .group_subs
            .iter()
            .flat_map(|sub| {
                sub.group_ids_hex
                    .iter()
                    .map(|hex| (hex.clone(), canonical_relay_set(&sub.relays)))
            })
            .collect();
        drop(guard);
        Some(listed)
    }

    /// What a start lists for `specs`, the app's listing: each circle a
    /// receive plane follows ([`followed`]), its routing id on every relay
    /// the id stands on ([`Self::standing_by_circle`]) — where a follow
    /// would move its REQ. An id no standing routing names stays as the app
    /// listed it, for the follow.
    ///
    /// The relays a circle left within the day are so asked by the start's
    /// own REQ, from the cursor the start began with, and are in the
    /// coverage whose end of stored events moves that cursor. Asked only by
    /// the follow that ends the start, they would be asked from a cursor the
    /// circle's current relays had moved meanwhile, and never for what was
    /// sent to them alone before it (Security Rule 12).
    fn listing(&self, specs: &[CircleSpec]) -> Vec<CircleSpec> {
        let mut specs = followed(&self.circle, specs);
        let Ok(circles) = self.circle.routable_circles() else {
            return specs;
        };
        let now = crate::util::unix_now_secs();
        let standing: HashMap<String, Vec<String>> = self
            .standing_by_circle(&circles, now)
            .into_iter()
            .flatten()
            .collect();
        for spec in &mut specs {
            if let Some(on) = standing.get(&spec.group_id_hex).filter(|on| !on.is_empty()) {
                spec.relays.clone_from(on);
            }
        }
        specs
    }

    /// Each of `circles`' standing routings ([`CircleManager::standing_routings`])
    /// with the relays its id is listed at: the union over every circle that
    /// names the id. An id two rows name — a Welcome named another circle's
    /// — so has one listing, where a listing per row would move its REQ from
    /// one row's relays to the other's at every follow.
    fn standing_by_circle(
        &self,
        circles: &[crate::circle::CircleWithMembers],
        now: i64,
    ) -> Vec<Vec<(String, Vec<String>)>> {
        let mut standing = Vec::with_capacity(circles.len());
        for found in circles {
            let circle = &found.circle;
            let routings: Vec<(String, Vec<String>)> = self
                .circle
                .standing_routings(
                    &circle.mls_group_id,
                    circle.nostr_group_id,
                    &circle.relays,
                    now,
                )
                .into_iter()
                .map(|(id, relays)| (hex::encode(id), self.dialled(relays)))
                .collect();
            standing.push(routings);
        }
        let mut union: HashMap<String, Vec<String>> = HashMap::new();
        for (hex, relays) in standing.iter().flatten() {
            union
                .entry(hex.clone())
                .or_default()
                .extend_from_slice(relays);
        }
        standing
            .into_iter()
            .map(|routings| {
                routings
                    .into_iter()
                    .map(|(hex, _)| {
                        let relays = canonical_relay_set(&union[&hex]);
                        (hex, relays)
                    })
                    .collect()
            })
            .collect()
    }

    /// Lists `circle` where its routing sends its traffic now, `listed` being
    /// what is listed: each id of `wanted`, its standing routings, on the
    /// relays given beside it, and none other of its ids. Returns every
    /// routing id it holds.
    async fn follow_circle(
        &self,
        circle: &crate::circle::Circle,
        listed: &[(String, Vec<String>)],
        wanted: Vec<(String, Vec<String>)>,
        moves: &mut Moves,
    ) -> Vec<String> {
        let ids: Vec<String> = self
            .circle
            .routing_ids_of(&circle.mls_group_id)
            .iter()
            .map(hex::encode)
            .collect();
        let held: Vec<&(String, Vec<String>)> =
            listed.iter().filter(|(hex, _)| ids.contains(hex)).collect();
        // A circle this device holds is listened for whatever the app
        // listed: one it listed under an id that no longer routes it — its
        // prior routing pruned — is otherwise listened for under none.
        if held.is_empty() {
            let relays = canonical_relay_set(&self.dialled(circle.relays.clone()));
            if !relays.is_empty() {
                moves.count(
                    &self
                        .subscribe_circle_locked(&CircleSpec {
                            group_id_hex: hex::encode(circle.nostr_group_id),
                            relays,
                        })
                        .await,
                );
            }
            return ids;
        }
        for (hex, _) in &held {
            if !wanted.iter().any(|(standing, _)| standing == hex)
                && moves.count(&self.unsubscribe_circle_locked(hex).await)
            {
                // The id it waited on is gone: its circle may be caught up on
                // what is still listed.
                self.processor
                    .recheck_caught_up(&hex::encode(circle.nostr_group_id));
            }
        }
        for (hex, relays) in wanted {
            let listed_on = held.iter().find(|(held, _)| *held == hex);
            if relays.is_empty()
                || listed_on.is_some_and(|(_, on)| *on == relays)
                || moves.done.contains(&hex)
            {
                continue;
            }
            moves.count(&self.move_circle_locked(&hex, relays).await);
            moves.done.insert(hex);
        }
        ids
    }

    /// Unlists every listed id no circle this device holds is routed by any
    /// more — every id of a circle left, deleted or disbanded — `claimed`
    /// being the ids the followed circles route.
    async fn unlist_unrouted(
        &self,
        listed: &[(String, Vec<String>)],
        claimed: &HashSet<String>,
        moves: &mut Moves,
    ) {
        for (hex, _) in listed.iter().filter(|(hex, _)| !claimed.contains(hex)) {
            let Some(id) = hex::decode(hex)
                .ok()
                .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
            else {
                continue;
            };
            // No circle routes it, or the one that does reads disbanded,
            // replaced, unrecoverable or quarantined: no plane follows it, and
            // nothing it brings is taken.
            let unrouted = match self.circle.circle_routed_by(&id) {
                Ok(None) => true,
                Ok(Some(circle)) => !self.circle.engine_state(&circle.mls_group_id).follows(),
                Err(_) => false,
            };
            if unrouted {
                moves.count(&self.unsubscribe_circle_locked(hex).await);
            }
        }
    }

    /// `relays` as this session dials them: themselves, but under a test's
    /// relay map ([`LiveSyncCore::new_local_with_relay_map_for_test`]).
    // `self` is read under a test's relay map; the lint sees the other build.
    #[cfg_attr(
        not(any(test, feature = "test-utils")),
        allow(clippy::unused_self, clippy::missing_const_for_fn)
    )]
    fn dialled(&self, relays: Vec<String>) -> Vec<String> {
        #[cfg(any(test, feature = "test-utils"))]
        if let Some(dial) = &self.dial {
            return relays.iter().map(|relay| dial(relay)).collect();
        }
        relays
    }

    /// Takes `hex` out of its REQ and gives it one of its own on `wanted`.
    /// Whatever fails, the circle ends listed on `wanted` alone.
    async fn move_circle_locked(&self, hex: &str, wanted: Vec<String>) -> LiveSyncResult<()> {
        let moved = match self.unsubscribe_circle_locked(hex).await {
            Ok(()) => {
                self.subscribe_circle_locked(&CircleSpec {
                    group_id_hex: hex.to_owned(),
                    relays: wanted.clone(),
                })
                .await
            }
            Err(e) => Err(e),
        };
        if moved.is_err() {
            self.list_unissued(hex, wanted).await;
        }
        moved
    }

    /// Lists `hex` on `wanted` alone, with no REQ issued: out of any REQ it
    /// was listed in, as a REQ of its own the pool does not hold, which the
    /// health repair's presence check finds and re-issues with the session.
    async fn list_unissued(&self, hex: &str, wanted: Vec<String>) {
        let sub_id = derive_dynamic_group_sub_id(&self.salt, &self.own_pubkey.to_bytes(), hex);
        if let Some(active) = self.active.write().await.as_mut() {
            for sub in &mut active.group_subs {
                sub.group_ids_hex.remove(hex);
            }
            active
                .group_subs
                .retain(|sub| !sub.group_ids_hex.is_empty());
            active.group_subs.push(LiveGroupSub {
                sub_id,
                relays: wanted,
                group_ids_hex: std::iter::once(hex.to_owned()).collect(),
            });
        }
    }

    /// Lets go of every relay in the engine pool that no listed circle REQ
    /// uses: its socket closes, and the pool does not dial it again. The
    /// inbox socket's relays are the session's for its whole life.
    async fn let_go_of_unused_relays(&self) {
        let used: HashSet<RelayUrl> = {
            let guard = self.active.read().await;
            let Some(active) = guard.as_ref() else {
                return;
            };
            let used = group_relays(active)
                .iter()
                .filter_map(|relay| RelayUrl::parse(relay).ok())
                .collect();
            drop(guard);
            used
        };
        // Bounded and unsaid: one that does not go in time is tried at the
        // next follow, and nothing else would act on a line about it.
        for url in self.client.relays().await.into_keys() {
            if !used.contains(&url) {
                let _ = bounded(RELAY_LIFECYCLE_OP_TIMEOUT, async {
                    self.client.remove_relay(url).await
                })
                .await;
            }
        }
    }

    /// Whether a test made the next own REQ of `hex` fail
    /// ([`LiveSyncCore::fail_next_subscribe_of_for_test`]); never outside one.
    #[cfg(any(test, feature = "test-utils"))]
    fn subscribe_faulted(&self, hex: &str) -> bool {
        self.subscribe_fault
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take_if(|planted| planted == hex)
            .is_some()
    }

    #[cfg(not(any(test, feature = "test-utils")))]
    #[allow(clippy::unused_self)]
    const fn subscribe_faulted(&self, _hex: &str) -> bool {
        false
    }

    /// [`LiveSyncCore::subscribe_circle`]'s body, for a caller that already
    /// holds the lifecycle lock.
    async fn subscribe_circle_locked(&self, circle: &CircleSpec) -> LiveSyncResult<()> {
        if self.shutdown.load(Ordering::Acquire) {
            return Err(LiveSyncError::NoSession);
        }

        // A circle with no usable relays cannot be subscribed (mirrors
        // `build_relay_set_subscriptions`' skip).
        let relays = canonical_relay_set(&circle.relays);
        if relays.is_empty() {
            return Ok(());
        }
        let hex = circle.group_id_hex.clone();

        // Idempotency + session presence: no active session ⇒ fail closed so the
        // caller falls back to a full start; already subscribed ⇒ Ok no-op. Snapshot
        // the decision into a bool so the read guard drops before the async work.
        let already_present = {
            let guard = self.active.read().await;
            match guard.as_ref() {
                None => return Err(LiveSyncError::NoSession),
                Some(active) => active
                    .group_subs
                    .iter()
                    .any(|s| s.group_ids_hex.contains(&hex)),
            }
        };
        if already_present {
            return Ok(());
        }

        // WSS-only gate: fail the WHOLE op closed BEFORE any `add_relay` (mirrors
        // `start`) — the always-on engine must never open a plaintext `ws://`
        // standing socket.
        for relay in &relays {
            if !engine_relay_allowed(relay) {
                return Err(LiveSyncError::relay(
                    "a relay is not one the live-sync engine may dial",
                ));
            }
        }

        // Cold-start cursor seed (best-effort; touches ONLY this circle's stream).
        //
        // Load-bearing on the PAUSED path below too, and more so: without a
        // seeded cursor the next burst's `bucket_since` reads `unwrap_or(0)` and
        // issues the forbidden `since = 0` REQ — this circle's entire history,
        // on a background wake.
        let now = i64::try_from(nostr::prelude::Timestamp::now().as_secs()).unwrap_or(i64::MAX);
        let _ = self
            .circle
            .seed_sync_cursor_if_unset(&group_cursor_stream(&hex), seed_ms(now));

        // Dynamic singleton: its OWN hex-keyed sub-id (never an idx — an idx
        // collision would NIP-01-clobber a live bucket) and its OWN `since`.
        let own_pk_bytes = self.own_pubkey.to_bytes();
        let sub_id = derive_dynamic_group_sub_id(&self.salt, &own_pk_bytes, &hex);
        let group_ids: HashSet<String> = std::iter::once(hex.clone()).collect();

        // PAUSED: update the MODEL and nothing else. There is no socket to add a
        // relay to, no REQ to issue, and no generation to open — the next burst
        // opens all three from `active`, registering this circle's relays through
        // the union it adds before `connect()`. Registering a router entry here
        // would be worse than useless: nothing can deliver to it, and the pause
        // marker already cleared the router.
        if self.paused.load(Ordering::Acquire) {
            if let Some(active) = self.active.write().await.as_mut() {
                active.group_subs.push(LiveGroupSub {
                    sub_id,
                    relays,
                    group_ids_hex: group_ids,
                });
            }
            log::debug!(
                "[live_sync::subscribe] subscribe_circle staged (paused) {}",
                circle_handle(&hex)
            );
            return Ok(());
        }

        // Connect the circle's relays (idempotent for already-pooled ones; a new
        // relay gets its handshake grace, and the subscribe retry covers the cold
        // case). Never disturbs existing sockets.
        for relay in &relays {
            register_live(&self.client, relay.as_str()).await;
        }
        dial_fresh(&self.client).await;
        wait_connected(&self.client, SUBSCRIBE_CONNECT_WAIT).await;

        // Interruptible: a concurrent `stop` may have raised `shutdown` during the
        // connect wait. Bail (fail closed) before registering the router / issuing
        // the REQ so the lifecycle lock is released promptly; nothing to unwind yet
        // (no router entry, no `active` mutation before this point).
        if self.shutdown.load(Ordering::Acquire) {
            return Err(LiveSyncError::NoSession);
        }

        // Register the router BEFORE the REQ; roll back on a subscribe failure so
        // no stale context leaks.
        self.ctx().ready(&self.client, &relays, &sub_id).await;
        self.router
            .write()
            .await
            .register_group(&relays, &sub_id, &group_ids);

        // Open this circle's cursor-anchor generation at the same local `now`
        // the `since` below is derived from (see `register_and_subscribe`):
        // until this REQ's own end of stored events, the circle is not caught
        // up.
        self.processor.reopen_generation(&hex, now);

        let (ctx, hexes) = (self.ctx(), std::slice::from_ref(&hex));
        let since = ctx.bucket_since(hexes, SubscribePhase::Initial, now);
        let asked = ctx.open_delivery_windows(&relays, &sub_id, now);
        self.processor.expect_eose_from(&sub_id, &asked, &asked);
        let issued = if self.subscribe_faulted(&hex) {
            Err(LiveSyncError::relay("a test made this subscribe fail"))
        } else {
            ctx.subscribe_group(&relays, &sub_id, hexes, since).await
        };
        if let Ok(accepted) = &issued {
            ctx.cover(&sub_id, hexes, &asked, accepted).await;
        }
        if let Err(e) = issued {
            self.router.write().await.rollback_subscription(&sub_id);
            // No REQ is live for this circle, so nothing can vouch for the
            // generation we just opened; drop it rather than leave an anchor a
            // stray EOSE could redeem. What it held by now is handed in behind
            // that, as a close hands it in.
            self.processor.forget_subscription(&hex);
            self.processor.forget_delivery_for_sub(&sub_id);
            flush_stored(&self.processor, Some(&sub_id)).await;
            return Err(e);
        }

        // Commit the live model (still under the lifecycle lock; `active` is Some).
        if let Some(active) = self.active.write().await.as_mut() {
            active.group_subs.push(LiveGroupSub {
                sub_id,
                relays,
                group_ids_hex: group_ids,
            });
        }

        log::debug!(
            "[live_sync::subscribe] subscribe_circle added {}",
            circle_handle(&hex)
        );
        Ok(())
    }

    /// [`LiveSyncCore::unsubscribe_circle`]'s body, for a caller that already
    /// holds the lifecycle lock.
    async fn unsubscribe_circle_locked(&self, group_id_hex: &str) -> LiveSyncResult<()> {
        if self.shutdown.load(Ordering::Acquire) {
            return Ok(());
        }

        // Snapshot the sub serving this circle, then drop the read guard.
        let found = {
            let guard = self.active.read().await;
            guard.as_ref().and_then(|active| {
                active
                    .group_subs
                    .iter()
                    .find(|s| s.group_ids_hex.contains(group_id_hex))
                    .map(|s| (s.sub_id.clone(), s.relays.clone(), s.group_ids_hex.clone()))
            })
        };
        let Some((sub_id, relays, sub_hexes)) = found else {
            // No active session or unknown circle → idempotent no-op.
            return Ok(());
        };

        // PAUSED: this circle's REQ is already closed (the pause CLOSEd every
        // one), so there is nothing to unsubscribe and nothing to re-issue. Drop
        // it from the model and drop its anchor, so a stray EOSE for a recycled
        // sub-id can never advance a cursor for a circle we no longer follow.
        if self.paused.load(Ordering::Acquire) {
            self.processor.forget_subscription(group_id_hex);
            self.processor.forget_delivery_for_sub(&sub_id);
            if let Some(active) = self.active.write().await.as_mut() {
                if sub_hexes.len() <= 1 {
                    active.group_subs.retain(|s| s.sub_id != sub_id);
                } else if let Some(sub) = active.group_subs.iter_mut().find(|s| s.sub_id == sub_id)
                {
                    sub.group_ids_hex.remove(group_id_hex);
                }
            }
            log::debug!(
                "[live_sync::subscribe] unsubscribe_circle dropped (paused) {}",
                circle_handle(group_id_hex)
            );
            return Ok(());
        }

        if sub_hexes.len() <= 1 {
            // Singleton / last member: CLOSE the REQ (drops its `#h` from the
            // wire). Bounded so a wedged pool op can't stall the lifecycle lock.
            if bounded(
                RELAY_LIFECYCLE_OP_TIMEOUT,
                self.ctx().close_req(&self.client, &sub_id),
            )
            .await
            .is_err()
            {
                log::warn!("[live_sync] unsubscribe_circle: unsubscribe timed out; proceeding");
            }
            self.router.write().await.rollback_subscription(&sub_id);
            // Its REQ is closed: drop the anchor so no later EOSE for a recycled
            // sub-id can advance a cursor for a circle we no longer follow, and
            // the delivery windows so a REQ that no longer exists cannot be
            // reported silent (and re-issued) by the health tick.
            self.processor.forget_subscription(group_id_hex);
            self.processor.forget_delivery_for_sub(&sub_id);
            if let Some(active) = self.active.write().await.as_mut() {
                active.group_subs.retain(|s| s.sub_id != sub_id);
            }
            // No relay's answer takes in what this REQ held any more, and it
            // holds its circle's sends. Behind the forgetting above, which the
            // worker reads again under this flush's lock: nothing more is held
            // for the REQ after it.
            flush_stored(&self.processor, Some(&sub_id)).await;
        } else {
            // Still-multiplexed bucket: re-issue `#h = remaining` for the same
            // subscription, each relay's REQ under an id never sent there
            // ([`SubscribeCtx::ready`]). Update the router to the remaining set
            // FIRST so a straggler for the left circle is dropped
            // pre-decryption during the replace.
            let mut remaining = sub_hexes.clone();
            remaining.remove(group_id_hex);
            self.ctx().ready(&self.client, &relays, &sub_id).await;
            self.router
                .write()
                .await
                .register_group(&relays, &sub_id, &remaining);

            let mut remaining_vec: Vec<String> = remaining.iter().cloned().collect();
            remaining_vec.sort();
            let now = i64::try_from(nostr::prelude::Timestamp::now().as_secs()).unwrap_or(i64::MAX);
            // The bucket's REQ is being replaced, so every remaining circle
            // starts a fresh anchor generation at this local `now`; the leaving
            // circle's anchor is dropped outright.
            self.processor.forget_subscription(group_id_hex);
            for hex in &remaining_vec {
                self.processor.note_subscription_opened(hex, now);
            }
            let ctx = self.ctx();
            let since = ctx.remove_reissue_since(&remaining_vec, now);
            // A new REQ for the same subscription: an answer the replaced one
            // got must not count towards it.
            let asked = ctx.open_delivery_windows(&relays, &sub_id, now);
            self.processor.expect_eose_from(&sub_id, &asked, &asked);
            let accepted = ctx
                .subscribe_group(&relays, &sub_id, &remaining_vec, since)
                .await?;
            ctx.cover(&sub_id, &remaining_vec, &asked, &accepted).await;

            if let Some(active) = self.active.write().await.as_mut() {
                if let Some(s) = active.group_subs.iter_mut().find(|s| s.sub_id == sub_id) {
                    s.group_ids_hex = remaining;
                }
            }
        }

        log::debug!(
            "[live_sync::subscribe] unsubscribe_circle dropped {}",
            circle_handle(group_id_hex)
        );
        Ok(())
    }

    fn ctx(&self) -> SubscribeCtx<'_> {
        SubscribeCtx {
            client: &self.client,
            inbox: &self.inbox,
            circle: &self.circle,
            processor: &self.processor,
            router: &self.router,
            shutdown: &self.shutdown,
            own_pubkey: self.own_pubkey,
        }
    }

    /// Re-issues the one REQ `key` names, on the one relay that ended it.
    ///
    /// Best-effort: a re-issue that fails leaves the key's backoff armed, and
    /// the 15-minute health tick is the standing backstop either way. Silent on
    /// a `key` the active session no longer models — the session moved on, so
    /// there is nothing to restore.
    ///
    /// Only the affected relay is re-subscribed. The other relays in the bucket
    /// still hold the REQ, and re-issuing to them would ask each to replay its
    /// stored window for nothing.
    ///
    /// # Lifecycle lock
    ///
    /// **The caller MUST hold the lifecycle lock** for the whole re-issue: that
    /// is the invariant the lock documents — `client.shutdown()` (via `stop`)
    /// empties the pool, so a subscribe not serialized against it can land on an
    /// emptied pool and fail, its relays not found. Acquiring it is the
    /// CALLER's job because it must be acquired cancellably; see [`run_repair`].
    /// The subscribe's own shutdown check keeps a `stop` waiting on the lock
    /// from being delayed by a network round-trip.
    ///
    /// # Cursor safety
    ///
    /// The re-issue goes through [`SubscribeCtx::issue_group`] /
    /// [`SubscribeCtx::issue_inbox`] like every other REQ, so it opens a FRESH
    /// cursor-anchor generation at the same local `now` its `since` is derived
    /// from — never later than the request it vouches for. The superseded
    /// generation's hold-backs go with it, which is safe for exactly the reason
    /// [`super::anchor`] gives: the new REQ's floor comes from the PERSISTED
    /// cursor, which those hold-backs already prevented from advancing.
    /// `Resubscribe` phase widens the group buffer, so the gap the `CLOSED`
    /// opened is re-fetched rather than skipped.
    async fn reissue(&self, key: &RepairKey) -> Option<bool> {
        if self.shutdown.load(Ordering::Acquire) {
            return None;
        }
        // Belt and braces: `run_repair` already returns before `take_due` while
        // paused (an early return HERE would consume the pending re-issue that
        // `take_due` armed), but the health tick's `reanchor_silent_subscriptions`
        // is a second caller — and re-issuing a REQ onto a disconnected pool
        // while paused would either fail loudly or, worse, re-open one.
        if self.paused.load(Ordering::Acquire) {
            return None;
        }
        let active = self.active.read().await.clone()?;
        // A relay the pool does not hold connected would only be queued or
        // refused, and the issue would clear the bucket's caught-up mark for
        // nothing: it is re-issued alone when it reconnects.
        let pool = if key.sub_id == active.inbox_sub_id {
            &self.inbox
        } else {
            &self.client
        };
        if !connected(pool, &key.relay_url).await {
            return None;
        }
        let now = i64::try_from(nostr::prelude::Timestamp::now().as_secs()).unwrap_or(i64::MAX);
        let ctx = self.ctx();

        if key.sub_id == active.inbox_sub_id {
            let relay = matching_relay(&active.inbox_relays, &key.relay_url)?;
            let outcome = ctx
                .issue_inbox(
                    std::slice::from_ref(relay),
                    &key.sub_id,
                    SubscribePhase::Resubscribe,
                    now,
                )
                .await;
            return Some(self.report_reissue(outcome.is_ok()));
        }

        let sub = active.group_subs.iter().find(|s| s.sub_id == key.sub_id)?;
        let relay = matching_relay(&sub.relays, &key.relay_url)?;
        let mut group_ids_hex: Vec<String> = sub.group_ids_hex.iter().cloned().collect();
        group_ids_hex.sort();
        let outcome = ctx
            .issue_group(
                std::slice::from_ref(relay),
                &key.sub_id,
                &group_ids_hex,
                SubscribePhase::Resubscribe,
                now,
            )
            .await;
        Some(self.report_reissue(outcome.is_ok()))
    }

    /// Reports the outcome of one re-issue on the bus — a
    /// [`SyncStatusReason::Connected`] on success — and answers it. The log
    /// line is one per pass of re-issues ([`log_reissues`]): one per REQ
    /// would count a relay's REQs, and with them the session's circles.
    ///
    /// The `Connected` is what closes the consumer's false-alarm window. A
    /// `CLOSED` emits `RelayError`, and without a matching recovery signal a UI
    /// built on that status would show "sharing may be paused" until something
    /// else happened to clear it — indefinitely, since the repair is silent.
    /// Emitting `Connected` here means the consumer can pair the two: the REQ
    /// this device lost is live again. Deliberately NOT a new enum variant —
    /// that would need an FFI change this unit cannot make — and `Connected`
    /// already means "the receive plane is serving", which is exactly what a
    /// completed re-issue restores (see [`SyncStatusReason::Connected`]).
    ///
    /// A FAILED re-issue emits nothing: the endpoint is still down, the backoff
    /// is already armed for another attempt, and the health tick remains the
    /// standing backstop. Claiming recovery here would be the false-clear this
    /// signal exists to prevent.
    fn report_reissue(&self, ok: bool) -> bool {
        if ok {
            self.processor.emit_status(SyncStatusReason::Connected);
        }
        ok
    }

    /// Reads both live pools as they stand and re-dials each relay the
    /// session wants whose connection ended, once its wait is over
    /// ([`super::repair::RedialSchedule`]). Says the network is back when a
    /// pool that had lost every relay reads one connected, and answers each
    /// relay read connected after a re-dial: its REQs are re-issued even if
    /// its `Connected` was never read. A relay first read ended is taken to
    /// have ended at `changed_at`, the first status change since the last
    /// read: an open holding the lock does not push its re-dial back. It
    /// owes each of its REQs what it was last asked ([`SubscribeCtx::owe_ended`]).
    ///
    /// The caller holds the lifecycle lock, so the model read here is one
    /// every open, circle subscribe and follow has committed — a relay an
    /// open dialled that ended before the model named it is read here — and
    /// no open rebuilds a relay between this read and its dial.
    async fn redial(&self, changed_at: tokio::time::Instant) -> Vec<RelayUrl> {
        let Some(active) = self.active.read().await.clone() else {
            return Vec::new();
        };
        let inbox_open = self.inbox_req_open.load(Ordering::Acquire);
        let wanted = |(plane, url): &RedialKey| match plane {
            PlaneKind::Group => active
                .group_subs
                .iter()
                .any(|sub| matching_relay(&sub.relays, url).is_some()),
            PlaneKind::Inbox => inbox_open && matching_relay(&active.inbox_relays, url).is_some(),
        };
        let mut reconnected = Vec::new();
        let mut first_ended = Vec::new();
        for (plane, client) in [
            (PlaneKind::Group, &self.client),
            (PlaneKind::Inbox, &self.inbox),
        ] {
            let relays = client.relays().await;
            let mut all_ended = !relays.is_empty();
            let mut any_connected = false;
            for (url, relay) in relays {
                let status = relay.status();
                all_ended &= has_ended(status) || status == RelayStatus::Banned;
                let key = (plane, url);
                if status == RelayStatus::Connected {
                    any_connected = true;
                    if self.repair.note_relay_connected(&key) {
                        reconnected.push(key.1);
                    }
                } else if has_ended(status) && wanted(&key) {
                    // Each dial is a fresh object: one that never connected
                    // is a failed dial.
                    if self.repair.note_relay_ended(
                        key.clone(),
                        relay.stats().success() > 0,
                        changed_at,
                    ) {
                        first_ended.push(key);
                    }
                }
            }
            if self.repair.note_pool(plane, all_ended, any_connected) {
                self.repair.note_network_back();
            }
        }
        self.ctx().owe_ended(&first_ended).await;
        self.repair.retain_redials(wanted);
        for (plane, url) in self.repair.take_redials() {
            self.redial_one(plane, &url).await;
        }
        reconnected
    }

    /// Dials `url` again in `plane`'s pool on a fresh object, unless an open
    /// dialled it meanwhile. An inbox object's auth watch is spawned before
    /// its dial, so a challenge on its first frame is read; once a stop has
    /// begun, nothing is dialled.
    async fn redial_one(&self, plane: PlaneKind, url: &RelayUrl) {
        if self.shutdown.load(Ordering::Acquire) {
            return;
        }
        let client = match plane {
            PlaneKind::Group => &self.client,
            PlaneKind::Inbox => &self.inbox,
        };
        if !client
            .relay(url)
            .await
            .is_ok_and(|relay| relay.is_some_and(|relay| has_ended(relay.status())))
        {
            return;
        }
        let tx = self
            .intake
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let Some(tx) = tx else {
            return;
        };
        let _ = client.remove_relay(url).force().await;
        register_live(client, url.as_str()).await;
        let Ok(Some(fresh)) = client.relay(url).await else {
            return;
        };
        if plane == PlaneKind::Inbox {
            self.auth
                .spawn(vec![(url.clone(), fresh.notifications().with_gaps())], &tx);
        }
        dial(&fresh);
    }

    /// Re-issues each of `keys` ([`Self::reissue`]) and logs the pass once.
    async fn reissue_all(&self, keys: &[RepairKey]) {
        let mut outcomes = Vec::with_capacity(keys.len());
        for key in keys {
            outcomes.extend(self.reissue(key).await);
        }
        log_reissues(&outcomes);
    }
}

/// Logs one pass of re-issues: how many REQs went out again, each to its one
/// relay, and how many failed, bucketed (Security Rule 15).
fn log_reissues(outcomes: &[bool]) {
    let failed = outcomes.iter().filter(|ok| !**ok).count();
    let done = outcomes.len() - failed;
    if failed > 0 {
        log::warn!(
            "[live_sync::repair] re-issued {} REQ(s), each to its one relay; {} failed, the \
             health tick remains the backstop",
            crate::log_alias::bucket(done),
            crate::log_alias::bucket(failed)
        );
    } else if done > 0 {
        log::info!(
            "[live_sync::repair] re-issued {} REQ(s), each to its one relay",
            crate::log_alias::bucket(done)
        );
    }
}

/// The stored relay string equal to `url`, if this REQ was issued to it.
///
/// Compared as parsed [`RelayUrl`]s rather than as text. A textual compare would
/// in fact work today — [`run_worker`]'s router lookup is exactly that, and it
/// works because `RelayUrl`'s rendering and the session's canonical relay string
/// happen to agree. Parsing removes the dependency on that agreement instead of
/// adding a second place that silently breaks when either normalization changes:
/// here the two sides come from genuinely different origins (a relay's `CLOSED`
/// versus [`super::planes::canonical_relay_set`]), and the failure mode of a
/// mismatch is a repair that silently never fires.
fn matching_relay<'a>(relays: &'a [String], url: &RelayUrl) -> Option<&'a String> {
    relays
        .iter()
        .find(|r| RelayUrl::parse(r).is_ok_and(|parsed| parsed == *url))
}

/// Moves the session's circles onto their routing each time a circle's row
/// moved ([`CircleManager::routing_moved`]) — on any plane: a peer's change
/// received, this device's own confirmed by the live drive, a bridge entry
/// or a legacy call, catch-up — and when a prior routing's day ends
/// ([`CircleManager::next_prior_routing_end`]), in the foreground and in a
/// burst alike, with no call from the app; while paused it moves only the
/// session's model, which the next open issues. Takes the lifecycle lock with the same
/// escape hatch the repair task has: a stop raises cancel before it contends
/// for that lock.
async fn run_follow(plane: RepairPlane, mut cancel: watch::Receiver<bool>) {
    loop {
        // A prior routing's day ends by itself: the follow wakes at the first
        // second it no longer stands. Read again after every follow; a clock
        // set back, or stepped forward past the end (the sleep is
        // monotonic), reads the day as over at the next follow instead.
        let now = crate::util::unix_now_secs();
        let day_ends = plane
            .circle
            .next_prior_routing_end(now)
            .map(|end| Duration::from_secs(u64::try_from(end.saturating_sub(now)).unwrap_or(0)));
        tokio::select! {
            biased;
            _ = cancel.wait_for(|cancelled| *cancelled) => break,
            () = plane.circle.routing_moved() => {}
            () = async {
                match day_ends {
                    Some(wait) => tokio::time::sleep(wait).await,
                    None => std::future::pending().await,
                }
            } => {}
        }
        if plane.shutdown.load(Ordering::Acquire) {
            break;
        }
        let lifecycle = tokio::select! {
            biased;
            _ = cancel.wait_for(|cancelled| *cancelled) => break,
            guard = plane.lifecycle.lock() => guard,
        };
        if !plane.shutdown.load(Ordering::Acquire) {
            plane.follow_routing_locked().await;
        }
        drop(lifecycle);
    }
}

/// The repair task: re-issues every REQ a relay ended, when its backoff allows.
///
/// Parks on the queue's notification or on the earliest pending deadline,
/// whichever comes first, and exits on `cancel` — the same independent wake
/// [`run_receiver`] relies on, for the same reason: a task parked in an `await`
/// never observes the `shutdown` flag, and this one holds `Arc<CircleManager>`
/// (Rule 14), so it must not be able to outlive `stop`.
///
/// It is also what re-dials a relay of either live pool whose connection
/// ended ([`RepairPlane::redial`]): woken when a relay's status changes while
/// live, and when a re-dial is due.
///
/// While the session is PAUSED it parks on the notification alone: an entry that
/// is already due keeps its deadline in the past, and the gate that defers it
/// (rightly) does not clear it, so arming the deadline arm would spin.
async fn run_repair(plane: RepairPlane, mut cancel: watch::Receiver<bool>) {
    loop {
        plane.repair.note_wakeup();
        if plane.shutdown.load(Ordering::Acquire) {
            break;
        }
        // PARK while paused, never arm a deadline. `take_due` is the only thing
        // that clears `due_at` and the gate below skips it, so a due entry keeps
        // `next_deadline` in the PAST for the whole pause: `sleep_until` is then
        // Ready on every poll and this loop burns a core until `repair.clear()`
        // — through the marker send, its ack, and the UNCAPPED publish gauge.
        // The schedule is a backoff, not a hot loop (see [`super::repair`]).
        // The first re-issue due, or the first REQ's `EOSE_WAIT` ending —
        // that one only once a session is modelled: before, the release has
        // nothing to release against, and its passed deadline would spin.
        // Armed before the reads below, so coverage set or a session modelled
        // after them still wakes this pass.
        let coverage_changed = plane.processor.coverage_changed();
        let (deadline, redial_due) = if plane.paused.load(Ordering::Acquire) {
            (None, None)
        } else {
            let modelled = plane.active.read().await.is_some();
            let deadline = [
                plane.repair.next_deadline(),
                plane.processor.eose_wait_ends().filter(|_| modelled),
            ]
            .into_iter()
            .flatten()
            .min();
            (deadline, plane.repair.next_redial())
        };
        tokio::select! {
            biased;
            // `wait_for` (not `changed()`) so a cancel raised before this
            // receiver existed is still observed — see `run_receiver`.
            _ = cancel.wait_for(|cancelled| *cancelled) => break,
            () = plane.repair.wake() => {}
            () = coverage_changed => {}
            () = sleep_until_opt(deadline) => {}
            () = async {
                match redial_due {
                    Some(at) => tokio::time::sleep_until(at).await,
                    None => std::future::pending().await,
                }
            } => {}
        }
        if plane.shutdown.load(Ordering::Acquire) {
            break;
        }
        // BEFORE `take_due`, never inside `reissue`. `take_due` CLEARS `due_at`,
        // bumps `attempts` and arms the next backoff, so an early return further
        // down would CONSUME the pending re-issue rather than keep it — the
        // repair would be silently forgotten instead of deferred. Deferring is
        // free: the next burst re-issues every REQ under a fresh generation, and
        // the pause clears this queue for exactly that reason.
        //
        // While paused this is reached only from a `wake()`, so it re-parks
        // rather than spinning (the deadline arm is parked above).
        if plane.paused.load(Ordering::Acquire) {
            continue;
        }
        release_silent_relays(&plane.active, &plane.circle, &plane.processor).await;
        if plane.repair.take_network_back() {
            plane.processor.network_back().await;
        }
        let due = plane.repair.take_due();
        let mut reconnected = plane.repair.take_reconnected();
        let redial_due = |now| plane.repair.next_redial().is_some_and(|at| at <= now);
        if due.is_empty()
            && reconnected.is_empty()
            && !plane.repair.pools_changed()
            && !redial_due(tokio::time::Instant::now())
        {
            continue;
        }
        // Acquire the lifecycle lock WITH an escape hatch, never blindly.
        // `stop` holds that lock across its own `join_tasks`, so a repair
        // parked on it unconditionally could never be joined — and a timed-out
        // join is exactly the orphaned Rule-14 `LiveSessionGuard` the `tasks`
        // vec exists to prevent. `stop` raises cancel BEFORE contending for
        // the lock, so this arm always wins that race.
        let lifecycle = tokio::select! {
            biased;
            _ = cancel.wait_for(|cancelled| *cancelled) => break,
            guard = plane.lifecycle.lock() => guard,
        };
        // Taken under the lock: a pause clears it, so an instant read before
        // a network change's pause and open held the lock never dates what
        // that open's own dials did. A pause or a stop may have won the lock:
        // nothing is dialled or re-issued behind either (`reissue` checks
        // both again).
        let changed_at = plane.repair.take_pools_changed();
        let now = tokio::time::Instant::now();
        if (changed_at.is_some() || redial_due(now))
            && !plane.shutdown.load(Ordering::Acquire)
            && !plane.paused.load(Ordering::Acquire)
        {
            reconnected.extend(plane.redial(changed_at.unwrap_or(now)).await);
        }
        // Read under the lock: an open's own connect reports its relays
        // reconnected before it issues their REQs, and those REQs are held by
        // the time the open lets the lock go.
        let keys = plane.reissues(due, reconnected).await;
        plane.reissue_all(&keys).await;
        drop(lifecycle);
    }
}

/// [`LiveSyncCore::release_silent_relays`]'s body, which the repair task
/// also runs once a REQ's [`EOSE_WAIT`](super::processor::EOSE_WAIT) is
/// over, so a silent relay holds the foreground no longer than a burst.
///
/// What the stored replay holds is taken in first: a circle this advances
/// must not pass an event held unread, and a burst seals only after this
/// returns, so a removal a relay served before it fell silent is applied
/// before the location is encrypted (Security Rules 10, 12).
async fn release_silent_relays(
    active: &RwLock<Option<ActiveSession>>,
    circle: &CircleManager,
    processor: &Arc<EngineProcessor>,
) {
    let owing = processor.eose_owing_past_the_wait();
    if owing.is_empty() {
        return;
    }
    flush_stored(processor, None).await;
    let Some(active) = active.read().await.clone() else {
        return;
    };
    let mut advanced = false;
    for (key, since) in owing {
        let Some(sub) = active
            .group_subs
            .iter()
            .find(|sub| sub.sub_id == key.sub_id)
        else {
            // No live REQ answers to it: what it waited on is gone.
            processor.forget_delivery_for_sub(&key.sub_id);
            continue;
        };
        let owed = sub
            .group_ids_hex
            .iter()
            .all(|hex| circle.owe_relay_floor(hex, key.relay_url.as_str(), since));
        if !owed {
            processor.restart_eose_wait(&key.sub_id);
        } else if processor.release_from_coverage(&key) {
            for hex in &sub.group_ids_hex {
                let _ = processor.redeem_end_of_stored_events(hex);
            }
            advanced = true;
        }
    }
    if advanced {
        // What the worker held while the flush above ran stays held for an
        // endpoint released since: taken in now, before anything seals.
        flush_stored(processor, None).await;
        processor.request_drive();
    }
}

/// The drive task: runs one drive of the stored records each time one is
/// asked for ([`EngineProcessor::request_drive`]) — after a staging, and
/// wherever a caller claims the foreground: a start, an open, the heal's
/// claim, a health tick — and each time the last drive's own
/// hint falls due ([`EngineProcessor::drive_due_again`]): a relay that did
/// not answer is called again when its schedule allows, and a member who left
/// is removed once MDK's delay has passed, not at the plane's next periodic
/// wake. It exits on `cancel`.
///
/// A drive in a lifecycle that does not drive does nothing, so a request
/// made as the foreground ends is simply dropped — the next claim of the
/// foreground asks again. A hint is slept on in the foreground and inside a
/// background burst, and nowhere else: a session only started runs the one
/// drive its start asks for and no timer.
///
/// **Rule 14.** It holds `Arc<CircleManager>` through the processor, so it is
/// spawned with the supervisor and joined by `stop`. A drive under way at a
/// stop is not awaited to its budget's end: the stop ends its sends where
/// they stand (`PublishGate::stop_sends`), and it returns.
///
/// It also serves the one NIP-77 pass a foreground entry is owed, after the
/// drive it asked for and once the entry's stored replay is in, on the
/// session's drive pool ([`reconcile_live`]): what the REQs bring is then not
/// asked for again by id.
async fn run_drive(
    processor: Arc<EngineProcessor>,
    pool: Option<Arc<RelayManager>>,
    active: Arc<RwLock<Option<ActiveSession>>>,
    burst_window: Arc<RwLock<BurstWindow>>,
    mut cancel: watch::Receiver<bool>,
) {
    loop {
        tokio::select! {
            biased;
            _ = cancel.wait_for(|cancelled| *cancelled) => break,
            () = processor.drive_requested() => {}
            () = processor.drive_due_again() => {}
        }
        Box::pin(drive_once(&processor)).await;
        #[cfg(any(test, feature = "test-utils"))]
        processor.note_drive_ended();
        if processor.take_negentropy_owed() && processor.lifecycle() == Lifecycle::Foreground {
            if let Some(pool) = &pool {
                let pass = async {
                    #[cfg(any(test, feature = "test-utils"))]
                    processor.note_negentropy_step(0);
                    let opened = match &*burst_window.read().await {
                        BurstWindow::Open(endpoints) => Some(endpoints.clone()),
                        BurstWindow::Closed => None,
                    };
                    if let Some(endpoints) = opened {
                        let _ = processor
                            .wait_backlog_settled(&endpoints, BURST_BACKLOG_WAIT)
                            .await;
                    }
                    reconcile_live(
                        &processor,
                        &active,
                        pool,
                        Duration::ZERO,
                        Lifecycle::Foreground,
                    )
                    .await;
                };
                // A stop ends the pass where it stands. It is the stop's only
                // line: a stop does not wait on the in-flight gauge, and no
                // fence is read between the pass's dial and its fetch. The
                // drive task holds the engine processor, and the stop's join
                // waits on it.
                tokio::select! {
                    biased;
                    _ = cancel.wait_for(|cancelled| *cancelled) => break,
                    () = pass => {}
                }
                #[cfg(any(test, feature = "test-utils"))]
                processor.note_negentropy_step(1);
            }
        }
        #[cfg(any(test, feature = "test-utils"))]
        processor.note_entry_pass_turn_ended();
    }
    #[cfg(any(test, feature = "test-utils"))]
    processor.note_entry_pass_turn_ended();
}

/// One NIP-77 pass over the live plane's routings, on `pool`, taken in on
/// the worker's own path ([`super::supervisor::LiveSink`]), while the session
/// serves `serves`: begun only with room in the wake for a connection, a
/// session and `reserve` after it, and only when the pass's spacing allows
/// ([`negentropy::begin_pass`]).
///
/// Its relay work — from the dial to the end of the session wait, and only
/// in the stretch of lifecycle the pass began in — is counted with the
/// drive's relay calls, so a pause closes the drive pool only once that has
/// ended; it is bounded by one connection and one session's wait, and an
/// ingest begun before that wait ended runs to its end — a runtime call is
/// never cut by a deadline — so the pause waits no longer than that for it,
/// and never for the reads before it. A stop does NOT wait on the count: what ends a foreground pass at a
/// stop is the cancel `select!` around it in [`run_drive`], which drops it
/// where it stands — the one line between `neg_prepare` and the fetch, where
/// no fence is read. The fences: before it dials, before each fetch and
/// before each ingest the pass reads whether the session still serves
/// `serves` ([`EngineProcessor::still_serves`]), so a pass a pause overtook
/// dials, fetches and ingests nothing more.
async fn reconcile_live(
    processor: &Arc<EngineProcessor>,
    active: &RwLock<Option<ActiveSession>>,
    pool: &RelayManager,
    reserve: Duration,
    serves: Lifecycle,
) {
    // Before the lifecycle is read: a pause, and the burst opened after it,
    // both change it.
    let began = processor.stretch();
    let _pass = processor.pass_under_way();
    let bound = crate::relay::manager::CONNECTION_TIMEOUT + negentropy::NEG_ROUTE_WAIT;
    let Some(left) = processor.wake_left() else {
        return;
    };
    if left < bound + reserve {
        return;
    }
    if !processor.still_serves(serves) {
        return;
    }
    let state = processor.receive_state();
    let routes = said_if_overrun(
        async { negentropy::begin_pass(state, live_routes(active, processor).await) },
        || log::warn!("[live_sync] reconcile: a pass outlived its wake budget"),
    )
    .await;
    if routes.is_empty() {
        return;
    }
    // Counted only now, and only in the stretch the pass began in: a pass a
    // pause overtook in the reads above dials nothing, not even in the
    // burst opened after that pause.
    let Some(_in_flight) = processor.negentropy_in_flight(serves, began) else {
        return;
    };
    let sink = super::supervisor::LiveSink {
        processor,
        serves,
        ends: Instant::now() + bound,
    };
    // No timeout around it: the sink takes nothing in past `ends`, and a
    // pass's relay waits are bounded inside it.
    negentropy::run_pass(pool, processor.host(), state, &routes, &sink).await;
}

/// One drive of the stored records ([`EngineProcessor::drive_due`]), said
/// once when it outlives its wake.
async fn drive_once(processor: &EngineProcessor) {
    said_if_overrun(Box::pin(processor.drive_due()), || {
        log::warn!("[live_sync] drive: a pass outlived its wake budget");
    })
    .await;
}

/// `pass`, said once when it outlives [`PASS_OVERRUN`], in fixed words that
/// name nothing (Security Rule 15): a pass stalled in local work holds no
/// pause, so nothing else shows it.
async fn said_if_overrun<F: Future>(pass: F, said: fn()) -> F::Output {
    tokio::pin!(pass);
    if let Ok(done) = tokio::time::timeout(PASS_OVERRUN, &mut pass).await {
        return done;
    }
    said();
    pass.await
}

/// Every routing the live session lists, with the relays it is listed at:
/// a prior routing's at the relays it was used with, for its day.
async fn live_routes(
    active: &RwLock<Option<ActiveSession>>,
    processor: &EngineProcessor,
) -> Vec<negentropy::NegRoute> {
    let listed: Vec<(Vec<String>, Vec<String>)> = active
        .read()
        .await
        .as_ref()
        .map(|session| {
            session
                .group_subs
                .iter()
                .map(|sub| {
                    (
                        sub.group_ids_hex.iter().cloned().collect(),
                        sub.relays.clone(),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    let mut routes = Vec::new();
    for (hexes, relays) in listed {
        for hex in &hexes {
            let Ok(bytes) = hex::decode(hex) else {
                continue;
            };
            let (Ok(routing_id), Some(group_id)) = (
                <[u8; 32]>::try_from(bytes.as_slice()),
                processor.circle_routed_by(&bytes),
            ) else {
                continue;
            };
            routes.push(negentropy::NegRoute {
                group_id,
                routing_id,
                relays: relays.clone(),
            });
        }
    }
    routes
}

/// `specs` less each circle no receive plane follows, whatever the app
/// listed: one that reads disbanded, replaced, unrecoverable or quarantined
/// ([`CircleManager::routable_circles`]). An id no circle routes is kept, for
/// the follow to unlist.
fn followed(circle: &CircleManager, specs: &[CircleSpec]) -> Vec<CircleSpec> {
    let mut followed = Vec::with_capacity(specs.len());
    for spec in specs {
        let routed = hex::decode(&spec.group_id_hex)
            .ok()
            .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
            .and_then(|id| circle.circle_routed_by(&id).ok().flatten());
        let dead = match routed {
            Some(found) => !circle.engine_state(&found.mls_group_id).follows(),
            None => false,
        };
        if !dead {
            followed.push(spec.clone());
        }
    }
    followed
}

/// Sleeps until `at`, or forever when nothing is scheduled.
async fn sleep_until_opt(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(tokio::time::Instant::from_std(at)).await,
        None => std::future::pending::<()>().await,
    }
}

/// What [`run_monitor`] needs to enforce the radio-off promise: the flag saying
/// the engine wants no socket at all, the pool to cut one with, and the
/// presence-only counter that records having had to.
///
/// The pool handle is a `Client` clone, which is an `Arc` over the relay pool —
/// no MLS state, so no Rule-14 lifetime edge. The COUNTED cut of a relay that
/// came up cuts the WHOLE pool rather than the one relay that reported: while
/// the radio is off every relay is meant to be terminated anyway, `disconnect`
/// early-returns on the ones that already are, and the wider sweep needs no
/// relay url — which must never reach a log (Rules 4/6).
struct RadioOffWatch {
    /// [`LiveSyncCore::radio_off`].
    radio_off: Arc<AtomicBool>,
    /// The repair queue, told of each relay that comes up connected and of
    /// each status change while live.
    repair: Arc<RepairQueue>,
    /// The pool this watch's monitor reads: the engine's or the inbox's.
    client: Client,
    /// [`LiveSyncCore::unrequested_connections`].
    cut: Arc<AtomicUsize>,
}

impl RadioOffWatch {
    /// Whether the pool holds that relay in a connected or connecting state
    /// RIGHT NOW — the question a stale status notification cannot answer.
    async fn is_up(&self, relay_url: &RelayUrl) -> bool {
        self.client.relay(relay_url).await.is_ok_and(|relay| {
            relay.is_some_and(|relay| {
                matches!(
                    relay.status(),
                    RelayStatus::Connected | RelayStatus::Connecting
                )
            })
        })
    }

    /// Whether any relay of the pool is connected or connecting right now.
    async fn any_up(&self) -> bool {
        self.client.relays().await.values().any(|relay| {
            matches!(
                relay.status(),
                RelayStatus::Connected | RelayStatus::Connecting
            )
        })
    }

    /// One counted cut, of the whole pool.
    async fn cut(&self) {
        self.cut.fetch_add(1, Ordering::AcqRel);
        log::warn!("[live_sync] radio off: cutting a relay connection this session did not open");
        self.client.disconnect().await;
    }
}

/// The pool `Monitor` consumer: turns relay status transitions into bus statuses.
///
/// Before this existed the `Monitor` was attached and read by nothing, so
/// [`SyncStatusReason::Disconnected`] / [`SyncStatusReason::Reconnecting`] were
/// emitted by no production code and a dropped relay was invisible to the user.
///
/// A relay coming up is reported as `Connecting` the first time and
/// `Reconnecting` afterwards, because those mean different things to a UI: the
/// first is startup, the second is a live session that lost a socket. The set of
/// relays seen connected is bounded by the pool, and never logged.
///
/// While the session is PAUSED between background bursts the per-relay
/// `Disconnected` transitions are SUPPRESSED: the pause terminates every relay
/// by design, so surfacing those would make a deliberate pause indistinguishable
/// from a relay outage. Each burst's `Reconnecting`/`Connected` churn is left
/// alone — it is honest, and harmless while backgrounded.
///
/// It is also the RADIO-OFF WATCH: once a pause has cut every socket, a relay
/// that reports itself `Connecting`/`Connected` again is a dial asked for
/// after the cut, and this task terminates it and counts it instead of
/// reporting it (see [`RadioOffWatch`]); so does a lagged stream that finds any
/// relay of the pool up.
///
/// While live, each status change wakes the repair task to read the pools as
/// they stand ([`RepairQueue::note_pools_changed`]): it re-dials a relay
/// whose connection ended, and tells a network return — a pool that had lost
/// every relay reading one connected — from a pause's drops and from one
/// relay flapping while another stays up ([`RepairPlane::redial`]). A lagged
/// stream wakes it too, and every relay up then is re-issued what it lacks:
/// its `Connected` may be among what was skipped.
///
/// Holds the bus, the two flags and a pool `Client` — no `Arc<CircleManager>` —
/// so it adds no Rule-14 edge, and exits on `cancel` so `stop` still joins it.
async fn run_monitor(
    mut notifications: broadcast::Receiver<MonitorNotification>,
    bus: EventBus,
    paused: Arc<AtomicBool>,
    watch: RadioOffWatch,
    mut cancel: watch::Receiver<bool>,
) {
    let mut ever_connected: HashSet<RelayUrl> = HashSet::new();
    loop {
        let notification = tokio::select! {
            biased;
            _ = cancel.wait_for(|cancelled| *cancelled) => break,
            received = notifications.recv() => received,
        };
        match notification {
            Ok(MonitorNotification::StatusChanged { relay_url, status }) => {
                // A relay coming UP while the radio is off is a socket this
                // session no longer wants: a dial asked for after the pause cut
                // it (see `LiveSyncCore::terminate_all_relays`). Two things
                // follow, and neither is "suppress it":
                //
                //  * cut it. This is the backstop that makes the pause's bounded
                //    re-assert a CLOSED loop rather than a probabilistic repair.
                //  * count it, and never report it as connectivity. Publishing
                //    `Connected`/`Reconnecting` here would have the health model
                //    clear its "disconnected since" stamp on the strength of a
                //    socket the engine did not open — reporting the falsification
                //    of P4 as evidence of health.
                if matches!(status, RelayStatus::Connected | RelayStatus::Connecting)
                    && watch.radio_off.load(Ordering::Acquire)
                {
                    // Judge the pool as it is NOW, not as the notification found
                    // it. A burst's own `Connected` can still be in this queue
                    // when the burst fails and cuts the radio behind it, and
                    // acting on that stale transition would both inflate the
                    // count — which is meant to mean "a socket was up while the
                    // radio was off", a claim about the present — and re-cut a
                    // relay that is already terminated. Either way the status is
                    // NOT reported: the radio is off now, so there is no
                    // connectivity to report.
                    if watch.is_up(&relay_url).await {
                        watch.cut().await;
                    }
                    continue;
                }
                let live = !paused.load(Ordering::Acquire);
                let reason = match status {
                    RelayStatus::Connected => {
                        if live {
                            watch.repair.note_pools_changed();
                        }
                        watch.repair.note_reconnected(relay_url.clone());
                        ever_connected.insert(relay_url);
                        Some(SyncStatusReason::Connected)
                    }
                    RelayStatus::Connecting => Some(if ever_connected.contains(&relay_url) {
                        SyncStatusReason::Reconnecting
                    } else {
                        SyncStatusReason::Connecting
                    }),
                    // Not transitions a user can act on: `Initialized` precedes
                    // the connect attempt, and the engine never enables
                    // `sleep_when_idle` so `Sleeping` cannot occur.
                    RelayStatus::Initialized | RelayStatus::Sleeping => None,
                    // A PAUSE disconnects every relay on purpose. Reporting that
                    // as `Disconnected` would have the health model stamp a
                    // "disconnected since" and — a burst interval can be as long
                    // as the receive-silence threshold — confirm a relay outage
                    // on a deliberate pause. The pause emits ONE `Paused`
                    // instead; a genuine drop while LIVE still reports here:
                    // `Idle` once a connection or a dial ended, `Disconnected`,
                    // `Shutdown`, `Banned`, and whatever a later crate adds.
                    _ => {
                        if live {
                            watch.repair.note_pools_changed();
                        }
                        live.then_some(SyncStatusReason::Disconnected)
                    }
                };
                if let Some(reason) = reason {
                    bus.send(LiveSyncEvent::Status { reason });
                }
            }
            // A skipped status transition costs a status event, never state:
            // the repair task reads the pools themselves, and re-issues what
            // each relay up lacks. While the radio is off a skipped `Connected`
            // is a socket to cut, so the pool is judged as it is now.
            Err(broadcast::error::RecvError::Lagged(_)) => {
                if watch.radio_off.load(Ordering::Acquire) {
                    if watch.any_up().await {
                        watch.cut().await;
                    }
                } else if !paused.load(Ordering::Acquire) {
                    for (url, relay) in watch.client.relays().await {
                        if relay.status() == RelayStatus::Connected {
                            watch.repair.note_reconnected(url);
                        }
                    }
                    watch.repair.note_pools_changed();
                }
            }
            Err(broadcast::error::RecvError::Closed) => break,
        }
    }
}

#[cfg(test)]
impl LiveSyncCore {
    /// [`Self::resume_burst`] with the lifecycle lock taken here, so the inbox
    /// fold tests can drive an `inbox_every` the shipped constant does not take
    /// without each restating an acquisition production callers own.
    async fn resume_burst_for_test(&self, kind: BurstKind, inbox_every: u32) -> LiveSyncResult<()> {
        let lifecycle = self.lifecycle.lock().await;
        self.resume_burst(&lifecycle, kind, inbox_every, None, None)
            .await
    }

    /// Test accessor: the session shutdown flag, so a test can prove the
    /// interruptibility contract (a mid-flight op / settle wait observes it).
    fn shutdown_for_test(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.shutdown)
    }

    /// Test snapshot of the live group subscriptions as
    /// `(sub_id_string, sorted_relays, sorted_#h)`, so a delta test can assert the
    /// bookkeeping without reaching into private fields.
    async fn live_group_subs_for_test(&self) -> Vec<(String, Vec<String>, Vec<String>)> {
        self.active
            .read()
            .await
            .as_ref()
            .map_or_else(Vec::new, |a| {
                a.group_subs
                    .iter()
                    .map(|s| {
                        let mut relays = s.relays.clone();
                        relays.sort();
                        let mut hexes: Vec<String> = s.group_ids_hex.iter().cloned().collect();
                        hexes.sort();
                        (s.sub_id.to_string(), relays, hexes)
                    })
                    .collect()
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nostr::prelude::{FinalizeEvent as _, Keys, SingleLetterTag};
    use std::sync::atomic::AtomicUsize;
    use tempfile::TempDir;

    use crate::nostr::mls::host_tests::{an_owed_eviction, HandUptime, Party};
    use crate::relay::runtime_transport::DriveMode;
    use crate::relay::scripted_relay::ScriptedRelay;

    /// A relay url for the retry tests' "a relay accepted" fixture.
    fn accepting_relay() -> RelayUrl {
        RelayUrl::parse("wss://relay.example").expect("a fixture relay url parses")
    }

    /// The endpoints the core's burst window vouches for — `None` while it is
    /// CLOSED, which is a different fact from an open that issued nothing.
    async fn open_endpoints(core: &LiveSyncCore) -> Option<Vec<RepairKey>> {
        match &*core.burst_window.read().await {
            BurstWindow::Open(endpoints) => Some(endpoints.clone()),
            BurstWindow::Closed => None,
        }
    }

    /// Keeps a circle row for each id `[byte; 32]`: a session lists the ids
    /// the circles its manager holds route, and lets go of any other.
    fn keep_rows(core: &LiveSyncCore, bytes: &[u8]) {
        for byte in bytes {
            core.circle.keep_circle_row_for_test([*byte; 32]);
        }
    }

    fn build_core() -> (LiveSyncCore, TempDir) {
        let dir = TempDir::new().unwrap();
        let keys = Keys::generate();
        let circle = Arc::new(CircleManager::new_unencrypted(dir.path(), &keys).unwrap());
        (LiveSyncCore::new_local(circle), dir)
    }

    /// The live drive reads the clock the circles' session was opened on: a
    /// burst's end is told on it.
    #[test]
    fn the_live_drive_reads_the_sessions_own_clock() {
        use cgka_traits::{SystemWallClock, Timestamp, WallClock};
        const A_DAY_MS: u64 = 86_400_000;
        struct Ahead;
        impl WallClock for Ahead {
            fn now(&self) -> Timestamp {
                Timestamp(self.now_ms() / 1_000)
            }
            fn now_ms(&self) -> u64 {
                SystemWallClock.now_ms() + A_DAY_MS
            }
        }
        /// Later than any end, so an end is told as it was set.
        struct Late;
        impl crate::relay::fanout::FanoutClock for Late {
            fn now_ms(&self) -> u64 {
                u64::MAX
            }
        }
        let dir = TempDir::new().unwrap();
        let circle = CircleManager::new_on_clocks_for_test(
            dir.path(),
            &Keys::generate(),
            Arc::new(RelayManager::new()),
            Arc::default(),
            crate::nostr::mls::TestOpenOptions {
                wall: Arc::new(Ahead),
                ..Default::default()
            },
        )
        .unwrap();
        let core = LiveSyncCore::new_local(Arc::new(circle));
        let from = Ahead.now_ms();
        let ends = core.processor.burst_end(Some(0)).unwrap().on(&Late);
        assert!((from..=Ahead.now_ms()).contains(&ends));
    }

    /// A session without a drive pool has no socket count to give, so the
    /// read the iOS background lane asserts zero on cannot answer one.
    #[tokio::test]
    async fn a_session_without_a_drive_pool_answers_no_socket_count() {
        let (core, _dir) = build_core();
        assert_eq!(core.drive_pool_connected_relays().await, Some(0));

        let dir = TempDir::new().unwrap();
        let keys = Keys::generate();
        let circle = Arc::new(CircleManager::new_unencrypted(dir.path(), &keys).unwrap());
        let driven = LiveSyncCore::new_local_with_driver_for_test(circle, LiveDriver::default());
        assert_eq!(driven.drive_pool_connected_relays().await, None);
    }

    #[tokio::test]
    async fn a_timed_out_join_keeps_its_handles_so_a_retry_stays_truthful() {
        // The regression test for a fail-OPEN. An earlier `join_tasks` moved
        // every handle into one timed future, so a timeout dropped them all
        // (tokio does not abort on drop — the tasks kept running) and left
        // `self.tasks` empty. The next `stop` then saw an empty vec and
        // answered `NotStarted`, which the FFI maps to "drained" — telling the
        // caller the manager `Arc`, and with it the Rule-14 guard, had been
        // released while a live task still held it. That is exactly the
        // re-check the `TimedOut` contract instructs the caller to perform.
        let (core, _dir) = build_core();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
        core.tasks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(tokio::spawn(async move {
                let _ = release_rx.await;
            }));

        assert_eq!(
            core.join_tasks(Duration::from_millis(50)).await,
            StopOutcome::TimedOut,
            "a task that will not finish must time out"
        );
        assert_eq!(
            core.join_tasks(Duration::from_millis(50)).await,
            StopOutcome::TimedOut,
            "the RE-CHECK must still say TimedOut; answering NotStarted here is \
             the fail-open this test exists to catch"
        );

        // ...and the handle really was retained, not merely reported: once the
        // task finishes, the same core can finally observe a genuine drain.
        let _ = release_tx.send(());
        assert_eq!(
            core.join_tasks(Duration::from_secs(5)).await,
            StopOutcome::Drained,
            "a retained handle must still be joinable once its task completes"
        );
    }

    #[tokio::test]
    async fn joining_a_core_that_never_spawned_reports_nothing_outstanding() {
        // The other half: `NotStarted` must stay reachable for a core with no
        // tasks, or the FFI would report a permanent TimedOut for an idle
        // session and the caller would retry forever.
        let (core, _dir) = build_core();
        assert_eq!(
            core.join_tasks(Duration::from_millis(50)).await,
            StopOutcome::NotStarted
        );
    }

    #[tokio::test]
    async fn bounded_returns_the_value_when_the_future_completes() {
        let r = bounded(Duration::from_secs(5), async { 7_u32 }).await;
        assert_eq!(
            r.unwrap(),
            7,
            "the happy path must never false-trip the timeout"
        );
    }

    #[tokio::test]
    async fn bounded_maps_an_elapsed_deadline_to_timeout() {
        // A would-hang op (`pending`) is bounded into a clean Timeout in ~20ms.
        let r: LiveSyncResult<()> =
            bounded(Duration::from_millis(20), std::future::pending()).await;
        assert!(matches!(r, Err(LiveSyncError::Timeout)));
    }

    #[tokio::test]
    async fn retry_until_accepted_returns_ok_on_the_first_non_empty_success() {
        // Happy path: the very first subscribe reports >= 1 relay accepted the REQ
        // ⇒ Ok immediately, with NO retry wait (the orphan-avoidance must not add
        // latency to the common case).
        let attempts = Arc::new(AtomicUsize::new(0));
        let waits = Arc::new(AtomicUsize::new(0));
        let attempts_c = Arc::clone(&attempts);
        let waits_c = Arc::clone(&waits);
        let r = retry_until_accepted(
            SUBSCRIBE_MAX_ATTEMPTS,
            move || {
                let attempts_c = Arc::clone(&attempts_c);
                async move {
                    attempts_c.fetch_add(1, Ordering::AcqRel);
                    // A relay accepted on the first try.
                    Ok(vec![accepting_relay()])
                }
            },
            move || {
                let waits_c = Arc::clone(&waits_c);
                async move {
                    waits_c.fetch_add(1, Ordering::AcqRel);
                }
            },
        )
        .await;
        assert_eq!(
            r.expect("a non-empty success on the first try must be Ok"),
            vec![accepting_relay()],
            "the ACCEPTED relay set must come back, not merely a yes/no: it is what \
             a background burst waits on, so a relay that never took the REQ must \
             not appear in it"
        );
        assert_eq!(
            attempts.load(Ordering::Acquire),
            1,
            "the happy path subscribes exactly once"
        );
        assert_eq!(
            waits.load(Ordering::Acquire),
            0,
            "no retry wait on a first-try success"
        );
    }

    #[tokio::test]
    async fn retry_until_accepted_retries_then_errors_when_every_attempt_is_empty() {
        // The orphan bug: every relay silently drops the REQ (empty success) on
        // every attempt. The retry must try exactly N times, wait N-1 times
        // between them, and then FAIL VISIBLY (so `start` tears down) rather than
        // proceed as subscribed. The wait closure just counts — no real sleep.
        let attempts = Arc::new(AtomicUsize::new(0));
        let waits = Arc::new(AtomicUsize::new(0));
        let attempts_c = Arc::clone(&attempts);
        let waits_c = Arc::clone(&waits);
        let r = retry_until_accepted(
            SUBSCRIBE_MAX_ATTEMPTS,
            move || {
                let attempts_c = Arc::clone(&attempts_c);
                async move {
                    attempts_c.fetch_add(1, Ordering::AcqRel);
                    // Every relay dropped the REQ: an EMPTY accepted set.
                    Ok(Vec::new())
                }
            },
            move || {
                let waits_c = Arc::clone(&waits_c);
                async move {
                    waits_c.fetch_add(1, Ordering::AcqRel);
                }
            },
        )
        .await;
        assert!(
            matches!(r, Err(LiveSyncError::Relay(_))),
            "an always-empty success set must error, not silently orphan the sub"
        );
        assert_eq!(
            attempts.load(Ordering::Acquire),
            SUBSCRIBE_MAX_ATTEMPTS as usize,
            "must try exactly SUBSCRIBE_MAX_ATTEMPTS times before giving up"
        );
        assert_eq!(
            waits.load(Ordering::Acquire),
            (SUBSCRIBE_MAX_ATTEMPTS - 1) as usize,
            "must wait N-1 times between attempts, never after the final one"
        );
    }

    #[tokio::test]
    async fn retry_until_accepted_stops_on_the_first_empty_then_non_empty_success() {
        // A relay finishes its handshake on the second attempt: one empty result,
        // one retry wait, then acceptance ⇒ Ok after two attempts.
        let attempts = Arc::new(AtomicUsize::new(0));
        let waits = Arc::new(AtomicUsize::new(0));
        let attempts_c = Arc::clone(&attempts);
        let waits_c = Arc::clone(&waits);
        let r = retry_until_accepted(
            SUBSCRIBE_MAX_ATTEMPTS,
            move || {
                let attempts_c = Arc::clone(&attempts_c);
                async move {
                    // Empty on the first attempt, accepted on the second.
                    let n = attempts_c.fetch_add(1, Ordering::AcqRel);
                    Ok(if n >= 1 {
                        vec![accepting_relay()]
                    } else {
                        Vec::new()
                    })
                }
            },
            move || {
                let waits_c = Arc::clone(&waits_c);
                async move {
                    waits_c.fetch_add(1, Ordering::AcqRel);
                }
            },
        )
        .await;
        assert_eq!(
            r.expect("acceptance on a later attempt must succeed"),
            vec![accepting_relay()],
            "the set that comes back is the one the ACCEPTING attempt reported"
        );
        assert_eq!(
            attempts.load(Ordering::Acquire),
            2,
            "one empty attempt, then an accepted retry"
        );
        assert_eq!(
            waits.load(Ordering::Acquire),
            1,
            "exactly one retry wait before the successful re-attempt"
        );
    }

    #[tokio::test]
    async fn retry_until_accepted_propagates_a_pool_error_without_retrying() {
        // A pool-level error (no relays / relay-not-found) is not self-healing:
        // it must propagate immediately, with no retry and no wait.
        let attempts = Arc::new(AtomicUsize::new(0));
        let waits = Arc::new(AtomicUsize::new(0));
        let attempts_c = Arc::clone(&attempts);
        let waits_c = Arc::clone(&waits);
        let r = retry_until_accepted(
            SUBSCRIBE_MAX_ATTEMPTS,
            move || {
                let attempts_c = Arc::clone(&attempts_c);
                async move {
                    attempts_c.fetch_add(1, Ordering::AcqRel);
                    Err(LiveSyncError::relay("no relays"))
                }
            },
            move || {
                let waits_c = Arc::clone(&waits_c);
                async move {
                    waits_c.fetch_add(1, Ordering::AcqRel);
                }
            },
        )
        .await;
        assert!(matches!(r, Err(LiveSyncError::Relay(_))));
        assert_eq!(
            attempts.load(Ordering::Acquire),
            1,
            "a pool error is not self-healing ⇒ no retry"
        );
        assert_eq!(waits.load(Ordering::Acquire), 0, "no wait on a hard error");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn subscribe_bucket_succeeds_against_a_real_connected_relay() {
        // End-to-end proof that `subscribe_bucket` reads `Output.success`
        // correctly through the real engine `Client`: added + connected relay ⇒
        // the REQ lands in `success` ⇒ Ok on the first try.
        let relay = nostr_sdk::local_relay::MockRelay::run()
            .await
            .expect("mock relay starts");
        let url = relay.url().await.to_string();
        let (core, _dir) = build_core();
        let _ = core.client.add_relay(url.as_str()).await;
        core.client.connect().and_wait(Duration::from_secs(5)).await;

        let sub_id = SubscriptionId::new("test_group_0");
        let filter = Filter::new().kind(nostr::prelude::Kind::Custom(445));
        let r = tokio::time::timeout(
            Duration::from_secs(10),
            core.subscribe_bucket(vec![url], sub_id, filter),
        )
        .await
        .expect("subscribe_bucket must not hang against a live relay");
        assert!(
            r.is_ok(),
            "a subscribe to a connected relay must be accepted (non-empty success)"
        );
    }

    /// Builds one live group REQ (and, with `with_inbox`, the inbox REQ) against
    /// `url` and records them in `active`, the way `start` would — but WITHOUT
    /// the supervisor, so nothing races the cursor-anchor assertions below.
    ///
    /// Returns `(group_sub_id, inbox_sub_id)`.
    async fn issue_live_subs(
        core: &LiveSyncCore,
        url: &str,
        group_id_hex: &str,
        with_inbox: bool,
    ) -> (SubscriptionId, SubscriptionId) {
        let _ = core.client.add_relay(url).await;
        core.client.connect().and_wait(Duration::from_secs(5)).await;
        let sub_id = SubscriptionId::new("test_group_0");
        let inbox_sub_id = SubscriptionId::new("test_inbox_0");
        let now = i64::try_from(nostr::prelude::Timestamp::now().as_secs()).unwrap();
        let relays = vec![url.to_string()];
        core.ctx()
            .issue_group(
                &relays,
                &sub_id,
                std::slice::from_ref(&group_id_hex.to_string()),
                SubscribePhase::Initial,
                now,
            )
            .await
            .expect("the initial REQ must be accepted by a connected relay");
        if with_inbox {
            let _ = core.inbox.add_relay(url).await;
            core.inbox.connect().and_wait(Duration::from_secs(5)).await;
            core.ctx()
                .issue_inbox(&relays, &inbox_sub_id, SubscribePhase::Initial, now)
                .await
                .expect("the inbox REQ must be accepted by a connected relay");
        }
        *core.active.write().await = Some(ActiveSession {
            group_subs: vec![LiveGroupSub {
                sub_id: sub_id.clone(),
                relays: relays.clone(),
                group_ids_hex: HashSet::from([group_id_hex.to_string()]),
            }],
            inbox_relays: if with_inbox { relays } else { Vec::new() },
            inbox_sub_id: inbox_sub_id.clone(),
        });
        (sub_id, inbox_sub_id)
    }

    /// A `(relay, sub)` endpoint key for the test relay.
    fn endpoint(url: &str, sub_id: &SubscriptionId) -> RepairKey {
        RepairKey {
            relay_url: RelayUrl::parse(url).unwrap(),
            sub_id: sub_id.clone(),
        }
    }

    /// The C3 repair, end to end against a real relay.
    ///
    /// The relay pool deletes a subscription on most `CLOSED` reasons and
    /// never re-issues it — so the REQ is gone forever while the socket stays
    /// `Connected`. `client
    /// .unsubscribe` reproduces exactly that pool state.
    ///
    /// Three things must follow: the health tick must SEE it with every relay
    /// connected, the repair must put a fresh REQ back on the wire, and that REQ
    /// must open a FRESH cursor-anchor generation (a re-issue that inherited the
    /// spent generation could never advance the cursor again).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_relay_closed_subscription_is_re_issued_with_a_fresh_anchor_generation() {
        let _ = crate::relay::allow_ws_loopback_for_test();
        let relay = nostr_sdk::local_relay::MockRelay::run()
            .await
            .expect("mock relay starts");
        let url = relay.url().await.to_string();
        let (core, _dir) = build_core();
        let hex = "aa".repeat(32);
        let (sub_id, _) = issue_live_subs(&core, &url, &hex, false).await;

        assert!(
            !core.client.subscription(&sub_id).await.is_empty(),
            "precondition: the pool holds the REQ we just issued"
        );
        // Spend this generation's single advance, so a fresh one is observable.
        core.processor.note_end_of_stored_events(&hex);
        assert!(
            !core.processor.note_end_of_stored_events(&hex),
            "precondition: the generation's one advance is spent"
        );

        // What a `CLOSED` does inside the pool.
        let _ = core.client.unsubscribe(&sub_id).await;
        assert!(
            core.client.subscription(&sub_id).await.is_empty(),
            "precondition: the pool no longer holds the REQ"
        );

        let snapshot = core.relay_health().await;
        assert_eq!(
            snapshot.disconnected, 0,
            "the socket is still up — which is exactly why connectivity cannot \
             see this failure"
        );
        assert!(
            snapshot.subscriptions_live < snapshot.subscriptions_expected,
            "the health snapshot must notice the missing REQ"
        );
        assert!(
            health_needs_resubscribe(snapshot),
            "a REQ a relay ended must warrant a re-anchor even with every relay \
             connected"
        );

        {
            // `reissue` requires the lifecycle lock, exactly as `run_repair`
            // acquires it (cancellably) before calling.
            let _lifecycle = core.lifecycle.lock().await;
            core.repair_plane()
                .reissue(&RepairKey {
                    relay_url: RelayUrl::parse(&url).unwrap(),
                    sub_id: sub_id.clone(),
                })
                .await;
        }

        assert!(
            held_reqs(&core.client, &core.router)
                .await
                .contains_key(&sub_id),
            "the repair must put a fresh REQ back on the wire"
        );
        assert!(
            core.processor.note_end_of_stored_events(&hex),
            "the re-issued REQ must open a FRESH cursor-anchor generation, or \
             this circle's cursor could never advance again"
        );
        let _ = core.stop().await;
    }

    /// The whole wiring: the worker's CLOSED hook surfaces a status and hands
    /// the key to the repair task, which re-issues the REQ.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_repair_task_re_issues_a_closed_subscription_and_reports_it() {
        let _ = crate::relay::allow_ws_loopback_for_test();
        let relay = nostr_sdk::local_relay::MockRelay::run()
            .await
            .expect("mock relay starts");
        let url = relay.url().await.to_string();
        let (core, _dir) = build_core();
        let hex = "bb".repeat(32);
        let (sub_id, _) = issue_live_subs(&core, &url, &hex, false).await;
        let _ = core.client.unsubscribe(&sub_id).await;

        let mut bus = core.bus().subscribe();
        let task = tokio::spawn(run_repair(core.repair_plane(), core.cancel_tx.subscribe()));

        // Exactly what `run_worker` does for a CLOSED on a sub we own.
        super::super::supervisor::note_subscription_closed(
            &core.processor,
            &core.repair,
            &endpoint(&url, &sub_id),
            ClosedKind::Dropped,
            ClosedKind::Dropped,
        );

        let reported = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if matches!(
                    bus.recv().await,
                    Ok(LiveSyncEvent::Status {
                        reason: SyncStatusReason::RelayError
                    })
                ) {
                    return true;
                }
            }
        })
        .await
        .expect("a relay ending our REQ must be reported, not swallowed");
        assert!(reported);

        // The first Dropped incident is due immediately, so this settles as soon
        // as the task is scheduled; the timeout only bounds a hang.
        let restored = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if held_reqs(&core.client, &core.router)
                    .await
                    .contains_key(&sub_id)
                {
                    return true;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the repair task must re-issue the REQ the relay ended");
        assert!(restored);

        let _ = core.stop().await;
        let _ = tokio::time::timeout(Duration::from_secs(5), task).await;
    }

    /// The delivery arm, wired end to end — and confined to the group plane.
    ///
    /// Two promises in one test, because they are the same mistake from either
    /// side. A quiet INBOX must never count as silent: invitations are rare, so
    /// on a typical device the inbox delivers nothing for weeks, and its REQ
    /// carries a 96-hour gift-wrap lookback — an arm that fired on it would
    /// have every device replay two days of wraps keyed on its own `#p` on every
    /// tick, forever. A silent GROUP bucket must be re-issued, and ONLY it.
    ///
    /// The window is backdated by re-opening that one endpoint's delivery
    /// window, which is exactly what a REQ issued that long ago and never served
    /// looks like; no clock is mocked and nothing sleeps.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn only_a_silent_group_req_is_re_issued_and_a_quiet_inbox_is_never_one() {
        let _ = crate::relay::allow_ws_loopback_for_test();
        let relay = nostr_sdk::local_relay::MockRelay::run()
            .await
            .expect("mock relay starts");
        let url = relay.url().await.to_string();
        let (core, _dir) = build_core();
        keep_rows(&core, &[0xcc]);
        let hex = "cc".repeat(32);
        let (group_sub, inbox_sub) = issue_live_subs(&core, &url, &hex, true).await;

        // Spend both planes' advances, so a re-opened generation is observable.
        core.processor.note_end_of_stored_events(&hex);
        core.processor.note_inbox_end_of_stored_events();
        assert!(!core.processor.note_end_of_stored_events(&hex));
        assert!(!core.processor.note_inbox_end_of_stored_events());

        // Both planes fresh: nothing is silent, nothing needs doing.
        let fresh = core.relay_health().await;
        assert_eq!(
            fresh.subscriptions_silent, 0,
            "a REQ issued a moment ago has not been silent — silence is measured from the REQ, not from process start"
        );
        assert!(!health_needs_resubscribe(fresh));
        assert!(!health_needs_targeted_reanchor(fresh));
        assert_eq!(
            core.maintain_subscription_health(Claim::Foreground).await.unwrap().action,
            HealthAction::Healthy,
            "a healthy plane must be able to report Healthy at all — an arm that fires on every tick makes this unreachable"
        );

        // Age the INBOX endpoint far past the window. It must STILL not count:
        // a quiet inbox is the normal state, not a fault.
        let now = i64::try_from(nostr::prelude::Timestamp::now().as_secs()).unwrap();
        let window = delivery_silence_window_secs();
        core.processor
            .open_delivery_window(&endpoint(&url, &inbox_sub), now - window * 10);
        let inbox_aged = core.relay_health().await;
        assert_eq!(
            inbox_aged.subscriptions_silent, 0,
            "the inbox plane is exempt from the silence arm"
        );
        assert!(!health_needs_targeted_reanchor(inbox_aged));

        // Now age the GROUP endpoint.
        core.processor
            .open_delivery_window(&endpoint(&url, &group_sub), now - window);
        let stale = core.relay_health().await;
        assert_eq!(
            stale.disconnected, 0,
            "the socket is up and the registration is intact: connectivity and presence both read healthy"
        );
        assert_eq!(stale.subscriptions_live, stale.subscriptions_expected);
        assert_eq!(stale.subscriptions_silent, 1, "exactly the group endpoint");
        assert!(
            !health_needs_resubscribe(stale),
            "silence must not escalate to a whole-session re-anchor"
        );
        assert!(health_needs_targeted_reanchor(stale));

        let outcome = core
            .maintain_subscription_health(Claim::Foreground)
            .await
            .expect("the targeted re-anchor must succeed against a live relay");
        assert_eq!(
            outcome.action,
            HealthAction::TargetedReanchor,
            "silence gets its own action: reporting a full Resubscribed would make \
             an idle device look like it kept losing relays"
        );
        assert_eq!(outcome.subscriptions_silent, 1, "and it says what it saw");
        assert_eq!(outcome.subscriptions_expected, outcome.subscriptions_live);

        // Exactly one REQ was re-issued: the group bucket's generation is fresh
        // again, and the inbox's is untouched.
        assert!(
            core.processor.note_end_of_stored_events(&hex),
            "the silent group bucket must have been re-issued"
        );
        assert!(
            !core.processor.note_inbox_end_of_stored_events(),
            "the inbox REQ must NOT have been re-issued: re-issuing it means asking every relay for a 96-hour gift-wrap replay keyed on this device's #p"
        );
        // The arm is self-limiting: the re-issue reseeds that endpoint's window.
        assert_eq!(core.relay_health().await.subscriptions_silent, 0);
        let _ = core.stop().await;
    }

    /// The recovery signal that closes the consumer's false-alarm window.
    ///
    /// A relay `CLOSED` emits `RelayError`; a UI built on that status would show
    /// "sharing may be paused" until something cleared it, and the repair is
    /// otherwise entirely silent. So a SUCCESSFUL re-issue must emit
    /// `Connected`, and exactly once — a stream of them would be as useless as
    /// none. A FAILED re-issue must emit nothing at all: the endpoint is still
    /// down, and claiming recovery there is the false clear this exists to
    /// prevent.
    ///
    /// No `start()` here, so nothing else on this core emits `Connected` (the
    /// session-start status and the pool `Monitor` task are both absent) — the
    /// count is therefore attributable to the repair alone.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_successful_re_issue_reports_connected_and_a_failed_one_reports_nothing() {
        let _ = crate::relay::allow_ws_loopback_for_test();
        let relay = nostr_sdk::local_relay::MockRelay::run()
            .await
            .expect("mock relay starts");
        let url = relay.url().await.to_string();
        let (core, _dir) = build_core();
        let hex = "ff".repeat(32);
        let (sub_id, _) = issue_live_subs(&core, &url, &hex, false).await;
        let _ = core.client.unsubscribe(&sub_id).await;

        let mut bus = core.bus().subscribe();
        super::super::supervisor::note_subscription_closed(
            &core.processor,
            &core.repair,
            &endpoint(&url, &sub_id),
            ClosedKind::Dropped,
            ClosedKind::Dropped,
        );
        {
            let _lifecycle = core.lifecycle.lock().await;
            core.repair_plane().reissue(&endpoint(&url, &sub_id)).await;
        }
        assert!(
            held_reqs(&core.client, &core.router)
                .await
                .contains_key(&sub_id),
            "precondition: the repair really did re-issue the REQ"
        );

        // The bus must carry exactly RelayError then Connected, in that order.
        let mut seen: Vec<SyncStatusReason> = Vec::new();
        while let Ok(Ok(LiveSyncEvent::Status { reason })) =
            tokio::time::timeout(Duration::from_millis(200), bus.recv()).await
        {
            seen.push(reason);
        }
        assert_eq!(
            seen,
            vec![SyncStatusReason::RelayError, SyncStatusReason::Connected],
            "a lost REQ must report the loss AND, once it is live again, exactly one recovery"
        );

        // Now a re-issue that cannot succeed: the active session names a relay
        // that was never added to the pool, so the subscribe fails at the pool
        // level (relay not found) and propagates without retrying.
        let ghost = "wss://127.0.0.1:9/".to_string();
        if let Some(active) = core.active.write().await.as_mut() {
            active.group_subs[0].relays = vec![ghost.clone()];
        }
        let mut bus = core.bus().subscribe();
        {
            let _lifecycle = core.lifecycle.lock().await;
            core.repair_plane()
                .reissue(&endpoint(&ghost, &sub_id))
                .await;
        }
        let mut seen_after: Vec<SyncStatusReason> = Vec::new();
        while let Ok(Ok(LiveSyncEvent::Status { reason })) =
            tokio::time::timeout(Duration::from_millis(200), bus.recv()).await
        {
            seen_after.push(reason);
        }
        assert!(
            !seen_after.contains(&SyncStatusReason::Connected),
            "a failed re-issue must never claim recovery, got {seen_after:?}"
        );
        let _ = core.stop().await;
    }

    /// A single-relay repair must re-seed only the relay it re-subscribed.
    ///
    /// The delivery clock is per `(relay, subscription)`, not per circle. Keyed
    /// per circle, a relay that ends and re-subscribes our REQ every few seconds
    /// would keep the circle's clock permanently fresh — masking genuine silence
    /// on the bucket's OTHER relays, which is the failure the arm exists to find.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_single_relay_re_issue_does_not_refresh_the_other_relays_windows() {
        let _ = crate::relay::allow_ws_loopback_for_test();
        let relay_a = nostr_sdk::local_relay::MockRelay::run().await.unwrap();
        let relay_b = nostr_sdk::local_relay::MockRelay::run().await.unwrap();
        let url_a = relay_a.url().await.to_string();
        let url_b = relay_b.url().await.to_string();
        let (core, _dir) = build_core();
        let hex = "ee".repeat(32);
        let sub_id = SubscriptionId::new("test_group_0");

        for url in [&url_a, &url_b] {
            let _ = core.client.add_relay(url.as_str()).await;
        }
        core.client.connect().and_wait(Duration::from_secs(5)).await;
        let now = i64::try_from(nostr::prelude::Timestamp::now().as_secs()).unwrap();
        let relays = vec![url_a.clone(), url_b.clone()];
        core.ctx()
            .issue_group(
                &relays,
                &sub_id,
                std::slice::from_ref(&hex),
                SubscribePhase::Initial,
                now,
            )
            .await
            .expect("the bucket REQ must be accepted");
        *core.active.write().await = Some(ActiveSession {
            group_subs: vec![LiveGroupSub {
                sub_id: sub_id.clone(),
                relays,
                group_ids_hex: HashSet::from([hex.clone()]),
            }],
            inbox_relays: Vec::new(),
            inbox_sub_id: SubscriptionId::new("test_inbox_0"),
        });

        // Both endpoints have gone quiet.
        let window = delivery_silence_window_secs();
        for url in [&url_a, &url_b] {
            core.processor
                .open_delivery_window(&endpoint(url, &sub_id), now - window);
        }
        assert_eq!(core.relay_health().await.subscriptions_silent, 2);

        // Relay A alone ends and repairs its REQ.
        {
            let _lifecycle = core.lifecycle.lock().await;
            core.repair_plane()
                .reissue(&endpoint(&url_a, &sub_id))
                .await;
        }

        let after = core.relay_health().await;
        assert_eq!(
            after.subscriptions_silent, 1,
            "only relay A's window may be re-seeded; relay B is still silent and must stay countable"
        );
        assert!(
            core.processor
                .last_delivery_secs(&endpoint(&url_b, &sub_id))
                .is_some_and(|at| delivery_is_silent(at, now, window)),
            "relay B's silence must survive relay A's repair"
        );
        let _ = core.stop().await;
    }

    /// `stop` must join EVERY supervisor task, the repair task included, even
    /// with a repair outstanding.
    ///
    /// This is the C1-orphan regression pin. `stop`'s `TimedOut` is not a
    /// cosmetic outcome: the FFI reinstalls a timed-out core into the process
    /// -global `SESSION`, which keeps `Arc<CircleManager>` — and with it the
    /// Rule-14 `LiveSessionGuard` — held by a static no Dart handle in any
    /// isolate references, leaving an MLS database no isolate can reopen for the
    /// life of the process. Adding a task that `stop` cannot join is therefore
    /// how this unit would have re-created the exact failure the analysis ranks
    /// first.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn stop_drains_every_supervisor_task_including_a_pending_repair() {
        let (core, _relay, _dir, url) = started_core_with(&["dd".repeat(32).as_str()]).await;
        keep_rows(&core, &[0xdd]);
        let sub_id = SubscriptionId::new(core.live_group_subs_for_test().await[0].0.clone());

        core.repair
            .note_closed(&endpoint(&url, &sub_id), ClosedKind::Dropped);

        let outcome = tokio::time::timeout(Duration::from_secs(20), core.stop())
            .await
            .expect("stop must not hang with a repair outstanding");
        assert_eq!(
            outcome,
            StopOutcome::Drained,
            "every supervisor task — receiver, worker, repair and monitor — must be joined by stop; a TimedOut here is the orphaned Rule-14 guard"
        );
    }

    /// A repair waiting for the lifecycle lock must still be joinable.
    ///
    /// `stop` holds that lock across its OWN `join_tasks`, so a repair task that
    /// waited for it unconditionally could not be joined while `stop` held it —
    /// `stop` would report `TimedOut`, which is precisely the orphaned Rule-14
    /// `LiveSessionGuard` (an MLS database no isolate can reopen for the life of
    /// the process). The repair task therefore acquires the lock with `cancel`
    /// as an escape hatch, and this pins that.
    ///
    /// Deterministic and discriminating: we HOLD the lock for the whole test and
    /// never release it, and only raise cancel once the task has demonstrably
    /// taken its key off the queue — after which its sole remaining step is the
    /// lock we are holding. Without the escape hatch it parks there forever and
    /// this test times out.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_repair_waiting_for_the_lifecycle_lock_still_exits_on_cancel() {
        let (core, _dir) = build_core();
        let (cancel_tx, cancel_rx) = watch::channel(false);
        let task = tokio::spawn(run_repair(core.repair_plane(), cancel_rx));

        let held = core.lifecycle.lock().await;
        assert_eq!(
            core.repair.pending_len(),
            0,
            "precondition: the queue starts empty"
        );
        core.repair.note_closed(
            &RepairKey {
                relay_url: RelayUrl::parse("wss://relay.example").unwrap(),
                sub_id: SubscriptionId::new("s_group_0"),
            },
            ClosedKind::Dropped,
        );
        // `note_closed` set the count to 1 synchronously in THIS task, and the
        // only thing that lowers it is the repair task's `take_due`. So
        // observing 0 here proves the task has dequeued the key and its sole
        // remaining step is the lock we hold — whether or not it got there
        // before this loop's first read. (Asserting `== 1` first would be the
        // race: the task is free to dequeue the instant `note_closed` returns.)
        while core.repair.pending_len() != 0 {
            tokio::task::yield_now().await;
        }

        cancel_tx.send_replace(true);
        tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .expect(
                "a repair waiting for the lifecycle lock must still exit on cancel; \
                 parking there unconditionally is what makes stop report TimedOut \
                 and orphan the Rule-14 guard",
            )
            .expect("the repair task must join cleanly");
        drop(held);
    }

    #[tokio::test]
    async fn a_wedged_receive_plane_reports_the_session_as_not_running() {
        // `is_running` is what the Dart self-heal restarts on, so a dead ingest
        // worker must flip it — otherwise the engine reports itself healthy
        // forever while ingesting nothing.
        let (core, _dir) = build_core();
        assert!(core.is_running());
        core.wedged.store(true, Ordering::Release);
        assert!(
            !core.is_running(),
            "a dead worker must not read as a live session"
        );
        // ...and a health tick over a dead plane is a no-op, not a repair: the
        // caller has to rebuild the session, which a re-anchor cannot do.
        assert_eq!(
            core.maintain_subscription_health(Claim::Foreground)
                .await
                .unwrap()
                .action,
            HealthAction::EngineOff
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn stop_on_a_fresh_engine_returns_promptly() {
        let (core, _dir) = build_core();
        let outcome = tokio::time::timeout(Duration::from_secs(2), core.stop())
            .await
            .expect("stop on a never-started engine must return promptly");
        assert_eq!(
            outcome,
            StopOutcome::NotStarted,
            "a core that never spawned a supervisor task must report NotStarted, \
             not a Drained/TimedOut join it never performed"
        );
    }

    // DELETED-WITH-SUBJECT: `stop_drains_an_in_flight_converge_task` and
    // `stop_drain_is_bounded_when_a_task_wedges` drove the `converge_inflight`
    // counter that `stop` used to drain. The engine owns convergence internally
    // now, so `LiveSyncCore` no longer spawns a detached converge task and the
    // counter + its `STOP_DRAIN_TIMEOUT_SECS` drain are deleted (`stop_inner`:
    // "no detached converge task to drain"). The surviving teardown-promptness
    // invariant is covered by `stop_on_a_fresh_engine_returns_promptly` (stop
    // returns promptly) and the `bounded_*` tests (a wedged pool op is bounded
    // into a clean Timeout, never a hang).

    // DELETED-WITH-SUBJECT: `stop_interrupts_a_converge_stuck_in_its_settle_window`
    // exercised `autocommit::settle_wait` — the hand-rolled interruptible
    // settle-window sleep of the deleted settle/converge/autocommit layer (plan
    // §5.4). The engine owns convergence now (`advance_convergence`), so there is
    // no Haven-parked settle window to interrupt. The surviving teardown-promptness
    // invariant — `stop` drains an in-flight converge and is bounded on a wedged
    // one — is covered by `stop_drains_an_in_flight_converge_task` and
    // `stop_drain_is_bounded_when_a_task_wedges` above.

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn subscribe_bucket_bails_immediately_when_shutting_down() {
        // Interruptibility of the "un-bounded subscribe": once `stop` raises the
        // shutdown flag, an in-flight `subscribe_bucket` (a lifecycle-lock holder's
        // relay op) must abandon its attempt AND its retries instantly and fail
        // closed as NoSession — so the holder releases the lifecycle lock and stop
        // proceeds, and so it never subscribes onto a pool stop is about to empty.
        // With shutdown set it returns before ever touching the client, so no relay
        // or connection is needed and there is NO SUBSCRIBE_RETRY_WAIT accrual.
        let (core, _dir) = build_core();
        core.shutdown_for_test().store(true, Ordering::Release);
        let start = std::time::Instant::now();
        let r = core
            .subscribe_bucket(
                vec!["wss://relay.example".to_string()],
                SubscriptionId::new("interrupted"),
                Filter::new().kind(nostr::prelude::Kind::Custom(445)),
            )
            .await;
        assert!(
            matches!(r, Err(LiveSyncError::NoSession)),
            "a subscribe under an active shutdown must fail closed as NoSession: {r:?}"
        );
        assert!(
            start.elapsed() < Duration::from_secs(1),
            "no retry waits when shutting down; took {:?}",
            start.elapsed()
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn stop_raises_shutdown_before_taking_the_lifecycle_lock() {
        // The teardown-promptness fix relies on `stop` making the shutdown flag
        // observable BEFORE it contends for the lifecycle lock, so a lock-HOLDER
        // (an in-flight start/subscribe) sees it at its interruption points and
        // bails, releasing the lock promptly instead of making `stop` wait out the
        // holder's full relay round-trip. Prove the ordering DIRECTLY without
        // racing a real holder: hold the lifecycle lock ourselves (standing in for
        // a mid-flight holder), spawn `stop`, and assert the flag is ALREADY raised
        // while `stop` is still parked on the lock we hold. Under the OLD ordering
        // (flag set only inside `stop_inner`, AFTER acquiring the lock) the flag
        // would still be false here and this test would fail — so it is not vacuous.
        let (core, _dir) = build_core();
        let core = Arc::new(core);
        assert!(core.is_running(), "fresh core is running");

        // Hold the lifecycle lock: `stop` cannot enter `stop_inner` until we drop it.
        let held = core.lifecycle.lock().await;
        let stop_core = Arc::clone(&core);
        let stopping = tokio::spawn(async move { stop_core.stop().await });

        // `stop` stores the flag synchronously before its first await (the lock
        // acquire), so it becomes observable promptly even while `stop` is parked.
        // Poll (bounded) rather than assume a precise scheduling instant.
        let mut flag_seen_while_locked = false;
        for _ in 0..200 {
            if !core.is_running() {
                flag_seen_while_locked = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(
            flag_seen_while_locked,
            "stop must raise the shutdown flag BEFORE acquiring the lifecycle lock"
        );
        assert!(
            !stopping.is_finished(),
            "stop must still be parked on the lifecycle lock we are holding"
        );

        // Release the lock → `stop` proceeds through `stop_inner` and completes.
        drop(held);
        let outcome = tokio::time::timeout(Duration::from_secs(10), stopping)
            .await
            .expect("stop must complete once the lifecycle lock is released")
            .expect("stop task must not panic");
        assert_eq!(
            outcome,
            StopOutcome::NotStarted,
            "this core was never started, so the released stop has no task to join"
        );
        assert!(!core.is_running(), "stop completed with the flag raised");
    }

    #[test]
    fn new_local_is_running_and_exposes_a_subscribable_bus() {
        let (core, _dir) = build_core();
        assert!(core.is_running());
        // The bus is subscribable before any start.
        let _rx = core.bus().subscribe();
        // An unseeded circle still yields a well-defined (floored) since.
        let since = core.bucket_since(&["aa".to_string()], SubscribePhase::Initial, 1_000_000);
        assert_eq!(since, 0, "unseeded circle → since floored at 0");
    }

    #[test]
    fn two_engines_for_the_same_pubkey_get_distinct_salts() {
        // Distinct ephemeral salts → distinct sub-ids across sessions (PSI-2).
        let (a, _da) = build_core();
        let (b, _db) = build_core();
        assert_ne!(*a.salt, *b.salt);
    }

    #[test]
    fn bucket_since_takes_the_minimum_across_circles() {
        let (core, _dir) = build_core();
        let now = 10_000_000_i64;
        // Seed two circles to different cursors; the bucket since must track the
        // SMALLER (earlier) one so neither circle's events are skipped.
        let early_hex = "aa00";
        let late_hex = "bb11";
        core.circle
            .seed_sync_cursor_if_unset(&group_cursor_stream(early_hex), 1_000_000)
            .unwrap();
        core.circle
            .seed_sync_cursor_if_unset(&group_cursor_stream(late_hex), 5_000_000)
            .unwrap();
        let since = core.bucket_since(
            &[early_hex.to_string(), late_hex.to_string()],
            SubscribePhase::Initial,
            now,
        );
        // The earlier cursor (1_000_000 ms = 1000 s) minus the 10s initial buffer.
        assert_eq!(since, 1000 - 10);
    }

    #[test]
    fn resume_after_a_stopped_session_errors_with_no_session() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let (core, _dir) = build_core();
            // Never started, so the arrange-stop must report NotStarted. Pinning
            // it keeps this a stopped-session test: if the stop silently became
            // a TimedOut (tasks still live) the "stopped" premise would be false.
            assert_eq!(core.stop().await, StopOutcome::NotStarted);
            assert!(!core.is_running());
            let result = core.resume_after_background(Claim::Foreground).await;
            assert!(
                matches!(result, Err(LiveSyncError::NoSession)),
                "resume on a stopped session must fail closed, not re-open it"
            );
        });
    }

    #[test]
    fn relay_health_of_a_fresh_engine_reports_no_relays() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let (core, _dir) = build_core();
            // A never-started engine has an empty pool: nothing connected,
            // nothing dropped.
            let snapshot = core.relay_health().await;
            assert_eq!(snapshot.total, 0);
            assert_eq!(snapshot.disconnected, 0);
        });
    }

    #[test]
    fn subscription_health_on_a_running_engine_with_no_drops_is_healthy() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let (core, _dir) = build_core();
            assert!(core.is_running());
            // Empty pool ⇒ zero disconnected ⇒ Healthy, no re-anchor attempted
            // (a re-anchor would call `resume_after_background`, which here would
            // succeed as a no-op, but the decision must be Healthy).
            let outcome = core
                .maintain_subscription_health(Claim::Foreground)
                .await
                .unwrap();
            assert_eq!(outcome.action, HealthAction::Healthy);
            assert_eq!(outcome.relays_total, 0);
            assert_eq!(outcome.relays_disconnected, 0);
            // No session started ⇒ nothing expected, nothing live, nothing
            // silent. The counters must not report a shortfall out of an absent
            // session model, or the consumer would read "REQs are missing".
            assert_eq!(outcome.subscriptions_expected, 0);
            assert_eq!(outcome.subscriptions_live, 0);
            assert_eq!(outcome.subscriptions_silent, 0);
        });
    }

    #[test]
    fn subscription_health_on_a_stopped_engine_is_engine_off() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let (core, _dir) = build_core();
            assert_eq!(core.stop().await, StopOutcome::NotStarted);
            assert!(!core.is_running());
            let outcome = core
                .maintain_subscription_health(Claim::Foreground)
                .await
                .unwrap();
            assert_eq!(
                outcome.action,
                HealthAction::EngineOff,
                "a stopped session must no-op, never touch relays"
            );
            assert_eq!(outcome.relays_total, 0);
            assert_eq!(outcome.relays_disconnected, 0);
        });
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn add_relay_populates_the_pool_for_a_loopback_ws_url() {
        // Root-cause pin: `Client::add_relay` on the engine client is NOT the
        // failure. Both e2e-lane URL forms — iOS `ws://localhost:7777` and
        // Android `ws://10.0.2.2:7777` — parse, pass the WSS loopback gate, and
        // land in the pool. So a relay missing from the pool at subscribe time
        // (relay not found) is NEVER a localhost-rejection at add time; it is an
        // emptied pool (a lifecycle race), which the lifecycle lock now closes.
        let _ = crate::relay::allow_ws_loopback_for_test();
        for url in [
            "ws://localhost:7777",
            "ws://10.0.2.2:7777",
            "wss://relay.example",
        ] {
            assert!(engine_relay_allowed(url), "gate must allow {url}");
            let client = build_engine_client();
            let added = client.add_relay(url).await;
            assert!(added.is_ok(), "add_relay({url}) must not error: {added:?}");
            assert_eq!(
                client.relays().await.len(),
                1,
                "add_relay({url}) must populate the engine pool"
            );
        }
    }

    /// The publish pool's power options must never be copied onto this one.
    ///
    /// `relay::manager::publish_relay_options` turns the keepalive off because
    /// that pool connects, sends, collects the `OK`s and holds no subscription:
    /// a ping there wakes the radio for a socket nothing is listening on. The
    /// engine pool is the opposite — a standing REQ is its whole purpose and
    /// its socket carries no other traffic, so the ping is the only thing that
    /// notices a NAT box silently dropping that REQ before the 15-minute health
    /// tick. "Make both pools consistent" is therefore a receive blackout, and
    /// this is its runtime half (the static half is
    /// `scripts/ci/check_engine_client_options.sh`).
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn engine_pool_keeps_ping_while_subscribed() {
        use nostr_sdk::local_relay::LocalRelay;

        let _ = crate::relay::allow_ws_loopback_for_test();
        let server = LocalRelay::new();
        server.run().await.expect("local relay runs");
        let url = server.url().await.to_string();

        let (core, _dir) = build_core();
        keep_rows(&core, &[0xab]);
        core.start(
            &[CircleSpec {
                group_id_hex: "ab".repeat(32),
                relays: vec![url.clone()],
            }],
            &[],
        )
        .await
        .expect("the engine must start against a live local relay");

        let relay = core
            .client
            .relay(url.as_str())
            .await
            .ok()
            .flatten()
            .expect("the started engine registered its circle relay");

        // Anti-vacuity first: the keepalive is only load-bearing because this
        // socket is holding a REQ open, so a start that subscribed to nothing
        // must not be able to satisfy the flag assertion below.
        assert!(
            !relay.subscriptions().await.is_empty(),
            "the engine must be holding a standing REQ on this relay"
        );
        // The pool keeps no getter for it: its options' rendering is the read.
        assert!(
            format!("{:?}", relay.opts()).contains("ping: true"),
            "the engine pool must keep its keepalive: registering these relays \
             the publish pool's way (pool().add_relay(url, publish_relay_options())) \
             strips PING, and a dropped standing REQ then stays silently dead \
             until the 15-minute health tick",
        );

        let _ = core.stop().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_shutdown_engine_client_subscribe_finds_no_relay() {
        // Documents the mechanism the fix guards against: `client.shutdown()`
        // shuts down and drops every relay of the pool, so any subsequent
        // subscribe fails: the relay it names is not found. This is WHY `start`
        // must fail closed (NoSession) rather than reach a subscribe on a
        // shut-down client.
        let _ = crate::relay::allow_ws_loopback_for_test();
        let client = build_engine_client();
        let _ = client.add_relay("ws://localhost:7777").await;
        assert_eq!(client.relays().await.len(), 1);
        client.shutdown().await;
        assert_eq!(client.relays().await.len(), 0, "shutdown clears the pool");
        let sub = client
            .subscribe(ReqTarget::manual([(
                "ws://localhost:7777",
                vec![Filter::new().kind(nostr::prelude::Kind::Custom(445))],
            )]))
            .with_id(SubscriptionId::new("regress"))
            .await;
        assert_eq!(
            sub.expect_err("subscribe on an empty pool must error")
                .kind(),
            nostr_sdk::prelude::ErrorKind::NotFound,
            "the emptied pool did not answer that the relay is not found"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn separate_engine_clients_have_isolated_pools() {
        // Rules out the shared-pool hypothesis: `start_session` does
        // `previous.stop()` (shuts the PRIOR core's client down) right before the
        // new core subscribes. If pools were shared, that would empty the new
        // core's pool → relay not found. They are not: shutting one client down leaves
        // the other's pool intact, so the emptied-pool must come from stopping
        // the SAME core mid-start (the race the lifecycle lock closes).
        let _ = crate::relay::allow_ws_loopback_for_test();
        let client_a = build_engine_client();
        let client_b = build_engine_client();
        let _ = client_a.add_relay("ws://localhost:7777").await;
        client_b.shutdown().await;
        assert_eq!(
            client_a.relays().await.len(),
            1,
            "shutting down client B must not empty client A's pool"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn start_on_an_already_stopped_core_fails_closed_not_no_relays() {
        // REGRESSION (iOS live-sync start): a core whose `Client` was already shut
        // down must NOT reach a subscribe (which would return the opaque pool
        // "no relays"). The lifecycle shutdown-guard fails it closed as NoSession
        // with a loopback relay that WOULD otherwise pass the WSS gate and be
        // added — proving the guard, not the gate, is what stops it.
        let _ = crate::relay::allow_ws_loopback_for_test();
        let (core, _dir) = build_core();
        keep_rows(&core, &[0xab]);
        // Never started ⇒ NotStarted; the flag + client shutdown are what the
        // rest of the test exercises.
        assert_eq!(core.stop().await, StopOutcome::NotStarted);
        let result = core
            .start(
                &[CircleSpec {
                    group_id_hex: "ab".repeat(32),
                    relays: vec!["ws://localhost:7777".to_string()],
                }],
                &[],
            )
            .await;
        assert!(
            matches!(result, Err(LiveSyncError::NoSession)),
            "a stopped core's start must fail closed as NoSession, not 'no relays': {result:?}"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn concurrent_stop_during_start_never_yields_no_relays() {
        // REGRESSION for the exact iOS symptom: a `stop` requested while `start`
        // is in flight on the SAME core must NOT empty the pool between `start`'s
        // add_relay and its subscribe (which failed it: the relay was not
        // found). The lifecycle lock serializes them, so `start` either
        // completes fully (Ok, against the live MockRelay) or — if `stop` won the
        // lock first — fails closed as NoSession. Never "relay not found".
        //
        // Runs many rounds so any residual interleaving window would be hit.
        let _ = crate::relay::allow_ws_loopback_for_test();
        let relay = nostr_sdk::local_relay::MockRelay::run()
            .await
            .expect("mock relay starts");
        let url = relay.url().await.to_string();
        for _ in 0..12 {
            let (core, _dir) = build_core();
            keep_rows(&core, &[0xcd]);
            let core = Arc::new(core);
            let circles = vec![CircleSpec {
                group_id_hex: "cd".repeat(32),
                relays: vec![url.clone()],
            }];
            let start_core = Arc::clone(&core);
            let start = tokio::spawn(async move { start_core.start(&circles, &[]).await });
            // Request a stop on the same core concurrently with the in-flight start.
            // The outcome is racy BY DESIGN here — whether there is a supervisor
            // task to join depends on which side won the lifecycle lock, which is
            // the very race under test — so it is the one place it must not be
            // asserted. The drain itself is pinned by `join_tasks_*` above.
            let _ = core.stop().await;
            let started = tokio::time::timeout(Duration::from_secs(10), start)
                .await
                .expect("start must not hang")
                .expect("start task must not panic");
            match started {
                // Either start won the lock and completed against the live
                // relay, or stop won it first and start failed closed. Any
                // OTHER error — notably the pool's opaque "no relays" — is the
                // regression.
                Ok(()) | Err(LiveSyncError::NoSession) => {}
                Err(other) => panic!(
                    "concurrent stop must never surface as a pool 'no relays' error: {other:?}"
                ),
            }
        }
    }

    #[test]
    fn engine_relay_allowed_gates_plaintext_ws() {
        // wss:// is always allowed; a non-loopback ws:// is never allowed
        // (the loopback opt-in only relaxes loopback hosts, which this isn't).
        assert!(engine_relay_allowed("wss://relay.example"));
        assert!(engine_relay_allowed("WSS://Relay.Example"));
        assert!(!engine_relay_allowed("ws://malicious.example"));
    }

    /// Every spelling MDK's routing component admits for a plaintext relay
    /// (`cgka-traits` `app_components/routing.rs:132-135` judges the parsed
    /// scheme), as another client's admin may write it.
    const PLAINTEXT_SPELLINGS: [&str; 4] = [
        "WS://malicious.example",
        "wS://malicious.example",
        "ws:malicious.example",
        " ws://malicious.example",
    ];

    #[test]
    fn the_engine_gate_refuses_a_plaintext_relay_however_its_scheme_is_spelled() {
        for spelling in PLAINTEXT_SPELLINGS {
            assert!(
                !engine_relay_allowed(spelling),
                "the engine gate admitted a relay that parses to plaintext ws",
            );
        }
    }

    /// Through the real start: a circle whose routing entry is a plaintext
    /// relay under another spelling is refused with the same typed error as
    /// `ws://`, and the engine client is never given the relay — so the
    /// standing subscription that names the circle is never opened in the clear.
    #[tokio::test]
    async fn start_never_dials_a_plaintext_relay_however_its_scheme_is_spelled() {
        for spelling in PLAINTEXT_SPELLINGS {
            let (core, _dir) = build_core();
            keep_rows(&core, &[0xab]);
            let result = core
                .start(
                    &[CircleSpec {
                        group_id_hex: "ab".repeat(32),
                        relays: vec![spelling.to_string()],
                    }],
                    &[],
                )
                .await;
            assert!(
                matches!(result, Err(LiveSyncError::Relay(_))),
                "the start did not refuse a plaintext relay as it refuses ws://",
            );
            assert!(
                core.client.relays().await.is_empty(),
                "the engine client was handed a plaintext relay to dial",
            );
        }
    }

    /// The refusal names no relay, not even in the payload nothing renders:
    /// "redacted" means absent (Security Rule 15).
    #[tokio::test]
    async fn a_refused_relay_is_absent_from_the_refusal() {
        const REFUSED: &str = "ws://canary7f3a.example";
        let spec = || CircleSpec {
            group_id_hex: "ab".repeat(32),
            relays: vec![REFUSED.to_string()],
        };
        let names_it = |result: LiveSyncResult<()>| matches!(result, Err(LiveSyncError::Relay(text)) if text.contains("canary7f3a"));

        let (core, _dir) = build_core();
        keep_rows(&core, &[0xab]);
        let started = core.start(&[spec()], &[]).await;
        assert!(started.is_err(), "premise: the start refuses the relay");
        assert!(!names_it(started), "the start's refusal carries the relay");

        let (core, _dir) = build_core();
        core.start(&[], &[]).await.expect("an empty session starts");
        let subscribed = core.subscribe_circle(&spec()).await;
        assert!(subscribed.is_err(), "premise: the subscribe refuses it");
        assert!(
            !names_it(subscribed),
            "the subscribe's refusal carries the relay",
        );
    }

    #[test]
    fn start_rejects_a_plaintext_ws_relay() {
        // The WSS-only gate (H1) must fail `start` closed on a plaintext ws://
        // relay before any connection is attempted — a non-loopback host is
        // rejected regardless of the loopback opt-in's state.
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let (core, _dir) = build_core();
            let result = core
                .start(
                    &[CircleSpec {
                        group_id_hex: "ab".repeat(32),
                        relays: vec!["ws://malicious.example".to_string()],
                    }],
                    &[],
                )
                .await;
            assert!(
                result.is_err(),
                "plaintext ws:// must be rejected by the engine WSS gate"
            );
            assert!(
                core.is_running(),
                "a pre-connect rejection leaves the engine un-started"
            );
        });
    }

    // ===================== Incremental subscribe/unsubscribe =====================

    /// Starts a live session over `hexes` (each on the SAME shared `MockRelay`), so
    /// the delta-op tests run against a real connected relay. Returns the started
    /// core (Arc, for the concurrent-stop test), the relay + tempdir (kept alive),
    /// and the relay url (to add more circles).
    async fn started_core_with(
        hexes: &[&str],
    ) -> (
        Arc<LiveSyncCore>,
        nostr_sdk::local_relay::MockRelay,
        TempDir,
        String,
    ) {
        let _ = crate::relay::allow_ws_loopback_for_test();
        let relay = nostr_sdk::local_relay::MockRelay::run()
            .await
            .expect("mock relay starts");
        let url = relay.url().await.to_string();
        let (core, dir) = build_core();
        let core = Arc::new(core);
        for hex in hexes {
            core.circle.keep_circle_row_for_test(
                <[u8; 32]>::try_from(hex::decode(hex).expect("a hex id")).expect("32 bytes"),
            );
        }
        let circles: Vec<CircleSpec> = hexes
            .iter()
            .map(|h| CircleSpec {
                group_id_hex: (*h).to_string(),
                relays: vec![url.clone()],
            })
            .collect();
        core.start(&circles, &[]).await.expect("session starts");
        (core, relay, dir, url)
    }

    /// Waits (bounded) for the next routed-event marker on the bus.
    ///
    /// The marker is the `#[cfg(test)]` panic seam inside `process_group_event`,
    /// which `run_worker` isolates and reports as `Status { Unprocessable }`.
    /// Reaching it requires the worker to have ROUTED the event to a specific
    /// `#h`, which makes it the one per-event delivery oracle that survives both
    /// the engine's `Ok(Stale)` classification of undecryptable input and the
    /// removal of the per-event cursor advance.
    async fn await_routed(
        bus: &mut tokio::sync::broadcast::Receiver<crate::relay::live_sync::LiveSyncEvent>,
    ) -> bool {
        use crate::relay::live_sync::{LiveSyncEvent, SyncStatusReason};
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while tokio::time::Instant::now() < deadline {
            match tokio::time::timeout(Duration::from_secs(1), bus.recv()).await {
                Ok(Ok(LiveSyncEvent::Status {
                    reason: SyncStatusReason::Unprocessable,
                })) => return true,
                Ok(Ok(_)) | Err(_) => {}
                Ok(Err(_)) => return false,
            }
        }
        false
    }

    /// Waits (bounded) until `hex`'s start-generation EOSE anchor has been
    /// consumed, i.e. its cursor has moved off the cold-start seed.
    ///
    /// The live plane advances a cursor ONLY on a relay's end-of-stored-events
    /// (see `live_sync::anchor`), which lands asynchronously some time after
    /// `start` returns. Any test that snapshots a cursor has to settle that
    /// first, or it races an advance it did not cause and blames the next
    /// operation for it. Returns the settled value.
    async fn settle_eose_anchor(core: &LiveSyncCore, hex: &str) -> Option<i64> {
        let key = group_cursor_stream(hex);
        let read = || core.circle.read_sync_cursor(&key).ok().flatten();
        // The cold seed is `now − 24h`; the EOSE anchor is `now`, so "moved off
        // the seed" is an unambiguous, engine-independent signal.
        let floor = i64::try_from(nostr::prelude::Timestamp::now().as_secs())
            .unwrap_or(i64::MAX)
            .saturating_sub(SEED_LOOKBACK_SECS / 2)
            .saturating_mul(1000);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            let current = read();
            if current.is_some_and(|ms| ms >= floor) || tokio::time::Instant::now() >= deadline {
                return current;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    /// Waits (bounded) until `cond` holds, polling on a short interval.
    ///
    /// The interval is a POLL, never a proxy for a duration: the outcome is
    /// decided by `cond` alone, so a slow machine only makes the wait longer and
    /// can never flip the verdict. Returns whether it held.
    async fn poll_until(cond: impl FnMut() -> bool) -> bool {
        poll_until_within(Duration::from_secs(10), cond).await
    }

    /// [`poll_until`] for a condition that has to be awaited (a pool read).
    async fn poll_until_async<F>(mut cond: impl FnMut() -> F) -> bool
    where
        F: std::future::Future<Output = bool>,
    {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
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

    /// [`poll_until`] with an explicit budget, for the tests that assert a
    /// condition NEVER holds and therefore always pay the whole wait.
    async fn poll_until_within(budget: Duration, mut cond: impl FnMut() -> bool) -> bool {
        let deadline = tokio::time::Instant::now() + budget;
        loop {
            if cond() {
                return true;
            }
            if tokio::time::Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn subscribe_circle_does_not_re_anchor_existing_bucket_since() {
        // THE regression: adding a circle must NOT fold into an existing bucket
        // (which would collapse the bucket's shared `since` to the new circle's
        // cold seed). B is a SEPARATE singleton; A's entry is byte-identical, so
        // A's REQ was never re-issued and its `since` never recomputed.
        let a = "aa".repeat(32);
        let b = "bb".repeat(32);
        let (core, _relay, _dir, url) = started_core_with(&[&a]).await;
        keep_rows(&core, &[0xaa, 0xbb]);

        let before = core.live_group_subs_for_test().await;
        assert_eq!(before.len(), 1);
        let a_sub_id = before[0].0.clone();
        assert_eq!(before[0].2, vec![a.clone()]);

        core.subscribe_circle(&CircleSpec {
            group_id_hex: b.clone(),
            relays: vec![url],
        })
        .await
        .expect("subscribe_circle B");

        let after = core.live_group_subs_for_test().await;
        assert_eq!(
            after.len(),
            2,
            "B is a SEPARATE singleton, never folded into A's bucket"
        );
        let a_entry = after
            .iter()
            .find(|e| e.2 == vec![a.clone()])
            .expect("A entry present");
        assert_eq!(a_entry.0, a_sub_id, "A's sub_id unchanged (no re-anchor)");
        let b_entry = after
            .iter()
            .find(|e| e.2 == vec![b.clone()])
            .expect("B entry present");
        assert_ne!(
            b_entry.0, a_sub_id,
            "B gets its OWN sub_id — a separate REQ with its own since"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn subscribe_circle_is_idempotent_for_an_already_subscribed_circle() {
        let a = "aa".repeat(32);
        let (core, _relay, _dir, url) = started_core_with(&[&a]).await;
        core.subscribe_circle(&CircleSpec {
            group_id_hex: a.clone(),
            relays: vec![url],
        })
        .await
        .expect("idempotent re-subscribe is Ok");
        let subs = core.live_group_subs_for_test().await;
        assert_eq!(
            subs.len(),
            1,
            "no duplicate entry for an already-subscribed circle"
        );
        assert_eq!(subs[0].2, vec![a]);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn subscribe_circle_seeds_only_its_own_cursor() {
        let a = "aa".repeat(32);
        let b = "bb".repeat(32);
        let (core, _relay, _dir, url) = started_core_with(&[&a]).await;
        // Settle A's own start-generation EOSE anchor first, so the comparison
        // below measures what subscribing B did and not an advance already in
        // flight when the session started.
        let a_cursor_before = settle_eose_anchor(&core, &a).await;
        assert!(
            a_cursor_before.is_some(),
            "precondition: A's start generation must have anchored, else the \
             equality below would hold vacuously"
        );
        core.subscribe_circle(&CircleSpec {
            group_id_hex: b.clone(),
            relays: vec![url],
        })
        .await
        .expect("subscribe B");
        let a_cursor_after = core
            .circle
            .read_sync_cursor(&group_cursor_stream(&a))
            .unwrap();
        assert_eq!(
            a_cursor_before, a_cursor_after,
            "subscribing B must not touch A's cursor"
        );
        assert!(
            core.circle
                .read_sync_cursor(&group_cursor_stream(&b))
                .unwrap()
                .is_some(),
            "B's OWN cursor is seeded"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn unsubscribe_circle_of_a_singleton_closes_only_that_sub() {
        let a = "aa".repeat(32);
        let b = "bb".repeat(32);
        let (core, _relay, _dir, url) = started_core_with(&[&a]).await;
        keep_rows(&core, &[0xaa, 0xbb]);
        core.subscribe_circle(&CircleSpec {
            group_id_hex: b.clone(),
            relays: vec![url],
        })
        .await
        .unwrap();
        assert_eq!(core.live_group_subs_for_test().await.len(), 2);

        core.unsubscribe_circle(&b).await.expect("unsubscribe B");
        let subs = core.live_group_subs_for_test().await;
        assert_eq!(subs.len(), 1, "only B's singleton removed");
        assert_eq!(subs[0].2, vec![a], "A untouched");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn unsubscribe_circle_of_a_multiplexed_member_re_issues_remaining() {
        // A and B share the SAME relay set → one multiplexed bucket at start.
        let a = "aa".repeat(32);
        let b = "bb".repeat(32);
        let (core, _relay, _dir, _url) = started_core_with(&[&a, &b]).await;

        let before = core.live_group_subs_for_test().await;
        assert_eq!(before.len(), 1, "A and B collapse to one bucket");
        assert_eq!(before[0].2, vec![a.clone(), b.clone()]);
        let bucket_sub_id = before[0].0.clone();

        core.unsubscribe_circle(&a)
            .await
            .expect("remove A from the bucket");
        let after = core.live_group_subs_for_test().await;
        assert_eq!(
            after.len(),
            1,
            "the bucket persists for the remaining circle"
        );
        assert_eq!(
            after[0].2,
            vec![b],
            "A's #h dropped from the wire, B remains"
        );
        assert_eq!(
            after[0].0, bucket_sub_id,
            "the bucket keeps its subscription; only its REQ goes out anew"
        );
        let bucket_sub_id = SubscriptionId::new(bucket_sub_id);
        assert!(
            held_reqs(&core.client, &core.router)
                .await
                .contains_key(&bucket_sub_id),
            "the pool holds the remaining circle's REQ"
        );
        assert!(
            core.client.subscription(&bucket_sub_id).await.is_empty(),
            "the pool still holds the REQ it replaced"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn unsubscribe_circle_of_the_last_bucket_member_closes_the_sub() {
        let a = "aa".repeat(32);
        let b = "bb".repeat(32);
        let (core, _relay, _dir, _url) = started_core_with(&[&a, &b]).await;
        core.unsubscribe_circle(&a).await.expect("remove A");
        core.unsubscribe_circle(&b)
            .await
            .expect("remove B (last member)");
        assert!(
            core.live_group_subs_for_test().await.is_empty(),
            "the bucket is CLOSEd once its last member leaves"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn unsubscribe_circle_of_an_unknown_circle_is_ok_noop() {
        let a = "aa".repeat(32);
        let (core, _relay, _dir, _url) = started_core_with(&[&a]).await;
        core.unsubscribe_circle(&"ff".repeat(32))
            .await
            .expect("unknown circle is a no-op");
        assert_eq!(core.live_group_subs_for_test().await.len(), 1, "unchanged");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn subscribe_circle_rejects_plaintext_ws() {
        // The WSS gate must fail the WHOLE op closed BEFORE any add_relay; a
        // non-loopback ws:// is rejected regardless of the loopback opt-in.
        let a = "aa".repeat(32);
        let (core, _relay, _dir, _url) = started_core_with(&[&a]).await;
        let result = core
            .subscribe_circle(&CircleSpec {
                group_id_hex: "bb".repeat(32),
                relays: vec!["ws://malicious.example".to_string()],
            })
            .await;
        assert!(result.is_err(), "plaintext ws:// must be rejected");
        assert_eq!(
            core.live_group_subs_for_test().await.len(),
            1,
            "the rejected circle was not added"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn subscribe_circle_on_a_stopped_core_fails_closed_no_session() {
        let (core, _dir) = build_core();
        keep_rows(&core, &[0xaa]);
        assert_eq!(core.stop().await, StopOutcome::NotStarted); // shutdown flag set
        let result = core
            .subscribe_circle(&CircleSpec {
                group_id_hex: "aa".repeat(32),
                relays: vec!["wss://relay.example".to_string()],
            })
            .await;
        assert!(
            matches!(result, Err(LiveSyncError::NoSession)),
            "a stopped core's subscribe must fail closed as NoSession: {result:?}"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn subscribe_circle_on_a_never_started_core_fails_closed_no_session() {
        // No active session (never started) ⇒ fail closed so the caller falls back
        // to a full start (correction #5).
        let (core, _dir) = build_core();
        keep_rows(&core, &[0xaa]);
        let result = core
            .subscribe_circle(&CircleSpec {
                group_id_hex: "aa".repeat(32),
                relays: vec!["wss://relay.example".to_string()],
            })
            .await;
        assert!(matches!(result, Err(LiveSyncError::NoSession)));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn unsubscribe_circle_on_a_stopped_core_is_ok_noop() {
        // A stopped / no-active session has nothing to unsubscribe ⇒ Ok no-op
        // (correction #5), never an error and never a full-restart trigger.
        let (core, _dir) = build_core();
        assert_eq!(core.stop().await, StopOutcome::NotStarted);
        core.unsubscribe_circle(&"aa".repeat(32))
            .await
            .expect("unsubscribe on a stopped core is an Ok no-op");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn concurrent_stop_during_subscribe_circle_never_yields_no_relays() {
        // Mirrors `concurrent_stop_during_start_never_yields_no_relays`: a `stop`
        // racing an in-flight `subscribe_circle` on the SAME core must never empty
        // the pool between its add_relay and its subscribe. The lifecycle lock
        // serializes them, so subscribe either completes (Ok, pool intact) or —
        // if stop won the lock first — fails closed as NoSession. Never "no relays".
        let _ = crate::relay::allow_ws_loopback_for_test();
        let relay = nostr_sdk::local_relay::MockRelay::run()
            .await
            .expect("mock relay starts");
        let url = relay.url().await.to_string();
        let a = "aa".repeat(32);
        let b = "bb".repeat(32);
        for _ in 0..8 {
            let (core, _dir) = build_core();
            keep_rows(&core, &[0xaa, 0xbb]);
            let core = Arc::new(core);
            core.start(
                &[CircleSpec {
                    group_id_hex: a.clone(),
                    relays: vec![url.clone()],
                }],
                &[],
            )
            .await
            .expect("start");

            let sub_core = Arc::clone(&core);
            let (b2, url2) = (b.clone(), url.clone());
            let sub = tokio::spawn(async move {
                sub_core
                    .subscribe_circle(&CircleSpec {
                        group_id_hex: b2,
                        relays: vec![url2],
                    })
                    .await
            });
            // Racy by design, exactly as in
            // `concurrent_stop_during_start_never_yields_no_relays`.
            let _ = core.stop().await;
            let res = tokio::time::timeout(Duration::from_secs(10), sub)
                .await
                .expect("subscribe must not hang")
                .expect("subscribe task must not panic");
            match res {
                // Subscribe won the lock, or stop won it and subscribe failed
                // closed. Anything else — notably "no relays" — is the bug.
                Ok(()) | Err(LiveSyncError::NoSession) => {}
                Err(other) => panic!(
                    "concurrent stop must never surface as a pool 'no relays' error: {other:?}"
                ),
            }
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn subscribe_circle_delivers_new_and_leaves_existing_live() {
        // Lossless-across-an-add: after subscribing B, BOTH the existing circle A
        // and the new circle B reach the processor — proving B is live AND A was
        // not torn down (no receive gap). A publisher independent of the engine
        // sends one kind:445 per circle.
        //
        // RE-EXPRESSED (twice). The pre-Dark-Matter version keyed on
        // `Status { Unprocessable }` from an MDK error path the engine no longer
        // takes (it reports an undecryptable 445 as `Ok(Stale)`), so it moved to
        // "the per-circle cursor advanced". That oracle is now gone too, and for
        // a reason worth stating: a delivered event no longer advances any
        // cursor, because its `created_at` is remotely chosen (see
        // `live_sync::anchor`). Cursor motion in this plane means "a relay sent
        // EOSE", which happens whether or not either circle's event was routed —
        // it would have made this test pass vacuously.
        //
        // So delivery is proven by the ONE side effect that is per-event and
        // engine-independent: the `#[cfg(test)]` panic seam inside
        // `process_group_event`, which the worker isolates and reports as
        // `Status { Unprocessable }`. Reaching it requires the worker to have
        // routed the event to that exact `#h`. The two circles are published
        // SEQUENTIALLY, each awaited, so a missing delivery for A times out on
        // its own await instead of being masked by B's.
        // (Scary panic messages on stderr are expected.)
        use nostr::prelude::{EventBuilder, Kind, Tag};

        let a = "aa".repeat(32);
        let b = "bb".repeat(32);
        let (core, _relay, _dir, url) = started_core_with(&[&a]).await;
        keep_rows(&core, &[0xaa, 0xbb]);
        let mut bus = core.bus().subscribe();

        core.subscribe_circle(&CircleSpec {
            group_id_hex: b.clone(),
            relays: vec![url.clone()],
        })
        .await
        .expect("subscribe B live");

        let publisher = Client::builder().build(); // test witness
        let _ = publisher.add_relay(url.as_str()).await;
        publisher.connect().and_wait(Duration::from_secs(5)).await;
        let event_445 = |h: &str| {
            EventBuilder::new(Kind::Custom(445), "__panic_for_test__")
                .tags(vec![Tag::custom("h", [h.to_string()])])
                .finalize(&Keys::generate())
                .unwrap()
        };

        publisher
            .send_event(&event_445(&a))
            .await
            .expect("publish for A");
        assert!(
            await_routed(&mut bus).await,
            "the existing circle A must keep delivering to the processor after \
             B is added (no receive gap from the delta subscribe)"
        );

        publisher
            .send_event(&event_445(&b))
            .await
            .expect("publish for B");
        assert!(
            await_routed(&mut bus).await,
            "the newly-added circle B must deliver live"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn resume_re_anchors_current_set_including_a_dynamic_add() {
        let a = "aa".repeat(32);
        let b = "bb".repeat(32);
        let (core, _relay, _dir, url) = started_core_with(&[&a]).await;
        keep_rows(&core, &[0xaa, 0xbb]);
        core.subscribe_circle(&CircleSpec {
            group_id_hex: b,
            relays: vec![url],
        })
        .await
        .unwrap();
        let before = core.live_group_subs_for_test().await;
        assert_eq!(before.len(), 2);

        core.resume_after_background(Claim::Foreground)
            .await
            .expect("resume");

        let after = core.live_group_subs_for_test().await;
        assert_eq!(
            after.len(),
            2,
            "resume re-anchors both A and the dynamically-added B"
        );
        let ids_before: HashSet<String> = before.iter().map(|e| e.0.clone()).collect();
        let ids_after: HashSet<String> = after.iter().map(|e| e.0.clone()).collect();
        assert_eq!(
            ids_before, ids_after,
            "resume reuses the STORED sub-ids (no re-bucketing, no orphan)"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn unsubscribe_circle_is_receive_plane_only() {
        // Invariant 5 (RE-EXPRESSED): unsubscribe is strictly receive-plane — it
        // drops the circle's REQ from the live subscription model without tearing
        // down the session. The deleted converge-counter / settle-buffer halves of
        // the original assertion go with the engine-owned convergence (plan §5.4);
        // the surviving invariant is that the group sub is removed and the session
        // stays live.
        let a = "aa".repeat(32);
        let b = "bb".repeat(32);
        let (core, _relay, _dir, _url) = started_core_with(&[&a, &b]).await;

        core.unsubscribe_circle(&a).await.expect("unsubscribe A");

        let remaining: Vec<String> = core
            .live_group_subs_for_test()
            .await
            .into_iter()
            .flat_map(|(_, _, hexes)| hexes)
            .collect();
        assert!(
            !remaining.contains(&a),
            "unsubscribe must drop circle A's REQ"
        );
        assert!(
            remaining.contains(&b),
            "unsubscribe must leave the co-multiplexed circle B (session stays live)"
        );
    }

    #[test]
    fn remove_reissue_since_is_min_remaining_with_resubscribe_buffer_lossless() {
        // The multiplexed-member remove re-issues at MIN(remaining) with the wider
        // Resubscribe buffer — never a fresh `now`. MIN(remaining) >= MIN(all), so
        // the floor only NARROWS, never skipping a remaining circle's un-applied
        // event (the losslessness regression both reviewers required).
        let (core, _dir) = build_core();
        let now = 10_000_000_i64;
        let b = "bb".repeat(32);
        let c = "cc".repeat(32);
        core.circle
            .seed_sync_cursor_if_unset(&group_cursor_stream(&b), 1_000_000)
            .unwrap();
        core.circle
            .seed_sync_cursor_if_unset(&group_cursor_stream(&c), 5_000_000)
            .unwrap();
        let since = core.remove_reissue_since(&[b, c], now);
        // MIN(B = 1000s, C = 5000s) minus the 60s Resubscribe buffer.
        assert_eq!(
            since,
            1000 - crate::relay::cursor::GROUP_RESUBSCRIBE_BUFFER_SECS,
            "since = MIN(remaining) - Resubscribe buffer (lossless narrow)"
        );
        assert_ne!(since, now, "must never regress to a fresh now");
    }

    #[tokio::test]
    async fn subscribe_circle_is_a_no_op_for_a_circle_with_no_usable_relays() {
        // Mirrors the skip `build_relay_set_subscriptions` performs at start:
        // a circle whose relay set normalizes to nothing has nowhere to send a
        // REQ. It must be a benign no-op, NOT an error the caller would escalate
        // into a full engine restart, and — the part that matters — it must
        // register NO router state, or every later `kind:445` would be routed to
        // a subscription that was never issued.
        let (core, _dir) = build_core();
        keep_rows(&core, &[0xab]);

        let res = core
            .subscribe_circle(&CircleSpec {
                group_id_hex: "ab".repeat(32),
                // Blank entries are exactly what `canonical_relay_set` drops,
                // so the normalized set is empty — the state a circle stored
                // with no routing relays presents.
                relays: vec![String::new(), "   ".to_string()],
            })
            .await;

        assert!(
            res.is_ok(),
            "an unusable relay set is a no-op, not a failure: {res:?}"
        );
        assert!(
            core.live_group_subs_for_test().await.is_empty(),
            "nothing may be recorded as live — a subscription the engine never \
             issued would silently swallow that circle's events"
        );
    }

    #[tokio::test]
    async fn subscribe_circle_fails_closed_once_the_session_is_shut_down() {
        // Rule 14 adjacent: after `stop` the engine no longer owns its handles.
        // Accepting a subscribe here would register router state and issue a REQ
        // against a client that is being torn down, leaving an entry nothing
        // ever clears. The caller is expected to rebuild a fresh core, so this
        // must be an error rather than a silent success.
        let (core, _dir) = build_core();
        keep_rows(&core, &[0xcd]);
        core.shutdown_for_test().store(true, Ordering::Release);

        let res = core
            .subscribe_circle(&CircleSpec {
                group_id_hex: "cd".repeat(32),
                relays: vec!["wss://relay.example.com".to_string()],
            })
            .await;

        assert!(
            matches!(res, Err(LiveSyncError::NoSession)),
            "a shut-down session must refuse a delta subscribe: {res:?}"
        );
        assert!(
            core.live_group_subs_for_test().await.is_empty(),
            "and must leave no live-subscription bookkeeping behind"
        );
    }

    #[tokio::test]
    async fn resume_after_background_fails_closed_once_shut_down() {
        // The resume path re-issues every REQ under the FROZEN sub-ids. Doing
        // that against a stopped engine would re-open sockets the stop just
        // closed; the caller must see `NoSession` and start a fresh core.
        let (core, _dir) = build_core();
        core.shutdown_for_test().store(true, Ordering::Release);

        let res = core.resume_after_background(Claim::Foreground).await;

        assert!(
            matches!(res, Err(LiveSyncError::NoSession)),
            "a shut-down session must refuse to re-anchor: {res:?}"
        );
    }

    #[tokio::test]
    async fn circle_accessor_hands_back_the_one_shared_manager() {
        // Rule 14: the engine processor must mutate the SAME `CircleManager`
        // the rest of the process holds — a second manager over one database is
        // two hydrated epoch states. The accessor is how that sharing is
        // observable, so pin that it hands back the very Arc it was built with
        // rather than a clone of the underlying manager.
        let dir = TempDir::new().unwrap();
        let keys = Keys::generate();
        let circle = Arc::new(CircleManager::new_unencrypted(dir.path(), &keys).unwrap());
        let core = LiveSyncCore::new_local(Arc::clone(&circle));

        assert!(
            Arc::ptr_eq(core.circle(), &circle),
            "the engine must share the caller's manager, not its own"
        );
    }

    // ======================= P4: the background burst =======================
    //
    // The pure half lives here (virtual clock, private seams); the relay-backed
    // attacks live in `tests/live_sync_burst_e2e.rs`.

    /// A quiet burst pays ZERO settle time.
    ///
    /// The common case by far: a burst that received no commit and published no
    /// auto-commit has nothing to quiesce, so holding the radio open for the
    /// settle window would be ~8 s of pure cost on every publish tick. The
    /// `start_paused` clock makes "zero" observable as an exact reading rather
    /// than "fast enough".
    #[tokio::test(start_paused = true)]
    async fn settle_before_pause_with_returns_at_once_on_a_quiet_burst() {
        let (core, _dir) = build_core();
        let started = tokio::time::Instant::now();
        core.settle_before_pause_with(Duration::from_secs(8), Duration::from_secs(18))
            .await;
        assert_eq!(
            tokio::time::Instant::now() - started,
            Duration::ZERO,
            "a burst that saw no commit activity must not hold the sockets open at all"
        );
    }

    /// Each new commit gets its OWN full window — the settle measures from the
    /// LAST commit activity, not from the first.
    ///
    /// A commit at t = 6 arrives while the t = 0 commit's window is still open;
    /// the sockets must therefore stay up until t = 14, so the convergence
    /// traffic that commit provokes lands on an open socket instead of on the
    /// next burst. 14 is STRICTLY below the 18 s cap, which is what proves the
    /// window — not the cap — is what ended this settle.
    #[tokio::test(start_paused = true)]
    async fn settle_before_pause_with_extends_the_window_from_each_new_commit() {
        let (core, _dir) = build_core();
        let processor = Arc::clone(&core.processor);
        // A second commit arrives 6 s in — inside the first commit's window.
        let follow_on = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(6)).await;
            processor.note_commit_activity_for_test();
        });

        let started = tokio::time::Instant::now();
        // The commit this burst is settling for.
        core.processor.note_commit_activity_for_test();
        core.settle_before_pause_with(Duration::from_secs(8), Duration::from_secs(18))
            .await;
        let elapsed = tokio::time::Instant::now() - started;
        follow_on.await.expect("the follow-on task must not panic");

        assert_eq!(
            elapsed,
            Duration::from_secs(14),
            "the settle must run a full window from the LAST commit (6 + 8 = 14), not \
             close at the first commit's own deadline (t = 8)"
        );
        assert!(
            elapsed < Duration::from_secs(18),
            "and it must be the WINDOW that ended it, not the cap — otherwise this test \
             would pass for a settle that ignored the second commit entirely"
        );
    }

    /// Follow-on commit activity cannot hold the radio open forever.
    ///
    /// A group that keeps committing would otherwise re-arm the window on every
    /// pass. The cap is what bounds the burst's worst case, and it is measured
    /// from the settle's start — so this returns at exactly the cap, however
    /// long the traffic continues.
    #[tokio::test(start_paused = true)]
    async fn settle_before_pause_with_caps_follow_on_activity_at_eighteen_seconds() {
        let (core, _dir) = build_core();
        let processor = Arc::clone(&core.processor);
        let chatty = tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(2)).await;
                processor.note_commit_activity_for_test();
            }
        });

        let started = tokio::time::Instant::now();
        // The commit this burst is settling for; the task above then re-arms the
        // window every 2 s, forever.
        core.processor.note_commit_activity_for_test();
        core.settle_before_pause_with(
            Duration::from_secs(COMMIT_SETTLE_WINDOW_SECS),
            Duration::from_secs(BURST_SETTLE_CAP_SECS),
        )
        .await;
        let elapsed = tokio::time::Instant::now() - started;
        chatty.abort();

        assert_eq!(
            elapsed,
            Duration::from_secs(BURST_SETTLE_CAP_SECS),
            "unending commit activity must be cut at the cap, never allowed to hold \
             the sockets open indefinitely"
        );
    }

    /// Rule 13: the settle's FIRST stage has no cap at all.
    ///
    /// A commit between SEND and OK may never be cut. This holds the real
    /// production gauge (the same drop guard the drive uses) and
    /// drives the settle with a window AND a cap of one second: if either bound
    /// applied to the gauge wait, the call would return. It must not — and then
    /// must return the instant the gauge drops, which is what proves the test is
    /// observing the gauge rather than a hang.
    #[tokio::test(start_paused = true)]
    async fn settle_before_pause_never_caps_the_in_flight_publish_wait() {
        let (core, _dir) = build_core();
        let gauge = core.processor.hold_publish_for_test();

        let settle = std::pin::pin!(
            core.settle_before_pause_with(Duration::from_secs(1), Duration::from_secs(1),)
        );
        // Far past both bounds on the virtual clock: a capped wait would be long
        // finished. `timeout` returning Err IS the assertion.
        assert!(
            tokio::time::timeout(Duration::from_mins(10), settle)
                .await
                .is_err(),
            "the in-flight publish wait must be UNCAPPED (Rule 13): cutting the socket \
             here makes wait_for_ok return Err, rolls the commit back to the prior epoch, \
             and the relay may already have served it — a roster fork"
        );

        drop(gauge);
        assert!(
            tokio::time::timeout(
                Duration::from_secs(5),
                core.settle_before_pause_with(Duration::from_secs(1), Duration::from_secs(1)),
            )
            .await
            .is_ok(),
            "once the publish resolves the settle must proceed — otherwise the test above \
             would pass for a settle that simply hangs"
        );
    }

    /// A session over Alice's store from [`an_owed_eviction`], whose circle
    /// owes the eviction of a member who left; and the relay it is sent to.
    async fn core_owing_an_eviction() -> (LiveSyncCore, Party, ScriptedRelay) {
        let (alice, relay, _group) = an_owed_eviction(Arc::new(HandUptime::default())).await;
        let circle = Arc::new(CircleManager::over_host_for_test(
            Arc::clone(&alice.host),
            &alice.keys,
        ));
        let core = LiveSyncCore::new_local(circle);
        (core, alice, relay)
    }

    /// The kind-445 frames `relay` was sent after its first `before`.
    fn group_frames(relay: &ScriptedRelay, before: usize) -> usize {
        relay.published()[before..]
            .iter()
            .filter(|event| event.kind == nostr::prelude::Kind::MlsGroupMessage)
            .count()
    }

    /// K1.4: a background burst whose caller may send opens with its own
    /// drive, ahead of every other drive of the burst. While that drive waits
    /// for the host, the burst's lifecycle is not yet written, so no drive of
    /// the burst can begin before it and decline what a circle owes; then it
    /// sends the eviction. Not permitted, the open takes no hold and sends
    /// nothing; with a token the latch has moved past, it receives only.
    #[tokio::test]
    async fn a_burst_that_may_send_opens_with_its_own_drive_before_any_other() {
        for (permitted, latched, sent) in [(true, false, 1), (true, true, 0), (false, false, 0)] {
            let (core, alice, relay) = core_owing_an_eviction().await;
            let epoch = alice.latch.epoch();
            if latched {
                alice.latch.end();
            }
            let before = relay.published().len();
            let other = alice
                .host
                .receive(DriveMode::FinishOnly)
                .await
                .expect("a hold");
            let mut open = Box::pin(core.open_background_burst_within(60_000, permitted, epoch));
            if permitted {
                assert!(futures::poll!(&mut open).is_pending());
                assert_ne!(
                    core.processor.lifecycle(),
                    Lifecycle::Burst,
                    "the burst was entered before its own drive ({latched} latched)"
                );
                drop(other);
                open.await.expect("the burst opens");
            } else {
                tokio::time::timeout(Duration::from_secs(30), open)
                    .await
                    .expect("an open that may not send waited for the host")
                    .expect("the burst opens");
                drop(other);
            }
            assert_eq!(core.processor.lifecycle(), Lifecycle::Burst);
            assert_eq!(
                group_frames(&relay, before),
                sent,
                "{permitted} permitted, {latched} latched"
            );
            let _ = core.stop().await;
        }
    }

    /// The pause that goes straight to a burst: the user's end, landing while
    /// the open waits for the lifecycle, holds back the opening drive's first
    /// send, and the session it opens from sends nothing meanwhile.
    #[tokio::test]
    async fn a_burst_ended_while_its_open_waits_makes_no_first_send() {
        for ended in [false, true] {
            let (core, alice, relay) = core_owing_an_eviction().await;
            core.processor.set_background_burst(false);
            let before = relay.published().len();
            let held = core.lifecycle.lock().await;
            core.leave_front(u64::MAX);
            let epoch = alice.latch.epoch();
            let mut open = Box::pin(core.open_background_burst_within(60_000, true, epoch));
            assert!(futures::poll!(&mut open).is_pending(), "premise: waits");
            if ended {
                alice.latch.end();
            }
            core.processor.drive_due().await;
            assert_eq!(group_frames(&relay, before), 0, "while the open waits");
            drop(held);
            open.await.expect("the burst opens");
            assert_eq!(
                group_frames(&relay, before),
                usize::from(!ended),
                "{ended} ended"
            );
            let _ = core.stop().await;
        }
    }

    /// K1.4: a burst whose host stays busy past the burst's window opens
    /// without its drive once that window has passed: it waits for the lock
    /// no longer than the burst could use it.
    #[tokio::test]
    async fn a_burst_whose_host_stays_busy_past_its_window_opens_without_its_drive() {
        let (core, alice, _relay) = core_owing_an_eviction().await;
        let other = alice
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        tokio::time::timeout(
            Duration::from_secs(30),
            core.open_background_burst_within(1_000, true, alice.latch.epoch()),
        )
        .await
        .expect("the open waited for the host past its burst's window")
        .expect("the burst opens");
        assert_eq!(core.processor.lifecycle(), Lifecycle::Burst);
        drop(other);
        let _ = core.stop().await;
    }

    /// K1.4 with the settle (Rule 13): a burst's maintenance waiting for the
    /// host is not yet a call that may send, so a pause's settle, which waits
    /// for every such call, does not wait it out behind another hold; and it
    /// reads the burst again once the lock is held, so one paused meanwhile
    /// runs nothing. Unpaused, the same wait ends in the maintenance.
    #[tokio::test]
    async fn a_bursts_maintenance_counts_from_the_lock_and_runs_only_in_the_burst_it_was_asked_in()
    {
        for paused in [false, true] {
            let (core, alice, _relay) = core_owing_an_eviction().await;
            core.resume_burst_for_test(BurstKind::Background, INBOX_BURSTS_PER_REQ)
                .await
                .expect("the burst opens");
            let other = alice
                .host
                .receive(DriveMode::FinishOnly)
                .await
                .expect("a hold");
            let mut maintenance =
                Box::pin(core.processor.burst_maintenance(true, alice.latch.epoch()));
            assert!(futures::poll!(&mut maintenance).is_pending());
            assert_eq!(
                core.processor.in_flight_publishes(),
                0,
                "a wait for the lock was counted as a call that may send"
            );
            if paused {
                core.pause_subscriptions().await.expect("the pause");
            }
            drop(other);
            assert_eq!(maintenance.await, !paused, "{paused} paused");
            let _ = core.stop().await;
        }
    }

    /// A relay that never `EOSE`s costs one bounded wait, reported honestly.
    ///
    /// Pure: an endpoint nobody ever settles cannot become settled by chance, so
    /// the outcome is deterministic whatever the budget. The virtual clock makes
    /// the budget free.
    #[tokio::test(start_paused = true)]
    async fn wait_backlog_settled_times_out_without_a_relay_eose_and_reports_it() {
        let (core, _dir) = build_core();
        let silent = RepairKey {
            relay_url: accepting_relay(),
            sub_id: SubscriptionId::new("s_group_0"),
        };
        assert_eq!(
            core.processor
                .wait_backlog_settled(
                    std::slice::from_ref(&silent),
                    Duration::from_secs(BURST_BACKLOG_WAIT_SECS)
                )
                .await,
            BacklogOutcome::TimedOut,
            "an endpoint that never answers must be reported, not waited on forever"
        );
    }

    /// The positive control for the wait, and the per-ENDPOINT rule.
    ///
    /// Two relays share ONE subscription id (a multiplexed bucket). The FIRST
    /// relay's `EOSE` consumes the circle's single anchor generation, so a
    /// per-circle wait would call the burst settled while the SECOND relay —
    /// possibly the only one holding a peer's commit — is still replaying. The
    /// wait must not return until BOTH endpoints have answered.
    #[tokio::test(start_paused = true)]
    async fn wait_backlog_settled_waits_for_every_endpoint_not_just_the_first() {
        let (core, _dir) = build_core();
        let sub_id = SubscriptionId::new("s_group_0");
        let fast = RepairKey {
            relay_url: RelayUrl::parse("wss://fast.example").expect("relay url"),
            sub_id: sub_id.clone(),
        };
        let slow = RepairKey {
            relay_url: RelayUrl::parse("wss://slow.example").expect("relay url"),
            sub_id,
        };
        let expected = vec![fast.clone(), slow.clone()];

        core.processor.note_endpoint_settled(&fast);
        assert_eq!(
            core.processor
                .wait_backlog_settled(&expected, Duration::from_secs(BURST_BACKLOG_WAIT_SECS))
                .await,
            BacklogOutcome::TimedOut,
            "the FAST relay's EOSE must not settle the burst: it consumes the circle's \
             single generation while the slow relay is still replaying the commit"
        );

        core.processor.note_endpoint_settled(&slow);
        assert_eq!(
            core.processor
                .wait_backlog_settled(&expected, Duration::from_secs(BURST_BACKLOG_WAIT_SECS))
                .await,
            BacklogOutcome::Settled,
            "with every endpoint answered the burst is settled"
        );
    }

    /// A burst that opened NO endpoint settles immediately.
    ///
    /// The empty-set case is what makes the non-fold burst (and a burst whose
    /// every relay refused the REQ) free rather than a guaranteed 5 s stall.
    #[tokio::test(start_paused = true)]
    async fn wait_backlog_settled_on_an_empty_endpoint_set_is_immediate() {
        let (core, _dir) = build_core();
        let started = tokio::time::Instant::now();
        assert_eq!(
            core.processor
                .wait_backlog_settled(&[], Duration::from_secs(BURST_BACKLOG_WAIT_SECS))
                .await,
            BacklogOutcome::Settled
        );
        assert_eq!(tokio::time::Instant::now() - started, Duration::ZERO);
    }

    /// Re-issuing a REQ clears that endpoint's previous answer.
    ///
    /// Every burst re-issues the SAME `(relay, sub_id)` pair, so without the
    /// clear the second burst would read the first burst's `EOSE` as its own and
    /// settle before the relay had replayed anything — publishing at a stale
    /// epoch on every burst but the first.
    #[tokio::test(start_paused = true)]
    async fn re_opening_an_endpoint_clears_the_previous_bursts_answer() {
        let (core, _dir) = build_core();
        let key = RepairKey {
            relay_url: accepting_relay(),
            sub_id: SubscriptionId::new("s_group_0"),
        };
        core.processor.note_endpoint_settled(&key);
        assert_eq!(
            core.processor
                .wait_backlog_settled(std::slice::from_ref(&key), Duration::from_secs(1))
                .await,
            BacklogOutcome::Settled,
        );

        core.processor.open_delivery_window(&key, 1_000);
        assert_eq!(
            core.processor
                .wait_backlog_settled(std::slice::from_ref(&key), Duration::from_secs(1))
                .await,
            BacklogOutcome::TimedOut,
            "a re-issued REQ must wait for its OWN EOSE, never inherit the previous \
             generation's"
        );
    }

    // ---- burst tests that need the private client / the injected fold period ----

    /// A recording `QueryPolicy`: keeps every REQ filter a relay was asked to
    /// serve, in arrival order, so a test can assert what the relay ACTUALLY saw
    /// rather than what the session believes it sent.
    #[derive(Default)]
    struct RecordingQueries {
        seen: Arc<StdMutex<Vec<Filter>>>,
    }

    /// `QueryPolicy` needs a `Debug`; a test failure is a CI log, and a filter
    /// names authors and circles (Rule 15).
    impl std::fmt::Debug for RecordingQueries {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("RecordingQueries").finish_non_exhaustive()
        }
    }

    #[test]
    fn recording_queries_debug_redacts_the_recorded_filters() {
        let author = nostr::prelude::Keys::generate().public_key();
        let policy = RecordingQueries::default();
        policy
            .handle()
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Filter::new().author(author).custom_tag(
                nostr::prelude::SingleLetterTag::LOWERCASE_H,
                "c0ffee11c0ffee11c0ffee11c0ffee11",
            ));
        crate::assert_debug_redacted!(
            policy,
            "RecordingQueries",
            &[&author.to_hex(), "c0ffee11c0ffee11c0ffee11c0ffee11"]
        );
    }

    impl RecordingQueries {
        fn handle(&self) -> Arc<StdMutex<Vec<Filter>>> {
            Arc::clone(&self.seen)
        }
    }

    impl nostr_sdk::local_relay::QueryPolicy for RecordingQueries {
        fn admit_query<'a>(
            &'a self,
            query: &'a mut Filter,
            _addr: &'a std::net::SocketAddr,
        ) -> std::pin::Pin<
            Box<
                dyn std::future::Future<Output = nostr_sdk::local_relay::QueryPolicyResult>
                    + Send
                    + 'a,
            >,
        > {
            Box::pin(async move {
                self.seen
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(query.clone());
                nostr_sdk::local_relay::QueryPolicyResult::Accept
            })
        }
    }

    /// Runs an in-process relay that records every REQ filter it is asked to
    /// serve, and returns `(relay, url, recorded)`.
    async fn recording_relay() -> (
        nostr_sdk::local_relay::LocalRelay,
        String,
        Arc<StdMutex<Vec<Filter>>>,
    ) {
        let policy = RecordingQueries::default();
        let recorded = policy.handle();
        let relay = nostr_sdk::local_relay::LocalRelay::builder()
            .query_policy(policy)
            .build();
        relay.run().await.expect("local relay runs");
        let url = relay.url().await.to_string();
        (relay, url, recorded)
    }

    /// REQ filters the relay admitted that carry `#p` — i.e. inbox REQs.
    fn inbox_req_count(recorded: &Arc<StdMutex<Vec<Filter>>>) -> usize {
        recorded
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|f| f.generic_tags.contains_key(&SingleLetterTag::LOWERCASE_P))
            .count()
    }

    /// The inbox REQ rides every k-th burst, and no other.
    ///
    /// An inbox-only relay carries none of this device's circles, so it sees no
    /// `kind:445` — a `#p` REQ on every burst would be a bare "this pubkey is
    /// background-sharing right now" cadence for that relay class alone. The fold
    /// is the lever that removes it, so the arithmetic has to hold against a real
    /// relay's own record of what it was asked, not against the session's
    /// intention.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_burst_reissues_the_inbox_req_every_kth_burst() {
        let _ = crate::relay::allow_ws_loopback_for_test();
        let (_relay, url, recorded) = recording_relay().await;
        let (core, _dir) = build_core();
        keep_rows(&core, &[0xab]);
        core.start(
            &[CircleSpec {
                group_id_hex: "ab".repeat(32),
                relays: vec![url.clone()],
            }],
            std::slice::from_ref(&url),
        )
        .await
        .expect("the engine starts against the recording relay");
        // The settle is the barrier, not a sleep: `Settled` means every endpoint
        // this open issued has EOSE'd, i.e. the relay has provably served both
        // REQs and recorded them.
        assert_eq!(core.wait_backlog_settled().await, BacklogOutcome::Settled);

        let after_start = inbox_req_count(&recorded);
        assert_eq!(after_start, 1, "start issues exactly one inbox REQ");

        // Bursts consume sequence 0, 1, 2, 3. At k = 3 only 0 and 3 fold the
        // inbox in — `ceil(4 / 3) = 2`.
        for _ in 0..4 {
            core.pause_subscriptions().await.expect("pause");
            core.resume_burst_for_test(BurstKind::Background, 3)
                .await
                .expect("burst opens");
            assert_eq!(core.wait_backlog_settled().await, BacklogOutcome::Settled);
        }

        assert_eq!(
            inbox_req_count(&recorded) - after_start,
            4_usize.div_ceil(3),
            "with k = 3 only bursts at sequence 0 and 3 may issue a `#p` REQ. Every \
             burst issuing one is the cadence signal — \"this pubkey is \
             background-sharing right now\" — that an inbox-only relay, which carries \
             none of this device's circles, would otherwise read off the wire"
        );

        let _ = core.stop().await;
    }

    /// A gift wrap an inbox relay already holds when the session starts is
    /// replayed by the first inbox REQ — before the app's consumer attaches —
    /// and that REQ's `EOSE` then moves the inbox cursor past it. The consumer
    /// attaching after the start must still be handed it, or the invitation
    /// waits for some later REQ to ask the lookback again.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_gift_wrap_replayed_before_the_consumer_attaches_reaches_it() {
        use nostr_memory::MemoryDatabase;
        use nostr_sdk::prelude::NostrDatabase;

        let _ = crate::relay::allow_ws_loopback_for_test();
        let db = Arc::new(MemoryDatabase::unbounded());
        let relay = nostr_sdk::local_relay::LocalRelay::builder()
            .database(Arc::clone(&db))
            .build();
        relay.run().await.expect("local relay runs");
        let url = relay.url().await.to_string();
        let (core, _dir) = build_core();
        let core = Arc::new(core);
        let wrap = nostr::prelude::EventBuilder::new(nostr::prelude::Kind::GiftWrap, "sealed")
            .tags([nostr::prelude::Tag::public_key(core.own_pubkey)])
            .finalize(&Keys::generate())
            .expect("a wrap signs");
        assert!(db.save_event(&wrap).await.expect("save").is_success());

        core.start(&[], std::slice::from_ref(&url))
            .await
            .expect("the engine starts against the inbox relay");
        assert_eq!(core.wait_backlog_settled().await, BacklogOutcome::Settled);

        let mut events = core.events();
        let delivered = tokio::time::timeout(Duration::from_secs(10), async {
            while let Some(event) = events.recv().await {
                if let LiveSyncEvent::Welcome { gift_wrap_json } = event {
                    return gift_wrap_json == wrap.as_json();
                }
            }
            false
        })
        .await;
        assert!(
            matches!(delivered, Ok(true)),
            "the wrap the first inbox REQ replayed never reached the consumer"
        );

        let _ = core.stop().await;
    }

    /// The consumer holds no `Arc` of the session it reads, so dropping the
    /// session's last owner closes the bus and ends the stream instead of
    /// keeping a stopped engine alive behind it.
    #[tokio::test]
    async fn a_consumer_ends_when_the_sessions_last_owner_drops_it() {
        let (core, _dir) = build_core();
        let core = Arc::new(core);
        let mut events = core.events();
        drop(core);
        let ended = tokio::time::timeout(Duration::from_secs(5), events.recv()).await;
        assert!(matches!(ended, Ok(None)), "the stream outlived the session");
    }

    /// A consumer that falls behind the bus loses events it never sees, gift
    /// wraps among them. The inbox REQ is asked again, on the gated schedule —
    /// a minute at the least, since anyone who knows the npub can lag the bus
    /// at will — and the inbox generation's pending advance is burnt, so a
    /// late `EOSE` cannot move the cursor over what was lost. The log line
    /// names neither the relay, the subscription nor the account.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_lagged_consumer_reissues_the_inbox_req_on_the_gated_schedule() {
        let _ = crate::relay::allow_ws_loopback_for_test();
        let (_relay, url, _recorded) = recording_relay().await;
        let (core, _dir) = build_core();
        let core = Arc::new(core);
        core.start(&[], std::slice::from_ref(&url))
            .await
            .expect("the engine starts against the inbox relay");
        assert_eq!(core.wait_backlog_settled().await, BacklogOutcome::Settled);
        assert!(
            core.repair.next_deadline().is_none(),
            "premise: nothing due"
        );
        let inbox_sub = core
            .active
            .read()
            .await
            .as_ref()
            .expect("a started session")
            .inbox_sub_id
            .to_string();
        let now = crate::util::unix_now_secs();
        core.processor.note_inbox_subscription_opened(now);

        let mut events = core.events();
        for _ in 0..=BUS_CAP {
            core.bus().send(LiveSyncEvent::Status {
                reason: SyncStatusReason::Connected,
            });
        }
        let before = Instant::now();
        let lines = crate::test_log::capture_log_lines(async {
            assert!(events.recv().await.is_some(), "the consumer goes on");
        })
        .await;

        let due = core
            .repair
            .next_deadline()
            .expect("the lag scheduled an inbox re-issue");
        assert!(
            due >= before
                + Duration::from_secs(super::super::config::GATED_BACKOFF_MIN_SECS) * 3 / 4,
            "a lag re-issues on the gated schedule, never at once"
        );
        assert!(
            !core.processor.note_inbox_end_of_stored_events(),
            "the lag must burn the inbox generation's pending advance"
        );

        assert!(
            lines.iter().any(|line| line.contains("fell behind")),
            "anti-vacuity: the lag was logged"
        );
        let host_port = url.trim_start_matches("ws://").trim_end_matches('/');
        let own = core.own_pubkey.to_hex();
        for line in &lines {
            for needle in [host_port, inbox_sub.as_str(), own.as_str()] {
                assert!(!line.contains(needle), "a lag line names an identifier");
            }
        }

        let _ = core.stop().await;
    }

    /// A socket that re-opens while the radio is off is CUT, COUNTED, and never
    /// reported as connectivity.
    ///
    /// This is P4's central promise — no standing subscription and no socket
    /// between publish ticks — and the invariant
    /// `INV-R-BACKGROUND-PRESENCE-ONLY-AT-PUBLISH` — under the one thing that
    /// can falsify it: a dial in flight when the pause cut the radio getting
    /// its socket up over the pause's `Idle` (see
    /// [`LiveSyncCore::terminate_all_relays`] for the mechanism).
    ///
    /// The socket is INJECTED with `Relay::connect()` rather than raced for,
    /// and that is deliberate. The crate-level race needs the notifying thread
    /// to be preempted between two adjacent statements, so a test that waited
    /// for it would assert nothing at all on an idle runner and would be
    /// exactly as unreliable as the race. `connect()` puts the pool in the
    /// identical STATE — a live socket the engine did not ask for while
    /// paused — which is the state the promise is about.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_socket_re_opened_while_the_radio_is_off_is_cut_and_counted() {
        let _ = crate::relay::allow_ws_loopback_for_test();
        let relay = nostr_sdk::local_relay::MockRelay::run()
            .await
            .expect("mock relay starts");
        let url = relay.url().await.to_string();
        let (core, _dir) = build_core();
        keep_rows(&core, &[0x7e]);
        core.start(
            &[CircleSpec {
                group_id_hex: "7e".repeat(32),
                relays: vec![url.clone()],
            }],
            std::slice::from_ref(&url),
        )
        .await
        .expect("the engine starts");
        assert_eq!(core.wait_backlog_settled().await, BacklogOutcome::Settled);

        core.pause_subscriptions().await.expect("pause");
        assert!(
            core.client
                .relays()
                .await
                .values()
                .all(|r| r.status() == RelayStatus::Idle),
            "the pause terminates every relay before anything is injected"
        );
        assert_eq!(
            core.unrequested_connections(),
            0,
            "nothing has re-opened a socket yet"
        );

        // Inject the strand: a socket the engine did not ask for, open while the
        // radio is off.
        //
        // Through a REBUILT relay object, not `connect()` on the terminated one.
        // `Relay::connect` sets `Pending` and then declines to spawn while the
        // previous connection task is still marked running, and `Pending` is not
        // in `can_connect()`, so the relay is stuck there — the trap
        // [`dial_fresh`] documents. How long
        // the old task takes to exit is a scheduling question, so an injection
        // that ignored this would inject nothing at all on a busy machine and the
        // test would pass by asserting against a pool that never came up.
        //
        // Rebuilt with `register_live`, as every relay of the pool is, never
        // `Client::add_relay`: its default options retry, so a cut landing as
        // the handshake completes leaves a relay `Disconnected` through a
        // 7–13 s retry sleep — a state no relay of these pools can reach.
        let urls: Vec<String> = core
            .client
            .relays()
            .await
            .keys()
            .map(ToString::to_string)
            .collect();
        for url in &urls {
            let _ = core.client.remove_relay(url.as_str()).force().await;
            register_live(&core.client, url.as_str()).await;
        }
        core.client.connect().await;

        assert!(
            poll_until(|| core.unrequested_connections() > 0).await,
            "a relay that comes up while the radio is off must be recognised as a socket this \
             session never asked for. Unrecognised, it holds a real TCP connection (and a 55 \
             s ping) for the whole gap between publish ticks, and the next burst adopts it \
             silently — an open rebuilds only a relay whose connection ended"
        );
        assert!(
            poll_until_async(|| async {
                core.client
                    .relays()
                    .await
                    .values()
                    .all(|r| matches!(r.status(), RelayStatus::Idle | RelayStatus::Banned))
            })
            .await,
            "and it must be cut back to a terminal status, not merely counted"
        );
        assert_eq!(
            core.relay_health().await.connected,
            0,
            "no socket may survive the cut"
        );

        let _ = core.stop().await;
    }

    /// Drives [`run_monitor`] over a hand-made notification stream, against a
    /// pool holding one really-connected relay.
    ///
    /// Returns `(bus statuses emitted, unrequested-connection count, whether the
    /// relay is still up)`. The monitor is cancelled and joined, so every
    /// notification it was given has provably been processed before any of the
    /// three is read — no drain that races the emit it is looking for.
    async fn monitor_verdict(
        radio_off: bool,
        cut_pool_first: bool,
        statuses: &[RelayStatus],
    ) -> (Vec<SyncStatusReason>, usize, bool) {
        let _ = crate::relay::allow_ws_loopback_for_test();
        let relay = nostr_sdk::local_relay::MockRelay::run()
            .await
            .expect("mock relay starts");
        let url = relay.url().await.to_string();
        let client = build_engine_client();
        client.add_relay(url.as_str()).await.expect("add relay");
        client.connect().and_wait(SUBSCRIBE_CONNECT_WAIT).await;
        let relay_url = RelayUrl::parse(&url).expect("the relay url parses");
        let watch = RadioOffWatch {
            radio_off: Arc::new(AtomicBool::new(radio_off)),
            repair: Arc::new(RepairQueue::default()),
            client: client.clone(),
            cut: Arc::new(AtomicUsize::new(0)),
        };
        assert!(
            watch.is_up(&relay_url).await,
            "the fixture relay must really be up, or the verdict is about nothing"
        );
        let cut = Arc::clone(&watch.cut);
        if cut_pool_first {
            // The pool moves past the transitions below BEFORE the monitor sees
            // them, which is what makes them stale.
            client.disconnect().await;
        }

        let (notify_tx, notify_rx) = broadcast::channel(16);
        let (cancel_tx, cancel_rx) = watch::channel(false);
        let bus = EventBus::new();
        let mut events = bus.subscribe();
        for status in statuses {
            notify_tx
                .send(MonitorNotification::StatusChanged {
                    relay_url: relay_url.clone(),
                    status: *status,
                })
                .expect("the monitor task holds the receiver");
        }
        let task = tokio::spawn(run_monitor(
            notify_rx,
            bus,
            Arc::new(AtomicBool::new(true)),
            watch,
            cancel_rx,
        ));
        // Cancellation is `biased` in the monitor's `select!`, so it is only
        // taken once the notification arm has nothing left to hand over.
        while !notify_tx.is_empty() {
            tokio::task::yield_now().await;
        }
        cancel_tx.send(true).expect("the monitor task holds it");
        task.await.expect("the monitor task exits on cancel");

        let mut reported = Vec::new();
        while let Ok(event) = events.try_recv() {
            if let LiveSyncEvent::Status { reason } = event {
                reported.push(reason);
            }
        }
        let still_up = client.relay(relay_url).await.is_ok_and(|r| {
            r.is_some_and(|r| {
                matches!(r.status(), RelayStatus::Connected | RelayStatus::Connecting)
            })
        });
        (reported, cut.load(Ordering::Acquire), still_up)
    }

    /// A relay that is really up while the radio is off is CUT and COUNTED, and
    /// never reported as connectivity.
    ///
    /// The reporting half is not cosmetic. `SharingHealthProvider` clears its
    /// "disconnected since" stamp on `connecting` and on `connected` alike, so
    /// forwarding either would let a socket the engine did not open — the very
    /// falsification of P4 — read to the user as evidence of health, and erase
    /// the start time of a real outage it happened to span. Suppressing it
    /// silently would be the other half-measure: the count is what makes an
    /// unrequested socket visible instead of merely inaudible.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_relay_up_while_the_radio_is_off_is_cut_not_reported() {
        let (reported, cut, still_up) =
            monitor_verdict(true, false, &[RelayStatus::Connected]).await;
        assert!(
            reported.is_empty(),
            "no connectivity status may be published for a socket the session never \
             asked for. Saw {reported:?}"
        );
        assert_eq!(cut, 1, "and the socket must be counted");
        assert!(!still_up, "and actually cut, not merely counted");
    }

    /// A status transition the pool has already moved past is neither counted
    /// nor reported.
    ///
    /// The queue between the pool and this task is not instantaneous, so a
    /// burst's own `Connected` can still be in it when the burst fails and cuts
    /// the radio behind it. Counting that would make
    /// [`LiveSyncCore::unrequested_connections`] — whose whole claim is "a socket
    /// was up while the radio was off" — read positive on a pool that is
    /// provably quiet, which is worse than not counting at all: it is a
    /// diagnostic that cries wolf on the engine's own correct behaviour.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_stale_connected_transition_is_neither_counted_nor_reported() {
        let (reported, cut, still_up) =
            monitor_verdict(true, true, &[RelayStatus::Connected]).await;
        assert!(
            reported.is_empty(),
            "the radio is off, so nothing here is connectivity to report. Saw {reported:?}"
        );
        assert_eq!(
            cut, 0,
            "a transition the pool has already moved past is not a socket that is up"
        );
        assert!(!still_up, "control: the pool really did move past it");
    }

    /// With the radio ON the same transitions are reported unchanged.
    ///
    /// The watch must not cost the foreground its connectivity reporting: a
    /// relay dropping and coming back is exactly what `Reconnecting` /
    /// `Connected` exist to tell the user about.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_relay_coming_up_while_the_radio_is_on_is_reported_normally() {
        let (reported, cut, still_up) = monitor_verdict(
            false,
            false,
            &[RelayStatus::Connecting, RelayStatus::Connected],
        )
        .await;
        assert_eq!(
            reported,
            vec![SyncStatusReason::Connecting, SyncStatusReason::Connected],
            "a first connect is `Connecting`, then `Connected`"
        );
        assert_eq!(cut, 0, "and nothing is cut while the radio is on");
        assert!(still_up, "the socket is left alone");
    }

    /// A `Disconnected` read while the radio is off does nothing — it is
    /// neither reported nor owed a re-dial — and a relay up again is cut AND
    /// counted when its own transition is handled; anything that cut it
    /// uncounted ahead of that would hide the socket.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_stale_disconnected_transition_leaves_a_relay_that_is_up_to_be_counted() {
        let (reported, cut, still_up) = monitor_verdict(
            true,
            false,
            &[RelayStatus::Disconnected, RelayStatus::Connected],
        )
        .await;
        assert_eq!(cut, 1, "the socket that is up must still be counted");
        assert!(!still_up, "and cut");
        assert!(
            reported.is_empty(),
            "the radio is off, so nothing here is connectivity to report. Saw {reported:?}"
        );
    }

    /// The pause proves the pool quiet instead of assuming it.
    ///
    /// [`LiveSyncCore::terminate_all_relays`]'s post-condition, asserted at the
    /// only place a caller can see it: when `pause_subscriptions` returns, no
    /// relay in the pool is in a non-terminal status, so none is holding a
    /// connection task that could open a socket during the gap.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_pause_leaves_no_relay_in_a_non_terminal_status() {
        let _ = crate::relay::allow_ws_loopback_for_test();
        let relay = nostr_sdk::local_relay::MockRelay::run()
            .await
            .expect("mock relay starts");
        let url = relay.url().await.to_string();
        let (core, _dir) = build_core();
        keep_rows(&core, &[0x9c]);
        core.start(
            &[CircleSpec {
                group_id_hex: "9c".repeat(32),
                relays: vec![url.clone()],
            }],
            std::slice::from_ref(&url),
        )
        .await
        .expect("the engine starts");
        assert_eq!(core.wait_backlog_settled().await, BacklogOutcome::Settled);

        // Every burst of a background session pays this, so assert it over a
        // sequence rather than once: a pause is only as good as the last one.
        for _ in 0..5 {
            core.resume_burst_for_test(BurstKind::Background, 3)
                .await
                .expect("burst opens");
            assert_eq!(core.wait_backlog_settled().await, BacklogOutcome::Settled);
            assert!(
                core.relay_health().await.connected > 0,
                "the burst must actually hold a socket, or the pause below proves nothing"
            );

            core.pause_subscriptions().await.expect("pause");
            assert_eq!(
                core.unterminated_relay_count().await,
                0,
                "when the pause returns, every relay must be terminated"
            );
            assert_eq!(
                core.unrequested_connections(),
                0,
                "and nothing may have re-opened a socket behind it"
            );
        }

        let _ = core.stop().await;
    }

    /// A burst that issued no inbox REQ does not wait on an inbox endpoint.
    ///
    /// The expectation set is built from the endpoints the burst OPENED, so a
    /// non-fold burst expects none — otherwise every non-fold burst would spend
    /// its entire backlog budget waiting for an `EOSE` from a REQ it never sent,
    /// which is +5 s of held socket on the majority of bursts — worth ≈ +5 J on
    /// the plan's LTE wake model (`docs/POWER_EFFICIENCY_PLAN.md` §2.3:
    /// ESTIMATED arithmetic, never a measurement).
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_non_kth_burst_settles_without_an_inbox_endpoint() {
        let _ = crate::relay::allow_ws_loopback_for_test();
        let relay = nostr_sdk::local_relay::MockRelay::run()
            .await
            .expect("mock relay starts");
        let url = relay.url().await.to_string();
        let (core, _dir) = build_core();
        keep_rows(&core, &[0xcd]);
        core.start(
            &[CircleSpec {
                group_id_hex: "cd".repeat(32),
                relays: vec![url.clone()],
            }],
            std::slice::from_ref(&url),
        )
        .await
        .expect("the engine starts");
        let inbox_sub_id = core
            .active
            .read()
            .await
            .as_ref()
            .expect("an active session")
            .inbox_sub_id
            .clone();

        // Burst sequence 0 always folds (the first burst after a foreground
        // session is the one most likely to hold an invitation backlog); it is
        // sequence 1 at k = 2 that must not.
        core.pause_subscriptions().await.expect("pause");
        core.resume_burst_for_test(BurstKind::Background, 2)
            .await
            .expect("fold burst opens");
        assert!(
            open_endpoints(&core)
                .await
                .expect("the fold burst opened its window")
                .iter()
                .any(|key| key.sub_id == inbox_sub_id),
            "the fold burst MUST open the inbox endpoint — without this control the \
             assertion below would pass for a session that never opens one at all"
        );

        core.pause_subscriptions().await.expect("pause");
        core.resume_burst_for_test(BurstKind::Background, 2)
            .await
            .expect("non-fold burst opens");
        let expected = open_endpoints(&core)
            .await
            .expect("the non-fold burst opened its window");
        assert!(
            expected.iter().all(|key| key.sub_id != inbox_sub_id),
            "a non-fold burst must open NO inbox endpoint"
        );
        assert!(
            !expected.is_empty(),
            "...but it must still open its group endpoint"
        );
        assert_eq!(
            core.wait_backlog_settled().await,
            BacklogOutcome::Settled,
            "a burst that issued no inbox REQ must settle on its group endpoint alone, \
             never spend its whole budget waiting for an EOSE from a REQ it never sent"
        );

        let _ = core.stop().await;
    }

    /// Makes `url` refuse every REQ and CLOSE the engine pool sends it, for
    /// good: its object is replaced by one banned before anything dials it, so
    /// no connection of the old object is left to end behind the ban, and the
    /// lifecycle lock keeps every open and re-dial from dialling it first.
    async fn refuse_for_good(core: &LiveSyncCore, url: &str) {
        let _lifecycle = core.lifecycle.lock().await;
        let url = RelayUrl::parse(url).expect("the relay's url parses");
        core.client
            .remove_relay(url.clone())
            .force()
            .await
            .expect("the session registered the relay");
        register_live(&core.client, url.as_str()).await;
        let relay = core
            .client
            .relay(&url)
            .await
            .ok()
            .flatten()
            .expect("the relay is back");
        assert_eq!(
            relay.status(),
            RelayStatus::Initialized,
            "premise: never dialled"
        );
        relay.ban();
    }

    /// A relay in the bucket that REFUSES the REQ is not waited on.
    ///
    /// `subscribe_bucket` reports the ACCEPTED relays, and only those become
    /// expected endpoints. A dead relay in a two-relay bucket would otherwise
    /// make every burst — forever — spend its whole backlog budget and report
    /// `TimedOut`.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_dead_relay_in_a_bucket_does_not_time_out_the_burst() {
        let _ = crate::relay::allow_ws_loopback_for_test();
        let live = nostr_sdk::local_relay::MockRelay::run()
            .await
            .expect("mock relay starts");
        let dead = nostr_sdk::local_relay::MockRelay::run()
            .await
            .expect("mock relay starts");
        let live_url = live.url().await.to_string();
        let dead_url = dead.url().await.to_string();

        let (core, _dir) = build_core();
        keep_rows(&core, &[0xef]);
        core.start(
            &[CircleSpec {
                group_id_hex: "ef".repeat(32),
                relays: vec![live_url.clone(), dead_url.clone()],
            }],
            &[],
        )
        .await
        .expect("a two-relay bucket starts");
        assert_eq!(
            open_endpoints(&core)
                .await
                .expect("the start opened its window")
                .len(),
            2,
            "the control: while BOTH relays are operational the burst expects both, so \
             the assertion below is about the refusal and not about the fixture"
        );

        // Make one relay non-operational, exactly as `ensure_operational` sees a
        // relay it must refuse to send on. Its REQ now lands in `Output.failed`.
        refuse_for_good(&core, &dead_url).await;

        core.pause_subscriptions().await.expect("pause");
        core.open_background_burst().await.expect("burst opens");

        assert_eq!(
            open_endpoints(&core)
                .await
                .expect("the burst opened its window")
                .len(),
            1,
            "only the relay that ACCEPTED the REQ may be waited on; expecting the \
             refusing one would make every burst — forever — spend its whole backlog \
             budget and report TimedOut"
        );
        assert_eq!(
            core.wait_backlog_settled().await,
            BacklogOutcome::Settled,
            "the burst settles on the accepted endpoint alone"
        );

        let _ = core.stop().await;
    }

    /// A burst open that FAILED never leaves the PREVIOUS burst's settle
    /// standing.
    ///
    /// `register_and_subscribe` short-circuits on the first bucket no relay
    /// accepted, so an open can return `Err` with some of the previous burst's
    /// endpoints never re-issued — and every one of those is still marked
    /// settled from the burst that DID open them. A wait that read that set
    /// would answer `Settled` for a burst that opened nothing: the caller
    /// encrypts believing a peer commit was applied, publishes an epoch behind,
    /// and records no `TimedOut` anywhere.
    ///
    /// The failure is provoked the way the field produces it — a second circle
    /// whose relay stops taking REQs — and the inbox endpoint is the one the
    /// short-circuit never reaches, because the inbox REQ is issued only after
    /// every group bucket. No pause runs here, deliberately: the pause has a
    /// close of its own, and one that ran first would mask whether the OPEN
    /// closes the window.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_failed_burst_open_never_reports_the_previous_bursts_settle() {
        let _ = crate::relay::allow_ws_loopback_for_test();
        let relay = nostr_sdk::local_relay::MockRelay::run()
            .await
            .expect("mock relay starts");
        let url = relay.url().await.to_string();
        let refusing = nostr_sdk::local_relay::MockRelay::run()
            .await
            .expect("mock relay starts");
        let refusing_url = refusing.url().await.to_string();

        let (core, _dir) = build_core();
        keep_rows(&core, &[0x1a, 0x2b]);
        core.start(
            &[CircleSpec {
                group_id_hex: "1a".repeat(32),
                relays: vec![url.clone()],
            }],
            std::slice::from_ref(&url),
        )
        .await
        .expect("the engine starts");
        assert_eq!(core.wait_backlog_settled().await, BacklogOutcome::Settled);
        let previous = open_endpoints(&core)
            .await
            .expect("the start opened its window");
        let inbox_sub_id = core
            .active
            .read()
            .await
            .as_ref()
            .expect("an active session")
            .inbox_sub_id
            .clone();
        assert!(
            previous.iter().any(|key| key.sub_id == inbox_sub_id),
            "precondition: the previous burst opened the inbox endpoint the failing \
             open below never reaches"
        );

        // A second circle on its own relay — subscribed while the relay is still
        // live, so it lands in the session's bucket list AFTER the first.
        core.subscribe_circle(&CircleSpec {
            group_id_hex: "2b".repeat(32),
            relays: vec![refusing_url.clone()],
        })
        .await
        .expect("the second circle subscribes");

        // Now that relay will not send on: its REQ lands in `Output.failed`, so
        // the bucket exhausts its attempts and the whole open fails on the `?`.
        refuse_for_good(&core, &refusing_url).await;

        core.open_background_burst()
            .await
            .expect_err("precondition: the second circle's relay refuses, so the open fails");
        assert!(
            open_endpoints(&core).await.is_none(),
            "the mechanism: a failed open leaves NO window, so there is no endpoint set \
             for a wait to read"
        );

        // The control, and the whole reason this test is not vacuous: every
        // endpoint of the PREVIOUS burst is marked settled, so a wait that read
        // that set WOULD answer `Settled` here.
        //
        // Marked explicitly rather than left to the relay. A failing open still
        // ISSUES the buckets ahead of the one that fails, and issuing re-opens
        // their delivery window (an endpoint must never inherit the previous
        // generation's answer), so whether those endpoints are settled again by
        // the time of the assertion depends on an `EOSE` arriving before the
        // failure path cuts the radio — a race, and one this control has no
        // interest in. Asserting the state directly is what makes the control
        // mean what it says.
        for key in &previous {
            core.processor.note_endpoint_settled(key);
        }
        assert_eq!(
            core.processor
                .wait_backlog_settled(&previous, BURST_BACKLOG_WAIT)
                .await,
            BacklogOutcome::Settled,
            "control: the previous burst's endpoints are all still settled"
        );

        assert_eq!(
            core.wait_backlog_settled().await,
            BacklogOutcome::TimedOut,
            "a failed open opened NOTHING, so nothing may vouch for a settle. Answering \
             `Settled` off the previous burst's endpoints tells the caller a peer commit \
             was applied when no REQ was even issued"
        );

        let _ = core.stop().await;
    }

    /// A FOREGROUND open that fails leaves the session out of the foreground.
    ///
    /// The open claims the foreground before it connects, so that what arrives
    /// while it opens is handled the foreground's way; one that then fails has
    /// cut its radio, and a session with no radio may neither record a commit
    /// as a fanout nor drive a stored one. The failure is provoked as in
    /// `a_failed_burst_open_never_reports_the_previous_bursts_settle`.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_foreground_open_that_fails_leaves_the_session_out_of_the_foreground() {
        let _ = crate::relay::allow_ws_loopback_for_test();
        let relay = nostr_sdk::local_relay::MockRelay::run()
            .await
            .expect("mock relay starts");
        let url = relay.url().await.to_string();
        let refusing = nostr_sdk::local_relay::MockRelay::run()
            .await
            .expect("mock relay starts");
        let refusing_url = refusing.url().await.to_string();

        let (core, _dir) = build_core();
        keep_rows(&core, &[0x1a, 0x2b]);
        core.start(
            &[CircleSpec {
                group_id_hex: "1a".repeat(32),
                relays: vec![url.clone()],
            }],
            std::slice::from_ref(&url),
        )
        .await
        .expect("the engine starts");
        core.subscribe_circle(&CircleSpec {
            group_id_hex: "2b".repeat(32),
            relays: vec![refusing_url.clone()],
        })
        .await
        .expect("the second circle subscribes");
        core.resume_after_background(Claim::Foreground)
            .await
            .expect("premise: a foreground open that succeeds");
        assert_eq!(
            core.processor.lifecycle(),
            super::super::Lifecycle::Foreground
        );

        refuse_for_good(&core, &refusing_url).await;
        core.resume_after_background(Claim::Foreground)
            .await
            .expect_err("premise: the second circle's relay refuses, so the open fails");

        assert_eq!(
            core.processor.lifecycle(),
            super::super::Lifecycle::Background,
            "a session whose foreground open failed is still in the foreground lifecycle",
        );
        let _ = core.stop().await;
    }

    /// A relay that ends every REQ it is given with `CLOSED`, as one that
    /// requires NIP-42 does: the REQ it ended still owes the circle its end
    /// of stored events.
    #[derive(Debug)]
    struct ClosesEveryReq;

    impl nostr_sdk::local_relay::QueryPolicy for ClosesEveryReq {
        fn admit_query<'a>(
            &'a self,
            _query: &'a mut Filter,
            _addr: &'a std::net::SocketAddr,
        ) -> std::pin::Pin<
            Box<
                dyn std::future::Future<Output = nostr_sdk::local_relay::QueryPolicyResult>
                    + Send
                    + 'a,
            >,
        > {
            Box::pin(async {
                nostr_sdk::local_relay::QueryPolicyResult::reject(
                    nostr::prelude::MachineReadablePrefix::AuthRequired,
                    "no",
                )
            })
        }
    }

    /// Whether the circle kept by [`keep_rows`] for `byte` is caught up, or
    /// any relay owes it a floor: what a release of a REQ's coverage leaves.
    fn released(core: &LiveSyncCore, byte: u8, relays: &[&str]) -> bool {
        core.circle
            .host()
            .is_caught_up(&<crate::nostr::mls::types::GroupId as crate::nostr::mls::types::GroupIdExt>::from_slice(&[byte; 32]))
            || relays.iter().any(|relay| {
                core.circle
                    .relay_floor_for_test(&hex::encode([byte; 32]), relay)
                    .is_some()
            })
    }

    /// A pause ends every REQ, so nothing a REQ still owed at the pause is
    /// released after it. The repair task releases without the lifecycle
    /// lock, and a resume puts the session in the foreground before its own
    /// REQs go out: released then, a REQ the pause closed would mark its
    /// circle caught up, and a full drive could stage a due eviction from an
    /// epoch the circle has left.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn nothing_a_req_owed_at_a_pause_is_released_after_it() {
        let _ = crate::relay::allow_ws_loopback_for_test();
        let relay = nostr_sdk::local_relay::LocalRelay::builder()
            .query_policy(ClosesEveryReq)
            .build();
        relay.run().await.expect("local relay runs");
        let url = relay.url().await.to_string();
        let (core, _dir) = build_core();
        keep_rows(&core, &[0x4d]);
        core.start(
            &[CircleSpec {
                group_id_hex: "4d".repeat(32),
                relays: vec![url.clone()],
            }],
            &[],
        )
        .await
        .expect("the engine starts");
        core.claim_foreground(Claim::Foreground).await;
        assert!(
            core.processor.eose_wait_ends().is_some(),
            "premise: the closed REQ still owes its circle an end of stored events",
        );

        core.pause_subscriptions().await.expect("pause");
        core.pass_the_eose_wait_for_test();
        release_silent_relays(&core.active, &core.circle, &core.processor).await;

        assert!(
            !released(&core, 0x4d, &[url.as_str()]),
            "a REQ the pause closed was released after it",
        );
        let _ = core.stop().await;
    }

    /// A pause forgets every caught-up mark, the one an `EOSE` makes while the
    /// pause drains what was queued ahead of its marker included: the plane
    /// that made it no longer hears.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn no_circle_is_caught_up_once_a_pause_returns() {
        let hex = "b8".repeat(32);
        let (core, _relay, _dir, url) = started_core_with(&[&hex]).await;
        let group_id =
            <crate::nostr::mls::types::GroupId as crate::nostr::mls::types::GroupIdExt>::from_slice(
                &[0xb8; 32],
            );
        // The mark is made before the endpoint is recorded settled.
        tokio::time::timeout(
            Duration::from_secs(10),
            core.settles_until_for_test(|| core.circle.host().is_caught_up(&group_id)),
        )
        .await
        .expect("premise: the relay's EOSE marks its circle caught up");
        let sub_id = core
            .active
            .read()
            .await
            .as_ref()
            .and_then(|active| active.group_subs.first().map(|sub| sub.sub_id.clone()))
            .expect("the circle's REQ is modelled");

        // The worker takes the stored replay at an `EOSE`, so with it held an
        // `EOSE` queued now is redeemed only once the pause is under way, and
        // still ahead of the pause's marker.
        let stored = core.processor.stored.lock().await;
        let intake = core
            .intake
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .expect("a started session holds the intake sender");
        intake
            .send(RawSignal::EndOfStoredEvents {
                relay_url: RelayUrl::parse(&url).expect("the relay's url parses"),
                subscription_id: sub_id,
                pool: PlaneKind::Group,
            })
            .await
            .expect("the EOSE is queued");
        drop(intake);
        let pause = tokio::spawn({
            let core = Arc::clone(&core);
            async move { core.pause_subscriptions().await }
        });
        tokio::time::timeout(Duration::from_secs(10), async {
            while core.processor.lifecycle() != Lifecycle::Background {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the pause ends the session's lifecycle");
        drop(stored);
        pause
            .await
            .expect("the pause task joins")
            .expect("the pause succeeds");

        assert!(
            !core.circle.host().is_caught_up(&group_id),
            "a circle was left caught up by a pause",
        );
        let _ = core.stop().await;
    }

    /// An open that fails puts the pause back, and with it what its partial
    /// issue left owed: nothing is released after it — not even by the `EOSE`
    /// a relay answered its REQ with before the CLOSE landed, which the pool
    /// can hand on after the open has failed.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn nothing_a_failed_open_left_owed_is_released_after_it() {
        let _ = crate::relay::allow_ws_loopback_for_test();
        let relay = nostr_sdk::local_relay::MockRelay::run()
            .await
            .expect("mock relay starts");
        let url = relay.url().await.to_string();
        let refusing = nostr_sdk::local_relay::MockRelay::run()
            .await
            .expect("mock relay starts");
        let refusing_url = refusing.url().await.to_string();
        let (core, _dir) = build_core();
        keep_rows(&core, &[0x5e, 0x6f]);
        core.start(
            &[CircleSpec {
                group_id_hex: "5e".repeat(32),
                relays: vec![url.clone()],
            }],
            &[],
        )
        .await
        .expect("the engine starts");
        core.subscribe_circle(&CircleSpec {
            group_id_hex: "6f".repeat(32),
            relays: vec![refusing_url.clone()],
        })
        .await
        .expect("the second circle subscribes");
        core.resume_after_background(Claim::Foreground)
            .await
            .expect("premise: a foreground open that succeeds");
        refuse_for_good(&core, &refusing_url).await;
        core.resume_after_background(Claim::Foreground)
            .await
            .expect_err("premise: the second circle's relay refuses, so the open fails");
        // The first relay's answer to the open's REQ, delivered behind the
        // failed open every time, then a drain marker, which the worker acks
        // once it has taken in everything queued ahead of it.
        let sub_id = core
            .active
            .read()
            .await
            .as_ref()
            .and_then(|active| {
                active
                    .group_subs
                    .iter()
                    .find(|sub| sub.group_ids_hex.contains(&"5e".repeat(32)))
                    .map(|sub| sub.sub_id.clone())
            })
            .expect("the first circle's REQ is modelled");
        let intake = core
            .intake
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .expect("a started session holds the intake sender");
        intake
            .send(RawSignal::EndOfStoredEvents {
                relay_url: RelayUrl::parse(&url).expect("the relay's url parses"),
                subscription_id: sub_id,
                pool: PlaneKind::Group,
            })
            .await
            .expect("the answer is queued");
        let (ack_tx, ack_rx) = tokio::sync::oneshot::channel();
        intake
            .send(RawSignal::Pause {
                registrations: core.router.read().await.registrations(),
                ack: ack_tx,
            })
            .await
            .expect("the marker is queued");
        tokio::time::timeout(Duration::from_secs(10), ack_rx)
            .await
            .expect("the worker must resolve the marker")
            .expect("the worker must not drop the ack");
        // A sender held here would keep the worker from ending at the stop.
        drop(intake);

        core.pass_the_eose_wait_for_test();
        release_silent_relays(&core.active, &core.circle, &core.processor).await;

        let relays = [url.as_str(), refusing_url.as_str()];
        assert!(
            !released(&core, 0x5e, &relays) && !released(&core, 0x6f, &relays),
            "a REQ a failed open issued was released after it",
        );
        let _ = core.stop().await;
    }

    // ===================== The foreground is a claim =====================

    /// Whether a drive has been asked of `core` and not yet taken up; an
    /// answer of yes takes it up. Only for a core that was never started: a
    /// started one has a drive task, which takes a request up at once.
    async fn drive_asked(core: &LiveSyncCore) -> bool {
        tokio::select! {
            biased;
            () = core.processor.drive_requested() => true,
            () = std::future::ready(()) => false,
        }
    }

    /// Gives `core` a REQ its session models and its pool does not hold for a
    /// relay it holds connected — one the relay `CLOSED` — what sends a health
    /// tick to its whole-session repair. The relay is returned to be kept up.
    async fn lose_a_req(core: &LiveSyncCore) -> nostr_sdk::local_relay::MockRelay {
        let _ = crate::relay::allow_ws_loopback_for_test();
        let relay = nostr_sdk::local_relay::MockRelay::run()
            .await
            .expect("mock relay starts");
        let url = relay.url().await.to_string();
        core.client
            .add_relay(url.as_str())
            .await
            .expect("add relay");
        core.client.connect().and_wait(SUBSCRIBE_CONNECT_WAIT).await;
        *core.active.write().await = Some(ActiveSession {
            group_subs: vec![LiveGroupSub {
                sub_id: SubscriptionId::new("closed-by-its-relay"),
                relays: vec![url],
                group_ids_hex: HashSet::from(["aa".to_string()]),
            }],
            inbox_relays: Vec::new(),
            inbox_sub_id: SubscriptionId::new("inbox"),
        });
        assert!(
            health_needs_resubscribe(core.relay_health().await),
            "premise: the session expects a REQ the pool does not hold",
        );
        relay
    }

    /// Models a REQ the pool refused for a relay it does not hold connected
    /// (`NotConnected`, nothing registered): the session expects it, the
    /// pool has neither the REQ nor a connection.
    async fn refused_on_a_relay_that_is_down(core: &LiveSyncCore) -> RepairKey {
        *core.active.write().await = Some(ActiveSession {
            group_subs: vec![LiveGroupSub {
                sub_id: SubscriptionId::new("refused-while-down"),
                relays: vec!["ws://127.0.0.1:1".to_string()],
                group_ids_hex: HashSet::from(["aa".to_string()]),
            }],
            inbox_relays: Vec::new(),
            inbox_sub_id: SubscriptionId::new("inbox"),
        });
        RepairKey {
            relay_url: RelayUrl::parse("ws://127.0.0.1:1").expect("a relay url"),
            sub_id: SubscriptionId::new("refused-while-down"),
        }
    }

    /// A relay the pool took a REQ for while not connected is left out of
    /// the REQ's coverage with its debt recorded, and nothing would ever end
    /// its stored replay: what it sends is never held as stored replay, so it
    /// is taken in as it comes and holds no seal back (Security Rule 10).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_relay_left_out_of_coverage_sends_no_stored_replay() {
        let _ = crate::relay::allow_ws_loopback_for_test();
        let relay = nostr_sdk::local_relay::MockRelay::run()
            .await
            .expect("mock relay starts");
        let live = relay.url().await.to_string();
        let down = "ws://127.0.0.1:1";
        let (core, _dir) = build_core();
        keep_rows(&core, &[0xaa]);
        let hex = hex::encode([0xaa; 32]);
        core.start(
            &[CircleSpec {
                group_id_hex: hex.clone(),
                relays: vec![live, down.to_string()],
            }],
            &[],
        )
        .await
        .expect("session starts");
        let sub_id = core
            .active
            .read()
            .await
            .as_ref()
            .expect("a session")
            .group_subs[0]
            .sub_id
            .clone();
        let key = RepairKey {
            relay_url: RelayUrl::parse(down).expect("a relay url"),
            sub_id,
        };
        assert!(
            core.processor.last_delivery_secs(&key).is_some()
                && core
                    .circle
                    .relay_floor(&hex, key.relay_url.as_str())
                    .is_some(),
            "premise: the down relay was issued the REQ and left out of its coverage owing",
        );
        assert!(
            !core.processor.in_stored_replay(&key),
            "what a relay left out of coverage sends would be held as stored replay nothing ends",
        );
        let _ = core.stop().await;
    }

    /// A REQ the pool refused for a relay that is down is no shortfall: a
    /// claimed health tick does not re-anchor the whole session for it.
    #[tokio::test]
    async fn a_req_refused_for_a_relay_that_is_down_re_anchors_nothing() {
        let (core, _dir) = build_core();
        let _ = refused_on_a_relay_that_is_down(&core).await;
        let health = core.relay_health().await;
        assert!(
            !health_needs_resubscribe(health),
            "a REQ the pool could not send to a relay that is down counted as a shortfall",
        );
    }

    /// A re-issue for a relay the pool does not hold connected is not made:
    /// it would only be refused or queued, and opening it clears the circle's
    /// caught-up mark with nothing to restore it. Nothing of an issue — its
    /// delivery window included — is opened.
    #[tokio::test]
    async fn a_reissue_for_a_relay_that_is_down_is_not_made() {
        let (core, _dir) = build_core();
        let key = refused_on_a_relay_that_is_down(&core).await;
        core.repair_plane().reissue(&key).await;
        assert!(
            core.processor.last_delivery_secs(&key).is_none(),
            "a re-issue was opened to a relay that is down",
        );
    }

    /// Each REQ of a relay that has just reconnected that the pool does not
    /// hold is re-issued alone; one it holds is not.
    #[tokio::test]
    async fn a_relay_that_reconnects_has_its_unheld_reqs_re_issued_alone() {
        let (core, _dir) = build_core();
        let _relay = lose_a_req(&core).await;
        let url = core
            .active
            .read()
            .await
            .as_ref()
            .and_then(|active| active.group_subs.first())
            .and_then(|sub| sub.relays.first())
            .and_then(|relay| RelayUrl::parse(relay).ok())
            .expect("the lost REQ's relay");
        let unheld = core.repair_plane().unheld_on(vec![url.clone()]).await;
        assert_eq!(
            unheld,
            vec![RepairKey {
                relay_url: url,
                sub_id: SubscriptionId::new("closed-by-its-relay"),
            }],
            "a reconnected relay's REQ the pool does not hold was not re-issued alone",
        );
        assert!(
            core.repair_plane()
                .unheld_on(vec![RelayUrl::parse("ws://127.0.0.1:2").expect("url")])
                .await
                .is_empty(),
            "a relay no REQ names was handed a re-issue",
        );
    }

    /// The inbox REQ the last open issued is re-issued alone on a relay that
    /// has just reconnected, as a group REQ is, when the pool does not hold
    /// it; while the last open issued none (a fold period above one), none is.
    #[tokio::test]
    async fn a_relay_that_reconnects_has_its_unheld_inbox_req_re_issued_alone() {
        let (core, _dir) = build_core();
        let _relay = lose_a_req(&core).await;
        let relay = core
            .active
            .read()
            .await
            .as_ref()
            .and_then(|active| active.group_subs.first())
            .and_then(|sub| sub.relays.first().cloned())
            .expect("the lost REQ's relay");
        let url = RelayUrl::parse(&relay).expect("a relay url");
        if let Some(active) = core.active.write().await.as_mut() {
            active.inbox_relays = vec![relay];
        }
        let inbox = RepairKey {
            relay_url: url.clone(),
            sub_id: SubscriptionId::new("inbox"),
        };
        core.inbox_req_open.store(true, Ordering::Release);
        assert!(
            core.repair_plane()
                .unheld_on(vec![url.clone()])
                .await
                .contains(&inbox),
            "a reconnected relay's inbox REQ the pool does not hold was not re-issued",
        );
        core.inbox_req_open.store(false, Ordering::Release);
        assert!(
            !core
                .repair_plane()
                .unheld_on(vec![url])
                .await
                .contains(&inbox),
            "an inbox REQ the last open did not issue was re-issued",
        );
    }

    /// A REQ whose relay both ended it and has reconnected since is
    /// re-issued once, not once for each.
    #[tokio::test]
    async fn a_req_both_due_and_unheld_is_re_issued_once() {
        let (core, _dir) = build_core();
        let _relay = lose_a_req(&core).await;
        let relay = core
            .active
            .read()
            .await
            .as_ref()
            .and_then(|active| active.group_subs.first())
            .and_then(|sub| sub.relays.first().cloned())
            .expect("the lost REQ's relay");
        let key = RepairKey {
            relay_url: RelayUrl::parse(&relay).expect("a relay url"),
            sub_id: SubscriptionId::new("closed-by-its-relay"),
        };
        assert_eq!(
            core.repair_plane()
                .reissues(vec![key.clone()], vec![key.relay_url.clone()])
                .await,
            vec![key],
            "a REQ both due and unheld was re-issued more than once",
        );
    }

    /// Coverage set while no session is modelled — a first start still
    /// issuing — leaves the repair task parked, not re-polling a release
    /// deadline that has passed and that nothing it can do moves; modelling
    /// the session then wakes it to run that release.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_release_due_before_a_session_is_modelled_leaves_the_repair_task_parked() {
        /// As `a_repair_due_while_paused_leaves_the_repair_task_parked`.
        const PARKED_WAKES: u64 = 32;
        let (core, _dir) = build_core();
        let url = RelayUrl::parse("wss://relay.example").expect("a relay url");
        let sub = SubscriptionId::new("first-start");
        core.processor.expect_eose_from(
            &sub,
            std::slice::from_ref(&url),
            std::slice::from_ref(&url),
        );
        core.processor.pass_the_eose_wait_for_test();
        let task = tokio::spawn(run_repair(core.repair_plane(), core.cancel_tx.subscribe()));
        assert!(
            poll_until(|| core.repair.wakeups() >= 1).await,
            "the repair task must run at least one pass on entry"
        );
        let baseline = core.repair.wakeups();
        let spun = poll_until_within(Duration::from_millis(500), || {
            core.repair.wakeups() > baseline + PARKED_WAKES
        })
        .await;
        assert!(
            !spun,
            "the repair task re-polled a release deadline while no session was modelled: \
             {} wakes",
            core.repair.wakeups() - baseline
        );
        // Modelled as a start models it, with nothing else to wake it: the
        // parked task arms the passed release and runs it.
        let group_hex = "ab".repeat(32);
        core.model(ActiveSession {
            group_subs: vec![LiveGroupSub {
                sub_id: sub.clone(),
                relays: vec![url.to_string()],
                group_ids_hex: HashSet::from([group_hex.clone()]),
            }],
            inbox_relays: Vec::new(),
            inbox_sub_id: SubscriptionId::new("inbox"),
        })
        .await;
        assert!(
            poll_until(|| core
                .circle
                .relay_floor_for_test(&group_hex, url.as_str())
                .is_some())
            .await,
            "a release that fell due before the session was modelled is never run: the \
             silent relay holds the foreground until the next health tick"
        );
        core.cancel_tx.send_replace(true);
        let _ = tokio::time::timeout(Duration::from_secs(5), task).await;
    }

    /// Whether `bus` has carried a re-anchor's announcement since it was
    /// last read. A re-anchor sends it before it returns.
    fn reanchored(bus: &mut broadcast::Receiver<LiveSyncEvent>) -> bool {
        let mut seen = false;
        while let Ok(event) = bus.try_recv() {
            seen |= matches!(
                event,
                LiveSyncEvent::Status {
                    reason: SyncStatusReason::BackgroundResumed
                }
            );
        }
        seen
    }

    /// A health tick whose caller claims nothing changes no lifecycle and
    /// asks for no drive — for a session that was only started, for one in
    /// a background burst and for one that has left the foreground, with a
    /// healthy pool and with one that lost a REQ. The whole-session repair is the foreground's: it is not
    /// made, and the tick says so instead of reporting a health it did not
    /// find.
    #[tokio::test]
    async fn a_tick_that_claims_nothing_leaves_the_lifecycle_as_it_found_it_and_asks_for_no_drive()
    {
        use super::super::Lifecycle;
        for found in [Lifecycle::Launched, Lifecycle::Burst, Lifecycle::Background] {
            for lost in [false, true] {
                let (core, _dir) = build_core();
                match found {
                    Lifecycle::Burst => core.processor.set_background_burst(true),
                    Lifecycle::Background => core.processor.leave_foreground(),
                    Lifecycle::Launched | Lifecycle::Foreground => {}
                }
                let _held_up = if lost {
                    Some(lose_a_req(&core).await)
                } else {
                    None
                };
                let mut bus = core.bus().subscribe();

                let outcome = core
                    .maintain_subscription_health(Claim::Nothing)
                    .await
                    .expect("the tick answers");

                assert_eq!(
                    outcome.action,
                    if lost {
                        HealthAction::AwaitingForeground
                    } else {
                        HealthAction::Healthy
                    },
                );
                assert_eq!(
                    core.processor.lifecycle(),
                    found,
                    "a tick that claimed nothing moved the session's lifecycle",
                );
                assert!(
                    !drive_asked(&core).await,
                    "a tick that claimed nothing asked for a drive",
                );
                assert!(
                    !reanchored(&mut bus),
                    "a tick that claimed nothing re-anchored the session",
                );
            }
        }
    }

    /// The control for the test above, and the other half of the rule: the
    /// same tick with the claim puts a session that was only started in the
    /// foreground and asks for its drive, and leaves a background burst a
    /// background burst — only its own next open ends it.
    #[tokio::test]
    async fn a_tick_that_claims_the_foreground_promotes_a_started_session_and_no_burst() {
        use super::super::Lifecycle;
        for (found, left) in [
            (Lifecycle::Launched, Lifecycle::Foreground),
            (Lifecycle::Burst, Lifecycle::Burst),
        ] {
            let (core, _dir) = build_core();
            if found == Lifecycle::Burst {
                core.processor.set_background_burst(true);
            }
            let outcome = core
                .maintain_subscription_health(Claim::Foreground)
                .await
                .expect("the tick answers");
            assert_eq!(outcome.action, HealthAction::Healthy);
            assert_eq!(core.processor.lifecycle(), left);
            assert!(
                drive_asked(&core).await,
                "a tick that claimed the foreground asked for no drive",
            );
        }
    }

    /// The foreground re-anchor is refused, before it touches the session,
    /// for a caller that claims nothing: the lifecycle, the REQs and a
    /// pause all stand as they were. With the claim it is the foreground
    /// open it always was.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_foreground_reanchor_that_claims_nothing_is_refused_and_touches_nothing() {
        use super::super::Lifecycle;
        let hex = "3c".repeat(32);
        let (core, _relay, _dir, _url) = started_core_with(&[&hex]).await;
        let window = open_endpoints(&core).await;
        assert!(window.is_some(), "premise: the start opened its REQs");
        let mut bus = core.bus().subscribe();

        assert!(matches!(
            core.resume_after_background(Claim::Nothing).await,
            Err(LiveSyncError::NotForeground)
        ));
        assert_eq!(core.processor.lifecycle(), Lifecycle::Launched);
        assert_eq!(
            open_endpoints(&core).await,
            window,
            "a re-anchor that claimed nothing closed or re-issued the session's REQs",
        );
        assert!(!reanchored(&mut bus));

        core.pause_subscriptions().await.expect("the pause");
        assert!(core.resume_after_background(Claim::Nothing).await.is_err());
        assert!(
            core.paused.load(Ordering::Acquire) && open_endpoints(&core).await.is_none(),
            "a re-anchor that claimed nothing undid a pause",
        );
        assert_eq!(core.processor.lifecycle(), Lifecycle::Background);

        core.resume_after_background(Claim::Foreground)
            .await
            .expect("control: the same call with the claim is a foreground open");
        assert_eq!(core.processor.lifecycle(), Lifecycle::Foreground);
        assert!(!core.paused.load(Ordering::Acquire) && reanchored(&mut bus));
        let _ = core.stop().await;
    }

    /// A claim made by itself — the heal that follows the app's resume —
    /// puts a session that was only started in the foreground and asks for
    /// one drive, once. It is nothing to a session already there, to a
    /// background burst, to a session being stopped, or without the claim.
    #[tokio::test]
    async fn a_claim_puts_a_started_session_in_the_foreground_once_and_no_other_session() {
        use super::super::Lifecycle;
        let (core, _dir) = build_core();
        core.claim_foreground(Claim::Nothing).await;
        assert_eq!(core.processor.lifecycle(), Lifecycle::Launched);
        assert!(!drive_asked(&core).await);

        core.claim_foreground(Claim::Foreground).await;
        assert_eq!(core.processor.lifecycle(), Lifecycle::Foreground);
        assert!(
            drive_asked(&core).await,
            "a session that entered the foreground on a claim was not driven",
        );

        core.claim_foreground(Claim::Foreground).await;
        assert!(
            !drive_asked(&core).await,
            "a session already in the foreground was driven again by a claim",
        );

        core.processor.set_background_burst(true);
        core.claim_foreground(Claim::Foreground).await;
        assert_eq!(
            core.processor.lifecycle(),
            Lifecycle::Burst,
            "a claim ended a background burst: only its own next open may",
        );
        assert!(!drive_asked(&core).await);

        let (stopping, _dir) = build_core();
        stopping.shutdown.store(true, Ordering::Release);
        stopping.claim_foreground(Claim::Foreground).await;
        assert_eq!(
            stopping.processor.lifecycle(),
            Lifecycle::Launched,
            "a session being stopped was put in the foreground by a claim behind the stop",
        );
        assert!(!drive_asked(&stopping).await);
    }

    /// The app leaving ends the session's foreground at once, whatever holds
    /// the lifecycle lock, and an open or a claim asked before it and still
    /// waiting for that lock enters nothing. One made since does.
    #[tokio::test]
    async fn an_entry_asked_before_the_app_left_enters_nothing() {
        use super::super::Lifecycle;
        use futures::FutureExt as _;
        let (core, _dir) = build_core();
        core.claim_foreground(Claim::Foreground).await;
        assert_eq!(core.processor.lifecycle(), Lifecycle::Foreground, "premise");

        let held = core.lifecycle.lock().await;
        core.leave_front(0);
        assert_eq!(core.processor.lifecycle(), Lifecycle::Launched);
        let mut claimed = std::pin::pin!(core.claim_foreground(Claim::Foreground));
        assert!(claimed.as_mut().now_or_never().is_none(), "premise: waits");
        core.leave_front(0);
        drop(held);
        claimed.await;
        assert_eq!(core.processor.lifecycle(), Lifecycle::Launched);

        let held = core.lifecycle.lock().await;
        let mut opened = std::pin::pin!(core.resume_after_background(Claim::Foreground));
        assert!(opened.as_mut().now_or_never().is_none(), "premise: waits");
        core.leave_front(0);
        drop(held);
        assert!(matches!(opened.await, Err(LiveSyncError::NotForeground)));
        assert_eq!(core.processor.lifecycle(), Lifecycle::Launched);

        core.resume_after_background(Claim::Foreground)
            .await
            .expect("the app is back");
        assert_eq!(core.processor.lifecycle(), Lifecycle::Foreground);
    }

    /// The user's return while a burst's open is queued, or under way, is the
    /// foreground's: the burst opening between its asking and its entry is no
    /// departure. The app leaving again in that time is one.
    #[tokio::test]
    async fn a_return_that_overlaps_a_bursts_open_enters_the_foreground_unless_the_app_left_again()
    {
        use super::super::Lifecycle;
        use futures::FutureExt as _;
        for left_again in [false, true] {
            let (core, _dir) = build_core();
            core.leave_front(u64::MAX);
            let held = core.lifecycle.lock().await;
            let mut burst = std::pin::pin!(core.open_background_burst_within(60_000, false, 0));
            assert!(burst.as_mut().now_or_never().is_none(), "premise: waits");
            let mut back = std::pin::pin!(core.resume_after_background(Claim::Foreground));
            assert!(back.as_mut().now_or_never().is_none(), "premise: behind it");
            if left_again {
                core.leave_front(u64::MAX);
            }
            drop(held);

            burst.await.expect("the burst opens");
            assert_eq!(core.processor.lifecycle(), Lifecycle::Burst, "premise");
            let back = back.await;
            let paused = core.paused.load(Ordering::Acquire);
            let served = core.processor.lifecycle();
            if left_again {
                assert!(matches!(back, Err(LiveSyncError::NotForeground)));
                assert_eq!((served, paused), (Lifecycle::Burst, false), "the burst's");
            } else {
                assert!(back.is_ok(), "nobody left");
                assert_eq!((served, paused), (Lifecycle::Foreground, false));
                assert_eq!(
                    core.processor.burst_token(),
                    None,
                    "a foreground holds no token"
                );
            }
        }
    }

    /// A health tick and a re-dial asked before the app left, which act only
    /// once it is back, do nothing to the session its return entered: neither
    /// pauses it.
    #[tokio::test]
    async fn an_entry_that_acts_after_the_app_left_and_came_back_does_not_pause_it() {
        use super::super::Lifecycle;
        use futures::FutureExt as _;
        for ticks in [true, false] {
            let (core, _dir) = build_core();
            let _held_up = lose_a_req(&core).await;
            let held = core.lifecycle.lock().await;
            let mut stale = std::pin::pin!(async {
                if ticks {
                    let tick = core.maintain_subscription_health(Claim::Foreground);
                    tick.await.map(drop)
                } else {
                    core.reconnect_after_network_change(Claim::Foreground).await
                }
            });
            assert!(stale.as_mut().now_or_never().is_none(), "premise: waits");
            core.leave_front(u64::MAX);
            let mut back = std::pin::pin!(core.claim_foreground(Claim::Foreground));
            assert!(back.as_mut().now_or_never().is_none(), "premise: waits");
            drop(held);

            let (stale, ()) = futures::join!(stale, back);
            assert!(matches!(stale, Err(LiveSyncError::NotForeground)));
            assert_eq!(
                (
                    core.processor.lifecycle(),
                    core.paused.load(Ordering::Acquire)
                ),
                (Lifecycle::Foreground, false),
                "a tick: {ticks}",
            );
        }
    }

    /// An open whose lifecycle write a stop has overtaken puts the pause
    /// back at that write: the foreground a stop ended is not written over
    /// until some later check notices.
    #[tokio::test]
    async fn an_open_overtaken_by_a_stop_leaves_no_foreground_behind_its_write() {
        use super::super::Lifecycle;
        for kind in [BurstKind::Foreground { heard: 0 }, BurstKind::Background] {
            let (core, _dir) = build_core();
            core.paused.store(false, Ordering::Release);
            core.enter_burst(kind, None, None)
                .expect("control: no stop, the open goes on");
            assert_eq!(
                core.processor.lifecycle() == Lifecycle::Foreground,
                kind != BurstKind::Background,
                "control: the open serves the lifecycle of its kind",
            );

            // The stop: its flag raised and the foreground ended, with no lock.
            core.shutdown.store(true, Ordering::Release);
            core.processor.leave_foreground();
            assert!(matches!(
                core.enter_burst(kind, None, None),
                Err(LiveSyncError::NoSession)
            ));
            assert_eq!(
                core.processor.lifecycle(),
                Lifecycle::Background,
                "an open wrote its lifecycle over the one a stop had just ended",
            );
            assert!(core.paused.load(Ordering::Acquire));
        }
    }

    /// A start leaves a session only started, whoever asked for it; the
    /// claim made once it has returned puts it in the foreground; and a stop
    /// ends it either way.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_start_claims_nothing_and_the_claim_behind_it_enters_the_foreground() {
        use super::super::Lifecycle;
        let _ = crate::relay::allow_ws_loopback_for_test();
        let relay = nostr_sdk::local_relay::MockRelay::run()
            .await
            .expect("mock relay starts");
        let url = relay.url().await.to_string();
        for (claim, left) in [
            (Claim::Nothing, Lifecycle::Launched),
            (Claim::Foreground, Lifecycle::Foreground),
        ] {
            let (core, _dir) = build_core();
            keep_rows(&core, &[0x4d]);
            core.start(
                &[CircleSpec {
                    group_id_hex: "4d".repeat(32),
                    relays: vec![url.clone()],
                }],
                &[],
            )
            .await
            .expect("the session starts");
            assert_eq!(
                core.processor.lifecycle(),
                Lifecycle::Launched,
                "a start put its session in a lifecycle nobody claimed for it",
            );
            core.claim_foreground(claim).await;
            assert_eq!(core.processor.lifecycle(), left);
            let _ = core.stop().await;
            assert_eq!(
                core.processor.lifecycle(),
                Lifecycle::Background,
                "a stop left the session's lifecycle standing",
            );
        }
    }

    /// A pause closes the window: the settle it reported belonged to REQs that
    /// no longer exist.
    ///
    /// The other half of "only an open may vouch for a settle". The burst's
    /// endpoints are all genuinely settled here — the pause is what makes the
    /// answer meaningless, because it closed every REQ the set names. A cycle
    /// whose open never ran (it threw before the call, or the caller skipped it)
    /// would otherwise be told the previous burst's backlog was this one's.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_pause_leaves_no_settle_for_the_next_wait_to_inherit() {
        let _ = crate::relay::allow_ws_loopback_for_test();
        let relay = nostr_sdk::local_relay::MockRelay::run()
            .await
            .expect("mock relay starts");
        let url = relay.url().await.to_string();
        let (core, _dir) = build_core();
        keep_rows(&core, &[0x3c]);
        core.start(
            &[CircleSpec {
                group_id_hex: "3c".repeat(32),
                relays: vec![url.clone()],
            }],
            std::slice::from_ref(&url),
        )
        .await
        .expect("the engine starts");
        assert_eq!(
            core.wait_backlog_settled().await,
            BacklogOutcome::Settled,
            "precondition: every endpoint answered, so the ONLY thing that can change \
             the verdict below is the pause"
        );
        let settled = open_endpoints(&core)
            .await
            .expect("the start opened its window");

        core.pause_subscriptions().await.expect("pause");

        assert_eq!(
            core.processor
                .wait_backlog_settled(&settled, BURST_BACKLOG_WAIT)
                .await,
            BacklogOutcome::Settled,
            "control: the endpoints themselves are still marked settled, so a wait that \
             read that set WOULD answer Settled"
        );
        assert_eq!(
            core.wait_backlog_settled().await,
            BacklogOutcome::TimedOut,
            "no REQ named by that set is live anymore: a wait between a pause and the \
             next open must promise nothing"
        );

        let _ = core.stop().await;
    }

    /// A core that has opened no burst at all never answers `Settled`.
    ///
    /// The reason the failed-open path may not simply CLEAR the endpoint set: an
    /// EMPTY expectation settles immediately by design (a non-fold burst on a
    /// circle-less session opens nothing and must not wait), so "no burst is
    /// open" and "a burst that legitimately opened no endpoint" have to be two
    /// different states, not one empty vector.
    #[tokio::test]
    async fn a_core_that_opened_no_burst_never_reports_a_settle() {
        let (core, _dir) = build_core();
        assert_eq!(
            core.wait_backlog_settled().await,
            BacklogOutcome::TimedOut,
            "a wait on a core that never opened a burst must promise nothing"
        );
    }

    /// Makes `relay` refuse every REQ and CLOSE from now on, in place, keeping
    /// what it holds registered: with no read capability, `send_msg` refuses
    /// both before the socket. Not a ban, which races the connection task the
    /// way [`refuse_for_good`] says, and not the replacement that keeps it from
    /// racing, which would drop the registrations.
    fn refuse_reqs_in_place(relay: &nostr_sdk::prelude::Relay) {
        relay
            .capabilities()
            .remove(nostr_sdk::prelude::RelayCapabilities::READ);
        assert!(
            !relay.capabilities().can_read(),
            "premise: no read capability left"
        );
    }

    /// Starts `core` with each of `circles` past the first a dynamic singleton,
    /// under its own id on the one relay object at `url`: only then can a
    /// failure there be partial.
    async fn start_with_several_reqs(
        core: &LiveSyncCore,
        circles: &[CircleSpec],
        url: &str,
    ) -> nostr_sdk::prelude::Relay {
        core.start(&circles[..1], &[url.to_owned()])
            .await
            .expect("session starts");
        for circle in &circles[1..] {
            core.subscribe_circle(circle)
                .await
                .expect("the circle subscribes");
        }
        let relay = core
            .client
            .relay(url)
            .await
            .ok()
            .flatten()
            .expect("the session registered its relay");
        assert!(
            relay.subscriptions().await.len() > 1,
            "premise: several registrations on the one relay, so a failure there \
             can be partial"
        );
        relay
    }

    /// The post-condition sweep clears what a partial `unsubscribe_all` leaves
    /// behind.
    ///
    /// `InnerRelay::unsubscribe_all` `?`-propagates the FIRST per-relay send
    /// error, so on a non-operational relay every LATER id stays REGISTERED —
    /// and a dial in flight on that object replays those OLD REQs through the
    /// pool's own `resubscribe()` once its socket is up, ahead of anything the
    /// next burst issues. A stale REQ's `EOSE` would then consume the new
    /// generation's advance for a window it never asked for.
    ///
    /// The control arm runs the bare `unsubscribe_all` on the identical shape and
    /// asserts a leftover really is produced — without it this test would pass on
    /// a relay where nothing was left over and prove nothing.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_partial_unsubscribe_all_is_swept_before_disconnect() {
        let _ = crate::relay::allow_ws_loopback_for_test();
        let relay = nostr_sdk::local_relay::MockRelay::run()
            .await
            .expect("mock relay starts");
        let url = relay.url().await.to_string();
        let circles: Vec<CircleSpec> = ["11", "22", "33", "44"]
            .iter()
            .map(|h| CircleSpec {
                group_id_hex: h.repeat(32),
                relays: vec![url.clone()],
            })
            .collect();

        // ── Control: the crate behaviour this sweep exists for.
        {
            let (control, _control_dir) = build_core();
            keep_rows(&control, &[0x11, 0x22, 0x33, 0x44]);
            let control_relay = start_with_several_reqs(&control, &circles, &url).await;
            refuse_reqs_in_place(&control_relay);
            assert!(
                control_relay.unsubscribe_all().await.is_err(),
                "a relay refusing every CLOSE must make unsubscribe_all fail — otherwise \
                 the leftover this test is about cannot arise and the assertion below is \
                 vacuous"
            );
            assert!(
                !control_relay.subscriptions().await.is_empty(),
                "...and the failure must LEAVE ids registered: that residue is what a \
                 dial in flight would replay through resubscribe() ahead of the next \
                 burst's REQs"
            );
            let _ = control.stop().await;
        }

        // ── The pause: same shape, and the pool view must end EMPTY.
        let (core, _dir) = build_core();
        keep_rows(&core, &[0x11, 0x22, 0x33, 0x44]);
        refuse_reqs_in_place(&start_with_several_reqs(&core, &circles, &url).await);

        core.pause_subscriptions().await.expect("pause");
        assert_eq!(
            core.pool_subscription_count().await,
            0,
            "the post-condition sweep must unsubscribe every id a partial \
             unsubscribe_all left registered, so nothing survives for a dial in \
             flight to replay through resubscribe()"
        );

        let _ = core.stop().await;
    }

    /// A stale relay-side REQ can never precede the burst's own.
    ///
    /// Models F27: a registration under the SAME sub-id carrying an OLDER
    /// `since` is live at pause time — the residue a partial `unsubscribe_all`
    /// leaves, and precisely what a dial in flight replays through
    /// the relay pool's own `resubscribe()` once its socket is up, AHEAD of
    /// anything the session issues. If it were
    /// served first, its `EOSE` would consume the burst's fresh generation and
    /// advance the cursor for a window the burst never asked for.
    ///
    /// The pause must therefore leave NOTHING registered, and the first REQ the
    /// relay admits after the burst opens must carry the SESSION's `since`.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_stale_relay_side_req_never_precedes_the_bursts_own_req() {
        let _ = crate::relay::allow_ws_loopback_for_test();
        let (_relay, url, recorded) = recording_relay().await;
        let hex = "7a".repeat(32);
        let (core, _dir) = build_core();
        keep_rows(&core, &[0x7a]);
        core.start(
            &[CircleSpec {
                group_id_hex: hex.clone(),
                relays: vec![url.clone()],
            }],
            &[],
        )
        .await
        .expect("session starts");
        assert_eq!(core.wait_backlog_settled().await, BacklogOutcome::Settled);
        let sub_id = core.active.read().await.as_ref().unwrap().group_subs[0]
            .sub_id
            .clone();

        // Plant the stale registration while the socket is still LIVE, so it is
        // REGISTERED in the pool (the state `resubscribe()` replays from) rather
        // than merely queued on a dead relay's outbound channel.
        let stale_since = nostr::prelude::Timestamp::from(1_000_u64);
        let planted = group_filter(std::slice::from_ref(&hex), 1_000);
        // The pool registers an id once per relay: the session's own goes
        // first.
        close_where_held(&core.client, &sub_id).await;
        core.client
            .subscribe(ReqTarget::manual([(url.as_str(), vec![planted])]))
            .with_id(sub_id.clone())
            .await
            .expect("the stale registration is planted");
        assert!(
            core.pool_subscription_count().await > 0,
            "the fixture must really have registered something, or the pause below \
             sweeps nothing and this test proves nothing"
        );
        // Wait for the RELAY to have served the planted REQ before clearing the
        // record, so the clear below cannot race it and leave the stale REQ
        // looking like the burst's own.
        assert!(
            poll_until(|| {
                recorded
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .iter()
                    .any(|f| f.since == Some(stale_since))
            })
            .await,
            "the planted stale REQ must reach the relay, or there is nothing for the \
             burst's REQ to be ahead of"
        );

        core.pause_subscriptions().await.expect("pause");
        assert_eq!(
            core.pool_subscription_count().await,
            0,
            "the pause must leave NOTHING for resubscribe() to replay ahead of the next \
             burst's REQ"
        );
        recorded
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();

        core.open_background_burst().await.expect("burst opens");
        assert_eq!(core.wait_backlog_settled().await, BacklogOutcome::Settled);

        // A relay not yet connected when the burst asked is left out of what
        // the burst waits on, and takes its REQ once it connects.
        assert!(
            poll_until(|| !recorded
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .is_empty())
            .await,
            "the burst's open must have made the relay serve at least one REQ"
        );
        let first = recorded
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .first()
            .cloned()
            .expect("the relay served a REQ");
        assert!(
            first.since.is_some_and(|since| since > stale_since),
            "the FIRST REQ the relay admits after a burst open must carry the SESSION's \
             `since`, never a stale registration's: served first, its EOSE would consume \
             the burst's generation for a window the burst never asked for"
        );

        let _ = core.stop().await;
    }

    /// A pause emits exactly one `Paused`, and no `Disconnected` at all.
    ///
    /// The pause terminates every relay by design. Surfacing those transitions
    /// would have the health model stamp a "disconnected since" and — a burst
    /// interval can be as long as the receive-silence threshold — confirm a relay
    /// outage on a deliberate pause, i.e. tell the user sharing is broken every
    /// couple of minutes while it is working exactly as designed.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn pause_emits_paused_not_disconnected() {
        let _ = crate::relay::allow_ws_loopback_for_test();
        let relay = nostr_sdk::local_relay::MockRelay::run()
            .await
            .expect("mock relay starts");
        let url = relay.url().await.to_string();
        let (core, _dir) = build_core();
        keep_rows(&core, &[0x5c]);
        core.start(
            &[CircleSpec {
                group_id_hex: "5c".repeat(32),
                relays: vec![url.clone()],
            }],
            &[],
        )
        .await
        .expect("session starts");

        let mut bus = core.bus().subscribe();
        core.pause_subscriptions().await.expect("pause");

        // Drain everything the pause produced. The monitor is a separate task, so
        // the drain is bounded by a status the pause itself emits LAST: once
        // `Paused` is seen, keep reading until the bus is momentarily empty.
        let mut paused = 0usize;
        let mut disconnected = 0usize;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline {
            match tokio::time::timeout(Duration::from_millis(200), bus.recv()).await {
                Ok(Ok(LiveSyncEvent::Status { reason })) => match reason {
                    SyncStatusReason::Paused => paused += 1,
                    SyncStatusReason::Disconnected => disconnected += 1,
                    _ => {}
                },
                Ok(Ok(_)) => {}
                Ok(Err(_)) => break,
                // Nothing more in flight; the monitor has had its chance.
                Err(_) => {
                    if paused > 0 {
                        break;
                    }
                }
            }
        }

        assert_eq!(paused, 1, "a pause must emit exactly one Paused");
        assert_eq!(
            disconnected, 0,
            "and NO Disconnected: the relays this pause terminated were terminated on \
             purpose, and a health model fed those would confirm a relay outage on a \
             deliberate pause"
        );

        let _ = core.stop().await;
    }

    /// The health tick short-circuits while paused — the single most important
    /// gate in the burst design.
    ///
    /// A paused pool is `Idle` across the board, which
    /// `health_needs_resubscribe` reads as "dropped". A tick that reached the
    /// probe would therefore call `resume_after_background` and silently re-open
    /// standing REQs in the background, undoing the pause on a 15-minute timer.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn maintain_subscription_health_while_paused_reports_paused_and_touches_no_socket() {
        let _ = crate::relay::allow_ws_loopback_for_test();
        let relay = nostr_sdk::local_relay::MockRelay::run()
            .await
            .expect("mock relay starts");
        let url = relay.url().await.to_string();
        let (core, _dir) = build_core();
        keep_rows(&core, &[0x9e]);
        core.start(
            &[CircleSpec {
                group_id_hex: "9e".repeat(32),
                relays: vec![url.clone()],
            }],
            &[],
        )
        .await
        .expect("session starts");
        core.pause_subscriptions().await.expect("pause");

        let outcome = core
            .maintain_subscription_health(Claim::Foreground)
            .await
            .expect("the tick must not error while paused");
        assert_eq!(outcome.action, HealthAction::Paused);
        assert_eq!(
            (outcome.relays_total, outcome.relays_disconnected),
            (0, 0),
            "the tick must not even SNAPSHOT the pool: reporting its real \
             all-Idle counters would publish a relay-outage-shaped snapshot for a \
             deliberate pause"
        );
        assert_eq!(
            core.pool_subscription_count().await,
            0,
            "and above all it must not have re-opened a REQ — that is the silent undo \
             this gate exists to prevent"
        );
        assert!(core.is_paused(), "the session is still paused afterwards");

        let _ = core.stop().await;
    }

    /// A tick already INSIDE the probe when a pause lands must not re-open the
    /// session.
    ///
    /// The gate before the probe cannot reach it: the call is in flight, and
    /// nothing above cancels one. Such a tick then reads the pause's own
    /// all-`Idle` pool as "every relay dropped" and — before the second
    /// gate — re-anchored the WHOLE session: standing REQs, a socket, the 55 s
    /// pinger and the 96-hour `#p` inbox REQ, at an instant that is not a
    /// publish. A pause that drove no burst has no next burst to close that
    /// again, so what it leaves behind is unbounded.
    ///
    /// Deterministic, with no sleep and no scheduling assumption. The tick's
    /// future is polled ONCE, in this task: everything ahead of the probe is
    /// synchronous, so a single poll is proof the first gate has already run and
    /// passed, and it parks inside the probe on the `active` read this test
    /// holds shut. The pause — which never touches `active` — then runs to
    /// completion, and only afterwards is the probe released.
    ///
    /// The test takes the lifecycle lock BEFORE `active`, as every production
    /// path does, and the pause runs under that acquisition. Taken the other
    /// way round it deadlocks whenever the repair task, woken by the start's
    /// own connect, holds the lifecycle lock while it waits to read `active`
    /// (CI run 42134143952: six hours, under coverage).
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_health_tick_inside_the_probe_when_a_pause_lands_reopens_nothing() {
        let _ = crate::relay::allow_ws_loopback_for_test();
        let relay = nostr_sdk::local_relay::MockRelay::run()
            .await
            .expect("mock relay starts");
        let url = relay.url().await.to_string();
        let (core, _dir) = build_core();
        keep_rows(&core, &[0x6b]);
        core.start(
            &[CircleSpec {
                group_id_hex: "6b".repeat(32),
                relays: vec![url.clone()],
            }],
            &[],
        )
        .await
        .expect("session starts");
        assert!(
            !core.is_paused(),
            "the tick must set off from a LIVE session, or the gate before the probe \
             would answer for it and this would prove nothing"
        );
        assert!(
            core.pool_subscription_count().await > 0,
            "precondition: the session holds the REQs a re-open would put back"
        );

        // `probe_subscriptions` reads the active session first, so this is where
        // the tick parks.
        let lifecycle = core.lifecycle.lock().await;
        let active = core.active.write().await;
        let mut tick = std::pin::pin!(core.maintain_subscription_health(Claim::Foreground));
        assert!(
            futures::poll!(tick.as_mut()).is_pending(),
            "one poll must carry the tick past the pre-probe gate and INTO the probe. \
             A `Ready` here would mean it answered without probing, and everything \
             below would be measuring the gate this test is not about"
        );

        core.pause_locked(&lifecycle).await.expect("pause");
        drop(active);
        drop(lifecycle);

        let outcome = tick.await.expect("the tick must not error");
        assert_eq!(
            outcome.action,
            HealthAction::Paused,
            "the tick must answer from the state it is deciding in, not from the one \
             its probe found"
        );
        assert_eq!(
            core.pool_subscription_count().await,
            0,
            "and above all re-open no REQ: a standing subscription put back here has \
             nothing left to close it — this pause drove no burst"
        );
        assert_eq!(
            core.relay_health().await.connected,
            0,
            "and no socket, which is the other half of the residual: a re-anchor \
             reconnects the pool and the crate's 55 s pinger keeps the radio awake"
        );
        assert!(core.is_paused(), "the pause must still stand afterwards");

        let _ = core.stop().await;
    }

    /// Subscribing a circle while paused updates the MODEL and opens nothing.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn subscribe_circle_while_paused_updates_the_model_but_opens_nothing() {
        let _ = crate::relay::allow_ws_loopback_for_test();
        let relay = nostr_sdk::local_relay::MockRelay::run()
            .await
            .expect("mock relay starts");
        let url = relay.url().await.to_string();
        let (core, _dir) = build_core();
        keep_rows(&core, &[0xa1, 0xb2]);
        core.start(
            &[CircleSpec {
                group_id_hex: "a1".repeat(32),
                relays: vec![url.clone()],
            }],
            &[],
        )
        .await
        .expect("session starts");
        core.pause_subscriptions().await.expect("pause");

        let added = "b2".repeat(32);
        core.subscribe_circle(&CircleSpec {
            group_id_hex: added.clone(),
            relays: vec![url.clone()],
        })
        .await
        .expect("a paused subscribe must succeed, not fail closed");

        assert!(
            core.live_group_subs_for_test()
                .await
                .iter()
                .any(|(_, _, hexes)| hexes.contains(&added)),
            "the circle must be in the live model, or the next burst will not open it"
        );
        assert_eq!(
            core.pool_subscription_count().await,
            0,
            "...and NOTHING may be opened: a REQ here would put a standing subscription \
             back on the wire between publish ticks, which is the whole thing the pause \
             removes"
        );
        assert!(
            core.router
                .read()
                .await
                .lookup(&url, &SubscriptionId::new("x"))
                .is_none(),
            "a router with no REQ behind it can only mislead"
        );

        let _ = core.stop().await;
    }

    /// A circle subscribed while paused must have its cursor SEEDED.
    ///
    /// Without the seed the next burst's `bucket_since` reads an unset cursor as
    /// `unwrap_or(0)` and issues a `since = 0` REQ — this circle's entire
    /// history, replayed into a background wake.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn subscribe_circle_while_paused_seeds_the_cursor_so_the_next_burst_never_asks_since_zero(
    ) {
        let _ = crate::relay::allow_ws_loopback_for_test();
        let (_relay, url, recorded) = recording_relay().await;
        let (core, _dir) = build_core();
        keep_rows(&core, &[0xc3, 0xd4]);
        core.start(
            &[CircleSpec {
                group_id_hex: "c3".repeat(32),
                relays: vec![url.clone()],
            }],
            &[],
        )
        .await
        .expect("session starts");
        core.pause_subscriptions().await.expect("pause");

        let added = "d4".repeat(32);
        core.subscribe_circle(&CircleSpec {
            group_id_hex: added.clone(),
            relays: vec![url.clone()],
        })
        .await
        .expect("paused subscribe");

        let seeded = core
            .circle
            .read_sync_cursor(&group_cursor_stream(&added))
            .expect("cursor read")
            .expect("a paused subscribe MUST seed the cursor");
        assert!(seeded > 0, "a seeded cursor is never zero");

        recorded
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        core.open_background_burst().await.expect("burst opens");
        // The barrier, not a sleep: an open returns once the pool ACCEPTED the
        // REQ, which is strictly before the relay has served it and run the
        // recording policy. `Settled` means every endpoint EOSE'd, i.e. the
        // relay has provably served both REQs and recorded their filters.
        assert_eq!(core.wait_backlog_settled().await, BacklogOutcome::Settled);

        let floors: Vec<u64> = recorded
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter_map(|f| f.since.map(|s| s.as_secs()))
            .collect();
        assert!(
            !floors.is_empty(),
            "the burst must have made the relay serve REQs, or this proves nothing"
        );
        assert!(
            floors.iter().all(|since| *since > 0),
            "no REQ may ask `since = 0`: an unseeded cursor would replay the circle's \
             whole history into a background wake. Floors seen: {floors:?}"
        );

        let _ = core.stop().await;
    }

    /// A pause completes within the lifecycle bound even when the worker is dead.
    ///
    /// A dead worker never acks the marker, and an unbounded wait here would hold
    /// the lifecycle lock forever — which `stop` also needs, so logout would hang
    /// with the Rule-14 guard held. The fallback clears the router directly.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn pause_subscriptions_completes_within_the_lifecycle_bound_when_the_worker_is_dead() {
        let _ = crate::relay::allow_ws_loopback_for_test();
        let relay = nostr_sdk::local_relay::MockRelay::run()
            .await
            .expect("mock relay starts");
        let url = relay.url().await.to_string();
        let hex = "e5".repeat(32);
        let (core, _dir) = build_core();
        keep_rows(&core, &[0xe5]);
        core.start(
            &[CircleSpec {
                group_id_hex: hex.clone(),
                relays: vec![url.clone()],
            }],
            &[],
        )
        .await
        .expect("session starts");
        settle_eose_anchor(&core, &hex).await;

        // The FA C6 class: the ingest worker has exited and can never ack.
        core.wedged.store(true, Ordering::Release);

        let started = tokio::time::Instant::now();
        core.pause_subscriptions()
            .await
            .expect("a wedged worker must not fail the pause");
        let elapsed = tokio::time::Instant::now() - started;
        assert!(
            elapsed < RELAY_LIFECYCLE_OP_TIMEOUT,
            "the pause must short-circuit on `wedged` rather than wait out the bound: \
             it took {elapsed:?}"
        );
        assert!(
            core.router.read().await.is_empty(),
            "the fallback must clear the router directly when the worker cannot"
        );
        assert!(
            core.processor.all_advances_consumed(),
            "...and burn every open generation's advance (note_delivery_gap), or the \
             next EOSE would advance a cursor over events the dead worker never applied"
        );

        // Rule 14: a later `stop` must not hang on the lock this pause held.
        assert!(
            tokio::time::timeout(Duration::from_secs(20), core.stop())
                .await
                .is_ok(),
            "a stop after a wedged pause must not hang — that is a logout hang with the \
             Rule-14 LiveSessionGuard still held"
        );
    }

    /// The pause DRAINS the intake before it clears the router — Security Rule 12
    /// at the `pause_subscriptions` level.
    ///
    /// The companion to
    /// `supervisor::a_pause_marker_drains_every_queued_event_before_the_router_is_cleared`,
    /// which pins the WORKER's half. This one pins the CALLER's: a pause that
    /// cleared the router itself — instead of sending a marker through the intake
    /// queue and waiting for the ack — drops every event still queued from this
    /// burst's own replay. Downloaded backlog, discarded silently and
    /// permanently, because the generation's advance is burned in the same
    /// breath and the catch-up sweep re-derives its floor from the same cursor.
    ///
    /// Deterministic by construction: the events are queued BEFORE the pause is
    /// called, so "the marker is behind the backlog" is a fact about the channel.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn pause_subscriptions_drains_the_intake_before_it_clears_the_router() {
        // How much backlog is queued ahead of the pause.
        const QUEUED: usize = 12;

        let _ = crate::relay::allow_ws_loopback_for_test();
        let relay = nostr_sdk::local_relay::MockRelay::run()
            .await
            .expect("mock relay starts");
        let url = relay.url().await.to_string();
        let hex = "2b".repeat(32);
        let (core, _dir) = build_core();
        keep_rows(&core, &[0x2b]);
        let mut bus = core.bus().subscribe();
        core.start(
            &[CircleSpec {
                group_id_hex: hex.clone(),
                relays: vec![url.clone()],
            }],
            &[],
        )
        .await
        .expect("session starts");
        let sub_id = core.active.read().await.as_ref().unwrap().group_subs[0]
            .sub_id
            .clone();
        assert_eq!(core.wait_backlog_settled().await, BacklogOutcome::Settled);

        // Queue the backlog straight onto the intake, so the test controls
        // exactly what is outstanding when the pause runs. The `#[cfg(test)]`
        // panic seam inside `process_group_event` is the per-event delivery
        // oracle: reaching it proves the worker ROUTED that event. (Scary panic
        // messages on stderr are expected.)
        let tx = core
            .intake
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .expect("a started session retains its intake sender");
        for _ in 0..QUEUED {
            tx.send(crate::relay::live_sync::supervisor::RawSignal::Event(
                Box::new(crate::relay::live_sync::supervisor::RawEvent {
                    pool: PlaneKind::Group,
                    relay_url: RelayUrl::parse(&url).expect("relay url"),
                    subscription_id: sub_id.clone(),
                    event: nostr::prelude::EventBuilder::new(
                        nostr::prelude::Kind::Custom(445),
                        "__panic_for_test__",
                    )
                    .tags([nostr::prelude::Tag::custom("h", [hex.clone()])])
                    .finalize(&Keys::generate())
                    .expect("sign"),
                }),
            ))
            .await
            .expect("the intake accepts the backlog");
        }

        core.pause_subscriptions().await.expect("pause");

        // Every queued event must already have been routed by the time the pause
        // returned: that is the whole content of the marker's ack.
        let mut seen = 0usize;
        while let Ok(Ok(ev)) = tokio::time::timeout(Duration::from_millis(200), bus.recv()).await {
            if matches!(
                ev,
                LiveSyncEvent::Status {
                    reason: SyncStatusReason::Unprocessable
                }
            ) {
                seen += 1;
            }
        }
        assert_eq!(
            seen, QUEUED,
            "every event queued when the pause began must be routed BEFORE the router \
             is cleared. A pause that clears the router itself drops whatever is still \
             queued behind the marker — downloaded backlog, discarded silently and \
             permanently (Security Rule 12)"
        );

        let _ = core.stop().await;
    }

    /// The pause BLOCKS on the in-flight publish gauge before it disconnects.
    ///
    /// Security Rule 13's structural half, tested on the gauge itself rather
    /// than through a scenario — because today no scenario can distinguish it.
    /// The gauge is the authoritative check AT THE INSTANT OF DISCONNECT,
    /// covering the marker fallback path (a wedged worker acks nothing), and the
    /// ms window between `settle_before_pause` returning and the pause reaching
    /// its disconnect.
    ///
    /// Deletion of the gauge makes this red at the first assertion. The
    /// companion source gate is
    /// `security_rule_gates::rule13_a_burst_never_pauses_with_a_pending_publish_outstanding`.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn pause_subscriptions_blocks_on_the_in_flight_publish_gauge() {
        let _ = crate::relay::allow_ws_loopback_for_test();
        let relay = nostr_sdk::local_relay::MockRelay::run()
            .await
            .expect("mock relay starts");
        let url = relay.url().await.to_string();
        let (core, _dir) = build_core();
        keep_rows(&core, &[0x3d]);
        let core = Arc::new(core);
        core.start(
            &[CircleSpec {
                group_id_hex: "3d".repeat(32),
                relays: vec![url.clone()],
            }],
            &[],
        )
        .await
        .expect("session starts");

        // A publish is between SEND and OK, held on the REAL production gauge.
        let gauge = hold_the_gauge_alone(&core).await;

        let pausing = Arc::clone(&core);
        let pause = tokio::spawn(async move { pausing.pause_subscriptions().await });

        // The pause must NOT complete. Deterministic: nothing releases the gauge
        // during this window, so no amount of scheduling can finish the call.
        assert!(
            tokio::time::timeout(Duration::from_secs(2), async {
                while !pause.is_finished() {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .is_err(),
            "the pause must block while a publish is between SEND and OK: the relay \
             may already have stored and served that commit while the drive records \
             the attempt as unanswered (Security Rule 13)"
        );
        assert!(
            core.relay_health().await.connected > 0,
            "...and it must not have disconnected either: the block is the point, not \
             the return value"
        );

        // Release it: the pause must then complete promptly, which is what proves
        // the assertion above observed the GAUGE rather than a hang.
        drop(gauge);
        pause
            .await
            .expect("the pause task must not panic")
            .expect("the pause must succeed once the publish resolves");
        assert_eq!(core.pool_subscription_count().await, 0);

        let _ = core.stop().await;
    }

    /// Holds the in-flight publish gauge as the one call counted: a drive is
    /// counted only while it holds the host, so none is while the host is
    /// held for the reading.
    async fn hold_the_gauge_alone(core: &LiveSyncCore) -> impl Drop + '_ {
        let held = core.circle.host().reading().await.expect("a runtime");
        assert_eq!(core.in_flight_publishes(), 0);
        let gauge = core.processor.hold_publish_for_test();
        assert_eq!(core.in_flight_publishes(), 1);
        drop(held);
        gauge
    }

    /// A network change's pause BLOCKS on the in-flight publish gauge before
    /// it cuts a socket, as every pause does (Security Rule 13): the change
    /// re-dials, but never between a commit's SEND and its OK.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_network_change_blocks_on_the_in_flight_publish_gauge() {
        let _ = crate::relay::allow_ws_loopback_for_test();
        let relay = nostr_sdk::local_relay::MockRelay::run()
            .await
            .expect("mock relay starts");
        let url = relay.url().await.to_string();
        let (core, _dir) = build_core();
        keep_rows(&core, &[0x3d]);
        let core = Arc::new(core);
        core.start(
            &[CircleSpec {
                group_id_hex: "3d".repeat(32),
                relays: vec![url.clone()],
            }],
            &[],
        )
        .await
        .expect("session starts");

        let gauge = hold_the_gauge_alone(&core).await;

        let changing = Arc::clone(&core);
        let change = tokio::spawn(async move {
            changing
                .reconnect_after_network_change(Claim::Foreground)
                .await
        });

        // Deterministic: nothing releases the gauge during this window.
        assert!(
            tokio::time::timeout(Duration::from_secs(2), async {
                while !change.is_finished() {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .is_err(),
            "a network change must not re-dial while a publish is between SEND and OK: \
             the relay may already hold that commit while the drive records the attempt \
             as unanswered (Security Rule 13)"
        );
        assert!(
            core.relay_health().await.connected > 0,
            "...and it must not have cut a socket either"
        );

        drop(gauge);
        change
            .await
            .expect("the change task must not panic")
            .expect("the change must re-open the session once the publish resolves");
        assert!(!core.is_paused());
        assert!(core.pool_subscription_count().await > 0);

        let _ = core.stop().await;
    }

    /// A network change, once it has re-opened the session, tells the repair
    /// task the network is back, so what a pending record could not reach is
    /// due again; a change no lifecycle claims tells it nothing.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_network_change_tells_the_repair_task_the_network_is_back() {
        let _ = crate::relay::allow_ws_loopback_for_test();
        let relay = nostr_sdk::local_relay::MockRelay::run()
            .await
            .expect("mock relay starts");
        let url = relay.url().await.to_string();
        let (core, _dir) = build_core();
        keep_rows(&core, &[0x3d]);
        core.start(
            &[CircleSpec {
                group_id_hex: "3d".repeat(32),
                relays: vec![url],
            }],
            &[],
        )
        .await
        .expect("session starts");
        assert_eq!(core.repair.network_backs(), 0, "nothing came back yet");

        assert!(matches!(
            core.reconnect_after_network_change(Claim::Nothing).await,
            Err(LiveSyncError::NotForeground)
        ));
        assert_eq!(core.repair.network_backs(), 0);

        core.reconnect_after_network_change(Claim::Foreground)
            .await
            .expect("the change re-opens the session");
        assert!(!core.is_paused());
        assert_eq!(core.repair.network_backs(), 1);

        let _ = core.stop().await;
    }

    /// Lists one circle at one relay in the session's model, as a start
    /// would: what a NIP-77 pass reads its routes from.
    async fn list_one_route(core: &LiveSyncCore) {
        keep_rows(core, &[0x3d]);
        *core.active.write().await = Some(ActiveSession {
            group_subs: vec![LiveGroupSub {
                sub_id: SubscriptionId::new("s_group_0"),
                relays: vec!["wss://relay.example.com".to_owned()],
                group_ids_hex: HashSet::from(["3d".repeat(32)]),
            }],
            inbox_relays: Vec::new(),
            inbox_sub_id: SubscriptionId::new("s_inbox"),
        });
    }

    /// A drive pass stalled in its local work — on the MLS session, before
    /// any call is marked — holds neither the pause nor the lifecycle lock:
    /// the pause waits for the relay calls under way, each bounded by its own
    /// deadline, and this pass has none. Counted for its whole pass, it held
    /// both for as long as the stall lasted, and with the lock every resume,
    /// open and claim.
    #[tokio::test(start_paused = true)]
    async fn a_drive_pass_stalled_on_the_session_holds_neither_the_pause_nor_the_lifecycle_lock() {
        let (core, _dir) = build_core();
        core.processor.for_test().set_background_burst(true);
        let held = core.circle.host().reading().await.expect("a runtime");
        let pass = core.processor.for_test().drive_due();
        tokio::pin!(pass);
        assert!(
            futures::poll!(&mut pass).is_pending(),
            "premise: the pass waits on the session",
        );
        assert_eq!(
            core.in_flight_publishes(),
            0,
            "a pass with no relay call under way was counted as one",
        );
        assert!(
            tokio::time::timeout(RELAY_LIFECYCLE_OP_TIMEOUT * 8, core.pause_subscriptions())
                .await
                .is_ok(),
            "the pause waited on a pass's local work",
        );
        assert!(
            core.lifecycle.try_lock().is_ok(),
            "the pause left the lifecycle lock held",
        );

        drop(held);
        pass.await;
        assert!(
            tokio::time::timeout(
                RELAY_LIFECYCLE_OP_TIMEOUT * 8,
                core.resume_after_background(Claim::Foreground),
            )
            .await
            .is_ok(),
            "a resume could not enter after the pass ended",
        );
        assert_eq!(core.drive_pool_connected_relays().await, Some(0));
    }

    /// A NIP-77 pass stalled in its one wait before the dial — its read of
    /// the session's model, here behind a writer — holds no pause, and dials
    /// nothing once the pause has overtaken it — not even in the burst
    /// opened after that pause, which serves the lifecycle the pass began
    /// for, in a stretch it did not begin in. Without the pause, the same pass
    /// dials its route's relay: the route is real.
    #[tokio::test(start_paused = true)]
    async fn a_negentropy_pass_stalled_before_its_dial_holds_no_pause_and_dials_nothing_after_it() {
        let (control, _control_dir) = build_core();
        list_one_route(&control).await;
        control.processor.for_test().set_background_burst(true);
        let dialled = RelayManager::new();
        reconcile_live(
            &control.processor,
            &control.active,
            &dialled,
            Duration::ZERO,
            Lifecycle::Burst,
        )
        .await;
        assert!(
            !dialled.get_relay_status().await.is_empty(),
            "premise: with no pause the pass dials its route's relay",
        );

        let (core, _dir) = build_core();
        list_one_route(&core).await;
        core.processor.for_test().set_background_burst(true);
        let pool = RelayManager::new();
        let held = core.active.write().await;
        let pass = reconcile_live(
            &core.processor,
            &core.active,
            &pool,
            Duration::ZERO,
            Lifecycle::Burst,
        );
        tokio::pin!(pass);
        assert!(
            futures::poll!(&mut pass).is_pending(),
            "premise: the pass waits on the session's model before its dial",
        );
        assert_eq!(core.in_flight_publishes(), 0);
        assert!(
            tokio::time::timeout(RELAY_LIFECYCLE_OP_TIMEOUT * 8, core.pause_subscriptions())
                .await
                .is_ok(),
            "the pause waited on a NIP-77 pass's reads",
        );
        assert!(core.lifecycle.try_lock().is_ok());

        core.processor.for_test().set_background_burst(true);
        drop(held);
        pass.await;
        assert!(
            pool.get_relay_status().await.is_empty(),
            "a pass the pause overtook dialled in the burst after it",
        );
        assert_eq!(core.in_flight_publishes(), 0);
    }

    /// A settle waits for the pass a call belongs to only within the wake: a
    /// pass stalled in its local work holds no socket, so it holds the settle
    /// no longer than what is left of the wake, and its retry is the next
    /// wake's.
    #[tokio::test(start_paused = true)]
    async fn a_pass_stalled_in_local_work_holds_the_settle_no_longer_than_the_wake() {
        let (core, _dir) = build_core();
        core.processor.for_test().set_background_burst(true);
        let held = core.circle.host().reading().await.expect("a runtime");
        let pass = core.processor.for_test().drive_due();
        tokio::pin!(pass);
        assert!(futures::poll!(&mut pass).is_pending());
        let settle = core.settle_before_pause_with(BURST_SETTLE_WINDOW, BURST_SETTLE_CAP);
        tokio::pin!(settle);
        assert!(
            futures::poll!(&mut settle).is_pending(),
            "the settle did not wait for the pass under way",
        );
        tokio::time::advance(Duration::from_millis(RESUME_BUDGET_MS / 2)).await;
        assert!(futures::poll!(&mut settle).is_pending());
        tokio::time::advance(Duration::from_millis(RESUME_BUDGET_MS / 2 + 1)).await;
        assert!(
            futures::poll!(&mut settle).is_ready(),
            "a pass stalled in local work held the settle past the wake",
        );
        assert!(futures::poll!(&mut pass).is_pending());
        drop(held);
        pass.await;
    }

    /// A drive or NIP-77 pass that outlives its wake is said once each, in
    /// fixed words that name no circle, relay or key; a pass that ends in time
    /// says nothing.
    #[tokio::test(start_paused = true)]
    async fn a_pass_past_its_wake_is_said_once_and_names_nothing() {
        let (core, _dir) = build_core();
        list_one_route(&core).await;
        core.processor.for_test().set_background_burst(true);
        let pool = RelayManager::new();
        let quiet = crate::test_log::capture_log_lines(drive_once(&core.processor)).await;
        assert!(
            !quiet.iter().any(|line| line.contains("outlived")),
            "a pass that ended in time was said to have outlived its wake: {quiet:?}",
        );

        let lines = crate::test_log::capture_log_lines(async {
            // The drive waits on the session, the NIP-77 pass on the
            // session's model.
            let held = core.circle.host().reading().await.expect("a runtime");
            let model = core.active.write().await;
            let drive = drive_once(&core.processor);
            tokio::pin!(drive);
            let reconcile = reconcile_live(
                &core.processor,
                &core.active,
                &pool,
                Duration::ZERO,
                Lifecycle::Burst,
            );
            tokio::pin!(reconcile);
            assert!(futures::poll!(&mut drive).is_pending());
            assert!(futures::poll!(&mut reconcile).is_pending());
            tokio::time::advance(PASS_OVERRUN).await;
            assert!(futures::poll!(&mut drive).is_pending());
            assert!(futures::poll!(&mut reconcile).is_pending());
            // Ended before either wakes, so the NIP-77 pass dials nothing.
            core.processor.for_test().leave_foreground();
            drop((held, model));
            // Together: the session is handed to its waiters in turn, polled
            // or not.
            tokio::join!(drive, reconcile);
        })
        .await;
        for said in [
            "[live_sync] drive: a pass outlived its wake budget",
            "[live_sync] reconcile: a pass outlived its wake budget",
        ] {
            assert_eq!(
                lines.iter().filter(|line| *line == said).count(),
                1,
                "{said:?} was not said exactly once: {lines:?}",
            );
        }
        for planted in [
            "3d".repeat(32),
            "relay.example.com".to_owned(),
            core.own_pubkey.to_hex(),
        ] {
            assert!(
                !lines.iter().any(|line| line.contains(&planted)),
                "a captured line names what it must not: {lines:?}",
            );
        }
        assert!(pool.get_relay_status().await.is_empty());
    }

    /// A repair armed while paused is DEFERRED, never consumed — and it opens
    /// nothing.
    ///
    /// The gate has to sit in `run_repair` BEFORE `take_due`, not inside
    /// `reissue`. `take_due` clears `due_at`, bumps `attempts` and arms the next
    /// backoff, so a gate one call later would CONSUME the pending re-issue: the
    /// repair is then silently forgotten rather than deferred, and the endpoint
    /// it was going to restore waits for the 15-minute health tick instead.
    ///
    /// The pause also drains the queue outright (`repair.clear()`), which is what
    /// makes this belt-and-braces in the field — so the fixture arms the repair
    /// AFTER the pause, which is the only state in which the gate is the thing
    /// doing the work.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_repair_armed_while_paused_is_deferred_and_opens_nothing() {
        let _ = crate::relay::allow_ws_loopback_for_test();
        let relay = nostr_sdk::local_relay::MockRelay::run()
            .await
            .expect("mock relay starts");
        let url = relay.url().await.to_string();
        let (core, _dir) = build_core();
        keep_rows(&core, &[0x8f]);
        core.start(
            &[CircleSpec {
                group_id_hex: "8f".repeat(32),
                relays: vec![url.clone()],
            }],
            &[],
        )
        .await
        .expect("session starts");
        let sub_id = core.active.read().await.as_ref().unwrap().group_subs[0]
            .sub_id
            .clone();

        core.pause_subscriptions().await.expect("pause");
        assert_eq!(
            core.repair.pending_len(),
            0,
            "the pause drains the repair queue, so the entry below is unambiguously the \
             one this test armed"
        );

        // A `CLOSED` recorded while paused: due immediately (a first `Dropped`
        // incident is), so the repair task will wake for it at once.
        core.repair.note_closed(
            &RepairKey {
                relay_url: RelayUrl::parse(&url).expect("relay url"),
                sub_id,
            },
            ClosedKind::Dropped,
        );

        // Nothing may be re-opened. The repair is due IMMEDIATELY (a first
        // `Dropped` incident is), so the task wakes at once and a short window is
        // ample; a violation short-circuits the wait rather than waiting it out.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        while tokio::time::Instant::now() < deadline {
            if core.pool_subscription_count().await > 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(
            core.pool_subscription_count().await,
            0,
            "a repair must never re-open a REQ while paused: that puts a standing \
             subscription back on the wire between publish ticks and re-opens the socket \
             the pause closed"
        );
        // ...and the pending re-issue must still be THERE.
        assert_eq!(
            core.repair.pending_len(),
            1,
            "the gate must DEFER the re-issue, not consume it. A gate inside `reissue` \
             instead of before `take_due` would leave this at 0: `take_due` already \
             cleared `due_at` and armed the next backoff, so the repair is silently \
             forgotten rather than deferred"
        );

        let _ = core.stop().await;
    }

    /// A repair that is DUE while paused leaves the repair task PARKED.
    ///
    /// `run_repair`'s paused gate defers the re-issue without clearing its
    /// `due_at` — which is the right call, since `take_due` would consume it —
    /// so the entry's deadline stays in the PAST for the whole pause. A loop
    /// that still armed `sleep_until` on it finds that arm Ready on every poll
    /// and re-polls it at CPU speed, from the relay's `CLOSED` until
    /// `repair.clear()` at the end of the pause: through the marker send, its
    /// ack, and the UNCAPPED publish gauge. One relay echoing `CLOSED` at the
    /// pause's own `unsubscribe_all` is enough to arm it.
    ///
    /// Nothing functional can see that. Nothing is re-issued, nothing is
    /// consumed, and every assertion of
    /// `a_repair_armed_while_paused_is_deferred_and_opens_nothing` still passes —
    /// the wake COUNT is the only difference between a parked task and a
    /// spinning one.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_repair_due_while_paused_leaves_the_repair_task_parked() {
        /// A parked loop wakes once per notification. Four orders of magnitude
        /// below the ~700k iterations a spin produces in a couple of seconds,
        /// and far enough above the single wake this test provokes that no
        /// scheduling detail can reach it.
        const PARKED_WAKES: u64 = 32;

        // No relay and no REQ: the paused arm of the loop is the whole subject,
        // and a re-issue can never run (the gate returns before `take_due`).
        let (core, _dir) = build_core();
        core.paused.store(true, Ordering::Release);
        let task = tokio::spawn(run_repair(core.repair_plane(), core.cancel_tx.subscribe()));

        // The task's entry pass, observed rather than assumed, so the baseline
        // cannot race the spawn.
        assert!(
            poll_until(|| core.repair.wakeups() >= 1).await,
            "the repair task must run at least one pass on entry"
        );
        let baseline = core.repair.wakeups();

        // A `CLOSED` recorded while paused is due IMMEDIATELY (a first `Dropped`
        // incident is), so from here the schedule's next deadline is permanently
        // in the past.
        core.repair.note_closed(
            &endpoint("wss://relay.example", &SubscriptionId::new("test_group_0")),
            ClosedKind::Dropped,
        );
        assert!(
            poll_until(|| core.repair.wakeups() > baseline).await,
            "the notification must still wake the task — parking must not mean \
             ignoring a CLOSED"
        );

        // Now give a spin room to be caught. The verdict is the COUNT, never the
        // elapsed time: a slower machine only polls more often, and a spinning
        // loop crosses the bound within microseconds, which short-circuits the
        // wait instead of running it out.
        let spun = poll_until_within(Duration::from_millis(500), || {
            core.repair.wakeups() > baseline + PARKED_WAKES
        })
        .await;
        assert!(
            !spun,
            "the repair task must PARK while paused, not re-poll a deadline that can \
             no longer move: {} wakes for one CLOSED is a busy loop holding a core for \
             the whole pause",
            core.repair.wakeups() - baseline
        );
        assert_eq!(
            core.repair.pending_len(),
            1,
            "...and the re-issue is still deferred, not consumed"
        );

        core.cancel_tx.send_replace(true);
        let _ = tokio::time::timeout(Duration::from_secs(5), task).await;
    }

    /// A drain marker the pause ABANDONED never clears a later burst's router.
    ///
    /// The pause's wait for the marker ack is bounded (`RELAY_LIFECYCLE_OP_TIMEOUT`)
    /// and the marker is not recallable, so a worker still draining when that
    /// expires leaves the marker queued while the pause clears the router itself,
    /// returns, and releases the lifecycle lock. The lock therefore does NOT
    /// protect what comes next: the marker can reach the worker with a LATER
    /// burst's REQs registered, and an unconditional clear there is a total
    /// receive outage for that burst — every endpoint reads as subscribed, the
    /// backlog wait times out because its own EOSE found no context, and a peer's
    /// `kind:445` is dropped at the router lookup.
    ///
    /// The abandoned marker is injected rather than provoked by a 10-second
    /// stall: what the worker sees is identical (a `Pause` naming the
    /// registration count of a pause that has already given up), and it is
    /// injected AFTER the burst so the ordering is a fact about the queue rather
    /// than a race.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_marker_from_an_abandoned_pause_never_wipes_the_next_bursts_router() {
        use nostr::prelude::{EventBuilder, Kind, Tag};

        let hex = "a7".repeat(32);
        let (core, _relay, _dir, url) = started_core_with(&[&hex]).await;
        keep_rows(&core, &[0xa7]);
        let mut bus = core.bus().subscribe();

        // What the pause read while it held the lock — and what its marker
        // therefore carries.
        let stale = core.router.read().await.registrations();
        core.pause_subscriptions().await.expect("pause");
        core.open_background_burst().await.expect("burst opens");
        assert!(
            core.router.read().await.registrations() > stale,
            "precondition: the burst registered its own REQs, so the abandoned marker \
             is now stale"
        );

        // The marker finally reaches the worker, one burst too late.
        let tx = core
            .intake
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .expect("a started session holds the intake sender");
        let (ack_tx, ack_rx) = tokio::sync::oneshot::channel();
        tx.send(RawSignal::Pause {
            registrations: stale,
            ack: ack_tx,
        })
        .await
        .expect("the marker is queued");
        tokio::time::timeout(Duration::from_secs(10), ack_rx)
            .await
            .expect("the worker must resolve the marker")
            .expect("the worker must not drop the ack");

        // The burst's receive plane must still be a receive plane. (Scary panic
        // messages on stderr are expected — the routed-event oracle is the
        // `#[cfg(test)]` seam inside `process_group_event`.)
        let publisher = Client::builder().build(); // test witness
        let _ = publisher.add_relay(url.as_str()).await;
        publisher.connect().and_wait(Duration::from_secs(5)).await;
        publisher
            .send_event(
                &EventBuilder::new(Kind::Custom(445), "__panic_for_test__")
                    .tags(vec![Tag::custom("h", [hex.clone()])])
                    .finalize(&Keys::generate())
                    .expect("sign the peer's event"),
            )
            .await
            .expect("the relay accepts the peer's event");
        assert!(
            await_routed(&mut bus).await,
            "a peer's kind:445 must still reach the engine after an abandoned marker \
             arrives mid-burst. An unconditional clear there empties the router this \
             burst just registered, and the burst receives nothing at all while every \
             endpoint still reads as subscribed"
        );

        let _ = core.stop().await;
    }

    /// A FOREGROUND re-anchor always carries the inbox REQ, at any fold period.
    ///
    /// The fold belongs to the background burst, which is followed by a pause
    /// that closes every REQ anyway. A foreground re-anchor's `unsubscribe_all`
    /// is unconditional, so one that skipped the inbox would CLOSE the standing
    /// `kind:1059` REQ and then not re-issue it — no invitation could arrive for
    /// as long as the app stayed open. Worse, it is self-feeding: the health tick
    /// re-anchors on the missing REQ, consumes another sequence, and can skip
    /// again.
    ///
    /// The relay's own record of the `#p` REQs it was asked to serve is the
    /// oracle; the session's intention is not.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_foreground_reanchor_carries_the_inbox_req_at_every_fold_period() {
        let _ = crate::relay::allow_ws_loopback_for_test();
        let (_relay, url, recorded) = recording_relay().await;
        let (core, _dir) = build_core();
        keep_rows(&core, &[0xd3]);
        core.start(
            &[CircleSpec {
                group_id_hex: "d3".repeat(32),
                relays: vec![url.clone()],
            }],
            std::slice::from_ref(&url),
        )
        .await
        .expect("the engine starts against the recording relay");
        assert_eq!(core.wait_backlog_settled().await, BacklogOutcome::Settled);
        let mut expected = inbox_req_count(&recorded);
        assert_eq!(expected, 1, "start issues exactly one inbox REQ");

        // k = 2: at the shared counter this fixture would skip every second
        // re-anchor. Each re-anchor is a foreground one, so every one of them
        // must carry the inbox REQ.
        for round in 0..4 {
            core.resume_burst_for_test(BurstKind::Foreground { heard: 0 }, 2)
                .await
                .expect("the foreground re-anchor succeeds");
            assert_eq!(core.wait_backlog_settled().await, BacklogOutcome::Settled);
            expected += 1;
            assert_eq!(
                inbox_req_count(&recorded),
                expected,
                "foreground re-anchor {round} closed the standing inbox REQ and did not \
                 re-issue it: the device can receive no invitation while the app is open"
            );
        }

        // ...and the health tick's re-anchor is one of those callers, so the
        // presence probe may not read the session as short of a REQ.
        assert_eq!(
            core.maintain_subscription_health(Claim::Foreground)
                .await
                .expect("the health tick runs")
                .action,
            HealthAction::Healthy,
            "a session whose every REQ is live and served must read Healthy"
        );

        let _ = core.stop().await;
    }

    /// A foreground re-anchor does not CONSUME a background fold position.
    ///
    /// The counter that decides the fold is the background burst count, so
    /// interleaving foreground re-anchors must not shift which bursts carry the
    /// inbox REQ. Sharing one counter (today's `resume_after_background` is both)
    /// makes the pattern depend on how often the user opened the app.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_foreground_reanchor_does_not_consume_a_background_fold_position() {
        let _ = crate::relay::allow_ws_loopback_for_test();
        let (_relay, url, recorded) = recording_relay().await;
        let (core, _dir) = build_core();
        keep_rows(&core, &[0xe5]);
        core.start(
            &[CircleSpec {
                group_id_hex: "e5".repeat(32),
                relays: vec![url.clone()],
            }],
            std::slice::from_ref(&url),
        )
        .await
        .expect("the engine starts against the recording relay");
        assert_eq!(core.wait_backlog_settled().await, BacklogOutcome::Settled);
        let after_start = inbox_req_count(&recorded);

        // Background sequence 0 folds the inbox in; a foreground re-anchor runs
        // between the two bursts and always issues one of its own; background
        // sequence 1 at k = 2 must NOT.
        core.pause_subscriptions().await.expect("pause");
        core.resume_burst_for_test(BurstKind::Background, 2)
            .await
            .expect("burst 0 opens");
        assert_eq!(core.wait_backlog_settled().await, BacklogOutcome::Settled);
        assert_eq!(
            inbox_req_count(&recorded) - after_start,
            1,
            "background burst 0 always folds the inbox in"
        );

        core.resume_burst_for_test(BurstKind::Foreground { heard: 0 }, 2)
            .await
            .expect("the foreground re-anchor succeeds");
        assert_eq!(core.wait_backlog_settled().await, BacklogOutcome::Settled);
        assert_eq!(
            inbox_req_count(&recorded) - after_start,
            2,
            "and the foreground re-anchor issues its own"
        );

        core.pause_subscriptions().await.expect("pause");
        core.resume_burst_for_test(BurstKind::Background, 2)
            .await
            .expect("burst 1 opens");
        assert_eq!(core.wait_backlog_settled().await, BacklogOutcome::Settled);
        assert_eq!(
            inbox_req_count(&recorded) - after_start,
            2,
            "background burst 1 at k = 2 must fold NOTHING in: the foreground re-anchor \
             between the bursts must not have advanced the fold counter, or the cadence \
             an inbox-only relay sees depends on how often the app was opened"
        );

        // And the probe must not then expect the endpoint that burst chose not to
        // open — that shortfall reads as "a relay deleted our REQ" and re-anchors
        // the whole session on every 15-minute tick, closing the REQs it counted.
        let (expected, live, _) = core.probe_subscriptions().await;
        assert_eq!(
            expected, live,
            "after a burst that issued no inbox REQ the probe must expect no inbox \
             endpoint"
        );
        assert_eq!(
            core.maintain_subscription_health(Claim::Foreground)
                .await
                .expect("the health tick runs")
                .action,
            HealthAction::Healthy,
            "...so the health tick has nothing to repair"
        );

        let _ = core.stop().await;
    }

    /// `stop` after a pause still drains the supervisor.
    ///
    /// The pause needs a clone of the intake `Sender` to push its marker behind
    /// the queued backlog — and `run_worker` exits only when EVERY sender is
    /// dropped. A clone parked on the core forever would leave the worker in
    /// `rx.recv()` after `stop`, so `join_tasks` would report `TimedOut` and the
    /// Rule-14 `LiveSessionGuard` would read as still held by a stopped session.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn stop_after_a_pause_still_drains_the_supervisor() {
        let _ = crate::relay::allow_ws_loopback_for_test();
        let relay = nostr_sdk::local_relay::MockRelay::run()
            .await
            .expect("mock relay starts");
        let url = relay.url().await.to_string();
        let (core, _dir) = build_core();
        keep_rows(&core, &[0xf6]);
        core.start(
            &[CircleSpec {
                group_id_hex: "f6".repeat(32),
                relays: vec![url.clone()],
            }],
            &[],
        )
        .await
        .expect("session starts");
        core.pause_subscriptions().await.expect("pause");

        assert_eq!(
            core.stop().await,
            StopOutcome::Drained,
            "every supervisor task must join after a pause; a retained intake Sender \
             would park the worker forever and report TimedOut"
        );
    }

    /// The pause's close leaves the drive pool able to reach its relays again,
    /// by the NIP-77 pass and by a send, whatever state a burst left a
    /// relay in. Here: a pass's dial cut short, then a relay the close finds
    /// connected.
    #[tokio::test(flavor = "current_thread")]
    async fn a_closed_drive_pool_reaches_its_relays_again() {
        use futures::FutureExt;
        let _ = crate::relay::allow_ws_loopback_for_test();
        let server = nostr_sdk::local_relay::LocalRelay::new();
        server.run().await.expect("local relay runs");
        let url = server.url().await.to_string();
        let dir = TempDir::new().unwrap();
        let keys = Keys::generate();
        let circle = Arc::new(CircleManager::new_unencrypted(dir.path(), &keys).unwrap());
        let pool = circle.drive_pool();
        let core = LiveSyncCore::new_local(circle);
        let probe = || {
            pool.neg_probe_ids(
                &url,
                &[0xab; 32],
                0,
                nostr::prelude::Timestamp::now().as_secs(),
            )
        };

        assert!(
            pool.neg_prepare(std::slice::from_ref(&url))
                .now_or_never()
                .is_none(),
            "the dial finished in one poll, so nothing was cut short",
        );
        core.close_drive_pool().await;
        assert!(
            matches!(probe().await, crate::relay::NegProbe::Ids(_)),
            "after the close a NIP-77 pass must reach the relay whose dial was cut",
        );
        assert_eq!(core.drive_pool_connected_relays().await, Some(1));

        core.close_drive_pool().await;
        assert_eq!(
            core.drive_pool_connected_relays().await,
            Some(0),
            "the close left a socket up, so what follows reaches nothing anew",
        );
        assert!(
            matches!(probe().await, crate::relay::NegProbe::Ids(_)),
            "after the close a NIP-77 pass must reach the relay it closed",
        );
        // The session's sends ride this same publish client.
        let event = nostr::prelude::EventBuilder::new(nostr::prelude::Kind::TextNote, "note")
            .finalize(&Keys::generate())
            .expect("sign");
        assert!(
            matches!(
                pool.offer_event_to(&event, &url, crate::relay::OFFER_ACK_TIMEOUT)
                    .await,
                Ok(crate::relay::SendAck::Accepted)
            ),
            "and so must a send",
        );
        assert_eq!(core.drive_pool_connected_relays().await, Some(1));
    }

    // ============ A start's REQ waits for its own relays, and no other ============

    /// A transport with no socket under it, so that when a relay comes up is
    /// a fact of tokio's paused clock and never of a handshake: a relay given
    /// [`Self::up_after`] answers its dial that long after it is made, any
    /// other relay never answers one, and every `REQ` the pool writes to a
    /// relay is recorded with the instant it was written and the `since` it
    /// asks from. A relay given [`Self::ending_stored_events`] answers each
    /// `REQ` with its end of stored events, and no relay sends anything
    /// else. Every `REQ` and `CLOSE` written is recorded in order
    /// ([`Self::written_to`]). A relay given [`Self::refuses`] fails every dial at once, one
    /// given [`Self::closes_after`] ends each socket that long after its
    /// handshake, and every dial is recorded ([`Self::dials_to`]).
    #[derive(Debug, Clone, Default)]
    struct ScriptedDial {
        up_after: Arc<StdMutex<HashMap<String, Duration>>>,
        ending: Arc<StdMutex<HashSet<String>>>,
        reqs: Arc<StdMutex<Vec<ScriptedReq>>>,
        written: Arc<StdMutex<Vec<ScriptedFrame>>>,
        refusing: Arc<StdMutex<HashSet<String>>>,
        closing: Arc<StdMutex<HashMap<String, Duration>>>,
        dials: Arc<StdMutex<Vec<(String, tokio::time::Instant)>>>,
        /// Hosts whose next dial waits for [`Self::release_dials`] and fails.
        held_dials: Arc<StdMutex<HashSet<String>>>,
        dial_gate: HeldUntil,
        /// Hosts whose sockets' close waits for [`Self::release_closes`].
        held_closes: Arc<StdMutex<HashSet<String>>>,
        close_gate: HeldUntil,
    }

    /// A gate shut until released, and open for good from then on.
    #[derive(Debug, Clone)]
    struct HeldUntil(Arc<tokio::sync::Semaphore>);

    impl Default for HeldUntil {
        fn default() -> Self {
            Self(Arc::new(tokio::sync::Semaphore::new(0)))
        }
    }

    impl HeldUntil {
        fn release(&self) {
            self.0.add_permits(1);
        }

        async fn passed(gate: Arc<tokio::sync::Semaphore>) {
            // The permit goes back as it drops: once open, open to every waiter.
            let _ = gate.acquire_owned().await;
        }
    }

    /// A `REQ` a scripted relay was written: the relay's host, when, and the
    /// `since` of its filter.
    type ScriptedReq = (String, tokio::time::Instant, Option<i64>);

    /// A `REQ` or `CLOSE` a scripted relay was written: the relay's host, the
    /// verb, the subscription id it names, and a `REQ`'s `since`.
    type ScriptedFrame = (String, String, String, Option<i64>);

    /// The pool's frame type, which this crate can name only as what the
    /// transport's stream carries.
    type Frame = <<nostr_sdk::transport::websocket::WebSocketStream as futures::Stream>::Item as Carrying>::Carried;

    trait Carrying {
        type Carried;
    }

    impl<T, E> Carrying for Result<T, E> {
        type Carried = T;
    }

    impl ScriptedDial {
        fn up_after(self, host: &str, delay: Duration) -> Self {
            self.up_after
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(host.to_owned(), delay);
            self
        }

        fn ending_stored_events(self, host: &str) -> Self {
            self.ending
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(host.to_owned());
            self
        }

        fn refuses(self, host: &str) -> Self {
            self.refusing
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(host.to_owned());
            self
        }

        /// Stops or starts `host` refusing every dial.
        fn set_refusing(&self, host: &str, refusing: bool) {
            let mut hosts = self.refusing.lock().unwrap_or_else(PoisonError::into_inner);
            if refusing {
                hosts.insert(host.to_owned());
            } else {
                hosts.remove(host);
            }
        }

        fn closes_after(self, host: &str, after: Duration) -> Self {
            self.closing
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(host.to_owned(), after);
            self
        }

        /// Holds `host`'s next dial until [`Self::release_dials`], then fails it.
        fn hold_next_dial(&self, host: &str) {
            self.held_dials
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(host.to_owned());
        }

        fn release_dials(&self) {
            self.dial_gate.release();
        }

        /// Holds the close of every socket to `host` until [`Self::release_closes`].
        fn hold_closes(self, host: &str) -> Self {
            self.held_closes
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(host.to_owned());
            self
        }

        fn release_closes(&self) {
            self.close_gate.release();
        }

        /// When each dial to `host` began.
        fn dials_to(&self, host: &str) -> Vec<tokio::time::Instant> {
            self.dials
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .iter()
                .filter(|(to, _)| to == host)
                .map(|(_, at)| *at)
                .collect()
        }

        /// The `since` of each `REQ` written to `host`, once the pool has
        /// written every frame it was handed.
        async fn asked_since(&self, host: &str) -> Vec<Option<i64>> {
            tokio::time::sleep(Duration::from_millis(1)).await;
            self.reqs
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .iter()
                .filter(|(to, ..)| to == host)
                .map(|(.., since)| *since)
                .collect()
        }

        /// Each `REQ` and `CLOSE` written to `host`, in order — its verb, the
        /// id it names and a `REQ`'s `since` — once the pool has written every
        /// frame it was handed.
        async fn written_to(&self, host: &str) -> Vec<(String, String, Option<i64>)> {
            tokio::time::sleep(Duration::from_millis(1)).await;
            self.written
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .iter()
                .filter(|(to, ..)| to == host)
                .map(|(_, verb, id, since)| (verb.clone(), id.clone(), *since))
                .collect()
        }

        /// When each `REQ` written to `host` was, counted from `began`, once
        /// the pool has written every frame it was handed: the paused clock
        /// moves only when no task can run, so the instants read are those
        /// the frames were handed over at.
        async fn reqs_to(&self, host: &str, began: tokio::time::Instant) -> Vec<Duration> {
            tokio::time::sleep(Duration::from_millis(1)).await;
            self.reqs
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .iter()
                .filter(|(to, ..)| to == host)
                .map(|(_, at, _)| at.duration_since(began))
                .collect()
        }
    }

    impl nostr_sdk::transport::websocket::WebSocketTransport for ScriptedDial {
        fn support_ping(&self) -> bool {
            false
        }

        fn connect<'a>(
            &'a self,
            url: &'a nostr::prelude::Url,
            _proxy: Option<std::net::SocketAddr>,
        ) -> std::pin::Pin<
            Box<
                dyn Future<
                        Output = Result<
                            (
                                nostr_sdk::transport::websocket::WebSocketSink,
                                nostr_sdk::transport::websocket::WebSocketStream,
                            ),
                            nostr_sdk::prelude::Error,
                        >,
                    > + Send
                    + 'a,
            >,
        > {
            Box::pin(async move {
                let host = url.host_str().unwrap_or_default().to_owned();
                self.dials
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push((host.clone(), tokio::time::Instant::now()));
                let refused = || {
                    nostr_sdk::prelude::Error::transport(std::io::Error::from(
                        std::io::ErrorKind::ConnectionRefused,
                    ))
                };
                if self
                    .held_dials
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(&host)
                {
                    HeldUntil::passed(Arc::clone(&self.dial_gate.0)).await;
                    return Err(refused());
                }
                if self
                    .refusing
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .contains(&host)
                {
                    return Err(refused());
                }
                let delay = self
                    .up_after
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .get(&host)
                    .copied();
                match delay {
                    None => std::future::pending::<()>().await,
                    Some(delay) if delay.is_zero() => {}
                    Some(delay) => tokio::time::sleep(delay).await,
                }
                // What the relay sends: nothing while the socket's sender
                // sends nothing, and it never ends.
                let (answers, sent) = futures::channel::mpsc::unbounded();
                let ends_stored_events = self
                    .ending
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .contains(&host);
                let close_held = self
                    .held_closes
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .contains(&host)
                    .then(|| Arc::clone(&self.close_gate.0));
                let ends_after = self
                    .closing
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .get(&host)
                    .copied();
                let socket = ScriptedSocket {
                    host,
                    reqs: Arc::clone(&self.reqs),
                    written: Arc::clone(&self.written),
                    answers,
                    ends_stored_events,
                    close_held,
                    closing: None,
                };
                let stream = match ends_after {
                    Some(after) => Box::pin(sent.take_until(tokio::time::sleep(after)))
                        as nostr_sdk::transport::websocket::WebSocketStream,
                    None => Box::pin(sent) as nostr_sdk::transport::websocket::WebSocketStream,
                };
                Ok((
                    Box::pin(socket) as nostr_sdk::transport::websocket::WebSocketSink,
                    stream,
                ))
            })
        }
    }

    /// A scripted relay's socket: it takes every frame, records a `REQ` and a
    /// `CLOSE`, and answers a `REQ` with its end of stored events when its
    /// relay does.
    struct ScriptedSocket {
        host: String,
        reqs: Arc<StdMutex<Vec<ScriptedReq>>>,
        written: Arc<StdMutex<Vec<ScriptedFrame>>>,
        answers: futures::channel::mpsc::UnboundedSender<Result<Frame, nostr_sdk::prelude::Error>>,
        ends_stored_events: bool,
        /// The gate this socket's close waits on, if its relay holds closes.
        close_held: Option<Arc<tokio::sync::Semaphore>>,
        closing: Option<std::pin::Pin<Box<dyn Future<Output = ()> + Send>>>,
    }

    impl futures::Sink<Frame> for ScriptedSocket {
        type Error = nostr_sdk::prelude::Error;

        fn poll_ready(
            self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Result<(), Self::Error>> {
            std::task::Poll::Ready(Ok(()))
        }

        fn start_send(self: std::pin::Pin<&mut Self>, frame: Frame) -> Result<(), Self::Error> {
            let Frame::Text(text) = frame else {
                return Ok(());
            };
            let Ok(serde_json::Value::Array(parts)) = serde_json::from_str(&text) else {
                return Ok(());
            };
            if let [verb @ ("REQ" | "CLOSE"), id, ..] = parts
                .iter()
                .map(|part| part.as_str().unwrap_or_default())
                .collect::<Vec<_>>()
                .as_slice()
            {
                let since = parts.get(2).and_then(|filter| filter["since"].as_i64());
                self.written
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push((
                        self.host.clone(),
                        (*verb).to_owned(),
                        (*id).to_owned(),
                        since,
                    ));
            }
            let [verb, sub_id, filter] = parts.as_slice() else {
                return Ok(());
            };
            if verb != "REQ" {
                return Ok(());
            }
            self.reqs
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push((
                    self.host.clone(),
                    tokio::time::Instant::now(),
                    filter["since"].as_i64(),
                ));
            if self.ends_stored_events {
                let eose = serde_json::json!(["EOSE", sub_id]).to_string();
                let _ = self.answers.unbounded_send(Ok(Frame::Text(eose)));
            }
            Ok(())
        }

        fn poll_flush(
            self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Result<(), Self::Error>> {
            std::task::Poll::Ready(Ok(()))
        }

        fn poll_close(
            self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Result<(), Self::Error>> {
            let this = self.get_mut();
            let Some(gate) = &this.close_held else {
                return std::task::Poll::Ready(Ok(()));
            };
            let gate = Arc::clone(gate);
            this.closing
                .get_or_insert_with(|| Box::pin(HeldUntil::passed(gate)))
                .as_mut()
                .poll(cx)
                .map(Ok)
        }
    }

    /// A core whose two pools dial through `dial` in a socket's place.
    fn dialling_through(dial: &ScriptedDial) -> (LiveSyncCore, TempDir) {
        let (mut core, dir) = build_core();
        dial_through(&mut core, dial);
        (core, dir)
    }

    /// Has `core`'s two pools dial through `dial` in a socket's place.
    fn dial_through(core: &mut LiveSyncCore, dial: &ScriptedDial) {
        let pool = || {
            let builder = Client::builder(); // test witness
            builder
                .websocket_transport(dial.clone())
                .monitor(Monitor::new(64))
                .build()
        };
        core.client = pool();
        core.inbox = pool();
    }

    /// The circle `[byte; 32]`, on the relays at `hosts`.
    fn circle_on(byte: u8, hosts: &[&str]) -> CircleSpec {
        CircleSpec {
            group_id_hex: hex::encode([byte; 32]),
            relays: hosts.iter().map(|host| format!("wss://{host}")).collect(),
        }
    }

    /// The endpoint of the relay at `host` under the REQ a started `core`
    /// lists the circle `[byte; 32]` on.
    async fn endpoint_of(core: &LiveSyncCore, byte: u8, host: &str) -> RepairKey {
        let hex = hex::encode([byte; 32]);
        let sub_id = core
            .active
            .read()
            .await
            .as_ref()
            .expect("a session")
            .group_subs
            .iter()
            .find(|sub| sub.group_ids_hex.contains(&hex))
            .expect("the circle is listed")
            .sub_id
            .clone();
        endpoint(&format!("wss://{host}"), &sub_id)
    }

    /// How many REQs `core`'s engine pool holds for the relay at `host`:
    /// those it sent, and those it only queued.
    async fn reqs_held_for(core: &LiveSyncCore, host: &str) -> usize {
        let url = format!("wss://{host}");
        core.client
            .relay(url.as_str())
            .await
            .ok()
            .flatten()
            .expect("the relay is in the pool")
            .subscriptions()
            .await
            .len()
    }

    /// An inbox relay that never connects holds back no circle's REQ: the
    /// circle's own relay is up, so its REQ goes out at once, and only the
    /// inbox REQ waits the connect wait out, as it did.
    #[tokio::test(start_paused = true)]
    async fn an_inbox_relay_that_never_connects_holds_back_no_circles_req() {
        let dial = ScriptedDial::default().up_after("circle.test", Duration::ZERO);
        let (core, _dir) = dialling_through(&dial);
        keep_rows(&core, &[0xaa]);
        let began = tokio::time::Instant::now();

        core.start(
            &[circle_on(0xaa, &["circle.test"])],
            &["wss://inbox.test".to_owned()],
        )
        .await
        .expect("session starts");
        let took = began.elapsed();

        assert_eq!(
            dial.reqs_to("circle.test", began).await,
            [Duration::ZERO],
            "a circle whose own relay was up waited for the inbox pool's",
        );
        assert_eq!(
            took, SUBSCRIBE_CONNECT_WAIT,
            "the inbox REQ did not wait the connect wait out for its own relay",
        );
        assert!(
            core.circle.inbox_floor("wss://inbox.test").is_some(),
            "the inbox relay was not issued its REQ once the wait was over",
        );
        let _ = core.stop().await;
    }

    /// A circle whose relay never connects holds back neither another
    /// circle's REQ nor the inbox's, and is itself served as it was: its REQ
    /// goes out when the connect wait is over and no sooner, and the relay,
    /// which the pool only queued it for, is left out of its coverage owing
    /// the circle its history.
    #[tokio::test(start_paused = true)]
    async fn a_circle_whose_relay_never_connects_holds_back_no_other_req() {
        let dial = ScriptedDial::default()
            .up_after("live.test", Duration::ZERO)
            .up_after("inbox.test", Duration::ZERO);
        let (core, _dir) = dialling_through(&dial);
        keep_rows(&core, &[0xaa, 0xbb]);
        let circles = [
            circle_on(0xaa, &["dead.test"]),
            circle_on(0xbb, &["live.test"]),
        ];
        let inbox = ["wss://inbox.test".to_owned()];
        let began = tokio::time::Instant::now();

        let start = core.start(&circles, &inbox);
        tokio::pin!(start);
        let short_of_the_wait = SUBSCRIBE_CONNECT_WAIT
            .checked_sub(Duration::from_millis(1))
            .expect("the wait is longer than that");
        assert!(
            tokio::time::timeout(short_of_the_wait, &mut start)
                .await
                .is_err(),
            "the start did not wait for the relay that never connects",
        );
        assert_eq!(
            reqs_held_for(&core, "dead.test").await,
            0,
            "a REQ went to a relay still connecting before the connect wait was over",
        );
        start.await.expect("session starts");
        let took = began.elapsed();

        assert_eq!(
            (
                dial.reqs_to("live.test", began).await,
                dial.reqs_to("inbox.test", began).await
            ),
            (vec![Duration::ZERO], vec![Duration::ZERO]),
            "a REQ whose own relay was up waited for another circle's",
        );
        assert_eq!(took, SUBSCRIBE_CONNECT_WAIT);
        let dead = endpoint_of(&core, 0xaa, "dead.test").await;
        assert!(
            reqs_held_for(&core, "dead.test").await == 1
                && core.processor.last_delivery_secs(&dead).is_some()
                && core
                    .circle
                    .relay_floor(&hex::encode([0xaa; 32]), dead.relay_url.as_str())
                    .is_some()
                && !core.processor.in_stored_replay(&dead),
            "the relay that never connected was not issued the REQ and left out of its \
             coverage owing, as it was before",
        );
        let opened: HashSet<RepairKey> = open_endpoints(&core)
            .await
            .expect("the start's window is open")
            .into_iter()
            .collect();
        let inbox_sub_id = core
            .active
            .read()
            .await
            .as_ref()
            .expect("a session")
            .inbox_sub_id
            .clone();
        assert!(
            opened
                == HashSet::from([
                    endpoint_of(&core, 0xbb, "live.test").await,
                    endpoint("wss://inbox.test", &inbox_sub_id),
                ]),
            "the start vouches for an endpoint it did not open, or not for one it did",
        );
        let _ = core.stop().await;
    }

    /// The Rule 12 pin. A REQ does not go out at the first of its relays to
    /// connect: it waits for the slowest, which is then connected when it
    /// takes the REQ, is in the REQ's coverage, and has its stored replay
    /// held and ordered. A relay still connecting when the REQ went out
    /// would have it only queued, and what it then replayed would be taken in
    /// as it came — a commit before its proposal among it, which MDK drops
    /// for good.
    #[tokio::test(start_paused = true)]
    async fn a_req_waits_for_the_slowest_of_its_own_relays_and_covers_it() {
        let slow = Duration::from_secs(2);
        let dial = ScriptedDial::default()
            .up_after("fast.test", Duration::ZERO)
            .up_after("slow.test", slow);
        let (core, _dir) = dialling_through(&dial);
        keep_rows(&core, &[0xaa]);
        let began = tokio::time::Instant::now();

        core.start(&[circle_on(0xaa, &["fast.test", "slow.test"])], &[])
            .await
            .expect("session starts");

        assert_eq!(
            (
                dial.reqs_to("fast.test", began).await,
                dial.reqs_to("slow.test", began).await
            ),
            (vec![slow], vec![slow]),
            "the REQ went out before the slowest of its relays had connected, or after it",
        );
        let (fast, slow) = (
            endpoint_of(&core, 0xaa, "fast.test").await,
            endpoint_of(&core, 0xaa, "slow.test").await,
        );
        assert!(
            core.processor.in_stored_replay(&slow)
                && core
                    .circle
                    .relay_floor(&hex::encode([0xaa; 32]), slow.relay_url.as_str())
                    .is_none(),
            "a relay that connected within the wait was left out of its REQ's coverage: its \
             stored replay would be taken in unordered",
        );
        let opened: HashSet<RepairKey> = open_endpoints(&core)
            .await
            .expect("the start's window is open")
            .into_iter()
            .collect();
        assert!(
            opened == HashSet::from([fast, slow]),
            "the start does not vouch for both relays of the REQ",
        );
        let _ = core.stop().await;
    }

    /// A stop that lands while a start waits for a REQ's relays ends the
    /// start as the first such wait ends, with nothing issued behind it: no
    /// REQ, and no floor — which an inbox REQ records before it goes out.
    #[tokio::test(start_paused = true)]
    async fn a_stop_during_the_wait_for_a_reqs_relays_ends_the_start_with_nothing_issued() {
        let (first, last) = (Duration::from_secs(2), Duration::from_secs(3));
        let dial = ScriptedDial::default()
            .up_after("inbox.test", first)
            .up_after("circle.test", last);
        let (core, _dir) = dialling_through(&dial);
        keep_rows(&core, &[0xaa]);
        let circles = [circle_on(0xaa, &["circle.test"])];
        let inbox = ["wss://inbox.test".to_owned()];
        let began = tokio::time::Instant::now();

        let start = core.start(&circles, &inbox);
        tokio::pin!(start);
        assert!(
            tokio::time::timeout(Duration::from_secs(1), &mut start)
                .await
                .is_err(),
            "premise: the start is waiting for its relays",
        );
        let ((started, took), stopped) =
            tokio::join!(async { ((&mut start).await, began.elapsed()) }, core.stop());

        assert!(
            matches!(started, Err(LiveSyncError::NoSession)),
            "a start a stop overtook did not fail closed: {started:?}",
        );
        assert!(
            took == first && stopped != StopOutcome::TimedOut,
            "the start outlived the wait the stop found it in, or left a task behind",
        );
        assert!(
            dial.reqs_to("inbox.test", began).await.is_empty()
                && dial.reqs_to("circle.test", began).await.is_empty()
                && core.circle.inbox_floor("wss://inbox.test").is_none(),
            "a REQ was issued, or a floor recorded for one, behind a stop",
        );
    }

    /// A start asks the relays a circle left within the day from the cursor
    /// the circle had when the start began, whatever else of the start is
    /// slow: the circle's own REQ ends, and its cursor moves to the start,
    /// while another REQ still waits for a relay that never connects, and a
    /// prior relay asked only after that would be asked from the moved
    /// cursor — never for what was sent to it alone while this device was
    /// away (Security Rule 12).
    #[tokio::test(start_paused = true)]
    async fn a_start_asks_a_circles_prior_relays_from_the_cursor_it_began_with() {
        let dial = ScriptedDial::default()
            .up_after("current.test", Duration::ZERO)
            .up_after("prior.test", Duration::ZERO)
            .ending_stored_events("current.test")
            .ending_stored_events("prior.test");
        let dir = TempDir::new().unwrap();
        let keys = Keys::generate();
        let circle = Arc::new(CircleManager::new_unencrypted(dir.path(), &keys).unwrap());
        let config = crate::circle::CircleConfig::new("Circle").with_relays(["wss://prior.test"]);
        let made = circle
            .create_circle(&keys, Vec::new(), &config)
            .await
            .expect("the circle is made")
            .circle;
        circle
            .update_relays_for_test(&made.mls_group_id, &["wss://current.test".to_string()])
            .await
            .expect("the circle moves to other relays");
        let hex = hex::encode(made.nostr_group_id);
        // The device was last caught up an hour ago.
        let began_at = crate::util::unix_now_secs() - 3_600;
        circle
            .advance_sync_cursor(&group_cursor_stream(&hex), began_at * 1_000)
            .expect("the cursor is written");
        let mut core = LiveSyncCore::new_local(circle);
        dial_through(&mut core, &dial);

        let listed = CircleSpec {
            group_id_hex: hex.clone(),
            relays: vec!["wss://current.test".to_string()],
        };
        let began = tokio::time::Instant::now();
        core.start(&[listed], &["wss://inbox.test".to_string()])
            .await
            .expect("the start issues the circle's REQ");
        assert_eq!(
            began.elapsed(),
            SUBSCRIBE_CONNECT_WAIT,
            "premise: the inbox relay never connects, so the start waited the connect wait out",
        );
        assert!(
            core.circle
                .read_sync_cursor(&group_cursor_stream(&hex))
                .unwrap()
                .is_some_and(|cursor| cursor > began_at * 1_000),
            "premise: the circle's REQ ended within the start and moved its cursor",
        );

        assert_eq!(
            dial.asked_since("prior.test").await,
            [Some(
                began_at - crate::relay::cursor::GROUP_INITIAL_BUFFER_SECS
            )],
            "a relay the circle left was asked from a cursor this start's own end of stored \
             events had moved: what was sent to it alone before the start is never asked for",
        );
        assert_eq!(
            dial.reqs_to("prior.test", began).await,
            [Duration::ZERO],
            "the relay the circle left was not asked by the start's own REQ",
        );
    }

    use super::super::config::REDIAL_JITTER_SECS;
    use super::super::repair::pin_redial_jitter;

    const fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    /// When each dial to `host` at or after `from` began, counted from `from`.
    fn dials_since(dial: &ScriptedDial, host: &str, from: tokio::time::Instant) -> Vec<Duration> {
        dial.dials_to(host)
            .into_iter()
            .filter(|at| *at >= from)
            .map(|at| at.duration_since(from))
            .collect()
    }

    /// Lets every task run until the paused clock reads `began + at`.
    async fn run_until(began: tokio::time::Instant, at: Duration) {
        tokio::time::sleep_until(began + at).await;
    }

    /// The relay object at `host` in `pool`.
    async fn object(pool: &Client, host: &str) -> nostr_sdk::prelude::Relay {
        pool.relay(format!("wss://{host}"))
            .await
            .ok()
            .flatten()
            .expect("the pool holds the relay")
    }

    fn statuses_reported(events: &mut broadcast::Receiver<LiveSyncEvent>) -> Vec<SyncStatusReason> {
        let mut reported = Vec::new();
        while let Ok(event) = events.try_recv() {
            if let LiveSyncEvent::Status { reason } = event {
                reported.push(reason);
            }
        }
        reported
    }

    /// The live pools' relays leave nostr-sdk's filter re-check off: an event
    /// it dropped would be gone before the worker's own check could see it.
    #[test]
    fn relay_options_leave_the_filter_recheck_off() {
        assert_eq!(
            format!("{:?}", live_relay_options()),
            format!(
                "{:?}",
                RelayOptions::new()
                    .reconnect(false)
                    .verify_subscriptions(false)
            ),
        );
    }

    /// Every relay of both live pools is registered as `Client::add_relay`
    /// registers one on the product builders, with only the pool's retry
    /// off — at the start, a circle subscribe, and a burst's rebuild.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn every_live_relay_is_registered_without_the_pools_retry() {
        let _ = crate::relay::allow_ws_loopback_for_test();
        let first = nostr_sdk::local_relay::MockRelay::run()
            .await
            .expect("mock relay starts");
        let second = nostr_sdk::local_relay::MockRelay::run()
            .await
            .expect("mock relay starts");
        let (first, second) = (
            first.url().await.to_string(),
            second.url().await.to_string(),
        );
        let (core, _dir) = build_core();
        keep_rows(&core, &[0xa1, 0xa2]);
        let composed = |probe: Client| {
            let url = first.clone();
            async move {
                probe.add_relay(url.as_str()).await.expect("add relay");
                let opts = probe
                    .relay(url.as_str())
                    .await
                    .ok()
                    .flatten()
                    .expect("the probe holds the relay")
                    .opts()
                    .clone()
                    .reconnect(false);
                probe.shutdown().await;
                format!("{opts:?}")
            }
        };
        let engine = composed(build_engine_client()).await;
        let inbox = composed(build_inbox_client(core.circle.nip42_signer())).await;
        assert!(engine.contains("reconnect: false") && inbox.contains("reconnect: false"));
        let registered = |pool: Client| async move {
            let relays = pool.relays().await;
            assert!(!relays.is_empty(), "premise: the pool holds relays");
            relays
                .values()
                .map(|relay| format!("{:?}", relay.opts()))
                .collect::<Vec<_>>()
        };
        let check = |when: &'static str| {
            let (client, inbox_pool) = (core.client.clone(), core.inbox.clone());
            let (engine, inbox) = (engine.clone(), inbox.clone());
            async move {
                for opts in registered(client).await {
                    assert_eq!(opts, engine, "an engine relay registered at {when}");
                }
                for opts in registered(inbox_pool).await {
                    assert_eq!(opts, inbox, "an inbox relay registered at {when}");
                }
            }
        };

        core.start(
            &[CircleSpec {
                group_id_hex: "a1".repeat(32),
                relays: vec![first.clone()],
            }],
            std::slice::from_ref(&first),
        )
        .await
        .expect("session starts");
        check("the start").await;
        core.subscribe_circle(&CircleSpec {
            group_id_hex: "a2".repeat(32),
            relays: vec![second.clone()],
        })
        .await
        .expect("the circle is subscribed");
        check("a circle subscribe").await;
        core.pause_subscriptions().await.expect("pause");
        core.open_background_burst().await.expect("burst opens");
        check("a burst's rebuild").await;
        let _ = core.stop().await;
    }

    /// A relay whose connection drops while the session is live is dialled
    /// again alone, on the pool's own schedule, on a fresh object registered
    /// as every live relay is; its REQ is asked again from the floor it
    /// owes, and the circle's other relay is asked nothing again. The drop
    /// is reported, and is no socket the session did not open.
    #[tokio::test(start_paused = true)]
    async fn a_relay_dropped_while_live_is_redialled_alone() {
        pin_redial_jitter(Some(0));
        let dial = ScriptedDial::default()
            .up_after("drop.test", Duration::ZERO)
            .closes_after("drop.test", secs(8))
            .up_after("stay.test", Duration::ZERO)
            .ending_stored_events("stay.test");
        let (core, _dir) = dialling_through(&dial);
        keep_rows(&core, &[0xaa]);
        let mut events = core.bus().subscribe();
        let began = tokio::time::Instant::now();
        core.start(&[circle_on(0xaa, &["drop.test", "stay.test"])], &[])
            .await
            .expect("session starts");

        run_until(began, secs(20)).await;
        assert_eq!(
            dials_since(&dial, "drop.test", began),
            [Duration::ZERO, secs(18)],
            "the dropped relay was not dialled again 10 s after its drop at 8 s",
        );
        assert_eq!(
            dial.reqs_to("drop.test", began).await,
            [Duration::ZERO, secs(18)],
            "the re-dialled relay was not asked its REQ again",
        );
        assert_eq!(
            dial.reqs_to("stay.test", began).await,
            [Duration::ZERO],
            "a relay that stayed up was asked again",
        );
        let asked = dial.asked_since("drop.test").await;
        let floor = core.circle.relay_floor(
            &hex::encode([0xaa; 32]),
            RelayUrl::parse("wss://drop.test")
                .expect("a relay url")
                .as_str(),
        );
        assert!(
            floor.is_some() && asked[1] <= floor && asked[1] <= asked[0],
            "the re-dialled relay was asked from past the floor it owes: {asked:?} {floor:?}",
        );
        assert_eq!(
            format!("{:?}", object(&core.client, "drop.test").await.opts()),
            format!("{:?}", live_relay_options()),
            "the re-dialled object was registered with the pool's retry",
        );
        assert!(
            statuses_reported(&mut events).contains(&SyncStatusReason::Disconnected),
            "a live drop was not reported",
        );
        assert_eq!(core.unrequested_connections(), 0);
        let _ = core.stop().await;
    }

    /// A relay's wait is counted from when its connection ended, not from
    /// when the repair task, busy with an earlier pass parked on the
    /// lifecycle lock, came to read it.
    #[tokio::test(start_paused = true)]
    async fn a_relay_that_ends_while_the_repair_task_is_busy_is_redialled_from_its_end() {
        pin_redial_jitter(Some(0));
        let dial = ScriptedDial::default()
            .up_after("drop.test", Duration::ZERO)
            .closes_after("drop.test", secs(2));
        let (core, _dir) = dialling_through(&dial);
        keep_rows(&core, &[0xaa]);
        let began = tokio::time::Instant::now();
        core.start(&[circle_on(0xaa, &["drop.test"])], &[])
            .await
            .expect("session starts");
        run_until(began, secs(1)).await;
        let lifecycle = core.lifecycle.lock().await;
        // A pass with nothing to re-dial, parked on the lock across the drop.
        core.repair
            .note_reconnected(RelayUrl::parse("wss://drop.test").expect("a relay url"));
        run_until(began, secs(6)).await;
        drop(lifecycle);
        run_until(began, secs(20)).await;
        assert_eq!(
            dials_since(&dial, "drop.test", began),
            [Duration::ZERO, secs(12)],
            "the re-dial was not 10 s after the drop at 2 s",
        );
        let _ = core.stop().await;
    }

    /// A relay that dropped after its `EOSE` is asked again from no later
    /// than it was asked before.
    /// The circle's other relay, re-issued alone, has moved the cursor past
    /// what only the dropped one may have stored since, and its `EOSE`
    /// releases nothing the dropped one owes: that relay's own `EOSE` does.
    #[tokio::test(start_paused = true)]
    async fn a_relay_dropped_after_its_eose_is_asked_again_from_where_it_was_asked() {
        pin_redial_jitter(Some(0));
        let dial = ScriptedDial::default()
            .up_after("drop.test", Duration::ZERO)
            .ending_stored_events("drop.test")
            .closes_after("drop.test", secs(8))
            .up_after("stay.test", Duration::ZERO)
            .ending_stored_events("stay.test");
        let (core, _dir) = dialling_through(&dial);
        keep_rows(&core, &[0xaa]);
        let hex = hex::encode([0xaa; 32]);
        let floor = || core.circle.relay_floor(&hex, "wss://drop.test");
        let began = tokio::time::Instant::now();
        core.start(&[circle_on(0xaa, &["drop.test", "stay.test"])], &[])
            .await
            .expect("session starts");
        run_until(began, secs(7)).await;
        assert_eq!(floor(), None, "premise: its EOSE left it owing nothing");
        run_until(began, secs(9)).await;
        let first = dial.asked_since("drop.test").await[0];
        assert_eq!(
            floor(),
            first,
            "the dropped relay owes nothing it was asked"
        );

        core.repair.note_closed(
            &endpoint_of(&core, 0xaa, "stay.test").await,
            ClosedKind::Dropped,
        );
        run_until(began, secs(10)).await;
        assert_eq!(
            dial.reqs_to("stay.test", began).await.len(),
            2,
            "premise: the other relay was re-issued alone"
        );
        assert_eq!(
            floor(),
            first,
            "another relay's EOSE released what the dropped one owes"
        );
        let cursor_secs = core
            .circle
            .read_sync_cursor(&group_cursor_stream(&hex))
            .ok()
            .flatten()
            .expect("premise: the circle's cursor advanced")
            / 1000;
        // Stored on the dropped relay alone after its `EOSE`, and older than
        // a re-issue from the cursor reaches.
        let stored_there_only =
            cursor_secs - crate::relay::cursor::GROUP_RESUBSCRIBE_BUFFER_SECS - 1;
        assert!(first.is_some_and(|since| since <= stored_there_only));

        run_until(began, secs(20)).await;
        assert_eq!(
            dial.reqs_to("drop.test", began).await,
            [Duration::ZERO, secs(18)]
        );
        let again = dial.asked_since("drop.test").await[1];
        assert!(
            again <= first && again.is_some_and(|since| since <= stored_there_only),
            "the re-dialled relay was asked from past where it was asked before: \
             {again:?} after {first:?}"
        );
        assert_eq!(floor(), None, "its own EOSE did not release what it owed");
        let _ = core.stop().await;
    }

    /// A re-issue onto a relay that holds the REQ writes it exactly a
    /// `CLOSE` of the REQ it holds and then a `REQ` under an id of the same
    /// shape never sent there: no relay is asked twice under one id, which
    /// it could still be answering for the first ask (Security Rule 12), and
    /// the pool keeps only the new one.
    #[tokio::test(start_paused = true)]
    async fn a_re_issue_onto_a_relay_holding_the_req_closes_it_then_asks_under_a_new_id() {
        let dial = ScriptedDial::default()
            .up_after("stay.test", Duration::ZERO)
            .ending_stored_events("stay.test");
        let (core, _dir) = dialling_through(&dial);
        keep_rows(&core, &[0xaa]);
        let began = tokio::time::Instant::now();
        core.start(&[circle_on(0xaa, &["stay.test"])], &[])
            .await
            .expect("session starts");
        run_until(began, secs(2)).await;
        let key = endpoint_of(&core, 0xaa, "stay.test").await;
        let first = dial.written_to("stay.test").await;
        assert!(
            matches!(
                first.as_slice(),
                [(verb, id, Some(_))] if verb == "REQ" && id == key.sub_id.as_str()
            ),
            "premise: one REQ, under the subscription's own id"
        );

        core.repair.note_closed(&key, ClosedKind::Dropped);
        run_until(began, secs(4)).await;
        let written = dial.written_to("stay.test").await;
        let [_, (close, closed, None), (req, fresh, Some(_))] = written.as_slice() else {
            panic!(
                "the re-issue wrote {} frames, not one CLOSE and then one REQ",
                written.len() - 1
            );
        };
        assert_eq!((close.as_str(), req.as_str()), ("CLOSE", "REQ"));
        assert_eq!(
            closed,
            key.sub_id.as_str(),
            "the CLOSE names the REQ the relay holds"
        );
        assert_ne!(
            fresh, closed,
            "the new REQ went out under the id the relay held"
        );
        let (prefix, rest) = fresh.split_once('_').expect("the new id keeps its shape");
        assert!(
            prefix.len() == SUB_ID_PREFIX_BYTES * 2
                && prefix.bytes().all(|byte| byte.is_ascii_hexdigit())
                && closed.split_once('_').map(|(_, own)| own) == Some(rest),
            "the new id is not the subscription's shape"
        );
        let relay = object(&core.client, "stay.test").await;
        assert!(relay
            .subscription(&SubscriptionId::new(closed))
            .await
            .is_none());
        assert!(relay
            .subscription(&SubscriptionId::new(fresh))
            .await
            .is_some());
        let _ = core.stop().await;
    }

    /// An `EOSE` under the id of a REQ a re-issue replaced releases nothing
    /// the REQ after it owes and settles none of its endpoint; the `EOSE`
    /// under the new REQ's id does both (Security Rule 12).
    #[tokio::test(start_paused = true)]
    async fn an_eose_to_a_replaced_req_releases_nothing_the_next_one_owes() {
        let dial = ScriptedDial::default().up_after("slow.test", Duration::ZERO);
        let (core, _dir) = dialling_through(&dial);
        keep_rows(&core, &[0xaa]);
        let hex = hex::encode([0xaa; 32]);
        let floor = || core.circle.relay_floor(&hex, "wss://slow.test");
        let began = tokio::time::Instant::now();
        core.start(&[circle_on(0xaa, &["slow.test"])], &[])
            .await
            .expect("session starts");
        run_until(began, secs(2)).await;
        let key = endpoint_of(&core, 0xaa, "slow.test").await;
        let asked = dial.asked_since("slow.test").await[0].expect("premise: a since");
        let owed = asked - 3_600;
        assert!(core.circle.owe_relay_floor(&hex, "wss://slow.test", owed));

        core.repair.note_closed(&key, ClosedKind::Dropped);
        run_until(began, secs(4)).await;
        let written = dial.written_to("slow.test").await;
        let [(_, replaced, _), (_, _, None), (_, fresh, Some(since))] = written.as_slice() else {
            panic!(
                "premise: a CLOSE and a new REQ, not {} frames",
                written.len()
            );
        };
        assert_eq!(*since, owed, "premise: the new REQ asks from the floor");
        assert!(!core.endpoint_settled_for_test(&key.relay_url));

        let intake = core
            .intake
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .expect("a started session holds the intake sender");
        let eose = |id: &str| RawSignal::EndOfStoredEvents {
            relay_url: key.relay_url.clone(),
            subscription_id: SubscriptionId::new(id),
            pool: PlaneKind::Group,
        };
        intake.send(eose(replaced)).await.expect("queued");
        run_until(began, secs(5)).await;
        assert_eq!(
            floor(),
            Some(owed),
            "an EOSE to the replaced REQ released what the new one owes"
        );
        assert!(
            !core.endpoint_settled_for_test(&key.relay_url),
            "an EOSE to the replaced REQ settled the new one"
        );

        intake.send(eose(fresh)).await.expect("queued");
        run_until(began, secs(6)).await;
        assert_eq!(floor(), None, "the new REQ's own EOSE released nothing");
        assert!(core.endpoint_settled_for_test(&key.relay_url));
        let _ = core.stop().await;
    }

    /// The first REQ to a relay after a pause goes out under an id never sent
    /// there, so an `EOSE` the paused connection delivers late, under the id
    /// it was asked under, releases nothing the new REQ owes and settles none
    /// of its endpoint; the new REQ's own `EOSE` does both (Security Rule 12).
    #[tokio::test(start_paused = true)]
    async fn an_eose_from_before_a_pause_releases_nothing_the_next_open_owes() {
        let dial = ScriptedDial::default().up_after("slow.test", Duration::ZERO);
        let (core, _dir) = dialling_through(&dial);
        keep_rows(&core, &[0xaa]);
        let hex = hex::encode([0xaa; 32]);
        let floor = || core.circle.relay_floor(&hex, "wss://slow.test");
        let began = tokio::time::Instant::now();
        core.start(&[circle_on(0xaa, &["slow.test"])], &[])
            .await
            .expect("session starts");
        run_until(began, secs(2)).await;
        let key = endpoint_of(&core, 0xaa, "slow.test").await;
        let asked = dial.asked_since("slow.test").await[0].expect("premise: a since");
        core.pause_subscriptions().await.expect("pause");
        let owed = asked - 3_600;
        assert!(core.circle.owe_relay_floor(&hex, "wss://slow.test", owed));

        core.resume_after_background(Claim::Foreground)
            .await
            .expect("the open");
        let written = dial.written_to("slow.test").await;
        let Some((verb, opened, Some(since))) = written.last() else {
            panic!("premise: the open wrote a REQ last");
        };
        assert_eq!(
            (verb.as_str(), *since),
            ("REQ", owed),
            "premise: the open asks from the floor"
        );
        assert_ne!(
            opened,
            key.sub_id.as_str(),
            "the REQ after the pause went out under the id the paused one was asked under"
        );
        assert!(!core.endpoint_settled_for_test(&key.relay_url));

        let intake = core
            .intake
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .expect("a resumed session holds the intake sender");
        let eose = |id: &str| RawSignal::EndOfStoredEvents {
            relay_url: key.relay_url.clone(),
            subscription_id: SubscriptionId::new(id),
            pool: PlaneKind::Group,
        };
        intake
            .send(eose(key.sub_id.as_str()))
            .await
            .expect("queued");
        tokio::time::sleep(secs(1)).await;
        assert_eq!(
            floor(),
            Some(owed),
            "an EOSE to the paused REQ released what the open owes"
        );
        assert!(
            !core.endpoint_settled_for_test(&key.relay_url),
            "an EOSE to the paused REQ settled the open's"
        );

        intake.send(eose(opened)).await.expect("queued");
        tokio::time::sleep(secs(1)).await;
        assert_eq!(floor(), None, "the open's own EOSE released nothing");
        assert!(core.endpoint_settled_for_test(&key.relay_url));
        let _ = core.stop().await;
    }

    /// The `REQ` and `CLOSE` frames among what a gating front recorded: the
    /// verb, the id and a `REQ`'s `since`.
    fn reqs_and_closes(
        frames: &[crate::relay::recording_front::RecordedFrame],
    ) -> Vec<(String, String, Option<i64>)> {
        frames
            .iter()
            .filter_map(|frame| serde_json::from_str::<serde_json::Value>(&frame.text).ok())
            .filter_map(|frame| {
                let verb = frame[0].as_str()?;
                matches!(verb, "REQ" | "CLOSE").then(|| {
                    (
                        verb.to_owned(),
                        frame[1].as_str().unwrap_or_default().to_owned(),
                        frame[2]["since"].as_i64(),
                    )
                })
            })
            .collect()
    }

    /// An inbox REQ a re-issue replaced while its relay refused it until
    /// this device authenticates is not what the pool asks once the device
    /// has: it asks the new REQ alone, under its own id and from what it
    /// asked, so its `EOSE` releases exactly the floor it reached back to
    /// (Security Rule 12).
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn once_authenticated_the_pool_asks_only_the_inbox_req_that_replaced_a_refused_one() {
        use crate::relay::recording_front::{Gate, RecordingFront};
        async fn within<F: Future>(what: F) -> Result<F::Output, tokio::time::error::Elapsed> {
            tokio::time::timeout(Duration::from_secs(10), what).await
        }
        let _ = crate::relay::allow_ws_loopback_for_test();
        let upstream = nostr_sdk::local_relay::MockRelay::run()
            .await
            .expect("a relay");
        let front = RecordingFront::start_gating_with(
            upstream.url().await.as_str(),
            Gate {
                unwrapped: true,
                hold_challenges: true,
                ..Gate::default()
            },
        );
        let url = RelayUrl::parse(front.url()).expect("the front's url parses");
        let (core, _dir) = build_core();
        core.start(&[], &[front.url().to_owned()])
            .await
            .expect("session starts");
        within(front.wait_for(|frames| reqs_and_closes(frames).len() == 1))
            .await
            .expect("the inbox REQ goes out");
        within(front.wait_for(|_| !front.refused().is_empty()))
            .await
            .expect("premise: the relay refuses it until the device authenticates");
        let asked = reqs_and_closes(&front.frames())[0]
            .2
            .expect("premise: a since");
        let owed = asked - 3_600;
        assert!(core.circle.owe_inbox_floor(url.as_str(), owed));

        let inbox_sub_id = core
            .active
            .read()
            .await
            .as_ref()
            .expect("a session")
            .inbox_sub_id
            .clone();
        let key = RepairKey {
            relay_url: url.clone(),
            sub_id: inbox_sub_id.clone(),
        };
        {
            let _lifecycle = core.lifecycle.lock().await;
            assert_eq!(core.repair_plane().reissue(&key).await, Some(true));
        }
        within(front.wait_for(|_| front.refused().len() == 2))
            .await
            .expect("premise: the relay refuses the new REQ too");
        let reissued = reqs_and_closes(&front.frames());
        let [(_, replaced, _), (close, closed, None), (req, fresh, Some(since))] =
            reissued.as_slice()
        else {
            panic!(
                "premise: a CLOSE and a new REQ, not {} frames",
                reissued.len()
            );
        };
        assert_eq!((close.as_str(), req.as_str()), ("CLOSE", "REQ"));
        assert_eq!(closed, replaced, "the CLOSE names the refused REQ");
        assert_eq!(replaced, inbox_sub_id.as_str());
        assert_ne!(fresh, replaced);
        assert_eq!(*since, owed, "premise: the new REQ asks from the floor");

        front.release_challenges();
        within(core.settles_until_for_test(|| core.circle.inbox_floor(url.as_str()).is_none()))
            .await
            .expect("the EOSE to the REQ asked from the floor never released it");
        let frames = front.frames();
        let authenticated = frames
            .iter()
            .position(|frame| frame.text.starts_with("[\"AUTH\""))
            .expect("the device authenticated");
        assert_eq!(
            reqs_and_closes(&frames[authenticated..]),
            [("REQ".to_owned(), fresh.clone(), Some(owed))],
            "once authenticated, the pool asked other than the new REQ alone"
        );
        let _ = core.stop().await;
    }

    /// The inbox relay, dropped after its `EOSE`, is asked again from no
    /// later than it was asked before, and owes that until its own `EOSE`.
    #[tokio::test(start_paused = true)]
    async fn an_inbox_relay_dropped_after_its_eose_is_asked_again_from_where_it_was_asked() {
        pin_redial_jitter(Some(0));
        let dial = ScriptedDial::default()
            .up_after("inbox.test", Duration::ZERO)
            .ending_stored_events("inbox.test")
            .closes_after("inbox.test", secs(8));
        let (core, _dir) = dialling_through(&dial);
        let floor = || core.circle.inbox_floor("wss://inbox.test");
        let began = tokio::time::Instant::now();
        core.start(&[], &["wss://inbox.test".to_owned()])
            .await
            .expect("session starts");
        run_until(began, secs(7)).await;
        assert_eq!(floor(), None, "premise: its EOSE left it owing nothing");
        run_until(began, secs(9)).await;
        let first = dial.asked_since("inbox.test").await[0];
        assert_eq!(
            floor(),
            first,
            "the dropped relay owes nothing it was asked"
        );
        run_until(began, secs(20)).await;
        assert_eq!(
            dial.reqs_to("inbox.test", began).await,
            [Duration::ZERO, secs(18)]
        );
        let again = dial.asked_since("inbox.test").await[1];
        assert!(
            again <= first,
            "the re-dialled inbox relay was asked from past where it was asked before: \
             {again:?} after {first:?}"
        );
        assert_eq!(floor(), None, "its own EOSE did not release what it owed");
        let _ = core.stop().await;
    }

    /// A relay dropped after its `EOSE`, which a foreground re-anchor
    /// rebuilds before the repair task has read it, is asked from no later
    /// than it was asked before.
    #[tokio::test(start_paused = true)]
    async fn a_relay_a_foreground_open_finds_dropped_is_asked_from_where_it_was_asked() {
        pin_redial_jitter(Some(0));
        let dial = ScriptedDial::default()
            .up_after("drop.test", Duration::ZERO)
            .ending_stored_events("drop.test")
            .closes_after("drop.test", secs(8))
            .up_after("stay.test", Duration::ZERO)
            .ending_stored_events("stay.test");
        let (core, _dir) = dialling_through(&dial);
        keep_rows(&core, &[0xaa]);
        let began = tokio::time::Instant::now();
        core.start(&[circle_on(0xaa, &["drop.test", "stay.test"])], &[])
            .await
            .expect("session starts");
        run_until(began, secs(7)).await;
        let lifecycle = core.lifecycle.lock().await;
        run_until(began, secs(9)).await;
        core.resume_burst(
            &lifecycle,
            BurstKind::Foreground { heard: 0 },
            INBOX_BURSTS_PER_REQ,
            None,
            None,
        )
        .await
        .expect("the re-anchor opens");
        drop(lifecycle);
        assert_eq!(
            dials_since(&dial, "drop.test", began),
            [Duration::ZERO, secs(9)],
            "premise: the re-anchor rebuilt the dropped relay"
        );
        let asked = dial.asked_since("drop.test").await;
        assert!(
            asked.len() == 2 && asked[1] <= asked[0],
            "the rebuilt relay was asked from past where it was asked before: {asked:?}"
        );
        let _ = core.stop().await;
    }

    /// A relay dropped after its `EOSE`, which a pause finds ended before the
    /// repair task has read it, is asked by the next open from no later than
    /// it was asked before.
    #[tokio::test(start_paused = true)]
    async fn a_relay_a_pause_finds_dropped_is_asked_from_where_it_was_asked() {
        pin_redial_jitter(Some(0));
        let dial = ScriptedDial::default()
            .up_after("drop.test", Duration::ZERO)
            .ending_stored_events("drop.test")
            .closes_after("drop.test", secs(8))
            .up_after("stay.test", Duration::ZERO)
            .ending_stored_events("stay.test");
        let (core, _dir) = dialling_through(&dial);
        keep_rows(&core, &[0xaa]);
        let began = tokio::time::Instant::now();
        core.start(&[circle_on(0xaa, &["drop.test", "stay.test"])], &[])
            .await
            .expect("session starts");
        run_until(began, secs(7)).await;
        let lifecycle = core.lifecycle.lock().await;
        run_until(began, secs(9)).await;
        core.pause_locked(&lifecycle).await.expect("pause");
        drop(lifecycle);
        core.open_background_burst().await.expect("the burst opens");
        let asked = dial.asked_since("drop.test").await;
        assert!(
            asked.len() == 2 && asked[1] <= asked[0],
            "the next open asked the relay from past where it was asked before: {asked:?}"
        );
        let _ = core.stop().await;
    }

    /// A relay that ended before any monitor listened — an object the start
    /// keeps and does not dial — is re-dialled from the repair task's
    /// opening read alone.
    #[tokio::test(start_paused = true)]
    async fn a_relay_ended_before_the_monitor_listens_is_redialled() {
        pin_redial_jitter(Some(0));
        let dial = ScriptedDial::default()
            .refuses("refuse.test")
            .up_after("refuse.test", Duration::ZERO);
        let (core, _dir) = dialling_through(&dial);
        keep_rows(&core, &[0xaa]);
        register_live(&core.client, "wss://refuse.test").await;
        let relay = object(&core.client, "refuse.test").await;
        super::dial(&relay);
        relay.wait_for_connection(secs(1)).await;
        assert_eq!(relay.status(), RelayStatus::Idle, "premise");
        let began = tokio::time::Instant::now();
        core.start(&[circle_on(0xaa, &["refuse.test"])], &[])
            .await
            .expect("session starts");
        dial.set_refusing("refuse.test", false);
        run_until(began, secs(11)).await;
        assert_eq!(
            dials_since(&dial, "refuse.test", began),
            [Duration::ZERO, secs(10)]
        );
        let _ = core.stop().await;
    }

    /// A re-dial reached once a stop has begun dials nothing.
    #[tokio::test(start_paused = true)]
    async fn a_redial_reached_once_a_stop_has_begun_dials_nothing() {
        pin_redial_jitter(Some(0));
        let dial = ScriptedDial::default()
            .refuses("refuse.test")
            .up_after("refuse.test", Duration::ZERO);
        let (core, _dir) = dialling_through(&dial);
        keep_rows(&core, &[0xaa]);
        let began = tokio::time::Instant::now();
        core.start(&[circle_on(0xaa, &["refuse.test"])], &[])
            .await
            .expect("session starts");
        dial.set_refusing("refuse.test", false);
        run_until(began, secs(1)).await;
        let from = tokio::time::Instant::now();
        assert!(
            has_ended(object(&core.client, "refuse.test").await.status()),
            "premise: the relay's connection ended"
        );
        core.shutdown_for_test().store(true, Ordering::Release);
        core.repair_plane()
            .redial_one(
                PlaneKind::Group,
                &RelayUrl::parse("wss://refuse.test").expect("a relay url"),
            )
            .await;
        run_until(from, secs(1)).await;
        assert_eq!(
            dials_since(&dial, "refuse.test", from),
            [],
            "a re-dial went out once the stop had begun"
        );
        let _ = core.stop().await;
    }

    /// A relay that refuses the dial of a network change's open is next
    /// dialled one wait after that refusal: an instant a repair pass read
    /// before the change took the lock dates nothing the open did.
    #[tokio::test(start_paused = true)]
    async fn a_relay_refusing_a_network_change_open_is_redialled_a_wait_after_it() {
        pin_redial_jitter(Some(0));
        let dial = ScriptedDial::default()
            .up_after("drop.test", Duration::ZERO)
            .closes_after("drop.test", secs(2))
            .up_after("stay.test", Duration::ZERO);
        let (core, _dir) = dialling_through(&dial);
        keep_rows(&core, &[0xaa]);
        let began = tokio::time::Instant::now();
        core.start(&[circle_on(0xaa, &["drop.test", "stay.test"])], &[])
            .await
            .expect("session starts");
        run_until(began, secs(1)).await;
        // Held across the pause and the open, as the network change holds
        // it; the drop at 2 s wakes a repair pass that waits on it.
        let lifecycle = core.lifecycle.lock().await;
        run_until(began, secs(30)).await;
        dial.set_refusing("drop.test", true);
        core.pause_locked(&lifecycle).await.expect("pause");
        core.resume_burst(
            &lifecycle,
            BurstKind::Foreground { heard: 0 },
            INBOX_BURSTS_PER_REQ,
            None,
            None,
        )
        .await
        .expect("the open opens");
        drop(lifecycle);
        run_until(began, secs(41)).await;
        assert_eq!(
            dials_since(&dial, "drop.test", began),
            [Duration::ZERO, secs(30), secs(40)],
            "the relay the open's dial found refusing was not dialled 10 s after it"
        );
        let _ = core.stop().await;
    }

    /// The inbox relay is dialled again and asked the inbox REQ when the
    /// last open issued it, and not dialled when it did not.
    #[tokio::test(start_paused = true)]
    async fn an_inbox_relay_dropped_while_live_is_redialled_and_its_req_re_issued() {
        pin_redial_jitter(Some(0));
        let dial = ScriptedDial::default()
            .up_after("inbox.test", Duration::ZERO)
            .closes_after("inbox.test", secs(8))
            .ending_stored_events("inbox.test");
        let (core, _dir) = dialling_through(&dial);
        let began = tokio::time::Instant::now();
        core.start(&[], &["wss://inbox.test".to_owned()])
            .await
            .expect("session starts");
        run_until(began, secs(20)).await;
        assert_eq!(
            (
                dials_since(&dial, "inbox.test", began),
                dial.reqs_to("inbox.test", began).await
            ),
            (
                vec![Duration::ZERO, secs(18)],
                vec![Duration::ZERO, secs(18)]
            ),
            "the inbox relay was not dialled again, or not asked the inbox REQ again",
        );

        // A background burst off its turn of the inbox fold dials the inbox
        // relay and issues it nothing: its drop is not dialled again.
        core.pause_subscriptions().await.expect("pause");
        core.resume_burst_for_test(BurstKind::Background, 2)
            .await
            .expect("the burst on the fold's turn opens");
        core.pause_subscriptions().await.expect("pause");
        run_until(tokio::time::Instant::now(), secs(1)).await;
        let off_turn = tokio::time::Instant::now();
        core.resume_burst_for_test(BurstKind::Background, 2)
            .await
            .expect("the burst off the fold's turn opens");
        assert!(
            !core.inbox_req_open.load(Ordering::Acquire),
            "premise: the burst did not issue the inbox REQ"
        );
        run_until(off_turn, secs(60)).await;
        assert_eq!(
            dials_since(&dial, "inbox.test", off_turn),
            [Duration::ZERO],
            "an inbox relay no REQ was issued to was dialled again",
        );
        let _ = core.stop().await;
    }

    /// A relay that refuses every dial is dialled on the pool's own
    /// schedule, the start's failed dial counted: 65 dials in the hour.
    #[tokio::test(start_paused = true)]
    async fn a_refusing_relay_is_redialled_on_the_pools_schedule() {
        pin_redial_jitter(Some(0));
        let dial = ScriptedDial::default().refuses("refuse.test");
        let (core, _dir) = dialling_through(&dial);
        keep_rows(&core, &[0xaa]);
        let began = tokio::time::Instant::now();
        core.start(&[circle_on(0xaa, &["refuse.test"])], &[])
            .await
            .expect("session starts");
        run_until(began, secs(3_600)).await;
        let expected: Vec<Duration> = [0, 10, 30, 50, 80, 110, 150, 190, 240, 290]
            .into_iter()
            .chain((350..3_600).step_by(60))
            .map(secs)
            .collect();
        assert_eq!(expected.len(), 65);
        assert_eq!(dials_since(&dial, "refuse.test", began), expected);
        let _ = core.stop().await;
    }

    /// A relay dropped after it connected starts the count over: dialled
    /// 10 s after the drop, then on the schedule of its failed dials, and
    /// 10 s after the next drop once a dial connects again.
    #[tokio::test(start_paused = true)]
    async fn a_relay_that_connected_counts_its_failed_redials_afresh() {
        pin_redial_jitter(Some(0));
        let dial = ScriptedDial::default()
            .up_after("flap.test", Duration::ZERO)
            .closes_after("flap.test", secs(1));
        let (core, _dir) = dialling_through(&dial);
        keep_rows(&core, &[0xaa]);
        let began = tokio::time::Instant::now();
        core.start(&[circle_on(0xaa, &["flap.test"])], &[])
            .await
            .expect("session starts");
        dial.set_refusing("flap.test", true);
        run_until(began, secs(62)).await;
        dial.set_refusing("flap.test", false);
        run_until(began, secs(103)).await;
        assert_eq!(
            dials_since(&dial, "flap.test", began),
            [0, 11, 21, 41, 61, 91, 102].map(secs),
        );
        let _ = core.stop().await;
    }

    /// A relay that refuses the start's own dial — before the start has
    /// modelled anything a status change could be read against — is dialled
    /// again, and asked its REQ once it connects.
    #[tokio::test(start_paused = true)]
    async fn a_relay_that_refuses_the_start_is_redialled_and_asked() {
        pin_redial_jitter(Some(0));
        let dial = ScriptedDial::default()
            .refuses("refuse.test")
            .up_after("refuse.test", Duration::ZERO);
        let (core, _dir) = dialling_through(&dial);
        keep_rows(&core, &[0xaa]);
        let began = tokio::time::Instant::now();
        core.start(&[circle_on(0xaa, &["refuse.test"])], &[])
            .await
            .expect("session starts");
        dial.set_refusing("refuse.test", false);
        run_until(began, secs(11)).await;
        assert_eq!(
            dials_since(&dial, "refuse.test", began),
            [Duration::ZERO, secs(10)]
        );
        assert_eq!(dial.reqs_to("refuse.test", began).await, [secs(10)]);
        let _ = core.stop().await;
    }

    /// A circle subscribe whose new relay refuses has it dialled again once
    /// the subscribe has modelled it, and asked the circle's REQ. The
    /// circle's other new relay keeps the subscribe in its connect wait, so
    /// the refusal is read while the circle is not yet in the model.
    #[tokio::test(start_paused = true)]
    async fn a_relay_a_circle_subscribe_finds_refusing_is_redialled() {
        pin_redial_jitter(Some(0));
        let dial = ScriptedDial::default()
            .up_after("up.test", Duration::ZERO)
            .ending_stored_events("up.test")
            .refuses("new.test")
            .up_after("new.test", Duration::ZERO)
            .up_after("slow.test", Duration::ZERO);
        let (core, _dir) = dialling_through(&dial);
        keep_rows(&core, &[0xaa, 0xbb]);
        let began = tokio::time::Instant::now();
        core.start(&[circle_on(0xaa, &["up.test"])], &[])
            .await
            .expect("session starts");
        // The start's own passes are over: the repair task is idle.
        run_until(began, secs(1)).await;
        dial.hold_next_dial("slow.test");
        core.subscribe_circle(&circle_on(0xbb, &["new.test", "slow.test"]))
            .await
            .expect("the circle is subscribed");
        dial.set_refusing("new.test", false);
        run_until(began, secs(12)).await;
        assert_eq!(dials_since(&dial, "new.test", began), [secs(1), secs(11)]);
        assert_eq!(dial.reqs_to("new.test", began).await, [secs(11)]);
        dial.release_dials();
        let _ = core.stop().await;
    }

    /// Nothing is dialled while the radio is off: a re-dial scheduled
    /// before a pause is gone with it.
    #[tokio::test(start_paused = true)]
    async fn nothing_redials_while_the_radio_is_off() {
        pin_redial_jitter(Some(0));
        let dial = ScriptedDial::default()
            .up_after("drop.test", Duration::ZERO)
            .closes_after("drop.test", secs(2))
            .up_after("inbox.test", Duration::ZERO)
            .closes_after("inbox.test", secs(2));
        let (core, _dir) = dialling_through(&dial);
        keep_rows(&core, &[0xaa]);
        let began = tokio::time::Instant::now();
        core.start(
            &[circle_on(0xaa, &["drop.test"])],
            &["wss://inbox.test".to_owned()],
        )
        .await
        .expect("session starts");
        run_until(began, secs(3)).await;
        assert!(
            core.repair.next_redial().is_some(),
            "premise: the drops are scheduled"
        );
        core.pause_subscriptions().await.expect("pause");
        assert_eq!(core.repair.next_redial(), None, "the pause kept a re-dial");
        run_until(began, secs(3_600)).await;
        assert_eq!(
            (
                dials_since(&dial, "drop.test", began),
                dials_since(&dial, "inbox.test", began)
            ),
            (vec![Duration::ZERO], vec![Duration::ZERO]),
            "a relay was dialled with the radio off",
        );
        assert_eq!(core.unrequested_connections(), 0);
        let _ = core.stop().await;
    }

    /// A re-dial already due and parked on the lifecycle lock when a pause
    /// wins it dials nothing, and reads no pool while paused.
    #[tokio::test(start_paused = true)]
    async fn a_redial_parked_behind_a_pause_dials_nothing() {
        pin_redial_jitter(Some(0));
        let dial = ScriptedDial::default()
            .up_after("drop.test", Duration::ZERO)
            .closes_after("drop.test", secs(2));
        let (core, _dir) = dialling_through(&dial);
        keep_rows(&core, &[0xaa]);
        let began = tokio::time::Instant::now();
        core.start(&[circle_on(0xaa, &["drop.test"])], &[])
            .await
            .expect("session starts");
        run_until(began, secs(11)).await;
        let lifecycle = core.lifecycle.lock().await;
        // The re-dial falls due at 12 s, and its pass parks on the lock.
        run_until(began, secs(13)).await;
        core.pause_locked(&lifecycle).await.expect("pause");
        drop(lifecycle);
        run_until(began, secs(3_600)).await;
        assert_eq!(
            dials_since(&dial, "drop.test", began),
            [Duration::ZERO],
            "a re-dial parked behind the pause dialled"
        );
        assert_eq!(
            core.repair.next_redial(),
            None,
            "a pass parked behind the pause scheduled a re-dial while paused"
        );
        let _ = core.stop().await;
    }

    /// A status the monitor read as live before a pause, and noted only
    /// after the pause cleared the repair state, neither dials nor schedules
    /// a re-dial through a pass parked on the lifecycle lock behind that
    /// pause.
    #[tokio::test(start_paused = true)]
    async fn a_pools_change_noted_behind_a_pause_dials_nothing() {
        pin_redial_jitter(Some(0));
        let dial = ScriptedDial::default()
            .up_after("drop.test", Duration::ZERO)
            .closes_after("drop.test", secs(2));
        let (core, _dir) = dialling_through(&dial);
        keep_rows(&core, &[0xaa]);
        let began = tokio::time::Instant::now();
        core.start(&[circle_on(0xaa, &["drop.test"])], &[])
            .await
            .expect("session starts");
        run_until(began, secs(11)).await;
        let lifecycle = core.lifecycle.lock().await;
        run_until(began, secs(13)).await;
        core.pause_locked(&lifecycle).await.expect("pause");
        core.repair.note_pools_changed();
        drop(lifecycle);
        run_until(began, secs(3_600)).await;
        assert_eq!(
            dials_since(&dial, "drop.test", began),
            [Duration::ZERO],
            "a pass parked behind the pause dialled for a change noted after it"
        );
        assert_eq!(
            core.repair.next_redial(),
            None,
            "a pass parked behind the pause scheduled a re-dial while paused"
        );
        let _ = core.stop().await;
    }

    /// A relay let go while its re-dial is scheduled — its only circle
    /// unsubscribed, before the follow takes it out of the pool — is not
    /// dialled.
    #[tokio::test(start_paused = true)]
    async fn a_relay_no_longer_wanted_is_not_redialled() {
        pin_redial_jitter(Some(0));
        let dial = ScriptedDial::default()
            .up_after("drop.test", Duration::ZERO)
            .closes_after("drop.test", secs(2))
            .up_after("stay.test", Duration::ZERO);
        let (core, _dir) = dialling_through(&dial);
        keep_rows(&core, &[0xaa, 0xbb]);
        let began = tokio::time::Instant::now();
        core.start(
            &[
                circle_on(0xaa, &["drop.test"]),
                circle_on(0xbb, &["stay.test"]),
            ],
            &[],
        )
        .await
        .expect("session starts");
        run_until(began, secs(5)).await;
        assert!(core.repair.next_redial().is_some(), "premise: scheduled");
        {
            let _lifecycle = core.lifecycle.lock().await;
            core.repair_plane()
                .unsubscribe_circle_locked(&hex::encode([0xaa; 32]))
                .await
                .expect("the circle is unsubscribed");
        }
        run_until(began, secs(60)).await;
        assert!(
            core.client.relay("wss://drop.test").await.is_ok(),
            "premise: nothing took the relay out of the pool"
        );
        assert_eq!(
            dials_since(&dial, "drop.test", began),
            [Duration::ZERO],
            "a relay no circle wants was dialled again"
        );
        let _ = core.stop().await;
    }

    /// An event of a REQ being closed that reaches the worker during the close
    /// is not left held: the close takes in what the REQ held no earlier than
    /// it retires the REQ's route. It redeems nothing: the cursor and what the
    /// relay owes the circle stand.
    #[tokio::test(start_paused = true)]
    async fn an_event_the_worker_reads_during_a_close_is_not_left_held() {
        use crate::relay::live_sync::supervisor::RawEvent;
        use nostr::prelude::{EventBuilder, Kind};

        /// Lets every task run until each waits: the paused clock moves only
        /// then.
        const IDLE: Duration = Duration::from_millis(1);
        let dial = ScriptedDial::default().up_after("slow.test", Duration::ZERO);
        let (core, _dir) = dialling_through(&dial);
        keep_rows(&core, &[0xaa]);
        core.start(&[circle_on(0xaa, &["slow.test"])], &[])
            .await
            .expect("session starts");
        let slow = endpoint_of(&core, 0xaa, "slow.test").await;
        let hex = hex::encode([0xaa; 32]);
        let circle = core
            .processor
            .circle_routed_by(&[0xaa; 32])
            .expect("the circle is routed");
        let held = || {
            core.processor
                .receive_state()
                .holds_unread_input(core.processor.host(), &circle)
        };
        let intake = core
            .intake
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .expect("a started session holds the intake sender");
        let send_one = || async {
            let event = EventBuilder::new(Kind::Custom(445), "__panic_for_test__")
                .tags(vec![nostr::prelude::Tag::custom("h", [hex.clone()])])
                .finalize(&Keys::generate())
                .expect("signed");
            intake
                .send(RawSignal::Event(Box::new(RawEvent {
                    relay_url: slow.relay_url.clone(),
                    subscription_id: slow.sub_id.clone(),
                    event,
                    pool: PlaneKind::Group,
                })))
                .await
                .expect("the event is queued");
            tokio::time::sleep(IDLE).await;
        };
        send_one().await;
        assert!(held(), "premise: the relay is mid-replay");
        let owed = crate::util::unix_now_secs() - 3_600;
        assert!(core.circle.owe_relay_floor(&hex, "wss://slow.test", owed));
        let cursor = || {
            core.circle
                .read_sync_cursor(&group_cursor_stream(&hex))
                .expect("the cursor is read")
        };
        let stood = cursor();

        // The close stops where it retires the REQ's route, or at a flush
        // made before that; the event reaches the worker behind it.
        let routing = core.router.read().await;
        let batches = core.processor.stored.lock().await;
        let mut close = Box::pin(core.unsubscribe_circle(&hex));
        assert!(tokio::time::timeout(IDLE, &mut close).await.is_err());
        send_one().await;
        drop(batches);
        assert!(tokio::time::timeout(IDLE, &mut close).await.is_err());
        drop(routing);
        close.await.expect("the circle is unsubscribed");
        tokio::time::sleep(IDLE).await;

        assert!(
            !held(),
            "an event of a closed REQ is held with nothing left to take it in"
        );
        assert_eq!(cursor(), stood, "closing a REQ moved the circle's cursor");
        assert_eq!(
            core.circle.relay_floor(&hex, "wss://slow.test"),
            Some(owed),
            "closing a REQ released what its relay owes the circle"
        );
        // A sender held here would keep the worker from ending at the stop.
        drop(intake);
        let _ = core.stop().await;
    }

    /// A circle whose live subscribe fails is left held by nothing: what its
    /// REQ held by then is taken in, and the REQ keeps no window and expects
    /// no `EOSE`.
    #[tokio::test(start_paused = true)]
    async fn a_live_subscribe_that_fails_leaves_nothing_held() {
        use crate::relay::live_sync::supervisor::RawEvent;
        use nostr::prelude::{EventBuilder, Kind, Tag};

        /// As in `an_event_the_worker_reads_during_a_close_is_not_left_held`.
        const IDLE: Duration = Duration::from_millis(1);
        let dial = ScriptedDial::default()
            .up_after("up.test", Duration::ZERO)
            .ending_stored_events("up.test");
        let (core, _dir) = dialling_through(&dial);
        keep_rows(&core, &[0xaa]);
        core.start(&[circle_on(0xaa, &["up.test"])], &[])
            .await
            .expect("session starts");
        tokio::time::sleep(IDLE).await;
        assert!(
            core.processor.eose_wait_ends().is_none(),
            "premise: nothing owes an EOSE"
        );
        keep_rows(&core, &[0xbb]);
        let added = circle_on(0xbb, &["up.test"]);
        let hex = added.group_id_hex.clone();
        let circle = core
            .processor
            .circle_routed_by(&[0xbb; 32])
            .expect("the circle is routed");
        let key = endpoint(
            "wss://up.test",
            &derive_dynamic_group_sub_id(&core.salt, &core.own_pubkey.to_bytes(), &hex),
        );
        let intake = core
            .intake
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .expect("a started session holds the intake sender");
        let event = EventBuilder::new(Kind::Custom(445), "__panic_for_test__")
            .tags(vec![Tag::custom("h", [hex.clone()])])
            .finalize(&Keys::generate())
            .expect("signed");
        let id = event.id;
        core.fail_next_subscribe_of_for_test(&hex);

        // The router's lock is fair, so reads queued between the subscribe's
        // writes place the event behind the REQ's registration and ahead of
        // its rollback.
        let first = core.router.read().await;
        let mut subscribe = Box::pin(core.subscribe_circle(&added));
        assert!(tokio::time::timeout(IDLE, &mut subscribe).await.is_err());
        let mut second = Box::pin(core.router.read());
        assert!(futures::poll!(&mut second).is_pending());
        drop(first);
        assert!(tokio::time::timeout(IDLE, &mut subscribe).await.is_err());
        let second = second.await;
        intake
            .send(RawSignal::Event(Box::new(RawEvent {
                relay_url: key.relay_url.clone(),
                subscription_id: key.sub_id.clone(),
                event,
                pool: PlaneKind::Group,
            })))
            .await
            .expect("the event is queued");
        tokio::time::sleep(IDLE).await;
        drop(second);
        assert!(subscribe.await.is_err(), "premise: the subscribe fails");

        assert!(
            core.group_events_taken_in_for_test().contains(&id),
            "premise: the event was read while the REQ was being issued"
        );
        assert!(
            !core
                .processor
                .receive_state()
                .holds_unread_input(core.processor.host(), &circle),
            "the circle's sends wait on a REQ that was never issued"
        );
        assert!(
            core.processor.last_delivery_secs(&key).is_none()
                && core.processor.eose_wait_ends().is_none(),
            "a REQ that was never issued is still waited on"
        );
        drop(intake);
        let _ = core.stop().await;
    }

    /// A stop while re-dials are scheduled dials nothing and leaves no task.
    #[tokio::test(start_paused = true)]
    async fn a_stop_during_a_scheduled_redial_dials_nothing() {
        pin_redial_jitter(Some(0));
        let dial = ScriptedDial::default()
            .up_after("drop.test", Duration::ZERO)
            .closes_after("drop.test", secs(2))
            .up_after("inbox.test", Duration::ZERO)
            .closes_after("inbox.test", secs(2));
        let (core, _dir) = dialling_through(&dial);
        keep_rows(&core, &[0xaa]);
        let began = tokio::time::Instant::now();
        core.start(
            &[circle_on(0xaa, &["drop.test"])],
            &["wss://inbox.test".to_owned()],
        )
        .await
        .expect("session starts");
        run_until(began, secs(5)).await;
        assert!(core.repair.next_redial().is_some(), "premise: scheduled");
        assert_eq!(
            core.stop().await,
            StopOutcome::Drained,
            "a task outlived the stop"
        );
        run_until(began, secs(3_600)).await;
        assert_eq!(
            (
                dials_since(&dial, "drop.test", began),
                dials_since(&dial, "inbox.test", began)
            ),
            (vec![Duration::ZERO], vec![Duration::ZERO]),
            "a relay was dialled after the stop",
        );
    }

    /// Every dial of both live pools goes to a fresh object, whatever path
    /// makes it: a start, a re-dial, a circle subscribe, a foreground
    /// re-anchor and a burst after a pause.
    #[tokio::test(start_paused = true)]
    async fn a_redial_never_dials_an_object_it_reused() {
        pin_redial_jitter(Some(0));
        REUSED_DIALS.set(0);
        let dial = ScriptedDial::default()
            .up_after("up.test", Duration::ZERO)
            .closes_after("up.test", secs(3))
            .refuses("refuse.test")
            .up_after("new.test", Duration::ZERO)
            .up_after("inbox.test", Duration::ZERO)
            .closes_after("inbox.test", secs(4));
        let (core, _dir) = dialling_through(&dial);
        keep_rows(&core, &[0xaa, 0xbb]);
        let began = tokio::time::Instant::now();
        core.start(
            &[circle_on(0xaa, &["up.test", "refuse.test"])],
            &["wss://inbox.test".to_owned()],
        )
        .await
        .expect("session starts");
        run_until(began, secs(30)).await;
        core.subscribe_circle(&circle_on(0xbb, &["new.test"]))
            .await
            .expect("the circle is subscribed");
        let _ = core.resume_after_background(Claim::Foreground).await;
        core.pause_subscriptions().await.expect("pause");
        core.open_background_burst().await.expect("burst opens");
        run_until(began, secs(120)).await;
        let dials = ["up.test", "refuse.test", "new.test", "inbox.test"]
            .map(|host| dial.dials_to(host).len());
        assert!(
            dials.iter().all(|n| *n >= 2),
            "premise: every path dialled every relay it could: {dials:?}"
        );
        assert_eq!(
            REUSED_DIALS.get(),
            0,
            "a dial went to an object used before"
        );
        let _ = core.stop().await;
    }

    /// An open rebuilds and dials a relay whose connection ended, and leaves
    /// a connected one and one still connecting alone: told apart by the
    /// dials each relay was made.
    #[tokio::test(start_paused = true)]
    async fn an_open_rebuilds_only_relays_whose_connection_ended() {
        pin_redial_jitter(Some(0));
        let dial = ScriptedDial::default()
            .up_after("up.test", Duration::ZERO)
            .up_after("drop.test", Duration::ZERO)
            .closes_after("drop.test", secs(1))
            .up_after("slow.test", secs(3_600));
        let (core, _dir) = dialling_through(&dial);
        keep_rows(&core, &[0xaa]);
        let began = tokio::time::Instant::now();
        core.start(
            &[circle_on(0xaa, &["up.test", "drop.test", "slow.test"])],
            &[],
        )
        .await
        .expect("session starts");
        run_until(began, secs(6)).await;
        let dials = || ["up.test", "drop.test", "slow.test"].map(|host| dial.dials_to(host).len());
        assert_eq!(
            dials(),
            [1, 1, 1],
            "premise: one dial each before the re-anchor"
        );

        let _ = core.resume_after_background(Claim::Foreground).await;
        assert_eq!(
            dials(),
            [1, 2, 1],
            "a foreground re-anchor rebuilt a relay that was up or still connecting, or \
             left one whose connection ended"
        );

        core.pause_subscriptions().await.expect("pause");
        core.open_background_burst().await.expect("burst opens");
        let [up, _, slow] = dials();
        assert_eq!(
            (up, slow),
            (2, 2),
            "a burst after a pause did not rebuild a relay the pause ended"
        );
        let _ = core.stop().await;
    }

    /// A pool that loses every relay while live says the network is back
    /// once a re-dial reads one connected; a pause's own terminations, and
    /// one relay flapping beside another that stays up, say nothing.
    #[tokio::test(start_paused = true)]
    async fn losing_every_relay_while_live_raises_network_back() {
        pin_redial_jitter(Some(0));
        let dial = ScriptedDial::default()
            .up_after("a.test", Duration::ZERO)
            .closes_after("a.test", secs(2))
            .up_after("b.test", Duration::ZERO)
            .closes_after("b.test", secs(2));
        let (core, _dir) = dialling_through(&dial);
        keep_rows(&core, &[0xaa]);
        let began = tokio::time::Instant::now();
        core.start(&[circle_on(0xaa, &["a.test", "b.test"])], &[])
            .await
            .expect("session starts");
        run_until(began, secs(11)).await;
        assert_eq!(core.repair.network_backs(), 0, "nothing came back yet");
        run_until(began, secs(13)).await;
        assert_eq!(
            core.repair.network_backs(),
            1,
            "every relay lost while live and one back is one network return"
        );
        let _ = core.stop().await;

        let dial = ScriptedDial::default()
            .up_after("a.test", Duration::ZERO)
            .closes_after("a.test", secs(2))
            .up_after("b.test", Duration::ZERO);
        let (core, _dir) = dialling_through(&dial);
        keep_rows(&core, &[0xaa]);
        let began = tokio::time::Instant::now();
        core.start(&[circle_on(0xaa, &["a.test", "b.test"])], &[])
            .await
            .expect("session starts");
        run_until(began, secs(13)).await;
        core.pause_subscriptions().await.expect("pause");
        core.open_background_burst().await.expect("burst opens");
        run_until(began, secs(30)).await;
        assert_eq!(
            core.repair.network_backs(),
            0,
            "one relay flapping beside another, or a pause, was read as a network loss"
        );
        let _ = core.stop().await;
    }

    /// One pass of re-issues logs one line, its count bucketed and no relay
    /// named: three circles' REQs on one re-dialled relay are not counted
    /// out.
    #[tokio::test(start_paused = true)]
    async fn a_redials_reissues_log_one_bucketed_line_naming_no_relay() {
        pin_redial_jitter(Some(0));
        let dial = ScriptedDial::default()
            .up_after("drop.test", Duration::ZERO)
            .closes_after("drop.test", secs(8))
            .up_after("one.test", Duration::ZERO)
            .up_after("two.test", Duration::ZERO)
            .up_after("three.test", Duration::ZERO);
        let (core, _dir) = dialling_through(&dial);
        keep_rows(&core, &[0xa1, 0xa2, 0xa3]);
        let began = tokio::time::Instant::now();
        let lines = crate::test_log::capture_log_lines(async {
            core.start(
                &[
                    circle_on(0xa1, &["drop.test", "one.test"]),
                    circle_on(0xa2, &["drop.test", "two.test"]),
                    circle_on(0xa3, &["drop.test", "three.test"]),
                ],
                &[],
            )
            .await
            .expect("session starts");
            run_until(began, secs(20)).await;
        })
        .await;
        assert_eq!(
            dial.reqs_to("drop.test", began).await.len(),
            6,
            "premise: three REQs, each asked again after the re-dial"
        );
        let reissues: Vec<&String> = lines.iter().filter(|l| l.contains("re-issued")).collect();
        assert_eq!(reissues.len(), 1, "one pass, one line: {reissues:?}");
        assert!(
            reissues[0].contains("2-4") && !reissues[0].contains(" 3 "),
            "the count was not bucketed: {reissues:?}"
        );
        for line in &lines {
            for needle in ["drop.test", "one.test", "two.test", "three.test", "wss://"] {
                assert!(!line.contains(needle), "a line names a relay: {line}");
            }
            for byte in [0xa1_u8, 0xa2, 0xa3] {
                assert!(
                    !line.contains(&hex::encode([byte; 4])),
                    "a line names a circle"
                );
            }
        }
        let _ = core.stop().await;
    }

    /// A relay flapping at the shortest re-dial still lets its circle be
    /// marked caught up between re-dials: the silent-relay release comes
    /// before the next re-issue forgets the mark.
    #[tokio::test(start_paused = true)]
    async fn a_relay_flapping_at_the_shortest_redial_still_lets_its_circle_catch_up() {
        pin_redial_jitter(Some(-(i64::try_from(REDIAL_JITTER_SECS).expect("small"))));
        let dial = ScriptedDial::default()
            .up_after("flap.test", Duration::ZERO)
            .closes_after("flap.test", secs(1));
        let (core, _dir) = dialling_through(&dial);
        keep_rows(&core, &[0xaa]);
        let group =
            <crate::nostr::mls::types::GroupId as crate::nostr::mls::types::GroupIdExt>::from_slice(
                &[0xaa; 32],
            );
        let caught_up = || core.circle.host().is_caught_up(&group);
        let began = tokio::time::Instant::now();
        core.start(&[circle_on(0xaa, &["flap.test"])], &[])
            .await
            .expect("session starts");
        // Dialled at 0, 8, 16 …: each connection drops after 1 s and is
        // dialled again 7 s later; its REQ is released 5 s after it went out.
        for (re_dialled, released) in [(8, 6), (16, 14), (24, 22)] {
            run_until(began, secs(released)).await;
            assert!(caught_up(), "not caught up at {released} s");
            run_until(began, Duration::from_millis(re_dialled * 1_000 + 500)).await;
            assert!(
                !caught_up(),
                "premise: the re-issue at {re_dialled} s forgot the mark"
            );
        }
        assert_eq!(
            dials_since(&dial, "flap.test", began),
            [0, 8, 16, 24].map(secs)
        );
        let _ = core.stop().await;
    }

    /// Which removal a relay object meets after the relay pool's retry
    /// would have orphaned its connection task.
    #[derive(Debug, Clone, Copy)]
    enum Removal {
        Pause,
        Stop,
        LetGo,
        Open,
        Redial,
    }

    /// Leaves `host`'s object in `pool` as the pool's retry orphans one: a
    /// disconnect while its socket's close is held, a dial on the same object
    /// asked meanwhile and made once that close ends, then that dial
    /// refused, so the object reads `Idle`. A connection task that retried
    /// would now sleep on the refusal and dial again whatever is done to the
    /// object; with the retry off, it waits for a dial to be asked of it.
    async fn leave_as_the_retry_orphans(dial: &ScriptedDial, pool: &Client, host: &str) {
        let relay = object(pool, host).await;
        dial.hold_next_dial(host);
        let dialled = dial.dials_to(host).len();
        relay.disconnect();
        let again = {
            let relay = relay.clone();
            tokio::spawn(async move { relay.try_connect().timeout(secs(60)).await })
        };
        // Yields, never sleeps: the clock stands until the task has decided.
        while relay.status() != RelayStatus::Connecting {
            tokio::task::yield_now().await;
        }
        dial.release_closes();
        // The relay's one connection task makes the new dial only once the
        // old connection has closed.
        while dial.dials_to(host).len() == dialled {
            tokio::task::yield_now().await;
        }
        dial.release_dials();
        assert!(again.await.expect("the dial ends").is_err());
        assert_eq!(relay.status(), RelayStatus::Idle);
    }

    /// No connection task outlives what the session does to its relay: a
    /// pause, a stop, letting the relay go, an open's rebuild or a re-dial
    /// of an object left as the pool's retry orphans one dials nothing more
    /// in half an hour, beyond the one dial a rebuild makes.
    async fn no_task_outlives(removal: Removal, inbox: bool) {
        pin_redial_jitter(Some(-(i64::try_from(REDIAL_JITTER_SECS).expect("small"))));
        let dial = ScriptedDial::default()
            .up_after("orphan.test", Duration::ZERO)
            .hold_closes("orphan.test")
            .up_after("other.test", Duration::ZERO);
        let (core, _dir) = dialling_through(&dial);
        keep_rows(&core, &[0xaa, 0xbb]);
        let (circles, inbox_relays) = if inbox {
            (vec![], vec!["wss://orphan.test".to_owned()])
        } else {
            (
                vec![
                    circle_on(0xaa, &["orphan.test"]),
                    circle_on(0xbb, &["other.test"]),
                ],
                vec![],
            )
        };
        core.start(&circles, &inbox_relays)
            .await
            .expect("session starts");
        let pool = if inbox { &core.inbox } else { &core.client };
        leave_as_the_retry_orphans(&dial, pool, "orphan.test").await;

        let at = tokio::time::Instant::now();
        let before = dial.dials_to("orphan.test").len();
        let rebuilt = match removal {
            Removal::Pause => {
                core.pause_subscriptions().await.expect("pause");
                0
            }
            Removal::Stop => {
                assert_eq!(core.stop().await, StopOutcome::Drained);
                0
            }
            Removal::LetGo => {
                core.unsubscribe_circle(&hex::encode([0xaa; 32]))
                    .await
                    .expect("the circle is unsubscribed");
                0
            }
            Removal::Open => {
                let _ = core.resume_after_background(Claim::Foreground).await;
                1
            }
            Removal::Redial => 1,
        };
        run_until(at, secs(1_800)).await;
        assert_eq!(
            dial.dials_to("orphan.test").len() - before,
            rebuilt,
            "{removal:?} of an {} relay: a connection task dialled behind it",
            if inbox { "inbox" } else { "engine" },
        );
        if rebuilt > 0 {
            // An old task that dialled first would leave its own object in
            // the pool, which the rebuild then skips: the dial count alone
            // cannot tell the two apart.
            let pool = if inbox { &core.inbox } else { &core.client };
            assert_eq!(
                object(pool, "orphan.test").await.stats().attempts(),
                1,
                "{removal:?}: the pool holds an object that dialled before the rebuild",
            );
        }
        assert_eq!(core.unrequested_connections(), 0);
        let _ = core.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn no_live_relay_dials_after_a_pause_whatever_its_task_was_doing() {
        no_task_outlives(Removal::Pause, false).await;
    }

    #[tokio::test(start_paused = true)]
    async fn no_inbox_relay_dials_after_a_pause_whatever_its_task_was_doing() {
        no_task_outlives(Removal::Pause, true).await;
    }

    #[tokio::test(start_paused = true)]
    async fn no_live_relay_dials_after_stop() {
        no_task_outlives(Removal::Stop, false).await;
    }

    #[tokio::test(start_paused = true)]
    async fn no_inbox_relay_dials_after_stop() {
        no_task_outlives(Removal::Stop, true).await;
    }

    #[tokio::test(start_paused = true)]
    async fn no_relay_let_go_dials_again() {
        no_task_outlives(Removal::LetGo, false).await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_rebuilt_relay_is_dialled_once_whatever_its_old_task_was_doing() {
        no_task_outlives(Removal::Open, false).await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_rebuilt_inbox_relay_is_dialled_once_whatever_its_old_task_was_doing() {
        no_task_outlives(Removal::Open, true).await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_redialled_relay_is_dialled_once_whatever_its_old_task_was_doing() {
        no_task_outlives(Removal::Redial, false).await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_redialled_inbox_relay_is_dialled_once_whatever_its_old_task_was_doing() {
        no_task_outlives(Removal::Redial, true).await;
    }

    /// A monitor that fell behind its pool's notifications still has every
    /// relay up re-issued what it lacks, and the pools read again.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_monitor_that_falls_behind_still_has_every_connected_relay_asked() {
        let _ = crate::relay::allow_ws_loopback_for_test();
        let relay = nostr_sdk::local_relay::MockRelay::run()
            .await
            .expect("mock relay starts");
        let url = relay.url().await.to_string();
        let client = build_engine_client();
        register_live(&client, url.as_str()).await;
        dial_fresh(&client).await;
        wait_connected(&client, SUBSCRIBE_CONNECT_WAIT).await;
        let relay_url = RelayUrl::parse(&url).expect("the url parses");
        let repair = Arc::new(RepairQueue::default());
        let watch = RadioOffWatch {
            radio_off: Arc::new(AtomicBool::new(false)),
            repair: Arc::clone(&repair),
            client: client.clone(),
            cut: Arc::new(AtomicUsize::new(0)),
        };
        assert!(watch.is_up(&relay_url).await, "premise: the relay is up");
        let (notify_tx, notify_rx) = broadcast::channel(1);
        let (cancel_tx, cancel_rx) = watch::channel(false);
        for _ in 0..3 {
            let _ = notify_tx.send(MonitorNotification::StatusChanged {
                relay_url: relay_url.clone(),
                status: RelayStatus::Connecting,
            });
        }
        let task = tokio::spawn(run_monitor(
            notify_rx,
            EventBus::new(),
            Arc::new(AtomicBool::new(false)),
            watch,
            cancel_rx,
        ));
        while !notify_tx.is_empty() {
            tokio::task::yield_now().await;
        }
        cancel_tx.send(true).expect("the monitor task holds it");
        task.await.expect("the monitor task exits on cancel");
        assert_eq!(repair.take_reconnected(), [relay_url]);
        assert!(repair.take_pools_changed().is_some());
        client.shutdown().await;
    }

    /// A socket up while the radio is off is cut and counted even when the
    /// monitor fell behind and its `Connected` was among what was skipped, and
    /// the cut is said in words that name no relay.
    ///
    /// The one notification the stream still holds is a `Disconnected`, which
    /// the radio-off watch rightly ignores, so only the lag can find the
    /// socket.
    #[tokio::test]
    async fn a_socket_announced_only_in_a_lag_while_the_radio_is_off_is_cut_and_counted() {
        let _ = crate::relay::allow_ws_loopback_for_test();
        let relay = nostr_sdk::local_relay::MockRelay::run()
            .await
            .expect("mock relay starts");
        let url = relay.url().await.to_string();
        let client = build_engine_client();
        register_live(&client, url.as_str()).await;
        dial_fresh(&client).await;
        wait_connected(&client, SUBSCRIBE_CONNECT_WAIT).await;
        let relay_url = RelayUrl::parse(&url).expect("the url parses");
        let repair = Arc::new(RepairQueue::default());
        let watch = RadioOffWatch {
            radio_off: Arc::new(AtomicBool::new(true)),
            repair: Arc::clone(&repair),
            client: client.clone(),
            cut: Arc::new(AtomicUsize::new(0)),
        };
        assert!(watch.is_up(&relay_url).await, "premise: the relay is up");
        let cut = Arc::clone(&watch.cut);
        let (notify_tx, notify_rx) = broadcast::channel(1);
        let (cancel_tx, cancel_rx) = watch::channel(false);
        for status in [
            RelayStatus::Connected,
            RelayStatus::Connected,
            RelayStatus::Disconnected,
        ] {
            let _ = notify_tx.send(MonitorNotification::StatusChanged {
                relay_url: relay_url.clone(),
                status,
            });
        }
        let bus = EventBus::new();
        let mut events = bus.subscribe();
        let lines = crate::test_log::capture_log_lines(async {
            tokio::join!(
                run_monitor(
                    notify_rx,
                    bus,
                    Arc::new(AtomicBool::new(true)),
                    watch,
                    cancel_rx
                ),
                async {
                    // Cancellation is `biased` in the monitor's `select!`, so
                    // it is only taken once the stream has been read to its end.
                    while !notify_tx.is_empty() {
                        tokio::task::yield_now().await;
                    }
                    cancel_tx.send(true).expect("the monitor holds it");
                },
            );
        })
        .await;

        assert_eq!(cut.load(Ordering::Acquire), 1, "the socket must be counted");
        assert!(
            client.relay(&relay_url).await.is_ok_and(|r| {
                r.is_some_and(|r| {
                    !matches!(r.status(), RelayStatus::Connected | RelayStatus::Connecting)
                })
            }),
            "and actually cut: left up, it holds a socket between publish ticks"
        );
        assert!(
            events.try_recv().is_err(),
            "no connectivity may be reported while the radio is off"
        );
        assert!(
            repair.take_reconnected().is_empty() && repair.take_pools_changed().is_none(),
            "and nothing is owed a re-issue while the radio is off"
        );
        let said = "[live_sync] radio off: cutting a relay connection this session did not open";
        assert_eq!(
            lines.iter().filter(|line| *line == said).count(),
            1,
            "the cut is said once: {lines:?}"
        );
        let host = relay_url
            .as_str()
            .trim_start_matches("ws://")
            .trim_end_matches('/');
        for planted in [relay_url.as_str(), host] {
            assert!(
                !lines.iter().any(|line| line.contains(planted)),
                "a captured line names the relay: {lines:?}"
            );
        }
        client.shutdown().await;
    }
}
