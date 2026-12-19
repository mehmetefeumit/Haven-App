//! Haven's transport for the MDK runtime.
//!
//! The adapter and the routing policy an `AccountDeviceRuntime` sends through,
//! the one bounded single-relay send under them, and the gate that says what
//! the hold in progress may put on the wire.
//!
//! This is where Security Rule 13 meets a socket. The runtime decides what a
//! commit's fate is from what this module reports for each relay, so one rule
//! holds above every other here: **an attempt that may have written a frame is
//! never reported as one that sent nothing** — neither `NotExposed` nor
//! `pre_send`. [`OneRelay::send`] orders its steps so that this is true when
//! its future is dropped half way, too.
//!
//! No client is built here and none is given a signer: sends go out on the
//! publish client this module is handed, which answers no NIP-42 challenge, and
//! an `auth-required:` resend goes through [`super::identity`] on a connection
//! of its own (Security Rule 16). Every event is held to `Event::verify()`
//! before it is written ([`Checked`]).
//!
//! Nothing here formats a relay URL, an id or anything a relay wrote: a relay's
//! `OK` text is read once, by [`read_ok`], and dropped there, and every reason
//! handed to MDK is one of this module's fixed strings (Security Rule 15).

use std::collections::{HashMap, HashSet};
use std::future::IntoFuture;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::Duration;

use async_trait::async_trait;
use cgka_traits::engine::SendIntent;
use cgka_traits::transport::{TransportEnvelope, TransportMessage};
use cgka_traits::{
    EventSizeClass, EventSizeLimits, FanoutTargetStatus, GroupId, MemberId, MessageId,
    MonotonicClock, OutboundFanout, OutboundFanoutStorage, OutboundIntentStorage,
    QueuedOutboundIntent, StorageResult, SystemWallClock, Timestamp, TransportAccountActivation,
    TransportAdapter, TransportAdapterError, TransportDelivery, TransportEndpoint,
    TransportEndpointAckKind, TransportEndpointFailure, TransportEndpointFailureKind,
    TransportEndpointReceipt, TransportEndpointRejectionCategory, TransportGroupSubscription,
    TransportGroupSync, TransportPublishFailure, TransportPublishReport, TransportPublishRequest,
    TransportPublishTarget, TransportReadBack, WallClock,
};
use futures::future::{join_all, FusedFuture};
use futures::FutureExt;
use marmot_session::{MissingInboxRouteCause, TransportRoutingError, TransportRoutingPolicy};
use nostr::message::MachineReadablePrefix;
use nostr::prelude::{Event, EventId, Kind, RelayUrl};
use nostr_sdk::prelude::{Client, Relay};
use storage_sqlite::SqliteAccountStorage;
use tokio::sync::watch;
use transport_nostr_peeler::NostrTransportEvent;

use super::clock_skew::{classify_clock_refusal, on_this_clock, DeviceClockComplaint};
use super::identity::{auth_send_ceiling, send_signed_once_authenticated, AuthSendOutcome};
use super::live_sync::repair::redial_delay;
use super::manager::{
    foreign_relay_dialable, fresh_publish_target, write_event, Written, AUTH_RETRY_ACK,
    CONNECTION_TIMEOUT, LOCATION_ACK_WINDOW,
};
use super::nip42::Nip42Signer;
use super::url_norm::may_dial;
use super::RELAY_EVENT_CAP;

// ── What a hold may send ─────────────────────────────────────────────────────

/// What a hold on the session may do with what it finds (Security Rule 13).
///
/// Mandatory wherever a hold is taken: there is no default, because the two
/// differ in exactly what must not happen while the operating system may end
/// the process at any moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriveMode {
    /// Everything: what the engine stages is sent, the user's queue is drained
    /// and Welcomes are delivered. For a caller that knows the app is in front
    /// of its user.
    Full,
    /// Finishes what was begun and begins nothing: for a caller the operating
    /// system may end at any moment — a background burst, a session nobody
    /// has claimed the foreground for.
    ///
    /// A location is sent. A commit or a proposal a relay has been sent before
    /// is sent again, the same bytes. A commit never sent is undone before any
    /// relay is asked, and a proposal or a Welcome never sent waits for a
    /// [`Full`](Self::Full) hold.
    FinishOnly,
}

const CLOSED: u8 = 0;
const FINISH_ONLY: u8 = 1;
const FULL: u8 = 2;

/// What the relays answered during one hold: fieldless facts only, so a typed
/// outcome can be built from it and no error string is ever inspected
/// (Security Rules 8 and 15).
// Independent facts, any of which may hold together; not a state.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CallTally {
    /// A relay acknowledged an event.
    pub accepted: bool,
    /// A relay answered `OK false` with a prefix that says it refused.
    pub refused: bool,
    /// A frame was written and no acknowledgement was read for it.
    pub unanswered: bool,
    /// An event was proven unsent: no connection, a relay asked too early, a
    /// target Haven does not dial.
    pub not_sent: bool,
    /// A location was past the instant a send of it could still end by.
    pub expired: bool,
    /// A Welcome was past the instant its recipient could still fetch it.
    pub welcome_expired: bool,
    /// The mode of the hold kept an event from being sent.
    pub gate_declined: bool,
    /// What a refusal said about this device's clock, where it can be about
    /// this clock.
    pub clock: Option<DeviceClockComplaint>,
}

/// One request's anonymous attempts of a location, counted until they end or
/// are dropped: the send's one authenticated resend waits for them all.
struct InFlight<'a>(&'a LocationSend);

impl<'a> InFlight<'a> {
    fn begin(send: &'a LocationSend) -> Self {
        send.in_flight.0.send_modify(|count| *count += 1);
        Self(send)
    }
}

impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        self.0.in_flight.0.send_modify(|count| *count -= 1);
    }
}

/// One location send in progress: what its relays share.
pub(crate) struct LocationSend {
    /// The circle's transport group id.
    circle: Vec<u8>,
    /// A relay acknowledged it: the half that says so, and the half each
    /// waiter reads through.
    accepted: (watch::Sender<bool>, watch::Receiver<bool>),
    /// How many of its anonymous attempts have not ended, likewise.
    in_flight: (watch::Sender<usize>, watch::Receiver<usize>),
    /// The one authenticated resend of it has been claimed.
    resent: AtomicBool,
}

/// What the hold in progress may put on the wire. One per session, shared by
/// the host, the adapter, the routing policy and [`OneRelay`].
///
/// It starts closed, and closed nothing is written to any relay: the host
/// opens it for each hold ([`set`](Self::set)) and closes it when the session
/// stops ([`close`](Self::close)).
pub struct PublishGate {
    state: AtomicU8,
    maintenance: AtomicBool,
    hold_replacement: AtomicBool,
    location: Mutex<Option<Arc<LocationSend>>>,
    /// Commits a `FinishOnly` hold found already sent, before the attempt in
    /// progress was marked on their record.
    resendable: Mutex<HashSet<MessageId>>,
    /// Commits known to remove a member that their record does not say so of.
    removals: Mutex<HashSet<MessageId>>,
    tally: Mutex<CallTally>,
}

impl PublishGate {
    /// A gate through which nothing passes yet.
    #[must_use]
    pub fn closed() -> Arc<Self> {
        Arc::new(Self {
            state: AtomicU8::new(CLOSED),
            maintenance: AtomicBool::new(false),
            hold_replacement: AtomicBool::new(false),
            location: Mutex::new(None),
            resendable: Mutex::new(HashSet::new()),
            removals: Mutex::new(HashSet::new()),
            tally: Mutex::new(CallTally::default()),
        })
    }

    /// Opens the gate for a hold in `mode`, and starts its tally.
    pub fn set(&self, mode: DriveMode) {
        self.begin(match mode {
            DriveMode::Full => FULL,
            DriveMode::FinishOnly => FINISH_ONLY,
        });
    }

    /// Closes the gate: the session has stopped, and nothing is written to a
    /// relay until a hold opens it again.
    pub fn close(&self) {
        self.begin(CLOSED);
    }

    fn begin(&self, state: u8) {
        self.state.store(state, Ordering::SeqCst);
        locked(&self.resendable).clear();
        *locked(&self.tally) = CallTally::default();
    }

    /// The mode of the hold in progress; `None` while the gate is closed.
    #[must_use]
    pub fn mode(&self) -> Option<DriveMode> {
        match self.state.load(Ordering::SeqCst) {
            FULL => Some(DriveMode::Full),
            FINISH_ONLY => Some(DriveMode::FinishOnly),
            _ => None,
        }
    }

    /// Lets a maintenance pass publish `KeyPackage`s until the permit is
    /// dropped. `None` unless the hold is [`DriveMode::Full`].
    /// `hold_replacement` is what [`hold_replacement`](Self::hold_replacement)
    /// answers meanwhile.
    #[must_use]
    pub fn open_for_pass(self: &Arc<Self>, hold_replacement: bool) -> Option<PassPermit> {
        (self.mode() == Some(DriveMode::Full)).then(|| {
            self.hold_replacement
                .store(hold_replacement, Ordering::SeqCst);
            self.maintenance.store(true, Ordering::SeqCst);
            PassPermit(Arc::clone(self))
        })
    }

    /// Whether a `KeyPackage` may be published now: only inside a maintenance
    /// pass of a [`DriveMode::Full`] hold.
    #[must_use]
    pub fn key_packages_may_publish(&self) -> bool {
        self.mode() == Some(DriveMode::Full) && self.maintenance.load(Ordering::SeqCst)
    }

    /// Whether the pass in progress asked for `KeyPackage` replacement to
    /// wait.
    #[must_use]
    pub fn hold_replacement(&self) -> bool {
        self.hold_replacement.load(Ordering::SeqCst)
    }

    /// Marks the location send about to be made for the circle whose
    /// transport group id is `circle`, until the permit is dropped: every
    /// relay of the circle is then asked for its own answer, and its relays
    /// share what the send's quorum and its one authenticated resend need.
    #[must_use]
    pub fn location_send(self: &Arc<Self>, circle: Vec<u8>) -> LocationPermit {
        *locked(&self.location) = Some(Arc::new(LocationSend {
            circle,
            accepted: watch::channel(false),
            in_flight: watch::channel(0),
            resent: AtomicBool::new(false),
        }));
        LocationPermit(Arc::clone(self))
    }

    /// The tally of the hold so far, which starts over.
    #[must_use]
    pub fn take_tally(&self) -> CallTally {
        std::mem::take(&mut *locked(&self.tally))
    }

    /// Records that `commit` removes a member, for a commit whose record
    /// cannot say so (one staged before records named the change they carry).
    pub fn mark_removal(&self, commit: MessageId) {
        locked(&self.removals).insert(commit);
    }

    /// Forgets [`mark_removal`](Self::mark_removal) for `commit`: it has been
    /// confirmed or undone.
    pub fn unmark_removal(&self, commit: &MessageId) {
        locked(&self.removals).remove(commit);
    }

    fn location_for(&self, circle: &[u8]) -> Option<Arc<LocationSend>> {
        locked(&self.location)
            .as_ref()
            .filter(|send| send.circle == circle)
            .cloned()
    }

    fn note(&self, fact: impl FnOnce(&mut CallTally)) {
        fact(&mut locked(&self.tally));
    }
}

/// A poisoned lock still holds what was last written to it, and every value
/// kept behind one here is replaced whole.
fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A maintenance pass's leave to publish `KeyPackage`s
/// ([`PublishGate::open_for_pass`]); dropping it ends the leave.
pub struct PassPermit(Arc<PublishGate>);

impl Drop for PassPermit {
    fn drop(&mut self) {
        self.0.maintenance.store(false, Ordering::SeqCst);
        self.0.hold_replacement.store(false, Ordering::SeqCst);
    }
}

/// The mark of one location send ([`PublishGate::location_send`]); dropping
/// it ends the mark.
pub struct LocationPermit(Arc<PublishGate>);

impl Drop for LocationPermit {
    fn drop(&mut self) {
        *locked(&self.0.location) = None;
    }
}

// ── One relay, one attempt ───────────────────────────────────────────────────

/// How long one attempt may take.
#[derive(Clone, Copy)]
pub(crate) struct Budget {
    /// The connect.
    pub dial: Duration,
    /// The write and the `OK`, together.
    pub answer: Duration,
    /// How long a location's other relays are waited for once one has
    /// acknowledged it.
    pub grace: Duration,
    /// Whether the relay's wait after a failure is kept: a commit, a proposal
    /// or a Welcome is sent again for days, a location once.
    pub paced: bool,
}

/// One attempt of a commit, a proposal, a Welcome or a `KeyPackage`: the
/// longest the session is held behind a silent relay.
pub(crate) const CHANGE_BUDGET: Budget = Budget {
    dial: CONNECTION_TIMEOUT,
    answer: Duration::from_secs(10),
    grace: Duration::ZERO,
    paced: true,
};

/// One attempt of a location, which the next fix supersedes in seconds.
pub(crate) const LOCATION_BUDGET: Budget = Budget {
    dial: CONNECTION_TIMEOUT,
    answer: LOCATION_ACK_WINDOW,
    grace: Duration::from_secs(1),
    paced: false,
};

/// Why nothing was written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unsent {
    /// Haven does not dial the target, or the bytes are not an event it sends
    /// there: no later attempt can differ.
    Barred,
    /// No connection inside the dial budget, or a dial that failed moments
    /// ago.
    Unreachable,
    /// Asked before the relay's wait after its last failure had passed.
    Early,
    /// The dial was given up: another relay had acknowledged the location.
    Abandoned,
    /// The mode of the hold: owed to a later one.
    Held,
    /// The mode of the hold, for an event no later hold sends.
    Declined,
    /// Past the instant a send of it could still be of use.
    Expired,
    /// A Welcome larger than Haven sends.
    TooLarge,
}

/// One relay's answer to one `EVENT`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Answer {
    /// `OK true`, or `OK false` with `duplicate:` — the relay holds it.
    Accepted {
        /// The relay said it held the event already.
        duplicate: bool,
    },
    /// `OK false` under a prefix that says the relay refused it.
    Refused {
        category: TransportEndpointRejectionCategory,
        clock: Option<DeviceClockComplaint>,
    },
    /// `OK false` under `error:`, an unknown prefix or none: the relay has
    /// not said it refused.
    Unclear { clock: Option<DeviceClockComplaint> },
    /// The frame may have been written, and no `OK` for it was read.
    Unanswered,
    /// The relay asked for authentication and the resend as the identity
    /// could not be made: it is still owed the event.
    Owed,
    /// No frame was written.
    NotSent(Unsent),
}

/// What one relay answered to one event, for a caller that needs no more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelayAnswer {
    /// The relay holds the event.
    Accepted,
    /// The relay refused it.
    Refused,
    /// The event may have reached the relay; nothing says it was taken.
    Unanswered,
    /// Nothing was written.
    NotSent,
}

/// One bounded send of one signed event to one relay.
#[async_trait]
pub trait SingleRelayPublish: Send + Sync {
    /// Sends `event` to `endpoint` at most once, anonymously, and waits for
    /// that relay's own answer no longer than one attempt takes.
    async fn publish_one(&self, endpoint: &TransportEndpoint, event: &Event) -> RelayAnswer;
}

/// An event held to `Event::verify()` — id and signature — which is the only
/// way to make one: what [`OneRelay`] writes to a relay (Security Rule 16).
#[derive(Clone, Copy)]
pub(crate) struct Checked<'a>(&'a Event);

impl<'a> Checked<'a> {
    pub(crate) fn of(event: &'a Event) -> Option<Self> {
        event.verify().is_ok().then_some(Self(event))
    }
}

/// A relay's wait after an unresolved call.
#[derive(Clone, Copy)]
enum Backoff {
    /// A frame was written and the relay did not acknowledge it.
    Ambiguous,
    /// The relay could not be reached and nothing was sent.
    Unreachable,
    /// The relay said to slow down.
    RateLimited,
}

const UNAVAILABLE_RETRY: Duration = Duration::from_secs(5);
const UNAVAILABLE_PROMPT_CALLS: u32 = 3;
const AMBIGUOUS_RETRY_BASE: Duration = Duration::from_secs(30);
const RATE_LIMITED_RETRY_BASE: Duration = Duration::from_mins(1);
const RATE_LIMITED_JITTER_DIVISOR: u32 = 4;
const RETRY_MAX: Duration = Duration::from_hours(1);

/// How long a relay is left alone after its `calls`-th unresolved call in a
/// row, the last of which ended as `backoff`. `seed` spreads a rate-limited
/// wait: devices a relay limited at one moment must not all return at one
/// moment.
fn retry_delay(backoff: Backoff, calls: u32, seed: u64) -> Duration {
    let doubling =
        |base: Duration, doublings: u32| base.saturating_mul(1 << doublings.min(7)).min(RETRY_MAX);
    match backoff {
        Backoff::Ambiguous => doubling(AMBIGUOUS_RETRY_BASE, calls.saturating_sub(1)),
        Backoff::Unreachable if calls <= UNAVAILABLE_PROMPT_CALLS => UNAVAILABLE_RETRY,
        Backoff::Unreachable => {
            doubling(AMBIGUOUS_RETRY_BASE, calls - UNAVAILABLE_PROMPT_CALLS - 1)
        }
        Backoff::RateLimited => {
            let wait = doubling(RATE_LIMITED_RETRY_BASE, calls.saturating_sub(1));
            let spread = (wait / RATE_LIMITED_JITTER_DIVISOR).as_millis() + 1;
            let jitter = u64::try_from(u128::from(seed) % spread).unwrap_or(0);
            wait.saturating_add(Duration::from_millis(jitter))
                .min(RETRY_MAX)
        }
    }
}

