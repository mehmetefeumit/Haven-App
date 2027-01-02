//! The session host: MDK's account-device runtime behind one lock.
//!
//! Everything Haven asks of the runtime goes through one of three guards.
//! [`Reading`] reads. [`Receive`] is what every plane holds: it takes events
//! in, advances a circle and drains, and reaches no publishing call of the
//! runtime's but in the abandon of a removal the user dismissed, which stages
//! a self-update and undoes it before anything of its own is sent. [`Drive`]
//! is the foreground full drive's and the change driver's, and the only place
//! the runtime's sending calls are spelled.
//!
//! What the UI reads is served from a snapshot ([`CircleView`]) and never
//! waits for the lock. The snapshot is written only with the lock held, from
//! the runtime's own state: at the open, when a guard that could have changed
//! a circle is dropped, and before that when its holder reads the snapshot
//! again ([`Receive::refresh_reads`]).
//!
//! A runtime call is never cancelled by Haven. No guard method wraps one in a
//! timeout or a `select!`; a deadline is the adapter's, or is checked by the
//! caller between two calls. A caller that drops a guard method's future all
//! the same is seen when the guard is dropped ([`SessionHost::take_redrain_owed`]).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, PoisonError, RwLock};

use cgka_engine::group_lifecycle::RejoinOffers;
use cgka_traits::app_components::{
    decode_nostr_routing_v1, AppComponentId, GROUP_MESSAGE_RETENTION_COMPONENT_ID,
    NOSTR_ROUTING_COMPONENT_ID,
};
use cgka_traits::engine::{
    CreateGroupRequest, GroupHydrationQuarantineReason, KeyPackage, SendIntent,
};
use cgka_traits::engine_state::EpochState;
use cgka_traits::error::EngineError;
use cgka_traits::maintenance::{KeyPackageLifecycleState, PeriodicMaintenancePolicy};
use cgka_traits::storage::{
    ChangeNotDelivered, GroupStorage, MaintenanceStorage, OutboundFanoutStorage,
    OutboundIntentStorage, StorageError, StorageResult,
};
use cgka_traits::welcome::PendingWelcome;
use cgka_traits::{FanoutMlsState, OutboundFanout, Timestamp, TransportDelivery};
use marmot_session::{
    AccountDeviceRuntime, AccountError, AccountResult, CreateGroupEffects, ForeignSlotOutcome,
    ForeignSlotPublication, KeyPackageRequirements, MaintenanceDue, MaintenanceTiming,
    MonotonicClock, PendingCommit, PreparedSessionSend, ReInitAutoUpgradeTiers, SessionEffects,
    SessionError, SessionOpenTimings, SessionResult, TransportRoutingPolicy,
};
use nostr::prelude::{EventId, Kind, PublicKey};
use storage_sqlite::SqliteAccountStorage;
use tokio::sync::{MappedMutexGuard, Mutex, MutexGuard};
use transport_nostr_peeler::NostrInboxSealer;

use super::commit_notes::{ChangeNote, ChangeNotice, CommitNotes};
use super::key_packages::HavenKeyPackagePublisher;
use super::maintenance::MaintenanceMarks;
use super::open::{hand_back_parked_input, OpenPass, RuntimeParts};
use super::open_timings::{MigrationBuckets, SessionOpenBuckets};
use super::reads::SessionHeld;
use super::receive::leave_unrouted;
use super::storage::LiveSessionGuard;
use super::types::{
    AccountDeviceEffects, AccountIngestEffects, EpochId, GroupId, MdkErrorKind, MemberId,
    MessageId, MlsGroup, MlsMember,
};
use crate::relay::fanout::DriveMode;
use crate::relay::runtime_transport::{
    BackgroundSends, HavenAdapter, HavenRouting, Offering, PublishGate,
};
use crate::relay::send_pool::SendPool;

/// MDK's runtime over Haven's transport.
pub type Runtime = AccountDeviceRuntime<HavenAdapter, HavenRouting, HavenKeyPackagePublisher>;

/// The answer to a caller the session cannot serve now: the lock is held and
/// the caller must not wait, or the open's pass over the store is unfinished.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Held;

impl From<Held> for crate::nostr::error::NostrError {
    fn from(_: Held) -> Self {
        Self::EngineHeld
    }
}

/// Whether the runtime answers for a circle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// It holds the circle and reads its record.
    Live,
    /// It set the circle aside at hydrate; a retry may bring it back.
    Quarantined,
    /// It does not answer for the circle: not hydrated, or unreadable.
    Unread,
}

/// One circle as the UI reads it, taken from the runtime with the lock held.
///
/// A read the runtime refused keeps its fixed code (`Err`), so one circle's
/// failure is that circle's and never the list's.
///
/// `Debug` is hand-written: the record, the roster and the relays are
/// identifiers (Security Rule 15).
#[derive(Clone)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent facts the runtime reports, not states of one machine"
)]
pub struct CircleView {
    /// Whether the runtime answers for the circle.
    pub standing: Standing,
    /// MDK's record: the runtime's, or the stored one for a circle it does
    /// not answer for.
    pub record: Option<MlsGroup>,
    /// Disbanded: the engine state or the record's tombstone says so.
    pub disbanded: bool,
    /// Member pubkeys, hex.
    pub members: Result<Vec<String>, &'static str>,
    /// Admin pubkeys.
    pub admins: Result<Vec<[u8; 32]>, &'static str>,
    /// The Nostr routing component: the `h` id and the relays.
    pub routing: Result<([u8; 32], Vec<String>), &'static str>,
    /// The declared message retention (component 0x8005), `None` when the
    /// circle declares none or zero.
    pub retention_secs: Result<Option<u64>, &'static str>,
    /// The circle's pending commit, if it has one.
    pub pending_commit: Option<PendingCommit>,
    /// A commit of this device's is staged: with [`Self::pending_commit`]
    /// `None`, staged with no record of its sending.
    pub staged: bool,
    /// The runtime holds the circle at a settled epoch: nothing of its own
    /// is staged, and it is neither halted nor ended.
    pub stable: bool,
    /// A removal of this device's is staged and nothing sends it
    /// ([`UnsentRemoval`]); a read the store refused counts as one.
    pub removal_unsent: bool,
    /// A change of this device's was not delivered and is not yet told.
    pub changes_not_delivered: bool,
    /// A leave is in progress.
    pub leaving: bool,
    /// A leave is owed another drive.
    pub leave_redrive_owed: bool,
    /// The runtime holds input for the circle it has not taken in: buffered
    /// convergence input, a deferred peel that is due, or a parked pass. A
    /// read the runtime refused counts as held.
    pub stored_input: bool,
}

impl std::fmt::Debug for CircleView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CircleView")
            .field("standing", &self.standing)
            .field("disbanded", &self.disbanded)
            .field("pending_commit", &self.pending_commit.is_some())
            .field("removal_unsent", &self.removal_unsent)
            .field("leaving", &self.leaving)
            .field("stored_input", &self.stored_input)
            .finish_non_exhaustive()
    }
}

/// The read snapshot: every circle's view and the account-wide id sets.
#[derive(Default)]
pub(super) struct Snapshot {
    pub(super) circles: HashMap<GroupId, Arc<CircleView>>,
    pub(super) quarantined: Vec<GroupId>,
    pub(super) unhydrated: Vec<GroupId>,
}

fn kind_of<T, E: MdkErrorKind>(result: Result<T, E>) -> Result<T, &'static str> {
    result.map_err(|e| e.kind())
}

/// A removal of this device's that its circle's epoch is still waiting on
/// and that nothing will send.
///
/// It is staged, with its intent recorded and no fanout row. A process killed between the staging and the row leaves one,
/// and so does a store an earlier release left staged with no record; MDK
/// re-sends neither, and a location sealed beside it would reach the members
/// it removes.
///
/// `Debug` is hand-written: the commit and the members are identifiers
/// (Security Rule 15).
#[derive(Clone, PartialEq, Eq)]
pub struct UnsentRemoval {
    /// The staged commit.
    pub commit: MessageId,
    /// Whom it removes.
    pub members: Vec<MemberId>,
}

impl std::fmt::Debug for UnsentRemoval {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UnsentRemoval").finish_non_exhaustive()
    }
}

/// Why no location may be sealed for a circle now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SealHeld {
    /// An [`UnsentRemoval`] stands, or the store could not say.
    RemovalUnsent,
    /// The runtime holds input for the circle it has not taken in (Security
    /// Rule 12), or Haven input an earlier version kept that the engine
    /// has not answered for (`T-UPGRADE-ONLY`), or either could not say.
    StoredInput,
}

/// Why a hold made no call for a circle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotMade {
    /// The circle owes an [`UnsentRemoval`] and this is not that removal
    /// asked again, or the store could not say. No commit is applied to the
    /// circle until the removal is sent: one would bring its members back.
    RemovalUnsent,
    /// A location is sealed through [`Receive::sealing`], never sent as an
    /// intent.
    Location,
    /// The user left the circle, or the rows could not say
    /// ([`Receive::left`]).
    Left,
}

/// The [`UnsentRemoval`] of a circle whose live epoch is `epoch`.
fn unsent_removal(
    rt: &dyn RuntimeReads,
    store: &SqliteAccountStorage,
    group: &GroupId,
    epoch: EpochId,
) -> StorageResult<Option<UnsentRemoval>> {
    for intent in store.list_own_commit_intents(Some(group))? {
        let SendIntent::RemoveMembers { members, .. } = intent.intent else {
            continue;
        };
        if intent.source_epoch != epoch || store.outbound_fanout(&intent.commit_id)?.is_some() {
            continue;
        }
        // Only a commit still staged takes its targets off the roster; one
        // undone leaves them on it. A roster that cannot be read is empty.
        let roster = rt.members(group).unwrap_or_default();
        if members
            .iter()
            .all(|member| roster.iter().any(|on| on.id == *member))
        {
            continue;
        }
        // Asked again: staged under a record MDK holds until a relay answers,
        // or queued behind input not yet taken in, which MDK makes against
        // whatever epoch that input lands the circle on.
        if restaged(store, group, epoch, &members)? {
            continue;
        }
        let queued = store.list_queued_outbound_intents(group)?;
        if !queued
            .iter()
            .any(|queued| asks_again(&queued.intent, &members))
        {
            return Ok(Some(UnsentRemoval {
                commit: intent.commit_id,
                members,
            }));
        }
    }
    Ok(None)
}

/// Whether a removal of every one of `members`, staged on `epoch`, waits on
/// its relays under MDK's record.
fn restaged(
    store: &SqliteAccountStorage,
    group: &GroupId,
    epoch: EpochId,
    members: &[MemberId],
) -> StorageResult<bool> {
    for intent in store.list_own_commit_intents(Some(group))? {
        if intent.source_epoch == epoch
            && asks_again(&intent.intent, members)
            && store
                .outbound_fanout(&intent.commit_id)?
                .is_some_and(|record| matches!(record.mls_state(), FanoutMlsState::Pending(_)))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether `intent` asks again for the removal of every one of `members`.
fn asks_again(intent: &SendIntent, members: &[MemberId]) -> bool {
    matches!(intent, SendIntent::RemoveMembers { members: asked, .. }
        if members.iter().all(|member| asked.contains(member)))
}

/// The circle's [`UnsentRemoval`]. A circle the runtime does not hold owes
/// none: the runtime refuses every call made for it.
///
/// # Errors
///
/// When the store or the runtime cannot say.
fn owed_removal(
    rt: &dyn RuntimeReads,
    store: &SqliteAccountStorage,
    group: &GroupId,
) -> StorageResult<Option<UnsentRemoval>> {
    let record = match rt.group_record(group) {
        Ok(record) => record,
        Err(AccountError::Session(SessionError::Engine(error)) | AccountError::Engine(error))
            if matches!(
                error,
                EngineError::UnknownGroup(_) | EngineError::Storage(StorageError::NotFound)
            ) =>
        {
            return Ok(None);
        }
        Err(_) => return Err(StorageError::Backend(UNREAD.to_owned())),
    };
    unsent_removal(rt, store, group, record.epoch)
}

const UNREAD: &str = "a circle's record could not be read";
const UNKEPT: &str = "who a removal set aside named could not be read";

/// The circle a send is for.
pub(super) const fn intent_group(intent: &SendIntent) -> &GroupId {
    match intent {
        SendIntent::AppMessage { group_id, .. }
        | SendIntent::Invite { group_id, .. }
        | SendIntent::RecoverMembers { group_id, .. }
        | SendIntent::RemoveMembers { group_id, .. }
        | SendIntent::AddOwnAccountDevices { group_id, .. }
        | SendIntent::RemoveOwnAccountDevices { group_id, .. }
        | SendIntent::LinkDevice { group_id, .. }
        | SendIntent::UnlinkDevice { group_id, .. }
        | SendIntent::RecordRemovedSlot { group_id, .. }
        | SendIntent::ImportDeviceGroupRejections { group_id, .. }
        | SendIntent::MarkDeviceGroupMoved { group_id, .. }
        | SendIntent::Leave { group_id }
        | SendIntent::StepDownAndLeave { group_id }
        | SendIntent::SelfUpdate { group_id }
        | SendIntent::UpdateAppComponents { group_id, .. }
        | SendIntent::ReplaceDeviceEntry { group_id, .. }
        | SendIntent::ReplaceAccountEntry { group_id, .. }
        | SendIntent::UpdateGroupData { group_id, .. }
        | SendIntent::EnableDisbanding { group_id }
        | SendIntent::EnableAccountDevices { group_id }
        | SendIntent::Disband { group_id } => group_id,
    }
}

/// Whether the runtime holds input for the circle it has not taken in; a
/// read it refused counts as held.
fn holds_stored_input(rt: &mut Runtime, group: &GroupId) -> bool {
    rt.has_pending_convergence_inputs(group).unwrap_or(true)
        || rt.convergence_pass_parked(group).unwrap_or(true)
        || rt
            .deferred_peel_cutoff_delay_ms(group)
            .map_or(true, |due| due == Some(0))
}

/// One circle's view, or `None` for a circle neither the runtime nor the
/// store holds any more.
fn view_of(
    rt: &mut Runtime,
    store: &SqliteAccountStorage,
    group: &GroupId,
    quarantined: &[GroupId],
) -> Option<CircleView> {
    let live = rt.group_record(group).ok();
    let standing = if quarantined.contains(group) {
        Standing::Quarantined
    } else if live.is_some() {
        Standing::Live
    } else {
        Standing::Unread
    };
    let removal_unsent = live.as_ref().is_some_and(|record| {
        unsent_removal(&*rt, store, group, record.epoch).map_or(true, |unsent| unsent.is_some())
    });
    // A record the store holds and cannot read keeps the circle in view, as
    // unread: only one it no longer holds drops it.
    let record = match live {
        Some(record) => Some(record),
        None => match store.get_group(group) {
            Ok(record) => Some(record),
            Err(StorageError::NotFound) => return None,
            Err(_) => None,
        },
    };
    let state = rt.epoch_state(group);
    let disbanded = record
        .as_ref()
        .is_some_and(|record| record.disbanded.is_some())
        || matches!(state, Some(EpochState::Disbanded(_)));
    let members = kind_of(rt.members(group)).map(|members| {
        members
            .into_iter()
            .map(|member| hex::encode(member.id.as_slice()))
            .collect()
    });
    let routing = kind_of(rt.app_component(group, NOSTR_ROUTING_COMPONENT_ID)).and_then(|raw| {
        let raw = raw.ok_or("group has no nostr routing component")?;
        let routing = decode_nostr_routing_v1(&raw).map_err(|_| "routing decode failed")?;
        Ok((routing.nostr_group_id, routing.relays))
    });
    let retention_secs = kind_of(rt.app_component(group, GROUP_MESSAGE_RETENTION_COMPONENT_ID))
        .and_then(|raw| {
            let Some(raw) = raw else { return Ok(None) };
            let encoded: [u8; 8] = raw
                .as_slice()
                .try_into()
                .map_err(|_| "message-retention component must be 8 bytes")?;
            Ok(Some(u64::from_be_bytes(encoded)).filter(|secs| *secs > 0))
        });
    let stored_input = holds_stored_input(rt, group);
    Some(CircleView {
        standing,
        record,
        disbanded,
        members,
        admins: kind_of(rt.admin_pubkeys(group)),
        routing,
        retention_secs,
        pending_commit: rt.pending_commit(group).ok().flatten(),
        staged: matches!(state, Some(EpochState::PendingPublish(_))),
        stable: matches!(state, Some(EpochState::Stable { .. })),
        removal_unsent,
        changes_not_delivered: rt
            .group_changes_not_delivered(group)
            .is_ok_and(|changes| !changes.is_empty()),
        leaving: rt.leave_in_progress(group).unwrap_or(false),
        leave_redrive_owed: rt.leave_redrive_owed(group).unwrap_or(false),
        stored_input,
    })
}

/// How a hold opens the gate.
#[derive(Clone, Copy)]
pub enum HoldGate {
    /// In this mode for the whole hold.
    Mode(DriveMode),
    /// For a call that was given a token: decided at every send, and cut when
    /// the latch moves past the token.
    Background(BackgroundSends),
}

impl HoldGate {
    /// Whether the hold may begin new work whatever happens in it.
    #[must_use]
    pub const fn is_full(self) -> bool {
        matches!(self, Self::Mode(DriveMode::Full))
    }
}

impl From<DriveMode> for HoldGate {
    fn from(mode: DriveMode) -> Self {
        Self::Mode(mode)
    }
}

impl From<BackgroundSends> for HoldGate {
    fn from(sends: BackgroundSends) -> Self {
        Self::Background(sends)
    }
}

/// Which circles a hold may have changed.
#[derive(Default)]
struct Touched {
    all: bool,
    groups: HashSet<GroupId>,
}

/// What [`SessionHost::assemble`] is given by the open.
pub(super) struct HostParts {
    pub(super) runtime: Runtime,
    pub(super) parts: RuntimeParts,
    pub(super) store: SqliteAccountStorage,
    pub(super) sealer: Arc<NostrInboxSealer>,
    pub(super) gate: Arc<PublishGate>,
    pub(super) routing: HavenRouting,
    pub(super) identity: PublicKey,
    pub(super) notes: Arc<dyn CommitNotes>,
    pub(super) pass: OpenPass,
    pub(super) uptime: Arc<dyn MonotonicClock>,
    pub(super) open_timings: SessionOpenBuckets,
    pub(super) migration: MigrationBuckets,
    pub(super) live: LiveSessionGuard,
}

/// The store of every live session in this process, for [`owns_event`].
static LIVE_STORES: StdMutex<Vec<(u64, SqliteAccountStorage)>> = StdMutex::new(Vec::new());

static NEXT_STORE: AtomicU64 = AtomicU64::new(0);

/// The events whose records a session left when it ended: only a later
/// session's runtime may send them, so they stay refused for the life of the
/// process.
static LEFT_BEHIND: StdMutex<BTreeSet<Vec<u8>>> = StdMutex::new(BTreeSet::new());

/// Every event `store` has a record of sending: a group message's fanout row,
/// and a Welcome's delivery record, which names its gift wrap (tracker
/// T-SECOND-HANDLE).
fn recorded_sends(store: &SqliteAccountStorage) -> StorageResult<Vec<MessageId>> {
    let rows = store.list_outbound_fanouts()?;
    let welcomes = store.list_transport_fanouts()?;
    Ok(rows
        .iter()
        .map(|row| row.message_id().clone())
        .chain(welcomes.into_iter().map(|record| record.id))
        .collect())
}

/// Whether the event `id` names, of kind `kind`, has a record in a live
/// session of this process ([`recorded_sends`]), so that session's runtime is
/// its only sender (Security Rule 13.1, the relay layer's half).
///
/// A relay's `OK` names an event and nothing else: a second sender of a
/// recorded event would have its answers counted as the record's own. Read
/// from the records themselves, so one counts from the moment the runtime
/// writes it until the moment it is deleted. A store that cannot answer counts
/// as holding one. A recorded event is a kind-445 group message or a
/// kind-1059 gift wrap, the only envelopes MDK's transport carries, so any
/// other kind is answered without a read.
#[must_use]
pub fn owns_event(id: &EventId, kind: Kind) -> bool {
    // By number: `Kind::Custom(445)` is the same kind as `MlsGroupMessage`.
    if kind != Kind::MlsGroupMessage && kind != Kind::GiftWrap {
        return false;
    }
    let message = MessageId::new(id.as_bytes().to_vec());
    // The registry's lock first, as a session's end takes them.
    let live = LIVE_STORES.lock().unwrap_or_else(PoisonError::into_inner);
    let left = LEFT_BEHIND
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .contains(message.as_slice());
    left || live
        .iter()
        .any(|(_, store)| recorded_sends(store).map_or(true, |sends| sends.contains(&message)))
}

/// The one live session over an account's MLS store (Security Rule 14).
pub struct SessionHost {
    /// The one engine lock. Private to this module: a guard is the only way
    /// to the runtime. `None` only after [`Self::reopen_if_outrun`] dropped
    /// the runtime and could build no other.
    runtime: Mutex<Option<Runtime>>,
    /// What a runtime over the store is built from.
    parts: RuntimeParts,
    /// A clone of the handle the runtime was opened with: one connection.
    /// Written only with the lock held, or before the runtime exists.
    store: SqliteAccountStorage,
    sealer: Arc<NostrInboxSealer>,
    /// Shared with the adapter. Its mode is written only under the lock.
    gate: Arc<PublishGate>,
    routing: HavenRouting,
    identity: PublicKey,
    notes: Arc<dyn CommitNotes>,
    pass: OpenPass,
    /// The runtime's monotonic clock.
    uptime: Arc<dyn MonotonicClock>,
    pub(super) snapshot: RwLock<Snapshot>,
    redrain_owed: AtomicBool,
    /// Until a hold has asked again for every removal the open found unsent
    /// that it may ask for.
    asks_owed: AtomicBool,
    /// What asking again, or an abandon, drained from the runtime, until it
    /// is taken.
    asked_again: StdMutex<Vec<AccountDeviceEffects>>,
    open_timings: SessionOpenBuckets,
    migration: MigrationBuckets,
    groups_at_open: Vec<GroupId>,
    marks: MaintenanceMarks,
    /// This session's entry in [`LIVE_STORES`].
    registered: u64,
    /// Declared last so it is dropped last: the store's path is released only
    /// once the runtime is gone.
    _live: LiveSessionGuard,
}

impl Drop for SessionHost {
    fn drop(&mut self) {
        let mut live = LIVE_STORES.lock().unwrap_or_else(PoisonError::into_inner);
        // Under the registry's lock, so no read of [`owns_event`] falls
        // between the store leaving it and its records being kept. Records
        // that cannot be listed keep the store itself in the registry: it owns
        // everything while it cannot answer, and exactly its records once it
        // can.
        let Ok(sends) = recorded_sends(&self.store) else {
            return;
        };
        LEFT_BEHIND
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend(sends.iter().map(|id| id.as_slice().to_vec()));
        live.retain(|(registered, _)| *registered != self.registered);
    }
}

impl std::fmt::Debug for SessionHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionHost")
            .field("identity", &"<redacted>")
            .finish_non_exhaustive()
    }
}

impl SessionHost {
    pub(super) fn assemble(mut parts: HostParts) -> Self {
        let mut snapshot = Snapshot::default();
        snapshot.apply(read_views(
            Vec::new(),
            &mut parts.runtime,
            &parts.store,
            &Touched {
                all: true,
                groups: HashSet::new(),
            },
        ));
        let groups_at_open = snapshot.answered_for();
        crate::relay::fanout::route_at_open(
            &parts.runtime,
            &parts.routing,
            &*parts.notes,
            &groups_at_open,
        );
        let registered = NEXT_STORE.fetch_add(1, Ordering::Relaxed);
        LIVE_STORES
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((registered, parts.store.clone()));
        Self {
            runtime: Mutex::new(Some(parts.runtime)),
            parts: parts.parts,
            store: parts.store,
            sealer: parts.sealer,
            gate: parts.gate,
            routing: parts.routing,
            identity: parts.identity,
            notes: parts.notes,
            pass: parts.pass,
            uptime: parts.uptime,
            snapshot: RwLock::new(snapshot),
            redrain_owed: AtomicBool::new(false),
            asks_owed: AtomicBool::new(true),
            asked_again: StdMutex::default(),
            open_timings: parts.open_timings,
            migration: parts.migration,
            groups_at_open,
            marks: MaintenanceMarks::default(),
            registered,
            _live: parts.live,
        }
    }

    /// The lock, for reads only. Changes nothing the gate or the snapshot
    /// hold.
    ///
    /// # Errors
    ///
    /// [`Held`] while the session has no runtime
    /// ([`Self::reopen_if_outrun`]).
    pub async fn reading(&self) -> Result<Reading<'_>, Held> {
        runtime_of(self.runtime.lock().await).map(Reading)
    }

    /// Opens the session anew, in place, when the once-only steps of its
    /// open's pass ran over a store its runtime had already read: that
    /// runtime is dropped and another is built over what the steps left,
    /// under the same single-session guard (Security Rule 14). Returns
    /// whether it was; `false` for a session nothing outran, which a hold
    /// may have been granted of and which is never reopened.
    ///
    /// # Errors
    ///
    /// [`Held`] when it could not be reopened yet, and a later call asks
    /// again: the pass could not finish, and the runtime stands as it was;
    /// or no runtime could be built, and the session has none until one is.
    pub async fn reopen_if_outrun(&self) -> Result<bool, Held> {
        let mut slot = self.runtime.lock().await;
        if !self.pass.outrun() {
            return Ok(false);
        }
        // As at an open, on the bare handle; what fails here has dropped
        // nothing.
        self.pass.sweep_again(&self.store, self.notes.as_ref())?;
        if let Some(outrun) = slot.as_ref() {
            // That runtime tells nobody what its open cleared: no hold of it
            // was granted, and none will be.
            let cleared = super::open::cleared_at_open(&self.store, outrun);
            if !cleared.is_empty() {
                self.asked_again
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(AccountDeviceEffects {
                        events: cleared,
                        ..AccountDeviceEffects::default()
                    });
            }
        }
        // Rule 14: gone before another runtime reads the store, and nothing
        // is awaited until that one is stored.
        drop(slot.take());
        #[cfg(test)]
        tests::reopening("dropped-old");
        let config = super::open::session_config(&self.parts, &self.store);
        let built = super::open::build_runtime(&self.parts, config).map_err(|_| Held)?;
        #[cfg(test)]
        tests::reopening("built");
        let runtime = slot.insert(built);
        let known = {
            let snapshot = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
            snapshot.circles.keys().cloned().collect()
        };
        let fresh = read_views(
            known,
            runtime,
            &self.store,
            &Touched {
                all: true,
                groups: HashSet::new(),
            },
        );
        let groups = {
            let mut snapshot = self
                .snapshot
                .write()
                .unwrap_or_else(PoisonError::into_inner);
            snapshot.apply(fresh);
            snapshot.answered_for()
        };
        // The routes are laid as at an open, into a table that holds none:
        // one the outrun runtime's open laid is not this one's to keep.
        for held in self.routing.group_subscriptions() {
            self.routing.set_circle(held.transport_group_id, None);
        }
        crate::relay::fanout::route_at_open(&*runtime, &self.routing, &*self.notes, &groups);
        // Last: until here every hold was refused, and every read of the
        // circles said why.
        self.pass.caught_up();
        let _ = self.pass.finish(&self.store, self.notes.as_ref(), runtime);
        // Held to here: nothing reads or holds a session half opened.
        drop(slot);
        Ok(true)
    }

    /// Makes this session one its once-only steps outran: every hold is
    /// refused until it is opened anew ([`Self::reopen_if_outrun`]).
    #[cfg(test)]
    pub(crate) fn outrun_for_test(&self) {
        self.pass.outrun_for_test();
    }

    /// The lock for a receive plane, the gate set to `gate` before any
    /// runtime call of the hold. Before the caller's first call, the hold
    /// asks again for each removal the open found staged with no record
    /// ([`Self::take_asked_again`]).
    ///
    /// # Errors
    ///
    /// [`Held`] while the open's pass over the store is unfinished.
    pub async fn receive(&self, gate: impl Into<HoldGate> + Send) -> Result<Receive<'_>, Held> {
        self.receive_with(|| Some(gate)).await
    }

    /// [`Self::receive`] with the gate `gate` answers once the lock is held, so
    /// what a caller reads to decide it — a lifecycle a pause may end — is
    /// read after the wait and not before it.
    ///
    /// # Errors
    ///
    /// [`Held`] when `gate` answers `None`, or as [`Self::receive`].
    pub async fn receive_with<G: Into<HoldGate>>(
        &self,
        gate: impl FnOnce() -> Option<G> + Send,
    ) -> Result<Receive<'_>, Held> {
        let rt = runtime_of(self.runtime.lock().await)?;
        let gate = gate().ok_or(Held)?.into();
        let rx = self.hold(rt, gate)?;
        Ok(self.asked_again(rx).await)
    }

    /// [`Self::receive`] for a caller that must not wait behind another hold.
    ///
    /// # Errors
    ///
    /// [`Held`] when the lock is held, while a removal is owed that a hold
    /// may ask again for now, or as [`Self::receive`].
    pub fn try_receive(&self, mode: DriveMode) -> Result<Receive<'_>, Held> {
        let rt = runtime_of(self.runtime.try_lock().map_err(|_| Held)?)?;
        let rx = self.hold(rt, HoldGate::Mode(mode))?;
        if self.asks_owed.load(Ordering::Acquire)
            && rx
                .removals_to_ask()
                .map_or(true, |(asks, _)| !asks.is_empty())
        {
            return Err(Held);
        }
        Ok(rx)
    }

    /// The lock for the foreground full drive or a circle change: the gate
    /// is set to [`DriveMode::Full`].
    ///
    /// # Errors
    ///
    /// As [`Self::receive`].
    pub async fn drive(&self) -> Result<Drive<'_>, Held> {
        self.drive_with(|| true).await
    }

    /// [`Self::drive`] if `stands` still answers `true` once the lock is
    /// held ([`Self::receive_with`]).
    ///
    /// # Errors
    ///
    /// [`Held`] when `stands` answers `false`, or as [`Self::receive`].
    pub async fn drive_with(
        &self,
        stands: impl FnOnce() -> bool + Send,
    ) -> Result<Drive<'_>, Held> {
        self.receive_with(|| stands().then_some(DriveMode::Full))
            .await
            .map(Drive)
    }

    /// The lock for a background plane: what the hold may send is what the
    /// plane read it may ([`BackgroundSends`]), decided by the gate at every
    /// call.
    ///
    /// # Errors
    ///
    /// As [`Self::receive`].
    pub async fn drive_background(&self, sends: BackgroundSends) -> Result<Drive<'_>, Held> {
        self.locked()
            .await
            .drive_background_with(sends, || true)
            .await
    }

    /// The lock alone, for a background plane that bounds its wait for it
    /// ([`Locked::drive_background_with`]): dropped before it is ready, it
    /// has held and called nothing.
    pub async fn locked(&self) -> Locked<'_> {
        let asked = self.uptime.elapsed();
        Locked {
            host: self,
            asked,
            rt: self.runtime.lock().await,
        }
    }

    /// `rx`, having asked again for the removals the open found unsent if a
    /// hold still owes that. A peer's commit taken in before they are asked
    /// for is applied inside MDK's own call once its convergence window has
    /// passed, bringing back whom they remove.
    async fn asked_again<'a>(&'a self, rx: Receive<'a>) -> Receive<'a> {
        if !self.asks_owed.load(Ordering::Acquire) {
            return rx;
        }
        let mut drive = Drive(rx);
        if drive.ask_again().await {
            self.asks_owed.store(false, Ordering::Release);
        }
        drive.0
    }

    /// What holds drained from the runtime beyond their callers' own calls,
    /// asking again for the removals the open found unsent or abandoning a
    /// removal the user dismissed ([`Receive::acknowledge_change_notice`]),
    /// read once: events the circles' fold is owed.
    pub fn take_asked_again(&self) -> Vec<AccountDeviceEffects> {
        std::mem::take(
            &mut *self
                .asked_again
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        )
    }

    fn hold<'a>(
        &'a self,
        rt: MappedMutexGuard<'a, Runtime>,
        gate: HoldGate,
    ) -> Result<Receive<'a>, Held> {
        // Before any runtime call of this hold, and with the lock held: the
        // open's pass over the store is finished, or the hold is refused.
        self.pass.finish(&self.store, self.notes.as_ref(), &rt)?;
        match gate {
            HoldGate::Mode(mode) => self.gate.set(mode),
            HoldGate::Background(sends) => self.gate.set_background(sends),
        }
        // In every hold, whatever it may send: the sweep sends nothing.
        Ok(Receive {
            rt,
            host: self,
            touched: Touched::default(),
            in_flight: false,
        }
        .swept())
    }

    /// The host's handle on the session's store: the runtime's own
    /// connection, which serialises every statement itself. Read through it
    /// freely; write through it only with a hold, so no write lands between
    /// two runtime calls of another hold (tracker T-SECOND-HANDLE).
    pub(crate) const fn store(&self) -> &SqliteAccountStorage {
        &self.store
    }

    /// The inbox sealer the runtime holds, for the invitation preview.
    pub(crate) const fn sealer(&self) -> &Arc<NostrInboxSealer> {
        &self.sealer
    }

    /// The gate the adapter reads, for a location's permit.
    pub(crate) const fn gate(&self) -> &Arc<PublishGate> {
        &self.gate
    }

    /// The pool the session sends on, closed only between its sends.
    #[must_use]
    pub(crate) fn send_pool(&self) -> &Arc<SendPool> {
        self.parts.send_pool()
    }

    /// The relay a pass is offering the `KeyPackage` to, for the own-relay
    /// board.
    #[must_use]
    pub(crate) fn offering(&self) -> &Arc<Offering> {
        self.parts.offering()
    }

    /// The clocks the session was opened on, which whatever stands beside it
    /// reads the time from: a stamp of another clock is judged wrongly
    /// against the session's own.
    pub(crate) fn clocks(&self) -> (Arc<dyn cgka_traits::WallClock>, Arc<dyn MonotonicClock>) {
        (Arc::clone(self.parts.wall()), Arc::clone(&self.uptime))
    }

    /// The session's uptime: the clock a background hold's window is
    /// measured on.
    pub(crate) fn uptime(&self) -> std::time::Duration {
        self.uptime.elapsed()
    }

    /// Where the runtime's sends are routed.
    pub(crate) const fn routing(&self) -> &HavenRouting {
        &self.routing
    }

    /// What the maintenance passes keep.
    pub(super) const fn marks(&self) -> &MaintenanceMarks {
        &self.marks
    }

    /// What is kept per circle about its commits.
    pub(crate) fn notes(&self) -> &dyn CommitNotes {
        self.notes.as_ref()
    }

    /// The identity this session is for.
    #[must_use]
    pub const fn identity_pubkey(&self) -> PublicKey {
        self.identity
    }

    /// Each stage of this session's open, to its bucket.
    #[must_use]
    pub const fn open_timings(&self) -> SessionOpenBuckets {
        self.open_timings
    }

    /// What the store's migration came to at this open, bucketed.
    #[must_use]
    pub const fn migration_at_open(&self) -> MigrationBuckets {
        self.migration
    }

    /// The circles the runtime answered for, or had not hydrated, at the open.
    #[must_use]
    pub fn groups_at_open(&self) -> &[GroupId] {
        &self.groups_at_open
    }

    /// Whether the open's pass over the store is still unfinished: every
    /// [`Self::receive`] answers [`Held`] until a hold finishes it.
    #[must_use]
    pub fn open_pass_unfinished(&self) -> bool {
        self.pass.owed()
    }

    /// Why every hold is refused, if one is: what the UI shows for every
    /// circle while it lasts.
    #[must_use]
    pub fn session_held(&self) -> Option<SessionHeld> {
        self.pass.held()
    }

    /// Whether this circle's self-update was cleared at the upgrade with
    /// nobody having asked for it; read once.
    pub(crate) fn take_unasked_clear(&self, group: &GroupId) -> bool {
        self.pass.take_unasked(group)
    }

    /// Whether a hold was dropped with a runtime call of its own unfinished,
    /// read once: the next hold drains before it does anything else (tracker
    /// T-DROPPED-EFFECTS).
    pub fn take_redrain_owed(&self) -> bool {
        self.redrain_owed.swap(false, Ordering::AcqRel)
    }

    /// Whether the lock is held.
    #[cfg(any(test, feature = "test-utils"))]
    #[must_use]
    pub fn is_held(&self) -> bool {
        self.runtime.try_lock().is_err()
    }
}

