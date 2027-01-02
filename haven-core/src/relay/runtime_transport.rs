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
//! publish client this module is handed, which answers no NIP-42 challenge,
//! and nothing is sent again as the identity: `auth-required:` is that relay's
//! final refusal of a commit, and a Welcome it refuses is offered to it again,
//! anonymously (owner-directed 2026-12-19, tracker T-AUTH-TERMINAL; Security
//! Rule 16). Every event is held to `Event::verify()` before it is written
//! ([`Checked`]).
//!
//! Nothing here formats a relay URL, an id or anything a relay wrote: a relay's
//! `OK` text is read once, by [`read_ok`], and dropped there, and every reason
//! handed to MDK is one of this module's fixed strings (Security Rule 15).

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::future::IntoFuture;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::Duration;

use async_trait::async_trait;
use cgka_traits::engine::SendIntent;
use cgka_traits::transport::{TransportEnvelope, TransportMessage};
use cgka_traits::{
    EventSizeClass, EventSizeLimits, FanoutMlsState, FanoutTargetStatus, GroupId, MemberId,
    MessageId, MonotonicClock, OutboundFanout, OutboundFanoutStorage, OutboundIntentStorage,
    QueuedOutboundIntent, StorageResult, Timestamp, TransportAccountActivation, TransportAdapter,
    TransportAdapterError, TransportDelivery, TransportEndpoint, TransportEndpointAckKind,
    TransportEndpointFailure, TransportEndpointFailureKind, TransportEndpointReceipt,
    TransportEndpointRejectionCategory, TransportGroupSubscription, TransportGroupSync,
    TransportPublishFailure, TransportPublishReport, TransportPublishRequest,
    TransportPublishTarget, TransportReadBack, WallClock,
};
use futures::future::{join_all, FusedFuture};
use futures::FutureExt;
use marmot_session::{
    KeyPackagePublishError, KeyPackagePublishReceipt, MissingInboxRouteCause,
    TransportRoutingError, TransportRoutingPolicy,
};
use nostr::message::MachineReadablePrefix;
use nostr::prelude::{Event, EventId, Kind, RelayUrl};
use nostr_sdk::prelude::{Client, Relay, RelayStatus};
use storage_sqlite::SqliteAccountStorage;
use tokio::sync::watch;
use transport_nostr_peeler::NostrTransportEvent;

use super::clock_skew::{classify_clock_refusal, on_this_clock, DeviceClockComplaint};
use super::live_sync::repair::redial_delay;
use super::manager::{
    foreign_relay_dialable, fresh_publish_target, write_event, Written, CONNECTION_TIMEOUT,
    LOCATION_ACK_WINDOW,
};
use super::send_pool::SendPool;
use super::url_norm::may_dial;
use crate::nostr::mls::CommitNotes;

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
    /// of its user, and for a press of Leave wherever the app is by then.
    Full,
    /// Finishes what was begun and begins nothing: for a caller the operating
    /// system may end at any moment — a background burst, a session nobody
    /// has claimed the foreground for.
    ///
    /// A location is sent. A commit a relay has been sent before, or a
    /// proposal one was while its circle is at the epoch it was made for, is
    /// sent again, the same bytes. A commit the ENGINE made and never sent
    /// is undone before any relay is asked, and the engine makes it again at a
    /// later advance. A change the user asked for, a proposal or a Welcome
    /// never sent waits, unsent, for a [`Full`](Self::Full) hold, and so does
    /// a commit whose record cannot be read.
    FinishOnly,
}

const CLOSED: u8 = 0;
const FINISH_ONLY: u8 = 1;
const FULL: u8 = 2;
const BACKGROUND: u8 = 3;

/// What a background hold may send, as its plane read it (owner-directed
/// 2026-12-19).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackgroundSends {
    /// Haven would be allowed to restart sharing by itself.
    pub permitted: bool,
    /// How long the operating system leaves the plane, from the hold's start;
    /// `None` where no window applies.
    pub window: Option<Duration>,
    /// [`SendsLatch::epoch`], read before `permitted` was: a latch that lands
    /// after the read cuts the hold, however long it waited for the host.
    pub epoch: u64,
}

impl BackgroundSends {
    /// What the hold of a call given the token `epoch` may send while it only
    /// receives: again what a relay was already sent, and nothing once the
    /// latch has moved past the token.
    #[must_use]
    pub const fn receive_only(epoch: u64) -> Self {
        Self {
            permitted: false,
            window: None,
            epoch,
        }
    }
}

/// Ends every background hold's sends.
///
/// The user turned background sharing off, answered "Not now", came back to
/// the app, or the operating system's window ended. One per process, so a
/// latch that lands while no session is installed still counts against every
/// token read before it.
#[derive(Default)]
pub struct SendsLatch(AtomicU64);

impl SendsLatch {
    /// Cuts every hold whose token was read before this call.
    pub fn end(&self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }

    /// The token a plane reads before its permission.
    #[must_use]
    pub fn epoch(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

/// A background hold's [`BackgroundSends`], its window as an instant.
#[derive(Clone, Copy)]
struct Window {
    permitted: bool,
    epoch: u64,
    ends_at: Option<Duration>,
}

/// What one circle's relays last said of its commits.
struct RefusedCommit {
    /// The commit they said it of.
    id: Option<MessageId>,
    /// The commits refused since one was acknowledged; none, once `id` was.
    in_a_row: u32,
    /// The uptime before which the engine's next one is not sent.
    until: Duration,
}

/// How long the engine's next commit for a circle waits after the first
/// refusal, doubling to [`RETRY_MAX`].
const REFUSED_COMMIT_BASE: Duration = Duration::from_mins(1);

/// How a commit was let go during the hold in progress.
#[derive(Clone, Copy, PartialEq, Eq)]
enum LetGo {
    /// By a [`DriveMode::Full`] answer: written even if the hold is cut before
    /// its send.
    Admitted,
    /// Found already sent: the same bytes again, while the hold is not cut.
    Resend,
}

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

/// What relays have said of this device's changes since an outcome last told
/// the app one was acknowledged. Kept across holds: a sweep has no outcome
/// that says so.
#[derive(Default)]
struct ChangeWord {
    /// A relay acknowledged one, and none has been refused over the clock
    /// since.
    accepted: bool,
    /// The last word on a commit or a proposal was a refusal over the clock.
    change_refused: bool,
    /// The same of a Welcome.
    welcome_refused: bool,
}

/// One location send in progress: what its relays share.
pub(crate) struct LocationSend {
    /// The circle's transport group id.
    circle: Vec<u8>,
    /// See [`PublishGate::location_send`].
    sends_epoch: u64,
    /// A relay acknowledged it: the half that says so, and the half each
    /// waiter reads through.
    accepted: (watch::Sender<bool>, watch::Receiver<bool>),
}

/// Why the last maintenance pass a hold might have made did not run.
///
/// The account's `KeyPackage` upkeep and every retry of an owed Welcome wait
/// with it. Fieldless: what the user is told is fixed copy chosen by the
/// variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaintenanceStopped {
    /// A Welcome is owed that is not known to be of a circle a row names, and
    /// it could not be withdrawn, or the rows or what is owed not be read
    /// ([`crate::relay::fanout::Publishing::withdraw_unwanted_welcomes`]).
    WelcomeUnnamed,
    /// What the runtime handed back at the session's open is not taken in
    /// yet, so a group may still be without the row it is owed.
    RecoveryOwed,
}

/// What the hold in progress may put on the wire. One per session, shared by
/// the host, the adapter, the routing policy and [`OneRelay`].
///
/// It starts closed, and closed nothing is written to any relay: the host
/// opens it for each hold ([`set`](Self::set),
/// [`set_background`](Self::set_background)) and closes it when the session
/// stops ([`close`](Self::close)).
pub struct PublishGate {
    /// Written through the first half, read and waited on through the second.
    state: (watch::Sender<u8>, watch::Receiver<u8>),
    maintenance: AtomicBool,
    background: Mutex<Option<Window>>,
    latch: Arc<SendsLatch>,
    uptime: Arc<dyn MonotonicClock>,
    location: Mutex<Option<Arc<LocationSend>>>,
    /// Commits this hold has let go, before the attempt in progress was
    /// marked on their record.
    cleared: Mutex<HashMap<MessageId, LetGo>>,
    /// Queued changes, by intent, with their circle, whose drained commit a
    /// relay refused `auth-required:`. MDK undoes a commit every relay so
    /// refused and keeps its queued change, with no record of why: only this
    /// says it will be refused again. Kept across holds until the fold that
    /// settles each forgets it; at most one per queued change.
    refused_drains: Mutex<HashMap<MessageId, GroupId>>,
    /// The holds a removal the user asked for owes its circle that could not
    /// be written: the member it named, or `None` for everyone a withdrawn
    /// commit had taken out, whom only the notes name. Kept across holds
    /// until written; memory only.
    owed_holds: Mutex<HashSet<(GroupId, Option<MemberId>)>>,
    /// The removals the user asked for, by what they are kept as, with their
    /// circle, that were not made and whose record of whom they named could
    /// not be read then. Kept across holds until it is read; memory only.
    unread_holds: Mutex<HashSet<(GroupId, MessageId)>>,
    /// The circles whose engine-made commit a relay refused since the last
    /// acknowledgement of one of theirs. Kept across holds; memory only, as
    /// the auth wall is: the first after a restart learns it again.
    refused_commits: Mutex<HashMap<GroupId, RefusedCommit>>,
    /// The circles whose user pressed Leave, with the first commit the engine
    /// has since had a sending hold offer; `None` until it has.
    leave_commits: Mutex<HashMap<GroupId, Option<MessageId>>>,
    tally: Mutex<CallTally>,
    change_word: Mutex<ChangeWord>,
    /// What refusals of each `KeyPackage` publication of this hold said about
    /// this device's clock. Apart from the tally, which [`crate::relay::fanout`]
    /// reads as a change's own.
    key_package_clocks: Mutex<HashMap<EventId, DeviceClockComplaint>>,
    /// Kept across holds: the last answer stands until the next.
    maintenance_stopped: Mutex<Option<MaintenanceStopped>>,
}

/// The room a background hold must have left to begin a first transmission:
/// one change attempt, the longest single send.
pub const FIRST_SEND_ROOM: Duration = CHANGE_BUDGET.dial.saturating_add(CHANGE_BUDGET.answer);
const _: () = assert!(
    FIRST_SEND_ROOM.as_millis()
        >= LOCATION_BUDGET
            .dial
            .saturating_add(LOCATION_BUDGET.answer)
            .as_millis()
);

impl PublishGate {
    /// A gate through which nothing passes yet. `uptime` measures a
    /// background hold's window and `latch` is the process's.
    #[must_use]
    pub fn closed(uptime: Arc<dyn MonotonicClock>, latch: Arc<SendsLatch>) -> Arc<Self> {
        Arc::new(Self {
            state: watch::channel(CLOSED),
            maintenance: AtomicBool::new(false),
            background: Mutex::new(None),
            latch,
            uptime,
            location: Mutex::new(None),
            cleared: Mutex::new(HashMap::new()),
            refused_drains: Mutex::new(HashMap::new()),
            owed_holds: Mutex::new(HashSet::new()),
            unread_holds: Mutex::new(HashSet::new()),
            refused_commits: Mutex::new(HashMap::new()),
            leave_commits: Mutex::new(HashMap::new()),
            tally: Mutex::new(CallTally::default()),
            change_word: Mutex::new(ChangeWord::default()),
            key_package_clocks: Mutex::new(HashMap::new()),
            maintenance_stopped: Mutex::new(None),
        })
    }

    /// What stops the maintenance passes, as the last one asked found it;
    /// `None` when nothing does.
    #[must_use]
    pub fn maintenance_stopped(&self) -> Option<MaintenanceStopped> {
        *locked(&self.maintenance_stopped)
    }

    pub(crate) fn note_maintenance_stopped(&self, stopped: Option<MaintenanceStopped>) {
        *locked(&self.maintenance_stopped) = stopped;
    }

    /// Opens the gate for a hold in `mode`, and starts its tally.
    pub fn set(&self, mode: DriveMode) {
        self.begin(match mode {
            DriveMode::Full => FULL,
            DriveMode::FinishOnly => FINISH_ONLY,
        });
    }

    /// Opens the gate for a background hold, and starts its tally. What it
    /// may send is decided at every call ([`mode`](Self::mode)).
    pub fn set_background(&self, sends: BackgroundSends) {
        *locked(&self.background) = Some(Window {
            permitted: sends.permitted,
            epoch: sends.epoch,
            ends_at: sends
                .window
                .map(|window| self.uptime.elapsed().saturating_add(window)),
        });
        self.begin(BACKGROUND);
    }

    /// Closes the gate: the session has stopped, and nothing is written to a
    /// relay until a hold opens it again.
    pub fn close(&self) {
        self.begin(CLOSED);
    }

    /// Closes the gate on the hold in progress, for a stop of the session,
    /// which waits for no relay: a send under way ends at once, not sent
    /// before its frame may have left and possibly exposed after, and the
    /// hold begins no other. What it has tallied stands, and the next hold
    /// sends as any does.
    pub(crate) fn stop_sends(&self) {
        self.state.0.send_replace(CLOSED);
    }

    /// Resolves once the gate is closed.
    async fn closing(&self) {
        // The sender is this gate's own, so the channel cannot close.
        let mut state = self.state.1.clone();
        let _ = state.wait_for(|state| *state == CLOSED).await;
    }

    fn state(&self) -> u8 {
        *self.state.1.borrow()
    }

    fn begin(&self, state: u8) {
        self.state.0.send_replace(state);
        locked(&self.cleared).clear();
        *locked(&self.tally) = CallTally::default();
        locked(&self.key_package_clocks).clear();
    }

    /// The mode of the hold in progress, read anew at every call; `None` while
    /// the gate is closed.
    ///
    /// A background hold is [`DriveMode::Full`] only while it is permitted,
    /// not cut by the latch, and has [`FIRST_SEND_ROOM`] left of its window;
    /// otherwise it receives and re-sends as a receive-only hold does.
    #[must_use]
    pub fn mode(&self) -> Option<DriveMode> {
        match self.state() {
            FULL => Some(DriveMode::Full),
            FINISH_ONLY => Some(DriveMode::FinishOnly),
            BACKGROUND => Some(if self.background_may_send() {
                DriveMode::Full
            } else {
                DriveMode::FinishOnly
            }),
            _ => None,
        }
    }

    fn background_may_send(&self) -> bool {
        let Some(window) = *locked(&self.background) else {
            return false;
        };
        window.permitted
            && window.epoch == self.latch.epoch()
            && window.ends_at.is_none_or(|ends_at| {
                ends_at.saturating_sub(self.uptime.elapsed()) >= FIRST_SEND_ROOM
            })
    }

    /// Whether the hold in progress is a full hold of its own: never a
    /// background wake's, however much that one may send.
    #[must_use]
    pub(crate) fn in_front(&self) -> bool {
        self.state() == FULL
    }

    /// Whether the background hold in progress has been cut by the latch,
    /// permitted or not: it then sends nothing it had not let go already.
    #[must_use]
    pub fn cut_short(&self) -> bool {
        self.state() == BACKGROUND
            && locked(&self.background).is_none_or(|window| window.epoch != self.latch.epoch())
    }

    /// The process's token ([`SendsLatch::epoch`]).
    #[must_use]
    pub fn sends_epoch(&self) -> u64 {
        self.latch.epoch()
    }

    /// Whether the user, or the operating system, has ended sends since
    /// `sends_epoch` was read ([`SendsLatch::end`]; tracker `T-SEAL-STOP`).
    #[must_use]
    pub fn ended_since(&self, sends_epoch: u64) -> bool {
        self.latch.epoch() != sends_epoch
    }

    /// Lets a maintenance pass publish `KeyPackage`s until the permit is
    /// dropped. `None` unless the hold is [`DriveMode::Full`].
    #[must_use]
    pub fn open_for_pass(self: &Arc<Self>) -> Option<PassPermit> {
        (self.mode() == Some(DriveMode::Full)).then(|| {
            self.maintenance.store(true, Ordering::SeqCst);
            PassPermit(Arc::clone(self))
        })
    }

    /// Whether a `KeyPackage` may be published now: only inside a maintenance
    /// pass while the hold is [`DriveMode::Full`].
    #[must_use]
    pub fn key_packages_may_publish(&self) -> bool {
        self.mode() == Some(DriveMode::Full) && self.maintenance.load(Ordering::SeqCst)
    }

    /// Marks the location send about to be made for the circle whose
    /// transport group id is `circle`, until the permit is dropped: every
    /// relay of the circle is then asked for its own answer, and its relays
    /// share what the send's quorum needs.
    ///
    /// `sends_epoch` is the token the caller read before its permission: once
    /// the latch has moved past it ([`Self::ended_since`]) no relay is
    /// written to.
    #[must_use]
    pub fn location_send(self: &Arc<Self>, circle: Vec<u8>, sends_epoch: u64) -> LocationPermit {
        *locked(&self.location) = Some(Arc::new(LocationSend {
            circle,
            sends_epoch,
            accepted: watch::channel(false),
        }));
        LocationPermit(Arc::clone(self))
    }

    /// The tally of the hold so far, which starts over.
    #[must_use]
    pub fn take_tally(&self) -> CallTally {
        std::mem::take(&mut *locked(&self.tally))
    }

    /// Whether a relay has acknowledged a commit or a proposal of this
    /// device's since this was last asked, or a Welcome when a Welcome was
    /// what the clock was blamed for, with no change refused over the clock
    /// after it, in the order the answers arrived: what ends a complaint about
    /// the clock.
    #[must_use]
    pub fn take_change_accepted(&self) -> bool {
        std::mem::take(&mut locked(&self.change_word).accepted)
    }