/// What [`OneRelay`] remembers of one relay; memory only, and no field of it
/// names the relay.
#[derive(Default)]
struct RelayState {
    /// One attempt at a time: two would each replace the relay object the
    /// other is writing to.
    turn: Arc<tokio::sync::Mutex<()>>,
    /// Unresolved paced calls in a row.
    calls: u32,
    /// The monotonic instant before which an event already tried here is not
    /// tried again.
    not_before: Option<Duration>,
    /// The events tried here since the relay last acknowledged one. An event's
    /// first call is outside the wait: a new change is not held behind an
    /// older one's schedule.
    tried: HashSet<EventId>,
    /// When a dial last failed.
    dial_failed: Option<Duration>,
}

/// The one bounded single-relay send, over the publish client.
///
/// **No `Debug`**: the client's own names every relay.
pub struct OneRelay {
    client: Client,
    signer: Option<Arc<Nip42Signer>>,
    gate: Arc<PublishGate>,
    wall: Arc<dyn WallClock>,
    uptime: Arc<dyn MonotonicClock>,
    relays: Mutex<HashMap<RelayUrl, RelayState>>,
}

/// Resolves `grace` after another relay acknowledged the location `send` is
/// for; never, for anything else.
async fn quorum_met(send: Option<&LocationSend>, grace: Duration) {
    let Some(send) = send else {
        return std::future::pending().await;
    };
    let mut accepted = send.accepted.1.clone();
    if accepted.wait_for(|accepted| *accepted).await.is_ok() {
        tokio::time::sleep(grace).await;
    }
}

impl OneRelay {
    fn new(
        client: Client,
        signer: Option<Arc<Nip42Signer>>,
        gate: Arc<PublishGate>,
        wall: Arc<dyn WallClock>,
        uptime: Arc<dyn MonotonicClock>,
    ) -> Self {
        Self {
            client,
            signer,
            gate,
            wall,
            uptime,
            relays: Mutex::new(HashMap::new()),
        }
    }

    /// One attempt: `event` is written to `endpoint` at most once, and never
    /// after this returns or is dropped.
    pub(crate) async fn send(
        &self,
        endpoint: &TransportEndpoint,
        event: Checked<'_>,
        budget: Budget,
        quorum: Option<&LocationSend>,
    ) -> Answer {
        let Some(url) = RelayUrl::parse(endpoint.as_str()).ok().filter(may_dial) else {
            return Answer::NotSent(Unsent::Barred);
        };
        let turn = Arc::clone(&locked(&self.relays).entry(url.clone()).or_default().turn);
        let _turn = turn.lock().await;
        if self.gate.mode().is_none() {
            return Answer::NotSent(Unsent::Held);
        }
        // Read once the relay is this send's: the wait for it may have taken
        // what the event had left.
        if self.outlives(event.0, budget.dial.saturating_add(budget.answer)) {
            return Answer::NotSent(Unsent::Expired);
        }
        if let Some(unsent) = self.too_soon(&url, event.0.id, budget) {
            return Answer::NotSent(unsent);
        }
        let answer = self.attempt(&url, event, budget, quorum).await;
        self.remember(&url, event.0.id, answer, budget.paced);
        answer
    }

    /// Whether a send of `event` begun now and taking `within` could still be
    /// on its way when its NIP-40 expiration passes, and the relays and every
    /// member drop it.
    fn outlives(&self, event: &Event, within: Duration) -> bool {
        event.tags.expiration().is_some_and(|expires| {
            let ends_by = self
                .wall
                .now_ms()
                .saturating_add(u64::try_from(within.as_millis()).unwrap_or(u64::MAX));
            ends_by >= expires.as_secs().saturating_mul(1_000)
        })
    }

    /// Whether `url` must be left alone for now.
    fn too_soon(&self, url: &RelayUrl, id: EventId, budget: Budget) -> Option<Unsent> {
        let now = self.uptime.elapsed();
        let (early, dial_failed) = locked(&self.relays).get(url).map(|state| {
            let waiting = state.not_before.is_some_and(|until| now < until);
            (waiting && state.tried.contains(&id), state.dial_failed)
        })?;
        if budget.paced {
            return early.then_some(Unsent::Early);
        }
        dial_failed
            .is_some_and(|failed| now < failed.saturating_add(redial_delay(0, 0)))
            .then_some(Unsent::Unreachable)
    }

    /// Keeps what `answer` says about when `url` may next be asked.
    // One update of one relay's state, under the lock from first read to last
    // write.
    #[allow(clippy::significant_drop_tightening)]
    fn remember(&self, url: &RelayUrl, id: EventId, answer: Answer, paced: bool) {
        let now = self.uptime.elapsed();
        let mut relays = locked(&self.relays);
        let state = relays.entry(url.clone()).or_default();
        let backoff = match answer {
            Answer::Accepted { .. } => {
                *state = RelayState {
                    turn: Arc::clone(&state.turn),
                    ..RelayState::default()
                };
                return;
            }
            Answer::NotSent(Unsent::Unreachable) => {
                state.dial_failed = Some(now);
                Backoff::Unreachable
            }
            Answer::Refused {
                category: TransportEndpointRejectionCategory::RateLimited,
                ..
            } => Backoff::RateLimited,
            // A refused event is sent again where a refusal must not end it
            // (a removal), and then no sooner than an unanswered one.
            Answer::Unanswered | Answer::Unclear { .. } | Answer::Owed | Answer::Refused { .. } => {
                Backoff::Ambiguous
            }
            // An attempt that was never begun says nothing about the relay.
            Answer::NotSent(_) => return,
        };
        if !paced {
            return;
        }
        state.calls = state.calls.saturating_add(1);
        state.tried.insert(id);
        let seed = u64::from_be_bytes(
            id.as_bytes()[..8]
                .try_into()
                .expect("an event id is 32 bytes"),
        );
        state.not_before = Some(now.saturating_add(retry_delay(backoff, state.calls, seed)));
    }

    /// The publish pool's relay object for `url`, connected.
    ///
    /// Which object that is, and when one is replaced, is the pool's one rule
    /// ([`fresh_publish_target`]): an object whose connection has ended is
    /// never dialled again, because what an earlier attempt left queued on it
    /// would leave on the new socket. Nothing of this attempt is on the
    /// object yet, so a dial that fails or is given up leaves it to the pool.
    async fn connected(
        &self,
        url: &RelayUrl,
        dial: Duration,
        mut met: &mut (impl FusedFuture<Output = ()> + Unpin),
    ) -> Result<Relay, Unsent> {
        let relay = fresh_publish_target(&self.client, url)
            .await
            .ok_or(Unsent::Unreachable)?;
        if relay.status().is_connected() {
            return Ok(relay);
        }
        let dialled = {
            let mut dial = relay.try_connect().timeout(dial).into_future().fuse();
            futures::select_biased! {
                dialled = dial => dialled.is_ok(),
                () = met => return Err(Unsent::Abandoned),
            }
        };
        if dialled && relay.status().is_connected() {
            Ok(relay)
        } else {
            Err(Unsent::Unreachable)
        }
    }

    async fn attempt(
        &self,
        url: &RelayUrl,
        event: Checked<'_>,
        budget: Budget,
        quorum: Option<&LocationSend>,
    ) -> Answer {
        let met = quorum_met(quorum, budget.grace).fuse();
        futures::pin_mut!(met);
        let relay = match self.connected(url, budget.dial, &mut met).await {
            Ok(relay) => relay,
            Err(unsent) => return Answer::NotSent(unsent),
        };
        // From here a frame may be on its way, so nothing answers `NotSent`:
        // `write_event` ends the object on every way out before the write is
        // confirmed, the attempt's future dropped included. An object that
        // stopped reading `Connected` since `connected` saw it is reported
        // `Unconfirmed` too, and is unanswered here: the safe side.
        let written = write_event(&relay, event.0, budget.answer).fuse();
        futures::pin_mut!(written);
        futures::select_biased! {
            written = written => match written {
                Written::Answered(accepted, message) => read_ok(accepted, &message),
                Written::Unconfirmed => Answer::Unanswered,
                // A socket that does not answer is not written to again.
                Written::Unanswered => {
                    relay.shutdown();
                    Answer::Unanswered
                }
            },
            // Written, the frame left and the socket is sound; not yet
            // written, `write_event` has ended the object.
            () = met => Answer::Unanswered,
        }
    }

    /// The same event once more as the identity, on a connection of its own,
    /// to a relay that answered `auth-required:`.
    async fn resend(&self, endpoint: &TransportEndpoint, event: Checked<'_>) -> Answer {
        let (Some(signer), Ok(url)) = (&self.signer, RelayUrl::parse(endpoint.as_str())) else {
            return Answer::Owed;
        };
        let turn = Arc::clone(&locked(&self.relays).entry(url.clone()).or_default().turn);
        let _turn = turn.lock().await;
        // The anonymous frame was refused; a resend that could outlive the
        // event is not made, and the event is owed to no one.
        if self.outlives(event.0, auth_send_ceiling(AUTH_RETRY_ACK)) {
            return Answer::Refused {
                category: TransportEndpointRejectionCategory::AuthRequired,
                clock: None,
            };
        }
        let answer = after_resend(
            send_signed_once_authenticated(Arc::clone(signer), &url, event.0, AUTH_RETRY_ACK).await,
        );
        self.remember(&url, event.0.id, answer, true);
        answer
    }
}

#[async_trait]
impl SingleRelayPublish for OneRelay {
    async fn publish_one(&self, endpoint: &TransportEndpoint, event: &Event) -> RelayAnswer {
        // Only a fanout sends these (Security Rule 13).
        if matches!(event.kind, Kind::MlsGroupMessage | Kind::GiftWrap) {
            return RelayAnswer::NotSent;
        }
        let Some(event) = Checked::of(event) else {
            return RelayAnswer::NotSent;
        };
        match self.send(endpoint, event, CHANGE_BUDGET, None).await {
            Answer::Accepted { .. } => RelayAnswer::Accepted,
            Answer::Refused { .. } => RelayAnswer::Refused,
            Answer::Unclear { .. } | Answer::Unanswered | Answer::Owed => RelayAnswer::Unanswered,
            Answer::NotSent(_) => RelayAnswer::NotSent,
        }
    }
}

// ── Classification ───────────────────────────────────────────────────────────

/// A relay's `OK` for the event: the only place relay text is read, and it
/// goes no further.
fn read_ok(accepted: bool, message: &str) -> Answer {
    let prefix = MachineReadablePrefix::parse(message);
    // A relay that already holds the event has acknowledged it, however it
    // spells that: this is how a lost `OK` is recovered by the next send.
    let duplicate = prefix == Some(MachineReadablePrefix::Duplicate);
    if accepted || duplicate {
        return Answer::Accepted { duplicate };
    }
    let clock = classify_clock_refusal(message);
    let category = match prefix {
        Some(MachineReadablePrefix::Invalid) if says_too_large(message) => {
            TransportEndpointRejectionCategory::TooLarge
        }
        Some(MachineReadablePrefix::Invalid) => TransportEndpointRejectionCategory::Invalid,
        Some(MachineReadablePrefix::Pow) => TransportEndpointRejectionCategory::Pow,
        Some(MachineReadablePrefix::Blocked) => TransportEndpointRejectionCategory::Blocked,
        Some(MachineReadablePrefix::RateLimited) => TransportEndpointRejectionCategory::RateLimited,
        Some(MachineReadablePrefix::Unsupported) => TransportEndpointRejectionCategory::Unsupported,
        Some(MachineReadablePrefix::AuthRequired) => {
            TransportEndpointRejectionCategory::AuthRequired
        }
        Some(MachineReadablePrefix::Restricted) => TransportEndpointRejectionCategory::Restricted,
        _ => return Answer::Unclear { clock },
    };
    Answer::Refused { category, clock }
}

/// strfry's size refusal, by its grammar; the count is not read.
fn says_too_large(message: &str) -> bool {
    message
        .strip_prefix("invalid: event too large: ")
        .is_some_and(|count| !count.is_empty() && count.bytes().all(|b| b.is_ascii_digit()))
}

/// What the authenticated resend made of a relay's `auth-required:`.
///
/// The anonymous frame was read and refused, so only the resend can have left
/// a copy: unanswered, it may have; refused or never authenticated, the
/// refusal stands; not made, the relay is still owed the event.
const fn after_resend(resent: AuthSendOutcome) -> Answer {
    match resent {
        AuthSendOutcome::Accepted => Answer::Accepted { duplicate: false },
        AuthSendOutcome::Refused | AuthSendOutcome::NotAuthenticated => Answer::Refused {
            category: TransportEndpointRejectionCategory::AuthRequired,
            clock: None,
        },
        AuthSendOutcome::Unanswered => Answer::Unanswered,
        AuthSendOutcome::NotSent => Answer::Owed,
    }
}

const REFUSED: &str = "refused";
const UNANSWERED: &str = "unanswered";
const NOT_SENT: &str = "not sent";
const HELD: &str = "held";
const EXPIRED: &str = "expired";
const NOT_RESENT: &str = "the authenticated resend was not made";
const NONE_ACCEPTED: &str = "no relay acknowledged the event";

/// What MDK is told `answer` was; `None` for an acknowledgement.
///
/// `NotExposed` and `pre_send` are claimed for [`Answer::NotSent`] and for
/// nothing else (Security Rule 13). `event_len` is the sent event's own size,
/// for a size refusal.
fn failure_of(
    endpoint: &TransportEndpoint,
    answer: Answer,
    event_len: usize,
) -> Option<TransportEndpointFailure> {
    use TransportEndpointFailureKind::{
        NotExposed, PossiblyExposed, RetryableUnavailable, TerminalRejected,
    };
    use TransportEndpointRejectionCategory::{RateLimited, TooLarge};
    let size = Some(EventSizeClass::of_bytes(event_len));
    let (kind, reason, category, size_class, pre_send) = match answer {
        Answer::Accepted { .. } => return None,
        Answer::Refused { category, .. } => (
            if category == RateLimited {
                RetryableUnavailable
            } else {
                TerminalRejected
            },
            REFUSED,
            Some(category),
            size.filter(|_| category == TooLarge),
            false,
        ),
        Answer::Unclear { .. } | Answer::Unanswered => {
            (PossiblyExposed, UNANSWERED, None, None, false)
        }
        Answer::Owed => (RetryableUnavailable, NOT_RESENT, None, None, false),
        Answer::NotSent(Unsent::Barred) => (NotExposed, NOT_SENT, None, None, false),
        Answer::NotSent(Unsent::Unreachable | Unsent::Early | Unsent::Abandoned) => {
            (RetryableUnavailable, NOT_SENT, None, None, true)
        }
        Answer::NotSent(Unsent::Held) => (RetryableUnavailable, HELD, None, None, true),
        Answer::NotSent(Unsent::Declined) => (NotExposed, HELD, None, None, false),
        Answer::NotSent(Unsent::Expired) => (NotExposed, EXPIRED, None, None, false),
        Answer::NotSent(Unsent::TooLarge) => (NotExposed, NOT_SENT, Some(TooLarge), size, false),
    };
    Some(TransportEndpointFailure {
        endpoint: endpoint.clone(),
        reason: reason.to_owned(),
        kind,
        rejection_category: category,
        size_class,
        required_pow_difficulty: None,
        pre_send,
    })
}

// ── The adapter ──────────────────────────────────────────────────────────────

/// The two reads the adapter makes of the session's store, through the host's
/// own handle on it.
pub(crate) trait FanoutRows: Send + Sync {
    /// The durable record of the fanout whose signed event is `id`.
    fn fanout(&self, id: &MessageId) -> StorageResult<Option<OutboundFanout>>;
    /// The changes queued for `group`.
    fn queued(&self, group: &GroupId) -> StorageResult<Vec<QueuedOutboundIntent>>;
}

impl FanoutRows for SqliteAccountStorage {
    fn fanout(&self, id: &MessageId) -> StorageResult<Option<OutboundFanout>> {
        self.outbound_fanout(id)
    }

    fn queued(&self, group: &GroupId) -> StorageResult<Vec<QueuedOutboundIntent>> {
        self.list_queued_outbound_intents(group)
    }
}

/// Whether a relay has been sent the commit `row` records, read BEFORE the
/// attempt in progress is marked on it: a relay acknowledged it, may hold it,
/// or refused it. A target left `Attempting` by a process that died counts —
/// its frame may have left.
fn commit_was_sent(row: &OutboundFanout) -> bool {
    row.possible_exposure() || was_answered(row)
}

/// Whether a relay has answered for the event `row` records, read while the
/// attempt in progress is marked on it: a target being attempted says nothing
/// here, because the mark is this attempt's own.
fn was_answered(row: &OutboundFanout) -> bool {
    (0..row.target_statuses().len()).any(|index| match row.target_status(index) {
        Some(FanoutTargetStatus::Accepted) => true,
        Some(FanoutTargetStatus::Attempting) | None => false,
        Some(_) => {
            row.target_may_hold_event(index)
                || row
                    .target_failure(index)
                    .is_some_and(|failure| !failure.proves_nothing_sent())
        }
    })
}

