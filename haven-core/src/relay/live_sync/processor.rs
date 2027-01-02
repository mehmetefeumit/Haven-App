//! The group-event processor — the receive engine's ingest loop.
//!
//! For each incoming `kind:445`, the processor feeds the transport message to
//! the engine in a hold of the session host ([`ingest`]), which owns
//! convergence, out-of-order sequencing (buffering future-epoch messages), and
//! stale/duplicate rejection. The processor then drains the engine's emitted
//! `GroupEvent`s onto the fan-out bus.
//!
//! The hand-rolled settle-window / regime gate that used to live here is gone
//! (plan §5.3/§5.4): the engine's stored convergence replaces it.
//!
//! # No delivered event ever advances a cursor
//!
//! An inbound event's outer `created_at` is chosen by whoever signed the
//! envelope — a throwaway ephemeral key — and no receive-side check binds it to
//! the inner MLS message the engine authenticates. That is true for EVERY
//! ingest outcome, `Processed` and `Stale` included: the engine's re-wrap dedup
//! is content-derived, so an observer who re-wraps a circle's ciphertext under a
//! fresh key and a `created_at` of its choosing still gets a clean engine
//! verdict. A per-event cursor advance would therefore hand the persisted REQ
//! floor to any relay observer (the `#h` routing tag IS the public
//! `nostr_group_id`).
//!
//! So the advance comes from [`super::anchor`] instead, anchored on the relay's
//! `EOSE`: after end-of-stored-events on a REQ, everything the relay held has
//! been delivered as of the LOCAL instant the REQ was issued. Delivered events
//! contribute in one direction only — an event that could not be APPLIED
//! (engine `Buffered`, or a hard ingest failure) holds that generation's advance
//! at or below its own `created_at`, so it is re-requested.
//!
//! A "future-epoch message is `Buffered`, so the cursor stops at it" rule would
//! not have been enough even if the timestamps were trustworthy: the engine
//! reports a future-epoch APPLICATION message as `TransportDeferred` (it
//! keeps it as a deferred row and re-peels it once the commit lands), not as
//! `Buffered`. `Buffered` is reported when this device's own group state cannot
//! ingest at all — during a publish-before-apply transition — and for a
//! commit taken up for its pass. The EOSE anchor
//! covers both because it does not depend on per-event outcomes.
//!
//! # The inbox plane is the same rule, against a cheaper forgery
//!
//! A `kind:1059` gift wrap is routed by a `#p` tag holding the recipient's
//! PUBLIC key and is authored by a throwaway ephemeral key by construction, and
//! peeling one consults NIP-59 alone — no MLS state, and nothing binding the
//! outer `created_at` to the payload. So minting a wrap that a victim's client
//! peels cleanly, at any `created_at`, costs one NIP-44 encryption to a
//! published npub. The inbox cursor therefore advances on its own REQ's `EOSE`
//! (see [`super::anchor::InboxAnchor`]) and the wrapper timestamp is not even
//! forwarded to the consumer.
//!
//! # Per-circle cursor
//!
//! Each circle gets its own group cursor via `group_445:{hex(nostr_group_id)}`,
//! so a busy circle's cursor advance cannot bury a quiet co-multiplexed
//! circle's un-applied commit.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use nostr::prelude::{Event, RelayUrl, SubscriptionId};
use tokio::sync::{watch, Notify};
use tokio::time::Instant;

use cgka_traits::{FanoutMlsState, StorageProvider as _, TransportDeliveryPlane};

use crate::circle::{CircleManager, DirectoryReconcile};
use crate::log_alias::bucket;
use crate::nostr::mls::types::{
    AccountDeviceEffects, EpochState, GroupEvent, GroupId, IngestOutcome, LocationMessageResult,
    ScreenedIngest,
};
use crate::nostr::mls::{
    fold_effects, groups_owing_advance, groups_owing_service, ingest, order_for_ingest, Drive,
    HoldGate, Receive, ReceiveState, SessionHost, DEFERRED_PEEL_DRAIN_BUDGET,
};
pub(super) use crate::relay::fanout::BurstEnd;
use crate::relay::fanout::{
    Counted, FanoutClock, InFlight, ModeSource, BUSY_RETRY_MS, RESUME_BUDGET_MS,
};
use crate::relay::retick::{
    begin_hold, departure_wait_ms, next_receive_retick, owe_unfinished, scheduled_departure_ms,
    MAX_CONVERGENCE_RETICKS,
};
use crate::relay::runtime_transport::{BackgroundSends, DriveMode};
use crate::relay::{DeviceClockComplaint, VerifiedEvent};

use super::anchor::{CursorAnchors, InboxAnchor};
use super::drive::{Leash, Lifecycle, LifecycleCell, LiveDriver};
use super::event::{LiveSyncEvent, SyncStatusReason};
use super::event_bus::EventBus;
use super::repair::RepairKey;

/// Per-circle group-cursor stream key (a distinct stream per
/// `hex(nostr_group_id)`).
#[must_use]
pub fn group_cursor_stream(group_id_hex: &str) -> String {
    format!("{}:{group_id_hex}", crate::relay::cursor::STREAM_GROUP_445)
}

/// What the processor did with one group event (returned for observability and
/// testing; the bus side effects are already applied).
///
/// **No variant advances a cursor.** The variants say what the ENGINE decided
/// and, through that, whether the event holds its generation's EOSE advance
/// back — see the module docs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupProcessOutcome {
    /// The engine APPLIED the message (`IngestOutcome::Processed`). Nothing is
    /// outstanding at this event's position, so it holds nothing back.
    Applied,
    /// The engine terminally handled the message without applying anything new
    /// (`IngestOutcome::Stale` / `Ignored` / `Rejected` / `LocalState` /
    /// `InboxSealed` / `GroupRecovery` — duplicate, stale epoch, not-for-us,
    /// refused admission, a removed or quarantined copy, account control this
    /// device does not act on). Holds nothing back: holding here would let one
    /// forged event pin the circle's cursor for the session.
    Stale,
    /// The engine RETAINED an object it cannot yet peel
    /// (`IngestOutcome::TransportDeferred`) and owns its retry: a later epoch
    /// or branch re-peels the stored row (Marmot `transports/nostr.md`,
    /// MDK `traits/src/ingest.rs` `TransportDeferred`). Holds nothing back —
    /// one undecryptable envelope must not pin the circle's cursor.
    Deferred,
    /// The engine refused to keep the object for a LOCAL resource bound
    /// (`IngestOutcome::ResourceRefused`), or kept no durable trace of it
    /// (`IngestEffects::left_object_unpersisted`). Relay redelivery is the only
    /// way back (Rule 12), so it holds this generation's advance at or below
    /// its `created_at` exactly like [`Self::Buffered`].
    Refused,
    /// The engine buffered the message (this device's own group state cannot
    /// ingest right now — a publish-before-apply transition). Un-applied, so it
    /// holds this generation's advance at or below its `created_at`; the engine
    /// also persists it durably, so nothing is lost across a restart.
    Buffered,
    /// Haven's local receiver-side screen rejected the event BEFORE any MLS
    /// authentication (see [`crate::nostr::mls::types::ScreenedIngest`]) — an
    /// envelope the pure pre-engine transport parse could not read at all.
    /// Nothing was routed and nothing was persisted. It
    /// holds nothing back either: there is no un-applied message to come back
    /// for, and letting it hold would sell an attacker a stall for the price of
    /// one forged event.
    RejectedBeforeAuth,
    /// The engine was not asked: the session host refused the hold
    /// ([`Held`](crate::nostr::mls::Held)) while the open's pass over the store is unfinished.
    /// Nothing about this event was decided — it is not an ingest verdict
    /// and nothing was published or failed — so it holds this generation's
    /// advance at or below its `created_at` and is asked for again.
    Held,
    /// The ENGINE could not ingest the message (hard failure). Treated like
    /// [`Self::Buffered`] for the cursor: something at this position is
    /// unresolved, so it holds the generation back.
    ///
    /// Reaching this means the envelope parsed and the engine took the message —
    /// it is the authenticated path failing, not a screen. An envelope that does
    /// not parse is [`Self::RejectedBeforeAuth`] instead, so an attacker cannot
    /// mint a hold-back here without producing ciphertext the engine will
    /// actually work on.
    Unprocessable,
}

impl GroupProcessOutcome {
    /// Whether this outcome holds its generation's EOSE advance at or below
    /// the event's `created_at`.
    #[must_use]
    pub const fn holds_the_anchor(self) -> bool {
        match self {
            Self::Refused | Self::Buffered | Self::Held | Self::Unprocessable => true,
            Self::Applied | Self::Stale | Self::Deferred | Self::RejectedBeforeAuth => false,
        }
    }
}

/// The verdict on an ingested event, from the engine's outcome, whether it
/// kept no durable trace of the object, and — for a buffered one — whether
/// the drain after it carried its group past the buffered epoch.
///
/// The hold-back gate. NOT a cursor advance: no verdict writes a cursor,
/// because no engine verdict binds the envelope's `created_at` to what it
/// authenticated. `#[deny(clippy::wildcard_enum_match_arm)]`: a wildcard arm
/// is how a future `IngestOutcome` variant would silently inherit "nothing
/// outstanding here".
#[deny(clippy::wildcard_enum_match_arm)]
const fn ingest_verdict(
    outcome: &IngestOutcome,
    left_object_unpersisted: bool,
    moved_past: bool,
) -> GroupProcessOutcome {
    // A group-recovery control the runtime answers itself: with recovery
    // off it does not accept one and reports it unpersisted (`marmot-session`
    // `runtime.rs` 7654-7660), an answer no redelivery changes, so the arm
    // after it would hold the cursor for good. Matched first.
    if matches!(outcome, IngestOutcome::GroupRecovery { .. }) {
        return GroupProcessOutcome::Stale;
    }
    // An object the engine kept no trace of is Rule 12's case: relay
    // redelivery is its only way back, so it holds — unless the engine's
    // verdict is an `Ignored` exclusion (an unknown route is dropped without
    // a trace by design), which no redelivery can change here.
    if left_object_unpersisted && !matches!(outcome, IngestOutcome::Ignored { .. }) {
        return GroupProcessOutcome::Refused;
    }
    match outcome {
        IngestOutcome::Buffered { .. } if moved_past => GroupProcessOutcome::Applied,
        IngestOutcome::Buffered { .. } => GroupProcessOutcome::Buffered,
        IngestOutcome::ResourceRefused { .. } => GroupProcessOutcome::Refused,
        IngestOutcome::Processed => GroupProcessOutcome::Applied,
        IngestOutcome::TransportDeferred { .. } => GroupProcessOutcome::Deferred,
        IngestOutcome::GroupRecovery { .. }
        | IngestOutcome::InboxSealed
        | IngestOutcome::Stale { .. }
        | IngestOutcome::Ignored { .. }
        | IngestOutcome::Rejected { .. }
        | IngestOutcome::LocalState { .. } => GroupProcessOutcome::Stale,
    }
}

/// When each live REQ last delivered ANYTHING — an event, or the relay's `EOSE`.
///
/// The liveness signal relay connection state cannot give. The pool
/// deletes a subscription on most `CLOSED` reasons and never re-issues it, so a
/// relay can keep the socket open — reading `Connected` to every connectivity
/// check — while the REQ that carried this device's circles no longer exists.
/// The only observable difference is that nothing arrives on it any more.
///
/// Keyed per `(relay, subscription)`, NOT per circle. A REQ is issued to several
/// relays and a repair re-issues to only the one that ended it, so a per-circle
/// clock would let one relay that re-subscribes every few seconds keep the
/// circle's clock fresh while the bucket's OTHER relays sat silent — masking
/// exactly the failure this exists to find.
///
/// Seeded when a subscription is issued, so silence is measured from the REQ and
/// not from process start, and written monotonically so an out-of-order note
/// cannot make a live REQ look silent.
///
/// Presence-only `Debug` (a count, never a relay or a sub-id) per Rules 4/6.
#[derive(Default)]
struct DeliveryLog {
    inner: Mutex<HashMap<RepairKey, i64>>,
}

impl std::fmt::Debug for DeliveryLog {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let len = self
            .inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len();
        f.debug_struct("DeliveryLog")
            .field("reqs", &bucket(len))
            .finish()
    }
}

impl DeliveryLog {
    /// Starts this REQ's silence window at `at_secs` — the instant it was
    /// issued. Overwrites: a new REQ is a new observation window, and what the
    /// previous one delivered says nothing about whether this one is served.
    fn open(&self, key: &RepairKey, at_secs: i64) {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key.clone(), at_secs);
    }

    /// Records a delivery on an ALREADY-OPEN window.
    ///
    /// Never creates one: a relay must not be able to conjure delivery state for
    /// a REQ this session does not have open.
    fn note(&self, key: &RepairKey, at_secs: i64) {
        if let Some(prev) = self
            .inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_mut(key)
        {
            *prev = (*prev).max(at_secs);
        }
    }

    fn last(&self, key: &RepairKey) -> Option<i64> {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(key)
            .copied()
    }

    /// Drops every relay's window for one subscription (its REQ was closed).
    fn forget_sub(&self, sub_id: &SubscriptionId) {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|key, _| key.sub_id != *sub_id);
    }
}

/// How long a connected relay may owe a group REQ its `EOSE`.
///
/// Past it the relay is left out of the REQ's coverage, its debt recorded as a
/// floor. The burst's own backlog wait, so a burst and the foreground give a
/// relay the same time.
pub const EOSE_WAIT: Duration = Duration::from_secs(super::config::BURST_BACKLOG_WAIT_SECS);

/// The least time, on the driver's clock, between two network returns that
/// each make every relay a stored fanout still owes due at once
/// ([`EngineProcessor::network_back`]).
pub const NETWORK_BACK_FLOOR_MS: u64 = 60_000;

/// Which relays each live GROUP REQ still owes an `EOSE`, before the circles it
/// multiplexes may redeem their one cursor advance.
///
/// # The hole this closes
///
/// A bucket REQ is one filter issued to SEVERAL relays, while a circle has a
/// SINGLE cursor generation ([`super::anchor::CursorAnchors`]). Redeeming that
/// generation on the FIRST relay's `EOSE` advances the persisted cursor to the
/// REQ's open time on the word of a relay that may hold none of the window: a
/// co-bucketed relay still replaying — possibly the only one holding a peer's
/// event — has vouched for nothing. In the foreground the REQ stays open, so the
/// slow relay's replay still lands and only the cursor is optimistic; in a
/// background burst the socket CLOSES seconds later, the next burst's floor is
/// derived from that advanced cursor minus
/// [`crate::relay::cursor::GROUP_RESUBSCRIBE_BUFFER_SECS`] (60 s), and an event
/// older than that is never asked for again by any burst or catch-up sweep.
///
/// So the advance waits for every relay that accepted the REQ while CONNECTED.
/// Any other relay the REQ was issued to — one that refused it, or one the pool
/// only queued it for because it was not connected — is left out, and so is a
/// connected relay still owing an `EOSE` past [`EOSE_WAIT`] (released at a
/// burst's backlog wait, by the repair task's timer, or at a health tick;
/// one relay's re-issue leaves the others owing what they owed): each such relay
/// is recorded as owing the circle's history from the `since` it was asked
/// (`relay_floors`), and the next REQ to it asks from there until it has
/// answered one that reached back that far (Security Rule 12). A relay that
/// ends the REQ with `CLOSED` never appears in `seen`; it is released at the
/// same bound, with the same floor. A silent or unreachable relay therefore
/// delays an advance by at most the bound and loses the circle nothing it
/// held.
///
/// Presence-only `Debug` (a count, never a relay or a sub-id) per Rules 4/6.
#[derive(Default)]
struct EoseCoverage {
    inner: Mutex<HashMap<SubscriptionId, Coverage>>,
}

/// One REQ's coverage: who owes an `EOSE`, who has sent one, the `since`
/// each relay was asked from, and when the REQ was first issued.
struct Coverage {
    expected: HashSet<RelayUrl>,
    seen: HashSet<RelayUrl>,
    since: HashMap<RelayUrl, i64>,
    issued: Instant,
}

impl Default for Coverage {
    fn default() -> Self {
        Self {
            expected: HashSet::new(),
            seen: HashSet::new(),
            since: HashMap::new(),
            issued: Instant::now(),
        }
    }
}

impl Coverage {
    fn complete(&self) -> bool {
        self.expected.iter().all(|relay| self.seen.contains(relay))
    }
}

impl std::fmt::Debug for EoseCoverage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let len = self
            .inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len();
        f.debug_struct("EoseCoverage")
            .field("reqs", &bucket(len))
            .finish()
    }
}

impl EoseCoverage {
    /// Sets which of the `issued` relays owe this REQ an `EOSE` — `owing` —
    /// leaving what has already been seen alone, and every relay of the REQ
    /// that was not re-issued as it was: a single relay's re-issue must not
    /// drop a co-bucketed relay that is still replaying (Security Rule 12).
    ///
    /// Called TWICE per issue: once with `owing` the relays the REQ is issued
    /// to (so an `EOSE` racing the subscribe call cannot redeem an empty
    /// expectation), and once with the subset that accepted it while connected
    /// (so a relay that refused the REQ, or that the pool only queued it for,
    /// cannot pin the cursor). Each call restarts the [`EOSE_WAIT`]. `seen` is
    /// NOT reset here — that happens per endpoint in
    /// [`EngineProcessor::open_delivery_window`], because an answer landing
    /// between the two calls is a real answer to this generation.
    ///
    /// Whether this call completed the REQ: it was owed an `EOSE`, and now
    /// every relay it still expects, at least one, has answered. No further
    /// `EOSE` will redeem that advance, so the caller does.
    fn expect(&self, sub_id: &SubscriptionId, issued: &[RelayUrl], owing: &[RelayUrl]) -> bool {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let coverage = inner.entry(sub_id.clone()).or_default();
        let was_complete = coverage.complete();
        coverage.expected.retain(|relay| !issued.contains(relay));
        coverage.expected.extend(owing.iter().cloned());
        coverage.issued = Instant::now();
        let completed = !was_complete && !coverage.expected.is_empty() && coverage.complete();
        drop(inner);
        completed
    }

    /// Forgets one endpoint's answer: its REQ is being re-issued, so the
    /// previous generation's `EOSE` says nothing about this one.
    fn reopen(&self, key: &RepairKey) {
        if let Some(coverage) = self
            .inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_mut(&key.sub_id)
        {
            coverage.seen.remove(&key.relay_url);
        }
    }

    /// Records `key`'s `EOSE` and answers whether every relay that owes one has
    /// now sent it.
    ///
    /// Permissive for a subscription with no recorded expectation: the router
    /// resolved this REQ, so the session issued it, and refusing to ever advance
    /// on a bookkeeping gap would wedge the cursor rather than protect it.
    fn note(&self, key: &RepairKey) -> bool {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let covered = inner.get_mut(&key.sub_id).is_none_or(|coverage| {
            coverage.seen.insert(key.relay_url.clone());
            coverage.complete()
        });
        drop(inner);
        covered
    }

    /// Records the `since` `key`'s relay was asked from.
    fn asked_from(&self, key: &RepairKey, since_secs: i64) {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(key.sub_id.clone())
            .or_default()
            .since
            .insert(key.relay_url.clone(), since_secs);
    }

    /// The `since` `key`'s relay was last asked from.
    fn since_of(&self, key: &RepairKey) -> Option<i64> {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&key.sub_id)
            .and_then(|coverage| coverage.since.get(&key.relay_url).copied())
    }

    /// Whether no relay owes `sub_id`'s REQ an `EOSE`.
    fn owes_none(&self, sub_id: &SubscriptionId) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(sub_id)
            .is_none_or(Coverage::complete)
    }

    /// When the first REQ still owed an `EOSE` will have waited `bound`.
    fn next_release(&self, bound: Duration) -> Option<Instant> {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .filter(|coverage| !coverage.complete())
            .map(|coverage| coverage.issued + bound)
            .min()
    }

    /// Starts `sub_id`'s wait again, for a relay kept in its coverage.
    fn restart(&self, sub_id: &SubscriptionId) {
        if let Some(coverage) = self
            .inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_mut(sub_id)
        {
            coverage.issued = Instant::now();
        }
    }

    /// Every endpoint that still owes an `EOSE` to a REQ issued `bound` ago
    /// or longer, with the `since` its relay was asked from.
    fn owing_past(&self, bound: Duration) -> Vec<(RepairKey, i64)> {
        let inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let mut owing = Vec::new();
        for (sub_id, coverage) in inner.iter() {
            if coverage.issued.elapsed() < bound {
                continue;
            }
            for relay in coverage.expected.difference(&coverage.seen) {
                let since = coverage.since.get(relay).copied().unwrap_or(0);
                owing.push((
                    RepairKey {
                        relay_url: relay.clone(),
                        sub_id: sub_id.clone(),
                    },
                    since,
                ));
            }
        }
        drop(inner);
        owing
    }

    /// Moves every REQ's issue back by `by`, as that much time passing would.
    #[cfg(any(test, feature = "test-utils"))]
    fn age(&self, by: Duration) {
        for coverage in self
            .inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values_mut()
        {
            coverage.issued = coverage.issued.checked_sub(by).unwrap_or(coverage.issued);
        }
    }

    /// Forgets every REQ's coverage.
    fn clear(&self) {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }

    /// Takes `key`'s relay out of its REQ's coverage, and answers whether
    /// every relay still in it has now answered.
    fn release(&self, key: &RepairKey) -> bool {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let covered = inner.get_mut(&key.sub_id).is_some_and(|coverage| {
            coverage.expected.remove(&key.relay_url);
            coverage.complete()
        });
        drop(inner);
        covered
    }

    /// Drops one subscription's coverage (its REQ was closed).
    fn forget_sub(&self, sub_id: &SubscriptionId) {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(sub_id);
    }
}

/// What a background burst's backlog wait observed.
///
/// Presence-only by construction — it names no relay, subscription or circle —
/// so a caller may surface it as a health counter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use = "a TimedOut backlog wait means the burst is about to publish at a \
              possibly stale epoch; discarding it reports a settle that did not happen"]
pub enum BacklogOutcome {
    /// Every `(relay, subscription)` endpoint this burst issued answered — an
    /// `EOSE` (the relay handed over everything it stored) or a `CLOSED` (it
    /// will hand over nothing more). Because the ingest worker is SERIAL, a
    /// settled endpoint means every stored event that relay sent ahead of the
    /// answer has already been ingested and converged.
    Settled,
    /// The wait's budget elapsed with at least one endpoint still silent. The
    /// burst proceeds anyway — exactly as the foreground does with a slow REQ —
    /// so the location it publishes may be encrypted one epoch behind. Peers
    /// decrypt that from past-epoch keys and the next burst converges it.
    ///
    /// It leaves no cursor advance standing either, and that is a separate
    /// mechanism rather than a consequence of this one: a circle's advance is
    /// redeemed only once every relay that accepted its REQ has EOSE'd
    /// ([`EngineProcessor::note_eose_endpoint`]), so the window the silent
    /// endpoint never served is re-requested by the next burst.
    ///
    /// The session-level wait answers this for one more case, and it means the
    /// same thing to the caller: NO burst window is open (the open failed, or a
    /// pause has since closed every REQ), so nothing replayed and nothing may
    /// claim it did.
    TimedOut,
}