/// The runtime under the lock; [`Held`] while the session has none.
fn runtime_of(
    slot: MutexGuard<'_, Option<Runtime>>,
) -> Result<MappedMutexGuard<'_, Runtime>, Held> {
    MutexGuard::try_map(slot, Option::as_mut).map_err(|_| Held)
}

/// What a refresh read from the runtime, to be swapped into the snapshot.
struct Fresh {
    quarantined: Vec<GroupId>,
    unhydrated: Vec<GroupId>,
    views: Vec<(GroupId, Option<CircleView>)>,
}

/// Reads what `touched` names from the runtime; `known` is every circle the
/// snapshot holds, read again when `touched` names them all.
fn read_views(
    known: Vec<GroupId>,
    rt: &mut Runtime,
    store: &SqliteAccountStorage,
    touched: &Touched,
) -> Fresh {
    let quarantined: Vec<GroupId> = rt
        .quarantined_groups()
        .into_iter()
        .map(|(group, _reason)| group)
        .collect();
    let unhydrated = rt.unhydrated_group_ids();
    let groups: Vec<GroupId> = if touched.all {
        // Every circle the store holds, so one the runtime no longer answers
        // for keeps its record; what cannot be listed keeps what was read.
        let mut all: HashSet<GroupId> = known.into_iter().collect();
        all.extend(store.list_groups().unwrap_or_default());
        all.extend(rt.live_group_ids().unwrap_or_default());
        all.extend(quarantined.iter().cloned());
        all.extend(unhydrated.iter().cloned());
        all.into_iter().collect()
    } else {
        touched.groups.iter().cloned().collect()
    };
    let views = groups
        .into_iter()
        .map(|group| {
            let view = view_of(rt, store, &group, &quarantined);
            (group, view)
        })
        .collect();
    Fresh {
        quarantined,
        unhydrated,
        views,
    }
}

impl Snapshot {
    /// The circles the runtime answers for, or has not hydrated.
    fn answered_for(&self) -> Vec<GroupId> {
        let mut groups: Vec<GroupId> = self
            .circles
            .iter()
            .filter(|(_, view)| view.standing == Standing::Live)
            .map(|(group, _)| group.clone())
            .collect();
        for group in &self.unhydrated {
            if !groups.contains(group) {
                groups.push(group.clone());
            }
        }
        groups
    }

    fn apply(&mut self, fresh: Fresh) {
        self.quarantined = fresh.quarantined;
        self.unhydrated = fresh.unhydrated;
        for (group, view) in fresh.views {
            match view {
                Some(view) => self.circles.insert(group, Arc::new(view)),
                None => self.circles.remove(&group),
            };
        }
    }
}

/// The runtime's reads: every `&self` call a guard dereferences to.
///
/// The runtime's own `&self` surface also writes (fanout rows, the
/// maintenance policy, acknowledgements) and sends (`activate_transport`),
/// past the pass, the gate and the snapshot, so a guard hands out only
/// these, each forwarding the runtime's method of the same name. A read a
/// caller needs and this lacks is added here, never reached some other way.
///
/// # Errors
///
/// Each fails as the runtime's method of the same name does.
#[allow(clippy::missing_errors_doc)]
pub trait RuntimeReads {
    fn self_id(&self) -> MemberId;
    fn epoch_state(&self, group: &GroupId) -> Option<EpochState>;
    fn group_record(&self, group: &GroupId) -> AccountResult<MlsGroup>;
    fn members(&self, group: &GroupId) -> AccountResult<Vec<MlsMember>>;
    fn admin_pubkeys(&self, group: &GroupId) -> AccountResult<Vec<[u8; 32]>>;
    fn app_component(
        &self,
        group: &GroupId,
        component: AppComponentId,
    ) -> AccountResult<Option<Vec<u8>>>;
    fn pending_commit(&self, group: &GroupId) -> AccountResult<Option<PendingCommit>>;
    fn leave_in_progress(&self, group: &GroupId) -> Result<bool, EngineError>;
    fn group_changes_not_delivered(
        &self,
        group: &GroupId,
    ) -> AccountResult<Vec<ChangeNotDelivered>>;
    fn has_pending_convergence_inputs(&self, group: &GroupId) -> AccountResult<bool>;
    fn convergence_pass_parked(&self, group: &GroupId) -> AccountResult<bool>;
    fn live_group_ids(&self) -> AccountResult<Vec<GroupId>>;
    fn quarantined_groups(&self) -> Vec<(GroupId, GroupHydrationQuarantineReason)>;
    fn unhydrated_group_ids(&self) -> Vec<GroupId>;
    fn key_package_maintenance_status(&self) -> AccountResult<Option<KeyPackageLifecycleState>>;
    fn maintenance_due(&self, held: &[(GroupId, Timestamp)]) -> AccountResult<MaintenanceDue>;
    fn maintenance_timing(&self) -> MaintenanceTiming;
    fn rejoin_offers(&self, candidates: Vec<PendingWelcome>) -> RejoinOffers;
    fn invite_key_package_requirements(
        &self,
        group: &GroupId,
    ) -> Result<KeyPackageRequirements, EngineError>;
    fn create_key_package_requirements(
        &self,
        request: &CreateGroupRequest,
    ) -> Result<KeyPackageRequirements, EngineError>;
    fn reinit_auto_upgrade_tiers(&self) -> ReInitAutoUpgradeTiers;
    fn periodic_maintenance_policy(&self) -> AccountResult<PeriodicMaintenancePolicy>;
    fn maintenance_is_paused(&self) -> bool;
    fn open_timings(&self) -> &SessionOpenTimings;
    fn wall_clock_now(&self) -> Timestamp;
}

impl RuntimeReads for Runtime {
    fn self_id(&self) -> MemberId {
        Self::self_id(self)
    }
    fn epoch_state(&self, group: &GroupId) -> Option<EpochState> {
        Self::epoch_state(self, group)
    }
    fn group_record(&self, group: &GroupId) -> AccountResult<MlsGroup> {
        Self::group_record(self, group)
    }
    fn members(&self, group: &GroupId) -> AccountResult<Vec<MlsMember>> {
        Self::members(self, group)
    }
    fn admin_pubkeys(&self, group: &GroupId) -> AccountResult<Vec<[u8; 32]>> {
        Self::admin_pubkeys(self, group)
    }
    fn app_component(
        &self,
        group: &GroupId,
        component: AppComponentId,
    ) -> AccountResult<Option<Vec<u8>>> {
        Self::app_component(self, group, component)
    }
    fn pending_commit(&self, group: &GroupId) -> AccountResult<Option<PendingCommit>> {
        Self::pending_commit(self, group)
    }
    fn leave_in_progress(&self, group: &GroupId) -> Result<bool, EngineError> {
        Self::leave_in_progress(self, group)
    }
    fn group_changes_not_delivered(
        &self,
        group: &GroupId,
    ) -> AccountResult<Vec<ChangeNotDelivered>> {
        Self::group_changes_not_delivered(self, group)
    }
    fn has_pending_convergence_inputs(&self, group: &GroupId) -> AccountResult<bool> {
        Self::has_pending_convergence_inputs(self, group)
    }
    fn convergence_pass_parked(&self, group: &GroupId) -> AccountResult<bool> {
        Self::convergence_pass_parked(self, group)
    }
    fn live_group_ids(&self) -> AccountResult<Vec<GroupId>> {
        Self::live_group_ids(self)
    }
    fn quarantined_groups(&self) -> Vec<(GroupId, GroupHydrationQuarantineReason)> {
        Self::quarantined_groups(self)
    }
    fn unhydrated_group_ids(&self) -> Vec<GroupId> {
        Self::unhydrated_group_ids(self)
    }
    fn key_package_maintenance_status(&self) -> AccountResult<Option<KeyPackageLifecycleState>> {
        Self::key_package_maintenance_status(self)
    }
    fn maintenance_due(&self, held: &[(GroupId, Timestamp)]) -> AccountResult<MaintenanceDue> {
        Self::maintenance_due(self, held)
    }
    fn maintenance_timing(&self) -> MaintenanceTiming {
        Self::maintenance_timing(self)
    }
    fn rejoin_offers(&self, candidates: Vec<PendingWelcome>) -> RejoinOffers {
        Self::rejoin_offers(self, candidates)
    }
    fn invite_key_package_requirements(
        &self,
        group: &GroupId,
    ) -> Result<KeyPackageRequirements, EngineError> {
        Self::invite_key_package_requirements(self, group)
    }
    fn create_key_package_requirements(
        &self,
        request: &CreateGroupRequest,
    ) -> Result<KeyPackageRequirements, EngineError> {
        Self::create_key_package_requirements(self, request)
    }
    fn reinit_auto_upgrade_tiers(&self) -> ReInitAutoUpgradeTiers {
        Self::reinit_auto_upgrade_tiers(self)
    }
    fn periodic_maintenance_policy(&self) -> AccountResult<PeriodicMaintenancePolicy> {
        Self::periodic_maintenance_policy(self)
    }
    fn maintenance_is_paused(&self) -> bool {
        Self::maintenance_is_paused(self)
    }
    fn open_timings(&self) -> &SessionOpenTimings {
        Self::open_timings(self)
    }
    fn wall_clock_now(&self) -> Timestamp {
        Self::wall_clock_now(self)
    }
}

/// The lock, held for a background hold not yet begun
/// ([`SessionHost::locked`]).
pub struct Locked<'a> {
    host: &'a SessionHost,
    asked: std::time::Duration,
    rt: MutexGuard<'a, Option<Runtime>>,
}

impl<'a> Locked<'a> {
    /// The lock for a background plane, as [`SessionHost::drive_background`]
    /// takes it, if `stands` still answers `true` now that it is held: what
    /// the caller reads to decide it — a burst a pause may end — is read
    /// after the wait. The window runs from the call that asked for the
    /// lock: what the wait took is gone from it.
    ///
    /// # Errors
    ///
    /// [`Held`] when `stands` answers `false`, or as
    /// [`SessionHost::receive`].
    pub async fn drive_background_with(
        self,
        sends: BackgroundSends,
        stands: impl FnOnce() -> bool + Send,
    ) -> Result<Drive<'a>, Held> {
        if !stands() {
            return Err(Held);
        }
        let waited = self.host.uptime.elapsed().saturating_sub(self.asked);
        let sends = BackgroundSends {
            window: sends.window.map(|window| window.saturating_sub(waited)),
            ..sends
        };
        let rx = self
            .host
            .hold(runtime_of(self.rt)?, HoldGate::Background(sends))?;
        Ok(Drive(self.host.asked_again(rx).await))
    }
}

/// The lock, for reads: the runtime's [`RuntimeReads`].
pub struct Reading<'a>(MappedMutexGuard<'a, Runtime>);

impl std::ops::Deref for Reading<'_> {
    type Target = dyn RuntimeReads + 'static;

    fn deref(&self) -> &(dyn RuntimeReads + 'static) {
        &*self.0
    }
}

#[cfg(any(test, feature = "test-utils"))]
impl Reading<'_> {
    /// The epoch `group` is at and its group-event secret; `None` when the
    /// engine loaded the circle and could not derive it, as once this device
    /// is out of it.
    ///
    /// # Errors
    ///
    /// The error's fixed code, when the engine does not answer for the
    /// circle: not hydrated, quarantined, or its state unreadable.
    pub(crate) fn group_secret_for_test(
        &self,
        group: &GroupId,
    ) -> Result<Option<(EpochId, cgka_traits::SecretBytes)>, &'static str> {
        // Loads the circle: MDK gives a failed load and a refused export the
        // same error, and the export reads the state this leaves in its cache.
        kind_of(self.0.app_component(group, NOSTR_ROUTING_COMPONENT_ID))?;
        match self
            .0
            .exporter_secret_with_epoch(group, super::DEFAULT_EXPORTER_LABEL, 32)
        {
            Ok(secret) => Ok(Some(secret)),
            Err(e) if matches!(e.as_engine_error(), Some(EngineError::Backend(_))) => Ok(None),
            Err(e) => Err(e.kind()),
        }
    }
}

/// The lock as a receive plane holds it.
///
/// It dereferences to the runtime's [`RuntimeReads`] only. Of the runtime's
/// `&mut self` calls it reaches the three a plane makes — take an event in,
/// advance one circle, drain without resuming a fanout — a rejoin's confirm,
/// the abandon of a removal the user dismissed
/// ([`Self::acknowledge_change_notice`]), and, through [`Self::local`], the
/// synchronous ones, none of which sends.
pub struct Receive<'a> {
    rt: MappedMutexGuard<'a, Runtime>,
    host: &'a SessionHost,
    touched: Touched,
    /// A runtime future of this hold was started and has not returned.
    in_flight: bool,
}

impl std::ops::Deref for Receive<'_> {
    type Target = dyn RuntimeReads + 'static;

    fn deref(&self) -> &(dyn RuntimeReads + 'static) {
        &*self.rt
    }
}

impl<'a> Receive<'a> {
    /// The host this hold is of.
    pub(super) const fn host(&self) -> &'a SessionHost {
        self.host
    }
}

impl Receive<'_> {
    /// Whether the user's leave of `group` has ended and only its MLS state
    /// is kept, for a held invitation; rows that cannot say count as yes.
    /// Nothing is made for such a circle here, or sent for it by the
    /// transport, and what MDK stores for it waits for the forget (tracker
    /// T-LEAVE-FANOUT).
    pub(crate) fn left(&self, group: &GroupId) -> bool {
        self.host.notes.left(group)
    }

    /// The live circles a drive advances: every one but those left
    /// ([`Self::left`]). `None` when either cannot be listed.
    pub(crate) fn driven_group_ids(&self) -> Option<Vec<GroupId>> {
        let left = self.host.notes.left_groups()?;
        let mut live = self.live_group_ids().ok()?;
        live.retain(|group| !left.contains(group));
        Some(live)
    }

    fn touch(&mut self, group: Option<&GroupId>) {
        match group {
            Some(group) => {
                self.touched.groups.insert(group.clone());
            }
            None => self.touched.all = true,
        }
    }

    /// Hands one delivery to the runtime. `group` is the circle it is routed
    /// to, `None` for an inbox delivery or one whose circle is not known.
    ///
    /// # Errors
    ///
    /// MDK's, typed: matched by the caller, never formatted.
    pub async fn ingest_delivery(
        &mut self,
        delivery: &TransportDelivery,
        group: Option<&GroupId>,
    ) -> AccountResult<AccountIngestEffects> {
        self.touch(group);
        self.in_flight = true;
        let taken = Box::pin(self.rt.ingest_delivery(delivery)).await;
        self.in_flight = false;
        taken
    }

    /// Advances one circle's convergence. `yield_requested` asks the runtime
    /// to stop waiting on a circle's remaining relays; it is latched and
    /// cancels nothing. Haven says when a circle is advanced (tracker C7).
    ///
    /// # Errors
    ///
    /// [`NotMade::RemovalUnsent`]: the circle owes an [`UnsentRemoval`], and
    /// what it holds stays held. [`NotMade::Left`]: the circle was left.
    /// Otherwise, as [`Self::ingest_delivery`].
    pub(super) async fn advance(
        &mut self,
        group: &GroupId,
        yield_requested: impl Future<Output = ()> + Send + 'static,
    ) -> Result<AccountResult<AccountDeviceEffects>, NotMade> {
        self.touch(Some(group));
        if self.left(group) {
            return Err(NotMade::Left);
        }
        if owed_removal(&*self.rt, &self.host.store, group).map_or(true, |owed| owed.is_some()) {
            return Err(NotMade::RemovalUnsent);
        }
        self.retire_stale_proposals(group);
        self.in_flight = true;
        let advanced = Box::pin(
            self.rt
                .advance_convergence_with_publication_progress_and_yield(
                    group,
                    Arc::new(|_, _| {}),
                    yield_requested,
                ),
        )
        .await;
        self.in_flight = false;
        Ok(advanced)
    }

    /// Deletes the record of each proposal of this device's made for an epoch
    /// `group` has left, so that it is not sent again. Nothing of a proposal
    /// is applied or confirmed on an acknowledgement, and the user's leave
    /// does not rest on the record: MDK keeps the request, and proposes it at
    /// the circle's own epoch once no record of an earlier one holds that
    /// back (tracker T-STALE-LEAVE).
    ///
    /// Only at a settled epoch: while a commit of this device's is pending, the
    /// stored circle may already read the epoch it would bring.
    fn retire_stale_proposals(&self, group: &GroupId) {
        if !matches!(self.rt.epoch_state(group), Some(EpochState::Stable { .. })) {
            return;
        }
        let store = &self.host.store;
        let retire = |row: &OutboundFanout, live: EpochId| -> StorageResult<()> {
            if row.mls_state() != FanoutMlsState::NotApplicable
                || row.application_message().is_some()
            {
                return Ok(());
            }
            match self.host.stored_proposal(row.message_id())? {
                Some((of, made_for)) if of == *group && made_for < live => {}
                _ => return Ok(()),
            }
            // The intent first: left without its record, MDK would prepare it
            // a second time.
            if let Some(intent) = row.queued_intent_id() {
                match store.delete_queued_outbound_intent(intent) {
                    Ok(()) | Err(StorageError::NotFound) => {}
                    Err(error) => return Err(error),
                }
            }
            store.delete_outbound_fanout(row.message_id())
        };
        let kept = store.get_group(group).and_then(|record| {
            let rows = store.list_outbound_fanouts_for_group(group)?;
            // One that fails keeps no other.
            Ok(rows
                .iter()
                .filter(|row| retire(row, record.epoch).is_err())
                .count())
        });
        if !matches!(kept, Ok(0)) {
            log::warn!("[Host] a proposal's record could not be read or deleted");
        }
    }

    /// Drains what the runtime holds for delivery, resuming no fanout.
    ///
    /// # Errors
    ///
    /// As [`Self::ingest_delivery`].
    pub async fn drain_events(&mut self) -> AccountResult<AccountDeviceEffects> {
        self.touch(None);
        self.in_flight = true;
        let drained = Box::pin(self.rt.drain_without_fanout_resume()).await;
        self.in_flight = false;
        drained
    }

    /// Joins the circle a held Welcome offers in place of the copy this
    /// device still holds, on the user's confirmation.
    ///
    /// # Errors
    ///
    /// As [`Self::ingest_delivery`].
    pub async fn confirm_group_rejoin(
        &mut self,
        welcome: &MessageId,
        token: &[u8],
    ) -> SessionResult<GroupId> {
        self.touch(None);
        self.in_flight = true;
        let joined = Box::pin(self.rt.confirm_group_rejoin(welcome, token)).await;
        self.in_flight = false;
        joined
    }

    /// One synchronous `&mut self` call of the runtime: a read that needs
    /// `&mut`, or a change to local state. `group` is the circle it may
    /// change, `None` for any.
    ///
    /// The closure cannot await and cannot hand back a borrow of the runtime,
    /// so none of the runtime's sending calls, all of them `async`, can be
    /// made through it.
    pub fn local<T>(&mut self, group: Option<&GroupId>, call: impl FnOnce(&mut Runtime) -> T) -> T {
        self.touch(group);
        call(&mut self.rt)
    }

    /// The circle's [`UnsentRemoval`], what a re-ask of it is made from;
    /// `None` for a circle the runtime does not hold.
    ///
    /// # Errors
    ///
    /// When the store or the runtime cannot say.
    pub fn unsent_removal(&self, group: &GroupId) -> StorageResult<Option<UnsentRemoval>> {
        owed_removal(&*self.rt, &self.host.store, group)
    }

    /// Has MDK make one more attempt at `group`'s convergence pass, at the
    /// circle's next advance, if it parked it. A fault that has cleared since
    /// then no longer holds the circle, and a pass that fails again is parked
    /// again at once. Whether it will: never for a circle no advance is made
    /// for ([`NotMade::RemovalUnsent`], [`leave_unrouted`]).
    ///
    /// MDK keeps the grant until an attempt spends it, in whichever hold that
    /// is: called immediately before the circle's own advance, and only in
    /// front of the user, since a retry at every background wake would undo
    /// the park (tracker T-PARKED-PASS-RETRY).
    pub(crate) fn retry_parked_pass(&mut self, group: &GroupId) -> bool {
        self.convergence_pass_parked(group).unwrap_or(false)
            && matches!(self.unsent_removal(group), Ok(None))
            && !leave_unrouted(self, self.host, group)
            && self
                .local(Some(group), |rt| rt.retry_failed_convergence_pass(group))
                .unwrap_or(false)
    }

    /// Drops what `notice` read of the circle ([`CommitNotes::acknowledge`]),
    /// the one way a notice is acknowledged. A removal set aside unmade
    /// ([`ChangeNote::QueuedRemovalDropped`]) that the circle still owes as
    /// an [`UnsentRemoval`] is retired first, as MDK retires an intent it
    /// will not make: no hold or open asks for it again, and the circle
    /// seals for everyone on its roster. Once the note is dropped, the
    /// removal's staged commit is abandoned ([`Self::abandon_staged_removal`]),
    /// so the roster lists whom it would have removed. Returns `false`,
    /// retiring nothing, for a notice a later write superseded.
    ///
    /// # Errors
    ///
    /// When the store or the notes cannot say, or the retirement fails:
    /// nothing is acknowledged. An abandon that fails is not one.
    pub async fn acknowledge_change_notice(
        &mut self,
        group: &GroupId,
        notice: &ChangeNotice,
    ) -> StorageResult<bool> {
        self.touch(Some(group));
        let mut retired = false;
        if notice.notes.contains(&ChangeNote::QueuedRemovalDropped) {
            if notice.seen().is_none() || self.host.notes.notice(group).seen() != notice.seen() {
                return Ok(false);
            }
            let kept = self
                .host
                .notes
                .removal_targets(group)
                .ok_or_else(|| StorageError::Backend(UNKEPT.to_owned()))?;
            // Retired before the note goes: a process that dies between the
            // two leaves the note, never the removal asked for again.
            while let Some(unsent) = owed_removal(&*self.rt, &self.host.store, group)? {
                if !unsent.members.iter().any(|member| kept.contains(member)) {
                    break;
                }
                self.host.store.delete_own_commit_intent(&unsent.commit)?;
                retired = true;
            }
        }
        if !self.host.notes.acknowledge(group, notice) {
            return Ok(false);
        }
        // Last: with its targets back on the roster the removal no longer
        // reads as owed, so an earlier abandon would leave it unretired and
        // unseal the circle on a dismissal that never landed.
        if retired {
            self.abandon_staged_removal(group).await;
        }
        Ok(true)
    }

    /// Abandons the circle's staged removal the user dismissed, sending
    /// nothing of its own: MDK's own pair stages a self-update over it and
    /// rolls that back, which clears the staged commit and reads the roster
    /// again from MLS. What the hold drained meanwhile is kept for
    /// [`SessionHost::take_asked_again`].
    ///
    /// A failure leaves the roster as the removal projected it until the
    /// epoch moves, and nothing tries again: once dismissed, the staged
    /// removal reads no differently from a member's leave MDK keeps staged,
    /// which must stand. Killed between the two calls, the self-update is
    /// MDK's from the next open: a hold that may not send undoes it, one that
    /// may sends it under its record. It removes nobody (tracker
    /// T-REMOVAL-DISMISS).
    async fn abandon_staged_removal(&mut self, group: &GroupId) {
        self.touch(None);
        self.in_flight = true;
        // Drained first, as when asking again: a rollback MDK fails after
        // draining loses what it drained.
        let mut kept = Box::pin(self.rt.drain_without_fanout_resume())
            .await
            .unwrap_or_default();
        let staged = Box::pin(self.rt.confirm_commit_without_publish_with_audit_context(
            SendIntent::SelfUpdate {
                group_id: group.clone(),
            },
            #[expect(
                clippy::default_trait_access,
                reason = "MDK's audit context type is not exported; no recorder is installed"
            )]
            Default::default(),
        ))
        .await;
        let undone = match staged {
            Ok(PreparedSessionSend::Commit(commit)) => {
                #[cfg(test)]
                tests::between_prepare_and_rollback();
                Box::pin(self.rt.rollback_prepared_session_commit(commit))
                    .await
                    .ok()
            }
            // Queued behind input not yet taken in, it would be made once that
            // lands: retired as MDK retires a queued change, by its row.
            Ok(PreparedSessionSend::Queued(mut effects)) => {
                let store = &self.host.store;
                effects.queued.retain(|queued| {
                    store
                        .delete_queued_outbound_intent(&queued.intent_id)
                        .is_err()
                });
                Box::pin(self.rt.publish_session_effects(effects))
                    .await
                    .ok()
            }
            Ok(PreparedSessionSend::Refused(effects)) => Some(*effects),
            Err(_) => None,
        };
        self.in_flight = false;
        if let Some(undone) = undone {
            kept.absorb_account_effects(undone);
        }
        self.host
            .asked_again
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(kept);
    }

    /// The [`UnsentRemoval`]s a hold may ask again for now, each as the
    /// user's intent, and whether one is left for a later hold.
    fn removals_to_ask(&self) -> StorageResult<(Vec<SendIntent>, bool)> {
        // From the removals' own intents, so a circle that cannot be read
        // holds back only itself.
        let groups: HashSet<GroupId> = self
            .host
            .store
            .list_own_commit_intents(None)?
            .into_iter()
            .filter(|intent| matches!(intent.intent, SendIntent::RemoveMembers { .. }))
            .map(|intent| intent.group_id)
            .collect();
        let routed: HashSet<GroupId> = self
            .host
            .routing
            .group_subscriptions()
            .into_iter()
            .filter(|route| !route.endpoints.is_empty())
            .map(|route| route.group_id)
            .collect();
        let (mut asks, mut later) = (Vec::new(), false);
        for group in groups {
            match self.host.notes.left_groups() {
                Some(left) if !left.contains(&group) => {}
                Some(_) => continue,
                None => {
                    later = true;
                    continue;
                }
            }
            let unsent = match owed_removal(&*self.rt, &self.host.store, &group) {
                Ok(Some(unsent)) => unsent,
                Ok(None) => continue,
                Err(_) => {
                    later = true;
                    continue;
                }
            };
            // Set aside unmade and told to the user (K3.3): only the user
            // asks for it again.
            match self.host.notes.removal_targets(&group) {
                Some(kept) if !unsent.members.iter().any(|member| kept.contains(member)) => {}
                Some(_) => continue,
                None => {
                    later = true;
                    continue;
                }
            }
            // Staged with nowhere to send it, MDK undoes it at once.
            if !routed.contains(&group) {
                later = true;
                continue;
            }
            asks.push(SendIntent::RemoveMembers {
                group_id: group,
                members: unsent.members,
            });
        }
        Ok((asks, later))
    }

    /// The runtime itself, for the one call a receive hold makes that sends:
    /// a location for `group`, under its permit. The caller reports the
    /// call's return with [`Self::settled`].
    ///
    /// # Errors
    ///
    /// [`SealHeld`]: nothing may be sealed for the circle now. A circle the
    /// runtime does not answer for is left to the runtime to refuse.
    pub(super) fn sealing(&mut self, group: &GroupId) -> Result<&mut Runtime, SealHeld> {
        if owed_removal(&*self.rt, &self.host.store, group).map_or(true, |owed| owed.is_some()) {
            return Err(SealHeld::RemovalUnsent);
        }
        if holds_stored_input(&mut self.rt, group) || self.host.notes.keeps_input(group) {
            return Err(SealHeld::StoredInput);
        }
        // The open's pass misses what a resolution leaves unread in this
        // session, and a circle it could not read (`T-PARKED-REPLAY`).
        if hand_back_parked_input(&self.host.store, group).unwrap_or(true) {
            return Err(SealHeld::StoredInput);
        }
        self.touch(None);
        self.in_flight = true;
        Ok(&mut self.rt)
    }

    /// The call made through [`Self::sealing`] returned.
    pub(super) const fn settled(&mut self) {
        self.in_flight = false;
    }

    /// Brings the snapshot up to what this hold has changed so far, as its end
    /// does: for a caller that reads it again before the hold ends.
    pub(crate) fn refresh_reads(&mut self) {
        if self.touched.all || !self.touched.groups.is_empty() {
            // Read with the snapshot open to readers, and swapped in under
            // the write lock alone. Every writer holds the session lock, so
            // nothing changes the snapshot between the two.
            let known = if self.touched.all {
                let snapshot = self
                    .host
                    .snapshot
                    .read()
                    .unwrap_or_else(PoisonError::into_inner);
                snapshot.circles.keys().cloned().collect()
            } else {
                Vec::new()
            };
            let fresh = read_views(known, &mut self.rt, &self.host.store, &self.touched);
            #[cfg(test)]
            tests::during_refresh();
            self.host
                .snapshot
                .write()
                .unwrap_or_else(PoisonError::into_inner)
                .apply(fresh);
        }
    }
}