/// What a request carries, decided from the request alone.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Commit,
    Proposal,
    /// An application message: the only group event that carries a NIP-40
    /// `expiration`, here in seconds.
    Location {
        expires_at: u64,
    },
    Welcome,
}

/// How long after its wrap's `created_at` a Welcome is still sent: an hour
/// less than the window its recipient's inbox is read over, so one sent is one
/// that can still be fetched.
const WELCOME_LIFE_SECS: u64 = 95 * 3_600;

/// The transport the runtime publishes through.
///
/// **No `Debug`**: it holds the publish client.
pub struct HavenAdapter {
    relay: Arc<OneRelay>,
    gate: Arc<PublishGate>,
    rows: Arc<dyn FanoutRows>,
    change: Budget,
    location: Budget,
}

impl HavenAdapter {
    fn now_secs(&self) -> u64 {
        self.relay.wall.now().0
    }

    /// The event `request` carries, if it is one Haven sends to that target: a
    /// kind 445 to a circle, a kind 1059 to an inbox.
    fn event_of(request: &TransportPublishRequest) -> Option<Event> {
        let event = NostrTransportEvent::from_transport_message(&request.message)
            .ok()?
            .to_verified_nostr_event()
            .ok()?;
        let kind = match request.target {
            TransportPublishTarget::Group { .. } => Kind::MlsGroupMessage,
            TransportPublishTarget::Inbox { .. } => Kind::GiftWrap,
        };
        (event.kind == kind).then_some(event)
    }

    /// Why the hold, the clock or the event's size keeps `event` from being
    /// sent at all.
    fn barred(
        &self,
        class: Class,
        request: &TransportPublishRequest,
        event: &Event,
    ) -> Option<Unsent> {
        let mode = self.gate.mode();
        let full = mode == Some(DriveMode::Full);
        let id = &request.message.id;
        match class {
            // Its expiry is read by the send, once it holds the relay.
            Class::Location { .. } => mode.is_none().then_some(Unsent::Declined),
            Class::Welcome => {
                if request.message.payload.len() > RELAY_EVENT_CAP {
                    Some(Unsent::TooLarge)
                } else if self.now_secs()
                    >= event.created_at.as_secs().saturating_add(WELCOME_LIFE_SECS)
                {
                    Some(Unsent::Expired)
                } else {
                    (!full).then_some(Unsent::Held)
                }
            }
            Class::Proposal => {
                let resend = mode == Some(DriveMode::FinishOnly)
                    && matches!(self.rows.fanout(id), Ok(Some(row)) if was_answered(&row));
                (!full && !resend).then_some(Unsent::Held)
            }
            Class::Commit => {
                let resend = mode == Some(DriveMode::FinishOnly)
                    && locked(&self.gate.resendable).contains(id);
                (!full && !resend).then_some(Unsent::Held)
            }
        }
    }

    /// Whether the commit `id` removes a member, as far as the store says; a
    /// store that does not answer is read as "it does".
    fn removes_a_member(&self, id: &MessageId) -> bool {
        if locked(&self.gate.removals).contains(id) {
            return true;
        }
        let Ok(Some(row)) = self.rows.fanout(id) else {
            return true;
        };
        if row.host_change_kind() == Some("remove_members") {
            return true;
        }
        let (Some(intent), Some(group)) = (row.queued_intent_id(), row.group_id()) else {
            return false;
        };
        self.rows.queued(group).map_or(true, |queued| {
            queued.iter().any(|queued| {
                queued.id == *intent && matches!(queued.intent, SendIntent::RemoveMembers { .. })
            })
        })
    }

    /// One answer per endpoint of `request`, in its order.
    async fn answers(&self, request: &TransportPublishRequest, commit: bool) -> Vec<Answer> {
        let endpoints = request.target.endpoints();
        let every = |answer: Answer| vec![answer; endpoints.len()];
        let Some(event) = Self::event_of(request) else {
            return every(Answer::NotSent(Unsent::Barred));
        };
        let Some(checked) = Checked::of(&event) else {
            return every(Answer::NotSent(Unsent::Barred));
        };
        let class = match &request.target {
            TransportPublishTarget::Inbox { .. } => Class::Welcome,
            TransportPublishTarget::Group { .. } if commit => Class::Commit,
            TransportPublishTarget::Group { .. } => {
                event
                    .tags
                    .expiration()
                    .map_or(Class::Proposal, |expires| Class::Location {
                        expires_at: expires.as_secs(),
                    })
            }
        };
        if let Some(unsent) = self.barred(class, request, &event) {
            return every(Answer::NotSent(unsent));
        }
        let (budget, quorum) = match (&request.target, class) {
            (
                TransportPublishTarget::Group {
                    transport_group_id, ..
                },
                Class::Location { .. },
            ) => (self.location, self.gate.location_for(transport_group_id)),
            _ => (self.change, None),
        };
        let quorum = quorum.as_deref();

        let in_flight = quorum.map(InFlight::begin);
        let mut answers = join_all(endpoints.iter().map(|endpoint| async move {
            // Another client chose a circle's relays and an invitee's inbox.
            if !foreign_relay_dialable(endpoint.as_str()) {
                return Answer::NotSent(Unsent::Barred);
            }
            let answer = self.relay.send(endpoint, checked, budget, quorum).await;
            if let (Some(send), Answer::Accepted { .. }) = (quorum, answer) {
                send.accepted.0.send_replace(true);
            }
            answer
        }))
        .await;
        drop(in_flight);

        let asked_auth = |answer: &Answer| {
            matches!(
                answer,
                Answer::Refused {
                    category: TransportEndpointRejectionCategory::AuthRequired,
                    ..
                }
            )
        };
        let accepted = answers
            .iter()
            .any(|answer| matches!(answer, Answer::Accepted { .. }));
        let resends = match class {
            _ if self.relay.signer.is_none() => 0,
            Class::Commit | Class::Proposal => endpoints.len(),
            // One copy on one inbox relay is the Welcome delivered.
            Class::Welcome => usize::from(!accepted) * endpoints.len(),
            Class::Location { expires_at } if answers.iter().any(asked_auth) => {
                usize::from(self.may_resend_location(quorum, expires_at).await)
            }
            Class::Location { .. } => 0,
        };
        let resent = join_all(
            endpoints
                .iter()
                .zip(&answers)
                .enumerate()
                .filter(|(_, (_, answer))| asked_auth(answer))
                .take(resends)
                .map(|(index, (endpoint, _))| async move {
                    (index, self.relay.resend(endpoint, checked).await)
                }),
        )
        .await;
        for (index, answer) in resent {
            answers[index] = answer;
        }
        answers
    }

    /// Whether the one authenticated resend of a location may be made: no
    /// relay took it, its every anonymous attempt has ended, none has claimed
    /// the resend, and the resend ends before the event expires.
    async fn may_resend_location(&self, send: Option<&LocationSend>, expires_at: u64) -> bool {
        let Some(send) = send else {
            return false;
        };
        let mut in_flight = send.in_flight.1.clone();
        if in_flight.wait_for(|count| *count == 0).await.is_err() || *send.accepted.1.borrow() {
            return false;
        }
        let ends_by = self.relay.wall.now_ms().saturating_add(
            u64::try_from(auth_send_ceiling(AUTH_RETRY_ACK).as_millis()).unwrap_or(u64::MAX),
        );
        ends_by < expires_at.saturating_mul(1_000) && !send.resent.swap(true, Ordering::SeqCst)
    }

    /// Adds what `answers` say to the hold's tally.
    fn tally(&self, answers: &[Answer], age_secs: u64) {
        self.gate.note(|tally| {
            for answer in answers {
                let complaint = match *answer {
                    Answer::Accepted { .. } => {
                        tally.accepted = true;
                        None
                    }
                    Answer::Refused { clock, .. } => {
                        tally.refused = true;
                        clock
                    }
                    Answer::Unclear { clock } => {
                        tally.unanswered = true;
                        clock
                    }
                    Answer::Unanswered => {
                        tally.unanswered = true;
                        None
                    }
                    Answer::Owed => {
                        tally.refused = true;
                        None
                    }
                    Answer::NotSent(unsent) => {
                        tally.not_sent = true;
                        tally.gate_declined |= matches!(unsent, Unsent::Held | Unsent::Declined);
                        None
                    }
                };
                if let Some(complaint) = complaint.and_then(|c| on_this_clock(c, age_secs)) {
                    tally.clock = Some(tally.clock.map_or(complaint, |held| held.merge(complaint)));
                }
            }
        });
    }

    async fn send_request(
        &self,
        request: TransportPublishRequest,
        commit: bool,
    ) -> Result<TransportPublishReport, TransportAdapterError> {
        let answers = self.answers(&request, commit).await;
        let age_secs = self.now_secs().saturating_sub(request.message.timestamp.0);
        self.tally(&answers, age_secs);
        if matches!(request.target, TransportPublishTarget::Inbox { .. }) {
            self.gate.note(|tally| {
                tally.welcome_expired |= answers.contains(&Answer::NotSent(Unsent::Expired));
            });
        } else {
            self.gate.note(|tally| {
                tally.expired |= answers.contains(&Answer::NotSent(Unsent::Expired));
            });
        }

        let event_len = request.message.payload.len();
        let mut accepted = Vec::new();
        let mut failed = Vec::new();
        for (endpoint, answer) in request.target.endpoints().iter().zip(answers) {
            match failure_of(endpoint, answer, event_len) {
                Some(failure) => failed.push(failure),
                None => accepted.push(TransportEndpointReceipt {
                    endpoint: endpoint.clone(),
                    accepted_at: Some(self.relay.wall.now()),
                    ack_kind: Some(match answer {
                        Answer::Accepted { duplicate: true } => TransportEndpointAckKind::Duplicate,
                        _ => TransportEndpointAckKind::Affirmative,
                    }),
                }),
            }
        }
        // A removal the user asked for is never undone on a relay's refusal:
        // the member would stay, silently. The same bytes are sent again.
        if commit
            && failed
                .iter()
                .any(|f| f.kind == TransportEndpointFailureKind::TerminalRejected)
            && self.removes_a_member(&request.message.id)
        {
            for failure in &mut failed {
                if failure.kind == TransportEndpointFailureKind::TerminalRejected {
                    failure.kind = TransportEndpointFailureKind::PossiblyExposed;
                }
            }
        }
        if accepted.is_empty() {
            return Err(TransportAdapterError::PublishEndpoints(
                TransportPublishFailure::with_endpoint_failures(NONE_ACCEPTED, failed)
                    .with_message_id(request.message.id),
            ));
        }
        Ok(TransportPublishReport {
            message_id: request.message.id,
            accepted,
            failed,
            required_acks: request.required_acks,
        })
    }
}

/// Every relay takes an event up to Haven's fixed cap, as far as the runtime
/// is told: Haven reads no relay's limits document.
struct FixedLimit;

impl EventSizeLimits for FixedLimit {
    fn max_event_bytes(&self, _endpoint: &TransportEndpoint) -> Option<usize> {
        Some(RELAY_EVENT_CAP)
    }
}

// A provided method an MDK bump adds must be a decision here, not a default.
#[deny(clippy::missing_trait_methods)]
#[async_trait]
impl TransportAdapter for HavenAdapter {
    /// Haven's own planes subscribe, on their own verified clients.
    async fn activate_account(
        &self,
        _activation: TransportAccountActivation,
    ) -> Result<(), TransportAdapterError> {
        Ok(())
    }

    async fn sync_account_groups(
        &self,
        _sync: TransportGroupSync,
    ) -> Result<(), TransportAdapterError> {
        Ok(())
    }

    async fn deactivate_account(
        &self,
        _account_id: &MemberId,
    ) -> Result<(), TransportAdapterError> {
        Ok(())
    }

    async fn publish(
        &self,
        request: TransportPublishRequest,
    ) -> Result<TransportPublishReport, TransportAdapterError> {
        self.send_request(request, false).await
    }

    /// Never a delivery: every event the session takes in is handed to it by
    /// a receive plane, after that plane verified it.
    async fn receive(&self) -> Result<Option<TransportDelivery>, TransportAdapterError> {
        Ok(None)
    }

    /// The signed event's JSON, the bytes a relay measures.
    fn event_len(&self, message: &TransportMessage) -> Option<usize> {
        Some(message.payload.len())
    }

    async fn warm_event_limits(&self, _endpoints: &[TransportEndpoint]) {}

    fn event_size_limits(&self) -> Arc<dyn EventSizeLimits> {
        Arc::new(FixedLimit)
    }

    /// No proof of work is ever mined.
    fn cached_relay_pow_difficulty(&self, _endpoint: &TransportEndpoint) -> Option<u8> {
        None
    }

    fn note_relay_pow_difficulty(&self, _endpoint: &TransportEndpoint, _difficulty: u8) {}

    /// The mode gate for a commit, asked before any attempt is marked.
    ///
    /// A hold that is not [`DriveMode::Full`] undoes a commit no relay was
    /// ever sent: `NotExposed` for every endpoint, so the runtime rolls it
    /// back in this call with nothing written. Any other answer here would
    /// leave the circle held behind a commit nothing may send.
    async fn commit_size_refusals(
        &self,
        commit: &TransportMessage,
        target: &TransportPublishTarget,
    ) -> Vec<TransportEndpointFailure> {
        let mode = self.gate.mode();
        if mode == Some(DriveMode::Full) {
            return Vec::new();
        }
        match self.rows.fanout(&commit.id) {
            Ok(row) if !row.as_ref().is_some_and(commit_was_sent) => {
                self.gate.note(|tally| tally.gate_declined = true);
                target
                    .endpoints()
                    .iter()
                    .filter_map(|endpoint| {
                        failure_of(endpoint, Answer::NotSent(Unsent::Declined), 0)
                    })
                    .collect()
            }
            Ok(_) => {
                if mode == Some(DriveMode::FinishOnly) {
                    locked(&self.gate.resendable).insert(commit.id.clone());
                }
                Vec::new()
            }
            // Neither undone nor sent: `publish_commit` holds it.
            Err(_) => Vec::new(),
        }
    }

    async fn publish_commit(
        &self,
        request: TransportPublishRequest,
    ) -> Result<TransportPublishReport, TransportAdapterError> {
        self.send_request(request, true).await
    }

    /// No answer, ever: the publish client carries no `REQ`, and a commit is
    /// confirmed on a relay's `OK` and nothing less.
    async fn read_back(
        &self,
        _account_id: &MemberId,
        _message: &TransportMessage,
        endpoints: &[TransportEndpoint],
    ) -> Vec<TransportReadBack> {
        vec![TransportReadBack::NoAnswer; endpoints.len()]
    }
}

// ── Routing ──────────────────────────────────────────────────────────────────

/// Where one circle's group events go.
pub struct CircleRoute {
    /// The circle's MLS group id.
    pub group: GroupId,
    /// The circle's relays as its routing component lists them.
    pub relays: Vec<TransportEndpoint>,
    /// The instant before which the circle keeps no history, if it has one.
    pub retained_since: Option<Timestamp>,
}

#[derive(Default)]
struct Routes {
    /// Keyed by transport group id.
    circles: HashMap<Vec<u8>, CircleRoute>,
    inboxes: HashMap<MemberId, Vec<TransportEndpoint>>,
    own_inbox: Vec<TransportEndpoint>,
    own_key_package: Vec<TransportEndpoint>,
}

/// The routing policy the runtime asks where an event goes.
///
/// It holds the lists as they were given and decides every endpoint when it
/// is asked: one Haven does not dial is left out, and the rest are kept. A
/// clone shares the table, so the host keeps one to write through.
///
/// **No `Debug`**: the table is relay URLs.
#[derive(Clone)]
pub struct HavenRouting {
    gate: Arc<PublishGate>,
    routes: Arc<RwLock<Routes>>,
}

/// The endpoints of `listed` another client's choice may be dialled at.
fn foreign(listed: &[TransportEndpoint]) -> Vec<TransportEndpoint> {
    listed
        .iter()
        .filter(|endpoint| foreign_relay_dialable(endpoint.as_str()))
        .cloned()
        .collect()
}

/// The endpoints of `listed`, the account's own choice, that may be dialled.
fn own(listed: &[TransportEndpoint]) -> Vec<TransportEndpoint> {
    listed
        .iter()
        .filter(|endpoint| RelayUrl::parse(endpoint.as_str()).is_ok_and(|url| may_dial(&url)))
        .cloned()
        .collect()
}

impl HavenRouting {
    fn read(&self) -> std::sync::RwLockReadGuard<'_, Routes> {
        self.routes.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn write(&self) -> std::sync::RwLockWriteGuard<'_, Routes> {
        self.routes.write().unwrap_or_else(PoisonError::into_inner)
    }

    /// Sets, or with `None` forgets, the route of the circle whose transport
    /// group id is `id`.
    pub fn set_circle(&self, id: Vec<u8>, route: Option<CircleRoute>) {
        let mut routes = self.write();
        match route {
            Some(route) => routes.circles.insert(id, route),
            None => routes.circles.remove(&id),
        };
    }

    /// Sets the inbox relays a Welcome for `member` is sent to.
    pub fn set_inbox(&self, member: MemberId, relays: Vec<TransportEndpoint>) {
        self.write().inboxes.insert(member, relays);
    }

    /// Sets the account's own inbox and `KeyPackage` relays.
    pub fn set_own(&self, inbox: Vec<TransportEndpoint>, key_package: Vec<TransportEndpoint>) {
        let mut routes = self.write();
        routes.own_inbox = inbox;
        routes.own_key_package = key_package;
    }
}