/// The least the session's drive task sleeps before a drive it wakes for
/// itself: what a drive answers when a relay it wanted was not free.
const DRIVE_TIMER_FLOOR_MS: u64 = BUSY_RETRY_MS;

/// When the drive task wakes for a member's removal MDK has due in `wait_ms`.
///
/// The floor is added, not the later of the two taken: MDK draws the delay per
/// device so that members in front do not all commit the same removal at once.
const fn departure_wake_ms(now_ms: u64, wait_ms: u64) -> u64 {
    now_ms
        .saturating_add(wait_ms)
        .saturating_add(DRIVE_TIMER_FLOOR_MS)
}

/// The least it sleeps before a drive it wakes for an invitation's copy: MDK's
/// maintenance names one time for all it has to do, down to a second.
const COPY_TIMER_FLOOR_MS: u64 = 60_000;

/// One REQ's held events, each with the routing id it came under.
pub(super) type StoredBatch = Vec<(Vec<u8>, Event)>;

/// The stored events the live group REQs have sent and the worker holds:
/// each REQ's in arrival order, with the routing id it came under. No
/// formatter: it holds events, routing ids and subscription ids.
#[derive(Default)]
pub(super) struct StoredReplay {
    by_req: HashMap<SubscriptionId, StoredBatch>,
    /// The circles each REQ holds events of, each held unread meanwhile
    /// ([`ReceiveState::holds_unread_input`]).
    circles: HashMap<SubscriptionId, HashSet<GroupId>>,
    held: usize,
    bytes: usize,
}

/// What [`StoredReplay::hold`] answers.
pub(super) struct Held {
    /// How many events are held in all.
    pub count: usize,
    /// How many bytes of their content.
    pub bytes: usize,
    /// The circle the REQ began holding with this event, if it did.
    pub began: Option<GroupId>,
}

impl StoredReplay {
    /// Holds `event` for `sub_id`, of the circle `group` when it is known.
    pub(super) fn hold(
        &mut self,
        sub_id: &SubscriptionId,
        routing_id: Vec<u8>,
        event: Event,
        group: Option<GroupId>,
    ) -> Held {
        self.bytes += event.content.len();
        self.by_req
            .entry(sub_id.clone())
            .or_default()
            .push((routing_id, event));
        self.held += 1;
        let began = group.filter(|group| {
            self.circles
                .entry(sub_id.clone())
                .or_default()
                .insert(group.clone())
        });
        Held {
            count: self.held,
            bytes: self.bytes,
            began,
        }
    }

    /// Takes what `sub_id` holds, or what every REQ holds, with the circles
    /// they held.
    pub(super) fn take(
        &mut self,
        sub_id: Option<&SubscriptionId>,
    ) -> (Vec<StoredBatch>, Vec<GroupId>) {
        let (taken, circles): (Vec<StoredBatch>, Vec<GroupId>) = match sub_id {
            Some(sub_id) => (
                self.by_req.remove(sub_id).into_iter().collect(),
                self.circles.remove(sub_id).into_iter().flatten().collect(),
            ),
            None => (
                self.by_req.drain().map(|(_, batch)| batch).collect(),
                self.circles.drain().flat_map(|(_, held)| held).collect(),
            ),
        };
        self.held -= taken.iter().map(Vec::len).sum::<usize>();
        self.bytes -= taken
            .iter()
            .flatten()
            .map(|(_, event)| event.content.len())
            .sum::<usize>();
        (taken, circles)
    }
}

/// What the session is held to outside the foreground, and how often the app
/// has left it.
#[derive(Default)]
struct Front {
    /// The token every hold outside the foreground is held to, as the last
    /// burst's opener ([`EngineProcessor::set_burst_token`]) or the caller
    /// that said the app is not in front ([`EngineProcessor::leave_front`])
    /// read it; `None` in the foreground, and for a burst opened with none.
    token: Option<u64>,
    /// How many times a caller has said the app is not in front.
    departures: u64,
}

/// The receive engine's group/inbox event processor.
///
/// Holds the single MLS-state owner ([`CircleManager`], whose one process-global
/// [`SessionHost`] satisfies Rule 14) and the fan-out bus.
pub struct EngineProcessor {
    circle: Arc<CircleManager>,
    bus: EventBus,
    /// Per-circle cursor anchors: one of the only two things in this module that
    /// may move a sync cursor forward, and it moves it to a local clock reading.
    anchors: CursorAnchors,
    /// Held across [`Self::redeem_end_of_stored_events`],
    /// [`Self::reopen_generation`] and [`Self::recheck_caught_up`], so an end
    /// of stored events is redeemed whole before a re-issue or after it: a
    /// mark decided off the generation a re-issue replaces, or an end redeemed
    /// against the one it opens, holds the circle caught up beside a REQ that
    /// has not ended.
    caught_up_gate: Mutex<()>,
    /// The inbox (`kind:1059`) cursor anchor — the other one, and likewise a
    /// local clock reading. A gift wrap's own `created_at` reaches it in no
    /// direction; see [`InboxAnchor`].
    inbox_anchor: InboxAnchor,
    /// Inbox relays whose REQ went out with the floor it owes unrecorded:
    /// while any does, no inbox generation advances the cursor (Security
    /// Rule 12).
    inbox_floors_unrecorded: Mutex<HashSet<RelayUrl>>,
    /// Per-REQ delivery liveness — the signal `RelayStatus` cannot give.
    delivery: DeliveryLog,
    /// `(relay, subscription)` endpoints whose stored replay is finished for the
    /// CURRENT generation: the relay sent an `EOSE`, or ended the REQ with a
    /// `CLOSED`. Cleared for an endpoint the moment its REQ is re-issued
    /// ([`Self::open_delivery_window`]), so a burst can never inherit the
    /// previous burst's answers.
    ///
    /// Per ENDPOINT, not per circle. A bucket REQ goes to several relays and
    /// [`CursorAnchors::note_eose`] consumes the circle's single generation on
    /// the FIRST relay's `EOSE` — while a slower relay, possibly the only one
    /// holding a peer's commit, is still replaying. A per-circle wait would call
    /// that burst settled and encrypt one epoch behind.
    settled_endpoints: Mutex<HashSet<RepairKey>>,
    /// Endpoints released from their REQ's coverage in the current
    /// generation ([`Self::release_from_coverage`]): what they send is no
    /// longer held as stored replay.
    released_endpoints: Mutex<HashSet<RepairKey>>,
    /// What each live group REQ's endpoints have sent ahead of their
    /// `EOSE`s, held to be ordered and taken in as one batch
    /// ([`super::supervisor::flush_stored`]). An async lock, held across the
    /// whole of a flush, so an `EOSE` that finds its REQ's batch taken waits
    /// for that batch's ingest before it anchors.
    pub(super) stored: tokio::sync::Mutex<StoredReplay>,
    /// Fired whenever an endpoint settles, so [`Self::wait_backlog_settled`]
    /// parks instead of polling.
    eose_notify: Notify,
    /// Fired whenever a group REQ's coverage is set
    /// ([`Self::coverage_changed`]).
    coverage_changed: Notify,
    /// Which relays each live GROUP REQ still owes an `EOSE` before its circles
    /// may advance their cursors. See [`EoseCoverage`].
    eose_coverage: EoseCoverage,
    /// The calls of this plane that may send, each under way: every runtime
    /// call of a hold of the session host, with what the hold owed first
    /// ([`Self::hold`]), and a NIP-77 pass's relay work, from its dial to its
    /// end.
    ///
    /// Counted BEFORE the call reads the lifecycle, and given back by a drop
    /// guard. A pause MUST NOT close a socket while this is non-zero: a
    /// commit between SEND and OK would be cut, stored possibly exposed
    /// (Security Rule 13). Only the calls: a pass stalled in local work, or
    /// waiting out a deadline, holds no pause, and so no lifecycle lock.
    in_flight: InFlight,
    /// The drive and NIP-77 passes under way, each from its start to its
    /// end: what a settle waits for, within the wake, so a confirm due on an
    /// answer just in is made before the pause ends the pass's lifecycle.
    passes: InFlight,
    /// Which lifecycle the session is serving ([`Lifecycle`]).
    ///
    /// Written by [`super::LiveSyncCore`]: from the typed `BurstKind` every
    /// open decides, by `start`, by a pause and a stop, and by a claim. It
    /// is the ONLY input to the mode of the holds this processor takes —
    /// a full one, or one that makes no commit — and to whether and how it
    /// drives what is stored, so "a background burst makes no commit" is a
    /// state read rather than a convention: one processor serves every
    /// lifecycle over the same engine, and nothing else about a burst
    /// distinguishes them.
    lifecycle: LifecycleCell,
    /// The clock the session's drives are paced on. `None` for a processor
    /// that runs no drive: what the runtime sends in its holds still goes.
    driver: Option<LiveDriver>,
    /// The owning session's cancellation, so a drive gives its relays up
    /// when the session is stopped.
    halt: Option<watch::Receiver<bool>>,
    /// Fired when a drive is wanted; the session's drive task parks on it.
    drive_wanted: Notify,
    /// Whether an open has happened since the worker last came back for the
    /// advance a convergence drain handed back ([`Self::owe_come_back`]).
    come_back_owed: AtomicBool,
    /// Whether a foreground entry is owed its one NIP-77 pass
    /// ([`Self::owe_negentropy`]).
    negentropy_owed: AtomicBool,
    /// Whether a foreground entry is owed its one retry of the convergence
    /// passes MDK parked ([`Self::owe_parked_retry`]).
    parked_retry_owed: AtomicBool,
    /// How many foreground passes the drive task has begun waiting for, and
    /// how many it has then run or given up (tests only).
    #[cfg(any(test, feature = "test-utils"))]
    negentropy_steps: (AtomicUsize, AtomicUsize),
    /// Whether the drive task may be taking or running an entry's pass, and
    /// its signal when that turn ends (tests only).
    #[cfg(any(test, feature = "test-utils"))]
    entry_pass_turn: (AtomicBool, Notify),
    /// How many drives the drive task has ended, and its signal at each
    /// (tests only).
    #[cfg(any(test, feature = "test-utils"))]
    drives_ended: (std::sync::atomic::AtomicU64, Notify),
    /// When the burst under way ends, as its opener measured it
    /// ([`Self::set_burst_end`]); `None` outside a burst and for one whose
    /// opener gave no budget.
    burst_end: Mutex<Option<BurstEnd>>,
    /// What the session is held to outside the foreground. Held across each
    /// write of the foreground lifecycle, so an entry asked before the app
    /// left never lands after it.
    front: Mutex<Front>,
    /// How long after the last drive there is next something to do for a
    /// stored record, as that drive reported it. Relative, and never logged.
    drive_retry_after_ms: Mutex<Option<u64>>,
    /// The instant, on the driver's clock, at which the last drive's hint, or
    /// MDK's maintenance while an invitation's copy is owed, or the removal
    /// of a member who left, falls due: what the session's drive task sleeps
    /// to.
    drive_due_at_ms: Mutex<Option<u64>>,
    /// When, on the driver's clock, a network return last made the relays a
    /// stored fanout still owes due again ([`Self::network_back`]).
    network_woken_at_ms: Mutex<Option<u64>>,
    /// How many engine deadlines this processor has waited out in its
    /// convergence drains: the bound on what one event or one drive can make
    /// it wait, observable.
    reticks: AtomicUsize,
    /// How many commit-shaped things this processor has observed since the
    /// counter was last reset, and when the last one was.
    ///
    /// "Commit activity" is a roster/epoch change routed by
    /// [`Self::route_one`] (`GroupUpdate`) or a commit a hold of this plane
    /// sent or sent again that a relay took ([`Self::take_in`]) — the two
    /// the planes observe.
    /// `None` means "nothing has committed since the reset", which is what lets
    /// a settle pay zero.
    commit_activity: Mutex<CommitActivity>,
    /// The group events the worker has taken in, held or ingested, in the
    /// order they arrived.
    #[cfg(any(test, feature = "test-utils"))]
    taken_in: Mutex<Vec<nostr::prelude::EventId>>,
}

/// Commit-shaped activity observed since the last reset — a burst's own when a
/// burst opened, the foreground session's when none did.
#[derive(Debug, Clone, Copy, Default)]
struct CommitActivity {
    /// How many commit-shaped events have been observed since the last reset.
    count: u64,
    /// When the last one was observed, on the runtime clock (so a virtual-clock
    /// test drives the same code the burst does).
    last_at: Option<Instant>,
}

impl EngineProcessor {
    /// Creates a processor over the shared MLS state and bus that runs no
    /// drive. For tests: a session builds its processor with
    /// [`Self::with_driver`].
    #[cfg(any(test, feature = "test-utils"))]
    #[must_use]
    pub fn new(circle: Arc<CircleManager>, bus: EventBus) -> Self {
        Self::assemble(circle, bus, None)
    }

    fn assemble(circle: Arc<CircleManager>, bus: EventBus, driver: Option<LiveDriver>) -> Self {
        Self {
            circle,
            bus,
            anchors: CursorAnchors::default(),
            caught_up_gate: Mutex::new(()),
            inbox_anchor: InboxAnchor::default(),
            inbox_floors_unrecorded: Mutex::new(HashSet::new()),
            delivery: DeliveryLog::default(),
            settled_endpoints: Mutex::new(HashSet::new()),
            released_endpoints: Mutex::new(HashSet::new()),
            stored: tokio::sync::Mutex::new(StoredReplay::default()),
            eose_notify: Notify::new(),
            coverage_changed: Notify::new(),
            eose_coverage: EoseCoverage::default(),
            in_flight: InFlight::default(),
            passes: InFlight::default(),
            lifecycle: LifecycleCell::new(),
            driver,
            halt: None,
            drive_wanted: Notify::new(),
            come_back_owed: AtomicBool::new(false),
            negentropy_owed: AtomicBool::new(false),
            parked_retry_owed: AtomicBool::new(false),
            #[cfg(any(test, feature = "test-utils"))]
            negentropy_steps: (AtomicUsize::new(0), AtomicUsize::new(0)),
            #[cfg(any(test, feature = "test-utils"))]
            entry_pass_turn: (AtomicBool::new(false), Notify::new()),
            #[cfg(any(test, feature = "test-utils"))]
            drives_ended: (std::sync::atomic::AtomicU64::new(0), Notify::new()),
            burst_end: Mutex::new(None),
            front: Mutex::new(Front::default()),
            drive_retry_after_ms: Mutex::new(None),
            drive_due_at_ms: Mutex::new(None),
            network_woken_at_ms: Mutex::new(None),
            reticks: AtomicUsize::new(0),
            commit_activity: Mutex::new(CommitActivity::default()),
            #[cfg(any(test, feature = "test-utils"))]
            taken_in: Mutex::new(Vec::new()),
        }
    }

    /// Creates a processor whose drives are paced on `driver`.
    #[must_use]
    pub fn with_driver(circle: Arc<CircleManager>, bus: EventBus, driver: LiveDriver) -> Self {
        Self::assemble(circle, bus, Some(driver))
    }

    /// Opens a fresh cursor-anchor generation for `group_id_hex`, anchored at
    /// `opened_at_secs` — a LOCAL wall-clock reading taken when that circle's REQ
    /// was (re-)issued.
    ///
    /// The session MUST call this for every circle of every REQ it issues, before
    /// or as it issues it. Passing an open time EARLIER than the actual REQ is
    /// safe (it claims less); passing a later one is not, so callers reuse the
    /// same `now` they derived the REQ's `since` from.
    ///
    /// A circle with no open generation never advances its cursor — which is why
    /// a bare processor with no session wired is inert on the cursor.
    pub fn note_subscription_opened(&self, group_id_hex: &str, opened_at_secs: i64) {
        self.anchors.open_generation(group_id_hex, opened_at_secs);
    }

    /// Records the relay's end-of-stored-events for `group_id_hex` and advances
    /// that circle's persisted cursor to what the generation justifies.
    ///
    /// Returns whether an advance was issued (`false` when no generation is open
    /// or this generation already advanced). Best-effort: a storage failure is
    /// swallowed, because the cursor is an optimization and dropping the EOSE
    /// signal must never cost a delivered event.
    ///
    /// # Why EOSE and not the event
    ///
    /// EOSE is the relay saying "that was everything I had for this REQ". Paired
    /// with the local instant the REQ was issued, it is the only completeness
    /// claim this plane can make that no remote party can write. See the module
    /// docs.
    ///
    /// # Why ONE relay's EOSE is not enough to call it
    ///
    /// A bucket REQ goes to several relays and the circle has one generation, so
    /// the caller must first establish that every relay which accepted the REQ
    /// has answered — [`Self::note_eose_endpoint`]. One relay's `EOSE` is one
    /// relay's completeness claim; it says nothing about the window a slower
    /// co-bucketed relay is still replaying.
    pub fn note_end_of_stored_events(&self, group_id_hex: &str) -> bool {
        let now_secs = crate::util::unix_now_secs();
        let Some(ms) = self.anchors.note_eose(group_id_hex, now_secs) else {
            return false;
        };
        let _ = self
            .circle
            .advance_sync_cursor(&group_cursor_stream(group_id_hex), ms);
        true
    }

    /// Forgets every circle's caught-up mark: the plane that made them has
    /// paused or stopped, and stops hearing.
    pub fn drop_caught_up_marks(&self) {
        self.host().forget_caught_up(None);
    }

    /// Forgets that the circle routed by `group_id_hex` is caught up and
    /// opens its new generation ([`Self::note_subscription_opened`]): a REQ is
    /// being issued for it again — a reconnect, a repair, a change of its
    /// relays — and only that REQ's own end of stored events says so again.
    pub fn reopen_generation(&self, group_id_hex: &str, opened_at_secs: i64) {
        let gate = self
            .caught_up_gate
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(ngid) = hex::decode(group_id_hex)
            .ok()
            .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
        {
            self.circle.forget_caught_up(&ngid);
        }
        self.anchors.open_generation(group_id_hex, opened_at_secs);
        drop(gate);
    }

    /// Records the circle routed by `group_id_hex` as caught up again when its
    /// own REQ has answered to its end: another id of the circle's, which it
    /// waited on, is no longer listed.
    pub fn recheck_caught_up(&self, group_id_hex: &str) {
        let gate = self
            .caught_up_gate
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if self.anchors.answered(group_id_hex) {
            self.mark_caught_up(group_id_hex);
        }
        drop(gate);
    }

    /// Every relay the REQ for `group_id_hex` still waits on has ended its
    /// stored events: records the circle caught up, unless a REQ open for
    /// another of its routing ids has not, and redeems the generation's
    /// advance ([`Self::note_end_of_stored_events`]). Whether an advance was
    /// issued.
    pub fn redeem_end_of_stored_events(&self, group_id_hex: &str) -> bool {
        let gate = self
            .caught_up_gate
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        self.mark_caught_up(group_id_hex);
        let advanced = self.note_end_of_stored_events(group_id_hex);
        drop(gate);
        advanced
    }

    /// Records the circle routed by `group_id_hex` as caught up, unless
    /// another REQ open for one of the circle's routing ids has not ended its
    /// stored events.
    fn mark_caught_up(&self, group_id_hex: &str) {
        if let Some(ngid) = hex::decode(group_id_hex)
            .ok()
            .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
        {
            self.circle
                .note_caught_up(&ngid, |hex| self.anchors.awaits_eose(hex));
        }
    }

    /// Records which of the `issued` relays owe this GROUP REQ an `EOSE`
    /// before the circles it multiplexes may redeem their cursor advance; the
    /// REQ's other relays keep what they owed (see [`EoseCoverage`]).
    pub fn expect_eose_from(
        &self,
        sub_id: &SubscriptionId,
        issued: &[RelayUrl],
        owing: &[RelayUrl],
    ) {
        self.eose_coverage.expect(sub_id, issued, owing);
        self.coverage_changed.notify_waiters();
    }

    /// [`Self::expect_eose_from`], narrowing `issued` to `covering`, the relays
    /// that accepted the REQ while connected. Whether that completed the REQ:
    /// an `EOSE` that landed before the narrowing then redeems nothing by
    /// itself, and the caller redeems its circles' advance.
    #[must_use]
    pub fn narrow_eose_to(
        &self,
        sub_id: &SubscriptionId,
        issued: &[RelayUrl],
        covering: &[RelayUrl],
    ) -> bool {
        let completed = self.eose_coverage.expect(sub_id, issued, covering);
        self.coverage_changed.notify_waiters();
        completed
    }

    /// Whether no relay owes `sub_id`'s REQ an `EOSE`: every one in its
    /// coverage has answered, or none is in it.
    pub(super) fn owes_no_eose(&self, sub_id: &SubscriptionId) -> bool {
        self.eose_coverage.owes_none(sub_id)
    }

    /// When the first group REQ still owed an `EOSE` will have waited out
    /// [`EOSE_WAIT`]: the foreground's release is due then.
    pub fn eose_wait_ends(&self) -> Option<std::time::Instant> {
        self.eose_coverage
            .next_release(EOSE_WAIT)
            .map(Instant::into_std)
    }

    /// Starts `sub_id`'s [`EOSE_WAIT`] again: a relay whose debt could not be
    /// written stays in its coverage, and is not tried again at once.
    pub fn restart_eose_wait(&self, sub_id: &SubscriptionId) {
        self.eose_coverage.restart(sub_id);
    }

