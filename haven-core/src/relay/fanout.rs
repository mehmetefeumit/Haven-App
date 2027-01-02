//! What makes bytes leave the device for a circle or an invitee, over MDK's
//! runtime (Security Rule 13).
//!
//! Each circle change the user asks for, a location, the foreground drive,
//! and what holds a circle's sends. Nothing here sends an event itself.
//! Every commit, proposal, Welcome and location is sent by a runtime call,
//! which writes its fanout record before anything leaves the device,
//! confirms a commit on the first relay acknowledgement and rolls it back
//! only when every relay proved it refused it and none may hold it;
//! [`crate::relay::runtime_transport`] is the one code that writes to a
//! relay. A relay that answers `auth-required:` is refused, never answered
//! as the identity.
//!
//! Every call that returns effects is folded in the hold that made it, once:
//! the receive side ([`ReceiveState::fold`]), the send side
//! ([`fold_effects`]) and the circles' own rows ([`CircleRows::persist`]).

use std::collections::HashSet;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};

use cgka_engine::key_package::key_package_metadata;
use cgka_traits::app_components::{
    decode_nostr_routing_v1, encode_nostr_routing_v1, encode_quic_varint, AppComponentData,
    NostrRoutingV1, GROUP_ADMIN_POLICY_COMPONENT_ID, NOSTR_ROUTING_COMPONENT_ID,
};
use cgka_traits::engine::{
    CreateGroupRequest, GroupEvent, GroupStateChange, KeyPackage, SendIntent, SupersededIntentKind,
    SupersededIntentOutcome,
};
use cgka_traits::engine_state::EpochState;
use cgka_traits::error::EngineError;
use cgka_traits::maintenance::WelcomeDeliveryState;
use cgka_traits::message::{MessageState, StoredMessagePayload};
use cgka_traits::storage::{
    LeaveBlockReason, LeaveRequestStorage, MessageStorage, OutboundIntentStorage, OwnCommitIntent,
    StorageError,
};
use cgka_traits::transport::TransportEnvelope;
use cgka_traits::{TransportDeliveryPlane, TransportEndpoint};
use marmot_session::{
    AccountError, PendingResolution, SessionError, TransportRoutingPolicy, WelcomeDeliveryOutcome,
    WelcomeRouteLookup,
};
use nostr::prelude::RelayUrl;

use crate::circle::CircleError;
use crate::nostr::mls::types::{
    AccountDeviceEffects, EpochId, GroupId, KeyPackageAdmissionRule, LocationMessageResult,
    MemberId, MlsGroup, MlsMember,
};
use crate::nostr::mls::{
    change, event_group_id, fold_effects, groups_owing_advance, groups_owing_service, ingest,
    removal_unmade, send_location_read, settle_asked, ChangeError, ChangeNote, CommitNotes, Drive,
    Held, HoldGate, LocationHeld, Made, Receive, ReceiveState, RuntimeReads, ScreenedIngest,
    SealHeld, SessionHost,
};
use crate::relay::catchup::{cursor_verdict, ReceiveOnlyOutcome};
use crate::relay::clock_skew::DeviceClockComplaint;
use crate::relay::manager::foreign_relay_dialable;
use crate::relay::retick::{next_receive_retick, owe_unfinished, plane_hold};
pub use crate::relay::runtime_transport::DriveMode;
use crate::relay::runtime_transport::{
    welcome_life_ended, CircleRoute, HavenRouting, MaintenanceStopped, FIRST_SEND_ROOM,
};
use crate::relay::VerifiedEvent;

// ── Modes, counts and clocks the live plane shares ───────────────────────────

/// Where a call reads its [`DriveMode`], each time it decides something.
///
/// A [`DriveMode`] is its own source. One that can change during a call may
/// only narrow, from [`DriveMode::Full`] to [`DriveMode::FinishOnly`]: the
/// live plane's does when the foreground ends under a pass.
pub trait ModeSource: Send + Sync {
    /// The mode now.
    fn mode(&self) -> DriveMode;

    /// Whether what this call began under still stands. A call it has ended
    /// under begins nothing more: the next call decides.
    fn stands(&self) -> bool {
        true
    }
}

impl ModeSource for DriveMode {
    fn mode(&self) -> DriveMode {
        *self
    }
}

/// How many of something are under way, and a wait for none.
///
/// Counted `SeqCst`, against a pause that writes the lifecycle and then
/// reads this: what counts itself and then reads the lifecycle either is
/// waited for or sees the pause.
#[derive(Default)]
pub struct InFlight {
    count: AtomicUsize,
    drained: tokio::sync::Notify,
}

impl InFlight {
    /// Counts one more, until the guard drops.
    pub(crate) fn count(&self) -> Counted<'_> {
        self.count.fetch_add(1, Ordering::SeqCst);
        Counted(self)
    }

    /// How many are counted now.
    pub(crate) fn now(&self) -> usize {
        self.count.load(Ordering::SeqCst)
    }

    /// Completes once none is counted. No cap of its own: what it waits for
    /// is bounded by whoever counted it.
    pub(crate) async fn drained(&self) {
        loop {
            let notified = self.drained.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.now() == 0 {
                return;
            }
            notified.await;
        }
    }
}

/// One count on an [`InFlight`], given back on drop: what panics, is
/// cancelled or returns early never leaves the count above zero, which would
/// hold an uncapped wait on it for good.
#[must_use]
pub struct Counted<'a>(&'a InFlight);

impl Drop for Counted<'_> {
    fn drop(&mut self) {
        if self.0.count.fetch_sub(1, Ordering::AcqRel) == 1 {
            self.0.drained.notify_waiters();
        }
    }
}

/// The wall clock a pass measures its deadlines on, in milliseconds.
pub trait FanoutClock: Send + Sync {
    /// Milliseconds since the Unix epoch.
    fn now_ms(&self) -> u64;
}

/// The system's clock.
pub struct WallClock;

impl FanoutClock for WallClock {
    fn now_ms(&self) -> u64 {
        u64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis(),
        )
        .unwrap_or(u64::MAX)
    }
}

/// When a background burst's OS budget ends: on the driver's clock, and on
/// the monotonic one, so that a wall clock set back during the burst — an
/// NTP step on wake — cannot stretch it.
#[derive(Clone, Copy)]
pub struct BurstEnd {
    at_ms: u64,
    at: std::time::Instant,
}

impl BurstEnd {
    /// The end of a burst whose opener measured `budget_ms` of OS budget, now.
    pub(crate) fn after(clock: &dyn FanoutClock, budget_ms: u64) -> Self {
        Self {
            at_ms: clock.now_ms().saturating_add(budget_ms),
            at: std::time::Instant::now() + std::time::Duration::from_millis(budget_ms),
        }
    }

    /// The end on `clock`: the earlier of the two readings.
    pub(crate) fn on(self, clock: &dyn FanoutClock) -> u64 {
        let left = self.at.saturating_duration_since(std::time::Instant::now());
        self.at_ms.min(
            clock
                .now_ms()
                .saturating_add(u64::try_from(left.as_millis()).unwrap_or(u64::MAX)),
        )
    }
}

/// The longest one location send holds the radio: what a location must have
/// left before its event expires for a send of it to be begun.
pub const LOCATION_SEND_MS: u64 = crate::relay::manager::LOCATION_SEND_MS;

/// The longest the fold of one resolution waits for the engine's own
/// deadlines.
pub const FOLD_BUDGET_MS: u64 = crate::relay::retick::MAX_CONVERGENCE_RETICKS as u64
    * cgka_engine::canonicalization::V1_SETTLEMENT_QUIESCENCE_MS;

/// The longest one runtime call holds the session behind a silent relay —
/// one attempt of a change ([`FIRST_SEND_ROOM`]) — and the fold of what it
/// resolved.
pub const ROW_BUDGET_MS: u64 = FIRST_SEND_ROOM.as_secs() * 1_000 + FOLD_BUDGET_MS;

/// How long the product's own resume may run: two calls' worth
/// ([`ROW_BUDGET_MS`]), so one silent relay cannot use the whole of it.
pub const RESUME_BUDGET_MS: u64 = 2 * ROW_BUDGET_MS;

/// What a drive asks to be woken after when it could not run now: another
/// hold had the session. Its call ends within one change attempt's room, and
/// a zero would have a scheduler spin until it does.
pub const BUSY_RETRY_MS: u64 = 5_000;

/// How long a leave may stand before this device leaves its circle on its
/// own: a day from the intent, whatever the relays or the peers did.
pub const LEAVE_BOUND_MS: u64 = 24 * 3_600_000;

// ── What holds a circle ──────────────────────────────────────────────────────

/// What holds a circle's location sends, read in the hold that asks. Fieldless:
/// what the user is told is fixed copy chosen by the variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendHeld {
    /// A change of the circle is recorded and no relay has acknowledged it
    /// yet: awaiting relays. MDK sends the same bytes again.
    AwaitingRelays,
    /// A change of the circle is recorded and a relay HAS acknowledged it;
    /// what it awaits is the confirm, which MDK makes at the circle's next
    /// advance from the stored acknowledgement, calling no relay.
    Acknowledged,
    /// A commit of this device's is staged with no record of its sending, so
    /// nothing sends it: a removal staged and never sent, or a change a
    /// process died inside the staging of.
    StagedWithoutRecord,
    /// The removal of a member who left is due and was not made: every relay
    /// refused the last one and the wait that earned is still running, or
    /// no hold that may send has made it yet. Nothing is sealed for the
    /// circle meanwhile, so that member reads nothing new (tracker
    /// T-STALE-DEPARTURE-TIMER).
    DepartureDue,
    /// A change of the circle's relays was applied while the app was away,
    /// and the call is not a claimed foreground's. Nothing is sealed for the
    /// circle except by one until a full drive has completed in one
    /// ([`ChangeNote::AwaitsForeground`]).
    AwaitsForeground,
    /// A removal the user asked for was set aside or dropped unmade and a
    /// member it named is still in the circle, or the notes cannot say.
    /// Nothing is sealed for the circle by any call until that member is no
    /// longer listed or the user has acknowledged being told
    /// ([`ChangeNote::QueuedRemovalDropped`]).
    RemovalUnmade,
    /// This device asked to leave the circle: nothing is sealed for it, by
    /// any call, until the leave ends.
    Leaving,
    /// An admin disbanded the circle, or it was replaced by a successor this
    /// device does not follow: nothing is sealed for it again; it can only
    /// be left.
    Disbanded,
    /// The circle's routing id is another circle's on this device too, so
    /// one of the two hears none of its commits: nothing is sealed for
    /// either until the circle is left ([`ChangeNote::RoutingCollision`]).
    RoutingCollision,
    /// The circle holds input it has not taken in: input MDK buffered or
    /// parked, input this device fetched and has not handed to MDK
    /// ([`ReceiveState::holds_unread_input`]), input an earlier version kept
    /// that the engine has not answered for (`T-UPGRADE-ONLY`), or a read
    /// that cannot say. The next call carries on from there.
    StoredInput,
    /// Nothing: the next location is sealed.
    Nothing,
}

/// What a user needs to know first about a circle that is not sharing.
///
/// Worst first: the cause whose remedy comes first ([`worst_recovery`]).
/// Fieldless: what the user is told is fixed copy chosen by the variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryCause {
    /// An admin disbanded the circle: nothing is ever sent for it again.
    Disbanded,
    /// The circle was replaced by a successor this device does not follow:
    /// nothing is sent for it again, and it can only be left.
    Reinitialized,
    /// This device is no longer in the circle, and did not ask to leave it.
    /// Nothing is sealed for it; it ends when this device is invited back,
    /// and it can be left.
    Removed,
    /// MDK halted the circle at its last stable epoch: it is repaired when
    /// an admin adds this device again, or left.
    Unrecoverable,
    /// The circle failed to load at the open, or the session cannot read
    /// it; a retry may bring it back.
    Quarantined,
    /// See [`SendHeld::RoutingCollision`].
    RoutingCollision,
    /// This device asked to leave: every other remedy is moot.
    Leaving,
    /// This device cannot read its peers: walks of the circle's history the
    /// relays answered in full brought back nothing that moves it.
    Stalled,
    /// Every relay of the circle refused this device's last send until it
    /// authenticates, which Haven never does with group traffic: a new
    /// circle on other relays is the remedy. Reported, holding no send.
    RelaysRequireAuth,
    /// See [`SendHeld::RemovalUnmade`].
    RemovalUnmade,
    /// See [`SendHeld::DepartureDue`].
    DepartureDue,
    /// See [`SendHeld::AwaitsForeground`].
    AwaitsForeground,
    /// See [`SendHeld::AwaitingRelays`].
    AwaitingRelays,
    /// See [`SendHeld::Acknowledged`].
    Acknowledged,
    /// See [`SendHeld::StagedWithoutRecord`].
    StagedWithoutRecord,
    /// See [`SendHeld::StoredInput`].
    StoredInput,
}

/// Everything [`worst_recovery`] weighs, read at one instant.
#[derive(Clone, Copy)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "independent facts of one instant, each read from its own store"
)]
pub struct RecoveryFacts {
    /// MDK's tombstone stands.
    pub disbanded: bool,
    /// MDK's record says the circle was replaced by a successor.
    pub reinitialized: bool,
    /// MDK's record marks this device's copy removed.
    pub removed: bool,
    /// MDK's persisted `unrecoverable` stands.
    pub unrecoverable: bool,
    /// The circle is quarantined, or the session does not answer for it.
    pub quarantined: bool,
    /// The epoch-stall detector reports the circle.
    pub stalled: bool,
    /// Every relay of the circle's route refused this device until it
    /// authenticates ([`crate::relay::runtime_transport::HavenRouting::route_walled`]).
    pub relays_require_auth: bool,
    /// What holds its sends ([`Publishing::send_held`]).
    pub held: SendHeld,
}

/// The worst of `facts`, in the order the user needs a remedy.
///
/// A circle that can never send again, then one this device is out of, one
/// that needs re-adding, one a retry may bring back, one that can only be
/// left, one being left, one whose device cannot read its peers, one whose
/// relays all want authentication — whose remedy, a new circle, comes before
/// a retry that cannot work while they refuse — and then what holds its
/// sends, worst first. `None` when nothing holds it.
#[must_use]
pub const fn worst_recovery(facts: RecoveryFacts) -> Option<RecoveryCause> {
    if facts.disbanded {
        return Some(RecoveryCause::Disbanded);
    }
    if facts.reinitialized {
        return Some(RecoveryCause::Reinitialized);
    }
    if matches!(facts.held, SendHeld::Disbanded) {
        return Some(RecoveryCause::Disbanded);
    }
    // A removal this device asked for is its leave. Otherwise it outranks a
    // halt and every hold: re-adding is the halt's own remedy, and nothing
    // done in a circle this device is out of reaches it.
    if facts.removed && !matches!(facts.held, SendHeld::Leaving) {
        return Some(RecoveryCause::Removed);
    }
    if facts.unrecoverable {
        return Some(RecoveryCause::Unrecoverable);
    }
    if facts.quarantined {
        return Some(RecoveryCause::Quarantined);
    }
    match facts.held {
        SendHeld::RoutingCollision => return Some(RecoveryCause::RoutingCollision),
        SendHeld::Leaving => return Some(RecoveryCause::Leaving),
        _ => {}
    }
    if facts.stalled {
        return Some(RecoveryCause::Stalled);
    }
    if facts.relays_require_auth {
        return Some(RecoveryCause::RelaysRequireAuth);
    }
    match facts.held {
        SendHeld::RemovalUnmade => Some(RecoveryCause::RemovalUnmade),
        SendHeld::DepartureDue => Some(RecoveryCause::DepartureDue),
        SendHeld::AwaitsForeground => Some(RecoveryCause::AwaitsForeground),
        SendHeld::AwaitingRelays => Some(RecoveryCause::AwaitingRelays),
        SendHeld::Acknowledged => Some(RecoveryCause::Acknowledged),
        SendHeld::StagedWithoutRecord => Some(RecoveryCause::StagedWithoutRecord),
        SendHeld::StoredInput => Some(RecoveryCause::StoredInput),
        SendHeld::Disbanded
        | SendHeld::RoutingCollision
        | SendHeld::Leaving
        | SendHeld::Nothing => None,
    }
}

// ── Outcomes ─────────────────────────────────────────────────────────────────

/// Where a change the user asked for stands when its call returns.
///
/// Only [`Self::RolledBack`] says every relay refused the change and the
/// circle is as it was. A change no relay has answered for yet is
/// [`Self::Unresolved`] — awaiting relays — however long the call waited: its
/// commit is recorded, and MDK sends the same bytes again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EvolutionStatus {
    /// A relay acknowledged the commit and the engine applied it.
    Confirmed,
    /// The circle already was as the change asks: nothing was staged and no
    /// relay was asked.
    AlreadySo,
    /// Recorded, and no relay has acknowledged it yet: awaiting relays. The
    /// circle's sends wait behind it.
    Unresolved,
    /// Every relay proved it refused the commit and none may hold it: the
    /// engine discarded it, and the circle is as it was.
    RolledBack,
    /// The engine accepted the change and queued it behind what the circle
    /// is still resolving. It is durable, and made by a later advance that
    /// may send.
    Queued,
}

impl From<Made> for EvolutionStatus {
    fn from(made: Made) -> Self {
        match made {
            Made::Confirmed => Self::Confirmed,
            Made::RolledBack => Self::RolledBack,
            Made::Unresolved => Self::Unresolved,
            Made::Queued => Self::Queued,
            Made::AlreadySo => Self::AlreadySo,
        }
    }
}

/// What a change the user asked for did.
#[must_use]
pub struct EvolutionOutcome {
    /// Where the change stands.
    pub status: EvolutionStatus,
    /// How many of this change's invitees' Welcomes an inbox relay of theirs
    /// has taken.
    pub welcomes_sent: usize,
    /// How many invitees this change carries a Welcome for.
    pub welcomes_total: usize,
    /// The call told the circle that an invitation has to be made again
    /// ([`ChangeNote::ReinviteOwed`]).
    pub reinvite_owed: bool,
    /// The call told the circle that no inbox relay takes an invitation for
    /// its size ([`ChangeNote::WelcomeTooLarge`]).
    pub welcome_too_large: bool,
    /// What the call's advance handed back: every location is stored.
    pub replayed: Vec<LocationMessageResult>,
    /// How long until MDK next has something to send for the circle, when it
    /// has: when to call [`Publishing::resume`]. Relative, and never logged.
    pub retry_after_ms: Option<u64>,
    /// What a relay's refusal during the call blamed on this device's clock:
    /// evidence for the clock check, never the relay's words.
    pub clock_rejected: Option<DeviceClockComplaint>,
}

/// The status and nothing else: the counts are how many people were invited
/// (Security Rule 15), and the rest names circles.
impl std::fmt::Debug for EvolutionOutcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EvolutionOutcome")
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

/// What a circle's creation did ([`Publishing::create_circle`]).
///
/// **No `Debug`, deliberately**: it names the circle and its invitees, and
/// its counts are how many were invited (Security Rule 15).
#[must_use]
pub struct CreateOutcome {
    /// The circle.
    pub group_id: GroupId,
    /// How many founding Welcomes an inbox relay of their invitee has taken.
    pub welcomes_sent: usize,
    /// How many founding Welcomes it has: one per invitee.
    pub welcomes_total: usize,
    /// The invitees whose founding Welcome is still owed: MDK sends it again
    /// from its record.
    pub unsent_recipients: Vec<MemberId>,
    /// The call told the circle that an invitation has to be made again
    /// ([`ChangeNote::ReinviteOwed`]).
    pub reinvite_owed: bool,
    /// The call told the circle that no inbox relay takes an invitation for
    /// its size ([`ChangeNote::WelcomeTooLarge`]).
    pub welcome_too_large: bool,
    /// MDK refused the send once the circle's row was written: the circle
    /// stands, and a later drive sends its Welcomes from their records.
    pub send_owed: bool,
}

/// Where an invitee's Welcome stands, as the UI tells it ([`welcome_states`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WelcomeState {
    /// An inbox relay of the invitee has taken it. Not proof they read it.
    Sent,
    /// Owed and being sent, or waiting for its commit's acknowledgement.
    Pending,
    /// It will not be sent again: no relay will take it, its invitee's key
    /// package is gone, it was withdrawn, or the change that carried it lost.
    NotDeliverable,
}

/// Where a leave stands ([`Publishing::leave`], [`Publishing::resume_leave`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeaveStatus {
    /// The leave's proposal reached a relay; a peer commits it.
    Proposed,
    /// Asked of MDK and not seen on a relay since the app started, or waiting
    /// for the circle. Nothing is shared with the circle, and the next drive
    /// carries on.
    Pending,
    /// Left on this device: removed, halted, or its bound passed.
    Completed,
    /// No leave was asked for.
    NotLeaving,
}

/// What a leave call did. **No `Debug`**: its wait is MDK's schedule, which
/// no rendering carries.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct LeaveOutcome {
    /// Where the leave stands.
    pub status: LeaveStatus,
    /// How long until MDK next has something to send for the circle.
    pub retry_after_ms: Option<u64>,
    /// See [`EvolutionOutcome::clock_rejected`].
    pub clock_rejected: Option<DeviceClockComplaint>,
}

/// What became of a location [`Publishing::seal_location`] sent, as its
/// relays answered: kept beside the sealed event and handed back once by the
/// bridge's publish, which calls no relay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocationPublish {
    /// A relay acknowledged it.
    Accepted,
    /// No relay acknowledged it, and one blamed this device's clock.
    Clock(DeviceClockComplaint),
    /// No relay acknowledged it, and each that answered refused it.
    Refused,
    /// No relay acknowledged it, and one did not answer or was not reached.
    Unreachable,
    /// Not sent: the event would have expired before a send of it could end.
    Expired,
}

/// What [`Publishing::seal_location`] made of a location.
pub enum LocationSeal {
    /// Encrypted for the circle's current epoch and sent once to each of its
    /// relays; its record is gone, and nothing sends it again.
    Sealed {
        /// The kind-445 event, read from its record; `None` when that read
        /// failed or MDK had already retired the record, as it does for one
        /// every relay refused.
        event: Option<Box<nostr::prelude::Event>>,
        /// The circle's public routing id.
        nostr_group_id: [u8; 32],
        /// What its relays answered.
        publish: LocationPublish,
    },
    /// Not encrypted, and not kept: the fix is dropped, and the next one is
    /// sealed when it is asked for and nothing holds the circle.
    Deferred(SendHeld),
    /// Sends were ended ([`SendsLatch::end`]) after the caller read its token,
    /// and no relay was sent it. That stands though sharing was resumed
    /// before the call returned: this fix is skipped, nothing holds the
    /// circle, and a send asked for with a token read since is made.
    ///
    /// [`SendsLatch::end`]: super::runtime_transport::SendsLatch::end
    Stopped,
}

/// The variant and the answer only: the event is a relay-visible id and
/// bytes, and the routing id names the circle.
impl std::fmt::Debug for LocationSeal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Sealed { publish, .. } => f
                .debug_struct("Sealed")
                .field("publish", publish)
                .finish_non_exhaustive(),
            Self::Deferred(held_by) => f.debug_tuple("Deferred").field(held_by).finish(),
            Self::Stopped => f.write_str("Stopped"),
        }
    }
}

/// What one [`Publishing::seal_location`] did.
#[must_use]
pub struct SealOutcome {
    /// The location, or what holds it.
    pub seal: LocationSeal,
    /// What the call's advance handed back: every location is stored.
    pub replayed: Vec<LocationMessageResult>,
    /// See [`EvolutionOutcome::retry_after_ms`].
    pub retry_after_ms: Option<u64>,
    /// Whether the advance before the seal failed. The seal was still asked.
    pub errored: bool,
    /// See [`EvolutionOutcome::clock_rejected`].
    pub clock_rejected: Option<DeviceClockComplaint>,
}

/// The seal and nothing else: what was replayed names circles.
impl std::fmt::Debug for SealOutcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SealOutcome")
            .field("seal", &self.seal)
            .finish_non_exhaustive()
    }
}

/// What [`Publishing::resume`] did.
///
/// **No `Debug`, deliberately**: what it replayed names circles.
#[must_use]
pub struct ResumeOutcome {
    /// What its advances handed back; every location is stored.
    pub replayed: Vec<LocationMessageResult>,
    /// The kinds of the user's changes branch selection withdrew in the
    /// pass, each once.
    pub withdrawn: Vec<SupersededIntentKind>,
    /// How long until MDK next has something to send, for any circle.
    pub retry_after_ms: Option<u64>,
    /// After a full pass that ran its maintenance, how long until that next
    /// has work ([`Drive::maintenance_wait_ms`]), 0 when work came due while
    /// the pass ran: a time to drive again by, never a reason to hold a
    /// drive back.
    pub maintenance_after_ms: Option<u64>,
    /// Whether a runtime call of the pass failed. What it had done stands.
    pub errored: bool,
    /// Whether the pass stopped early, its background hold cut short: what
    /// it left is the next hold's.
    pub cut_short: bool,
    /// See [`EvolutionOutcome::clock_rejected`].
    pub clock_rejected: Option<DeviceClockComplaint>,
}

/// What became of one re-invite MDK owes ([`Publishing::reinvite`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReinviteResult {
    /// Queued again with fresh key packages and staged by the same drive:
    /// awaiting its relays, or already made. Its Welcomes go once a relay
    /// takes the commit.
    Reissued,
    /// Queued again with fresh key packages and not staged by this drive:
    /// the circle's next full advance makes it.
    Queued,
    /// MDK's next lookup for it is not due yet.
    NotDue,
    /// Not looked for: its circle is not stable and settled, or cannot be
    /// read, and an invite made from an epoch about to move spends the fresh
    /// key packages for nothing. No lookup is spent; a later drive looks.
    Unsettled,
    /// An invitee has no key package a relay serves that the circle admits,
    /// or only the one the withdrawn invite spent: looked for again on
    /// MDK's schedule.
    KeyPackageMissing,
    /// An invitee lists no inbox relay Haven may dial, so no Welcome could
    /// reach them: looked for again on MDK's schedule.
    NoInbox,
    /// MDK has spent its lookups on it: the invite is the user's to make
    /// again ([`ChangeNote::ReinviteOwed`] stands).
    GaveUp,
    /// MDK ended it: this device is no member, the invitees are already in,
    /// or what was queued again left the queue unmade, as an invite whose
    /// Welcome no relay could take does. Nothing is owed after.
    Ended,
    /// A lookup was spent and the re-invite was not made: MDK or the store
    /// failed. MDK still owes it, and its next due lookup tries again.
    Unmade,
}

/// One re-invite and what became of it. **No `Debug`**: it names its
/// circle.
pub struct Reinvite {
    /// The circle.
    pub group_id: GroupId,
    /// What became of it.
    pub result: ReinviteResult,
}

/// What [`Publishing::create_circle`] hands the relays a create will reach
/// to, before it routes any: the circle's, then its invitees' inboxes.
pub type RecordRelays<'a> =
    dyn Fn(&[TransportEndpoint], &[TransportEndpoint]) -> Result<(), CircleError> + Sync + 'a;

/// An invitee's key package and the inbox relays their Welcome reaches, as
/// a [`ReinviteLookup`] answers.
pub type MemberFound<'a> =
    Pin<Box<dyn Future<Output = Option<(KeyPackage, Vec<TransportEndpoint>)>> + Send + 'a>>;

/// Where a re-invite finds a fresh key package for one invitee.
pub trait ReinviteLookup: Send + Sync {
    /// The invitee `invitee` (their account, hex) as a circle that admits
    /// by `admit` may invite them: a key package it admits, and the inbox
    /// relays Haven may dial that their Welcome reaches. `None` when none
    /// was found or the lookup could not finish.
    fn member<'a>(
        &'a self,
        invitee: &'a str,
        admit: &'a KeyPackageAdmissionRule,
    ) -> MemberFound<'a>;
}

/// How many invitees' inbox lists one call looks up for Welcomes that found
/// no route: each is one fetch from the discovery relays.
pub const ROUTE_LOOKUPS_PER_CALL: usize = 4;

/// Where an invitee's inbox relays are looked up, for a Welcome that found
/// no route.
pub trait InboxLookup: Send + Sync {
    /// The inbox relays Haven may dial that `recipient` (their account, hex)
    /// lists, empty when they list none; `None` when no relay answered in
    /// full or in time.
    fn inbox<'a>(
        &'a self,
        recipient: &'a str,
    ) -> Pin<Box<dyn Future<Output = Option<Vec<TransportEndpoint>>> + Send + 'a>>;
}

/// What [`Publishing::ingest_for_poll`] did with one polled event.
///
/// No `Debug`: nothing of it is a log's.
#[must_use]
pub struct PollOutcome {
    /// Whether a cursor may pass the event (Security Rule 12):
    /// [`ReceiveOnlyOutcome::Deferred`] holds it at or below the event, which
    /// is fetched again; the others do not. Nothing here moves a cursor
    /// forward: the event's own time is not bound to what MDK authenticated.
    pub verdict: ReceiveOnlyOutcome,
    /// See [`ResumeOutcome::replayed`].
    pub replayed: Vec<LocationMessageResult>,
    /// When a circle the event touched is next owed an advance or a send,
    /// in milliseconds; `None` when nothing is owed.
    pub retry_after_ms: Option<u64>,
    /// See [`ResumeOutcome::errored`].
    pub errored: bool,
    /// See [`ResumeOutcome::clock_rejected`].
    pub clock_rejected: Option<DeviceClockComplaint>,
}

// ── The circle rows Haven keeps beside the session ──────────────────────────

/// A circle row's read or write failed: nothing is known of it.
///
/// No `Debug` bound and no field: it names nothing.
pub struct RowsUnread;

/// Whether a leave asked at `since_ms` is past its bound at `now_ms`, or was
/// asked further than one ahead of a clock since stepped back.
const fn past_bound(since_ms: u64, now_ms: u64) -> bool {
    now_ms >= since_ms.saturating_add(LEAVE_BOUND_MS)
        || since_ms > now_ms.saturating_add(LEAVE_BOUND_MS)
}

/// What [`Publishing`] reads and writes of Haven's own circle rows.
///
/// Every method is synchronous, takes only its own store's locks — never the
/// session's — and keeps nothing between calls. A read that cannot answer
/// says so, and each caller treats that as the answer that holds the circle.
pub trait CircleRows: Send + Sync {
    /// Stores what `events` carry for the circles — locations, roster and
    /// relay changes — and returns the locations it stored. `rx` is the
    /// hold the batch was drained in: each circle is read as that hold
    /// leaves it, so a change an earlier batch of the hold applied is seen.
    fn persist(&self, rx: &mut Receive<'_>, events: &[GroupEvent]) -> Vec<LocationMessageResult>;

    /// When this device asked to leave `group`, in milliseconds since the
    /// Unix epoch; `None` when it did not.
    ///
    /// # Errors
    ///
    /// [`RowsUnread`]: the caller holds the circle as being left.
    fn leave_asked_at(&self, group: &GroupId) -> Result<Option<u64>, RowsUnread>;

    /// Records that this device asked to leave `group` at `at_ms`, keeping
    /// an earlier request's instant, and in the same write the member it
    /// hands the circle to first: `None` drops one kept.
    ///
    /// # Errors
    ///
    /// [`RowsUnread`]: nothing was written, and nothing was asked of MDK.
    fn mark_leave(
        &self,
        group: &GroupId,
        at_ms: u64,
        successor: Option<[u8; 32]>,
    ) -> Result<(), RowsUnread>;

    /// Ends the leave on this device: the circle's row goes, and the circle
    /// joins the durable list whose MLS state is forgotten as the session's
    /// owner forgets a left circle's.
    ///
    /// # Errors
    ///
    /// [`RowsUnread`]: the leave stands, and the next call ends it.
    fn end_leave(&self, group: &GroupId) -> Result<(), RowsUnread>;

    /// Every routing id each stored circle row holds or held of late, ended
    /// circles' included: its current one and those still inside its
    /// prior-routing window.
    ///
    /// # Errors
    ///
    /// [`RowsUnread`]: every circle is held as colliding, and no collision
    /// is ended.
    fn routing_claims(&self) -> Result<Vec<RoutingClaim>, RowsUnread>;

    /// Whether a circle row names `group`. Every stored row claims its own
    /// routing id, so the claims say it.
    ///
    /// # Errors
    ///
    /// [`RowsUnread`]: a Welcome of the circle is neither withdrawn nor
    /// delivered by the pass that asked.
    fn names(&self, group: &GroupId) -> Result<bool, RowsUnread> {
        Ok(self
            .routing_claims()?
            .iter()
            .any(|claim| claim.group_id == *group))
    }

    /// Whether what the session's open handed back is still to be taken in:
    /// a group no row names may yet be given its row.
    fn recovery_owed(&self) -> bool {
        false
    }
}

/// A routing id a circle row holds, or held of late.
#[derive(Clone)]
pub struct RoutingClaim {
    pub group_id: GroupId,
    pub routing_id: [u8; 32],
}

// ── Routes ───────────────────────────────────────────────────────────────────

/// How a circle's route stands against the routing component it is sent by.
enum RouteStanding {
    /// The route sends where the component says.
    Same,
    /// The circle has no route.
    Unrouted([u8; 32], CircleRoute),
    /// The component names other relays, or another routing id.
    Moved([u8; 32], CircleRoute),
    /// A routing id the circle holds is another circle's too — routed to
    /// it, named by its component, or held by its row: neither is routed by
    /// any of them.
    Collided(Vec<Vec<u8>>, Vec<GroupId>),
    /// The circle is ended or gone on this device: it has no route.
    Gone,
    /// Not known now: the route is left as it is.
    Unread,
}

/// Whether the runtime answered that it holds no record of the group.
fn not_held(error: &AccountError) -> bool {
    matches!(
        error.as_engine_error(),
        Some(EngineError::Storage(StorageError::NotFound))
    )
}

/// The relays of `endpoints` Haven dials, each once.
fn dialable(endpoints: &[TransportEndpoint]) -> HashSet<RelayUrl> {
    endpoints
        .iter()
        .filter(|endpoint| foreign_relay_dialable(endpoint.as_str()))
        .filter_map(|endpoint| RelayUrl::parse(endpoint.as_str()).ok())
        .collect()
}

/// `claims` is what the circle rows hold; empty where they are not read.
fn route_standing(
    reads: &dyn RuntimeReads,
    routing: &HavenRouting,
    claims: &[RoutingClaim],
    group: &GroupId,
) -> RouteStanding {
    match reads.group_record(group) {
        Ok(record) if record.is_terminal() => return RouteStanding::Gone,
        Ok(_) => {}
        Err(error) if not_held(&error) => return RouteStanding::Gone,
        Err(_) => return RouteStanding::Unread,
    }
    let Some(component) = reads
        .app_component(group, NOSTR_ROUTING_COMPONENT_ID)
        .ok()
        .flatten()
        .and_then(|raw| decode_nostr_routing_v1(&raw).ok())
    else {
        return RouteStanding::Unread;
    };
    let id = component.nostr_group_id;
    let route = CircleRoute {
        group: group.clone(),
        relays: component
            .relays
            .into_iter()
            .map(TransportEndpoint)
            .collect(),
        retained_since: None,
    };
    let routes = routing.group_subscriptions();
    // Every routing id each circle holds: routed by it, named by a live
    // circle's component, or held by its row.
    let mut held: Vec<(GroupId, Vec<u8>)> = routes
        .iter()
        .map(|route| (route.group_id.clone(), route.transport_group_id.clone()))
        .collect();
    let Ok(live) = reads.live_group_ids() else {
        return RouteStanding::Unread;
    };
    for other in live.into_iter().filter(|other| other != group) {
        let Ok(raw) = reads.app_component(&other, NOSTR_ROUTING_COMPONENT_ID) else {
            return RouteStanding::Unread;
        };
        if let Some(named) = raw.and_then(|raw| decode_nostr_routing_v1(&raw).ok()) {
            held.push((other, named.nostr_group_id.to_vec()));
        }
    }
    held.extend(
        claims
            .iter()
            .map(|claim| (claim.group_id.clone(), claim.routing_id.to_vec())),
    );
    let mine: Vec<&Vec<u8>> = held
        .iter()
        .filter(|(holder, _)| holder == group)
        .map(|(_, held_id)| held_id)
        .collect();
    let own_id = id.to_vec();
    let (mut ids, mut others): (Vec<Vec<u8>>, Vec<GroupId>) = (Vec::new(), Vec::new());
    for (holder, held_id) in &held {
        if holder != group && (*held_id == own_id || mine.contains(&held_id)) {
            if !others.contains(holder) {
                others.push(holder.clone());
            }
            if !ids.contains(held_id) {
                ids.push(held_id.clone());
            }
        }
    }
    if !others.is_empty() {
        return RouteStanding::Collided(ids, others);
    }
    let own: Vec<_> = routes
        .into_iter()
        .filter(|held| held.group_id == *group)
        .collect();
    match own.as_slice() {
        [] => RouteStanding::Unrouted(id, route),
        [held]
            if held.transport_group_id == id
                && dialable(&held.endpoints) == dialable(&route.relays) =>
        {
            RouteStanding::Same
        }
        _ => RouteStanding::Moved(id, route),
    }
}

/// Every route of `group` but the one at `keep`, dropped.
fn drop_routes(routing: &HavenRouting, group: &GroupId, keep: Option<&[u8; 32]>) {
    for held in routing.group_subscriptions() {
        if held.group_id == *group && keep.is_none_or(|id| held.transport_group_id != id) {
            routing.set_circle(held.transport_group_id, None);
        }
    }
}

fn install(routing: &HavenRouting, group: &GroupId, id: [u8; 32], route: CircleRoute) {
    drop_routes(routing, group, Some(&id));
    routing.set_circle(id.to_vec(), Some(route));
}

/// A circle's own route, standing for one runtime call of its leave while a
/// routing collision holds it unrouted: dropped with this value, early
/// returns and unwinding included, and never one another route stands on.
///
/// MDK resolves a new group message by its routing id alone, and only new
/// messages ask: a fanout row keeps the targets it was frozen with, and a
/// call resumes only the rows of the circle it names and makes only the
/// changes queued for it. What else a call publishes is what the engine
/// left buffered, filled only for the circle a call works on; it is drained
/// without this route before the route is laid ([`Publishing::leave_route`]).
/// So nothing of the circle sharing the routing id is sent, confirmed or
/// rolled back by it.
struct LeaveRoute<'a> {
    routing: &'a HavenRouting,
    laid: Option<(Vec<u8>, GroupId)>,
    /// The circle is held by the collision and no route was laid: its call
    /// is not made, for MDK would mark a leave proposal it made then as sent
    /// with nothing sent, and never propose again at that epoch.
    withheld: bool,
}

impl Drop for LeaveRoute<'_> {
    fn drop(&mut self) {
        let Some((id, group)) = self.laid.take() else {
            return;
        };
        if self
            .routing
            .group_subscriptions()
            .iter()
            .any(|held| held.transport_group_id == id && held.group_id == group)
        {
            self.routing.set_circle(id, None);
        }
    }
}

/// Brings `group`'s route to what its routing component lists, as
/// [`reroute`] says, the move held for the foreground unless `full`.
fn route_one(
    reads: &dyn RuntimeReads,
    routing: &HavenRouting,
    notes: &dyn CommitNotes,
    claims: &[RoutingClaim],
    full: bool,
    group: &GroupId,
) {
    let standing = route_standing(reads, routing, claims, group);
    match standing {
        RouteStanding::Collided(ids, others) => {
            let held: Vec<&GroupId> = std::iter::once(group).chain(&others).collect();
            // Unwritten, the hold is still read where a send is asked.
            let _ = notes.note_all(&held, ChangeNote::RoutingCollision);
            drop_routes(routing, group, None);
            for id in ids {
                routing.set_circle(id, None);
            }
        }
        RouteStanding::Gone => drop_routes(routing, group, None),
        // MDK resolves an id to one group and restores no other holder when
        // that one is forgotten, so a collided circle is never routed again.
        _ if notes.stands(group, ChangeNote::RoutingCollision) != Some(false) => {}
        RouteStanding::Unrouted(id, route) => install(routing, group, id, route),
        RouteStanding::Moved(id, route)
            if full || notes.note(group, ChangeNote::AwaitsForeground) =>
        {
            install(routing, group, id, route);
        }
        _ => {}
    }
}

/// Brings `group`'s route to what its routing component lists: an entry
/// Haven does not dial is never sent to, and a routing id moved from is
/// dropped. An ended or forgotten circle loses its route.
///
/// A routing id two circles of this device hold — routed, named by a
/// component, or held by a row ([`CircleRows::routing_claims`]) — routes
/// neither, and holds both ([`ChangeNote::RoutingCollision`]) until each is
/// left: what is sent or received for one would otherwise be the other's.
///
/// A move in a hold that is not a full one is held for the foreground
/// first ([`ChangeNote::AwaitsForeground`]); one that cannot be held is not
/// made, and the circle stays held by the move itself
/// ([`Publishing::send_held`]): this device would otherwise seal for the
/// new relays while what it receives may still be read from the old.
pub(crate) fn reroute(
    reads: &dyn RuntimeReads,
    host: &SessionHost,
    claims: &[RoutingClaim],
    group: &GroupId,
) {
    let full = host.gate().mode() == Some(DriveMode::Full);
    route_one(reads, host.routing(), host.notes(), claims, full, group);
}

/// [`reroute`] for every circle a batch's events name but a location's,
/// and for every circle when it resolved a commit, which names none.
pub(crate) fn reroute_named(
    reads: &dyn RuntimeReads,
    host: &SessionHost,
    claims: &[RoutingClaim],
    effects: &AccountDeviceEffects,
) {
    let mut groups: Vec<GroupId> = Vec::new();
    for event in &effects.events {
        if matches!(
            event,
            GroupEvent::MessageReceived { .. }
                | GroupEvent::AppMessageInvalidated { .. }
                | GroupEvent::TransportObjectResourceRefused { .. }
        ) {
            continue;
        }
        let group = event_group_id(event);
        if !groups.contains(group) {
            groups.push(group.clone());
        }
    }
    if !effects.pending.is_empty() {
        for group in reads.live_group_ids().unwrap_or_default() {
            if !groups.contains(&group) {
                groups.push(group);
            }
        }
    }
    for group in &groups {
        reroute(reads, host, claims, group);
    }
}

/// Routes each of `groups` as its routing component lists, at the open,
/// before anything can be sent.
pub(crate) fn route_at_open(
    reads: &dyn RuntimeReads,
    routing: &HavenRouting,
    notes: &dyn CommitNotes,
    groups: &[GroupId],
) {
    for group in groups {
        route_one(reads, routing, notes, &[], true, group);
    }
}

// ── Publishing ───────────────────────────────────────────────────────────────

/// What one pass folded, across its holds' batches.
#[derive(Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent facts the batches report, not states of one machine"
)]
struct Pass {
    replayed: Vec<LocationMessageResult>,
    withdrawn: Vec<SupersededIntentKind>,
    invites_told: Vec<(GroupId, ChangeNote)>,
    location_accepted: bool,
    errored: bool,
    /// The circles whose advance this pass did not make, or made in error.
    erred: Vec<GroupId>,
    /// A batch it folded added someone to a roster, took someone off one,
    /// or ended a circle.
    roster_changed: bool,
    /// An advance of this pass undid a commit: no relay can hold it.
    undone: bool,
}

impl Pass {
    /// Whether this pass told `group` of an invitation by `note`.
    fn told(&self, group: &GroupId, note: ChangeNote) -> bool {
        self.invites_told
            .iter()
            .any(|(to, told)| to == group && *told == note)
    }
}

/// Whether `events` change who a Welcome is wanted by.
fn roster_changed(events: &[GroupEvent]) -> bool {
    events.iter().any(|event| {
        matches!(
            event,
            GroupEvent::GroupStateChanged {
                change: GroupStateChange::MemberAdded { .. }
                    | GroupStateChange::MemberRemoved { .. }
                    | GroupStateChange::MemberLeft { .. }
                    | GroupStateChange::GroupDisbanded
                    | GroupStateChange::GroupReinitialized { .. },
                ..
            } | GroupEvent::GroupMemberLeavesRemoved { .. }
                | GroupEvent::LocalGroupCopyTerminated { .. }
        )
    })
}

/// Whether the Welcome to `recipient` is still wanted, from whether a
/// circle row names its circle (`named`; `None`, the rows cannot say) and
/// the circle's record and epoch state: not when no row names the circle,
/// the circle is gone or ended on this device, or the recipient is not on
/// its roster. `None` when that cannot be told now — the rows or the record
/// cannot be read, or a commit of this device's is staged unpublished, whose
/// roster is only what that commit would make it.
///
/// A circle no row names is one a create left before its caller wrote the
/// row, or could not forget once the row was refused: the user was told of
/// no such circle, and no row is written for it later.
fn welcome_still_wanted(
    named: Option<bool>,
    record: &Result<MlsGroup, AccountError>,
    state: Option<&EpochState>,
    recipient: &MemberId,
) -> Option<bool> {
    if named == Some(false) {
        return Some(false);
    }
    let record = match record {
        Ok(record) => record,
        Err(error) if not_held(error) => return Some(false),
        Err(_) => return None,
    };
    if record.is_terminal() {
        return Some(false);
    }
    if named.is_none() || matches!(state, Some(EpochState::PendingPublish(_))) {
        return None;
    }
    Some(record.members.iter().any(|member| &member.id == recipient))
}

/// The send side of one session: its host, the receive state beside it, and
/// Haven's circle rows.
///
/// Each method takes the hold its caller holds, decided by the caller's
/// lifecycle; the gate of that hold decides what may leave.
pub struct Publishing<'a> {
    /// The session.
    pub host: &'a SessionHost,
    /// The receive state the session's owner keeps beside it.
    pub state: &'a ReceiveState,
    /// Haven's circle rows.
    pub circles: &'a dyn CircleRows,
}

/// What MDK refused a change for, as the circle's typed error. Matched by
/// variant; nothing of MDK's is formatted (Security Rules 8 and 15).
fn refusal(error: &AccountError) -> CircleError {
    let (AccountError::Engine(engine) | AccountError::Session(SessionError::Engine(engine))) =
        error
    else {
        return CircleError::Mls("session".to_owned());
    };
    match engine {
        EngineError::EventTooLarge { .. } => CircleError::CircleFull,
        EngineError::AdminDepletion { .. } | EngineError::AdminCannotSelfRemove { .. } => {
            CircleError::AdminSelfDemoteRequired
        }
        other => CircleError::Mls(other.privacy_safe_kind().to_owned()),
    }
}

/// Whether MDK refused a location because the circle's epoch is not settled
/// enough to seal at: nothing was written or sent.
const fn epoch_unsettled(error: &AccountError) -> bool {
    matches!(
        error,
        AccountError::Engine(
            EngineError::AppMessageEpochUnsettled { .. }
                | EngineError::AppMessageEpochMismatch { .. }
        ) | AccountError::Session(SessionError::Engine(
            EngineError::AppMessageEpochUnsettled { .. }
                | EngineError::AppMessageEpochMismatch { .. }
        ))
    )
}

/// The admin policy component's bytes for `admins`: a QUIC varint byte
/// length, then the 32-byte keys ascending with no repeat — MDK's decoder
/// refuses anything else. `None` for an empty set, which MDK refuses too
/// (tracker T-ADMIN-CODEC).
fn admin_policy(admins: &[[u8; 32]]) -> Option<Vec<u8>> {
    let mut admins = admins.to_vec();
    admins.sort_unstable();
    admins.dedup();
    if admins.is_empty() {
        return None;
    }
    let mut out = Vec::new();
    encode_quic_varint(u64::try_from(admins.len().checked_mul(32)?).ok()?, &mut out).ok()?;
    for admin in &admins {
        out.extend_from_slice(admin);
    }
    Some(out)
}

/// The accounts of the key packages a lost invite spent that are not on
/// `roster`, each once; `None` when a package cannot be read. No roster:
/// the circle ended the invite, and nobody is owed.
fn lost_invitees(spent: &[KeyPackage], roster: Option<&[MlsMember]>) -> Option<Vec<String>> {
    let mut invitees = Vec::new();
    for package in spent {
        let account = key_package_metadata(package).ok()?.credential_identity_hex;
        let on_roster = roster.is_some_and(|members| {
            members
                .iter()
                .any(|member| hex::encode(member.id.as_slice()) == account)
        });
        if roster.is_some() && !on_roster && !invitees.contains(&account) {
            invitees.push(account);
        }
    }
    Some(invitees)
}

/// Where each invitee's newest Welcome to `group` stands, read in a hold.
/// One the runtime cannot read is left out.
pub fn welcome_states(rx: &mut Receive<'_>, group: &GroupId) -> Vec<(MemberId, WelcomeState)> {
    let Ok(invites) = rx.local(None, |rt| rt.welcome_delivery_outcomes(Some(group), None)) else {
        return Vec::new();
    };
    invites
        .into_iter()
        .filter_map(|welcomes| welcomes.into_iter().last())
        .map(|outcome| {
            let state = match outcome.state {
                WelcomeDeliveryState::RelayAccepted => WelcomeState::Sent,
                WelcomeDeliveryState::Waiting | WelcomeDeliveryState::Sending { .. } => {
                    WelcomeState::Pending
                }
                WelcomeDeliveryState::Undeliverable { .. }
                | WelcomeDeliveryState::Cancelled { .. } => WelcomeState::NotDeliverable,
            };
            (outcome.record.recipient, state)
        })
        .collect()
}

impl Publishing<'_> {
    /// Folds one batch the caller's own runtime call returned: the receive
    /// side, the send side, and the circles' rows.
    fn fold(&self, rx: &mut Receive<'_>, effects: &AccountDeviceEffects, pass: &mut Pass) {
        self.state.fold(rx, self.host, effects);
        self.fold_sent(rx, effects, pass);
    }

    /// [`Self::fold`] of a batch whose receive side is folded.
    fn fold_sent(&self, rx: &mut Receive<'_>, effects: &AccountDeviceEffects, pass: &mut Pass) {
        let folded = fold_effects(rx, self.host, effects);
        // Decided again over the rows' claims, which only this side reads.
        if let Ok(claims) = self.circles.routing_claims() {
            reroute_named(&**rx, self.host, &claims, effects);
        }
        pass.location_accepted |= folded.location_accepted;
        pass.invites_told.extend(folded.invites_told);
        pass.roster_changed |= roster_changed(&effects.events);
        for kind in folded.withdrawn {
            if !pass.withdrawn.contains(&kind) {
                pass.withdrawn.push(kind);
            }
        }
        pass.replayed
            .extend(self.circles.persist(rx, &effects.events));
    }

    /// [`Self::fold`] of a batch whose send side [`change`] has folded.
    fn fold_received(&self, rx: &mut Receive<'_>, effects: &AccountDeviceEffects, pass: &mut Pass) {
        self.state.fold(rx, self.host, effects);
        pass.roster_changed |= roster_changed(&effects.events);
        pass.replayed
            .extend(self.circles.persist(rx, &effects.events));
    }

    /// What holds drained beyond their callers' calls, folded first in every
    /// hold this module is handed.
    fn begin(&self, rx: &mut Receive<'_>, pass: &mut Pass) {
        // `fold_asked_again` folds the receive side itself.
        let drained = self.state.fold_asked_again(rx, self.host);
        self.fold_sent(rx, &drained, pass);
    }

    /// The circle's advance before anything new is made for it: its stored
    /// fanouts are sent again where due and its inbound settled, each
    /// advance's receive side folded as it returns. Whether it was made.
    async fn advance(&self, rx: &mut Receive<'_>, group: &GroupId, pass: &mut Pass) -> bool {
        let budget = std::time::Duration::from_millis(ROW_BUDGET_MS);
        match self.state.advance(rx, self.host, group, budget).await {
            Ok(Ok(effects)) => {
                pass.undone |= effects
                    .pending
                    .iter()
                    .any(|made| matches!(made, PendingResolution::RolledBack { .. }));
                self.fold_sent(rx, &effects, pass);
                return true;
            }
            Ok(Err(_)) => pass.errored = true,
            // A circle owing an unsent removal is advanced by nothing else.
            Err(_) => {}
        }
        pass.erred.push(group.clone());
        false
    }

    /// Advances `group` once in the hold `d`, everything folded; what that
    /// handed on, its locations already stored.
    pub(crate) async fn settle(
        &self,
        d: &mut Drive<'_>,
        group: &GroupId,
    ) -> Vec<LocationMessageResult> {
        let mut pass = Pass::default();
        self.begin(d, &mut pass);
        self.advance(d, group, &mut pass).await;
        pass.replayed
    }

    /// When MDK next has something to send for `group`.
    fn retry_after_ms(rx: &mut Receive<'_>, group: &GroupId) -> Option<u64> {
        rx.local(None, |rt| rt.outbound_fanout_retry_delay_ms(group))
            .ok()
            .flatten()
    }

    /// Whether a leave of `group` stands; a row or a read that cannot say
    /// counts as one.
    fn leaving(&self, rx: &Receive<'_>, group: &GroupId) -> bool {
        !matches!(self.circles.leave_asked_at(group), Ok(None))
            || rx.leave_in_progress(group).unwrap_or(true)
    }

    /// Whether `group`'s routing id is another circle's on this device too;
    /// notes that cannot say count as yes.
    fn routing_collided(&self, standing: &RouteStanding, group: &GroupId) -> bool {
        matches!(standing, RouteStanding::Collided(..))
            || self
                .host
                .notes()
                .stands(group, ChangeNote::RoutingCollision)
                .unwrap_or(true)
    }

    /// Whether `group` is held by a routing collision now; rows that cannot
    /// say hold it.
    fn collided_now(&self, reads: &dyn RuntimeReads, group: &GroupId) -> bool {
        let Ok(claims) = self.circles.routing_claims() else {
            return true;
        };
        let standing = route_standing(reads, self.host.routing(), &claims, group);
        self.routing_collided(&standing, group)
    }

    /// The route `group`'s leave sends by in its next runtime call, laid only
    /// while a routing collision holds the circle ([`LeaveRoute`]). What MDK
    /// holds buffered is drained and folded first, without it. A drain that
    /// fails, a routing component that cannot be read, or a route already on
    /// its id lays none and withholds the call ([`LeaveRoute::withheld`]).
    async fn leave_route(
        &self,
        rx: &mut Receive<'_>,
        group: &GroupId,
        pass: &mut Pass,
    ) -> LeaveRoute<'_> {
        let routing = self.host.routing();
        let mut route = LeaveRoute {
            routing,
            laid: None,
            withheld: false,
        };
        if !self.collided_now(&**rx, group) {
            return route;
        }
        route.withheld = true;
        // An advance can fail before it hands over what it buffered, so a
        // proposal of the other circle may wait here: under this route it
        // would go to this circle's relays, a proposal having no target check.
        let Ok(drained) = rx.drain_events().await else {
            return route;
        };
        self.fold(rx, &drained, pass);
        let Some(component) = rx
            .app_component(group, NOSTR_ROUTING_COMPONENT_ID)
            .ok()
            .flatten()
            .and_then(|raw| decode_nostr_routing_v1(&raw).ok())
        else {
            return route;
        };
        let id = component.nostr_group_id.to_vec();
        if routing
            .group_subscriptions()
            .iter()
            .any(|held| held.transport_group_id == id || held.group_id == *group)
        {
            return route;
        }
        routing.set_circle(
            id.clone(),
            Some(CircleRoute {
                group: group.clone(),
                relays: component
                    .relays
                    .into_iter()
                    .map(TransportEndpoint)
                    .collect(),
                retained_since: None,
            }),
        );
        route.laid = Some((id, group.clone()));
        route.withheld = false;
        route
    }

    /// What holds `group`'s location sends now, read in the hold `rx` and
    /// its mode, for the card: what [`Self::seal_location`] would answer.
    pub fn send_held(&self, rx: &mut Receive<'_>, group: &GroupId) -> SendHeld {
        let held = self.held_before_seal(rx, group);
        // MDK refuses a location while a change is queued, and only a hold
        // that may send makes the change (T-RECEIVE-ONLY-ADVANCE).
        let queued = || {
            self.host.gate().mode() != Some(DriveMode::Full)
                && !matches!(
                    self.host.store().list_queued_outbound_intents(group),
                    Ok(queue) if queue.is_empty()
                )
        };
        if held == SendHeld::Nothing
            && (queued() || self.parked_input(group) || self.host.notes().keeps_input(group))
        {
            return SendHeld::StoredInput;
        }
        held
    }

    /// Whether the seal would find input parked behind a commit of this
    /// device's, or could not say (T-PARKED-REPLAY). The seal itself is not
    /// stopped by this read: its own hands that input back to be taken in.
    fn parked_input(&self, group: &GroupId) -> bool {
        self.host
            .store()
            .list_messages_in_states(group, &[MessageState::Retryable], EpochId(0))
            .map_or(true, |rows| {
                rows.iter().any(|row| {
                    StoredMessagePayload::decode(&row.payload)
                        .is_ok_and(|payload| payload.as_raw_transport().is_some())
                })
            })
    }

    /// What holds `group`'s location sends before a seal is begun.
    fn held_before_seal(&self, rx: &mut Receive<'_>, group: &GroupId) -> SendHeld {
        if self.leaving(rx, group) {
            return SendHeld::Leaving;
        }
        match rx.group_record(group) {
            Ok(record) if record.disbanded.is_some() || record.reinitialized.is_some() => {
                return SendHeld::Disbanded;
            }
            Ok(_) => {}
            Err(_) => return SendHeld::StoredInput,
        }
        if matches!(
            rx.epoch_state(group),
            Some(EpochState::Disbanded(_) | EpochState::Reinitialized(_))
        ) {
            return SendHeld::Disbanded;
        }
        match rx.pending_commit(group) {
            Ok(Some(pending)) => {
                let acknowledged = rx
                    .local(None, |rt| rt.outbound_fanouts_for_group(group))
                    .is_ok_and(|rows| {
                        rows.iter().any(|row| {
                            row.message_id() == &pending.message_id
                                && row.outcome().accepted_targets > 0
                        })
                    });
                return if acknowledged {
                    SendHeld::Acknowledged
                } else {
                    SendHeld::AwaitingRelays
                };
            }
            Ok(None) => {}
            Err(_) => return SendHeld::StoredInput,
        }
        if !matches!(rx.unsent_removal(group), Ok(None))
            || matches!(rx.epoch_state(group), Some(EpochState::PendingPublish(_)))
        {
            return SendHeld::StagedWithoutRecord;
        }
        let claims = self.circles.routing_claims();
        let standing = route_standing(
            &**rx,
            self.host.routing(),
            claims.as_deref().unwrap_or_default(),
            group,
        );
        if self.host.gate().mode() != Some(DriveMode::Full)
            && (self
                .host
                .notes()
                .stands(group, ChangeNote::AwaitsForeground)
                .unwrap_or(true)
                || matches!(
                    standing,
                    RouteStanding::Moved(..) | RouteStanding::Unrouted(..)
                ))
        {
            return SendHeld::AwaitsForeground;
        }
        if removal_unmade(rx, self.host, group) {
            return SendHeld::RemovalUnmade;
        }
        if claims.is_err() || self.routing_collided(&standing, group) {
            return SendHeld::RoutingCollision;
        }
        if !matches!(
            rx.local(None, |rt| rt
                .scheduled_self_remove_auto_commit_delay_ms(group)),
            Ok(None)
        ) {
            return SendHeld::DepartureDue;
        }
        if rx.has_pending_convergence_inputs(group).unwrap_or(true)
            || rx.convergence_pass_parked(group).unwrap_or(true)
            || self.state.holds_unread_input(self.host, group)
        {
            return SendHeld::StoredInput;
        }
        SendHeld::Nothing
    }

    /// The worst of what keeps `group` from sharing, read in the hold `rx`.
    ///
    /// # Errors
    ///
    /// [`CircleError::NotFound`] when the session holds no record of it.
    pub fn circle_recovery(
        &self,
        rx: &mut Receive<'_>,
        group: &GroupId,
    ) -> Result<Option<RecoveryCause>, CircleError> {
        let Some(engine) = self.host.read_groups(|groups| groups.recovery(group)) else {
            return Err(CircleError::NotFound(
                "Circle not found: <redacted>".to_owned(),
            ));
        };
        if engine.quarantined || engine.unread {
            return Ok(Some(RecoveryCause::Quarantined));
        }
        let walled = rx
            .app_component(group, NOSTR_ROUTING_COMPONENT_ID)
            .ok()
            .flatten()
            .and_then(|raw| decode_nostr_routing_v1(&raw).ok())
            .is_some_and(|routing| self.host.routing().route_walled(&routing.nostr_group_id));
        Ok(worst_recovery(RecoveryFacts {
            disbanded: engine.disbanded,
            reinitialized: engine.reinitialized,
            removed: engine.removed,
            unrecoverable: engine.unrecoverable,
            quarantined: false,
            stalled: self.state.stalled(group),
            relays_require_auth: walled,
            held: self.send_held(rx, group),
        }))
    }

    // ── Circle changes ───────────────────────────────────────────────────────

    /// Refuses a change the hold may not make, or that the circle may not
    /// take now. A leave's hand-over (`for_leave`) is exempt from the
    /// collision, leaving being the one way out of it, and from the leave's
    /// own mark; not from a leave MDK was asked for already.
    fn may_change(
        &self,
        rx: &Receive<'_>,
        group: &GroupId,
        for_leave: bool,
    ) -> Result<(), CircleError> {
        if self.host.gate().mode() != Some(DriveMode::Full) {
            return Err(CircleError::ForegroundOnly);
        }
        if !for_leave && self.collided_now(&**rx, group) {
            return Err(CircleError::RoutingCollision);
        }
        let leaving = if for_leave {
            rx.leave_in_progress(group).unwrap_or(true)
        } else {
            self.leaving(rx, group)
        };
        if leaving {
            return Err(CircleError::LeaveInProgress);
        }
        Ok(())
    }

    /// Makes one change of `group` the user asked for: the circle is
    /// advanced first, then the change is asked of MDK and folded, and where
    /// it stands is read from what MDK made of it.
    async fn make(
        &self,
        d: &mut Drive<'_>,
        group: &GroupId,
        intent: SendIntent,
        invitees: &[MemberId],
    ) -> Result<EvolutionOutcome, CircleError> {
        self.make_as(d, group, intent, invitees, false).await
    }

    /// [`Self::make`], or with `for_leave` the hand-over a leave needs,
    /// which a routing collision does not refuse and which sends by the
    /// circle's own route ([`Self::leave_route`]); refused as the collision
    /// refuses a change, nothing asked of MDK, when that route is withheld.
    async fn make_as(
        &self,
        d: &mut Drive<'_>,
        group: &GroupId,
        intent: SendIntent,
        invitees: &[MemberId],
        for_leave: bool,
    ) -> Result<EvolutionOutcome, CircleError> {
        let mut pass = Pass::default();
        self.begin(d, &mut pass);
        self.may_change(d, group, for_leave)?;
        if !for_leave {
            // MDK makes a removal it owes first, and a change queued behind
            // one the wait holds would wait with it (T-REFUSED-REMAKE).
            self.host.gate().end_commit_wait(group);
        }
        let route = if for_leave {
            Some(self.leave_route(d, group, &mut pass).await)
        } else {
            None
        };
        if route.as_ref().is_some_and(|route| route.withheld) {
            return Err(CircleError::RoutingCollision);
        }
        self.advance(d, group, &mut pass).await;
        drop(route);
        let tally = self.host.gate().take_tally();
        let route = if for_leave {
            Some(self.leave_route(d, group, &mut pass).await)
        } else {
            None
        };
        if route.as_ref().is_some_and(|route| route.withheld) {
            return Err(CircleError::RoutingCollision);
        }
        let changed = change(d, self.host, intent).await;
        drop(route);
        let (made, effects, folded) = match changed {
            Ok(made) => made,
            Err(ChangeError::Engine(error)) => return Err(refusal(&error)),
            // Nothing was asked of MDK: kept state could not be written, or
            // the circle owes a removal this is not.
            Err(ChangeError::Unkept | ChangeError::NotMade(_)) => {
                return Err(CircleError::EngineHeld);
            }
        };
        self.fold_received(d, &effects, &mut pass);
        pass.invites_told.extend(folded.invites_told);
        if pass.roster_changed {
            self.withdraw_unwanted_welcomes(d);
        }
        if made == Made::RolledBack && effects.failures.iter().any(|f| f.oversized.is_some()) {
            return Err(CircleError::CircleFull);
        }
        let sent = welcome_states(d, group)
            .into_iter()
            .filter(|(member, state)| invitees.contains(member) && *state == WelcomeState::Sent)
            .count();
        Ok(EvolutionOutcome {
            status: made.into(),
            welcomes_sent: sent,
            welcomes_total: invitees.len(),
            reinvite_owed: pass.told(group, ChangeNote::ReinviteOwed),
            welcome_too_large: pass.told(group, ChangeNote::WelcomeTooLarge),
            replayed: pass.replayed,
            retry_after_ms: Self::retry_after_ms(d, group),
            clock_rejected: self.host.gate().take_tally().clock.or(tally.clock),
        })
    }

    /// Removes `members` from the circle.
    ///
    /// # Errors
    ///
    /// The refusal of the hold, of the circle or of MDK; nothing was staged.
    /// A removal no relay has answered for is not an error: see
    /// [`EvolutionStatus`].
    pub async fn remove_members(
        &self,
        d: &mut Drive<'_>,
        group: &GroupId,
        members: Vec<MemberId>,
    ) -> Result<EvolutionOutcome, CircleError> {
        let intent = SendIntent::RemoveMembers {
            group_id: group.clone(),
            members,
        };
        self.make(d, group, intent, &[]).await
    }

    /// Invites each of `invitees` — a key package and the inbox relays its
    /// Welcome goes to — to the circle.
    ///
    /// # Errors
    ///
    /// As [`Self::remove_members`]; [`CircleError::CircleFull`] when its
    /// commit is too large for the circle's relays and MDK undid it;
    /// [`CircleError::EngineHeld`] while a Welcome owed is not known to be
    /// of a circle a row names ([`Self::withdraw_unwanted_welcomes`]).
    pub async fn add_members(
        &self,
        d: &mut Drive<'_>,
        group: &GroupId,
        invitees: Vec<(MemberId, KeyPackage, Vec<TransportEndpoint>)>,
    ) -> Result<EvolutionOutcome, CircleError> {
        if !self.withdraw_unwanted_welcomes(d) {
            return Err(CircleError::EngineHeld);
        }
        let mut ids = Vec::with_capacity(invitees.len());
        let mut key_packages = Vec::with_capacity(invitees.len());
        for (member, key_package, inbox) in invitees {
            self.host.routing().set_inbox(member.clone(), inbox);
            ids.push(member);
            key_packages.push(key_package);
        }
        let intent = SendIntent::Invite {
            group_id: group.clone(),
            key_packages,
            initial_admins: Vec::new(),
        };
        self.make(d, group, intent, &ids).await
    }

    /// Replaces the circle's relays, keeping its routing id.
    ///
    /// # Errors
    ///
    /// As [`Self::remove_members`]; the routing component's bounds (one to
    /// sixteen relays) refuse a list before anything is asked.
    pub async fn update_relays(
        &self,
        d: &mut Drive<'_>,
        group: &GroupId,
        relays: Vec<String>,
    ) -> Result<EvolutionOutcome, CircleError> {
        let data = d
            .app_component(group, NOSTR_ROUTING_COMPONENT_ID)
            .ok()
            .flatten()
            .and_then(|raw| decode_nostr_routing_v1(&raw).ok())
            .and_then(|routing| NostrRoutingV1::new(routing.nostr_group_id, relays).ok())
            .and_then(|routing| encode_nostr_routing_v1(&routing).ok())
            .ok_or_else(|| CircleError::Mls("routing".to_owned()))?;
        let intent = SendIntent::UpdateAppComponents {
            group_id: group.clone(),
            updates: vec![AppComponentData {
                component_id: NOSTR_ROUTING_COMPONENT_ID,
                data,
            }],
        };
        self.make(d, group, intent, &[]).await
    }

    /// The circle's admins changed by `edit`, as the change that makes it.
    fn admin_change(
        d: &Drive<'_>,
        group: &GroupId,
        edit: impl FnOnce(&mut Vec<[u8; 32]>),
    ) -> Result<SendIntent, CircleError> {
        let mut admins = d
            .admin_pubkeys(group)
            .map_err(|_| CircleError::Mls("admins".to_owned()))?;
        edit(&mut admins);
        let data = admin_policy(&admins).ok_or(CircleError::AdminSelfDemoteRequired)?;
        Ok(SendIntent::UpdateAppComponents {
            group_id: group.clone(),
            updates: vec![AppComponentData {
                component_id: GROUP_ADMIN_POLICY_COMPONENT_ID,
                data,
            }],
        })
    }

    /// Makes `successor` an admin beside the admins there are.
    ///
    /// # Errors
    ///
    /// As [`Self::remove_members`].
    pub async fn admin_handoff(
        &self,
        d: &mut Drive<'_>,
        group: &GroupId,
        successor: [u8; 32],
    ) -> Result<EvolutionOutcome, CircleError> {
        let intent = Self::admin_change(d, group, |admins| admins.push(successor))?;
        self.make(d, group, intent, &[]).await
    }

    /// Takes this device's account out of the circle's admins.
    ///
    /// # Errors
    ///
    /// As [`Self::remove_members`]; [`CircleError::AdminSelfDemoteRequired`]
    /// when no admin would be left: another must be made one first.
    pub async fn self_demote(
        &self,
        d: &mut Drive<'_>,
        group: &GroupId,
    ) -> Result<EvolutionOutcome, CircleError> {
        let me = self.host.identity_pubkey().to_bytes();
        let intent = Self::admin_change(d, group, |admins| admins.retain(|admin| *admin != me))?;
        self.make(d, group, intent, &[]).await
    }

    /// The leave of the last admin of a circle others are in, asked at
    /// `now_ms`: `successor` is made an admin, and once that is applied the
    /// leave is asked as [`Self::leave`] asks it. The leave is marked first,
    /// with its successor (T-SOLE-ADMIN-SUCCESSOR): from this instant nothing
    /// is sealed for the circle, whatever becomes of the hand-over. The one
    /// change of a circle a routing collision holds besides the leave itself,
    /// and it sends by the circle's own route for its calls only
    /// ([`Self::leave_route`]).
    ///
    /// [`LeaveStatus::Pending`] while the hand-over waits for its relays or
    /// for a change MDK holds: MDK is not asked to leave yet, and the caller
    /// asks again. What MDK holds queued is made first, by the same route,
    /// and once nothing is held the call carries on. Once MDK is asked, a
    /// call is [`Self::resume_leave`]. A hand-over still not made past the
    /// leave's bound ends it as [`Self::resume_leave`] ends one.
    ///
    /// # Errors
    ///
    /// As [`Self::admin_handoff`], a routing collision excepted; then as
    /// [`Self::leave`].
    pub async fn hand_over_and_leave(
        &self,
        d: &mut Drive<'_>,
        group: &GroupId,
        successor: [u8; 32],
        now_ms: u64,
    ) -> Result<LeaveOutcome, CircleError> {
        let unread = |RowsUnread| CircleError::Mls("rows".to_owned());
        let asked = self.circles.leave_asked_at(group).map_err(unread)?;
        if asked.is_some() && d.leave_in_progress(group).unwrap_or(true) {
            return self.resume_leave(d, group, now_ms).await;
        }
        self.may_change(d, group, true)?;
        self.circles
            .mark_leave(group, now_ms, Some(successor))
            .map_err(unread)?;
        let last = past_bound(asked.unwrap_or(now_ms), now_ms);
        if last {
            self.host.gate().press_leave(group);
        }
        let mut tried = false;
        match self.hand_over(d, group, successor, last, &mut tried).await {
            Ok(None) => self.leave(d, group, now_ms).await,
            _ if last && tried && self.host.gate().mode() == Some(DriveMode::Full) => {
                self.end_here(group)
            }
            Ok(Some(waits)) => Ok(waits),
            Err(refused) => Err(refused),
        }
    }

    /// The hand-over of [`Self::hand_over_and_leave`]: `None` once
    /// `successor` is an admin, else what it waits for. `last` first asks
    /// again every relay still owed what MDK holds of the circle, and
    /// `tried` is set once this call has asked the relays: never by a
    /// hand-over MDK only queued behind a circle still settling.
    async fn hand_over(
        &self,
        d: &mut Drive<'_>,
        group: &GroupId,
        successor: [u8; 32],
        last: bool,
        tried: &mut bool,
    ) -> Result<Option<LeaveOutcome>, CircleError> {
        let waits = |d: &mut Drive<'_>| LeaveOutcome {
            status: LeaveStatus::Pending,
            retry_after_ms: Self::retry_after_ms(d, group),
            clock_rejected: None,
        };
        // A second hand-over behind one still unresolved would only queue.
        let held = |d: &mut Drive<'_>| {
            !matches!(d.pending_commit(group), Ok(None))
                || d.local(None, |rt| rt.has_queued_outbound_intents(group))
                    .unwrap_or(true)
        };
        if !last && !matches!(d.pending_commit(group), Ok(None)) {
            return Ok(Some(waits(d)));
        }
        if held(d) {
            let mut pass = Pass::default();
            self.begin(d, &mut pass);
            // MDK makes what is queued only once the circle has settled: with
            // no commit of it staged or undone, no relay was asked. One every
            // relay refused is undone and stays queued.
            *tried = self.advance_leave(d, group, last, &mut pass).await
                && (pass.undone || matches!(d.pending_commit(group), Ok(Some(_))));
            if pass.roster_changed {
                self.withdraw_unwanted_welcomes(d);
            }
            if held(d) {
                return Ok(Some(LeaveOutcome {
                    clock_rejected: self.host.gate().take_tally().clock,
                    ..waits(d)
                }));
            }
        }
        // MDK commits an admin list it already holds again, so a successor
        // made an admin already, by what was queued or by an earlier call,
        // is not handed the circle twice.
        if !d
            .admin_pubkeys(group)
            .is_ok_and(|admins| admins.contains(&successor))
        {
            let intent = Self::admin_change(d, group, |admins| admins.push(successor))?;
            let made = self.make_as(d, group, intent, &[], true).await;
            *tried |= match &made {
                Ok(made) => made.status != EvolutionStatus::Queued,
                Err(refused) => matches!(refused, CircleError::CircleFull),
            };
            let handed = match made {
                Err(CircleError::RoutingCollision) => return Ok(Some(waits(d))),
                made => made?,
            };
            if !matches!(
                handed.status,
                EvolutionStatus::Confirmed | EvolutionStatus::AlreadySo
            ) {
                return Ok(Some(LeaveOutcome {
                    clock_rejected: handed.clock_rejected,
                    ..waits(d)
                }));
            }
        }
        Ok(None)
    }

    /// Founds a circle from `request`, each founding invitee's Welcome going
    /// to the inbox relays beside it, and routes it to the relays its routing
    /// component names. In two steps: the circle is made and its Welcomes
    /// owed durably with nothing sent, `before_publish` writes the circle's
    /// row, and only then is anything sent.
    ///
    /// `record_relays` is handed the circle's relays and its invitees' inbox
    /// relays before any of them is routed and before the circle is made: a
    /// relay this create can reach is on its caller's ledger first.
    ///
    /// Once `before_publish` has returned `Ok` the circle stands and this
    /// returns `Ok`: a send MDK then refuses is told in
    /// [`CreateOutcome::send_owed`], never as an error.
    ///
    /// # Errors
    ///
    /// [`CircleError::ForegroundOnly`] in a hold that may not send,
    /// [`CircleError::EngineHeld`] while a Welcome owed is not known to be
    /// of a circle a row names ([`Self::withdraw_unwanted_welcomes`]),
    /// either hook's refusal, and MDK's refusal to make the circle: nothing
    /// was sent and each invitee's inbox route is as it was, one that had
    /// none having none. No circle is left, unless `before_publish` refused
    /// and the circle could not be forgotten: its Welcomes are then
    /// withdrawn here. Failing that too, its invitees are left with no
    /// inbox route, so that nothing delivers one before the next hold that
    /// reads the rows withdraws it.
    pub async fn create_circle(
        &self,
        d: &mut Drive<'_>,
        request: CreateGroupRequest,
        inboxes: Vec<(MemberId, Vec<TransportEndpoint>)>,
        record_relays: &RecordRelays<'_>,
        before_publish: &(dyn Fn(&GroupId) -> Result<(), CircleError> + Sync),
    ) -> Result<CreateOutcome, CircleError> {
        let mut pass = Pass::default();
        self.begin(d, &mut pass);
        if self.host.gate().mode() != Some(DriveMode::Full) {
            return Err(CircleError::ForegroundOnly);
        }
        if !self.withdraw_unwanted_welcomes(d) {
            return Err(CircleError::EngineHeld);
        }
        let Some(named) = request.app_components.iter().find_map(|component| {
            (component.component_id == NOSTR_ROUTING_COMPONENT_ID)
                .then(|| decode_nostr_routing_v1(&component.data).ok())
                .flatten()
        }) else {
            return Err(CircleError::Mls("routing".to_owned()));
        };
        let relays: Vec<TransportEndpoint> =
            named.relays.into_iter().map(TransportEndpoint).collect();
        let inbox_relays: Vec<TransportEndpoint> = inboxes
            .iter()
            .flat_map(|(_, inbox)| inbox.iter().cloned())
            .collect();
        record_relays(&relays, &inbox_relays)?;

        let routing = self.host.routing();
        let mut invitees = Vec::with_capacity(inboxes.len());
        // What each invitee's Welcomes were routed to before, which a refusal
        // puts back: the list as it was set, or none. MDK sends a Welcome
        // whose invitee has no list to the relays it was stored with, and
        // drops those of one whose list is empty.
        let mut routed_before = Vec::with_capacity(inboxes.len());
        for (member, inbox) in inboxes {
            routed_before.push(routing.forget_inbox(&member));
            routing.set_inbox(member.clone(), inbox);
            invitees.push(member);
        }
        let unroute = || {
            // Newest first, so an invitee named twice ends as it began.
            for (member, before) in invitees.iter().zip(&routed_before).rev() {
                match before {
                    Some(before) => routing.set_inbox(member.clone(), before.clone()),
                    None => drop(routing.forget_inbox(member)),
                }
            }
        };
        let prepared = match d.prepare_create_group(request).await {
            Ok(prepared) => prepared,
            Err(error) => {
                unroute();
                return Err(refusal(&error));
            }
        };
        let group = prepared.group_id;
        if let Err(refused) = before_publish(&group) {
            // Nothing has left the device, so the circle goes with what it
            // owed. One that cannot be forgotten is named by no row: its
            // Welcomes are withdrawn, here or by the next hold that reads
            // the rows.
            let owed_still = d.forget_group_local(self.state, &group).is_err()
                && !self.withdraw_unwanted_welcomes(d);
            unroute();
            if owed_still {
                // A receive plane's pass reads no row, and delivers every
                // Welcome owed that has a route.
                for member in &invitees {
                    drop(routing.forget_inbox(member));
                }
            }
            return Err(refused);
        }
        reroute(
            &***d,
            self.host,
            &self.circles.routing_claims().unwrap_or_default(),
            &group,
        );
        // The row is written: from here the circle stands whatever MDK
        // answers, and what was not sent is sent from its record.
        let published = d.publish_prepared(prepared.effects).await;
        if let Ok(effects) = &published {
            self.fold(d, effects, &mut pass);
        }
        let states = welcome_states(d, &group);
        let sent = |member: &MemberId| {
            states
                .iter()
                .any(|(to, state)| to == member && *state == WelcomeState::Sent)
        };
        Ok(CreateOutcome {
            welcomes_sent: invitees.iter().filter(|member| sent(member)).count(),
            welcomes_total: invitees.len(),
            unsent_recipients: invitees
                .into_iter()
                .filter(|member| !sent(member))
                .collect(),
            reinvite_owed: pass.told(&group, ChangeNote::ReinviteOwed),
            welcome_too_large: pass.told(&group, ChangeNote::WelcomeTooLarge),
            group_id: group,
            send_owed: published.is_err(),
        })
    }

    // ── Leaving ──────────────────────────────────────────────────────────────

    /// Asks to leave the circle at `now_ms`: from this instant nothing is
    /// sealed for it on any plane ([`SendHeld::Leaving`]); then the leave
    /// carries on as [`Self::resume_leave`] carries it.
    ///
    /// # Errors
    ///
    /// [`CircleError::ForegroundOnly`] in a hold that may not send, and the
    /// rows' failure: nothing was asked of MDK. Otherwise as
    /// [`Self::resume_leave`].
    pub async fn leave(
        &self,
        d: &mut Drive<'_>,
        group: &GroupId,
        now_ms: u64,
    ) -> Result<LeaveOutcome, CircleError> {
        if self.host.gate().mode() != Some(DriveMode::Full) {
            return Err(CircleError::ForegroundOnly);
        }
        // The last admin of a circle others are still in cannot leave it:
        // refused before the mark, which would hold the circle for a day. A
        // read that cannot say refuses it too; a circle the runtime does not
        // hold, or holds quarantined, is left as its leave can end it.
        let me = self.host.identity_pubkey().to_bytes();
        let others = match d.members(group) {
            Ok(members) => members.iter().any(|member| member.id != d.self_id()),
            Err(error)
                if not_held(&error)
                    || matches!(error.as_engine_error(), Some(EngineError::UnknownGroup(_))) =>
            {
                false
            }
            Err(_) => return Err(CircleError::Mls("roster".to_owned())),
        };
        if others
            && d.admin_pubkeys(group)
                .map_err(|_| CircleError::Mls("admins".to_owned()))?
                == [me]
        {
            return Err(CircleError::AdminSelfDemoteRequired);
        }
        self.circles
            .mark_leave(group, now_ms, None)
            .map_err(|RowsUnread| CircleError::Mls("rows".to_owned()))?;
        self.resume_leave(d, group, now_ms).await
    }

    /// Carries a leave on from where it stands: what a restart calls, and
    /// what every later attempt is.
    ///
    /// It ends on this device ([`CircleRows::end_leave`]) at once when there
    /// is nothing to leave ([`Self::over`]) or this device is the circle's
    /// only member, and otherwise [`LEAVE_BOUND_MS`] after the request — or
    /// when the request lies more than a bound ahead of the clock, which was
    /// stepped back. Past that bound a hold that may send ends it once it has
    /// itself asked every relay the leave still owes a send, whatever they
    /// answer; no other hold does. MDK is asked once for the leave — a
    /// member's `SelfRemove` proposal, or for an admin the step-down and then
    /// the proposal — and every later call advances the circle while MDK owes
    /// the leave another drive. The step-down is offered to every relay for
    /// the request and again past the bound; one MDK makes in between, after
    /// a refusal, is paced (T-REFUSED-REMAKE). A circle a routing collision
    /// holds sends these by its own route, for those calls only, and makes
    /// neither while that route is withheld ([`Self::leave_route`]).
    ///
    /// # Errors
    ///
    /// [`CircleError::AdminSelfDemoteRequired`] when MDK refuses because no
    /// admin would be left; [`CircleError::ForegroundOnly`] when the leave
    /// still has to be asked of MDK in a hold that may not send; the rows'
    /// failure.
    pub async fn resume_leave(
        &self,
        d: &mut Drive<'_>,
        group: &GroupId,
        now_ms: u64,
    ) -> Result<LeaveOutcome, CircleError> {
        let mut pass = Pass::default();
        self.begin(d, &mut pass);
        let unread = |RowsUnread| CircleError::Mls("rows".to_owned());
        let Some(since_ms) = self.circles.leave_asked_at(group).map_err(unread)? else {
            return Ok(LeaveOutcome {
                status: LeaveStatus::NotLeaving,
                retry_after_ms: None,
                clock_rejected: None,
            });
        };
        self.state.watch_leave(group);
        let alone = d
            .members(group)
            .is_ok_and(|members| members.iter().all(|member| member.id == d.self_id()));
        if alone || Self::over(d, group) {
            return self.end_here(group);
        }
        let last = past_bound(since_ms, now_ms);
        if last {
            self.host.gate().press_leave(group);
        }
        let mut tried = false;
        let asked = self
            .ask_to_leave(d, group, last, &mut tried, &mut pass)
            .await;
        // T-LEAVE-FANOUT: never waited for an acknowledgement, which a dead
        // relay set would never give.
        if last && tried && self.host.gate().mode() == Some(DriveMode::Full) {
            return self.end_here(group);
        }
        asked
    }

    /// Whether there is nothing of `group` to leave on the wire: this
    /// device's copy is removed or halted, or the circle was disbanded or
    /// replaced for everyone in it.
    pub(crate) fn over(rx: &Receive<'_>, group: &GroupId) -> bool {
        rx.group_record(group)
            .is_ok_and(|record| record.is_terminal() || record.unrecoverable)
    }

    /// Ends the leave of `group` on this device, asking no relay.
    ///
    /// # Errors
    ///
    /// The rows' failure: the leave stands, and the next call ends it.
    pub(crate) fn end_here(&self, group: &GroupId) -> Result<LeaveOutcome, CircleError> {
        self.circles
            .end_leave(group)
            .map_err(|RowsUnread| CircleError::Mls("rows".to_owned()))?;
        self.state.forget_leave_taken(group);
        Ok(LeaveOutcome {
            status: LeaveStatus::Completed,
            retry_after_ms: None,
            clock_rejected: None,
        })
    }

    /// Whether no relay can hold the request to leave `group` as it stands at
    /// the circle's epoch: MDK has not proposed it, or every record of its
    /// proposal says so of each relay. A read that cannot say counts as sent.
    /// A proposal made for an epoch the circle has left is counted only until
    /// its record is retired (tracker T-STALE-LEAVE); proposed with no record
    /// left counts as sent.
    pub(crate) fn leave_unsent(&self, rx: &mut Receive<'_>, group: &GroupId) -> bool {
        match self.host.store().leave_request(group) {
            Ok(Some(request)) if request.last_proposed_epoch.is_some() => {}
            Ok(_) => return true,
            Err(_) => return false,
        }
        let rows = rx
            .local(None, |rt| rt.outbound_fanouts_for_group(group))
            .unwrap_or_default();
        let mut proposals = rows
            .iter()
            .filter(|row| self.host.sent_proposal(row.message_id()).is_some())
            .peekable();
        proposals.peek().is_some()
            && proposals.all(|row| row.outcome().accepted_targets == 0 && !row.possible_exposure())
    }

    /// Whether the leave of `group` MDK was asked for has had its step sent:
    /// the request proposed, a commit it waits behind made, or, for an admin,
    /// that commit `undone` in this call because no relay will take it. MDK
    /// makes neither before the circle has settled, a few seconds after its
    /// last commit, and an advance may end before it does, so a try may find
    /// it unmade; the next hold makes it. MDK makes none for the last admin:
    /// nothing is left to send.
    fn leave_step_sent(&self, rx: &mut Receive<'_>, group: &GroupId, undone: bool) -> bool {
        let request = self.host.store().leave_request(group).ok().flatten();
        if request
            .as_ref()
            .is_some_and(|request| request.last_proposed_epoch.is_some())
            || !matches!(rx.pending_commit(group), Ok(None))
        {
            return true;
        }
        self.is_admin(rx, group)
            && !rx.has_pending_convergence_inputs(group).unwrap_or(true)
            && (undone
                || (request.is_some_and(|request| request.blocked.is_some())
                    && !Self::redrive_owed(rx, group)))
    }

    /// Whether this device's account is an admin of `group`.
    fn is_admin(&self, rx: &Receive<'_>, group: &GroupId) -> bool {
        let me = self.host.identity_pubkey().to_bytes();
        rx.admin_pubkeys(group)
            .is_ok_and(|admins| admins.contains(&me))
    }

    /// Whether MDK owes the leave of `group` another drive; not where it
    /// cannot say.
    fn redrive_owed(rx: &mut Receive<'_>, group: &GroupId) -> bool {
        rx.local(Some(group), |rt| rt.leave_redrive_owed(group))
            .unwrap_or(false)
    }

    /// Advances `group` by its leave's own route ([`Self::leave_route`]),
    /// `last` making every relay its records still owe due first, whatever
    /// their retry schedule. Whether the advance was made.
    async fn advance_leave(
        &self,
        d: &mut Drive<'_>,
        group: &GroupId,
        last: bool,
        pass: &mut Pass,
    ) -> bool {
        let route = self.leave_route(d, group, pass).await;
        if route.withheld || (last && !Self::owe_now(d, group)) {
            return false;
        }
        let advanced = self.advance(d, group, pass).await;
        drop(route);
        advanced
    }

    /// Whether a send of `group` one relay took still owes another: MDK stops
    /// waiting at the first acknowledgement, and what it had not yet written
    /// to the others never left. Its next pass over that send waits for each.
    fn sends_cut(rx: &mut Receive<'_>, group: &GroupId) -> bool {
        rx.local(Some(group), |rt| rt.outbound_fanouts_for_group(group))
            .map_or(true, |rows| {
                rows.iter().any(|row| {
                    row.outcome().accepted_targets > 0
                        && !row.outstanding_target_indexes().is_empty()
                })
            })
    }

    /// Makes every relay a stored fanout of `group` still owes due now;
    /// whether that was written.
    fn owe_now(rx: &mut Receive<'_>, group: &GroupId) -> bool {
        rx.local(Some(group), |rt| {
            for mut fanout in rt.outbound_fanouts_for_group(group)? {
                if fanout.wake_targets_for_restored_connectivity() > 0 {
                    rt.put_outbound_fanout(&fanout)?;
                }
            }
            Ok::<_, SessionError>(())
        })
        .is_ok()
    }

    /// The step of [`Self::resume_leave`] that asks MDK and the relays.
    /// `last` asks every relay the leave still owes a send; `tried` is set
    /// once this call has asked.
    async fn ask_to_leave(
        &self,
        d: &mut Drive<'_>,
        group: &GroupId,
        last: bool,
        tried: &mut bool,
        pass: &mut Pass,
    ) -> Result<LeaveOutcome, CircleError> {
        if d.leave_in_progress(group).unwrap_or(true) {
            if last
                || d.local(Some(group), |rt| rt.leave_redrive_owed(group))
                    .unwrap_or(true)
            {
                *tried = self.advance_leave(d, group, last, pass).await;
            }
        } else {
            if self.host.gate().mode() != Some(DriveMode::Full) {
                return Err(CircleError::ForegroundOnly);
            }
            // MDK only queues the leave behind a commit still unresolved, so
            // the last try is that commit's first.
            if last && !matches!(d.pending_commit(group), Ok(None)) {
                *tried = self.advance_leave(d, group, last, pass).await;
                if !matches!(d.pending_commit(group), Ok(None)) {
                    return Ok(LeaveOutcome {
                        status: LeaveStatus::Pending,
                        retry_after_ms: Self::retry_after_ms(d, group),
                        clock_rejected: self.host.gate().take_tally().clock,
                    });
                }
            }
            // What was undone until here was not the leave's.
            pass.undone = false;
            let group_id = group.clone();
            let intent = if self.is_admin(d, group) {
                SendIntent::StepDownAndLeave { group_id }
            } else {
                SendIntent::Leave { group_id }
            };
            let route = self.leave_route(d, group, pass).await;
            if !route.withheld {
                // Again: a removal MDK owed may have taken the press's mark.
                self.host.gate().press_leave(group);
                let sent = d.send_host_change(intent).await;
                drop(route);
                match sent {
                    Ok(Ok(effects)) => self.fold(d, &effects, pass),
                    Ok(Err(error)) => {
                        let refused = refusal(&error);
                        // MDK never sends this one, so there is nothing more
                        // to try.
                        *tried |= matches!(refused, CircleError::AdminSelfDemoteRequired);
                        return Err(refused);
                    }
                    Err(_) => return Err(CircleError::EngineHeld),
                }
                *tried = true;
            }
        }
        if last && *tried {
            // The two steps an admin's leave takes, each its own advance; one
            // MDK queued behind another change waits for that change first.
            for _ in 0..2 {
                let queued = !d.leave_in_progress(group).unwrap_or(true)
                    && self.is_admin(d, group)
                    && d.local(None, |rt| rt.has_queued_outbound_intents(group))
                        .unwrap_or(false);
                if !queued && !Self::redrive_owed(d, group) {
                    break;
                }
                self.advance_leave(d, group, last, pass).await;
            }
            *tried = self.leave_step_sent(d, group, pass.undone)
                && (!Self::sends_cut(d, group) || self.advance_leave(d, group, last, pass).await);
        }
        if pass.roster_changed {
            self.withdraw_unwanted_welcomes(d);
        }
        let request = self.host.store().leave_request(group).ok().flatten();
        if request
            .as_ref()
            .is_some_and(|request| request.blocked == Some(LeaveBlockReason::LastActiveAdmin))
        {
            return Err(CircleError::AdminSelfDemoteRequired);
        }
        // Proposed at the circle's epoch, and a relay was seen to take that
        // proposal, or a record of it a relay took is still kept: a peer
        // commits it.
        let epoch = d.group_record(group).ok().map(|record| record.epoch);
        let proposed = epoch.is_some_and(|epoch| {
            request.is_some_and(|request| request.last_proposed_epoch == Some(epoch))
                && (self.state.leave_taken(group) == Some(epoch)
                    || d.local(None, |rt| rt.outbound_fanouts_for_group(group))
                        .is_ok_and(|rows| {
                            rows.iter().any(|row| {
                                row.outcome().accepted_targets > 0
                                    && self.host.sent_proposal(row.message_id())
                                        == Some((group.clone(), epoch))
                            })
                        }))
        });
        Ok(LeaveOutcome {
            status: if proposed {
                LeaveStatus::Proposed
            } else {
                LeaveStatus::Pending
            },
            retry_after_ms: Self::retry_after_ms(d, group),
            clock_rejected: self.host.gate().take_tally().clock,
        })
    }

    // ── The drive ────────────────────────────────────────────────────────────

    /// The drive over every circle but those left, in the hold its caller
    /// took.
    ///
    /// Each circle MDK has something due for — a stored fanout whose relay
    /// is due, an advance the receive side owes it, a leave owed another
    /// drive, in a hold that may make changes a change MDK holds queued, and
    /// in a foreground drive's hold a convergence pass MDK parked, tried
    /// again just before the advance ([`Receive::retry_parked_pass`])
    /// — is advanced and folded. A background hold the latch cuts
    /// short stops between circles and owes the rest; an advance owed and
    /// not made is owed again. The Welcomes nobody wants any more are
    /// withdrawn ([`Self::withdraw_unwanted_welcomes`]) when a batch changed
    /// a roster, and in a hold that may make changes in any case; there every
    /// circle but one a routing collision holds is routed as its routing
    /// component lists, a relay change
    /// applied away from the foreground stops holding its circle unless its
    /// advance was not made, and the maintenance MDK has due runs last —
    /// not in a pass that left a Welcome owed it could not tell a circle
    /// row names, nor while the open's recovery is owed: either reads as
    /// failed. The maintenance delivers every
    /// Welcome owed; an advance delivers only those of a commit it confirms.
    /// A Welcome no longer sent is told in any hold not cut short
    /// ([`Self::tell_ended_welcomes`]).
    /// MDK's own resume of every fanout is never called: each circle's
    /// advance resumes its own.
    pub async fn resume(&self, d: &mut Drive<'_>) -> ResumeOutcome {
        let mut pass = Pass::default();
        self.begin(d, &mut pass);
        let gate = self.host.gate();
        let mut owed = self.state.take_owed_advance();
        let circles = d.driven_group_ids().unwrap_or_else(|| {
            // Owed to the next hold, which reads them again.
            self.state.owe_advance(&owed);
            pass.errored = true;
            Vec::new()
        });
        let mut cut_short = false;
        for (at, group) in circles.iter().enumerate() {
            if gate.cut_short() {
                // Owed, with whatever the receive side owed, to the next hold.
                let rest: Vec<GroupId> = circles[at..]
                    .iter()
                    .filter(|left| owed.contains(left))
                    .cloned()
                    .collect();
                self.state.owe_advance(&rest);
                cut_short = true;
                break;
            }
            let was_owed = owed.contains(group);
            let parked = gate.in_front() && d.convergence_pass_parked(group).unwrap_or(false);
            let due = was_owed || parked || self.advance_due(d, group);
            owed.retain(|other| other != group);
            if !due {
                continue;
            }
            // A circle being left advances as its leave's call does, whether
            // MDK or the row holds the leave; rows that cannot say lay none.
            let route = if d.leave_in_progress(group).unwrap_or(false)
                || matches!(self.circles.leave_asked_at(group), Ok(Some(_)))
            {
                Some(self.leave_route(d, group, &mut pass).await)
            } else {
                None
            };
            let advanced = if route.as_ref().is_some_and(|route| route.withheld) {
                pass.erred.push(group.clone());
                false
            } else {
                if parked {
                    d.retry_parked_pass(group);
                }
                self.advance(d, group, &mut pass).await
            };
            drop(route);
            if !advanced && was_owed {
                self.state.owe_advance(std::slice::from_ref(group));
            }
        }
        let full = !cut_short && gate.mode() == Some(DriveMode::Full);
        let may_maintain = full && self.may_run_maintenance(d);
        if full {
            let routed: Vec<GroupId> = self
                .host
                .routing()
                .group_subscriptions()
                .into_iter()
                .map(|held| held.group_id)
                .filter(|group| !circles.contains(group))
                .collect();
            let claims = self.circles.routing_claims().unwrap_or_default();
            for group in circles.iter().chain(&routed) {
                reroute(&***d, self.host, &claims, group);
            }
            for group in circles.iter().filter(|held| !pass.erred.contains(held)) {
                self.host.notes().clear(group, ChangeNote::AwaitsForeground);
            }
            let _pass = gate.open_for_pass();
            if may_maintain {
                match d.run_due_maintenance(self.state).await {
                    Ok(effects) => self.fold(d, &effects, &mut pass),
                    Err(_) => pass.errored = true,
                }
            } else {
                pass.errored = true;
            }
        } else if pass.roster_changed {
            self.withdraw_unwanted_welcomes(d);
        }
        self.tell_ended_welcomes(d);
        // Only of a pass that ran: one the Welcomes refused is no run, and
        // what it left owed would read as due now at every drive.
        let maintenance_after_ms = may_maintain
            .then(|| d.maintenance_wait_ms(self.state))
            .flatten();
        let retry_after_ms = circles
            .iter()
            .filter_map(|group| Self::retry_after_ms(d, group))
            .min();
        ResumeOutcome {
            replayed: pass.replayed,
            withdrawn: pass.withdrawn,
            retry_after_ms,
            maintenance_after_ms,
            errored: pass.errored,
            cut_short,
            clock_rejected: gate.take_tally().clock,
        }
    }

    /// Whether MDK has something due for `group`: a stored fanout whose relay
    /// is due, a leave owed another drive, or, in a hold that may make
    /// changes, one it holds queued.
    fn advance_due(&self, d: &mut Drive<'_>, group: &GroupId) -> bool {
        Self::retry_after_ms(d, group) == Some(0)
            || d.local(Some(group), |rt| rt.leave_redrive_owed(group))
                .unwrap_or(false)
            || (self.host.gate().mode() == Some(DriveMode::Full)
                && d.local(Some(group), |rt| rt.has_queued_outbound_intents(group))
                    .unwrap_or(false))
    }

    /// Withdraws each Welcome MDK still owes that is no longer wanted
    /// ([`welcome_still_wanted`]): no circle row names its circle, its
    /// circle is gone or ended on this device, or its invitee was removed
    /// before they joined. One that cannot be judged now is left owed. A
    /// Welcome a relay already took is not withdrawn by this: the invitee
    /// may hold it.
    ///
    /// Whether every Welcome left owed is of a circle a row names. While
    /// one is not — the rows or what is owed cannot be read, or one no row
    /// names could not be withdrawn — the hold delivers no Welcome and sets
    /// no inbox route: MDK withdraws for good, so a row that cannot be read
    /// withdraws nothing, and the rows are read again at the next drive. A
    /// circle no row names while the open's recovery is owed
    /// ([`CircleRows::recovery_owed`]) is one that cannot be judged.
    /// They are read only while a Welcome is owed. The answer stands at the
    /// gate until the next one ([`PublishGate::maintenance_stopped`]).
    ///
    /// Haven's own screen: MDK sends every Welcome it owes, and has no hook
    /// for a host that knows the circle was refused (T-WELCOME-NO-ROW,
    /// T-WELCOME-WITHDRAW).
    ///
    /// [`PublishGate::maintenance_stopped`]: crate::relay::runtime_transport::PublishGate::maintenance_stopped
    pub fn withdraw_unwanted_welcomes(&self, rx: &mut Receive<'_>) -> bool {
        let recovery_owed = self.circles.recovery_owed();
        let all_named = self.withdraw_unwanted(rx, recovery_owed);
        self.host.gate().note_maintenance_stopped(if recovery_owed {
            Some(MaintenanceStopped::RecoveryOwed)
        } else {
            (!all_named).then_some(MaintenanceStopped::WelcomeUnnamed)
        });
        all_named
    }

    /// Whether a maintenance pass, which sends every Welcome a live group
    /// owes, may run in the hold `rx`: the Welcomes are screened first
    /// ([`Self::withdraw_unwanted_welcomes`]). Never while the open's
    /// recovery is owed: it alone stops a founding Welcome no pass has
    /// sealed yet, which no screen lists.
    pub(crate) fn may_run_maintenance(&self, rx: &mut Receive<'_>) -> bool {
        self.withdraw_unwanted_welcomes(rx) && !self.circles.recovery_owed()
    }

    fn withdraw_unwanted(&self, rx: &mut Receive<'_>, recovery_owed: bool) -> bool {
        let Ok(owed) = rx.local(None, |rt| rt.outstanding_welcome_deliveries()) else {
            return false;
        };
        let mut rows: Vec<(GroupId, Option<bool>)> = Vec::new();
        let mut all_named = true;
        for (group, message) in owed {
            let TransportEnvelope::Welcome { recipient } = &message.envelope else {
                continue;
            };
            let named = if let Some((_, named)) = rows.iter().find(|(read, _)| *read == group) {
                *named
            } else {
                // The recovery may still write the row, and MDK withdraws
                // for good.
                let named = self
                    .circles
                    .names(&group)
                    .ok()
                    .filter(|named| *named || !recovery_owed);
                rows.push((group.clone(), named));
                named
            };
            let wanted = welcome_still_wanted(
                named,
                &rx.group_record(&group),
                rx.epoch_state(&group).as_ref(),
                recipient,
            );
            // One that fails is owed still, and asked again at the next drive.
            let withdrawn = wanted == Some(false)
                && rx
                    .local(Some(&group), |rt| rt.withdraw_welcome(&message.id))
                    .is_ok();
            all_named &= withdrawn || named == Some(true);
        }
        all_named
    }

    /// Tells each circle, once, of a Welcome that is not sent any more and
    /// that no inbox relay ever acknowledged ([`ChangeNote::WelcomeOwed`]).
    ///
    /// Not of one its circle was told is too large; of one still not wanted,
    /// or that cannot be judged now ([`welcome_still_wanted`]); nor of one
    /// its invitee has answered: a joiner's first commit replaces the leaf
    /// their invitation added. Every read that fails is made again at the
    /// next drive. Haven's own, as its cut is (tracker `T-WELCOME-LIFE`).
    fn tell_ended_welcomes(&self, rx: &mut Receive<'_>) {
        if self.host.gate().cut_short() {
            return;
        }
        let now = rx.wall_clock_now().0;
        let Ok(invites) = rx.local(None, |rt| rt.welcome_delivery_outcomes(None, None)) else {
            return;
        };
        if invites.is_empty() {
            return;
        }
        // Each wrap's own stamp, which is what the cut is made from: up to
        // two days before the Welcome's record was made (NIP-59).
        let Ok(owed) = rx.local(None, |rt| rt.outstanding_welcome_deliveries()) else {
            return;
        };
        let notes = self.host.notes();
        for WelcomeDeliveryOutcome { record, state, .. } in invites.into_iter().flatten() {
            let ended = match state {
                WelcomeDeliveryState::Undeliverable { .. } => true,
                WelcomeDeliveryState::Sending { .. } => owed.iter().any(|(_, wrap)| {
                    wrap.id == record.welcome_id && welcome_life_ended(wrap.timestamp.0, now)
                }),
                _ => false,
            };
            let (group, welcome) = (&record.group_id, &record.welcome_id);
            if !ended
                || record.accepted_at.is_some()
                || notes.welcome_told(group, welcome) != Some(false)
                || welcome_still_wanted(
                    self.circles.names(group).ok(),
                    &rx.group_record(group),
                    rx.epoch_state(group).as_ref(),
                    &record.recipient,
                ) != Some(true)
            {
                continue;
            }
            let unanswered = rx
                .local(Some(group), |rt| rt.member_add_leaf_not_afters(group))
                .is_ok_and(|added| added.contains_key(&record.recipient));
            // The note first: a crash between the two tells again, never not
            // at all.
            if unanswered && notes.note(group, ChangeNote::WelcomeOwed) {
                notes.mark_welcome_told(group, welcome);
            }
        }
    }

    // ── Re-invites and Welcome routes ────────────────────────────────────────

    /// Looks up the inbox list of each invitee MDK names whose owed Welcome
    /// found no route, as MDK's protocol for them asks (`marmot-session`
    /// `runtime/welcome_routes.rs`), in full drives of its own with none held
    /// while the relays are asked. A route found is installed before MDK is
    /// told, so its next maintenance pass sends the Welcome; MDK paces the
    /// rest. No inbox is looked up, and no route found is installed, while
    /// a Welcome owed is not known to be of a circle a row names
    /// ([`Self::withdraw_unwanted_welcomes`]).
    ///
    /// # Errors
    ///
    /// [`CircleError::EngineHeld`] when no drive can be taken: nothing was
    /// looked up.
    pub async fn route_welcomes(&self, lookup: &dyn InboxLookup) -> Result<(), CircleError> {
        let plan = {
            let mut d = self
                .host
                .drive()
                .await
                .map_err(|Held| CircleError::EngineHeld)?;
            let mut pass = Pass::default();
            self.begin(&mut d, &mut pass);
            if !self.withdraw_unwanted_welcomes(&mut d) {
                return Ok(());
            }
            d.local(None, |rt| {
                rt.plan_welcome_route_lookups(ROUTE_LOOKUPS_PER_CALL, &[])
            })
            .unwrap_or_default()
        };
        for recipient in plan.start {
            let found = lookup.inbox(&hex::encode(recipient.as_slice())).await;
            // Left unanswered when no drive can be taken: MDK owes the
            // lookup again at its next paced attempt.
            let Ok(mut d) = self.host.drive().await else {
                break;
            };
            let outcome = match found {
                Some(inbox) if !inbox.is_empty() => {
                    // A create refused since the plan can have left one.
                    if !self.withdraw_unwanted_welcomes(&mut d) {
                        break;
                    }
                    self.host.routing().set_inbox(recipient.clone(), inbox);
                    WelcomeRouteLookup::Routed
                }
                Some(_) => WelcomeRouteLookup::NoRoute,
                None => WelcomeRouteLookup::Failed,
            };
            d.local(None, |rt| {
                rt.finish_welcome_route_lookup(&recipient, outcome);
            });
        }
        Ok(())
    }

    /// Drives the re-invites MDK owes this device, in a full drive of its
    /// own, as MDK's own app recovers them (`marmot-app`
    /// `client/invite_recovery.rs`): for each one due, MDK reserves a lookup
    /// — its own budget and pacing, kept durably — fresh key packages are
    /// looked up for the invitees no longer on the roster, with the hold
    /// released while the relays are asked, and MDK queues the invite again;
    /// the circle's advance in the same call stages it. A circle whose
    /// routing collides is left owing (tracker T-REINVITE-DRIVER), and one the
    /// user left is asked nothing for.
    ///
    /// # Errors
    ///
    /// [`CircleError::EngineHeld`] when no drive can be taken: nothing was
    /// looked up.
    pub async fn reinvite(
        &self,
        lookup: &dyn ReinviteLookup,
        now_ms: u64,
    ) -> Result<Vec<Reinvite>, CircleError> {
        let owed = {
            let mut d = self
                .host
                .drive()
                .await
                .map_err(|Held| CircleError::EngineHeld)?;
            let mut pass = Pass::default();
            self.begin(&mut d, &mut pass);
            let owed: Vec<_> = d
                .local(None, |rt| rt.pending_reinvites())
                .unwrap_or_default()
                .into_iter()
                .filter(|record| {
                    !d.left(&record.group_id) && !self.collided_now(&**d, &record.group_id)
                })
                .collect();
            drop(d);
            owed
        };
        let mut out = Vec::with_capacity(owed.len());
        for record in owed {
            // A drive refused now leaves the rest owed to the next call.
            let Ok(d) = self.host.drive().await else {
                break;
            };
            let result = self.reinvite_one(d, &record, lookup, now_ms).await;
            out.push(Reinvite {
                group_id: record.group_id,
                result,
            });
        }
        Ok(out)
    }

    async fn reinvite_one(
        &self,
        mut d: Drive<'_>,
        record: &OwnCommitIntent,
        lookup: &dyn ReinviteLookup,
        now_ms: u64,
    ) -> ReinviteResult {
        let group = &record.group_id;
        let SendIntent::Invite {
            key_packages: spent,
            ..
        } = &record.intent
        else {
            return ReinviteResult::Ended;
        };
        if record
            .reinvite
            .as_ref()
            .is_some_and(|retry| retry.next_attempt_at_ms > now_ms)
        {
            return ReinviteResult::NotDue;
        }
        let mut pass = Pass::default();
        self.begin(&mut d, &mut pass);
        if !d
            .local(Some(group), |rt| rt.ensure_group_hydrated(group))
            .unwrap_or(false)
        {
            return ReinviteResult::Unsettled;
        }
        // `None`: the circle ends the invite, MDK's own reading.
        let roster = match d.group_record(group) {
            Ok(record) if !record.is_terminal() => Some(record.members),
            Ok(_) => None,
            Err(error)
                if matches!(
                    error.as_engine_error(),
                    Some(EngineError::Storage(StorageError::NotFound))
                ) =>
            {
                None
            }
            Err(_) => return ReinviteResult::Unsettled,
        };
        if roster.is_some()
            && (!matches!(d.epoch_state(group), Some(EpochState::Stable { .. }))
                || d.has_pending_convergence_inputs(group).unwrap_or(true))
        {
            return ReinviteResult::Unsettled;
        }
        match d.local(Some(group), |rt| {
            rt.reserve_reinvite_lookup(&record.commit_id, now_ms)
        }) {
            Ok(true) => {}
            Ok(false)
                if d.local(None, |rt| rt.reinvite_recovery_records())
                    .is_ok_and(|owed| {
                        owed.iter().any(|owed| {
                            owed.commit_id == record.commit_id
                                && owed.reinvite.as_ref().is_some_and(|retry| retry.abandoned)
                        })
                    }) =>
            {
                return ReinviteResult::GaveUp;
            }
            Ok(false) => return ReinviteResult::NotDue,
            Err(_) => return ReinviteResult::Unmade,
        }
        let Some(invitees) = lost_invitees(spent, roster.as_deref()) else {
            return ReinviteResult::Unmade;
        };
        // A circle that ends it names nobody: MDK ends it on no key packages.
        // MDK refuses a package of another account or one the lost invite
        // spent ([`ReinviteResult::KeyPackageMissing`]).
        let mut packages = Vec::with_capacity(invitees.len());
        if !invitees.is_empty() {
            let Ok(admit) = d.invite_key_package_requirements(group) else {
                return ReinviteResult::Unmade;
            };
            let admit = KeyPackageAdmissionRule(admit);
            // No hold while the relays are asked.
            drop(d);
            let mut routes = Vec::with_capacity(invitees.len());
            for invitee in &invitees {
                let Some((package, inbox)) = lookup.member(invitee, &admit).await else {
                    return ReinviteResult::KeyPackageMissing;
                };
                if inbox.is_empty() {
                    return ReinviteResult::NoInbox;
                }
                let Ok(member) = hex::decode(invitee) else {
                    return ReinviteResult::Unmade;
                };
                routes.push((MemberId::new(member), inbox));
                packages.push(package);
            }
            let Ok(held) = self.host.drive().await else {
                return ReinviteResult::Unmade;
            };
            d = held;
            self.begin(&mut d, &mut pass);
            if !self.withdraw_unwanted_welcomes(&mut d) {
                return ReinviteResult::Unmade;
            }
            for (member, inbox) in routes {
                self.host.routing().set_inbox(member, inbox);
            }
        }
        self.reissue(&mut d, record, packages, &invitees, &mut pass)
            .await
    }

    /// MDK queues the invite again with `packages`, and the circle's advance
    /// stages it; what became of it is read after.
    async fn reissue(
        &self,
        d: &mut Drive<'_>,
        record: &OwnCommitIntent,
        packages: Vec<KeyPackage>,
        invitees: &[String],
        pass: &mut Pass,
    ) -> ReinviteResult {
        let group = &record.group_id;
        let reissued = d.local(Some(group), |rt| {
            rt.reissue_invite_with_key_packages(&record.commit_id, packages)
        });
        match reissued {
            Ok(Some(report)) => match report.outcome {
                SupersededIntentOutcome::Reissued | SupersededIntentOutcome::Conflict => {}
                SupersededIntentOutcome::Abandoned => return ReinviteResult::GaveUp,
                SupersededIntentOutcome::AlreadySatisfied
                | SupersededIntentOutcome::ReinviteRequired
                | SupersededIntentOutcome::NotMember => return ReinviteResult::Ended,
            },
            Ok(None) => return ReinviteResult::Ended,
            Err(error) if matches!(error.as_engine_error(), EngineError::InvalidWelcome) => {
                return ReinviteResult::KeyPackageMissing;
            }
            Err(_) => return ReinviteResult::Unmade,
        }
        self.advance(d, group, pass).await;
        let queued = d
            .local(Some(group), |rt| rt.has_queued_outbound_intents(group))
            .unwrap_or(true);
        let made = !matches!(d.pending_commit(group), Ok(None))
            || d.members(group).is_ok_and(|members| {
                invitees.iter().all(|invitee| {
                    members
                        .iter()
                        .any(|member| hex::encode(member.id.as_slice()) == *invitee)
                })
            });
        if queued {
            ReinviteResult::Queued
        } else if made {
            ReinviteResult::Reissued
        } else {
            ReinviteResult::Ended
        }
    }

    // ── Polling ──────────────────────────────────────────────────────────────

    /// One polled event, for a receive plane that polls, in a hold of its
    /// own through `gate`: taken in, then each circle it leaves owing an advance
    /// advanced once, everything folded.
    ///
    /// What the advances leave owing — a convergence pass still collecting,
    /// an eviction falling due — is owed to the next plane that drains
    /// ([`ReceiveState::owe_advance`]) and its wait is
    /// [`PollOutcome::retry_after_ms`]: no wait is made with the hold held.
    /// The verdict is read after the hold is dropped, by the function the
    /// catch-up sweep classifies the same answer with: the advances may have
    /// carried the circle past what MDK had only buffered.
    ///
    /// # Errors
    ///
    /// [`CircleError::EngineHeld`] when no hold can be taken, and the
    /// ingest's error when nothing had been folded; after that it is
    /// [`PollOutcome::errored`], and the event is held.
    pub async fn ingest_for_poll(
        &self,
        gate: impl Into<HoldGate> + Send,
        event: &VerifiedEvent,
    ) -> Result<PollOutcome, CircleError> {
        let (outcome, _answer) = self.poll_one(gate, event, || ()).await?;
        Ok(outcome)
    }

    /// [`Self::ingest_for_poll`], with the engine's answer or the screen's
    /// beside what came of it; `None` when the ingest erred. `taken_in` is
    /// called between the ingest and the advances.
    ///
    /// # Errors
    ///
    /// As [`Self::ingest_for_poll`].
    pub(crate) async fn poll_one(
        &self,
        gate: impl Into<HoldGate> + Send,
        event: &VerifiedEvent,
        taken_in: impl FnOnce() + Send,
    ) -> Result<(PollOutcome, Option<ScreenedIngest>), CircleError> {
        let gate = gate.into();
        let mut pass = Pass::default();
        let (mut rx, owed) = plane_hold(self.host, self.state, gate)
            .await
            .map_err(|Held| CircleError::EngineHeld)?;
        pass.replayed
            .extend(self.circles.persist(&mut rx, &owed.events));
        let outcome = |verdict, pass: Pass, retry_after_ms, clock| PollOutcome {
            verdict,
            replayed: pass.replayed,
            retry_after_ms,
            errored: pass.errored,
            clock_rejected: clock,
        };
        let observe = gate.is_full();
        let screened = ingest(
            &mut rx,
            self.host,
            self.state,
            event,
            TransportDeliveryPlane::Group,
            observe,
        )
        .await;
        let ingested = match screened {
            Ok(ScreenedIngest::Ingested(ingested)) => ingested,
            Ok(rejected @ ScreenedIngest::RejectedBeforeAuth(_)) => {
                let clock = self.host.gate().take_tally().clock;
                let refused = outcome(ReceiveOnlyOutcome::NoEvidence, pass, None, clock);
                return Ok((refused, Some(rejected)));
            }
            Err(error) if pass.replayed.is_empty() => return Err(CircleError::from(error)),
            Err(_) => {
                pass.errored = true;
                let clock = self.host.gate().take_tally().clock;
                let held = outcome(ReceiveOnlyOutcome::Deferred, pass, None, clock);
                return Ok((held, None));
            }
        };
        // `ingest` folded the receive side.
        self.fold_sent(&mut rx, &ingested.effects, &mut pass);
        taken_in();
        let advanced = groups_owing_service(&ingested);
        let mut owing = Vec::new();
        let budget = std::time::Duration::from_millis(ROW_BUDGET_MS);
        for group in &advanced {
            match self.state.advance(&mut rx, self.host, group, budget).await {
                Ok(Ok(effects)) => {
                    self.fold_sent(&mut rx, &effects, &mut pass);
                    for owes in groups_owing_advance(&effects) {
                        if !owing.contains(&owes) {
                            owing.push(owes);
                        }
                    }
                }
                Ok(Err(_)) => pass.errored = true,
                // A circle owing an unsent removal is advanced by nothing else.
                Err(_) => {}
            }
        }
        let (next, wait) = next_receive_retick(&mut rx, self.host, &advanced, owing);
        let retry_after_ms = advanced
            .iter()
            .filter_map(|group| Self::retry_after_ms(&mut rx, group))
            .chain((!next.is_empty()).then(|| u64::try_from(wait.as_millis()).unwrap_or(u64::MAX)))
            .min();
        owe_unfinished(&mut rx, self.state, next, &advanced);
        let clock = self.host.gate().take_tally().clock;
        drop(rx);
        let verdict = cursor_verdict(
            self.host,
            &ingested.outcome,
            ingested.left_object_unpersisted,
        )
        .await;
        Ok((
            outcome(verdict, pass, retry_after_ms, clock),
            Some(ScreenedIngest::Ingested(ingested)),
        ))
    }

    // ── Locations ────────────────────────────────────────────────────────────

    /// Seals `payload` for the circle and sends it once to each of its
    /// relays, in the hold `rx`, of either mode.
    ///
    /// The circle is advanced first, so that a relay's due acknowledgement
    /// applies a pending commit and the location is sealed at the epoch it
    /// leaves. Then, when anything holds the circle ([`Self::send_held`]),
    /// or that advance moved the circle's routing, nothing is sealed and
    /// nothing is kept. Otherwise the location is
    /// pinned to the circle's epoch, so MDK refuses rather than queues it
    /// when the circle cannot take it now; its record is deleted when the
    /// send returns, so nothing sends it again (tracker T-APP-TRANSPORT).
    ///
    /// Sends ended since `sends_epoch` was read
    /// ([`SendsLatch::end`](super::runtime_transport::SendsLatch::end)) stop
    /// it twice: before it is encrypted, whatever else holds the circle, and
    /// before each relay is written to. That the advance sends nothing either
    /// is the hold's: its caller takes it for the same token.
    /// It is [`LocationSeal::Stopped`] only when no relay was: what a relay
    /// may hold is told as the send it was.
    ///
    /// # Errors
    ///
    /// [`CircleError::NotFound`] for a circle with no routing component, and
    /// MDK's refusal of the send by its kind. A hold is not an error: see
    /// [`LocationSeal::Deferred`].
    pub async fn seal_location(
        &self,
        rx: &mut Receive<'_>,
        group: &GroupId,
        payload: Vec<u8>,
        sends_epoch: u64,
    ) -> Result<SealOutcome, CircleError> {
        let mut pass = Pass::default();
        self.begin(rx, &mut pass);
        let routing = |rx: &Receive<'_>| {
            rx.app_component(group, NOSTR_ROUTING_COMPONENT_ID)
                .ok()
                .flatten()
                .and_then(|raw| decode_nostr_routing_v1(&raw).ok())
        };
        let Some(before_advance) = routing(rx) else {
            return Err(CircleError::NotFound(
                "Circle not found: <redacted>".to_owned(),
            ));
        };
        let circle = before_advance.nostr_group_id;
        self.advance(rx, group, &mut pass).await;
        // What an earlier session left kept: no batch need name the circle
        // first, and what holds the sends is read from what this leaves.
        settle_asked(rx, self.host, group);
        let before = self.host.gate().take_tally();
        let outcome = |seal, pass: Pass, rx: &mut Receive<'_>, clock| SealOutcome {
            seal,
            replayed: pass.replayed,
            retry_after_ms: Self::retry_after_ms(rx, group),
            errored: pass.errored,
            clock_rejected: clock,
        };
        if self.host.gate().ended_since(sends_epoch) {
            return Ok(outcome(LocationSeal::Stopped, pass, rx, before.clock));
        }
        // A move whose note could not be written left its route behind.
        reroute(
            &**rx,
            self.host,
            &self.circles.routing_claims().unwrap_or_default(),
            group,
        );
        let mut held = self.held_before_seal(rx, group);
        // The caller entered the relays it read in the contamination ledger
        // before this call: ones the advance brought wait for the next.
        if held == SendHeld::Nothing && routing(rx).as_ref() != Some(&before_advance) {
            held = SendHeld::StoredInput;
        }
        if held != SendHeld::Nothing {
            return Ok(outcome(
                LocationSeal::Deferred(held),
                pass,
                rx,
                before.clock,
            ));
        }
        let sent = send_location_read(rx, self.host, circle, group, payload, sends_epoch).await;
        let (effects, event) = match sent {
            Ok((Ok(effects), event)) => (effects, event),
            Ok((Err(error), _)) if epoch_unsettled(&error) => {
                let seal = LocationSeal::Deferred(SendHeld::StoredInput);
                return Ok(outcome(seal, pass, rx, before.clock));
            }
            Ok((Err(error), _)) => return Err(refusal(&error)),
            Err(held) => {
                let held = match held {
                    LocationHeld::RemovalUnmade => SendHeld::RemovalUnmade,
                    LocationHeld::Sealing(SealHeld::RemovalUnsent) => SendHeld::StagedWithoutRecord,
                    LocationHeld::Sealing(SealHeld::StoredInput) => SendHeld::StoredInput,
                };
                return Ok(outcome(
                    LocationSeal::Deferred(held),
                    pass,
                    rx,
                    before.clock,
                ));
            }
        };
        pass.location_accepted = false;
        self.fold(rx, &effects, &mut pass);
        let tally = self.host.gate().take_tally();
        let written = tally.accepted || tally.refused || tally.unanswered;
        if !written && self.host.gate().ended_since(sends_epoch) {
            return Ok(outcome(LocationSeal::Stopped, pass, rx, before.clock));
        }
        let publish = if pass.location_accepted {
            LocationPublish::Accepted
        } else if let Some(complaint) = tally.clock {
            LocationPublish::Clock(complaint)
        } else if tally.expired {
            LocationPublish::Expired
        } else if tally.refused && !tally.unanswered && !tally.not_sent {
            LocationPublish::Refused
        } else {
            LocationPublish::Unreachable
        };
        let seal = LocationSeal::Sealed {
            event: event.map(Box::new),
            nostr_group_id: circle,
            publish,
        };
        Ok(outcome(seal, pass, rx, tally.clock.or(before.clock)))
    }
}

/// [`admin_policy`], for the bridge's own tests of what it hands MDK.
#[cfg(test)]
pub(crate) fn admin_policy_payload_for_test(admins: &[[u8; 32]]) -> Option<Vec<u8>> {
    admin_policy(admins)
}

/// Queues a change of `group`'s admin policy to `payload` in MDK's own
/// outbound queue, as MDK queues a change it cannot make yet.
#[cfg(test)]
pub(crate) async fn queue_admin_policy_intent_for_test(
    host: &SessionHost,
    group: &GroupId,
    payload: Vec<u8>,
) -> cgka_traits::storage::StorageResult<()> {
    use cgka_traits::storage::{OutboundIntentStorage, QueuedOutboundIntent};
    use rand::RngCore;

    // Written under the session's lock, as every store write is.
    let _held = host.reading().await.expect("a runtime");
    let mut id = vec![0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut id);
    host.store()
        .put_queued_outbound_intent(&QueuedOutboundIntent {
            id: cgka_traits::types::MessageId::new(id),
            group_id: group.clone(),
            intent: SendIntent::UpdateAppComponents {
                group_id: group.clone(),
                updates: vec![AppComponentData {
                    component_id: GROUP_ADMIN_POLICY_COMPONENT_ID,
                    data: payload,
                }],
            },
            created_at_ms: 0,
            reissue_attempts: 0,
        })
}

/// The admin-policy payload of every change MDK holds queued for `group`.
#[cfg(test)]
pub(crate) fn queued_admin_policy_payloads_for_test(
    host: &SessionHost,
    group: &GroupId,
) -> cgka_traits::storage::StorageResult<Vec<Vec<u8>>> {
    use cgka_traits::storage::OutboundIntentStorage;

    Ok(host
        .store()
        .list_queued_outbound_intents(group)?
        .into_iter()
        .filter_map(|queued| match queued.intent {
            SendIntent::UpdateAppComponents { updates, .. } => Some(updates),
            _ => None,
        })
        .flatten()
        .filter(|update| update.component_id == GROUP_ADMIN_POLICY_COMPONENT_ID)
        .map(|update| update.data)
        .collect())
}

#[cfg(test)]
pub mod tests {
    use std::sync::{Arc, Mutex};

    use cgka_traits::app_event::{MarmotAppEvent, MARMOT_APP_EVENT_KIND_CHAT};
    use cgka_traits::message::MessageState;
    use cgka_traits::storage::{
        GroupStorage, MaintenanceStorage, MessageStorage, OutboundFanoutStorage,
    };
    use cgka_traits::{EventSizeClass, OversizedArtifact, SystemWallClock};
    use nostr::event::FinalizeEvent;
    use nostr::prelude::{EventId, Kind};

    use super::*;
    use crate::nostr::mls::host_tests::{
        a_circle_bob_joined, a_peer_commit, circle_request, found, found_at, kill_in, takes_in,
        Beside, Clocks, HandUptime, KillAfterIntent, Moved, Party, UnreadTargets, CIRCLE,
    };
    use crate::nostr::mls::storage::{
        corrupt_group_record_for_test, set_engine_write_fault_for_test,
        set_new_stored_message_fault_naming_for_test, set_stored_message_write_fault_for_test,
        set_table_read_fault_for_test, EngineWrite, StorageConfig,
    };
    use crate::nostr::mls::types::{EpochId, MessageId, ProtocolProfile};
    use crate::nostr::mls::{
        accept_welcome, acknowledge_change_notice, change_notice, unmade_removal_members, Unnoted,
        DEFERRED_PEEL_DRAIN_BUDGET,
    };
    use crate::relay::runtime_transport::BackgroundSends;
    use crate::relay::scripted_relay::{ScriptedRelay, Verdict};

    /// Haven's rows for one circle, kept in memory.
    struct Rows {
        leave: Mutex<Option<u64>>,
        ended: Mutex<usize>,
        /// What the rows hold of routing ids; `None` reads as unread.
        claims: Mutex<Option<Vec<RoutingClaim>>>,
        /// The circles a row names; `None`, every circle.
        named: Mutex<Option<Vec<GroupId>>>,
    }

    impl Rows {
        /// Rows that name no circle until [`Self::name`] is called for it.
        fn naming_none() -> Self {
            Self {
                named: Mutex::new(Some(Vec::new())),
                ..Self::default()
            }
        }

        /// Writes `group`'s row.
        fn name(&self, group: &GroupId) {
            if let Some(named) = self.named.lock().expect("rows").as_mut() {
                named.push(group.clone());
            }
        }

        /// The rows now hold `claims`, each a routing id and its circle;
        /// `None`, they cannot be read.
        fn claim(&self, claims: Option<&[([u8; 32], &GroupId)]>) {
            *self.claims.lock().expect("rows") = claims.map(|claims| {
                claims
                    .iter()
                    .map(|(routing_id, group_id)| RoutingClaim {
                        group_id: (*group_id).clone(),
                        routing_id: *routing_id,
                    })
                    .collect()
            });
        }
    }

    impl Default for Rows {
        fn default() -> Self {
            Self {
                leave: Mutex::default(),
                ended: Mutex::default(),
                claims: Mutex::new(Some(Vec::new())),
                named: Mutex::new(None),
            }
        }
    }

    impl CircleRows for Rows {
        fn persist(
            &self,
            _rx: &mut Receive<'_>,
            _events: &[GroupEvent],
        ) -> Vec<LocationMessageResult> {
            Vec::new()
        }

        fn leave_asked_at(&self, _group: &GroupId) -> Result<Option<u64>, RowsUnread> {
            Ok(*self.leave.lock().expect("rows"))
        }

        fn mark_leave(
            &self,
            _group: &GroupId,
            at_ms: u64,
            _successor: Option<[u8; 32]>,
        ) -> Result<(), RowsUnread> {
            self.leave.lock().expect("rows").get_or_insert(at_ms);
            Ok(())
        }

        fn end_leave(&self, _group: &GroupId) -> Result<(), RowsUnread> {
            *self.leave.lock().expect("rows") = None;
            *self.ended.lock().expect("rows") += 1;
            Ok(())
        }

        fn routing_claims(&self) -> Result<Vec<RoutingClaim>, RowsUnread> {
            self.claims.lock().expect("rows").clone().ok_or(RowsUnread)
        }

        fn names(&self, group: &GroupId) -> Result<bool, RowsUnread> {
            self.routing_claims()?;
            Ok(self
                .named
                .lock()
                .expect("rows")
                .as_ref()
                .is_none_or(|named| named.contains(group)))
        }
    }

    fn a_state() -> ReceiveState {
        ReceiveState::new(
            Arc::new(SystemWallClock),
            Arc::new(marmot_session::SystemMonotonicClock::default()),
        )
    }

    fn publishing<'a>(party: &'a Party, state: &'a ReceiveState, rows: &'a Rows) -> Publishing<'a> {
        Publishing {
            host: &party.host,
            state,
            circles: rows,
        }
    }

    fn endpoints(relays: &[&ScriptedRelay]) -> Vec<TransportEndpoint> {
        relays
            .iter()
            .map(|relay| TransportEndpoint(relay.url().to_owned()))
            .collect()
    }

    /// The `KeyPackage` `party` published, its inbox on `relay`, named by
    /// its event. Published to a relay of its own, so the inbox holds only
    /// what is sent to it.
    async fn key_package(party: &Party, relay: &ScriptedRelay) -> KeyPackage {
        let published_to = ScriptedRelay::start();
        party
            .host
            .routing()
            .set_own(endpoints(&[relay]), endpoints(&[&published_to]));
        let mut drive = party.host.drive().await.expect("a hold");
        let _pass = crate::nostr::mls::ready_to_publish(&drive);
        let minted = drive
            .publish_fresh_key_package()
            .await
            .unwrap_or_else(|_| panic!("a KeyPackage is minted"));
        let published_in = drive
            .key_package_maintenance_status()
            .ok()
            .flatten()
            .and_then(|status| status.authored_event_id)
            .expect("the event the KeyPackage was published in");
        drop(drive);
        KeyPackage::with_source_event_id(minted.bytes, published_in)
            .with_protocol_profile(ProtocolProfile::Current)
    }

    /// Alice's circle on `relay` with Bob in it from its founding, his
    /// Welcome sent to `inbox`.
    async fn with_bob(
        alice: &Party,
        bob: &Party,
        relay: &ScriptedRelay,
        inbox: &ScriptedRelay,
    ) -> GroupId {
        let invited = key_package(bob, inbox).await;
        alice
            .host
            .routing()
            .set_inbox(bob.id(), endpoints(&[inbox]));
        found(alice, &[relay], vec![invited]).await
    }

    fn a_fix(sender: &Party) -> Vec<u8> {
        a_fix_reading(sender, "a fix")
    }

    fn a_fix_reading(sender: &Party, content: &str) -> Vec<u8> {
        MarmotAppEvent::new(
            sender.hex(),
            sender.host.clocks().0.now().0,
            MARMOT_APP_EVENT_KIND_CHAT,
            vec![],
            content.to_owned(),
        )
        .encode()
        .expect("a payload")
    }

    fn listed(rx: &Receive<'_>, group: &GroupId, member: &MemberId) -> bool {
        rx.members(group)
            .unwrap_or_else(|_| panic!("the roster is read"))
            .iter()
            .any(|listed| listed.id == *member)
    }

    fn epoch(rx: &Receive<'_>, group: &GroupId) -> u64 {
        rx.group_record(group)
            .unwrap_or_else(|_| panic!("the record is read"))
            .epoch
            .0
    }

    /// A drive that may make no change: a background hold not permitted to.
    async fn finish_only(party: &Party) -> Drive<'_> {
        party
            .host
            .drive_background(BackgroundSends {
                permitted: false,
                window: None,
                epoch: party.latch.epoch(),
            })
            .await
            .unwrap_or_else(|_| panic!("a hold"))
    }

    fn sealed(
        outcome: SealOutcome,
    ) -> (
        Option<Box<nostr::prelude::Event>>,
        [u8; 32],
        LocationPublish,
    ) {
        match outcome.seal {
            LocationSeal::Sealed {
                event,
                nostr_group_id,
                publish,
            } => (event, nostr_group_id, publish),
            LocationSeal::Deferred(held) => panic!("held by {held:?}"),
            LocationSeal::Stopped => panic!("nobody ended the sends"),
        }
    }

    fn deferred(outcome: &SealOutcome) -> Option<SendHeld> {
        match outcome.seal {
            LocationSeal::Deferred(held) => Some(held),
            LocationSeal::Sealed { .. } | LocationSeal::Stopped => None,
        }
    }

    /// What the app's own entry makes of a fix of `party`'s, over rows that
    /// claim nothing.
    pub(crate) async fn seal_a_fix(
        party: &Party,
        rx: &mut Receive<'_>,
        group: &GroupId,
    ) -> LocationSeal {
        let (state, rows) = (a_state(), Rows::default());
        publishing(party, &state, &rows)
            .seal_location(rx, group, a_fix(party), 0)
            .await
            .unwrap_or_else(|_| panic!("the seal is asked"))
            .seal
    }

    // ── The order of causes ──────────────────────────────────────────────────

    fn nothing_holds() -> RecoveryFacts {
        RecoveryFacts {
            disbanded: false,
            reinitialized: false,
            removed: false,
            unrecoverable: false,
            quarantined: false,
            stalled: false,
            relays_require_auth: false,
            held: SendHeld::Nothing,
        }
    }

    /// Both facts' causes at once.
    fn merged(a: RecoveryFacts, b: RecoveryFacts) -> RecoveryFacts {
        RecoveryFacts {
            disbanded: a.disbanded || b.disbanded,
            reinitialized: a.reinitialized || b.reinitialized,
            removed: a.removed || b.removed,
            unrecoverable: a.unrecoverable || b.unrecoverable,
            quarantined: a.quarantined || b.quarantined,
            stalled: a.stalled || b.stalled,
            relays_require_auth: a.relays_require_auth || b.relays_require_auth,
            held: if a.held == SendHeld::Nothing {
                b.held
            } else {
                a.held
            },
        }
    }

    /// A pass can fold another circle's notes; what it says it told is of the
    /// circle asked about alone, and by the note asked about alone.
    #[test]
    fn a_pass_told_only_the_circle_its_note_names() {
        let (one, other) = (GroupId::new(vec![1; 32]), GroupId::new(vec![2; 32]));
        let pass = Pass {
            invites_told: vec![(one.clone(), ChangeNote::ReinviteOwed)],
            ..Pass::default()
        };
        assert!(pass.told(&one, ChangeNote::ReinviteOwed));
        assert!(!pass.told(&other, ChangeNote::ReinviteOwed));
        assert!(!pass.told(&one, ChangeNote::WelcomeTooLarge));
    }

    #[test]
    fn each_cause_alone_is_the_one_named() {
        let base = nothing_holds();
        assert_eq!(worst_recovery(base), None);
        // Each fact, alone, is the cause it names.
        let alone = [
            (
                RecoveryFacts {
                    disbanded: true,
                    ..base
                },
                RecoveryCause::Disbanded,
            ),
            (
                RecoveryFacts {
                    reinitialized: true,
                    ..base
                },
                RecoveryCause::Reinitialized,
            ),
            (
                RecoveryFacts {
                    removed: true,
                    ..base
                },
                RecoveryCause::Removed,
            ),
            (
                RecoveryFacts {
                    unrecoverable: true,
                    ..base
                },
                RecoveryCause::Unrecoverable,
            ),
            (
                RecoveryFacts {
                    quarantined: true,
                    ..base
                },
                RecoveryCause::Quarantined,
            ),
            (
                RecoveryFacts {
                    stalled: true,
                    ..base
                },
                RecoveryCause::Stalled,
            ),
            (
                RecoveryFacts {
                    relays_require_auth: true,
                    ..base
                },
                RecoveryCause::RelaysRequireAuth,
            ),
        ];
        for (facts, cause) in alone {
            assert_eq!(worst_recovery(facts), Some(cause));
        }
        let held = [
            (SendHeld::Disbanded, Some(RecoveryCause::Disbanded)),
            (
                SendHeld::RoutingCollision,
                Some(RecoveryCause::RoutingCollision),
            ),
            (SendHeld::Leaving, Some(RecoveryCause::Leaving)),
            (SendHeld::RemovalUnmade, Some(RecoveryCause::RemovalUnmade)),
            (SendHeld::DepartureDue, Some(RecoveryCause::DepartureDue)),
            (
                SendHeld::AwaitsForeground,
                Some(RecoveryCause::AwaitsForeground),
            ),
            (
                SendHeld::AwaitingRelays,
                Some(RecoveryCause::AwaitingRelays),
            ),
            (SendHeld::Acknowledged, Some(RecoveryCause::Acknowledged)),
            (
                SendHeld::StagedWithoutRecord,
                Some(RecoveryCause::StagedWithoutRecord),
            ),
            (SendHeld::StoredInput, Some(RecoveryCause::StoredInput)),
            (SendHeld::Nothing, None),
        ];
        for (held, cause) in held {
            assert_eq!(worst_recovery(RecoveryFacts { held, ..base }), cause);
        }
    }

    #[test]
    fn circle_recovery_names_the_worst_cause_first() {
        let base = nothing_holds();
        // Worst first, each over everything after it.
        let ladder = [
            RecoveryFacts {
                disbanded: true,
                ..base
            },
            RecoveryFacts {
                reinitialized: true,
                ..base
            },
            RecoveryFacts {
                held: SendHeld::Disbanded,
                ..base
            },
            RecoveryFacts {
                removed: true,
                ..base
            },
            RecoveryFacts {
                unrecoverable: true,
                ..base
            },
            RecoveryFacts {
                quarantined: true,
                ..base
            },
            RecoveryFacts {
                held: SendHeld::RoutingCollision,
                ..base
            },
            RecoveryFacts {
                held: SendHeld::Leaving,
                ..base
            },
            RecoveryFacts {
                stalled: true,
                ..base
            },
            RecoveryFacts {
                relays_require_auth: true,
                ..base
            },
            RecoveryFacts {
                held: SendHeld::RemovalUnmade,
                ..base
            },
        ];
        for (at, worse) in ladder.iter().enumerate() {
            for better in &ladder[at + 1..] {
                // A held cause cannot sit beside another held cause.
                if worse.held != SendHeld::Nothing && better.held != SendHeld::Nothing {
                    continue;
                }
                // A removal this device asked for is its leave.
                if (better.removed && worse.held == SendHeld::Leaving)
                    || (worse.removed && better.held == SendHeld::Leaving)
                {
                    continue;
                }
                assert_eq!(
                    worst_recovery(merged(*worse, *better)),
                    worst_recovery(*worse),
                    "cause {at} was outranked"
                );
            }
        }
        // A removal this device asked for is its leave.
        assert_eq!(
            worst_recovery(RecoveryFacts {
                removed: true,
                held: SendHeld::Leaving,
                ..base
            }),
            Some(RecoveryCause::Leaving)
        );
        // Relays that want authentication outrank every hold a retry ends.
        for held in [
            SendHeld::RemovalUnmade,
            SendHeld::DepartureDue,
            SendHeld::AwaitsForeground,
            SendHeld::AwaitingRelays,
            SendHeld::Acknowledged,
            SendHeld::StagedWithoutRecord,
            SendHeld::StoredInput,
        ] {
            assert_eq!(
                worst_recovery(RecoveryFacts {
                    relays_require_auth: true,
                    held,
                    ..base
                }),
                Some(RecoveryCause::RelaysRequireAuth)
            );
        }
    }

    #[test]
    fn an_outcomes_debug_redacts_everything_but_where_the_change_stands() {
        let keys = nostr::prelude::Keys::generate();
        let event = nostr::prelude::EventBuilder::new(Kind::from(445_u16), "x")
            .finalize(&keys)
            .expect("an event");
        let id_hex = event.id.to_hex();
        let routing = [0xab_u8; 32];
        let seal = SealOutcome {
            seal: LocationSeal::Sealed {
                event: Some(Box::new(event)),
                nostr_group_id: routing,
                publish: LocationPublish::Accepted,
            },
            replayed: Vec::new(),
            retry_after_ms: Some(31_337),
            errored: false,
            clock_rejected: None,
        };
        let evolution = EvolutionOutcome {
            status: EvolutionStatus::Unresolved,
            welcomes_sent: 7,
            welcomes_total: 9,
            reinvite_owed: false,
            welcome_too_large: false,
            replayed: Vec::new(),
            retry_after_ms: Some(31_337),
            clock_rejected: None,
        };
        let rendered = format!("{seal:?} {evolution:?}");
        for planted in [id_hex.as_str(), &hex::encode(routing), "31337", "7", "9"] {
            assert!(!rendered.contains(planted), "{planted} was rendered");
        }
        assert!(rendered.contains("Accepted") && rendered.contains("Unresolved"));
    }

    #[test]
    fn mdks_refusals_are_told_by_their_kind_and_carry_nothing_of_mdks() {
        let group = GroupId::new(vec![0xcd; 32]);
        let engine = |error| AccountError::Session(SessionError::Engine(error));
        assert!(matches!(
            refusal(&engine(EngineError::AdminDepletion {
                group_id: group.clone()
            })),
            CircleError::AdminSelfDemoteRequired
        ));
        assert!(matches!(
            refusal(&AccountError::Engine(EngineError::AdminCannotSelfRemove {
                group_id: group.clone()
            })),
            CircleError::AdminSelfDemoteRequired
        ));
        assert!(matches!(
            refusal(&engine(EngineError::EventTooLarge {
                artifact: OversizedArtifact::Welcome,
                size_class: EventSizeClass::From64To128Kib,
            })),
            CircleError::CircleFull
        ));
        let CircleError::Mls(kind) = refusal(&engine(EngineError::UnknownGroup(group.clone())))
        else {
            panic!("an unknown group is MDK's refusal");
        };
        assert!(!kind.contains("cd"), "the group was carried");
        assert!(epoch_unsettled(&engine(
            EngineError::AppMessageEpochUnsettled {
                expected: EpochId(1)
            }
        )));
        assert!(epoch_unsettled(&AccountError::Engine(
            EngineError::AppMessageEpochMismatch {
                expected: EpochId(1),
                current: EpochId(2)
            }
        )));
        assert!(!epoch_unsettled(&engine(EngineError::AdminDepletion {
            group_id: group
        })));
    }

    #[test]
    fn the_admin_policy_mdk_is_handed_is_its_own_encoding() {
        let (a, b) = ([1_u8; 32], [2_u8; 32]);
        let payload = admin_policy(&[b, a, b]).expect("a payload");
        // 64 takes QUIC's two-byte form.
        let mut expected = vec![0x40, 64];
        expected.extend_from_slice(&a);
        expected.extend_from_slice(&b);
        assert_eq!(
            payload, expected,
            "not ascending, unique and length-prefixed"
        );
        assert_eq!(admin_policy(&[]), None);
    }

    #[tokio::test]
    async fn a_count_is_waited_for_until_its_guard_drops() {
        let flight = InFlight::default();
        flight.drained().await;
        let counted = flight.count();
        assert_eq!(flight.now(), 1);
        let (waited, ()) = tokio::join!(flight.drained(), async move { drop(counted) });
        let () = waited;
        assert_eq!(flight.now(), 0);
    }

    struct SetBack(Mutex<u64>);

    impl FanoutClock for SetBack {
        fn now_ms(&self) -> u64 {
            *self.0.lock().expect("clock")
        }
    }

    #[test]
    fn a_wall_clock_set_back_during_a_burst_does_not_stretch_it() {
        let clock = SetBack(Mutex::new(1_000_000));
        let end = BurstEnd::after(&clock, 30_000);
        assert!(end.on(&clock) <= 1_030_000);
        *clock.0.lock().expect("clock") = 500_000;
        assert!(end.on(&clock) <= 530_000, "the burst outlived its budget");
    }

    // ── Rule 13: what the user's changes stand on ───────────────────────────

    /// A change is confirmed on a relay's acknowledgement and on nothing
    /// less: a relay that may hold it without having said so leaves it
    /// awaiting relays — the circle's locations held — until MDK's resend of
    /// the same bytes is acknowledged.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_change_is_confirmed_only_on_an_acknowledgement() {
        let (moved, uptime) = (Moved::new(), Arc::new(HandUptime::default()));
        let clocks = Clocks {
            uptime: uptime.clone(),
            ..moved.clocks()
        };
        let alice = Party::open_beside(clocks, Beside::default());
        let bob = Party::open();
        let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
        let group = with_bob(&alice, &bob, &relay, &inbox).await;
        let offered: Arc<Mutex<Vec<EventId>>> = Arc::default();
        let seen = Arc::clone(&offered);
        relay.on_publish(move |event| {
            seen.lock().expect("ids").push(event.id);
            Verdict::HangUp
        });
        let (state, rows) = (a_state(), Rows::default());
        let p = publishing(&alice, &state, &rows);

        let mut d = alice.host.drive().await.expect("a hold");
        let before = epoch(&d, &group);
        let outcome = p
            .remove_members(&mut d, &group, vec![bob.id()])
            .await
            .unwrap_or_else(|_| panic!("the removal is asked"));
        assert_eq!(outcome.status, EvolutionStatus::Unresolved);
        assert_eq!(epoch(&d, &group), before, "applied with no acknowledgement");
        assert!(matches!(
            d.epoch_state(&group),
            Some(EpochState::PendingPublish(_))
        ));
        assert_eq!(p.send_held(&mut d, &group), SendHeld::AwaitingRelays);
        let held = p
            .seal_location(&mut d, &group, a_fix(&alice), 0)
            .await
            .unwrap_or_else(|_| panic!("the seal is asked"));
        assert_eq!(deferred(&held), Some(SendHeld::AwaitingRelays));
        drop(d);
        let commit = offered.lock().expect("ids")[0];

        relay.on_publish(|_| Verdict::Keep);
        moved.pass();
        uptime.advance(std::time::Duration::from_mins(1));
        let mut d = alice.host.drive().await.expect("a hold");
        let resumed = p.resume(&mut d).await;
        assert!(!resumed.errored);
        assert_eq!(epoch(&d, &group), before + 1, "the acknowledged removal");
        assert!(!listed(&d, &group, &bob.id()));
        assert_eq!(p.send_held(&mut d, &group), SendHeld::Nothing);
        drop(d);
        assert_eq!(
            relay.published().first().map(|event| event.id),
            Some(commit),
            "not the same bytes"
        );
    }

    /// A change is rolled back only when every relay proved it refused it:
    /// the circle is as it was, and nothing holds it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_change_every_relay_refused_is_rolled_back_and_holds_nothing() {
        let alice = Party::open();
        let (relay, other) = (ScriptedRelay::start(), ScriptedRelay::start());
        let group = found(&alice, &[&relay], vec![]).await;
        relay.refuse(|_| true);
        let (state, rows) = (a_state(), Rows::default());
        let p = publishing(&alice, &state, &rows);

        let mut d = alice.host.drive().await.expect("a hold");
        let before = d
            .app_component(&group, NOSTR_ROUTING_COMPONENT_ID)
            .ok()
            .flatten();
        let outcome = p
            .update_relays(&mut d, &group, vec![other.url().to_owned()])
            .await
            .unwrap_or_else(|_| panic!("the change is asked"));
        assert_eq!(outcome.status, EvolutionStatus::RolledBack);
        assert_eq!(
            d.app_component(&group, NOSTR_ROUTING_COMPONENT_ID)
                .ok()
                .flatten(),
            before
        );
        assert_eq!(p.send_held(&mut d, &group), SendHeld::Nothing);
        let refused = p
            .seal_location(&mut d, &group, a_fix(&alice), 0)
            .await
            .unwrap_or_else(|_| panic!("the seal is asked"));
        assert_eq!(sealed(refused).2, LocationPublish::Refused);
        drop(d);
        assert_eq!(other.offers(), 0);
    }

    /// A relay change keeps the circle's routing id, and is made in full.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_relay_change_keeps_the_routing_id() {
        let alice = Party::open();
        let (relay, other) = (ScriptedRelay::start(), ScriptedRelay::start());
        let group = found(&alice, &[&relay], vec![]).await;
        let (state, rows) = (a_state(), Rows::default());
        let p = publishing(&alice, &state, &rows);

        let mut d = alice.host.drive().await.expect("a hold");
        let outcome = p
            .update_relays(&mut d, &group, vec![other.url().to_owned()])
            .await
            .unwrap_or_else(|_| panic!("the change is asked"));
        assert_eq!(outcome.status, EvolutionStatus::Confirmed);
        let routing = d
            .app_component(&group, NOSTR_ROUTING_COMPONENT_ID)
            .ok()
            .flatten()
            .and_then(|raw| decode_nostr_routing_v1(&raw).ok())
            .expect("the routing component");
        let expected = NostrRoutingV1::new(CIRCLE, vec![other.url().to_owned()]).expect("valid");
        assert_eq!(routing.nostr_group_id, CIRCLE);
        assert_eq!(routing.relays, expected.relays);
        drop(d);
    }

    /// A relay that asks this device to authenticate is refused, never
    /// answered as the identity: a removal it refused is rolled back and
    /// holds the circle as unmade, and the circle reports relays that require
    /// authentication.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_relay_that_asks_for_authentication_is_refused_and_never_answered_as_the_identity() {
        let alice = Party::open();
        let bob = Party::open();
        let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
        let group = with_bob(&alice, &bob, &relay, &inbox).await;
        relay.on_publish(|_| Verdict::Refuse("auth-required: members only".to_owned()));
        relay.accept_auth();
        let (state, rows) = (a_state(), Rows::default());
        let p = publishing(&alice, &state, &rows);

        let mut d = alice.host.drive().await.expect("a hold");
        let outcome = p
            .remove_members(&mut d, &group, vec![bob.id()])
            .await
            .unwrap_or_else(|_| panic!("the removal is asked"));
        assert_eq!(outcome.status, EvolutionStatus::RolledBack);
        assert!(listed(&d, &group, &bob.id()));
        assert_eq!(p.send_held(&mut d, &group), SendHeld::RemovalUnmade);
        let held = p
            .seal_location(&mut d, &group, a_fix(&alice), 0)
            .await
            .unwrap_or_else(|_| panic!("the seal is asked"));
        assert_eq!(deferred(&held), Some(SendHeld::RemovalUnmade));
        assert_eq!(
            p.circle_recovery(&mut d, &group).ok().flatten(),
            Some(RecoveryCause::RelaysRequireAuth)
        );
        drop(d);
        assert_eq!(relay.offers(), 1, "the refused removal was sent again");
        assert!(relay
            .published()
            .iter()
            .all(|event| event.pubkey != alice.keys.public_key()));
    }

    /// Alice's circle on `relay` with Bob and Carol in it from its founding,
    /// their Welcomes sent to `inbox`.
    async fn with_bob_and_carol(
        alice: &Party,
        bob: &Party,
        carol: &Party,
        relay: &ScriptedRelay,
        inbox: &ScriptedRelay,
    ) -> GroupId {
        let invited = vec![
            key_package(bob, inbox).await,
            key_package(carol, inbox).await,
        ];
        for member in [bob.id(), carol.id()] {
            alice.host.routing().set_inbox(member, endpoints(&[inbox]));
        }
        found(alice, &[relay], invited).await
    }

    /// Refuses everything, the identity's resend included: the one refusal
    /// a removal is rolled back on.
    fn refusing(relay: &ScriptedRelay) {
        relay.on_publish(|_| Verdict::Refuse("auth-required: members only".to_owned()));
        relay.accept_auth();
    }

    /// A removal made while another is set aside takes out only whom it
    /// names: the one set aside holds the circle while any member it named
    /// is still listed, and nothing is sealed for the circle meanwhile.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_later_removal_takes_out_only_whom_it_names() {
        for case in 0..2 {
            let (alice, bob, carol) = (Party::open(), Party::open(), Party::open());
            let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
            let group = with_bob_and_carol(&alice, &bob, &carol, &relay, &inbox).await;
            // An unrelated removal, then one of part of the set aside.
            let (set_aside, then, held) = if case == 0 {
                (vec![bob.id()], vec![carol.id()], vec![bob.id()])
            } else {
                (vec![bob.id(), carol.id()], vec![bob.id()], vec![carol.id()])
            };
            let (state, rows) = (a_state(), Rows::default());
            let p = publishing(&alice, &state, &rows);

            let mut d = alice.host.drive().await.expect("a hold");
            refusing(&relay);
            let refused = p
                .remove_members(&mut d, &group, set_aside)
                .await
                .unwrap_or_else(|_| panic!("the removal is asked"));
            assert_eq!(refused.status, EvolutionStatus::RolledBack);
            relay.on_publish(|_| Verdict::Keep);
            let made = p
                .remove_members(&mut d, &group, then.clone())
                .await
                .unwrap_or_else(|_| panic!("the later removal is asked"));
            assert_eq!(made.status, EvolutionStatus::Confirmed);
            assert!(then.iter().all(|member| !listed(&d, &group, member)));
            assert!(held.iter().all(|member| listed(&d, &group, member)));
            assert_eq!(
                unmade_removal_members(&alice.host, &group),
                Some(held),
                "case {case}: the hold is not whom the removal set aside still names"
            );
            assert_eq!(p.send_held(&mut d, &group), SendHeld::RemovalUnmade);
            let sent = relay.published().len();
            let fix = p
                .seal_location(&mut d, &group, a_fix(&alice), 0)
                .await
                .unwrap_or_else(|_| panic!("the seal is asked"));
            assert_eq!(deferred(&fix), Some(SendHeld::RemovalUnmade));
            drop(d);
            assert_eq!(relay.published().len(), sent, "a location was sent");
        }
    }

    /// "Remove again" of whom a removal set aside named: while it awaits its
    /// relays the hold stands, and once a relay acknowledges it the member
    /// is gone and nothing holds the circle.
    #[tokio::test(flavor = "multi_thread")]
    async fn removing_again_ends_the_hold_once_whom_it_named_is_gone() {
        let (moved, uptime) = (Moved::new(), Arc::new(HandUptime::default()));
        let clocks = Clocks {
            uptime: uptime.clone(),
            ..moved.clocks()
        };
        let alice = Party::open_beside(clocks, Beside::default());
        let bob = Party::open();
        let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
        let group = with_bob(&alice, &bob, &relay, &inbox).await;
        let (state, rows) = (a_state(), Rows::default());
        let p = publishing(&alice, &state, &rows);
        let set_aside = || {
            alice
                .host
                .notes()
                .stands(&group, ChangeNote::QueuedRemovalDropped)
        };

        let mut d = alice.host.drive().await.expect("a hold");
        refusing(&relay);
        let refused = p
            .remove_members(&mut d, &group, vec![bob.id()])
            .await
            .unwrap_or_else(|_| panic!("the removal is asked"));
        assert_eq!(refused.status, EvolutionStatus::RolledBack);
        assert_eq!(set_aside(), Some(true));
        relay.on_publish(|_| Verdict::HangUp);
        let again = p
            .remove_members(&mut d, &group, vec![bob.id()])
            .await
            .unwrap_or_else(|_| panic!("the removal is asked again"));
        assert_eq!(again.status, EvolutionStatus::Unresolved);
        assert_eq!(
            set_aside(),
            Some(true),
            "the hold ended before Bob was gone"
        );
        assert_eq!(p.send_held(&mut d, &group), SendHeld::AwaitingRelays);
        drop(d);

        relay.on_publish(|_| Verdict::Keep);
        moved.pass();
        uptime.advance(std::time::Duration::from_mins(1));
        let mut d = alice.host.drive().await.expect("a hold");
        let _ = p.resume(&mut d).await;
        assert!(!listed(&d, &group, &bob.id()), "premise: acknowledged");
        assert_eq!(set_aside(), Some(false));
        assert_eq!(p.send_held(&mut d, &group), SendHeld::Nothing);
        drop(d);
    }

    /// A removal asked again and refused again leaves the circle held as
    /// before.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_removal_refused_again_keeps_its_circle_held() {
        let alice = Party::open();
        let bob = Party::open();
        let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
        let group = with_bob(&alice, &bob, &relay, &inbox).await;
        refusing(&relay);
        let (state, rows) = (a_state(), Rows::default());
        let p = publishing(&alice, &state, &rows);

        let mut d = alice.host.drive().await.expect("a hold");
        for _ in 0..2 {
            let refused = p
                .remove_members(&mut d, &group, vec![bob.id()])
                .await
                .unwrap_or_else(|_| panic!("the removal is asked"));
            assert_eq!(refused.status, EvolutionStatus::RolledBack);
        }
        assert!(listed(&d, &group, &bob.id()));
        assert_eq!(
            alice
                .host
                .notes()
                .stands(&group, ChangeNote::QueuedRemovalDropped),
            Some(true)
        );
        assert_eq!(p.send_held(&mut d, &group), SendHeld::RemovalUnmade);
        drop(d);
    }

    /// A removal not made is settled by the send that finds it, and told after
    /// a commit its relays have yet to take and before input not taken in.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_removal_not_made_is_told_after_a_pending_commit_and_before_unread_input() {
        let (alice, bob, carol) = (Party::open(), Party::open(), Party::open());
        let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
        let group = with_bob_and_carol(&alice, &bob, &carol, &relay, &inbox).await;
        let (state, rows) = (a_state(), Rows::default());
        let p = publishing(&alice, &state, &rows);
        let notes = alice.host.notes();
        let not_made = MessageId::new(vec![7; 32]);
        let seal = |outcome: Result<SealOutcome, CircleError>| {
            deferred(&outcome.unwrap_or_else(|_| panic!("the seal is asked")))
        };

        let mut d = alice.host.drive().await.expect("a hold");
        state.hold_live_replay(&group);
        let unread = p.seal_location(&mut d, &group, a_fix(&alice), 0).await;
        assert_eq!(seal(unread), Some(SendHeld::StoredInput));
        assert!(notes.keep_asked_change(&group, &not_made, &[bob.id()]));
        assert!(notes.keep_dropped_removal(&group, &not_made));
        let unmade = p.seal_location(&mut d, &group, a_fix(&alice), 0).await;
        assert_eq!(seal(unmade), Some(SendHeld::RemovalUnmade));
        let held = notes.removal_targets(&group);
        assert!(held == Some(vec![bob.id()]), "not settled by the send");

        relay.on_publish(|_| Verdict::HangUp);
        let pending = p
            .remove_members(&mut d, &group, vec![carol.id()])
            .await
            .unwrap_or_else(|_| panic!("the removal is asked"));
        assert_eq!(pending.status, EvolutionStatus::Unresolved);
        let awaiting = p.seal_location(&mut d, &group, a_fix(&alice), 0).await;
        assert_eq!(seal(awaiting), Some(SendHeld::AwaitingRelays));
        drop(d);
    }

    // ── What may make a change ───────────────────────────────────────────────

    #[tokio::test(flavor = "multi_thread")]
    async fn a_hold_that_may_not_make_a_change_stages_none() {
        let alice = Party::open();
        let bob = Party::open();
        let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
        let group = with_bob(&alice, &bob, &relay, &inbox).await;
        let offers = relay.offers();
        let (state, rows) = (a_state(), Rows::default());
        let p = publishing(&alice, &state, &rows);

        let mut d = finish_only(&alice).await;
        assert!(matches!(
            p.remove_members(&mut d, &group, vec![bob.id()]).await,
            Err(CircleError::ForegroundOnly)
        ));
        assert!(matches!(
            p.update_relays(&mut d, &group, vec![relay.url().to_owned()])
                .await,
            Err(CircleError::ForegroundOnly)
        ));
        assert!(matches!(
            p.create_circle(
                &mut d,
                crate::nostr::mls::host_tests::circle_request(&endpoints(&[&relay]), vec![]),
                vec![],
                &|_, _| panic!("a relay was recorded for a create that is refused"),
                &|_| panic!("a row was asked for a create that is refused"),
            )
            .await,
            Err(CircleError::ForegroundOnly)
        ));
        assert!(matches!(
            p.leave(&mut d, &group, 1).await,
            Err(CircleError::ForegroundOnly)
        ));
        assert_eq!(
            *rows.leave.lock().expect("rows"),
            None,
            "a leave was marked"
        );
        assert!(d.pending_commit(&group).ok().flatten().is_none());
        drop(d);
        assert_eq!(relay.offers(), offers);
    }

    /// A circle a routing collision holds takes no change but its leave,
    /// whose proposal reaches its own relay by its own route for that call
    /// alone, and a hand-over asked once it is left carries the leave on; a
    /// circle being left takes no change.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_circle_colliding_or_being_left_takes_no_change_but_its_leave() {
        let two = two_circles().await;
        let rows = Rows::default();
        moved_onto(&two, [1; 32], &rows).await;
        let state = a_state();
        let p = publishing(&two.alice, &state, &rows);
        let (sent, own) = (two.relay.published().len(), two.own.offers());

        let mut d = two.alice.host.drive().await.expect("a hold");
        assert!(matches!(
            p.remove_members(&mut d, &two.theirs, vec![two.bob.id()])
                .await,
            Err(CircleError::RoutingCollision)
        ));
        assert!(matches!(
            p.update_relays(&mut d, &two.theirs, vec![two.relay.url().to_owned()])
                .await,
            Err(CircleError::RoutingCollision)
        ));
        assert!(matches!(
            p.admin_handoff(&mut d, &two.theirs, two.alice.keys.public_key().to_bytes())
                .await,
            Err(CircleError::RoutingCollision)
        ));
        let left = p
            .leave(&mut d, &two.theirs, 1)
            .await
            .unwrap_or_else(|_| panic!("the leave is asked"));
        assert_eq!(left.status, LeaveStatus::Proposed);
        assert!(
            routes_of(&two.alice, &two.theirs).is_empty(),
            "a route stands"
        );
        let again = p
            .hand_over_and_leave(&mut d, &two.theirs, two.bob.keys.public_key().to_bytes(), 1)
            .await
            .unwrap_or_else(|_| panic!("the leave carries on"));
        assert_eq!(again.status, LeaveStatus::Proposed);
        assert_eq!(p.send_held(&mut d, &two.theirs), SendHeld::Leaving);
        drop(d);
        assert_eq!(
            two.relay.published().len(),
            sent + 1,
            "not the proposal alone"
        );
        assert_eq!(two.own.offers(), own);

        let (alice, bob) = (Party::open(), Party::open());
        let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
        let group = with_bob(&alice, &bob, &relay, &inbox).await;
        let offers = relay.offers();
        let (state, rows) = (a_state(), Rows::default());
        let p = publishing(&alice, &state, &rows);
        *rows.leave.lock().expect("rows") = Some(1);
        let mut d = alice.host.drive().await.expect("a hold");
        assert!(matches!(
            p.remove_members(&mut d, &group, vec![bob.id()]).await,
            Err(CircleError::LeaveInProgress)
        ));
        assert_eq!(p.send_held(&mut d, &group), SendHeld::Leaving);
        drop(d);
        assert_eq!(relay.offers(), offers);
    }

    /// Whether any route stands on `id`, whosever it is.
    fn routed_on(party: &Party, id: [u8; 32]) -> bool {
        party
            .host
            .routing()
            .group_subscriptions()
            .iter()
            .any(|held| held.transport_group_id == id)
    }

    /// The leave of a collided circle sends nothing of the circle it collides
    /// with: that one's pending commit is neither offered nor resolved, its
    /// location is not sealed, and once the leave ends it is still held.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_collided_circles_leave_sends_nothing_of_the_circle_it_collides_with() {
        let uptime = Arc::new(HandUptime::default());
        let two = two_circles_on(Some(uptime.clone())).await;
        let rows = Rows::default();
        let state = a_state();
        let p = publishing(&two.alice, &state, &rows);
        let spare = ScriptedRelay::start();
        two.own.on_publish(|_| Verdict::HangUp);
        let mut d = two.alice.host.drive().await.expect("a hold");
        let changed = p
            .update_relays(
                &mut d,
                &two.mine,
                vec![two.own.url().to_owned(), spare.url().to_owned()],
            )
            .await
            .unwrap_or_else(|_| panic!("the change is asked"));
        assert_eq!(changed.status, EvolutionStatus::Unresolved, "premise");
        drop(d);
        moved_onto(&two, [1; 32], &rows).await;

        let pending = |d: &mut Drive<'_>| {
            d.pending_commit(&two.mine)
                .ok()
                .flatten()
                .map(|pending| pending.message_id)
        };
        let mut d = two.alice.host.drive().await.expect("a hold");
        let held = pending(&mut d).expect("premise: the other circle's commit is pending");
        let fix = p
            .seal_location(&mut d, &two.mine, a_fix(&two.alice), 0)
            .await
            .unwrap_or_else(|_| panic!("the seal is asked"));
        assert!(
            deferred(&fix).is_some(),
            "premise: its location is deferred"
        );
        // The other circle's record is due again: only a call that worked on
        // that circle would offer it.
        two.moved.pass();
        uptime.advance(std::time::Duration::from_mins(1));
        let offered = (two.own.offers(), spare.offers());
        let sent = two.relay.published().len();
        let left = p
            .leave(&mut d, &two.theirs, 1)
            .await
            .unwrap_or_else(|_| panic!("the leave is asked"));
        assert_eq!(left.status, LeaveStatus::Proposed);
        assert!(
            pending(&mut d) == Some(held.clone()),
            "the other circle's commit was resolved"
        );
        assert!(!routed_on(&two.alice, [1; 32]), "a route stands");
        drop(d);
        assert_eq!(
            (two.own.offers(), spare.offers()),
            offered,
            "the other circle's work was offered"
        );
        assert_eq!(
            two.relay.published().len(),
            sent + 1,
            "not the proposal alone"
        );

        let mut d = two.alice.host.drive().await.expect("a hold");
        let ended = p
            .resume_leave(&mut d, &two.theirs, 1 + LEAVE_BOUND_MS)
            .await
            .unwrap_or_else(|_| panic!("the leave ends"));
        assert_eq!(ended.status, LeaveStatus::Completed);
        drop(d);
        forgotten(&two, &two.theirs).await;
        let mut d = two.alice.host.drive().await.expect("a hold");
        let _ = p.resume(&mut d).await;
        assert!(
            pending(&mut d) == Some(held),
            "the other circle's commit was resolved"
        );
        let fix = p
            .seal_location(&mut d, &two.mine, a_fix(&two.alice), 0)
            .await
            .unwrap_or_else(|_| panic!("the seal is asked"));
        assert!(
            deferred(&fix).is_some(),
            "the other circle's location was sealed"
        );
        drop(d);
        assert!(
            !routed_on(&two.alice, [1; 32]),
            "the other circle is routed"
        );
        assert_eq!(
            two.alice
                .host
                .notes()
                .stands(&two.mine, ChangeNote::RoutingCollision),
            Some(true)
        );
    }

    /// The last admin of a collided circle hands it over and leaves it, each
    /// step — the hand-over, the step-down a drive makes, the proposal —
    /// reaching the circle's own relay only; the hand-over is refused outside
    /// the leave.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_sole_admin_of_a_collided_circle_hands_it_over_and_leaves() {
        let (alice, bob, carol) = (Party::open(), Party::open(), Party::open());
        let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
        let group = with_bob(&alice, &bob, &relay, &inbox).await;
        let (hers, her_inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
        let invited = key_package(&alice, &her_inbox).await;
        carol
            .host
            .routing()
            .set_inbox(alice.id(), endpoints(&[&her_inbox]));
        let newcomer = found_at(&carol, CIRCLE, &[&hers], vec![invited]).await;
        let wrap = VerifiedEvent::from_local(her_inbox.published()[0].clone());
        let mut rx = alice
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        let joined =
            crate::nostr::mls::accept_welcome(&mut rx, &alice.host, &a_state(), &wrap).await;
        drop(rx);
        assert!(joined.is_ok(), "premise: joined");
        let (state, rows) = (a_state(), Rows::default());
        let p = publishing(&alice, &state, &rows);
        let (me, him) = (
            alice.keys.public_key().to_bytes(),
            bob.keys.public_key().to_bytes(),
        );
        let (sent, offered) = (relay.published().len(), hers.offers());

        let mut d = alice.host.drive().await.expect("a hold");
        assert_eq!(p.send_held(&mut d, &group), SendHeld::RoutingCollision);
        assert!(matches!(
            p.admin_handoff(&mut d, &group, him).await,
            Err(CircleError::RoutingCollision)
        ));
        assert!(matches!(
            p.leave(&mut d, &group, 1).await,
            Err(CircleError::AdminSelfDemoteRequired)
        ));
        let left = p
            .hand_over_and_leave(&mut d, &group, him, 1)
            .await
            .unwrap_or_else(|_| panic!("the leave is asked"));
        assert_eq!(left.status, LeaveStatus::Pending, "the hand-over alone");
        assert_eq!(*rows.leave.lock().expect("rows"), Some(1));
        assert_eq!(relay.published().len(), sent + 1, "not the hand-over");
        let mut admins = d.admin_pubkeys(&group).unwrap_or_default();
        admins.sort_unstable();
        let mut both = vec![me, him];
        both.sort_unstable();
        assert_eq!(admins, both, "the hand-over is not confirmed");
        assert!(!routed_on(&alice, CIRCLE), "a route stands");

        // The drive carries the leave on as the leave's own call does.
        let _ = p.resume(&mut d).await;
        assert_eq!(relay.published().len(), sent + 2, "not the step-down");
        assert_eq!(d.admin_pubkeys(&group).unwrap_or_default(), vec![him]);
        let proposed = p
            .resume_leave(&mut d, &group, 3)
            .await
            .unwrap_or_else(|_| panic!("the leave carries on"));
        assert_eq!(proposed.status, LeaveStatus::Proposed);
        assert_eq!(relay.published().len(), sent + 3, "not the proposal");
        assert!(!routed_on(&alice, CIRCLE), "a route stands");
        drop(d);
        // The test rows hold one leave for every circle: the collision is read
        // from its note.
        assert_eq!(
            alice
                .host
                .notes()
                .stands(&newcomer, ChangeNote::RoutingCollision),
            Some(true)
        );
        assert_eq!(
            hers.offers(),
            offered,
            "the other circle's relay was offered"
        );
    }

    /// A collided circle's leave reads pending until a relay takes its
    /// proposal, and while MDK holds no record of it at all; the route it
    /// sent by stands after none of its calls, a failed one included.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_collided_circles_leave_is_pending_until_a_relay_takes_its_proposal() {
        let uptime = Arc::new(HandUptime::default());
        let two = two_circles_on(Some(uptime.clone())).await;
        let rows = Rows::default();
        moved_onto(&two, [1; 32], &rows).await;
        let state = a_state();
        let p = publishing(&two.alice, &state, &rows);
        two.relay.on_publish(|_| Verdict::HangUp);

        let mut d = two.alice.host.drive().await.expect("a hold");
        let left = p
            .leave(&mut d, &two.theirs, 1)
            .await
            .unwrap_or_else(|_| panic!("the leave is asked"));
        assert_eq!(left.status, LeaveStatus::Pending);
        let carried = p
            .resume_leave(&mut d, &two.theirs, 2)
            .await
            .unwrap_or_else(|_| panic!("the leave carries on"));
        assert_eq!(carried.status, LeaveStatus::Pending);
        assert!(!routed_on(&two.alice, [1; 32]), "a route stands");
        drop(d);

        two.relay.on_publish(|_| Verdict::Keep);
        two.moved.pass();
        uptime.advance(std::time::Duration::from_mins(1));
        let mut d = two.alice.host.drive().await.expect("a hold");
        let _ = p.resume(&mut d).await;
        let carried = p
            .resume_leave(&mut d, &two.theirs, 3)
            .await
            .unwrap_or_else(|_| panic!("the leave carries on"));
        drop(d);
        assert_eq!(carried.status, LeaveStatus::Proposed);
    }

    /// A collided circle's leave whose proposal MDK could not record reads
    /// pending, and the route its failed call sent by does not stand.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_collided_circles_leave_mdk_holds_no_record_of_is_pending() {
        let two = two_circles().await;
        let rows = Rows::default();
        moved_onto(&two, [1; 32], &rows).await;
        let state = a_state();
        let p = publishing(&two.alice, &state, &rows);
        let (db, key) = (
            two.alice.db_path(),
            StorageConfig::test_sqlcipher_key().expect("the test key"),
        );
        let sent = two.relay.offers();

        let mut d = two.alice.host.drive().await.expect("a hold");
        set_engine_write_fault_for_test(&db, &key, EngineWrite::FanoutPut, true)
            .expect("the fault is set");
        let failed = p.leave(&mut d, &two.theirs, 1).await;
        set_engine_write_fault_for_test(&db, &key, EngineWrite::FanoutPut, false)
            .expect("the fault is cleared");
        assert!(failed.is_err(), "premise: the call failed");
        assert!(!routed_on(&two.alice, [1; 32]), "a route stands");
        let carried = p
            .resume_leave(&mut d, &two.theirs, 2)
            .await
            .unwrap_or_else(|_| panic!("the leave carries on"));
        assert!(d
            .local(None, |rt| rt.outbound_fanouts_for_group(&two.theirs))
            .is_ok_and(|rows| rows.is_empty()));
        drop(d);
        assert_eq!(carried.status, LeaveStatus::Pending);
        assert_eq!(two.relay.offers(), sent);
    }

    /// Haven's rows of every circle, each with a leave of its own.
    #[derive(Default)]
    struct Leaves(Mutex<std::collections::HashMap<GroupId, u64>>);

    impl Leaves {
        fn of(&self, group: &GroupId) -> Option<u64> {
            self.0.lock().expect("rows").get(group).copied()
        }
    }

    impl CircleRows for Leaves {
        fn persist(
            &self,
            _rx: &mut Receive<'_>,
            _events: &[GroupEvent],
        ) -> Vec<LocationMessageResult> {
            Vec::new()
        }

        fn leave_asked_at(&self, group: &GroupId) -> Result<Option<u64>, RowsUnread> {
            Ok(self.of(group))
        }

        fn mark_leave(
            &self,
            group: &GroupId,
            at_ms: u64,
            _successor: Option<[u8; 32]>,
        ) -> Result<(), RowsUnread> {
            self.0
                .lock()
                .expect("rows")
                .entry(group.clone())
                .or_insert(at_ms);
            Ok(())
        }

        fn end_leave(&self, group: &GroupId) -> Result<(), RowsUnread> {
            self.0.lock().expect("rows").remove(group);
            Ok(())
        }

        fn routing_claims(&self) -> Result<Vec<RoutingClaim>, RowsUnread> {
            Ok(Vec::new())
        }

        fn names(&self, _group: &GroupId) -> Result<bool, RowsUnread> {
            Ok(true)
        }
    }

    /// Carol's circle on a relay of her own, routed by `routing_id`, which
    /// `party` joins: Carol, her relay and the circle.
    async fn joined_on(party: &Party, routing_id: [u8; 32]) -> (Party, ScriptedRelay, GroupId) {
        let carol = Party::open();
        let (hers, her_inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
        let invited = key_package(party, &her_inbox).await;
        carol
            .host
            .routing()
            .set_inbox(party.id(), endpoints(&[&her_inbox]));
        let newcomer = found_at(&carol, routing_id, &[&hers], vec![invited]).await;
        let wrap = VerifiedEvent::from_local(her_inbox.published()[0].clone());
        let mut rx = party
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        let joined =
            crate::nostr::mls::accept_welcome(&mut rx, &party.host, &a_state(), &wrap).await;
        drop(rx);
        assert!(joined.is_ok(), "premise: joined");
        (carol, hers, newcomer)
    }

    /// `bob`'s commit of `group`, taken in by `p` while it still settles.
    async fn settling(p: &Publishing<'_>, bob: &Party, relay: &ScriptedRelay, group: &GroupId) {
        let commit = a_peer_commit(bob, relay, group).await;
        let polled = p
            .ingest_for_poll(DriveMode::FinishOnly, &VerifiedEvent::from_local(commit))
            .await;
        assert!(polled.is_ok(), "premise: the commit is taken in");
    }

    /// Asks `p` to hand `group` over to `successor` and leave it, a drive
    /// between attempts as the app makes one, until it is proposed or
    /// `attempts` are spent: the last status.
    async fn handed_over_and_left(
        p: &Publishing<'_>,
        d: &mut Drive<'_>,
        group: &GroupId,
        successor: [u8; 32],
        (moved, uptime): (&Moved, &HandUptime),
    ) -> LeaveStatus {
        let mut status = LeaveStatus::Pending;
        for at in 10..15 {
            status = p
                .hand_over_and_leave(d, group, successor, at)
                .await
                .unwrap_or_else(|_| panic!("the leave is asked"))
                .status;
            if status == LeaveStatus::Proposed {
                break;
            }
            moved.pass();
            uptime.advance(std::time::Duration::from_mins(1));
            let _ = p.resume(d).await;
        }
        status
    }

    /// Drives `p` and carries `group`'s leave on, the clocks moved past every
    /// wait first, at each instant of `ats` until it is proposed: the last
    /// status.
    async fn carried_until_proposed(
        p: &Publishing<'_>,
        d: &mut Drive<'_>,
        group: &GroupId,
        (moved, uptime): (&Moved, &HandUptime),
        ats: std::ops::Range<u64>,
    ) -> LeaveStatus {
        let mut status = LeaveStatus::Pending;
        for at in ats {
            moved.pass();
            uptime.advance(std::time::Duration::from_mins(1));
            let _ = p.resume(d).await;
            status = p
                .resume_leave(d, group, at)
                .await
                .unwrap_or_else(|_| panic!("the leave carries on"))
                .status;
            if status == LeaveStatus::Proposed {
                break;
            }
        }
        status
    }

    /// The sole admin of a collided circle asks to leave it while a peer's
    /// commit still settles: the hand-over MDK queued is made by the
    /// circle's own route, then the step-down and the proposal, and nothing
    /// reaches the other circle's relay.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_sole_admin_asking_to_leave_while_a_peer_commit_settles_hands_over_and_leaves() {
        let (moved, uptime) = (Moved::new(), Arc::new(HandUptime::default()));
        let alice = Party::open_beside(
            Clocks {
                uptime: uptime.clone(),
                ..moved.clocks()
            },
            Beside::default(),
        );
        let (bob, relay, group) = a_circle_bob_joined(&alice, Moved::new().clocks()).await;
        let (state, rows) = (a_state(), Leaves::default());
        let p = Publishing {
            host: &alice.host,
            state: &state,
            circles: &rows,
        };
        let him = bob.keys.public_key().to_bytes();
        settling(&p, &bob, &relay, &group).await;
        let (_carol, hers, _newcomer) = joined_on(&alice, CIRCLE).await;
        let (sent, offered) = (relay.published().len(), hers.offers());

        let mut d = alice.host.drive().await.expect("a hold");
        assert_eq!(p.send_held(&mut d, &group), SendHeld::RoutingCollision);
        let status = handed_over_and_left(&p, &mut d, &group, him, (&moved, &uptime)).await;
        assert_eq!(status, LeaveStatus::Proposed);
        assert_eq!(d.admin_pubkeys(&group).unwrap_or_default(), vec![him]);
        assert!(rows.of(&group).is_some(), "the leave is not marked");
        assert!(!routed_on(&alice, CIRCLE), "a route stands");
        drop(d);
        assert_eq!(
            relay.published().len(),
            sent + 3,
            "not the hand-over, the step-down and the proposal"
        );
        assert_eq!(
            hers.offers(),
            offered,
            "the other circle's relay was offered"
        );
    }

    /// A collided circle's sole admin whose leave's route cannot be laid —
    /// another route stands on its routing id — hands nothing over and sends
    /// nothing; once that route is gone the circle is handed over and left.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_collided_circles_hand_over_whose_route_cannot_be_laid_makes_nothing() {
        let (moved, uptime) = (Moved::new(), Arc::new(HandUptime::default()));
        let alice = Party::open_beside(
            Clocks {
                uptime: uptime.clone(),
                ..moved.clocks()
            },
            Beside::default(),
        );
        let (bob, relay, group) = a_circle_bob_joined(&alice, Moved::new().clocks()).await;
        let (state, rows) = (a_state(), Leaves::default());
        let p = Publishing {
            host: &alice.host,
            state: &state,
            circles: &rows,
        };
        let him = bob.keys.public_key().to_bytes();
        let (_carol, hers, newcomer) = joined_on(&alice, CIRCLE).await;
        let routing = alice.host.routing();
        routing.set_circle(
            CIRCLE.to_vec(),
            Some(CircleRoute {
                group: newcomer,
                relays: endpoints(&[&hers]),
                retained_since: None,
            }),
        );
        let (sent, offered) = (relay.offers(), hers.offers());

        let mut d = alice.host.drive().await.expect("a hold");
        let admins = d.admin_pubkeys(&group).unwrap_or_default();
        let held = p
            .hand_over_and_leave(&mut d, &group, him, 1)
            .await
            .unwrap_or_else(|_| panic!("the leave waits"));
        assert_eq!(held.status, LeaveStatus::Pending);
        assert_eq!(d.admin_pubkeys(&group).unwrap_or_default(), admins);
        assert!(
            matches!(d.pending_commit(&group), Ok(None)),
            "a hand-over was staged"
        );
        assert_eq!(relay.offers(), sent, "the circle's relay was offered");
        assert_eq!(hers.offers(), offered, "the other circle's relay");

        routing.set_circle(CIRCLE.to_vec(), None);
        let status = handed_over_and_left(&p, &mut d, &group, him, (&moved, &uptime)).await;
        assert_eq!(status, LeaveStatus::Proposed);
        assert_eq!(d.admin_pubkeys(&group).unwrap_or_default(), vec![him]);
        drop(d);
        assert_eq!(hers.offers(), offered, "the other circle's relay");
    }

    /// A change of a circle queued before a collision holds it is made by
    /// the circle's own route once its sole admin asks to leave, and the
    /// leave then completes with no second hand-over.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_change_queued_before_a_collision_is_made_and_the_leave_then_completes() {
        let (moved, uptime) = (Moved::new(), Arc::new(HandUptime::default()));
        let alice = Party::open_beside(
            Clocks {
                uptime: uptime.clone(),
                ..moved.clocks()
            },
            Beside::default(),
        );
        let (bob, relay, group) = a_circle_bob_joined(&alice, Moved::new().clocks()).await;
        let (state, rows) = (a_state(), Leaves::default());
        let p = Publishing {
            host: &alice.host,
            state: &state,
            circles: &rows,
        };
        let him = bob.keys.public_key().to_bytes();
        settling(&p, &bob, &relay, &group).await;
        let mut d = alice.host.drive().await.expect("a hold");
        let asked = p
            .admin_handoff(&mut d, &group, him)
            .await
            .unwrap_or_else(|_| panic!("the change is asked"));
        assert_eq!(asked.status, EvolutionStatus::Queued, "premise: queued");
        drop(d);
        let (_carol, hers, _newcomer) = joined_on(&alice, CIRCLE).await;
        let (sent, offered) = (relay.published().len(), hers.offers());
        moved.pass();
        uptime.advance(std::time::Duration::from_mins(1));

        let mut d = alice.host.drive().await.expect("a hold");
        assert_eq!(p.send_held(&mut d, &group), SendHeld::RoutingCollision);
        let status = handed_over_and_left(&p, &mut d, &group, him, (&moved, &uptime)).await;
        assert_eq!(status, LeaveStatus::Proposed);
        assert_eq!(d.admin_pubkeys(&group).unwrap_or_default(), vec![him]);
        assert!(!routed_on(&alice, CIRCLE), "a route stands");
        drop(d);
        assert_eq!(
            relay.published().len(),
            sent + 3,
            "not the queued change, the step-down and the proposal"
        );
        assert_eq!(
            hers.offers(),
            offered,
            "the other circle's relay was offered"
        );
    }

    /// A member's leave of a collided circle asked while a peer's commit
    /// still settles is queued by MDK, made by a drive by the circle's own
    /// route, and taken in by the circle's admin, who removes her.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_members_leave_asked_while_a_peer_commit_settles_reaches_its_relay_and_its_peers() {
        let (moved, uptime) = (Moved::new(), Arc::new(HandUptime::default()));
        let bobs = Moved::new();
        let bob = Party::open_beside(bobs.clocks(), Beside::default());
        let (alice, relay, group) = a_circle_bob_joined(
            &bob,
            Clocks {
                uptime: uptime.clone(),
                ..moved.clocks()
            },
        )
        .await;
        let (state, rows) = (a_state(), Leaves::default());
        let p = Publishing {
            host: &alice.host,
            state: &state,
            circles: &rows,
        };
        settling(&p, &bob, &relay, &group).await;
        let (_carol, hers, _newcomer) = joined_on(&alice, CIRCLE).await;
        let (sent, offered) = (relay.published().len(), hers.offers());

        let mut d = alice.host.drive().await.expect("a hold");
        assert_eq!(p.send_held(&mut d, &group), SendHeld::RoutingCollision);
        let left = p
            .leave(&mut d, &group, 1)
            .await
            .unwrap_or_else(|_| panic!("the leave is asked"));
        assert_eq!(left.status, LeaveStatus::Pending, "premise: queued");
        let status = carried_until_proposed(&p, &mut d, &group, (&moved, &uptime), 2..5).await;
        assert_eq!(status, LeaveStatus::Proposed);
        assert!(!routed_on(&alice, CIRCLE), "a route stands");
        drop(d);
        let published = relay.published();
        assert_eq!(published.len(), sent + 1, "not the proposal alone");
        assert_eq!(
            hers.offers(),
            offered,
            "the other circle's relay was offered"
        );

        // The circle's admin takes the proposal in and commits her departure.
        let (bobs_state, bobs_rows) = (a_state(), Leaves::default());
        let bp = Publishing {
            host: &bob.host,
            state: &bobs_state,
            circles: &bobs_rows,
        };
        let polled = bp
            .ingest_for_poll(
                DriveMode::Full,
                &VerifiedEvent::from_local(published[sent].clone()),
            )
            .await;
        assert!(polled.is_ok(), "the proposal is taken in");
        bobs.pass();
        let mut d = bob.host.drive().await.expect("a hold");
        let _ = bp.resume(&mut d).await;
        assert!(
            !listed(&d, &group, &alice.id()),
            "her peer did not take her leave"
        );
        drop(d);
    }

    /// Each of `relays` hangs up on what it is sent from now on, and counts
    /// what reaches it while a route of `party` stands on [`CIRCLE`].
    fn hung_up_while_routed(
        party: &Party,
        relays: &[&ScriptedRelay],
    ) -> Arc<std::sync::atomic::AtomicUsize> {
        let crossed = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        for relay in relays {
            let (routing, crossed) = (party.host.routing().clone(), crossed.clone());
            relay.on_publish(move |_| {
                if routing
                    .group_subscriptions()
                    .iter()
                    .any(|held| held.transport_group_id == CIRCLE)
                {
                    crossed.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                }
                Verdict::HangUp
            });
        }
        crossed
    }

    /// The queued case of
    /// [`a_collided_circles_leave_sends_nothing_of_the_circle_it_collides_with`]:
    /// a leave MDK queued is made by drives under the circle's own route
    /// while the circle it collides with holds a due pending commit and a
    /// queued change. Nothing of that circle is offered while the route
    /// stands, and its commit and its change are neither resolved nor made.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_collided_circles_queued_leave_sends_nothing_of_the_circle_it_collides_with() {
        use cgka_traits::storage::OutboundIntentStorage;

        let (moved, uptime) = (Moved::new(), Arc::new(HandUptime::default()));
        let alice = Party::open_beside(
            Clocks {
                uptime: uptime.clone(),
                ..moved.clocks()
            },
            Beside::default(),
        );
        let (bob, own, mine) = a_circle_bob_joined(&alice, Moved::new().clocks()).await;
        let (state, rows) = (a_state(), Leaves::default());
        let p = Publishing {
            host: &alice.host,
            state: &state,
            circles: &rows,
        };
        let (spare, more) = (ScriptedRelay::start(), ScriptedRelay::start());

        // Two relay changes of the circle queued while a peer's commit
        // settles: the drive after it makes the first, which no relay takes.
        settling(&p, &bob, &own, &mine).await;
        own.on_publish(|_| Verdict::HangUp);
        let mut d = alice.host.drive().await.expect("a hold");
        for relay in [&spare, &more] {
            let changed = p
                .update_relays(
                    &mut d,
                    &mine,
                    vec![own.url().to_owned(), relay.url().to_owned()],
                )
                .await
                .unwrap_or_else(|_| panic!("the change is asked"));
            assert_eq!(changed.status, EvolutionStatus::Queued, "premise");
        }
        let pending = |d: &mut Drive<'_>| {
            d.pending_commit(&mine)
                .ok()
                .flatten()
                .map(|pending| pending.message_id)
        };
        for _ in 0..3 {
            moved.pass();
            uptime.advance(std::time::Duration::from_mins(1));
            let _ = p.resume(&mut d).await;
            if pending(&mut d).is_some() {
                break;
            }
        }
        drop(d);
        let queued = || {
            alice
                .host
                .store()
                .list_queued_outbound_intents(&mine)
                .map(|queued| queued.len())
                .ok()
        };

        // The collision, and a leave of the other circle MDK queues.
        let (carol, hers, newcomer) = joined_on(&alice, CIRCLE).await;
        settling(&p, &carol, &hers, &newcomer).await;
        let crossed = hung_up_while_routed(&alice, &[&own, &spare, &more]);
        let offers = || own.offers() + spare.offers() + more.offers();
        let mut d = alice.host.drive().await.expect("a hold");
        let held = pending(&mut d).expect("premise: the circle's commit is pending");
        // The first stays queued until its commit resolves.
        assert_eq!(queued(), Some(2), "premise: its second change is queued");
        assert_eq!(
            alice
                .host
                .notes()
                .stands(&mine, ChangeNote::RoutingCollision),
            Some(true),
            "premise: collided"
        );
        let (sent, offered) = (hers.published().len(), offers());
        let left = p
            .leave(&mut d, &newcomer, 1)
            .await
            .unwrap_or_else(|_| panic!("the leave is asked"));
        assert_eq!(left.status, LeaveStatus::Pending, "premise: queued");
        // The other circle's record is due again at every drive.
        let status = carried_until_proposed(&p, &mut d, &newcomer, (&moved, &uptime), 2..5).await;
        assert_eq!(status, LeaveStatus::Proposed);
        assert!(
            offers() > offered,
            "premise: the other circle's record was due"
        );
        assert_eq!(
            crossed.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "the other circle's work was offered while the route stood"
        );
        assert!(
            pending(&mut d) == Some(held),
            "the other circle's commit was resolved"
        );
        assert_eq!(queued(), Some(2), "the other circle's change was made");
        assert!(!routed_on(&alice, CIRCLE), "a route stands");
        drop(d);
        assert_eq!(hers.published().len(), sent + 1, "not the proposal alone");
    }

    /// A collided circle's leave whose route cannot be laid — another route
    /// stands on its routing id — asks MDK nothing and sends nothing, and a
    /// drive does not carry it on; once that route is gone the leave is
    /// asked, and proposed again, by its own.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_collided_circles_leave_whose_route_cannot_be_laid_asks_nothing() {
        let uptime = Arc::new(HandUptime::default());
        let two = two_circles_on(Some(uptime.clone())).await;
        moved_onto(&two, [1; 32], &Rows::default()).await;
        let (state, rows) = (a_state(), Leaves::default());
        let p = Publishing {
            host: &two.alice.host,
            state: &state,
            circles: &rows,
        };
        let routing = two.alice.host.routing();
        let other = || CircleRoute {
            group: two.mine.clone(),
            relays: endpoints(&[&two.own]),
            retained_since: None,
        };
        routing.set_circle([1; 32].to_vec(), Some(other()));
        let proposed_at = |party: &Party| {
            party
                .host
                .store()
                .leave_request(&two.theirs)
                .ok()
                .flatten()
                .and_then(|request| request.last_proposed_epoch)
        };
        let sent = (two.own.offers(), two.relay.offers());

        let mut d = two.alice.host.drive().await.expect("a hold");
        let left = p
            .leave(&mut d, &two.theirs, 1)
            .await
            .unwrap_or_else(|_| panic!("the leave is asked"));
        assert_eq!(left.status, LeaveStatus::Pending);
        assert_eq!(proposed_at(&two.alice), None, "MDK was asked");
        assert_eq!((two.own.offers(), two.relay.offers()), sent, "sent");

        routing.set_circle([1; 32].to_vec(), None);
        let carried = p
            .resume_leave(&mut d, &two.theirs, 2)
            .await
            .unwrap_or_else(|_| panic!("the leave carries on"));
        assert_eq!(carried.status, LeaveStatus::Proposed);
        let first = proposed_at(&two.alice);
        assert!(first.is_some());
        assert!(!routed_on(&two.alice, [1; 32]), "a route stands");
        drop(d);
        assert_eq!(two.own.offers(), sent.0, "the other circle's relay");
        assert_eq!(two.relay.offers(), sent.1 + 1, "not the proposal alone");

        // A peer's commit moves the circle on: its leave is owed again.
        settling(&p, &two.bob, &two.relay, &two.theirs).await;
        let again = two.relay.offers();
        routing.set_circle([1; 32].to_vec(), Some(other()));
        two.moved.pass();
        uptime.advance(std::time::Duration::from_mins(1));
        let mut d = two.alice.host.drive().await.expect("a hold");
        let _ = p.resume(&mut d).await;
        assert_eq!(proposed_at(&two.alice), first, "MDK was asked");
        routing.set_circle([1; 32].to_vec(), None);
        let status =
            carried_until_proposed(&p, &mut d, &two.theirs, (&two.moved, &uptime), 3..5).await;
        assert_eq!(status, LeaveStatus::Proposed);
        assert!(
            proposed_at(&two.alice).map(|epoch| epoch.0) > first.map(|epoch| epoch.0),
            "premise: proposed again"
        );
        drop(d);
        assert_eq!(two.own.offers(), sent.0, "the other circle's relay");
        assert_eq!(two.relay.offers(), again + 1, "not the proposal alone");
    }

    /// A leave proposal a relay took at an earlier epoch is not the leave
    /// proposed now: once the circle moves on, the proposal made again,
    /// which no relay took, reads pending.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_proposal_taken_at_an_earlier_epoch_is_not_the_leave_proposed_now() {
        let alice = Party::open();
        let (moved, uptime) = (Moved::new(), Arc::new(HandUptime::default()));
        let bob = Party::open_beside(
            Clocks {
                uptime: uptime.clone(),
                ..moved.clocks()
            },
            Beside::default(),
        );
        let (took, hangs, inbox) = (
            ScriptedRelay::start(),
            ScriptedRelay::start(),
            ScriptedRelay::start(),
        );
        let invited = key_package(&bob, &inbox).await;
        alice
            .host
            .routing()
            .set_inbox(bob.id(), endpoints(&[&inbox]));
        let group = found(&alice, &[&took, &hangs], vec![invited]).await;
        let wrap = VerifiedEvent::from_local(inbox.published()[0].clone());
        let mut rx = bob
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        let joined = crate::nostr::mls::accept_welcome(&mut rx, &bob.host, &a_state(), &wrap).await;
        drop(rx);
        assert!(joined.is_ok(), "premise: joined");
        bob.host.routing().set_circle(
            CIRCLE.to_vec(),
            Some(CircleRoute {
                group: group.clone(),
                relays: endpoints(&[&took, &hangs]),
                retained_since: None,
            }),
        );
        let (state, rows) = (a_state(), Rows::default());
        let p = publishing(&bob, &state, &rows);
        hangs.on_publish(|_| Verdict::HangUp);
        let mut d = bob.host.drive().await.expect("a hold");
        let left = p
            .leave(&mut d, &group, 1)
            .await
            .unwrap_or_else(|_| panic!("the leave is asked"));
        assert_eq!(
            left.status,
            LeaveStatus::Proposed,
            "premise: a relay took it"
        );
        let first = epoch(&d, &group);
        drop(d);

        // Alice's commit, made without the proposal, moves the circle on.
        let commit = a_peer_commit(&alice, &took, &group).await;
        took.on_publish(|_| Verdict::Refuse("blocked: no".to_owned()));
        let polled = p
            .ingest_for_poll(DriveMode::FinishOnly, &VerifiedEvent::from_local(commit))
            .await;
        assert!(polled.is_ok(), "premise: the commit is taken in");
        let mut d = bob.host.drive().await.expect("a hold");
        let mut carried = left;
        for at in 2..4 {
            moved.pass();
            uptime.advance(std::time::Duration::from_mins(1));
            let _ = p.resume(&mut d).await;
            carried = p
                .resume_leave(&mut d, &group, at)
                .await
                .unwrap_or_else(|_| panic!("the leave carries on"));
        }
        let now = epoch(&d, &group);
        assert!(now > first, "premise: the circle moved on");
        assert_eq!(
            bob.host
                .store()
                .leave_request(&group)
                .ok()
                .flatten()
                .and_then(|request| request.last_proposed_epoch)
                .map(|epoch| epoch.0),
            Some(now),
            "premise: proposed again"
        );
        drop(d);
        assert_eq!(carried.status, LeaveStatus::Pending);
    }

    /// A leave MDK made from its queue: once the circle has left the epoch it
    /// was proposed for, its record goes and the queued leave with it, so the
    /// leave is proposed for the circle's epoch once, not once more from the
    /// queue.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_leave_made_from_the_queue_is_proposed_once_for_a_later_epoch() {
        use cgka_traits::storage::OutboundIntentStorage;

        let (moved, uptime) = (Moved::new(), Arc::new(HandUptime::default()));
        let alice = Party::open();
        let (bob, relay, group) = a_circle_bob_joined(
            &alice,
            Clocks {
                uptime: uptime.clone(),
                ..moved.clocks()
            },
        )
        .await;
        let (state, rows) = (a_state(), Leaves::default());
        let p = Publishing {
            host: &bob.host,
            state: &state,
            circles: &rows,
        };
        let queued = || {
            bob.host
                .store()
                .list_queued_outbound_intents(&group)
                .expect("the queue")
        };
        let records = || {
            bob.host
                .store()
                .list_outbound_fanouts_for_group(&group)
                .expect("the records")
        };

        // Asked while a commit of Alice's settles, the leave is queued, and a
        // drive makes it.
        settling(&p, &alice, &relay, &group).await;
        relay.on_publish(|_| Verdict::HangUp);
        let mut d = bob.host.drive().await.expect("a hold");
        let _asked = p
            .leave(&mut d, &group, 1)
            .await
            .unwrap_or_else(|_| panic!("the leave is asked"));
        let [waiting] =
            <[_; 1]>::try_from(queued()).unwrap_or_else(|_| panic!("premise: the leave is queued"));
        for _ in 0..crate::relay::retick::MAX_CONVERGENCE_RETICKS {
            if !records().is_empty() {
                break;
            }
            moved.pass();
            uptime.advance(std::time::Duration::from_mins(1));
            let _ = p.resume(&mut d).await;
        }
        let earlier = records();
        assert!(
            earlier.len() == 1
                && earlier[0].queued_intent_id() == Some(&waiting.id)
                && queued() == [waiting],
            "premise: the leave's record names the queued leave, which stays"
        );
        let first = leave_proposed_at(&bob, &group).expect("premise: proposed");
        drop(d);

        // Alice's next commit, and the drives that take it in.
        relay.on_publish(|_| Verdict::Keep);
        settling(&p, &alice, &relay, &group).await;
        relay.on_publish(|_| Verdict::HangUp);
        let offered = relay.offers();
        let mut d = bob.host.drive().await.expect("a hold");
        for _ in 0..crate::relay::retick::MAX_CONVERGENCE_RETICKS {
            if leave_proposed_at(&bob, &group) > Some(first) {
                break;
            }
            moved.pass();
            uptime.advance(std::time::Duration::from_mins(1));
            let _ = p.resume(&mut d).await;
        }
        assert_eq!(leave_proposed_at(&bob, &group), Some(epoch(&d, &group)));
        assert!(epoch(&d, &group) > first, "premise: the circle moved on");
        for _ in 0..2 {
            let now = records();
            assert!(
                queued().is_empty()
                    && now.len() == 1
                    && now[0].message_id() != earlier[0].message_id(),
                "the earlier leave is kept, or the leave was prepared twice"
            );
            moved.pass();
            uptime.advance(std::time::Duration::from_mins(5));
            let _ = p.resume(&mut d).await;
        }
        drop(d);
        assert!(relay.offers() > offered, "the leave was not sent");
    }

    /// The epoch MDK last proposed `group`'s leave at, if it holds one.
    fn leave_proposed_at(party: &Party, group: &GroupId) -> Option<u64> {
        use cgka_traits::storage::LeaveRequestStorage;
        party
            .host
            .store()
            .leave_request(group)
            .ok()
            .flatten()
            .and_then(|request| request.last_proposed_epoch)
            .map(|epoch| epoch.0)
    }

    /// The sole admin of a collided circle hands it over and asks to leave;
    /// the step-down's first send meets a relay that hangs up, and the
    /// advance that next comes is a location tick's. The tick advances
    /// nothing, and the leave is proposed by the circle's own route.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_location_tick_does_not_advance_a_collided_circle_its_admin_is_leaving() {
        let (moved, uptime) = (Moved::new(), Arc::new(HandUptime::default()));
        let alice = Party::open_beside(
            Clocks {
                uptime: uptime.clone(),
                ..moved.clocks()
            },
            Beside::default(),
        );
        let (bob, relay, group) = a_circle_bob_joined(&alice, Moved::new().clocks()).await;
        let (state, rows) = (a_state(), Leaves::default());
        let p = Publishing {
            host: &alice.host,
            state: &state,
            circles: &rows,
        };
        let him = bob.keys.public_key().to_bytes();
        let (_carol, hers, _newcomer) = joined_on(&alice, CIRCLE).await;
        let (sent, offered) = (relay.published().len(), hers.offers());

        let mut d = alice.host.drive().await.expect("a hold");
        let _ = p.hand_over_and_leave(&mut d, &group, him, 10).await;
        assert!(rows.of(&group).is_some(), "premise: the leave is asked");
        relay.on_publish(|_| Verdict::HangUp);
        moved.pass();
        uptime.advance(std::time::Duration::from_mins(1));
        let _ = p.resume(&mut d).await;
        assert!(
            matches!(d.pending_commit(&group), Ok(Some(_))),
            "premise: the step-down waits on its relay"
        );
        relay.on_publish(|_| Verdict::Keep);
        moved.pass();
        uptime.advance(std::time::Duration::from_mins(1));
        let proposed = leave_proposed_at(&alice, &group);
        let sealed = p
            .seal_location(&mut d, &group, a_fix(&alice), 0)
            .await
            .unwrap_or_else(|_| panic!("the seal is answered"));
        assert!(matches!(
            sealed.seal,
            LocationSeal::Deferred(SendHeld::Leaving)
        ));
        assert_eq!(
            leave_proposed_at(&alice, &group),
            proposed,
            "the tick proposed"
        );

        let status = handed_over_and_left(&p, &mut d, &group, him, (&moved, &uptime)).await;
        assert_eq!(status, LeaveStatus::Proposed);
        assert_eq!(d.admin_pubkeys(&group).unwrap_or_default(), vec![him]);
        assert!(!routed_on(&alice, CIRCLE), "a route stands");
        drop(d);
        assert_eq!(
            relay.published().len(),
            sent + 3,
            "not the hand-over, the step-down and the proposal"
        );
        assert_eq!(
            hers.offers(),
            offered,
            "the other circle's relay was offered"
        );
    }

    /// What advances a circle before the next drive.
    #[derive(Clone, Copy)]
    enum Next {
        /// A location tick's seal call.
        Seal,
        /// A receive plane's advance, as the catch-up and live planes make one.
        Plane,
    }

    /// A member's leave of a collided circle, queued by MDK while a peer's
    /// commit settles, then `next` before the next drive: nothing is
    /// proposed by it, and the drives that follow propose the leave by the
    /// circle's own route, the other circle's relay offered nothing.
    async fn a_queued_leave_of_a_collided_circle_meets(next: Next) {
        use cgka_traits::storage::OutboundIntentStorage;
        let (moved, uptime) = (Moved::new(), Arc::new(HandUptime::default()));
        let bob = Party::open();
        let (alice, relay, group) = a_circle_bob_joined(
            &bob,
            Clocks {
                uptime: uptime.clone(),
                ..moved.clocks()
            },
        )
        .await;
        let (state, rows) = (a_state(), Leaves::default());
        let p = Publishing {
            host: &alice.host,
            state: &state,
            circles: &rows,
        };
        settling(&p, &bob, &relay, &group).await;
        let (_carol, hers, _newcomer) = joined_on(&alice, CIRCLE).await;
        let (sent, offered) = (relay.published().len(), hers.offers());

        let mut d = alice.host.drive().await.expect("a hold");
        let left = p
            .leave(&mut d, &group, 1)
            .await
            .unwrap_or_else(|_| panic!("the leave is asked"));
        assert_eq!(left.status, LeaveStatus::Pending, "premise: queued");
        assert!(
            alice
                .host
                .store()
                .list_queued_outbound_intents(&group)
                .is_ok_and(|queued| queued
                    .iter()
                    .any(|queued| matches!(queued.intent, SendIntent::Leave { .. }))),
            "premise: MDK queued the leave"
        );
        moved.pass();
        uptime.advance(std::time::Duration::from_mins(1));
        match next {
            Next::Seal => {
                let sealed = p
                    .seal_location(&mut d, &group, a_fix(&alice), 0)
                    .await
                    .unwrap_or_else(|_| panic!("the seal is answered"));
                assert!(matches!(
                    sealed.seal,
                    LocationSeal::Deferred(SendHeld::Leaving)
                ));
            }
            Next::Plane => {
                let advanced = state
                    .advance(&mut d, &alice.host, &group, DEFERRED_PEEL_DRAIN_BUDGET)
                    .await;
                assert!(matches!(advanced, Ok(Ok(_))), "the advance is answered");
            }
        }
        assert_eq!(
            leave_proposed_at(&alice, &group),
            None,
            "the advance proposed"
        );
        assert_eq!(relay.published().len(), sent, "the advance sent");

        let status = carried_until_proposed(&p, &mut d, &group, (&moved, &uptime), 2..6).await;
        assert_eq!(status, LeaveStatus::Proposed);
        assert!(!routed_on(&alice, CIRCLE), "a route stands");
        drop(d);
        assert_eq!(relay.published().len(), sent + 1, "not the proposal alone");
        assert_eq!(
            hers.offers(),
            offered,
            "the other circle's relay was offered"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_location_tick_does_not_advance_a_collided_circle_a_member_is_leaving() {
        a_queued_leave_of_a_collided_circle_meets(Next::Seal).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_planes_advance_proposes_nothing_for_a_collided_circle_being_left() {
        a_queued_leave_of_a_collided_circle_meets(Next::Plane).await;
    }

    /// Kind-445 events `relay` holds: the commits a pass makes here.
    fn commits_on(relay: &ScriptedRelay) -> usize {
        relay
            .published()
            .iter()
            .filter(|event| event.kind.as_u16() == 445)
            .count()
    }

    /// Drives `p` `rounds` times, every wait of MDK's maintenance passed
    /// first: the commits `relay` took meanwhile.
    async fn commits_over_drives(
        p: &Publishing<'_>,
        d: &mut Drive<'_>,
        relay: &ScriptedRelay,
        (moved, uptime): (&Moved, &HandUptime),
        rounds: usize,
    ) -> usize {
        let before = commits_on(relay);
        for _ in 0..rounds {
            for _ in 0..10 {
                moved.pass();
            }
            uptime.advance(std::time::Duration::from_mins(10));
            let _ = p.resume(d).await;
        }
        commits_on(relay) - before
    }

    /// A self-update MDK owes for a circle this session has not caught up
    /// with is not made by a drive's maintenance pass; once the circle is
    /// caught up, it is.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_drive_makes_no_self_update_for_a_circle_not_caught_up() {
        let (moved, uptime) = (Moved::new(), Arc::new(HandUptime::default()));
        let alice = Party::open_beside(
            Clocks {
                uptime: uptime.clone(),
                ..moved.clocks()
            },
            Beside::default(),
        );
        let (_bob, relay, group) = a_circle_bob_joined(&alice, Moved::new().clocks()).await;
        let (state, rows) = (a_state(), Leaves::default());
        let p = Publishing {
            host: &alice.host,
            state: &state,
            circles: &rows,
        };
        let mut d = alice.host.drive().await.expect("a hold");
        assert!(
            d.local(Some(&group), |rt| rt.schedule_manual_self_update(&group))
                .is_ok(),
            "premise: a self-update is owed"
        );
        assert!(!alice.host.is_caught_up(&group), "premise: not caught up");
        let clocks = (&moved, &*uptime);
        assert_eq!(commits_over_drives(&p, &mut d, &relay, clocks, 4).await, 0);
        alice.host.mark_caught_up(&group);
        assert_eq!(commits_over_drives(&p, &mut d, &relay, clocks, 4).await, 1);
        drop(d);
    }

    /// A joiner's post-join self-update, a peer's commit applied while the
    /// joiner has not caught up, is not made by a drive's maintenance pass;
    /// once the circle is caught up, it is.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_drive_makes_no_post_join_self_update_before_catch_up() {
        let (moved, uptime) = (Moved::new(), Arc::new(HandUptime::default()));
        let founder = Party::open();
        let (joiner, relay, group) = a_circle_bob_joined(
            &founder,
            Clocks {
                uptime: uptime.clone(),
                ..moved.clocks()
            },
        )
        .await;
        let (state, rows) = (a_state(), Leaves::default());
        let p = Publishing {
            host: &joiner.host,
            state: &state,
            circles: &rows,
        };
        settling(&p, &founder, &relay, &group).await;
        let mut d = joiner.host.drive().await.expect("a hold");
        assert!(!joiner.host.is_caught_up(&group), "premise: not caught up");
        let clocks = (&moved, &*uptime);
        assert_eq!(commits_over_drives(&p, &mut d, &relay, clocks, 5).await, 0);
        joiner.host.mark_caught_up(&group);
        assert_eq!(commits_over_drives(&p, &mut d, &relay, clocks, 6).await, 1);
        drop(d);
    }

    /// A drive's maintenance pass that makes a `KeyPackage` current says so,
    /// once; one of a store without a slot makes none and names no wake for
    /// it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_package_a_drive_makes_current_is_told_once() {
        let alice = Party::open();
        let relay = ScriptedRelay::start();
        alice
            .host
            .routing()
            .set_own(endpoints(&[&relay]), endpoints(&[&relay]));
        let (state, rows) = (a_state(), Rows::default());
        let p = publishing(&alice, &state, &rows);
        let mut d = alice.host.drive().await.expect("a hold");
        let slotless = p.resume(&mut d).await;
        assert_eq!(slotless.maintenance_after_ms, None, "a wake for nothing");
        let read = crate::nostr::mls::SlotRead {
            provision: Some(crate::nostr::mls::mint_slot_id()),
            ..crate::nostr::mls::SlotRead::default()
        };
        assert!(d.note_own_slot_read(&read).await.is_ok(), "premise");
        let _ = p.resume(&mut d).await;
        drop(d);
        assert!(
            relay
                .published()
                .iter()
                .any(|event| event.kind.as_u16() == 30443),
            "premise: a package was published"
        );
        let told = || alice.host.take_key_package_replaced();
        assert!(
            told().is_some_and(|replaced| !replaced.consumed()),
            "not told as a replacement no Welcome consumed"
        );
        assert!(told().is_none(), "told twice");
    }

    /// A circle of `party` on a relay of its own, routed by `rank`, caught
    /// up in this session and owing a self-update past its quiet window and
    /// its jitter: of two, MDK's pass reaches the lower `rank` first.
    async fn owing_a_self_update(party: &Party, rank: u8) -> (GroupId, ScriptedRelay) {
        use cgka_traits::maintenance::MaintenancePhase;
        use cgka_traits::storage::MaintenanceStorage;

        let relay = ScriptedRelay::start();
        let group = found_at(party, [rank; 32], &[&relay], vec![]).await;
        party.host.mark_caught_up(&group);
        let mut d = party.host.drive().await.expect("a hold");
        let asked = d.local(Some(&group), |rt| rt.schedule_manual_self_update(&group));
        drop(d);
        assert!(asked.is_ok(), "premise: the self-update is owed");
        let store = party.host.store();
        let owed = store
            .list_maintenance_obligations_for_group(&group)
            .expect("listed");
        assert_eq!(owed.len(), 1, "premise: one obligation");
        for mut obligation in owed {
            obligation.phase = MaintenancePhase::Jitter;
            obligation.not_before = Some(cgka_traits::Timestamp(u64::from(rank)));
            store
                .put_maintenance_obligation(&obligation)
                .expect("planted");
        }
        (group, relay)
    }

    async fn full_resume(p: &Publishing<'_>) -> ResumeOutcome {
        let mut d = p.host.drive().await.expect("a hold");
        p.resume(&mut d).await
    }

    /// A full drive that leaves a circle waiting its turn for a self-update
    /// names the wait its maintenance has for it, which is the host's own,
    /// apart from the relays' wait, which stays what it was: a caller that
    /// drives again by then makes that self-update, and one that drives
    /// sooner does not.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_full_drive_names_when_the_next_circles_self_update_is_made() {
        let uptime = Arc::new(HandUptime::default());
        let clocks = Clocks {
            uptime: uptime.clone(),
            ..Clocks::default()
        };
        let alice = Party::open_beside(clocks, Beside::default());
        let relays = [
            owing_a_self_update(&alice, 0).await.1,
            owing_a_self_update(&alice, 1).await.1,
        ];
        let made = || relays.each_ref().map(commits_on);
        let (state, rows) = (a_state(), Rows::default());
        let p = publishing(&alice, &state, &rows);

        let first = full_resume(&p).await;
        assert_eq!(made(), [1, 0], "premise: one was made and one waits");
        assert_eq!(first.retry_after_ms, None, "no relay is owed anything");
        let wait = first.maintenance_after_ms.expect("no wait is named");
        assert!(wait > 0, "a wait of nothing, which a caller would spin on");
        assert_eq!(alice.host.maintenance_wait_ms(&state).await, Some(wait));

        uptime.advance(std::time::Duration::from_millis(wait - 1));
        let early = full_resume(&p).await;
        assert_eq!(made(), [1, 0], "made before the wait named had passed");
        assert_eq!(
            (early.retry_after_ms, early.maintenance_after_ms),
            (None, Some(1))
        );
        uptime.advance(std::time::Duration::from_millis(1));
        let _ = full_resume(&p).await;
        assert_eq!(made(), [1, 1], "not made by the drive the wait named");
    }

    /// Wall time that moves only when a test moves it, in milliseconds.
    struct HandWall(std::sync::atomic::AtomicU64);

    impl cgka_traits::WallClock for HandWall {
        fn now(&self) -> cgka_traits::Timestamp {
            cgka_traits::Timestamp(self.now_ms() / 1_000)
        }

        fn now_ms(&self) -> u64 {
            self.0.load(Ordering::Acquire)
        }
    }

    /// A party whose wall time and uptime move only by hand.
    fn on_hand_clocks() -> (Party, Arc<HandWall>, Arc<HandUptime>) {
        let now_ms = cgka_traits::WallClock::now(&SystemWallClock).0 * 1_000;
        let wall = Arc::new(HandWall(now_ms.into()));
        let uptime = Arc::new(HandUptime::default());
        let clocks = Clocks {
            wall: wall.clone(),
            uptime: uptime.clone(),
            ..Clocks::default()
        };
        let party = Party::open_beside(clocks, Beside::default());
        (party, wall, uptime)
    }

    /// A full drive names its two waits apart, neither bounding the other:
    /// the relay's a commit is owed to, and its maintenance's, whichever is
    /// the sooner. A drive that runs no maintenance names the relay's alone.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_full_drive_names_a_relays_wait_and_its_maintenances_apart() {
        let (alice, wall, uptime) = on_hand_clocks();
        let (group, relay) = owing_a_self_update(&alice, 0).await;
        relay.on_publish(|_| Verdict::HangUp);
        let (state, rows) = (a_state(), Rows::default());
        let p = publishing(&alice, &state, &rows);

        let mut d = alice.host.drive().await.expect("a hold");
        let first = p.resume(&mut d).await;
        let relays = Publishing::retry_after_ms(&mut d, &group);
        drop(d);
        let relays = relays.expect("premise: the relay is owed the commit again");
        assert_eq!(first.retry_after_ms, Some(relays));
        let maintenances = alice.host.maintenance_wait_ms(&state).await;
        assert!(
            maintenances.is_some_and(|wait| 0 < wait && wait < relays - 1_000),
            "premise: the maintenance's wait is the sooner"
        );
        assert_eq!(first.maintenance_after_ms, maintenances);

        let mut d = finish_only(&alice).await;
        let narrow = p.resume(&mut d).await;
        drop(d);
        assert_eq!(
            (narrow.retry_after_ms, narrow.maintenance_after_ms),
            (Some(relays), None)
        );

        let by = relays - 1_000;
        wall.0.fetch_add(by, Ordering::AcqRel);
        uptime.advance(std::time::Duration::from_millis(by));
        let later = full_resume(&p).await;
        assert_eq!(
            relay.offers(),
            1,
            "premise: the relay is not asked again yet"
        );
        assert_eq!(later.retry_after_ms, Some(1_000));
        let maintenances = alice.host.maintenance_wait_ms(&state).await;
        assert!(
            maintenances.is_some_and(|wait| wait > 1_000),
            "premise: the relay's wait is the sooner"
        );
        assert_eq!(later.maintenance_after_ms, maintenances);
    }

    /// A full drive whose pass outlasted MDK's spacing and left its work owed
    /// names a wait of nothing, that work being due again, and the drive made
    /// at once after it names a wait: a caller that drives when told does
    /// not spin.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_full_drive_that_outlasted_the_spacing_names_a_wait_of_nothing_once() {
        let (alice, wall, uptime) = on_hand_clocks();
        let (_group, relay) = owing_a_self_update(&alice, 0).await;
        relay.on_publish(move |_| {
            wall.0.fetch_add(20_000, Ordering::AcqRel);
            uptime.advance(std::time::Duration::from_secs(20));
            Verdict::HangUp
        });
        let (state, rows) = (a_state(), Rows::default());
        let p = publishing(&alice, &state, &rows);

        let slow = full_resume(&p).await;
        assert_eq!(relay.offers(), 1, "premise: the commit was offered");
        assert_eq!(slow.maintenance_after_ms, Some(0));

        let next = full_resume(&p).await;
        assert_eq!(relay.offers(), 1, "premise: nothing was sent again");
        assert!(
            next.maintenance_after_ms.is_some_and(|wait| wait > 0),
            "a wait of nothing again, which a caller would spin on"
        );
    }

    /// A full drive whose maintenance ran and failed still names its wait,
    /// which is the host's own.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_full_drive_whose_maintenance_failed_still_names_its_wait() {
        let (alice, _wall, _uptime) = on_hand_clocks();
        let _relay = owing_a_self_update(&alice, 0).await.1;
        let (state, rows) = (a_state(), Rows::default());
        let p = publishing(&alice, &state, &rows);
        let key = StorageConfig::test_sqlcipher_key().expect("the test key");
        let fault = |on: bool| {
            set_table_read_fault_for_test(&alice.db_path(), &key, "cgka_outbound_fanout", on)
                .expect("the fault is set or cleared");
        };

        fault(true);
        let failed = full_resume(&p).await;
        fault(false);
        assert!(failed.errored, "premise: the pass failed");
        let wait = alice.host.maintenance_wait_ms(&state).await;
        assert!(wait.is_some(), "premise: the maintenance has a wait");
        assert_eq!(failed.maintenance_after_ms, wait);
    }

    /// A drive that runs no maintenance names no wait for it, though the
    /// maintenance has work: one that may make no change, and one its latch
    /// cut short.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_drive_that_runs_no_maintenance_names_no_wait_for_it() {
        let alice = Party::open();
        let _relays = [
            owing_a_self_update(&alice, 0).await.1,
            owing_a_self_update(&alice, 1).await.1,
        ];
        let (state, rows) = (a_state(), Rows::default());
        let p = publishing(&alice, &state, &rows);
        assert_eq!(
            alice.host.maintenance_wait_ms(&state).await,
            Some(0),
            "premise: the maintenance has work"
        );

        let mut d = finish_only(&alice).await;
        let narrow = p.resume(&mut d).await;
        drop(d);
        assert_eq!(
            (narrow.maintenance_after_ms, narrow.cut_short),
            (None, false)
        );

        let mut d = alice
            .host
            .drive_background(BackgroundSends {
                permitted: true,
                window: None,
                epoch: alice.latch.epoch(),
            })
            .await
            .unwrap_or_else(|_| panic!("a hold"));
        alice.latch.end();
        let cut = p.resume(&mut d).await;
        drop(d);
        assert_eq!((cut.maintenance_after_ms, cut.cut_short), (None, true));
    }

    /// A full drive whose maintenance the Welcomes owed refused ran no pass,
    /// and names no wait for one: what it left reads as due at once, and
    /// would at every drive until the rows can be read.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_drive_whose_maintenance_was_refused_names_no_wait_for_it() {
        let bob = Party::open();
        let (alice, group, _relay, _inbox) = made_unsent(&bob).await;
        let (state, rows) = (a_state(), Rows::naming_none());
        rows.name(&group);
        rows.claim(None);
        let p = publishing(&alice, &state, &rows);

        let refused = full_resume(&p).await;
        assert!(refused.errored, "premise: the pass read as failed");
        assert_eq!(
            alice.host.maintenance_wait_ms(&state).await,
            Some(0),
            "premise: the maintenance has work"
        );
        assert_eq!(refused.maintenance_after_ms, None);
    }

    /// With no circle and nothing scheduled, a full drive names no wait.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_full_drive_with_nothing_scheduled_names_no_wait() {
        let alice = Party::open();
        let (state, rows) = (a_state(), Rows::default());
        let p = publishing(&alice, &state, &rows);

        let resumed = full_resume(&p).await;
        assert!(!resumed.errored, "premise: the pass ran");
        assert_eq!(
            alice.host.maintenance_wait_ms(&state).await,
            None,
            "premise: nothing is scheduled"
        );
        assert_eq!(resumed.maintenance_after_ms, None);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn admins_are_handed_over_and_the_last_is_never_demoted() {
        let alice = Party::open();
        let (bob, relay, group) = a_circle_bob_joined(&alice, Moved::new().clocks()).await;
        let (state, rows) = (a_state(), Rows::default());
        let p = publishing(&alice, &state, &rows);
        let me = alice.keys.public_key().to_bytes();
        let him = bob.keys.public_key().to_bytes();

        let mut d = alice.host.drive().await.expect("a hold");
        let offers = relay.offers();
        assert!(matches!(
            p.self_demote(&mut d, &group).await,
            Err(CircleError::AdminSelfDemoteRequired)
        ));
        assert!(matches!(
            p.leave(&mut d, &group, 1).await,
            Err(CircleError::AdminSelfDemoteRequired)
        ));
        assert_eq!(
            *rows.leave.lock().expect("rows"),
            None,
            "the refused leave was marked"
        );
        assert_eq!(relay.offers(), offers);
        let handed = p
            .admin_handoff(&mut d, &group, him)
            .await
            .unwrap_or_else(|_| panic!("the hand-over is asked"));
        assert_eq!(handed.status, EvolutionStatus::Confirmed);
        let mut admins = d.admin_pubkeys(&group).unwrap_or_default();
        admins.sort_unstable();
        let mut both = vec![me, him];
        both.sort_unstable();
        assert_eq!(admins, both);
        let demoted = p
            .self_demote(&mut d, &group)
            .await
            .unwrap_or_else(|_| panic!("the demotion is asked"));
        assert_eq!(demoted.status, EvolutionStatus::Confirmed);
        assert_eq!(d.admin_pubkeys(&group).unwrap_or_default(), vec![him]);
        let left = p
            .leave(&mut d, &group, 1)
            .await
            .unwrap_or_else(|_| panic!("the leave is asked"));
        assert_eq!(left.status, LeaveStatus::Proposed);
        drop(d);
    }

    // ── Creating a circle ────────────────────────────────────────────────────

    #[tokio::test(flavor = "multi_thread")]
    async fn a_circle_is_created_routed_and_its_welcomes_counted() {
        for (inbox_takes, sent) in [(true, 1), (false, 0)] {
            let alice = Party::open();
            let bob = Party::open();
            let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
            let invited = key_package(&bob, &inbox).await;
            if !inbox_takes {
                inbox.on_publish(|event| {
                    if event.kind == Kind::GiftWrap {
                        Verdict::HangUp
                    } else {
                        Verdict::Keep
                    }
                });
            }
            let (state, rows) = (a_state(), Rows::default());
            let p = publishing(&alice, &state, &rows);
            let mut d = alice.host.drive().await.expect("a hold");
            let request =
                crate::nostr::mls::host_tests::circle_request(&endpoints(&[&relay]), vec![invited]);
            let created = p
                .create_circle(
                    &mut d,
                    request,
                    vec![(bob.id(), endpoints(&[&inbox]))],
                    &|_, _| Ok(()),
                    &|_| Ok(()),
                )
                .await
                .unwrap_or_else(|_| panic!("the circle is created"));
            assert_eq!((created.welcomes_sent, created.welcomes_total), (sent, 1));
            assert_eq!(
                created.unsent_recipients.is_empty(),
                inbox_takes,
                "the unsent invitees"
            );
            // Routed: a location reaches the circle's relay.
            let fix = p
                .seal_location(&mut d, &created.group_id, a_fix(&alice), 0)
                .await
                .unwrap_or_else(|_| panic!("the seal is asked"));
            let (event, routing, publish) = sealed(fix);
            assert_eq!((routing, publish), (CIRCLE, LocationPublish::Accepted));
            let event = event.expect("the sealed event");
            assert_eq!(event.kind, Kind::from(445_u16));
            drop(d);
            assert!(relay.published().iter().any(|kept| kept.id == event.id));
        }
    }

    /// What one of a create's hooks found when it was called: how many
    /// events `relays` had been offered, whether the invitee's Welcomes had
    /// a route, and whether the store held a circle.
    fn found_by(
        hook: &'static str,
        alice: &Party,
        invitee: &MemberId,
        relays: &[&ScriptedRelay],
    ) -> (&'static str, usize, bool, bool) {
        use cgka_traits::storage::GroupStorage;
        (
            hook,
            relays.iter().map(|relay| relay.offers()).sum(),
            alice.host.routing().inbox_target(invitee).is_ok(),
            alice
                .host
                .store()
                .list_groups()
                .is_ok_and(|groups| !groups.is_empty()),
        )
    }

    /// A create is made in two steps with its caller between them. The
    /// relays it will reach are handed over before any is routed and before
    /// the circle is made, and nothing is sent until the caller has written
    /// the circle's row.
    #[tokio::test(flavor = "multi_thread")]
    async fn nothing_leaves_before_the_before_publish_hook_returns() {
        let alice = Party::open();
        let bob = Party::open();
        let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
        let invited = key_package(&bob, &inbox).await;
        let (state, rows) = (a_state(), Rows::default());
        let p = publishing(&alice, &state, &rows);
        let guest = bob.id();
        let (found, handed) = (Mutex::new(Vec::new()), Mutex::new(Vec::new()));
        let find = |hook| {
            let at = found_by(hook, &alice, &guest, &[&relay, &inbox]);
            found.lock().expect("found").push(at);
        };

        let mut d = alice.host.drive().await.expect("a hold");
        let created = p
            .create_circle(
                &mut d,
                crate::nostr::mls::host_tests::circle_request(&endpoints(&[&relay]), vec![invited]),
                vec![(bob.id(), endpoints(&[&inbox]))],
                &|circle, inboxes| {
                    find("relays");
                    handed
                        .lock()
                        .expect("handed")
                        .push((circle.to_vec(), inboxes.to_vec()));
                    Ok(())
                },
                &|_| {
                    find("row");
                    Ok(())
                },
            )
            .await
            .unwrap_or_else(|_| panic!("the circle is created"));
        drop(d);

        assert_eq!(
            *found.lock().expect("found"),
            [("relays", 0, false, false), ("row", 0, true, true)],
            "what each hook found: events offered, the inbox routed, a circle stored"
        );
        assert_eq!(
            *handed.lock().expect("handed"),
            [(endpoints(&[&relay]), endpoints(&[&inbox]))]
        );
        assert_eq!((created.welcomes_sent, created.welcomes_total), (1, 1));
        assert!(!created.send_owed);
        assert!(inbox
            .published()
            .iter()
            .any(|event| event.kind == Kind::GiftWrap));
    }

    /// The pass a receive plane makes, which reads no circle row: MDK tries
    /// every Welcome it owes, and owes a lookup for one it finds no route
    /// for.
    async fn plane_pass(host: &SessionHost, state: &ReceiveState) {
        let mut d = host.drive().await.expect("a hold");
        let ran = d.run_due_maintenance(state).await;
        drop(d);
        assert!(ran.is_ok());
    }

    /// Three more rounds of everything that delivers or routes a Welcome: a
    /// full pass, a lookup of the inboxes MDK asks for, each answered with
    /// `inbox`, and a receive plane's pass. The inboxes looked up.
    async fn later_passes(p: &Publishing<'_>, inbox: &ScriptedRelay) -> Vec<String> {
        let lookup = Inboxes::default();
        *lookup.answers.lock().expect("answers") = vec![Some(endpoints(&[inbox])); 3];
        for _ in 0..3 {
            let mut d = p.host.drive().await.expect("a hold");
            let _ = p.resume(&mut d).await;
            drop(d);
            p.route_welcomes(&lookup)
                .await
                .unwrap_or_else(|_| panic!("a drive"));
            plane_pass(p.host, p.state).await;
        }
        lookup.asked.into_inner().expect("asked")
    }

    /// Whether MDK fails to forget a circle in `party`'s store, and to
    /// withdraw a Welcome.
    fn store_fails(party: &Party, forget: bool, withdraw: bool) {
        let (db, key) = (
            party.db_path(),
            StorageConfig::test_sqlcipher_key().expect("the test key"),
        );
        set_engine_write_fault_for_test(&db, &key, EngineWrite::ForgetGroup, forget)
            .expect("the fault is set or cleared");
        crate::nostr::mls::storage::set_stored_message_write_fault_for_test(&db, &key, withdraw)
            .expect("the fault is set or cleared");
    }

    /// What a create left: the circles the runtime and the store hold, the
    /// invitees a Welcome is on record for, and the Welcomes still owed.
    fn left_by_create(p: &Publishing<'_>, d: &mut Drive<'_>) -> [Option<usize>; 4] {
        use cgka_traits::storage::GroupStorage;
        [
            d.live_group_ids().map(|held| held.len()).ok(),
            p.host.store().list_groups().map(|held| held.len()).ok(),
            d.local(None, |rt| rt.welcome_delivery_outcomes(None, None))
                .map(|on_record| on_record.len())
                .ok(),
            d.local(None, |rt| rt.outstanding_welcome_deliveries())
                .map(|owed| owed.len())
                .ok(),
        ]
    }

    /// A create its caller refuses at either hook, or MDK refuses to make,
    /// leaves nothing: no circle, no Welcome owed, nothing sent then or by a
    /// later pass, no inbox looked up, and the invitee's Welcomes routed
    /// exactly as they were before it — nowhere, or to the list that was set.
    /// One whose circle cannot be forgotten leaves the circle, and still
    /// nothing of the rest; one whose Welcome cannot be withdrawn either
    /// leaves it owed and its invitee with no route, so that a pass that
    /// reads no row delivers nothing before a later hold withdraws it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_hook_refusal_forgets_the_group_and_sends_nothing() {
        for (refused_at, routed_before) in [
            ("relays", false),
            ("prepare", false),
            ("prepare", true),
            ("row", false),
            ("row", true),
            ("forget", false),
            ("forget", true),
            ("withdraw", false),
            ("withdraw", true),
        ] {
            let alice = Party::open();
            let bob = Party::open();
            let (relay, inbox, earlier) = (
                ScriptedRelay::start(),
                ScriptedRelay::start(),
                ScriptedRelay::start(),
            );
            let mut invited = key_package(&bob, &inbox).await;
            if refused_at == "prepare" {
                invited.bytes.truncate(8);
            }
            let routing = alice.host.routing();
            // A list that is not the one it is dialled by: put back as set.
            let before = endpoints(&[&earlier, &earlier]);
            if routed_before {
                routing.set_inbox(bob.id(), before.clone());
            }
            let (state, rows) = (a_state(), Rows::naming_none());
            let p = publishing(&alice, &state, &rows);
            let rows_asked = AtomicUsize::new(0);
            // The hook that refuses, and whether the circle outlives it and
            // its Welcome stays owed.
            let owed = refused_at == "withdraw";
            let (hook, kept) = match refused_at {
                "forget" | "withdraw" => ("row", true),
                other => (other, false),
            };

            let mut d = alice.host.drive().await.expect("a hold");
            let refused = p
                .create_circle(
                    &mut d,
                    crate::nostr::mls::host_tests::circle_request(
                        &endpoints(&[&relay]),
                        vec![invited],
                    ),
                    vec![(bob.id(), endpoints(&[&inbox]))],
                    &|_, _| {
                        if refused_at == "relays" {
                            return Err(CircleError::Mls("relays".to_owned()));
                        }
                        Ok(())
                    },
                    &|_| {
                        rows_asked.fetch_add(1, Ordering::Relaxed);
                        store_fails(&alice, kept, owed);
                        Err(CircleError::Mls("row".to_owned()))
                    },
                )
                .await;
            store_fails(&alice, false, false);
            if refused_at == "prepare" {
                assert!(
                    refused.is_err(),
                    "a circle was made of a KeyPackage cut short"
                );
            } else {
                assert!(
                    matches!(refused, Err(CircleError::Mls(at)) if at == hook),
                    "{refused_at}: the refusal is not the hook's"
                );
            }
            assert_eq!(
                rows_asked.load(Ordering::Relaxed),
                usize::from(hook == "row"),
                "{refused_at}"
            );

            let kept = Some(usize::from(kept));
            assert_eq!(
                left_by_create(&p, &mut d),
                [kept, kept, kept, Some(usize::from(owed))],
                "{refused_at}: the circles held and stored, the Welcomes on record and owed"
            );
            assert!(routing.group_subscriptions().is_empty(), "{refused_at}");
            drop(d);
            // Before any hold reads the rows.
            plane_pass(&alice.host, &state).await;

            assert!(
                later_passes(&p, &inbox).await.is_empty(),
                "{refused_at}: an inbox was looked up"
            );
            assert_eq!(
                relay.offers() + inbox.offers() + earlier.offers(),
                0,
                "{refused_at}: something was sent"
            );
            assert_eq!(
                routing.forget_inbox(&bob.id()),
                (routed_before && !owed).then_some(before),
                "{refused_at}: the invitee's route is not as it was"
            );
        }
    }

    /// A create refused once its invitees were routed leaves one who had no
    /// route with none, so a Welcome another circle still owes them goes
    /// again to the relays it was stored with.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_refused_create_leaves_another_circles_owed_welcome_to_be_sent() {
        let moved = Moved::new();
        let alice = Party::open_beside(moved.clocks(), Beside::default());
        let bob = Party::open();
        let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
        let request = |invited| {
            crate::nostr::mls::host_tests::circle_request(&endpoints(&[&relay]), vec![invited])
        };
        let invited = key_package(&bob, &inbox).await;
        inbox.on_publish(|event| {
            if event.kind == Kind::GiftWrap {
                Verdict::HangUp
            } else {
                Verdict::Keep
            }
        });
        let first = {
            let (state, rows) = (a_state(), Rows::default());
            let p = publishing(&alice, &state, &rows);
            let mut d = alice.host.drive().await.expect("a hold");
            let created = p
                .create_circle(
                    &mut d,
                    request(invited),
                    vec![(bob.id(), endpoints(&[&inbox]))],
                    &|_, _| Ok(()),
                    &|_| Ok(()),
                )
                .await
                .unwrap_or_else(|_| panic!("the first circle is created"));
            drop(d);
            assert_eq!(created.welcomes_sent, 0, "premise: its Welcome is owed");
            created.group_id
        };

        // The inbox route was held in memory only.
        let alice = alice
            .closed()
            .opened_beside(moved.clocks(), Beside::default());
        inbox.on_publish(|_| Verdict::Keep);
        let (state, rows) = (a_state(), Rows::default());
        let p = publishing(&alice, &state, &rows);
        let again = key_package(&bob, &inbox).await;
        let mut d = alice.host.drive().await.expect("a hold");
        let refused = p
            .create_circle(
                &mut d,
                request(again),
                vec![(bob.id(), endpoints(&[&inbox]))],
                &|_, _| Ok(()),
                &|_| Err(CircleError::Mls("row".to_owned())),
            )
            .await;
        drop(d);
        assert!(refused.is_err(), "premise: the second create is refused");

        for _ in 0..3 {
            moved.pass();
            moved.pass();
            let mut d = alice.host.drive().await.expect("a hold");
            let _ = p.resume(&mut d).await;
        }
        let mut d = alice.host.drive().await.expect("a hold");
        assert_eq!(
            welcome_states(&mut d, &first),
            vec![(bob.id(), WelcomeState::Sent)],
            "the first circle's Welcome was not sent again"
        );
        drop(d);
        assert_eq!(
            inbox
                .published()
                .iter()
                .filter(|event| event.kind == Kind::GiftWrap)
                .count(),
            1
        );
    }

    /// A create that stopped once its row was written, with nothing sent,
    /// sends its Welcomes from their records in the session after it: the
    /// first full pass finds the invitee's Welcome owed and unrouted, its
    /// inbox is looked up, and the pass after that sends it.
    ///
    /// Between the hook that writes the row and the send, a create writes
    /// nothing: what the store holds there is what the first step left.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_create_killed_after_its_row_sends_its_welcomes_at_the_next_drive() {
        let alice = Party::open();
        let bob = Party::open();
        let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
        let invited = key_package(&bob, &inbox).await;
        alice
            .host
            .routing()
            .set_inbox(bob.id(), endpoints(&[&inbox]));
        let group = alice
            .host
            .drive()
            .await
            .expect("a hold")
            .prepare_create_group(crate::nostr::mls::host_tests::circle_request(
                &endpoints(&[&relay]),
                vec![invited],
            ))
            .await
            .unwrap_or_else(|_| panic!("the circle is made"))
            .group_id;
        assert_eq!(inbox.offers(), 0, "premise: nothing was sent");

        // The inbox route was held in memory only.
        let alice = alice.reopened();
        let (state, rows) = (a_state(), Rows::naming_none());
        rows.name(&group);
        let p = publishing(&alice, &state, &rows);
        let lookup = Inboxes::default();
        *lookup.answers.lock().expect("answers") = vec![Some(endpoints(&[&inbox]))];
        let wraps = || {
            inbox
                .published()
                .iter()
                .filter(|event| event.kind == Kind::GiftWrap)
                .count()
        };

        let mut d = alice.host.drive().await.expect("a hold");
        let _ = p.resume(&mut d).await;
        assert_eq!(
            welcome_states(&mut d, &group),
            vec![(bob.id(), WelcomeState::Pending)],
            "the Welcome is not owed"
        );
        drop(d);
        assert_eq!(wraps(), 0, "a Welcome went where nothing routed it");
        p.route_welcomes(&lookup)
            .await
            .unwrap_or_else(|_| panic!("a drive"));
        assert_eq!(
            *lookup.asked.lock().expect("asked"),
            vec![bob.hex()],
            "the invitee's inbox was not looked up"
        );

        let mut d = alice.host.drive().await.expect("a hold");
        let _ = p.resume(&mut d).await;
        assert_eq!(
            welcome_states(&mut d, &group),
            vec![(bob.id(), WelcomeState::Sent)]
        );
        drop(d);
        assert_eq!(wraps(), 1, "the Welcome did not reach the inbox");
    }

    /// A circle made with its Welcome owed and nothing sent: what a create
    /// leaves when it stops between its two steps. The session after it,
    /// which routes the invitee's inbox nowhere, the circle, and the relays.
    async fn made_unsent(bob: &Party) -> (Party, GroupId, ScriptedRelay, ScriptedRelay) {
        let alice = Party::open();
        let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
        let invited = key_package(bob, &inbox).await;
        let group = alice
            .host
            .drive()
            .await
            .expect("a hold")
            .prepare_create_group(crate::nostr::mls::host_tests::circle_request(
                &endpoints(&[&relay]),
                vec![invited],
            ))
            .await
            .unwrap_or_else(|_| panic!("the circle is made"))
            .group_id;
        (alice.reopened(), group, relay, inbox)
    }

    /// A circle no row names sends its Welcome in no pass: a create that
    /// stopped before its row was written is told to nobody. The Welcome is
    /// withdrawn before a pass can deliver it, whether its invitee's inbox
    /// is routed or MDK owes a lookup for it, and no inbox is looked up.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_circle_no_row_names_sends_no_welcome() {
        for routed in [true, false] {
            let bob = Party::open();
            let (alice, group, relay, inbox) = made_unsent(&bob).await;
            let (state, rows) = (a_state(), Rows::naming_none());
            let p = publishing(&alice, &state, &rows);
            let first = Inboxes::default();
            *first.answers.lock().expect("answers") = vec![Some(endpoints(&[&inbox]))];
            if routed {
                alice
                    .host
                    .routing()
                    .set_inbox(bob.id(), endpoints(&[&inbox]));
            } else {
                // The lookup comes before any full pass.
                plane_pass(&alice.host, &state).await;
                p.route_welcomes(&first)
                    .await
                    .unwrap_or_else(|_| panic!("a drive"));
            }

            let mut asked = later_passes(&p, &inbox).await;
            asked.extend(first.asked.into_inner().expect("asked"));
            assert!(asked.is_empty(), "{routed}: an inbox was looked up");
            assert_eq!(
                relay.offers() + inbox.offers(),
                0,
                "{routed}: something was sent"
            );
            let mut d = alice.host.drive().await.expect("a hold");
            let told = welcome_states(&mut d, &group);
            drop(d);
            assert_eq!(
                told,
                vec![(bob.id(), WelcomeState::NotDeliverable)],
                "{routed}"
            );
        }
    }

    /// A Welcome no row names that cannot be withdrawn is delivered by no
    /// pass meanwhile: the pass reads as failed and runs no maintenance, and
    /// the next that can withdraws it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_welcome_no_row_names_that_cannot_be_withdrawn_is_not_delivered() {
        use crate::nostr::mls::storage::set_stored_message_write_fault_for_test;

        let bob = Party::open();
        let (alice, group, _relay, inbox) = made_unsent(&bob).await;
        alice
            .host
            .routing()
            .set_inbox(bob.id(), endpoints(&[&inbox]));
        let (state, rows) = (a_state(), Rows::naming_none());
        let p = publishing(&alice, &state, &rows);
        let (db, key) = (
            alice.db_path(),
            StorageConfig::test_sqlcipher_key().expect("the test key"),
        );
        let withdrawal_fails = |on: bool| {
            set_stored_message_write_fault_for_test(&db, &key, on)
                .expect("the fault is set or cleared");
        };

        let mut d = alice.host.drive().await.expect("a hold");
        withdrawal_fails(true);
        let passed = p.resume(&mut d).await;
        assert!(passed.errored, "the pass reads as made");
        assert_eq!(
            welcome_states(&mut d, &group),
            vec![(bob.id(), WelcomeState::Pending)],
            "premise: the Welcome was not withdrawn"
        );
        withdrawal_fails(false);
        assert_eq!(inbox.offers(), 0, "the Welcome was delivered");

        let _ = p.resume(&mut d).await;
        assert_eq!(
            welcome_states(&mut d, &group),
            vec![(bob.id(), WelcomeState::NotDeliverable)]
        );
        drop(d);
        assert_eq!(inbox.offers(), 0);
    }

    /// While the circle rows cannot be read a Welcome is neither delivered
    /// nor withdrawn, and no inbox is looked up for it; once they can be,
    /// the one a row names is routed and sent.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_welcome_waits_while_the_circle_rows_cannot_be_read() {
        let bob = Party::open();
        let (alice, group, _relay, inbox) = made_unsent(&bob).await;
        let (state, rows) = (a_state(), Rows::naming_none());
        rows.name(&group);
        rows.claim(None);
        let p = publishing(&alice, &state, &rows);
        let lookup = Inboxes::default();
        *lookup.answers.lock().expect("answers") = vec![Some(endpoints(&[&inbox])); 3];

        // MDK owes a lookup of the invitee's inbox, which finds it nowhere.
        plane_pass(&alice.host, &state).await;
        p.route_welcomes(&lookup)
            .await
            .unwrap_or_else(|_| panic!("a drive"));
        assert!(
            lookup.asked.lock().expect("asked").is_empty(),
            "an inbox was looked up"
        );
        alice
            .host
            .routing()
            .set_inbox(bob.id(), endpoints(&[&inbox]));
        for _ in 0..2 {
            let mut d = alice.host.drive().await.expect("a hold");
            let passed = p.resume(&mut d).await;
            let told = welcome_states(&mut d, &group);
            drop(d);
            assert!(passed.errored, "the pass reads as made");
            assert_eq!(told, vec![(bob.id(), WelcomeState::Pending)]);
        }
        assert_eq!(
            inbox.offers(),
            0,
            "a Welcome left while its rows were unread"
        );

        let _ = alice.host.routing().forget_inbox(&bob.id());
        rows.claim(Some(&[]));
        p.route_welcomes(&lookup)
            .await
            .unwrap_or_else(|_| panic!("a drive"));
        assert_eq!(*lookup.asked.lock().expect("asked"), vec![bob.hex()]);
        let mut d = alice.host.drive().await.expect("a hold");
        let passed = p.resume(&mut d).await;
        let told = welcome_states(&mut d, &group);
        drop(d);
        assert!(!passed.errored);
        assert_eq!(
            told,
            vec![(bob.id(), WelcomeState::Sent)],
            "the Welcome was not sent once its rows were read"
        );
    }

    /// While a Welcome is owed and the circle rows cannot say whether a row
    /// names its circle, nothing sets an invitee's inbox route: a create and
    /// an invite are refused with nothing asked of MDK, and a re-invite is
    /// not looked up.
    #[tokio::test(flavor = "multi_thread")]
    async fn no_inbox_is_routed_while_the_rows_cannot_say_whose_circle_a_welcome_owed_is_of() {
        let (bob, carol) = (Party::open(), Party::open());
        let (alice, owing, relay, inbox) = made_unsent(&bob).await;
        // A routing id of its own: the two circles are one account's.
        let group = found_at(&alice, [0x22; 32], &[&relay], vec![]).await;
        let (state, rows) = (a_state(), Rows::default());
        let p = publishing(&alice, &state, &rows);
        let package = || key_package(&carol, &inbox);
        owe_reinvite(
            &alice,
            &group,
            2,
            package().await,
            cgka_traits::storage::ReinviteRetry::default(),
        )
        .await;
        let lookup = Lookup::default();
        let hooks = AtomicUsize::new(0);
        let hooked = || {
            hooks.fetch_add(1, Ordering::Relaxed);
            Ok(())
        };
        rows.claim(None);

        let mut d = alice.host.drive().await.expect("a hold");
        let created = p
            .create_circle(
                &mut d,
                crate::nostr::mls::host_tests::circle_request(
                    &endpoints(&[&relay]),
                    vec![package().await],
                ),
                vec![(carol.id(), endpoints(&[&inbox]))],
                &|_, _| hooked(),
                &|_| hooked(),
            )
            .await;
        assert!(matches!(created, Err(CircleError::EngineHeld)));
        assert_eq!(hooks.load(Ordering::Relaxed), 0, "a hook was called");
        let invited = p
            .add_members(
                &mut d,
                &group,
                vec![(carol.id(), package().await, endpoints(&[&inbox]))],
            )
            .await;
        assert!(matches!(invited, Err(CircleError::EngineHeld)));
        assert!(
            d.live_group_ids().is_ok_and(|held| held.len() == 2),
            "a circle was made"
        );
        assert!(!listed(&d, &group, &carol.id()), "the invite was made");
        drop(d);
        let owed = p
            .reinvite(&lookup, 1_000_000)
            .await
            .unwrap_or_else(|_| panic!("a drive"));
        assert!(owed.is_empty(), "a re-invite was tried");
        assert_eq!(lookup.asked.load(Ordering::Acquire), 0);

        assert!(
            alice.host.routing().inbox_target(&carol.id()).is_err(),
            "an inbox was routed"
        );
        assert_eq!(inbox.offers(), 0, "something was sent");
        let mut d = alice.host.drive().await.expect("a hold");
        assert_eq!(
            welcome_states(&mut d, &owing),
            vec![(bob.id(), WelcomeState::Pending)],
            "the Welcome owed was withdrawn or sent"
        );
    }

    /// Whatever sets an invitee's inbox route first withdraws the Welcomes
    /// of circles no row names: a create, an invite and a re-invite that
    /// name the invitee of one leave it withdrawn before their own is
    /// routed, so the maintenance of no later hold delivers it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_welcome_no_row_names_is_withdrawn_before_its_invitee_is_routed_again() {
        for routed_by in ["create", "invite", "re-invite"] {
            let carol = Party::open();
            let (alice, unnamed, relay, inbox) = made_unsent(&carol).await;
            let group = found_at(&alice, [0x22; 32], &[&relay], vec![]).await;
            let (state, rows) = (a_state(), Rows::naming_none());
            rows.name(&group);
            let p = publishing(&alice, &state, &rows);
            let package = || key_package(&carol, &inbox);
            let to_carol = || vec![(carol.id(), endpoints(&[&inbox]))];

            match routed_by {
                "create" => {
                    let mut d = alice.host.drive().await.expect("a hold");
                    let created = p
                        .create_circle(
                            &mut d,
                            crate::nostr::mls::host_tests::circle_request_at(
                                [0x33; 32],
                                &endpoints(&[&relay]),
                                vec![package().await],
                            ),
                            to_carol(),
                            &|_, _| Ok(()),
                            &|made| {
                                rows.name(made);
                                Ok(())
                            },
                        )
                        .await
                        .unwrap_or_else(|_| panic!("the circle is created"));
                    drop(d);
                    assert_eq!(created.welcomes_sent, 1);
                }
                "invite" => {
                    let mut d = alice.host.drive().await.expect("a hold");
                    let invited = p
                        .add_members(
                            &mut d,
                            &group,
                            vec![(carol.id(), package().await, endpoints(&[&inbox]))],
                        )
                        .await
                        .unwrap_or_else(|_| panic!("the invite is asked"));
                    drop(d);
                    assert_eq!(invited.status, EvolutionStatus::Confirmed);
                }
                _ => {
                    owe_reinvite(
                        &alice,
                        &group,
                        2,
                        package().await,
                        cgka_traits::storage::ReinviteRetry::default(),
                    )
                    .await;
                    let lookup = Lookup::default();
                    *lookup.answers.lock().expect("answers") =
                        vec![Some((package().await, endpoints(&[&inbox])))];
                    let owed = p
                        .reinvite(&lookup, 1_000_000)
                        .await
                        .unwrap_or_else(|_| panic!("a drive"));
                    assert_eq!(results(owed), vec![ReinviteResult::Reissued]);
                }
            }

            let mut d = alice.host.drive().await.expect("a hold");
            let told = welcome_states(&mut d, &unnamed);
            drop(d);
            assert_eq!(
                told,
                vec![(carol.id(), WelcomeState::NotDeliverable)],
                "{routed_by}: the Welcome no row names is still owed"
            );
            for _ in 0..2 {
                plane_pass(&alice.host, &state).await;
            }
            assert!(
                inbox
                    .published()
                    .iter()
                    .filter(|event| event.kind == Kind::GiftWrap)
                    .count()
                    <= 1,
                "{routed_by}: a Welcome beside its own reached the inbox"
            );
        }
    }

    /// An inbox lookup that, once asked, waits to be let go on.
    struct GatedInbox {
        asked: tokio::sync::Notify,
        go_on: tokio::sync::Notify,
        found: Vec<TransportEndpoint>,
    }

    impl InboxLookup for GatedInbox {
        fn inbox<'a>(
            &'a self,
            _recipient: &'a str,
        ) -> Pin<Box<dyn Future<Output = Option<Vec<TransportEndpoint>>> + Send + 'a>> {
            Box::pin(async move {
                self.asked.notify_one();
                self.go_on.notified().await;
                Some(self.found.clone())
            })
        }
    }

    /// A route a lookup found is installed only once every Welcome owed is
    /// of a circle a row names: a create refused while the inbox was being
    /// looked up, whose circle could be neither forgotten nor its Welcome
    /// withdrawn, has that Welcome withdrawn first, and the invitee is sent
    /// only the Welcome of the circle the row names.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_welcome_left_owed_during_a_lookup_is_withdrawn_before_the_route_found_is_set() {
        use cgka_traits::storage::GroupStorage;

        let bob = Party::open();
        let (alice, named, relay, inbox) = made_unsent(&bob).await;
        let (state, rows) = (a_state(), Rows::naming_none());
        rows.name(&named);
        let p = publishing(&alice, &state, &rows);
        // MDK owes a lookup of the invitee's inbox.
        plane_pass(&alice.host, &state).await;

        let lookup = GatedInbox {
            asked: tokio::sync::Notify::new(),
            go_on: tokio::sync::Notify::new(),
            found: endpoints(&[&inbox]),
        };
        let invited = key_package(&bob, &inbox).await;
        let refused_meanwhile = async {
            lookup.asked.notified().await;
            let mut d = alice.host.drive().await.expect("a hold");
            let refused = p
                .create_circle(
                    &mut d,
                    crate::nostr::mls::host_tests::circle_request_at(
                        [0x33; 32],
                        &endpoints(&[&relay]),
                        vec![invited],
                    ),
                    vec![(bob.id(), endpoints(&[&inbox]))],
                    &|_, _| Ok(()),
                    &|_| {
                        store_fails(&alice, true, true);
                        Err(CircleError::Mls("row".to_owned()))
                    },
                )
                .await;
            store_fails(&alice, false, false);
            let left = left_by_create(&p, &mut d);
            drop(d);
            assert!(refused.is_err());
            assert_eq!(
                left,
                [Some(2); 4],
                "premise: both circles stand, each with its Welcome owed"
            );
            lookup.go_on.notify_one();
        };
        let (looked_up, ()) = tokio::join!(p.route_welcomes(&lookup), refused_meanwhile);
        assert!(looked_up.is_ok());
        for _ in 0..2 {
            plane_pass(&alice.host, &state).await;
        }

        let unnamed = alice
            .host
            .store()
            .list_groups()
            .unwrap_or_else(|_| panic!("the circles are listed"))
            .into_iter()
            .find(|group| *group != named)
            .expect("the circle that was not forgotten");
        let mut d = alice.host.drive().await.expect("a hold");
        let told = [&named, &unnamed].map(|group| welcome_states(&mut d, group));
        drop(d);
        assert_eq!(
            told,
            [
                vec![(bob.id(), WelcomeState::Sent)],
                vec![(bob.id(), WelcomeState::NotDeliverable)]
            ],
            "the Welcome of the circle a row names, and of the one none does"
        );
        assert_eq!(
            inbox
                .published()
                .iter()
                .filter(|event| event.kind == Kind::GiftWrap)
                .count(),
            1,
            "the gift wraps the invitee's inbox took"
        );
    }

    /// Once its row is written a create is never told as refused: a send MDK
    /// refuses is told as owed, the circle stands, and a later drive sends
    /// its Welcome.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_send_refused_once_the_row_is_written_is_owed_and_the_circle_stands() {
        let alice = Party::open();
        let bob = Party::open();
        let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
        let invited = key_package(&bob, &inbox).await;
        let (state, rows) = (a_state(), Rows::naming_none());
        let p = publishing(&alice, &state, &rows);
        let (db, key) = (
            alice.db_path(),
            StorageConfig::test_sqlcipher_key().expect("the test key"),
        );
        let send_fails = |on: bool| {
            set_table_read_fault_for_test(&db, &key, "cgka_transport_fanout", on)
                .expect("the fault is set or cleared");
        };
        let wraps = || {
            inbox
                .published()
                .iter()
                .filter(|event| event.kind == Kind::GiftWrap)
                .count()
        };

        let mut d = alice.host.drive().await.expect("a hold");
        let created = p
            .create_circle(
                &mut d,
                crate::nostr::mls::host_tests::circle_request(&endpoints(&[&relay]), vec![invited]),
                vec![(bob.id(), endpoints(&[&inbox]))],
                &|_, _| Ok(()),
                &|group| {
                    rows.name(group);
                    send_fails(true);
                    Ok(())
                },
            )
            .await;
        send_fails(false);
        let Ok(created) = created else {
            panic!("a circle whose row is written was told as refused");
        };
        assert!(created.send_owed, "premise: MDK refused the send");
        assert_eq!((created.welcomes_sent, created.welcomes_total), (0, 1));
        assert_eq!(created.unsent_recipients, vec![bob.id()]);
        assert!(d
            .live_group_ids()
            .is_ok_and(|held| held == [created.group_id.clone()]));
        assert_eq!(wraps(), 0);

        for _ in 0..3 {
            let _ = p.resume(&mut d).await;
        }
        assert_eq!(
            welcome_states(&mut d, &created.group_id),
            vec![(bob.id(), WelcomeState::Sent)]
        );
        drop(d);
        assert_eq!(wraps(), 1, "the Welcome did not reach the inbox");
    }

    /// Rows that override nothing answer `names` from their claims: a circle
    /// a row holds is named, another is not, and unread claims say neither.
    #[test]
    fn rows_name_a_circle_by_their_claims_and_say_neither_when_unread() {
        struct ClaimsOnly(Result<Vec<RoutingClaim>, RowsUnread>);
        impl CircleRows for ClaimsOnly {
            fn persist(
                &self,
                _rx: &mut Receive<'_>,
                _events: &[GroupEvent],
            ) -> Vec<LocationMessageResult> {
                Vec::new()
            }
            fn leave_asked_at(&self, _group: &GroupId) -> Result<Option<u64>, RowsUnread> {
                Ok(None)
            }
            fn mark_leave(
                &self,
                _group: &GroupId,
                _at_ms: u64,
                _successor: Option<[u8; 32]>,
            ) -> Result<(), RowsUnread> {
                Ok(())
            }
            fn end_leave(&self, _group: &GroupId) -> Result<(), RowsUnread> {
                Ok(())
            }
            fn routing_claims(&self) -> Result<Vec<RoutingClaim>, RowsUnread> {
                match &self.0 {
                    Ok(claims) => Ok(claims.clone()),
                    Err(RowsUnread) => Err(RowsUnread),
                }
            }
        }
        let (held, other) = (GroupId::new(vec![1; 32]), GroupId::new(vec![2; 32]));
        let rows = ClaimsOnly(Ok(vec![RoutingClaim {
            group_id: held.clone(),
            routing_id: [9; 32],
        }]));
        assert!(matches!(rows.names(&held), Ok(true)));
        assert!(matches!(rows.names(&other), Ok(false)));
        assert!(matches!(
            ClaimsOnly(Err(RowsUnread)).names(&held),
            Err(RowsUnread)
        ));
    }

    // ── Routes ───────────────────────────────────────────────────────────────

    /// The circle's routes `party` holds: each routing id and the relays it
    /// sends to.
    fn routes_of(party: &Party, group: &GroupId) -> Vec<(Vec<u8>, Vec<TransportEndpoint>)> {
        party
            .host
            .routing()
            .group_subscriptions()
            .into_iter()
            .filter(|held| held.group_id == *group)
            .map(|held| (held.transport_group_id, held.endpoints))
            .collect()
    }

    fn sent_to(relay: &ScriptedRelay, event: Option<&nostr::prelude::Event>) -> bool {
        let id = event.expect("the sealed event").id;
        relay.published().iter().any(|kept| kept.id == id)
    }

    /// Once a change of relays is acknowledged, the circle's next location
    /// and its next change go to the new relays, and nothing more to the one
    /// it dropped; made in the foreground, it holds nothing.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_confirmed_relay_change_sends_what_follows_to_the_new_relays() {
        let alice = Party::open();
        let bob = Party::open();
        let (relay, other, inbox) = (
            ScriptedRelay::start(),
            ScriptedRelay::start(),
            ScriptedRelay::start(),
        );
        let group = with_bob(&alice, &bob, &relay, &inbox).await;
        let (state, rows) = (a_state(), Rows::default());
        let p = publishing(&alice, &state, &rows);

        let mut d = alice.host.drive().await.expect("a hold");
        let changed = p
            .update_relays(&mut d, &group, vec![other.url().to_owned()])
            .await
            .unwrap_or_else(|_| panic!("the change is asked"));
        assert_eq!(changed.status, EvolutionStatus::Confirmed);
        assert_eq!(
            alice
                .host
                .notes()
                .stands(&group, ChangeNote::AwaitsForeground),
            Some(false)
        );
        assert_eq!(
            routes_of(&alice, &group),
            vec![(CIRCLE.to_vec(), endpoints(&[&other]))]
        );
        let on_dropped = relay.published().len();
        let (event, _, publish) = sealed(
            p.seal_location(&mut d, &group, a_fix(&alice), 0)
                .await
                .unwrap_or_else(|_| panic!("the seal is asked")),
        );
        assert_eq!(publish, LocationPublish::Accepted);
        let removed = p
            .remove_members(&mut d, &group, vec![bob.id()])
            .await
            .unwrap_or_else(|_| panic!("the removal is asked"));
        assert_eq!(removed.status, EvolutionStatus::Confirmed);
        drop(d);
        assert!(sent_to(&other, event.as_deref()));
        assert_eq!(
            other.published().len(),
            2,
            "the removal did not go to the new relay"
        );
        assert_eq!(
            relay.published().len(),
            on_dropped,
            "the dropped relay was sent to"
        );
    }

    /// Bob, a member, polls Alice's change of the circle's relays.
    async fn a_peer_relay_change(
        alice: &Party,
        bob: &Party,
        relay: &ScriptedRelay,
        group: &GroupId,
        other: &ScriptedRelay,
        state: &ReceiveState,
    ) {
        let (alices, rows) = (a_state(), Rows::default());
        let mut d = alice.host.drive().await.expect("a hold");
        let changed = publishing(alice, &alices, &rows)
            .update_relays(&mut d, group, vec![other.url().to_owned()])
            .await
            .unwrap_or_else(|_| panic!("the change is asked"));
        assert_eq!(changed.status, EvolutionStatus::Confirmed);
        drop(d);
        let commit = relay.published().last().cloned().expect("the change");
        let rows = Rows::default();
        let polled = publishing(bob, state, &rows)
            .ingest_for_poll(DriveMode::FinishOnly, &VerifiedEvent::from_local(commit))
            .await;
        assert!(polled.is_ok(), "the change is polled");
    }

    /// A member that applies another's change of the circle's relays in the
    /// foreground sends its next location to the new relays.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_peers_relay_change_reroutes_the_next_location() {
        let moved = Moved::new();
        let alice = Party::open();
        let (bob, relay, group) = a_circle_bob_joined(&alice, moved.clocks()).await;
        let other = ScriptedRelay::start();
        let (state, rows) = (a_state(), Rows::default());
        a_peer_relay_change(&alice, &bob, &relay, &group, &other, &state).await;
        moved.pass();
        let p = publishing(&bob, &state, &rows);

        let mut d = bob.host.drive().await.expect("a hold");
        let before = epoch(&d, &group);
        let _ = p.resume(&mut d).await;
        assert_eq!(epoch(&d, &group), before + 1, "premise: applied");
        assert_eq!(
            routes_of(&bob, &group),
            vec![(CIRCLE.to_vec(), endpoints(&[&other]))]
        );
        let on_dropped = relay.published().len();
        let (event, _, _) = sealed(
            p.seal_location(&mut d, &group, a_fix(&bob), 0)
                .await
                .unwrap_or_else(|_| panic!("the seal is asked")),
        );
        drop(d);
        assert!(sent_to(&other, event.as_deref()));
        assert_eq!(
            relay.published().len(),
            on_dropped,
            "the dropped relay was sent to"
        );
    }

    /// A change of relays applied away from the foreground — another's, or
    /// this device's acknowledged there — holds the circle's locations, and
    /// is what its card names, until a full drive; then they go to the new
    /// relays.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_relay_change_applied_away_holds_its_circle_until_a_full_drive() {
        for own in [false, true] {
            let (moved, uptime) = (Moved::new(), Arc::new(HandUptime::default()));
            let clocks = Clocks {
                uptime: uptime.clone(),
                ..moved.clocks()
            };
            let other = ScriptedRelay::start();
            let (state, rows) = (a_state(), Rows::default());
            let (party, relay, group) = if own {
                let alice = Party::open_beside(clocks, Beside::default());
                let relay = ScriptedRelay::start();
                let group = found(&alice, &[&relay], vec![]).await;
                relay.on_publish(|_| Verdict::HangUp);
                let mut d = alice.host.drive().await.expect("a hold");
                let changed = publishing(&alice, &state, &rows)
                    .update_relays(&mut d, &group, vec![other.url().to_owned()])
                    .await
                    .unwrap_or_else(|_| panic!("the change is asked"));
                assert_eq!(changed.status, EvolutionStatus::Unresolved);
                drop(d);
                relay.on_publish(|_| Verdict::Keep);
                (alice, relay, group)
            } else {
                let alice = Party::open();
                let (bob, relay, group) = a_circle_bob_joined(&alice, clocks).await;
                a_peer_relay_change(&alice, &bob, &relay, &group, &other, &state).await;
                (bob, relay, group)
            };
            moved.pass();
            uptime.advance(std::time::Duration::from_mins(1));
            let p = publishing(&party, &state, &rows);
            let awaits = || {
                party
                    .host
                    .notes()
                    .stands(&group, ChangeNote::AwaitsForeground)
            };

            let mut d = finish_only(&party).await;
            let before = epoch(&d, &group);
            let _ = p.resume(&mut d).await;
            assert_eq!(epoch(&d, &group), before + 1, "premise: applied");
            assert_eq!(awaits(), Some(true), "own: {own}");
            assert_eq!(p.send_held(&mut d, &group), SendHeld::AwaitsForeground);
            assert_eq!(
                p.circle_recovery(&mut d, &group).ok().flatten(),
                Some(RecoveryCause::AwaitsForeground)
            );
            let held = p
                .seal_location(&mut d, &group, a_fix(&party), 0)
                .await
                .unwrap_or_else(|_| panic!("the seal is asked"));
            assert_eq!(deferred(&held), Some(SendHeld::AwaitsForeground));
            drop(d);

            let mut d = party.host.drive().await.expect("a hold");
            let _ = p.resume(&mut d).await;
            assert_eq!(awaits(), Some(false));
            drop(d);
            let on_dropped = relay.published().len();
            let mut d = finish_only(&party).await;
            assert_eq!(p.send_held(&mut d, &group), SendHeld::Nothing);
            let (event, _, _) = sealed(
                p.seal_location(&mut d, &group, a_fix(&party), 0)
                    .await
                    .unwrap_or_else(|_| panic!("the seal is asked")),
            );
            drop(d);
            assert!(sent_to(&other, event.as_deref()));
            assert_eq!(relay.published().len(), on_dropped);
        }
    }

    /// Away from the foreground, a circle whose route is not what its
    /// routing component lists is held, whether or not that was written
    /// down; a full drive routes it again.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_route_its_component_does_not_list_holds_the_circle_away_from_the_foreground() {
        let alice = Party::open();
        let (relay, other) = (ScriptedRelay::start(), ScriptedRelay::start());
        let group = found(&alice, &[&relay], vec![]).await;
        let (state, rows) = (a_state(), Rows::default());
        let p = publishing(&alice, &state, &rows);
        alice.host.routing().set_circle(
            CIRCLE.to_vec(),
            Some(CircleRoute {
                group: group.clone(),
                relays: endpoints(&[&other]),
                retained_since: None,
            }),
        );

        let mut d = finish_only(&alice).await;
        assert_eq!(p.send_held(&mut d, &group), SendHeld::AwaitsForeground);
        drop(d);
        assert_eq!(
            alice
                .host
                .notes()
                .stands(&group, ChangeNote::AwaitsForeground),
            Some(false),
            "premise: nothing written"
        );
        let mut d = alice.host.drive().await.expect("a hold");
        let _ = p.resume(&mut d).await;
        drop(d);
        assert_eq!(
            routes_of(&alice, &group),
            vec![(CIRCLE.to_vec(), endpoints(&[&relay]))]
        );
        let mut d = finish_only(&alice).await;
        assert_eq!(p.send_held(&mut d, &group), SendHeld::Nothing);
        drop(d);
    }

    /// A relay change whose note could not be written away from the
    /// foreground holds its circle there, and the next location a full hold
    /// seals goes to the new relays, before any full drive.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_relay_change_left_unnoted_is_routed_by_the_next_full_seal() {
        let (moved, uptime) = (Moved::new(), Arc::new(HandUptime::default()));
        let clocks = Clocks {
            uptime: uptime.clone(),
            ..moved.clocks()
        };
        let notes = Arc::new(Unnoted::default());
        let alice = Party::open_beside(
            clocks,
            Beside {
                notes: notes.clone(),
                ..Beside::default()
            },
        );
        let (relay, other) = (ScriptedRelay::start(), ScriptedRelay::start());
        let group = found(&alice, &[&relay], vec![]).await;
        let (state, rows) = (a_state(), Rows::default());
        let p = publishing(&alice, &state, &rows);
        relay.on_publish(|_| Verdict::HangUp);
        let mut d = alice.host.drive().await.expect("a hold");
        let changed = p
            .update_relays(&mut d, &group, vec![other.url().to_owned()])
            .await
            .unwrap_or_else(|_| panic!("the change is asked"));
        assert_eq!(changed.status, EvolutionStatus::Unresolved);
        drop(d);
        relay.on_publish(|_| Verdict::Keep);
        moved.pass();
        uptime.advance(std::time::Duration::from_mins(1));
        notes.unwritten.store(true, Ordering::Release);

        let mut d = finish_only(&alice).await;
        let before = epoch(&d, &group);
        let _ = p.resume(&mut d).await;
        assert_eq!(epoch(&d, &group), before + 1, "premise: applied");
        assert_eq!(p.send_held(&mut d, &group), SendHeld::AwaitsForeground);
        drop(d);
        assert_eq!(
            routes_of(&alice, &group),
            vec![(CIRCLE.to_vec(), endpoints(&[&relay]))],
            "premise: the route stayed"
        );

        let on_dropped = relay.published().len();
        let mut d = alice.host.drive().await.expect("a hold");
        let (event, _, _) = sealed(
            p.seal_location(&mut d, &group, a_fix(&alice), 0)
                .await
                .unwrap_or_else(|_| panic!("the seal is asked")),
        );
        drop(d);
        assert!(sent_to(&other, event.as_deref()));
        assert_eq!(
            relay.published().len(),
            on_dropped,
            "the dropped relay was sent to"
        );
    }

    /// An entry of a circle's relays Haven does not dial is left out of its
    /// route, the rest kept, and holds nothing.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_relay_haven_does_not_dial_is_left_out_of_the_route_and_the_rest_kept() {
        let alice = Party::open();
        let (relay, other) = (ScriptedRelay::start(), ScriptedRelay::start());
        let group = found(&alice, &[&relay], vec![]).await;
        let (state, rows) = (a_state(), Rows::default());
        let p = publishing(&alice, &state, &rows);

        let mut d = alice.host.drive().await.expect("a hold");
        let changed = p
            .update_relays(
                &mut d,
                &group,
                vec![other.url().to_owned(), "wss://10.0.0.1".to_owned()],
            )
            .await
            .unwrap_or_else(|_| panic!("the change is asked"));
        assert_eq!(changed.status, EvolutionStatus::Confirmed);
        drop(d);
        assert_eq!(
            routes_of(&alice, &group),
            vec![(CIRCLE.to_vec(), endpoints(&[&other]))]
        );
        let mut d = finish_only(&alice).await;
        assert_eq!(p.send_held(&mut d, &group), SendHeld::Nothing);
        let (event, _, publish) = sealed(
            p.seal_location(&mut d, &group, a_fix(&alice), 0)
                .await
                .unwrap_or_else(|_| panic!("the seal is asked")),
        );
        drop(d);
        assert_eq!(publish, LocationPublish::Accepted);
        assert!(sent_to(&other, event.as_deref()));
    }

    /// At an open every live circle is routed as its routing component
    /// lists, before anything can be sent.
    #[tokio::test(flavor = "multi_thread")]
    async fn every_live_circle_is_routed_at_the_open() {
        let alice = Party::open();
        let relay = ScriptedRelay::start();
        let group = found(&alice, &[&relay], vec![]).await;
        let alice = alice.reopened();
        assert_eq!(
            routes_of(&alice, &group),
            vec![(CIRCLE.to_vec(), endpoints(&[&relay]))]
        );
    }

    /// A circle joined on the user's consent is routed by the join itself,
    /// as its routing component lists.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_circle_joined_is_routed_by_its_join() {
        let (alice, bob) = (Party::open(), Party::open());
        let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
        let group = with_bob(&alice, &bob, &relay, &inbox).await;
        let wrap = VerifiedEvent::from_local(inbox.published()[0].clone());
        assert!(routes_of(&bob, &group).is_empty(), "premise: no route yet");

        let mut rx = bob
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        let joined = crate::nostr::mls::accept_welcome(&mut rx, &bob.host, &a_state(), &wrap).await;
        drop(rx);
        assert!(joined.is_ok(), "the Welcome is handed to the runtime");
        assert_eq!(
            routes_of(&bob, &group),
            vec![(CIRCLE.to_vec(), endpoints(&[&relay]))]
        );
    }

    /// A circle this device forgot has no route.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_forgotten_circle_has_no_route() {
        let alice = Party::open();
        let relay = ScriptedRelay::start();
        let group = found(&alice, &[&relay], vec![]).await;
        let (state, rows) = (a_state(), Rows::default());
        let p = publishing(&alice, &state, &rows);

        let mut d = alice.host.drive().await.expect("a hold");
        assert!(d
            .local(Some(&group), |rt| rt.forget_group_local(&group))
            .unwrap_or(false));
        let _ = p.resume(&mut d).await;
        drop(d);
        assert!(routes_of(&alice, &group).is_empty());
    }

    /// Alice's own circle, routed by `[1; 32]` on `own`, and Bob's with her
    /// in it, routed by `[2; 32]` on `relay`.
    struct Two {
        alice: Party,
        bob: Party,
        moved: Moved,
        own: ScriptedRelay,
        relay: ScriptedRelay,
        mine: GroupId,
        theirs: GroupId,
    }

    async fn two_circles() -> Two {
        two_circles_on(None).await
    }

    /// [`two_circles`], Alice's uptime on `uptime` when one is given.
    async fn two_circles_on(uptime: Option<Arc<HandUptime>>) -> Two {
        let moved = Moved::new();
        let clocks = uptime.map_or_else(
            || moved.clocks(),
            |uptime| Clocks {
                uptime,
                ..moved.clocks()
            },
        );
        let alice = Party::open_beside(clocks, Beside::default());
        let bob = Party::open();
        let (own, relay, inbox) = (
            ScriptedRelay::start(),
            ScriptedRelay::start(),
            ScriptedRelay::start(),
        );
        let mine = found_at(&alice, [1; 32], &[&own], vec![]).await;
        let invited = key_package(&alice, &inbox).await;
        bob.host
            .routing()
            .set_inbox(alice.id(), endpoints(&[&inbox]));
        let theirs = found_at(&bob, [2; 32], &[&relay], vec![invited]).await;
        let wrap = VerifiedEvent::from_local(inbox.published()[0].clone());
        let mut rx = alice
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        let joined =
            crate::nostr::mls::accept_welcome(&mut rx, &alice.host, &a_state(), &wrap).await;
        drop(rx);
        assert!(joined.is_ok(), "premise: Alice joined");
        Two {
            alice,
            bob,
            moved,
            own,
            relay,
            mine,
            theirs,
        }
    }

    /// Bob moves his circle onto `onto`; Alice takes the move in, in a full
    /// drive, with `rows`.
    async fn moved_onto(two: &Two, onto: [u8; 32], rows: &Rows) {
        let (bobs, bob_rows) = (a_state(), Rows::default());
        let routing =
            NostrRoutingV1::new(onto, vec![two.relay.url().to_owned()]).expect("a routing");
        let intent = SendIntent::UpdateAppComponents {
            group_id: two.theirs.clone(),
            updates: vec![AppComponentData {
                component_id: NOSTR_ROUTING_COMPONENT_ID,
                data: encode_nostr_routing_v1(&routing).expect("encodes"),
            }],
        };
        let mut d = two.bob.host.drive().await.expect("a hold");
        let made = publishing(&two.bob, &bobs, &bob_rows)
            .make(&mut d, &two.theirs, intent, &[])
            .await
            .unwrap_or_else(|_| panic!("the move is asked"));
        assert_eq!(made.status, EvolutionStatus::Confirmed);
        drop(d);
        let commit = two.relay.published().last().cloned().expect("the move");
        let state = a_state();
        let p = publishing(&two.alice, &state, rows);
        let polled = p
            .ingest_for_poll(DriveMode::FinishOnly, &VerifiedEvent::from_local(commit))
            .await;
        assert!(polled.is_ok(), "the move is polled");
        two.moved.pass();
        let mut d = two.alice.host.drive().await.expect("a hold");
        let before = epoch(&d, &two.theirs);
        let _ = p.resume(&mut d).await;
        assert_eq!(epoch(&d, &two.theirs), before + 1, "premise: applied");
        drop(d);
    }

    /// Asserts each of `groups` held by a routing collision: no route,
    /// nothing sealed or sent, the card naming it.
    async fn held_by_collision(two: &Two, rows: &Rows, groups: &[&GroupId]) {
        let state = a_state();
        let p = publishing(&two.alice, &state, rows);
        let sent = (two.own.published().len(), two.relay.published().len());
        let mut d = two.alice.host.drive().await.expect("a hold");
        for group in groups {
            assert!(routes_of(&two.alice, group).is_empty(), "a route stands");
            assert_eq!(p.send_held(&mut d, group), SendHeld::RoutingCollision);
            assert_eq!(
                p.circle_recovery(&mut d, group).ok().flatten(),
                Some(RecoveryCause::RoutingCollision)
            );
            let held = p
                .seal_location(&mut d, group, a_fix(&two.alice), 0)
                .await
                .unwrap_or_else(|_| panic!("the seal is asked"));
            assert_eq!(deferred(&held), Some(SendHeld::RoutingCollision));
        }
        drop(d);
        let now = (two.own.published().len(), two.relay.published().len());
        assert_eq!(now, sent, "something was sent");
    }

    /// `group` is forgotten on this device and its route brought to that,
    /// as the session's owner does when a leave ends.
    async fn forgotten(two: &Two, group: &GroupId) {
        let mut d = two.alice.host.drive().await.expect("a hold");
        assert!(d
            .local(Some(group), |rt| rt.forget_group_local(group))
            .unwrap_or(false));
        reroute(&**d, &two.alice.host, &[], group);
        drop(d);
    }

    /// After a full drive with `rows`, and a route refresh of each of
    /// `groups` with nothing colliding, each is still held by the collision.
    async fn still_held(two: &Two, rows: &Rows, groups: &[&GroupId]) {
        let state = a_state();
        let p = publishing(&two.alice, &state, rows);
        let mut d = two.alice.host.drive().await.expect("a hold");
        let _ = p.resume(&mut d).await;
        for group in groups {
            reroute(&**d, &two.alice.host, &[], group);
        }
        drop(d);
        for group in groups {
            assert_eq!(
                two.alice
                    .host
                    .notes()
                    .stands(group, ChangeNote::RoutingCollision),
                Some(true)
            );
        }
        held_by_collision(two, rows, groups).await;
    }

    /// A peer's move of a circle onto the routing id of another circle of
    /// this device holds both, and the one moved stays held once the other
    /// is left.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_circle_moved_onto_another_circles_routing_id_holds_both_and_one_left_frees_none() {
        let two = two_circles().await;
        let rows = Rows::default();
        moved_onto(&two, [1; 32], &rows).await;
        held_by_collision(&two, &rows, &[&two.mine, &two.theirs]).await;

        forgotten(&two, &two.mine).await;
        still_held(&two, &rows, &[&two.theirs]).await;
    }

    /// A circle this device holds stays held once a newcomer that collided
    /// with its routing id is left — the newcomer joined by a Welcome naming
    /// the id, or moved onto it: the engine routes the id to neither then.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_circle_stays_held_once_a_newcomer_on_its_routing_id_is_left() {
        for welcome in [true, false] {
            let two = two_circles().await;
            let rows = Rows::default();
            let newcomer = if welcome {
                let carol = Party::open();
                let (hers, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
                let invited = key_package(&two.alice, &inbox).await;
                carol
                    .host
                    .routing()
                    .set_inbox(two.alice.id(), endpoints(&[&inbox]));
                let group = found_at(&carol, [2; 32], &[&hers], vec![invited]).await;
                let wrap = VerifiedEvent::from_local(inbox.published()[0].clone());
                let mut rx = two
                    .alice
                    .host
                    .receive(DriveMode::FinishOnly)
                    .await
                    .expect("a hold");
                let joined =
                    crate::nostr::mls::accept_welcome(&mut rx, &two.alice.host, &a_state(), &wrap)
                        .await;
                drop(rx);
                assert!(joined.is_ok(), "premise: Alice joined Carol's circle");
                group
            } else {
                let state = a_state();
                let p = publishing(&two.alice, &state, &rows);
                let routing = NostrRoutingV1::new([2; 32], vec![two.own.url().to_owned()])
                    .expect("a routing");
                let intent = SendIntent::UpdateAppComponents {
                    group_id: two.mine.clone(),
                    updates: vec![AppComponentData {
                        component_id: NOSTR_ROUTING_COMPONENT_ID,
                        data: encode_nostr_routing_v1(&routing).expect("encodes"),
                    }],
                };
                let mut d = two.alice.host.drive().await.expect("a hold");
                let made = p
                    .make(&mut d, &two.mine, intent, &[])
                    .await
                    .unwrap_or_else(|_| panic!("the move is asked"));
                drop(d);
                assert_eq!(made.status, EvolutionStatus::Confirmed, "premise: moved");
                two.mine.clone()
            };
            held_by_collision(&two, &rows, &[&two.theirs, &newcomer]).await;

            forgotten(&two, &newcomer).await;
            still_held(&two, &rows, &[&two.theirs]).await;
        }
    }

    /// A move onto a routing id the rows say another circle held of late
    /// holds both, and neither is freed by a route refresh, with the rows or
    /// without them, nor once the rows no longer hold it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_move_onto_another_circles_earlier_routing_id_holds_both_after_its_claim_is_gone() {
        let two = two_circles().await;
        let rows = Rows::default();
        rows.claim(Some(&[([1; 32], &two.mine), ([3; 32], &two.mine)]));
        moved_onto(&two, [3; 32], &rows).await;
        held_by_collision(&two, &rows, &[&two.mine, &two.theirs]).await;
        still_held(&two, &rows, &[&two.mine, &two.theirs]).await;

        rows.claim(Some(&[([1; 32], &two.mine)]));
        still_held(&two, &rows, &[&two.mine, &two.theirs]).await;
    }

    /// A move onto the routing id of a circle the rows hold and the
    /// runtime does not (quarantined) holds the moved circle, and only it,
    /// after the claim is gone too.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_move_onto_a_quarantined_circles_routing_id_holds_it() {
        let two = two_circles().await;
        let rows = Rows::default();
        let quarantined = GroupId::new(vec![0x71; 32]);
        rows.claim(Some(&[([4; 32], &quarantined)]));
        moved_onto(&two, [4; 32], &rows).await;
        held_by_collision(&two, &rows, &[&two.theirs]).await;
        let state = a_state();
        let p = publishing(&two.alice, &state, &rows);
        let mut d = two.alice.host.drive().await.expect("a hold");
        assert_eq!(p.send_held(&mut d, &two.mine), SendHeld::Nothing);
        drop(d);

        rows.claim(Some(&[]));
        still_held(&two, &rows, &[&two.theirs]).await;
    }

    /// Rows that cannot say what they hold hold every circle, and a
    /// collision stays once they can.
    #[tokio::test(flavor = "multi_thread")]
    async fn rows_that_cannot_be_read_hold_every_circle_and_end_no_collision() {
        let two = two_circles().await;
        let rows = Rows::default();
        rows.claim(None);
        let state = a_state();
        let p = publishing(&two.alice, &state, &rows);
        let mut d = two.alice.host.drive().await.expect("a hold");
        for group in [&two.mine, &two.theirs] {
            assert_eq!(p.send_held(&mut d, group), SendHeld::RoutingCollision);
        }
        drop(d);

        rows.claim(Some(&[]));
        moved_onto(&two, [1; 32], &rows).await;
        forgotten(&two, &two.mine).await;
        rows.claim(None);
        still_held(&two, &rows, &[&two.theirs]).await;
        rows.claim(Some(&[]));
        still_held(&two, &rows, &[&two.theirs]).await;
    }

    /// A roster change folded in a drive that may make no change withdraws
    /// the Welcomes it leaves unwanted.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_roster_change_folded_away_from_the_foreground_withdraws_what_it_leaves_unwanted() {
        let (moved, uptime) = (Moved::new(), Arc::new(HandUptime::default()));
        let clocks = Clocks {
            uptime: uptime.clone(),
            ..moved.clocks()
        };
        let alice = Party::open_beside(clocks, Beside::default());
        let bob = Party::open();
        let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
        let invited = key_package(&bob, &inbox).await;
        inbox.on_publish(|event| {
            if event.kind == Kind::GiftWrap {
                Verdict::HangUp
            } else {
                Verdict::Keep
            }
        });
        alice
            .host
            .routing()
            .set_inbox(bob.id(), endpoints(&[&inbox]));
        let group = found(&alice, &[&relay], vec![invited]).await;
        let (state, rows) = (a_state(), Rows::default());
        let p = publishing(&alice, &state, &rows);

        relay.on_publish(|_| Verdict::HangUp);
        let mut d = alice.host.drive().await.expect("a hold");
        let removed = p
            .remove_members(&mut d, &group, vec![bob.id()])
            .await
            .unwrap_or_else(|_| panic!("the removal is asked"));
        assert_eq!(removed.status, EvolutionStatus::Unresolved);
        drop(d);

        relay.on_publish(|_| Verdict::Keep);
        moved.pass();
        uptime.advance(std::time::Duration::from_mins(1));
        let mut d = finish_only(&alice).await;
        let _ = p.resume(&mut d).await;
        assert!(!listed(&d, &group, &bob.id()), "premise: acknowledged");
        assert_eq!(
            welcome_states(&mut d, &group),
            vec![(bob.id(), WelcomeState::NotDeliverable)]
        );
        drop(d);
    }

    // ── Locations ────────────────────────────────────────────────────────────

    #[tokio::test(flavor = "multi_thread")]
    async fn a_location_is_told_as_its_relays_answered_and_never_kept() {
        for (verdict, told) in [
            (0, LocationPublish::Accepted),
            (1, LocationPublish::Refused),
            (2, LocationPublish::Unreachable),
        ] {
            let alice = Party::open();
            let relay = ScriptedRelay::start();
            let group = found(&alice, &[&relay], vec![]).await;
            relay.on_publish(move |_| match verdict {
                0 => Verdict::Keep,
                1 => Verdict::Refuse("blocked: not here".to_owned()),
                _ => Verdict::HangUp,
            });
            let (state, rows) = (a_state(), Rows::default());
            let p = publishing(&alice, &state, &rows);
            let mut rx = alice
                .host
                .receive(DriveMode::FinishOnly)
                .await
                .expect("a hold");
            let fix = p
                .seal_location(&mut rx, &group, a_fix(&alice), 0)
                .await
                .unwrap_or_else(|_| panic!("the seal is asked"));
            assert_eq!(sealed(fix).2, told);
            let kept = alice
                .host
                .store()
                .list_outbound_fanouts_for_group(&group)
                .unwrap_or_else(|_| panic!("the records are read"))
                .iter()
                .filter(|row| row.application_message().is_some())
                .count();
            assert_eq!(kept, 0, "a location was kept");
            drop(rx);
        }
    }

    /// Haven's rows for a store that stops answering for MDK's leave requests
    /// between a seal's first read of them and its later ones: readable from
    /// where the rows are asked for a leave, unread from where they are asked
    /// for the routing ids.
    struct LeavesUnreadLater {
        rows: Rows,
        db: std::path::PathBuf,
        unread: Mutex<bool>,
    }

    impl LeavesUnreadLater {
        fn of(party: &Party) -> Self {
            Self {
                rows: Rows::default(),
                db: party.db_path(),
                unread: Mutex::new(false),
            }
        }

        fn set(&self, unread: bool) {
            let mut is_unread = self.unread.lock().expect("the fault");
            if *is_unread != unread {
                let key = StorageConfig::test_sqlcipher_key().expect("the test key");
                set_table_read_fault_for_test(&self.db, &key, "cgka_leave_requests", unread)
                    .expect("the fault is set or cleared");
                *is_unread = unread;
            }
        }
    }

    impl CircleRows for LeavesUnreadLater {
        fn persist(
            &self,
            rx: &mut Receive<'_>,
            events: &[GroupEvent],
        ) -> Vec<LocationMessageResult> {
            self.rows.persist(rx, events)
        }

        fn leave_asked_at(&self, group: &GroupId) -> Result<Option<u64>, RowsUnread> {
            self.set(false);
            self.rows.leave_asked_at(group)
        }

        fn mark_leave(
            &self,
            group: &GroupId,
            at_ms: u64,
            successor: Option<[u8; 32]>,
        ) -> Result<(), RowsUnread> {
            self.rows.mark_leave(group, at_ms, successor)
        }

        fn end_leave(&self, group: &GroupId) -> Result<(), RowsUnread> {
            self.rows.end_leave(group)
        }

        fn routing_claims(&self) -> Result<Vec<RoutingClaim>, RowsUnread> {
            self.set(true);
            self.rows.routing_claims()
        }
    }

    /// A store that cannot say whether a member's departure is due holds the
    /// circle's locations as one that says it is: nothing is sealed, nothing
    /// is offered, and the circle is told why. Once it answers, the location
    /// goes.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_departure_that_cannot_be_read_holds_the_seal() {
        let alice = Party::open();
        let relay = ScriptedRelay::start();
        let group = found(&alice, &[&relay], vec![]).await;
        let (state, rows) = (a_state(), LeavesUnreadLater::of(&alice));
        let p = Publishing {
            host: &alice.host,
            state: &state,
            circles: &rows,
        };
        let offers = relay.offers();
        let mut d = alice.host.drive().await.expect("a hold");

        assert_eq!(p.send_held(&mut d, &group), SendHeld::DepartureDue);
        assert!(
            d.local(None, |rt| rt
                .scheduled_self_remove_auto_commit_delay_ms(&group))
                .is_err(),
            "premise: the departure cannot be read"
        );
        rows.set(false);
        let held = p
            .seal_location(&mut d, &group, a_fix(&alice), 0)
            .await
            .unwrap_or_else(|_| panic!("the seal is asked"));
        assert_eq!(deferred(&held), Some(SendHeld::DepartureDue));
        assert_eq!(relay.offers(), offers, "a location left the device");

        rows.set(false);
        let answered = Rows::default();
        let sent = publishing(&alice, &state, &answered)
            .seal_location(&mut d, &group, a_fix(&alice), 0)
            .await
            .unwrap_or_else(|_| panic!("the seal is asked"));
        assert_eq!(sealed(sent).2, LocationPublish::Accepted);
        drop(d);
    }

    // ── Leaving ──────────────────────────────────────────────────────────────

    #[tokio::test(flavor = "multi_thread")]
    async fn a_leave_holds_every_seal_and_ends_only_at_its_bound() {
        let alice = Party::open();
        let (bob, relay, group) = a_circle_bob_joined(&alice, Moved::new().clocks()).await;
        let (state, rows) = (a_state(), Rows::default());
        let p = publishing(&bob, &state, &rows);
        let at = 1_000_000_u64;

        let mut d = bob.host.drive().await.expect("a hold");
        let left = p
            .leave(&mut d, &group, at)
            .await
            .unwrap_or_else(|_| panic!("the leave is asked"));
        assert_eq!(left.status, LeaveStatus::Proposed);
        assert_eq!(*rows.leave.lock().expect("rows"), Some(at));
        let held = p
            .seal_location(&mut d, &group, a_fix(&bob), 0)
            .await
            .unwrap_or_else(|_| panic!("the seal is asked"));
        assert_eq!(deferred(&held), Some(SendHeld::Leaving));
        let offers = relay.offers();
        let inside = p
            .resume_leave(&mut d, &group, at + LEAVE_BOUND_MS - 1)
            .await
            .unwrap_or_else(|_| panic!("the leave carries on"));
        assert_ne!(inside.status, LeaveStatus::Completed);
        assert_eq!(relay.offers(), offers, "the leave was asked twice");
        assert_eq!(*rows.ended.lock().expect("rows"), 0);
        let past = p
            .resume_leave(&mut d, &group, at + LEAVE_BOUND_MS)
            .await
            .unwrap_or_else(|_| panic!("the leave ends"));
        assert_eq!(past.status, LeaveStatus::Completed);
        assert_eq!(*rows.ended.lock().expect("rows"), 1);
        let after = p
            .resume_leave(&mut d, &group, at + LEAVE_BOUND_MS)
            .await
            .unwrap_or_else(|_| panic!("nothing to carry on"));
        assert_eq!(after.status, LeaveStatus::NotLeaving);
        drop(d);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_leave_asked_ahead_of_a_clock_set_back_or_from_a_circle_of_one_ends_at_once() {
        let alice = Party::open();
        let (bob, _relay, group) = a_circle_bob_joined(&alice, Moved::new().clocks()).await;
        let (state, rows) = (a_state(), Rows::default());
        let p = publishing(&bob, &state, &rows);
        let at = 10 * LEAVE_BOUND_MS;
        *rows.leave.lock().expect("rows") = Some(at);
        let mut d = bob.host.drive().await.expect("a hold");
        let ahead = p
            .resume_leave(&mut d, &group, at - LEAVE_BOUND_MS - 1)
            .await
            .unwrap_or_else(|_| panic!("the leave ends"));
        assert_eq!(ahead.status, LeaveStatus::Completed);
        drop(d);

        let carol = Party::open();
        let alone = found(&carol, &[&ScriptedRelay::start()], vec![]).await;
        let rows = Rows::default();
        let p = publishing(&carol, &state, &rows);
        let mut d = carol.host.drive().await.expect("a hold");
        let left = p
            .leave(&mut d, &alone, at)
            .await
            .unwrap_or_else(|_| panic!("the leave ends"));
        assert_eq!(left.status, LeaveStatus::Completed);
        assert_eq!(*rows.ended.lock().expect("rows"), 1);
        drop(d);
    }

    /// A leave whose circle's roster or admins cannot be read is refused
    /// before it is marked: the circle is not held as being left, and
    /// nothing is sent.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_leave_whose_roster_cannot_be_read_is_refused_unmarked() {
        // The roster is the circle's record; its admins are read from its
        // MLS state, loaded afresh once the cache's generation is unread.
        for unread in [
            &["cgka_groups"][..],
            &["cgka_openmls_write_epoch", "openmls_values"][..],
        ] {
            let alice = Party::open();
            let (_bob, relay, group) = a_circle_bob_joined(&alice, Moved::new().clocks()).await;
            let (state, rows) = (a_state(), Rows::default());
            let p = publishing(&alice, &state, &rows);
            let key = StorageConfig::test_sqlcipher_key().expect("the test key");
            let offers = relay.offers();
            let fault = |on: bool| {
                for table in unread {
                    set_table_read_fault_for_test(&alice.db_path(), &key, table, on)
                        .expect("the fault is set or cleared");
                }
            };

            let mut d = alice.host.drive().await.expect("a hold");
            fault(true);
            let left = p.leave(&mut d, &group, 1).await;
            fault(false);
            assert!(
                matches!(left, Err(CircleError::Mls(_))),
                "{unread:?}: the leave was not refused"
            );
            assert_eq!(
                *rows.leave.lock().expect("rows"),
                None,
                "{unread:?}: the refused leave was marked"
            );
            assert_eq!(p.send_held(&mut d, &group), SendHeld::Nothing);
            drop(d);
            assert_eq!(relay.offers(), offers);
        }
    }

    // ── The drive ────────────────────────────────────────────────────────────
    /// An advance a drive owed and could not make — its circle's records or
    /// the circles themselves unreadable — is owed again, and a relay change
    /// it applied away from the foreground still holds that circle.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_advance_owed_and_not_made_is_owed_again_and_its_circle_still_held() {
        for table in ["cgka_own_commit_intents", "cgka_groups"] {
            let alice = Party::open();
            let relay = ScriptedRelay::start();
            let group = found(&alice, &[&relay], vec![]).await;
            let (state, rows) = (a_state(), Rows::default());
            state.owe_advance(std::slice::from_ref(&group));
            assert!(alice
                .host
                .notes()
                .note(&group, ChangeNote::AwaitsForeground));
            let p = publishing(&alice, &state, &rows);
            let key = StorageConfig::test_sqlcipher_key().expect("the test key");

            let mut d = alice.host.drive().await.expect("a hold");
            set_table_read_fault_for_test(&alice.db_path(), &key, table, true)
                .expect("the fault is set");
            let _ = p.resume(&mut d).await;
            set_table_read_fault_for_test(&alice.db_path(), &key, table, false)
                .expect("the fault is cleared");
            drop(d);
            assert_eq!(
                state.take_owed_advance(),
                vec![group.clone()],
                "{table}: the owed advance was dropped"
            );
            assert_eq!(
                alice
                    .host
                    .notes()
                    .stands(&group, ChangeNote::AwaitsForeground),
                Some(true),
                "{table}: the hold ended with the circle not advanced"
            );
        }
    }

    /// Only the circle whose own advance was not made goes on waiting for the
    /// foreground: the drive ends every other circle's wait.
    #[tokio::test(flavor = "multi_thread")]
    async fn another_circles_unmade_advance_does_not_hold_this_circles_wait() {
        use cgka_traits::storage::{OutboundIntentStorage as _, OwnCommitBaseline};
        use cgka_traits::MessageId;

        let alice = Party::open();
        let relay = ScriptedRelay::start();
        let stuck = found_at(&alice, [1; 32], &[&relay], vec![]).await;
        let other = found_at(&alice, [2; 32], &[&relay], vec![]).await;
        let (state, rows) = (a_state(), Rows::default());
        state.owe_advance(&[stuck.clone(), other.clone()]);
        let notes = alice.host.notes();
        for group in [&stuck, &other] {
            assert!(notes.note(group, ChangeNote::AwaitsForeground));
        }

        let mut d = alice.host.drive().await.expect("a hold");
        alice
            .host
            .store()
            .put_own_commit_intent(&OwnCommitIntent {
                commit_id: MessageId::new(vec![0x91; 32]),
                group_id: stuck.clone(),
                source_epoch: EpochId(epoch(&d, &stuck)),
                intent: SendIntent::RemoveMembers {
                    group_id: stuck.clone(),
                    members: vec![MemberId::new(vec![0x92; 32])],
                },
                baseline: OwnCommitBaseline::None,
                reinvite: None,
                reissue_attempts: 0,
                created_at_ms: 0,
            })
            .expect("a removal is owed unsent");
        let _ = publishing(&alice, &state, &rows).resume(&mut d).await;
        drop(d);

        assert_eq!(state.take_owed_advance(), vec![stuck.clone()], "premise");
        assert_eq!(
            notes.stands(&stuck, ChangeNote::AwaitsForeground),
            Some(true)
        );
        assert_eq!(
            notes.stands(&other, ChangeNote::AwaitsForeground),
            Some(false)
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_resume_cut_short_owes_back_what_it_took() {
        let alice = Party::open();
        let relay = ScriptedRelay::start();
        let group = found(&alice, &[&relay], vec![]).await;
        let (state, rows) = (a_state(), Rows::default());
        state.owe_advance(std::slice::from_ref(&group));
        let p = publishing(&alice, &state, &rows);
        let mut d = alice
            .host
            .drive_background(BackgroundSends {
                permitted: true,
                window: None,
                epoch: alice.latch.epoch(),
            })
            .await
            .unwrap_or_else(|_| panic!("a hold"));
        alice.latch.end();
        let resumed = p.resume(&mut d).await;
        assert!(resumed.cut_short);
        drop(d);
        assert_eq!(state.take_owed_advance(), vec![group]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_relay_change_made_away_holds_its_circle_until_a_full_resume() {
        let alice = Party::open();
        let relay = ScriptedRelay::start();
        let group = found(&alice, &[&relay], vec![]).await;
        assert!(alice
            .host
            .notes()
            .note(&group, ChangeNote::AwaitsForeground));
        let (state, rows) = (a_state(), Rows::default());
        let p = publishing(&alice, &state, &rows);

        let mut d = finish_only(&alice).await;
        assert_eq!(p.send_held(&mut d, &group), SendHeld::AwaitsForeground);
        let resumed = p.resume(&mut d).await;
        assert!(!resumed.cut_short);
        assert_eq!(p.send_held(&mut d, &group), SendHeld::AwaitsForeground);
        drop(d);

        let mut d = alice.host.drive().await.expect("a hold");
        let _ = p.resume(&mut d).await;
        assert_eq!(
            alice
                .host
                .notes()
                .stands(&group, ChangeNote::AwaitsForeground),
            Some(false)
        );
        drop(d);
        let mut d = finish_only(&alice).await;
        assert_eq!(p.send_held(&mut d, &group), SendHeld::Nothing);
    }

    /// A Welcome still owed to someone removed before they joined is
    /// withdrawn; one whose circle holds a commit of this device's
    /// unpublished cannot be judged, and stays owed.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_welcome_nobody_wants_is_withdrawn_and_one_that_cannot_be_judged_is_kept() {
        for (acknowledged, told) in [
            (true, WelcomeState::NotDeliverable),
            (false, WelcomeState::Pending),
        ] {
            let alice = Party::open();
            let bob = Party::open();
            let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
            let invited_package = key_package(&bob, &inbox).await;
            inbox.on_publish(|event| {
                if event.kind == Kind::GiftWrap {
                    Verdict::HangUp
                } else {
                    Verdict::Keep
                }
            });
            alice
                .host
                .routing()
                .set_inbox(bob.id(), endpoints(&[&inbox]));
            let group = found(&alice, &[&relay], vec![invited_package]).await;
            if !acknowledged {
                relay.on_publish(|_| Verdict::HangUp);
            }
            let (state, rows) = (a_state(), Rows::default());
            let p = publishing(&alice, &state, &rows);

            let mut d = alice.host.drive().await.expect("a hold");
            assert_eq!(
                welcome_states(&mut d, &group),
                vec![(bob.id(), WelcomeState::Pending)]
            );
            let removed = p
                .remove_members(&mut d, &group, vec![bob.id()])
                .await
                .unwrap_or_else(|_| panic!("the removal is asked"));
            assert_eq!(
                removed.status,
                if acknowledged {
                    EvolutionStatus::Confirmed
                } else {
                    EvolutionStatus::Unresolved
                }
            );
            p.withdraw_unwanted_welcomes(&mut d);
            assert_eq!(welcome_states(&mut d, &group), vec![(bob.id(), told)]);
            drop(d);
        }
    }

    /// A Welcome is wanted while a circle row names its circle, the circle
    /// is held and not ended on this device and lists its invitee; it cannot
    /// be judged while the rows or the record cannot be read or a commit of
    /// this device's is staged unpublished.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_welcome_is_wanted_only_while_its_circle_lists_its_invitee() {
        let alice = Party::open();
        let bob = Party::open();
        let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
        let group = with_bob(&alice, &bob, &relay, &inbox).await;
        let (state, rows) = (a_state(), Rows::default());
        let p = publishing(&alice, &state, &rows);
        let mut d = alice.host.drive().await.expect("a hold");
        let record = d
            .group_record(&group)
            .unwrap_or_else(|_| panic!("the record is read"));
        let stable = d.epoch_state(&group);
        let judged = |named, record: Result<MlsGroup, AccountError>, state: Option<&EpochState>| {
            welcome_still_wanted(named, &record, state, &bob.id())
        };
        let wanted = |record, state| judged(Some(true), record, state);
        let not_held = || AccountError::Engine(EngineError::Storage(StorageError::NotFound));
        let quarantined = || AccountError::Engine(EngineError::UnknownGroup(group.clone()));
        for record in [Ok(record.clone()), Err(not_held()), Err(quarantined())] {
            assert_eq!(judged(Some(false), record, stable.as_ref()), Some(false));
        }
        assert_eq!(judged(None, Ok(record.clone()), stable.as_ref()), None);
        assert_eq!(judged(None, Err(not_held()), None), Some(false));
        assert_eq!(judged(None, Err(quarantined()), None), None);
        let mut unlisted = record.clone();
        unlisted.members.retain(|member| member.id != bob.id());
        let mut removed = record.clone();
        removed.removed = true;

        assert_eq!(wanted(Ok(record.clone()), stable.as_ref()), Some(true));
        assert_eq!(wanted(Ok(unlisted.clone()), stable.as_ref()), Some(false));
        assert_eq!(wanted(Ok(removed), stable.as_ref()), Some(false));
        assert_eq!(wanted(Err(not_held()), None), Some(false));
        assert_eq!(wanted(Err(quarantined()), None), None);

        relay.on_publish(|_| Verdict::HangUp);
        let staged = p
            .remove_members(&mut d, &group, vec![bob.id()])
            .await
            .unwrap_or_else(|_| panic!("the removal is asked"));
        assert_eq!(staged.status, EvolutionStatus::Unresolved);
        let pending = d.epoch_state(&group);
        assert!(matches!(pending, Some(EpochState::PendingPublish(_))));
        assert_eq!(wanted(Ok(unlisted), pending.as_ref()), None);
        drop(d);
    }

    // ── A change MDK holds queued ────────────────────────────────────────────

    /// A change MDK holds queued is made by a drive that may make changes,
    /// and by no other.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_queued_change_is_made_only_by_a_drive_that_may_make_it() {
        let alice = Party::open();
        let (bob, _relay, group) = a_circle_bob_joined(&alice, Moved::new().clocks()).await;
        let (state, rows) = (a_state(), Rows::default());
        let p = publishing(&alice, &state, &rows);
        let (me, him) = (
            alice.keys.public_key().to_bytes(),
            bob.keys.public_key().to_bytes(),
        );
        let payload = admin_policy_payload_for_test(&[me, him]).expect("a payload");
        queue_admin_policy_intent_for_test(&alice.host, &group, payload.clone())
            .await
            .unwrap_or_else(|_| panic!("the change is queued"));
        let queued = || {
            queued_admin_policy_payloads_for_test(&alice.host, &group)
                .unwrap_or_else(|_| panic!("the queue is read"))
        };
        assert_eq!(queued(), vec![payload.clone()]);

        let mut d = finish_only(&alice).await;
        let _ = p.resume(&mut d).await;
        assert_eq!(d.admin_pubkeys(&group).unwrap_or_default(), vec![me]);
        drop(d);
        assert_eq!(
            queued(),
            vec![payload],
            "a hold that may not make it took it"
        );

        let mut d = alice.host.drive().await.expect("a hold");
        let resumed = p.resume(&mut d).await;
        assert!(!resumed.errored);
        let mut admins = d.admin_pubkeys(&group).unwrap_or_default();
        admins.sort_unstable();
        let mut both = vec![me, him];
        both.sort_unstable();
        assert_eq!(admins, both, "the queued change was not made");
        drop(d);
        assert!(queued().is_empty());
    }

    /// While a change is queued, a hold that may not make it seals nothing,
    /// and the card reads the cause the seal gives. The change made, both
    /// stop.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_queued_change_reads_on_the_card_as_it_holds_the_seal() {
        let alice = Party::open();
        let (bob, _relay, group) = a_circle_bob_joined(&alice, Moved::new().clocks()).await;
        let (state, rows) = (a_state(), Rows::default());
        let p = publishing(&alice, &state, &rows);
        let admins = [&alice, &bob].map(|party| party.keys.public_key().to_bytes());
        let payload = admin_policy_payload_for_test(&admins).expect("a payload");
        let mut d = finish_only(&alice).await;
        assert_eq!(p.send_held(&mut d, &group), SendHeld::Nothing, "premise");
        drop(d);
        queue_admin_policy_intent_for_test(&alice.host, &group, payload)
            .await
            .unwrap_or_else(|_| panic!("the change is queued"));

        let mut d = finish_only(&alice).await;
        let read = p.send_held(&mut d, &group);
        let outcome = p
            .seal_location(&mut d, &group, a_fix(&alice), 0)
            .await
            .unwrap_or_else(|_| panic!("the seal is asked"));
        assert_eq!(deferred(&outcome), Some(SendHeld::StoredInput));
        assert_eq!(read, SendHeld::StoredInput);
        assert_eq!(p.send_held(&mut d, &group), SendHeld::StoredInput);
        drop(d);

        let mut d = alice.host.drive().await.expect("a hold");
        let _ = p.resume(&mut d).await;
        drop(d);
        let mut d = finish_only(&alice).await;
        assert_eq!(p.send_held(&mut d, &group), SendHeld::Nothing);
        drop(d);
    }

    // ── Polling ──────────────────────────────────────────────────────────────

    /// A polled commit MDK can only buffer holds the cursor, and its circle
    /// is owed to the next plane with the wait; once the window has passed,
    /// that plane applies it. An event Haven's screen refuses is no evidence.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_polled_commit_left_buffered_holds_the_cursor_and_is_owed_on() {
        let moved = Moved::new();
        let alice = Party::open_beside(moved.clocks(), Beside::default());
        let (bob, relay, group) = a_circle_bob_joined(&alice, Moved::new().clocks()).await;
        let commit = a_peer_commit(&bob, &relay, &group).await;
        let (state, rows) = (a_state(), Rows::default());
        let p = publishing(&alice, &state, &rows);
        let before = {
            let d = alice.host.drive().await.expect("a hold");
            epoch(&d, &group)
        };

        let polled = p
            .ingest_for_poll(DriveMode::Full, &VerifiedEvent::from_local(commit))
            .await
            .unwrap_or_else(|_| panic!("the event is polled"));
        assert_eq!(polled.verdict, ReceiveOnlyOutcome::Deferred);
        assert!(!polled.errored);
        assert!(
            polled.retry_after_ms.is_some_and(|ms| ms
                <= u64::try_from(crate::relay::retick::RECEIVE_RETICK_HORIZON.as_millis())
                    .unwrap_or(u64::MAX)),
            "no wait was named for the window"
        );
        assert_eq!(state.take_owed_advance(), vec![group.clone()]);
        state.owe_advance(std::slice::from_ref(&group));

        let keys = nostr::prelude::Keys::generate();
        let forged = nostr::prelude::EventBuilder::new(Kind::from(445_u16), "x")
            .finalize(&keys)
            .expect("an event");
        let refused = p
            .ingest_for_poll(DriveMode::Full, &VerifiedEvent::from_local(forged))
            .await
            .unwrap_or_else(|_| panic!("the event is polled"));
        assert_eq!(refused.verdict, ReceiveOnlyOutcome::NoEvidence);
        assert_eq!(refused.retry_after_ms, None);

        moved.pass();
        let mut d = alice.host.drive().await.expect("a hold");
        let _ = p.resume(&mut d).await;
        assert_eq!(
            epoch(&d, &group),
            before + 1,
            "the owed circle was not advanced"
        );
    }

    // ── Re-invites ───────────────────────────────────────────────────────────

    type Answer = (KeyPackage, Vec<TransportEndpoint>);

    /// A lookup answering from a script, counting what it was asked.
    #[derive(Default)]
    struct Lookup {
        answers: Mutex<Vec<Option<Answer>>>,
        asked: AtomicUsize,
    }

    impl ReinviteLookup for Lookup {
        fn member<'a>(
            &'a self,
            _invitee: &'a str,
            _admit: &'a KeyPackageAdmissionRule,
        ) -> MemberFound<'a> {
            self.asked.fetch_add(1, Ordering::AcqRel);
            let mut answers = self.answers.lock().expect("answers");
            let answer = if answers.is_empty() {
                None
            } else {
                answers.remove(0)
            };
            Box::pin(async move { answer })
        }
    }

    /// Writes, in MDK's own record, that the invite of `spent` into `group`
    /// lost to another commit and is owed again.
    async fn owe_reinvite(
        party: &Party,
        group: &GroupId,
        id: u8,
        spent: KeyPackage,
        retry: cgka_traits::storage::ReinviteRetry,
    ) {
        use cgka_traits::storage::{OutboundIntentStorage, OwnCommitBaseline};

        let _held = party.host.reading().await.expect("a runtime");
        party
            .host
            .store()
            .put_own_commit_intent(&OwnCommitIntent {
                commit_id: cgka_traits::types::MessageId::new(vec![id; 32]),
                group_id: group.clone(),
                source_epoch: EpochId(0),
                intent: SendIntent::Invite {
                    group_id: group.clone(),
                    key_packages: vec![spent],
                    initial_admins: Vec::new(),
                },
                baseline: OwnCommitBaseline::None,
                reinvite: Some(retry),
                reissue_attempts: 0,
                created_at_ms: 0,
            })
            .unwrap_or_else(|_| panic!("the record is written"));
    }

    fn results(reinvites: Vec<Reinvite>) -> Vec<ReinviteResult> {
        reinvites.into_iter().map(|owed| owed.result).collect()
    }

    /// A re-invite is looked for only on MDK's schedule and in a settled
    /// circle; a missing, spent or unroutable key package spends the lookup
    /// and makes nothing; fresh ones make the invite, its Welcome going to
    /// the inbox found; MDK's spent budget gives it up unasked.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_reinvite_is_looked_for_on_mdks_schedule_and_made_from_fresh_key_packages() {
        let (moved, uptime) = (Moved::new(), Arc::new(HandUptime::default()));
        let clocks = Clocks {
            uptime: uptime.clone(),
            ..moved.clocks()
        };
        let alice = Party::open_beside(clocks, Beside::default());
        let carol = Party::open();
        let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
        let group = found(&alice, &[&relay], vec![]).await;
        let spent = key_package(&carol, &inbox).await;
        let fresh = key_package(&carol, &inbox).await;
        let (state, rows) = (a_state(), Rows::default());
        let p = publishing(&alice, &state, &rows);
        let lookup = Lookup::default();
        let t0 = 1_000_000;

        let budget_spent = cgka_traits::storage::ReinviteRetry {
            next_attempt_at_ms: 0,
            lookup_attempts: 8,
            abandoned: false,
        };
        owe_reinvite(&alice, &group, 1, spent.clone(), budget_spent).await;
        let gave_up = p
            .reinvite(&lookup, t0)
            .await
            .unwrap_or_else(|_| panic!("a drive"));
        assert_eq!(results(gave_up), vec![ReinviteResult::GaveUp]);
        assert_eq!(lookup.asked.load(Ordering::Acquire), 0);

        owe_reinvite(
            &alice,
            &group,
            2,
            spent.clone(),
            cgka_traits::storage::ReinviteRetry::default(),
        )
        .await;
        relay.on_publish(|_| Verdict::HangUp);
        let mut d = alice.host.drive().await.expect("a hold");
        let _ = p
            .update_relays(&mut d, &group, vec![relay.url().to_owned()])
            .await
            .unwrap_or_else(|_| panic!("the change is asked"));
        drop(d);
        let unsettled = p
            .reinvite(&lookup, t0)
            .await
            .unwrap_or_else(|_| panic!("a drive"));
        assert_eq!(results(unsettled), vec![ReinviteResult::Unsettled]);
        assert_eq!(lookup.asked.load(Ordering::Acquire), 0);
        relay.on_publish(|_| Verdict::Keep);
        moved.pass();
        uptime.advance(std::time::Duration::from_mins(1));
        let mut d = alice.host.drive().await.expect("a hold");
        let _ = p.resume(&mut d).await;
        assert!(matches!(d.pending_commit(&group), Ok(None)));
        drop(d);

        *lookup.answers.lock().expect("answers") = vec![
            None,
            Some((spent, endpoints(&[&inbox]))),
            Some((fresh.clone(), Vec::new())),
            Some((fresh, endpoints(&[&inbox]))),
        ];
        let at = |ms: u64| t0 + ms;
        for (now, told, asked) in [
            (at(0), ReinviteResult::KeyPackageMissing, 1),
            (at(4_999), ReinviteResult::NotDue, 1),
            (at(5_000), ReinviteResult::KeyPackageMissing, 2),
            (at(35_000), ReinviteResult::NoInbox, 3),
            (at(155_000), ReinviteResult::Reissued, 4),
        ] {
            let owed = p
                .reinvite(&lookup, now)
                .await
                .unwrap_or_else(|_| panic!("a drive"));
            assert_eq!(results(owed), vec![told]);
            assert_eq!(lookup.asked.load(Ordering::Acquire), asked);
        }
        let d = alice.host.drive().await.expect("a hold");
        assert!(
            listed(&d, &group, &carol.id()),
            "the re-invite was not made"
        );
        drop(d);
        assert!(
            inbox
                .published()
                .iter()
                .any(|event| event.kind == Kind::GiftWrap),
            "no Welcome reached the inbox found"
        );
        let after = p
            .reinvite(&lookup, at(10_000_000))
            .await
            .unwrap_or_else(|_| panic!("a drive"));
        assert!(after.is_empty());
    }

    /// An inbox lookup answering from a script, counting what it was asked.
    #[derive(Default)]
    struct Inboxes {
        answers: Mutex<Vec<Option<Vec<TransportEndpoint>>>>,
        asked: Mutex<Vec<String>>,
    }

    impl InboxLookup for Inboxes {
        fn inbox<'a>(
            &'a self,
            recipient: &'a str,
        ) -> Pin<Box<dyn Future<Output = Option<Vec<TransportEndpoint>>> + Send + 'a>> {
            self.asked.lock().expect("asked").push(recipient.to_owned());
            let mut answers = self.answers.lock().expect("answers");
            let answer = if answers.is_empty() {
                None
            } else {
                answers.remove(0)
            };
            Box::pin(async move { answer })
        }
    }

    /// An invitee whose Welcome found no route is looked up once per paced
    /// attempt MDK makes; the route found is installed, and the next pass
    /// sends the Welcome there.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_welcome_that_found_no_route_is_looked_up_once_per_attempt_and_sent_where_found() {
        let moved = Moved::new();
        let alice = Party::open_beside(moved.clocks(), Beside::default());
        let bob = Party::open();
        let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
        let invited = key_package(&bob, &inbox).await;
        let group = found(&alice, &[&relay], vec![invited]).await;
        let (state, rows) = (a_state(), Rows::default());
        let p = publishing(&alice, &state, &rows);
        let lookup = Inboxes::default();
        *lookup.answers.lock().expect("answers") =
            vec![Some(Vec::new()), Some(endpoints(&[&inbox]))];
        let asked = || lookup.asked.lock().expect("asked").clone();
        let wraps = || {
            inbox
                .published()
                .iter()
                .filter(|event| event.kind == Kind::GiftWrap)
                .count()
        };

        let mut d = alice.host.drive().await.expect("a hold");
        let _ = p.resume(&mut d).await;
        drop(d);
        p.route_welcomes(&lookup)
            .await
            .unwrap_or_else(|_| panic!("a drive"));
        assert_eq!(asked(), vec![bob.hex()]);
        p.route_welcomes(&lookup)
            .await
            .unwrap_or_else(|_| panic!("a drive"));
        assert_eq!(
            asked().len(),
            1,
            "looked up again before MDK's next attempt"
        );
        assert_eq!(wraps(), 0);

        for _ in 0..11 {
            moved.pass();
        }
        let mut d = alice.host.drive().await.expect("a hold");
        let _ = p.resume(&mut d).await;
        drop(d);
        p.route_welcomes(&lookup)
            .await
            .unwrap_or_else(|_| panic!("a drive"));
        assert_eq!(asked(), vec![bob.hex(), bob.hex()]);
        let mut d = alice.host.drive().await.expect("a hold");
        let _ = p.resume(&mut d).await;
        assert_eq!(
            welcome_states(&mut d, &group),
            vec![(bob.id(), WelcomeState::Sent)]
        );
        drop(d);
        assert_eq!(wraps(), 1, "the Welcome did not go where it was found");
    }

    /// A leave whose proposal no relay has taken is pending, not proposed,
    /// until a relay takes it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_leave_no_relay_has_taken_is_pending_until_one_does() {
        let alice = Party::open();
        let (moved, uptime) = (Moved::new(), Arc::new(HandUptime::default()));
        let clocks = Clocks {
            uptime: uptime.clone(),
            ..moved.clocks()
        };
        let (bob, relay, group) = a_circle_bob_joined(&alice, clocks).await;
        let (state, rows) = (a_state(), Rows::default());
        let p = publishing(&bob, &state, &rows);
        let at = 1_000_000_u64;
        relay.on_publish(|_| Verdict::HangUp);

        let mut d = bob.host.drive().await.expect("a hold");
        let left = p
            .leave(&mut d, &group, at)
            .await
            .unwrap_or_else(|_| panic!("the leave is asked"));
        assert_eq!(left.status, LeaveStatus::Pending);
        drop(d);

        relay.on_publish(|_| Verdict::Keep);
        moved.pass();
        uptime.advance(std::time::Duration::from_mins(1));
        let mut d = bob.host.drive().await.expect("a hold");
        let _ = p.resume(&mut d).await;
        let carried = p
            .resume_leave(&mut d, &group, at + 1)
            .await
            .unwrap_or_else(|_| panic!("the leave carries on"));
        drop(d);
        assert_eq!(carried.status, LeaveStatus::Proposed);
    }

    /// An invite every relay refused as too large is undone and told as the
    /// circle being full; nothing of it holds the circle.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_invite_refused_as_too_large_is_undone_and_told_as_full() {
        let alice = Party::open();
        let carol = Party::open();
        let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
        let group = found(&alice, &[&relay], vec![]).await;
        let invited = key_package(&carol, &inbox).await;
        let (state, rows) = (a_state(), Rows::default());
        let p = publishing(&alice, &state, &rows);
        relay.on_publish(|_| Verdict::Refuse("invalid: event too large: 65536".to_owned()));

        let mut d = alice.host.drive().await.expect("a hold");
        let before = epoch(&d, &group);
        let invite = p
            .add_members(
                &mut d,
                &group,
                vec![(carol.id(), invited, endpoints(&[&inbox]))],
            )
            .await;
        assert!(matches!(invite, Err(CircleError::CircleFull)));
        assert_eq!(epoch(&d, &group), before);
        assert!(!listed(&d, &group, &carol.id()));
        assert_eq!(p.send_held(&mut d, &group), SendHeld::Nothing);
        drop(d);
    }

    fn too_large(_: &nostr::prelude::Event) -> Verdict {
        Verdict::Refuse("invalid: event too large: 65536".to_owned())
    }

    /// Two accounts to invite, each with an inbox relay of its own.
    struct Invitees([(Party, ScriptedRelay); 2]);

    impl Invitees {
        fn open() -> Self {
            Self([0; 2].map(|_| (Party::open(), ScriptedRelay::start())))
        }

        async fn asked(&self) -> Vec<(MemberId, KeyPackage, Vec<TransportEndpoint>)> {
            let mut asked = Vec::new();
            for (party, inbox) in &self.0 {
                asked.push((
                    party.id(),
                    key_package(party, inbox).await,
                    endpoints(&[inbox]),
                ));
            }
            asked
        }

        /// None of them was added: not one is listed, no inbox was offered a
        /// Welcome and none is owed, the circle has no change of its own
        /// standing or queued, and its next location is sealed and taken.
        async fn none_added(
            &self,
            p: &Publishing<'_>,
            alice: &Party,
            group: &GroupId,
            relay: &ScriptedRelay,
        ) {
            let mut d = alice.host.drive().await.expect("a hold");
            for (at, (party, inbox)) in self.0.iter().enumerate() {
                assert!(!listed(&d, group, &party.id()), "invitee {at} was added");
                assert_eq!(inbox.offers(), 0, "invitee {at} was sent a Welcome");
            }
            let owed = d
                .local(None, |rt| rt.outstanding_welcome_deliveries())
                .unwrap_or_else(|_| panic!("the Welcomes owed are read"));
            assert!(owed.is_empty(), "a Welcome is owed");
            assert!(matches!(d.pending_commit(group), Ok(None)), "still staged");
            assert!(
                !d.local(Some(group), |rt| rt.has_queued_outbound_intents(group))
                    .unwrap_or_else(|_| panic!("the queue is read")),
                "still queued"
            );
            assert_eq!(p.send_held(&mut d, group), SendHeld::Nothing);

            relay.on_publish(|_| Verdict::Keep);
            let fix = p
                .seal_location(&mut d, group, a_fix(alice), 0)
                .await
                .unwrap_or_else(|_| panic!("the seal is asked"));
            assert_eq!(sealed(fix).2, LocationPublish::Accepted);
            drop(d);
        }
    }

    /// An invite of several people every relay refused as too large adds none
    /// of them, and its caller is told the circle is full.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_invite_of_several_people_refused_as_too_large_adds_none_of_them() {
        let alice = Party::open();
        let invitees = Invitees::open();
        let relay = ScriptedRelay::start();
        let group = found(&alice, &[&relay], vec![]).await;
        let asked = invitees.asked().await;
        let (state, rows) = (a_state(), Rows::default());
        let p = publishing(&alice, &state, &rows);
        relay.on_publish(too_large);

        let mut d = alice.host.drive().await.expect("a hold");
        let before = epoch(&d, &group);
        let (offered, taken) = (relay.offers(), relay.published().len());
        let invite = p.add_members(&mut d, &group, asked).await;
        assert!(matches!(invite, Err(CircleError::CircleFull)));
        assert!(relay.offers() > offered, "premise: the relay refused it");
        assert_eq!(relay.published().len(), taken, "a relay took the invite");
        assert_eq!(epoch(&d, &group), before);
        assert_eq!(
            d.members(&group)
                .unwrap_or_else(|_| panic!("the roster is read"))
                .len(),
            1,
            "Alice alone"
        );
        drop(d);
        invitees.none_added(&p, &alice, &group, &relay).await;
    }

    /// Foreground drives past every wait, until the relay was offered
    /// something and nothing of the circle's own is left to send.
    async fn driven_until_refused(
        p: &Publishing<'_>,
        (moved, uptime): (&Moved, &HandUptime),
        group: &GroupId,
        relay: &ScriptedRelay,
    ) {
        let offered = relay.offers();
        for _ in 0..crate::relay::retick::MAX_CONVERGENCE_RETICKS {
            moved.pass();
            uptime.advance(std::time::Duration::from_mins(1));
            let mut d = p.host.drive().await.expect("a hold");
            let _ = p.resume(&mut d).await;
            let ended = matches!(d.pending_commit(group), Ok(None))
                && !d
                    .local(Some(group), |rt| rt.has_queued_outbound_intents(group))
                    .unwrap_or(true);
            drop(d);
            if ended {
                break;
            }
        }
        assert!(
            relay.offers() > offered,
            "premise: the relay was offered it"
        );
    }

    /// The circle is told once that it is full and of nothing else: a later
    /// drive sends nothing of the invitation again, and the note, dismissed,
    /// does not come back.
    async fn told_once_as_full(
        p: &Publishing<'_>,
        (moved, uptime): (&Moved, &HandUptime),
        group: &GroupId,
        relay: &ScriptedRelay,
    ) {
        let notice = change_notice(p.host, group);
        assert_eq!(notice.notes, [ChangeNote::CircleFull]);
        let mut d = p.host.drive().await.expect("a hold");
        assert_eq!(
            acknowledge_change_notice(&mut d, group, &notice).await.ok(),
            Some(true)
        );
        drop(d);

        let offered = relay.offers();
        moved.pass();
        uptime.advance(std::time::Duration::from_mins(1));
        let mut d = p.host.drive().await.expect("a hold");
        let _ = p.resume(&mut d).await;
        drop(d);
        assert_eq!(relay.offers(), offered, "the invitation was sent again");
        assert!(
            change_notice(p.host, group).notes.is_empty(),
            "told a second time"
        );
    }

    /// An invitation waiting in the queue that every relay refuses as too
    /// large once it is sent is cancelled: nobody it names is added, and the
    /// circle is told once that it is full.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_queued_invitation_refused_as_too_large_adds_nobody_and_is_told_once() {
        let (moved, uptime) = (Moved::new(), Arc::new(HandUptime::default()));
        let alice = Party::open_beside(on_hand(&moved, &uptime), Beside::default());
        let invitees = Invitees::open();
        let (bob, relay, group) = a_circle_bob_joined(&alice, Clocks::default()).await;
        let asked = invitees.asked().await;
        let commit = a_peer_commit(&bob, &relay, &group).await;
        assert_eq!(takes_in(&alice, &group, &[commit]).await, 0);
        let (state, rows) = (a_state(), Rows::default());
        let p = publishing(&alice, &state, &rows);

        let mut d = alice.host.drive().await.expect("a hold");
        let invite = p
            .add_members(&mut d, &group, asked)
            .await
            .unwrap_or_else(|_| panic!("the invite is asked"));
        assert_eq!(
            invite.status,
            EvolutionStatus::Queued,
            "premise: queued behind Bob's commit"
        );
        drop(d);

        relay.on_publish(too_large);
        let taken = relay.published().len();
        driven_until_refused(&p, (&moved, &uptime), &group, &relay).await;
        assert_eq!(relay.published().len(), taken, "a relay took the invite");
        let theirs = bob.host.receive(DriveMode::FinishOnly).await;
        let theirs = epoch(&theirs.expect("a hold"), &group);
        let ours = alice.host.receive(DriveMode::FinishOnly).await;
        assert_eq!(
            epoch(&ours.expect("a hold"), &group),
            theirs,
            "the circle is not at Bob's commit, the last one made"
        );

        told_once_as_full(&p, (&moved, &uptime), &group, &relay).await;
        invitees.none_added(&p, &alice, &group, &relay).await;
    }

    /// An invitation recorded while its relay could not be reached, which
    /// refuses it as too large once it can be, is cancelled the same way.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_invitation_awaiting_its_relay_refused_as_too_large_adds_nobody_and_is_told_once() {
        let (moved, uptime) = (Moved::new(), Arc::new(HandUptime::default()));
        let alice = Party::open_beside(on_hand(&moved, &uptime), Beside::default());
        let invitees = Invitees::open();
        let relay = ScriptedRelay::start();
        let group = found(&alice, &[&relay], vec![]).await;
        let asked = invitees.asked().await;
        let (state, rows) = (a_state(), Rows::default());
        let p = publishing(&alice, &state, &rows);

        let way = Way::down_to(&relay).await;
        routed_by(&alice, &group, &way.url);
        let mut d = alice.host.drive().await.expect("a hold");
        let before = epoch(&d, &group);
        let invite = p
            .add_members(&mut d, &group, asked)
            .await
            .unwrap_or_else(|_| panic!("the invite is asked"));
        assert_eq!(
            invite.status,
            EvolutionStatus::Unresolved,
            "premise: recorded, its relay not reached"
        );
        drop(d);
        assert_eq!(relay.offers(), 0, "premise: the relay was sent nothing");

        relay.on_publish(too_large);
        way.up.store(true, std::sync::atomic::Ordering::Release);
        let taken = relay.published().len();
        driven_until_refused(&p, (&moved, &uptime), &group, &relay).await;
        assert_eq!(relay.published().len(), taken, "a relay took the invite");
        let ours = alice.host.receive(DriveMode::FinishOnly).await;
        assert_eq!(epoch(&ours.expect("a hold"), &group), before);

        told_once_as_full(&p, (&moved, &uptime), &group, &relay).await;
        invitees.none_added(&p, &alice, &group, &relay).await;
    }

    /// Both facts an invite or a create tells of its invitations:
    /// `(reinvite_owed, welcome_too_large)`.
    async fn invites(
        p: &Publishing<'_>,
        alice: &Party,
        group: &GroupId,
        inbox: &ScriptedRelay,
    ) -> (bool, bool) {
        let invitee = Party::open();
        let package = key_package(&invitee, inbox).await;
        let mut d = alice.host.drive().await.expect("a hold");
        let told = p
            .add_members(
                &mut d,
                group,
                vec![(invitee.id(), package, endpoints(&[inbox]))],
            )
            .await
            .unwrap_or_else(|_| panic!("the invite is made"));
        drop(d);
        assert_eq!(told.status, EvolutionStatus::Confirmed, "premise");
        (told.reinvite_owed, told.welcome_too_large)
    }

    /// The invite whose Welcome no inbox relay takes for its size says so,
    /// and not that it has to be made again; one refused for anything else
    /// says neither, nor does a later invite while the first is still told.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_invite_says_its_welcome_is_too_large_only_when_it_is() {
        let alice = Party::open();
        let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
        let group = found(&alice, &[&relay], vec![]).await;
        let (state, rows) = (a_state(), Rows::default());
        let p = publishing(&alice, &state, &rows);

        inbox.on_publish(|_| Verdict::Refuse("blocked: not now".to_owned()));
        assert_eq!(invites(&p, &alice, &group, &inbox).await, (false, false));
        inbox.on_publish(|_| Verdict::Refuse("invalid: event too large: 65536".to_owned()));
        assert_eq!(invites(&p, &alice, &group, &inbox).await, (false, true));

        assert!(
            alice
                .host
                .notes()
                .peek(&group)
                .contains(&ChangeNote::WelcomeTooLarge),
            "premise: still told"
        );
        inbox.on_publish(|_| Verdict::Keep);
        assert_eq!(invites(&p, &alice, &group, &inbox).await, (false, false));
    }

    /// The same of a circle's creation.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_create_says_its_welcome_is_too_large_only_when_it_is() {
        for (answer, too_large) in [
            ("invalid: event too large: 65536", true),
            ("blocked: not now", false),
        ] {
            let (alice, bob) = (Party::open(), Party::open());
            let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
            let invited = key_package(&bob, &inbox).await;
            let (state, rows) = (a_state(), Rows::default());
            let p = publishing(&alice, &state, &rows);
            inbox.on_publish(move |_| Verdict::Refuse(answer.to_owned()));

            let mut d = alice.host.drive().await.expect("a hold");
            let made = p
                .create_circle(
                    &mut d,
                    circle_request(&endpoints(&[&relay]), vec![invited]),
                    vec![(bob.id(), endpoints(&[&inbox]))],
                    &|_, _| Ok(()),
                    &|_| Ok(()),
                )
                .await
                .unwrap_or_else(|_| panic!("the circle is made"));
            drop(d);

            assert_eq!(made.welcome_too_large, too_large, "{answer}");
            assert!(!made.reinvite_owed, "{answer}");
        }
    }

    /// Every gift wrap `relay` is sent from now on, in order. One that carries
    /// no proof of work is refused for it, or, with `takes`, kept.
    fn wraps_sent_to(relay: &ScriptedRelay, takes: bool) -> Arc<Mutex<Vec<nostr::prelude::Event>>> {
        let sent = Arc::<Mutex<Vec<nostr::prelude::Event>>>::default();
        let log = Arc::clone(&sent);
        relay.on_publish(move |event| {
            log.lock().expect("wraps").push(event.clone());
            let mined = event.tags.iter().any(|tag| tag.kind() == "nonce");
            if takes || mined {
                Verdict::Keep
            } else {
                Verdict::Refuse("pow: difficulty 28 is required".to_owned())
            }
        });
        sent
    }

    /// Whether a second wrap of a Welcome was ever made for a relay that
    /// asked for proof of work.
    fn mined(party: &Party) -> bool {
        let records = party
            .host
            .store()
            .list_transport_fanouts()
            .unwrap_or_else(|_| panic!("the records are read"));
        assert_eq!(records.len(), 1, "premise: the Welcome's record");
        records[0].pow_message.is_some()
    }

    /// Haven mines no proof of work: a relay that demands it is offered the
    /// Welcome as it is, once a pass and across a restart, and each hold ends
    /// with the Welcome still owed. The wrap MDK owes is the one that was
    /// sent, stamp and all, so what is told of its end
    /// (`tell_ended_welcomes`) is judged as what is sent is.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_welcome_a_relay_wants_proof_of_work_for_is_offered_unchanged_once_a_pass() {
        let (moved, uptime) = (Moved::new(), Arc::new(HandUptime::default()));
        let clocks = || Clocks {
            uptime: uptime.clone(),
            ..moved.clocks()
        };
        let beside = Beside::default();
        let mut alice = Party::open_beside(clocks(), beside.clone());
        let bob = Party::open();
        let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
        let invited = key_package(&bob, &inbox).await;
        let route = endpoints(&[&inbox]);
        alice.host.routing().set_inbox(bob.id(), route.clone());
        let sent = wraps_sent_to(&inbox, false);

        let group = found(&alice, &[&relay], vec![invited]).await;
        assert_eq!(sent.lock().expect("wraps").len(), 1, "frames of the create");

        for pass in 2..=4 {
            if pass == 4 {
                alice = alice.closed().opened_beside(clocks(), beside.clone());
                alice.host.routing().set_inbox(bob.id(), route.clone());
            }
            // Past MDK's longest wait after a refusal.
            for _ in 0..90 {
                moved.pass();
            }
            uptime.advance(std::time::Duration::from_mins(90));
            let (state, rows) = (a_state(), Rows::default());
            let p = publishing(&alice, &state, &rows);
            let mut d = alice.host.drive().await.expect("a hold");
            assert!(!p.resume(&mut d).await.errored);
            assert_eq!(
                welcome_states(&mut d, &group),
                [(bob.id(), WelcomeState::Pending)]
            );
            let owed = d
                .local(None, |rt| rt.outstanding_welcome_deliveries())
                .unwrap_or_else(|_| panic!("the Welcomes owed are read"));
            drop(d);

            let sent = sent.lock().expect("wraps").clone();
            assert_eq!(sent.len(), pass, "one frame a pass");
            assert!(
                sent.iter().all(|wrap| wrap.id == sent[0].id),
                "a second wrap was sent"
            );
            let [(_, wrap)] = owed.as_slice() else {
                panic!("one Welcome is owed")
            };
            let is_the_one_sent = wrap.id.as_slice() == sent[0].id.as_bytes()
                && wrap.timestamp.0 == sent[0].created_at.as_secs();
            assert!(is_the_one_sent, "another wrap is owed than was sent");
        }
        assert!(!mined(&alice));
    }

    /// A Welcome one inbox relay took is delivered, by one wrap: the relay
    /// that demands proof of work is never sent another, which the invitee
    /// would be shown as a second invitation.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_welcome_one_relay_took_reaches_no_other_as_a_second_wrap() {
        let (moved, uptime) = (Moved::new(), Arc::new(HandUptime::default()));
        let clocks = Clocks {
            uptime: uptime.clone(),
            ..moved.clocks()
        };
        let alice = Party::open_beside(clocks, Beside::default());
        let bob = Party::open();
        let (relay, taking, demanding) = (
            ScriptedRelay::start(),
            ScriptedRelay::start(),
            ScriptedRelay::start(),
        );
        let invited = key_package(&bob, &taking).await;
        alice
            .host
            .routing()
            .set_inbox(bob.id(), endpoints(&[&demanding, &taking]));
        let (taken, refused) = (
            wraps_sent_to(&taking, true),
            wraps_sent_to(&demanding, false),
        );

        let group = found(&alice, &[&relay], vec![invited]).await;
        for _ in 0..90 {
            moved.pass();
        }
        uptime.advance(std::time::Duration::from_mins(90));
        let (state, rows) = (a_state(), Rows::default());
        let p = publishing(&alice, &state, &rows);
        let mut d = alice.host.drive().await.expect("a hold");
        let _ = p.resume(&mut d).await;
        assert_eq!(
            welcome_states(&mut d, &group),
            [(bob.id(), WelcomeState::Sent)]
        );
        drop(d);

        let (taken, refused) = (taken.lock().expect("wraps"), refused.lock().expect("wraps"));
        assert_eq!(taken.len(), 1, "taken once");
        assert!(!refused.is_empty(), "premise: the other relay was asked");
        assert!(
            refused.iter().all(|wrap| wrap.id == taken[0].id),
            "a second wrap was sent"
        );
    }

    /// A stop that lands once a relay's demand for proof of work has been read,
    /// while another relay's silence keeps the hold open, has nothing to wait
    /// for: the hold makes no other wrap and sends neither relay another
    /// frame, and the Welcome stays owed.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_stop_during_a_demand_for_proof_of_work_finds_nothing_being_mined() {
        let (alice, bob) = (Party::open(), Party::open());
        let (relay, demanding, silent) = (
            ScriptedRelay::start(),
            ScriptedRelay::start(),
            ScriptedRelay::start(),
        );
        let invited = key_package(&bob, &demanding).await;
        alice
            .host
            .routing()
            .set_inbox(bob.id(), endpoints(&[&demanding, &silent]));
        let _ = wraps_sent_to(&demanding, false);
        silent.on_publish(|_| Verdict::KeepSilently);
        let gate = alice.host.gate();
        let ended = std::sync::atomic::AtomicBool::new(false);

        let create = async {
            let group = found(&alice, &[&relay], vec![invited]).await;
            ended.store(true, std::sync::atomic::Ordering::SeqCst);
            group
        };
        // The tally outlasts the hold, so a refusal read is always seen here.
        let stop = async {
            let (mut refused, mut over) = (false, false);
            while !(over || refused && silent.offers() > 0) {
                tokio::task::yield_now().await;
                over = ended.load(std::sync::atomic::Ordering::SeqCst);
                refused |= gate.take_tally().refused;
            }
            gate.stop_sends();
            refused
        };
        let (group, refused) = tokio::join!(create, stop);

        assert!(refused, "premise: the demand was read");
        assert_eq!((demanding.offers(), silent.offers()), (1, 1));
        assert!(!mined(&alice));
        let mut d = alice.host.drive().await.expect("a hold");
        assert_eq!(
            welcome_states(&mut d, &group),
            [(bob.id(), WelcomeState::Pending)]
        );
    }

    /// The call in which an invite is found lost to a peer's longer branch
    /// says one has to be made again, and not that one is too large; the
    /// next call says neither, while the circle is still told.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_invite_lost_to_a_peers_branch_is_owed_again_in_the_call_that_finds_it() {
        let moved = Moved::new();
        let alice = Party::open_beside(moved.clocks(), Beside::default());
        let (bob, relay, group) = a_circle_bob_joined(&alice, Clocks::default()).await;
        let bobs = [
            a_peer_commit(&bob, &relay, &group).await,
            a_peer_commit(&bob, &relay, &group).await,
        ];
        let inbox = ScriptedRelay::start();
        let (state, rows) = (a_state(), Rows::default());
        let p = publishing(&alice, &state, &rows);
        assert_eq!(invites(&p, &alice, &group, &inbox).await, (false, false));
        assert_eq!(takes_in(&alice, &group, &bobs).await, 0);
        moved.pass();

        assert_eq!(invites(&p, &alice, &group, &inbox).await, (true, false));

        assert!(
            alice
                .host
                .notes()
                .peek(&group)
                .contains(&ChangeNote::ReinviteOwed),
            "premise: still told"
        );
        assert_eq!(invites(&p, &alice, &group, &inbox).await, (false, false));
    }

    // ── Input parked behind this device's own commit ─────────────────────────

    /// What became of the commit of Alice's that the peers' events waited
    /// behind.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Own {
        /// A relay acknowledged it.
        Confirmed,
        /// Its relay refused it.
        RolledBack,
        /// It never had a record: the next open clears it.
        Unrecorded,
        /// An invite whose call was dropped before its record: the next open
        /// clears it, or the next full drive takes it back.
        Dropped,
    }

    impl Own {
        /// Whether it has a record, so that a drive resolves it.
        const fn recorded(self) -> bool {
            matches!(self, Self::Confirmed | Self::RolledBack)
        }
    }

    const EVERY_END: [Own; 4] = [
        Own::Confirmed,
        Own::RolledBack,
        Own::Unrecorded,
        Own::Dropped,
    ];

    /// Alice's circle with Bob an admin and Carol, whose last events arrived
    /// while a commit of Alice's was pending.
    struct Parked {
        own: Own,
        alice: Party,
        bob: Party,
        carol: Party,
        moved: Moved,
        uptime: Arc<HandUptime>,
        relay: ScriptedRelay,
        /// How Alice reaches the relay for the commit it refuses.
        way: Way,
        group: GroupId,
        /// Events of an account outside the circle, under its tag.
        junk: Vec<nostr::prelude::Event>,
        /// A location of Bob's, then his removal of Carol, then another
        /// location, at the epoch the removal made.
        sent: [nostr::prelude::Event; 3],
    }

    fn on_hand(moved: &Moved, uptime: &Arc<HandUptime>) -> Clocks {
        Clocks {
            uptime: uptime.clone(),
            ..moved.clocks()
        }
    }

    fn with_store(
        party: &Party,
        with: impl FnOnce(&std::path::Path, &storage_sqlite::SqlCipherKey),
    ) {
        let key = StorageConfig::test_sqlcipher_key().expect("the test key");
        with(&party.db_path(), &key);
    }

    fn row_state(party: &Party, event: &nostr::prelude::Event) -> Option<MessageState> {
        let id = cgka_traits::types::MessageId::new(event.id.as_bytes().to_vec());
        party
            .host
            .store()
            .get_message(&id)
            .ok()
            .map(|row| row.state)
    }

    fn routed(party: &Party, group: &GroupId, relay: &ScriptedRelay) {
        routed_by(party, group, relay.url());
    }

    fn routed_by(party: &Party, group: &GroupId, url: &str) {
        party.host.routing().set_circle(
            CIRCLE.to_vec(),
            Some(CircleRoute {
                group: group.clone(),
                relays: vec![TransportEndpoint(url.to_owned())],
                retained_since: None,
            }),
        );
    }

    /// What the messages say that the runtime has handed over for the circle
    /// and holds until they are acknowledged, in the order it did.
    fn handed_over(party: &Party) -> Vec<String> {
        party
            .host
            .store()
            .list_pending_application_events()
            .expect("the outputs")
            .iter()
            .filter_map(|event| match event {
                GroupEvent::MessageReceived { payload, .. } => {
                    Some(MarmotAppEvent::decode(payload).expect("a payload").content)
                }
                _ => None,
            })
            .collect()
    }

    /// Three passes of a session of `party`'s that starts out owing `owed`
    /// an advance: each advances what is owed and owes what that leaves, as
    /// the receive planes do.
    async fn settles(party: &Party, moved: &Moved, owed: &[GroupId]) {
        let (state, rows) = (a_state(), Rows::default());
        let p = publishing(party, &state, &rows);
        state.owe_advance(owed);
        let mut pass = Pass::default();
        for _ in 0..3 {
            moved.pass();
            let mut rx = party
                .host
                .receive(DriveMode::FinishOnly)
                .await
                .expect("a hold");
            p.begin(&mut rx, &mut pass);
            // The first batch after an open names what that open left due.
            let batch = rx
                .drain_events()
                .await
                .unwrap_or_else(|_| panic!("the batch is drained"));
            state.fold(&mut rx, &party.host, &batch);
            let owed = state.take_owed_advance();
            for group in &owed {
                p.advance(&mut rx, group, &mut pass).await;
            }
            owe_unfinished(&mut rx, &state, Vec::new(), &owed);
            drop(rx);
        }
    }

    /// `party` seals one location for the circle, saying `content`, and
    /// sends it.
    async fn shares(party: &Party, group: &GroupId, content: &str) -> nostr::prelude::Event {
        let (state, rows) = (a_state(), Rows::default());
        let mut d = party.host.drive().await.expect("a hold");
        let shared = publishing(party, &state, &rows)
            .seal_location(&mut d, group, a_fix_reading(party, content), 0)
            .await
            .unwrap_or_else(|_| panic!("the seal is asked"));
        drop(d);
        *sealed(shared).0.expect("the location")
    }

    /// A way to a relay that ends every connection at once until it is up.
    struct Way {
        url: String,
        up: Arc<std::sync::atomic::AtomicBool>,
    }

    impl Way {
        async fn down_to(relay: &ScriptedRelay) -> Self {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                .await
                .expect("bound");
            let url = format!("ws://{}", listener.local_addr().expect("an address"));
            let behind = relay
                .url()
                .trim_start_matches("ws://")
                .trim_end_matches('/')
                .to_owned();
            let up = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let open = Arc::clone(&up);
            tokio::spawn(async move {
                while let Ok((mut from, _)) = listener.accept().await {
                    if !open.load(std::sync::atomic::Ordering::Acquire) {
                        continue;
                    }
                    let behind = behind.clone();
                    tokio::spawn(async move {
                        if let Ok(mut to) = tokio::net::TcpStream::connect(behind).await {
                            let _ = tokio::io::copy_bidirectional(&mut from, &mut to).await;
                        }
                    });
                }
            });
            Self { url, up }
        }
    }

    impl Parked {
        /// The circle, Alice's commit still pending and what Bob sent behind
        /// it unread.
        async fn standing(own: Own) -> Self {
            Self::standing_behind(own, 0, 0).await
        }

        /// [`Self::standing`], with more waiting before what Bob sent:
        /// `junk` events of an account outside the circle, under its tag,
        /// and `ahead` messages of Carol's further along her ratchet than MDK
        /// follows it, so that it errs on each the first time it reads it.
        async fn standing_behind(own: Own, junk: u8, ahead: usize) -> Self {
            let (moved, bobs, carols) = (Moved::new(), Moved::new(), Moved::new());
            // Moved past the relay's retry wait, which runs on uptime.
            let uptime = Arc::new(HandUptime::default());
            let kill = Arc::new(KillAfterIntent::default());
            let clocks = if own == Own::Dropped {
                Clocks {
                    wall: kill.clone(),
                    ..on_hand(&moved, &uptime)
                }
            } else {
                on_hand(&moved, &uptime)
            };
            let alice = Party::open().closed().opened_with(clocks);
            let bob = Party::open().closed().opened_with(bobs.clocks());
            let carol = Party::open().closed().opened_with(carols.clocks());
            let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
            let group = Self::founded(&alice, [&bob, &carol], &relay, &inbox).await;

            let way = Way::down_to(&relay).await;
            if own == Own::RolledBack {
                routed_by(&alice, &group, &way.url);
            }
            let commit = Self::left_pending(own, &alice, &kill, &relay, &inbox, &group).await;
            if own == Own::Confirmed {
                let commit = commit.expect("the commit was sent");
                for (party, moved) in [(&bob, &bobs), (&carol, &carols)] {
                    takes_in(party, &group, std::slice::from_ref(&commit)).await;
                    settles(party, moved, std::slice::from_ref(&group)).await;
                }
            }

            let mut beyond = Vec::new();
            if ahead > 0 {
                for _ in 0..=cgka_engine::wire_format::DEFAULT_MAXIMUM_FORWARD_DISTANCE {
                    shares(&carol, &group, "unseen").await;
                }
            }
            for _ in 0..ahead {
                beyond.push(shares(&carol, &group, "beyond").await);
            }
            let fix = shares(&bob, &group, "first").await;
            let (state, rows) = (a_state(), Rows::default());
            let mut d = bob.host.drive().await.expect("a hold");
            let removed = publishing(&bob, &state, &rows)
                .remove_members(&mut d, &group, vec![carol.id()])
                .await
                .unwrap_or_else(|_| panic!("the removal is asked"));
            assert_eq!(removed.status, EvolutionStatus::Confirmed, "premise");
            drop(d);
            let removal = relay.published().last().cloned().expect("the removal");
            let after = shares(&bob, &group, "second").await;
            let junk = (0..junk)
                .map(|n| {
                    use base64::Engine as _;
                    nostr::prelude::EventBuilder::new(
                        fix.kind,
                        base64::engine::general_purpose::STANDARD.encode([n; 200]),
                    )
                    .tags(fix.tags.clone())
                    .finalize(&nostr::prelude::Keys::generate())
                    .expect("signed")
                })
                .collect::<Vec<_>>();
            let sent = [fix, removal, after];
            for event in junk.iter().chain(&beyond).chain(&sent) {
                takes_in(&alice, &group, std::slice::from_ref(event)).await;
                assert_eq!(
                    row_state(&alice, event),
                    Some(MessageState::Retryable),
                    "{own:?}, premise: it waits behind the commit"
                );
            }
            Self {
                own,
                alice,
                bob,
                carol,
                moved,
                uptime,
                relay,
                way,
                group,
                junk,
                sent,
            }
        }

        /// Alice's circle, Bob and Carol joined and Bob an admin.
        async fn founded(
            alice: &Party,
            [bob, carol]: [&Party; 2],
            relay: &ScriptedRelay,
            inbox: &ScriptedRelay,
        ) -> GroupId {
            let invited = vec![
                key_package(bob, inbox).await,
                key_package(carol, inbox).await,
            ];
            for member in [bob.id(), carol.id()] {
                alice.host.routing().set_inbox(member, endpoints(&[inbox]));
            }
            let mut request = circle_request(&endpoints(&[relay]), invited);
            request.initial_admins = vec![alice.id(), bob.id()];
            let mut d = alice.host.drive().await.expect("a hold");
            let (group, _) = d
                .create_group(request)
                .await
                .unwrap_or_else(|_| panic!("the circle is created"));
            drop(d);
            for party in [bob, carol] {
                for wrap in inbox.published() {
                    let wrap = VerifiedEvent::from_local(wrap);
                    let mut rx = party
                        .host
                        .receive(DriveMode::FinishOnly)
                        .await
                        .expect("a hold");
                    // One of the two wraps is the other's.
                    let _ = accept_welcome(&mut rx, &party.host, &a_state(), &wrap).await;
                }
                routed(party, &group, relay);
            }
            routed(alice, &group, relay);
            group
        }

        /// Leaves a commit of Alice's pending as `own` needs it; the commit
        /// as its relay was offered it, if it was.
        async fn left_pending(
            own: Own,
            alice: &Party,
            kill: &KillAfterIntent,
            relay: &ScriptedRelay,
            inbox: &ScriptedRelay,
            group: &GroupId,
        ) -> Option<nostr::prelude::Event> {
            let offered: Arc<Mutex<Vec<nostr::prelude::Event>>> = Arc::default();
            if own == Own::Dropped {
                let dave = Party::open();
                let invited = key_package(&dave, inbox).await;
                alice
                    .host
                    .routing()
                    .set_inbox(dave.id(), endpoints(&[inbox]));
                let invite = SendIntent::Invite {
                    group_id: group.clone(),
                    key_packages: vec![invited],
                    initial_admins: Vec::new(),
                };
                kill_in(alice, kill, invite).await;
            } else {
                let faults = [EngineWrite::FanoutPut, EngineWrite::OwnCommitIntentDelete];
                let armed = |on| {
                    for write in faults.into_iter().filter(|_| own == Own::Unrecorded) {
                        with_store(alice, |db, key| {
                            set_engine_write_fault_for_test(db, key, write, on).expect("set");
                        });
                    }
                };
                armed(true);
                let seen = Arc::clone(&offered);
                relay.on_publish(move |event| {
                    seen.lock().expect("the offers").push(event.clone());
                    Verdict::HangUp
                });
                let mut d = alice.host.drive().await.expect("a hold");
                let rename = SendIntent::UpdateGroupData {
                    group_id: group.clone(),
                    name: Some("renamed".to_owned()),
                    description: None,
                };
                let _ = d.send_host_change(rename).await;
                drop(d);
                armed(false);
                relay.on_publish(|_| Verdict::Keep);
            }
            let d = alice.host.drive().await.expect("a hold");
            assert!(
                matches!(d.epoch_state(group), Some(EpochState::PendingPublish(_))),
                "{own:?}, premise: the commit is pending"
            );
            assert_eq!(
                matches!(d.pending_commit(group), Ok(Some(_))),
                own.recorded(),
                "{own:?}, premise: a record, or none"
            );
            drop(d);
            let first = offered.lock().expect("the offers").first().cloned();
            first
        }

        /// [`Self::standing`], then the commit's end where a drive brings
        /// one, the removal not read by it.
        async fn left_unread(own: Own) -> Self {
            Self::left_unread_beside(own, 0).await
        }

        /// [`Self::left_unread`], with `junk` before it.
        async fn left_unread_beside(own: Own, junk: u8) -> Self {
            let circle = Self::standing_behind(own, junk, 0).await;
            circle.removal_fails(true);
            if own.recorded() {
                assert!(
                    circle.resolves().await,
                    "{own:?}, premise: what waited was not all read"
                );
            }
            circle
        }

        /// Makes reading the removal fail, or succeed again.
        fn removal_fails(&self, on: bool) {
            with_store(&self.alice, |db, key| {
                set_new_stored_message_fault_naming_for_test(
                    db,
                    key,
                    self.sent[1].id.as_bytes(),
                    on,
                )
                .expect("the fault is set");
            });
        }

        /// A full drive of Alice's that ends her commit; whether it failed.
        async fn resolves(&self) -> bool {
            if self.own == Own::Confirmed {
                self.relay.on_publish(|_| Verdict::Keep);
            } else if self.own == Own::RolledBack {
                refusing(&self.relay);
                self.way
                    .up
                    .store(true, std::sync::atomic::Ordering::Release);
            }
            self.moved.pass();
            self.uptime.advance(std::time::Duration::from_mins(1));
            let (state, rows) = (a_state(), Rows::default());
            let mut d = self.alice.host.drive().await.expect("a hold");
            let resumed = publishing(&self.alice, &state, &rows).resume(&mut d).await;
            assert!(
                matches!(d.epoch_state(&self.group), Some(EpochState::Stable { .. })),
                "{:?}, premise: the commit is resolved",
                self.own
            );
            drop(d);
            self.relay.on_publish(|_| Verdict::Keep);
            resumed.errored
        }

        /// Alice's next session, `between` run over her store with none open.
        fn restarted_over(
            self,
            between: impl FnOnce(&std::path::Path, &storage_sqlite::SqlCipherKey),
        ) -> Self {
            let store = self.alice.db_path();
            let alice = self.alice.closed();
            between(
                &store,
                &StorageConfig::test_sqlcipher_key().expect("the test key"),
            );
            let alice = alice.opened_with(on_hand(&self.moved, &self.uptime));
            routed(&alice, &self.group, &self.relay);
            Self { alice, ..self }
        }

        /// Alice's next session, reading the removal as any other event.
        fn restarted(self) -> Self {
            self.removal_fails(false);
            self.restarted_over(|_, _| ())
        }

        /// What Alice's seal of one location answers, and how many Carol,
        /// whom Bob removed, reads.
        async fn seal(&self) -> (Option<SendHeld>, usize) {
            let (state, rows) = (a_state(), Rows::default());
            let mut d = self.alice.host.drive().await.expect("a hold");
            let outcome = publishing(&self.alice, &state, &rows)
                .seal_location(&mut d, &self.group, a_fix(&self.alice), 0)
                .await
                .unwrap_or_else(|_| panic!("the seal is asked"));
            drop(d);
            if let Some(held) = deferred(&outcome) {
                return (Some(held), 0);
            }
            let event = sealed(outcome).0.expect("the event");
            (None, takes_in(&self.carol, &self.group, &[*event]).await)
        }

        /// Alice shares until a location is sealed, within `tries`: Carol
        /// reads none, and Bob reads the one sealed.
        async fn seals_within(&self, tries: usize, case: &str) {
            let own = self.own;
            for _ in 0..tries {
                let (held, read) = self.seal().await;
                assert_eq!(
                    read, 0,
                    "{own:?}, {case}: a removed member reads a location"
                );
                if held.is_none() {
                    let event = self.relay.published().last().cloned().expect("sent");
                    assert_eq!(
                        takes_in(&self.bob, &self.group, &[event]).await,
                        1,
                        "{own:?}, {case}: a member does not read the location"
                    );
                    return;
                }
                self.moved.pass();
            }
            panic!("{own:?}, {case}: the circle stays held");
        }

        async fn lists_carol(&self) -> bool {
            let rx = self
                .alice
                .host
                .receive(DriveMode::FinishOnly)
                .await
                .expect("a hold");
            listed(&rx, &self.group, &self.carol.id())
        }

        /// Everything Bob sent has been read, once each and in order.
        async fn everything_read(&self, case: &str) {
            let own = self.own;
            assert!(
                !self.lists_carol().await,
                "{own:?}, {case}: the removal is unread"
            );
            assert_eq!(
                handed_over(&self.alice),
                ["first", "second"],
                "{own:?}, {case}: the locations are not delivered once each, in order"
            );
        }

        async fn polls(&self, event: &nostr::prelude::Event) -> Result<PollOutcome, CircleError> {
            let (state, rows) = (a_state(), Rows::default());
            publishing(&self.alice, &state, &rows)
                .ingest_for_poll(
                    DriveMode::FinishOnly,
                    &VerifiedEvent::from_local(event.clone()),
                )
                .await
        }
    }

    /// What arrives while a commit of this device's is pending is read after
    /// a restart, with no further change of this device's, however that
    /// commit ended: a peer's commit is applied and its locations delivered.
    #[tokio::test(flavor = "multi_thread")]
    async fn what_waited_behind_an_own_commit_is_read_after_a_restart() {
        for own in EVERY_END {
            let circle = Parked::left_unread(own).await.restarted();
            settles(&circle.alice, &circle.moved, &[]).await;
            circle.everything_read("restarted").await;
        }
    }

    /// The same with no restart, once what failed the read is gone.
    #[tokio::test(flavor = "multi_thread")]
    async fn what_waited_behind_an_own_commit_is_read_with_no_restart() {
        for own in [Own::Confirmed, Own::RolledBack, Own::Dropped] {
            let circle = Parked::left_unread(own).await;
            circle.removal_fails(false);
            if own == Own::Dropped {
                circle.resolves().await;
            }
            circle.seals_within(2, "no restart").await;
            settles(
                &circle.alice,
                &circle.moved,
                std::slice::from_ref(&circle.group),
            )
            .await;
            circle.everything_read("no restart").await;
        }
    }

    /// A restart while the commit still stands changes nothing: what waited
    /// is read when the commit resolves, either way, once and in order.
    #[tokio::test(flavor = "multi_thread")]
    async fn what_waits_behind_a_commit_that_stands_over_a_restart_is_read_when_it_resolves() {
        for own in [Own::Confirmed, Own::RolledBack] {
            let circle = Parked::standing(own).await;
            circle.relay.on_publish(|_| Verdict::HangUp);
            let circle = circle.restarted();
            settles(
                &circle.alice,
                &circle.moved,
                std::slice::from_ref(&circle.group),
            )
            .await;
            assert!(handed_over(&circle.alice).is_empty(), "{own:?}: read early");
            assert_eq!(circle.seal().await.0, Some(SendHeld::AwaitingRelays));

            assert!(!circle.resolves().await, "{own:?}: the read failed");
            settles(
                &circle.alice,
                &circle.moved,
                std::slice::from_ref(&circle.group),
            )
            .await;
            circle.everything_read("the commit stood").await;
            circle.seals_within(1, "the commit stood").await;
        }
    }

    /// No location is sealed for a circle while a peer's commit that waited
    /// behind this device's own is unread, in the session that took it in
    /// and after a restart: a member it removes reads none, and the hold
    /// ends once it is read.
    #[tokio::test(flavor = "multi_thread")]
    async fn no_location_is_sealed_while_a_commit_that_waited_is_unread() {
        for own in EVERY_END {
            let circle = Parked::left_unread(own).await;
            for _ in 0..3 {
                let (held, _) = circle.seal().await;
                assert!(held.is_some(), "{own:?}: sealed over unread input");
            }
            circle.restarted().seals_within(2, "restarted").await;
        }
    }

    /// While the store takes no write, what an earlier process left unread
    /// behind its own commit cannot be handed back to be read: the seal is
    /// held, and the card reads the seal's cause for as long.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_lasting_store_error_reads_on_the_card_as_it_holds_the_seal() {
        for own in [Own::Confirmed, Own::RolledBack] {
            let circle = Parked::left_unread(own).await;
            circle.removal_fails(false);
            let circle = circle.restarted_over(|db, key| {
                set_stored_message_write_fault_for_test(db, key, true).expect("armed");
            });
            for _ in 0..2 {
                let (state, rows) = (a_state(), Rows::default());
                let mut d = finish_only(&circle.alice).await;
                assert_eq!(
                    publishing(&circle.alice, &state, &rows).send_held(&mut d, &circle.group),
                    SendHeld::StoredInput,
                    "{own:?}: the card reads another cause"
                );
                drop(d);
                assert_eq!(
                    circle.seal().await.0,
                    Some(SendHeld::StoredInput),
                    "{own:?}"
                );
            }
            with_store(&circle.alice, |db, key| {
                set_stored_message_write_fault_for_test(db, key, false).expect("cleared");
            });
            // One seal hands the input back, one reads it, one is made.
            circle.seals_within(3, "the store writes again").await;
        }
    }

    /// Between the open and the first advance nothing is sealed, whichever
    /// hold asks: a foreground drive, a background one, a receive plane's.
    #[tokio::test(flavor = "multi_thread")]
    async fn no_hold_seals_before_the_first_advance_after_an_open() {
        for own in EVERY_END {
            let mut circle = Parked::left_unread(own).await.restarted();
            for hold in 0..5 {
                let alice = &circle.alice;
                let background = |permitted| BackgroundSends {
                    permitted,
                    window: None,
                    epoch: alice.latch.epoch(),
                };
                let ask = async |rx: &mut Receive<'_>| {
                    send_location_read(rx, &alice.host, CIRCLE, &circle.group, a_fix(alice), 0)
                        .await
                        .err()
                };
                let host = &alice.host;
                let held = match hold {
                    0 => ask(&mut host.drive().await.expect("a hold")).await,
                    1 | 2 => {
                        let drive = host.drive_background(background(hold == 1)).await;
                        ask(&mut drive.unwrap_or_else(|_| panic!("a hold"))).await
                    }
                    3 => ask(&mut host.receive(DriveMode::Full).await.expect("a hold")).await,
                    _ => ask(&mut host.receive(DriveMode::FinishOnly).await.expect("a hold")).await,
                };
                assert_eq!(
                    held,
                    Some(LocationHeld::Sealing(SealHeld::StoredInput)),
                    "{own:?}, hold {hold}"
                );
                circle = circle.restarted();
            }
        }
    }

    /// A circle that could not be read, or whose rows could not be written,
    /// while the session opened seals nothing once it can be, until what
    /// waited in it is read; and it holds back no other circle's open.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_circle_unreadable_at_the_open_seals_nothing_until_what_waited_is_read() {
        for own in EVERY_END {
            for unreadable in [true, false] {
                let circle = Parked::left_unread(own).await;
                circle.removal_fails(false);
                let group = circle.group.clone();
                let record = circle.alice.host.store().get_group(&group).expect("read");
                let circle = circle.restarted_over(|db, key| {
                    if unreadable {
                        corrupt_group_record_for_test(db, key, &group).expect("overwritten");
                    } else {
                        set_stored_message_write_fault_for_test(db, key, true).expect("armed");
                    }
                });
                assert!(!circle.alice.host.open_pass_unfinished());
                let alice = &circle.alice;
                let mut rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
                let asked =
                    send_location_read(&mut rx, &alice.host, CIRCLE, &group, a_fix(alice), 0).await;
                assert_eq!(
                    asked.err(),
                    Some(LocationHeld::Sealing(SealHeld::StoredInput)),
                    "{own:?}, unreadable {unreadable}: sealed over what it could not read"
                );
                drop(rx);
                if unreadable {
                    circle
                        .alice
                        .host
                        .store()
                        .put_group_keeping_roster(&record)
                        .expect("put back");
                } else {
                    with_store(&circle.alice, |db, key| {
                        set_stored_message_write_fault_for_test(db, key, false).expect("cleared");
                    });
                }
                let mut rx = circle
                    .alice
                    .host
                    .receive(DriveMode::FinishOnly)
                    .await
                    .expect("a hold");
                let _ = rx.local(Some(&group), |rt| {
                    rt.retry_hydrate_quarantined_group(&group)
                });
                assert!(
                    matches!(rx.epoch_state(&group), Some(EpochState::Stable { .. })),
                    "{own:?}, premise: the circle is live"
                );
                drop(rx);
                routed(&circle.alice, &group, &circle.relay);
                let case = if unreadable { "unread" } else { "unwritten" };
                circle.seals_within(3, case).await;
                circle.everything_read(case).await;
            }
        }
    }

    /// Events of no member's that waited beside a member's, or alone, hold
    /// the circle for one try and never again.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_outsiders_events_that_waited_do_not_keep_the_circle_held() {
        for own in EVERY_END {
            let circle = Parked::left_unread_beside(own, 3).await;
            if own.recorded() {
                circle.removal_fails(false);
                circle.seals_within(2, "beside junk, no restart").await;
            }
            let circle = circle.restarted();
            circle.seals_within(2, "beside junk").await;
            for event in &circle.junk {
                assert_eq!(
                    row_state(&circle.alice, event),
                    Some(MessageState::PeelDeferred),
                    "{own:?}, premise: it is still unread"
                );
            }
            circle.seals_within(1, "junk kept").await;
            circle
                .restarted()
                .seals_within(2, "junk kept, restarted")
                .await;
        }
    }

    /// A member's messages the engine errs on, ahead of what else waited,
    /// neither hide the commit behind them nor keep the circle held.
    #[tokio::test(flavor = "multi_thread")]
    async fn messages_the_engine_errs_on_do_not_keep_the_circle_held() {
        const AHEAD: usize = 3;
        for restart in [false, true] {
            let mut circle = Parked::standing_behind(Own::Confirmed, 0, AHEAD).await;
            assert!(circle.resolves().await, "premise: the engine errs");
            if restart {
                circle = circle.restarted();
            }
            // One read each, and one more for what is behind them.
            circle.seals_within(AHEAD + 2, "beside errors").await;
            circle.everything_read("beside errors").await;
            circle.seals_within(1, "after errors").await;
        }
    }

    /// A relay that sends what waited again after a restart has it taken in
    /// once, and a cursor passes none of it while a commit in it is unread.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_redelivery_after_a_restart_is_taken_in_once_and_never_passed_unread() {
        for own in EVERY_END {
            let circle = Parked::left_unread(own).await.restarted_over(|_, _| ());
            let [_, removal, _] = &circle.sent;
            // Its read still fails.
            let polled = circle.polls(removal).await;
            assert!(circle.lists_carol().await, "{own:?}, premise");
            assert!(
                polled.is_err()
                    || polled.is_ok_and(|polled| polled.verdict == ReceiveOnlyOutcome::Deferred),
                "{own:?}: passed unread"
            );

            circle.removal_fails(false);
            for _ in 0..2 {
                for event in &circle.sent {
                    let polled = circle.polls(event).await;
                    let passed =
                        polled.is_ok_and(|polled| polled.verdict == ReceiveOnlyOutcome::Applied);
                    // Passed with the removal unread, it is the engine's to
                    // read before anything is sealed.
                    if passed && event.id == removal.id && circle.lists_carol().await {
                        let (held, read) = circle.seal().await;
                        assert_eq!(read, 0, "{own:?}: a removed member reads a location");
                        assert!(
                            held.is_some() || !circle.lists_carol().await,
                            "{own:?}: passed and forgotten"
                        );
                    }
                    circle.moved.pass();
                }
            }
            settles(
                &circle.alice,
                &circle.moved,
                std::slice::from_ref(&circle.group),
            )
            .await;
            circle.everything_read("redelivered").await;
        }
    }

    // ── A hold still owed ────────────────────────────────────────────────────

    /// Alice's circle with Bob, whose queued removal MDK refused while no hold
    /// can be written, so the hold is owed; the circle's commits go by a way
    /// that is down.
    struct Owing {
        alice: Party,
        bob: Party,
        relay: ScriptedRelay,
        way: Way,
        group: GroupId,
        moved: Moved,
        uptime: Arc<HandUptime>,
        targets: Arc<UnreadTargets>,
    }

    impl Owing {
        async fn a_hold() -> Self {
            let (moved, uptime) = (Moved::new(), Arc::new(HandUptime::default()));
            let targets = Arc::new(UnreadTargets::default());
            let beside = Beside {
                notes: targets.clone(),
                ..Beside::default()
            };
            let alice = Party::open_beside(on_hand(&moved, &uptime), beside);
            let (bob, relay, group) = a_circle_bob_joined(&alice, Clocks::default()).await;
            targets
                .unkept
                .store(true, std::sync::atomic::Ordering::Release);
            let way = Way::down_to(&relay).await;
            let owing = Self {
                alice,
                bob,
                relay,
                way,
                group,
                moved,
                uptime,
                targets,
            };
            let intent_id = MessageId::new(vec![7; 32]);
            let (host, group) = (&owing.alice.host, &owing.group);
            assert!(host
                .notes()
                .keep_asked_change(group, &intent_id, &[owing.bob.id()]));
            let refused = AccountDeviceEffects {
                events: vec![GroupEvent::QueuedIntentRefused {
                    group_id: group.clone(),
                    intent_id,
                    intent_kind: "remove_members".to_owned(),
                    reason: "not_group_admin".to_owned(),
                    artifact: None,
                    size_class: None,
                }],
                ..AccountDeviceEffects::default()
            };
            let d = host.drive().await.expect("a hold");
            let _ = fold_effects(&d, host, &refused);
            drop(d);
            owing.is_owed();
            routed_by(&owing.alice, &owing.group, &owing.way.url);
            owing
        }

        fn is_owed(&self) {
            assert_eq!(self.alice.host.gate().owed_holds().len(), 1, "not owed");
        }

        /// The user asks for Bob's removal.
        async fn removes_bob(&self) -> EvolutionStatus {
            let (state, rows) = (a_state(), Rows::default());
            let mut d = self.alice.host.drive().await.expect("a hold");
            let asked = publishing(&self.alice, &state, &rows)
                .remove_members(&mut d, &self.group, vec![self.bob.id()])
                .await
                .unwrap_or_else(|_| panic!("the removal is asked"));
            drop(d);
            asked.status
        }

        /// A full drive past every wait. Whether a commit is pending after
        /// it, and whether Bob is listed.
        async fn resumed(&self) -> (bool, bool) {
            self.moved.pass();
            self.uptime.advance(std::time::Duration::from_mins(1));
            let (state, rows) = (a_state(), Rows::default());
            state.owe_advance(std::slice::from_ref(&self.group));
            let mut d = self.alice.host.drive().await.expect("a hold");
            let _ = publishing(&self.alice, &state, &rows).resume(&mut d).await;
            let pending = d
                .pending_commit(&self.group)
                .unwrap_or_else(|_| panic!("the commit is read"));
            let after = (pending.is_some(), listed(&d, &self.group, &self.bob.id()));
            drop(d);
            after
        }

        /// Once the commit that takes Bob off the roster is pending the hold
        /// can be written again: it stays owed.
        async fn stays_owed_while_pending(&self) {
            assert_eq!(self.resumed().await, (true, false), "premise: pending");
            self.is_owed();
            self.targets
                .unkept
                .store(false, std::sync::atomic::Ordering::Release);
            assert_eq!(self.resumed().await, (true, false), "premise: pending");
            self.is_owed();
        }

        fn way_up(&self) {
            self.way
                .up
                .store(true, std::sync::atomic::Ordering::Release);
        }

        /// What holds the circle's next location, and how many were sent.
        async fn shares(&self) -> (Option<SendHeld>, usize) {
            self.relay.on_publish(|_| Verdict::Keep);
            let offered = self.relay.offers();
            let (state, rows) = (a_state(), Rows::default());
            let mut d = self.alice.host.drive().await.expect("a hold");
            let sealed = publishing(&self.alice, &state, &rows)
                .seal_location(&mut d, &self.group, a_fix(&self.alice), 0)
                .await
                .unwrap_or_else(|_| panic!("the seal is asked"));
            drop(d);
            (deferred(&sealed), self.relay.offers() - offered)
        }
    }

    /// A hold owed for a member stands while a removal of them the user asked
    /// for again is pending: refused, it holds the circle for them.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_removal_asked_again_and_refused_leaves_nothing_sealed_for_its_member() {
        let owing = Owing::a_hold().await;
        assert_eq!(owing.removes_bob().await, EvolutionStatus::Unresolved);
        owing.stays_owed_while_pending().await;
        refusing(&owing.relay);
        owing.way_up();
        assert_eq!(owing.resumed().await, (false, true), "premise: refused");
        assert_eq!(
            owing.shares().await,
            (Some(SendHeld::RemovalUnmade), 0),
            "sealed for a member whose removal stands refused"
        );
        let held = owing.targets.removal_targets(&owing.group);
        assert!(held == Some(vec![owing.bob.id()]), "not written");
    }

    /// A hold owed for a member who then leaves ends once a relay takes the
    /// commit of their leave, and not before: refused, it holds the circle.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_owed_hold_ends_with_its_members_leave_only_once_that_is_made() {
        for made in [true, false] {
            let owing = Owing::a_hold().await;
            owing.relay.on_publish(|_| Verdict::Keep);
            let before = owing.relay.published().len();
            let mut d = owing.bob.host.drive().await.expect("a hold");
            let left = d
                .send(SendIntent::Leave {
                    group_id: owing.group.clone(),
                })
                .await;
            assert!(matches!(left, Ok(Ok(_))), "premise: Bob leaves");
            drop(d);
            let leave = owing.relay.published()[before..].to_vec();
            assert_eq!(takes_in(&owing.alice, &owing.group, &leave).await, 0);
            owing.stays_owed_while_pending().await;

            if !made {
                refusing(&owing.relay);
            }
            owing.way_up();
            assert_eq!(owing.resumed().await, (false, !made), "premise");
            let held = (!made).then_some(SendHeld::RemovalUnmade);
            assert_eq!(owing.shares().await, (held, usize::from(made)));
            assert!(owing.alice.host.gate().owed_holds().is_empty());
            let told = owing
                .targets
                .stands(&owing.group, ChangeNote::QueuedRemovalDropped);
            assert_eq!(told, Some(!made));
        }
    }
}