impl TransportRoutingPolicy for HavenRouting {
    fn local_inbox_endpoints(&self) -> Vec<TransportEndpoint> {
        own(&self.read().own_inbox)
    }

    fn key_package_endpoints(&self) -> Vec<TransportEndpoint> {
        own(&self.read().own_key_package)
    }

    fn group_subscriptions(&self) -> Vec<TransportGroupSubscription> {
        self.read()
            .circles
            .iter()
            .map(|(id, route)| TransportGroupSubscription {
                group_id: route.group.clone(),
                transport_group_id: id.clone(),
                endpoints: foreign(&route.relays),
                retained_since: route.retained_since,
            })
            .collect()
    }

    fn publish_target(
        &self,
        message: &TransportMessage,
    ) -> Result<TransportPublishTarget, TransportRoutingError> {
        match &message.envelope {
            TransportEnvelope::GroupMessage { transport_group_id } => self
                .read()
                .circles
                .get(transport_group_id)
                .map(|route| TransportPublishTarget::Group {
                    group_id: route.group.clone(),
                    transport_group_id: transport_group_id.clone(),
                    endpoints: foreign(&route.relays),
                })
                .ok_or(TransportRoutingError::MissingGroupRoute),
            TransportEnvelope::Welcome { recipient } => self.inbox_target(recipient),
        }
    }

    fn inbox_target(
        &self,
        recipient: &MemberId,
    ) -> Result<TransportPublishTarget, TransportRoutingError> {
        let missing = |cause| Err(TransportRoutingError::MissingInboxRoute(cause));
        let Some(listed) = self.read().inboxes.get(recipient).cloned() else {
            return missing(MissingInboxRouteCause::NoList);
        };
        if listed.is_empty() {
            return missing(MissingInboxRouteCause::EmptyList);
        }
        let endpoints = foreign(&listed);
        if endpoints.is_empty() {
            return missing(MissingInboxRouteCause::NoneUsable);
        }
        Ok(TransportPublishTarget::Inbox {
            recipient: recipient.clone(),
            endpoints,
        })
    }

    /// Every relay of the circle a location is being sent for answers for
    /// itself; anything else is done on one acknowledgement.
    fn required_acks(&self, target: &TransportPublishTarget) -> usize {
        match target {
            TransportPublishTarget::Group {
                transport_group_id,
                endpoints,
                ..
            } if self.gate.location_for(transport_group_id).is_some() => endpoints.len(),
            _ => 1,
        }
    }
}

// ── Construction ─────────────────────────────────────────────────────────────

/// Time since this process built its transport.
struct Uptime(std::time::Instant);

impl MonotonicClock for Uptime {
    fn elapsed(&self) -> Duration {
        self.0.elapsed()
    }
}

/// Everything one session sends through: the adapter and the routing policy
/// its runtime is opened with, and the gate and the single-relay send the
/// host keeps.
pub struct RuntimeTransport {
    /// Moved into the runtime.
    pub adapter: HavenAdapter,
    /// A clone is moved into the runtime; the host writes routes through its
    /// own.
    pub routing: HavenRouting,
    /// Closed until the host opens it for a hold.
    pub gate: Arc<PublishGate>,
    /// The send under the adapter, for the `KeyPackage` publisher.
    pub relay: Arc<OneRelay>,
}

/// Builds a session's transport over `client`, the verified publish client.
///
/// The client is used as it is: no relay client is built here and none is
/// given a signer. `signer` answers a relay that asked for authentication, on
/// a connection of its own, and `store` is the host's handle on the session's
/// store.
#[must_use]
pub fn runtime_transport(
    client: Client,
    signer: Option<Arc<Nip42Signer>>,
    store: SqliteAccountStorage,
) -> RuntimeTransport {
    assemble(
        client,
        signer,
        Arc::new(store),
        Arc::new(SystemWallClock),
        Arc::new(Uptime(std::time::Instant::now())),
    )
}