    /// Completes when a group REQ's coverage was set, or the session was
    /// modelled ([`Self::note_modelled`]): either can bring
    /// [`Self::eose_wait_ends`] forward for the repair task. Armed when made,
    /// so a change between the read it guards and the wait is not lost.
    pub(super) fn coverage_changed(
        &self,
    ) -> std::pin::Pin<Box<tokio::sync::futures::Notified<'_>>> {
        let mut changed = Box::pin(self.coverage_changed.notified());
        changed.as_mut().enable();
        changed
    }

    /// Wakes whoever waits on [`Self::coverage_changed`]: the session that
    /// owns the REQs is modelled now, so a release that waited on it may be
    /// armed.
    pub(super) fn note_modelled(&self) {
        self.coverage_changed.notify_waiters();
    }

    /// Records one endpoint's `EOSE` and answers whether every relay that
    /// accepted this REQ has now finished its stored replay — the only condition
    /// under which [`Self::note_end_of_stored_events`] may be called.
    #[must_use]
    pub fn note_eose_endpoint(&self, key: &RepairKey) -> bool {
        self.eose_coverage.note(key)
    }

    /// Records the `since` `key`'s relay was asked from: an `EOSE` it later
    /// sends vouches for the circle's history from there.
    pub fn note_asked_from(&self, key: &RepairKey, since_secs: i64) {
        self.eose_coverage.asked_from(key, since_secs);
    }

    /// Ends what `key`'s relay owed each of `group_ids_hex` back to the `since`
    /// it was asked: its `EOSE` vouches for their history from there.
    pub fn settle_floors<'a>(
        &self,
        key: &RepairKey,
        group_ids_hex: impl Iterator<Item = &'a String>,
    ) {
        if let Some(since) = self.asked_from(key) {
            for hex in group_ids_hex {
                self.circle
                    .clear_relay_floor(hex, key.relay_url.as_str(), since);
            }
        }
    }

    /// Ends what `key`'s relay owed the inbox back to the `since` it was
    /// asked: its `EOSE` vouches for the inbox's history from there.
    pub fn settle_inbox_floor(&self, key: &RepairKey) {
        if let Some(since) = self.asked_from(key) {
            self.circle.clear_inbox_floor(key.relay_url.as_str(), since);
            self.inbox_floors_unrecorded
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&key.relay_url);
        }
    }

    /// The `since` `key`'s relay was last asked from, if this REQ recorded one.
    #[must_use]
    pub fn asked_from(&self, key: &RepairKey) -> Option<i64> {
        self.eose_coverage.since_of(key)
    }

    /// Every endpoint still owing an `EOSE` to a REQ issued [`EOSE_WAIT`] ago
    /// or longer, with the `since` its relay was asked from.
    #[must_use]
    pub fn eose_owing_past_the_wait(&self) -> Vec<(RepairKey, i64)> {
        self.eose_coverage.owing_past(EOSE_WAIT)
    }

    /// Has every REQ issued so far waited out [`EOSE_WAIT`], as that much
    /// time passing would.
    #[cfg(any(test, feature = "test-utils"))]
    pub fn pass_the_eose_wait_for_test(&self) {
        self.eose_coverage.age(EOSE_WAIT);
    }

    /// Forgets what every group REQ owed: a pause has ended them all, and
    /// nothing they owed may be released after it. Their generations were
    /// never redeemed, so the next open asks from the stored cursor.
    pub(super) fn clear_eose_coverage(&self) {
        self.eose_coverage.clear();
    }

    /// Treats what `key`'s relay sends as never stored replay: it was left
    /// out of its REQ's coverage with its debt recorded, so no `EOSE` or
    /// release of it is waited for.
    pub(super) fn leave_out_of_stored_replay(&self, key: &RepairKey) {
        self.released_endpoints
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key.clone());
    }

    /// Takes `key`'s relay out of its REQ's coverage — its debt is recorded
    /// as a floor by the caller — and answers whether every relay still in it
    /// has answered, which is when its circles may advance.
    #[must_use]
    pub fn release_from_coverage(&self, key: &RepairKey) -> bool {
        self.released_endpoints
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key.clone());
        self.eose_coverage.release(key)
    }

    /// Drops a circle's anchor after its subscription is closed, so a later
    /// stray EOSE cannot advance a cursor for a circle we no longer follow.
    pub fn forget_subscription(&self, group_id_hex: &str) {
        self.anchors.forget(group_id_hex);
    }

    /// Records a `kind:445` the receive path dropped BEFORE the engine saw it —
    /// the Rule-12 intake queue ([`super::config::WORKER_QUEUE_CAP`]) was full —
    /// holding `group_id_hex`'s generation at or below `created_at_secs`.
    ///
    /// This is what makes the intake cap a throttle instead of a discard.
    /// Without it the dropped event leaves no trace, this generation's `EOSE`
    /// advances the persisted cursor over it, and — because the catch-up sweep
    /// derives its floor from that same cursor — nothing ever asks for it again.
    /// Overflow happens precisely while a relay is replaying an offline backlog,
    /// so that loss would be the one Rule 12 names.
    ///
    /// Cursor-safe in the same sense as every other hold-back: it can only lower
    /// this generation's advance, never raise it, and the cursor write is
    /// monotonic-max — so a flooder buys a re-fetch of a window we already hold,
    /// never a skip (see [`super::anchor`]). Sustained, that re-fetch repeats:
    /// for as long as a relay's stored replay can still overflow the queue, the
    /// cursor does not advance past it. Deliberate, and the same trade the
    /// catch-up sweep already makes on a window it could not drain — a stall
    /// costs bandwidth, a skip costs the backlog.
    pub fn note_dropped_before_ingest(&self, group_id_hex: &str, created_at_secs: i64) {
        self.anchors.note_unapplied(group_id_hex, created_at_secs);
    }

    /// Records that the receive path's notification stream SKIPPED an unknown
    /// set of deliveries, suppressing the pending advance of every subscription
    /// generation open at that moment — group buckets and the inbox alike.
    ///
    /// The coarse counterpart to [`Self::note_dropped_before_ingest`], for the
    /// loss that cannot be attributed: a skip is reported as a COUNT, so there
    /// is no `created_at` to hold at and no `#h` to hold, and the open
    /// generations' `EOSE`s would otherwise advance their cursors over events
    /// this process never saw — the Rule-12 loss again, one layer above the
    /// intake cap and just as permanent (the catch-up sweep re-derives its floor
    /// from the same per-circle cursor).
    ///
    /// One notification stream carries both planes, so the ignorance spans both;
    /// it also spans any generation opened between the skip and its observation,
    /// which the receive loop cannot order against it. Being wider than
    /// necessary here costs a re-fetch; being narrower costs the backlog.
    ///
    /// Writes no cursor at all, so it can only stall an advance, never lower
    /// one, and each suppression is scoped to the generation it hits. A party
    /// that could sustain a skip therefore buys a repeated re-fetch of a window
    /// we already hold, never a skip and never a wedge.
    ///
    /// What it cannot do is un-ISSUE an advance: the cursor is monotonic by
    /// design (lowering one on remotely-triggered input is the primitive P0-5
    /// removed), so a skipped event backdated below a cursor that moved before
    /// the skip is re-requested only by the next REQ's lookback — a minute on a
    /// group bucket, and on the inbox seven days while no cursor is persisted
    /// (`INBOX_GIFTWRAP_LOOKBACK_SECS`) or 96 hours once one is
    /// (`INBOX_RESUBSCRIBE_LOOKBACK_SECS`), whichever phase issued it.
    pub fn note_delivery_gap(&self) {
        self.anchors.suppress_open_generations();
        self.inbox_anchor.suppress_open_generation();
    }

    /// Burns the INBOX generation's pending advance alone: a consumer of the
    /// bus lost an unknown set of decrypted events, and only a gift wrap
    /// among them is not already applied.
    pub fn note_inbox_delivery_gap(&self) {
        self.inbox_anchor.suppress_open_generation();
    }

    /// Opens a fresh INBOX cursor-anchor generation at `opened_at_secs` — a
    /// LOCAL wall-clock reading taken when the `kind:1059` REQ was (re-)issued.
    ///
    /// The session MUST call this for every inbox REQ it issues, before or as it
    /// issues it, reusing the same `now` it derived that REQ's `since` from.
    /// With no open generation the inbox cursor never advances.
    pub fn note_inbox_subscription_opened(&self, opened_at_secs: i64) {
        self.inbox_anchor.open(opened_at_secs);
        self.hold_inbox_if_unrecorded();
    }

    /// Records whether the floor `relay` owes the inbox was written before its
    /// REQ went out. One that was not holds every inbox advance until a later
    /// write for it lands or its own `EOSE` answers: another relay's `EOSE`
    /// would otherwise move the cursor past what it owes, with nothing left to
    /// say so.
    pub fn note_inbox_floor_recorded(&self, relay: &RelayUrl, recorded: bool) {
        let mut unrecorded = self
            .inbox_floors_unrecorded
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if recorded {
            unrecorded.remove(relay);
        } else {
            unrecorded.insert(relay.clone());
        }
        drop(unrecorded);
        self.hold_inbox_if_unrecorded();
    }

    /// Forgets every unrecorded inbox floor: every inbox REQ is closed or
    /// about to be issued anew, and the cursor never moved past what they
    /// owed.
    pub fn forget_unrecorded_inbox_floors(&self) {
        self.inbox_floors_unrecorded
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }

    fn hold_inbox_if_unrecorded(&self) {
        let held = !self
            .inbox_floors_unrecorded
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_empty();
        if held {
            self.inbox_anchor.suppress_open_generation();
        }
    }

    /// Records the relay's end-of-stored-events for the INBOX subscription and
    /// advances the persisted `inbox_1059` cursor to what the generation
    /// justifies.
    ///
    /// Returns whether an advance was issued (`false` when no generation is open
    /// or this generation already advanced). Best-effort: a storage failure is
    /// swallowed, because the cursor is an optimization and dropping the EOSE
    /// signal must never cost a delivered invitation.
    ///
    /// # Why not the gift wrap's own timestamp
    ///
    /// A `kind:1059`'s `#p` routing tag is the recipient's PUBLIC key and its
    /// author is a throwaway ephemeral key by construction, so anyone who knows
    /// a user's npub can mint a wrap that peels cleanly at any `created_at` —
    /// see [`InboxAnchor`] for the full argument and for why the FUTURE
    /// direction is the one that kills invitation delivery outright.
    pub fn note_inbox_end_of_stored_events(&self) -> bool {
        let now_secs = crate::util::unix_now_secs();
        let Some(ms) = self.inbox_anchor.consume_eose(now_secs) else {
            return false;
        };
        let _ = self
            .circle
            .advance_sync_cursor(crate::relay::cursor::STREAM_INBOX_1059, ms);
        true
    }

    /// Drops the inbox anchor after its subscription is closed, so a later stray
    /// EOSE cannot advance a cursor for a REQ we no longer own.
    pub fn forget_inbox_subscription(&self) {
        self.inbox_anchor.forget();
        self.forget_unrecorded_inbox_floors();
    }

    /// Processes one incoming `kind:445` for `nostr_group_id` (its routed `#h`).
    ///
    /// Ingests it in a hold of the session host, delivers what the hold and
    /// the ingest handed back, and advances stored convergence for every
    /// group it left owing; the runtime sends what it stages, in those
    /// calls, as the hold's mode allows.
    ///
    /// **Never advances a cursor.** An event that could not be applied records a
    /// hold-back against its circle's current anchor generation, so the next
    /// [`Self::note_end_of_stored_events`] stops at or below it; every other
    /// outcome is cursor-inert. See the module docs for why no ingest outcome —
    /// `Processed` included — vouches for the outer `created_at`.
    ///
    /// `#[deny(clippy::wildcard_enum_match_arm)]`: the two matches below are the
    /// hold-back gate. A wildcard arm here is how a future variant — of
    /// [`ScreenedIngest`] or of the upstream `IngestOutcome` — silently inherits
    /// "nothing outstanding here", so making one a hard error (clippy runs with
    /// `-D warnings` in CI) forces the decision to be written down.
    #[cfg_attr(test, allow(clippy::missing_panics_doc))]
    #[deny(clippy::wildcard_enum_match_arm)]
    pub async fn process_group_event(
        &self,
        event: &Event,
        nostr_group_id: &[u8],
    ) -> GroupProcessOutcome {
        // Test-only fault-injection seam: a sentinel content string panics here
        // so the worker's panic-isolation test proves one adversarial event
        // never blinds the receive path. Compiled out of non-test builds.
        #[cfg(test)]
        #[allow(clippy::manual_assert)]
        if event.content == "__panic_for_test__" {
            panic!("injected decrypt panic (test seam)");
        }

        let group_hex = hex::encode(nostr_group_id);
        let created_at_secs = i64::try_from(event.created_at.as_secs()).unwrap_or(i64::MAX);
        let host = self.host();
        let state = self.receive_state();

        // Read once: the whole of this event is handled as the lifecycle it
        // arrived in asks, whatever the session becomes meanwhile — and a
        // later hold only ever narrows it ([`Self::hold`]).
        let mode = self.lifecycle.get().receives();
        // The session refused the hold: the runtime was never asked, so this
        // is no verdict on the event. It is held and fetched again, and
        // nothing is reported about it.
        let Ok((sending, mut rx, owed)) = self.hold(mode).await else {
            self.anchors.note_unapplied(&group_hex, created_at_secs);
            return GroupProcessOutcome::Held;
        };
        // Handed on by the engine pool, which verified it (Security Rule 16).
        let verified = VerifiedEvent::from_pool(event.clone());
        // The hold's own mode, which the lifecycle may have narrowed: only a
        // plane that drives feeds the epoch-stall detector.
        let observe = host.gate().mode() == Some(DriveMode::Full);
        let screened = ingest(
            &mut rx,
            host,
            state,
            &verified,
            TransportDeliveryPlane::Group,
            observe,
        )
        .await;
        if let Ok(ScreenedIngest::Ingested(ingested)) = &screened {
            fold_effects(&rx, host, &ingested.effects);
            self.note_commits(&ingested.effects);
        }
        self.release(rx);
        self.note_commits(&owed);
        drop(sending);
        let mut directory = self.take_in(&owed, created_at_secs).await;

        let ingest = match screened {
            // An ENGINE-side ingest failure: the envelope parsed, so the
            // runtime took the message and failed on it. Something at this
            // position is unresolved, so hold the generation at it.
            // Attacker-writable in principle, but only downwards (and the
            // cursor write is monotonic-max), so the worst it buys is a wider
            // refetch — and minting one costs producing ciphertext the engine
            // will actually work on, because an unreadable envelope is a
            // `RejectedBeforeAuth` below.
            Err(_) => {
                self.reconcile(directory).await;
                self.bus.send(LiveSyncEvent::Status {
                    reason: SyncStatusReason::Unprocessable,
                });
                self.anchors.note_unapplied(&group_hex, created_at_secs);
                return GroupProcessOutcome::Unprocessable;
            }
            // Rejected by Haven's local screen BEFORE any MLS authentication:
            // the signature, the ephemeral author and the ciphertext are all
            // unverified. No routing, no convergence drain — and no hold-back
            // either: there is no un-applied message to come back for, so
            // letting it hold would let one forged event stall the circle's
            // cursor for the whole generation.
            Ok(ScreenedIngest::RejectedBeforeAuth(_)) => {
                self.reconcile(directory).await;
                if let Ok(routing) = <[u8; 32]>::try_from(nostr_group_id) {
                    state.neg_judge_refused(&routing, event);
                }
                return GroupProcessOutcome::RejectedBeforeAuth;
            }
            Ok(ScreenedIngest::Ingested(ingested)) => *ingested,
        };

        directory = directory.max(self.take_in(&ingest.effects, created_at_secs).await);
        directory = directory.max(
            self.drain_convergence(mode, &groups_owing_service(&ingest), created_at_secs)
                .await,
        );
        // Live sync is the default receive plane, so this — not the poll path —
        // is where an inbound commit normally lands. Once per event batch, after
        // convergence has drained, so a roster read is of applied state.
        self.reconcile(directory).await;

        // The drain above may already have carried the group past the
        // buffered input's epoch (a convergence pass closing inside it); the
        // anchor is then not held.
        let moved_past = if let IngestOutcome::Buffered { group_id, epoch } = &ingest.outcome {
            matches!(
                host.reading().await.ok().and_then(|rt| rt.epoch_state(group_id)),
                Some(EpochState::Stable { epoch: now }) if now > *epoch
            )
        } else {
            false
        };
        let verdict = ingest_verdict(&ingest.outcome, ingest.left_object_unpersisted, moved_past);
        if verdict.holds_the_anchor() {
            self.anchors.note_unapplied(&group_hex, created_at_secs);
        }
        verdict
    }

    /// Advances every circle the runtime has named as owing an advance since
    /// a plane last drained them ([`ReceiveState::take_owed_advance`]) —
    /// after the open's recovery, the first time in a session.
    pub async fn drain_open_advance(&self) {
        // A session only started is no claimed foreground: this advance runs
        // before any REQ, in a process a start cannot tell from a background
        // cold launch, so it runs in the hold its lifecycle receives in, and
        // an eviction a burst left due is the claim's drive's to send.
        self.drain_open_advance_as(self.lifecycle.get().receives())
            .await;
    }

    /// [`Self::drain_open_advance`] in holds of `mode`.
    async fn drain_open_advance_as(&self, mode: DriveMode) {
        let state = self.receive_state();
        // What the runtime handed back at the open first, so a join recovered
        // there is in the circle list read next — and the groups its hydrate
        // named, which that drain usually collects, are in the set taken next.
        self.circle.recover_open_outputs().await;
        let owed = state.take_owed_advance();
        if owed.is_empty() {
            return;
        }
        let Ok(circles) = self.circle.routable_circles() else {
            state.owe_advance(&owed);
            return;
        };
        let now_secs = now_secs();
        let mut directory = None;
        for group_id in owed.iter().filter(|group_id| {
            circles
                .iter()
                .any(|cwm| &cwm.circle.mls_group_id == *group_id)
        }) {
            let drained = self
                .drain_convergence(mode, std::slice::from_ref(group_id), now_secs)
                .await;
            directory = directory.max(drained);
        }
        self.reconcile(directory).await;
    }

    /// Drains stored convergence for the pending groups, one hold of `mode`
    /// per advance, re-ticking a group the runtime still owes a deadline — a
    /// convergence pass closing — once it falls due (bounded by
    /// [`MAX_CONVERGENCE_RETICKS`], see [`next_receive_retick`]). No wait is
    /// made with a hold held.
    ///
    /// A single advance per group would strand the commit: the engine does not
    /// apply it before its cutoff. Each advance's events are delivered once its
    /// hold is released. A quiet group (nothing owed) exits immediately with no
    /// delay, so only a commit pays the wait.
    ///
    /// The removal of a member who left is waited for by no receive: a drive is
    /// asked for, which makes it or arms the timer for it
    /// ([`departure_wait_ms`]) — unless the timer is armed no later than that
    /// drive would arm it, so that a stream of events asks once, or an advance
    /// here has just found it due and not made it, as a drive's would.
    ///
    /// Returns the strongest member-directory verdict the drained events imply,
    /// for the single reconcile the caller runs once the drain is complete.
    async fn drain_convergence(
        &self,
        mode: DriveMode,
        initial_pending: &[GroupId],
        event_created_at_secs: i64,
    ) -> Option<DirectoryReconcile> {
        let host = self.host();
        let state = self.receive_state();
        let mut directory = None;
        let mut pending: Vec<GroupId> = initial_pending.to_vec();
        let mut advanced: Vec<GroupId> = Vec::new();
        // Each circle an advance named, and each whose removal one found due
        // and did not make.
        let mut named: Vec<GroupId> = Vec::new();
        let mut unmade: Vec<GroupId> = Vec::new();
        for round in 1..=MAX_CONVERGENCE_RETICKS {
            if pending.is_empty() {
                break;
            }
            let mut owing: Vec<GroupId> = Vec::new();
            for gid in &pending {
                if !advanced.contains(gid) {
                    advanced.push(gid.clone());
                }
                let Ok((sending, mut rx, mut owed)) = self.hold(mode).await else {
                    state.owe_advance(&pending);
                    return directory;
                };
                let was_due = scheduled_departure_ms(&mut rx, gid) == Some(0);
                if let Ok(Ok(more)) = state
                    .advance(&mut rx, host, gid, DEFERRED_PEEL_DRAIN_BUDGET)
                    .await
                {
                    fold_effects(&rx, host, &more);
                    owing.extend(groups_owing_advance(&more));
                    owed.absorb_account_effects(more);
                }
                if was_due && scheduled_departure_ms(&mut rx, gid).is_some() {
                    unmade.push(gid.clone());
                }
                self.release(rx);
                self.note_commits(&owed);
                drop(sending);
                directory = directory.max(self.take_in(&owed, event_created_at_secs).await);
            }
            let Ok((sending, mut rx, owed)) = self.hold(mode).await else {
                state.owe_advance(&pending);
                state.owe_advance(&owing);
                return directory;
            };
            named.extend_from_slice(&owing);
            let (next, wait) = next_receive_retick(&mut rx, host, &pending, owing);
            pending = next;
            // Out of deadlines it may wait out with the runtime still owing
            // one, or left with work it named no deadline for: owed to the
            // next drain — the worker comes back for it after the next open
            // ([`Self::owe_come_back`]).
            let last = pending.is_empty() || round == MAX_CONVERGENCE_RETICKS;
            if last {
                owe_unfinished(&mut rx, state, std::mem::take(&mut pending), &advanced);
                let departure_wait = advanced
                    .iter()
                    .chain(&named)
                    .filter(|gid| !unmade.contains(gid))
                    .filter_map(|gid| departure_wait_ms(&mut rx, host, gid))
                    .min();
                if let (Some(driver), Some(wait)) = (&self.driver, departure_wait) {
                    let wake_ms = departure_wake_ms(driver.clock.now_ms(), wait);
                    if self.drive_due_at().is_none_or(|due| due > wake_ms) {
                        self.request_drive();
                    }
                }
            }
            self.release(rx);
            self.note_commits(&owed);
            drop(sending);
            directory = directory.max(self.take_in(&owed, event_created_at_secs).await);
            if last {
                break;
            }
            self.reticks.fetch_add(1, Ordering::Relaxed);
            tokio::time::sleep(wait).await;
        }
        directory
    }

    /// How many engine deadlines this processor's convergence drains have
    /// waited out (presence-only). No more than [`MAX_CONVERGENCE_RETICKS`]
    /// for one event or one drive, however long a circle goes on announcing
    /// one — and as many again for each circle when the worker comes back for
    /// it after an open.
    #[cfg(any(test, feature = "test-utils"))]
    #[must_use]
    pub fn convergence_reticks(&self) -> usize {
        self.reticks.load(Ordering::Relaxed)
    }

    /// What a hold's runtime batch is owed once the hold is released: its
    /// events delivered ([`Self::deliver_events`]), the rotation repair's
    /// quiescence gate fed, and the commit activity it shows noted; returns
    /// the member-directory verdict it implies.
    ///
    /// The rotation gate (`circle::rotation`) is fed the AUTHENTICATED batch,
    /// never the raw kind-445: an event the engine rejected is mintable by any
    /// observer of the circle's public `#h`.
    ///
    /// What the hold left owed a send asks for a drive, which reads MDK's
    /// schedule for it. A drive takes its own batch in by
    /// [`Self::take_in_events`]: asking here for the next, it would run back
    /// to back while a relay stays due.
    async fn take_in(
        &self,
        effects: &AccountDeviceEffects,
        event_created_at_secs: i64,
    ) -> Option<DirectoryReconcile> {
        if self.driver.is_some()
            && !(effects.fanout.is_empty() && effects.unresolved_publishes.is_empty())
        {
            self.request_drive();
        }
        self.take_in_events(effects, event_created_at_secs).await
    }

    /// [`Self::take_in`], asking for no drive.
    async fn take_in_events(
        &self,
        effects: &AccountDeviceEffects,
        event_created_at_secs: i64,
    ) -> Option<DirectoryReconcile> {
        if effects.events.is_empty() {
            return None;
        }
        self.deliver_events(&effects.events, event_created_at_secs)
            .await;
        self.circle.note_inbound_group_events(&effects.events);
        self.circle.directory_verdict_for_events(&effects.events)
    }

    /// Stamps each commit of a hold that a relay took, sent or sent again,
    /// before the hold's in-flight count is dropped: a settle that reads
    /// the session quiet then has not missed it, nor the convergence
    /// traffic it provokes. A location or a proposal carries no MLS state
    /// of its own.
    fn note_commits(&self, effects: &AccountDeviceEffects) {
        for _ in effects
            .fanout
            .iter()
            .filter(|outcome| outcome.mls_confirmation_required || outcome.mls_confirmed)
        {
            self.note_commit_activity();
        }
    }

    /// Rewrites the member directory when a batch implied it.
    async fn reconcile(&self, directory: Option<DirectoryReconcile>) {
        if let Some(mode) = directory {
            self.circle
                .reconcile_member_directory_best_effort(mode)
                .await;
        }
    }

    /// Persists an engine batch's locations (which also acknowledges them to
    /// the engine), routes the batch onto the bus, and asks for a catch-up when
    /// the engine refused an object only a refetch by id can bring back.
    async fn deliver_events(&self, events: &[GroupEvent], event_created_at_secs: i64) {
        let results = self.circle.persist_for_routing(events).await;
        self.route_results(results, event_created_at_secs);
        // A circle that has just reached a new epoch may now open what the
        // engine refused before, and the engine sweeps what it admitted at
        // its next advance: what is owed is asked for at once, not at the
        // app's next sweep, so a refused leave is less often overtaken by
        // its own eviction. This plane holds no REQ of its own to ask with
        // and does not wait for the answer.
        // So is a walk of a circle's history the epoch-stall detector armed
        // on an ingest of this plane: once per arm, however many events the
        // batch carried.
        let state = self.receive_state();
        let stall_armed = state.take_stall_armed();
        if stall_armed
            || events.iter().any(|event| match event {
                GroupEvent::TransportObjectResourceRefused { .. } => true,
                GroupEvent::EpochChanged { group_id, .. } => state.owes_refetch(group_id),
                _ => false,
            })
        {
            self.emit_status(SyncStatusReason::RefetchOwed);
        }
    }

    /// Routes ALREADY-FOLDED results onto the bus, each keyed off the result's
    /// OWN circle.
    ///
    /// No batch is scoped to one subscription — the engine's effect buffers are
    /// global, and an advance that fails mid-drain leaves its output for the
    /// next call on ANY circle to collect — so there is no ambient
    /// `nostr_group_id` to route by, and using the triggering event's would put
    /// one circle's peer on another circle's map. A result whose circle this
    /// device no longer holds is dropped: the bus names circles by their public
    /// id or it names nothing.
    fn route_results(&self, results: Vec<LocationMessageResult>, event_created_at_secs: i64) {
        // A circle whose routing an applied commit changed had its row follow
        // when the batch was persisted, which woke the session's follow
        // (`CircleManager::routing_moved`): the result is routed under the id
        // the row now names.
        for result in results {
            let Some(nostr_group_id) = self.circle.nostr_group_id_for(result.group_id()) else {
                continue;
            };
            self.route_one(result, &nostr_group_id, event_created_at_secs);
        }
    }

    /// One folded result onto the bus.
    fn route_one(
        &self,
        result: LocationMessageResult,
        nostr_group_id: &[u8],
        event_created_at_secs: i64,
    ) {
        match result {
            LocationMessageResult::Location {
                sender_pubkey,
                content,
                ..
            } => self.bus.send(LiveSyncEvent::Location {
                nostr_group_id: nostr_group_id.to_vec(),
                sender_pubkey,
                content,
                event_created_at_secs,
            }),
            // A roster/epoch change, a join, or a superseded (invalidated)
            // commit are all UI-only refresh signals now (the engine already
            // applied / rolled back the change internally).
            LocationMessageResult::GroupUpdate { .. }
            | LocationMessageResult::Joined { .. }
            | LocationMessageResult::Invalidated { .. } => {
                // A roster/epoch move is the receive side's commit activity:
                // it is what a background burst's settle window is measured
                // from, so a peer's commit landing at the end of a burst
                // holds the sockets open for its own convergence traffic
                // instead of being cut off by the pause.
                self.note_commit_activity();
                self.bus.send(LiveSyncEvent::GroupUpdate {
                    nostr_group_id: nostr_group_id.to_vec(),
                });
            }
            // The engine has given up on this group: it will not apply or
            // ingest further state, and only joining a replacement Welcome (a
            // re-invite) clears the halt. Surface the TERMINAL per-circle verdict, named
            // by the pseudonymous `nostr_group_id` (Rule 4/8), so a consumer
            // can stop send/mutate on that circle alone and offer the
            // re-invite. It used to flatten into `Unprocessable`, which is a
            // per-EVENT, self-clearing signal and named no circle — so the
            // one state that needs a destructive repair was indistinguishable
            // from one bad message.
            LocationMessageResult::Unrecoverable { .. } => {
                self.bus.send(LiveSyncEvent::GroupUnrecoverable {
                    nostr_group_id: nostr_group_id.to_vec(),
                });
            }
        }
    }

    /// The gate of a hold that makes no commit: cut by the latch once it has
    /// moved past the token the session is held to, when it is held to one.
    fn finishing(&self) -> HoldGate {
        self.burst_token()
            .map_or(HoldGate::Mode(DriveMode::FinishOnly), |epoch| {
                BackgroundSends::receive_only(epoch).into()
            })
    }

    /// A hold of the session host for one of this plane's runtime calls, in
    /// `mode` — or one that only finishes once the foreground has ended
    /// ([`Self::finishing`]) — and what the hold owed before the call
    /// ([`begin_hold`](crate::relay::retick::begin_hold)).
    ///
    /// Counted as a call that may send until the count is dropped, from the
    /// moment the lock is held and BEFORE the lifecycle is read under it: a
    /// pause writes the lifecycle and then waits for the count, so it either
    /// waits for this hold or this hold reads the narrowed lifecycle. Never
    /// across the wait for the lock, which would have a pause wait out
    /// whatever holds it. Every runtime call of a hold may send — a stored
    /// fanout due again, or what the hold's mode lets the engine stage — and
    /// a socket closed under a commit between SEND and OK leaves it possibly
    /// exposed (Security Rule 13).
    async fn hold(
        &self,
        mode: DriveMode,
    ) -> Result<(Option<Counted<'_>>, Receive<'_>, AccountDeviceEffects), crate::nostr::mls::Held>
    {
        let mut sending = None;
        let host = self.host();
        let mut rx = host
            .receive_with(|| {
                sending = Some(self.in_flight.count());
                Some(
                    if mode == DriveMode::Full && self.lifecycle.get().receives() == DriveMode::Full
                    {
                        HoldGate::Mode(mode)
                    } else {
                        self.finishing()
                    },
                )
            })
            .await?;
        // A stop closes the gate only on a hold it finds: one that begins
        // behind it still takes in, and sends nothing. Read once the gate is
        // set, so either sees the other.
        if self.stopped() {
            host.gate().stop_sends();
        }
        let owed = begin_hold(&mut rx, host, self.receive_state()).await;
        Ok((sending, rx, owed))
    }

    /// Puts on the bus what a hold's relays said of this device's clock, or,
    /// when they said nothing, that a change was acknowledged since an
    /// outcome last said so.
    fn tell_clock(&self, complaint: Option<DeviceClockComplaint>) {
        if let Some(complaint) = complaint {
            self.bus.send(LiveSyncEvent::ClockRejected { complaint });
        } else if self.host().gate().take_change_accepted() {
            self.bus.send(LiveSyncEvent::ChangeNewlyAccepted);
        }
    }

    /// Releases a hold of this plane's. What a relay's refusal in it said of
    /// this device's clock goes on the bus, as a drive's does: a call that
    /// advances a circle first sends what it has due.
    fn release(&self, rx: Receive<'_>) {
        let complaint = self.host().gate().take_tally().clock;
        drop(rx);
        self.tell_clock(complaint);
    }

    /// Asks for a drive. The session's drive task runs
    /// one ([`Self::drive_due`]); any number of requests made while one runs
    /// are one more.
    pub(super) fn request_drive(&self) {
        self.drive_wanted.notify_one();
    }

    /// Says an open — a burst, or a foreground re-anchor — is issuing its
    /// REQs: the worker comes back, once, for the advance a convergence drain handed
    /// back when it ran out of deadlines it may wait out
    /// ([`Self::come_back_if_owed`]), so a circle whose engine still owes a
    /// deadline is not left deaf until its next send, ingest or start.
    pub(super) fn owe_come_back(&self) {
        self.come_back_owed.store(true, Ordering::SeqCst);
    }

    /// Says the session has just become the foreground's: the drive task runs
    /// one NIP-77 pass for it, once ([`Self::take_negentropy_owed`]). The
    /// steady foreground runs none.
    pub(super) fn owe_negentropy(&self) {
        self.negentropy_owed.store(true, Ordering::SeqCst);
    }

    /// Says the session has just become the foreground's: its next drive has
    /// each convergence pass MDK parked tried again, once
    /// ([`Receive::retry_parked_pass`]). A pause before that drive drops it.
    pub(super) fn owe_parked_retry(&self) {
        self.parked_retry_owed.store(true, Ordering::SeqCst);
    }

    /// Takes the pass a foreground entry is owed, if any.
    pub(super) fn take_negentropy_owed(&self) -> bool {
        // Raised before the take, so a waiter never reads "nothing owed"
        // between the take and the pass it begins.
        #[cfg(any(test, feature = "test-utils"))]
        self.entry_pass_turn.0.store(true, Ordering::SeqCst);
        self.negentropy_owed.swap(false, Ordering::SeqCst)
    }

    /// The drive task's turn at an owed pass is over, whatever came of it;
    /// tests only.
    #[cfg(any(test, feature = "test-utils"))]
    pub(super) fn note_entry_pass_turn_ended(&self) {
        self.entry_pass_turn.0.store(false, Ordering::SeqCst);
        self.entry_pass_turn.1.notify_waiters();
    }

    /// The drive task ended a drive; tests only.
    #[cfg(any(test, feature = "test-utils"))]
    pub(super) fn note_drive_ended(&self) {
        self.drives_ended.0.fetch_add(1, Ordering::SeqCst);
        self.drives_ended.1.notify_waiters();
    }

    /// Whether the session still serves `lifecycle` and has not been stopped:
    /// what a NIP-77 pass reads before each step that touches a relay or the
    /// engine.
    pub(super) fn still_serves(&self, lifecycle: Lifecycle) -> bool {
        self.lifecycle.get() == lifecycle && !self.stopped()
    }

    /// Whether the session has been stopped.
    fn stopped(&self) -> bool {
        self.halt.as_ref().is_some_and(|halt| *halt.borrow())
    }

    /// Which stretch of lifecycle a pass begins in
    /// ([`LifecycleCell::changes`]).
    pub(super) fn stretch(&self) -> u64 {
        self.lifecycle.changes()
    }

    /// Counts a pass as under way, until the guard drops.
    pub(super) fn pass_under_way(&self) -> Counted<'_> {
        self.passes.count()
    }

    /// Counts a NIP-77 pass's relay work, until the guard drops, on the
    /// count a pause waits on before it closes the drive pool; `None`,
    /// counting nothing, once the session no longer serves `serves` in the
    /// stretch `began` named.
    pub(super) fn negentropy_in_flight(
        &self,
        serves: Lifecycle,
        began: u64,
    ) -> Option<Counted<'_>> {
        let counted = self.in_flight.count();
        (self.lifecycle.changes() == began && self.still_serves(serves)).then_some(counted)
    }

    /// The drive task began waiting for a foreground entry's replay
    /// (`step` 0) or ran or gave up its pass (`step` 1); tests only.
    #[cfg(any(test, feature = "test-utils"))]
    pub(super) fn note_negentropy_step(&self, step: usize) {
        let counter = if step == 0 {
            &self.negentropy_steps.0
        } else {
            &self.negentropy_steps.1
        };
        counter.fetch_add(1, Ordering::SeqCst);
    }

    /// What is left of the wake a pass begun now would run in: the drive's
    /// budget, cut at the end of a burst ([`Self::set_burst_end`]). `None`
    /// without a driver.
    pub(super) fn wake_left(&self) -> Option<Duration> {
        let clock = self.driver.as_ref()?.clock.as_ref();
        Some(Duration::from_millis(
            self.wake_deadline_ms(clock).saturating_sub(clock.now_ms()),
        ))
    }

    /// The deadline, on `clock`, of a pass begun now: [`RESUME_BUDGET_MS`]
    /// on, cut at the end of the burst under way, so no pass of a burst
    /// begins what the OS would cut.
    fn wake_deadline_ms(&self, clock: &dyn FanoutClock) -> u64 {
        let deadline = clock.now_ms().saturating_add(RESUME_BUDGET_MS);
        self.burst_end
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .map_or(deadline, |ends| deadline.min(ends.on(clock)))
    }

    /// The come-back an open owes ([`Self::owe_come_back`]): the advance a
    /// convergence drain handed back ([`Self::drain_open_advance`]), in holds
    /// that make no commit. On the worker, after a relay's end of stored
    /// events — behind what it replayed, and ahead of a pause, whose marker
    /// queues behind it.
    pub(super) async fn come_back_if_owed(&self) {
        if self.come_back_owed.swap(false, Ordering::SeqCst) {
            // In any lifecycle: an eviction left due is the drive's to send,
            // never a come-back's.
            self.drain_open_advance_as(DriveMode::FinishOnly).await;
        }
    }

    /// The network is back after the live pool lost every relay: every relay
    /// a stored fanout still owes is made due now
    /// ([`Self::wake_retained_sends`]) and a drive is asked for — at most
    /// once in [`NETWORK_BACK_FLOOR_MS`] on the driver's clock, so a flapping
    /// network calls each such relay at most once a minute, and only in a
    /// lifecycle that drives on a timer.
    pub(super) async fn network_back(&self) {
        let Some(driver) = &self.driver else {
            return;
        };
        if !matches!(
            self.lifecycle.get(),
            Lifecycle::Foreground | Lifecycle::Burst
        ) {
            return;
        }
        let now_ms = driver.clock.now_ms();
        {
            let mut woken = self
                .network_woken_at_ms
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if woken.is_some_and(|at| now_ms.abs_diff(at) < NETWORK_BACK_FLOOR_MS) {
                return;
            }
            *woken = Some(now_ms);
        }
        if self.wake_retained_sends().await {
            self.request_drive();
        }
    }

    /// What MDK's own host does at a connectivity edge (`marmot-app`
    /// `wake_retained_sends`): every stored fanout's targets that a relay
    /// may still take — unreached, or possibly sent to — are due now, their
    /// attempt counts kept, in one transaction. A retry sends the same
    /// signed event, which a relay that stored it answers as a duplicate;
    /// otherwise a send swallowed by a socket the old network carried would
    /// wait out its backoff, and hold its circle both ways while it is a
    /// pending commit (Security Rule 13). In a hold that writes the store
    /// only; returns whether the wake was written.
    async fn wake_retained_sends(&self) -> bool {
        let Ok((sending, mut rx, owed)) = self.hold(DriveMode::FinishOnly).await else {
            return false;
        };
        let store = self.host().store();
        // Unlike MDK's host, nothing is hydrated first: Haven's open hydrates
        // every group (it never defers hydration), so none holding a fanout
        // waits for it.
        let woken = rx.local(None, |rt| {
            let mut woken = rt.outbound_fanouts()?;
            woken.retain_mut(|fanout| fanout.wake_targets_for_restored_connectivity() > 0);
            store.with_transaction(|_| {
                woken
                    .iter()
                    .try_for_each(|fanout| rt.put_outbound_fanout(fanout))
            })
        });
        self.release(rx);
        self.note_commits(&owed);
        drop(sending);
        let directory = self.take_in(&owed, now_secs()).await;
        self.reconcile(directory).await;
        woken.is_ok()
    }

    /// Completes when a drive has been asked for, here or by a call made
    /// outside the session that left a relay owed a change or an invitation.
    pub(super) async fn drive_requested(&self) {
        tokio::select! {
            () = self.drive_wanted.notified() => {}
            () = self.circle.left_owed() => {}
        }
    }

    /// Advances every circle the session holds, in one hold of the mode the
    /// lifecycle gives ([`Lifecycle::drives`]): the live plane's drive. Each
    /// advance first sends that circle's stored fanouts MDK's schedule has
    /// due, then settles what it received and stages what the hold's mode
    /// allows — a change the user queued, an eviction — which the runtime
    /// sends in the same call.
    ///
    /// In the foreground that is a full hold, which ends with the
    /// maintenance pass; the first of a foreground entry also has the parked
    /// convergence pass of each circle it comes to tried again
    /// ([`Self::owe_parked_retry`]). In a background burst, and for a session
    /// nobody has claimed the foreground for, it is a hold that makes no commit
    /// ([`DriveMode::FinishOnly`]). The maintenance pass waits for the
    /// open's recovery, and runs only where every Welcome owed is one it may
    /// send ([`CircleManager::may_run_maintenance`]). While paused it does
    /// nothing at all. No circle is begun once the lifecycle the pass began
    /// in has changed, nor past the pass's deadline ([`Self::wake_left`]).
    ///
    /// What the pass hands back is all taken in here: its events are
    /// delivered as an ingest's are; when a stored fanout of a circle it
    /// advanced is next due is kept ([`Self::drive_retry_after_ms`]); what a
    /// relay's refusal said of this device's clock goes on the bus. What
    /// became of a change is in its circle's durable notes until the app
    /// acknowledges them.
    pub(super) async fn drive_due(&self) {
        let Some(driver) = &self.driver else {
            return;
        };
        let _pass = self.pass_under_way();
        // The leash first, and the pass begins on its word alone: read
        // apart, the lifecycle and the leash could disagree, and a pass
        // would begin narrowed and widen.
        let leash = Leash::over(&self.lifecycle, self.halt.clone());
        if !leash.runs() {
            return;
        }
        let clock: &dyn FanoutClock = driver.clock.as_ref();
        let deadline_ms = self.wake_deadline_ms(clock);
        let host = self.host();
        let state = self.receive_state();
        // Counted once the lock is held, before the leash is read again
        // under it: a pause that lands while the hold waits for the lock
        // ends the pass before its hold begins, and the wait is no call that
        // may send.
        let mut sending = None;
        let mut copy_wait_ms = None;
        let mut departure_at_ms = None;
        let (owed, cut, retry_after_ms, complaint) = if leash.mode() == DriveMode::Full {
            self.circle.recover_open_outputs().await;
            let Ok(mut drive) = host
                .drive_with(|| {
                    sending = Some(self.in_flight.count());
                    leash.stands()
                })
                .await
            else {
                return;
            };
            let mut owed = begin_hold(&mut drive, host, state).await;
            drop(sending);
            state.seed_stall_from_retained(&mut drive);
            let retry = self.parked_retry_owed.swap(false, Ordering::SeqCst);
            let (advanced, cut, unmade) = self
                .drive_circles(&mut drive, &leash, clock, deadline_ms, retry, &mut owed)
                .await;
            let sending = self.in_flight.count();
            if leash.mode() == DriveMode::Full
                && host.gate().mode() == Some(DriveMode::Full)
                && self.circle.may_run_maintenance(&mut drive)
            {
                if let Ok(effects) = drive.run_maintenance(state).await {
                    owed.absorb_account_effects(effects);
                }
                self.circle.after_maintenance();
                // The maintenance is what sends the copies, so its own time is
                // the wake; for nothing else it owes (tracker T-SCHEDULER).
                if self.circle.owes_invitation_copy() {
                    copy_wait_ms = drive.maintenance_wait_ms(state);
                }
            }
            drop(sending);
            // The clock is read before the delay, so that a drain reads an
            // instant no earlier.
            let now_ms = clock.now_ms();
            departure_at_ms = advanced
                .iter()
                .filter(|group| !unmade.contains(group))
                .filter_map(|group| departure_wait_ms(&mut drive, host, group))
                .min()
                .map(|wait| departure_wake_ms(now_ms, wait));
            let (retry, complaint) = drive_ended(&mut drive, host, &advanced, clock.now_ms());
            (owed, cut, retry, complaint)
        } else {
            let Ok(mut rx) = host
                .receive_with(|| {
                    sending = Some(self.in_flight.count());
                    leash.stands().then(|| self.finishing())
                })
                .await
            else {
                return;
            };
            let mut owed = begin_hold(&mut rx, host, state).await;
            drop(sending);
            let (advanced, cut, _) = self
                .drive_circles(&mut rx, &leash, clock, deadline_ms, false, &mut owed)
                .await;
            let (retry, complaint) = drive_ended(&mut rx, host, &advanced, clock.now_ms());
            (owed, cut, retry, complaint)
        };
        // The live plane has no caller to answer: its evidence goes on the
        // bus, where the clock check reads it.
        self.tell_clock(complaint);
        // Still inside the pass, which a settle counts.
        self.note_commits(&owed);
        // A drive has no source event: the local clock, as for the session's
        // open-time advance.
        let directory = self.take_in_events(&owed, now_secs()).await;
        self.reconcile(directory).await;
        *self
            .drive_retry_after_ms
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = retry_after_ms;
        // A send this pass left owed is come back for no sooner than the
        // floor, due already or with no instant of its own. A hint of zero
        // for one it did not touch waits for the plane's next wake: nothing
        // says a drive could send it.
        let still_owed = !owed.unresolved_publishes.is_empty()
            || owed.fanout.iter().any(|sent| sent.outstanding_targets > 0);
        let wait_ms = retry_after_ms
            .filter(|wait| *wait > 0)
            .or_else(|| still_owed.then_some(0))
            .map(|wait| wait.max(DRIVE_TIMER_FLOOR_MS));
        let copy_ms = copy_wait_ms.map(|wait| wait.max(COPY_TIMER_FLOOR_MS));
        let wait_ms = wait_ms.into_iter().chain(copy_ms).min();
        self.arm_drive_timer(&leash, wait_ms, departure_at_ms, clock);
        // The circles the deadline kept this pass from have no hint here, and
        // MDK makes what is queued behind a commit only once it is taken. No
        // other end of a pass asks: what it held back or left unsent would
        // end the next the same way.
        let taken = owed
            .pending
            .iter()
            .any(|made| matches!(made, marmot_session::PendingResolution::Confirmed { .. }));
        if cut || taken {
            self.request_drive();
        }
    }

    /// The drive a background burst's open runs first (K1.4): every circle
    /// advanced in a hold whose sends the gate decides per call from
    /// `permitted` and `epoch`, an owed eviction included — a circle that
    /// owes one seals nothing until it lands, and a receive-only advance
    /// would decline it — and no maintenance. The open runs it under the
    /// session's lifecycle lock before it writes the burst's lifecycle, so
    /// no other drive of the burst comes first; a stop ends it at the next
    /// circle. `ends` is the burst's measured end: no circle is begun past
    /// it, and the hold's window is what is left of it.
    pub(super) async fn drive_burst_open(
        &self,
        permitted: bool,
        epoch: u64,
        ends: Option<BurstEnd>,
    ) {
        let Some(driver) = &self.driver else {
            return;
        };
        let _pass = self.pass_under_way();
        let leash = Leash::opening(&self.lifecycle, self.halt.clone());
        let clock: &dyn FanoutClock = driver.clock.as_ref();
        let now_ms = clock.now_ms();
        let budget_ms = now_ms.saturating_add(RESUME_BUDGET_MS);
        let deadline_ms = ends.map_or(budget_ms, |ends| ends.on(clock).min(budget_ms));
        let sends = BackgroundSends {
            permitted,
            window: ends.map(|ends| Duration::from_millis(ends.on(clock).saturating_sub(now_ms))),
            epoch,
        };
        let host = self.host();
        let state = self.receive_state();
        let (sending, held) = self.background_hold(sends, &leash).await;
        let Ok(mut drive) = held else {
            return;
        };
        let mut owed = begin_hold(&mut drive, host, state).await;
        drop(sending);
        if host.gate().mode() == Some(DriveMode::Full) {
            state.seed_stall_from_retained(&mut drive);
        }
        let (advanced, _, _) = self
            .drive_circles(&mut drive, &leash, clock, deadline_ms, false, &mut owed)
            .await;
        let (_, complaint) = drive_ended(&mut drive, host, &advanced, clock.now_ms());
        drop(drive);
        self.take_in_drive(&owed, complaint).await;
    }

    /// A burst's maintenance (K1.4): after its location pass, in a hold
    /// whose window is what is left of the burst, `run_maintenance` when the
    /// gate lets the hold make first transmissions, under the conditions of
    /// [`Self::drive_due`]'s. Nothing outside a burst, nor once the burst it
    /// was asked in has been paused or the session stopped, read again once
    /// the lock is held. Answers whether it ran the maintenance.
    pub(super) async fn burst_maintenance(&self, permitted: bool, epoch: u64) -> bool {
        let Some(driver) = &self.driver else {
            return false;
        };
        let _pass = self.pass_under_way();
        let leash = Leash::over(&self.lifecycle, self.halt.clone());
        if self.lifecycle.get() != Lifecycle::Burst || !leash.stands() {
            return false;
        }
        self.circle.recover_open_outputs().await;
        let clock: &dyn FanoutClock = driver.clock.as_ref();
        let ends = *self
            .burst_end
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let sends = BackgroundSends {
            permitted,
            window: ends
                .map(|ends| Duration::from_millis(ends.on(clock).saturating_sub(clock.now_ms()))),
            epoch,
        };
        let host = self.host();
        let state = self.receive_state();
        let (sending, held) = self.background_hold(sends, &leash).await;
        let Ok(mut drive) = held else {
            return false;
        };
        let mut owed = begin_hold(&mut drive, host, state).await;
        let ran = host.gate().mode() == Some(DriveMode::Full)
            && self.circle.may_run_maintenance(&mut drive);
        if ran {
            if let Ok(effects) = drive.run_maintenance(state).await {
                owed.absorb_account_effects(effects);
            }
            self.circle.after_maintenance();
        }
        drop(sending);
        let (_, complaint) = drive_ended(&mut drive, host, &[], clock.now_ms());
        drop(drive);
        self.take_in_drive(&owed, complaint).await;
        ran
    }

    /// A background hold for a pass held to `leash`, counted as a call that
    /// may send from the moment the lock is held — never across the wait
    /// for it, which a pause's settle would otherwise wait out behind
    /// another hold — and refused if the leash no longer stands then. The
    /// count before the read, as [`Self::hold`] takes them: a pause writes
    /// the lifecycle and then waits for the count.
    async fn background_hold(
        &self,
        sends: BackgroundSends,
        leash: &Leash<'_>,
    ) -> (
        Option<Counted<'_>>,
        Result<Drive<'_>, crate::nostr::mls::Held>,
    ) {
        let host = self.host();
        let mut sending = None;
        // Only the wait for the lock is bounded, never a call: a hold that
        // would have it only once its window has passed could send nothing.
        let held = match sends.window {
            Some(window) => match tokio::time::timeout(window, host.locked()).await {
                Ok(locked) => locked,
                Err(_) => return (None, Err(crate::nostr::mls::Held)),
            },
            None => host.locked().await,
        }
        .drive_background_with(sends, || {
            sending = Some(self.in_flight.count());
            leash.stands()
        })
        .await;
        (sending, held)
    }

    /// What a drive of a burst hands back once its hold is released, still
    /// inside the pass a settle counts: its commits stamped, the clock
    /// evidence on the bus, its batch taken in as a drive's is.
    async fn take_in_drive(
        &self,
        owed: &AccountDeviceEffects,
        complaint: Option<DeviceClockComplaint>,
    ) {
        self.tell_clock(complaint);
        self.note_commits(owed);
        let directory = self.take_in(owed, now_secs()).await;
        self.reconcile(directory).await;
    }

    /// Advances each circle `rx` holds but those left, one at a time, while
    /// the lifecycle the pass began in stands, the hold is not cut short and
    /// `deadline_ms` has not come, folding what each advance hands back into `owed`. With
    /// `retry_parked`, a pass MDK parked is tried again in its circle's
    /// advance, and one whose circle's turn does not come stays parked.
    /// Returns the circles advanced, whether the deadline came before the
    /// rest, and the circles whose advance found the removal of a member who
    /// left due and did not make it. A deadline already past, as after a
    /// burst's end, is no pass to go on with: the next would end the same.
    async fn drive_circles(
        &self,
        rx: &mut Receive<'_>,
        leash: &impl ModeSource,
        clock: &dyn FanoutClock,
        deadline_ms: u64,
        retry_parked: bool,
        owed: &mut AccountDeviceEffects,
    ) -> (Vec<GroupId>, bool, Vec<GroupId>) {
        let host = self.host();
        let state = self.receive_state();
        let groups = rx.driven_group_ids().unwrap_or_default();
        let mut advanced = Vec::with_capacity(groups.len());
        let mut unmade = Vec::new();
        let mut cut = false;
        for group in groups {
            if clock.now_ms() >= deadline_ms {
                cut = !advanced.is_empty();
                break;
            }
            let sending = self.in_flight.count();
            if !leash.stands() || host.gate().cut_short() {
                break;
            }
            if retry_parked {
                rx.retry_parked_pass(&group);
            }
            let was_due = scheduled_departure_ms(rx, &group) == Some(0);
            // Held for a removal it owes unsent, or erred: what it holds
            // stays held, and the next drive asks again.
            if let Ok(Ok(effects)) = state
                .advance(rx, host, &group, DEFERRED_PEEL_DRAIN_BUDGET)
                .await
            {
                fold_effects(rx, host, &effects);
                owed.absorb_account_effects(effects);
            }
            // However the advance ended: a timer armed on it would wake for
            // the same end again.
            if was_due && scheduled_departure_ms(rx, &group).is_some() {
                unmade.push(group.clone());
            }
            drop(sending);
            advanced.push(group);
        }
        (advanced, cut, unmade)
    }

    /// Completes when the last drive's own hint falls due on the driver's
    /// clock: a stored fanout, or an invitation's copy, it left waiting may
    /// be sent again, or the removal of a member who left may be made. A hint
    /// completes it once. Never completes while there is no such hint, nor for
    /// one dropped while it slept, or in a lifecycle that does not drive.
    ///
    /// It adds a drive, never a send: a drive sends to a relay only when
    /// MDK's schedule for it says it is due.
    pub async fn drive_due_again(&self) {
        let at_ms = *self.drive_due_at();
        match (&self.driver, at_ms) {
            // Not for a session only started: it runs the one drive its
            // start asks for and waits for a claim, with no standing contact
            // of its own.
            (Some(driver), Some(at_ms))
                if matches!(
                    self.lifecycle.get(),
                    Lifecycle::Foreground | Lifecycle::Burst
                ) =>
            {
                let wait = at_ms.saturating_sub(driver.clock.now_ms());
                tokio::time::sleep(Duration::from_millis(wait)).await;
                // Spent as it fires: a drive refused its hold leaves no hint
                // of its own, and this one must not wake it again. Emptied
                // under the sleep, by a pause: it wakes nothing.
                let fires = self.drive_due_at().take_if(|due| *due == at_ms).is_some();
                if !fires {
                    std::future::pending::<()>().await;
                }
            }
            _ => std::future::pending().await,
        }
    }

    /// Sets the drive timer to the earlier of `wait_ms` from now and `at_ms`,
    /// or to nothing.
    fn arm_drive_timer(
        &self,
        leash: &Leash<'_>,
        wait_ms: Option<u64>,
        at_ms: Option<u64>,
        clock: &dyn FanoutClock,
    ) {
        let mut due_at_ms = self.drive_due_at();
        // Read under the slot's lock: a pause changes the lifecycle, then
        // empties the slot, and nothing is armed behind it.
        if leash.stands() {
            let wait_ends_ms = wait_ms.map(|wait| clock.now_ms().saturating_add(wait));
            *due_at_ms = wait_ends_ms.into_iter().chain(at_ms).min();
        }
    }

    /// The drive timer's instant, held.
    fn drive_due_at(&self) -> MutexGuard<'_, Option<u64>> {
        self.drive_due_at_ms
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// How long after the last drive there is next something to do for a
    /// stored record — a relay due again, a bound reached — as that drive
    /// reported it; `None` when nothing is, or when the only record left is
    /// one that asks for no wake of its own.
    ///
    /// Nothing here schedules on it: a drive runs when something is staged
    /// and wherever a caller claims the foreground, and the drive task's own
    /// timer keeps the instant ([`Self::drive_due_again`]).
    #[must_use]
    pub fn drive_retry_after_ms(&self) -> Option<u64> {
        *self
            .drive_retry_after_ms
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The lifecycle this processor is serving.
    #[must_use]
    pub fn lifecycle(&self) -> Lifecycle {
        self.lifecycle.get()
    }

    /// The lifecycle's writers and the drive, for a test that stands in for
    /// the session. They are the session's alone in a shipped build: each
    /// can put a processor in the foreground, or drive one, with no claim.
    #[cfg(any(test, feature = "test-utils"))]
    #[must_use]
    pub const fn for_test(&self) -> SessionsPart<'_> {
        SessionsPart(self)
    }

    /// When a burst whose opener measured `budget_ms` of OS budget, now,
    /// ends; `None` when it gave none.
    pub(super) fn burst_end(&self, budget_ms: Option<u64>) -> Option<BurstEnd> {
        let driver = self.driver.as_ref()?;
        budget_ms.map(|budget| BurstEnd::after(driver.clock.as_ref(), budget))
    }

    /// Sets when the burst being opened ends, or that its opener gave no
    /// budget: every pass of the burst ends by then ([`Self::wake_left`]).
    pub(super) fn set_burst_end(&self, ends: Option<BurstEnd>) {
        *self
            .burst_end
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = ends;
    }

    fn front(&self) -> MutexGuard<'_, Front> {
        self.front.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Sets the token the caller of the open under way was given, or that it
    /// was given none. It outlives the burst: a pause does not make an ended
    /// token send again.
    pub(super) fn set_burst_token(&self, token: Option<u64>) {
        self.front().token = token;
    }

    /// The token the session is held to.
    pub(super) fn burst_token(&self) -> Option<u64> {
        self.front().token
    }

    /// How many times the app has left: what an entry of the foreground reads
    /// as it is asked, and hands back as it enters.
    pub(super) fn departures(&self) -> u64 {
        self.front().departures
    }

    /// Holds the session to `epoch`, for a caller that says the app is not
    /// in front: from here no hold begins as the foreground's, and none sends
    /// once the latch has moved past `epoch`. Waits for nothing, so a hold
    /// already under way ends as it began.
    ///
    /// A burst, and the pause after it, keep the token the burst was opened
    /// with: another one, read since, would make an ended burst send again, so
    /// it leaves them the token of no end.
    // The lifecycle moves under the token's lock.
    #[allow(clippy::significant_drop_tightening)]
    pub(super) fn leave_front(&self, epoch: u64) {
        let mut front = self.front();
        front.departures += 1;
        let of_a_burst = matches!(
            self.lifecycle.get(),
            Lifecycle::Burst | Lifecycle::Background
        );
        front.token = Some(if of_a_burst && front.token != Some(epoch) {
            u64::MAX
        } else {
            epoch
        });
        self.lifecycle.end_foreground();
    }

    /// Puts the session in the foreground for an open that was asked when the
    /// app had left `heard` times, and answers whether it did: not when it
    /// has left since. A burst opened meanwhile is no departure.
    // The lifecycle moves under the token's lock.
    #[allow(clippy::significant_drop_tightening)]
    pub(super) fn enter_foreground(&self, heard: u64) -> bool {
        let mut front = self.front();
        let in_front = front.departures == heard;
        if in_front {
            front.token = None;
            self.set_background_burst(false);
        }
        in_front
    }

    /// Records that the session has been started, and that nobody has yet
    /// claimed the foreground for it ([`Lifecycle::Launched`]).
    pub(super) fn note_launched(&self) {
        self.enter(Lifecycle::Launched);
    }

    /// Writes the lifecycle. A burst's measured end is that burst's alone.
    fn enter(&self, lifecycle: Lifecycle) {
        if lifecycle != Lifecycle::Burst {
            self.set_burst_end(None);
        }
        self.lifecycle.set(lifecycle);
    }

    /// Puts a session that had only been started in the foreground, and
    /// answers whether it did. For a caller that holds a foreground claim
    /// ([`super::Claim::Foreground`]), made when the app had left `heard`
    /// times, and for no other; not when it has left since. A background
    /// lifecycle is ended by its own next open and by nothing else, and keeps
    /// its token.
    pub(super) fn prove_foreground(&self, heard: u64) -> bool {
        let mut front = self.front();
        let proven = front.departures == heard && self.lifecycle.prove_foreground();
        if proven {
            front.token = None;
        }
        proven
    }

    /// Records that the session is paused or being stopped: the foreground
    /// has ended, or a burst has.
    pub(super) fn leave_foreground(&self) {
        self.enter(Lifecycle::Background);
        self.forget_what_only_the_foreground_does();
    }

    /// Drops the drive timer's instant, which waits for a drive the next
    /// lifecycle runs for itself, and a retry of the parked passes no drive
    /// has made.
    fn forget_what_only_the_foreground_does(&self) {
        self.parked_retry_owed.store(false, Ordering::SeqCst);
        *self.drive_due_at() = None;
    }

    /// Attaches the owning session's cancellation, so a drive under way when
    /// the session is stopped gives its relays up instead of waiting them
    /// out.
    pub fn set_halt_signal(&mut self, halt: watch::Receiver<bool>) {
        self.halt = Some(halt);
    }

    /// Records which lifecycle an open has put this processor in — a
    /// background burst, or the foreground — see [`Self::lifecycle`].
    pub(super) fn set_background_burst(&self, background: bool) {
        self.enter(if background {
            Lifecycle::Burst
        } else {
            Lifecycle::Foreground
        });
        if background {
            self.forget_what_only_the_foreground_does();
        }
    }

    /// Emits a raw gift-wrapped invitation (`kind:1059`) onto the bus. The
    /// engine never unwraps it; the foreground consumer does.
    ///
    /// **Cursor-inert, in both directions.** The wrapper's `created_at` is not
    /// forwarded to the consumer at all, because the only thing it was ever used
    /// for was a cursor advance — and it is an unauthenticated field on an event
    /// anyone who knows this user's npub can mint (see [`InboxAnchor`]). The
    /// inbox cursor moves on [`Self::note_inbox_end_of_stored_events`] alone.
    pub fn process_inbox_event(&self, event: &Event) {
        self.bus.send(LiveSyncEvent::Welcome {
            gift_wrap_json: event.as_json(),
        });
    }

    /// Starts the silence window for one REQ endpoint, at the local instant that
    /// REQ was issued.
    ///
    /// The session MUST call this for every `(relay, subscription)` pair it
    /// issues, and for ONLY the pairs it issues — a single-relay repair re-seeds
    /// that relay alone, leaving the bucket's other relays' windows running.
    ///
    /// It also clears any `EOSE`/`CLOSED` this endpoint answered for a PREVIOUS
    /// generation. A background burst re-issues the same `(relay, sub_id)` pair
    /// every time, so without the clear the second burst would read the first
    /// burst's answer as its own and settle before the relay had replayed
    /// anything.
    pub fn open_delivery_window(&self, key: &RepairKey, opened_at_secs: i64) {
        self.delivery.open(key, opened_at_secs);
        self.settled_endpoints
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(key);
        self.released_endpoints
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(key);
        // Same reason, for the cursor's copy of the answer: a previous
        // generation's `EOSE` must not count towards this one's coverage.
        self.eose_coverage.reopen(key);
    }

    /// Whether an event `key` sends now is stored replay, to be held: the
    /// endpoint's REQ is open, and it has neither answered (`EOSE`,
    /// `CLOSED`) nor been released from its coverage.
    pub(super) fn in_stored_replay(&self, key: &RepairKey) -> bool {
        self.delivery.last(key).is_some()
            && !self
                .settled_endpoints
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .contains(key)
            && !self
                .released_endpoints
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .contains(key)
    }

    /// The circle the routing id `routing_id` names on this device, if any.
    pub(super) fn circle_routed_by(&self, routing_id: &[u8]) -> Option<GroupId> {
        <[u8; 32]>::try_from(routing_id)
            .ok()
            .and_then(|id| self.circle.circle_routed_by(&id).ok().flatten())
            .map(|circle| circle.mls_group_id)
    }

    /// The session host behind this plane.
    pub(super) fn host(&self) -> &SessionHost {
        self.circle.host()
    }

    /// What the receive planes keep beside the session host.
    pub(super) fn receive_state(&self) -> &ReceiveState {
        self.circle.receive_state()
    }

    /// `events`, held under the routing id `routing_id`, in the order the
    /// engine is to take them in ([`order_for_ingest`]), read in a hold of
    /// the plane's; as given when no circle is routed by it, or when the
    /// session refuses the hold — their ingests are then refused too, and
    /// each holds its generation.
    pub(super) async fn order_stored(&self, routing_id: &[u8], events: Vec<Event>) -> Vec<Event> {
        let Some(group) = self.circle_routed_by(routing_id) else {
            return events;
        };
        let Ok((sending, mut rx, owed)) = self.hold(self.lifecycle.get().receives()).await else {
            return events;
        };
        let ordered = order_for_ingest(&mut rx, self.receive_state(), &group, events);
        self.release(rx);
        self.note_commits(&owed);
        drop(sending);
        let directory = self.take_in(&owed, now_secs()).await;
        self.reconcile(directory).await;
        ordered.into_iter().map(|(_, event)| event).collect()
    }

    /// Records that one REQ endpoint finished its stored replay for the current
    /// generation — the relay sent `EOSE`, or ended the REQ with `CLOSED`.
    ///
    /// Called from the ingest worker, which is SERIAL, so recording it here
    /// means every stored event that relay sent ahead of the answer has already
    /// been ingested, converged and had its publish work resolved. That is the
    /// whole content of the claim [`Self::wait_backlog_settled`] makes.
    ///
    /// A `CLOSED` counts because the relay will send nothing more on that REQ:
    /// waiting for an `EOSE` that can no longer come would spend the burst's
    /// entire budget on an endpoint that has already answered as fully as it
    /// ever will.
    pub fn note_endpoint_settled(&self, key: &RepairKey) {
        self.settled_endpoints
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key.clone());
        self.eose_notify.notify_waiters();
    }

    /// Waits until every endpoint in `expected` has settled, or `timeout`
    /// elapses.
    ///
    /// `expected` is the set of `(relay, subscription)` pairs THIS burst issued
    /// AND whose relay took the REQ while connected — never the pairs it merely
    /// intended, nor one the pool only queued (T-POOL-QUEUED-ACCEPT). A dead
    /// relay is not in the set, so it cannot time out a burst; a burst that
    /// issued no inbox REQ expects no inbox endpoint, so it does not wait on
    /// one.
    ///
    /// An EMPTY `expected` settles immediately: there is nothing to wait for.
    ///
    /// Parks on a [`Notify`] the worker fires per endpoint rather than polling,
    /// and re-arms the waiter BEFORE re-reading the set, so an answer landing in
    /// between is never lost.
    pub async fn wait_backlog_settled(
        &self,
        expected: &[RepairKey],
        timeout: Duration,
    ) -> BacklogOutcome {
        let deadline = Instant::now() + timeout;
        loop {
            // Arm the waiter first, then read: a `notify_waiters()` fired
            // between a read and an un-armed park would be lost, and the burst
            // would wait out its whole budget on an endpoint that had answered.
            let notified = self.eose_notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();

            if self.endpoints_settled(expected) {
                return BacklogOutcome::Settled;
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                // Re-read once past the deadline: an answer can land in the same
                // instant the budget expires, and reporting TimedOut for a burst
                // that did settle would understate the receive plane's health.
                return if self.endpoints_settled(expected) {
                    BacklogOutcome::Settled
                } else {
                    BacklogOutcome::TimedOut
                };
            }
        }
    }

    /// Whether every endpoint in `expected` has answered.
    fn endpoints_settled(&self, expected: &[RepairKey]) -> bool {
        let settled = self
            .settled_endpoints
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        expected.iter().all(|key| settled.contains(key))
    }

    /// Waits — with NO cap — until every relay call this processor's passes
    /// have under way has answered.
    ///
    /// Uncapped on purpose (Security Rule 13). The alternative, a time-based
    /// cap, would let a pause `disconnect` a commit between SEND and OK: the
    /// relay may already have stored and served that commit to every peer
    /// while the drive records the attempt as unanswered, and the circle then
    /// waits a whole retry schedule on a commit its peers already hold. The
    /// wait is bounded by each counted call's own deadline — a drive's wake,
    /// a NIP-77 pass's connection and session wait — and by the drop guard,
    /// which gives the count back however the call ends.
    pub async fn wait_publishes_drained(&self) {
        self.in_flight.drained().await;
    }

    /// Waits until no drive or NIP-77 pass is under way, for no longer than
    /// what is left of the wake a pass begun now would run in: a pass stalled
    /// in local work holds no socket, and so may not hold a settle either.
    pub(super) async fn wait_passes_ended(&self) {
        let left = self.wake_left().unwrap_or_default();
        let _ = tokio::time::timeout(left, self.passes.drained()).await;
    }

    /// Counts a relay call as under way and hands back the REAL production
    /// drop guard, so a test can hold a publish "between SEND and OK" without a
    /// relay — and without a second, divergent copy of the count.
    ///
    /// Test-only: it is the one way to observe the UNCAPPED half of
    /// [`Self::wait_publishes_drained`] on a virtual clock, where no socket may
    /// exist.
    #[cfg(test)]
    pub(crate) fn hold_publish_for_test(&self) -> impl Drop + '_ {
        self.in_flight.count()
    }

    /// Records one commit-shaped observation, for a test that needs the settle
    /// window to have something to measure from without driving a real commit
    /// through MLS.
    #[cfg(test)]
    pub(crate) fn note_commit_activity_for_test(&self) {
        self.note_commit_activity();
    }

    /// How many relay calls are between SEND and OK right now.
    ///
    /// Presence-only (a count). The authoritative Rule-13 read taken by the
    /// pause immediately before `client.disconnect()`.
    #[must_use]
    pub fn in_flight_publishes(&self) -> usize {
        self.in_flight.now()
    }

    /// How many drive and NIP-77 passes are under way right now, local work
    /// included. Presence-only (a count).
    #[cfg(any(test, feature = "test-utils"))]
    #[must_use]
    pub fn passes_under_way(&self) -> usize {
        self.passes.now()
    }

    /// Forgets the commit activity observed so far, so the settle after a burst
    /// is measured from that burst's own traffic.
    ///
    /// Called at burst open, and NOWHERE else. Without it, the settle after a
    /// quiet burst would be measured from a commit the previous burst already
    /// settled — holding the radio open for nothing.
    ///
    /// Being the sole caller is also what defines the window for a teardown NO
    /// burst preceded: nothing reset the stamp, so that settle spans the
    /// foreground session's traffic back to its last re-anchor, and returns at
    /// once when there was none.
    pub fn reset_commit_activity(&self) {
        *self
            .commit_activity
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = CommitActivity::default();
    }

    /// Records one commit-shaped observation at the current instant.
    fn note_commit_activity(&self) {
        let mut activity = self
            .commit_activity
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        activity.count = activity.count.saturating_add(1);
        activity.last_at = Some(Instant::now());
    }

    /// When commit activity was last seen since the reset, or `None` if there
    /// has been none.
    ///
    /// `None` is what makes a settle pay zero.
    #[must_use]
    pub fn last_commit_activity_at(&self) -> Option<Instant> {
        self.commit_activity
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .last_at
    }

    /// How many commit-shaped observations have been made since the reset
    /// (presence-only).
    #[must_use]
    pub fn commit_activity_count(&self) -> u64 {
        self.commit_activity
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .count
    }

    /// Whether every cursor-anchor generation — group and inbox alike — has
    /// spent its advance.
    ///
    /// Presence-only. Read as "advance burned", never "EOSE seen": after
    /// [`Self::note_delivery_gap`] a suppressed generation answers `true`,
    /// because from the cursor's point of view the two are one fact — this
    /// generation will not advance, and the next REQ's floor is the untouched
    /// persisted cursor.
    #[must_use]
    pub fn all_advances_consumed(&self) -> bool {
        self.anchors.all_consumed() && self.inbox_anchor.is_consumed()
    }

    /// Records that one REQ endpoint delivered something.
    ///
    /// Called for an event or an `EOSE` on a subscription the router resolved,
    /// on the LOCAL clock and independent of any ingest verdict: the question is
    /// "is this REQ still carrying traffic", which a rejected event answers just
    /// as well as an applied one. The event's own `created_at` plays no part —
    /// it is remote-chosen, and would let one backdated event mint permanent
    /// silence or one future-dated one mask a real blackout.
    pub fn note_delivery(&self, key: &RepairKey) {
        self.delivery.note(key, crate::util::unix_now_secs());
    }

    /// When this REQ endpoint last delivered anything (seconds), or `None` if it
    /// has no open window.
    ///
    /// The delivery half of the health tick: a relay that keeps the socket open
    /// but silently deleted our REQ is `Connected` and mute, and this is the only
    /// thing that can tell the difference (see [`super::repair`]).
    #[must_use]
    pub fn last_delivery_secs(&self, key: &RepairKey) -> Option<i64> {
        self.delivery.last(key)
    }

    /// Records one group event the worker has taken in.
    #[cfg(any(test, feature = "test-utils"))]
    pub(super) fn note_taken_in_for_test(&self, id: nostr::prelude::EventId) {
        self.taken_in
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(id);
    }

    /// The group events the worker has taken in, held or ingested, in the
    /// order they arrived — before any ordering of a held batch.
    #[cfg(any(test, feature = "test-utils"))]
    #[must_use]
    pub fn group_events_taken_in_for_test(&self) -> Vec<nostr::prelude::EventId> {
        self.taken_in
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Resolves once `done` holds, read now and again each time an endpoint
    /// settles — after its `EOSE` or `CLOSED` was taken in and anchored.
    /// Unbounded: the caller bounds it.
    #[cfg(any(test, feature = "test-utils"))]
    pub async fn settles_until_for_test(&self, done: impl Fn() -> bool) {
        loop {
            let settled = self.eose_notify.notified();
            tokio::pin!(settled);
            settled.as_mut().enable();
            if done() {
                return;
            }
            settled.await;
        }
    }

    /// Whether some endpoint of `relay` has settled in its current generation.
    #[cfg(any(test, feature = "test-utils"))]
    #[must_use]
    pub fn endpoint_settled_for_test(&self, relay: &RelayUrl) -> bool {
        self.settled_endpoints
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .any(|key| key.relay_url == *relay)
    }

    /// Drops every relay's silence window for one subscription — its REQ was
    /// closed, so nothing is owed on it any more.
    pub fn forget_delivery_for_sub(&self, sub_id: &SubscriptionId) {
        self.delivery.forget_sub(sub_id);
        self.eose_coverage.forget_sub(sub_id);
    }

    /// Emits a bare status signal on the bus (e.g. to surface a recovered worker
    /// panic rather than silently swallow it).
    pub fn emit_status(&self, reason: SyncStatusReason) {
        self.bus.send(LiveSyncEvent::Status { reason });
    }
}