    /// Keeps what one request of a change's says for
    /// [`Self::take_change_accepted`]. A request may name several relays, as
    /// MDK's does for a Welcome's route it does not split, and its answers
    /// come back together: a refusal over the clock among them stands.
    fn note_change_word(&self, class: Class, taken: bool, clock_refused: bool) {
        let mut word = locked(&self.change_word);
        match class {
            Class::Location { .. } => {}
            // A wrap is dated up to two days back, so a relay that takes one
            // says nothing of the clock but to what a Welcome was refused for.
            Class::Welcome => {
                if taken && std::mem::take(&mut word.welcome_refused) && !word.change_refused {
                    word.accepted = true;
                }
                if clock_refused {
                    word.accepted = false;
                    word.welcome_refused = true;
                }
            }
            Class::Commit | Class::Proposal => {
                if taken {
                    *word = ChangeWord {
                        accepted: true,
                        ..ChangeWord::default()
                    };
                }
                if clock_refused {
                    word.accepted = false;
                    word.change_refused = true;
                }
            }
        }
    }

    fn note_key_package_clock(&self, publication: EventId, complaint: DeviceClockComplaint) {
        locked(&self.key_package_clocks)
            .entry(publication)
            .and_modify(|held| *held = held.merge(complaint))
            .or_insert(complaint);
    }

    /// What refusals said about this device's clock for each `KeyPackage`
    /// publication of the hold so far, which starts over. A relay may have
    /// taken the same publication.
    pub(crate) fn take_key_package_clocks(&self) -> HashMap<EventId, DeviceClockComplaint> {
        std::mem::take(&mut *locked(&self.key_package_clocks))
    }

    /// The queued changes a relay refused a drained commit of for
    /// authentication, each with its circle, that no fold has settled.
    #[must_use]
    pub fn refused_drains(&self) -> Vec<(GroupId, MessageId)> {
        locked(&self.refused_drains)
            .iter()
            .map(|(intent, group)| (group.clone(), intent.clone()))
            .collect()
    }

    /// Whether one of [`refused_drains`](Self::refused_drains) is `group`'s.
    #[must_use]
    pub fn holds_refused_drain(&self, group: &GroupId) -> bool {
        locked(&self.refused_drains)
            .values()
            .any(|held| held == group)
    }

    /// Forgets the queued change `intent` of
    /// [`refused_drains`](Self::refused_drains): it has been settled.
    pub fn forget_refused_drain(&self, intent: &MessageId) {
        locked(&self.refused_drains).remove(intent);
    }

    /// Owes `group` the hold for `member` that could not be written; `None`
    /// for everyone a withdrawn commit had taken out.
    pub fn owe_hold(&self, group: &GroupId, member: Option<&MemberId>) {
        locked(&self.owed_holds).insert((group.clone(), member.cloned()));
    }

    /// The holds owed and not yet written.
    #[must_use]
    pub fn owed_holds(&self) -> Vec<(GroupId, Option<MemberId>)> {
        locked(&self.owed_holds).iter().cloned().collect()
    }

    /// Ends the hold `group` is owed for `member`: it was written, or there
    /// is nobody to hold for.
    pub fn end_owed_hold(&self, group: &GroupId, member: Option<&MemberId>) {
        locked(&self.owed_holds).remove(&(group.clone(), member.cloned()));
    }

    /// Owes `group` the hold for whom `removal`, which was not made, named:
    /// its record could not be read.
    pub fn owe_unread_hold(&self, group: &GroupId, removal: &MessageId) {
        locked(&self.unread_holds).insert((group.clone(), removal.clone()));
    }

    /// The removals not made whose record is still to be read, each with its
    /// circle.
    #[must_use]
    pub fn unread_holds(&self) -> Vec<(GroupId, MessageId)> {
        locked(&self.unread_holds).iter().cloned().collect()
    }

    /// Ends what `group` is owed for `removal`: its record was read, or the
    /// removal was made after all.
    pub fn end_unread_hold(&self, group: &GroupId, removal: &MessageId) {
        locked(&self.unread_holds).remove(&(group.clone(), removal.clone()));
    }

    /// The uptime at which the wait ends that a refusal of an engine-made
    /// commit of `group` began; `None` when none runs (T-REFUSED-REMAKE).
    ///
    /// Until then no other commit the engine makes for the circle by itself
    /// is sent. What the user presses waits for none: a change is not the
    /// engine's, and a leave ends the wait ([`Self::press_leave`]).
    #[must_use]
    pub fn commit_wait(&self, group: &GroupId) -> Option<Duration> {
        locked(&self.refused_commits)
            .get(group)
            .map(|refused| refused.until)
            .filter(|until| self.uptime.elapsed() < *until)
    }

    /// Whether the commit `id` of `group` waits for [`Self::commit_wait`] to
    /// end: never the one whose refusal began it, which the relays not asked
    /// yet may still take.
    fn waits_to_commit(&self, group: &GroupId, id: &MessageId) -> bool {
        self.commit_wait(group).is_some()
            && locked(&self.refused_commits)
                .get(group)
                .is_some_and(|refused| refused.id.as_ref() != Some(id))
    }

    /// Ends the wait of `group` for the user's leave, and has the next commit
    /// the engine makes for it offered to every relay: MDK records an admin's
    /// step-down as its own, and may make it in a later hold (T-REFUSED-REMAKE).
    pub fn press_leave(&self, group: &GroupId) {
        self.end_commit_wait(group);
        locked(&self.leave_commits).insert(group.clone(), None);
    }

    /// Drops what [`Self::press_leave`] marked: the leave of `group` ended.
    pub fn forget_leave(&self, group: &GroupId) {
        locked(&self.leave_commits).remove(group);
    }

    /// Whether a leave of `group` is marked, whatever it has let through.
    #[cfg(test)]
    pub(crate) fn marks_leave(&self, group: &GroupId) -> bool {
        locked(&self.leave_commits).contains_key(group)
    }

    /// Whether the commit `id` of `group` is the one [`Self::press_leave`]
    /// let through: the first asked about in a hold that may send. One made
    /// again after it is paced.
    fn is_leave_commit(&self, group: &GroupId, id: &MessageId) -> bool {
        self.mode() == Some(DriveMode::Full)
            && locked(&self.leave_commits)
                .get_mut(group)
                .is_some_and(|offered| offered.get_or_insert_with(|| id.clone()) == id)
    }

    /// Ends the wait of `group`, if one runs: the user has asked for
    /// something of the circle, which MDK may make only after, or as part of,
    /// what the wait holds. A refusal after it waits twice as long still.
    pub fn end_commit_wait(&self, group: &GroupId) {
        if let Some(refused) = locked(&self.refused_commits).get_mut(group) {
            refused.until = Duration::ZERO;
        }
    }

    /// Records what the relays said of the commit `id` of `group`: an
    /// acknowledgement ends the wait, and a refusal of one the engine made
    /// begins it from now, twice as long for each commit refused in a row.
    // One update, under the lock from first read to last write.
    #[allow(clippy::significant_drop_tightening)]
    fn note_commit(&self, group: &GroupId, id: &MessageId, accepted: bool) {
        let now = self.uptime.elapsed();
        let mut refused = locked(&self.refused_commits);
        let kept = refused.entry(group.clone()).or_insert(RefusedCommit {
            id: None,
            in_a_row: 0,
            until: Duration::ZERO,
        });
        let told = kept.id.as_ref() == Some(id);
        kept.id = Some(id.clone());
        if accepted {
            (kept.in_a_row, kept.until) = (0, Duration::ZERO);
        } else if !told || kept.in_a_row > 0 {
            // Each relay is asked, and answers, on its own.
            kept.in_a_row = kept.in_a_row.saturating_add(u32::from(!told));
            kept.until = now.saturating_add(doubling(REFUSED_COMMIT_BASE, kept.in_a_row - 1));
        }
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

    fn clear(&self, commit: &MessageId, how: LetGo) {
        locked(&self.cleared).insert(commit.clone(), how);
    }

    fn cleared(&self, commit: &MessageId) -> Option<LetGo> {
        locked(&self.cleared).get(commit).copied()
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
    /// The dial was given up: another relay had acknowledged the location, or
    /// the session is being stopped.
    Abandoned,
    /// The mode of the hold: owed to a later one.
    Held,
    /// The mode of the hold, for an event no later hold sends.
    Declined,
    /// Past the instant a send of it could still be of use.
    Expired,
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

pub(crate) const UNAVAILABLE_RETRY: Duration = Duration::from_secs(5);
pub(crate) const UNAVAILABLE_PROMPT_CALLS: u32 = 3;
pub(crate) const AMBIGUOUS_RETRY_BASE: Duration = Duration::from_secs(30);
pub(crate) const RATE_LIMITED_RETRY_BASE: Duration = Duration::from_mins(1);
pub(crate) const RATE_LIMITED_JITTER_DIVISOR: u32 = 4;
pub(crate) const RETRY_MAX: Duration = Duration::from_hours(1);

/// How long a relay is left alone after its `calls`-th unresolved call in a
/// row, the last of which ended as `backoff`. `seed` spreads a rate-limited
/// wait: devices a relay limited at one moment must not all return at one
/// moment (tracker T-RELAY-PACING).
fn retry_delay(backoff: Backoff, calls: u32, seed: u64) -> Duration {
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

fn doubling(base: Duration, doublings: u32) -> Duration {
    base.saturating_mul(1 << doublings.min(10)).min(RETRY_MAX)
}

/// How long until MDK sends one relay the copy of a confirmed commit it is
/// owed: MDK's own schedule (`frozen_fanout_target_retry_delay_ms` in
/// `marmot-session/src/runtime.rs`), which it answers only for a whole group.
fn copy_wait_ms(row: &OutboundFanout, index: usize, now_ms: u64) -> u64 {
    let status = row.target_status(index);
    if !matches!(
        status,
        Some(FanoutTargetStatus::PossiblyExposed | FanoutTargetStatus::RetryableUnavailable)
    ) {
        return 0;
    }
    let unavailable = row.target_failure(index).map_or_else(
        || status == Some(FanoutTargetStatus::RetryableUnavailable),
        |failure| failure.kind == TransportEndpointFailureKind::RetryableUnavailable,
    );
    let base = if unavailable {
        UNAVAILABLE_RETRY
    } else {
        AMBIGUOUS_RETRY_BASE
    };
    let wait = doubling(base, row.target_attempt_count(index).saturating_sub(1)).as_millis();
    row.target_last_attempt_at_ms(index).map_or(0, |last| {
        last.saturating_add(u64::try_from(wait).unwrap_or(u64::MAX))
            .saturating_sub(now_ms)
    })
}

/// A relay that refused an event `auth-required:`. On an anonymous connection
/// that is final (T-AUTH-TERMINAL), so an engine-staged commit is not sent to
/// it again until [`retest_at`](Self::retest_at) (T-AUTH-WALL).
#[derive(Clone, Copy)]
struct AuthWall {
    /// The monotonic instant from which the relay is tried again.
    retest_at: Duration,
    /// Refusals in a row, each doubling the wait.
    walls: u32,
}

/// Whether an engine-staged commit may be sent to a relay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Wall {
    /// The relay has not refused for authentication since it last took an
    /// event or refused one for another reason.
    Open,
    /// It has, and its re-test is not due.
    Walled,
    /// It has, and its re-test is due.
    Due,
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
    /// Memory only: the first send after a restart learns it again.
    auth_wall: Option<AuthWall>,
}

/// The relay a `KeyPackage` is being offered to now, from before its dial
/// until it has answered or the send is over.
///
/// MDK's record names a relay only once its attempt has ended (tracker
/// `T-KP-ANSWERS`). **No `Debug`**: it holds a relay URL.
#[derive(Default)]
pub struct Offering(Mutex<Option<TransportEndpoint>>);

impl Offering {
    /// The relay, while there is one.
    pub fn relay(&self) -> Option<TransportEndpoint> {
        locked(&self.0).clone()
    }

    /// Names `relay` until the guard drops, a send dropped midway included.
    fn to(&self, relay: &TransportEndpoint) -> OfferingTo<'_> {
        *locked(&self.0) = Some(relay.clone());
        OfferingTo(self)
    }
}

struct OfferingTo<'a>(&'a Offering);

impl Drop for OfferingTo<'_> {
    fn drop(&mut self) {
        *locked(&self.0 .0) = None;
    }
}

/// The one bounded single-relay send, over the publish client.
///
/// **No `Debug`**: the client's own names every relay.
pub struct OneRelay {
    client: Client,
    /// The same client's pool, closed only between attempts.
    pub(crate) pool: Arc<SendPool>,
    gate: Arc<PublishGate>,
    wall: Arc<dyn WallClock>,
    uptime: Arc<dyn MonotonicClock>,
    relays: Mutex<HashMap<RelayUrl, RelayState>>,
    /// Read by the own-relay board.
    pub(crate) offering: Arc<Offering>,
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
        gate: Arc<PublishGate>,
        wall: Arc<dyn WallClock>,
        uptime: Arc<dyn MonotonicClock>,
    ) -> Self {
        Self {
            pool: SendPool::over(client.clone()),
            client,
            gate,
            wall,
            uptime,
            relays: Mutex::new(HashMap::new()),
            offering: Arc::default(),
        }
    }