fn assemble(
    client: Client,
    signer: Option<Arc<Nip42Signer>>,
    rows: Arc<dyn FanoutRows>,
    wall: Arc<dyn WallClock>,
    uptime: Arc<dyn MonotonicClock>,
) -> RuntimeTransport {
    let gate = PublishGate::closed();
    let relay = Arc::new(OneRelay::new(
        client,
        signer,
        Arc::clone(&gate),
        wall,
        uptime,
    ));
    RuntimeTransport {
        adapter: HavenAdapter {
            relay: Arc::clone(&relay),
            gate: Arc::clone(&gate),
            rows,
            change: CHANGE_BUDGET,
            location: LOCATION_BUDGET,
        },
        routing: HavenRouting {
            gate: Arc::clone(&gate),
            routes: Arc::default(),
        },
        gate,
        relay,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, AtomicUsize};

    use cgka_traits::engine_state::PendingStateRef;
    use cgka_traits::{StorageError, TransportSource};
    use futures::{SinkExt, StreamExt};
    use nostr::prelude::{EventBuilder, FinalizeEvent, Keys, Tag};
    use nostr_sdk::prelude::RelayStatus;
    use tokio::sync::mpsc;
    use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
    use tokio_tungstenite::tungstenite::Message;

    use super::*;
    use crate::relay::manager::{has_ended, publish_relay_options, LOCATION_SEND_MS};
    use crate::relay::scripted_relay::{ScriptedRelay, Verdict};
    use crate::relay::verified::{verified_client, VerifiedOptions};

    // ── Fixtures ─────────────────────────────────────────────────────────────

    /// A budget no passing run reaches: for a relay that answers.
    const AMPLE: Budget = Budget {
        dial: Duration::from_secs(20),
        answer: Duration::from_mins(1),
        grace: Duration::from_millis(50),
        paced: true,
    };
    /// A budget that runs out: for a relay that never takes the connection.
    const SHORT: Budget = Budget {
        dial: Duration::from_millis(300),
        answer: Duration::from_millis(300),
        grace: Duration::from_millis(50),
        paced: true,
    };
    /// For a relay that takes the connection and is scripted never to answer:
    /// only the wait for its answer runs out.
    const SILENT: Budget = Budget {
        dial: AMPLE.dial,
        ..SHORT
    };
    const fn unpaced(budget: Budget) -> Budget {
        Budget {
            paced: false,
            ..budget
        }
    }

    /// Something no log, error or reason may carry.
    const PLANTED: &str = "planted-identifier-7f3a9c";

    /// The wall clock and the uptime, moved by hand.
    struct Manual {
        wall_ms: AtomicU64,
        up_ms: AtomicU64,
    }

    impl Manual {
        fn advance(&self, by: Duration) {
            let by = u64::try_from(by.as_millis()).expect("a test's step");
            self.wall_ms.fetch_add(by, Ordering::SeqCst);
            self.up_ms.fetch_add(by, Ordering::SeqCst);
        }
        fn secs(&self) -> u64 {
            self.wall_ms.load(Ordering::SeqCst) / 1_000
        }
    }

    impl WallClock for Manual {
        fn now(&self) -> Timestamp {
            Timestamp(self.secs())
        }
        fn now_ms(&self) -> u64 {
            self.wall_ms.load(Ordering::SeqCst)
        }
    }

    impl MonotonicClock for Manual {
        fn elapsed(&self) -> Duration {
            Duration::from_millis(self.up_ms.load(Ordering::SeqCst))
        }
    }

    /// The store's two reads, scripted.
    #[derive(Default)]
    struct Rows {
        fanouts: Mutex<HashMap<MessageId, OutboundFanout>>,
        queued: Mutex<Vec<QueuedOutboundIntent>>,
        broken: AtomicBool,
        queue_broken: AtomicBool,
    }

    impl FanoutRows for Rows {
        fn fanout(&self, id: &MessageId) -> StorageResult<Option<OutboundFanout>> {
            if self.broken.load(Ordering::SeqCst) {
                return Err(StorageError::NotFound);
            }
            Ok(locked(&self.fanouts).get(id).cloned())
        }
        fn queued(&self, _group: &GroupId) -> StorageResult<Vec<QueuedOutboundIntent>> {
            if self.broken.load(Ordering::SeqCst) || self.queue_broken.load(Ordering::SeqCst) {
                return Err(StorageError::NotFound);
            }
            Ok(locked(&self.queued).clone())
        }
    }

    struct Rig {
        adapter: HavenAdapter,
        gate: Arc<PublishGate>,
        relay: Arc<OneRelay>,
        rows: Arc<Rows>,
        clock: Arc<Manual>,
    }

    /// A transport over a publish client of its own, its gate opened `Full`,
    /// with budgets for relays that answer.
    fn rig(signer: Option<&Keys>) -> Rig {
        let now_ms = SystemWallClock.now_ms();
        let clock = Arc::new(Manual {
            wall_ms: AtomicU64::new(now_ms),
            up_ms: AtomicU64::new(0),
        });
        let rows = Arc::new(Rows::default());
        let RuntimeTransport {
            mut adapter,
            routing: _,
            gate,
            relay,
        } = assemble(
            verified_client(VerifiedOptions::default(), None),
            signer.map(|keys| Arc::new(Nip42Signer::new(keys))),
            Arc::clone(&rows) as Arc<dyn FanoutRows>,
            Arc::clone(&clock) as Arc<dyn WallClock>,
            Arc::clone(&clock) as Arc<dyn MonotonicClock>,
        );
        adapter.change = AMPLE;
        adapter.location = unpaced(AMPLE);
        gate.set(DriveMode::Full);
        Rig {
            adapter,
            gate,
            relay,
            rows,
            clock,
        }
    }

    const CIRCLE: [u8; 32] = [9; 32];

    fn signed(kind: Kind, tags: Vec<Tag>, content: &str, created_at: u64) -> Event {
        EventBuilder::new(kind, content)
            .tags(tags)
            .custom_created_at(nostr::prelude::Timestamp::from_secs(created_at))
            .finalize(&Keys::generate())
            .expect("a test event signs")
    }

    fn h_tag() -> Tag {
        Tag::parse(["h", &hex::encode(CIRCLE)]).expect("an h tag")
    }

    /// A kind 445 with only its `h` tag: a commit or a proposal.
    fn change_event(rig: &Rig) -> Event {
        signed(
            Kind::MlsGroupMessage,
            vec![h_tag()],
            "sealed",
            rig.clock.secs(),
        )
    }

    /// A kind 445 with `h` and a NIP-40 `expiration`: a location.
    fn location_event(rig: &Rig, expires_at: u64) -> Event {
        let expiration = Tag::expiration(nostr::prelude::Timestamp::from_secs(expires_at));
        signed(
            Kind::MlsGroupMessage,
            vec![h_tag(), expiration],
            "sealed",
            rig.clock.secs(),
        )
    }

    /// A `KeyPackage`: what the single-relay send is for.
    fn key_package_event(rig: &Rig) -> Event {
        signed(
            Kind::Custom(30443),
            Vec::new(),
            "key package",
            rig.clock.secs(),
        )
    }

    fn welcome_event(created_at: u64) -> Event {
        let recipient = Tag::public_key(Keys::generate().public_key());
        signed(Kind::GiftWrap, vec![recipient], "wrapped", created_at)
    }

    fn endpoints(urls: &[&str]) -> Vec<TransportEndpoint> {
        urls.iter()
            .map(|url| TransportEndpoint((*url).to_owned()))
            .collect()
    }

    fn message(event: &Event, envelope: TransportEnvelope) -> TransportMessage {
        let wire = NostrTransportEvent::from_nostr_event(event).expect("a signed event");
        TransportMessage {
            id: MessageId::new(event.id.as_bytes().to_vec()),
            payload: serde_json::to_vec(&wire).expect("an event serializes"),
            timestamp: Timestamp(event.created_at.as_secs()),
            causal_deps: Vec::new(),
            source: TransportSource("nostr".to_owned()),
            envelope,
        }
    }

    fn to_circle(event: &Event, urls: &[&str]) -> TransportPublishRequest {
        TransportPublishRequest {
            account_id: MemberId::new(vec![1; 32]),
            message: message(
                event,
                TransportEnvelope::GroupMessage {
                    transport_group_id: CIRCLE.to_vec(),
                },
            ),
            target: TransportPublishTarget::Group {
                group_id: GroupId::new(vec![7; 32]),
                transport_group_id: CIRCLE.to_vec(),
                endpoints: endpoints(urls),
            },
            required_acks: 1,
        }
    }

    fn to_inbox(event: &Event, urls: &[&str]) -> TransportPublishRequest {
        let recipient = MemberId::new(vec![2; 32]);
        TransportPublishRequest {
            account_id: MemberId::new(vec![1; 32]),
            message: message(
                event,
                TransportEnvelope::Welcome {
                    recipient: recipient.clone(),
                },
            ),
            target: TransportPublishTarget::Inbox {
                recipient,
                endpoints: endpoints(urls),
            },
            required_acks: 1,
        }
    }

    /// The durable record of `request` as the runtime stages it for a commit.
    fn staged(request: &TransportPublishRequest) -> OutboundFanout {
        OutboundFanout::stage(
            request.clone(),
            Some(PendingStateRef::new(1)),
            Some(GroupId::new(vec![7; 32])),
            1,
        )
        .expect("a fanout stages")
    }

    fn store(rig: &Rig, row: OutboundFanout) {
        locked(&rig.rows.fanouts).insert(row.message_id().clone(), row);
    }

    /// The failures of a publish, whichever way they came back.
    fn failures(
        result: Result<TransportPublishReport, TransportAdapterError>,
    ) -> Vec<TransportEndpointFailure> {
        let error = match result {
            Ok(report) => return report.failed,
            Err(error) => error,
        };
        let TransportAdapterError::PublishEndpoints(failure) = error else {
            panic!("a publish failed outside its endpoints");
        };
        failure.endpoint_failures
    }

    fn accepted(result: &Result<TransportPublishReport, TransportAdapterError>) -> usize {
        result.as_ref().map_or(0, |report| report.accepted.len())
    }

    /// The one failure of a one-relay publish.
    fn failure(
        result: Result<TransportPublishReport, TransportAdapterError>,
    ) -> TransportEndpointFailure {
        let mut failed = failures(result);
        assert_eq!(failed.len(), 1, "one relay, one failure");
        failed.remove(0)
    }

    /// When a [`Below`] relay stops and waits for the test.
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Stall {
        /// Takes the TCP connection and closes it: the dial fails.
        Closes,
        /// Takes the TCP connection and does not answer the upgrade.
        BeforeUpgrade,
        /// Completes the upgrade and does not read.
        BeforeReading,
        /// Completes the upgrade, waits for the first bytes of a frame, and
        /// closes the connection having read none of it.
        MidFrame,
    }

    /// A loopback relay scripted below the WebSocket layer: it stalls where
    /// told until released, then reads to the end of each connection, and
    /// reports every `EVENT` frame it read (`Some`) and every connection's end
    /// (`None`).
    struct Below {
        url: String,
        dials: Arc<AtomicUsize>,
        release: watch::Sender<bool>,
        /// A frame the relay sends again and again while it holds a
        /// connection unread.
        says_unread: watch::Sender<Option<String>>,
        /// Turns true once bytes a client wrote wait unread on a connection
        /// it holds.
        unread: watch::Receiver<bool>,
        read: mpsc::UnboundedReceiver<Option<()>>,
    }

    impl Below {
        fn start(stall: Stall) -> Self {
            crate::relay::allow_ws_loopback_for_test().ok();
            // A small receive buffer, so a large frame cannot be written
            // whole while nobody reads.
            let socket = tokio::net::TcpSocket::new_v4().expect("a socket");
            socket.set_recv_buffer_size(4_096).expect("a buffer size");
            socket
                .bind("127.0.0.1:0".parse().expect("an address"))
                .expect("a loopback port");
            let listener = socket.listen(16).expect("a listener");
            let url = format!("ws://{}", listener.local_addr().expect("an address"));
            let dials = Arc::new(AtomicUsize::new(0));
            let (release, released) = watch::channel(false);
            let (says_unread, said) = watch::channel(None::<String>);
            let (waiting, unread) = watch::channel(false);
            let waiting = Arc::new(waiting);
            let (report, read) = mpsc::unbounded_channel();
            let counted = Arc::clone(&dials);
            tokio::spawn(async move {
                while let Ok((stream, _)) = listener.accept().await {
                    counted.fetch_add(1, Ordering::SeqCst);
                    if stall == Stall::Closes {
                        continue;
                    }
                    let (mut released, report) = (released.clone(), report.clone());
                    let (said, waiting) = (said.clone(), Arc::clone(&waiting));
                    tokio::spawn(async move {
                        if stall == Stall::BeforeUpgrade {
                            released.wait_for(|go| *go).await.ok();
                        }
                        // No size limit of its own: whatever was written is
                        // read and counted.
                        let unlimited = WebSocketConfig::default()
                            .max_message_size(None)
                            .max_frame_size(None);
                        let upgraded =
                            tokio_tungstenite::accept_async_with_config(stream, Some(unlimited));
                        if let Ok(mut socket) = upgraded.await {
                            if stall == Stall::MidFrame {
                                socket.get_ref().peek(&mut [0]).await.ok();
                                drop(socket);
                                report.send(None).ok();
                                return;
                            }
                            let mut again = tokio::time::interval(Duration::from_millis(10));
                            while !*released.borrow_and_update() {
                                tokio::select! {
                                    changed = released.changed() => {
                                        if changed.is_err() {
                                            break;
                                        }
                                    }
                                    _ = again.tick() => {
                                        let peeked = socket.get_ref().peek(&mut [0]).now_or_never();
                                        if matches!(peeked, Some(Ok(1))) {
                                            waiting.send_replace(true);
                                        }
                                        let frame = said.borrow().clone();
                                        if let Some(frame) = frame {
                                            if socket.send(Message::text(frame)).await.is_err() {
                                                break;
                                            }
                                        }
                                    }
                                }
                            }
                            while let Some(Ok(frame)) = socket.next().await {
                                if frame
                                    .to_text()
                                    .is_ok_and(|text| text.starts_with("[\"EVENT\""))
                                {
                                    report.send(Some(())).ok();
                                }
                            }
                            socket.close(None).await.ok();
                        }
                        report.send(None).ok();
                    });
                }
            });
            Self {
                url,
                dials,
                release,
                says_unread,
                unread,
                read,
            }
        }

        /// Resolves once bytes a client wrote wait unread on a connection
        /// the relay holds.
        async fn holds_unread_bytes(&mut self) {
            self.unread
                .wait_for(|unread| *unread)
                .await
                .expect("the relay is running");
        }

        /// Whether the next connection to end delivered at most one `EVENT`
        /// frame; a second one ends the wait.
        async fn at_most_one_event_to_the_end(&mut self) -> bool {
            let mut events = 0;
            while self.read.recv().await.expect("the relay reports").is_some() {
                events += 1;
                if events > 1 {
                    return false;
                }
            }
            true
        }

        /// Lets the relay go on, and answers whether the connection it held
        /// delivered an `EVENT` frame before it ended.
        async fn released_read_an_event(&mut self) -> bool {
            self.release.send_replace(true);
            self.read
                .recv()
                .await
                .expect("the relay reports its connection")
                .is_some()
        }
    }

    /// An event too large to be written whole into a socket nobody reads.
    fn bulky(rig: &Rig) -> Event {
        signed(
            Kind::MlsGroupMessage,
            vec![h_tag()],
            &"a".repeat(24 << 20),
            rig.clock.secs(),
        )
    }

    // ── Classification ───────────────────────────────────────────────────────

    #[test]
    fn every_ok_is_classified_as_the_table_says() {
        use TransportEndpointFailureKind::{
            PossiblyExposed, RetryableUnavailable, TerminalRejected,
        };
        use TransportEndpointRejectionCategory as Category;
        let endpoint = TransportEndpoint("wss://relay.example".to_owned());
        let classify =
            |accepted, text: &str| failure_of(&endpoint, read_ok(accepted, text), 70_000);

        assert_eq!(read_ok(true, ""), Answer::Accepted { duplicate: false });
        assert_eq!(
            read_ok(true, "duplicate: already have this event"),
            Answer::Accepted { duplicate: true }
        );
        assert!(classify(true, "").is_none());

        for (text, kind, category) in [
            (
                "blocked: not on the list",
                TerminalRejected,
                Some(Category::Blocked),
            ),
            (
                "invalid: bad signature",
                TerminalRejected,
                Some(Category::Invalid),
            ),
            (
                "pow: difficulty 20 required",
                TerminalRejected,
                Some(Category::Pow),
            ),
            (
                "restricted: members only",
                TerminalRejected,
                Some(Category::Restricted),
            ),
            (
                "unsupported: kind",
                TerminalRejected,
                Some(Category::Unsupported),
            ),
            (
                "auth-required: sign in",
                TerminalRejected,
                Some(Category::AuthRequired),
            ),
            (
                "invalid: event too large: 70000",
                TerminalRejected,
                Some(Category::TooLarge),
            ),
            (
                "rate-limited: slow down",
                RetryableUnavailable,
                Some(Category::RateLimited),
            ),
            ("error: could not save", PossiblyExposed, None),
            ("mystery: who knows", PossiblyExposed, None),
            ("something went wrong", PossiblyExposed, None),
            ("", PossiblyExposed, None),
        ] {
            let failure = classify(false, text).expect("an OK false is a failure");
            assert_eq!(failure.kind, kind, "{text}");
            assert_eq!(failure.rejection_category, category, "{text}");
            assert!(!failure.pre_send, "the relay read the frame: {text}");
            assert!(!failure.proves_nothing_sent(), "{text}");
            assert_eq!(
                failure.size_class.is_some(),
                category == Some(Category::TooLarge),
                "{text}"
            );
        }
        // The count a relay names is not read as the event's size.
        assert_eq!(
            classify(false, "invalid: event too large: 1").and_then(|f| f.size_class),
            Some(EventSizeClass::From64To128Kib)
        );
        assert_eq!(
            read_ok(false, "invalid: event too large: many"),
            Answer::Refused {
                category: Category::Invalid,
                clock: None
            }
        );
    }

    #[test]
    fn an_ok_false_duplicate_heard_from_the_relay_is_its_acknowledgement() {
        let endpoint = TransportEndpoint("wss://relay.example".to_owned());
        let answer = read_ok(false, "duplicate: already have this event");
        assert_eq!(answer, Answer::Accepted { duplicate: true });
        assert!(failure_of(&endpoint, answer, 0).is_none());
    }

    #[test]
    fn a_refusal_about_the_timestamp_is_kept_as_a_clock_complaint_only() {
        assert_eq!(
            read_ok(
                false,
                "invalid: event creation date is too far off from the current time"
            ),
            Answer::Refused {
                category: TransportEndpointRejectionCategory::Invalid,
                clock: Some(DeviceClockComplaint::Unspecified),
            }
        );
        // Under a prefix that is not about the event, a timestamp is not one.
        assert_eq!(
            read_ok(false, "rate-limited: timestamp window exceeded"),
            Answer::Refused {
                category: TransportEndpointRejectionCategory::RateLimited,
                clock: None,
            }
        );
    }

    fn every_answer() -> Vec<Answer> {
        use TransportEndpointRejectionCategory as Category;
        let mut all = vec![
            Answer::Accepted { duplicate: false },
            Answer::Accepted { duplicate: true },
            Answer::Unclear { clock: None },
            Answer::Unanswered,
            Answer::Owed,
        ];
        all.extend(
            [
                Category::Duplicate,
                Category::Pow,
                Category::Blocked,
                Category::RateLimited,
                Category::Invalid,
                Category::Error,
                Category::Unsupported,
                Category::AuthRequired,
                Category::Restricted,
                Category::TooLarge,
            ]
            .map(|category| Answer::Refused {
                category,
                clock: None,
            }),
        );
        all.extend(
            [
                Unsent::Barred,
                Unsent::Unreachable,
                Unsent::Early,
                Unsent::Abandoned,
                Unsent::Held,
                Unsent::Declined,
                Unsent::Expired,
                Unsent::TooLarge,
            ]
            .map(Answer::NotSent),
        );
        all
    }

    #[test]
    fn only_an_attempt_that_wrote_nothing_is_reported_as_having_sent_nothing() {
        let endpoint = TransportEndpoint("wss://relay.example".to_owned());
        for answer in every_answer() {
            let Some(failure) = failure_of(&endpoint, answer, 100) else {
                assert!(matches!(answer, Answer::Accepted { .. }));
                continue;
            };
            let wrote_nothing = matches!(answer, Answer::NotSent(_));
            assert_eq!(failure.proves_nothing_sent(), wrote_nothing, "{answer:?}");
            assert_eq!(
                failure.pre_send || failure.kind == TransportEndpointFailureKind::NotExposed,
                wrote_nothing,
                "{answer:?}"
            );
        }
    }

    #[test]
    fn every_reason_handed_to_mdk_is_one_of_the_fixed_strings() {
        let endpoint = TransportEndpoint(format!("wss://{PLANTED}.example"));
        let fixed = [REFUSED, UNANSWERED, NOT_SENT, HELD, EXPIRED, NOT_RESENT];
        let spoken = read_ok(false, &format!("blocked: {PLANTED}"));
        for answer in every_answer().into_iter().chain([spoken]) {
            if let Some(failure) = failure_of(&endpoint, answer, 100) {
                assert!(fixed.contains(&failure.reason.as_str()), "{answer:?}");
            }
            assert!(!format!("{answer:?}").contains(PLANTED));
        }
    }

    #[test]
    fn an_authenticated_resend_is_decided_by_what_both_phases_prove() {
        use TransportEndpointFailureKind::{
            PossiblyExposed, RetryableUnavailable, TerminalRejected,
        };
        let endpoint = TransportEndpoint("wss://relay.example".to_owned());
        let after = |resent| failure_of(&endpoint, after_resend(resent), 100);

        assert!(after(AuthSendOutcome::Accepted).is_none());
        for refused in [AuthSendOutcome::Refused, AuthSendOutcome::NotAuthenticated] {
            let failure = after(refused).expect("a refusal");
            assert_eq!(failure.kind, TerminalRejected);
            assert_eq!(
                failure.rejection_category,
                Some(TransportEndpointRejectionCategory::AuthRequired)
            );
        }
        // A resend that could not be made leaves the relay owed, never
        // refused; and the anonymous frame it read was a frame sent.
        let owed = after(AuthSendOutcome::NotSent).expect("a failure");
        assert_eq!((owed.kind, owed.pre_send), (RetryableUnavailable, false));
        assert_eq!(owed.reason, NOT_RESENT);
        assert_eq!(
            after(AuthSendOutcome::Unanswered).map(|failure| failure.kind),
            Some(PossiblyExposed)
        );
    }

    // ── One relay, one attempt ───────────────────────────────────────────────

    #[tokio::test(flavor = "multi_thread")]
    async fn an_ok_true_is_an_acknowledgement_of_a_frame_written_once() {
        let relay = ScriptedRelay::start();
        let rig = rig(None);
        let event = change_event(&rig);

        let result = rig
            .adapter
            .publish_commit(to_circle(&event, &[relay.url()]))
            .await;

        let report = result.expect("the relay took it");
        assert_eq!(report.accepted.len(), 1);
        assert_eq!(report.accepted[0].endpoint.as_str(), relay.url());
        assert_eq!(
            report.accepted[0].ack_kind,
            Some(TransportEndpointAckKind::Affirmative)
        );
        assert!(report.failed.is_empty());
        assert_eq!(relay.offers(), 1);
        assert_eq!(relay.published(), vec![event]);
        assert!(rig.gate.take_tally().accepted);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_lost_ok_then_a_duplicate_on_the_retry_is_an_acknowledgement() {
        // The relay takes the event and the connection ends before its `OK`
        // is read; asked again, it says it already holds the event.
        let relay = ScriptedRelay::start();
        let offers = AtomicUsize::new(0);
        relay.on_publish(move |_| {
            if offers.fetch_add(1, Ordering::SeqCst) == 0 {
                Verdict::HangUp
            } else {
                Verdict::Refuse("duplicate: already have this event".to_owned())
            }
        });
        let rig = rig(None);
        let event = change_event(&rig);
        let request = to_circle(&event, &[relay.url()]);

        let lost = failure(rig.adapter.publish_commit(request.clone()).await);
        assert_eq!(lost.kind, TransportEndpointFailureKind::PossiblyExposed);

        rig.clock.advance(AMBIGUOUS_RETRY_BASE);
        let report = rig
            .adapter
            .publish_commit(request)
            .await
            .expect("the relay holds it");
        assert_eq!(
            report.accepted[0].ack_kind,
            Some(TransportEndpointAckKind::Duplicate)
        );
        assert_eq!(relay.offers(), 2, "one frame per call");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_ok_naming_another_event_is_never_this_events_answer() {
        // The publish client is shared: another publish's `OK` arrives on the
        // same socket while this one waits, and a relay can name any id.
        let relay = ScriptedRelay::start();
        let rig = rig(None);
        let (other, event) = (change_event(&rig), change_event(&rig));
        let other = other.id;
        relay.on_publish(move |offered| {
            Verdict::Frames(vec![
                serde_json::json!(["OK", other.to_hex(), true, ""]).to_string(),
                serde_json::json!(["OK", offered.id.to_hex(), false, "blocked: not here"])
                    .to_string(),
            ])
        });
        let request = to_circle(&event, &[relay.url()]);
        store(&rig, staged(&request));

        let result = rig.adapter.publish_commit(request).await;

        assert_eq!(accepted(&result), 0, "another event's acknowledgement");
        let failure = failure(result);
        assert_eq!(
            (failure.kind, failure.rejection_category),
            (
                TransportEndpointFailureKind::TerminalRejected,
                Some(TransportEndpointRejectionCategory::Blocked)
            )
        );
        let tally = rig.gate.take_tally();
        assert!(tally.refused && !tally.accepted);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_refusal_is_read_by_its_prefix_and_what_the_relay_wrote_goes_no_further() {
        let relay = ScriptedRelay::start();
        relay.on_publish(|_| Verdict::Refuse(format!("blocked: {PLANTED}")));
        let rig = rig(None);
        let event = change_event(&rig);
        let request = to_circle(&event, &[relay.url()]);
        store(&rig, staged(&request));

        let result = rig.adapter.publish_commit(request).await;

        let error = result.as_ref().expect_err("nothing took it");
        for rendered in [
            format!("{error}"),
            format!("{error:?}").replace(relay.url(), ""),
        ] {
            assert!(!rendered.contains(PLANTED));
        }
        assert!(!format!("{error}").contains(relay.url()));
        let failure = failure(result);
        assert_eq!(failure.kind, TransportEndpointFailureKind::TerminalRejected);
        assert_eq!(
            failure.rejection_category,
            Some(TransportEndpointRejectionCategory::Blocked)
        );
        assert_eq!(failure.reason, REFUSED);
        assert_eq!(failure.endpoint.as_str(), relay.url());
        assert_eq!(relay.offers(), 1);
        let tally = rig.gate.take_tally();
        assert!(tally.refused && !tally.accepted);
        assert!(!format!("{tally:?}").contains(PLANTED));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_refusal_as_too_old_is_a_clock_complaint_only_for_an_event_signed_just_now() {
        let relay = ScriptedRelay::start();
        relay.on_publish(|_| Verdict::Refuse("invalid: event too old".to_owned()));
        let rig = rig(None);
        let _permit = rig.gate.location_send(CIRCLE.to_vec());

        let fresh = location_event(&rig, rig.clock.secs() + 228);
        let refused = failure(rig.adapter.publish(to_circle(&fresh, &[relay.url()])).await);
        assert_eq!(refused.kind, TransportEndpointFailureKind::TerminalRejected);
        assert_eq!(
            rig.gate.take_tally().clock,
            Some(DeviceClockComplaint::Behind)
        );

        // A change signed hours ago and sent again is old in fact: the relay
        // says so, and that is no word on this device's clock.
        let hours_ago = rig.clock.secs() - 3 * 3_600;
        let old = signed(Kind::MlsGroupMessage, vec![h_tag()], "sealed", hours_ago);
        let request = to_circle(&old, &[relay.url()]);
        store(&rig, staged(&request));
        let refused = failure(rig.adapter.publish_commit(request).await);
        assert_eq!(refused.kind, TransportEndpointFailureKind::TerminalRejected);
        let tally = rig.gate.take_tally();
        assert!(tally.refused && tally.clock.is_none());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_written_frame_the_relay_never_answers_is_possibly_exposed() {
        // A relay that reads every frame and answers none.
        let mut silent = Below::start(Stall::BeforeReading);
        silent.release.send_replace(true);
        let mut rig = rig(None);
        rig.adapter.change = SILENT;
        let event = change_event(&rig);

        let failure = failure(
            rig.adapter
                .publish_commit(to_circle(&event, &[&silent.url]))
                .await,
        );

        assert_eq!(failure.kind, TransportEndpointFailureKind::PossiblyExposed);
        assert!(!failure.pre_send && !failure.proves_nothing_sent());
        assert!(rig.gate.take_tally().unanswered);
        // The call gave its socket up, and the relay read it to its end: the
        // frame was not written a second time.
        assert!(silent.at_most_one_event_to_the_end().await);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_connection_closed_after_the_write_is_possibly_exposed() {
        let relay = ScriptedRelay::start();
        relay.on_publish(|_| Verdict::HangUp);
        let rig = rig(None);
        let event = change_event(&rig);

        let failure = failure(
            rig.adapter
                .publish_commit(to_circle(&event, &[relay.url()]))
                .await,
        );

        assert_eq!(failure.kind, TransportEndpointFailureKind::PossiblyExposed);
        assert!(!failure.proves_nothing_sent());
        assert_eq!(relay.offers(), 1);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_relay_whose_connection_ended_is_dialled_afresh_before_anything_is_written() {
        let relay = ScriptedRelay::start();
        let offers = AtomicUsize::new(0);
        relay.on_publish(move |_| {
            if offers.fetch_add(1, Ordering::SeqCst) == 0 {
                Verdict::HangUp
            } else {
                Verdict::Keep
            }
        });
        let rig = rig(None);
        let (first, second) = (change_event(&rig), change_event(&rig));

        let cut = rig
            .adapter
            .publish_commit(to_circle(&first, &[relay.url()]))
            .await;
        assert_eq!(accepted(&cut), 0);
        let taken = rig
            .adapter
            .publish_commit(to_circle(&second, &[relay.url()]))
            .await;

        assert_eq!(accepted(&taken), 1);
        assert_eq!(
            relay.connections(),
            2,
            "the ended connection was not reused"
        );
        // The first event was written once, to the connection that ended, and
        // never again.
        assert_eq!(relay.offers(), 2);
        assert_eq!(relay.published(), vec![second]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_refused_dial_sent_nothing() {
        let mut closed = Below::start(Stall::Closes);
        let mut rig = rig(None);
        rig.adapter.change = SHORT;
        let event = change_event(&rig);

        let failure = failure(
            rig.adapter
                .publish_commit(to_circle(&event, &[&closed.url]))
                .await,
        );

        assert_eq!(
            (failure.kind, failure.pre_send),
            (TransportEndpointFailureKind::RetryableUnavailable, true)
        );
        assert!(failure.proves_nothing_sent());
        assert!(closed.read.try_recv().is_err(), "no connection was served");
        assert!(rig.gate.take_tally().not_sent);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_dial_that_is_never_answered_sent_nothing_and_leaves_nothing_to_send() {
        let mut silent = Below::start(Stall::BeforeUpgrade);
        let mut rig = rig(None);
        rig.adapter.change = SHORT;
        let event = change_event(&rig);

        let failure = failure(
            rig.adapter
                .publish_commit(to_circle(&event, &[&silent.url]))
                .await,
        );

        assert_eq!(
            (failure.kind, failure.pre_send),
            (TransportEndpointFailureKind::RetryableUnavailable, true)
        );
        // The dial ends at its bound, and its relay object with it: an ended
        // object is never dialled again.
        let held = rig.relay.client.relay(silent.url.as_str()).await;
        let held = held.ok().flatten().expect("the dial registered it");
        let mut heard = held.notifications();
        while !has_ended(held.status()) {
            heard.next().await;
        }
        // The relay answers the upgrade after all: no frame follows.
        assert!(!silent.released_read_an_event().await);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_timed_out_send_writes_no_event_once_its_relay_reads_again() {
        let mut stalled = Below::start(Stall::BeforeReading);
        let rig = rig(None);
        let event = bulky(&rig);
        let checked = Checked::of(&event).expect("a signed event");
        let endpoint = TransportEndpoint(stalled.url.clone());

        let answer = rig.relay.send(&endpoint, checked, SILENT, None).await;

        // Part of the frame may be in the socket: never "not sent".
        assert_eq!(answer, Answer::Unanswered);
        assert!(!stalled.released_read_an_event().await);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_ok_read_before_the_frame_was_written_whole_is_not_its_answer() {
        let mut stalled = Below::start(Stall::BeforeReading);
        let rig = rig(None);
        let event = bulky(&rig);
        // The relay says it took the event, over and over, having read none
        // of it.
        let early = serde_json::json!(["OK", event.id.to_hex(), true, ""]).to_string();
        stalled.says_unread.send_replace(Some(early));
        let checked = Checked::of(&event).expect("a signed event");
        let endpoint = TransportEndpoint(stalled.url.clone());

        let answer = rig.relay.send(&endpoint, checked, SILENT, None).await;

        assert_eq!(answer, Answer::Unanswered);
        assert!(!stalled.released_read_an_event().await);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_connection_closed_while_the_frame_is_being_written_is_possibly_exposed() {
        let cutting = Below::start(Stall::MidFrame);
        let rig = rig(None);
        let event = bulky(&rig);
        let checked = Checked::of(&event).expect("a signed event");
        let endpoint = TransportEndpoint(cutting.url.clone());

        // Only the relay's hang-up ends this: the budget is a minute.
        let answer = rig.relay.send(&endpoint, checked, AMPLE, None).await;

        assert_eq!(answer, Answer::Unanswered);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_dropped_send_writes_no_event_once_its_relay_reads_again() {
        let mut stalled = Below::start(Stall::BeforeReading);
        let rig = rig(None);
        let event = bulky(&rig);
        let checked = Checked::of(&event).expect("a signed event");
        let endpoint = TransportEndpoint(stalled.url.clone());

        // Dropped once its frame has begun to reach the relay and while the
        // rest of it is held up, as the runtime drops a send it no longer
        // waits for.
        let mut send = Box::pin(rig.relay.send(&endpoint, checked, AMPLE, None));
        tokio::select! {
            biased;
            () = stalled.holds_unread_bytes() => {}
            answer = &mut send => panic!("the send ended before it was dropped: {answer:?}"),
        }
        drop(send);

        assert!(!stalled.released_read_an_event().await);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_event_that_does_not_verify_is_written_to_no_relay() {
        let relay = ScriptedRelay::start();
        let rig = rig(None);
        let event = change_event(&rig);
        let mut forged = to_circle(&event, &[relay.url()]);
        let mut wire = NostrTransportEvent::from_nostr_event(&event).expect("a signed event");
        wire.content.push('x');
        forged.message.payload = serde_json::to_vec(&wire).expect("an event serializes");

        let failure = failure(rig.adapter.publish(forged).await);
        assert_eq!(failure.kind, TransportEndpointFailureKind::NotExposed);

        // A kind Haven sends to no circle is not sent to one either.
        let stray = signed(Kind::TextNote, vec![h_tag()], "hello", rig.clock.secs());
        let failure = self::failure(rig.adapter.publish(to_circle(&stray, &[relay.url()])).await);
        assert_eq!(failure.kind, TransportEndpointFailureKind::NotExposed);

        // Nor is an event handed to the single-relay send with a signature
        // that is not its own.
        let key_package = key_package_event(&rig);
        let mut altered = serde_json::to_value(&key_package).expect("an event serializes");
        altered["content"] = "altered".into();
        let altered: Event = serde_json::from_value(altered).expect("still an event's shape");
        let endpoint = TransportEndpoint(relay.url().to_owned());
        assert_eq!(
            rig.relay.publish_one(&endpoint, &altered).await,
            RelayAnswer::NotSent
        );
        assert_eq!(
            relay.connections(),
            0,
            "no relay was dialled for any of them"
        );
        assert_eq!(
            rig.relay.publish_one(&endpoint, &key_package).await,
            RelayAnswer::Accepted
        );
        assert_eq!(
            relay.offers(),
            1,
            "only the event that verifies was written"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_single_relay_send_writes_no_group_event_and_no_gift_wrap() {
        let relay = ScriptedRelay::start();
        let rig = rig(None);
        let endpoint = TransportEndpoint(relay.url().to_owned());

        // Only a fanout, through the adapter, sends these (Security Rule 13).
        for event in [
            change_event(&rig),
            location_event(&rig, rig.clock.secs() + 228),
            welcome_event(rig.clock.secs()),
        ] {
            assert_eq!(
                rig.relay.publish_one(&endpoint, &event).await,
                RelayAnswer::NotSent
            );
        }
        assert_eq!(relay.connections(), 0, "no relay was dialled for them");
        assert_eq!(
            rig.relay
                .publish_one(&endpoint, &key_package_event(&rig))
                .await,
            RelayAnswer::Accepted
        );
        assert_eq!(relay.offers(), 1);
    }

    // ── Pacing ───────────────────────────────────────────────────────────────

    /// How many calls a relay that only ever ends as `backoff` receives for
    /// one event in each of the first `hours` hours.
    fn calls_per_hour(backoff: Backoff, hours: u64) -> Vec<u32> {
        let mut per_hour = vec![0; usize::try_from(hours).expect("a few hours")];
        let (mut at, mut calls) = (Duration::ZERO, 0);
        while at < Duration::from_secs(hours * 3_600) {
            per_hour[usize::try_from(at.as_secs() / 3_600).expect("an hour")] += 1;
            calls += 1;
            at += retry_delay(backoff, calls, 0);
        }
        per_hour
    }

    #[test]
    fn a_failing_relay_is_called_ten_times_in_its_first_hour_and_once_an_hour_after() {
        assert_eq!(calls_per_hour(Backoff::Unreachable, 4), [10, 1, 1, 1]);
        assert_eq!(calls_per_hour(Backoff::Ambiguous, 4), [7, 1, 1, 1]);
        assert_eq!(calls_per_hour(Backoff::RateLimited, 4), [6, 1, 1, 1]);
        // The spread never lengthens a wait past the longest one.
        assert!(retry_delay(Backoff::RateLimited, 40, u64::MAX) <= RETRY_MAX);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_refused_event_is_not_offered_again_before_its_relays_wait_has_passed() {
        let relay = ScriptedRelay::start();
        relay.on_publish(|_| Verdict::Refuse("blocked: not here".to_owned()));
        let rig = rig(None);
        let event = change_event(&rig);
        let checked = Checked::of(&event).expect("a signed event");
        let endpoint = TransportEndpoint(relay.url().to_owned());
        let send = || rig.relay.send(&endpoint, checked, AMPLE, None);
        let refused = Answer::Refused {
            category: TransportEndpointRejectionCategory::Blocked,
            clock: None,
        };

        // A refused removal is sent again, the same bytes: no sooner than this.
        assert_eq!(send().await, refused);
        assert_eq!(send().await, Answer::NotSent(Unsent::Early));
        rig.clock.advance(AMBIGUOUS_RETRY_BASE);
        assert_eq!(send().await, refused);
        assert_eq!(relay.offers(), 2);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_relay_asked_too_early_is_not_dialled_and_is_reported_as_not_sent() {
        let closed = Below::start(Stall::Closes);
        let rig = rig(None);
        let event = change_event(&rig);
        let checked = Checked::of(&event).expect("a signed event");
        let endpoint = TransportEndpoint(closed.url.clone());

        // Asked every second for two hours, the relay is dialled on the
        // schedule and not once more.
        let mut dialled_at = Vec::new();
        for second in 0..7_200_u64 {
            match rig.relay.send(&endpoint, checked, SHORT, None).await {
                Answer::NotSent(Unsent::Unreachable) => dialled_at.push(second),
                early => assert_eq!(early, Answer::NotSent(Unsent::Early)),
            }
            rig.clock.advance(Duration::from_secs(1));
        }

        assert_eq!(
            dialled_at,
            [0, 5, 10, 15, 45, 105, 225, 465, 945, 1_905, 3_825]
        );
        assert_eq!(closed.dials.load(Ordering::SeqCst), dialled_at.len());
        let early = failure_of(&endpoint, Answer::NotSent(Unsent::Early), 0).expect("a failure");
        assert!(early.pre_send && early.proves_nothing_sent());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_new_event_is_tried_once_outside_a_relays_wait_and_an_acknowledgement_ends_it() {
        let relay = ScriptedRelay::start();
        let offers = AtomicUsize::new(0);
        relay.on_publish(move |_| match offers.fetch_add(1, Ordering::SeqCst) {
            0 => Verdict::Refuse("rate-limited: slow down".to_owned()),
            _ => Verdict::Keep,
        });
        let rig = rig(None);
        let (first, second) = (change_event(&rig), change_event(&rig));
        let endpoint = TransportEndpoint(relay.url().to_owned());
        let send = |event| rig.relay.send(&endpoint, event, AMPLE, None);
        let (first, second) = (
            Checked::of(&first).expect("signed"),
            Checked::of(&second).expect("signed"),
        );

        assert!(matches!(send(first).await, Answer::Refused { .. }));
        assert_eq!(send(first).await, Answer::NotSent(Unsent::Early));
        assert_eq!(relay.offers(), 1, "the wait cost the relay no frame");

        // A change made since is not held behind the older one's wait, and
        // the relay taking it ends the wait for both.
        assert_eq!(send(second).await, Answer::Accepted { duplicate: false });
        assert_eq!(send(first).await, Answer::Accepted { duplicate: false });
        assert_eq!(relay.offers(), 3);
    }

    // ── The mode gate ────────────────────────────────────────────────────────

    #[tokio::test(flavor = "multi_thread")]
    async fn a_commit_never_sent_is_undone_with_no_frame_in_a_receive_only_hold() {
        let relay = ScriptedRelay::start();
        let rig = rig(None);
        rig.gate.set(DriveMode::FinishOnly);
        let event = change_event(&rig);
        let request = to_circle(&event, &[relay.url()]);
        store(&rig, staged(&request));

        let refusals = rig
            .adapter
            .commit_size_refusals(&request.message, &request.target)
            .await;

        assert_eq!(refusals.len(), 1);
        assert_eq!(refusals[0].endpoint.as_str(), relay.url());
        assert_eq!(refusals[0].kind, TransportEndpointFailureKind::NotExposed);
        assert!(refusals[0].is_endpoint_prohibited() && !refusals[0].is_size_refusal());
        assert!(rig.gate.take_tally().gate_declined);
        // Were the runtime to ask for the send all the same, nothing leaves.
        let held = failure(rig.adapter.publish_commit(request).await);
        assert!(held.pre_send && held.proves_nothing_sent());
        assert_eq!(relay.connections(), 0);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_commit_sent_before_is_sent_again_in_a_receive_only_hold() {
        let relay = ScriptedRelay::start();
        let rig = rig(None);
        rig.gate.set(DriveMode::FinishOnly);
        let event = change_event(&rig);
        let request = to_circle(&event, &[relay.url()]);
        let mut row = staged(&request);
        row.mark_attempt_started_at(0, 1).expect("a mark");
        row.record_target_failure(
            0,
            failure_of(&request.target.endpoints()[0], Answer::Unanswered, 0).expect("a failure"),
        )
        .expect("a record");
        store(&rig, row);

        let refusals = rig
            .adapter
            .commit_size_refusals(&request.message, &request.target)
            .await;
        let result = rig.adapter.publish_commit(request).await;

        assert!(refusals.is_empty());
        assert_eq!(accepted(&result), 1);
        assert_eq!(relay.published(), vec![event]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_commit_left_mid_attempt_by_a_dead_process_is_never_undone_by_the_gate() {
        let relay = ScriptedRelay::start();
        let rig = rig(None);
        rig.gate.set(DriveMode::FinishOnly);
        let event = change_event(&rig);
        let request = to_circle(&event, &[relay.url()]);
        let mut row = staged(&request);
        row.mark_attempt_started_at(0, 1).expect("a mark");
        store(&rig, row);

        let refusals = rig
            .adapter
            .commit_size_refusals(&request.message, &request.target)
            .await;

        assert!(refusals.is_empty(), "its frame may have left");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_commit_whose_record_cannot_be_read_is_neither_undone_nor_sent() {
        let relay = ScriptedRelay::start();
        let rig = rig(None);
        rig.gate.set(DriveMode::FinishOnly);
        rig.rows.broken.store(true, Ordering::SeqCst);
        let event = change_event(&rig);
        let request = to_circle(&event, &[relay.url()]);

        let refusals = rig
            .adapter
            .commit_size_refusals(&request.message, &request.target)
            .await;
        let held = failure(rig.adapter.publish_commit(request).await);

        assert!(refusals.is_empty());
        assert_eq!(
            (held.kind, held.pre_send),
            (TransportEndpointFailureKind::RetryableUnavailable, true)
        );
        assert_eq!(relay.connections(), 0);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_full_hold_sends_a_commit_and_asks_the_store_nothing() {
        let relay = ScriptedRelay::start();
        let rig = rig(None);
        rig.rows.broken.store(true, Ordering::SeqCst);
        let event = change_event(&rig);
        let request = to_circle(&event, &[relay.url()]);

        let refusals = rig
            .adapter
            .commit_size_refusals(&request.message, &request.target)
            .await;
        let result = rig.adapter.publish_commit(request).await;

        assert!(refusals.is_empty());
        assert_eq!(accepted(&result), 1);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_location_passes_in_a_receive_only_hold() {
        let relay = ScriptedRelay::start();
        let rig = rig(None);
        rig.gate.set(DriveMode::FinishOnly);
        let event = location_event(&rig, rig.clock.secs() + 228);

        let result = rig.adapter.publish(to_circle(&event, &[relay.url()])).await;

        assert_eq!(accepted(&result), 1);
        assert_eq!(relay.published(), vec![event]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_welcome_or_a_proposal_never_sent_waits_for_a_full_hold() {
        let relay = ScriptedRelay::start();
        let rig = rig(None);
        rig.gate.set(DriveMode::FinishOnly);

        let welcome = welcome_event(rig.clock.secs());
        let held = failure(
            rig.adapter
                .publish(to_inbox(&welcome, &[relay.url()]))
                .await,
        );
        assert_eq!((held.reason.as_str(), held.pre_send), (HELD, true));

        // A proposal is marked before the adapter is asked: the mark is not a
        // send.
        let proposal = change_event(&rig);
        let request = to_circle(&proposal, &[relay.url()]);
        let mut row = staged(&request);
        row.mark_attempt_started_at(0, 1).expect("a mark");
        store(&rig, row);
        let held = failure(rig.adapter.publish(request.clone()).await);
        assert_eq!((held.reason.as_str(), held.pre_send), (HELD, true));
        assert_eq!(relay.connections(), 0);
        assert!(rig.gate.take_tally().gate_declined);

        // One a relay already took is finished.
        let two = to_circle(&proposal, &[relay.url(), "wss://relay.example"]);
        let mut row = staged(&two);
        row.mark_target_accepted(1).expect("an acceptance");
        row.mark_attempt_started_at(0, 1).expect("a mark");
        store(&rig, row);
        assert_eq!(accepted(&rig.adapter.publish(request).await), 1);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn nothing_at_all_passes_a_closed_gate() {
        let relay = ScriptedRelay::start();
        let rig = rig(None);
        rig.gate.close();
        assert_eq!(rig.gate.mode(), None);

        let location = location_event(&rig, rig.clock.secs() + 228);
        let ended = failure(
            rig.adapter
                .publish(to_circle(&location, &[relay.url()]))
                .await,
        );
        assert_eq!(ended.kind, TransportEndpointFailureKind::NotExposed);

        let welcome = welcome_event(rig.clock.secs());
        let held = failure(
            rig.adapter
                .publish(to_inbox(&welcome, &[relay.url()]))
                .await,
        );
        assert!(held.pre_send);

        // A commit a relay was sent before, and one never sent.
        let commit = change_event(&rig);
        let request = to_circle(&commit, &[relay.url()]);
        let mut row = staged(&request);
        row.mark_attempt_started_at(0, 1).expect("a mark");
        store(&rig, row);
        assert!(rig
            .adapter
            .commit_size_refusals(&request.message, &request.target)
            .await
            .is_empty());
        assert!(failure(rig.adapter.publish_commit(request.clone()).await).pre_send);
        assert!(failure(rig.adapter.publish(request).await).pre_send);
        let fresh = to_circle(&change_event(&rig), &[relay.url()]);
        let undone = rig
            .adapter
            .commit_size_refusals(&fresh.message, &fresh.target)
            .await;
        assert_eq!(undone[0].kind, TransportEndpointFailureKind::NotExposed);

        assert_eq!(
            rig.relay
                .publish_one(
                    &TransportEndpoint(relay.url().to_owned()),
                    &key_package_event(&rig)
                )
                .await,
            RelayAnswer::NotSent
        );
        assert_eq!(relay.connections(), 0, "no relay was so much as dialled");
    }

    #[test]
    fn key_packages_may_be_published_only_inside_a_pass_of_a_full_hold() {
        let gate = PublishGate::closed();
        assert!(gate.open_for_pass(false).is_none());
        gate.set(DriveMode::FinishOnly);
        assert!(gate.open_for_pass(false).is_none());
        gate.set(DriveMode::Full);
        assert!(!gate.key_packages_may_publish());

        let permit = gate.open_for_pass(true).expect("a full hold");
        assert!(gate.key_packages_may_publish() && gate.hold_replacement());
        // The hold ends under the pass: nothing more is published.
        gate.set(DriveMode::FinishOnly);
        assert!(!gate.key_packages_may_publish());
        gate.set(DriveMode::Full);
        drop(permit);
        assert!(!gate.key_packages_may_publish() && !gate.hold_replacement());
    }

    // ── Lifetimes ────────────────────────────────────────────────────────────

    #[tokio::test(flavor = "multi_thread")]
    async fn a_welcome_is_not_sent_once_95_hours_have_passed_since_its_wrap_was_made() {
        let relay = ScriptedRelay::start();
        let rig = rig(None);
        let welcome = welcome_event(rig.clock.secs());
        let request = to_inbox(&welcome, &[relay.url()]);

        rig.clock.advance(Duration::from_secs(95 * 3_600 - 1));
        assert_eq!(accepted(&rig.adapter.publish(request.clone()).await), 1);
        assert!(!rig.gate.take_tally().welcome_expired);

        rig.clock.advance(Duration::from_secs(1));
        let ended = failure(rig.adapter.publish(request).await);
        assert_eq!(ended.kind, TransportEndpointFailureKind::NotExposed);
        assert_eq!(ended.reason, EXPIRED);
        assert!(rig.gate.take_tally().welcome_expired);
        assert_eq!(relay.offers(), 1);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_welcome_larger_than_haven_sends_is_refused_unsent_as_too_large() {
        let relay = ScriptedRelay::start();
        let rig = rig(None);
        let recipient = Tag::public_key(Keys::generate().public_key());
        let welcome = signed(
            Kind::GiftWrap,
            vec![recipient],
            &"a".repeat(RELAY_EVENT_CAP),
            rig.clock.secs(),
        );

        let ended = failure(
            rig.adapter
                .publish(to_inbox(&welcome, &[relay.url()]))
                .await,
        );

        assert_eq!(ended.kind, TransportEndpointFailureKind::NotExposed);
        assert!(ended.is_size_refusal());
        assert_eq!(relay.connections(), 0);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_location_is_not_sent_when_a_send_could_outlive_its_own_expiration() {
        let relay = ScriptedRelay::start();
        let mut rig = rig(None);
        rig.adapter.location = Budget {
            dial: Duration::from_secs(5),
            answer: Duration::from_secs(5),
            ..unpaced(AMPLE)
        };
        let now = rig.clock.secs();

        // The event's own tag decides: ten seconds is the longest a send
        // takes, and this one has exactly that left.
        let spent = location_event(&rig, now + 10);
        let ended = failure(rig.adapter.publish(to_circle(&spent, &[relay.url()])).await);
        assert_eq!(ended.kind, TransportEndpointFailureKind::NotExposed);
        assert_eq!(ended.reason, EXPIRED);
        assert!(rig.gate.take_tally().expired);
        assert_eq!(relay.connections(), 0);

        let live = location_event(&rig, now + 12);
        assert_eq!(
            accepted(&rig.adapter.publish(to_circle(&live, &[relay.url()])).await),
            1
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_location_that_waited_for_its_relay_past_its_edge_is_not_written() {
        let relay = ScriptedRelay::start();
        let (arrived, first_arrived) = watch::channel(false);
        let (release, released) = watch::channel(false);
        relay.on_publish(move |_| {
            arrived.send_replace(true);
            Verdict::HoldThen(released.clone(), Box::new(Verdict::Keep))
        });
        let mut rig = rig(None);
        rig.adapter.location = Budget {
            dial: Duration::from_secs(5),
            answer: Duration::from_secs(5),
            ..unpaced(AMPLE)
        };
        // Two spellings of one relay: one relay object, one attempt at a time.
        let spelled = format!("{}/", relay.url());
        assert_eq!(
            RelayUrl::parse(relay.url()).ok(),
            RelayUrl::parse(&spelled).ok()
        );
        let event = location_event(&rig, rig.clock.secs() + 12);

        let (taken, waited, ()) = tokio::join!(
            rig.adapter.publish(to_circle(&event, &[relay.url()])),
            rig.adapter.publish(to_circle(&event, &[&spelled])),
            async {
                // Both were begun with two seconds to spare; the second waits
                // for the relay while the first holds it, and three pass.
                let mut first_arrived = first_arrived;
                first_arrived
                    .wait_for(|arrived| *arrived)
                    .await
                    .expect("the relay runs");
                rig.clock.advance(Duration::from_secs(3));
                release.send_replace(true);
            },
        );

        assert_eq!(accepted(&taken), 1);
        let waited = failure(waited);
        assert_eq!(
            (waited.kind, waited.reason.as_str()),
            (TransportEndpointFailureKind::NotExposed, EXPIRED)
        );
        assert_eq!(relay.offers(), 1, "written once, in time");
    }

    // ── A removal is never undone on a refusal ───────────────────────────────

    /// What a refusing relay's answer to the commit `prepare` staged is
    /// reported as.
    async fn refused_commit(
        prepare: impl FnOnce(&Rig, &TransportPublishRequest),
    ) -> TransportEndpointFailure {
        let relay = ScriptedRelay::start();
        relay.on_publish(|_| Verdict::Refuse("blocked: not welcome".to_owned()));
        let rig = rig(None);
        let event = change_event(&rig);
        let request = to_circle(&event, &[relay.url()]);
        prepare(&rig, &request);
        failure(rig.adapter.publish_commit(request).await)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_refused_removal_is_never_reported_as_a_refusal_that_ends_it() {
        use TransportEndpointFailureKind::{PossiblyExposed, TerminalRejected};
        let blocked = Some(TransportEndpointRejectionCategory::Blocked);

        let other = refused_commit(|rig, request| store(rig, staged(request))).await;
        assert_eq!(
            (other.kind, other.rejection_category),
            (TerminalRejected, blocked)
        );

        let named = refused_commit(|rig, request| {
            let mut row = staged(request);
            row.set_host_change("remove_members")
                .expect("a host change");
            store(rig, row);
        })
        .await;
        assert_eq!(
            (named.kind, named.rejection_category),
            (PossiblyExposed, blocked)
        );

        let queued = refused_commit(|rig, request| {
            let intent = MessageId::new(vec![5; 32]);
            let group = GroupId::new(vec![7; 32]);
            let mut row = staged(request);
            row.set_queued_intent(intent.clone())
                .expect("a queued intent");
            store(rig, row);
            locked(&rig.rows.queued).push(QueuedOutboundIntent {
                id: intent,
                group_id: group.clone(),
                intent: SendIntent::RemoveMembers {
                    group_id: group,
                    members: vec![MemberId::new(vec![3; 32])],
                },
                created_at_ms: 1,
                reissue_attempts: 0,
            });
        })
        .await;
        assert_eq!(queued.kind, PossiblyExposed);

        let marked = refused_commit(|rig, request| {
            store(rig, staged(request));
            rig.gate.mark_removal(request.message.id.clone());
        })
        .await;
        assert_eq!(marked.kind, PossiblyExposed);

        // A store that does not answer, or holds no record of the commit, is
        // read as "it is a removal".
        let unread = refused_commit(|rig, _| rig.rows.broken.store(true, Ordering::SeqCst)).await;
        assert_eq!(
            (unread.kind, unread.rejection_category),
            (PossiblyExposed, blocked)
        );
        let recordless = refused_commit(|_, _| {}).await;
        assert_eq!(recordless.kind, PossiblyExposed);
        // So is a record that names a queued change the store cannot list.
        let unlisted = refused_commit(|rig, request| {
            let mut row = staged(request);
            row.set_queued_intent(MessageId::new(vec![5; 32]))
                .expect("a queued intent");
            store(rig, row);
            rig.rows.queue_broken.store(true, Ordering::SeqCst);
        })
        .await;
        assert_eq!(unlisted.kind, PossiblyExposed);
    }

    // ── Routing ──────────────────────────────────────────────────────────────

    #[test]
    fn routing_leaves_out_an_endpoint_haven_does_not_dial_and_keeps_the_rest() {
        let gate = PublishGate::closed();
        let routing = HavenRouting {
            gate: Arc::clone(&gate),
            routes: Arc::default(),
        };
        let listed = endpoints(&[
            "wss://relay.example",
            "ws://plain.example",
            "wss://127.0.0.1",
            "wss://10.0.0.7",
            "not a relay",
            "wss://other.example",
        ]);
        let kept = endpoints(&["wss://relay.example", "wss://other.example"]);
        let group = GroupId::new(vec![7; 32]);
        let member = MemberId::new(vec![2; 32]);
        let event = signed(Kind::MlsGroupMessage, vec![h_tag()], "sealed", 1);
        let to_group = message(
            &event,
            TransportEnvelope::GroupMessage {
                transport_group_id: CIRCLE.to_vec(),
            },
        );
        let to_member = message(
            &event,
            TransportEnvelope::Welcome {
                recipient: member.clone(),
            },
        );

        assert!(matches!(
            routing.publish_target(&to_group),
            Err(TransportRoutingError::MissingGroupRoute)
        ));
        routing.set_circle(
            CIRCLE.to_vec(),
            Some(CircleRoute {
                group: group.clone(),
                relays: listed.clone(),
                retained_since: None,
            }),
        );
        let target = routing.publish_target(&to_group).expect("a route");
        assert_eq!(target.endpoints(), kept);
        assert_eq!(routing.group_subscriptions()[0].endpoints, kept);

        // One acknowledgement, except while a location is being sent for the
        // circle: then every relay answers for itself.
        assert_eq!(routing.required_acks(&target), 1);
        let permit = gate.location_send(CIRCLE.to_vec());
        assert_eq!(routing.required_acks(&target), 2);
        let elsewhere = TransportPublishTarget::Group {
            group_id: group,
            transport_group_id: vec![1; 32],
            endpoints: kept.clone(),
        };
        assert_eq!(routing.required_acks(&elsewhere), 1);
        drop(permit);
        assert_eq!(routing.required_acks(&target), 1);

        let missing = |routing: &HavenRouting| match routing.publish_target(&to_member) {
            Err(TransportRoutingError::MissingInboxRoute(cause)) => Some(cause),
            _ => None,
        };
        assert_eq!(missing(&routing), Some(MissingInboxRouteCause::NoList));
        routing.set_inbox(member.clone(), Vec::new());
        assert_eq!(missing(&routing), Some(MissingInboxRouteCause::EmptyList));
        routing.set_inbox(
            member.clone(),
            endpoints(&["ws://plain.example", "wss://[::1]"]),
        );
        assert_eq!(missing(&routing), Some(MissingInboxRouteCause::NoneUsable));
        routing.set_inbox(member, listed.clone());
        assert_eq!(
            routing
                .publish_target(&to_member)
                .expect("a route")
                .endpoints(),
            kept
        );

        // The account's own relays are the user's choice: a private host
        // stays, plaintext does not.
        routing.set_own(listed.clone(), listed);
        let own = endpoints(&[
            "wss://relay.example",
            "wss://127.0.0.1",
            "wss://10.0.0.7",
            "wss://other.example",
        ]);
        assert_eq!(routing.local_inbox_endpoints(), own);
        assert_eq!(routing.key_package_endpoints(), own);

        routing.set_circle(CIRCLE.to_vec(), None);
        assert!(routing.publish_target(&to_group).is_err());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_target_another_client_chose_that_haven_does_not_dial_is_ended_unsent() {
        let rig = rig(None);
        let event = change_event(&rig);

        let failed = failures(
            rig.adapter
                .publish_commit(to_circle(&event, &["wss://10.0.0.7", "wss://localhost"]))
                .await,
        );

        assert_eq!(failed.len(), 2);
        for failure in failed {
            assert_eq!(failure.kind, TransportEndpointFailureKind::NotExposed);
        }
        // Nor a target that is not `wss`, however it is spelled; and none of
        // them is so much as registered, which is what gets a relay dialled.
        for target in [
            "ws://relay.example",
            "WS://relay.example",
            "ws:relay.example",
            " ws://relay.example",
            "https://relay.example",
            "not a relay",
        ] {
            let failure = failure(
                rig.adapter
                    .publish_commit(to_circle(&event, &[target]))
                    .await,
            );
            assert_eq!(failure.kind, TransportEndpointFailureKind::NotExposed);
            assert!(failure.rejection_category.is_none());
        }
        assert!(rig.relay.client.relays().await.is_empty());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_send_dials_its_target_alone_and_registers_it_with_the_publish_pools_options() {
        let (target, bystander) = (ScriptedRelay::start(), ScriptedRelay::start());
        let answers = AtomicUsize::new(0);
        target.on_publish(move |_| match answers.fetch_add(1, Ordering::SeqCst) {
            1 => Verdict::Refuse("blocked: not here".to_owned()),
            2 => Verdict::HangUp,
            _ => Verdict::Keep,
        });
        let rig = rig(None);
        let client = &rig.relay.client;
        client
            .add_relay(bystander.url())
            .opts(publish_relay_options())
            .await
            .expect("a relay the pool holds and has not dialled");

        // Accepted, refused, cut off, and accepted again on a fresh object.
        for _ in 0..4 {
            let event = change_event(&rig);
            let _ = rig
                .adapter
                .publish_commit(to_circle(&event, &[target.url()]))
                .await;
            let held = client.relay(target.url()).await.ok().flatten();
            let held = held.expect("the send registered its target");
            assert_eq!(
                format!("{:?}", held.opts()),
                format!("{:?}", publish_relay_options())
            );
        }

        assert_eq!(target.connections(), 2);
        let held = client.relay(bystander.url()).await.ok().flatten();
        // The pool's own status, which a dial changes before any socket opens.
        assert_eq!(
            held.expect("still registered").status(),
            RelayStatus::Initialized
        );
        assert_eq!((bystander.connections(), bystander.offers()), (0, 0));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_send_takes_the_object_the_pool_holds_and_does_not_end_it() {
        let relay = ScriptedRelay::start();
        let rig = rig(None);
        let url = RelayUrl::parse(relay.url()).expect("a relay url");
        // As another publish on this pool leaves it: registered, not yet
        // connected.
        let held = fresh_publish_target(&rig.relay.client, &url).await;
        let held = held.expect("the pool registers it");
        let event = change_event(&rig);

        let taken = rig
            .adapter
            .publish_commit(to_circle(&event, &[relay.url()]))
            .await;

        assert_eq!(accepted(&taken), 1);
        assert_eq!(held.status(), RelayStatus::Connected);
        assert_eq!(relay.connections(), 1);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn two_sends_to_one_relay_are_never_under_way_at_once() {
        let relay = ScriptedRelay::start();
        let rig = rig(None);
        let (first, second, third) = (change_event(&rig), change_event(&rig), change_event(&rig));
        let silent = first.id;
        relay.on_publish(move |offered| {
            if offered.id == silent {
                Verdict::KeepSilently
            } else {
                Verdict::Keep
            }
        });
        let endpoint = TransportEndpoint(relay.url().to_owned());
        let send = |event, budget| {
            let checked = Checked::of(event).expect("a signed event");
            rig.relay.send(&endpoint, checked, budget, None)
        };
        let (a, b, c) = (
            send(&first, SILENT),
            send(&second, AMPLE),
            send(&third, AMPLE),
        );
        futures::pin_mut!(a, b, c);

        // The first holds the relay, and the others wait in the order they
        // asked.
        assert!(futures::poll!(&mut a).is_pending());
        assert!(futures::poll!(&mut b).is_pending());
        assert!(futures::poll!(&mut c).is_pending());
        let answers = tokio::join!(a, b, c);

        let taken = Answer::Accepted { duplicate: false };
        assert_eq!(answers, (Answer::Unanswered, taken, taken));
        // The first ended by giving its socket up for good: a send written
        // beside it would have shared that socket, and been cut off with it.
        assert_eq!(relay.connections(), 2);
        let kept = relay.published();
        let later: Vec<_> = kept
            .iter()
            .map(|e| e.id)
            .filter(|id| *id != silent)
            .collect();
        assert_eq!(later, vec![second.id, third.id]);
    }

    // ── A location's quorum ──────────────────────────────────────────────────

    #[tokio::test(flavor = "multi_thread")]
    async fn once_one_relay_took_a_location_the_others_are_not_waited_for() {
        let (quick, slow) = (ScriptedRelay::start(), ScriptedRelay::start());
        // The quick relay's `OK` is held until the slow one holds the frame, so
        // which attempt the grace finds written is not left to chance.
        let (written, slow_holds_it) = watch::channel(false);
        slow.on_publish(move |_| {
            written.send_replace(true);
            Verdict::KeepSilently
        });
        quick
            .on_publish(move |_| Verdict::HoldThen(slow_holds_it.clone(), Box::new(Verdict::Keep)));
        let unanswering = Below::start(Stall::BeforeUpgrade);
        let rig = rig(None);
        let event = location_event(&rig, rig.clock.secs() + 228);
        let _permit = rig.gate.location_send(CIRCLE.to_vec());

        // One request per relay, together, as the runtime sends them. The
        // budgets are a minute: only the quorum's grace ends the other two.
        let (taken, written, dialling) = tokio::join!(
            rig.adapter.publish(to_circle(&event, &[quick.url()])),
            rig.adapter.publish(to_circle(&event, &[slow.url()])),
            rig.adapter.publish(to_circle(&event, &[&unanswering.url])),
        );

        assert_eq!(accepted(&taken), 1);
        let written = failure(written);
        assert_eq!(written.kind, TransportEndpointFailureKind::PossiblyExposed);
        let dialling = failure(dialling);
        assert_eq!(
            (dialling.kind, dialling.pre_send),
            (TransportEndpointFailureKind::RetryableUnavailable, true)
        );
        assert_eq!((quick.offers(), slow.offers()), (1, 1));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_location_one_relay_took_and_another_refused_reports_both() {
        let (taking, refusing) = (ScriptedRelay::start(), ScriptedRelay::start());
        refusing.on_publish(|_| Verdict::Refuse("blocked: not here".to_owned()));
        let mut rig = rig(None);
        // No grace cut: the refusing relay's own answer is what is read.
        rig.adapter.location.grace = AMPLE.answer;
        let event = location_event(&rig, rig.clock.secs() + 228);
        let permit = rig.gate.location_send(CIRCLE.to_vec());

        let (taken, refused) = tokio::join!(
            rig.adapter.publish(to_circle(&event, &[taking.url()])),
            rig.adapter.publish(to_circle(&event, &[refusing.url()])),
        );
        drop(permit);

        assert_eq!(accepted(&taken), 1);
        let refused = failure(refused);
        assert_eq!(
            (refused.kind, refused.rejection_category),
            (
                TransportEndpointFailureKind::TerminalRejected,
                Some(TransportEndpointRejectionCategory::Blocked)
            )
        );
        let tally = rig.gate.take_tally();
        assert!(tally.accepted && tally.refused);
        // One attempt each, and no other.
        assert_eq!((taking.offers(), refusing.offers()), (1, 1));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_wedged_location_target_costs_one_sample_and_the_next_lands() {
        let relay = ScriptedRelay::start();
        let offers = AtomicUsize::new(0);
        let first_offered = std::sync::Arc::new(tokio::sync::Notify::new());
        let signal = std::sync::Arc::clone(&first_offered);
        relay.on_publish(move |_| {
            if offers.fetch_add(1, Ordering::SeqCst) == 0 {
                signal.notify_one();
                Verdict::KeepSilently
            } else {
                Verdict::Keep
            }
        });
        let mut rig = rig(None);
        rig.adapter.location = unpaced(SILENT);
        let send = |rig: &Rig| {
            let event = location_event(rig, rig.clock.secs() + 228);
            to_circle(&event, &[relay.url()])
        };

        let wedged = failure(rig.adapter.publish(send(&rig)).await);
        assert_eq!(wedged.kind, TransportEndpointFailureKind::PossiblyExposed);
        // The silent window is real time, so the relay may count the frame later.
        tokio::time::timeout(Duration::from_secs(30), first_offered.notified())
            .await
            .expect("the wedged frame reached the relay");
        // The next fix, a moment later, goes out on a socket of its own.
        rig.adapter.location = unpaced(AMPLE);
        assert_eq!(accepted(&rig.adapter.publish(send(&rig)).await), 1);
        assert_eq!(relay.offers(), 2, "one frame per sample");
        assert_eq!(relay.connections(), 2, "the wedged socket was given up");
    }

    /// Every attempt of a location runs at once and its one resend follows
    /// them, so this is the longest a send of it can take: the figure its
    /// callers budget for.
    #[test]
    fn a_location_send_takes_no_longer_than_its_callers_are_told() {
        let longest =
            LOCATION_BUDGET.dial + LOCATION_BUDGET.answer + auth_send_ceiling(AUTH_RETRY_ACK);
        assert_eq!(longest, Duration::from_millis(LOCATION_SEND_MS));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_location_is_not_dialled_to_a_relay_whose_dial_just_failed() {
        let closed = Below::start(Stall::Closes);
        let rig = rig(None);
        let endpoint = TransportEndpoint(closed.url.clone());
        let event = location_event(&rig, rig.clock.secs() + 228);
        let checked = Checked::of(&event).expect("a signed event");
        let send = || rig.relay.send(&endpoint, checked, unpaced(SHORT), None);

        assert_eq!(send().await, Answer::NotSent(Unsent::Unreachable));
        rig.clock
            .advance(redial_delay(0, 0).saturating_sub(Duration::from_secs(1)));
        assert_eq!(send().await, Answer::NotSent(Unsent::Unreachable));
        assert_eq!(
            closed.dials.load(Ordering::SeqCst),
            1,
            "remembered, not dialled"
        );

        rig.clock.advance(Duration::from_secs(1));
        assert_eq!(send().await, Answer::NotSent(Unsent::Unreachable));
        assert_eq!(closed.dials.load(Ordering::SeqCst), 2);
    }

    // ── The authenticated resend ─────────────────────────────────────────────

    /// A relay that answers an anonymous write `auth-required:`, challenges
    /// the identity connection's first write, and gives `then` to the write
    /// that follows authentication.
    fn auth_wall(then: fn() -> Verdict) -> ScriptedRelay {
        let relay = ScriptedRelay::start();
        relay.accept_auth();
        let offers = AtomicUsize::new(0);
        relay.on_publish(move |event| match offers.fetch_add(1, Ordering::SeqCst) {
            0 => Verdict::Refuse("auth-required: sign in".to_owned()),
            1 => Verdict::Frames(vec![
                serde_json::json!(["OK", event.id.to_hex(), false, "auth-required: sign in"])
                    .to_string(),
                serde_json::json!(["AUTH", "challenge"]).to_string(),
            ]),
            _ => then(),
        });
        relay
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_relay_that_asks_for_authentication_is_sent_the_same_event_once_more_as_the_identity()
    {
        let relay = auth_wall(|| Verdict::Keep);
        let identity = Keys::generate();
        let rig = rig(Some(&identity));
        let event = change_event(&rig);

        let result = rig
            .adapter
            .publish_commit(to_circle(&event, &[relay.url()]))
            .await;

        assert_eq!(accepted(&result), 1);
        assert_eq!(relay.published(), vec![event], "the same event, as signed");
        // One anonymous frame, one to draw the challenge, one authenticated.
        assert_eq!(relay.offers(), 3);
        assert_eq!(
            relay.connections(),
            2,
            "the resend rides a connection of its own"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_location_resend_that_waited_for_its_relay_past_its_edge_is_not_made() {
        let relay = auth_wall(|| Verdict::Keep);
        let identity = Keys::generate();
        let rig = rig(Some(&identity));
        let ceiling = auth_send_ceiling(AUTH_RETRY_ACK).as_secs();
        let event = location_event(&rig, rig.clock.secs() + ceiling + 2);
        let checked = Checked::of(&event).expect("a signed event");
        let endpoint = TransportEndpoint(relay.url().to_owned());
        let url = RelayUrl::parse(relay.url()).expect("a relay url");
        let turn = Arc::clone(&locked(&rig.relay.relays).entry(url).or_default().turn);
        let held = turn.lock().await;

        // Begun with time to spare, it waits for another send to the relay
        // while three seconds pass.
        let (answer, ()) = tokio::join!(rig.relay.resend(&endpoint, checked), async {
            rig.clock.advance(Duration::from_secs(3));
            drop(held);
        });

        assert_eq!(
            answer,
            Answer::Refused {
                category: TransportEndpointRejectionCategory::AuthRequired,
                clock: None
            },
            "the anonymous refusal stands"
        );
        assert_eq!(relay.connections(), 0, "no identity connection was made");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_resend_the_relay_refuses_or_never_answers_is_classified_by_what_it_proved() {
        let identity = Keys::generate();

        let refusing = auth_wall(|| Verdict::Refuse("restricted: not a member".to_owned()));
        let rig = rig(Some(&identity));
        let event = change_event(&rig);
        let request = to_circle(&event, &[refusing.url()]);
        store(&rig, staged(&request));
        let refused = failure(rig.adapter.publish_commit(request).await);
        assert_eq!(refused.kind, TransportEndpointFailureKind::TerminalRejected);
        assert_eq!(
            refused.rejection_category,
            Some(TransportEndpointRejectionCategory::AuthRequired)
        );

        let cutting = auth_wall(|| Verdict::HangUp);
        let event = change_event(&rig);
        let unanswered = failure(
            rig.adapter
                .publish_commit(to_circle(&event, &[cutting.url()]))
                .await,
        );
        assert_eq!(
            unanswered.kind,
            TransportEndpointFailureKind::PossiblyExposed
        );
        assert_eq!(cutting.offers(), 3);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn without_an_identity_an_auth_required_answer_is_a_refusal_and_nothing_is_resent() {
        let relay = auth_wall(|| Verdict::Keep);
        let rig = rig(None);
        let event = change_event(&rig);
        let request = to_circle(&event, &[relay.url()]);
        store(&rig, staged(&request));

        let refused = failure(rig.adapter.publish_commit(request).await);

        assert_eq!(refused.kind, TransportEndpointFailureKind::TerminalRejected);
        assert_eq!(relay.offers(), 1);
        assert_eq!(relay.connections(), 1);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_location_or_a_welcome_another_relay_took_is_not_resent_as_the_identity() {
        let identity = Keys::generate();
        let mut rig = rig(Some(&identity));
        // No grace cut here: the walled relay's own answer is what is read.
        rig.adapter.location.grace = AMPLE.answer;

        let (open, walled) = (ScriptedRelay::start(), auth_wall(|| Verdict::Keep));
        // The open relay answers only once the walled relay's anonymous
        // attempt has ended: the send it is part of is still under way then.
        let (release, released) = watch::channel(false);
        open.on_publish(move |_| Verdict::HoldThen(released.clone(), Box::new(Verdict::Keep)));
        let location = location_event(&rig, rig.clock.secs() + 228);
        let permit = rig.gate.location_send(CIRCLE.to_vec());
        let send = rig.gate.location_for(&CIRCLE).expect("the permit's send");
        let (taken, refused, ()) = tokio::join!(
            rig.adapter.publish(to_circle(&location, &[open.url()])),
            rig.adapter.publish(to_circle(&location, &[walled.url()])),
            async {
                let mut in_flight = send.in_flight.1.clone();
                in_flight
                    .wait_for(|count| *count == 1)
                    .await
                    .expect("the send is held");
                release.send_replace(true);
            },
        );
        drop(permit);
        assert_eq!(accepted(&taken), 1);
        assert_eq!(
            failure(refused).kind,
            TransportEndpointFailureKind::TerminalRejected
        );
        assert_eq!(
            walled.offers(),
            1,
            "the identity was not shown to the relay"
        );

        let (open, walled) = (ScriptedRelay::start(), auth_wall(|| Verdict::Keep));
        let welcome = welcome_event(rig.clock.secs());
        let result = rig
            .adapter
            .publish(to_inbox(&welcome, &[open.url(), walled.url()]))
            .await;
        assert_eq!(accepted(&result), 1);
        assert_eq!(failures(result).len(), 1);
        assert_eq!(walled.offers(), 1);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_location_no_relay_took_is_resent_once_and_only_while_it_can_end_in_time() {
        let identity = Keys::generate();
        let rig = rig(Some(&identity));

        let walled = auth_wall(|| Verdict::Keep);
        let location = location_event(&rig, rig.clock.secs() + 228);
        let permit = rig.gate.location_send(CIRCLE.to_vec());
        let result = rig
            .adapter
            .publish(to_circle(&location, &[walled.url()]))
            .await;
        drop(permit);
        assert_eq!(accepted(&result), 1);
        assert_eq!(walled.offers(), 3);

        // Too close to its expiration for a resend to end before it.
        let walled = auth_wall(|| Verdict::Keep);
        let ceiling = auth_send_ceiling(AUTH_RETRY_ACK).as_secs();
        let closing = location_event(&rig, rig.clock.secs() + ceiling);
        let mut rig = rig;
        rig.adapter.location = Budget {
            dial: Duration::from_secs(1),
            answer: Duration::from_secs(1),
            ..unpaced(AMPLE)
        };
        let permit = rig.gate.location_send(CIRCLE.to_vec());
        let result = rig
            .adapter
            .publish(to_circle(&closing, &[walled.url()]))
            .await;
        drop(permit);
        assert_eq!(accepted(&result), 0);
        assert_eq!(walled.offers(), 1);

        // And never outside a send the host marked: nothing says no other
        // relay took it.
        let walled = auth_wall(|| Verdict::Keep);
        let unmarked = location_event(&rig, rig.clock.secs() + 228);
        let result = rig
            .adapter
            .publish(to_circle(&unmarked, &[walled.url()]))
            .await;
        assert_eq!(accepted(&result), 0);
        assert_eq!(walled.offers(), 1);
    }

    // ── The rest of the trait ────────────────────────────────────────────────

    #[tokio::test(flavor = "multi_thread")]
    async fn the_adapter_fabricates_no_delivery_reads_nothing_back_and_measures_the_sent_bytes() {
        let rig = rig(None);
        let event = change_event(&rig);
        let request = to_circle(&event, &["wss://relay.example", "wss://other.example"]);

        assert!(matches!(rig.adapter.receive().await, Ok(None)));
        let read = rig
            .adapter
            .read_back(
                &request.account_id,
                &request.message,
                request.target.endpoints(),
            )
            .await;
        assert_eq!(read, vec![TransportReadBack::NoAnswer; 2]);
        assert_eq!(
            rig.adapter.event_len(&request.message),
            Some(event.as_json().len())
        );
        assert_eq!(
            rig.adapter
                .event_size_limits()
                .max_event_bytes(&request.target.endpoints()[0]),
            Some(RELAY_EVENT_CAP)
        );
        assert_eq!(
            rig.adapter
                .cached_relay_pow_difficulty(&request.target.endpoints()[0]),
            None
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn one_request_for_several_relays_writes_one_frame_to_each_and_answers_for_each() {
        let (taking, refusing) = (ScriptedRelay::start(), ScriptedRelay::start());
        refusing.on_publish(|_| Verdict::Refuse("blocked: no".to_owned()));
        let rig = rig(None);
        let welcome = welcome_event(rig.clock.secs());

        let report = rig
            .adapter
            .publish(to_inbox(&welcome, &[refusing.url(), taking.url()]))
            .await
            .expect("one relay took it");

        assert_eq!(report.accepted.len(), 1);
        assert_eq!(report.accepted[0].endpoint.as_str(), taking.url());
        assert_eq!(report.failed.len(), 1);
        assert_eq!(report.failed[0].endpoint.as_str(), refusing.url());
        assert_eq!((taking.offers(), refusing.offers()), (1, 1));
    }
}