/// What the session alone asks of its processor, handed to a test that plays
/// the session ([`EngineProcessor::for_test`]).
/// Now, in seconds since the Unix epoch, on the device's clock.
fn now_secs() -> i64 {
    i64::try_from(nostr::prelude::Timestamp::now().as_secs()).unwrap_or(i64::MAX)
}

/// When a stored fanout of a circle `advanced` names is next due, and what a
/// relay's refusal in the hold said of this device's clock.
fn drive_ended(
    rx: &mut Receive<'_>,
    host: &SessionHost,
    advanced: &[GroupId],
    now_ms: u64,
) -> (Option<u64>, Option<DeviceClockComplaint>) {
    let retry = advanced
        .iter()
        .filter_map(|group| {
            let read = rx.local(Some(group), |rt| {
                let due = rt.outbound_fanout_retry_delay_ms(group)?;
                Ok::<_, marmot_session::AccountError>((due, rt.outbound_fanouts_for_group(group)?))
            });
            let (due, rows) = read.ok()?;
            // MDK has a commit it still holds due every few seconds, and does
            // not know how long each relay is left alone: a drive before the
            // first send any of these waits for sends nothing
            // (T-REFUSED-REMAKE). Nothing behind that commit is sent first.
            let held = rows
                .iter()
                .position(|row| matches!(row.mls_state(), FanoutMlsState::Pending(_)));
            let wait = held.and_then(|held| {
                let owed = rows[..=held].iter();
                owed.filter(|row| row.outcome().outstanding_targets > 0)
                    .map(|row| host.routing().resend_wait_ms(row, now_ms))
                    .min()
            });
            due.map(|due| due.max(wait.unwrap_or(0)))
        })
        .min();
    (retry, host.gate().take_tally().clock)
}