    /// One attempt: `event` is written to `endpoint` at most once, and no step
    /// of the write begins after this returns or is dropped. A step already
    /// running on another thread is not interrupted and may complete the
    /// frame, so a send cut short is possibly exposed, never unsent.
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
        // Before every check below: the wait for a close under way may take
        // what the event had left, as the wait for the turn may.
        let _attempt = self.pool.attempt().await;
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
        if budget.paced {
            return self.waits_until(url, id).map(|_| Unsent::Early);
        }
        let now = self.uptime.elapsed();
        let dial_failed = locked(&self.relays).get(url)?.dial_failed;
        dial_failed
            .is_some_and(|failed| now < failed.saturating_add(redial_delay(0, 0)))
            .then_some(Unsent::Unreachable)
    }

    /// The uptime until which `url` is not sent the event `id`, tried there
    /// already, again; `None` when it may be now.
    fn waits_until(&self, url: &RelayUrl, id: EventId) -> Option<Duration> {
        let now = self.uptime.elapsed();
        locked(&self.relays)
            .get(url)
            .filter(|state| state.tried.contains(&id))
            .and_then(|state| state.not_before)
            .filter(|until| now < *until)
    }

    /// Keeps what `answer` says about when `url` may next be asked.
    // One update of one relay's state, under the lock from first read to last
    // write.
    #[allow(clippy::significant_drop_tightening)]
    fn remember(&self, url: &RelayUrl, id: EventId, answer: Answer, paced: bool) {
        let now = self.uptime.elapsed();
        let mut relays = locked(&self.relays);
        let state = relays.entry(url.clone()).or_default();
        match answer {
            Answer::Refused {
                category: TransportEndpointRejectionCategory::AuthRequired,
                ..
            } => {
                let walls = state
                    .auth_wall
                    .map_or(0, |wall| wall.walls)
                    .saturating_add(1);
                state.auth_wall = Some(AuthWall {
                    retest_at: now.saturating_add(doubling(AMBIGUOUS_RETRY_BASE, walls - 1)),
                    walls,
                });
            }
            Answer::Refused { .. } => state.auth_wall = None,
            _ => {}
        }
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
            Answer::Unanswered | Answer::Unclear { .. } | Answer::Refused { .. } => {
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
    ///
    /// A dial another call began and may have stopped waiting for is joined,
    /// and it ends at that call's deadline: when it fails, this one dials for
    /// itself in what is left of `dial` (tracker `T-DIAL-JOINED`).
    async fn connected(
        &self,
        url: &RelayUrl,
        dial: Duration,
        mut met: &mut (impl FusedFuture<Output = ()> + Unpin),
    ) -> Result<Relay, Unsent> {
        #[cfg(any(test, feature = "test-utils"))]
        let url = &self.pool.dialled(url);
        let ends = tokio::time::Instant::now() + dial;
        loop {
            let relay = fresh_publish_target(&self.client, url)
                .await
                .ok_or(Unsent::Unreachable)?;
            let found = relay.status();
            if found.is_connected() {
                return Ok(relay);
            }
            let left = ends.saturating_duration_since(tokio::time::Instant::now());
            let dialled = {
                let mut dial = relay.try_connect().timeout(left).into_future().fuse();
                futures::select_biased! {
                    dialled = dial => dialled.is_ok(),
                    () = met => return Err(Unsent::Abandoned),
                }
            };
            if dialled && relay.status().is_connected() {
                return Ok(relay);
            }
            if found != RelayStatus::Connecting || tokio::time::Instant::now() >= ends {
                return Err(Unsent::Unreachable);
            }
        }
    }

    async fn attempt(
        &self,
        url: &RelayUrl,
        event: Checked<'_>,
        budget: Budget,
        quorum: Option<&LocationSend>,
    ) -> Answer {
        let met = async {
            tokio::select! {
                () = quorum_met(quorum, budget.grace) => {}
                () = self.gate.closing() => {}
            }
        }
        .fuse();
        futures::pin_mut!(met);
        let relay = match self.connected(url, budget.dial, &mut met).await {
            Ok(relay) => relay,
            Err(unsent) => return Answer::NotSent(unsent),
        };
        // Nor may a relay that answered the dial as the session was stopped be
        // written to.
        if self.gate.mode().is_none() {
            return Answer::NotSent(Unsent::Held);
        }
        // The wait for the relay may have outlived the user's choice to share.
        if quorum.is_some_and(|send| self.gate.ended_since(send.sends_epoch)) {
            return Answer::NotSent(Unsent::Declined);
        }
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

    /// Whether an engine-staged commit may be sent to `endpoint` now.
    pub(crate) fn wall(&self, endpoint: &TransportEndpoint) -> Wall {
        let Ok(url) = RelayUrl::parse(endpoint.as_str()) else {
            return Wall::Open;
        };
        let now = self.uptime.elapsed();
        let wall = locked(&self.relays)
            .get(&url)
            .and_then(|state| state.auth_wall);
        match wall {
            None => Wall::Open,
            Some(wall) if now >= wall.retest_at => Wall::Due,
            Some(_) => Wall::Walled,
        }
    }

    /// One `KeyPackage` publication, or one deletion of a `KeyPackage`, to
    /// `endpoints`, one relay at a time and each only while the pass may still
    /// publish: a hold cut between two relays begins no attempt on the next.
    ///
    /// `failed` names the relays that answered `OK false` and no other: MDK
    /// records each as a refusal, and a relay in neither list as one it heard
    /// nothing from (tracker `T-KP-ANSWERS`). A receipt nobody accepted says a
    /// frame may have been written.
    ///
    /// # Errors
    ///
    /// `unexposed` when no frame can have been written.
    pub async fn publish_in_pass(
        &self,
        endpoints: &[TransportEndpoint],
        event: &Event,
    ) -> Result<KeyPackagePublishReceipt, KeyPackagePublishError> {
        let mut receipt = KeyPackagePublishReceipt::default();
        let mut written = false;
        for endpoint in endpoints {
            if !self.gate.key_packages_may_publish() {
                break;
            }
            let _offering = (event.kind != Kind::EventDeletion).then(|| self.offering.to(endpoint));
            match self.answer_of(endpoint, event).await {
                Answer::Accepted { .. } => receipt.accepted.push(endpoint.clone()),
                Answer::Refused { clock, .. } | Answer::Unclear { clock } => {
                    receipt.failed.push(endpoint.clone());
                    let age_secs = self.wall.now().0.saturating_sub(event.created_at.as_secs());
                    if let Some(complaint) = clock
                        .filter(|_| event.kind != Kind::EventDeletion)
                        .and_then(|complaint| on_this_clock(complaint, age_secs))
                    {
                        self.gate.note_key_package_clock(event.id, complaint);
                    }
                }
                Answer::Unanswered => written = true,
                Answer::NotSent(_) => {}
            }
        }
        if written || !receipt.accepted.is_empty() || !receipt.failed.is_empty() {
            Ok(receipt)
        } else {
            Err(KeyPackagePublishError::unexposed(NOT_SENT))
        }
    }

    /// [`Self::send`] for an event no fanout carries.
    async fn answer_of(&self, endpoint: &TransportEndpoint, event: &Event) -> Answer {
        // Only a fanout sends these (Security Rule 13).
        if matches!(event.kind, Kind::MlsGroupMessage | Kind::GiftWrap) {
            return Answer::NotSent(Unsent::Barred);
        }
        let Some(event) = Checked::of(event) else {
            return Answer::NotSent(Unsent::Barred);
        };
        self.send(endpoint, event, CHANGE_BUDGET, None).await
    }
}

#[async_trait]
impl SingleRelayPublish for OneRelay {
    async fn publish_one(&self, endpoint: &TransportEndpoint, event: &Event) -> RelayAnswer {
        match self.answer_of(endpoint, event).await {
            Answer::Accepted { .. } => RelayAnswer::Accepted,
            Answer::Refused { .. } => RelayAnswer::Refused,
            Answer::Unclear { .. } | Answer::Unanswered => RelayAnswer::Unanswered,
            Answer::NotSent(_) => RelayAnswer::NotSent,
        }
    }
}

// ── Classification ───────────────────────────────────────────────────────────

/// A relay's `OK` for the event: the only place relay text is read, and it
/// goes no further (tracker T-CLOCK-SKEW).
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

const REFUSED: &str = "refused";
const UNANSWERED: &str = "unanswered";
const NOT_SENT: &str = "not sent";
const HELD: &str = "held";
const EXPIRED: &str = "expired";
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
        Answer::NotSent(Unsent::Barred) => (NotExposed, NOT_SENT, None, None, false),
        Answer::NotSent(Unsent::Unreachable | Unsent::Early | Unsent::Abandoned) => {
            (RetryableUnavailable, NOT_SENT, None, None, true)
        }
        Answer::NotSent(Unsent::Held) => (RetryableUnavailable, HELD, None, None, true),
        Answer::NotSent(Unsent::Declined) => (NotExposed, HELD, None, None, false),
        Answer::NotSent(Unsent::Expired) => (NotExposed, EXPIRED, None, None, false),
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
    /// Whether the intent kept for the commit whose stored message is
    /// `origin` removes a member.
    fn own_intent_removes(&self, origin: &MessageId) -> StorageResult<bool>;
}

impl FanoutRows for SqliteAccountStorage {
    fn fanout(&self, id: &MessageId) -> StorageResult<Option<OutboundFanout>> {
        self.outbound_fanout(id)
    }

    fn queued(&self, group: &GroupId) -> StorageResult<Vec<QueuedOutboundIntent>> {
        self.list_queued_outbound_intents(group)
    }

    fn own_intent_removes(&self, origin: &MessageId) -> StorageResult<bool> {
        Ok(self
            .own_commit_intent(origin)?
            .is_some_and(|own| matches!(own.intent, SendIntent::RemoveMembers { .. })))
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

/// Whether the commit `row` records is a change the host asked for — the
/// user's, made now or queued — not one the engine staged by itself.
fn asked_for(row: &OutboundFanout) -> bool {
    row.host_change_kind().is_some() || row.queued_intent_id().is_some()
}

/// Whether the unsent commit `row` records is held, never undone, by a hold
/// that may not send: a change made now, whose only copy it is, or a queued
/// one with an attempt on it, which undone at the relays due now would later
/// reach only the others.
fn held_unsent(row: &OutboundFanout) -> bool {
    row.host_change_kind().is_some()
        || (row.queued_intent_id().is_some() && row.first_attempt_at_ms().is_some())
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
///
/// Haven's own cut, ahead of MDK's (tracker `T-WELCOME-LIFE`).
const WELCOME_LIFE_SECS: u64 = 95 * 3_600;

/// Whether a Welcome made at `created_at` is not sent any more at `now`, both
/// unix seconds.
pub(crate) const fn welcome_life_ended(created_at: u64, now: u64) -> bool {
    now >= created_at.saturating_add(WELCOME_LIFE_SECS)
}

/// The transport the runtime publishes through.
///
/// **No `Debug`**: it holds the publish client.
#[derive(Clone)]
pub struct HavenAdapter {
    relay: Arc<OneRelay>,
    gate: Arc<PublishGate>,
    rows: Arc<dyn FanoutRows>,
    notes: Arc<dyn CommitNotes>,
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

    /// Why a leave, the hold or the clock keeps `event` from being sent at
    /// all.
    fn barred(
        &self,
        class: Class,
        request: &TransportPublishRequest,
        event: &Event,
    ) -> Option<Unsent> {
        let mode = self.gate.mode();
        let full = mode == Some(DriveMode::Full);
        let id = &request.message.id;
        // MDK's maintenance resumes a stored self-update, and what is stored
        // beside it, of any circle it holds (tracker T-LEAVE-FANOUT).
        if matches!(&request.target, TransportPublishTarget::Group { group_id, .. }
            if self.notes.left(group_id))
        {
            return Some(match class {
                Class::Location { .. } => Unsent::Declined,
                _ => Unsent::Held,
            });
        }
        match class {
            // Its expiry is read by the send, once it holds the relay.
            Class::Location { .. } => mode.is_none().then_some(Unsent::Declined),
            Class::Welcome => {
                if welcome_life_ended(event.created_at.as_secs(), self.now_secs()) {
                    Some(Unsent::Expired)
                } else {
                    (!full).then_some(Unsent::Held)
                }
            }
            Class::Proposal => {
                let resend = mode == Some(DriveMode::FinishOnly)
                    && matches!(self.rows.fanout(id), Ok(Some(row)) if was_answered(&row));
                (self.gate.cut_short() || (!full && !resend)).then_some(Unsent::Held)
            }
            // Let go only by `commit_size_refusals`; above the floor, only as
            // a resend, so a record that could not be read holds it.
            Class::Commit => {
                let cleared = self.gate.cleared(id);
                let held = (!full && cleared.is_none())
                    || (self.gate.cut_short() && cleared != Some(LetGo::Admitted))
                    || (request.message.payload.len() > COMMIT_SIZE_FLOOR && cleared.is_none());
                held.then_some(Unsent::Held)
            }
        }
    }

    /// Whether the commit `id` removes a member, as far as the store says; a
    /// store that does not answer is read as "it does" (tracker
    /// T-A3-REMOVAL).
    fn removes_a_member(&self, id: &MessageId) -> bool {
        let Ok(Some(row)) = self.rows.fanout(id) else {
            return true;
        };
        if row.host_change_kind() == Some("remove_members") {
            return true;
        }
        // A commit an earlier version staged names its change only by the
        // intent kept for its stored message.
        if let (None, None, Some(origin)) = (
            row.host_change_kind(),
            row.queued_intent_id(),
            row.pending_origin_message_id(),
        ) {
            return self.rows.own_intent_removes(origin).unwrap_or(true);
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

    /// Keeps the queued change the commit `id` was drained from, if it was,
    /// for the fold ([`PublishGate::refused_drains`]).
    fn note_refused_drain(&self, id: &MessageId) {
        if let Ok(Some(row)) = self.rows.fanout(id) {
            if let (Some(intent), Some(group)) = (row.queued_intent_id(), row.group_id()) {
                locked(&self.gate.refused_drains).insert(intent.clone(), group.clone());
            }
        }
    }

    /// Keeps what a relay said of the commit `id` for the wait of the
    /// engine's next ([`PublishGate::note_commit`]).
    fn note_commit_answer(
        &self,
        id: &MessageId,
        accepted: bool,
        failed: &[TransportEndpointFailure],
    ) {
        let refused = failed.iter().any(|failure| {
            failure.kind == TransportEndpointFailureKind::TerminalRejected
                && failure.rejection_category.is_some()
        });
        if !(accepted || refused) {
            return;
        }
        if let Ok(Some(row)) = self.rows.fanout(id) {
            // A refusal by a relay still owed a commit another acknowledged
            // undoes nothing.
            let undoes = matches!(row.mls_state(), FanoutMlsState::Pending(_));
            if let Some(group) = row.group_id() {
                if accepted || (undoes && !asked_for(&row)) {
                    self.gate.note_commit(group, id, accepted);
                }
            }
        }
    }

    /// One answer per endpoint of `request`, in its order, and what was sent;
    /// `None` when nothing could be.
    async fn answers(
        &self,
        request: &TransportPublishRequest,
        commit: bool,
    ) -> (Option<Class>, Vec<Answer>) {
        let endpoints = request.target.endpoints();
        let every = |answer: Answer| (None, vec![answer; endpoints.len()]);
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

        let answers = join_all(endpoints.iter().map(|endpoint| async move {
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
        (Some(class), answers)
    }

    /// Adds what `answers` say to the hold's tally, and to what is known of
    /// this device's changes.
    fn tally(&self, class: Option<Class>, answers: &[Answer], age_secs: u64) {
        let mut taken = false;
        let mut clock_refused = false;
        self.gate.note(|tally| {
            for answer in answers {
                let complaint = match *answer {
                    Answer::Accepted { .. } => {
                        tally.accepted = true;
                        taken = true;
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
                    Answer::NotSent(unsent) => {
                        tally.not_sent = true;
                        tally.gate_declined |= matches!(unsent, Unsent::Held | Unsent::Declined);
                        None
                    }
                };
                if let Some(complaint) = complaint.and_then(|c| on_this_clock(c, age_secs)) {
                    tally.clock = Some(tally.clock.map_or(complaint, |held| held.merge(complaint)));
                    clock_refused = true;
                }
            }
        });
        if let Some(class) = class {
            self.gate.note_change_word(class, taken, clock_refused);
        }
    }

    /// [`TransportAdapter::commit_size_refusals`] at one endpoint, as MDK
    /// asks it: one endpoint at a time, the endpoints of a fanout
    /// concurrently.
    fn refusal_at(
        &self,
        commit: &TransportMessage,
        endpoint: &TransportEndpoint,
    ) -> Option<TransportEndpointFailure> {
        let id = &commit.id;
        let kept_back = |unsent| {
            self.gate.note(|tally| tally.gate_declined = true);
            failure_of(endpoint, Answer::NotSent(unsent), 0)
        };
        if commit.payload.len() > COMMIT_SIZE_FLOOR {
            return match self.rows.fanout(id) {
                Ok(row) if row.as_ref().is_some_and(commit_was_sent) => {
                    self.gate.clear(id, LetGo::Resend);
                    None
                }
                Ok(_) => Some(TransportEndpointFailure::over_known_limit(
                    endpoint.clone(),
                    commit.payload.len(),
                )),
                // Unread, in any mode, as below: neither undone nor marked.
                Err(_) => kept_back(Unsent::Held),
            };
        }
        let declined = || kept_back(Unsent::Declined);
        // Only a commit the engine staged by itself: a user's change is what
        // re-tests the wall, and waits for no earlier refusal (T-REFUSED-REMAKE).
        if matches!(self.rows.fanout(id), Ok(Some(row)) if !commit_was_sent(&row)
            && !asked_for(&row)
            && !row.group_id().is_some_and(|group| self.gate.is_leave_commit(group, id))
            && (self.relay.wall(endpoint) == Wall::Walled
                || row.group_id().is_some_and(|group| self.gate.waits_to_commit(group, id))))
        {
            return declined();
        }
        if self.gate.mode() == Some(DriveMode::Full) {
            self.gate.clear(id, LetGo::Admitted);
            return None;
        }
        // A sibling endpoint's check let it go: declined here, it would only
        // reach fewer relays.
        if self.gate.cleared(id).is_some() {
            return None;
        }
        match self.rows.fanout(id) {
            Ok(Some(row)) if commit_was_sent(&row) => {
                self.gate.clear(id, LetGo::Resend);
                None
            }
            // The user's change waits for a hold that may send (D3): held
            // here, before the runtime marks an attempt, because a process
            // killed after that mark leaves a commit that reads as sent, and
            // a later hold that may not send would send it.
            Ok(Some(row)) if held_unsent(&row) => kept_back(Unsent::Held),
            // A queued change's too: MDK has no advance that leaves its queue
            // alone, and undoing the commit keeps the change queued and the
            // circle reading (T-RECEIVE-ONLY-ADVANCE).
            Ok(_) => declined(),
            // Neither undone nor sent, and held here as a change is: an
            // attempt marked now would read as a send to a later hold.
            Err(_) => kept_back(Unsent::Held),
        }
    }

    async fn send_request(
        &self,
        request: TransportPublishRequest,
        commit: bool,
    ) -> Result<TransportPublishReport, TransportAdapterError> {
        let (class, answers) = self.answers(&request, commit).await;
        let age_secs = self.now_secs().saturating_sub(request.message.timestamp.0);
        self.tally(class, &answers, age_secs);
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
        // Haven mines no proof of work, and the runtime does for a Welcome
        // refused as `pow:`, so it is told of a plain refusal (T-WELCOME-POW).
        if matches!(request.target, TransportPublishTarget::Inbox { .. }) {
            for failure in &mut failed {
                if failure.rejection_category == Some(TransportEndpointRejectionCategory::Pow) {
                    failure.rejection_category =
                        Some(TransportEndpointRejectionCategory::Restricted);
                }
            }
        }
        // A removal the user asked for is never undone on a relay's refusal:
        // the member would stay, silently. The same bytes are sent again —
        // except to a relay that asked for authentication, whose refusal no
        // later send can change (T-AUTH-TERMINAL).
        let ends_it = |f: &TransportEndpointFailure| {
            f.kind == TransportEndpointFailureKind::TerminalRejected
                && f.rejection_category != Some(TransportEndpointRejectionCategory::AuthRequired)
        };
        if commit && failed.iter().any(ends_it) && self.removes_a_member(&request.message.id) {
            for failure in &mut failed {
                if ends_it(failure) {
                    failure.kind = TransportEndpointFailureKind::PossiblyExposed;
                }
            }
        }
        if commit {
            self.note_commit_answer(&request.message.id, !accepted.is_empty(), &failed);
        }
        if commit
            && failed.iter().any(|failure| {
                failure.rejection_category == Some(TransportEndpointRejectionCategory::AuthRequired)
            })
        {
            self.note_refused_drain(&request.message.id);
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

/// MDK's `COMMIT_SIZE_FLOOR_BYTES` (`transport-nostr`, mdk#2332), mirrored
/// because Haven does not depend on `transport-nostr`: the largest commit sent
/// to a relay whose limit is unknown, which every relay's is to Haven.
pub(crate) const COMMIT_SIZE_FLOOR: usize = 128 * 1024;

/// No relay's limit is known: Haven reads no relay's limits document
/// (T-EVENT-SIZE-LIMITS). Spelled here because MDK's own is private.
struct NoKnownLimit;

#[deny(clippy::missing_trait_methods)]
impl EventSizeLimits for NoKnownLimit {
    fn max_event_bytes(&self, _endpoint: &TransportEndpoint) -> Option<usize> {
        None
    }

    fn publish_endpoints(&self, target: &TransportPublishTarget) -> Vec<TransportEndpoint> {
        target.endpoints().to_vec()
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
        Arc::new(NoKnownLimit)
    }

    /// None is ever known, so no Welcome is sealed with proof of work: Haven
    /// mines none, and a relay that demands it is not served that event
    /// (T-WELCOME-POW).
    fn cached_relay_pow_difficulty(&self, _endpoint: &TransportEndpoint) -> Option<u8> {
        None
    }

    fn note_relay_pow_difficulty(&self, _endpoint: &TransportEndpoint, _difficulty: u8) {}

    /// The floor, the authentication wall and the mode gate for a commit,
    /// asked for each endpoint before any attempt is marked.
    ///
    /// `NotExposed` undoes a commit in this call with nothing written, and
    /// `RetryableUnavailable` keeps it pending, unsent; any commit left out is
    /// let go.
    async fn commit_size_refusals(
        &self,
        commit: &TransportMessage,
        target: &TransportPublishTarget,
    ) -> Vec<TransportEndpointFailure> {
        target
            .endpoints()
            .iter()
            .filter_map(|endpoint| self.refusal_at(commit, endpoint))
            .collect()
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
    relay: Arc<OneRelay>,
    routes: Arc<RwLock<Routes>>,
}

/// Each relay of `endpoints` once, under its first spelling: a relay a list
/// names twice would be written twice and its answers counted twice.
fn once_each<'a>(endpoints: impl Iterator<Item = &'a TransportEndpoint>) -> Vec<TransportEndpoint> {
    let mut seen = HashSet::new();
    endpoints
        .filter(|endpoint| RelayUrl::parse(endpoint.as_str()).is_ok_and(|url| seen.insert(url)))
        .cloned()
        .collect()
}

/// The endpoints of `listed` another client's choice may be dialled at.
fn foreign(listed: &[TransportEndpoint]) -> Vec<TransportEndpoint> {
    once_each(
        listed
            .iter()
            .filter(|endpoint| foreign_relay_dialable(endpoint.as_str())),
    )
}

/// The endpoints of `listed`, the account's own choice, that may be dialled.
fn own(listed: &[TransportEndpoint]) -> Vec<TransportEndpoint> {
    once_each(
        listed
            .iter()
            .filter(|endpoint| RelayUrl::parse(endpoint.as_str()).is_ok_and(|url| may_dial(&url))),
    )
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

    /// Forgets the inbox relays set for `member`, and returns them as they
    /// were set: a member with none is told apart from one set an empty list.
    #[must_use]
    pub fn forget_inbox(&self, member: &MemberId) -> Option<Vec<TransportEndpoint>> {
        self.write().inboxes.remove(member)
    }

    /// Sets the account's own inbox and `KeyPackage` relays.
    pub fn set_own(&self, inbox: Vec<TransportEndpoint>, key_package: Vec<TransportEndpoint>) {
        let mut routes = self.write();
        routes.own_inbox = inbox;
        routes.own_key_package = key_package;
    }

    /// How long until the first relay still owed what `row` records is sent it
    /// again; nothing when one may be now.
    ///
    /// The end of Haven's own wait for that relay and, for the copies of a
    /// commit already confirmed, no sooner than MDK sends them. MDK has a
    /// commit not yet confirmed due every few seconds.
    pub(crate) fn resend_wait_ms(&self, row: &OutboundFanout, now_ms: u64) -> u64 {
        let id = EventId::from_slice(row.message_id().as_slice()).ok();
        let endpoints = row.request().target.endpoints();
        let left = |index: usize| {
            let url = RelayUrl::parse(endpoints.get(index)?.as_str()).ok()?;
            let until = self.relay.waits_until(&url, id?)?;
            u64::try_from(
                until
                    .saturating_sub(self.relay.uptime.elapsed())
                    .as_millis(),
            )
            .ok()
        };
        row.outstanding_target_indexes()
            .into_iter()
            .map(|index| {
                let copy = if matches!(row.mls_state(), FanoutMlsState::Pending(_)) {
                    0
                } else {
                    copy_wait_ms(row, index, now_ms)
                };
                left(index).unwrap_or(0).max(copy)
            })
            .min()
            .unwrap_or(0)
    }

    /// Whether every relay the circle whose transport group id is `id` is
    /// sent to has refused `auth-required:` since it last took an event or
    /// refused one for another reason. Memory only: a restart forgets it until
    /// a send learns it again.
    #[must_use]
    pub fn route_walled(&self, id: &[u8]) -> bool {
        let endpoints = self
            .read()
            .circles
            .get(id)
            .map(|route| foreign(&route.relays))
            .unwrap_or_default();
        !endpoints.is_empty()
            && endpoints
                .iter()
                .all(|endpoint| self.relay.wall(endpoint) != Wall::Open)
    }
}

thread_local! {
    /// Set while [`naming_no_key_package_relay`] runs on this thread.
    static NO_KEY_PACKAGE_RELAY: Cell<bool> = const { Cell::new(false) };
}

/// What `read` answers of an account with no `KeyPackage` relay, though the
/// lists name some: on this thread alone, so what another thread reads
/// meanwhile stands.
pub(crate) fn naming_no_key_package_relay<T>(read: impl FnOnce() -> T) -> T {
    struct Named;
    impl Drop for Named {
        fn drop(&mut self) {
            NO_KEY_PACKAGE_RELAY.set(false);
        }
    }
    NO_KEY_PACKAGE_RELAY.set(true);
    let _named = Named;
    read()
}

impl TransportRoutingPolicy for HavenRouting {
    fn local_inbox_endpoints(&self) -> Vec<TransportEndpoint> {
        own(&self.read().own_inbox)
    }

    fn key_package_endpoints(&self) -> Vec<TransportEndpoint> {
        if NO_KEY_PACKAGE_RELAY.get() {
            return Vec::new();
        }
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
            } if self.relay.gate.location_for(transport_group_id).is_some() => endpoints.len(),
            _ => 1,
        }
    }
}

// ── Construction ─────────────────────────────────────────────────────────────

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
/// given a signer. `store` is the host's handle on the session's store,
/// `notes` what says which circles the user left,
/// `wall` and `uptime` the session's own clocks — a location's expiration is
/// judged on the wall that stamped it, a background window on the uptime —
/// and `latch` the process's one [`SendsLatch`].
#[must_use]
pub fn runtime_transport(
    client: Client,
    store: SqliteAccountStorage,
    notes: Arc<dyn CommitNotes>,
    wall: Arc<dyn WallClock>,
    uptime: Arc<dyn MonotonicClock>,
    latch: Arc<SendsLatch>,
) -> RuntimeTransport {
    assemble(client, Arc::new(store), notes, wall, uptime, latch)
}

fn assemble(
    client: Client,
    rows: Arc<dyn FanoutRows>,
    notes: Arc<dyn CommitNotes>,
    wall: Arc<dyn WallClock>,
    uptime: Arc<dyn MonotonicClock>,
    latch: Arc<SendsLatch>,
) -> RuntimeTransport {
    let gate = PublishGate::closed(Arc::clone(&uptime), latch);
    let relay = Arc::new(OneRelay::new(client, Arc::clone(&gate), wall, uptime));
    RuntimeTransport {
        adapter: HavenAdapter {
            relay: Arc::clone(&relay),
            gate: Arc::clone(&gate),
            rows,
            notes,
            change: CHANGE_BUDGET,
            location: LOCATION_BUDGET,
        },
        routing: HavenRouting {
            relay: Arc::clone(&relay),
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
    use cgka_traits::{StorageError, SystemWallClock, TransportSource};
    use futures::{SinkExt, StreamExt};
    use nostr::prelude::{EventBuilder, FinalizeEvent, Keys, Tag};
    use tokio::sync::mpsc;
    use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
    use tokio_tungstenite::tungstenite::Message;

    use super::*;
    use crate::relay::manager::{has_ended, publish_relay_options, RelayManager, LOCATION_SEND_MS};
    use crate::relay::scripted_relay::{Frame, ScriptedRelay, Verdict};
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
    /// For a relay that holds a frame up: runs out before the SDK's own 10 s
    /// limit on a write, which would end the connection in the send's place.
    const HELD_UP: Budget = Budget {
        answer: Duration::from_secs(5),
        ..AMPLE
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

    /// The store's reads, scripted.
    #[derive(Default)]
    struct Rows {
        fanouts: Mutex<HashMap<MessageId, OutboundFanout>>,
        queued: Mutex<Vec<QueuedOutboundIntent>>,
        /// The intents kept for commits, by their stored message.
        own: Mutex<HashMap<MessageId, SendIntent>>,
        broken: AtomicBool,
        queue_broken: AtomicBool,
        own_broken: AtomicBool,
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
        fn own_intent_removes(&self, origin: &MessageId) -> StorageResult<bool> {
            if self.broken.load(Ordering::SeqCst) || self.own_broken.load(Ordering::SeqCst) {
                return Err(StorageError::NotFound);
            }
            Ok(locked(&self.own)
                .get(origin)
                .is_some_and(|intent| matches!(intent, SendIntent::RemoveMembers { .. })))
        }
    }

    struct Rig {
        adapter: HavenAdapter,
        routing: HavenRouting,
        gate: Arc<PublishGate>,
        relay: Arc<OneRelay>,
        rows: Arc<Rows>,
        clock: Arc<Manual>,
        latch: Arc<SendsLatch>,
    }

    fn manual() -> Arc<Manual> {
        Arc::new(Manual {
            wall_ms: AtomicU64::new(SystemWallClock.now_ms()),
            up_ms: AtomicU64::new(0),
        })
    }

    /// A transport over a publish client of its own, its gate opened `Full`,
    /// with budgets for relays that answer.
    fn rig() -> Rig {
        rig_on(Arc::default())
    }

    /// [`rig`], cut by `latch`.
    fn rig_on(latch: Arc<SendsLatch>) -> Rig {
        rig_over(verified_client(VerifiedOptions::default(), None), latch)
    }

    /// [`rig_on`], over `client`.
    fn rig_over(client: Client, latch: Arc<SendsLatch>) -> Rig {
        let clock = manual();
        let rows = Arc::new(Rows::default());
        let RuntimeTransport {
            mut adapter,
            routing,
            gate,
            relay,
        } = assemble(
            client,
            Arc::clone(&rows) as Arc<dyn FanoutRows>,
            Arc::new(crate::nostr::mls::InMemoryCommitNotes::default()),
            Arc::clone(&clock) as Arc<dyn WallClock>,
            Arc::clone(&clock) as Arc<dyn MonotonicClock>,
            Arc::clone(&latch),
        );
        adapter.change = AMPLE;
        adapter.location = unpaced(AMPLE);
        gate.set(DriveMode::Full);
        Rig {
            adapter,
            routing,
            gate,
            relay,
            rows,
            clock,
            latch,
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
    ///
    /// A test that no more of it is written once its send has ended runs on one
    /// thread: the connection's task is then between two steps of the write
    /// whenever the test's own code runs. On another thread it could be inside
    /// one, which nothing interrupts, and find room again as the relay reads.
    fn bulky(rig: &Rig) -> Event {
        signed(
            Kind::MlsGroupMessage,
            vec![h_tag()],
            &"a".repeat(24 << 20),
            rig.clock.secs(),
        )
    }

    /// What `send` answers when its budget runs out with its frame begun and
    /// held up by `stalled`. A budget that ran out before the frame was begun
    /// fails here: the same answer then would prove nothing.
    async fn out_of_time_mid_frame(
        stalled: &mut Below,
        send: impl std::future::Future<Output = Answer>,
    ) -> Answer {
        futures::pin_mut!(send);
        tokio::select! {
            biased;
            () = stalled.holds_unread_bytes() => {}
            answer = &mut send => panic!("the send ended before its frame was begun: {answer:?}"),
        }
        // Timers still fire in their order, each once nothing else can run.
        tokio::time::pause();
        let answer = send.await;
        // The relay reads in real time: a write that went on would not be cut
        // off by the SDK's limit instead.
        tokio::time::resume();
        answer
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
        let fixed = [REFUSED, UNANSWERED, NOT_SENT, HELD, EXPIRED];
        let spoken = read_ok(false, &format!("blocked: {PLANTED}"));
        for answer in every_answer().into_iter().chain([spoken]) {
            if let Some(failure) = failure_of(&endpoint, answer, 100) {
                assert!(fixed.contains(&failure.reason.as_str()), "{answer:?}");
            }
            assert!(!format!("{answer:?}").contains(PLANTED));
        }
    }

    // ── One relay, one attempt ───────────────────────────────────────────────

    #[tokio::test(flavor = "multi_thread")]
    async fn an_ok_true_is_an_acknowledgement_of_a_frame_written_once() {
        let relay = ScriptedRelay::start();
        let rig = rig();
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
        let rig = rig();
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
        let rig = rig();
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
        let rig = rig();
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
        let rig = rig();
        let _permit = rig.gate.location_send(CIRCLE.to_vec(), 0);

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

    /// The own `KeyPackage` relays are left out for the read asked to leave
    /// them out alone: not for another thread meanwhile, and not after it,
    /// though it panicked.
    #[test]
    fn a_read_naming_no_key_package_relay_changes_no_other() {
        let rig = rig();
        let own = endpoints(&["wss://relay.example"]);
        rig.routing.set_own(own.clone(), own.clone());
        let named = || rig.routing.key_package_endpoints();

        let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            naming_no_key_package_relay(|| {
                assert!(named().is_empty());
                assert_eq!(rig.routing.local_inbox_endpoints(), own);
                let beside = std::thread::scope(|scope| scope.spawn(named).join());
                assert_eq!(beside.expect("read"), own);
                std::panic::resume_unwind(Box::new("the read ends here"));
            });
        }));

        assert_eq!(
            ended.expect_err("premise: it panicked").downcast_ref(),
            Some(&"the read ends here")
        );
        assert_eq!(named(), own);
    }

    /// Every sequence of answers about one device's sends, and what is told of
    /// its changes after each: only a relay's `OK` to a commit or a proposal
    /// says one was acknowledged, once; a refusal over the clock after it
    /// stands; and a Welcome's `OK` ends what a Welcome was refused for and
    /// nothing else, a location's nothing at all.
    #[tokio::test(flavor = "multi_thread")]
    async fn only_an_acknowledged_change_says_the_clock_is_believed_again() {
        #[derive(Clone, Copy, Debug)]
        enum Sent {
            Commit,
            Proposal,
            Welcome,
            Location,
        }
        #[derive(Clone, Copy, Debug)]
        enum Said {
            Taken,
            Clock,
            Blocked,
            HungUp,
            Nothing,
        }
        use Said::{Blocked, Clock, HungUp, Nothing, Taken};
        use Sent::{Commit, Location, Proposal, Welcome};

        for (steps, told) in [
            (vec![(Commit, Taken)], true),
            (vec![(Proposal, Taken)], true),
            (vec![(Commit, Clock), (Commit, Taken)], true),
            (vec![(Commit, Taken), (Commit, Clock)], false),
            (vec![(Commit, Blocked)], false),
            (vec![(Commit, HungUp)], false),
            (vec![(Commit, Nothing)], false),
            (vec![(Location, Taken)], false),
            (vec![(Commit, Clock), (Location, Taken)], false),
            (vec![(Commit, Taken), (Location, Clock)], true),
            (vec![(Welcome, Taken)], false),
            (vec![(Welcome, Blocked), (Welcome, Taken)], false),
            (vec![(Welcome, Clock), (Welcome, Taken)], true),
            (vec![(Commit, Taken), (Welcome, Clock)], false),
            (vec![(Commit, Clock), (Welcome, Taken)], false),
            (
                vec![(Commit, Clock), (Welcome, Clock), (Welcome, Taken)],
                false,
            ),
            (vec![(Welcome, Clock), (Commit, Taken)], true),
        ] {
            let mut rig = rig();
            let said = format!("{steps:?}");
            for (sent, answer) in steps {
                let relay = ScriptedRelay::start();
                relay.on_publish(move |_| match answer {
                    Taken => Verdict::Keep,
                    Clock => {
                        Verdict::Refuse("invalid: event creation date is in the future".to_owned())
                    }
                    Blocked => Verdict::Refuse("blocked: not here".to_owned()),
                    HungUp => Verdict::HangUp,
                    Nothing => Verdict::KeepSilently,
                });
                if matches!(answer, Nothing) {
                    rig.adapter.change = SILENT;
                }
                // Each in a hold of its own, as a sweep's and a drive's are.
                rig.gate.set(DriveMode::Full);
                let urls = [relay.url()];
                let _ = match sent {
                    Commit => {
                        let event = change_event(&rig);
                        rig.adapter.publish_commit(to_circle(&event, &urls)).await
                    }
                    Proposal => {
                        let event = change_event(&rig);
                        rig.adapter.publish(to_circle(&event, &urls)).await
                    }
                    Location => {
                        let event = location_event(&rig, rig.clock.secs() + 228);
                        rig.adapter.publish(to_circle(&event, &urls)).await
                    }
                    Welcome => {
                        let event = welcome_event(rig.clock.secs());
                        rig.adapter.publish(to_inbox(&event, &urls)).await
                    }
                };
                assert_eq!(relay.offers(), 1, "premise: {said} reached its relay");
            }
            assert_eq!(rig.gate.take_change_accepted(), told, "{said}");
            assert!(!rig.gate.take_change_accepted(), "told once: {said}");
        }
    }

    /// One commit offered to two relays in a request each, as MDK sends one:
    /// the answer that arrives last decides, whichever relay gave it.
    #[tokio::test(flavor = "multi_thread")]
    async fn of_two_relays_answers_to_one_change_the_later_decides() {
        let (refuser, taker) = (ScriptedRelay::start(), ScriptedRelay::start());
        refuser.on_publish(|_| {
            Verdict::Refuse("invalid: event creation date is in the future".to_owned())
        });
        for (order, told) in [([&refuser, &taker], true), ([&taker, &refuser], false)] {
            let rig = rig();
            rig.gate.set(DriveMode::Full);
            let change = change_event(&rig);
            let mut answers = Vec::new();
            for relay in order {
                let request = to_circle(&change, &[relay.url()]);
                answers.push(rig.adapter.publish_commit(request).await.is_ok());
            }
            assert_eq!(answers, [!told, told], "premise");
            assert!(rig.gate.take_tally().clock.is_some(), "premise: {told}");
            assert_eq!(rig.gate.take_change_accepted(), told);
            assert!(!rig.gate.take_change_accepted(), "told once");
        }
    }

    /// One request naming two relays, one taking the commit and one blaming
    /// the clock: the refusal stands until a relay takes a change again.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_refusal_over_the_clock_beside_an_acknowledgement_in_one_request_stands() {
        let rig = rig();
        let relays = [ScriptedRelay::start(), ScriptedRelay::start()];
        relays[1].on_publish(|_| {
            Verdict::Refuse("invalid: event creation date is in the future".to_owned())
        });
        rig.gate.set(DriveMode::Full);
        let both = change_event(&rig);
        let urls = [relays[0].url(), relays[1].url()];
        let sent = rig.adapter.publish_commit(to_circle(&both, &urls)).await;
        assert_eq!(sent.expect("one took it").accepted.len(), 1, "premise");
        assert!(!rig.gate.take_change_accepted());

        let again = change_event(&rig);
        let sent = rig.adapter.publish_commit(to_circle(&again, &urls[..1]));
        sent.await.expect("it took it");
        assert!(rig.gate.take_change_accepted());
    }

    /// A `KeyPackage` refused for its stamp is told by its own id and never in
    /// the hold's tally, whose clock is a change's; one that is old in fact, or
    /// a deletion, says nothing of this device's clock, and the next hold
    /// starts over.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_key_packages_clock_refusal_stays_out_of_the_holds_tally() {
        let rig = rig();
        let relays = [ScriptedRelay::start(), ScriptedRelay::start()];
        relays[0].on_publish(|_| Verdict::Refuse("invalid: event too old".to_owned()));
        relays[1].on_publish(|_| {
            Verdict::Refuse("invalid: event creation date is too far off".to_owned())
        });
        let own = endpoints(&[relays[0].url(), relays[1].url()]);
        let open_pass = || {
            rig.gate.set_background(background(&rig, true, None));
            rig.gate.open_for_pass().expect("a permitted hold")
        };
        let hours_ago = rig.clock.secs() - 3 * 3_600;
        let fresh = key_package_event(&rig);
        let old = signed(Kind::Custom(30443), Vec::new(), "key package", hours_ago);
        let deletion = signed(Kind::EventDeletion, Vec::new(), "", rig.clock.secs());

        let permit = open_pass();
        for event in [&fresh, &old, &deletion] {
            let receipt = rig.relay.publish_in_pass(&own, event).await;
            let refused = receipt.expect("each answered").failed;
            assert_eq!(refused, own, "premise: each relay refused it");
        }
        assert_eq!(rig.gate.take_tally(), CallTally::default());
        let told = rig.gate.take_key_package_clocks();
        assert_eq!(told.len(), 1, "an old package or a deletion was told of");
        assert_eq!(told.get(&fresh.id), Some(&DeviceClockComplaint::Behind));
        drop(permit);

        let permit = open_pass();
        let again = key_package_event(&rig);
        let receipt = rig.relay.publish_in_pass(&own, &again).await;
        assert_eq!(receipt.expect("each answered").failed, own, "premise");
        drop(permit);
        let _next = open_pass();
        assert!(rig.gate.take_key_package_clocks().is_empty());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_written_frame_the_relay_never_answers_is_possibly_exposed() {
        // A relay that reads every frame and answers none.
        let mut silent = Below::start(Stall::BeforeReading);
        silent.release.send_replace(true);
        let mut rig = rig();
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
        let rig = rig();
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
        let rig = rig();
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
        let mut rig = rig();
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
        let mut rig = rig();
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

    #[tokio::test]
    async fn a_timed_out_send_writes_no_event_once_its_relay_reads_again() {
        let mut stalled = Below::start(Stall::BeforeReading);
        let rig = rig();
        let event = bulky(&rig);
        let checked = Checked::of(&event).expect("a signed event");
        let endpoint = TransportEndpoint(stalled.url.clone());

        let send = rig.relay.send(&endpoint, checked, HELD_UP, None);
        let answer = out_of_time_mid_frame(&mut stalled, send).await;

        // Part of the frame may be in the socket: never "not sent".
        assert_eq!(answer, Answer::Unanswered);
        assert!(!stalled.released_read_an_event().await);
    }

    #[tokio::test]
    async fn an_ok_read_before_the_frame_was_written_whole_is_not_its_answer() {
        let mut stalled = Below::start(Stall::BeforeReading);
        let rig = rig();
        let event = bulky(&rig);
        // The relay says it took the event, over and over, having read none
        // of it.
        let early = serde_json::json!(["OK", event.id.to_hex(), true, ""]).to_string();
        stalled.says_unread.send_replace(Some(early));
        let checked = Checked::of(&event).expect("a signed event");
        let endpoint = TransportEndpoint(stalled.url.clone());

        let send = rig.relay.send(&endpoint, checked, HELD_UP, None);
        let answer = out_of_time_mid_frame(&mut stalled, send).await;

        assert_eq!(answer, Answer::Unanswered);
        assert!(!stalled.released_read_an_event().await);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_connection_closed_while_the_frame_is_being_written_is_possibly_exposed() {
        let cutting = Below::start(Stall::MidFrame);
        let rig = rig();
        let event = bulky(&rig);
        let checked = Checked::of(&event).expect("a signed event");
        let endpoint = TransportEndpoint(cutting.url.clone());

        // Only the relay's hang-up ends this: the budget is a minute.
        let answer = rig.relay.send(&endpoint, checked, AMPLE, None).await;

        assert_eq!(answer, Answer::Unanswered);
    }

    #[tokio::test]
    async fn a_dropped_send_writes_no_event_once_its_relay_reads_again() {
        let mut stalled = Below::start(Stall::BeforeReading);
        let rig = rig();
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
        let rig = rig();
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
        let rig = rig();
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
        let rig = rig();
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

    /// A test's relay map changes the address dialled and nothing kept per
    /// relay: a refusal at the mapped address holds the relay under the name
    /// the record gives it, for the send and for whoever asks how long.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_relay_paced_after_a_refusal_stays_paced_under_a_relay_map() {
        let (named, mapped) = (ScriptedRelay::start(), ScriptedRelay::start());
        mapped.on_publish(|_| Verdict::Refuse("blocked: not here".to_owned()));
        let rig = rig();
        let to = mapped.url().to_owned();
        rig.relay.pool.dial_through(Arc::new(move |_| to.clone()));
        let event = change_event(&rig);
        let checked = Checked::of(&event).expect("a signed event");
        let endpoint = TransportEndpoint(named.url().to_owned());
        let send = || rig.relay.send(&endpoint, checked, AMPLE, None);
        let row = staged(&to_circle(&event, &[named.url()]));
        let wait = || rig.routing.resend_wait_ms(&row, rig.clock.now_ms());

        assert!(matches!(send().await, Answer::Refused { .. }));
        assert_eq!(send().await, Answer::NotSent(Unsent::Early));
        assert_eq!(u128::from(wait()), AMBIGUOUS_RETRY_BASE.as_millis());
        rig.clock.advance(AMBIGUOUS_RETRY_BASE);
        assert_eq!(wait(), 0);
        assert!(matches!(send().await, Answer::Refused { .. }));
        assert_eq!((named.offers(), mapped.offers()), (0, 2));
        assert_eq!(named.connections(), 0);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_relay_asked_too_early_is_not_dialled_and_is_reported_as_not_sent() {
        let closed = Below::start(Stall::Closes);
        let rig = rig();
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
        let rig = rig();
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
        let rig = rig();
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
        let rig = rig();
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
        let rig = rig();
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
        let rig = rig();
        rig.gate.set(DriveMode::FinishOnly);
        rig.rows.broken.store(true, Ordering::SeqCst);
        let event = change_event(&rig);
        let request = to_circle(&event, &[relay.url()]);

        let refusals = rig
            .adapter
            .commit_size_refusals(&request.message, &request.target)
            .await;
        let held = failure(rig.adapter.publish_commit(request).await);

        // Refused before the runtime marks an attempt, and kept pending.
        assert_eq!(refusals.len(), 1);
        assert_eq!(
            refusals[0].kind,
            TransportEndpointFailureKind::RetryableUnavailable
        );
        assert!(refusals[0].proves_nothing_sent());
        assert_eq!(
            (held.kind, held.pre_send),
            (TransportEndpointFailureKind::RetryableUnavailable, true)
        );
        assert_eq!(relay.connections(), 0);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_full_hold_sends_a_commit_and_asks_the_store_nothing() {
        let relay = ScriptedRelay::start();
        let rig = rig();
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
        let rig = rig();
        rig.gate.set(DriveMode::FinishOnly);
        let event = location_event(&rig, rig.clock.secs() + 228);

        let result = rig.adapter.publish(to_circle(&event, &[relay.url()])).await;

        assert_eq!(accepted(&result), 1);
        assert_eq!(relay.published(), vec![event]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_welcome_or_a_proposal_never_sent_waits_for_a_full_hold() {
        let relay = ScriptedRelay::start();
        let rig = rig();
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
        let rig = rig();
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

    /// Each relay answers for a commit on its own: its refusals count once,
    /// the wait running from the last, and once one relay has acknowledged it
    /// no other's refusal of it begins a wait.
    #[test]
    fn one_commits_refusals_count_once_and_its_acknowledgement_outlasts_them() {
        const MINUTE: Duration = Duration::from_mins(1);
        let clock = manual();
        let gate = PublishGate::closed(
            Arc::clone(&clock) as Arc<dyn MonotonicClock>,
            Arc::new(SendsLatch::default()),
        );
        let (group, other) = (GroupId::new(vec![7; 32]), GroupId::new(vec![8; 32]));
        let id = |n: u8| MessageId::new(vec![n; 32]);
        let left = || {
            gate.commit_wait(&group)
                .map(|until| until.saturating_sub(clock.elapsed()))
        };

        gate.note_commit(&group, &id(1), false);
        assert_eq!(left(), Some(MINUTE));
        assert_eq!(gate.commit_wait(&other), None, "another circle waits");
        clock.advance(Duration::from_secs(10));
        gate.note_commit(&group, &id(1), false);
        assert_eq!(left(), Some(MINUTE), "from the last answer, not twice it");
        clock.advance(MINUTE);
        assert_eq!(left(), None, "the wait has ended");

        for (n, minutes) in (2..=9).zip([2, 4, 8, 16, 32, 60, 60, 60]) {
            gate.note_commit(&group, &id(n), false);
            assert_eq!(left(), Some(minutes * MINUTE));
        }

        gate.note_commit(&group, &id(10), true);
        assert_eq!(left(), None, "an acknowledgement ends it");
        gate.note_commit(&group, &id(10), false);
        assert_eq!(left(), None, "another relay's refusal of what one took");
        gate.note_commit(&group, &id(11), false);
        assert_eq!(left(), Some(MINUTE), "it begins anew");
    }

    /// A refusal holds back the engine's next commit, not the refused one: a
    /// relay not asked for it yet may still take it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_commit_one_relay_refused_is_still_offered_to_the_next() {
        let rig = rig();
        let (refusing, taking) = (ScriptedRelay::start(), ScriptedRelay::start());
        refusing.on_publish(|_| Verdict::Refuse("blocked: not here".to_owned()));
        let engines = |event: &Event| {
            store(
                &rig,
                staged(&to_circle(event, &[refusing.url(), taking.url()])),
            );
        };
        let (first, next) = (change_event(&rig), change_event(&rig));
        engines(&first);
        engines(&next);

        let refused = to_circle(&first, &[refusing.url()]);
        assert_eq!(
            failure(rig.adapter.publish_commit(refused).await).kind,
            TransportEndpointFailureKind::TerminalRejected
        );
        let kept_back = |event: &Event| {
            let asked = to_circle(event, &[taking.url()]);
            rig.adapter
                .refusal_at(&asked.message, &asked.target.endpoints()[0])
                .map(|refusal| refusal.kind)
        };
        assert_eq!(
            kept_back(&next),
            Some(TransportEndpointFailureKind::NotExposed),
            "the next commit is offered"
        );
        assert_eq!(kept_back(&first), None, "the refused one is kept back");

        let asked = to_circle(&first, &[taking.url()]);
        assert_eq!(accepted(&rig.adapter.publish_commit(asked).await), 1);
        assert_eq!(kept_back(&next), None, "an acknowledgement ends the wait");
    }

    #[test]
    fn key_packages_may_be_published_only_inside_a_pass_of_a_full_hold() {
        let clock = manual();
        let latch = Arc::new(SendsLatch::default());
        let gate = PublishGate::closed(
            Arc::clone(&clock) as Arc<dyn MonotonicClock>,
            Arc::clone(&latch),
        );
        assert!(gate.open_for_pass().is_none());
        gate.set(DriveMode::FinishOnly);
        assert!(gate.open_for_pass().is_none());
        gate.set(DriveMode::Full);
        assert!(!gate.key_packages_may_publish());

        let permit = gate.open_for_pass().expect("a full hold");
        assert!(gate.key_packages_may_publish());
        // The hold ends under the pass: nothing more is published.
        gate.set(DriveMode::FinishOnly);
        assert!(!gate.key_packages_may_publish());
        gate.set(DriveMode::Full);
        drop(permit);
        assert!(!gate.key_packages_may_publish());

        // A background hold: only while it may send.
        let sends = |permitted, window| BackgroundSends {
            permitted,
            window,
            epoch: latch.epoch(),
        };
        gate.set_background(sends(false, None));
        assert!(gate.open_for_pass().is_none());
        gate.set_background(sends(
            true,
            Some(FIRST_SEND_ROOM.saturating_sub(Duration::from_millis(1))),
        ));
        assert!(gate.open_for_pass().is_none());
        gate.set_background(sends(true, Some(FIRST_SEND_ROOM)));
        let permit = gate.open_for_pass().expect("a permitted hold with room");
        assert!(gate.key_packages_may_publish());
        clock.advance(Duration::from_millis(1));
        assert!(
            !gate.key_packages_may_publish(),
            "the room ran out under the pass"
        );
        gate.set_background(sends(true, None));
        assert!(gate.key_packages_may_publish());
        latch.end();
        assert!(!gate.key_packages_may_publish(), "cut under the pass");
        drop(permit);
    }

    // ── Background holds ─────────────────────────────────────────────────────

    /// A background hold of `rig`'s, its token read now.
    fn background(rig: &Rig, permitted: bool, window: Option<Duration>) -> BackgroundSends {
        BackgroundSends {
            permitted,
            window,
            epoch: rig.latch.epoch(),
        }
    }

    /// What the hold in progress makes of a commit the engine staged by
    /// itself and no relay was sent, asked as MDK asks: `true` when it is let
    /// go and written once, `false` when it is undone with no frame.
    async fn sends_an_engine_commit(rig: &Rig) -> bool {
        let relay = ScriptedRelay::start();
        let request = to_circle(&change_event(rig), &[relay.url()]);
        store(rig, staged(&request));
        let refusals = rig
            .adapter
            .commit_size_refusals(&request.message, &request.target)
            .await;
        if refusals.is_empty() {
            assert_eq!(accepted(&rig.adapter.publish_commit(request).await), 1);
            assert_eq!(relay.offers(), 1);
            return true;
        }
        assert_eq!(refusals.len(), 1);
        assert_eq!(refusals[0].kind, TransportEndpointFailureKind::NotExposed);
        assert!(refusals[0].proves_nothing_sent());
        assert_eq!(relay.connections(), 0);
        false
    }

    /// The same for a change the user asked for: `true` when it is written
    /// once, `false` when it is not sent. One made now is then held, never
    /// undone: the commit is its only copy. One `queued` is undone: MDK keeps
    /// the queued change it was made from.
    async fn sends_a_users_change(rig: &Rig, queued: bool) -> bool {
        let relay = ScriptedRelay::start();
        let request = to_circle(&change_event(rig), &[relay.url()]);
        let mut row = staged(&request);
        if queued {
            row.set_queued_intent(MessageId::new(vec![5; 32]))
                .expect("a queued intent");
        } else {
            row.set_host_change("remove_members")
                .expect("a host change");
        }
        store(rig, row);
        let refusals = rig
            .adapter
            .commit_size_refusals(&request.message, &request.target)
            .await;
        if refusals.is_empty() {
            assert_eq!(accepted(&rig.adapter.publish_commit(request).await), 1);
            assert_eq!(relay.offers(), 1);
            return true;
        }
        assert_eq!(refusals.len(), 1);
        assert!(refusals[0].proves_nothing_sent());
        assert_eq!(
            refusals[0].kind,
            if queued {
                TransportEndpointFailureKind::NotExposed
            } else {
                TransportEndpointFailureKind::RetryableUnavailable
            }
        );
        // Were the runtime to ask for the send all the same, nothing leaves.
        let held = failure(rig.adapter.publish_commit(request).await);
        assert_eq!(
            (held.kind, held.pre_send),
            (TransportEndpointFailureKind::RetryableUnavailable, true)
        );
        assert_eq!(relay.connections(), 0);
        false
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_background_hold_sends_only_while_permitted_unended_and_with_room() {
        let rig = rig();

        rig.gate.set_background(background(&rig, false, None));
        assert!(!sends_an_engine_commit(&rig).await);
        assert!(!sends_a_users_change(&rig, false).await);
        assert!(!rig.gate.cut_short());

        rig.gate.set_background(background(&rig, true, None));
        assert!(sends_an_engine_commit(&rig).await);
        assert!(sends_a_users_change(&rig, false).await);

        // Room is read at every call: one change attempt's, and no less.
        let room = FIRST_SEND_ROOM.saturating_sub(Duration::from_millis(100));
        rig.gate.set_background(background(&rig, true, Some(room)));
        assert!(!sends_an_engine_commit(&rig).await);
        assert!(!rig.gate.cut_short(), "a short window is not a cut");
        let window = FIRST_SEND_ROOM + Duration::from_secs(1);
        rig.gate
            .set_background(background(&rig, true, Some(window)));
        rig.clock.advance(Duration::from_secs(1));
        assert!(sends_an_engine_commit(&rig).await);
        rig.clock.advance(Duration::from_millis(1));
        assert!(!sends_an_engine_commit(&rig).await);

        // The latch after the hold opened: undone at the next call.
        rig.gate.set_background(background(&rig, true, None));
        assert!(sends_an_engine_commit(&rig).await);
        rig.latch.end();
        assert!(rig.gate.cut_short());
        assert!(!sends_an_engine_commit(&rig).await);

        // A token read before the latch, in a hold opened after it.
        let read_before = background(&rig, true, None);
        rig.latch.end();
        rig.gate.set_background(read_before);
        assert!(rig.gate.cut_short(), "cut from its start");
        assert!(!sends_an_engine_commit(&rig).await);

        // A new hold whose token was read after the latch.
        rig.gate.set_background(background(&rig, true, None));
        assert!(!rig.gate.cut_short());
        assert!(sends_an_engine_commit(&rig).await);

        // A latch that landed while no session was installed still counts.
        let latch = Arc::new(SendsLatch::default());
        let token = latch.epoch();
        latch.end();
        let opened_after = rig_on(latch);
        opened_after.gate.set_background(BackgroundSends {
            permitted: true,
            window: None,
            epoch: token,
        });
        assert!(opened_after.gate.cut_short());
        assert!(!sends_an_engine_commit(&opened_after).await);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_commit_a_full_answer_let_go_is_written_even_if_the_hold_is_cut_before_its_send() {
        let relay = ScriptedRelay::start();
        let rig = rig();
        rig.gate.set_background(background(&rig, true, None));
        let request = to_circle(&change_event(&rig), &[relay.url()]);
        store(&rig, staged(&request));
        assert!(rig
            .adapter
            .commit_size_refusals(&request.message, &request.target)
            .await
            .is_empty());

        rig.latch.end();

        assert_eq!(accepted(&rig.adapter.publish_commit(request).await), 1);
        assert_eq!(relay.offers(), 1);
        assert!(
            !sends_an_engine_commit(&rig).await,
            "nothing is let go after the cut"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_cut_hold_holds_every_resend_but_a_commit_a_full_answer_admitted() {
        use TransportEndpointFailureKind::RetryableUnavailable;
        let relay = ScriptedRelay::start();
        let rig = rig();
        let url = relay.url();
        // A pending commit a relay may hold.
        let pending = to_circle(&change_event(&rig), &[url]);
        let mut row = staged(&pending);
        row.mark_attempt_started_at(0, 1).expect("a mark");
        row.record_target_failure(
            0,
            failure_of(&pending.target.endpoints()[0], Answer::Unanswered, 0).expect("a failure"),
        )
        .expect("a record");
        store(&rig, row);
        // A confirmed commit's tail: another relay took it, this one is owed it.
        let confirmed = change_event(&rig);
        let mut row = staged(&to_circle(&confirmed, &["wss://relay.example", url]));
        row.mark_target_accepted(0).expect("an acceptance");
        store(&rig, row);
        let tail = to_circle(&confirmed, &[url]);
        // A proposal another relay answered.
        let answered = change_event(&rig);
        let mut row = staged(&to_circle(&answered, &["wss://relay.example", url]));
        row.mark_target_accepted(0).expect("an acceptance");
        store(&rig, row);
        let proposal = to_circle(&answered, &[url]);

        rig.gate.set_background(background(&rig, true, None));
        rig.latch.end();
        for commit in [&pending, &tail] {
            assert!(
                rig.adapter
                    .commit_size_refusals(&commit.message, &commit.target)
                    .await
                    .is_empty(),
                "a commit a relay may hold is never undone"
            );
            let held = failure(rig.adapter.publish_commit(commit.clone()).await);
            assert_eq!((held.kind, held.pre_send), (RetryableUnavailable, true));
        }
        let held = failure(rig.adapter.publish(proposal.clone()).await);
        assert_eq!((held.kind, held.pre_send), (RetryableUnavailable, true));
        assert_eq!(relay.connections(), 0);

        // The next hold re-sends each, receive-only as it is.
        rig.gate.set(DriveMode::FinishOnly);
        for commit in [pending, tail] {
            assert!(rig
                .adapter
                .commit_size_refusals(&commit.message, &commit.target)
                .await
                .is_empty());
            assert_eq!(accepted(&rig.adapter.publish_commit(commit).await), 1);
        }
        assert_eq!(accepted(&rig.adapter.publish(proposal).await), 1);
        assert_eq!(relay.offers(), 3);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_commit_one_endpoint_let_go_is_not_declined_at_a_sibling_checked_after_the_latch() {
        let (first, second) = (ScriptedRelay::start(), ScriptedRelay::start());
        let rig = rig();
        rig.gate.set_background(background(&rig, true, None));
        let event = change_event(&rig);
        store(
            &rig,
            staged(&to_circle(&event, &[first.url(), second.url()])),
        );
        // MDK asks for each endpoint on its own, and sends to each on its own.
        let adapter = &rig.adapter;
        let refusals = |url: &str| {
            let request = to_circle(&event, &[url]);
            async move {
                adapter
                    .commit_size_refusals(&request.message, &request.target)
                    .await
            }
        };

        assert!(refusals(first.url()).await.is_empty());
        rig.latch.end();
        assert!(
            refusals(second.url()).await.is_empty(),
            "declined here, it would only reach fewer relays"
        );

        for relay in [&first, &second] {
            let sent = rig
                .adapter
                .publish_commit(to_circle(&event, &[relay.url()]))
                .await;
            assert_eq!(accepted(&sent), 1);
        }
        assert_eq!((first.offers(), second.offers()), (1, 1));
        assert!(!sends_an_engine_commit(&rig).await);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_cut_hold_begins_no_key_package_attempt_on_its_next_relay() {
        let rig = rig();
        let key_package = key_package_event(&rig);
        let pair = || (ScriptedRelay::start(), ScriptedRelay::start());
        let open_pass = || {
            rig.gate.set_background(background(&rig, true, None));
            rig.gate.open_for_pass().expect("a permitted hold")
        };

        // Uncut, the pass reaches every relay, one after another.
        let (a, b) = pair();
        let permit = open_pass();
        let both = endpoints(&[a.url(), b.url()]);
        let receipt = rig
            .relay
            .publish_in_pass(&both, &key_package)
            .await
            .expect("both took it");
        assert_eq!((receipt.accepted, receipt.failed), (both, Vec::new()));
        drop(permit);

        // Cut before any write: nothing crossed.
        let (a, b) = pair();
        let permit = open_pass();
        rig.latch.end();
        let error = rig
            .relay
            .publish_in_pass(&endpoints(&[a.url(), b.url()]), &key_package)
            .await
            .expect_err("nothing was sent");
        assert!(!error.externally_exposed);
        assert_eq!(a.connections() + b.connections(), 0);
        drop(permit);

        // Cut while the first relay holds it: it took it, the next is owed it.
        let (a, b) = pair();
        let latch = Arc::clone(&rig.latch);
        a.on_publish(move |_| {
            latch.end();
            Verdict::Keep
        });
        let permit = open_pass();
        let receipt = rig
            .relay
            .publish_in_pass(&endpoints(&[a.url(), b.url()]), &key_package)
            .await
            .expect("one relay took it");
        assert_eq!(receipt.accepted, endpoints(&[a.url()]));
        assert_eq!(receipt.failed, [], "a relay not asked refused nothing");
        assert_eq!(b.connections(), 0);
        drop(permit);

        // Cut while a frame no relay answered is out: it may have crossed.
        let (a, b) = pair();
        let latch = Arc::clone(&rig.latch);
        a.on_publish(move |_| {
            latch.end();
            Verdict::HangUp
        });
        let permit = open_pass();
        let receipt = rig
            .relay
            .publish_in_pass(&endpoints(&[a.url(), b.url()]), &key_package)
            .await
            .expect("a frame was out");
        assert_eq!((receipt.accepted, receipt.failed), (Vec::new(), Vec::new()));
        assert_eq!((a.offers(), b.connections()), (1, 0));
        drop(permit);
    }

    /// A publication's receipt names as failed the relays that answered
    /// `OK false`, whatever the words, and neither one that answered
    /// nothing nor one that was not reached.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_key_packages_receipt_names_as_failed_only_relays_that_said_no() {
        let rig = rig();
        let key_package = key_package_event(&rig);
        rig.gate.set_background(background(&rig, true, None));
        let _permit = rig.gate.open_for_pass().expect("a permitted hold");
        let (took, no, unclear, silent) = (
            ScriptedRelay::start(),
            ScriptedRelay::start(),
            ScriptedRelay::start(),
            ScriptedRelay::start(),
        );
        no.refuse(|_| true);
        unclear.on_publish(|_| Verdict::Refuse("error: try later".to_owned()));
        silent.on_publish(|_| Verdict::HangUp);
        // A port nothing listens on.
        let gone = ScriptedRelay::start().url().to_owned();

        let receipt = rig
            .relay
            .publish_in_pass(
                &endpoints(&[no.url(), took.url(), silent.url(), &gone, unclear.url()]),
                &key_package,
            )
            .await
            .expect("one relay took it");

        assert_eq!(receipt.accepted, endpoints(&[took.url()]));
        assert_eq!(receipt.failed, endpoints(&[no.url(), unclear.url()]));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_users_change_never_sent_is_held_not_undone_in_a_hold_that_may_not_send() {
        let rig = rig();
        let short = Some(FIRST_SEND_ROOM.saturating_sub(Duration::from_secs(1)));
        let holds: [&dyn Fn(); 5] = [
            &|| rig.gate.set(DriveMode::FinishOnly),
            &|| rig.gate.set_background(background(&rig, false, None)),
            &|| rig.gate.set_background(background(&rig, true, short)),
            &|| {
                rig.gate.set_background(background(&rig, true, None));
                rig.latch.end();
            },
            &|| rig.gate.close(),
        ];
        for open in holds {
            open();
            assert!(!sends_a_users_change(&rig, false).await);
            assert!(!sends_a_users_change(&rig, true).await);
            // The engine's own is undone, as before.
            assert!(!sends_an_engine_commit(&rig).await);
        }
        // A hold that may send makes it.
        rig.gate.set_background(background(&rig, true, None));
        assert!(sends_a_users_change(&rig, false).await);
        assert!(sends_a_users_change(&rig, true).await);
    }

    /// A queued change's commit with an attempt on it is held at each of its
    /// relays in a hold that may not send, one never tried included: undone
    /// at one, it would later reach the others only. What the hold records of
    /// it marks no attempt, so no later hold takes it for a commit already
    /// sent.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_queued_change_tried_before_is_held_at_every_relay_with_no_attempt_marked() {
        let rig = rig();
        let (tried, untried) = (ScriptedRelay::start(), ScriptedRelay::start());
        let request = to_circle(&change_event(&rig), &[tried.url(), untried.url()]);
        let endpoints = request.target.endpoints().to_vec();
        let mut row = staged(&request);
        row.set_queued_intent(MessageId::new(vec![5; 32]))
            .expect("a queued intent");
        row.mark_attempt_started_at(0, 1).expect("a mark");
        let unreachable = Answer::NotSent(Unsent::Unreachable);
        row.record_target_failure_at(
            0,
            failure_of(&endpoints[0], unreachable, 0).expect("a failure"),
            1,
        )
        .expect("a record");

        rig.gate.set(DriveMode::FinishOnly);
        for held_at in [2, 3] {
            for (index, endpoint) in endpoints.iter().enumerate() {
                store(&rig, row.clone());
                let refusal = rig
                    .adapter
                    .refusal_at(&request.message, endpoint)
                    .expect("not let go");
                assert_eq!(
                    refusal.kind,
                    TransportEndpointFailureKind::RetryableUnavailable
                );
                assert!(refusal.proves_nothing_sent());
                row.record_refusal_before_attempt(index, refusal, held_at)
                    .expect("a record");
            }
            assert_eq!(row.outcome().outstanding_targets, 2);
            assert!(!row.possible_exposure());
            assert_eq!(row.first_attempt_at_ms(), Some(1));
        }
        assert_eq!(tried.connections() + untried.connections(), 0);

        rig.gate.set(DriveMode::Full);
        for endpoint in &endpoints {
            assert!(rig.adapter.refusal_at(&request.message, endpoint).is_none());
        }
        assert_eq!(accepted(&rig.adapter.publish_commit(request).await), 2);
    }

    /// A commit whose record could not be read in one hold is no commit
    /// already sent to a later one that may not send: it is held before an
    /// attempt is marked on it, whatever its size.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_commit_unread_in_one_hold_is_no_commit_already_sent_in_the_next() {
        for len in [COMMIT_SIZE_FLOOR, COMMIT_SIZE_FLOOR + 1] {
            let relay = ScriptedRelay::start();
            let rig = rig();
            let request = commit_of_len(&rig, len, &[relay.url()]);
            let endpoint = request.target.endpoints()[0].clone();
            let mut row = staged(&request);
            row.set_host_change("remove_members")
                .expect("a host change");
            store(&rig, row.clone());

            rig.gate.set(DriveMode::FinishOnly);
            rig.rows.broken.store(true, Ordering::SeqCst);
            // As the runtime does with the answer: it marks an attempt only
            // on a target it is given no refusal for, and one killed there
            // leaves the mark.
            let marked = match rig.adapter.refusal_at(&request.message, &endpoint) {
                Some(refusal) => row.record_refusal_before_attempt(0, refusal, 2),
                None => row.mark_attempt_started_at(0, 2),
            };
            assert!(marked.is_ok(), "premise: the answer is recorded");
            store(&rig, row);
            rig.rows.broken.store(false, Ordering::SeqCst);

            // The next hold asks as the runtime does: refused, or let go and
            // sent.
            rig.gate.set(DriveMode::FinishOnly);
            if rig
                .adapter
                .refusal_at(&request.message, &endpoint)
                .is_none()
            {
                let _sent = rig.adapter.publish_commit(request).await;
            }
            assert_eq!(relay.offers(), 0, "{len} bytes: a frame was written");
        }
    }

    // ── Lifetimes ────────────────────────────────────────────────────────────

    #[tokio::test(flavor = "multi_thread")]
    async fn a_welcome_is_not_sent_once_95_hours_have_passed_since_its_wrap_was_made() {
        let relay = ScriptedRelay::start();
        let rig = rig();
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
    async fn a_welcome_larger_than_64_kib_is_sent_and_a_too_large_answer_is_classed_by_size() {
        let (capped, taking) = (ScriptedRelay::start(), ScriptedRelay::start());
        capped.on_publish(|_| Verdict::Refuse("invalid: event too large: 65536".to_owned()));
        let rig = rig();
        let recipient = Tag::public_key(Keys::generate().public_key());
        let welcome = signed(
            Kind::GiftWrap,
            vec![recipient],
            &"a".repeat(64 * 1024),
            rig.clock.secs(),
        );
        let request = to_inbox(&welcome, &[capped.url(), taking.url()]);
        let len = request.message.payload.len();

        let report = rig
            .adapter
            .publish(request)
            .await
            .expect("one relay took it");

        assert_eq!(taking.published(), vec![welcome]);
        assert_eq!(report.accepted.len(), 1);
        assert_eq!(report.failed.len(), 1);
        let refused = &report.failed[0];
        assert_eq!(
            (refused.kind, refused.rejection_category),
            (
                TransportEndpointFailureKind::TerminalRejected,
                Some(TransportEndpointRejectionCategory::TooLarge)
            )
        );
        assert_eq!(refused.size_class, Some(EventSizeClass::of_bytes(len)));
        assert_eq!((capped.offers(), taking.offers()), (1, 1));
    }

    /// A commit whose signed event is `len` bytes, to `urls`.
    fn commit_of_len(rig: &Rig, len: usize, urls: &[&str]) -> TransportPublishRequest {
        let of = |content: usize| {
            let event = signed(
                Kind::MlsGroupMessage,
                vec![h_tag()],
                &"a".repeat(content),
                rig.clock.secs(),
            );
            to_circle(&event, urls)
        };
        let request = of(len - of(0).message.payload.len());
        assert_eq!(request.message.payload.len(), len);
        request
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_commit_above_the_floor_never_sent_is_undone_with_no_frame_in_any_mode() {
        let relay = ScriptedRelay::start();
        let rig = rig();
        let at_floor = commit_of_len(&rig, COMMIT_SIZE_FLOOR, &[relay.url()]);
        store(&rig, staged(&at_floor));
        assert!(rig
            .adapter
            .commit_size_refusals(&at_floor.message, &at_floor.target)
            .await
            .is_empty());
        assert_eq!(accepted(&rig.adapter.publish_commit(at_floor).await), 1);

        let holds: [&dyn Fn(); 4] = [
            &|| rig.gate.set(DriveMode::Full),
            &|| rig.gate.set(DriveMode::FinishOnly),
            &|| rig.gate.set_background(background(&rig, true, None)),
            &|| rig.gate.close(),
        ];
        for open in holds {
            open();
            for asked in [false, true] {
                let over = commit_of_len(&rig, COMMIT_SIZE_FLOOR + 1, &[relay.url()]);
                let mut row = staged(&over);
                if asked {
                    row.set_host_change("remove_members")
                        .expect("a host change");
                }
                store(&rig, row);
                let refusals = rig
                    .adapter
                    .commit_size_refusals(&over.message, &over.target)
                    .await;
                assert_eq!(refusals.len(), 1);
                let refused = &refusals[0];
                assert_eq!(refused.endpoint.as_str(), relay.url());
                assert_eq!(
                    (refused.kind, refused.rejection_category),
                    (
                        TransportEndpointFailureKind::NotExposed,
                        Some(TransportEndpointRejectionCategory::TooLarge)
                    )
                );
                assert_eq!(
                    refused.size_class,
                    Some(EventSizeClass::of_bytes(COMMIT_SIZE_FLOOR + 1))
                );
                assert!(refused.proves_nothing_sent() && refused.is_size_refusal());
            }
        }
        assert_eq!(relay.offers(), 1, "only the commit at the floor");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_commit_above_the_floor_already_sent_is_sent_again_and_one_unread_is_held() {
        let relay = ScriptedRelay::start();
        let rig = rig();
        rig.gate.set(DriveMode::FinishOnly);
        let over = commit_of_len(&rig, COMMIT_SIZE_FLOOR + 1, &[relay.url()]);
        let mut row = staged(&over);
        row.mark_attempt_started_at(0, 1).expect("a mark");
        row.record_target_failure(
            0,
            failure_of(&over.target.endpoints()[0], Answer::Unanswered, 0).expect("a failure"),
        )
        .expect("a record");
        store(&rig, row);

        assert!(rig
            .adapter
            .commit_size_refusals(&over.message, &over.target)
            .await
            .is_empty());
        assert_eq!(accepted(&rig.adapter.publish_commit(over).await), 1);

        // A record that cannot be read, in a full hold: neither undone nor
        // sent, and held before an attempt is marked on it.
        rig.gate.set(DriveMode::Full);
        rig.rows.broken.store(true, Ordering::SeqCst);
        let unread = commit_of_len(&rig, COMMIT_SIZE_FLOOR + 1, &[relay.url()]);
        let refusals = rig
            .adapter
            .commit_size_refusals(&unread.message, &unread.target)
            .await;
        assert_eq!(refusals.len(), 1);
        assert_eq!(
            refusals[0].kind,
            TransportEndpointFailureKind::RetryableUnavailable
        );
        assert!(refusals[0].proves_nothing_sent());
        let held = failure(rig.adapter.publish_commit(unread).await);
        assert_eq!(
            (held.kind, held.pre_send),
            (TransportEndpointFailureKind::RetryableUnavailable, true)
        );
        assert_eq!(relay.offers(), 1);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_location_is_not_sent_when_a_send_could_outlive_its_own_expiration() {
        let relay = ScriptedRelay::start();
        let mut rig = rig();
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

    #[tokio::test]
    async fn a_location_that_waited_for_a_close_past_its_edge_is_not_written() {
        let relay = ScriptedRelay::start();
        let mut rig = rig();
        rig.adapter.location = Budget {
            dial: Duration::from_secs(5),
            answer: Duration::from_secs(5),
            ..unpaced(AMPLE)
        };
        let event = location_event(&rig, rig.clock.secs() + 12);
        let closing = rig.relay.pool.begin_close(|_| true).expect("idle");
        let send = rig.adapter.publish(to_circle(&event, &[relay.url()]));
        futures::pin_mut!(send);
        assert!(futures::poll!(&mut send).is_pending(), "it waits");

        // It was begun with two seconds to spare.
        rig.clock.advance(Duration::from_secs(3));
        drop(closing);

        assert_eq!(
            failure(send.await).kind,
            TransportEndpointFailureKind::NotExposed
        );
        assert_eq!((relay.offers(), relay.connections()), (0, 0));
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
        let mut rig = rig();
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
        let rig = rig();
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

    /// A commit an earlier version staged names no change on its record, only
    /// by the intent kept for its stored message: a removal so named is held
    /// to the same rule.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_removal_an_earlier_version_staged_is_never_reported_as_a_refusal_that_ends_it() {
        use TransportEndpointFailureKind::{PossiblyExposed, TerminalRejected};
        let blocked = Some(TransportEndpointRejectionCategory::Blocked);
        let group = GroupId::new(vec![7; 32]);
        let removal = SendIntent::RemoveMembers {
            group_id: group.clone(),
            members: vec![MemberId::new(vec![3; 32])],
        };
        let rename = SendIntent::UpdateGroupData {
            group_id: group,
            name: Some("renamed".to_owned()),
            description: None,
        };
        // `staged` keeps the commit's own message as its origin.
        let earlier = |intent: SendIntent| {
            move |rig: &Rig, request: &TransportPublishRequest| {
                let row = staged(request);
                let origin = row.pending_origin_message_id().expect("an origin").clone();
                locked(&rig.rows.own).insert(origin, intent);
                store(rig, row);
            }
        };

        let removed = refused_commit(earlier(removal.clone())).await;
        assert_eq!(
            (removed.kind, removed.rejection_category),
            (PossiblyExposed, blocked)
        );
        let renamed = refused_commit(earlier(rename)).await;
        assert_eq!(
            (renamed.kind, renamed.rejection_category),
            (TerminalRejected, blocked)
        );
        // An intent the store cannot read is read as "it is a removal".
        let unread = refused_commit(|rig, request| {
            store(rig, staged(request));
            rig.rows.own_broken.store(true, Ordering::SeqCst);
        })
        .await;
        assert_eq!(unread.kind, PossiblyExposed);

        // Refused for authentication, it ends all the same.
        let walled = demanding_auth();
        let rig = rig();
        let request = to_circle(&change_event(&rig), &[walled.url()]);
        earlier(removal)(&rig, &request);
        let refused = failure(rig.adapter.publish_commit(request).await);
        assert_eq!(
            (refused.kind, refused.rejection_category),
            (
                TerminalRejected,
                Some(TransportEndpointRejectionCategory::AuthRequired)
            )
        );
    }

    // ── Routing ──────────────────────────────────────────────────────────────

    #[tokio::test(flavor = "multi_thread")]
    async fn routing_leaves_out_an_endpoint_haven_does_not_dial_and_keeps_the_rest() {
        let Rig { routing, gate, .. } = rig();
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
        let permit = gate.location_send(CIRCLE.to_vec(), 0);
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
    async fn a_relay_a_route_names_twice_is_one_target_written_once_and_counted_once() {
        let (taking, refusing) = (ScriptedRelay::start(), ScriptedRelay::start());
        refusing.on_publish(|_| Verdict::Refuse("blocked: not here".to_owned()));
        let mut rig = rig();
        // No grace cut: the refusing relay's own answer is what is read.
        rig.adapter.location.grace = AMPLE.answer;
        let respelled = format!("{}/", taking.url());
        rig.routing.set_circle(
            CIRCLE.to_vec(),
            Some(CircleRoute {
                group: GroupId::new(vec![7; 32]),
                relays: endpoints(&[taking.url(), refusing.url(), &respelled]),
                retained_since: None,
            }),
        );
        let event = location_event(&rig, rig.clock.secs() + 228);
        let message = message(
            &event,
            TransportEnvelope::GroupMessage {
                transport_group_id: CIRCLE.to_vec(),
            },
        );
        let _permit = rig.gate.location_send(CIRCLE.to_vec(), 0);
        let target = rig.routing.publish_target(&message).expect("a route");
        let required_acks = rig.routing.required_acks(&target);

        let report = rig
            .adapter
            .publish(TransportPublishRequest {
                account_id: MemberId::new(vec![1; 32]),
                message,
                target,
                required_acks,
            })
            .await
            .expect("one relay took it");

        assert_eq!((taking.offers(), refusing.offers()), (1, 1));
        assert_eq!(required_acks, 2, "every relay answers for itself, once");
        assert_eq!(report.accepted.len(), 1);
        assert!(!report.met_required_acks());

        // Host case, a default port and an empty path name one relay: its
        // first spelling stays, in the list's order, wherever a list is routed.
        let listed = endpoints(&[
            "wss://Relay.Example",
            "wss://other.example",
            "wss://relay.example:443/",
        ]);
        let kept = endpoints(&["wss://Relay.Example", "wss://other.example"]);
        rig.routing.set_circle(
            CIRCLE.to_vec(),
            Some(CircleRoute {
                group: GroupId::new(vec![7; 32]),
                relays: listed.clone(),
                retained_since: None,
            }),
        );
        assert_eq!(rig.routing.group_subscriptions()[0].endpoints, kept);
        let member = MemberId::new(vec![2; 32]);
        rig.routing.set_inbox(member.clone(), listed.clone());
        assert_eq!(
            rig.routing
                .inbox_target(&member)
                .expect("a route")
                .endpoints(),
            kept
        );
        rig.routing.set_own(listed.clone(), listed);
        assert_eq!(rig.routing.local_inbox_endpoints(), kept);
        assert_eq!(rig.routing.key_package_endpoints(), kept);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_target_another_client_chose_that_haven_does_not_dial_is_ended_unsent() {
        let rig = rig();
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

    /// A stop ends a send where it stands, dialling or written; the hold
    /// begins no other, and keeps what it was answered before.
    #[tokio::test]
    async fn a_stop_ends_a_send_where_it_stands_and_its_hold_begins_no_other() {
        for (stall, ended) in [
            (Stall::BeforeUpgrade, Answer::NotSent(Unsent::Abandoned)),
            (Stall::BeforeReading, Answer::Unanswered),
        ] {
            let mut stalled = Below::start(stall);
            let rig = rig();
            let endpoint = TransportEndpoint(stalled.url.clone());
            let events = [change_event(&rig), change_event(&rig)];
            let send = |event| {
                let checked = Checked::of(event).expect("a signed event");
                rig.relay.send(&endpoint, checked, AMPLE, None)
            };
            rig.gate.note(|tally| tally.accepted = true);
            let began = tokio::time::Instant::now();

            let (answer, ()) = tokio::join!(send(&events[0]), async {
                if stall == Stall::BeforeReading {
                    let written = stalled.unread.wait_for(|unread| *unread).await;
                    written.expect("the relay runs");
                }
                while stalled.dials.load(Ordering::SeqCst) == 0 {
                    tokio::task::yield_now().await;
                }
                rig.gate.stop_sends();
            });

            assert_eq!(answer, ended);
            assert!(began.elapsed() < AMPLE.dial, "it waited its budget out");
            assert_eq!(send(&events[1]).await, Answer::NotSent(Unsent::Held));
            assert!(rig.gate.take_tally().accepted);
        }
    }

    /// A relay whose dial has been answered when the session is stopped is
    /// not written to: the send ends as one that sent nothing.
    #[tokio::test]
    async fn a_relay_connected_as_the_session_stops_is_not_written_to() {
        let relay = ScriptedRelay::start();
        let (connects, held) = watch::channel(false);
        relay.hold_dials(held);
        let rig = rig();
        let event = change_event(&rig);
        let endpoint = TransportEndpoint(relay.url().to_owned());
        let checked = Checked::of(&event).expect("a signed event");
        let send = rig.relay.send(&endpoint, checked, AMPLE, None);
        futures::pin_mut!(send);
        assert!(futures::poll!(&mut send).is_pending(), "it dials");

        // Nothing polls the send until it is both connected and stopped.
        connects.send_replace(true);
        let up = || async {
            let relays = rig.relay.client.relays().await;
            relays.values().any(|relay| relay.status().is_connected())
        };
        while !up().await {
            tokio::task::yield_now().await;
        }
        rig.gate.stop_sends();

        assert_eq!(send.await, Answer::NotSent(Unsent::Held));
        assert_eq!(relay.offers(), 0);
    }

    /// MDK drops a send still dialling once another relay has the event. The
    /// next send to that relay joins the dial left behind, which ends at the
    /// dropped send's deadline: it then dials for itself, in what is left of
    /// its own dial budget and no longer.
    #[tokio::test]
    async fn a_send_that_joined_a_dropped_sends_dial_dials_again_when_it_fails() {
        for answers in [true, false] {
            let mut stalled = Below::start(Stall::BeforeUpgrade);
            let rig = rig();
            let endpoint = TransportEndpoint(stalled.url.clone());
            let (first, second) = (change_event(&rig), change_event(&rig));
            let send = |event, budget| {
                let checked = Checked::of(event).expect("a signed event");
                rig.relay.send(&endpoint, checked, budget, None)
            };
            let dials = |count| {
                let dials = Arc::clone(&stalled.dials);
                async move {
                    while dials.load(Ordering::SeqCst) < count {
                        tokio::task::yield_now().await;
                    }
                }
            };
            {
                let dropped = send(&first, CHANGE_BUDGET);
                futures::pin_mut!(dropped);
                tokio::select! {
                    answer = &mut dropped => panic!("ended before it was dropped: {answer:?}"),
                    () = dials(1) => {}
                }
            }

            // It has the relay's whole AMPLE budget, and joins.
            let began = tokio::time::Instant::now();
            let joining = send(&second, AMPLE);
            futures::pin_mut!(joining);
            assert!(futures::poll!(&mut joining).is_pending());
            tokio::time::pause();
            tokio::time::advance(CHANGE_BUDGET.dial).await;
            tokio::time::resume();
            tokio::select! {
                answer = &mut joining => panic!("ended with no dial of its own: {answer:?}"),
                () = dials(2) => {}
            }

            if !answers {
                tokio::time::pause();
                assert_eq!(joining.await, Answer::NotSent(Unsent::Unreachable));
                let took = began.elapsed();
                tokio::time::resume();
                assert!(
                    took < AMPLE.dial + CHANGE_BUDGET.dial,
                    "a budget of its own"
                );
                continue;
            }
            stalled.release.send_replace(true);
            tokio::select! {
                answer = &mut joining => panic!("ended before its frame was read: {answer:?}"),
                read = async {
                    // The connection given up reports its end, and no event.
                    while stalled.read.recv().await.expect("the relay runs").is_none() {}
                } => read,
            }
        }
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
        let rig = rig();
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
        let rig = rig();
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

    /// A read under way on the publish pool as a relay acknowledges a commit
    /// or a location gets its whole answer on that relay's socket: an
    /// acknowledged send ends neither the relay object nor its connection.
    /// With no close asked of the pool: one asked for is made as the last
    /// attempt ends (`relay::send_pool`).
    ///
    /// The relay sets the order: it acknowledges the event only in answer to
    /// the read's REQ, which it is sent once it holds the event, and serves
    /// the read only once the send has ended.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_fanout_publish_never_cuts_a_read_that_starts_as_it_ends() {
        for commit in [true, false] {
            let what = if commit { "a commit" } else { "a location" };
            let relay = ScriptedRelay::start();
            // The transport rides the manager's publish client, as a
            // session's does, so the manager's fetch shares its pool.
            let manager = RelayManager::new();
            let rig = rig_over(manager.publish_client().clone(), Arc::default());
            let url = RelayUrl::parse(relay.url()).expect("a relay url");
            let socket = fresh_publish_target(&rig.relay.client, &url).await;
            let socket = socket.expect("the pool registers it");
            let event = if commit {
                change_event(&rig)
            } else {
                location_event(&rig, rig.clock.secs() + 228)
            };
            let _permit = (!commit).then(|| rig.gate.location_send(CIRCLE.to_vec(), 0));
            let (offered, mut reached) = watch::channel(false);
            relay.on_publish(move |_| {
                offered.send_replace(true);
                Verdict::KeepSilently
            });
            let (ended, send_ended) = watch::channel(false);
            relay.answer(
                |_| true,
                vec![
                    Frame::Text(serde_json::json!(["OK", event.id, true, ""]).to_string()),
                    Frame::Hold(send_ended),
                    Frame::Event(event.clone()),
                    Frame::Eose,
                ],
            );

            let read = async {
                reached.wait_for(|offered| *offered).await.expect("it runs");
                let asked = nostr::prelude::Filter::new().id(event.id).limit(1);
                let answers = manager
                    .fetch_events_per_relay(asked, &[relay.url().to_owned()])
                    .await;
                answers.expect("never errs").remove(0)
            };
            let send = async {
                let request = to_circle(&event, &[relay.url()]);
                let result = if commit {
                    rig.adapter.publish_commit(request).await
                } else {
                    rig.adapter.publish(request).await
                };
                ended.send_replace(true);
                result
            };
            let (answer, result) = tokio::join!(read, send);

            assert_eq!(accepted(&result), 1, "{what}: the relay acknowledged it");
            assert!(
                answer.drained && answer.events == [event],
                "{what}: the read under way as the send ended did not get its \
                 whole answer",
            );
            assert_eq!(
                (socket.status(), relay.connections()),
                (RelayStatus::Connected, 1),
                "{what}: the send ended the relay object the read was on",
            );
        }
    }

    /// A relay that never answers keeps its socket for the attempt's own
    /// budget and no longer, once the pool is asked to be closed.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_silent_relays_socket_is_closed_when_its_attempt_runs_out() {
        let relay = ScriptedRelay::start();
        let (offered, mut reached) = watch::channel(false);
        relay.on_publish(move |_| {
            offered.send_replace(true);
            Verdict::KeepSilently
        });
        let rig = rig();
        let event = change_event(&rig);
        let checked = Checked::of(&event).expect("a signed event");
        let endpoint = TransportEndpoint(relay.url().to_owned());

        let (answer, ()) = tokio::join!(rig.relay.send(&endpoint, checked, SILENT, None), async {
            reached.wait_for(|offered| *offered).await.expect("it runs");
            let asked = crate::relay::send_pool::CloseUntil::Closed;
            rig.relay.pool.close_when_idle(asked).await;
        });

        assert_eq!(answer, Answer::Unanswered);
        rig.relay.pool.close_ended().await;
        assert!(rig.relay.client.relays().await.is_empty());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn two_sends_to_one_relay_are_never_under_way_at_once() {
        let relay = ScriptedRelay::start();
        let rig = rig();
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
        let rig = rig();
        let event = location_event(&rig, rig.clock.secs() + 228);
        let _permit = rig.gate.location_send(CIRCLE.to_vec(), 0);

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
        let mut rig = rig();
        // No grace cut: the refusing relay's own answer is what is read.
        rig.adapter.location.grace = AMPLE.answer;
        let event = location_event(&rig, rig.clock.secs() + 228);
        let permit = rig.gate.location_send(CIRCLE.to_vec(), 0);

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
        let mut rig = rig();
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

    /// Every attempt of a location runs at once, so this is the longest a
    /// send of it can take: the figure its callers budget for.
    #[test]
    fn a_location_send_takes_no_longer_than_its_callers_are_told() {
        let longest = LOCATION_BUDGET.dial + LOCATION_BUDGET.answer;
        assert_eq!(longest, Duration::from_millis(LOCATION_SEND_MS));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_location_is_not_dialled_to_a_relay_whose_dial_just_failed() {
        let closed = Below::start(Stall::Closes);
        let rig = rig();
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

    // ── The authentication wall ──────────────────────────────────────────────

    /// A relay that answers every event `auth-required:` and challenges.
    fn demanding_auth() -> ScriptedRelay {
        let relay = ScriptedRelay::start();
        relay.accept_auth();
        relay.on_publish(auth_required);
        relay
    }

    fn auth_required(event: &Event) -> Verdict {
        Verdict::Frames(vec![
            serde_json::json!(["OK", event.id.to_hex(), false, "auth-required: sign in"])
                .to_string(),
            serde_json::json!(["AUTH", "challenge"]).to_string(),
        ])
    }

    /// One send of a new commit straight to `relay`, past the gate.
    async fn send_once(rig: &Rig, relay: &ScriptedRelay, budget: Budget) -> Answer {
        let event = change_event(rig);
        let checked = Checked::of(&event).expect("a signed event");
        let endpoint = TransportEndpoint(relay.url().to_owned());
        rig.relay.send(&endpoint, checked, budget, None).await
    }

    fn wall_of(rig: &Rig, relay: &ScriptedRelay) -> Wall {
        rig.relay.wall(&TransportEndpoint(relay.url().to_owned()))
    }

    const REFUSED_FOR_AUTH: Answer = Answer::Refused {
        category: TransportEndpointRejectionCategory::AuthRequired,
        clock: None,
    };

    #[tokio::test(flavor = "multi_thread")]
    async fn an_auth_required_answer_is_a_final_refusal_and_walls_the_relay() {
        let relay = demanding_auth();
        let rig = rig();
        let event = change_event(&rig);
        let request = to_circle(&event, &[relay.url()]);
        store(&rig, staged(&request));
        assert_eq!(wall_of(&rig, &relay), Wall::Open);

        let refused = failure(rig.adapter.publish_commit(request).await);

        assert_eq!(
            (refused.kind, refused.rejection_category),
            (
                TransportEndpointFailureKind::TerminalRejected,
                Some(TransportEndpointRejectionCategory::AuthRequired)
            )
        );
        assert_eq!(relay.offers(), 1);
        assert_eq!(relay.connections(), 1);
        assert_eq!(wall_of(&rig, &relay), Wall::Walled);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_removal_a_relay_refuses_for_authentication_is_refused_for_good() {
        use TransportEndpointFailureKind::{PossiblyExposed, TerminalRejected};
        let (walled, blocking) = (demanding_auth(), ScriptedRelay::start());
        blocking.on_publish(|_| Verdict::Refuse("blocked: not welcome".to_owned()));
        let rig = rig();
        let request = to_circle(&change_event(&rig), &[walled.url(), blocking.url()]);
        let mut row = staged(&request);
        row.set_host_change("remove_members")
            .expect("a host change");
        store(&rig, row);

        let failed = failures(rig.adapter.publish_commit(request).await);

        assert_eq!(failed.len(), 2);
        assert_eq!(
            (failed[0].kind, failed[0].rejection_category),
            (
                TerminalRejected,
                Some(TransportEndpointRejectionCategory::AuthRequired)
            )
        );
        assert_eq!(
            failed[1].kind, PossiblyExposed,
            "a refusal another send can change"
        );

        // Refused for authentication everywhere: it ends.
        let walled = demanding_auth();
        let request = to_circle(&change_event(&rig), &[walled.url()]);
        let mut row = staged(&request);
        row.set_host_change("remove_members")
            .expect("a host change");
        store(&rig, row);
        let refused = failure(rig.adapter.publish_commit(request).await);
        assert_eq!(refused.kind, TerminalRejected);
    }

    /// The runtime mines for a Welcome whose refusal is named as a demand for
    /// proof of work, so a Welcome's never is. A circle's event keeps the name
    /// and the class it is judged by; a removal's is not one that ends it.
    #[tokio::test(flavor = "multi_thread")]
    async fn only_a_welcomes_demand_for_proof_of_work_is_kept_from_the_runtime() {
        use TransportEndpointFailureKind::{PossiblyExposed, TerminalRejected};
        use TransportEndpointRejectionCategory::{Pow, Restricted};
        let relay = ScriptedRelay::start();
        relay.on_publish(|_| Verdict::Refuse("pow: difficulty 28 is required".to_owned()));
        let told = |failure: TransportEndpointFailure| {
            assert_eq!(failure.required_pow_difficulty, None);
            (failure.kind, failure.rejection_category)
        };

        let rig = rig();
        let welcome = to_inbox(&welcome_event(rig.clock.secs()), &[relay.url()]);
        assert_eq!(
            told(failure(rig.adapter.publish(welcome).await)),
            (TerminalRejected, Some(Restricted))
        );

        for (change, kind) in [
            ("update_group_data", TerminalRejected),
            ("remove_members", PossiblyExposed),
        ] {
            let request = to_circle(&change_event(&rig), &[relay.url()]);
            let mut row = staged(&request);
            row.set_host_change(change).expect("a host change");
            store(&rig, row);
            assert_eq!(
                told(failure(rig.adapter.publish_commit(request).await)),
                (kind, Some(Pow)),
                "{change}"
            );
        }
        assert_eq!(relay.offers(), 3, "one frame each");
    }

    /// A commit drained from a queued change and refused for authentication
    /// keeps that change, with its circle, for the fold, across holds, until
    /// the fold forgets it; nothing else is kept.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_queued_change_whose_commit_a_relay_refused_for_authentication_is_kept_until_settled()
    {
        let intent = MessageId::new(vec![5; 32]);
        let group = GroupId::new(vec![7; 32]);
        let drained = |rig: &Rig, request: &TransportPublishRequest| {
            let mut row = staged(request);
            row.set_queued_intent(intent.clone())
                .expect("a queued intent");
            store(rig, row);
        };

        let walled = demanding_auth();
        let held = rig();
        let request = to_circle(&change_event(&held), &[walled.url()]);
        drained(&held, &request);
        let refused = failure(held.adapter.publish_commit(request).await);
        assert_eq!(
            refused.rejection_category,
            Some(TransportEndpointRejectionCategory::AuthRequired)
        );
        let kept = held.gate.refused_drains();
        assert!(kept.len() == 1 && kept[0] == (group.clone(), intent.clone()));
        assert!(held.gate.holds_refused_drain(&group));
        assert!(!held.gate.holds_refused_drain(&GroupId::new(vec![8; 32])));
        // Holds begin and end; it stays until the fold forgets it.
        held.gate.set(DriveMode::FinishOnly);
        held.gate.close();
        assert_eq!(held.gate.refused_drains().len(), 1, "a hold forgot it");
        held.gate.forget_refused_drain(&intent);
        assert!(held.gate.refused_drains().is_empty());
        assert!(!held.gate.holds_refused_drain(&group));

        // Taken, refused otherwise, a commit no queued change carries, or an
        // event that is not a commit: nothing is kept.
        let kept = |verdict: fn(&Event) -> Verdict, queued: bool, commit: bool| {
            let drained = &drained;
            async move {
                let relay = ScriptedRelay::start();
                relay.on_publish(verdict);
                let rig = rig();
                let request = to_circle(&change_event(&rig), &[relay.url()]);
                if queued {
                    drained(&rig, &request);
                } else {
                    let mut row = staged(&request);
                    row.set_host_change("remove_members")
                        .expect("a host change");
                    store(&rig, row);
                }
                let _ = if commit {
                    rig.adapter.publish_commit(request).await
                } else {
                    rig.adapter.publish(request).await
                };
                assert!(relay.offers() > 0, "premise: the relay was asked");
                rig.gate.refused_drains().len()
            }
        };
        assert_eq!(kept(auth_required, true, true).await, 1, "premise");
        assert_eq!(kept(|_| Verdict::Keep, true, true).await, 0);
        assert_eq!(
            kept(
                |_| Verdict::Refuse("blocked: not welcome".to_owned()),
                true,
                true
            )
            .await,
            0
        );
        assert_eq!(kept(auth_required, false, true).await, 0);
        assert_eq!(kept(auth_required, true, false).await, 0);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_auth_required_answer_walls_the_relay_until_an_acceptance_or_another_refusal() {
        let relay = ScriptedRelay::start();
        let offers = AtomicUsize::new(0);
        relay.on_publish(move |event| match offers.fetch_add(1, Ordering::SeqCst) {
            1 => Verdict::KeepSilently,
            2 => Verdict::HangUp,
            3 => Verdict::Keep,
            5 => Verdict::Refuse("blocked: not here".to_owned()),
            7 => Verdict::KeepSaying("duplicate: already have this event".to_owned()),
            _ => auth_required(event),
        });
        let rig = rig();

        assert_eq!(send_once(&rig, &relay, AMPLE).await, REFUSED_FOR_AUTH);
        assert_eq!(wall_of(&rig, &relay), Wall::Walled);
        // A timeout and a lost `OK` say nothing about it.
        assert_eq!(send_once(&rig, &relay, SILENT).await, Answer::Unanswered);
        assert_eq!(wall_of(&rig, &relay), Wall::Walled);
        assert_eq!(send_once(&rig, &relay, AMPLE).await, Answer::Unanswered);
        assert_eq!(wall_of(&rig, &relay), Wall::Walled);
        assert_eq!(
            send_once(&rig, &relay, AMPLE).await,
            Answer::Accepted { duplicate: false }
        );
        assert_eq!(wall_of(&rig, &relay), Wall::Open);

        assert_eq!(send_once(&rig, &relay, AMPLE).await, REFUSED_FOR_AUTH);
        assert_eq!(wall_of(&rig, &relay), Wall::Walled);
        assert!(matches!(
            send_once(&rig, &relay, AMPLE).await,
            Answer::Refused {
                category: TransportEndpointRejectionCategory::Blocked,
                ..
            }
        ));
        assert_eq!(wall_of(&rig, &relay), Wall::Open);

        assert_eq!(send_once(&rig, &relay, AMPLE).await, REFUSED_FOR_AUTH);
        assert_eq!(
            send_once(&rig, &relay, AMPLE).await,
            Answer::Accepted { duplicate: true }
        );
        assert_eq!(wall_of(&rig, &relay), Wall::Open);
    }

    /// A commit the engine staged by itself, recorded, to `relays`.
    fn engine_commit(rig: &Rig, relays: &[&ScriptedRelay]) -> TransportPublishRequest {
        let urls: Vec<&str> = relays.iter().map(|relay| relay.url()).collect();
        let request = to_circle(&change_event(rig), &urls);
        store(rig, staged(&request));
        request
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_engine_commit_to_a_walled_route_is_undone_with_no_frame_in_every_mode_until_the_wall_is_due(
    ) {
        let relay = demanding_auth();
        let rig = rig();
        assert_eq!(send_once(&rig, &relay, AMPLE).await, REFUSED_FOR_AUTH);

        let holds: [&dyn Fn(); 3] = [
            &|| rig.gate.set(DriveMode::Full),
            &|| rig.gate.set(DriveMode::FinishOnly),
            &|| rig.gate.set_background(background(&rig, true, None)),
        ];
        for open in holds {
            open();
            let request = engine_commit(&rig, &[&relay]);
            let refusals = rig
                .adapter
                .commit_size_refusals(&request.message, &request.target)
                .await;
            assert_eq!(refusals.len(), 1);
            assert_eq!(refusals[0].kind, TransportEndpointFailureKind::NotExposed);
            assert!(refusals[0].proves_nothing_sent());
            assert!(rig.gate.take_tally().gate_declined);
        }
        assert_eq!(relay.offers(), 1, "no frame after the refusal");

        rig.clock.advance(AMBIGUOUS_RETRY_BASE);
        assert_eq!(wall_of(&rig, &relay), Wall::Due);
        rig.gate.set(DriveMode::Full);
        let request = engine_commit(&rig, &[&relay]);
        assert!(rig
            .adapter
            .commit_size_refusals(&request.message, &request.target)
            .await
            .is_empty());
        let _ = rig.adapter.publish_commit(request).await;
        assert_eq!(relay.offers(), 2, "the re-test");
        assert_eq!(wall_of(&rig, &relay), Wall::Walled);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_engine_commit_goes_to_the_open_relays_of_a_partly_walled_route_and_not_to_the_walled_one(
    ) {
        let (walled, open) = (demanding_auth(), ScriptedRelay::start());
        let rig = rig();
        assert_eq!(send_once(&rig, &walled, AMPLE).await, REFUSED_FOR_AUTH);
        let event = change_event(&rig);
        store(
            &rig,
            staged(&to_circle(&event, &[walled.url(), open.url()])),
        );
        // MDK asks for each endpoint on its own.
        let adapter = &rig.adapter;
        let refusals = |relay: &ScriptedRelay| {
            let request = to_circle(&event, &[relay.url()]);
            async move {
                adapter
                    .commit_size_refusals(&request.message, &request.target)
                    .await
            }
        };

        let at_walled = refusals(&walled).await;
        assert_eq!(at_walled.len(), 1);
        assert_eq!(at_walled[0].kind, TransportEndpointFailureKind::NotExposed);
        assert!(refusals(&open).await.is_empty());
        let sent = rig
            .adapter
            .publish_commit(to_circle(&event, &[open.url()]))
            .await;

        assert_eq!(accepted(&sent), 1);
        assert_eq!(
            (walled.offers(), open.offers()),
            (1, 1),
            "the walled relay saw only the send that walled it"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_users_change_to_a_walled_route_is_sent() {
        let relay = demanding_auth();
        let rig = rig();
        assert_eq!(send_once(&rig, &relay, AMPLE).await, REFUSED_FOR_AUTH);

        for queued in [false, true] {
            let request = to_circle(&change_event(&rig), &[relay.url()]);
            let mut row = staged(&request);
            if queued {
                row.set_queued_intent(MessageId::new(vec![5; 32]))
                    .expect("a queued intent");
            } else {
                row.set_host_change("add_members").expect("a host change");
            }
            store(&rig, row);
            assert!(rig
                .adapter
                .commit_size_refusals(&request.message, &request.target)
                .await
                .is_empty());
            let refused = failure(rig.adapter.publish_commit(request).await);
            assert_eq!(
                refused.rejection_category,
                Some(TransportEndpointRejectionCategory::AuthRequired)
            );
        }
        assert_eq!(relay.offers(), 3, "each change re-tested the wall");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_wall_is_retested_at_most_once_per_wait() {
        let relay = demanding_auth();
        let rig = rig();
        let circles = AtomicUsize::new(0);
        // Each for another circle: the wall is the relay's, whichever
        // circle's commit re-tests it.
        let ask = || async {
            let circle = u8::try_from(circles.fetch_add(1, Ordering::SeqCst)).expect("a few");
            let mut request = to_circle(&change_event(&rig), &[relay.url()]);
            let group = GroupId::new(vec![circle; 32]);
            if let TransportPublishTarget::Group { group_id, .. } = &mut request.target {
                *group_id = group.clone();
            }
            let row = OutboundFanout::stage(
                request.clone(),
                Some(PendingStateRef::new(1)),
                Some(group),
                1,
            );
            store(&rig, row.expect("a fanout stages"));
            let refusals = rig
                .adapter
                .commit_size_refusals(&request.message, &request.target)
                .await;
            if refusals.is_empty() {
                let _ = rig.adapter.publish_commit(request).await;
            }
        };

        ask().await;
        assert_eq!(relay.offers(), 1);
        for _ in 0..5 {
            rig.clock.advance(Duration::from_secs(5));
            ask().await;
        }
        assert_eq!(relay.offers(), 1, "inside the first 30 s");
        rig.clock.advance(Duration::from_secs(5));
        ask().await;
        ask().await;
        assert_eq!(relay.offers(), 2, "one re-test, then walled again");
        // The next wait is twice as long.
        rig.clock.advance(AMBIGUOUS_RETRY_BASE);
        ask().await;
        assert_eq!(relay.offers(), 2);
        rig.clock.advance(AMBIGUOUS_RETRY_BASE);
        ask().await;
        assert_eq!(relay.offers(), 3);
    }

    #[test]
    fn a_route_is_walled_only_while_every_relay_of_it_is() {
        let Rig {
            routing,
            relay,
            clock,
            ..
        } = rig();
        let listed = endpoints(&[
            "wss://relay.example",
            "wss://other.example",
            "wss://10.0.0.7",
        ]);
        let answer = |url: &str, answer: Answer| {
            let url = RelayUrl::parse(url).expect("a relay url");
            relay.remember(&url, EventId::from_byte_array([0; 32]), answer, true);
        };
        routing.set_circle(
            CIRCLE.to_vec(),
            Some(CircleRoute {
                group: GroupId::new(vec![7; 32]),
                relays: listed,
                retained_since: None,
            }),
        );
        assert!(!routing.route_walled(&CIRCLE));
        assert!(!routing.route_walled(&[1; 32]), "no route");

        answer("wss://relay.example", REFUSED_FOR_AUTH);
        assert!(!routing.route_walled(&CIRCLE));
        // A relay Haven does not send to is not part of the route.
        answer("wss://other.example", REFUSED_FOR_AUTH);
        assert!(routing.route_walled(&CIRCLE));
        // A wall that is due still stands until a relay answers otherwise.
        clock.advance(AMBIGUOUS_RETRY_BASE);
        assert!(routing.route_walled(&CIRCLE));

        answer("wss://other.example", Answer::Accepted { duplicate: false });
        assert!(!routing.route_walled(&CIRCLE));
    }

    #[test]
    fn a_latch_moves_the_token_and_every_end_moves_it_again() {
        let latch = SendsLatch::default();
        let read = latch.epoch();
        latch.end();
        let after = latch.epoch();
        assert_ne!(read, after);
        latch.end();
        assert_ne!(after, latch.epoch());
        assert_ne!(read, latch.epoch());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_adapter_fabricates_no_delivery_reads_nothing_back_and_measures_the_sent_bytes() {
        let rig = rig();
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
            None
        );
        assert_eq!(
            rig.adapter
                .event_size_limits()
                .publish_endpoints(&request.target),
            request.target.endpoints()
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
        let rig = rig();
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