impl Drop for Receive<'_> {
    fn drop(&mut self) {
        if self.in_flight {
            // A runtime future of this hold was dropped: every circle is
            // read again, and the next hold drains first.
            self.touched.all = true;
            self.host.redrain_owed.store(true, Ordering::Release);
        }
        self.refresh_reads();
        // Still under the lock: the next hold sets its own mode.
        self.host.gate.close();
    }
}

/// The lock as the foreground full drive and the change driver hold it. The
/// runtime's sending calls are spelled here and nowhere else.
pub struct Drive<'a>(Receive<'a>);

impl<'a> std::ops::Deref for Drive<'a> {
    type Target = Receive<'a>;

    fn deref(&self) -> &Receive<'a> {
        &self.0
    }
}

impl<'a> std::ops::DerefMut for Drive<'a> {
    fn deref_mut(&mut self) -> &mut Receive<'a> {
        &mut self.0
    }
}

impl Drive<'_> {
    /// Refuses an intent for a circle the user left, and for one that owes an
    /// [`UnsentRemoval`], unless it is that removal asked again.
    fn admits(&self, intent: &SendIntent) -> Result<(), NotMade> {
        if matches!(intent, SendIntent::AppMessage { .. }) {
            return Err(NotMade::Location);
        }
        if self.0.left(intent_group(intent)) {
            return Err(NotMade::Left);
        }
        match owed_removal(&*self.0.rt, &self.0.host.store, intent_group(intent)) {
            Ok(None) => Ok(()),
            Ok(Some(unsent)) if asks_again(intent, &unsent.members) => Ok(()),
            _ => Err(NotMade::RemovalUnsent),
        }
    }

    /// Sends one intent that is not a circle change the user made.
    ///
    /// # Errors
    ///
    /// [`NotMade`], when nothing was asked of the runtime; otherwise MDK's,
    /// typed: matched by the caller, never formatted.
    pub async fn send(
        &mut self,
        intent: SendIntent,
    ) -> Result<AccountResult<AccountDeviceEffects>, NotMade> {
        self.0.touch(None);
        self.admits(&intent)?;
        self.0.in_flight = true;
        let sent = Box::pin(self.0.rt.send(intent)).await;
        self.0.in_flight = false;
        Ok(sent)
    }

    /// Makes one circle change the user asked for.
    ///
    /// # Errors
    ///
    /// As [`Self::send`].
    pub async fn send_host_change(
        &mut self,
        intent: SendIntent,
    ) -> Result<AccountResult<AccountDeviceEffects>, NotMade> {
        self.0.touch(None);
        self.admits(&intent)?;
        self.0.in_flight = true;
        let sent = Box::pin(self.0.rt.send_host_change_with_audit_context(
            intent,
            #[expect(
                clippy::default_trait_access,
                reason = "MDK's audit context type is not exported; no recorder is installed"
            )]
            Default::default(),
        ))
        .await;
        self.0.in_flight = false;
        Ok(sent)
    }

    /// Asks again, as the user's change ([`super::changes::ask`]: kept, so
    /// its undo holds the circle and is told), for each removal
    /// [`Receive::removals_to_ask`] finds, keeping what the hold drained.
    /// Returns whether none is left for a later hold.
    async fn ask_again(&mut self) -> bool {
        let Ok((asks, later)) = self.0.removals_to_ask() else {
            return false;
        };
        if asks.is_empty() {
            return !later;
        }
        // Drained first: a change MDK refuses after draining loses what it
        // drained, and the open's events (Security Rule 13.5) are among it.
        let (mut kept, mut done) = self.0.drain_events().await.map_or_else(
            |_| (AccountDeviceEffects::default(), false),
            |drained| (drained, !later),
        );
        let host = self.0.host;
        for ask in asks {
            match super::changes::ask(self, host, ask, true).await {
                Ok((_, effects)) => kept.absorb_account_effects(effects),
                Err(_) => done = false,
            }
        }
        self.0
            .host
            .asked_again
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(kept);
        done
    }

    /// Founds a circle.
    ///
    /// # Errors
    ///
    /// As [`Self::run_due_maintenance_holding`].
    pub async fn create_group(
        &mut self,
        request: CreateGroupRequest,
    ) -> AccountResult<(GroupId, AccountDeviceEffects)> {
        self.0.touch(None);
        self.0.in_flight = true;
        let created = Box::pin(self.0.rt.create_group(request)).await;
        self.0.in_flight = false;
        created
    }

    /// Founds a circle in the store and sends nothing: what is owed its
    /// relays and its invitees is handed back, for
    /// [`Self::publish_prepared`].
    ///
    /// # Errors
    ///
    /// As [`Self::run_due_maintenance_holding`].
    pub async fn prepare_create_group(
        &mut self,
        request: CreateGroupRequest,
    ) -> AccountResult<CreateGroupEffects> {
        self.0.touch(None);
        self.0.in_flight = true;
        let prepared = Box::pin(self.0.rt.prepare_create_group_with_audit_context(
            request,
            #[expect(
                clippy::default_trait_access,
                reason = "MDK's audit context type is not exported; no recorder is installed"
            )]
            Default::default(),
        ))
        .await;
        self.0.in_flight = false;
        prepared
    }

    /// Sends what [`Self::prepare_create_group`] handed back.
    ///
    /// # Errors
    ///
    /// As [`Self::run_due_maintenance_holding`].
    pub async fn publish_prepared(
        &mut self,
        effects: SessionEffects,
    ) -> AccountResult<AccountDeviceEffects> {
        self.0.touch(None);
        self.0.in_flight = true;
        let published = Box::pin(
            self.0
                .rt
                .publish_prepared_session_effects_with_audit_context(
                    effects,
                    #[expect(
                        clippy::default_trait_access,
                        reason = "MDK's audit context type is not exported; no recorder is installed"
                    )]
                    Default::default(),
                ),
        )
        .await;
        self.0.in_flight = false;
        published
    }

    /// Drains, resuming what the runtime owes its relays.
    ///
    /// # Errors
    ///
    /// As [`Self::run_due_maintenance_holding`].
    pub async fn drain(&mut self) -> AccountResult<AccountDeviceEffects> {
        self.0.touch(None);
        self.0.in_flight = true;
        let drained = Box::pin(self.0.rt.drain()).await;
        self.0.in_flight = false;
        drained
    }

    /// The circles in `held`, and each that owes an [`UnsentRemoval`] or
    /// cannot say; every circle when the intents cannot be listed.
    fn holding(&self, held: &[GroupId]) -> Vec<GroupId> {
        let mut holding: HashSet<GroupId> = held.iter().cloned().collect();
        let Ok(intents) = self.0.host.store.list_own_commit_intents(None) else {
            holding.extend(self.0.host.store.list_groups().unwrap_or_default());
            holding.extend(self.0.rt.live_group_ids().unwrap_or_default());
            return holding.into_iter().collect();
        };
        let removing: HashSet<GroupId> = intents
            .into_iter()
            .filter(|intent| matches!(intent.intent, SendIntent::RemoveMembers { .. }))
            .map(|intent| intent.group_id)
            .collect();
        for group in removing {
            if owed_removal(&*self.0.rt, &self.0.host.store, &group)
                .map_or(true, |owed| owed.is_some())
            {
                holding.insert(group);
            }
        }
        holding.into_iter().collect()
    }

    /// Runs the maintenance that is due, authoring nothing for a circle in
    /// `held` or for one that owes an [`UnsentRemoval`]. What it made the
    /// current `KeyPackage` is noted here, failed or not, for every pass
    /// runs through this call ([`SessionHost::take_key_package_replaced`]).
    /// Outside this module a pass is `run_due_maintenance`, which holds
    /// every circle not caught up.
    ///
    /// # Errors
    ///
    /// MDK's, typed: matched by the caller, never formatted.
    pub(super) async fn run_due_maintenance_holding(
        &mut self,
        held: &[GroupId],
    ) -> AccountResult<AccountDeviceEffects> {
        self.0.touch(None);
        let held = self.holding(held);
        let before = self.package_before_pass();
        self.0.in_flight = true;
        let ran = Box::pin(self.0.rt.run_due_maintenance_holding(&held)).await;
        self.0.in_flight = false;
        self.note_pass_replaced(before);
        ran
    }

    /// Mints and publishes a fresh `KeyPackage`.
    ///
    /// # Errors
    ///
    /// As [`Self::run_due_maintenance_holding`].
    pub async fn publish_fresh_key_package(&mut self) -> AccountResult<KeyPackage> {
        self.0.in_flight = true;
        let published = Box::pin(self.0.rt.publish_fresh_key_package()).await;
        self.0.in_flight = false;
        published
    }

    /// Publishes the replacement already staged, minting nothing.
    ///
    /// # Errors
    ///
    /// As [`Self::run_due_maintenance_holding`].
    pub async fn publish_prepared_key_package(&mut self) -> AccountResult<Option<KeyPackage>> {
        self.0.in_flight = true;
        let published = Box::pin(self.0.rt.publish_prepared_key_package()).await;
        self.0.in_flight = false;
        published
    }

    /// Sends the current `KeyPackage`'s own event to every own relay and
    /// makes each one the record names. A replacement MDK makes instead is
    /// noted as a pass's is.
    ///
    /// # Errors
    ///
    /// As [`Self::run_due_maintenance_holding`].
    pub(super) async fn republish_key_package(&mut self) -> AccountResult<KeyPackage> {
        let before = self.package_before_pass();
        self.0.in_flight = true;
        let republished = Box::pin(self.0.rt.republish_key_package()).await;
        self.0.in_flight = false;
        self.note_pass_replaced(before);
        republished
    }

    /// Replaces what another device left in this account's slot.
    ///
    /// # Errors
    ///
    /// As [`Self::run_due_maintenance_holding`].
    pub async fn replace_foreign_slot_publications(
        &mut self,
        foreign: &[ForeignSlotPublication],
    ) -> AccountResult<ForeignSlotOutcome> {
        self.0.in_flight = true;
        let replaced = Box::pin(self.0.rt.replace_foreign_slot_publications(foreign)).await;
        self.0.in_flight = false;
        replaced
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    use cgka_traits::app_components::{encode_nostr_routing_v1, AppComponentData, NostrRoutingV1};
    use cgka_traits::app_event::{MarmotAppEvent, MARMOT_APP_EVENT_KIND_CHAT};
    use cgka_traits::engine_state::PendingStateRef;
    use cgka_traits::group::ProtocolProfile;
    use cgka_traits::ingest::IngestOutcome;
    use cgka_traits::maintenance::{MaintenanceObligation, MaintenancePhase, MaintenanceTrigger};
    use cgka_traits::message::MessageState;
    use cgka_traits::storage::{
        LeaveRequestStorage, MaintenanceStorage, MessageStorage, OwnCommitBaseline,
        OwnCommitIntent, QueuedOutboundIntent,
    };
    use cgka_traits::transport::{TransportEnvelope, TransportMessage};
    use cgka_traits::types::MemberId;
    use cgka_traits::{
        OutboundFanout, SystemWallClock, Timestamp, TransportDeliveryPlane,
        TransportDeliverySource, TransportEndpoint, TransportPublishRequest,
        TransportPublishTarget, TransportSource, WallClock,
    };
    use marmot_session::PendingResolution;
    use nostr::prelude::Keys;
    use nostr_sdk::prelude::Client;
    use transport_nostr_peeler::NostrTransportEvent;

    use std::cell::RefCell;
    use std::panic::AssertUnwindSafe;
    use std::sync::atomic::AtomicUsize;

    use futures::FutureExt;

    use crate::nostr::mls::changes::tests::ends_with_the_users_answer;
    use crate::nostr::mls::changes::{
        change, change_notice, fold_effects, send_location, unmade_removal_members, ChangeError,
        LocationHeld, Made,
    };
    use crate::nostr::mls::commit_notes::{
        AskedChange, BroughtBack, ChangeNote, ChangeNotice, InMemoryCommitNotes, KeptTarget,
    };
    pub use crate::nostr::mls::open::TestOpenOptions as Clocks;
    use crate::nostr::mls::open::TestOpening;
    use crate::nostr::mls::reads::{CommitStanding, EngineRecovery};
    use crate::nostr::mls::storage::{
        corrupt_group_record_for_test, own_commit_intents_for_test,
        set_engine_write_fault_for_test, set_fanout_read_fault_for_test,
        set_table_read_fault_for_test, EngineWrite, StorageConfig,
    };
    use crate::relay::fanout::{welcome_states, WelcomeState};
    use crate::relay::runtime_transport::{BackgroundSends, CircleRoute, SendsLatch};
    use crate::relay::scripted_relay::{ScriptedRelay, Verdict};
    use crate::relay::RelayManager;

    /// The `h` id the tests' circle is routed under.
    pub const CIRCLE: [u8; 32] = [0x5a; 32];

    /// The relay manager's publish client, as the host is handed it.
    pub fn client() -> Client {
        RelayManager::new().publish_client().clone()
    }

    /// One account's session over a store of its own.
    pub struct Party {
        pub keys: Keys,
        pub host: Arc<SessionHost>,
        /// The latch the session was opened with.
        pub latch: Arc<SendsLatch>,
        dir: tempfile::TempDir,
    }

    /// What a session keeps beside the store: its notes and its upgrade
    /// marker. A fresh one is a store nothing was kept for.
    #[derive(Clone)]
    pub struct Beside {
        pub notes: Arc<dyn CommitNotes>,
        pub marker: Arc<AtomicBool>,
    }

    impl Default for Beside {
        fn default() -> Self {
            Self {
                notes: Arc::new(InMemoryCommitNotes::default()),
                marker: Arc::new(AtomicBool::new(false)),
            }
        }
    }

    /// The session over the store in `dir`, as `keys`, reading `clocks`.
    fn session_in(
        dir: &tempfile::TempDir,
        keys: &Keys,
        latch: &Arc<SendsLatch>,
        clocks: Clocks,
        beside: Beside,
    ) -> SessionHost {
        SessionHost::open_for_test(TestOpening {
            db_path: StorageConfig::new(dir.path()).database_path(),
            key: StorageConfig::test_sqlcipher_key().expect("the test key"),
            keys,
            client: client(),
            latch: Arc::clone(latch),
            notes: beside.notes,
            marker: beside.marker,
            entropy: Arc::new(marmot_session::OsEntropy),
            options: clocks,
        })
        .expect("the session opens")
    }

    impl Party {
        pub fn open() -> Self {
            Self::open_with(Clocks::default())
        }

        /// [`Self::open`], the runtime reading `wall` for the time.
        fn open_on(wall: Arc<dyn WallClock>) -> Self {
            Self::open_with(Clocks {
                wall,
                ..Clocks::default()
            })
        }

        /// [`Self::open`], the session reading `clocks`.
        fn open_with(clocks: Clocks) -> Self {
            Self::open_beside(clocks, Beside::default())
        }

        /// [`Self::open_with`], keeping `beside`.
        pub fn open_beside(clocks: Clocks, beside: Beside) -> Self {
            let dir = tempfile::TempDir::new().expect("a directory");
            let keys = Keys::generate();
            let latch = Arc::default();
            let host = session_in(&dir, &keys, &latch, clocks, beside);
            Self {
                keys,
                host: Arc::new(host),
                latch,
                dir,
            }
        }

        /// Ends this session, keeping its store.
        pub fn closed(self) -> ClosedParty {
            let Self {
                keys,
                host,
                latch,
                dir,
            } = self;
            drop(host);
            ClosedParty { keys, latch, dir }
        }

        /// Ends this session and opens the next over the same store.
        pub fn reopened(self) -> Self {
            self.closed().opened()
        }

        /// The store's file, for a test that changes it while it is closed.
        pub fn db_path(&self) -> std::path::PathBuf {
            crate::nostr::mls::StorageConfig::new(self.dir.path()).database_path()
        }

        pub fn id(&self) -> MemberId {
            MemberId::new(self.keys.public_key().to_bytes().to_vec())
        }

        pub fn hex(&self) -> String {
            self.keys.public_key().to_hex()
        }

        /// A `KeyPackage` another account can invite this one with, its
        /// inbox on `relay`: the one this session published, named by the
        /// event it was published in. Published to a relay of its own, so
        /// the inbox holds only what is sent to it.
        async fn key_package(&self, relay: &ScriptedRelay) -> KeyPackage {
            let published_to = ScriptedRelay::start();
            self.host
                .routing()
                .set_own(endpoints(&[relay]), endpoints(&[&published_to]));
            let mut drive = self.host.drive().await.expect("a hold");
            let _pass = crate::nostr::mls::key_packages::ready_to_publish(&drive);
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
    }

    /// An account's store with no session over it.
    pub struct ClosedParty {
        keys: Keys,
        latch: Arc<SendsLatch>,
        dir: tempfile::TempDir,
    }

    impl ClosedParty {
        pub fn opened(self) -> Party {
            self.opened_with(Clocks::default())
        }

        /// [`Self::opened`], the session reading `clocks`.
        pub fn opened_with(self, clocks: Clocks) -> Party {
            self.opened_beside(clocks, Beside::default())
        }

        /// [`Self::opened_with`], keeping `beside`.
        pub fn opened_beside(self, clocks: Clocks, beside: Beside) -> Party {
            let host = session_in(&self.dir, &self.keys, &self.latch, clocks, beside);
            Party {
                keys: self.keys,
                host: Arc::new(host),
                latch: self.latch,
                dir: self.dir,
            }
        }
    }

    fn endpoints(relays: &[&ScriptedRelay]) -> Vec<TransportEndpoint> {
        relays
            .iter()
            .map(|relay| TransportEndpoint(relay.url().to_owned()))
            .collect()
    }

    pub fn circle_request(
        relays: &[TransportEndpoint],
        members: Vec<KeyPackage>,
    ) -> CreateGroupRequest {
        circle_request_at(CIRCLE, relays, members)
    }

    /// [`circle_request`], routed by `routing_id`.
    pub fn circle_request_at(
        routing_id: [u8; 32],
        relays: &[TransportEndpoint],
        members: Vec<KeyPackage>,
    ) -> CreateGroupRequest {
        let routing = NostrRoutingV1::new(
            routing_id,
            relays.iter().map(|endpoint| endpoint.0.clone()).collect(),
        )
        .expect("a routing component");
        CreateGroupRequest {
            name: "circle".to_owned(),
            description: String::new(),
            members,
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
        }
    }

    /// Founds a circle on `relays`, reading nothing of what the call hands
    /// back, and routes it.
    pub async fn found(
        founder: &Party,
        relays: &[&ScriptedRelay],
        members: Vec<KeyPackage>,
    ) -> GroupId {
        found_at(founder, CIRCLE, relays, members).await
    }

    /// [`found`], routed by `routing_id`: a second circle of one account
    /// needs one of its own.
    pub async fn found_at(
        founder: &Party,
        routing_id: [u8; 32],
        relays: &[&ScriptedRelay],
        members: Vec<KeyPackage>,
    ) -> GroupId {
        let (group, _unread) = founder
            .host
            .drive()
            .await
            .expect("a hold")
            .create_group(circle_request_at(routing_id, &endpoints(relays), members))
            .await
            .unwrap_or_else(|_| panic!("the circle is created"));
        founder.host.routing().set_circle(
            routing_id.to_vec(),
            Some(CircleRoute {
                group: group.clone(),
                relays: endpoints(relays),
                retained_since: None,
            }),
        );
        group
    }

    /// Routes `group` to `relays`, as the session's owner does at every open.
    fn route(party: &Party, group: &GroupId, relays: &[&ScriptedRelay]) {
        party.host.routing().set_circle(
            CIRCLE.to_vec(),
            Some(CircleRoute {
                group: group.clone(),
                relays: endpoints(relays),
                retained_since: None,
            }),
        );
    }

    /// Drops every route of `group`, the one the open gave it included: an
    /// open that could not read the circle's routing component gives none.
    fn unroute(party: &Party, group: &GroupId) {
        let routing = party.host.routing();
        for held in routing.group_subscriptions() {
            if held.group_id == *group {
                routing.set_circle(held.transport_group_id, None);
            }
        }
    }

    fn a_fix(sender: &Party) -> Vec<u8> {
        MarmotAppEvent::new(
            sender.hex(),
            sender.host.clocks().0.now().0,
            MARMOT_APP_EVENT_KIND_CHAT,
            vec![],
            "a fix".to_owned(),
        )
        .encode()
        .expect("a payload")
    }

    /// Every read the UI makes of one circle, from the snapshot.
    fn ui_reads(host: &SessionHost, group: &GroupId) -> (usize, Option<u64>, bool, bool) {
        host.read_groups(|groups| {
            (
                groups.member_pubkeys(group).expect("the roster").len(),
                groups
                    .group_message_retention_secs(group)
                    .expect("the retention"),
                groups.disbanded(group) || groups.removed(group) || groups.reinitialized(group),
                groups.quarantined_group_ids().contains(group)
                    || groups.unrecoverable(group) != Some(false)
                    || groups.view(group).is_none_or(|view| view.stored_input),
            )
        })
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_ui_reads_while_a_hold_lasts_and_a_caller_that_must_not_wait_is_refused() {
        let alice = Party::open();
        let relay = ScriptedRelay::start();
        let group = found(&alice, &[&relay], vec![]).await;

        let hold = alice
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        assert!(alice.host.is_held());
        assert_eq!(ui_reads(&alice.host, &group), (1, Some(228), false, false));
        assert!(alice.host.read_groups(|groups| groups
            .still_a_member(&group, &alice.hex())
            .expect("the roster")));
        assert!(
            matches!(alice.host.try_receive(DriveMode::FinishOnly), Err(Held)),
            "a second hold was handed out beside the first"
        );
        drop(hold);
        assert!(alice.host.try_receive(DriveMode::FinishOnly).is_ok());
    }

    /// The relay holds its answer until the test lets it go, so the send is
    /// in flight for exactly as long as the test says: no clock is read.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_ui_reads_while_a_location_send_waits_on_a_relay_that_has_not_answered() {
        let alice = Party::open();
        let relay = ScriptedRelay::start();
        let group = found(&alice, &[&relay], vec![]).await;
        let (answer, held) = tokio::sync::watch::channel(false);
        let (arrived, mut arrivals) = tokio::sync::mpsc::unbounded_channel();
        relay.on_publish(move |_| {
            let _ = arrived.send(());
            Verdict::HoldThen(held.clone(), Box::new(Verdict::Keep))
        });

        let payload = a_fix(&alice);
        let host = Arc::clone(&alice.host);
        let mut send = Box::pin(async {
            let mut rx = host.receive(DriveMode::FinishOnly).await.expect("a hold");
            send_location(&mut rx, &host, CIRCLE, &group, payload).await
        });
        tokio::select! {
            biased;
            _ = &mut send => panic!("the send ended before its relay answered"),
            arrival = arrivals.recv() => arrival.expect("the relay was sent the location"),
        }

        assert!(alice.host.is_held(), "the send holds the session");
        assert_eq!(ui_reads(&alice.host, &group), (1, Some(228), false, false));
        assert!(alice.host.view(&group).is_some());
        // The session's half of the circle's recovery card and of the hold
        // on its sends, and the window its locations are kept for.
        assert_eq!(
            alice.host.read_groups(|groups| groups.recovery(&group)),
            Some(EngineRecovery {
                quarantined: false,
                unread: false,
                disbanded: false,
                removed: false,
                reinitialized: false,
                unrecoverable: false,
                leaving: false,
                commit: CommitStanding::None,
                changes_not_delivered: false,
                stored_input: false,
                session_held: None,
            })
        );
        assert_eq!(
            alice
                .host
                .read_groups(|groups| groups.outgoing_location_expiry_secs(&group))
                .expect("the window"),
            228
        );
        assert!(matches!(
            alice.host.try_receive(DriveMode::FinishOnly),
            Err(Held)
        ));
        assert!(
            futures::poll!(&mut send).is_pending(),
            "the send ended while its relay was still silent"
        );

        answer.send(true).expect("the relay is listening");
        assert!(matches!(send.await, Ok(Ok(_))), "the location was sent");
        assert!(!alice.host.is_held());
        assert!(!alice.host.take_redrain_owed());
    }

    fn welcome_for(recipient: &Party, wrap: &nostr::prelude::Event) -> TransportDelivery {
        let envelope = TransportEnvelope::Welcome {
            recipient: recipient.id(),
        };
        delivery(
            recipient,
            wrap,
            envelope,
            TransportDeliveryPlane::AccountInbox,
        )
    }

    /// A circle's event, as its relay hands it to `recipient`.
    fn group_message_for(recipient: &Party, event: &nostr::prelude::Event) -> TransportDelivery {
        let envelope = TransportEnvelope::GroupMessage {
            transport_group_id: CIRCLE.to_vec(),
        };
        delivery(recipient, event, envelope, TransportDeliveryPlane::Group)
    }

    fn delivery(
        recipient: &Party,
        event: &nostr::prelude::Event,
        envelope: TransportEnvelope,
        plane: TransportDeliveryPlane,
    ) -> TransportDelivery {
        let wire = NostrTransportEvent::from_nostr_event(event).expect("a signed event");
        TransportDelivery {
            account_id: recipient.id(),
            group_id_hint: None,
            message: TransportMessage {
                id: MessageId::new(event.id.as_bytes().to_vec()),
                payload: serde_json::to_vec(&wire).expect("serializes"),
                timestamp: Timestamp(event.created_at.as_secs()),
                causal_deps: Vec::new(),
                source: TransportSource("nostr".to_owned()),
                envelope,
            },
            received_at: SystemWallClock.now(),
            source: TransportDeliverySource {
                transport: TransportSource("nostr".to_owned()),
                plane,
                endpoint: None,
                subscription_id: None,
                wire: None,
            },
        }
    }

    /// What a hold changed is read from the runtime when the hold ends, not
    /// from what its calls handed back: here nothing handed back is read.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_hold_that_changed_a_roster_shows_in_the_reads_with_no_effect_read() {
        let (alice, bob) = (Party::open(), Party::open());
        let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
        let invited = bob.key_package(&inbox).await;
        alice
            .host
            .routing()
            .set_inbox(bob.id(), endpoints(&[&inbox]));

        assert!(alice
            .host
            .read_groups(|groups| groups.live_group_ids().is_empty()));
        let group = found(&alice, &[&relay], vec![invited]).await;
        let mut roster = alice
            .host
            .read_groups(|groups| groups.member_pubkeys(&group))
            .expect("the founder reads the roster");
        roster.sort();
        let mut both = vec![alice.hex(), bob.hex()];
        both.sort();
        assert_eq!(roster, both);
        assert_eq!(
            alice
                .host
                .read_groups(|groups| groups.admin_pubkeys(&group))
                .expect("the admins"),
            vec![alice.keys.public_key().to_bytes()]
        );
        assert_eq!(
            alice
                .host
                .read_groups(|groups| groups.group_routing(&group))
                .expect("the routing"),
            (CIRCLE, vec![relay.url().to_owned()])
        );

        // The invitee: one delivery taken in, in a receive hold, its effects
        // dropped unread.
        let wraps = inbox.published();
        assert_eq!(wraps.len(), 1, "one Welcome reached the inbox relay");
        assert!(bob.host.view(&group).is_none());
        let mut rx = bob
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        let taken = rx
            .ingest_delivery(&welcome_for(&bob, &wraps[0]), None)
            .await;
        assert!(
            matches!(&taken, Ok(taken) if matches!(taken.outcome, IngestOutcome::Processed)),
            "the Welcome is taken in"
        );
        drop(taken);
        assert!(
            bob.host.view(&group).is_none(),
            "the reads changed while the hold that changed them was still held"
        );
        drop(rx);
        assert!(bob
            .host
            .read_groups(|groups| groups.still_a_member(&group, &bob.hex()))
            .expect("the joined circle is read"));
        assert_eq!(
            bob.host
                .read_groups(|groups| groups.member_pubkeys(&group))
                .expect("the roster")
                .len(),
            2
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn each_hold_sets_its_own_mode_and_the_gate_is_closed_between_holds() {
        let alice = Party::open();
        let gate = Arc::clone(alice.host.gate());
        assert_eq!(gate.mode(), None, "the gate opens closed");
        for mode in [DriveMode::FinishOnly, DriveMode::Full] {
            let hold = alice.host.receive(mode).await.expect("a hold");
            assert_eq!(gate.mode(), Some(mode));
            drop(hold);
            assert_eq!(gate.mode(), None);
        }
        let drive = alice.host.drive().await.expect("a hold");
        assert_eq!(gate.mode(), Some(DriveMode::Full));
        drop(drive);
        assert_eq!(gate.mode(), None);
        let reading = alice.host.reading().await.expect("a runtime");
        assert_eq!(gate.mode(), None, "a read opened the gate");
        drop(reading);
    }

    /// Time that moves only when a test moves it.
    #[derive(Default)]
    pub struct HandUptime(AtomicU64);

    impl HandUptime {
        pub fn advance(&self, by: std::time::Duration) {
            let by = u64::try_from(by.as_millis()).expect("a short advance");
            self.0.fetch_add(by, Ordering::AcqRel);
        }
    }

    impl MonotonicClock for HandUptime {
        fn elapsed(&self) -> std::time::Duration {
            std::time::Duration::from_millis(self.0.load(Ordering::Acquire))
        }
    }

    /// MDK's convergence clock, standing still until a test moves it.
    fn still_convergence() -> Arc<cgka_engine::ManualConvergenceClock> {
        Arc::new(cgka_engine::ManualConvergenceClock::new(
            0,
            SystemWallClock.now_ms(),
        ))
    }

    /// Alice's circle that Carol has left, its eviction due: Alice's session
    /// reads `uptime`, and the circle's relay.
    pub async fn an_owed_eviction(
        uptime: Arc<dyn MonotonicClock>,
    ) -> (Party, ScriptedRelay, GroupId) {
        let convergence = still_convergence();
        let alice = Party::open_with(Clocks {
            uptime,
            convergence: Some(convergence.clone()),
            ..Clocks::default()
        });
        let carol = Party::open();
        let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
        let invited = carol.key_package(&inbox).await;
        alice
            .host
            .routing()
            .set_inbox(carol.id(), endpoints(&[&inbox]));
        let group = found(&alice, &[&relay], vec![invited]).await;
        let mut rx = carol
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        assert!(rx
            .ingest_delivery(&welcome_for(&carol, &inbox.published()[0]), None)
            .await
            .is_ok());
        drop(rx);
        route(&carol, &group, &[&relay]);

        let before = relay.published().len();
        let mut drive = carol.host.drive().await.expect("a hold");
        let left = drive
            .send(SendIntent::Leave {
                group_id: group.clone(),
            })
            .await;
        assert!(matches!(left, Ok(Ok(_))), "Carol leaves");
        drop(drive);
        let mut rx = alice
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        for event in &relay.published()[before..] {
            assert!(rx
                .ingest_delivery(&group_message_for(&alice, event), Some(&group))
                .await
                .is_ok());
        }
        let due_in = rx
            .local(Some(&group), |rt| {
                rt.scheduled_self_remove_auto_commit_delay_ms(&group)
            })
            .unwrap_or_else(|_| panic!("the eviction's schedule is read"))
            .expect("the eviction is owed");
        drop(rx);
        convergence.advance_ms(due_in + 1_000);
        (alice, relay, group)
    }

    /// The window a background plane asks for is spent from its call, the
    /// wait for the lock included, on the one clock the session reads: a
    /// hold left with less room than one change needs begins no first
    /// transmission.
    #[tokio::test]
    async fn a_background_hold_that_waited_for_the_lock_counts_its_window_from_the_call() {
        use crate::relay::runtime_transport::FIRST_SEND_ROOM;
        use std::time::Duration;

        let window = Duration::from_secs(20);
        let past_room = window.saturating_sub(FIRST_SEND_ROOM) + Duration::from_millis(1);
        for (waited, spent, sent) in [
            (Duration::ZERO, Duration::ZERO, 1),
            (Duration::from_secs(10), Duration::ZERO, 0),
            (Duration::ZERO, past_room, 0),
        ] {
            let uptime = Arc::new(HandUptime::default());
            let (alice, relay, group) = an_owed_eviction(uptime.clone()).await;
            let before = relay.published().len();
            let other = alice
                .host
                .receive(DriveMode::FinishOnly)
                .await
                .expect("a hold");
            let mut background = Box::pin(alice.host.drive_background(BackgroundSends {
                permitted: true,
                window: Some(window),
                epoch: alice.latch.epoch(),
            }));
            assert!(futures::poll!(&mut background).is_pending());
            uptime.advance(waited);
            drop(other);
            let mut drive = background.await.expect("a hold");
            uptime.advance(spent);
            assert!(matches!(
                drive.advance(&group, std::future::pending()).await,
                Ok(Ok(_))
            ));
            drop(drive);
            let evictions = relay.published()[before..]
                .iter()
                .filter(|event| event.kind == Kind::MlsGroupMessage)
                .count();
            assert_eq!(evictions, sent, "{waited:?} waited, {spent:?} spent");
            assert_eq!(
                epoch_and_roster(&alice, &group).1,
                Some(2 - sent),
                "{waited:?} waited, {spent:?} spent"
            );
        }
    }

    /// Haven drops no runtime call itself. A caller that does is seen: the
    /// reads are taken again and the next hold is told to drain first.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_hold_dropped_inside_a_runtime_call_owes_the_next_hold_a_drain() {
        let alice = Party::open();
        let relay = ScriptedRelay::start();
        let group = found(&alice, &[&relay], vec![]).await;
        assert!(
            !alice.host.take_redrain_owed(),
            "a hold that ended owes nothing"
        );

        let (_answer, held) = tokio::sync::watch::channel(false);
        let (arrived, mut arrivals) = tokio::sync::mpsc::unbounded_channel();
        relay.on_publish(move |_| {
            let _ = arrived.send(());
            Verdict::HoldThen(held.clone(), Box::new(Verdict::Keep))
        });
        let payload = a_fix(&alice);
        let host = Arc::clone(&alice.host);
        let mut send = Box::pin(async {
            let mut rx = host.receive(DriveMode::FinishOnly).await.expect("a hold");
            send_location(&mut rx, &host, CIRCLE, &group, payload).await
        });
        tokio::select! {
            biased;
            _ = &mut send => panic!("the send ended before its relay answered"),
            arrival = arrivals.recv() => arrival.expect("the relay was sent the location"),
        }
        drop(send);

        assert!(
            !alice.host.is_held(),
            "the dropped hold released the session"
        );
        assert_eq!(alice.host.gate().mode(), None);
        assert!(alice.host.take_redrain_owed());
        assert!(!alice.host.take_redrain_owed(), "it is owed once");
    }

    /// Thirty-two bytes no other test names.
    fn unique_id() -> [u8; 32] {
        Keys::generate().public_key().to_bytes()
    }

    fn event_id(bytes: [u8; 32]) -> EventId {
        EventId::from_byte_array(bytes)
    }

    /// The kind of a fanout row's event: MDK's group message.
    const GROUP_MESSAGE: Kind = Kind::MlsGroupMessage;

    /// Security Rule 13.1, the relay layer's half: an event the runtime
    /// recorded a fanout row for is refused to every other sender of the
    /// process from the moment the row is written until it is gone, in
    /// another account's session too, and past the session that wrote it
    /// while the row is left.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_event_with_a_fanout_row_is_refused_to_every_other_sender_while_the_row_stands() {
        let (alice, bob) = (Party::open(), Party::open());
        let relay = ScriptedRelay::start();
        let group = found(&alice, &[&relay], vec![]).await;
        let bobs_circle = found(&bob, &[&relay], vec![]).await;

        // A row the runtime writes: owned while its relay has not answered.
        let (answer, held) = tokio::sync::watch::channel(false);
        let (arrived, mut arrivals) = tokio::sync::mpsc::unbounded_channel();
        relay.on_publish(move |event| {
            let _ = arrived.send((event.id, event.kind));
            Verdict::HoldThen(held.clone(), Box::new(Verdict::Keep))
        });
        let payload = a_fix(&alice);
        let host = Arc::clone(&alice.host);
        let mut send = Box::pin(async {
            let mut rx = host.receive(DriveMode::FinishOnly).await.expect("a hold");
            send_location(&mut rx, &host, CIRCLE, &group, payload).await
        });
        let (location, kind) = tokio::select! {
            biased;
            _ = &mut send => panic!("the send ended before its relay answered"),
            arrival = arrivals.recv() => arrival.expect("the relay was sent the location"),
        };
        assert_eq!(kind, GROUP_MESSAGE);
        assert!(
            owns_event(&location, kind),
            "a row the runtime wrote is not owned"
        );
        answer.send(true).expect("the relay is listening");
        assert!(matches!(send.await, Ok(Ok(_))), "the location was sent");
        let row = MessageId::new(location.as_bytes().to_vec());
        {
            let _hold = alice
                .host
                .receive(DriveMode::FinishOnly)
                .await
                .expect("a hold");
            alice
                .host
                .store()
                .delete_outbound_fanout(&row)
                .unwrap_or_else(|_| panic!("the row is deleted"));
        }
        assert!(
            !owns_event(&location, kind),
            "an event whose row is gone is owned"
        );

        // Another account's session of the same process.
        let planted = unique_id();
        assert!(!owns_event(&event_id(planted), GROUP_MESSAGE));
        bob.host
            .store()
            .put_outbound_fanout(&row_for(&bobs_circle, planted, 9))
            .unwrap_or_else(|_| panic!("a row is stored"));
        // A kind is its number, however it was built.
        for kind in [GROUP_MESSAGE, Kind::Custom(445)] {
            assert!(owns_event(&event_id(planted), kind), "{}", kind.as_u16());
        }
        assert!(!owns_event(&event_id(planted), Kind::Custom(1)));

        // Bob's session ends with the row left: still refused.
        drop(bob.closed());
        assert!(
            owns_event(&event_id(planted), GROUP_MESSAGE),
            "a row left behind was released"
        );
        assert!(!owns_event(&event_id(unique_id()), GROUP_MESSAGE));
    }

    /// An account whose invitee's inbox refused its Welcome, so it goes on
    /// owing it; the gift wrap that inbox was sent; and whether the event was
    /// owned as it arrived there.
    pub async fn owing_a_welcome() -> (Party, nostr::prelude::Event, bool) {
        let (alice, bob) = (Party::open(), Party::open());
        let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
        let (arrived, mut arrivals) = tokio::sync::mpsc::unbounded_channel();
        inbox.on_publish(move |event| {
            let _ = arrived.send((event.clone(), owns_event(&event.id, event.kind)));
            Verdict::Refuse("blocked: not here".to_owned())
        });
        let invited = bob.key_package(&inbox).await;
        alice
            .host
            .routing()
            .set_inbox(bob.id(), endpoints(&[&inbox]));
        found(&alice, &[&relay], vec![invited]).await;
        let (wrap, owned) = arrivals.recv().await.expect("the inbox was sent it");
        (alice, wrap, owned)
    }

    fn withdraws(drive: &mut Drive<'_>, wrap: &nostr::prelude::Event) {
        let id = MessageId::new(wrap.id.as_bytes().to_vec());
        drive
            .local(None, |rt| rt.withdraw_welcome(&id))
            .unwrap_or_else(|_| panic!("the Welcome is withdrawn"));
    }

    /// Security Rule 13.1, the relay layer's half, for a Welcome, which MDK
    /// records apart from a circle's own events: refused from before its
    /// first byte leaves until its record is gone, and past the session that
    /// wrote the record while it is left.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_recorded_welcome_is_refused_to_every_other_sender_while_its_record_stands() {
        let (alice, wrap, owned_on_arrival) = owing_a_welcome().await;
        assert!(owned_on_arrival, "sent before it was recorded");
        for kind in [Kind::GiftWrap, Kind::Custom(1059)] {
            assert!(owns_event(&wrap.id, kind), "a Welcome still owed");
        }
        assert!(!owns_event(&event_id(unique_id()), Kind::GiftWrap));

        let mut drive = alice.host.drive().await.expect("a hold");
        withdraws(&mut drive, &wrap);
        drop(drive);
        assert!(!owns_event(&wrap.id, Kind::GiftWrap), "its record is gone");

        let (alice, wrap, _) = owing_a_welcome().await;
        drop(alice.closed());
        assert!(
            owns_event(&wrap.id, Kind::GiftWrap),
            "a record left behind was released"
        );
    }

    /// Runs the test `name` of this module alone in a process of its own and
    /// reports whether the caller is that process. A test that makes a
    /// store unreadable runs there, so [`owns_event`]'s answers in every
    /// other test are untouched by it.
    fn in_own_process(name: &str) -> bool {
        const CHILD: &str = "HAVEN_HOST_TEST_OWN_PROCESS";
        if std::env::var(CHILD).is_ok_and(|child| child == name) {
            return true;
        }
        let module = module_path!()
            .split_once("::")
            .map_or(module_path!(), |(_crate, module)| module);
        let ran = tokio::task::block_in_place(|| {
            std::process::Command::new(std::env::current_exe().expect("the test binary"))
                .args([&format!("{module}::{name}"), "--exact", "--test-threads=1"])
                .env(CHILD, name)
                .output()
                .expect("the test runs")
        });
        let out = String::from_utf8_lossy(&ran.stdout);
        assert!(ran.status.success(), "{out}");
        assert!(out.contains("1 passed"), "{out}");
        false
    }

    /// A store that cannot read its rows owns every group message and gift
    /// wrap, live or at its session's end, and exactly its rows once it can
    /// read them again. Any other kind is answered without reading a store,
    /// so a fault refuses none of it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_store_that_cannot_read_its_rows_owns_every_fanout_kind_and_no_other() {
        if !in_own_process("a_store_that_cannot_read_its_rows_owns_every_fanout_kind_and_no_other")
        {
            return;
        }
        let bob = Party::open();
        let relay = ScriptedRelay::start();
        let circle = found(&bob, &[&relay], vec![]).await;
        let planted = unique_id();
        bob.host
            .store()
            .put_outbound_fanout(&row_for(&circle, planted, 9))
            .unwrap_or_else(|_| panic!("a row is stored"));
        let key = StorageConfig::test_sqlcipher_key().expect("the test key");
        let (db, stranger) = (bob.db_path(), event_id(unique_id()));
        let owns = |id: &EventId| {
            [
                GROUP_MESSAGE,
                Kind::GiftWrap,
                Kind::TextNote,
                Kind::RelayList,
            ]
            .map(|kind| owns_event(id, kind))
        };
        assert_eq!(owns(&stranger), [false; 4]);

        set_fanout_read_fault_for_test(&db, &key, true).expect("the fault is set");
        assert_eq!(
            owns(&stranger),
            [true, true, false, false],
            "a live store that cannot say"
        );
        // Its session ends while it still cannot say.
        let closed = bob.closed();
        assert_eq!(
            owns(&stranger),
            [true, true, false, false],
            "a store that could not list its rows at its end"
        );

        set_fanout_read_fault_for_test(&db, &key, false).expect("the fault is cleared");
        assert_eq!(owns(&stranger), [false; 4]);
        assert_eq!(owns(&event_id(planted)), [true, true, false, false]);

        // The next session's open removes the row, which describes no staged
        // commit: released, by the store that could not list it.
        let bob = closed.opened();
        assert_eq!(owns(&event_id(planted)), [false; 4]);
        drop(bob);
    }

    /// [`a_store_that_cannot_read_its_rows_owns_every_fanout_kind_and_no_other`]
    /// for the records MDK keeps of Welcomes.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_store_that_cannot_read_its_welcomes_owns_every_gift_wrap_until_it_can() {
        if !in_own_process(
            "a_store_that_cannot_read_its_welcomes_owns_every_gift_wrap_until_it_can",
        ) {
            return;
        }
        let (alice, wrap, _) = owing_a_welcome().await;
        let key = StorageConfig::test_sqlcipher_key().expect("the test key");
        let (db, stranger) = (alice.db_path(), event_id(unique_id()));
        let fault = |on| {
            set_table_read_fault_for_test(&db, &key, "cgka_transport_fanout", on)
                .expect("the fault is set or cleared");
        };
        let owns = |id: &EventId| {
            [Kind::GiftWrap, Kind::TextNote, Kind::RelayList].map(|kind| owns_event(id, kind))
        };
        assert_eq!(owns(&stranger), [false; 3]);

        fault(true);
        assert_eq!(
            owns(&stranger),
            [true, false, false],
            "a live store that cannot say"
        );
        let closed = alice.closed();
        assert_eq!(
            owns(&stranger),
            [true, false, false],
            "a store that could not list its Welcomes at its end"
        );

        fault(false);
        assert_eq!(owns(&stranger), [false; 3]);
        assert_eq!(owns(&wrap.id), [true, false, false]);
        let alice = closed.opened();
        withdraws(&mut alice.host.drive().await.expect("a hold"), &wrap);
        assert_eq!(owns(&wrap.id), [false; 3]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn circle_view_debug_redacts_the_circle_and_its_people() {
        let alice = Party::open();
        let relay = ScriptedRelay::start();
        let group = found(&alice, &[&relay], vec![]).await;
        let view = alice.host.view(&group).expect("the circle is read");
        let relay_host = relay.url().trim_start_matches("ws://").to_owned();
        crate::assert_debug_redacted!(
            view,
            "CircleView",
            &[
                hex::encode(group.as_slice()).as_str(),
                alice.hex().as_str(),
                hex::encode(CIRCLE).as_str(),
                relay_host.as_str(),
            ]
        );
        assert!(!format!("{view:?}").contains("228"), "the retention shows");
    }

    #[test]
    fn session_host_debug_redacts_the_identity() {
        let alice = Party::open();
        crate::assert_debug_redacted!(
            alice.host,
            "SessionHost",
            &[
                alice.hex().as_str(),
                alice.keys.secret_key().to_secret_hex().as_str(),
            ]
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn it_opens_as_its_identity_and_reads_an_unknown_circle_as_unknown() {
        let alice = Party::open();
        assert_eq!(alice.host.identity_pubkey(), alice.keys.public_key());
        assert_eq!(
            alice.host.reading().await.expect("a runtime").self_id(),
            alice.id()
        );
        assert!(alice.host.groups_at_open().is_empty());

        assert!(matches!(
            crate::nostr::error::NostrError::from(Held),
            crate::nostr::error::NostrError::EngineHeld
        ));

        let unknown = GroupId::new(vec![1, 2, 3]);
        alice.host.read_groups(|groups| {
            assert!(groups.find_group(&unknown).is_none());
            assert!(groups.stored_record(&unknown).is_none());
            assert!(groups.member_pubkeys(&unknown).is_err());
            assert!(groups.epoch(&unknown).is_err());
            assert_eq!(groups.unrecoverable(&unknown), None);
            assert!(!groups
                .still_a_member(&unknown, &alice.hex())
                .expect("an unknown circle has no members"));
        });
    }

    /// The relay host the planted records name, which no log line may carry.
    pub const RELAY_HOST: &str = "relay-canary7f3a.example";

    /// A record of a commit awaiting its relays, as an earlier session left
    /// it, for the event `message` and the staged commit `pending`.
    pub fn row_for(group: &GroupId, message: [u8; 32], pending: u64) -> OutboundFanout {
        let routed_as = message.map(|byte| byte ^ 0xff).to_vec();
        OutboundFanout::stage(
            TransportPublishRequest {
                account_id: MemberId::new(vec![7; 32]),
                message: TransportMessage {
                    id: MessageId::new(message.to_vec()),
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
                    endpoints: vec![TransportEndpoint(format!("wss://{RELAY_HOST}"))],
                },
                required_acks: 1,
            },
            Some(PendingStateRef::new(pending)),
            Some(group.clone()),
            1,
        )
        .unwrap_or_else(|_| panic!("a record is staged"))
    }

    /// [`row_for`] the event whose id is `id` repeated, staged as `id`.
    pub fn pending_record(group: &GroupId, id: u8) -> OutboundFanout {
        row_for(group, [id; 32], u64::from(id))
    }

    /// The part of a source file that ships: everything before its test
    /// module.
    pub fn shipped(source: &str) -> &str {
        source
            .split_once("\n#[cfg(test)]\n")
            .map_or(source, |(shipped, _tests)| shipped)
    }

    fn code_of(source: &str) -> String {
        shipped(source)
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// A commit is staged outside the drive guard only by the abandon of a
    /// dismissed removal, and undone there.
    #[test]
    fn a_commit_is_staged_outside_the_drive_guard_only_by_the_abandon() {
        let host = code_of(include_str!("host.rs"));
        let open = code_of(include_str!("open.rs"));
        let reads = code_of(include_str!("reads.rs"));
        let abandon = host
            .split_once("async fn abandon_staged_removal(")
            .and_then(|(_, rest)| rest.split_once("\n    }\n"))
            .expect("the abandon")
            .0;
        for staging in [
            "confirm_commit_without_publish_with_audit_context(",
            "rollback_prepared_session_commit(",
            "publish_session_effects(",
        ] {
            assert_eq!(
                host.matches(staging).count(),
                1,
                "{staging} is spelled again"
            );
            assert!(abandon.contains(staging), "{staging} is not the abandon's");
            assert!(!open.contains(staging) && !reads.contains(staging));
        }
    }

    /// The lock model, held where the compiler does not hold it.
    #[test]
    fn the_runtimes_sending_calls_are_spelled_only_on_the_drive_guard() {
        let host = code_of(include_str!("host.rs"));
        let open = code_of(include_str!("open.rs"));
        let reads = code_of(include_str!("reads.rs"));

        // No runtime call is bounded by dropping it, no thread is parked on
        // the lock, and maintenance is never paused.
        for file in [&host, &open, &reads] {
            for banned in [
                "select!",
                "timeout(",
                ".abort(",
                "blocking_lock",
                "block_on",
                "pause_maintenance",
                "resume_maintenance",
                "resume_outbound_fanouts",
            ] {
                assert!(
                    !file.contains(banned),
                    "{banned} is spelled in shipped code"
                );
            }
        }
        // The reads take no lock of the session's and await nothing.
        for banned in [
            ".await",
            "async fn",
            "reading(",
            "receive(",
            "try_receive(",
            "drive(",
            "runtime",
        ] {
            assert!(!reads.contains(banned), "the reads spell {banned}");
        }
        // The open awaits nothing, so it can advance, drain or send nothing.
        for banned in [".await", "async "] {
            assert!(!open.contains(banned), "the open spells {banned}");
        }
        assert_eq!(open.matches("AccountDeviceRuntime::open(").count(), 1);
        assert!(!host.contains("AccountDeviceRuntime::open("));

        let (before_drive, drive) = host
            .split_once("impl Drive<'_> {")
            .expect("the drive guard's own block");
        for sending in [
            ".send(",
            "send_host_change_with_audit_context(",
            ".create_group(",
            "prepare_create_group_with_audit_context(",
            "publish_prepared_session_effects_with_audit_context(",
            ".drain()",
            "run_due_maintenance",
            "publish_fresh_key_package(",
            "publish_prepared_key_package(",
            "replace_foreign_slot_publications(",
        ] {
            assert!(
                !before_drive.contains(sending),
                "{sending} is spelled outside the drive guard"
            );
            assert!(
                drive.contains(sending),
                "{sending} is not on the drive guard"
            );
        }
        // The one way from a receive hold to the runtime's `&mut` half is
        // not handed outside this module tree's own files, and is refused
        // while the circle may not be sealed for.
        assert_eq!(host.matches("fn sealing(").count(), 1);
        assert!(host.contains(
            "pub(super) fn sealing(&mut self, group: &GroupId) -> Result<&mut Runtime, SealHeld>"
        ));
        assert!(!host.contains("fn runtime_mut("));

        // A guard dereferences to the runtime's reads alone, and they write
        // and send nothing.
        assert_eq!(
            host.matches("type Target = dyn RuntimeReads + 'static;")
                .count(),
            2
        );
        assert_eq!(host.matches("type Target = Runtime;").count(), 0);
        let reads = host
            .split_once("pub trait RuntimeReads {")
            .and_then(|(_, rest)| rest.split_once("\n}\n"))
            .expect("the trait")
            .0;
        for writing in [
            "&mut self",
            "async",
            "put_",
            "set_",
            "acknowledge_",
            "mark_",
            "dismiss_",
            "activate_transport",
            "sync_transport_groups",
            "audit_recorder",
            "exporter_secret",
            "session(",
        ] {
            assert!(!reads.contains(writing), "the reads reach {writing}");
        }
    }

    /// What a test watches a reopen with: it is told each step reached.
    type ReopenWatch = Box<dyn FnMut(&'static str)>;

    thread_local! {
        static REOPENING: RefCell<Option<ReopenWatch>> = const { RefCell::new(None) };
        static DURING_REFRESH: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
        static BETWEEN_PREPARE_AND_ROLLBACK: RefCell<Option<Box<dyn FnOnce()>>> =
            const { RefCell::new(None) };
    }

    /// Tells what a test set to watch a reopen that `step` of it was reached.
    pub(super) fn reopening(step: &'static str) {
        REOPENING.with(|watch| {
            if let Some(watch) = watch.borrow_mut().as_mut() {
                watch(step);
            }
        });
    }

    /// Watches the reopens this thread makes with `watch`, for as long as
    /// what it returns is kept.
    pub fn watch_reopening(watch: impl FnMut(&'static str) + 'static) -> impl Drop {
        struct Unwatch;
        impl Drop for Unwatch {
            fn drop(&mut self) {
                REOPENING.with(|slot| *slot.borrow_mut() = None);
            }
        }
        REOPENING.with(|slot| *slot.borrow_mut() = Some(Box::new(watch)));
        Unwatch
    }

    /// Runs what a test set to run while a refresh is between its reads and
    /// its swap.
    pub(super) fn during_refresh() {
        if let Some(hook) = DURING_REFRESH.with(|hook| hook.borrow_mut().take()) {
            hook();
        }
    }

    /// Runs what a test set to run while an abandon holds its self-update
    /// staged.
    pub(super) fn between_prepare_and_rollback() {
        if let Some(hook) = BETWEEN_PREPARE_AND_ROLLBACK.with(|hook| hook.borrow_mut().take()) {
            hook();
        }
    }

    /// A refresh reads the runtime with the snapshot open to readers: the
    /// UI reads the last views until the new ones are swapped in.
    #[tokio::test]
    async fn the_ui_reads_while_a_hold_that_ended_reads_its_circles_again() {
        let alice = Party::open();
        let relay = ScriptedRelay::start();
        let group = found(&alice, &[&relay], vec![]).await;
        let before = alice.host.view(&group).expect("the circle is read");

        let mut rx = alice
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        rx.local(Some(&group), |_| ());
        let (host, last, read) = (Arc::clone(&alice.host), Arc::clone(&before), group.clone());
        let seen = Arc::new(StdMutex::new(None));
        let saw = Arc::clone(&seen);
        DURING_REFRESH.with(|hook| {
            *hook.borrow_mut() = Some(Box::new(move || {
                let open = host.snapshot.try_read().is_ok();
                let last_views = open && host.view(&read).is_some_and(|v| Arc::ptr_eq(&v, &last));
                *saw.lock().expect("the record") = Some((open, last_views));
            }));
        });
        drop(rx);

        assert_eq!(
            *seen.lock().expect("the record"),
            Some((true, true)),
            "a reader waited on the refresh, or read a view it had not swapped in"
        );
        let after = alice.host.view(&group).expect("the circle is read");
        assert!(
            !Arc::ptr_eq(&after, &before),
            "the refresh was not swapped in"
        );
    }

    /// The time, until a test arms it; armed, it ends the process's work the
    /// first time it is read once an own-commit intent has been committed
    /// beyond those there at the arming, as a kill would.
    #[derive(Default)]
    pub struct KillAfterIntent {
        armed: StdMutex<Option<(std::path::PathBuf, usize)>>,
        killed: AtomicBool,
    }

    impl KillAfterIntent {
        fn arm(&self, party: &Party) {
            let key = StorageConfig::test_sqlcipher_key().expect("the test key");
            let there = own_commit_intents_for_test(&party.db_path(), &key).expect("counted");
            *self.armed.lock().expect("the arming") = Some((party.db_path(), there));
        }

        fn kill_after_intent(&self) {
            let mut armed = self.armed.lock().unwrap_or_else(PoisonError::into_inner);
            let Some((db, there)) = armed.as_ref() else {
                return;
            };
            let key = StorageConfig::test_sqlcipher_key().expect("the test key");
            if own_commit_intents_for_test(db, &key).is_ok_and(|now| now > *there) {
                *armed = None;
                drop(armed);
                self.killed.store(true, Ordering::Release);
                panic!("the process is killed");
            }
        }
    }

    impl WallClock for KillAfterIntent {
        fn now(&self) -> Timestamp {
            self.kill_after_intent();
            SystemWallClock.now()
        }

        fn now_ms(&self) -> u64 {
            self.kill_after_intent();
            SystemWallClock.now_ms()
        }
    }

    fn remove(group: &GroupId, member: &Party) -> SendIntent {
        SendIntent::RemoveMembers {
            group_id: group.clone(),
            members: vec![member.id()],
        }
    }

    /// Kills `party`'s process in `change`, after its staging and before its
    /// record.
    pub async fn kill_in(party: &Party, clock: &KillAfterIntent, change: SendIntent) {
        clock.arm(party);
        let mut drive = party.host.drive().await.expect("a hold");
        let killed = AssertUnwindSafe(drive.send_host_change(change))
            .catch_unwind()
            .await;
        drop(drive);
        assert!(killed.is_err() && clock.killed.load(Ordering::Acquire));
    }

    /// A circle of Alice's that Bob joined, whose removal of Bob was killed
    /// after its staging and before its record: Alice's next session, Bob,
    /// the circle's relay and how many events it had been sent by then.
    async fn a_killed_removal() -> (Party, Party, ScriptedRelay, GroupId, usize) {
        a_killed_removal_reopened_with(Clocks::default(), true).await
    }

    /// [`a_killed_removal`], Alice's next session reading `clocks`, and its
    /// circle routed when `routed`.
    async fn a_killed_removal_reopened_with(
        clocks: Clocks,
        routed: bool,
    ) -> (Party, Party, ScriptedRelay, GroupId, usize) {
        let (alice, bob, relay, group, _, sent_before) =
            a_killed_removal_closed(false, Clocks::default()).await;
        let alice = alice.opened_with(clocks);
        if routed {
            route(&alice, &group, &[&relay]);
        } else {
            unroute(&alice, &group);
        }
        (alice, bob, relay, group, sent_before)
    }

    /// [`a_killed_removal`], Alice's store left with no session over it;
    /// with `beside`, Alice holds another circle, founded first. Bob reads
    /// `bob_clocks`.
    async fn a_killed_removal_closed(
        beside: bool,
        bob_clocks: Clocks,
    ) -> (
        ClosedParty,
        Party,
        ScriptedRelay,
        GroupId,
        Option<GroupId>,
        usize,
    ) {
        let clock = Arc::new(KillAfterIntent::default());
        let alice = Party::open_on(clock.clone());
        let other = if beside {
            Some(found(&alice, &[&ScriptedRelay::start()], vec![]).await)
        } else {
            None
        };
        let (bob, relay, group) = a_circle_bob_joined(&alice, bob_clocks).await;
        let sent_before = relay.published().len();

        kill_in(&alice, &clock, remove(&group, &bob)).await;
        (alice.closed(), bob, relay, group, other, sent_before)
    }

    /// A circle `founder` founded and Bob, a new account reading `clocks`,
    /// joined: Bob, the circle's relay and the circle.
    pub async fn a_circle_bob_joined(
        founder: &Party,
        clocks: Clocks,
    ) -> (Party, ScriptedRelay, GroupId) {
        let bob = Party::open_with(clocks);
        let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
        let invited = bob.key_package(&inbox).await;
        founder
            .host
            .routing()
            .set_inbox(bob.id(), endpoints(&[&inbox]));
        let group = found(founder, &[&relay], vec![invited]).await;
        let wraps = inbox.published();
        let mut rx = bob
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        assert!(rx
            .ingest_delivery(&welcome_for(&bob, &wraps[0]), None)
            .await
            .is_ok());
        drop(rx);
        route(&bob, &group, &[&relay]);
        (bob, relay, group)
    }

    /// [`a_killed_removal`] where the user was told the removal was set
    /// aside unmade (K3.3): the circle owes it until the user asks again.
    async fn a_killed_removal_set_aside() -> (Party, Party, ScriptedRelay, GroupId, usize) {
        let killed = a_killed_removal().await;
        assert!(killed
            .0
            .host
            .notes()
            .keep_removal_targets(&killed.3, &[killed.1.id()], 1, 0));
        killed
    }

    /// A removal whose process was killed after its staging and before its
    /// record: MDK holds the commit staged and sends nothing. Where the open
    /// does not ask for it again — the user was told it was set aside — the
    /// circle is told as holding an unsent removal and no location is sealed
    /// for it, until the user asks again and it is sent.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_removal_killed_before_its_record_holds_its_circle_until_it_is_asked_again() {
        let (alice, bob, relay, group, sent_before) = a_killed_removal_set_aside().await;
        let view = alice.host.view(&group).expect("the circle is read");
        assert!(view.pending_commit.is_none(), "the kill left a record");
        assert!(view.removal_unsent);
        assert_eq!(
            alice
                .host
                .read_groups(|groups| groups.recovery(&group))
                .map(|recovery| recovery.commit),
            Some(CommitStanding::RemovalUnsent)
        );
        let mut rx = alice
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        assert_eq!(rx.sealing(&group).err(), Some(SealHeld::RemovalUnsent));
        assert_eq!(
            rx.unsent_removal(&group)
                .unwrap_or_else(|_| panic!("the store answers"))
                .map(|unsent| unsent.members),
            Some(vec![bob.id()])
        );
        drop(rx);
        assert_eq!(relay.published().len(), sent_before, "something was sent");
        assert!(
            alice.host.take_asked_again().is_empty(),
            "the open asked again"
        );

        // Asked again, it is sent, and both are released.
        let mut drive = alice.host.drive().await.expect("a hold");
        assert!(
            matches!(
                drive.send_host_change(remove(&group, &bob)).await,
                Ok(Ok(_))
            ),
            "the removal asked again"
        );
        drop(drive);
        assert_eq!(relay.published().len(), sent_before + 1);
        let view = alice.host.view(&group).expect("the circle is read");
        assert!(!view.removal_unsent);
        assert_eq!(view.members.as_ref().map(Vec::len), Ok(1));
        assert_eq!(
            alice
                .host
                .read_groups(|groups| groups.recovery(&group))
                .map(|recovery| recovery.commit),
            Some(CommitStanding::None)
        );
        let mut rx = alice
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        assert!(rx.sealing(&group).is_ok());
        rx.settled();
        assert!(rx
            .unsent_removal(&group)
            .unwrap_or_else(|_| panic!("the store answers"))
            .is_none());
        drop(rx);
    }

    fn rename(group: &GroupId) -> SendIntent {
        SendIntent::UpdateGroupData {
            group_id: group.clone(),
            name: Some("renamed".to_owned()),
            description: None,
        }
    }

    /// The circle's epoch and roster size, as the snapshot holds them.
    fn epoch_and_roster(party: &Party, group: &GroupId) -> (Option<u64>, Option<usize>) {
        let view = party.host.view(group).expect("the circle is read");
        (
            view.record.as_ref().map(|record| record.epoch.0),
            view.members.as_ref().ok().map(Vec::len),
        )
    }

    /// Bob's self-update of the circle, as its relay was sent it.
    pub async fn a_peer_commit(
        bob: &Party,
        relay: &ScriptedRelay,
        group: &GroupId,
    ) -> nostr::prelude::Event {
        let before = relay.published().len();
        let mut drive = bob.host.drive().await.expect("a hold");
        let sent = drive
            .send(SendIntent::SelfUpdate {
                group_id: group.clone(),
            })
            .await;
        assert!(matches!(sent, Ok(Ok(_))), "the peer's commit");
        // One MDK queued, its own time budget being spent, the next advances
        // make.
        for _ in 0..crate::relay::retick::MAX_CONVERGENCE_RETICKS {
            if relay.published().len() > before {
                break;
            }
            let _ = drive.advance(group, std::future::pending()).await;
        }
        drop(drive);
        let published = relay.published();
        assert_eq!(published.len(), before + 1);
        published[before].clone()
    }

    /// While a circle owes an unsent removal, no other change is made to it,
    /// by the user or by maintenance, and nothing is sent for it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_circle_owing_a_removal_is_made_no_other_change() {
        let (alice, bob, relay, group, sent_before) = a_killed_removal_set_aside().await;
        let at_kill = epoch_and_roster(&alice, &group);
        assert_eq!(at_kill.1, Some(1), "the removal took Bob off the roster");

        let mut drive = alice.host.drive().await.expect("a hold");
        assert_eq!(
            drive.send_host_change(rename(&group)).await.err(),
            Some(NotMade::RemovalUnsent)
        );
        assert_eq!(
            drive
                .send(SendIntent::SelfUpdate {
                    group_id: group.clone(),
                })
                .await
                .err(),
            Some(NotMade::RemovalUnsent)
        );
        // Removing someone else is not the removal asked again.
        let other = SendIntent::RemoveMembers {
            group_id: group.clone(),
            members: vec![alice.id()],
        };
        assert_eq!(
            drive.send_host_change(other).await.err(),
            Some(NotMade::RemovalUnsent)
        );
        assert!(drive.holding(&[]).contains(&group));
        assert!(drive.run_due_maintenance_holding(&[]).await.is_ok());
        assert_eq!(drive.sealing(&group).err(), Some(SealHeld::RemovalUnsent));
        drop(drive);

        assert_eq!(relay.published().len(), sent_before, "something was sent");
        assert_eq!(epoch_and_roster(&alice, &group), at_kill);
        let view = alice.host.view(&group).expect("the circle is read");
        assert!(view.removal_unsent);
        assert!(!view
            .members
            .as_ref()
            .expect("the roster")
            .contains(&bob.hex()));
    }

    /// Maintenance authors nothing for a circle that owes an unsent
    /// removal: a self-update it owes waits, and nothing is sent.
    #[tokio::test(flavor = "multi_thread")]
    async fn maintenance_authors_nothing_for_a_circle_owing_a_removal() {
        let (alice, _bob, relay, group, sent_before) = a_killed_removal_set_aside().await;
        let at_kill = epoch_and_roster(&alice, &group);
        alice
            .host
            .store()
            .put_maintenance_obligation(&MaintenanceObligation {
                id: MessageId::new(unique_id().to_vec()),
                group_id: group.clone(),
                trigger: MaintenanceTrigger::Manual,
                phase: MaintenancePhase::Jitter,
                created_at: Timestamp(0),
                operational_target_at: None,
                overdue: false,
                eose_deadline_at: None,
                grace_until: None,
                quiet_since: None,
                own_leaf_baseline_hash: None,
                sampled_jitter_ms: 0,
                not_before: Some(Timestamp(0)),
                attempt_count: 0,
                semantic_rearm_count: 0,
                last_failure_code: None,
            })
            .expect("the self-update is owed");

        let mut drive = alice.host.drive().await.expect("a hold");
        assert!(drive.run_due_maintenance_holding(&[]).await.is_ok());
        drop(drive);
        assert_eq!(relay.published().len(), sent_before, "something was sent");
        assert_eq!(epoch_and_roster(&alice, &group), at_kill);
    }

    /// A peer's commit reaching a circle that owes an unsent removal is
    /// taken in and kept, and not applied: the circle's epoch and roster
    /// stay, and nothing is sealed for it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_peer_commit_reaching_a_circle_owing_a_removal_is_kept_unapplied() {
        let (alice, bob, relay, group, _) = a_killed_removal_set_aside().await;
        let at_kill = epoch_and_roster(&alice, &group);
        let commit = a_peer_commit(&bob, &relay, &group).await;

        let mut rx = alice
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        let taken = rx
            .ingest_delivery(&group_message_for(&alice, &commit), Some(&group))
            .await
            .unwrap_or_else(|_| panic!("the commit is taken in"));
        assert!(
            matches!(taken.outcome, IngestOutcome::Buffered { .. }),
            "the commit was not kept"
        );
        assert_eq!(
            rx.advance(&group, std::future::pending()).await.err(),
            Some(NotMade::RemovalUnsent)
        );
        assert_eq!(rx.sealing(&group).err(), Some(SealHeld::RemovalUnsent));
        drop(rx);

        assert_eq!(epoch_and_roster(&alice, &group), at_kill);
        let view = alice.host.view(&group).expect("the circle is read");
        assert!(view.removal_unsent);
        assert!(view.stored_input, "the commit is not held unread");
    }

    /// The removal asked again ends the hold on a circle that keeps a peer's
    /// commit: MDK queues it behind that commit, the circle may be advanced
    /// again, and the commit stays held until MDK's convergence window lets
    /// it in, the removal made after it.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_removal_asked_again_releases_a_circle_keeping_a_peer_commit() {
        let (alice, bob, relay, group, sent_before) = a_killed_removal_set_aside().await;
        let commit = a_peer_commit(&bob, &relay, &group).await;
        let mut rx = alice
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        assert!(rx
            .ingest_delivery(&group_message_for(&alice, &commit), Some(&group))
            .await
            .is_ok());
        drop(rx);

        let mut drive = alice.host.drive().await.expect("a hold");
        let unsent = drive
            .unsent_removal(&group)
            .unwrap_or_else(|_| panic!("the store answers"))
            .expect("the removal is owed");
        let reasked = SendIntent::RemoveMembers {
            group_id: group.clone(),
            members: unsent.members,
        };
        assert!(matches!(drive.send_host_change(reasked).await, Ok(Ok(_))));
        assert!(drive
            .unsent_removal(&group)
            .unwrap_or_else(|_| panic!("the store answers"))
            .is_none());
        assert!(matches!(
            drive.advance(&group, std::future::pending()).await,
            Ok(Ok(_))
        ));
        assert!(alice
            .host
            .store()
            .list_queued_outbound_intents(&group)
            .is_ok_and(|queued| {
                queued
                    .iter()
                    .any(|queued| asks_again(&queued.intent, &[bob.id()]))
            }));
        drop(drive);

        let view = alice.host.view(&group).expect("the circle is read");
        assert!(!view.removal_unsent);
        assert!(view.stored_input, "the peer's commit was let in early");
        assert_eq!(
            relay.published().len(),
            sent_before + 1,
            "only Bob's commit"
        );
    }

    /// The system's time, moved ahead by what a test adds to it.
    #[derive(Default)]
    pub struct WallAhead(AtomicU64);

    impl WallAhead {
        /// Past every relay's retry wait.
        pub fn pass(&self) {
            self.0.fetch_add(60_000, Ordering::AcqRel);
        }
    }

    impl WallClock for WallAhead {
        fn now(&self) -> Timestamp {
            Timestamp(SystemWallClock.now().0 + self.0.load(Ordering::Acquire) / 1_000)
        }

        fn now_ms(&self) -> u64 {
            SystemWallClock.now_ms() + self.0.load(Ordering::Acquire)
        }
    }

    /// A session's clocks, which a test moves instead of sleeping.
    #[derive(Clone)]
    pub struct Moved {
        wall: Arc<WallAhead>,
        convergence: Arc<cgka_engine::ManualConvergenceClock>,
    }

    impl Moved {
        pub fn new() -> Self {
            Self {
                wall: Arc::default(),
                convergence: still_convergence(),
            }
        }

        pub fn clocks(&self) -> Clocks {
            Clocks {
                wall: self.wall.clone(),
                convergence: Some(self.convergence.clone()),
                ..Clocks::default()
            }
        }

        /// Past MDK's convergence window and every relay's retry wait.
        pub fn pass(&self) {
            self.convergence.advance_ms(10_000);
            self.wall.pass();
        }
    }

    /// How many messages `effects` handed over.
    fn messages_in(effects: &AccountDeviceEffects) -> usize {
        effects
            .events
            .iter()
            .filter(|event| {
                matches!(
                    event,
                    cgka_traits::engine::GroupEvent::MessageReceived { .. }
                )
            })
            .count()
    }

    /// `party` takes in `events` of the circle; how many messages it read.
    pub async fn takes_in(
        party: &Party,
        group: &GroupId,
        events: &[nostr::prelude::Event],
    ) -> usize {
        let mut read = 0;
        for event in events {
            let mut rx = party
                .host
                .receive(DriveMode::FinishOnly)
                .await
                .expect("a hold");
            if let Ok(taken) = rx
                .ingest_delivery(&group_message_for(party, event), Some(group))
                .await
            {
                read += messages_in(&taken.effects);
            }
        }
        read
    }

    /// Alice seals one location for the circle in a hold that may send it.
    async fn a_location(
        alice: &Party,
        relay: &ScriptedRelay,
        group: &GroupId,
    ) -> nostr::prelude::Event {
        let before = relay.published().len();
        let mut rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
        let sent = send_location(&mut rx, &alice.host, CIRCLE, group, a_fix(alice)).await;
        assert!(matches!(sent, Ok(Ok(_))), "the location is sealed");
        drop(rx);
        let published = relay.published();
        assert_eq!(published.len(), before + 1);
        published[before].clone()
    }

    fn own_intents(party: &Party, group: &GroupId) -> usize {
        party
            .host
            .store()
            .list_own_commit_intents(Some(group))
            .unwrap_or_else(|_| panic!("the intents are listed"))
            .len()
    }

    /// A removal the last session was killed in, staged with no record, is
    /// asked again by the next session's first hold, through the user's own
    /// path, before anything is taken in. A hold that may not send holds it
    /// unsent and never undoes it; it is kept across a restart and asked for
    /// once; the first hold that may send makes it, and Bob reads nothing
    /// Alice seals after it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_removal_killed_before_its_record_is_asked_again_by_the_next_sessions_first_hold() {
        let moved = Moved::new();
        let (alice, bob, relay, group, sent_before) =
            a_killed_removal_reopened_with(moved.clocks(), true).await;
        assert!(
            alice
                .host
                .view(&group)
                .expect("the circle is read")
                .removal_unsent
        );
        // A hold that cannot ask for it first is refused while it is owed.
        assert!(matches!(
            alice.host.try_receive(DriveMode::FinishOnly),
            Err(Held)
        ));

        let rx = alice
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        let staged = rx
            .pending_commit(&group)
            .unwrap_or_else(|_| panic!("the pending commit is read"))
            .expect("the removal is staged again")
            .message_id;
        assert!(rx
            .unsent_removal(&group)
            .unwrap_or_else(|_| panic!("the store answers"))
            .is_none());
        drop(rx);
        assert_eq!(
            relay.published().len(),
            sent_before,
            "a hold that may not send sent it"
        );
        let record = alice
            .host
            .store()
            .outbound_fanout(&staged)
            .unwrap_or_else(|_| panic!("the record is read"))
            .expect("the removal is recorded");
        assert!(
            record.host_change_kind().is_some(),
            "not asked as the user's change"
        );
        assert!(matches!(record.mls_state(), FanoutMlsState::Pending(_)));
        assert_eq!(
            alice.host.take_asked_again().len(),
            1,
            "what it drained is lost"
        );
        assert!(alice.host.take_asked_again().is_empty());
        assert!(alice.host.try_receive(DriveMode::FinishOnly).is_ok());
        let intents = own_intents(&alice, &group);

        let alice = alice.closed().opened_with(moved.clocks());
        route(&alice, &group, &[&relay]);
        let rx = alice
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        assert_eq!(
            rx.pending_commit(&group)
                .unwrap_or_else(|_| panic!("the pending commit is read"))
                .map(|pending| pending.message_id),
            Some(staged),
            "the restart lost the removal"
        );
        drop(rx);
        assert_eq!(own_intents(&alice, &group), intents, "asked for again");
        assert!(alice.host.take_asked_again().is_empty());
        assert_eq!(relay.published().len(), sent_before);

        moved.pass();
        let mut drive = alice.host.drive().await.expect("a hold");
        assert!(matches!(
            drive.advance(&group, std::future::pending()).await,
            Ok(Ok(_))
        ));
        assert!(drive.drain().await.is_ok());
        drop(drive);
        assert_eq!(
            relay.published().len(),
            sent_before + 1,
            "the removal is not sent"
        );
        let view = alice.host.view(&group).expect("the circle is read");
        assert!(!view.removal_unsent && view.pending_commit.is_none());
        assert_eq!(view.members.as_ref().map(Vec::len), Ok(1));

        let removal = relay.published()[sent_before].clone();
        let location = a_location(&alice, &relay, &group).await;
        assert_eq!(takes_in(&bob, &group, &[removal, location]).await, 0);
    }

    /// A removal owed by a circle that has no route yet is not asked for: a
    /// commit staged with nowhere to go is undone at once, the member back.
    /// It is asked for by the first hold once the circle is routed.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_removal_is_asked_again_only_once_its_circle_has_a_route() {
        let (alice, _bob, relay, group, sent_before) =
            a_killed_removal_reopened_with(Clocks::default(), false).await;
        let intents = own_intents(&alice, &group);
        let mut drive = alice.host.drive().await.expect("a hold");
        assert!(drive.drain().await.is_ok());
        drop(drive);
        assert_eq!(own_intents(&alice, &group), intents, "asked with no route");
        let view = alice.host.view(&group).expect("the circle is read");
        assert!(view.removal_unsent, "the removal was lost");
        assert_eq!(view.members.as_ref().map(Vec::len), Ok(1));

        route(&alice, &group, &[&relay]);
        let rx = alice
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        assert!(rx
            .pending_commit(&group)
            .unwrap_or_else(|_| panic!("the pending commit is read"))
            .is_some());
        drop(rx);
        assert_eq!(relay.published().len(), sent_before);
    }

    /// Alice, Bob and Carol's circle, Alice's removal of Bob killed after its
    /// staging and before its record, every session on clocks the test moves.
    struct Race {
        alice: Party,
        bob: Party,
        carol: Party,
        relay: ScriptedRelay,
        group: GroupId,
        clocks: [Moved; 3],
        /// How many of the relay's events each of the three has taken in.
        seen: [usize; 3],
    }

    impl Race {
        async fn killed(routed: bool) -> Self {
            let kill = Arc::new(KillAfterIntent::default());
            let mut race = Self::joined(Party::open_on(kill.clone()), Moved::new()).await;
            kill_in(&race.alice, &kill, remove(&race.group, &race.bob)).await;
            let alice = std::mem::replace(&mut race.alice, Party::open());
            race.alice = alice.closed().opened_with(race.clocks[0].clocks());
            if routed {
                route(&race.alice, &race.group, &[&race.relay]);
            } else {
                unroute(&race.alice, &race.group);
            }
            race.seen = [race.relay.published().len(); 3];
            race
        }

        /// The circle `alice` founded on `moved`'s clocks, Bob and Carol
        /// joined and nothing sent since.
        async fn joined(alice: Party, moved: Moved) -> Self {
            let clocks = [moved, Moved::new(), Moved::new()];
            let bob = Party::open_with(clocks[1].clocks());
            let carol = Party::open_with(clocks[2].clocks());
            let (relay, bobs, carols) = (
                ScriptedRelay::start(),
                ScriptedRelay::start(),
                ScriptedRelay::start(),
            );
            let invited = vec![
                bob.key_package(&bobs).await,
                carol.key_package(&carols).await,
            ];
            alice
                .host
                .routing()
                .set_inbox(bob.id(), endpoints(&[&bobs]));
            alice
                .host
                .routing()
                .set_inbox(carol.id(), endpoints(&[&carols]));
            let group = found(&alice, &[&relay], invited).await;
            for (party, inbox) in [(&bob, &bobs), (&carol, &carols)] {
                let mut rx = party
                    .host
                    .receive(DriveMode::FinishOnly)
                    .await
                    .expect("a hold");
                assert!(rx
                    .ingest_delivery(&welcome_for(party, &inbox.published()[0]), None)
                    .await
                    .is_ok());
                drop(rx);
                route(party, &group, &[&relay]);
            }
            let seen = [relay.published().len(); 3];
            Self {
                alice,
                bob,
                carol,
                relay,
                group,
                clocks,
                seen,
            }
        }

        fn parties(&self) -> [&Party; 3] {
            [&self.alice, &self.bob, &self.carol]
        }

        /// `which`'s self-update, taken in by Alice.
        async fn commits(&mut self, which: usize) -> nostr::prelude::Event {
            let commit = a_peer_commit(self.parties()[which], &self.relay, &self.group).await;
            self.seen[which] += 1;
            assert_eq!(
                takes_in(&self.alice, &self.group, std::slice::from_ref(&commit)).await,
                0
            );
            self.seen[0] += 1;
            commit
        }

        /// `which` drives in full, its clocks past MDK's windows, until MDK
        /// owes it no advance and none of its changes is queued: MDK ends an
        /// advance at a slice of its own system clock, done or not. How many
        /// messages it read.
        async fn drives(&self, which: usize) -> usize {
            let (party, group) = (self.parties()[which], &self.group);
            let mut read = 0;
            for _ in 0..crate::relay::retick::MAX_CONVERGENCE_RETICKS {
                self.clocks[which].pass();
                let mut drive = party.host.drive().await.expect("a hold");
                if let Ok(Ok(effects)) = drive.advance(group, std::future::pending()).await {
                    read += messages_in(&effects);
                }
                if let Ok(effects) = drive.drain().await {
                    read += messages_in(&effects);
                }
                let owed = super::super::receive::still_owes_advance(&mut drive, group);
                drop(drive);
                // A guard on the stalled path: an advance that completes takes
                // Bob off the roster. That nothing is sealed while his removal
                // is queued is proved by
                // `a_queued_invite_and_a_queued_removal_keep_all_they_owe_in_a_hold_that_may_not_send`.
                if which == 0 && lists(party, group, &self.bob) {
                    let sent = self.relay.published().len();
                    let mut rx = party.host.receive(DriveMode::Full).await.expect("a hold");
                    let _ = send_location(&mut rx, &party.host, CIRCLE, group, a_fix(party)).await;
                    drop(rx);
                    assert!(
                        self.relay.published().len() == sent,
                        "sealed with Bob on the roster"
                    );
                }
                let queue = party.host.store().list_queued_outbound_intents(group);
                if !owed && queue.is_ok_and(|queue| queue.is_empty()) {
                    return read;
                }
            }
            panic!("premise: the runtime owes the circle no advance");
        }

        /// Every party takes in what it has not and drives; again and again,
        /// until the race is over. How many messages Bob read meanwhile.
        async fn settle(&mut self) -> usize {
            let mut bob_read = 0;
            for _ in 0..4 {
                for which in 0..3 {
                    let events = self.relay.published()[self.seen[which]..].to_vec();
                    self.seen[which] += events.len();
                    let read = takes_in(self.parties()[which], &self.group, &events).await;
                    if which == 1 {
                        bob_read += read;
                    }
                }
                for which in 0..3 {
                    let read = self.drives(which).await;
                    if which == 1 {
                        bob_read += read;
                    }
                }
            }
            bob_read
        }

        fn roster(&self, which: usize) -> Vec<String> {
            self.parties()[which]
                .host
                .view(&self.group)
                .expect("the circle is read")
                .members
                .clone()
                .expect("the roster")
        }
    }

    /// Security Rule 13.4 and K: a peer's commit, a third member's included,
    /// inside MDK's convergence window or past it, and across a restart,
    /// never brings back a member whose removal the last session was killed
    /// in before its record. The removal is asked again before anything is
    /// taken in, or queued behind what was; Bob reads nothing Alice seals,
    /// and Carol does.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_peer_commit_never_brings_back_a_member_whose_removal_was_killed_unsent() {
        for (case, queued, past_window, restart) in [
            ("inside the window", false, false, false),
            ("past the window", false, true, false),
            ("past the window, across a restart", false, true, true),
            (
                "queued behind a commit held before the route",
                true,
                true,
                false,
            ),
        ] {
            let mut race = Race::killed(!queued).await;
            if queued {
                let bobs = race.commits(1).await;
                // Carol, online, builds on Bob's commit: two members' commits
                // on one epoch, neither an admin's, are MDK's own race.
                assert_eq!(takes_in(&race.carol, &race.group, &[bobs]).await, 0);
                race.seen[2] += 1;
                race.drives(2).await;
                assert!(
                    epoch_and_roster(&race.carol, &race.group)
                        == epoch_and_roster(&race.bob, &race.group),
                    "premise: Carol builds on Bob's commit"
                );
                route(&race.alice, &race.group, &[&race.relay]);
            }
            // The session's first hold once the circle is routed.
            drop(
                race.alice
                    .host
                    .receive(DriveMode::FinishOnly)
                    .await
                    .expect("a hold"),
            );
            let asked = (
                race.alice
                    .host
                    .store()
                    .list_queued_outbound_intents(&race.group)
                    .is_ok_and(|intents| {
                        intents
                            .iter()
                            .any(|queued| asks_again(&queued.intent, &[race.bob.id()]))
                    }),
                race.alice
                    .host
                    .view(&race.group)
                    .expect("the circle is read")
                    .pending_commit
                    .is_some(),
            );
            assert_eq!(asked, (queued, !queued), "{case}: not asked again");
            if !queued {
                race.commits(1).await;
            }
            if past_window {
                race.clocks[0].pass();
            }
            race.commits(2).await;
            if restart {
                let alice = std::mem::replace(&mut race.alice, Party::open());
                race.alice = alice.closed().opened_with(race.clocks[0].clocks());
                route(&race.alice, &race.group, &[&race.relay]);
            }
            assert_eq!(race.settle().await, 0, "{case}: Bob read a message");

            let bob = race.bob.hex();
            for which in [0, 2] {
                assert!(!race.roster(which).contains(&bob), "{case}: Bob is back");
            }
            let view = race
                .alice
                .host
                .view(&race.group)
                .expect("the circle is read");
            assert!(
                !view.removal_unsent && view.pending_commit.is_none(),
                "{case}"
            );
            let location = a_location(&race.alice, &race.relay, &race.group).await;
            assert_eq!(
                takes_in(&race.bob, &race.group, std::slice::from_ref(&location)).await,
                0,
                "{case}: Bob read Alice's location"
            );
            assert_eq!(
                takes_in(&race.carol, &race.group, &[location]).await,
                1,
                "{case}: Carol did not"
            );
        }
    }

    /// A hold advances no circle the user left, makes no change for it and
    /// asks again no removal it owes; a circle of which the notes cannot say
    /// reads as left, and another is advanced as ever.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_hold_makes_nothing_for_a_left_circle() {
        let notes = Arc::new(UnreadTargets::default());
        let beside = Beside {
            notes: notes.clone(),
            ..Beside::default()
        };
        let alice = Party::open_beside(Clocks::default(), beside);
        let relay = ScriptedRelay::start();
        let group = found(&alice, &[&relay], vec![]).await;
        let other = found_at(&alice, [0x5e; 32], &[&relay], vec![]).await;
        let sent = relay.offers();
        let update = |group: &GroupId| SendIntent::SelfUpdate {
            group_id: group.clone(),
        };

        notes.left.lock().expect("the list").push(group.clone());
        let mut drive = alice.host.drive().await.expect("a hold");
        assert!(drive
            .driven_group_ids()
            .is_some_and(|driven| driven == [other.clone()]));
        assert_eq!(
            drive.advance(&group, std::future::pending()).await.err(),
            Some(NotMade::Left)
        );
        assert_eq!(drive.send(update(&group)).await.err(), Some(NotMade::Left));
        assert_eq!(
            drive.send_host_change(update(&group)).await.err(),
            Some(NotMade::Left)
        );
        assert!(drive
            .advance(&other, std::future::pending())
            .await
            .is_ok_and(|advanced| advanced.is_ok()));
        let epoch = drive.group_record(&group).expect("the circle").epoch;
        alice
            .host
            .store()
            .put_own_commit_intent(&OwnCommitIntent {
                commit_id: MessageId::new(unique_id().to_vec()),
                group_id: group.clone(),
                source_epoch: epoch,
                intent: SendIntent::RemoveMembers {
                    group_id: group.clone(),
                    members: vec![MemberId::new(unique_id().to_vec())],
                },
                baseline: OwnCommitBaseline::None,
                reinvite: None,
                reissue_attempts: 0,
                created_at_ms: 0,
            })
            .expect("the intent is written");
        assert!(
            matches!(drive.unsent_removal(&group), Ok(Some(_))),
            "premise: it owes a removal"
        );
        let asks = |drive: &Drive<'_>| {
            drive
                .removals_to_ask()
                .map(|(asks, later)| (asks.len(), later))
                .ok()
        };
        assert_eq!(asks(&drive), Some((0, false)));
        notes.left.lock().expect("the list").clear();
        assert_eq!(asks(&drive), Some((1, false)), "premise: one is asked");

        notes.unread.store(true, Ordering::Release);
        assert!(drive.driven_group_ids().is_none());
        assert_eq!(asks(&drive), Some((0, true)), "a removal was given up");
        assert_eq!(
            drive.advance(&other, std::future::pending()).await.err(),
            Some(NotMade::Left)
        );
        drop(drive);
        assert_eq!(relay.offers(), sent, "something was sent");
    }

    /// A removal a relay took and this device applied, which branch
    /// selection then withdraws, holds the circle while its member is listed
    /// (decisions 233, 238), whether MDK queues it again or drops it, until
    /// the user keeps the member or removes them again.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_made_removal_a_longer_branch_withdraws_holds_until_the_user_answers() {
        use cgka_engine::message_processor::MAX_QUEUED_OUTBOUND_INTENTS_PER_GROUP as ROOM;
        use cgka_traits::engine::SupersededIntentOutcome::{Abandoned, Reissued};
        for (outcome, keeps) in [(Reissued, true), (Reissued, false), (Abandoned, true)] {
            let moved = Moved::new();
            let race = Race::joined(Party::open_with(moved.clocks()), moved.clone()).await;
            let (alice, bob, group) = (&race.alice, &race.bob, &race.group);
            let mut drive = alice.host.drive().await.expect("a hold");
            let made = change(&mut drive, &alice.host, remove(group, bob)).await;
            assert!(matches!(made, Ok((Made::Confirmed, ..))), "premise: made");
            drop(drive);
            assert!(!lists(alice, group, bob), "premise: applied");

            // Carol and Bob, who have not read it, build two commits on the
            // epoch it left.
            let carols = a_peer_commit(&race.carol, &race.relay, group).await;
            assert_eq!(takes_in(bob, group, std::slice::from_ref(&carols)).await, 0);
            settled(bob, &race.clocks[1], group).await;
            let bobs = a_peer_commit(bob, &race.relay, group).await;

            if outcome == Abandoned {
                // MDK drops a withdrawn change its queue has no room for.
                for id in 0..ROOM {
                    alice
                        .host
                        .store()
                        .put_queued_outbound_intent(&cgka_traits::storage::QueuedOutboundIntent {
                            id: MessageId::new(id.to_be_bytes().repeat(4)),
                            group_id: group.clone(),
                            intent: rename(group),
                            created_at_ms: 1,
                            reissue_attempts: 0,
                        })
                        .unwrap_or_else(|_| panic!("queued"));
                }
            }
            let mut outcomes = Vec::new();
            for commit in [carols, bobs] {
                let mut rx = alice
                    .host
                    .receive(DriveMode::FinishOnly)
                    .await
                    .expect("a hold");
                let taken = rx
                    .ingest_delivery(&group_message_for(alice, &commit), Some(group))
                    .await
                    .unwrap_or_else(|_| panic!("the commit is taken in"));
                fold_effects(&rx, &alice.host, &taken.effects);
                outcomes.extend(taken.effects.superseded_intents);
                drop(rx);
            }
            let effects = settled(alice, &moved, group).await;
            outcomes.extend(effects.superseded_intents);
            assert!(
                outcomes.iter().map(|report| report.outcome).eq([outcome]),
                "premise: withdrawn"
            );
            assert!(lists(alice, group, bob), "premise: Bob is listed again");

            let mut drive = alice.host.drive().await.expect("a hold");
            let sent = send_location(&mut drive, &alice.host, CIRCLE, group, a_fix(alice)).await;
            assert!(
                matches!(sent, Err(LocationHeld::RemovalUnmade)),
                "{outcome:?}: sealed"
            );
            assert_eq!(
                alice.host.notes().removal_targets(group),
                Some(vec![bob.id()]),
                "not held"
            );
            let notice = change_notice(&alice.host, group);
            assert!(notice.notes.contains(&ChangeNote::QueuedRemovalDropped));
            if keeps {
                let answered =
                    super::super::changes::acknowledge_change_notice(&mut drive, group, &notice)
                        .await;
                assert_eq!(answered.ok(), Some(true));
            } else {
                let made = change(&mut drive, &alice.host, remove(group, bob)).await;
                assert!(matches!(made, Ok((Made::Confirmed, ..))), "not made again");
                assert!(!rx_lists(&drive, group, bob), "Bob is still listed");
            }
            let sent = send_location(&mut drive, &alice.host, CIRCLE, group, a_fix(alice)).await;
            assert!(sent.is_ok(), "still held");
            drop(drive);
        }
    }

    fn rx_lists(rx: &Receive<'_>, group: &GroupId, member: &Party) -> bool {
        rx.members(group)
            .unwrap_or_else(|_| panic!("the roster is read"))
            .iter()
            .any(|listed| listed.id == member.id())
    }

    /// A location is sealed through the receive hold, never sent as an intent.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_drive_sends_no_location() {
        let alice = Party::open();
        let relay = ScriptedRelay::start();
        let group = found(&alice, &[&relay], vec![]).await;
        let sent_before = relay.published().len();
        let mut drive = alice.host.drive().await.expect("a hold");
        let location = || SendIntent::AppMessage {
            group_id: group.clone(),
            payload: a_fix(&alice),
            expected_epoch: None,
            only_to_members: None,
        };
        assert_eq!(drive.send(location()).await.err(), Some(NotMade::Location));
        assert_eq!(
            drive.send_host_change(location()).await.err(),
            Some(NotMade::Location)
        );
        drop(drive);
        assert_eq!(relay.published().len(), sent_before);
    }

    /// A circle's record the store cannot read holds the circle as if it
    /// owed a removal, and intents the store cannot list hold every circle
    /// from maintenance, until the store answers.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_circle_record_the_store_cannot_read_holds_the_circle() {
        let alice = Party::open();
        let relay = ScriptedRelay::start();
        let group = found(&alice, &[&relay], vec![]).await;
        let key = StorageConfig::test_sqlcipher_key().expect("the test key");
        let db = alice.db_path();

        set_table_read_fault_for_test(&db, &key, "cgka_groups", true).expect("the fault is set");
        let mut rx = alice
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        assert_eq!(rx.sealing(&group).err(), Some(SealHeld::RemovalUnsent));
        assert_eq!(
            rx.advance(&group, std::future::pending()).await.err(),
            Some(NotMade::RemovalUnsent)
        );
        assert!(rx.unsent_removal(&group).is_err());
        drop(rx);

        set_table_read_fault_for_test(&db, &key, "cgka_groups", false)
            .expect("the fault is cleared");

        // Intents that cannot be listed hold every circle from maintenance.
        set_table_read_fault_for_test(&db, &key, "cgka_own_commit_intents", true)
            .expect("the fault is set");
        let drive = alice.host.drive().await.expect("a hold");
        assert!(drive.holding(&[]).contains(&group));
        drop(drive);
        set_table_read_fault_for_test(&db, &key, "cgka_own_commit_intents", false)
            .expect("the fault is cleared");
        let drive = alice.host.drive().await.expect("a hold");
        assert!(drive.holding(&[]).is_empty());
        drop(drive);
        let mut rx = alice
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        assert!(rx.sealing(&group).is_ok());
        rx.settled();
        drop(rx);
    }

    /// A change killed after its staging and before its record is told as
    /// undone at every open, not only at the first after an upgrade.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_change_killed_before_its_record_is_told_undone_at_the_next_open() {
        let clock = Arc::new(KillAfterIntent::default());
        let notes = Arc::new(InMemoryCommitNotes::default());
        let marker = Arc::new(AtomicBool::new(false));
        let opening = |dir: &tempfile::TempDir, keys: &Keys, wall: Arc<dyn WallClock>| {
            SessionHost::open_for_test(TestOpening {
                db_path: StorageConfig::new(dir.path()).database_path(),
                key: StorageConfig::test_sqlcipher_key().expect("the test key"),
                keys,
                client: client(),
                latch: Arc::default(),
                notes: notes.clone(),
                marker: marker.clone(),
                entropy: Arc::new(marmot_session::OsEntropy),
                options: Clocks {
                    wall,
                    ..Clocks::default()
                },
            })
            .expect("the session opens")
        };
        let (dir, keys) = (
            tempfile::TempDir::new().expect("a directory"),
            Keys::generate(),
        );
        let alice = Party {
            host: Arc::new(opening(&dir, &keys, clock.clone())),
            keys,
            latch: Arc::default(),
            dir,
        };
        let relay = ScriptedRelay::start();
        let group = found(&alice, &[&relay], vec![]).await;
        assert!(
            marker.load(Ordering::Acquire),
            "the first open was not the upgrade"
        );

        kill_in(&alice, &clock, rename(&group)).await;
        let ClosedParty { keys, dir, .. } = alice.closed();
        assert_eq!(notes.stands(&group, ChangeNote::ChangeUndone), Some(false));
        let _alice = opening(&dir, &keys, Arc::new(SystemWallClock));
        assert_eq!(notes.stands(&group, ChangeNote::ChangeUndone), Some(true));
    }

    /// A read the store refuses fails closed: an own-commit intent that
    /// cannot be listed reads as an unsent removal, and stored input that
    /// cannot be read reads as held; either holds the circle's seal, and
    /// both are released once the store answers.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_read_the_store_refuses_holds_the_circles_seal_until_it_answers() {
        let alice = Party::open();
        let relay = ScriptedRelay::start();
        let group = found(&alice, &[&relay], vec![]).await;
        let key = StorageConfig::test_sqlcipher_key().expect("the test key");
        let db = alice.db_path();

        for (table, held) in [
            ("cgka_own_commit_intents", SealHeld::RemovalUnsent),
            ("cgka_convergence_passes", SealHeld::StoredInput),
            // Read by the pending-input check and by no other read of the
            // seal's, so that check alone holds it.
            ("cgka_disband_candidates", SealHeld::StoredInput),
        ] {
            set_table_read_fault_for_test(&db, &key, table, true).expect("the fault is set");
            let mut rx = alice
                .host
                .receive(DriveMode::FinishOnly)
                .await
                .expect("a hold");
            assert_eq!(rx.sealing(&group).err(), Some(held), "{table}");
            rx.local(Some(&group), |_| ());
            drop(rx);
            let recovery = alice
                .host
                .read_groups(|groups| groups.recovery(&group))
                .expect("the circle is held");
            match held {
                SealHeld::RemovalUnsent => {
                    assert_eq!(recovery.commit, CommitStanding::RemovalUnsent);
                }
                SealHeld::StoredInput => assert!(recovery.stored_input),
            }

            set_table_read_fault_for_test(&db, &key, table, false).expect("the fault is cleared");
            let mut rx = alice
                .host
                .receive(DriveMode::FinishOnly)
                .await
                .expect("a hold");
            assert!(rx.sealing(&group).is_ok(), "{table}");
            rx.settled();
            drop(rx);
            let recovery = alice
                .host
                .read_groups(|groups| groups.recovery(&group))
                .expect("the circle is held");
            assert_eq!(recovery.commit, CommitStanding::None, "{table}");
            assert!(!recovery.stored_input, "{table}");
        }
    }

    /// A removal intent of the circle's epoch with no fanout row is an unsent
    /// removal only while a target is off the roster: one whose targets are
    /// all still members was undone, and MDK re-issues or retires it itself.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_removal_intent_whose_targets_are_all_members_holds_nothing() {
        let alice = Party::open();
        let relay = ScriptedRelay::start();
        let group = found(&alice, &[&relay], vec![]).await;
        let plant = |members: Vec<MemberId>, source_epoch| {
            let intent = OwnCommitIntent {
                commit_id: MessageId::new(unique_id().to_vec()),
                group_id: group.clone(),
                source_epoch,
                intent: SendIntent::RemoveMembers {
                    group_id: group.clone(),
                    members,
                },
                baseline: OwnCommitBaseline::None,
                reinvite: None,
                reissue_attempts: 0,
                created_at_ms: 0,
            };
            alice
                .host
                .store()
                .put_own_commit_intent(&intent)
                .expect("the intent is written");
        };

        let mut rx = alice
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        let epoch = rx.group_record(&group).expect("the circle").epoch;
        plant(vec![rx.self_id()], epoch);
        assert!(rx.sealing(&group).is_ok());
        rx.settled();
        assert!(rx
            .unsent_removal(&group)
            .unwrap_or_else(|_| panic!("the store answers"))
            .is_none());
        drop(rx);
        let view = alice.host.view(&group).expect("the circle is read");
        assert!(!view.removal_unsent);

        let gone = MemberId::new(unique_id().to_vec());
        let mut rx = alice
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        plant(vec![rx.self_id(), gone.clone()], epoch);
        assert_eq!(rx.sealing(&group).err(), Some(SealHeld::RemovalUnsent));
        assert_eq!(
            rx.unsent_removal(&group)
                .unwrap_or_else(|_| panic!("the store answers"))
                .map(|unsent| unsent.members.contains(&gone)),
            Some(true)
        );
        rx.local(Some(&group), |_| ());
        drop(rx);
        let view = alice.host.view(&group).expect("the circle is read");
        assert!(view.removal_unsent);
    }

    /// Notes kept in memory, whose removals set aside and left circles
    /// cannot be read while `unread` is set, and which keep no
    /// acknowledgement while `unwritten` is, neither keep nor bring back a
    /// removal set aside while `unkept` is, and cannot say what was asked
    /// for while `unasked` is.
    #[derive(Default)]
    pub struct UnreadTargets {
        notes: InMemoryCommitNotes,
        unread: AtomicBool,
        unwritten: AtomicBool,
        pub unkept: AtomicBool,
        pub unasked: AtomicBool,
        left: std::sync::Mutex<Vec<GroupId>>,
    }

    impl CommitNotes for UnreadTargets {
        fn left_groups(&self) -> Option<Vec<GroupId>> {
            (!self.unread.load(Ordering::Acquire)).then(|| {
                let left = self.left.lock();
                left.unwrap_or_else(PoisonError::into_inner).clone()
            })
        }

        fn set_removes_nobody(&self, group: &GroupId, known: bool) -> bool {
            self.notes.set_removes_nobody(group, known)
        }

        fn removes_nobody(&self, group: &GroupId) -> bool {
            self.notes.removes_nobody(group)
        }

        fn note(&self, group: &GroupId, note: ChangeNote) -> bool {
            self.notes.note(group, note)
        }

        fn note_all(&self, groups: &[&GroupId], note: ChangeNote) -> bool {
            self.notes.note_all(groups, note)
        }

        fn peek(&self, group: &GroupId) -> Vec<ChangeNote> {
            self.notes.peek(group)
        }

        fn notice(&self, group: &GroupId) -> ChangeNotice {
            self.notes.notice(group)
        }

        fn acknowledge(&self, group: &GroupId, notice: &ChangeNotice) -> bool {
            !self.unwritten.load(Ordering::Acquire) && self.notes.acknowledge(group, notice)
        }

        fn stands(&self, group: &GroupId, note: ChangeNote) -> Option<bool> {
            self.notes.stands(group, note)
        }

        fn clear(&self, group: &GroupId, note: ChangeNote) {
            self.notes.clear(group, note);
        }

        fn keep_removal_targets(
            &self,
            group: &GroupId,
            targets: &[MemberId],
            set_aside_epoch: u64,
            asks: u32,
        ) -> bool {
            !self.unkept.load(Ordering::Acquire)
                && self
                    .notes
                    .keep_removal_targets(group, targets, set_aside_epoch, asks)
        }

        fn removal_targets(&self, group: &GroupId) -> Option<Vec<MemberId>> {
            if self.unread.load(Ordering::Acquire) {
                return None;
            }
            self.notes.removal_targets(group)
        }

        fn kept_removals(&self, group: &GroupId) -> Option<Vec<KeptTarget>> {
            if self.unread.load(Ordering::Acquire) {
                return None;
            }
            self.notes.kept_removals(group)
        }

        fn take_out_removal_targets(
            &self,
            group: &GroupId,
            members: &[MemberId],
            epoch: u64,
            by: Option<&MessageId>,
        ) -> bool {
            self.notes
                .take_out_removal_targets(group, members, epoch, by)
        }

        fn bring_back_removal_targets(
            &self,
            group: &GroupId,
            by: &MessageId,
            unkeyed_asks: u32,
        ) -> BroughtBack {
            if self.unkept.load(Ordering::Acquire) {
                return BroughtBack::Unwritten;
            }
            self.notes
                .bring_back_removal_targets(group, by, unkeyed_asks)
        }

        fn spend_removal_asks(&self, group: &GroupId, asks: u32) -> bool {
            self.notes.spend_removal_asks(group, asks)
        }

        fn spend_target_asks(&self, group: &GroupId, members: &[MemberId], asks: u32) -> bool {
            self.notes.spend_target_asks(group, members, asks)
        }

        fn taken_out_by(&self, group: &GroupId, member: &MemberId) -> Option<MessageId> {
            self.notes.taken_out_by(group, member)
        }

        fn forget_gone_removal_targets(&self, group: &GroupId, before_epoch: u64) {
            self.notes.forget_gone_removal_targets(group, before_epoch);
        }

        fn count_removal_asks(
            &self,
            group: &GroupId,
            members: &[MemberId],
        ) -> Option<Vec<(MemberId, u32)>> {
            self.notes.count_removal_asks(group, members)
        }

        fn refund_removal_asks(&self, group: &GroupId, counted: &[(MemberId, u32)]) {
            self.notes.refund_removal_asks(group, counted);
        }

        fn settle_removal(&self, group: &GroupId) {
            self.notes.settle_removal(group);
        }

        fn leaving(&self, group: &GroupId) -> Option<bool> {
            self.notes.leaving(group)
        }

        fn circle_stands(&self, group: &GroupId) -> Option<bool> {
            self.notes.circle_stands(group)
        }

        fn mark_repair(&self, group: &GroupId, staging: bool) -> bool {
            self.notes.mark_repair(group, staging)
        }

        fn repair_marked(&self, group: &GroupId) -> Option<bool> {
            self.notes.repair_marked(group)
        }

        fn keep_dropped_removal(&self, group: &GroupId, commit: &MessageId) -> bool {
            self.notes.keep_dropped_removal(group, commit)
        }

        fn take_dropped_removal(&self, group: &GroupId, commit: &MessageId) -> Option<bool> {
            self.notes.take_dropped_removal(group, commit)
        }

        fn removal_dropped(&self, group: &GroupId, commit: &MessageId) -> Option<bool> {
            self.notes.removal_dropped(group, commit)
        }

        fn keep_asked_change(
            &self,
            group: &GroupId,
            asked: &MessageId,
            removes: &[MemberId],
        ) -> bool {
            self.notes.keep_asked_change(group, asked, removes)
        }

        fn asked_changes(&self, group: &GroupId) -> Option<Vec<AskedChange>> {
            if self.unasked.load(Ordering::Acquire) {
                return None;
            }
            self.notes.asked_changes(group)
        }

        fn forget_asked_change(&self, group: &GroupId, asked: &MessageId) {
            self.notes.forget_asked_change(group, asked);
        }

        fn mark_welcome_told(&self, group: &GroupId, welcome: &MessageId) -> Option<bool> {
            self.notes.mark_welcome_told(group, welcome)
        }

        fn welcome_told(&self, group: &GroupId, welcome: &MessageId) -> Option<bool> {
            self.notes.welcome_told(group, welcome)
        }
    }

    /// Whether the open left Alice's removal of Bob staged again by the
    /// session's first hold.
    async fn asked_again_by_a_hold(alice: &Party, group: &GroupId) -> bool {
        let rx = alice
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        let staged = rx
            .pending_commit(group)
            .unwrap_or_else(|_| panic!("the pending commit is read"))
            .is_some();
        drop(rx);
        staged
    }

    /// What a circle has not been told, and whom "remove again" asks for,
    /// are read while an open's unsent removal is still to be asked again,
    /// when no hold is to be had without waiting; and the read asks for
    /// nothing.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_circles_notice_is_read_while_an_opens_removal_is_still_to_be_asked_again() {
        let (closed, _bob, relay, group, _, sent_before) =
            a_killed_removal_closed(false, Clocks::default()).await;
        let alice = closed.opened();
        route(&alice, &group, &[&relay]);
        let notes = alice.host.notes();
        // Another removal, set aside unmade: it names a member still listed.
        assert!(notes.keep_removal_targets(&group, &[alice.id()], 1, 0));
        assert!(notes.note(&group, ChangeNote::QueuedRemovalDropped));
        let owed = |host: &SessionHost| host.try_receive(DriveMode::FinishOnly).is_err();
        assert!(owed(&alice.host), "premise");

        assert_eq!(
            change_notice(&alice.host, &group).notes,
            [ChangeNote::QueuedRemovalDropped]
        );
        assert!(
            unmade_removal_members(&alice.host, &group) == Some(vec![alice.id()]),
            "not the member the removal named"
        );

        assert!(owed(&alice.host), "the read took a hold");
        assert_eq!(relay.published().len(), sent_before);
    }

    /// One circle whose record cannot be read holds back no other circle's
    /// owed removal: the first hold asks for it, and a caller that must not
    /// wait is held only while it is owed.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_circle_whose_record_cannot_be_read_holds_back_no_other_circles_removal() {
        let (closed, _bob, relay, group, broken, sent_before) =
            a_killed_removal_closed(true, Clocks::default()).await;
        let broken = broken.expect("the other circle");
        let key = StorageConfig::test_sqlcipher_key().expect("the test key");
        corrupt_group_record_for_test(
            &StorageConfig::new(closed.dir.path()).database_path(),
            &key,
            &broken,
        )
        .expect("the record is overwritten");
        let alice = closed.opened();
        route(&alice, &group, &[&relay]);
        assert!(matches!(
            alice.host.try_receive(DriveMode::FinishOnly),
            Err(Held)
        ));

        assert!(
            asked_again_by_a_hold(&alice, &group).await,
            "the unreadable circle held the removal back"
        );
        assert_eq!(relay.published().len(), sent_before);
        assert!(alice.host.try_receive(DriveMode::FinishOnly).is_ok());
        let broken = alice
            .host
            .read_groups(|groups| groups.recovery(&broken))
            .expect("the circle is held");
        assert!(
            broken.unread || broken.quarantined,
            "an unreadable circle read as healthy"
        );
    }

    /// A removal the session's first hold cannot judge — who was set aside
    /// unmade, or the circle's record, cannot be read — is left owed to a
    /// later hold: neither asked for nor given up.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_removal_the_first_hold_cannot_judge_is_left_for_a_later_hold() {
        for (case, table) in [("set aside", None), ("record", Some("cgka_groups"))] {
            let (closed, _bob, relay, group, _, sent_before) =
                a_killed_removal_closed(false, Clocks::default()).await;
            let notes = Arc::new(UnreadTargets::default());
            let alice = closed.opened_beside(
                Clocks::default(),
                Beside {
                    notes: notes.clone(),
                    ..Beside::default()
                },
            );
            route(&alice, &group, &[&relay]);
            let key = StorageConfig::test_sqlcipher_key().expect("the test key");
            let unreadable = |unread: bool| {
                notes
                    .unread
                    .store(unread && table.is_none(), Ordering::Release);
                if let Some(table) = table {
                    set_table_read_fault_for_test(&alice.db_path(), &key, table, unread)
                        .expect("the fault is set");
                }
            };
            unreadable(true);
            let intents = own_intents(&alice, &group);

            drop(
                alice
                    .host
                    .receive(DriveMode::FinishOnly)
                    .await
                    .expect("a hold"),
            );
            assert_eq!(own_intents(&alice, &group), intents, "{case}: asked unread");
            unreadable(false);
            drop(
                alice
                    .host
                    .receive(DriveMode::FinishOnly)
                    .await
                    .expect("a hold"),
            );
            assert_eq!(
                own_intents(&alice, &group),
                intents + 1,
                "{case}: the removal was given up"
            );
            assert_eq!(relay.published().len(), sent_before, "{case}");
        }
    }

    /// What the open left for the circles' fold — a circle quarantined at
    /// hydration — reaches it through the first hold, whatever asking for
    /// an owed removal meets.
    #[tokio::test(flavor = "multi_thread")]
    async fn what_the_open_left_for_the_fold_reaches_it_whatever_the_ask_meets() {
        let (closed, _bob, relay, group, broken, _) =
            a_killed_removal_closed(true, Clocks::default()).await;
        let broken = broken.expect("the other circle");
        let key = StorageConfig::test_sqlcipher_key().expect("the test key");
        let db = StorageConfig::new(closed.dir.path()).database_path();
        corrupt_group_record_for_test(&db, &key, &broken).expect("the record is overwritten");
        let alice = closed.opened();
        route(&alice, &group, &[&relay]);

        set_engine_write_fault_for_test(&db, &key, EngineWrite::FanoutPut, true)
            .expect("the fault is set");
        drop(
            alice
                .host
                .receive(DriveMode::FinishOnly)
                .await
                .expect("a hold"),
        );
        set_engine_write_fault_for_test(&db, &key, EngineWrite::FanoutPut, false)
            .expect("the fault is cleared");
        let told = alice.host.take_asked_again();
        assert!(
            told.iter()
                .flat_map(|effects| effects.events.iter())
                .any(|event| matches!(
                    event,
                    cgka_traits::engine::GroupEvent::GroupHydrationQuarantined { .. }
                )),
            "the open's events were lost"
        );
    }

    /// Whether the snapshot reads the circle as owing an unsent removal.
    fn removal_unsent(party: &Party, group: &GroupId) -> bool {
        party
            .host
            .view(group)
            .expect("the circle is read")
            .removal_unsent
    }

    /// Whether `party`'s roster lists `member`.
    fn lists(party: &Party, group: &GroupId, member: &Party) -> bool {
        party
            .host
            .view(group)
            .expect("the circle is read")
            .members
            .as_ref()
            .is_ok_and(|members| members.contains(&member.hex()))
    }

    /// `party` takes in `commit` and, once it has settled, applies it.
    async fn applies(party: &Party, moved: &Moved, group: &GroupId, commit: nostr::prelude::Event) {
        assert_eq!(takes_in(party, group, &[commit]).await, 0);
        moved.pass();
        let mut drive = party.host.drive().await.expect("a hold");
        assert!(matches!(
            drive.advance(group, std::future::pending()).await,
            Ok(Ok(_))
        ));
        assert!(drive.drain().await.is_ok());
        drop(drive);
    }

    /// A location `from` seals reaches `to`.
    async fn delivers(from: &Party, to: &Party, relay: &ScriptedRelay, group: &GroupId) {
        let location = a_location(from, relay, group).await;
        assert_eq!(takes_in(to, group, &[location]).await, 1);
    }

    /// Whether the circle is stable with nothing of a commit of this
    /// device's left behind: no intent, no record of a change not
    /// delivered, no self-update.
    async fn nothing_left(party: &Party, group: &GroupId) -> bool {
        let rt = party.host.reading().await.expect("a runtime");
        let store = party.host.store();
        rt.epoch_state(group).is_some_and(|state| state.is_stable())
            && own_intents(party, group) == 0
            && rt
                .group_changes_not_delivered(group)
                .is_ok_and(|changes| changes.is_empty())
            && store
                .list_group_evolutions_for_group(group)
                .is_ok_and(|evolutions| evolutions.is_empty())
    }

    /// A removal set aside unmade and told to the user (K3.3), once the user
    /// acknowledges it, is never made. In the same hold, with nothing sent,
    /// the circle seals for everyone on its roster and the roster lists the
    /// member again, at the same epoch; no later hold or open asks for it,
    /// and later commits, the member's and Alice's, keep the member. An
    /// acknowledgement the store cannot carry out, or that a later write
    /// superseded, acknowledges nothing and leaves the circle held.
    #[tokio::test(flavor = "multi_thread")]
    #[expect(
        clippy::too_many_lines,
        reason = "one dismissal, followed through a restart and two later commits"
    )]
    async fn an_acknowledged_removal_set_aside_is_never_made_and_the_circle_seals_again() {
        let (moved, bob_moved) = (Moved::new(), Moved::new());
        let targets = Arc::new(UnreadTargets::default());
        let beside = Beside {
            notes: targets.clone(),
            ..Beside::default()
        };
        let (closed, bob, relay, group, _, sent_before) =
            a_killed_removal_closed(false, bob_moved.clocks()).await;
        let alice = closed.opened_beside(moved.clocks(), beside.clone());
        route(&alice, &group, &[&relay]);
        let notes = alice.host.notes();
        assert!(notes.keep_removal_targets(&group, &[bob.id()], 1, 0));
        assert!(notes.note(&group, ChangeNote::QueuedRemovalDropped));
        let key = StorageConfig::test_sqlcipher_key().expect("the test key");
        let db = alice.db_path();
        let (epoch, _) = epoch_and_roster(&alice, &group);

        let mut rx = alice
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        assert!(rx
            .pending_commit(&group)
            .unwrap_or_else(|_| panic!("the pending commit is read"))
            .is_none());
        assert_eq!(rx.sealing(&group).err(), Some(SealHeld::RemovalUnsent));
        let notice = notes.notice(&group);
        assert!(notice.notes.contains(&ChangeNote::QueuedRemovalDropped));

        // Who was set aside cannot be read, or the removal cannot be
        // retired: nothing is acknowledged.
        for unretired in [false, true] {
            targets.unread.store(!unretired, Ordering::Release);
            set_engine_write_fault_for_test(
                &db,
                &key,
                EngineWrite::OwnCommitIntentDelete,
                unretired,
            )
            .expect("the fault is set");
            assert!(rx.acknowledge_change_notice(&group, &notice).await.is_err());
            targets.unread.store(false, Ordering::Release);
            set_engine_write_fault_for_test(&db, &key, EngineWrite::OwnCommitIntentDelete, false)
                .expect("the fault is cleared");
            assert_eq!(
                notes.stands(&group, ChangeNote::QueuedRemovalDropped),
                Some(true)
            );
            assert_eq!(rx.sealing(&group).err(), Some(SealHeld::RemovalUnsent));
        }

        // A notice a later write superseded retires nothing.
        assert!(notes.note(&group, ChangeNote::ChangeUndone));
        assert!(matches!(
            rx.acknowledge_change_notice(&group, &notice).await,
            Ok(false)
        ));
        assert_eq!(rx.sealing(&group).err(), Some(SealHeld::RemovalUnsent));

        let notice = notes.notice(&group);
        assert!(matches!(
            rx.acknowledge_change_notice(&group, &notice).await,
            Ok(true)
        ));
        assert!(rx.sealing(&group).is_ok(), "the circle is still held");
        rx.settled();
        drop(rx);
        let told = alice.host.take_asked_again();
        assert!(
            matches!(
                told.as_slice(),
                [effects] if matches!(
                    effects.pending.as_slice(),
                    [PendingResolution::RolledBack { .. }]
                )
            ),
            "the abandon's effects were not kept for the fold"
        );
        assert_eq!(
            relay.published().len(),
            sent_before,
            "the acknowledgement sent an event"
        );
        assert_eq!(epoch_and_roster(&alice, &group), (epoch, Some(2)));
        assert!(lists(&alice, &group, &bob), "Bob is not on the roster");
        assert!(!removal_unsent(&alice, &group));
        assert!(nothing_left(&alice, &group).await, "a commit was left");
        delivers(&alice, &bob, &relay, &group).await;
        delivers(&bob, &alice, &relay, &group).await;
        let sent = relay.published().len();
        assert_eq!(sent, sent_before + 2);

        let alice = alice.closed().opened_beside(moved.clocks(), beside);
        route(&alice, &group, &[&relay]);
        assert!(
            !asked_again_by_a_hold(&alice, &group).await,
            "asked for again after the user acknowledged it"
        );
        assert!(alice.host.take_asked_again().is_empty());
        assert!(!removal_unsent(&alice, &group));
        assert_eq!(epoch_and_roster(&alice, &group), (epoch, Some(2)));
        assert!(lists(&alice, &group, &bob), "Bob is gone after the restart");
        assert!(targets.peek(&group).is_empty(), "the open told a change");
        assert!(nothing_left(&alice, &group).await, "a commit was kept");
        moved.pass();
        let mut drive = alice.host.drive().await.expect("a hold");
        assert!(drive.drain().await.is_ok());
        drop(drive);
        assert_eq!(relay.published().len(), sent, "the removal was made");
        delivers(&alice, &bob, &relay, &group).await;

        // The circle moves on with Bob in it: by Bob's commit, then by
        // Alice's.
        let commit = a_peer_commit(&bob, &relay, &group).await;
        applies(&alice, &moved, &group, commit).await;
        let moved_on = epoch.map(|epoch| epoch + 1);
        assert_eq!(epoch_and_roster(&alice, &group), (moved_on, Some(2)));
        let commit = a_peer_commit(&alice, &relay, &group).await;
        applies(&bob, &bob_moved, &group, commit).await;
        let moved_on = epoch.map(|epoch| epoch + 2);
        for party in [&alice, &bob] {
            assert_eq!(epoch_and_roster(party, &group), (moved_on, Some(2)));
            assert!(lists(party, &group, &bob), "Bob is gone");
        }
        let location = a_location(&alice, &relay, &group).await;
        assert_eq!(takes_in(&bob, &group, &[location]).await, 1);
    }

    /// The roster is read again only once the user's dismissal has landed:
    /// a dismissal the notes do not keep leaves the note standing and the
    /// staged removal where it was.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_dismissal_the_notes_do_not_keep_abandons_nothing() {
        let targets = Arc::new(UnreadTargets::default());
        let (closed, bob, relay, group, _, sent_before) =
            a_killed_removal_closed(false, Clocks::default()).await;
        let alice = closed.opened_beside(
            Clocks::default(),
            Beside {
                notes: targets.clone(),
                ..Beside::default()
            },
        );
        route(&alice, &group, &[&relay]);
        let notes = alice.host.notes();
        assert!(notes.keep_removal_targets(&group, &[bob.id()], 1, 0));
        assert!(notes.note(&group, ChangeNote::QueuedRemovalDropped));
        let before = epoch_and_roster(&alice, &group);

        let mut rx = alice
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        let notice = notes.notice(&group);
        targets.unwritten.store(true, Ordering::Release);
        assert!(matches!(
            rx.acknowledge_change_notice(&group, &notice).await,
            Ok(false)
        ));
        drop(rx);
        assert_eq!(
            notes.stands(&group, ChangeNote::QueuedRemovalDropped),
            Some(true)
        );
        assert_eq!(
            epoch_and_roster(&alice, &group),
            before,
            "abandoned on a dismissal that did not land"
        );
        assert!(!lists(&alice, &group, &bob));
        assert_eq!(relay.published().len(), sent_before);
    }

    /// Whether a self-update of Alice's waits in MDK's queue.
    fn queued_self_update(alice: &Party, group: &GroupId) -> bool {
        alice
            .host
            .store()
            .list_queued_outbound_intents(group)
            .unwrap_or_else(|_| panic!("the queue is read"))
            .iter()
            .any(|queued| matches!(queued.intent, SendIntent::SelfUpdate { .. }))
    }

    /// A dismissal while the circle holds input not yet taken in: MDK
    /// queues the self-update that would abandon the staged removal, and it
    /// is retired at once, so no hold makes it. Once the input is taken in,
    /// the circle moves on with Bob in it and Alice has sent nothing.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_dismissal_while_input_waits_leaves_no_commit_queued() {
        let moved = Moved::new();
        let (closed, bob, relay, group, _, _) =
            a_killed_removal_closed(false, Clocks::default()).await;
        let alice = closed.opened_with(moved.clocks());
        route(&alice, &group, &[&relay]);
        let notes = alice.host.notes();
        assert!(notes.keep_removal_targets(&group, &[bob.id()], 1, 0));
        assert!(notes.note(&group, ChangeNote::QueuedRemovalDropped));
        let before = epoch_and_roster(&alice, &group);
        let commit = a_peer_commit(&bob, &relay, &group).await;
        assert_eq!(takes_in(&alice, &group, &[commit]).await, 0);
        let sent = relay.published().len();

        let mut rx = alice
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        let notice = notes.notice(&group);
        assert!(matches!(
            rx.acknowledge_change_notice(&group, &notice).await,
            Ok(true)
        ));
        drop(rx);
        assert_eq!(
            epoch_and_roster(&alice, &group),
            before,
            "the self-update was not queued"
        );
        assert!(
            !queued_self_update(&alice, &group),
            "a self-update was left queued"
        );

        moved.pass();
        let mut drive = alice.host.drive().await.expect("a hold");
        assert!(matches!(
            drive.advance(&group, std::future::pending()).await,
            Ok(Ok(_))
        ));
        assert!(drive.drain().await.is_ok());
        drop(drive);
        assert_eq!(relay.published().len(), sent, "Alice made a commit");
        assert_eq!(
            epoch_and_roster(&alice, &group),
            (before.0.map(|epoch| epoch + 1), Some(2))
        );
        assert!(lists(&alice, &group, &bob), "Bob is gone");
    }

    /// A dismissal whose abandon fails still stands: the note is gone and
    /// the circle seals. The roster stays as the removal left it, at the
    /// same epoch, and no later hold tries again, until the epoch moves.
    /// What the runtime held for the fold before the dismissal — a circle
    /// quarantined at the open — reaches it all the same.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_dismissal_whose_abandon_fails_stands_until_the_epoch_moves() {
        let moved = Moved::new();
        let (closed, bob, relay, group, broken, sent_before) =
            a_killed_removal_closed(true, Clocks::default()).await;
        let broken = broken.expect("the other circle");
        let key = StorageConfig::test_sqlcipher_key().expect("the test key");
        corrupt_group_record_for_test(
            &StorageConfig::new(closed.dir.path()).database_path(),
            &key,
            &broken,
        )
        .expect("the record is overwritten");
        let alice = closed.opened_with(moved.clocks());
        route(&alice, &group, &[&relay]);
        let notes = alice.host.notes();
        assert!(notes.keep_removal_targets(&group, &[bob.id()], 1, 0));
        assert!(notes.note(&group, ChangeNote::QueuedRemovalDropped));
        let db = alice.db_path();
        let before = epoch_and_roster(&alice, &group);

        let mut rx = alice
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        let notice = notes.notice(&group);
        set_table_read_fault_for_test(&db, &key, "cgka_group_evolutions", true)
            .expect("the fault is set");
        let acknowledged = rx.acknowledge_change_notice(&group, &notice).await;
        set_table_read_fault_for_test(&db, &key, "cgka_group_evolutions", false)
            .expect("the fault is cleared");
        assert!(matches!(acknowledged, Ok(true)));
        assert_eq!(
            notes.stands(&group, ChangeNote::QueuedRemovalDropped),
            Some(false)
        );
        assert!(rx.sealing(&group).is_ok(), "the circle is still held");
        rx.settled();
        drop(rx);
        assert!(
            alice
                .host
                .take_asked_again()
                .iter()
                .flat_map(|effects| effects.events.iter())
                .any(|event| matches!(
                    event,
                    cgka_traits::engine::GroupEvent::GroupHydrationQuarantined { .. }
                )),
            "the open's events were lost"
        );
        assert_eq!(epoch_and_roster(&alice, &group), before);

        moved.pass();
        let mut drive = alice.host.drive().await.expect("a hold");
        assert!(drive.drain().await.is_ok());
        drop(drive);
        assert_eq!(epoch_and_roster(&alice, &group), before, "tried again");
        assert_eq!(relay.published().len(), sent_before);

        let commit = a_peer_commit(&bob, &relay, &group).await;
        applies(&alice, &moved, &group, commit).await;
        assert_eq!(
            epoch_and_roster(&alice, &group),
            (before.0.map(|epoch| epoch + 1), Some(2))
        );
        assert!(lists(&alice, &group, &bob), "Bob is gone");
    }

    /// A process killed between the abandon's two calls leaves MDK's
    /// self-update staged, and the next session restores it as MDK's own
    /// commit. A hold that may not send undoes it with no frame; one that
    /// may sends it only under its record, written before any byte leaves
    /// (Security Rule 13.1). Either way it keeps Bob.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_kill_inside_the_abandon_leaves_a_self_update_that_leaves_only_under_its_record() {
        for restart in [
            Restart::MayNotSend,
            Restart::RecordUnwritten,
            Restart::MaySend,
        ] {
            let (moved, bob_moved) = (Moved::new(), Moved::new());
            let beside = Beside::default();
            let (closed, bob, relay, group, _, sent_before) =
                a_killed_removal_closed(false, bob_moved.clocks()).await;
            let alice = closed.opened_beside(moved.clocks(), beside.clone());
            route(&alice, &group, &[&relay]);
            let notes = alice.host.notes();
            assert!(notes.keep_removal_targets(&group, &[bob.id()], 1, 0));
            assert!(notes.note(&group, ChangeNote::QueuedRemovalDropped));
            let (epoch, _) = epoch_and_roster(&alice, &group);

            let mut rx = alice
                .host
                .receive(DriveMode::FinishOnly)
                .await
                .expect("a hold");
            let notice = notes.notice(&group);
            BETWEEN_PREPARE_AND_ROLLBACK.with(|hook| {
                *hook.borrow_mut() = Some(Box::new(|| panic!("the process is killed")));
            });
            let killed = AssertUnwindSafe(rx.acknowledge_change_notice(&group, &notice))
                .catch_unwind()
                .await;
            assert!(killed.is_err(), "the abandon did not stage a self-update");
            drop(rx);
            assert_eq!(relay.published().len(), sent_before);

            let alice = alice.closed().opened_beside(moved.clocks(), beside);
            route(&alice, &group, &[&relay]);
            assert!(
                !lists(&alice, &group, &bob),
                "{restart:?}: nothing was staged"
            );
            let key = StorageConfig::test_sqlcipher_key().expect("the test key");
            let db = alice.db_path();
            match restart {
                Restart::MayNotSend => {
                    let mut rx = alice
                        .host
                        .receive(DriveMode::FinishOnly)
                        .await
                        .expect("a hold");
                    assert!(rx.drain_events().await.is_ok());
                    drop(rx);
                }
                Restart::RecordUnwritten => {
                    set_engine_write_fault_for_test(&db, &key, EngineWrite::FanoutPut, true)
                        .expect("the fault is set");
                    moved.pass();
                    let mut drive = alice.host.drive().await.expect("a hold");
                    assert!(drive.drain().await.is_err());
                    drop(drive);
                    set_engine_write_fault_for_test(&db, &key, EngineWrite::FanoutPut, false)
                        .expect("the fault is cleared");
                }
                Restart::MaySend => {
                    moved.pass();
                    let mut drive = alice.host.drive().await.expect("a hold");
                    assert!(drive.drain().await.is_ok());
                    drop(drive);
                }
            }
            let published = relay.published();
            if restart == Restart::MaySend {
                assert_eq!(published.len(), sent_before + 1);
                applies(&bob, &bob_moved, &group, published[sent_before].clone()).await;
                let moved_on = epoch.map(|epoch| epoch + 1);
                for party in [&alice, &bob] {
                    assert_eq!(epoch_and_roster(party, &group), (moved_on, Some(2)));
                    assert!(lists(party, &group, &bob), "Bob is gone");
                }
            } else {
                assert_eq!(published.len(), sent_before, "{restart:?}: sent");
                assert_eq!(epoch_and_roster(&alice, &group), (epoch, Some(2)));
                assert!(lists(&alice, &group, &bob), "{restart:?}: Bob is gone");
                assert!(nothing_left(&alice, &group).await, "{restart:?}");
            }
            delivers(&alice, &bob, &relay, &group).await;
        }
    }

    /// The session after a kill inside an abandon.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Restart {
        /// Its first hold may not send.
        MayNotSend,
        /// Its first hold may send, and no record can be written.
        RecordUnwritten,
        /// Its first hold may send.
        MaySend,
    }

    /// Acknowledging a removal set aside retires no other: a removal owed
    /// and never set aside is still asked for again (Security Rule 13.4).
    #[tokio::test(flavor = "multi_thread")]
    async fn acknowledging_another_removal_set_aside_leaves_an_owed_removal_to_be_asked() {
        let (alice, _bob, relay, group, sent_before) =
            a_killed_removal_reopened_with(Clocks::default(), false).await;
        let notes = alice.host.notes();
        let gone = MemberId::new(unique_id().to_vec());
        assert!(notes.keep_removal_targets(&group, &[gone], 1, 0));
        assert!(notes.note(&group, ChangeNote::QueuedRemovalDropped));

        let mut rx = alice
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        let notice = notes.notice(&group);
        assert!(matches!(
            rx.acknowledge_change_notice(&group, &notice).await,
            Ok(true)
        ));
        assert!(
            rx.unsent_removal(&group)
                .unwrap_or_else(|_| panic!("the store answers"))
                .is_some(),
            "the owed removal was retired"
        );
        drop(rx);

        route(&alice, &group, &[&relay]);
        assert!(asked_again_by_a_hold(&alice, &group).await);
        assert_eq!(relay.published().len(), sent_before);
    }

    /// Alice's circle with Bob, Alice's rename of it queued behind Bob's
    /// commit, which her convergence window holds: Alice, her clocks and
    /// what she keeps beside her store, Bob, the circle's relay, the circle
    /// and its epoch before Bob's commit.
    async fn a_queued_rename() -> (Party, Moved, Beside, Party, ScriptedRelay, GroupId, u64) {
        let (moved, beside) = (Moved::new(), Beside::default());
        let alice = Party::open_beside(moved.clocks(), beside.clone());
        let (bob, relay, group, epoch) = queues(&alice, |group, _| rename(group)).await;
        assert!(queued_change(&alice, &group), "the rename is not queued");
        (alice, moved, beside, bob, relay, group, epoch)
    }

    /// A circle Alice founded and Bob joined, the change she asks of it
    /// queued behind Bob's commit, which her convergence window holds: Bob,
    /// the circle's relay, the circle and its epoch before Bob's commit.
    async fn queues(
        alice: &Party,
        intent: impl FnOnce(&GroupId, &Party) -> SendIntent,
    ) -> (Party, ScriptedRelay, GroupId, u64) {
        let (bob, relay, group) = a_circle_bob_joined(alice, Clocks::default()).await;
        let epoch = epoch_and_roster(alice, &group).0.expect("the epoch");
        let commit = a_peer_commit(&bob, &relay, &group).await;
        assert_eq!(takes_in(alice, &group, &[commit]).await, 0);
        let mut drive = alice.host.drive().await.expect("a hold");
        let (made, ..) = change(&mut drive, &alice.host, intent(&group, &bob))
            .await
            .unwrap_or_else(|_| panic!("the change is asked"));
        drop(drive);
        assert_eq!(made, Made::Queued);
        (bob, relay, group, epoch)
    }

    /// The changes MDK keeps queued for the circle.
    fn queue(party: &Party, group: &GroupId) -> Vec<QueuedOutboundIntent> {
        party
            .host
            .store()
            .list_queued_outbound_intents(group)
            .unwrap_or_else(|_| panic!("the queue is read"))
    }

    async fn is_stable(party: &Party, group: &GroupId) -> bool {
        let rt = party.host.reading().await.expect("a runtime");
        rt.epoch_state(group).is_some_and(|state| state.is_stable())
    }

    fn undone_in(effects: &AccountDeviceEffects) -> usize {
        effects
            .pending
            .iter()
            .filter(|resolved| matches!(resolved, PendingResolution::RolledBack { .. }))
            .count()
    }

    /// Advances the circle in one hold of `mode`, folding what it returned.
    async fn advances(party: &Party, group: &GroupId, mode: DriveMode) -> AccountDeviceEffects {
        let mut rx = party.host.receive(mode).await.expect("a hold");
        let effects = rx
            .advance(group, std::future::pending())
            .await
            .unwrap_or_else(|_| panic!("the advance is made"))
            .unwrap_or_else(|_| panic!("the circle is advanced"));
        fold_effects(&rx, &party.host, &effects);
        drop(rx);
        effects
    }

    /// What the circle's advances past MDK's windows do, until the runtime
    /// owes it none: MDK ends each at a slice of its own system clock, done
    /// or not.
    async fn settled(party: &Party, clocks: &Moved, group: &GroupId) -> AccountDeviceEffects {
        let mut all = AccountDeviceEffects::default();
        for _ in 0..crate::relay::retick::MAX_CONVERGENCE_RETICKS {
            clocks.pass();
            all.absorb_account_effects(advances(party, group, DriveMode::FinishOnly).await);
            let mut rx = party
                .host
                .receive(DriveMode::FinishOnly)
                .await
                .expect("a hold");
            let owed = super::super::receive::still_owes_advance(&mut rx, group);
            drop(rx);
            if !owed {
                return all;
            }
        }
        panic!("premise: the runtime owes the circle no advance");
    }

    /// Whether the circle has anything to tell its user.
    async fn told(party: &Party, group: &GroupId) -> bool {
        let rx = party
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        let told = !change_notice(&party.host, group).notes.is_empty();
        drop(rx);
        told
    }

    /// Whether a change of Alice's to the circle waits in MDK's queue.
    fn queued_change(alice: &Party, group: &GroupId) -> bool {
        alice
            .host
            .store()
            .list_queued_outbound_intents(group)
            .unwrap_or_else(|_| panic!("the queue is read"))
            .iter()
            .any(|queued| matches!(queued.intent, SendIntent::UpdateGroupData { .. }))
    }

    /// Bob's circle with the leave he asked for recorded at its epoch and sent
    /// to a relay that hung up: Bob, the relay, the circle and the record.
    async fn a_recorded_leave() -> (Party, ScriptedRelay, GroupId, OutboundFanout) {
        let (bob, relay, group) = a_circle_bob_joined(&Party::open(), Moved::new().clocks()).await;
        relay.on_publish(|_| Verdict::HangUp);
        let mut drive = bob.host.drive().await.expect("a hold");
        let asked = drive
            .send(SendIntent::Leave {
                group_id: group.clone(),
            })
            .await;
        drop(drive);
        assert!(matches!(asked, Ok(Ok(_))), "premise: the leave is asked");
        let [row] = <[OutboundFanout; 1]>::try_from(records(&bob, &group))
            .unwrap_or_else(|_| panic!("premise: one record"));
        (bob, relay, group, row)
    }

    fn records(party: &Party, group: &GroupId) -> Vec<OutboundFanout> {
        party
            .host
            .store()
            .list_outbound_fanouts_for_group(group)
            .unwrap_or_else(|_| panic!("the records are read"))
    }

    /// The record of a proposal goes only once its circle has left the epoch
    /// it was made for, whatever state convergence left the stored proposal
    /// in; at that epoch, or an earlier one, it stands. The stored proposal
    /// and MDK's leave request are not touched. The states and the epochs are
    /// written into the store.
    #[tokio::test(flavor = "multi_thread")]
    async fn only_a_proposal_of_an_epoch_its_circle_has_left_loses_its_record() {
        let (bob, _relay, group, row) = a_recorded_leave().await;
        let store = bob.host.store();
        let sent = store
            .get_message(row.message_id())
            .unwrap_or_else(|_| panic!("the proposal is stored"));
        let request = store.leave_request(&group).ok().flatten();
        assert!(request.is_some(), "premise: the leave is asked of MDK");
        let now = sent.epoch.0;
        let cases = [
            (MessageState::Sent, now - 1, true),
            (MessageState::Created, now - 1, true),
            (MessageState::Processed, now - 1, true),
            (MessageState::Failed, now - 1, true),
            (MessageState::Retryable, now - 1, true),
            (MessageState::ConvergenceDeferred, now - 1, true),
            (MessageState::EpochInvalidated, now - 1, true),
            (MessageState::Sent, now, false),
            (MessageState::EpochInvalidated, now, false),
            (MessageState::Sent, now + 1, false),
        ];
        for (state, made_for, goes) in cases {
            let rx = bob
                .host
                .receive(DriveMode::FinishOnly)
                .await
                .expect("a hold");
            let mut stored = sent.clone();
            (stored.state, stored.epoch) = (state, EpochId(made_for));
            store
                .put_message(&stored)
                .and_then(|()| store.put_outbound_fanout(&row))
                .unwrap_or_else(|_| panic!("written"));

            rx.retire_stale_proposals(&group);

            assert_eq!(
                records(&bob, &group).is_empty(),
                goes,
                "{state:?}: goes {goes}"
            );
            assert!(
                store.get_message(row.message_id()).ok() == Some(stored)
                    && store.leave_request(&group).ok().flatten() == request,
                "{state:?}: more than the record went"
            );
            drop(rx);
        }

        // One stored for another circle says nothing of this one.
        let other = found_at(&bob, [1; 32], &[&ScriptedRelay::start()], vec![]).await;
        let mut elsewhere = sent.clone();
        (elsewhere.group_id, elsewhere.epoch) = (other, EpochId(now - 1));
        let rx = bob
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        store
            .put_message(&elsewhere)
            .unwrap_or_else(|_| panic!("written"));
        rx.retire_stale_proposals(&group);
        drop(rx);
        assert!(records(&bob, &group) == [row], "another circle's");
    }

    /// Nothing is retired while a commit of this device's is pending: the
    /// stored circle already reads the epoch an eviction would bring, and the
    /// eviction may yet be undone. The proposal standing beside it is the
    /// departing member's, given a record as one of this device's would have.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_pending_commit_keeps_every_record_of_its_circle() {
        let (alice, relay, group) = an_owed_eviction(Arc::new(HandUptime::default())).await;
        relay.on_publish(|_| Verdict::HangUp);
        // An advance MDK's own time budget ends leaves it to the next.
        for _ in 0..crate::relay::retick::MAX_CONVERGENCE_RETICKS {
            let _ = advances(&alice, &group, DriveMode::Full).await;
            if !records(&alice, &group).is_empty() {
                break;
            }
        }
        let [eviction] = <[OutboundFanout; 1]>::try_from(records(&alice, &group))
            .unwrap_or_else(|_| panic!("premise: the eviction's record"));
        let store = alice.host.store();
        let proposal = store
            .list_messages(&group, EpochId(0))
            .unwrap_or_else(|_| panic!("the messages are read"))
            .into_iter()
            .map(|stored| stored.id)
            .find(|id| matches!(alice.host.stored_proposal(id), Ok(Some(_))))
            .expect("premise: the member's proposal is stored");
        let made_for = alice
            .host
            .stored_proposal(&proposal)
            .ok()
            .flatten()
            .map(|(_, epoch)| epoch);
        assert!(
            !is_stable(&alice, &group).await
                && store.get_group(&group).ok().map(|circle| circle.epoch) > made_for,
            "premise: pending, the stored circle already past the proposal"
        );
        let mut request = eviction.request().clone();
        request.message.id = proposal;
        let beside = OutboundFanout::stage(request, None, Some(group.clone()), 1)
            .unwrap_or_else(|_| panic!("a record is staged"));
        store
            .put_outbound_fanout(&beside)
            .unwrap_or_else(|_| panic!("written"));

        let rx = alice
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        rx.retire_stale_proposals(&group);
        assert!(
            records(&alice, &group) == [eviction, beside],
            "a record went while a commit was pending"
        );
        drop(rx);
    }

    /// A commit's record is never retired for its epoch: one a relay took,
    /// whose circle has left the epoch it was made at, stands through a later
    /// advance while another relay is still owed it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_confirmed_commits_record_stands_for_the_relay_still_owed_it() {
        let alice = Party::open();
        let (takes, hangs) = (ScriptedRelay::start(), ScriptedRelay::start());
        let group = found(&alice, &[&takes, &hangs], vec![]).await;
        hangs.on_publish(|_| Verdict::HangUp);
        let mut drive = alice.host.drive().await.expect("a hold");
        let made = drive
            .send(SendIntent::SelfUpdate {
                group_id: group.clone(),
            })
            .await;
        drop(drive);
        assert!(matches!(made, Ok(Ok(_))), "premise: a commit is made");
        let store = alice.host.store();
        let [commit] = <[OutboundFanout; 1]>::try_from(records(&alice, &group))
            .unwrap_or_else(|_| panic!("premise: its record"));
        assert!(
            commit.mls_state() == FanoutMlsState::Confirmed
                && is_stable(&alice, &group).await
                && store
                    .get_message(commit.message_id())
                    .ok()
                    .map(|sent| sent.epoch)
                    < store.get_group(&group).ok().map(|circle| circle.epoch),
            "premise: confirmed, and the circle past the epoch it was made at"
        );

        let _ = advances(&alice, &group, DriveMode::FinishOnly).await;

        assert!(
            records(&alice, &group)
                .iter()
                .any(|row| row.message_id() == commit.message_id()),
            "a relay still owed the commit is owed it no longer"
        );
    }

    /// A read or a delete the store refuses keeps the record, says so in one
    /// line that names nothing, and the next advance retires it. The queued
    /// leave it was made from goes first: a record that could not follow is
    /// retired alone, and one whose queued leave could not go keeps naming it.
    #[tokio::test]
    async fn a_record_that_could_not_be_retired_is_kept_and_said_without_naming_it() {
        use crate::nostr::mls::storage::{
            set_group_read_fault_for_test, set_message_read_fault_for_test,
        };

        let (bob, relay, group, mut row) = a_recorded_leave().await;
        let (db, key) = (
            bob.db_path(),
            StorageConfig::test_sqlcipher_key().expect("the test key"),
        );
        let store = bob.host.store();
        let rx = bob
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        let intent = MessageId::new(unique_id().to_vec());
        let mut sent = store
            .get_message(row.message_id())
            .unwrap_or_else(|_| panic!("the proposal is stored"));
        sent.epoch = EpochId(sent.epoch.0 - 1);
        row.set_queued_intent(intent.clone())
            .unwrap_or_else(|_| panic!("the record names it"));
        store
            .delete_outbound_fanout(row.message_id())
            .and_then(|()| store.put_outbound_fanout(&row))
            .and_then(|()| store.put_message(&sent))
            .and_then(|()| {
                store.put_queued_outbound_intent(&QueuedOutboundIntent {
                    id: intent.clone(),
                    group_id: group.clone(),
                    intent: SendIntent::Leave {
                        group_id: group.clone(),
                    },
                    created_at_ms: 1,
                    reissue_attempts: 0,
                })
            })
            .unwrap_or_else(|_| panic!("written"));

        let fault = |on: bool, case: &str| {
            match case {
                "circle read" => set_group_read_fault_for_test(&db, &key, on),
                "record read" => set_fanout_read_fault_for_test(&db, &key, on),
                "message read" => set_message_read_fault_for_test(&db, &key, on),
                "queue delete" => {
                    set_engine_write_fault_for_test(&db, &key, EngineWrite::QueuedIntentDelete, on)
                }
                _ => set_engine_write_fault_for_test(&db, &key, EngineWrite::FanoutDelete, on),
            }
            .expect("the fault is set or cleared");
        };
        let port = relay.url().rsplit(':').next().expect("a port").to_owned();
        let mut named = vec![
            bob.hex(),
            relay.url().to_owned(),
            "127.0.0.1".to_owned(),
            format!(":{port}"),
        ];
        for id in [
            group.as_slice(),
            row.message_id().as_slice(),
            intent.as_slice(),
        ] {
            named.extend([hex::encode(id), hex::encode(&id[..4])]);
        }
        for (case, queued) in [
            ("circle read", 1),
            ("record read", 1),
            ("message read", 1),
            ("queue delete", 1),
            ("record delete", 0),
        ] {
            let lines = crate::test_log::capture_log_lines(async {
                fault(true, case);
                rx.retire_stale_proposals(&group);
                fault(false, case);
            })
            .await;
            assert!(records(&bob, &group) == [row.clone()], "{case}: it went");
            assert_eq!(queue(&bob, &group).len(), queued, "{case}: the queue");
            assert!(
                lines == ["[Host] a proposal's record could not be read or deleted"],
                "{case}: not the one line"
            );
            assert!(
                !lines
                    .iter()
                    .any(|line| named.iter().any(|name| line.contains(name.as_str()))),
                "{case}: a line names something of the circle"
            );
        }

        rx.retire_stale_proposals(&group);
        assert!(records(&bob, &group).is_empty(), "kept for good");
        drop(rx);
    }

    /// K1.6: a change queued behind input not yet taken in is MDK's after
    /// the upgrade. It survives a restart and is made by the first hold
    /// that may send once the input is taken in.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_queued_change_survives_a_restart_and_is_made_by_the_first_hold_that_may_send() {
        let (alice, moved, beside, _bob, relay, group, epoch) = a_queued_rename().await;
        let sent = relay.published().len();

        let alice = alice.closed().opened_beside(moved.clocks(), beside);
        route(&alice, &group, &[&relay]);
        drop(alice.host.drive().await.expect("a hold"));
        assert!(
            queued_change(&alice, &group),
            "the restart dropped the change"
        );
        moved.pass();
        let mut drive = alice.host.drive().await.expect("a hold");
        assert!(matches!(
            drive.advance(&group, std::future::pending()).await,
            Ok(Ok(_))
        ));
        assert!(drive.drain().await.is_ok());
        drop(drive);
        assert!(!queued_change(&alice, &group));
        assert_eq!(relay.published().len(), sent + 1, "the rename is not sent");
        assert_eq!(epoch_and_roster(&alice, &group).0, Some(epoch + 2));
    }

    /// K1.6: a hold that may not send leaves a queued change queued and says
    /// nothing of it, and the circle goes on reading: a peer's commit and
    /// location that arrive meanwhile are taken in. The next hold that may
    /// send makes the change, on the epoch the peer's commit left.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_queued_change_stays_queued_through_a_hold_that_may_not_send() {
        let (alice, moved, _beside, bob, relay, group, epoch) = a_queued_rename().await;
        let sent = relay.published().len();

        moved.pass();
        let mut rx = alice
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        assert!(matches!(
            rx.advance(&group, std::future::pending()).await,
            Ok(Ok(_))
        ));
        drop(rx);
        assert_eq!(
            relay.published().len(),
            sent,
            "a hold that may not send sent it"
        );
        assert!(queued_change(&alice, &group), "the change was dropped");
        assert!(is_stable(&alice, &group).await, "the circle is frozen");

        let commit = a_peer_commit(&bob, &relay, &group).await;
        assert_eq!(takes_in(&alice, &group, &[commit]).await, 0);
        moved.pass();
        advances(&alice, &group, DriveMode::FinishOnly).await;
        assert_eq!(epoch_and_roster(&alice, &group).0, Some(epoch + 2));
        delivers(&bob, &alice, &relay, &group).await;
        assert!(queued_change(&alice, &group), "the change was dropped");
        assert!(is_stable(&alice, &group).await, "the circle is frozen");
        assert!(!told(&alice, &group).await, "a change still queued is told");
        let sent = sent + 2;
        assert_eq!(relay.published().len(), sent, "Alice sent something");

        moved.pass();
        let mut drive = alice.host.drive().await.expect("a hold");
        assert!(matches!(
            drive.advance(&group, std::future::pending()).await,
            Ok(Ok(_))
        ));
        assert!(drive.drain().await.is_ok());
        drop(drive);
        assert!(!queued_change(&alice, &group));
        assert_eq!(relay.published().len(), sent + 1, "the rename is not sent");
        assert_eq!(epoch_and_roster(&alice, &group).0, Some(epoch + 3));
        applies(&bob, &Moved::new(), &group, relay.published()[sent].clone()).await;
        assert!(is_stable(&alice, &group).await);
    }

    /// A queued invite and a queued removal stay as they were through a hold
    /// that may not send: MDK's queue, what is kept of the change and the
    /// circle's Welcomes are unchanged, nobody is told and nothing is sent,
    /// a location to whoever is being removed included. The first hold that
    /// may send makes each.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_queued_invite_and_a_queued_removal_keep_all_they_owe_in_a_hold_that_may_not_send() {
        for inviting in [true, false] {
            let moved = Moved::new();
            let alice = Party::open_with(moved.clocks());
            let (carol, inbox) = (Party::open(), ScriptedRelay::start());
            let invited = carol.key_package(&inbox).await;
            let (bob, relay, group, _) = queues(&alice, |group, bob| {
                if inviting {
                    SendIntent::Invite {
                        group_id: group.clone(),
                        key_packages: vec![invited],
                        initial_admins: vec![],
                    }
                } else {
                    remove(group, bob)
                }
            })
            .await;
            alice
                .host
                .routing()
                .set_inbox(carol.id(), endpoints(&[&inbox]));
            let sent = relay.published().len();
            let (queued, notes) = (queue(&alice, &group), alice.host.notes());
            let kept = notes.asked_changes(&group).expect("read");
            assert_eq!((queued.len(), kept.len()), (1, 1), "premise: queued");
            assert!(!owes_a_welcome(&alice, &group).await, "premise: owes none");

            moved.pass();
            let effects = advances(&alice, &group, DriveMode::FinishOnly).await;
            assert_eq!(undone_in(&effects), 1, "premise: staged and declined");

            assert!(is_stable(&alice, &group).await, "the circle is frozen");
            assert!(queue(&alice, &group) == queued, "the queue changed");
            assert!(
                notes.asked_changes(&group).expect("read") == kept,
                "what is kept of the change changed"
            );
            assert_eq!(notes.removal_targets(&group), Some(Vec::new()));
            assert!(!owes_a_welcome(&alice, &group).await, "a Welcome is owed");
            assert!(!told(&alice, &group).await, "a change still queued is told");
            assert!(lists(&alice, &group, &bob), "Bob is gone");
            // MDK seals no location ahead of a queued change, however long it
            // waits: none reaches Bob while his removal does.
            for _ in 0..if inviting { 0 } else { 2 } {
                let mut rx = alice
                    .host
                    .receive(DriveMode::FinishOnly)
                    .await
                    .expect("a hold");
                let located =
                    send_location(&mut rx, &alice.host, CIRCLE, &group, a_fix(&alice)).await;
                drop(rx);
                assert!(matches!(
                    located.unwrap_or_else(|_| panic!("the send is asked")),
                    Err(error) if matches!(
                        error.as_engine_error(),
                        Some(EngineError::AppMessageEpochUnsettled { .. })
                    )
                ));
                assert!(queue(&alice, &group) == queued, "the queue changed");
                moved.pass();
                advances(&alice, &group, DriveMode::FinishOnly).await;
            }
            assert_eq!(relay.published().len(), sent, "Alice sent something");
            assert!(inbox.published().is_empty(), "a Welcome was sent");

            moved.pass();
            advances(&alice, &group, DriveMode::Full).await;
            assert!(queue(&alice, &group).is_empty(), "not made");
            // The queued change is kept no more; a made removal is, by its
            // commit, while MDK can still withdraw it.
            let withdrawable = withdrawable_removals(&alice, &group);
            assert_eq!(withdrawable.len(), usize::from(!inviting));
            assert!(notes.asked_changes(&group).expect("read") == withdrawable);
            assert!(!told(&alice, &group).await);
            assert_eq!(relay.published().len(), sent + 1);
            assert_eq!(lists(&alice, &group, &bob), inviting);
            assert_eq!(lists(&alice, &group, &carol), inviting);
            let wraps = inbox.published();
            assert_eq!(wraps.len(), usize::from(inviting));
            if inviting {
                assert!(welcomes(&alice, &group)
                    .await
                    .contains(&(carol.id(), WelcomeState::Sent)));
                let mut rx = carol
                    .host
                    .receive(DriveMode::FinishOnly)
                    .await
                    .expect("a hold");
                let joined = rx
                    .ingest_delivery(&welcome_for(&carol, &wraps[0]), None)
                    .await;
                assert!(joined.is_ok());
                drop(rx);
                route(&carol, &group, &[&relay]);
                delivers(&alice, &carol, &relay, &group).await;
            }
        }
    }

    /// The circle's removals MDK keeps the intent of, each by its commit.
    fn withdrawable_removals(party: &Party, group: &GroupId) -> Vec<AskedChange> {
        party
            .host
            .store()
            .list_own_commit_intents(Some(group))
            .unwrap_or_else(|_| panic!("the intents are read"))
            .into_iter()
            .filter_map(|own| match own.intent {
                SendIntent::RemoveMembers { members, .. } => Some(AskedChange {
                    asked: own.commit_id,
                    removes: members,
                }),
                _ => None,
            })
            .collect()
    }

    /// Where the newest Welcome to each invitee of the circle stands.
    async fn welcomes(party: &Party, group: &GroupId) -> Vec<(MemberId, WelcomeState)> {
        let mut rx = party
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        welcome_states(&mut rx, group)
    }

    async fn owes_a_welcome(party: &Party, group: &GroupId) -> bool {
        welcomes(party, group)
            .await
            .iter()
            .any(|(_, state)| *state == WelcomeState::Pending)
    }

    /// A queued change declined by a hold that may not send, before a
    /// restart and again by the next session's first hold, is still queued
    /// and made once, by the first hold that may send.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_queued_change_declined_on_both_sides_of_a_restart_is_made_once() {
        let (alice, moved, beside, _bob, relay, group, epoch) = a_queued_rename().await;
        let (sent, queued) = (relay.published().len(), queue(&alice, &group));
        moved.pass();
        let effects = advances(&alice, &group, DriveMode::FinishOnly).await;
        assert_eq!(undone_in(&effects), 1, "premise: staged and declined");

        let alice = alice.closed().opened_beside(moved.clocks(), beside);
        route(&alice, &group, &[&relay]);
        let effects = advances(&alice, &group, DriveMode::FinishOnly).await;
        assert_eq!(undone_in(&effects), 1, "premise: staged and declined");
        assert!(queue(&alice, &group) == queued, "the queue changed");
        assert!(is_stable(&alice, &group).await, "the circle is frozen");
        assert!(!told(&alice, &group).await, "a change still queued is told");
        assert_eq!(relay.published().len(), sent, "Alice sent something");

        for _ in 0..2 {
            moved.pass();
            advances(&alice, &group, DriveMode::Full).await;
            assert!(queue(&alice, &group).is_empty(), "not made");
            assert_eq!(relay.published().len(), sent + 1);
            assert_eq!(epoch_and_roster(&alice, &group).0, Some(epoch + 2));
        }
    }

    /// The way to a relay, shut until it is opened: a dial meets a closed
    /// socket.
    struct Door {
        way: TransportEndpoint,
        open: Arc<AtomicBool>,
        dials: Arc<AtomicUsize>,
    }

    impl Door {
        async fn to(relay: &ScriptedRelay) -> Self {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                .await
                .expect("a loopback port");
            let port = listener.local_addr().expect("its address").port();
            let behind = relay.url().trim_start_matches("ws://").to_owned();
            let (open, dials) = (Arc::new(AtomicBool::new(false)), Arc::default());
            let door = Self {
                way: TransportEndpoint(format!("ws://127.0.0.1:{port}")),
                open: Arc::clone(&open),
                dials: Arc::clone(&dials),
            };
            tokio::spawn(async move {
                while let Ok((mut caller, _)) = listener.accept().await {
                    dials.fetch_add(1, Ordering::AcqRel);
                    if open.load(Ordering::Acquire) {
                        let behind = behind.clone();
                        tokio::spawn(async move {
                            if let Ok(mut relay) = tokio::net::TcpStream::connect(behind).await {
                                let _ =
                                    tokio::io::copy_bidirectional(&mut caller, &mut relay).await;
                            }
                        });
                    }
                }
            });
            door
        }
    }

    /// A queued change a hold that may send tried while no relay could be
    /// reached is not declined by a later hold that may not: a decline ends
    /// only the relays due then, so the change would reach fewer of them. It
    /// is neither dialled nor undone, a minute later and past MDK's
    /// ten-minute read-back bound alike, and the first hold that may send
    /// sends every relay the same event.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_queued_change_tried_with_no_relay_in_reach_is_held_whole_until_it_may_be_sent() {
        let (moved, uptime) = (Moved::new(), Arc::new(HandUptime::default()));
        let alice = Party::open_with(Clocks {
            uptime: uptime.clone(),
            ..moved.clocks()
        });
        let (_bob, relay, group, epoch) = queues(&alice, |group, _| rename(group)).await;
        let (sent, queued) = (relay.published().len(), queue(&alice, &group));
        let second = ScriptedRelay::start();
        let doors = [Door::to(&relay).await, Door::to(&second).await];
        let dials = || {
            doors
                .iter()
                .map(|door| door.dials.load(Ordering::Acquire))
                .collect::<Vec<_>>()
        };
        alice.host.routing().set_circle(
            CIRCLE.to_vec(),
            Some(CircleRoute {
                group: group.clone(),
                relays: doors.iter().map(|door| door.way.clone()).collect(),
                retained_since: None,
            }),
        );
        moved.pass();
        advances(&alice, &group, DriveMode::Full).await;
        let tried = dials();
        assert!(tried.iter().all(|dials| *dials > 0), "premise: tried");
        assert!(alice
            .host
            .view(&group)
            .is_some_and(|view| view.pending_commit.is_some()));

        for minutes in [1, 11] {
            for _ in 0..minutes {
                moved.pass();
                uptime.advance(std::time::Duration::from_mins(1));
            }
            let effects = advances(&alice, &group, DriveMode::FinishOnly).await;
            assert_eq!(undone_in(&effects), 0, "declined with an attempt on it");
            assert!(alice
                .host
                .view(&group)
                .is_some_and(|view| view.pending_commit.is_some()));
            assert!(queue(&alice, &group) == queued, "the queue changed");
            assert_eq!(dials(), tried, "a hold that may not send dialled");
            assert!(!told(&alice, &group).await, "a change still queued is told");
        }

        for door in &doors {
            door.open.store(true, Ordering::Release);
        }
        // One acknowledgement ends the first drive; one past MDK's longest
        // wait for a relay sends the relay it did not wait for.
        for _ in 0..2 {
            for _ in 0..61 {
                moved.pass();
            }
            uptime.advance(std::time::Duration::from_hours(1));
            advances(&alice, &group, DriveMode::Full).await;
            let mut drive = alice.host.drive().await.expect("a hold");
            assert!(drive.drain().await.is_ok());
            drop(drive);
            assert!(queue(&alice, &group).is_empty(), "not made");
            assert_eq!(epoch_and_roster(&alice, &group).0, Some(epoch + 2));
        }
        let (first, second) = (relay.published(), second.published());
        assert!(
            first.len() > sent && !second.is_empty(),
            "a relay missed it"
        );
        assert!(
            first[sent..]
                .iter()
                .chain(&second)
                .all(|event| *event == second[0]),
            "the relays got different events"
        );
    }

    /// A session's time, until a test arms it; armed, it ends the process's
    /// work the first time it is read while a relay's attempt stands begun
    /// on a stored record, as a kill between that mark and its answer would.
    #[derive(Default)]
    struct KillInAttempt {
        ahead: WallAhead,
        armed: StdMutex<Option<(SqliteAccountStorage, GroupId)>>,
    }

    impl KillInAttempt {
        /// Reads the records through a connection of its own.
        fn arm(&self, party: &Party, group: &GroupId) {
            crate::sqlcipher_init::ensure().expect("SQLite initialises");
            let store = SqliteAccountStorage::open_encrypted_with_options(
                party.db_path(),
                &StorageConfig::test_sqlcipher_key().expect("the test key"),
                StorageConfig::test_storage_options(),
            )
            .unwrap_or_else(|_| panic!("the store opens"));
            *self.armed.lock().expect("the arming") = Some((store, group.clone()));
        }

        fn disarm(&self) {
            *self.armed.lock().unwrap_or_else(PoisonError::into_inner) = None;
        }

        fn kill_in_attempt(&self) {
            let mut armed = self.armed.lock().unwrap_or_else(PoisonError::into_inner);
            let begun = armed.as_ref().is_some_and(|(store, group)| {
                store
                    .list_outbound_fanouts_for_group(group)
                    .is_ok_and(|rows| {
                        rows.iter().any(|row| {
                            row.target_statuses()
                                .contains(&cgka_traits::FanoutTargetStatus::Attempting)
                        })
                    })
            });
            if begun {
                *armed = None;
                drop(armed);
                panic!("the process is killed");
            }
        }
    }

    impl WallClock for KillInAttempt {
        fn now(&self) -> Timestamp {
            self.kill_in_attempt();
            self.ahead.now()
        }

        fn now_ms(&self) -> u64 {
            self.kill_in_attempt();
            self.ahead.now_ms()
        }
    }

    /// How a user's change met by a hold that may not send came to be there.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Unsent {
        /// Asked in that hold.
        Direct,
        /// Queued, and tried by no hold.
        Queued,
        /// Queued, and tried by a hold that may send with no relay in reach.
        Tried,
    }

    /// A process killed at any instant of a hold that may not send leaves
    /// nothing a later such hold takes for a change already on its way: the
    /// change is sent by neither, and by the first hold that may send.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_kill_in_a_hold_that_may_not_send_lets_no_later_one_send_the_change() {
        for unsent in [Unsent::Direct, Unsent::Queued, Unsent::Tried] {
            let (clock, beside) = (Arc::new(KillInAttempt::default()), Beside::default());
            let convergence = still_convergence();
            let clocks = || Clocks {
                wall: clock.clone(),
                convergence: Some(convergence.clone()),
                ..Clocks::default()
            };
            let pass = || {
                convergence.advance_ms(10_000);
                clock.ahead.pass();
            };
            let alice = Party::open_beside(clocks(), beside.clone());
            let (_bob, relay, group) = if unsent == Unsent::Direct {
                a_circle_bob_joined(&alice, Clocks::default()).await
            } else {
                let (bob, relay, group, _) = queues(&alice, |group, _| rename(group)).await;
                (bob, relay, group)
            };
            let door = Door::to(&relay).await;
            alice.host.routing().set_circle(
                CIRCLE.to_vec(),
                Some(CircleRoute {
                    group: group.clone(),
                    relays: vec![door.way.clone()],
                    retained_since: None,
                }),
            );
            pass();
            if unsent == Unsent::Tried {
                advances(&alice, &group, DriveMode::Full).await;
                assert!(door.dials.load(Ordering::Acquire) > 0, "premise: tried");
                pass();
            }
            door.open.store(true, Ordering::Release);
            let offered = relay.offers();

            clock.arm(&alice, &group);
            let mut drive = alice
                .host
                .drive_background(BackgroundSends {
                    permitted: false,
                    window: None,
                    epoch: alice.latch.epoch(),
                })
                .await
                .expect("a hold");
            // Killed or not is what the gate decides; what follows is not.
            if unsent == Unsent::Direct {
                let _ = AssertUnwindSafe(drive.send_host_change(rename(&group)))
                    .catch_unwind()
                    .await;
            } else {
                let _ = AssertUnwindSafe(drive.advance(&group, std::future::pending()))
                    .catch_unwind()
                    .await;
            }
            clock.disarm();
            drop(drive);

            let alice = alice.closed().opened_beside(clocks(), beside);
            alice.host.routing().set_circle(
                CIRCLE.to_vec(),
                Some(CircleRoute {
                    group: group.clone(),
                    relays: vec![door.way.clone()],
                    retained_since: None,
                }),
            );
            for _ in 0..2 {
                pass();
                advances(&alice, &group, DriveMode::FinishOnly).await;
                assert_eq!(relay.offers(), offered, "{unsent:?}: sent");
            }
            pass();
            advances(&alice, &group, DriveMode::Full).await;
            assert_eq!(relay.offers(), offered + 1, "{unsent:?}: not sent");
            assert!(queue(&alice, &group).is_empty(), "{unsent:?}: not made");
            assert!(is_stable(&alice, &group).await, "{unsent:?}");
        }
    }

    /// The rounds of a receive plane's drain of the circle in holds that may
    /// not send, up to the planes' own bound, and how many commits they
    /// staged and undid.
    async fn drains(
        party: &Party,
        state: &crate::nostr::mls::ReceiveState,
        group: &GroupId,
    ) -> usize {
        use crate::nostr::mls::groups_owing_advance;
        use crate::relay::retick::{next_receive_retick, plane_hold, MAX_CONVERGENCE_RETICKS};

        let mut undone = 0;
        let mut pending = vec![group.clone()];
        for _ in 0..MAX_CONVERGENCE_RETICKS {
            if pending.is_empty() {
                break;
            }
            let (mut rx, _) = plane_hold(&party.host, state, DriveMode::FinishOnly)
                .await
                .expect("a hold");
            let mut owing = Vec::new();
            for group in &pending {
                let effects = state
                    .advance(&mut rx, &party.host, group, std::time::Duration::ZERO)
                    .await
                    .unwrap_or_else(|_| panic!("the advance is made"))
                    .unwrap_or_else(|_| panic!("the circle is advanced"));
                fold_effects(&rx, &party.host, &effects);
                undone += undone_in(&effects);
                owing.extend(groups_owing_advance(&effects));
            }
            pending = next_receive_retick(&mut rx, &party.host, &pending, owing).0;
        }
        undone
    }

    /// A drain in holds that may not send stages and undoes a queued change
    /// once, not once per re-tick, and leaves its circle owed to the next
    /// plane.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_drain_that_may_not_send_stages_a_queued_change_once() {
        let (alice, moved, _beside, _bob, _relay, group, _epoch) = a_queued_rename().await;
        let clocks = moved.clocks();
        let state = crate::nostr::mls::ReceiveState::new(clocks.wall, clocks.uptime);
        moved.pass();
        assert_eq!(drains(&alice, &state, &group).await, 1);
        assert!(queued_change(&alice, &group), "the change was dropped");
        assert!(state.take_owed_advance().contains(&group), "owed to nobody");
    }

    /// What a hold that may not send leaves out of a re-tick is only a
    /// circle with nothing to take in: one that holds a peer's commit is
    /// kept, by whichever circle's advance named it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_retick_that_may_not_send_keeps_every_circle_that_owes_inbound_work() {
        use crate::relay::retick::next_receive_retick;

        let (alice, moved, _beside, bob, relay, group, _epoch) = a_queued_rename().await;
        moved.pass();
        advances(&alice, &group, DriveMode::FinishOnly).await;
        let named = |mode| {
            let (alice, group) = (&alice, &group);
            async move {
                let mut rx = alice.host.receive(mode).await.expect("a hold");
                let (next, _) = next_receive_retick(&mut rx, &alice.host, &[], vec![group.clone()]);
                next.contains(group)
            }
        };
        assert!(
            !named(DriveMode::FinishOnly).await,
            "nothing left to take in"
        );
        assert!(named(DriveMode::Full).await, "the change is still owed");

        let commit = a_peer_commit(&bob, &relay, &group).await;
        assert_eq!(takes_in(&alice, &group, &[commit]).await, 0);
        assert!(named(DriveMode::FinishOnly).await, "a peer's commit waits");
    }

    #[test]
    fn unsent_removal_debug_redacts_the_commit_and_the_members() {
        let (commit, member) = (unique_id(), unique_id());
        crate::assert_debug_redacted!(
            UnsentRemoval {
                commit: MessageId::new(commit.to_vec()),
                members: vec![MemberId::new(member.to_vec())],
            },
            "UnsentRemoval",
            &[
                hex::encode(commit).as_str(),
                hex::encode(member).as_str(),
                hex::encode(&commit[..4]).as_str(),
            ]
        );
    }

    /// Folds what holds drained beyond their callers' own calls.
    fn fold_asked_again(party: &Party, rx: &Receive<'_>) {
        for effects in party.host.take_asked_again() {
            fold_effects(rx, &party.host, &effects);
        }
    }

    /// The circle is held for `member` and told: no location is sealed for
    /// it, and none reaches the relay.
    async fn held_and_told(
        party: &Party,
        relay: &ScriptedRelay,
        rx: &mut Receive<'_>,
        group: &GroupId,
        member: &Party,
    ) {
        assert_eq!(
            party.host.notes().removal_targets(group),
            Some(vec![member.id()]),
            "not held"
        );
        let notice = change_notice(&party.host, group);
        for note in [ChangeNote::QueuedRemovalDropped, ChangeNote::RemovalUndone] {
            assert!(notice.notes.contains(&note), "not told");
        }
        let published = relay.published().len();
        let sent = send_location(rx, &party.host, CIRCLE, group, a_fix(party)).await;
        assert!(matches!(sent, Err(LocationHeld::RemovalUnmade)), "sealed");
        assert_eq!(relay.published().len(), published, "a location was sent");
    }

    /// A removal the first full hold asks for again, which every relay
    /// refuses `auth-required:` so that its own call undoes it, holds the
    /// circle for the member and is told; it is not sent again unasked.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_removal_asked_again_and_undone_in_its_own_call_is_held_and_told() {
        let moved = Moved::new();
        let (alice, bob, relay, group, _) =
            a_killed_removal_reopened_with(moved.clocks(), true).await;
        relay.on_publish(|_| Verdict::Refuse("auth-required: sign in".to_owned()));
        let offered = relay.offers();
        let mut drive = alice.host.drive().await.expect("a hold");
        fold_asked_again(&alice, &drive);
        assert!(relay.offers() > offered, "premise: asked again and sent");
        assert!(
            drive.pending_commit(&group).ok().flatten().is_none(),
            "premise: undone"
        );
        held_and_told(&alice, &relay, &mut drive, &group, &bob).await;
        drop(drive);
        assert!(lists(&alice, &group, &bob));

        let offered = relay.offers();
        moved.pass();
        let mut drive = alice.host.drive().await.expect("a hold");
        fold_asked_again(&alice, &drive);
        let drained = drive.drain().await.unwrap_or_else(|_| panic!("drained"));
        fold_effects(&drive, &alice.host, &drained);
        assert_eq!(relay.offers(), offered, "sent again unasked");
        held_and_told(&alice, &relay, &mut drive, &group, &bob).await;
        drop(drive);
    }

    /// A removal a receive-only first hold asks for again, which every relay
    /// refuses `auth-required:` on a later pass, holds the circle for the
    /// member until the user acknowledges it, and is told.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_removal_asked_again_and_undone_on_a_later_pass_is_held_and_told() {
        let moved = Moved::new();
        let (alice, bob, relay, group, _) =
            a_killed_removal_reopened_with(moved.clocks(), true).await;
        let rx = alice
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        fold_asked_again(&alice, &rx);
        assert!(
            rx.pending_commit(&group).ok().flatten().is_some(),
            "premise: asked again, unsent"
        );
        drop(rx);
        relay.on_publish(|_| Verdict::Refuse("auth-required: sign in".to_owned()));
        moved.pass();
        let mut drive = alice.host.drive().await.expect("a hold");
        fold_asked_again(&alice, &drive);
        let effects = drive
            .advance(&group, std::future::pending())
            .await
            .unwrap_or_else(|_| panic!("advanced"))
            .unwrap_or_else(|_| panic!("the advance is made"));
        fold_effects(&drive, &alice.host, &effects);
        assert!(
            drive.pending_commit(&group).ok().flatten().is_none(),
            "premise: undone"
        );
        held_and_told(&alice, &relay, &mut drive, &group, &bob).await;
        drop(drive);
        assert!(lists(&alice, &group, &bob));
    }

    /// A removal asked for again whose commit the store cannot record is
    /// undone unsent: it holds the circle for the member and is told, across
    /// a restart too and whether or not that hold could be written, until the
    /// user removes them again.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_removal_asked_again_that_cannot_be_recorded_holds_until_the_user_answers() {
        let key = StorageConfig::test_sqlcipher_key().expect("the test key");
        for unkept in [false, true] {
            let targets = Arc::new(UnreadTargets::default());
            let beside = || Beside {
                notes: targets.clone(),
                ..Beside::default()
            };
            let (alice, bob, relay, group, _, _) =
                a_killed_removal_closed(false, Clocks::default()).await;
            let alice = alice.opened_beside(Clocks::default(), beside());
            route(&alice, &group, &[&relay]);
            let record = |fails| {
                set_engine_write_fault_for_test(
                    &alice.db_path(),
                    &key,
                    EngineWrite::FanoutPut,
                    fails,
                )
                .expect("the fault is set");
            };
            record(true);
            targets.unkept.store(unkept, Ordering::Release);
            let offered = relay.offers();
            let mut drive = alice.host.drive().await.expect("a hold");
            fold_asked_again(&alice, &drive);
            let sent = send_location(&mut drive, &alice.host, CIRCLE, &group, a_fix(&alice)).await;
            assert!(matches!(sent, Err(LocationHeld::RemovalUnmade)), "sealed");
            assert_eq!(relay.offers(), offered, "sent with no record");
            drop(drive);
            assert!(lists(&alice, &group, &bob), "premise: undone");
            record(false);
            targets.unkept.store(false, Ordering::Release);

            let alice = alice.closed().opened_beside(Clocks::default(), beside());
            route(&alice, &group, &[&relay]);
            let mut drive = alice.host.drive().await.expect("a hold");
            fold_asked_again(&alice, &drive);
            // The batch the next pass over the circle folds.
            let named = AccountDeviceEffects {
                events: vec![cgka_traits::engine::GroupEvent::EpochChanged {
                    group_id: group.clone(),
                    from: EpochId(1),
                    to: EpochId(1),
                }],
                ..AccountDeviceEffects::default()
            };
            fold_effects(&drive, &alice.host, &named);
            held_and_told(&alice, &relay, &mut drive, &group, &bob).await;
            let made = change(&mut drive, &alice.host, remove(&group, &bob)).await;
            assert!(matches!(made, Ok((Made::Confirmed, ..))), "not made");
            assert!(!rx_lists(&drive, &group, &bob), "Bob is still listed");
            let sent = send_location(&mut drive, &alice.host, CIRCLE, &group, a_fix(&alice)).await;
            assert!(matches!(sent, Ok(Ok(_))), "still held");
            drop(drive);
        }
    }

    /// No location is sealed while who was set aside unmade cannot be read
    /// (decision 250).
    #[tokio::test(flavor = "multi_thread")]
    async fn no_location_is_sealed_while_who_was_set_aside_cannot_be_read() {
        let targets = Arc::new(UnreadTargets::default());
        let alice = Party::open_beside(
            Clocks::default(),
            Beside {
                notes: targets.clone(),
                ..Beside::default()
            },
        );
        let relay = ScriptedRelay::start();
        let group = found(&alice, &[&relay], vec![]).await;
        let mut rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
        targets.unread.store(true, Ordering::Release);
        let sent = send_location(&mut rx, &alice.host, CIRCLE, &group, a_fix(&alice)).await;
        assert!(matches!(sent, Err(LocationHeld::RemovalUnmade)), "sealed");
        assert!(relay.published().is_empty(), "a location was sent");
        targets.unread.store(false, Ordering::Release);
        let sent = send_location(&mut rx, &alice.host, CIRCLE, &group, a_fix(&alice)).await;
        assert!(matches!(sent, Ok(Ok(_))), "premise: sealable once read");
        drop(rx);
    }

    /// A removal undone in its own call whose hold cannot be written stays
    /// kept and holds the circle; the next change asked settles it into the
    /// hold.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_removal_whose_hold_cannot_be_written_stays_kept_and_holds() {
        let targets = Arc::new(UnreadTargets::default());
        let alice = Party::open_beside(
            Clocks::default(),
            Beside {
                notes: targets.clone(),
                ..Beside::default()
            },
        );
        let (bob, relay, group) = a_circle_bob_joined(&alice, Clocks::default()).await;
        relay.on_publish(|_| Verdict::Refuse("auth-required: sign in".to_owned()));
        targets.unkept.store(true, Ordering::Release);
        let mut drive = alice.host.drive().await.expect("a hold");
        let made = change(&mut drive, &alice.host, remove(&group, &bob))
            .await
            .unwrap_or_else(|_| panic!("the removal is asked"));
        assert_eq!(made.0, Made::RolledBack, "premise: undone in its call");
        assert_eq!(targets.removal_targets(&group), Some(Vec::new()));
        let kept = targets.asked_changes(&group).expect("read");
        assert!(
            kept.len() == 1 && kept[0].removes == [bob.id()],
            "forgotten"
        );
        let sent = send_location(&mut drive, &alice.host, CIRCLE, &group, a_fix(&alice)).await;
        assert!(matches!(sent, Err(LocationHeld::RemovalUnmade)), "sealed");
        let rename = || SendIntent::UpdateGroupData {
            group_id: group.clone(),
            name: Some("renamed".to_owned()),
            description: None,
        };
        // Still unwritten: the next change is not asked over it.
        let offered = relay.offers();
        let refused = change(&mut drive, &alice.host, rename()).await;
        assert!(matches!(refused, Err(ChangeError::Unkept)), "asked over it");
        assert_eq!(relay.offers(), offered);
        let kept = targets.asked_changes(&group).expect("read");
        assert!(
            kept.len() == 1 && kept[0].removes == [bob.id()],
            "forgotten"
        );

        targets.unkept.store(false, Ordering::Release);
        relay.on_publish(|_| Verdict::Keep);
        assert!(change(&mut drive, &alice.host, rename()).await.is_ok());
        held_and_told(&alice, &relay, &mut drive, &group, &bob).await;
        ends_with_the_users_answer(&alice, &mut drive, &group).await;
        drop(drive);
    }

    /// A removal MDK queued again whose hold cannot be written keeps its
    /// queued copy: MDK making the removal asked for is better than nothing
    /// holding the circle.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_removal_queued_again_is_taken_back_only_once_held() {
        let targets = Arc::new(UnreadTargets::default());
        let alice = Party::open_beside(
            Clocks::default(),
            Beside {
                notes: targets.clone(),
                ..Beside::default()
            },
        );
        let (bob, _relay, group) = a_circle_bob_joined(&alice, Clocks::default()).await;
        let rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
        alice
            .host
            .store()
            .put_queued_outbound_intent(&cgka_traits::storage::QueuedOutboundIntent {
                id: MessageId::new(vec![3; 32]),
                group_id: group.clone(),
                intent: remove(&group, &bob),
                created_at_ms: 1,
                reissue_attempts: 1,
            })
            .unwrap_or_else(|_| panic!("queued"));
        let reissued = AccountDeviceEffects {
            superseded_intents: vec![cgka_traits::engine::SupersededIntentReport {
                group_id: group.clone(),
                commit_id: MessageId::new(vec![7; 32]),
                kind: cgka_traits::engine::SupersededIntentKind::RemoveMembers,
                outcome: cgka_traits::engine::SupersededIntentOutcome::Reissued,
                reason: "reissued",
            }],
            ..AccountDeviceEffects::default()
        };
        let queued = |party: &Party| {
            party
                .host
                .store()
                .list_queued_outbound_intents(&group)
                .unwrap_or_else(|_| panic!("the queue is read"))
                .len()
        };
        targets.unkept.store(true, Ordering::Release);
        fold_effects(&rx, &alice.host, &reissued);
        assert_eq!(queued(&alice), 1, "taken back unheld");
        targets.unkept.store(false, Ordering::Release);
        fold_effects(&rx, &alice.host, &reissued);
        assert_eq!(queued(&alice), 0);
        assert_eq!(targets.removal_targets(&group), Some(vec![bob.id()]));
        drop(rx);
    }
}