#[cfg(any(test, feature = "test-utils"))]
pub struct SessionsPart<'a>(&'a EngineProcessor);

#[cfg(any(test, feature = "test-utils"))]
impl SessionsPart<'_> {
    /// How many foreground NIP-77 passes the drive task has begun waiting for
    /// its entry's replay, and how many it has since run or given up.
    #[must_use]
    pub fn negentropy_steps(&self) -> (usize, usize) {
        (
            self.0.negentropy_steps.0.load(Ordering::SeqCst),
            self.0.negentropy_steps.1.load(Ordering::SeqCst),
        )
    }

    /// Waits, at most `bound`, until no foreground entry is owed its NIP-77
    /// pass and none is under way — run, cut or refused — and answers
    /// whether that came to hold.
    pub async fn entry_pass_ended(&self, bound: Duration) -> bool {
        let processor = self.0;
        let ended = || {
            !processor.negentropy_owed.load(Ordering::SeqCst)
                && !processor.entry_pass_turn.0.load(Ordering::SeqCst)
        };
        let deadline = Instant::now() + bound;
        loop {
            let notified = processor.entry_pass_turn.1.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if ended() {
                return true;
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                return ended();
            }
        }
    }

    /// Waits, at most `bound`, until the drive task has ended `count` drives
    /// in all, and answers whether it had.
    pub async fn drives_ended(&self, count: u64, bound: Duration) -> bool {
        let processor = self.0;
        let ended = || processor.drives_ended.0.load(Ordering::SeqCst) >= count;
        let deadline = Instant::now() + bound;
        loop {
            let notified = processor.drives_ended.1.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if ended() {
                return true;
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                return ended();
            }
        }
    }

    /// As the tail of a session's start.
    pub fn note_launched(&self) {
        self.0.note_launched();
    }

    /// As a claim taken for a session that is only started.
    #[must_use]
    pub fn prove_foreground(&self) -> bool {
        self.0.prove_foreground(self.0.departures())
    }

    /// As a pause or a stop.
    pub fn leave_foreground(&self) {
        self.0.leave_foreground();
    }

    /// As a burst's open (`true`) or a foreground open (`false`).
    pub fn set_background_burst(&self, background: bool) {
        self.0.set_background_burst(background);
    }

    /// As a burst's open that measured its budget (`Some`) or gave none.
    pub fn set_burst_budget(&self, budget_ms: Option<u64>) {
        self.0.set_burst_end(self.0.burst_end(budget_ms));
    }

    /// Whether the burst under way has a measured end.
    #[must_use]
    pub fn burst_is_bounded(&self) -> bool {
        self.0
            .burst_end
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }

    /// As the repair task, told the network is back.
    pub async fn network_back(&self) {
        self.0.network_back().await;
    }

    /// Whether a drive has been asked for and not yet taken up.
    #[must_use]
    pub fn drive_was_requested(&self) -> bool {
        futures::FutureExt::now_or_never(self.0.drive_requested()).is_some()
    }

    /// How long until the last drive's own timer fires
    /// ([`EngineProcessor::drive_due_again`]); `None` when it armed none.
    #[must_use]
    pub fn drive_due_in(&self) -> Option<Duration> {
        let at_ms = (*self
            .0
            .drive_due_at_ms
            .lock()
            .unwrap_or_else(PoisonError::into_inner))?;
        let now_ms = self.0.driver.as_ref()?.clock.now_ms();
        Some(Duration::from_millis(at_ms.saturating_sub(now_ms)))
    }

    /// As the session's drive task, asked.
    pub fn owe_come_back(&self) {
        self.0.owe_come_back();
    }

    pub async fn come_back_if_owed(self) {
        self.0.come_back_if_owed().await;
    }

    pub fn request_drive(&self) {
        self.0.request_drive();
    }

    /// As the session's drive task, run. By value, so the pass borrows the
    /// processor and not this handle.
    pub async fn drive_due(self) {
        self.0.drive_due().await;
    }

    /// As a burst's maintenance step, its sends permitted. By value, as
    /// [`Self::drive_due`] is.
    pub async fn burst_maintenance(self, epoch: u64) -> bool {
        self.0.burst_maintenance(true, epoch).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::circle::{CircleConfig, DirectoryTier, MemberKeyPackage};
    use crate::location::LocationMessage;
    use crate::nostr::mls::types::{EpochId, GroupEvent, MessageId};
    use crate::relay::cursor::STREAM_GROUP_445;
    use crate::relay::maintenance::build_kp_maintenance_events;
    use crate::relay::retick::plane_hold;
    use nostr::prelude::Keys;
    use tempfile::TempDir;

    /// A `(relay, sub)` key for the coverage tests.
    fn key(relay: &str, sub: &SubscriptionId) -> RepairKey {
        RepairKey {
            relay_url: RelayUrl::parse(relay).expect("a fixture relay url parses"),
            sub_id: sub.clone(),
        }
    }

    /// Both per-REQ tables are keyed by `(relay, subscription)`, and how many
    /// REQs a device holds is its relay-set size; so both render a BUCKET and
    /// neither renders a key (Rule 15).
    #[test]
    fn delivery_log_and_eose_coverage_debug_redacts_relay_and_sub_id() {
        let sub = SubscriptionId::new("s_group_0_SECRETSUB");
        let k = key("wss://secret-relay.example", &sub);

        let log = DeliveryLog::default();
        log.open(&k, 1_700_000_000);
        assert!(format!("{log:?}").contains("reqs: \"1\""));
        crate::assert_debug_redacted!(
            log,
            "DeliveryLog",
            &["secret-relay.example", "s_group_0_SECRETSUB", "1700000000"]
        );

        let coverage = EoseCoverage::default();
        let secret = [RelayUrl::parse("wss://secret-relay.example").expect("url")];
        coverage.expect(&sub, &secret, &secret);
        assert!(format!("{coverage:?}").contains("reqs: \"1\""));
        crate::assert_debug_redacted!(
            coverage,
            "EoseCoverage",
            &["secret-relay.example", "s_group_0_SECRETSUB"]
        );
    }

    #[test]
    fn one_relays_eose_does_not_cover_a_req_two_relays_accepted() {
        // The cursor-safety rule the anchor cannot state on its own: a bucket
        // REQ is one filter over SEVERAL relays and the circle has ONE
        // generation, so redeeming it on the first relay's EOSE advances the
        // cursor over whatever a slower co-bucketed relay had not yet replayed.
        let coverage = EoseCoverage::default();
        let sub = SubscriptionId::new("s_group_0");
        let both = [
            RelayUrl::parse("wss://fast.example").expect("url"),
            RelayUrl::parse("wss://slow.example").expect("url"),
        ];
        coverage.expect(&sub, &both, &both);

        assert!(
            !coverage.note(&key("wss://fast.example", &sub)),
            "the fast relay's EOSE vouches for its own window only"
        );
        assert!(
            coverage.note(&key("wss://slow.example", &sub)),
            "...and the advance is owed only once every relay that accepted the REQ \
             has finished"
        );
    }

    #[test]
    fn a_relay_that_refused_the_req_is_never_waited_on() {
        // The other direction: a dead relay in a two-relay bucket must not pin
        // the circle's cursor forever. `expect` is called a second time with the
        // ACCEPTED set, which narrows it — and must not discard an answer that
        // landed while the subscribe call was still returning.
        let coverage = EoseCoverage::default();
        let sub = SubscriptionId::new("s_group_0");
        let live = RelayUrl::parse("wss://live.example").expect("url");
        let issued = [
            live.clone(),
            RelayUrl::parse("wss://dead.example").expect("url"),
        ];
        coverage.expect(&sub, &issued, &issued);
        assert!(!coverage.note(&key("wss://live.example", &sub)));
        coverage.expect(&sub, &issued, &[live]);
        assert!(
            coverage.note(&key("wss://live.example", &sub)),
            "narrowing to the accepted set must resolve an EOSE the earlier, wider \
             expectation already recorded — dropping it would leave the cursor waiting \
             for a second EOSE the relay will never send"
        );
    }

    #[test]
    fn a_narrowing_onto_relays_that_have_all_answered_completes_the_req_once() {
        // The live relay's EOSE lands while the subscribe call is still
        // returning, against the wider expectation; no second EOSE follows.
        // The narrowing has to say the REQ is complete, or nothing redeems it.
        let coverage = EoseCoverage::default();
        let sub = SubscriptionId::new("s_group_0");
        let live = RelayUrl::parse("wss://live.example").expect("url");
        let issued = [
            live.clone(),
            RelayUrl::parse("wss://dead.example").expect("url"),
        ];
        assert!(!coverage.expect(&sub, &issued, &issued));
        assert!(!coverage.note(&key("wss://live.example", &sub)));
        assert!(
            coverage.expect(&sub, &issued, std::slice::from_ref(&live)),
            "a narrowing that leaves every relay still covering answered completes the REQ"
        );
        assert!(
            !coverage.expect(&sub, &issued, std::slice::from_ref(&live)),
            "a REQ already complete is not completed again"
        );

        // Narrowed before the answer: the worker's EOSE completes it, not the
        // narrowing.
        let coverage = EoseCoverage::default();
        assert!(!coverage.expect(&sub, &issued, &issued));
        assert!(!coverage.expect(&sub, &issued, std::slice::from_ref(&live)));
        assert!(coverage.note(&key("wss://live.example", &sub)));

        // Narrowed to nobody: no relay answered, so nothing is complete.
        let coverage = EoseCoverage::default();
        assert!(!coverage.expect(&sub, &issued, &issued));
        assert!(!coverage.expect(&sub, &issued, &[]));
    }

    #[test]
    fn a_previous_generations_eose_never_counts_towards_this_one() {
        // Every burst re-issues the SAME `(relay, sub_id)` pairs, so without the
        // per-endpoint reset the second burst would read the first burst's
        // answers as its own and advance before either relay had replayed
        // anything.
        let coverage = EoseCoverage::default();
        let sub = SubscriptionId::new("s_group_0");
        let both = [
            RelayUrl::parse("wss://fast.example").expect("url"),
            RelayUrl::parse("wss://slow.example").expect("url"),
        ];
        coverage.expect(&sub, &both, &both);
        assert!(!coverage.note(&key("wss://fast.example", &sub)));
        assert!(
            coverage.note(&key("wss://slow.example", &sub)),
            "precondition: the first generation is covered"
        );

        // The next burst re-issues both endpoints.
        coverage.reopen(&key("wss://fast.example", &sub));
        coverage.reopen(&key("wss://slow.example", &sub));
        coverage.expect(&sub, &both, &both);
        assert!(
            !coverage.note(&key("wss://fast.example", &sub)),
            "the new generation must be covered by its OWN answers: inheriting the \
             previous burst's would advance the cursor before the slow relay had \
             replayed a thing"
        );
        assert!(coverage.note(&key("wss://slow.example", &sub)));
    }

    #[test]
    fn a_single_relays_reissue_keeps_the_reqs_other_relays_owing() {
        // One relay of a bucket ends its REQ and is re-issued alone while
        // another is still replaying: the re-issued relay's answer must not
        // complete a coverage the other has not answered for.
        let coverage = EoseCoverage::default();
        let sub = SubscriptionId::new("s_group_0");
        let closed = RelayUrl::parse("wss://closed.example").expect("url");
        let both = [
            closed.clone(),
            RelayUrl::parse("wss://replaying.example").expect("url"),
        ];
        coverage.expect(&sub, &both, &both);
        coverage.reopen(&key("wss://closed.example", &sub));
        coverage.expect(
            &sub,
            std::slice::from_ref(&closed),
            std::slice::from_ref(&closed),
        );
        assert!(
            !coverage.note(&key("wss://closed.example", &sub)),
            "the re-issued relay's EOSE completed a coverage the replaying relay owes"
        );
        assert!(coverage.note(&key("wss://replaying.example", &sub)));
    }

    #[test]
    fn a_closed_subscription_leaves_no_coverage_state_behind() {
        // A leaked expectation is a permanent stall for whatever re-uses the id:
        // it would owe an EOSE from a relay that is no longer in the REQ.
        let coverage = EoseCoverage::default();
        let sub = SubscriptionId::new("s_group_0");
        let both = [
            RelayUrl::parse("wss://gone.example").expect("url"),
            RelayUrl::parse("wss://relay.example").expect("url"),
        ];
        coverage.expect(&sub, &both, &both);
        coverage.forget_sub(&sub);
        assert!(
            coverage.note(&key("wss://relay.example", &sub)),
            "an unsubscribed REQ owes nothing at all"
        );
    }

    #[test]
    fn per_circle_cursor_stream_keys_are_distinct_and_group_scoped() {
        let a = group_cursor_stream("aa00");
        let b = group_cursor_stream("bb11");
        assert_ne!(a, b, "each circle gets its own group cursor");
        assert!(a.starts_with(STREAM_GROUP_445));
        assert_ne!(a, crate::relay::cursor::STREAM_INBOX_1059);
    }

    // ── Member-directory wiring (picker plan §5.5) ───────────────────────────
    //
    // `process_group_event` is one of the two production write sites the M11
    // migration to live sync as the default receive plane actually exercises
    // (`docs/MEMBER_PICKER_PLAN.md` §5.5) — unlike the poll path
    // (`CircleManager::decrypt_location`), which in production almost never
    // fires now. These tests drive the REAL wiring: a real MLS circle, a real
    // inbound commit or location message, fed through this module's own
    // `process_group_event`, read back from the real SQLCipher directory table
    // via the public accessor — never a mock of
    // `reconcile_member_directory_best_effort`.

    /// A read time comfortably fixed, far in the past relative to any real wall
    /// clock a test run can hold — see `circle::manager::tests::DIR_NOW` for the
    /// same idiom. `ranked_directory_members` purges only rows with a finite
    /// `purge_after`, and every row this suite writes is a live co-membership
    /// (`DIRECTORY_PURGE_NEVER`), so the exact value only needs to be a stable
    /// constant, never a race against the setup helpers' own real-clock writes.
    const DIR_READ_AT: i64 = 20_000 * 86_400;

    async fn make_kp_event(manager: &CircleManager, keys: &Keys, relays: &[String]) -> Event {
        build_kp_maintenance_events(manager.host(), keys, relays, None, None)
            .await
            .expect("build key package event")
            .event
    }

    /// A freshly generated identity's `KeyPackage`, ready to be added to a
    /// circle. The throwaway session behind it is dropped after minting.
    async fn make_member_with_relays(relays: Vec<String>) -> MemberKeyPackage {
        let dir = TempDir::new().unwrap();
        let keys = Keys::generate();
        let member = CircleManager::new_unencrypted(dir.path(), &keys).unwrap();
        let event = make_kp_event(&member, &keys, &relays).await;
        MemberKeyPackage {
            key_package_event: event,
            inbox_relays: relays,
            nip65_relays: vec![],
            nip65_write_relays: vec![],
        }
    }

    /// A real two-party MLS circle (Alice admin, Bob member), converged: Alice
    /// creates and confirms, Bob holds and accepts the engine-produced welcome.
    /// `bob` is an `Arc` because [`EngineProcessor::new`] needs one.
    struct AliceBob {
        alice: CircleManager,
        _alice_dir: TempDir,
        alice_keys: Keys,
        bob: Arc<CircleManager>,
        _bob_dir: TempDir,
        mls_group_id: GroupId,
        nostr_group_id: [u8; 32],
        relays: Vec<String>,
    }

    async fn setup_alice_bob() -> AliceBob {
        let relays = vec!["wss://relay.test.com".to_string()];

        let alice_dir = TempDir::new().unwrap();
        let alice_keys = Keys::generate();
        let alice = CircleManager::new_unencrypted(alice_dir.path(), &alice_keys).unwrap();

        let bob_dir = TempDir::new().unwrap();
        let bob_keys = Keys::generate();
        let bob = CircleManager::new_unencrypted(bob_dir.path(), &bob_keys).unwrap();

        let bob_kp_event = make_kp_event(&bob, &bob_keys, &relays).await;
        let bob_member = MemberKeyPackage {
            key_package_event: bob_kp_event,
            inbox_relays: relays.clone(),
            nip65_relays: vec![],
            nip65_write_relays: vec![],
        };

        let config = CircleConfig::new("Test Circle").with_relays(relays.clone());
        let creation = alice
            .create_circle(&alice_keys, vec![bob_member], &config)
            .await
            .expect("create two-party circle");

        let mls_group_id = creation.circle.mls_group_id.clone();
        let nostr_group_id = creation.circle.nostr_group_id;

        let welcome = creation.welcome_events.first().expect("one welcome");
        bob.process_gift_wrapped_invitation(&bob_keys, &welcome.event)
            .await
            .expect("bob holds welcome");
        bob.accept_invitation(&welcome.event.id)
            .await
            .expect("bob accepts welcome");

        AliceBob {
            alice,
            _alice_dir: alice_dir,
            alice_keys,
            bob: Arc::new(bob),
            _bob_dir: bob_dir,
            mls_group_id,
            nostr_group_id,
            relays,
        }
    }

    /// What an endpoint sends is held as stored replay only while its REQ is
    /// open and it has neither answered nor been released; issuing its REQ
    /// again makes what it sends stored replay once more.
    #[tokio::test]
    async fn an_endpoint_is_held_from_its_reqs_issue_until_it_answers_or_is_released() {
        let dir = TempDir::new().unwrap();
        let circle =
            Arc::new(CircleManager::new_unencrypted(dir.path(), &Keys::generate()).unwrap());
        let processor = EngineProcessor::new(circle, EventBus::new());
        let key = RepairKey {
            relay_url: RelayUrl::parse("wss://relay.example").unwrap(),
            sub_id: SubscriptionId::new("s_held"),
        };
        assert!(
            !processor.in_stored_replay(&key),
            "an endpoint with no REQ open is not held"
        );
        processor.open_delivery_window(&key, 1_000);
        assert!(
            processor.in_stored_replay(&key),
            "an open REQ's replay is held"
        );
        let _ = processor.release_from_coverage(&key);
        assert!(
            !processor.in_stored_replay(&key),
            "a released endpoint is held no longer: nothing it sends would ever be taken in"
        );
        processor.open_delivery_window(&key, 1_001);
        assert!(
            processor.in_stored_replay(&key),
            "a REQ issued again holds its replay again"
        );
        processor.note_endpoint_settled(&key);
        assert!(
            !processor.in_stored_replay(&key),
            "an endpoint that answered is not held"
        );
    }

    /// What the engine refused, kept no trace of, or buffered at an epoch the
    /// drain did not carry its group past holds the generation's anchor (Rule
    /// 12); what it applied, will retry itself, or handled for good does not;
    /// an `Ignored` answer holds nothing even with no trace kept, because no
    /// redelivery can change it; and a recovery control, which the runtime
    /// reports unpersisted and never takes, holds nothing either.
    #[test]
    fn only_what_the_engine_refused_lost_or_buffered_holds_the_anchor() {
        use cgka_traits::group_recovery::{
            AuthenticatedGroupRecovery, GroupRecoveryBody, GroupRecoveryMessage,
        };
        use cgka_traits::ingest::DeferralLineage;

        use crate::nostr::mls::types::{InboundResourceLimit, InputRejectionCategory, MemberId};
        use GroupProcessOutcome as O;

        let group = GroupId::new([0x5a; 32]);
        let refused = || IngestOutcome::ResourceRefused {
            group_id: group.clone(),
            resource: InboundResourceLimit::TransportDeferredCapacity,
        };
        let buffered = || IngestOutcome::Buffered {
            group_id: group.clone(),
            epoch: EpochId(3),
        };
        let deferred = || IngestOutcome::TransportDeferred {
            group_id: group.clone(),
            lineage: DeferralLineage::Uncontested,
        };
        let ignored = || IngestOutcome::Ignored {
            category: InputRejectionCategory::UnknownGroup,
        };
        let recovery = || IngestOutcome::GroupRecovery {
            recovery: Box::new(AuthenticatedGroupRecovery {
                sender: MemberId::new(vec![0x11; 32]),
                message: GroupRecoveryMessage {
                    group_id: group.clone(),
                    request_id: [0x22; 32],
                    expires_at: 0,
                    body: GroupRecoveryBody::Request {
                        device_key_hash: [0x33; 32],
                    },
                },
            }),
        };
        for (outcome, unpersisted, moved_past, verdict) in [
            (refused(), false, false, O::Refused),
            (refused(), true, false, O::Refused),
            (buffered(), false, false, O::Buffered),
            (buffered(), false, true, O::Applied),
            (buffered(), true, true, O::Refused),
            (IngestOutcome::Processed, true, false, O::Refused),
            (IngestOutcome::Processed, false, false, O::Applied),
            (deferred(), false, false, O::Deferred),
            (deferred(), true, false, O::Refused),
            (ignored(), true, false, O::Stale),
            (ignored(), false, false, O::Stale),
            (recovery(), true, false, O::Stale),
            (recovery(), false, false, O::Stale),
            (IngestOutcome::InboxSealed, false, false, O::Stale),
        ] {
            let got = ingest_verdict(&outcome, unpersisted, moved_past);
            assert_eq!(
                got, verdict,
                "the verdict for an engine answer (unpersisted: {unpersisted}, moved past: \
                 {moved_past})",
            );
            assert_eq!(
                got.holds_the_anchor(),
                matches!(verdict, O::Refused | O::Buffered),
                "whether {verdict:?} holds the anchor",
            );
        }
        for held in [O::Held, O::Unprocessable] {
            assert!(held.holds_the_anchor(), "{held:?} was never taken in");
        }
        for passes in [O::Deferred, O::RejectedBeforeAuth] {
            assert!(!passes.holds_the_anchor(), "{passes:?} holds nothing back");
        }
    }

    /// The mode a hold of `processor`'s is opened in when it asks for `asked`,
    /// read from the session's gate while the hold stands.
    async fn mode_of_a_hold(processor: &EngineProcessor, asked: DriveMode) -> Option<DriveMode> {
        let (_sending, rx, _owed) = processor.hold(asked).await.expect("a hold");
        let mode = processor.host().gate().mode();
        drop(rx);
        mode
    }

    /// Only the foreground's holds may make a commit: a hold of a session only
    /// started, of a background burst, or of a pause is opened as one that
    /// only finishes, whatever its caller asked for; and no hold is ever
    /// widened past what its caller asked. A hold that only finishes leaves
    /// a queued change queued (`nostr::mls::host`'s
    /// `a_queued_change_stays_queued_through_a_hold_that_may_not_send`).
    #[tokio::test]
    async fn a_hold_outside_the_foreground_makes_no_commit() {
        let dir = TempDir::new().unwrap();
        let circle =
            Arc::new(CircleManager::new_unencrypted(dir.path(), &Keys::generate()).unwrap());
        let processor = EngineProcessor::new(circle, EventBus::new());

        assert_eq!(processor.lifecycle(), Lifecycle::Launched, "premise");
        assert_eq!(
            mode_of_a_hold(&processor, DriveMode::Full).await,
            Some(DriveMode::FinishOnly),
            "a session only started made a hold that may commit"
        );
        processor.set_background_burst(true);
        assert_eq!(
            mode_of_a_hold(&processor, DriveMode::Full).await,
            Some(DriveMode::FinishOnly),
            "a background burst made a hold that may commit"
        );
        processor.leave_foreground();
        assert_eq!(
            mode_of_a_hold(&processor, DriveMode::Full).await,
            Some(DriveMode::FinishOnly),
            "a pause made a hold that may commit"
        );
        processor.set_background_burst(false);
        assert_eq!(
            mode_of_a_hold(&processor, DriveMode::Full).await,
            Some(DriveMode::Full),
            "control: the foreground's hold is the full one"
        );
        assert_eq!(
            mode_of_a_hold(&processor, DriveMode::FinishOnly).await,
            Some(DriveMode::FinishOnly),
            "a hold was widened past what its caller asked"
        );
    }

    /// A burst opened with a token is held to it in every hold: once the
    /// latch has moved past it the hold is cut, in the burst and in the pause
    /// after it. One opened with none is a hold no latch cuts (K1.4), and so
    /// is the foreground's.
    #[tokio::test]
    async fn every_hold_of_a_burst_is_held_to_the_token_it_was_opened_with() {
        let dir = TempDir::new().unwrap();
        let latch = Arc::new(crate::relay::runtime_transport::SendsLatch::default());
        let circle = Arc::new(
            CircleManager::new_with_relays_for_test(
                dir.path(),
                &Keys::generate(),
                Arc::new(crate::relay::RelayManager::new()),
                Arc::clone(&latch),
            )
            .unwrap(),
        );
        let processor = EngineProcessor::new(circle, EventBus::new());
        let cut = || async {
            let (_sending, rx, _owed) = processor.hold(DriveMode::Full).await.expect("a hold");
            let cut = processor.host().gate().cut_short();
            drop(rx);
            cut
        };

        processor.set_burst_token(Some(latch.epoch()));
        processor.set_background_burst(true);
        assert!(!cut().await, "the token stands");
        latch.end();
        assert!(cut().await, "in the burst");
        processor.leave_foreground();
        assert!(cut().await, "in the pause after it");

        // Its end is told a token read since, or none: neither replaces it.
        for paused in [false, true] {
            let opened = latch.epoch();
            processor.set_burst_token(Some(opened));
            processor.set_background_burst(true);
            if paused {
                processor.leave_foreground();
            }
            processor.leave_front(opened);
            assert!(!cut().await, "told the burst's own, {paused} paused");
            latch.end();
            processor.leave_front(latch.epoch());
            assert!(cut().await, "told another, {paused} paused");

            processor.set_burst_token(Some(latch.epoch()));
            processor.leave_front(u64::MAX);
            assert!(cut().await, "told none, {paused} paused");
            processor.leave_front(latch.epoch());
            assert!(cut().await, "told another after none, {paused} paused");
        }

        processor.set_burst_token(None);
        for burst in [true, false] {
            processor.set_background_burst(burst);
            assert!(!cut().await, "opened with no token");
        }
    }

    /// A mode source whose pass stands for `n` reads, and not after.
    struct StandsFor(AtomicUsize);

    impl ModeSource for StandsFor {
        fn mode(&self) -> DriveMode {
            DriveMode::FinishOnly
        }

        fn stands(&self) -> bool {
            self.0
                .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                .is_ok()
        }
    }

    /// Founds `n` circles of `circle`'s account alone, each under a routing
    /// id of its own.
    async fn found_circles(circle: &CircleManager, n: u8) -> Vec<GroupId> {
        use cgka_traits::app_components::{
            encode_nostr_routing_v1, AppComponentData, NostrRoutingV1,
            GROUP_MESSAGE_RETENTION_COMPONENT_ID, NOSTR_ROUTING_COMPONENT_ID,
        };
        use cgka_traits::engine::CreateGroupRequest;

        let mut founded = Vec::new();
        for i in 1..=n {
            let routing = NostrRoutingV1::new([i; 32], vec!["wss://relay.example".to_owned()])
                .expect("a routing component");
            let request = CreateGroupRequest {
                name: "circle".to_owned(),
                description: String::new(),
                members: Vec::new(),
                required_features: vec![],
                app_components: vec![
                    AppComponentData {
                        component_id: NOSTR_ROUTING_COMPONENT_ID,
                        data: encode_nostr_routing_v1(&routing).expect("encodes"),
                    },
                    AppComponentData {
                        component_id: GROUP_MESSAGE_RETENTION_COMPONENT_ID,
                        data: 228_u64.to_be_bytes().to_vec(),
                    },
                ],
                initial_admins: vec![],
            };
            let (group, _) = circle
                .host()
                .drive()
                .await
                .expect("a hold")
                .create_group(request)
                .await
                .unwrap_or_else(|_| panic!("the circle is founded"));
            founded.push(group);
        }
        founded
    }

    /// A drive reads, before each circle, whether the lifecycle it began in
    /// still stands, and begins no circle once it has ended or its deadline
    /// has come: a full hold's advance is what makes a queued change, so a
    /// foreground that ends between two circles leaves the second's queued.
    #[tokio::test]
    async fn a_drive_begins_no_circle_once_its_lifecycle_has_ended_or_its_deadline_has_come() {
        let dir = TempDir::new().unwrap();
        let circle =
            Arc::new(CircleManager::new_unencrypted(dir.path(), &Keys::generate()).unwrap());
        let processor = EngineProcessor::new(Arc::clone(&circle), EventBus::new());
        let founded = found_circles(&circle, 2).await;
        let clock = crate::relay::fanout::WallClock;

        let (_sending, mut rx, mut owed) =
            processor.hold(DriveMode::FinishOnly).await.expect("a hold");
        let standing = StandsFor(AtomicUsize::new(usize::MAX));
        let (mut advanced, ..) = processor
            .drive_circles(&mut rx, &standing, &clock, u64::MAX, false, &mut owed)
            .await;
        advanced.sort_by(|a, b| a.as_slice().cmp(b.as_slice()));
        let mut expected = founded;
        expected.sort_by(|a, b| a.as_slice().cmp(b.as_slice()));
        assert_eq!(
            advanced, expected,
            "control: a pass whose lifecycle stands advances every circle"
        );

        let ends_after_one = StandsFor(AtomicUsize::new(1));
        assert_eq!(
            processor
                .drive_circles(&mut rx, &ends_after_one, &clock, u64::MAX, false, &mut owed)
                .await
                .0
                .len(),
            1,
            "a circle was begun after the lifecycle the pass began in had ended"
        );

        assert!(
            processor
                .drive_circles(&mut rx, &standing, &clock, 0, false, &mut owed)
                .await
                .0
                .is_empty(),
            "a circle was begun past the pass's deadline"
        );
        drop(rx);
    }

    #[tokio::test]
    async fn a_real_inbound_add_commit_drained_through_process_group_event_writes_a_directory_row()
    {
        // The headline gap: nothing proved that `process_group_event`'s own
        // reconcile call — not a mock of it — turns a real inbound commit into
        // a real row. Isolated from every OTHER write site by construction:
        // Carol's pubkey never reaches Bob any other way in this test — not
        // through a welcome (Bob never processes Carol's), so her row can only
        // be explained by this call.
        let fx = Box::pin(setup_alice_bob()).await;
        let carol = make_member_with_relays(fx.relays.clone()).await;
        let carol_hex = carol.key_package_event.pubkey.to_hex();

        let before = fx
            .bob
            .ranked_directory_members(DIR_READ_AT)
            .expect("directory read");
        assert!(
            !before.iter().any(|e| e.pubkey_hex == carol_hex),
            "precondition: Carol is nobody to Bob yet"
        );

        let add = fx
            .alice
            .add_members_for_test(&fx.mls_group_id, &[carol])
            .await
            .expect("alice adds carol");

        let processor = EngineProcessor::new(Arc::clone(&fx.bob), EventBus::new());
        let outcome = processor
            .process_group_event(&add.0, &fx.nostr_group_id)
            .await;
        assert_eq!(
            outcome,
            GroupProcessOutcome::Applied,
            "sanity: the commit really applied — a failure here would make the \
             absence check below meaningless"
        );

        let after = fx
            .bob
            .ranked_directory_members(DIR_READ_AT)
            .expect("directory read");
        let carol_row = after.iter().find(|e| e.pubkey_hex == carol_hex).expect(
            "process_group_event must reconcile the directory after a real \
             inbound commit — deleting that call, or making it a no-op, must \
             fail this assertion",
        );
        assert_eq!(carol_row.tier, DirectoryTier::Current);
    }

    #[tokio::test]
    async fn a_batch_of_only_location_messages_triggers_no_reconcile_at_all() {
        // The performance-review counterpart to the test above: an ordinary
        // location update must never pay for a multi-circle roster walk. Pinned
        // at the ROW level rather than "the roster is unchanged", because
        // `sync_co_members`'s promotion is idempotent when co-membership itself
        // doesn't change (the UPSERT re-derives the SAME `last_shared_day` on a
        // no-op pass, storage_member_directory.rs:180) — a byte-diff taken right
        // after ordinary setup would pass even if a regression made this call
        // reconcile on every location. Forcing `last_shared_day` onto a fixed,
        // far-past day FIRST makes a spurious reconcile impossible to miss: a
        // real one always writes the REAL wall-clock day, which cannot equal the
        // constant below now or in the future.
        const FAR_PAST_DAY_SECS: i64 = 20_000 * 86_400; // 2024-10-04.

        let fx = Box::pin(setup_alice_bob()).await;
        let alice_hex = fx.alice_keys.public_key().to_hex();

        assert!(
            fx.bob
                .reconcile_member_directory(DirectoryReconcile::Rewrite, FAR_PAST_DAY_SECS)
                .await
                .expect("reconcile"),
            "precondition: bob's converged roster is readable"
        );
        let before = fx
            .bob
            .ranked_directory_members(DIR_READ_AT)
            .expect("directory read");
        let before_row = before
            .iter()
            .find(|e| e.pubkey_hex == alice_hex)
            .cloned()
            .expect("precondition: alice is bob's co-member");
        assert_eq!(
            before_row.last_shared_day,
            FAR_PAST_DAY_SECS / 86_400,
            "precondition: the forced stamp really landed"
        );

        let loc = LocationMessage::new(1.0, 2.0);
        let (event, ngid, _relays) = fx
            .alice
            .seal_location_for_test(&fx.mls_group_id, &loc)
            .await
            .expect("alice encrypts");

        let processor = EngineProcessor::new(Arc::clone(&fx.bob), EventBus::new());
        let outcome = processor.process_group_event(&event, &ngid).await;
        assert_eq!(
            outcome,
            GroupProcessOutcome::Applied,
            "sanity: the location really applied — a failure here would make \
             the row-unchanged assertion below meaningless"
        );

        let after = fx
            .bob
            .ranked_directory_members(DIR_READ_AT)
            .expect("directory read");
        let after_row = after
            .iter()
            .find(|e| e.pubkey_hex == alice_hex)
            .cloned()
            .expect("alice's row must still exist");
        assert_eq!(
            after_row, before_row,
            "a location-only batch must never touch the directory row — any \
             difference here (including a bumped last_shared_day) means a \
             reconcile ran where the plan says one must not"
        );
    }

    /// What `manager` takes in of `event` as a receive plane does: an ingest
    /// in a hold, then its groups' convergence advanced until the runtime owes
    /// them nothing more — every event of it. The waits are real time,
    /// bounded by the deadlines the engine reports: MDK holds a received
    /// commit until its pass closes, on a clock the circle manager's session
    /// does not let a test inject.
    async fn settled_batch(manager: &CircleManager, event: &Event) -> Vec<GroupEvent> {
        let host = manager.host();
        let state = manager.receive_state();
        let (mut rx, owed) = plane_hold(host, state, DriveMode::FinishOnly)
            .await
            .expect("a hold");
        let mut events = owed.events;
        let screened = ingest(
            &mut rx,
            host,
            state,
            &VerifiedEvent::from_local(event.clone()),
            TransportDeliveryPlane::Group,
            false,
        )
        .await
        .expect("engine ingest");
        let ScreenedIngest::Ingested(ingested) = screened else {
            panic!("a real commit for a live group must reach the engine");
        };
        fold_effects(&rx, host, &ingested.effects);
        let mut pending = groups_owing_service(&ingested);
        events.extend(ingested.effects.events);
        drop(rx);
        for _ in 0..MAX_CONVERGENCE_RETICKS {
            if pending.is_empty() {
                break;
            }
            let (mut rx, owed) = plane_hold(host, state, DriveMode::FinishOnly)
                .await
                .expect("a hold");
            events.extend(owed.events);
            let mut owing = Vec::new();
            for group in &pending {
                if let Ok(Ok(more)) = state
                    .advance(&mut rx, host, group, DEFERRED_PEEL_DRAIN_BUDGET)
                    .await
                {
                    fold_effects(&rx, host, &more);
                    owing.extend(groups_owing_advance(&more));
                    events.extend(more.events);
                }
            }
            let (next, wait) = next_receive_retick(&mut rx, host, &pending, owing);
            drop(rx);
            pending = next;
            if !pending.is_empty() {
                tokio::time::sleep(wait).await;
            }
        }
        events
    }

    #[tokio::test]
    async fn the_directory_verdict_merge_prefers_withdrawal_over_an_ordinary_update_either_order() {
        // §6.2/§5.5: both write sites fold a `DirectoryReconcile` across a
        // drain with `Option::max` over the strength-ordered enum
        // (`Rewrite < RewriteWithdrawing`), never reading a roster mid-drain.
        // This proves the merge itself is commutative and that a withdrawal
        // present ANYWHERE in the batch wins, using the exact function both
        // `process_group_event` and `catchup::ingest_one` call
        // (`CircleManager::directory_verdict_for_events`), fed a REAL event
        // batch from a genuine inbound commit mixed with a hand-built
        // `GroupStateInvalidated`.
        //
        // The invalidated event is necessarily hand-built rather than
        // engine-emitted: producing one for real needs a losing branch from two
        // concurrent publishers, which — per
        // `circle::manager::tests::a_withdrawn_add_is_deleted_rather_than_kept_as_a_recent_contact`
        // — is out of reach for a deterministic unit test and is covered
        // black-box by the F2 convergence gate
        // (`tests/live_sync_out_of_order_commit_e2e.rs`) instead. Its shape (a
        // real group id, a plausible epoch/reason) is exactly what the fold
        // switches on, so hand-building it exercises the same match arm a real
        // one would.
        let fx = Box::pin(setup_alice_bob()).await;
        let carol = make_member_with_relays(fx.relays.clone()).await;
        let add = fx
            .alice
            .add_members_for_test(&fx.mls_group_id, &[carol])
            .await
            .expect("alice adds carol");

        // Capture the REAL events the engine emits for a genuine ordinary
        // commit, taken in as both write sites take it in — an ingest in a
        // hold, then the advances that apply it once its convergence pass
        // closes.
        let before = fx.bob.group_epoch(&fx.mls_group_id).expect("epoch");
        let real_events = settled_batch(&fx.bob, &add.0).await;
        assert_eq!(
            fx.bob.group_epoch(&fx.mls_group_id).expect("epoch"),
            before + 1,
            "precondition: bob really applied the add"
        );
        let ordinary = fx.bob.directory_verdict_for_events(&real_events);
        assert_eq!(
            ordinary,
            Some(DirectoryReconcile::Rewrite),
            "precondition: this real batch alone implies an ordinary rewrite"
        );

        let invalidated = GroupEvent::GroupStateInvalidated {
            group_id: fx.mls_group_id.clone(),
            epoch: EpochId(1),
            invalidated_commit_id: MessageId::new(vec![1]),
            reason: cgka_traits::engine::GroupStateInvalidationReason::SupersededByBranchSelection,
        };
        let withdrawing = fx
            .bob
            .directory_verdict_for_events(std::slice::from_ref(&invalidated));
        assert_eq!(withdrawing, Some(DirectoryReconcile::RewriteWithdrawing));

        // The inter-stage merge processor.rs/catchup.rs perform, both orders.
        assert_eq!(
            ordinary.max(withdrawing),
            Some(DirectoryReconcile::RewriteWithdrawing)
        );
        assert_eq!(
            withdrawing.max(ordinary),
            Some(DirectoryReconcile::RewriteWithdrawing)
        );

        // The intra-batch fold, invalidation first and invalidation last.
        let mut front = vec![invalidated.clone()];
        front.extend(real_events.clone());
        assert_eq!(
            fx.bob.directory_verdict_for_events(&front),
            Some(DirectoryReconcile::RewriteWithdrawing),
            "a withdrawal ahead of the real update in the batch must still win"
        );

        let mut back = real_events;
        back.push(invalidated);
        assert_eq!(
            fx.bob.directory_verdict_for_events(&back),
            Some(DirectoryReconcile::RewriteWithdrawing),
            "and behind it — the fold must not be order-dependent"
        );
    }

    /// A clock the test moves.
    struct HandClock(std::sync::atomic::AtomicU64);

    impl FanoutClock for HandClock {
        fn now_ms(&self) -> u64 {
            self.0.load(Ordering::SeqCst)
        }
    }

    /// A processor of `circle` that drives on `clock`.
    fn driven(circle: Arc<CircleManager>, clock: Arc<HandClock>) -> EngineProcessor {
        EngineProcessor::with_driver(circle, EventBus::new(), LiveDriver { clock })
    }

    /// A pause that lands while a hold waits for the lock narrows that hold:
    /// the lifecycle is read once the lock is held, not before the wait.
    #[tokio::test]
    async fn a_hold_reads_the_lifecycle_once_it_holds_the_lock() {
        let dir = TempDir::new().unwrap();
        let circle =
            Arc::new(CircleManager::new_unencrypted(dir.path(), &Keys::generate()).unwrap());
        let processor = EngineProcessor::new(circle, EventBus::new());

        for (pause, expected) in [(false, DriveMode::Full), (true, DriveMode::FinishOnly)] {
            processor.set_background_burst(false);
            let reading = processor.host().reading().await.expect("a runtime");
            let mut hold = Box::pin(mode_of_a_hold(&processor, DriveMode::Full));
            assert!(
                futures::poll!(&mut hold).is_pending(),
                "premise: the hold waits for the lock"
            );
            if pause {
                processor.leave_foreground();
            }
            drop(reading);
            assert_eq!(
                hold.await,
                Some(expected),
                "a hold the foreground ended under, while it waited for the lock (paused: {pause})"
            );
        }
    }

    /// A drive whose lifecycle ends while it waits for the lock takes no hold
    /// at all, in the foreground or in a burst: it ends having written
    /// nothing of a pass.
    #[tokio::test]
    async fn a_drive_whose_lifecycle_ends_while_it_waits_for_the_lock_takes_no_hold() {
        const UNTOUCHED: Option<u64> = Some(7);
        let dir = TempDir::new().unwrap();
        let circle =
            Arc::new(CircleManager::new_unencrypted(dir.path(), &Keys::generate()).unwrap());
        let processor = driven(circle, Arc::new(HandClock(1_000.into())));

        // The foreground's own pass is not run here: it ends with the
        // maintenance pass. A burst's is the control.
        for (burst, pause) in [(false, true), (true, true), (true, false)] {
            processor.set_background_burst(burst);
            *processor
                .drive_retry_after_ms
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = UNTOUCHED;
            let reading = processor.host().reading().await.expect("a runtime");
            let mut drive = Box::pin(processor.drive_due());
            assert!(
                futures::poll!(&mut drive).is_pending(),
                "premise: the drive waits for the lock"
            );
            if pause {
                processor.leave_foreground();
            }
            drop(reading);
            drive.await;
            assert_eq!(
                processor.drive_retry_after_ms() == UNTOUCHED,
                pause,
                "whether the drive's pass ran (burst: {burst}, paused while waiting: {pause})"
            );
        }
    }

    /// A hint that has fallen due wakes the drive task once. The drive it
    /// wakes is refused its hold by a session waiting to be opened anew, and
    /// leaves no hint of its own: the timer then waits for the next drive
    /// that does, and once the session is opened anew a drive runs its pass.
    #[tokio::test(start_paused = true)]
    async fn a_hint_whose_drive_is_refused_its_hold_wakes_the_drive_task_once() {
        const UNTOUCHED: Option<u64> = Some(7);
        for burst in [false, true] {
            let dir = TempDir::new().unwrap();
            let circle =
                Arc::new(CircleManager::new_unencrypted(dir.path(), &Keys::generate()).unwrap());
            let processor = driven(Arc::clone(&circle), Arc::new(HandClock(1_000.into())));
            processor.set_background_burst(burst);
            circle.host().outrun_for_test();
            *processor
                .drive_retry_after_ms
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = UNTOUCHED;
            *processor
                .drive_due_at_ms
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = Some(1_000);

            // The drive task's loop with the timer its only wake, for an
            // hour of the runtime's paused clock.
            let drives = std::sync::atomic::AtomicUsize::new(0);
            let woken_by_the_timer = async {
                for _ in 0..8 {
                    processor.drive_due_again().await;
                    processor.drive_due().await;
                    drives.fetch_add(1, Ordering::SeqCst);
                }
            };
            let ended = tokio::time::timeout(Duration::from_hours(1), woken_by_the_timer).await;
            assert_eq!(
                (drives.load(Ordering::SeqCst), ended.is_err()),
                (1, true),
                "the drives one hint woke, and whether the timer then waited (burst: {burst})"
            );
            assert_eq!(
                processor.drive_retry_after_ms(),
                UNTOUCHED,
                "premise: the drive was refused its hold (burst: {burst})"
            );

            assert!(matches!(circle.host().reopen_if_outrun().await, Ok(true)));
            if burst {
                processor.drive_due().await;
                assert_ne!(
                    processor.drive_retry_after_ms(),
                    UNTOUCHED,
                    "a drive of the session opened anew ran no pass"
                );
            }
        }
    }

    /// Only a commit that reached a relay is commit activity: what a hold
    /// sent of a location, or of a commit no relay took, keeps a settle free.
    #[tokio::test]
    async fn only_a_commit_a_relay_took_is_commit_activity() {
        use cgka_traits::OutboundFanoutOutcome;

        let dir = TempDir::new().unwrap();
        let circle =
            Arc::new(CircleManager::new_unencrypted(dir.path(), &Keys::generate()).unwrap());
        let processor = EngineProcessor::new(circle, EventBus::new());
        let outcome = |mls_confirmation_required, mls_confirmed| OutboundFanoutOutcome {
            message_id: MessageId::new(vec![1; 32]),
            mls_confirmation_required,
            mls_confirmed,
            fanout_complete: false,
            accepted_targets: 1,
            failed_targets: 0,
            outstanding_targets: 1,
        };
        for (required, confirmed, counts) in [
            (false, false, false),
            (true, false, true),
            (false, true, true),
        ] {
            processor.reset_commit_activity();
            let effects = AccountDeviceEffects {
                fanout: vec![outcome(required, confirmed)],
                ..AccountDeviceEffects::default()
            };
            processor.note_commits(&effects);
            assert_eq!(processor.take_in(&effects, now_secs()).await, None);
            assert_eq!(
                processor.commit_activity_count(),
                u64::from(counts),
                "confirmation required: {required}, confirmed: {confirmed}"
            );
        }
    }

    /// A hold's commits are stamped before its in-flight count is dropped,
    /// so a settle that reads the session quiet in between has not missed
    /// them; what the hold owes is taken in only after.
    #[test]
    fn a_hold_stamps_its_commits_before_it_stops_counting_as_in_flight() {
        let source = include_str!("processor.rs");
        let production = &source[..source.find("#[cfg(test)]\nmod tests").expect("the tests")];
        let pieces: Vec<&str> = production.split("drop(sending);").collect();
        let mut holds = 0;
        for (before, after) in pieces.iter().zip(&pieces[1..]) {
            let after = after.trim_start();
            if [
                "let directory = self.take_in(",
                "let mut directory = self.take_in(",
                "directory = directory.max(self.take_in(",
            ]
            .iter()
            .any(|taking| after.starts_with(taking))
            {
                holds += 1;
                assert!(
                    before.trim_end().ends_with("self.note_commits(&owed);"),
                    "a hold takes in what it owes without stamping its commits first"
                );
            }
        }
        assert_eq!(holds, 5, "the holds that take in what they owe");
        let take_in = &production[production.find("async fn take_in(").expect("take_in")..];
        let take_in = &take_in[..take_in.find("\n    }\n").expect("its end")];
        assert!(
            !take_in.contains("note_commit"),
            "take_in stamps commits after the hold stopped counting"
        );
    }

    /// The message id of the send [`fail_a_send`] stores.
    const PLANTED: [u8; 32] = [0x5a; 32];

    /// Stores a send of `group` awaiting its relays — a commit, or with
    /// `commit` false a proposal — or the one stored, as one more attempt
    /// left it: the first relay may have been sent it and
    /// never answered, the second answered `rate-limited:`, the third was
    /// never reached — each due again an hour after `now_ms` on MDK's own
    /// schedule.
    async fn fail_a_send(circle: &CircleManager, group: &GroupId, now_ms: u64, commit: bool) {
        use cgka_traits::engine_state::PendingStateRef;
        use cgka_traits::storage::OutboundFanoutStorage as _;
        use cgka_traits::transport::{TransportEnvelope, TransportMessage};
        use cgka_traits::{
            OutboundFanout, Timestamp, TransportEndpoint, TransportEndpointFailure,
            TransportEndpointFailureKind, TransportEndpointRejectionCategory,
            TransportPublishRequest, TransportPublishTarget, TransportSource,
        };

        let routed_as = vec![0xa5; 32];
        let endpoints: Vec<TransportEndpoint> = (1..=3)
            .map(|n| TransportEndpoint(format!("wss://relay{n}.example")))
            .collect();
        let stored = circle
            .host()
            .store()
            .outbound_fanout(&MessageId::new(PLANTED.to_vec()))
            .unwrap_or_else(|_| panic!("the record is read"));
        let mut fanout = stored.unwrap_or_else(|| {
            OutboundFanout::stage(
                TransportPublishRequest {
                    account_id: crate::nostr::mls::types::MemberId::new(vec![7; 32]),
                    message: TransportMessage {
                        id: MessageId::new(PLANTED.to_vec()),
                        payload: vec![1, 2, 3],
                        timestamp: Timestamp(1),
                        causal_deps: Vec::new(),
                        source: TransportSource("nostr".to_owned()),
                        envelope: TransportEnvelope::GroupMessage {
                            transport_group_id: routed_as.clone(),
                        },
                    },
                    target: TransportPublishTarget::Group {
                        group_id: group.clone(),
                        transport_group_id: routed_as,
                        endpoints: endpoints.clone(),
                    },
                    required_acks: 1,
                },
                commit.then(|| PendingStateRef::new(9)),
                Some(group.clone()),
                now_ms,
            )
            .unwrap_or_else(|_| panic!("a record is staged"))
        });
        let failure = |endpoint: &TransportEndpoint, kind, rejection_category, pre_send| {
            TransportEndpointFailure {
                endpoint: endpoint.clone(),
                reason: String::new(),
                kind,
                rejection_category,
                size_class: None,
                required_pow_difficulty: None,
                pre_send,
            }
        };
        let later = now_ms + 60 * 60 * 1_000;
        for (index, failed) in [
            failure(
                &endpoints[0],
                TransportEndpointFailureKind::PossiblyExposed,
                None,
                false,
            ),
            failure(
                &endpoints[1],
                TransportEndpointFailureKind::RetryableUnavailable,
                Some(TransportEndpointRejectionCategory::RateLimited),
                false,
            ),
            failure(
                &endpoints[2],
                TransportEndpointFailureKind::RetryableUnavailable,
                None,
                true,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            assert!(fanout
                .mark_attempt_started_at(index, later)
                .unwrap_or(false));
            assert!(fanout
                .record_target_failure_at(index, failed, later)
                .unwrap_or(false));
        }
        let _hold = circle
            .host()
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        circle
            .host()
            .store()
            .put_outbound_fanout(&fanout)
            .unwrap_or_else(|_| panic!("the record is stored"));
    }

    /// When each target of the planted commit is next due, on MDK's own
    /// schedule: its last attempt, which a wake clears. `None` for a record
    /// that is gone.
    fn planted_attempts(circle: &CircleManager) -> Option<Vec<(Option<u64>, u32)>> {
        use cgka_traits::storage::OutboundFanoutStorage as _;
        use cgka_traits::FanoutTargetStatus;

        let fanout = circle
            .host()
            .store()
            .outbound_fanout(&MessageId::new(PLANTED.to_vec()))
            .unwrap_or_else(|_| panic!("the record is read"))?;
        assert_eq!(
            fanout.target_statuses(),
            [
                FanoutTargetStatus::PossiblyExposed,
                FanoutTargetStatus::PossiblyExposed,
                FanoutTargetStatus::RetryableUnavailable,
            ],
            "premise: one target possibly sent to, one rate-limited, one never reached"
        );
        Some(
            (0..3)
                .map(|index| {
                    (
                        fanout.target_last_attempt_at_ms(index),
                        fanout.target_attempt_count(index),
                    )
                })
                .collect(),
        )
    }

    /// The network's return makes every relay a pending commit still owes
    /// due at once — one it may have reached and one that answered
    /// `rate-limited:` as well as one it never reached — with their attempts
    /// counted as before, and asks for a drive; a second return within
    /// [`NETWORK_BACK_FLOOR_MS`] on the driver's clock wakes nothing, one at
    /// the floor does.
    #[tokio::test]
    async fn a_network_return_makes_every_relay_a_pending_commit_owes_due_at_once() {
        let dir = TempDir::new().unwrap();
        let circle =
            Arc::new(CircleManager::new_unencrypted(dir.path(), &Keys::generate()).unwrap());
        let clock = Arc::new(HandClock(1_000.into()));
        let processor = driven(Arc::clone(&circle), Arc::clone(&clock));
        let group = found_circles(&circle, 1).await.remove(0);
        processor.set_background_burst(false);
        let parts = processor.for_test();

        let now_ms = crate::relay::fanout::WallClock.now_ms();
        fail_a_send(&circle, &group, now_ms, true).await;
        let later = now_ms + 60 * 60 * 1_000;
        assert_eq!(
            planted_attempts(&circle),
            Some(vec![(Some(later), 1); 3]),
            "premise"
        );
        assert!(!parts.drive_was_requested(), "premise");

        parts.network_back().await;
        assert_eq!(
            planted_attempts(&circle),
            Some(vec![(None, 1); 3]),
            "a relay the commit still owes was left on its backoff"
        );
        assert!(parts.drive_was_requested(), "no drive was asked for");

        fail_a_send(&circle, &group, now_ms, true).await;
        clock
            .0
            .store(1_000 + NETWORK_BACK_FLOOR_MS - 1, Ordering::SeqCst);
        parts.network_back().await;
        assert_eq!(
            planted_attempts(&circle),
            Some(vec![(Some(later), 2); 3]),
            "a return inside the floor woke the relays again"
        );
        assert!(
            !parts.drive_was_requested(),
            "a return inside the floor drove"
        );

        clock
            .0
            .store(1_000 + NETWORK_BACK_FLOOR_MS, Ordering::SeqCst);
        parts.network_back().await;
        assert_eq!(
            planted_attempts(&circle),
            Some(vec![(None, 2); 3]),
            "a return at the floor woke nothing, or forgot the attempts made"
        );
        assert!(parts.drive_was_requested());
    }

    /// Only a lifecycle that drives on a timer is woken by the network's
    /// return: a session only started, or paused, leaves every relay on
    /// MDK's schedule and asks for no drive.
    #[tokio::test]
    async fn a_network_return_outside_the_foreground_and_a_burst_wakes_nothing() {
        let dir = TempDir::new().unwrap();
        let circle =
            Arc::new(CircleManager::new_unencrypted(dir.path(), &Keys::generate()).unwrap());
        let processor = driven(Arc::clone(&circle), Arc::new(HandClock(1_000.into())));
        let group = found_circles(&circle, 1).await.remove(0);
        let parts = processor.for_test();
        let now_ms = crate::relay::fanout::WallClock.now_ms();
        fail_a_send(&circle, &group, now_ms, true).await;
        let owed = planted_attempts(&circle);

        assert_eq!(processor.lifecycle(), Lifecycle::Launched, "premise");
        parts.network_back().await;
        processor.leave_foreground();
        parts.network_back().await;
        assert_eq!(planted_attempts(&circle), owed, "a relay was woken");
        assert!(!parts.drive_was_requested(), "a drive was asked for");

        processor.set_background_burst(true);
        parts.network_back().await;
        assert_eq!(
            planted_attempts(&circle),
            Some(vec![(None, 1); 3]),
            "control: a burst's return wakes them"
        );
    }

    /// What a previous process left owed is woken by this one's first network
    /// return: the session opened over the store lists every stored fanout
    /// for the wake. A proposal: the planted commit is none the engine holds,
    /// and the open settles a row such as that.
    #[tokio::test]
    async fn a_network_return_wakes_what_a_previous_process_left_owed() {
        let dir = TempDir::new().unwrap();
        let keys = Keys::generate();
        let now_ms = crate::relay::fanout::WallClock.now_ms();
        {
            let circle = CircleManager::new_unencrypted(dir.path(), &keys).unwrap();
            let group = found_circles(&circle, 1).await.remove(0);
            fail_a_send(&circle, &group, now_ms, false).await;
        }
        let circle = Arc::new(CircleManager::new_unencrypted(dir.path(), &keys).unwrap());
        let processor = driven(Arc::clone(&circle), Arc::new(HandClock(1_000.into())));
        let later = now_ms + 60 * 60 * 1_000;
        assert_eq!(
            planted_attempts(&circle),
            Some(vec![(Some(later), 1); 3]),
            "premise: the record outlived its process"
        );
        processor.set_background_burst(false);
        processor.for_test().network_back().await;
        assert_eq!(planted_attempts(&circle), Some(vec![(None, 1); 3]));
    }

    /// A live ingest the engine refuses for want of room holds the
    /// generation's advance below itself, so the relay is asked for it
    /// again (Security Rule 12). Each undecryptable event is kept by the
    /// engine for a later epoch until the circle's store for them is full.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_refused_live_ingest_holds_the_cursor_below_itself() {
        use base64::Engine as _;
        use cgka_engine::message_processor::MAX_PEEL_DEFERRED_BYTES_PER_GROUP;
        use nostr::prelude::{EventBuilder, FinalizeEvent as _, Kind, Tag, Timestamp};
        use rand::RngCore as _;

        // Large, so the circle's byte cap is reached in few events.
        const PAYLOAD: usize = 1 << 20;
        let undecryptable = |hex: &str, at: i64| {
            let mut bytes = vec![0u8; PAYLOAD];
            rand::rngs::OsRng.fill_bytes(&mut bytes);
            EventBuilder::new(
                Kind::Custom(445),
                base64::engine::general_purpose::STANDARD.encode(bytes),
            )
            .tags(vec![Tag::custom("h", [hex.to_string()])])
            .custom_created_at(Timestamp::from(u64::try_from(at).unwrap()))
            .finalize(&Keys::generate())
            .unwrap()
        };
        let dir = TempDir::new().unwrap();
        let circle =
            Arc::new(CircleManager::new_unencrypted(dir.path(), &Keys::generate()).unwrap());
        let processor = EngineProcessor::new(Arc::clone(&circle), EventBus::new());
        found_circles(&circle, 1).await;
        let hex = hex::encode([1u8; 32]);
        let now = now_secs();
        let host = circle.host();
        let state = circle.receive_state();
        let mut deferred = 0usize;
        loop {
            let (mut rx, _owed) = plane_hold(host, state, DriveMode::FinishOnly)
                .await
                .expect("a hold");
            let screened = ingest(
                &mut rx,
                host,
                state,
                &VerifiedEvent::from_local(undecryptable(&hex, now)),
                TransportDeliveryPlane::Group,
                false,
            )
            .await
            .unwrap_or_else(|_| panic!("the engine answers"));
            drop(rx);
            let ScreenedIngest::Ingested(ingested) = screened else {
                panic!("screened out");
            };
            match ingested.outcome {
                IngestOutcome::TransportDeferred { .. } => deferred += 1,
                IngestOutcome::ResourceRefused { .. } => break,
                _ => panic!("neither kept nor refused"),
            }
            assert!(
                deferred <= MAX_PEEL_DEFERRED_BYTES_PER_GROUP / PAYLOAD,
                "the circle's store was never full"
            );
        }
        circle
            .advance_sync_cursor(&group_cursor_stream(&hex), (now - 7_200) * 1_000)
            .unwrap();
        processor.note_subscription_opened(&hex, now);
        let refused_secs = now - 3_600;
        assert_eq!(
            processor
                .process_group_event(&undecryptable(&hex, refused_secs), &[1u8; 32])
                .await,
            GroupProcessOutcome::Refused
        );
        assert!(processor.note_end_of_stored_events(&hex));
        assert_eq!(
            circle.read_sync_cursor(&group_cursor_stream(&hex)).unwrap(),
            Some(refused_secs * 1_000),
            "the generation advanced past what the engine refused"
        );
    }

    /// An event whose hold the lifecycle narrowed, while it waited for the
    /// lock, to one that only finishes tells the epoch-stall detector
    /// nothing, as no plane that only finishes does.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_event_whose_hold_a_pause_narrowed_feeds_no_stall() {
        use crate::nostr::mls::epoch_stall::EPOCH_STALL_BACKFILL_THRESHOLD;
        use base64::Engine as _;
        use nostr::prelude::{EventBuilder, FinalizeEvent as _, Kind, Tag, Timestamp};
        use rand::RngCore as _;

        let dir = TempDir::new().unwrap();
        let circle =
            Arc::new(CircleManager::new_unencrypted(dir.path(), &Keys::generate()).unwrap());
        let processor = EngineProcessor::new(Arc::clone(&circle), EventBus::new());
        found_circles(&circle, 1).await;
        let hex = hex::encode([1u8; 32]);
        let now = Timestamp::from(u64::try_from(now_secs()).unwrap());
        let undecryptable = || {
            let mut bytes = [0u8; 64];
            rand::rngs::OsRng.fill_bytes(&mut bytes);
            EventBuilder::new(
                Kind::Custom(445),
                base64::engine::general_purpose::STANDARD.encode(bytes),
            )
            .tags(vec![Tag::custom("h", [hex.clone()])])
            .custom_created_at(now)
            .finalize(&Keys::generate())
            .unwrap()
        };
        let arms = || circle.receive_state().stall_arms_for_test();

        processor.set_background_burst(false);
        for _ in 1..EPOCH_STALL_BACKFILL_THRESHOLD {
            processor
                .process_group_event(&undecryptable(), &[1u8; 32])
                .await;
        }
        assert_eq!(arms(), 0, "premise: one short of the threshold");

        let reading = processor.host().reading().await.expect("a runtime");
        let narrowed = undecryptable();
        let mut process = Box::pin(processor.process_group_event(&narrowed, &[1u8; 32]));
        assert!(
            futures::poll!(&mut process).is_pending(),
            "premise: the event's hold waits for the lock"
        );
        processor.leave_foreground();
        drop(reading);
        process.await;
        assert_eq!(arms(), 0, "an event read under a pause fed the detector");

        processor.set_background_burst(false);
        processor
            .process_group_event(&undecryptable(), &[1u8; 32])
            .await;
        assert_eq!(
            arms(),
            1,
            "control: the next driven event reaches the threshold"
        );
    }
}
