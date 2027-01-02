//! Opening the session: the store, the pass over it, then MDK's runtime.
//!
//! The order is the promise. The store is opened and migrated; Haven's pass
//! over it runs on the bare storage handle, while no runtime exists; only
//! then is the runtime opened over the same handle. Nothing here awaits, so
//! nothing here can advance a circle, drain or send: the runtime's calls
//! that do are all `async`, and reachable only through the host's guards,
//! which refuse a hold until the pass has finished ([`OpenPass::finish`]).

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use cgka_engine::canonicalization::CanonicalizationPolicy;
use cgka_engine::feature_registry::FeatureRegistry;
use cgka_engine::openmls_projection::{project_mls_message, OpenMlsContentKind};
use cgka_traits::app_components::{
    default_group_components, AppComponentId, GROUP_MESSAGE_RETENTION_COMPONENT_ID,
    NOSTR_ROUTING_COMPONENT_ID,
};
use cgka_traits::capabilities::{Capability, CapabilityRequirement, Feature, RequirementLevel};
use cgka_traits::engine::{GroupEvent, SendIntent};
use cgka_traits::engine_state::EpochState;
use cgka_traits::maintenance::{
    GroupEvolutionPhase, GroupEvolutionSemantic, PeriodicMaintenancePolicy,
};
use cgka_traits::message::{MessageState, StoredMessagePayload};
use cgka_traits::storage::{
    GroupStorage, MaintenanceStorage, MessageStorage, OutboundFanoutStorage, OutboundIntentStorage,
    StorageError, StorageResult,
};
use cgka_traits::{FanoutMlsState, FanoutTargetStatus, OutboundFanout};
use marmot_session::{
    AccountDeviceRuntime, AccountError, EntropySource, MonotonicClock, OsEntropy,
    ReInitAutoUpgradeTiers, SessionConfig, SystemMonotonicClock, SystemWallClock, WallClock,
};
use nostr::prelude::Keys;
use nostr_sdk::prelude::Client;
use storage_sqlite::{
    SqlCipherKey, SqliteAccountStorage, SqliteStorageOptions, StorageOpenProgress,
};
use transport_nostr_peeler::NostrInboxSealer;

use super::commit_notes::{ChangeNote, CommitNotes};
use super::host::{Held, HostParts, Runtime, SessionHost};
use super::key_packages::HavenKeyPackagePublisher;
use super::open_timings::{bucketed, MigrationBuckets};
use super::reads::SessionHeld;
use super::retention::RetentionBoundPeeler;
use super::signer::HavenIdentityProofSigner;
use super::storage::{LiveSessionGuard, StorageConfig};
use super::types::{EpochId, GroupId, MessageId, MlsGroup};
use super::{changes, key_packages};
use crate::nostr::error::NostrError;
use crate::relay::runtime_transport::{
    runtime_transport, HavenAdapter, HavenRouting, Offering, OneRelay, PublishGate, SendsLatch,
};
use crate::relay::send_pool::SendPool;

/// Group-message exporter label used by MDK's peeler
/// (`MLS-Exporter("marmot", "group-event", 32)`), for the Rule-5
/// exporter-secret retention test.
pub const DEFAULT_EXPORTER_LABEL: &str = "marmot/group-event";

/// The engine's past-epoch exporter-secret retention window (Rule 5).
/// Re-exported, not copied, so a gate pins the number the engine keeps keys
/// for; Haven does not override it.
pub use cgka_engine::DEFAULT_MAX_PAST_EPOCHS;

/// How many epochs past the group's tip an application message may be sealed
/// under and still be accepted (Rule 5): MDK's pinned convergence policy v1,
/// the only policy a session opens with.
#[must_use]
pub fn app_message_past_epoch_limit() -> u64 {
    CanonicalizationPolicy::default().app_message_past_epoch_limit
}

/// How far below its tip a group rewinds to converge a sibling branch, read
/// from the policy the session installs.
#[must_use]
pub fn max_rewind_commits() -> u64 {
    CanonicalizationPolicy::default()
        .convergence
        .max_rewind_commits
}

/// Why MDK is told to hold every post-quantum upgrade: Haven's circles stay
/// on the classical ciphersuite.
const POST_QUANTUM_HOLD: &str = "classical_only";

/// Why the session did not open. Fieldless: no MDK text is kept (Rule 15).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenError {
    /// Another live session holds this store (Security Rule 14).
    SessionHeld,
    /// The store did not open, a stopped migration included.
    StoreUnreadable,
    /// MDK's runtime did not open over the store.
    Engine,
    /// The store's key could not be read from the keyring.
    Keyring,
}

/// Where a slow open is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenProgress {
    /// The store is being migrated; `done` migrations have finished.
    Migrating {
        /// Migrations finished so far in this open.
        done: u32,
    },
    /// The store is open and the circles are being loaded.
    Hydrating,
}

/// Haven's durable record that this store's one-time upgrade pass finished.
pub trait UpgradeMarker: Send + Sync {
    /// Whether the pass has finished; `None` when that cannot be read.
    fn upgraded(&self) -> Option<bool>;
    /// Records that it finished. Returns whether the write landed.
    fn mark_upgraded(&self) -> bool;
}

/// A marker that lasts as long as the value does, for tests.
#[cfg(any(test, feature = "test-utils"))]
impl UpgradeMarker for AtomicBool {
    fn upgraded(&self) -> Option<bool> {
        Some(self.load(Ordering::Acquire))
    }

    fn mark_upgraded(&self) -> bool {
        self.store(true, Ordering::Release);
        true
    }
}

/// What a step of the pass is handed.
pub(super) struct PassCx<'a> {
    pub(super) store: &'a SqliteAccountStorage,
    pub(super) notes: &'a dyn CommitNotes,
    unasked: &'a Mutex<HashSet<GroupId>>,
}

/// One step of the pass: idempotent, on the storage handle alone.
pub(super) type Step = Box<dyn Fn(&PassCx<'_>) -> StorageResult<()> + Send + Sync>;

/// A step that reads what the open runtime holds. It is lent the runtime
/// shared, so it can send, advance and drain nothing.
pub(super) type OpenedStep = Box<dyn Fn(&PassCx<'_>, &Runtime) -> StorageResult<()> + Send + Sync>;

/// The steps of the pass, in the order they run.
pub(super) struct Passes {
    /// At every open, before the runtime reads the store.
    pub(super) every_open: Vec<Step>,
    /// Once per store, under the upgrade marker, before the runtime reads
    /// the store.
    pub(super) once: Vec<Step>,
    /// Once per store, under the upgrade marker, when the runtime is open.
    pub(super) once_opened: Vec<OpenedStep>,
}

impl Passes {
    fn production() -> Self {
        Self {
            every_open: vec![
                Box::new(|cx| changes::sweep_location_rows(cx.store)),
                Box::new(note_recordless_changes),
                Box::new(hand_back_every_parked_input),
            ],
            once: vec![
                // What the released build would have dropped at this open;
                // after it, a queued change is MDK's to make (K1.6).
                Box::new(|cx| changes::drop_queued_changes(cx.store, cx.notes)),
                Box::new(sweep_stale_fanouts),
                Box::new(clear_unrecorded_self_updates),
                // After it: the marks say which circle it tells.
                Box::new(end_repairs),
                // Again: the sweep can leave a commit with no record.
                Box::new(note_recordless_changes),
                Box::new(|cx| key_packages::upgrade_lifecycle_record(cx.store)),
            ],
            once_opened: vec![
                Box::new(drop_unstaged_records),
                // Last: only a record that still describes its circle's
                // pending commit is marked.
                Box::new(|cx, _| changes::mark_legacy_pending(cx.store, cx.notes)),
            ],
        }
    }
}

/// The pass over the store, and whether it is still owed.
pub(super) struct OpenPass {
    passes: Passes,
    marker: Arc<dyn UpgradeMarker>,
    owed: AtomicBool,
    /// The steps on the bare handle are done.
    swept: AtomicBool,
    /// Once-only steps changed the store after the runtime had read it.
    outrun: AtomicBool,
    unasked: Mutex<HashSet<GroupId>>,
}

impl OpenPass {
    fn new(passes: Passes, marker: Arc<dyn UpgradeMarker>) -> Self {
        Self {
            passes,
            marker,
            owed: AtomicBool::new(true),
            swept: AtomicBool::new(false),
            outrun: AtomicBool::new(false),
            unasked: Mutex::new(HashSet::new()),
        }
    }

    /// The steps on the bare handle, then, when the runtime is open, the
    /// steps that read it and the marker. The marker is written last: a pass
    /// that stopped anywhere runs its once-only steps again.
    fn run(
        &self,
        store: &SqliteAccountStorage,
        notes: &dyn CommitNotes,
        rt: Option<&Runtime>,
    ) -> StorageResult<()> {
        let cx = PassCx {
            store,
            notes,
            unasked: &self.unasked,
        };
        let unmarked = || StorageError::Backend(UNNOTED.to_owned());
        let upgraded = || self.marker.upgraded().ok_or_else(unmarked);
        if !self.swept.load(Ordering::Acquire) {
            for step in &self.passes.every_open {
                step(&cx)?;
            }
            if !upgraded()? {
                // What these change, a runtime that is already open has read.
                if rt.is_some() {
                    self.outrun.store(true, Ordering::Release);
                }
                for step in &self.passes.once {
                    step(&cx)?;
                }
            }
            self.swept.store(true, Ordering::Release);
        }
        let Some(rt) = rt else {
            return Ok(());
        };
        if !upgraded()? {
            for step in &self.passes.once_opened {
                step(&cx, rt)?;
            }
            if !self.marker.mark_upgraded() {
                return Err(unmarked());
            }
        }
        Ok(())
    }

    /// Runs the steps on the bare handle and returns whether they are done.
    /// Called by the open while no runtime exists; what it leaves undone,
    /// [`Self::finish`] owes.
    fn sweep(&self, store: &SqliteAccountStorage, notes: &dyn CommitNotes) -> bool {
        let swept = self.run(store, notes, None).is_ok();
        if !swept {
            log::warn!("[Open] the pass over the session's store is unfinished");
        }
        swept
    }

    /// Runs what is left of the pass if it is owed. Called by the open once
    /// the runtime exists, when the steps before it are done, and by the
    /// host at the start of every hold, with the lock held and before any
    /// runtime call of that hold.
    ///
    /// A session whose runtime read the store before the once-only steps
    /// changed it is handed no hold at all: the next open reads what they
    /// left.
    pub(super) fn finish(
        &self,
        store: &SqliteAccountStorage,
        notes: &dyn CommitNotes,
        rt: &Runtime,
    ) -> Result<(), Held> {
        if !self.owed.load(Ordering::Acquire) {
            return Ok(());
        }
        if self.run(store, notes, Some(rt)).is_err() {
            log::warn!("[Open] the pass over the session's store is unfinished");
            return Err(Held);
        }
        if self.outrun.load(Ordering::Acquire) {
            log::warn!("[Open] the pass finished late; the next open ends the hold");
            return Err(Held);
        }
        self.owed.store(false, Ordering::Release);
        Ok(())
    }

    pub(super) fn owed(&self) -> bool {
        self.owed.load(Ordering::Acquire)
    }

    /// Whether once-only steps changed the store after the runtime had read
    /// it: the one reason a session is opened anew in place.
    pub(super) fn outrun(&self) -> bool {
        self.outrun.load(Ordering::Acquire)
    }

    /// The steps on the bare handle again, as an open runs them, for a
    /// session about to be given another runtime.
    ///
    /// # Errors
    ///
    /// [`Held`] when a step failed: the pass is owed as it was.
    pub(super) fn sweep_again(
        &self,
        store: &SqliteAccountStorage,
        notes: &dyn CommitNotes,
    ) -> Result<(), Held> {
        self.swept.store(false, Ordering::Release);
        if self.sweep(store, notes) {
            Ok(())
        } else {
            Err(Held)
        }
    }

    /// The session's runtime was built over what the once-only steps left.
    pub(super) fn caught_up(&self) {
        self.outrun.store(false, Ordering::Release);
    }

    /// Reads from here on as a pass whose once-only steps ran behind the
    /// runtime.
    #[cfg(test)]
    pub(super) fn outrun_for_test(&self) {
        self.owed.store(true, Ordering::Release);
        self.outrun.store(true, Ordering::Release);
    }

    /// Why [`Self::finish`] refuses every hold, if it does.
    pub(super) fn held(&self) -> Option<SessionHeld> {
        if !self.owed() {
            None
        } else if self.outrun.load(Ordering::Acquire) {
            Some(SessionHeld::UntilReopened)
        } else {
            Some(SessionHeld::PassUnfinished)
        }
    }

    pub(super) fn take_unasked(&self, group: &GroupId) -> bool {
        self.unasked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(group)
    }
}

const UNNOTED: &str = "a change's outcome could not be recorded";

/// Ends every mark of a repair being staged, once
/// [`clear_unrecorded_self_updates`] has read them.
fn end_repairs(cx: &PassCx<'_>) -> StorageResult<()> {
    for group in cx.store.list_groups()? {
        if cx.notes.repair_marked(&group) != Some(false) {
            cx.notes.mark_repair(&group, false);
        }
    }
    Ok(())
}

/// The group's own commits still stored as sent, oldest first: each with the
/// epoch it was staged from and whether its exact signed event is stored.
fn own_sent_commits(
    store: &SqliteAccountStorage,
    group: &MlsGroup,
) -> StorageResult<Vec<(MessageId, u64, bool)>> {
    let floor = group.epoch.0.saturating_sub(1);
    let mut commits = Vec::new();
    for record in store.list_messages(&group.id, EpochId(floor))? {
        if record.state != MessageState::Sent {
            continue;
        }
        let Ok(payload) = StoredMessagePayload::decode(&record.payload) else {
            continue;
        };
        let source = payload
            .as_openmls_wire()
            .and_then(|wire| project_mls_message(&wire.payload).ok())
            .filter(|projection| projection.kind == OpenMlsContentKind::Commit)
            .and_then(|projection| projection.source_epoch);
        if let Some(source) = source.filter(|source| *source >= floor) {
            commits.push((record.id, source, payload.as_exact_transport().is_some()));
        }
    }
    Ok(commits)
}

fn never_attempted(fanout: &OutboundFanout) -> bool {
    !fanout.possible_exposure()
        && fanout
            .target_statuses()
            .iter()
            .all(|status| *status == FanoutTargetStatus::NotAttempted)
}

/// Settles the fanout records an earlier version left, before the runtime
/// reads them.
///
/// The runtime restores a circle's pending commit from its pending record
/// and sends what the record holds. A pending record is therefore kept only
/// when it names the newest commit of this device's the circle still stores
/// as sent; any other is removed, or kept as confirmed when its commit was
/// applied by another path. A rollback an earlier session began is said and
/// its record removed. What cannot be said durably is not removed: the pass
/// stops, and is run again (tracker T-STALE-FANOUT).
fn sweep_stale_fanouts(cx: &PassCx<'_>) -> StorageResult<()> {
    let unnoted = || StorageError::Backend(UNNOTED.to_owned());
    for fanout in cx.store.list_outbound_fanouts()? {
        match fanout.mls_state() {
            FanoutMlsState::RolledBack => {
                if let Some(group) = fanout.group_id() {
                    if !cx.notes.note(group, undone_note(cx.notes, group)) {
                        return Err(unnoted());
                    }
                }
                cx.store.delete_outbound_fanout(fanout.message_id())?;
                log::info!("[Open] a rollback an earlier session began was finished");
            }
            FanoutMlsState::Pending(_) => {
                let Some(group) = fanout.group_id() else {
                    continue;
                };
                let origin = fanout.pending_origin_message_id();
                let newest = match cx.store.get_group(group) {
                    Ok(record) => own_sent_commits(cx.store, &record)?
                        .pop()
                        .map(|(id, _, _)| id),
                    Err(StorageError::NotFound) => None,
                    Err(e) => return Err(e),
                };
                if newest.as_ref() == origin {
                    continue;
                }
                let state = match origin {
                    Some(origin) => match cx.store.get_message(origin) {
                        Ok(record) => Some(record.state),
                        Err(StorageError::NotFound) => None,
                        Err(e) => return Err(e),
                    },
                    None => None,
                };
                // A commit a relay may hold that ended for good without
                // being applied.
                let ended_for_good = matches!(
                    state,
                    Some(MessageState::EpochInvalidated | MessageState::Failed)
                );
                if ended_for_good
                    && !never_attempted(&fanout)
                    && !cx.notes.note(group, ChangeNote::MayBeOutOfStep)
                {
                    return Err(unnoted());
                }
                let mut confirmed = fanout.clone();
                if state == Some(MessageState::Processed)
                    && confirmed.mark_mls_confirmed().unwrap_or(false)
                {
                    cx.store.put_outbound_fanout(&confirmed)?;
                    log::info!("[Open] a pending record whose commit was applied was kept");
                } else {
                    cx.store.delete_outbound_fanout(fanout.message_id())?;
                    log::warn!(
                        "[Open] a pending record that describes no staged commit was removed"
                    );
                }
            }
            FanoutMlsState::Confirmed | FanoutMlsState::NotApplicable => {}
        }
    }
    Ok(())
}

/// What a circle is told of a recorded commit of its own that was undone.
fn undone_note(notes: &dyn CommitNotes, group: &GroupId) -> ChangeNote {
    if notes.removes_nobody(group) {
        ChangeNote::ChangeUndone
    } else {
        ChangeNote::RemovalUndone
    }
}

/// Removes each pending record the runtime holds no staged commit for.
///
/// The runtime sends what a pending record holds and then resolves the
/// commit it names. Only the open runtime can say whether that commit is
/// still staged, so the record of one that is not goes here, before any
/// hold can advance its circle: told as undone when no attempt at it was
/// ever begun, and as a circle that may be out of step when a relay may
/// hold it.
fn drop_unstaged_records(cx: &PassCx<'_>, rt: &Runtime) -> StorageResult<()> {
    for fanout in cx.store.list_outbound_fanouts()? {
        let (FanoutMlsState::Pending(pending), Some(group)) =
            (fanout.mls_state(), fanout.group_id())
        else {
            continue;
        };
        if matches!(
            rt.epoch_state(group),
            Some(EpochState::PendingPublish(staged)) if staged.pending_ref() == pending
        ) {
            continue;
        }
        let note = if never_attempted(&fanout) {
            undone_note(cx.notes, group)
        } else {
            ChangeNote::MayBeOutOfStep
        };
        if !cx.notes.note(group, note) {
            return Err(StorageError::Backend(UNNOTED.to_owned()));
        }
        cx.store.delete_outbound_fanout(fanout.message_id())?;
        log::warn!("[Open] a pending record with no commit staged behind it was removed");
    }
    Ok(())
}

/// Clears a self-update an earlier version left staged with no record, and
/// says so to its circle unless nobody had asked for it.
fn clear_unrecorded_self_updates(cx: &PassCx<'_>) -> StorageResult<()> {
    let recorded: HashSet<MessageId> = cx
        .store
        .list_outbound_fanouts()?
        .iter()
        .filter(|fanout| matches!(fanout.mls_state(), FanoutMlsState::Pending(_)))
        .filter_map(|fanout| fanout.pending_origin_message_id().cloned())
        .collect();
    for evolution in cx.store.list_group_evolutions()? {
        let orphan = matches!(
            evolution.semantic,
            GroupEvolutionSemantic::SelfUpdate { .. }
        ) && !matches!(
            evolution.phase,
            GroupEvolutionPhase::Confirmed | GroupEvolutionPhase::SupersededByConvergence
        ) && evolution
            .signed_message_id
            .as_ref()
            .is_none_or(|signed| !recorded.contains(signed));
        if !orphan {
            continue;
        }
        if cx.notes.repair_marked(&evolution.group_id) == Some(false) {
            cx.unasked
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(evolution.group_id.clone());
        } else if !cx.notes.note(&evolution.group_id, ChangeNote::ChangeUndone) {
            return Err(StorageError::Backend(UNNOTED.to_owned()));
        }
        cx.store.delete_group_evolution(&evolution.id)?;
        log::info!("[Open] a self-update left with no record was cleared");
    }
    Ok(())
}

/// Says, for each circle left with a commit of this device's staged and no
/// record, that the change was not made: by an earlier version, or by a
/// process killed between the staging and the record. Noting is idempotent,
/// so it runs at every open.
///
/// With no record the runtime sends nothing for such a commit, so the change
/// never reaches the circle. A removal the circle's epoch is waiting on is
/// not told here: the session reads it as unsent at every open
/// ([`super::UnsentRemoval`]), and holds the circle's locations until it is
/// asked again. A circle whose record the sweep kept is the runtime's to
/// finish, and one whose store cannot be read is left to the reads, which
/// show it unread (tracker T-KILL-WINDOW).
fn note_recordless_changes(cx: &PassCx<'_>) -> StorageResult<()> {
    let recorded: HashSet<GroupId> = cx
        .store
        .list_outbound_fanouts()?
        .iter()
        .filter(|fanout| matches!(fanout.mls_state(), FanoutMlsState::Pending(_)))
        .filter_map(|fanout| fanout.group_id().cloned())
        .collect();
    for group_id in cx.store.list_groups()? {
        if recorded.contains(&group_id) {
            continue;
        }
        match recordless_change(cx.store, &group_id) {
            Ok(true) => {
                cx.notes.note(&group_id, ChangeNote::ChangeUndone);
            }
            Ok(false) => {}
            Err(_) => {
                log::warn!("[Open] a circle could not be read for a change left unsent");
            }
        }
    }
    Ok(())
}

/// Hands back what arrived for every circle behind a commit of this
/// device's ([`hand_back_parked_input`]), however the session that took it
/// in ended. A circle whose store cannot be read holds back no other: its
/// seal asks again.
fn hand_back_every_parked_input(cx: &PassCx<'_>) -> StorageResult<()> {
    for group in cx.store.list_groups()? {
        if hand_back_parked_input(cx.store, &group).is_err() {
            log::warn!("[Open] a circle could not be read for input left unread");
        }
    }
    Ok(())
}

/// Has the runtime read, at the circle's next advance, every event parked
/// raw behind a commit of this device's; returns whether there was any.
///
/// MDK reads such an event when the commit resolves, and only its memory
/// says one is still owed that read (tracker `T-PARKED-REPLAY`). Stated as
/// input that waits for its keys, as MDK states a raw event it could not
/// open, it is read by any advance, holds the circle's seals until then, and
/// is taken in again if a relay redelivers it; a commit that still stands
/// reads it when it resolves, in the order it arrived. A copy that ended
/// keeps its rows: they wait for a Welcome.
pub(super) fn hand_back_parked_input(
    store: &SqliteAccountStorage,
    group: &GroupId,
) -> StorageResult<bool> {
    let record = store.get_group(group)?;
    if record.is_terminal() || record.unrecoverable {
        return Ok(false);
    }
    let mut any = false;
    for row in store.list_messages_in_states(group, &[MessageState::Retryable], EpochId(0))? {
        let raw = StoredMessagePayload::decode(&row.payload)
            .is_ok_and(|payload| payload.as_raw_transport().is_some());
        if raw {
            store.update_message_state(&row.id, MessageState::PeelDeferred)?;
            any = true;
        }
    }
    Ok(any)
}

/// Whether the circle holds one commit of this device's, staged with no
/// record, that is not a removal its epoch is waiting on.
fn recordless_change(store: &SqliteAccountStorage, group_id: &GroupId) -> StorageResult<bool> {
    let group = store.get_group(group_id)?;
    if group.is_terminal() || group.unrecoverable {
        return Ok(false);
    }
    let mut unresolved = own_sent_commits(store, &group)?;
    let Some((origin, source, exact)) = unresolved.pop() else {
        return Ok(false);
    };
    // Exactly one, stored with its signed event, or nothing says which
    // commit the circle is waiting on.
    if !unresolved.is_empty() || !exact {
        return Ok(false);
    }
    Ok(store.own_commit_intent(&origin)?.is_some_and(|intent| {
        source != group.epoch.0 || !matches!(intent.intent, SendIntent::RemoveMembers { .. })
    }))
}

/// What the first hold of `rt` would have been told its open cleared, for a
/// runtime no hold is ever granted of.
///
/// A runtime's open clears the commit of this device's it finds staged with
/// no record, whatever else the circle stores, unless the commit carries a
/// removal, and names it only in what it hands its next drain (`cgka-engine`
/// `engine.rs`, the hydration's `PendingCommitRecovered`). What that leaves
/// is read from the store, for the circles `rt` holds settled: the newest
/// commit the circle stores as sent ([`cleared_commit`]). A circle that
/// cannot be read is left out.
pub(super) fn cleared_at_open(store: &SqliteAccountStorage, rt: &Runtime) -> Vec<GroupEvent> {
    let (Ok(fanouts), Ok(groups)) = (store.list_outbound_fanouts(), store.list_groups()) else {
        return Vec::new();
    };
    let recorded: HashSet<&GroupId> = fanouts
        .iter()
        .filter(|fanout| matches!(fanout.mls_state(), FanoutMlsState::Pending(_)))
        .filter_map(OutboundFanout::group_id)
        .collect();
    groups
        .into_iter()
        .filter(|group_id| !recorded.contains(group_id))
        .filter(|group_id| matches!(cleared_commit(store, group_id), Ok(true)))
        .filter_map(|group_id| match rt.epoch_state(&group_id) {
            Some(EpochState::Stable { epoch }) => Some(GroupEvent::PendingCommitRecovered {
                group_id,
                recovered_epoch: epoch,
            }),
            _ => None,
        })
        .collect()
}

/// Whether the newest commit of this device's the circle stores as sent was
/// staged from the epoch the circle is at and is not a removal: one that
/// was never applied, and that an open with no record of it clears. Only
/// the newest can have been staged at the open, a commit being staged only
/// where none is; one stored without its signed event, or beside earlier
/// ones, is cleared like any other. A removal is left staged, and read as
/// [`super::UnsentRemoval`].
fn cleared_commit(store: &SqliteAccountStorage, group_id: &GroupId) -> StorageResult<bool> {
    let group = store.get_group(group_id)?;
    if group.is_terminal() || group.unrecoverable {
        return Ok(false);
    }
    let Some((newest, source, _)) = own_sent_commits(store, &group)?.pop() else {
        return Ok(false);
    };
    Ok(source == group.epoch.0
        && !store
            .own_commit_intent(&newest)?
            .is_some_and(|intent| matches!(intent.intent, SendIntent::RemoveMembers { .. })))
}

/// The app components Haven's circles carry beyond MDK's defaults.
fn haven_app_components() -> BTreeSet<AppComponentId> {
    let mut components = default_group_components();
    components.insert(NOSTR_ROUTING_COMPONENT_ID);
    components.insert(GROUP_MESSAGE_RETENTION_COMPONENT_ID);
    components
}

/// MDK's feature registry starts empty; a circle requires `SelfRemove`
/// (tracker T-FEATURE-REGISTRY).
fn self_remove_feature_registry() -> FeatureRegistry {
    let mut registry = FeatureRegistry::new();
    registry.register(
        Feature("self-remove"),
        CapabilityRequirement {
            requires: Capability::Proposal(10),
            level: RequirementLevel::Required,
            description: "MIP-03 SelfRemove",
        },
    );
    registry
}

/// Everything one open is made from.
struct Opening<'a> {
    db_path: PathBuf,
    key: SqlCipherKey,
    /// `None` opens as production does: MDK's default options, observed.
    options: Option<SqliteStorageOptions>,
    keys: &'a Keys,
    client: Client,
    latch: Arc<SendsLatch>,
    notes: Arc<dyn CommitNotes>,
    marker: Arc<dyn UpgradeMarker>,
    passes: Passes,
    wall: Arc<dyn WallClock>,
    uptime: Arc<dyn MonotonicClock>,
    entropy: Arc<dyn EntropySource>,
    #[cfg(any(test, feature = "test-utils"))]
    relay_map: Option<crate::test_seams::RelayMap>,
    #[cfg(any(test, feature = "test-utils"))]
    convergence: Option<Arc<dyn cgka_engine::ConvergenceClock>>,
    progress: &'a dyn Fn(OpenProgress),
}

/// What a test opens a session with: a fixed store key in place of the
/// keyring's, and its own clocks and entropy.
#[cfg(any(test, feature = "test-utils"))]
pub struct TestOpening<'a> {
    /// The store file.
    pub db_path: PathBuf,
    /// The store's key.
    pub key: SqlCipherKey,
    /// The identity.
    pub keys: &'a Keys,
    /// The verified publish client.
    pub client: Client,
    /// The latch that ends background sends.
    pub latch: Arc<SendsLatch>,
    /// Where what is kept per circle is stored.
    pub notes: Arc<dyn CommitNotes>,
    /// The upgrade marker.
    pub marker: Arc<dyn UpgradeMarker>,
    /// The entropy source.
    pub entropy: Arc<dyn EntropySource>,
    /// What a test may set besides: its clocks and its relay map.
    pub options: TestOpenOptions,
}

/// What a test sets of the session it opens, each the system's by default.
///
/// Its clocks and its relay map, and the place to add a further one: a caller
/// names only what it sets, over [`Self::default`], so a new field changes no
/// call site.
/// (The attribute holds the integration tests and the other crates to that.)
#[non_exhaustive]
#[cfg(any(test, feature = "test-utils"))]
pub struct TestOpenOptions {
    /// The wall clock.
    pub wall: Arc<dyn WallClock>,
    /// The monotonic clock.
    pub uptime: Arc<dyn MonotonicClock>,
    /// MDK's convergence clock; `None` for the system's.
    pub convergence: Option<Arc<dyn cgka_engine::ConvergenceClock>>,
    /// Where the session's sends dial each relay; `None` for the relay's own
    /// address. What is kept per relay stays under that address.
    pub relay_map: Option<crate::test_seams::RelayMap>,
}

/// The system's.
#[cfg(any(test, feature = "test-utils"))]
impl Default for TestOpenOptions {
    fn default() -> Self {
        Self {
            wall: Arc::new(SystemWallClock),
            uptime: Arc::new(SystemMonotonicClock::default()),
            convergence: None,
            relay_map: None,
        }
    }
}

impl SessionHost {
    /// Opens the account's one session over the store in `data_dir`.
    ///
    /// `client` is the verified publish client, and `latch` the process's one
    /// [`SendsLatch`]. `notes` is where what is kept
    /// per circle about its commits is stored, and `marker` where the
    /// one-time upgrade pass is recorded as finished; both are handed over
    /// here because the pass has things to say before the runtime opens.
    ///
    /// A pass that could not finish does not fail the open: the session
    /// opens for reads, and every hold is refused until one finishes it.
    ///
    /// # Errors
    ///
    /// [`OpenError`], each arm a different remedy.
    pub fn open(
        data_dir: &Path,
        keys: &Keys,
        client: Client,
        latch: Arc<SendsLatch>,
        notes: Arc<dyn CommitNotes>,
        marker: Arc<dyn UpgradeMarker>,
        progress: &dyn Fn(OpenProgress),
    ) -> Result<Self, OpenError> {
        std::fs::create_dir_all(data_dir).map_err(|_| OpenError::StoreUnreadable)?;
        let config = StorageConfig::new(data_dir);
        let key = config.sqlcipher_key().map_err(|_| OpenError::Keyring)?;
        open_host(Opening {
            db_path: config.database_path(),
            key,
            options: None,
            keys,
            client,
            latch,
            notes,
            marker,
            passes: Passes::production(),
            wall: Arc::new(SystemWallClock),
            uptime: Arc::new(SystemMonotonicClock::default()),
            // The operating system's, and no parameter of this function can
            // name another.
            entropy: Arc::new(OsEntropy),
            #[cfg(any(test, feature = "test-utils"))]
            relay_map: None,
            #[cfg(any(test, feature = "test-utils"))]
            convergence: None,
            progress,
        })
    }

    /// [`Self::open`] over a store with a fixed key, with the caller's
    /// clocks and entropy.
    ///
    /// # Errors
    ///
    /// As [`Self::open`].
    #[cfg(any(test, feature = "test-utils"))]
    pub fn open_for_test(opening: TestOpening<'_>) -> Result<Self, OpenError> {
        Self::open_with_passes(opening, Passes::production())
    }

    /// [`Self::open_for_test`] on MDK's own storage options, as
    /// [`Self::open`] opens a store.
    ///
    /// # Errors
    ///
    /// As [`Self::open`].
    #[cfg(any(test, feature = "test-utils"))]
    pub(crate) fn open_as_shipped_for_test(opening: TestOpening<'_>) -> Result<Self, OpenError> {
        Self::open_on(opening, Passes::production(), None)
    }

    /// Opens a session over a fixed-key store in `data_dir`, keeping what is
    /// noted per circle, and the upgrade marker, only as long as the session
    /// lasts. Tests only: no platform keyring is needed.
    ///
    /// # Errors
    ///
    /// As [`Self::open`].
    #[cfg(any(test, feature = "test-utils"))]
    pub fn open_unencrypted(
        data_dir: &Path,
        keys: &Keys,
        client: Client,
    ) -> Result<Self, OpenError> {
        std::fs::create_dir_all(data_dir).map_err(|_| OpenError::StoreUnreadable)?;
        Self::open_for_test(TestOpening {
            db_path: StorageConfig::new(data_dir).database_path(),
            key: StorageConfig::test_sqlcipher_key().map_err(|_| OpenError::Keyring)?,
            keys,
            client,
            latch: Arc::default(),
            notes: Arc::new(super::commit_notes::InMemoryCommitNotes::default()),
            marker: Arc::new(AtomicBool::new(false)),
            entropy: Arc::new(OsEntropy),
            options: TestOpenOptions::default(),
        })
    }

    /// [`Self::open`] as shipped — the keyring's key and MDK's own storage
    /// options — keeping what is noted per circle, and the upgrade marker,
    /// only as long as the session lasts.
    ///
    /// # Errors
    ///
    /// As [`Self::open`].
    #[cfg(any(test, feature = "test-utils"))]
    pub fn open_keyed_for_test(
        data_dir: &Path,
        keys: &Keys,
        client: Client,
    ) -> Result<Self, OpenError> {
        Self::open_keyed_reporting_for_test(data_dir, keys, client, &|_| {})
    }

    /// [`Self::open_keyed_for_test`], its migration and its loading reported
    /// to `progress` as [`Self::open`] reports them.
    ///
    /// # Errors
    ///
    /// As [`Self::open`].
    #[cfg(any(test, feature = "test-utils"))]
    pub fn open_keyed_reporting_for_test(
        data_dir: &Path,
        keys: &Keys,
        client: Client,
        progress: &dyn Fn(OpenProgress),
    ) -> Result<Self, OpenError> {
        Self::open(
            data_dir,
            keys,
            client,
            Arc::default(),
            Arc::new(super::commit_notes::InMemoryCommitNotes::default()),
            Arc::new(AtomicBool::new(false)),
            progress,
        )
    }

    #[cfg(any(test, feature = "test-utils"))]
    pub(super) fn open_with_passes(
        opening: TestOpening<'_>,
        passes: Passes,
    ) -> Result<Self, OpenError> {
        Self::open_on(opening, passes, Some(StorageConfig::test_storage_options()))
    }

    #[cfg(any(test, feature = "test-utils"))]
    fn open_on(
        opening: TestOpening<'_>,
        passes: Passes,
        options: Option<SqliteStorageOptions>,
    ) -> Result<Self, OpenError> {
        open_host(Opening {
            db_path: opening.db_path,
            key: opening.key,
            options,
            keys: opening.keys,
            client: opening.client,
            latch: opening.latch,
            notes: opening.notes,
            marker: opening.marker,
            passes,
            wall: opening.options.wall,
            uptime: opening.options.uptime,
            entropy: opening.entropy,
            relay_map: opening.options.relay_map,
            convergence: opening.options.convergence,
            progress: &|_| {},
        })
    }
}

/// The one function that opens the store and MDK's runtime.
fn open_host(o: Opening<'_>) -> Result<SessionHost, OpenError> {
    crate::sqlcipher_init::ensure().map_err(|_| OpenError::StoreUnreadable)?;
    // Rule 14: before any open of the file, so a refused second open never
    // touches it.
    let live = LiveSessionGuard::acquire(&o.db_path).map_err(|e| match e {
        NostrError::SessionBusy => OpenError::SessionHeld,
        _ => OpenError::StoreUnreadable,
    })?;
    let started = std::time::Instant::now();
    let storage = match o.options {
        None => {
            let done = std::cell::Cell::new(0_u32);
            SqliteAccountStorage::open_encrypted_observed(&o.db_path, &o.key, &|step| {
                if let StorageOpenProgress::MigrationFinished { success: true, .. } = step {
                    done.set(done.get().saturating_add(1));
                    (o.progress)(OpenProgress::Migrating { done: done.get() });
                }
            })
        }
        Some(options) => {
            SqliteAccountStorage::open_encrypted_with_options(&o.db_path, &o.key, options)
        }
    }
    .map_err(|_| OpenError::StoreUnreadable)?;
    let opened_in = started.elapsed();
    let migration = MigrationBuckets::of(storage.migration_summary());
    (o.progress)(OpenProgress::Hydrating);

    // On the bare handle, while no runtime exists. Unfinished, it is owed:
    // the session opens for reads and every hold runs it again first.
    let pass = OpenPass::new(o.passes, o.marker);
    let swept = pass.sweep(&storage, o.notes.as_ref());

    let identity = o.keys.public_key();
    let keys = Arc::new(o.keys.clone());
    let sealer = Arc::new(NostrInboxSealer::new(
        Arc::clone(&keys) as _,
        Arc::clone(&o.wall),
    ));
    let transport = runtime_transport(
        o.client,
        storage.clone(),
        Arc::clone(&o.notes),
        Arc::clone(&o.wall),
        Arc::clone(&o.uptime),
        o.latch,
    );
    // Before the runtime exists, so before its first send. The pool outlives
    // a session opened anew in place, and its map with it.
    #[cfg(any(test, feature = "test-utils"))]
    if let Some(map) = o.relay_map {
        transport.relay.pool.dial_through(map);
    }
    let parts = RuntimeParts {
        keys,
        sealer: Arc::clone(&sealer),
        adapter: transport.adapter,
        routing: transport.routing.clone(),
        gate: Arc::clone(&transport.gate),
        relay: transport.relay,
        opened_in,
        wall: o.wall,
        uptime: Arc::clone(&o.uptime),
        entropy: o.entropy,
    };
    let config = session_config(&parts, &storage);
    // Where a test moves MDK's convergence clock; a session opened anew in
    // place runs on MDK's own.
    #[cfg(any(test, feature = "test-utils"))]
    let config = match o.convergence {
        Some(clock) => config.convergence_clock_for_test(clock),
        None => config,
    };
    let runtime = build_runtime(&parts, config)?;

    // The steps that read the runtime, and the marker: before the session
    // exists, so before anything can advance or drain it.
    if swept {
        let _ = pass.finish(&storage, o.notes.as_ref(), &runtime);
    }

    let open_timings = bucketed(runtime.open_timings());
    Ok(SessionHost::assemble(HostParts {
        runtime,
        parts,
        store: storage,
        sealer,
        gate: transport.gate,
        routing: transport.routing,
        identity,
        notes: o.notes,
        pass,
        uptime: o.uptime,
        open_timings,
        migration,
        live,
    }))
}

/// What a runtime over the session's store is built from, kept by the host
/// for as long as the session lasts ([`SessionHost::reopen_if_outrun`]).
///
/// **No `Debug`**: it holds the identity's keys and the publish client.
pub(super) struct RuntimeParts {
    /// The sealer's own handle on the identity's keys: the session keeps no
    /// other.
    keys: Arc<Keys>,
    sealer: Arc<NostrInboxSealer>,
    adapter: HavenAdapter,
    routing: HavenRouting,
    gate: Arc<PublishGate>,
    relay: Arc<OneRelay>,
    opened_in: Duration,
    wall: Arc<dyn WallClock>,
    uptime: Arc<dyn MonotonicClock>,
    entropy: Arc<dyn EntropySource>,
}

impl RuntimeParts {
    /// The wall clock every runtime over the store reads.
    pub(super) fn wall(&self) -> &Arc<dyn WallClock> {
        &self.wall
    }

    /// The pool every runtime over the store sends on.
    pub(super) fn send_pool(&self) -> &Arc<SendPool> {
        &self.relay.pool
    }

    /// The relay a pass is offering the `KeyPackage` to.
    pub(super) fn offering(&self) -> &Arc<Offering> {
        &self.relay.offering
    }
}

/// What a runtime of this session is configured with, over `storage`.
pub(super) fn session_config(
    parts: &RuntimeParts,
    storage: &SqliteAccountStorage,
) -> SessionConfig {
    SessionConfig::with_storage(
        storage.clone(),
        parts.opened_in,
        parts.keys.public_key().to_bytes().to_vec(),
        Box::new(RetentionBoundPeeler::default()),
        Arc::clone(&parts.sealer) as _,
    )
    .account_identity_proof_signer(HavenIdentityProofSigner::arc(&parts.keys))
    .supported_app_components(haven_app_components())
    .feature_registry(self_remove_feature_registry())
    .maintenance_sources(Arc::clone(&parts.wall), Arc::clone(&parts.entropy))
}

/// Builds MDK's runtime from `config`: the one place a runtime is made, at
/// the open and when a session is opened anew in place, so each holds the
/// three settings.
pub(super) fn build_runtime(
    parts: &RuntimeParts,
    config: SessionConfig,
) -> Result<Runtime, OpenError> {
    let publisher = HavenKeyPackagePublisher::new(
        &parts.keys,
        Arc::clone(&parts.gate),
        Arc::clone(&parts.relay),
    );
    let (adapter, routing) = (parts.adapter.clone(), parts.routing.clone());
    let mut runtime: Runtime = AccountDeviceRuntime::open(config, move || {
        Ok::<_, AccountError>((adapter, routing, publisher))
    })
    .map_err(|_| OpenError::Engine)?
    .with_maintenance_sources(
        Arc::clone(&parts.wall),
        Arc::clone(&parts.uptime),
        Arc::clone(&parts.entropy),
    );

    // On every runtime. The policy is stored; the two below are held in
    // memory only and default to on. Maintenance is never paused: a pass is
    // kept out of a background hold by where it can be called from, and an
    // unpaused pass would answer a reinit request unless both are set.
    runtime
        .set_periodic_maintenance_policy(PeriodicMaintenancePolicy::Disabled)
        .map_err(|_| OpenError::Engine)?;
    runtime.set_reinit_auto_upgrade_tiers(ReInitAutoUpgradeTiers {
        direct_messages: false,
        multi_member_groups: false,
    });
    runtime.set_post_quantum_upgrade_hold(Some(POST_QUANTUM_HOLD));
    Ok(runtime)
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::cell::RefCell;
    use std::rc::Rc;

    use cgka_engine::canonicalization::V1_APP_MESSAGE_PAST_EPOCH_LIMIT;
    use cgka_traits::app_components::GROUP_REINIT_COMPONENT_ID;
    use cgka_traits::maintenance::{DurableGroupEvolution, MaintenanceTrigger};
    use cgka_traits::TransportEndpoint;

    use crate::nostr::mls::commit_notes::InMemoryCommitNotes;
    use crate::nostr::mls::host::tests::{
        client, pending_record, shipped, watch_reopening, Party, WallAhead, RELAY_HOST,
    };
    use crate::nostr::mls::host::{NotMade, SealHeld, Standing};
    use crate::nostr::mls::reads::{CommitStanding, GroupReads};
    use crate::nostr::mls::storage::{
        corrupt_group_record_for_test, set_table_read_fault_for_test,
    };
    use crate::relay::fanout::DriveMode;
    use crate::relay::runtime_transport::CallTally;

    /// What the steps and the marker did, in the order they did it.
    type Trail = Arc<Mutex<Vec<&'static str>>>;

    fn trail_of(trail: &Trail) -> Vec<&'static str> {
        std::mem::take(&mut *trail.lock().expect("the trail"))
    }

    /// A step that leaves its name on the trail and fails while `failing`
    /// is set.
    fn step(trail: &Trail, name: &'static str, failing: Option<&Arc<AtomicBool>>) -> Step {
        let (trail, failing) = (Arc::clone(trail), failing.cloned());
        Box::new(move |_| {
            trail.lock().expect("the trail").push(name);
            if failing
                .as_ref()
                .is_some_and(|failing| failing.load(Ordering::Acquire))
            {
                return Err(StorageError::Busy("the step is made to fail".to_owned()));
            }
            Ok(())
        })
    }

    /// [`step`], for a step that is lent the open runtime.
    fn opened_step(trail: &Trail, name: &'static str) -> OpenedStep {
        let on_the_handle = step(trail, name, None);
        Box::new(move |cx, _| on_the_handle(cx))
    }

    /// A marker that outlives a session, leaves its writes on the trail, and
    /// can be made unreadable or unwritable.
    struct Marker {
        trail: Trail,
        set: AtomicBool,
        unreadable: AtomicBool,
        unwritable: AtomicBool,
    }

    impl Marker {
        fn new(trail: &Trail) -> Arc<Self> {
            Arc::new(Self {
                trail: Arc::clone(trail),
                set: AtomicBool::new(false),
                unreadable: AtomicBool::new(false),
                unwritable: AtomicBool::new(false),
            })
        }

        fn is_set(&self) -> bool {
            self.set.load(Ordering::Acquire)
        }
    }

    impl UpgradeMarker for Marker {
        fn upgraded(&self) -> Option<bool> {
            (!self.unreadable.load(Ordering::Acquire)).then(|| self.is_set())
        }

        fn mark_upgraded(&self) -> bool {
            if self.unwritable.load(Ordering::Acquire) {
                return false;
            }
            self.trail.lock().expect("the trail").push("marker");
            self.set.store(true, Ordering::Release);
            true
        }
    }

    fn opening<'a>(dir: &Path, keys: &'a Keys, marker: Arc<dyn UpgradeMarker>) -> TestOpening<'a> {
        std::fs::create_dir_all(dir).expect("a directory");
        TestOpening {
            db_path: StorageConfig::new(dir).database_path(),
            key: StorageConfig::test_sqlcipher_key().expect("the test key"),
            keys,
            client: client(),
            latch: Arc::default(),
            notes: Arc::new(InMemoryCommitNotes::default()),
            marker,
            entropy: Arc::new(OsEntropy),
            options: TestOpenOptions::default(),
        }
    }

    fn passes(trail: &Trail, once_fails: Option<&Arc<AtomicBool>>) -> Passes {
        Passes {
            every_open: vec![step(trail, "every-1", None), step(trail, "every-2", None)],
            once: vec![
                step(trail, "once-1", None),
                step(trail, "once-2", once_fails),
                step(trail, "once-3", None),
            ],
            once_opened: vec![opened_step(trail, "opened-1")],
        }
    }

    /// Every way to the runtime's `&mut` half is refused, the gate was never
    /// opened, and the reads answer.
    fn assert_held_for_everything_but_reads(host: &SessionHost) {
        assert!(host.open_pass_unfinished());
        assert!(matches!(host.try_receive(DriveMode::FinishOnly), Err(Held)));
        assert!(matches!(host.try_receive(DriveMode::Full), Err(Held)));
        assert_eq!(host.gate().mode(), None, "a refused hold opened the gate");
        assert!(host.read_groups(|groups| groups.live_group_ids().is_empty()));
    }

    #[tokio::test]
    async fn the_once_only_steps_run_once_and_the_every_open_steps_at_every_open() {
        let dir = tempfile::TempDir::new().expect("a directory");
        let keys = Keys::generate();
        let trail = Trail::default();
        let marker = Marker::new(&trail);

        let first = SessionHost::open_with_passes(
            opening(dir.path(), &keys, marker.clone()),
            passes(&trail, None),
        )
        .expect("the session opens");
        assert_eq!(
            trail_of(&trail),
            ["every-1", "every-2", "once-1", "once-2", "once-3", "opened-1", "marker"],
            "the marker is written after the last once-only step"
        );
        assert!(!first.open_pass_unfinished());
        assert!(first.receive(DriveMode::FinishOnly).await.is_ok());
        assert!(trail_of(&trail).is_empty(), "a finished pass ran again");
        drop(first);

        for _ in 0..2 {
            let again = SessionHost::open_with_passes(
                opening(dir.path(), &keys, marker.clone()),
                passes(&trail, None),
            )
            .expect("the session opens again");
            assert_eq!(trail_of(&trail), ["every-1", "every-2"]);
            assert!(!again.open_pass_unfinished());
        }
    }

    #[tokio::test]
    async fn a_once_only_step_that_fails_leaves_the_marker_unset_and_every_hold_refused() {
        let dir = tempfile::TempDir::new().expect("a directory");
        let keys = Keys::generate();
        let trail = Trail::default();
        let marker = Marker::new(&trail);
        let failing = Arc::new(AtomicBool::new(true));

        let host = SessionHost::open_with_passes(
            opening(dir.path(), &keys, marker.clone()),
            passes(&trail, Some(&failing)),
        )
        .expect("a pass that did not finish does not fail the open");
        assert_eq!(
            trail_of(&trail),
            ["every-1", "every-2", "once-1", "once-2"],
            "the pass went on past the step that failed"
        );
        assert!(!marker.is_set());
        assert_eq!(host.session_held(), Some(SessionHeld::PassUnfinished));
        assert_held_for_everything_but_reads(&host);
        // The hold asked for ran the once-only steps again, over a store the
        // runtime had read: however the pass ends, this session is done.
        assert_eq!(host.session_held(), Some(SessionHeld::UntilReopened));
        assert!(matches!(
            host.receive(DriveMode::FinishOnly).await,
            Err(Held)
        ));
        assert!(matches!(host.drive().await, Err(Held)));
        assert!(!marker.is_set(), "a refused hold wrote the marker");
        assert_eq!(
            host.reading()
                .await
                .expect("a runtime")
                .self_id()
                .as_slice(),
            keys.public_key().as_bytes()
        );
        trail_of(&trail);

        // The pass is finished by the next hold that asks, the marker
        // written last. Its once-only steps changed a store this session's
        // runtime had already read, so this session is handed no hold.
        failing.store(false, Ordering::Release);
        assert!(matches!(
            host.receive(DriveMode::FinishOnly).await,
            Err(Held)
        ));
        assert_eq!(
            trail_of(&trail),
            ["every-1", "every-2", "once-1", "once-2", "once-3", "opened-1", "marker"]
        );
        assert!(marker.is_set());
        assert_held_for_everything_but_reads(&host);
        assert!(trail_of(&trail).is_empty(), "a finished pass ran again");
        // Told, as long as it lasts, to whatever reads the circles.
        assert_eq!(host.session_held(), Some(SessionHeld::UntilReopened));
        assert_eq!(
            host.read_groups(held_told),
            Some(SessionHeld::UntilReopened)
        );
        drop(host);

        // The next open reads what the pass left, and holds nothing back.
        let next = SessionHost::open_with_passes(
            opening(dir.path(), &keys, marker.clone()),
            passes(&trail, None),
        )
        .expect("the session opens again");
        assert_eq!(trail_of(&trail), ["every-1", "every-2"]);
        assert!(!next.open_pass_unfinished());
        assert_eq!(next.session_held(), None);
        assert_eq!(next.read_groups(held_told), None);
        let hold = next.receive(DriveMode::FinishOnly).await.expect("a hold");
        assert_eq!(next.gate().mode(), Some(DriveMode::FinishOnly));
        drop(hold);
        assert!(next.drive().await.is_ok());
    }

    /// An every-open step that fails is owed before any hold too, and a
    /// store whose once-only steps are behind it is released by the hold
    /// that finishes it.
    #[tokio::test]
    async fn an_every_open_step_that_fails_is_owed_before_any_hold_too() {
        let dir = tempfile::TempDir::new().expect("a directory");
        let keys = Keys::generate();
        let trail = Trail::default();
        let marker = Marker::new(&trail);
        assert!(marker.mark_upgraded());
        trail_of(&trail);
        let failing = Arc::new(AtomicBool::new(true));

        let host = SessionHost::open_with_passes(
            opening(dir.path(), &keys, marker.clone()),
            Passes {
                every_open: vec![step(&trail, "every-1", Some(&failing))],
                once: vec![step(&trail, "once-1", None)],
                once_opened: vec![opened_step(&trail, "opened-1")],
            },
        )
        .expect("the session opens");
        assert_eq!(trail_of(&trail), ["every-1"]);
        assert_held_for_everything_but_reads(&host);
        assert_eq!(
            trail_of(&trail),
            ["every-1", "every-1"],
            "each refused hold tried the pass and went no further"
        );

        failing.store(false, Ordering::Release);
        assert!(host.drive().await.is_ok());
        assert_eq!(trail_of(&trail), ["every-1"]);
        assert!(!host.open_pass_unfinished());
    }

    #[tokio::test]
    async fn a_marker_that_cannot_be_read_or_written_holds_the_session() {
        let dir = tempfile::TempDir::new().expect("a directory");
        let keys = Keys::generate();
        let trail = Trail::default();
        let marker = Marker::new(&trail);
        marker.unreadable.store(true, Ordering::Release);
        marker.unwritable.store(true, Ordering::Release);

        let host = SessionHost::open_with_passes(
            opening(dir.path(), &keys, marker.clone()),
            passes(&trail, None),
        )
        .expect("the session opens");
        assert_eq!(
            trail_of(&trail),
            ["every-1", "every-2"],
            "a once-only step ran with the marker unread"
        );
        assert_held_for_everything_but_reads(&host);

        marker.unreadable.store(false, Ordering::Release);
        assert_held_for_everything_but_reads(&host);
        assert!(
            !marker.is_set(),
            "a marker that refused its write reads set"
        );

        // Written at last, by steps that ran after this session's runtime
        // had read the store: the next open is the one that is handed a hold.
        marker.unwritable.store(false, Ordering::Release);
        assert!(host.try_receive(DriveMode::FinishOnly).is_err());
        assert!(marker.is_set());
        assert_held_for_everything_but_reads(&host);
        drop(host);
        let next =
            SessionHost::open_with_passes(opening(dir.path(), &keys, marker), passes(&trail, None))
                .expect("the session opens again");
        assert!(next.try_receive(DriveMode::FinishOnly).is_ok());
    }

    /// A session over the store in `dir` that its once-only steps outran:
    /// the first hold asked ran them after the runtime had read the store.
    /// One of them fails while what is handed back beside it is set.
    fn outrun(
        dir: &Path,
        keys: &Keys,
        trail: &Trail,
        marker: &Arc<Marker>,
    ) -> (SessionHost, Arc<AtomicBool>) {
        let failing = Arc::new(AtomicBool::new(true));
        let host = SessionHost::open_with_passes(
            opening(dir, keys, marker.clone()),
            passes(trail, Some(&failing)),
        )
        .expect("the session opens");
        assert!(matches!(host.try_receive(DriveMode::FinishOnly), Err(Held)));
        assert_eq!(host.session_held(), Some(SessionHeld::UntilReopened));
        trail_of(trail);
        (host, failing)
    }

    /// A session its once-only steps outran is given a runtime that read
    /// what they left, in place: the pass is run as an open runs it, and
    /// holds are granted again. While a step still fails, nothing is
    /// replaced.
    #[tokio::test]
    async fn an_outrun_session_reopens_in_place_and_grants_holds_again() {
        for finished_late in [false, true] {
            let dir = tempfile::TempDir::new().expect("a directory");
            let keys = Keys::generate();
            let trail = Trail::default();
            let marker = Marker::new(&trail);
            let (host, failing) = outrun(dir.path(), &keys, &trail, &marker);

            assert!(matches!(host.reopen_if_outrun().await, Err(Held)));
            assert_eq!(
                trail_of(&trail),
                ["every-1", "every-2", "once-1", "once-2"],
                "{finished_late}"
            );
            assert_eq!(host.session_held(), Some(SessionHeld::UntilReopened));
            assert!(
                host.reading().await.is_ok(),
                "a refused reopen took the runtime"
            );

            failing.store(false, Ordering::Release);
            let steps: &[&str] = if finished_late {
                // The pass finished in a hold this session could not grant.
                assert!(matches!(
                    host.receive(DriveMode::FinishOnly).await,
                    Err(Held)
                ));
                assert!(marker.is_set());
                trail_of(&trail);
                &["every-1", "every-2"]
            } else {
                &[
                    "every-1", "every-2", "once-1", "once-2", "once-3", "opened-1", "marker",
                ]
            };
            assert!(matches!(host.reopen_if_outrun().await, Ok(true)));
            assert_eq!(trail_of(&trail), steps, "{finished_late}");
            assert!(marker.is_set());
            assert!(!host.open_pass_unfinished());
            assert_eq!(host.session_held(), None);
            assert_eq!(host.read_groups(held_told), None);
            let hold = host.receive(DriveMode::FinishOnly).await.expect("a hold");
            assert_eq!(host.gate().mode(), Some(DriveMode::FinishOnly));
            drop(hold);
            assert!(host.drive().await.is_ok());
            assert_eq!(
                host.reading()
                    .await
                    .expect("a runtime")
                    .self_id()
                    .as_slice(),
                keys.public_key().as_bytes()
            );

            // Once: a session that grants holds is not opened anew.
            assert!(matches!(host.reopen_if_outrun().await, Ok(false)));
            assert!(trail_of(&trail).is_empty(), "{finished_late}");
        }
    }

    /// A session that has granted a hold keeps its runtime, and so does one
    /// whose pass is unfinished with no once-only step run behind its
    /// runtime: neither is opened anew.
    #[tokio::test]
    async fn a_host_that_granted_a_hold_is_never_reopened() {
        let dir = tempfile::TempDir::new().expect("a directory");
        let keys = Keys::generate();
        let trail = Trail::default();
        let _watch = watch_reopening(|step| panic!("a reopen reached {step}"));

        let host = SessionHost::open_with_passes(
            opening(dir.path(), &keys, Marker::new(&trail)),
            passes(&trail, None),
        )
        .expect("the session opens");
        drop(host.receive(DriveMode::FinishOnly).await.expect("a hold"));
        trail_of(&trail);
        assert!(matches!(host.reopen_if_outrun().await, Ok(false)));
        assert!(trail_of(&trail).is_empty(), "a step ran again");
        assert!(host.drive().await.is_ok());
        drop(host);

        // The marker is set, so the step that fails is an every-open one.
        let failing = Arc::new(AtomicBool::new(true));
        let marker = Marker::new(&trail);
        marker.set.store(true, Ordering::Release);
        let host = SessionHost::open_with_passes(
            opening(dir.path(), &keys, marker),
            Passes {
                every_open: vec![step(&trail, "every-1", Some(&failing))],
                ..passes(&trail, None)
            },
        )
        .expect("the session opens");
        assert!(matches!(host.try_receive(DriveMode::FinishOnly), Err(Held)));
        assert_eq!(host.session_held(), Some(SessionHeld::PassUnfinished));
        assert!(matches!(host.reopen_if_outrun().await, Ok(false)));
        failing.store(false, Ordering::Release);
        assert!(
            host.drive().await.is_ok(),
            "the hold that finishes the pass"
        );
    }

    /// The store stays this session's alone through a reopen: a second
    /// session over it is refused while the runtime is being replaced and
    /// afterwards, until the session is dropped.
    #[tokio::test]
    async fn a_reopen_keeps_the_live_session_guard() {
        let dir = tempfile::TempDir::new().expect("a directory");
        let keys = Keys::generate();
        let trail = Trail::default();
        let (host, failing) = outrun(dir.path(), &keys, &trail, &Marker::new(&trail));
        failing.store(false, Ordering::Release);

        let second = {
            let (dir, keys) = (dir.path().to_owned(), keys.clone());
            move || {
                let trail = Trail::default();
                SessionHost::open_with_passes(
                    opening(&dir, &keys, Marker::new(&trail)),
                    passes(&trail, None),
                )
            }
        };
        let refused = Rc::new(RefCell::new(Vec::new()));
        let watch = watch_reopening({
            let (second, refused) = (second.clone(), Rc::clone(&refused));
            move |step| {
                let held = matches!(second(), Err(OpenError::SessionHeld));
                refused.borrow_mut().push((step, held));
            }
        });
        assert!(matches!(host.reopen_if_outrun().await, Ok(true)));
        drop(watch);
        assert_eq!(
            *refused.borrow(),
            [("dropped-old", true), ("built", true)],
            "a second session opened while the first had no runtime"
        );
        assert!(matches!(second(), Err(OpenError::SessionHeld)));
        drop(host);
        assert!(second().is_ok(), "the store opens once its session is gone");
    }

    /// The runtime a session had is gone before the next one is built over
    /// its store: at no instant are there two.
    #[tokio::test]
    async fn a_reopen_drops_the_runtime_it_had_before_it_builds_the_next() {
        let dir = tempfile::TempDir::new().expect("a directory");
        let keys = Keys::generate();
        let trail = Trail::default();
        let (host, failing) = outrun(dir.path(), &keys, &trail, &Marker::new(&trail));
        failing.store(false, Ordering::Release);

        // Each runtime holds the session's sealer: how many hold it says
        // how many runtimes there are.
        let sealer = Arc::downgrade(host.sealer());
        let before = sealer.strong_count();
        let seen = Rc::new(RefCell::new(Vec::new()));
        let watch = watch_reopening({
            let (sealer, seen) = (sealer.clone(), Rc::clone(&seen));
            move |step| seen.borrow_mut().push((step, sealer.strong_count()))
        });
        assert!(matches!(host.reopen_if_outrun().await, Ok(true)));
        drop(watch);

        let seen = seen.borrow();
        let [(first, with_none), (then, with_the_next)] = seen[..] else {
            panic!("the reopen reached other steps than its two");
        };
        assert_eq!((first, then), ("dropped-old", "built"));
        assert!(
            with_none < before,
            "the runtime the session had was alive when the next was built"
        );
        assert_eq!(with_the_next, before);
        assert_eq!(sealer.strong_count(), before);
    }

    /// A reopen whose runtime cannot be built leaves the session with none:
    /// nothing reads it, every hold is refused, the session still says it
    /// waits to be opened anew, and the next call builds it.
    #[tokio::test]
    async fn a_reopen_that_cannot_build_its_runtime_stays_held_and_the_next_one_retries() {
        let dir = tempfile::TempDir::new().expect("a directory");
        let keys = Keys::generate();
        let trail = Trail::default();
        let marker = Marker::new(&trail);
        let (host, failing) = outrun(dir.path(), &keys, &trail, &marker);
        failing.store(false, Ordering::Release);
        let db = StorageConfig::new(dir.path()).database_path();
        let key = StorageConfig::test_sqlcipher_key().expect("the test key");

        set_table_read_fault_for_test(&db, &key, "cgka_groups", true).expect("the fault is set");
        let seen = Rc::new(RefCell::new(Vec::new()));
        let watch = watch_reopening({
            let seen = Rc::clone(&seen);
            move |step| seen.borrow_mut().push(step)
        });
        assert!(matches!(host.reopen_if_outrun().await, Err(Held)));
        assert_eq!(*seen.borrow(), ["dropped-old"], "a runtime was built");
        assert!(host.reading().await.is_err(), "a runtime is read");
        assert_eq!(host.session_held(), Some(SessionHeld::UntilReopened));
        assert_eq!(
            host.read_groups(held_told),
            Some(SessionHeld::UntilReopened)
        );
        assert_held_for_everything_but_reads(&host);
        assert!(matches!(
            host.receive(DriveMode::FinishOnly).await,
            Err(Held)
        ));
        assert!(matches!(host.drive().await, Err(Held)));
        assert!(!marker.is_set(), "the marker was written with no runtime");
        // Still refused, and still this session's store.
        assert!(matches!(host.reopen_if_outrun().await, Err(Held)));
        assert!(matches!(
            SessionHost::open_with_passes(
                opening(dir.path(), &keys, Marker::new(&trail)),
                passes(&trail, None),
            ),
            Err(OpenError::SessionHeld)
        ));

        set_table_read_fault_for_test(&db, &key, "cgka_groups", false)
            .expect("the fault is cleared");
        seen.borrow_mut().clear();
        assert!(matches!(host.reopen_if_outrun().await, Ok(true)));
        drop(watch);
        assert_eq!(*seen.borrow(), ["dropped-old", "built"]);
        assert!(marker.is_set());
        assert_eq!(host.session_held(), None);
        assert!(host.reading().await.is_ok());
        assert!(host.drive().await.is_ok());
    }

    /// While the session holds no runtime, what reads one outside a hold
    /// says so and goes on: the `KeyPackage`'s state is unread, no
    /// maintenance is scheduled, and the cursor holds on a buffered input.
    #[tokio::test]
    async fn what_reads_the_runtime_outside_a_hold_says_unread_while_none_is_held() {
        use crate::nostr::mls::types::IngestOutcome;
        use crate::relay::catchup::{cursor_verdict, ReceiveOnlyOutcome};

        let dir = tempfile::TempDir::new().expect("a directory");
        let keys = Keys::generate();
        let trail = Trail::default();
        let (host, failing) = outrun(dir.path(), &keys, &trail, &Marker::new(&trail));
        failing.store(false, Ordering::Release);
        let db = StorageConfig::new(dir.path()).database_path();
        let key = StorageConfig::test_sqlcipher_key().expect("the test key");
        set_table_read_fault_for_test(&db, &key, "cgka_groups", true).expect("the fault is set");
        assert!(matches!(host.reopen_if_outrun().await, Err(Held)));
        assert!(host.reading().await.is_err(), "premise: no runtime is held");

        assert!(host.key_package_state().await.is_err());
        let state = crate::nostr::mls::ReceiveState::new(
            Arc::new(SystemWallClock),
            Arc::new(SystemMonotonicClock::default()),
        );
        assert_eq!(host.maintenance_wait_ms(&state).await, None);
        let buffered = IngestOutcome::Buffered {
            group_id: GroupId::new(vec![7; 32]),
            epoch: EpochId(1),
        };
        assert_eq!(
            cursor_verdict(&host, &buffered, false).await,
            ReceiveOnlyOutcome::Deferred
        );

        set_table_read_fault_for_test(&db, &key, "cgka_groups", false)
            .expect("the fault is cleared");
        assert!(matches!(host.reopen_if_outrun().await, Ok(true)));
        assert!(host.key_package_state().await.is_ok());
    }

    /// After a reopen every live circle is routed as its routing component
    /// lists, whatever the routing held before, and circles that share a
    /// routing id are still unrouted and told.
    #[tokio::test]
    async fn a_reopen_routes_each_circle_as_its_component_lists_and_a_collision_stays_held() {
        use crate::nostr::mls::host::tests::circle_request_at;
        use crate::relay::runtime_transport::CircleRoute;
        use crate::relay::scripted_relay::ScriptedRelay;
        use marmot_session::TransportRoutingPolicy;

        let dir = tempfile::TempDir::new().expect("a directory");
        let keys = Keys::generate();
        let trail = Trail::default();
        let (alone, shared) = ([0x11; 32], [0x22; 32]);
        let relays = [(); 4].map(|()| ScriptedRelay::start());
        let on = |relay: &ScriptedRelay| vec![TransportEndpoint(relay.url().to_owned())];
        let [routed, first, second]: [GroupId; 3] = {
            let host = SessionHost::open_with_passes(
                opening(dir.path(), &keys, Marker::new(&trail)),
                passes(&trail, None),
            )
            .expect("the session opens");
            let mut drive = host.drive().await.expect("a hold");
            let mut made = Vec::new();
            for (id, relay) in [(alone, 0), (shared, 1), (shared, 2)] {
                let (circle, _unread) = drive
                    .create_group(circle_request_at(id, &on(&relays[relay]), vec![]))
                    .await
                    .unwrap_or_else(|_| panic!("the circle is created"));
                made.push(circle);
            }
            drop(drive);
            made.try_into().unwrap_or_else(|_| panic!("three circles"))
        };

        let notes = Arc::new(InMemoryCommitNotes::default());
        let failing = Arc::new(AtomicBool::new(true));
        let host = SessionHost::open_with_passes(
            TestOpening {
                notes: notes.clone(),
                ..opening(dir.path(), &keys, Marker::new(&trail))
            },
            passes(&trail, Some(&failing)),
        )
        .expect("the session opens");
        assert!(matches!(host.try_receive(DriveMode::FinishOnly), Err(Held)));
        failing.store(false, Ordering::Release);
        // What stands in the routing when the session is opened anew: the
        // lone circle sent elsewhere, a circle that collides routed, and a
        // route of a circle the store does not hold.
        let routing = host.routing();
        let gone = GroupId::new(vec![0x99; 32]);
        for (id, circle) in [(alone, &routed), (shared, &first), ([0x33; 32], &gone)] {
            routing.set_circle(
                id.to_vec(),
                Some(CircleRoute {
                    group: circle.clone(),
                    relays: on(&relays[3]),
                    retained_since: None,
                }),
            );
        }

        assert!(matches!(host.reopen_if_outrun().await, Ok(true)));
        let held = routing.group_subscriptions();
        let [only] = held.as_slice() else {
            panic!("the circles routed are not the one that collides with none");
        };
        assert_eq!(only.group_id, routed);
        assert_eq!(only.transport_group_id, alone.to_vec());
        assert_eq!(only.endpoints, on(&relays[0]));
        assert!(notes.peek(&routed).is_empty());
        for circle in [&first, &second] {
            assert_eq!(notes.peek(circle), [ChangeNote::RoutingCollision]);
        }
    }

    /// The session's reads are taken again from the runtime a reopen
    /// builds: what a once-only step wrote behind the runtime it replaced is
    /// what they say.
    #[tokio::test]
    async fn a_reopen_reads_its_circles_from_the_runtime_it_built() {
        use crate::nostr::mls::host::tests::circle_request_at;

        let dir = tempfile::TempDir::new().expect("a directory");
        let keys = Keys::generate();
        let trail = Trail::default();
        let relay = [TransportEndpoint(format!("wss://{RELAY_HOST}"))];
        let circle = {
            let host = SessionHost::open_with_passes(
                opening(dir.path(), &keys, Marker::new(&trail)),
                passes(&trail, None),
            )
            .expect("the session opens");
            let mut drive = host.drive().await.expect("a hold");
            drive
                .create_group(circle_request_at([0x11; 32], &relay, vec![]))
                .await
                .unwrap_or_else(|_| panic!("the circle is created"))
                .0
        };

        // The step after the one that fails at the open halts the circle:
        // it first runs in a hold, behind the runtime.
        let failing = Arc::new(AtomicBool::new(true));
        let halted = circle.clone();
        let halts: Step = Box::new(move |cx| {
            let mut group = cx.store.get_group(&halted)?;
            group.unrecoverable = true;
            cx.store.put_group_keeping_roster(&group)
        });
        let host = SessionHost::open_with_passes(
            opening(dir.path(), &keys, Marker::new(&trail)),
            Passes {
                every_open: Vec::new(),
                once: vec![step(&trail, "once", Some(&failing)), halts],
                once_opened: Vec::new(),
            },
        )
        .expect("the session opens");
        failing.store(false, Ordering::Release);
        assert!(matches!(host.try_receive(DriveMode::FinishOnly), Err(Held)));
        let stable = || host.view(&circle).expect("the circle is read").stable;
        assert!(
            stable(),
            "premise: the runtime read the circle before the step"
        );

        assert!(matches!(host.reopen_if_outrun().await, Ok(true)));
        assert!(
            !stable(),
            "the circle is read as the runtime it replaced read it"
        );
    }

    /// A reopen logs nothing of the circle, the identity, the relays or the
    /// store, whether it is refused, cannot build its runtime or succeeds.
    #[tokio::test]
    async fn a_reopen_logs_no_circle_identity_relay_or_store() {
        use crate::nostr::mls::host::tests::circle_request_at;

        let parent = tempfile::TempDir::new().expect("a directory");
        let dir = parent.path().join("NeedleStoreDirQuux9");
        let keys = Keys::generate();
        let trail = Trail::default();
        let circle = {
            let host = SessionHost::open_with_passes(
                opening(&dir, &keys, Marker::new(&trail)),
                passes(&trail, None),
            )
            .expect("the session opens");
            let relay = [TransportEndpoint(format!("wss://{RELAY_HOST}"))];
            let (circle, _unread) = host
                .drive()
                .await
                .expect("a hold")
                .create_group(circle_request_at([0x33; 32], &relay, vec![]))
                .await
                .unwrap_or_else(|_| panic!("the circle is created"));
            circle
        };
        let db = StorageConfig::new(&dir).database_path();
        let key = StorageConfig::test_sqlcipher_key().expect("the test key");

        let lines = Box::pin(crate::test_log::capture_log_lines(async {
            let (host, failing) = outrun(&dir, &keys, &trail, &Marker::new(&trail));
            assert!(matches!(host.reopen_if_outrun().await, Err(Held)));
            failing.store(false, Ordering::Release);
            set_table_read_fault_for_test(&db, &key, "cgka_groups", true)
                .expect("the fault is set");
            assert!(matches!(host.reopen_if_outrun().await, Err(Held)));
            set_table_read_fault_for_test(&db, &key, "cgka_groups", false)
                .expect("the fault is cleared");
            assert!(matches!(host.reopen_if_outrun().await, Ok(true)));
            assert!(host.view(&circle).is_some(), "premise: the circle is read");
            assert!(host.drive().await.is_ok());
        }))
        .await;

        assert!(
            lines.iter().any(|line| line.contains("[Open]")),
            "premise: the session logged"
        );
        let identity = keys.public_key().to_hex();
        let circle = hex::encode(circle.as_slice());
        for line in &lines {
            for planted in [
                "Quux9",
                RELAY_HOST,
                identity.as_str(),
                &identity[..8],
                circle.as_str(),
                &circle[..8],
                &hex::encode([0x33; 4]),
                "made to fail",
            ] {
                assert!(!line.contains(planted), "a log line names what it must not");
            }
        }
    }

    /// The commit the runtime a session had cleared when it read the store
    /// is told once the session is opened anew, as that runtime would have
    /// told it: the circle's change is told as not made, the circle's fold
    /// is owed the clearing, and nothing of the commit is left to send.
    #[tokio::test]
    async fn a_reopen_tells_the_commit_the_runtime_it_had_cleared_at_its_open() {
        let trail = Trail::default();
        let failing = Arc::new(AtomicBool::new(true));
        let mut passes = Passes::production();
        passes.once.insert(0, step(&trail, "once", Some(&failing)));
        let up = upgraded_with("invite-staged", Arc::new(SystemWallClock), passes);
        assert!(matches!(
            up.host.try_receive(DriveMode::FinishOnly),
            Err(Held)
        ));
        assert_eq!(up.host.session_held(), Some(SessionHeld::UntilReopened));
        assert!(
            up.host.take_asked_again().is_empty(),
            "premise: nothing is owed the fold yet"
        );

        failing.store(false, Ordering::Release);
        assert!(matches!(up.host.reopen_if_outrun().await, Ok(true)));
        assert!(up.marker.load(Ordering::Acquire));
        assert_eq!(up.notes.peek(&up.circle), [ChangeNote::ChangeUndone]);
        let owed = up.host.take_asked_again();
        let [cleared] = owed.as_slice() else {
            panic!("the fold is owed something other than the one clearing");
        };
        assert!(
            matches!(
                cleared.events.as_slice(),
                [GroupEvent::PendingCommitRecovered { group_id, .. }] if *group_id == up.circle
            ),
            "the clearing is not what the fold is owed"
        );

        // Unrouted, so anything left to send would be seen as a relay asked.
        let routing = up.host.routing();
        for held in marmot_session::TransportRoutingPolicy::group_subscriptions(routing) {
            routing.set_circle(held.transport_group_id, None);
        }
        assert!(records_left(up.host.store()).is_empty());
        assert_eq!(
            up.host
                .read_groups(|groups| groups.recovery(&up.circle))
                .map(|recovery| recovery.commit),
            Some(CommitStanding::None)
        );
        assert_eq!(carried_on(&up).await, (Ok(()), false, CallTally::default()));
    }

    /// The commit a runtime clears at its open is the one staged last,
    /// whatever else the circle stores: one the circle already stores an
    /// earlier commit beside, or one stored without its signed event, is
    /// told at a reopen as any other is.
    #[tokio::test]
    async fn a_reopen_tells_a_cleared_commit_stored_beside_another_or_without_its_event() {
        for shape in ["beside-another", "without-its-event"] {
            let trail = Trail::default();
            let failing = Arc::new(AtomicBool::new(true));
            let mut passes = Passes::production();
            // Before every other step, so the pass reads the store as an
            // earlier session left it.
            passes.every_open.insert(
                0,
                Box::new(move |cx| {
                    for group in cx.store.list_groups()? {
                        let record = cx.store.get_group(&group)?;
                        let Some((id, ..)) = own_sent_commits(cx.store, &record)?.pop() else {
                            continue;
                        };
                        let mut stored = cx.store.get_message(&id)?;
                        let payload = StoredMessagePayload::decode(&stored.payload)
                            .expect("the commit's payload");
                        if shape == "beside-another" {
                            if own_sent_commits(cx.store, &record)?.len() == 1 {
                                stored.id = MessageId::new(vec![0x5a; 32]);
                                cx.store.put_message(&stored)?;
                            }
                        } else if payload.as_exact_transport().is_some() {
                            let wire = payload.as_openmls_wire().expect("the commit").clone();
                            stored.payload = StoredMessagePayload::openmls_wire(wire)
                                .encode()
                                .expect("the payload is encoded");
                            cx.store.put_message(&stored)?;
                        }
                    }
                    Ok(())
                }),
            );
            passes.once.insert(0, step(&trail, "once", Some(&failing)));
            let up = upgraded_with("invite-staged", Arc::new(SystemWallClock), passes);
            assert!(
                matches!(up.host.try_receive(DriveMode::FinishOnly), Err(Held)),
                "{shape}"
            );
            assert_eq!(up.host.session_held(), Some(SessionHeld::UntilReopened));
            let group = up.host.store().get_group(&up.circle).expect("the circle");
            let commits = own_sent_commits(up.host.store(), &group).expect("its commits");
            assert_eq!(
                commits
                    .iter()
                    .map(|(_, source, exact)| (*source == group.epoch.0, *exact))
                    .collect::<Vec<_>>(),
                if shape == "beside-another" {
                    vec![(true, true), (true, true)]
                } else {
                    vec![(true, false)]
                },
                "{shape}: premise: what the circle stores of its commits"
            );
            assert!(
                up.notes.peek(&up.circle).is_empty(),
                "{shape}: premise: the pass told nothing of the commit"
            );

            failing.store(false, Ordering::Release);
            assert!(matches!(up.host.reopen_if_outrun().await, Ok(true)));
            let owed = up.host.take_asked_again();
            let [cleared] = owed.as_slice() else {
                panic!("{shape}: the fold is not owed the one clearing");
            };
            assert!(
                matches!(
                    cleared.events.as_slice(),
                    [GroupEvent::PendingCommitRecovered { group_id, recovered_epoch }]
                        if *group_id == up.circle && *recovered_epoch == group.epoch
                ),
                "{shape}: the clearing is not what the fold is owed"
            );
            assert_eq!(
                carried_on(&up).await,
                (Ok(()), false, CallTally::default()),
                "{shape}"
            );
        }
    }

    /// A reopen tells no clearing where the open cleared nothing: of a
    /// removal left staged with no record, which stays staged, or of a
    /// commit that is no longer staged — whatever record an earlier session
    /// left of it, and though the circle stores it as sent, staged from an
    /// epoch the circle has left.
    #[tokio::test]
    async fn a_reopen_tells_no_clearing_of_a_commit_the_open_did_not_clear() {
        for (store, read_as_sent) in [
            ("removal-staged", false),
            ("removal-pending", false),
            ("removal-applied", false),
            ("removal-applied", true),
            ("removal-undone", false),
            ("self-update-superseded", false),
        ] {
            let trail = Trail::default();
            let failing = Arc::new(AtomicBool::new(true));
            let mut passes = Passes::production();
            if read_as_sent {
                // The commit the circle applied, stored as sent and as no
                // removal: after the steps that settle what an earlier
                // session recorded, so the reopen reads it so.
                passes.once.push(Box::new(|cx| {
                    for group in cx.store.list_groups()? {
                        let left = cx.store.get_group(&group)?.epoch.0.saturating_sub(1);
                        for mut stored in cx.store.list_messages(&group, EpochId(left))? {
                            let applied = StoredMessagePayload::decode(&stored.payload)
                                .ok()
                                .and_then(|payload| {
                                    let wire = payload.as_openmls_wire()?;
                                    project_mls_message(&wire.payload).ok()
                                })
                                .is_some_and(|commit| {
                                    commit.kind == OpenMlsContentKind::Commit
                                        && commit.source_epoch == Some(left)
                                });
                            if applied {
                                stored.state = MessageState::Sent;
                                cx.store.put_message(&stored)?;
                                cx.store.delete_own_commit_intent(&stored.id)?;
                            }
                        }
                    }
                    Ok(())
                }));
            }
            passes.once.insert(0, step(&trail, "once", Some(&failing)));
            let up = upgraded_with(store, Arc::new(SystemWallClock), passes);
            assert!(
                matches!(up.host.try_receive(DriveMode::FinishOnly), Err(Held)),
                "{store}"
            );
            failing.store(false, Ordering::Release);
            assert!(
                matches!(up.host.reopen_if_outrun().await, Ok(true)),
                "{store}"
            );
            if read_as_sent {
                let group = up.host.store().get_group(&up.circle).expect("the circle");
                let newest = own_sent_commits(up.host.store(), &group)
                    .expect("its commits")
                    .pop()
                    .map(|(_, source, _)| source);
                assert_eq!(
                    newest.map(|source| source + 1),
                    Some(group.epoch.0),
                    "premise: a commit of the epoch before is stored as sent"
                );
                assert_eq!(
                    pending_records(&up),
                    0,
                    "premise: no record is pending for it"
                );
            }
            assert!(
                up.host.take_asked_again().is_empty(),
                "{store}: a clearing is told of a commit the open did not clear"
            );
        }
    }

    /// A circle reads stable only while the runtime holds it at a settled
    /// epoch: not with a commit of this device's staged, and not halted.
    #[tokio::test]
    async fn a_recovering_circle_reads_not_stable() {
        let (party, [circle]) = party_with_circles().await;
        let stable = |host: &SessionHost| host.view(&circle).expect("the circle is read").stable;
        assert!(stable(&party.host), "a circle just founded");

        let (db, key) = (
            party.db_path(),
            StorageConfig::test_sqlcipher_key().expect("the test key"),
        );
        let closed = party.closed();
        crate::nostr::mls::storage::set_group_unrecoverable_for_test(&db, &key, &circle, true)
            .expect("the circle is halted");
        let party = closed.opened();
        assert!(!stable(&party.host), "a halted circle");

        let staged = upgraded("removal-pending");
        let view = staged
            .host
            .view(&staged.circle)
            .expect("the circle is read");
        assert!(view.pending_commit.is_some(), "premise: a commit is staged");
        assert!(!view.stable, "a circle whose commit awaits its relays");
    }

    /// The line a held session logs is fixed text.
    #[tokio::test]
    async fn an_unfinished_pass_is_logged_without_the_identity_or_the_store() {
        let parent = tempfile::TempDir::new().expect("a directory");
        let dir = parent.path().join("NeedleStoreDirQuux9");
        let keys = Keys::generate();
        let trail = Trail::default();
        let failing = Arc::new(AtomicBool::new(true));
        let lines = crate::test_log::capture_log_lines(async {
            let host = SessionHost::open_with_passes(
                opening(&dir, &keys, Marker::new(&trail)),
                passes(&trail, Some(&failing)),
            )
            .expect("the session opens");
            assert!(host.try_receive(DriveMode::FinishOnly).is_err());
        })
        .await;
        let ours: Vec<&String> = lines
            .iter()
            .filter(|line| line.contains("[Open]"))
            .collect();
        assert_eq!(ours.len(), 2, "one line at the open and one at the hold");
        for line in ours {
            assert!(!line.contains("Quux9"));
            assert!(!line.contains(&keys.public_key().to_hex()));
            assert!(
                !line.contains("made to fail"),
                "a step's error was formatted"
            );
        }
    }

    /// Every log line of the session's own files is a literal: nothing is
    /// formatted into one.
    #[test]
    fn no_log_line_of_the_host_or_the_open_formats_a_value() {
        for source in [
            include_str!("host.rs"),
            include_str!("open.rs"),
            include_str!("reads.rs"),
            include_str!("context.rs"),
        ] {
            let shipped = shipped(source);
            for (at, _) in shipped.match_indices("log::") {
                let call = &shipped[at..];
                let call = &call[..call.find(");").expect("the call ends")];
                assert!(!call.contains('{'), "a log line formats a value: {call}");
                // However the formatter breaks the call, its one argument is
                // a literal.
                let open = call.split_once('(').expect("the call opens").1;
                assert!(
                    open.trim_start().starts_with("\"[") && open.trim_end().ends_with('"'),
                    "a log line is not a literal: {call}"
                );
            }
        }
    }

    /// A party holding `N` circles of its own, for rows that must name a
    /// stored circle.
    async fn party_with_circles<const N: usize>() -> (Party, [GroupId; N]) {
        let party = Party::open();
        let relay = crate::relay::scripted_relay::ScriptedRelay::start();
        let mut circles = Vec::new();
        for _ in 0..N {
            circles.push(crate::nostr::mls::host::tests::found(&party, &[&relay], vec![]).await);
        }
        let circles = circles.try_into().unwrap_or_else(|_| panic!("N circles"));
        (party, circles)
    }

    fn held_told(groups: &GroupReads<'_>) -> Option<SessionHeld> {
        groups.session_held()
    }

    fn records_left(store: &SqliteAccountStorage) -> Vec<MessageId> {
        let mut left: Vec<MessageId> = store
            .list_outbound_fanouts()
            .unwrap_or_else(|_| panic!("the records are listed"))
            .iter()
            .map(|record| record.message_id().clone())
            .collect();
        left.sort_by(|a, b| a.as_slice().cmp(b.as_slice()));
        left
    }

    /// A pending record that names no commit its circle still stores as sent
    /// is removed, a rollback an earlier session began is told and removed,
    /// and a settled record is left: all before any runtime reads them, and
    /// said in fixed text.
    #[tokio::test]
    async fn the_sweep_removes_what_describes_no_staged_commit_and_tells_a_rollback() {
        let (party, [stale, undone_removal, undone_change, settled]) = party_with_circles().await;
        let store = party.host.store();

        store
            .put_outbound_fanout(&pending_record(&stale, 1))
            .unwrap_or_else(|_| panic!("a record is stored"));
        for (circle, id) in [(&undone_removal, 2), (&undone_change, 3)] {
            let mut rolled_back = pending_record(circle, id);
            assert!(rolled_back
                .mark_mls_rolled_back()
                .expect("a pending record"));
            store
                .put_outbound_fanout(&rolled_back)
                .unwrap_or_else(|_| panic!("a record is stored"));
        }
        let mut confirmed = pending_record(&settled, 4);
        assert!(confirmed.mark_mls_confirmed().expect("a pending record"));
        store
            .put_outbound_fanout(&confirmed)
            .unwrap_or_else(|_| panic!("a record is stored"));

        let notes = InMemoryCommitNotes::default();
        assert!(notes.set_removes_nobody(&undone_change, true));
        let unasked = Mutex::new(HashSet::new());
        let lines = crate::test_log::capture_log_lines(async {
            sweep_stale_fanouts(&PassCx {
                store,
                notes: &notes,
                unasked: &unasked,
            })
            .unwrap_or_else(|_| panic!("the sweep finishes"));
        })
        .await;

        assert_eq!(records_left(store), [MessageId::new(vec![4; 32])]);
        assert!(notes.peek(&stale).is_empty());
        assert_eq!(notes.peek(&undone_removal), [ChangeNote::RemovalUndone]);
        assert_eq!(notes.peek(&undone_change), [ChangeNote::ChangeUndone]);
        assert!(notes.peek(&settled).is_empty());

        let ours: Vec<&String> = lines
            .iter()
            .filter(|line| line.contains("[Open]"))
            .collect();
        assert_eq!(ours.len(), 3, "one line for each record the sweep settled");
        for line in ours {
            for circle in [&stale, &undone_removal, &undone_change] {
                assert!(!line.contains(&hex::encode(&circle.as_slice()[..4])));
            }
            for byte in [1_u8, 2, 3, 0xfe, 0xfd, 0xfc] {
                assert!(!line.contains(&hex::encode([byte; 4])));
            }
            assert!(!line.contains(RELAY_HOST));
        }

        // Run again, it finds nothing to do.
        sweep_stale_fanouts(&PassCx {
            store,
            notes: &notes,
            unasked: &unasked,
        })
        .unwrap_or_else(|_| panic!("the sweep finishes"));
        assert_eq!(records_left(store), [MessageId::new(vec![4; 32])]);
        assert_eq!(notes.peek(&undone_removal), [ChangeNote::RemovalUndone]);
    }

    fn evolution(
        group: &GroupId,
        id: u8,
        semantic: GroupEvolutionSemantic,
        phase: GroupEvolutionPhase,
    ) -> DurableGroupEvolution {
        DurableGroupEvolution {
            id: MessageId::new(vec![id; 32]),
            group_id: group.clone(),
            source_epoch: EpochId(3),
            target_epoch: EpochId(4),
            phase,
            semantic,
            own_leaf_before_hash: None,
            removal_members: Vec::new(),
            signed_message_id: Some(MessageId::new(vec![id; 32])),
            pending_ref: None,
        }
    }

    fn self_update() -> GroupEvolutionSemantic {
        GroupEvolutionSemantic::SelfUpdate {
            trigger: MaintenanceTrigger::Manual,
            obligation_id: None,
        }
    }

    /// A self-update left staged with no record is cleared: told to a circle
    /// whose repair was being staged, and kept for the fold of a circle
    /// nobody asked on behalf of. One with a record, a finished one and any
    /// other change are left.
    #[tokio::test]
    async fn a_self_update_left_with_no_record_is_cleared_and_told_only_where_it_was_asked() {
        use GroupEvolutionPhase as Phase;

        let (party, [asked, unasked_for, recorded, finished, invited]) = party_with_circles().await;
        let store = party.host.store();
        for row in [
            evolution(&asked, 1, self_update(), Phase::Attempting),
            evolution(&unasked_for, 2, self_update(), Phase::Prepared),
            evolution(&recorded, 3, self_update(), Phase::Attempting),
            evolution(&finished, 4, self_update(), Phase::Confirmed),
            evolution(
                &invited,
                5,
                GroupEvolutionSemantic::Invite,
                Phase::Attempting,
            ),
        ] {
            store
                .put_group_evolution(&row)
                .unwrap_or_else(|_| panic!("an evolution is stored"));
        }
        store
            .put_outbound_fanout(&pending_record(&recorded, 3))
            .unwrap_or_else(|_| panic!("a record is stored"));
        let notes = InMemoryCommitNotes::default();
        assert!(notes.mark_repair(&asked, true));
        let unasked = Mutex::new(HashSet::new());

        clear_unrecorded_self_updates(&PassCx {
            store,
            notes: &notes,
            unasked: &unasked,
        })
        .unwrap_or_else(|_| panic!("the step finishes"));

        let mut left: Vec<GroupId> = store
            .list_group_evolutions()
            .unwrap_or_else(|_| panic!("the evolutions are listed"))
            .into_iter()
            .map(|row| row.group_id)
            .collect();
        let mut kept = vec![recorded.clone(), finished.clone(), invited.clone()];
        for circles in [&mut left, &mut kept] {
            circles.sort_by(|a, b| a.as_slice().cmp(b.as_slice()));
        }
        assert_eq!(left, kept);
        assert_eq!(notes.peek(&asked), [ChangeNote::ChangeUndone]);
        for quiet in [&unasked_for, &recorded, &finished, &invited] {
            assert!(notes.peek(quiet).is_empty());
        }
        assert_eq!(
            *unasked.lock().expect("the set"),
            HashSet::from([unasked_for])
        );
    }

    /// Whatever an earlier session was doing, no circle's repair reads as
    /// being staged once the step has run.
    #[tokio::test]
    async fn ending_the_repairs_leaves_no_circle_marked() {
        let alice = Party::open();
        let relay = crate::relay::scripted_relay::ScriptedRelay::start();
        let circle = crate::nostr::mls::host::tests::found(&alice, &[&relay], vec![]).await;
        let notes = InMemoryCommitNotes::default();
        assert!(notes.mark_repair(&circle, true));
        end_repairs(&PassCx {
            store: alice.host.store(),
            notes: &notes,
            unasked: &Mutex::new(HashSet::new()),
        })
        .unwrap_or_else(|_| panic!("the step finishes"));
        assert_eq!(notes.repair_marked(&circle), Some(false));
    }

    /// What the runtime keeps only in memory is set again at every open, and
    /// maintenance is never paused.
    #[tokio::test]
    async fn every_open_turns_periodic_maintenance_and_both_upgrade_tiers_off() {
        let dir = tempfile::TempDir::new().expect("a directory");
        let keys = Keys::generate();
        for _ in 0..2 {
            let host = SessionHost::open_unencrypted(dir.path(), &keys, client())
                .expect("the session opens");
            let reading = host.reading().await.expect("a runtime");
            assert_eq!(
                reading.reinit_auto_upgrade_tiers(),
                ReInitAutoUpgradeTiers {
                    direct_messages: false,
                    multi_member_groups: false,
                }
            );
            assert!(matches!(
                reading.periodic_maintenance_policy(),
                Ok(PeriodicMaintenancePolicy::Disabled)
            ));
            assert!(!reading.maintenance_is_paused());
            drop(reading);
        }
    }

    /// The set of MLS ciphersuites the engine operates is 0x0001 alone, and
    /// a circle it founds is on it.
    #[tokio::test]
    async fn the_session_operates_ciphersuite_0x0001_and_no_other() {
        let (party, [circle]) = party_with_circles().await;
        let (operated, founded_on) = party
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold")
            .local(None, |rt| {
                (
                    rt.supported_ciphersuite_ids(),
                    rt.group_ciphersuite_id(&circle),
                )
            });
        assert_eq!(operated, [0x0001]);
        assert!(matches!(founded_on, Ok(0x0001)));
    }

    /// A function's text, from its signature to the closing brace at `end`.
    fn body_of<'a>(source: &'a str, signature: &str, end: &str) -> &'a str {
        let from = source.find(signature).expect("the function");
        let body = &source[from..];
        &body[..body.find(end).expect("its end")]
    }

    /// Asserts that `body` holds each of `steps`, in their order.
    fn assert_in_order(body: &str, steps: &[&str]) {
        let mut at = 0;
        for next in steps {
            let found = body[at..]
                .find(next)
                .unwrap_or_else(|| panic!("{next} is missing or out of order"));
            at += found + next.len();
        }
    }

    /// The steps a shipped open makes that no other test misses, and the
    /// marks ended only after the clear that reads them: ended first, or by
    /// an open that does not clear, the circle whose user asked for the
    /// repair would not be told.
    #[test]
    fn a_shipped_open_ends_the_repair_marks_after_the_clear_that_reads_them() {
        let open = shipped(include_str!("open.rs"));
        // Comments out: a step that is commented out is not made.
        let passes = body_of(open, "    fn production() -> Self {\n", "\n    }\n")
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        let (every, rest) = passes.split_once("once: vec![").expect("the once-only");
        let (once, opened) = rest.split_once("once_opened: vec![").expect("the last");
        for (steps, step) in [
            (
                every,
                "Box::new(|cx| changes::sweep_location_rows(cx.store)),",
            ),
            (once, "Box::new(clear_unrecorded_self_updates),"),
            (once, "Box::new(end_repairs),"),
            (
                opened,
                "Box::new(|cx, _| changes::mark_legacy_pending(cx.store, cx.notes)),",
            ),
        ] {
            assert!(steps.contains(step), "an open no longer makes {step}");
            assert_eq!(passes.matches(step).count(), 1);
        }
        assert_in_order(once, &["clear_unrecorded_self_updates", "end_repairs"]);
    }

    /// The order of the open, held where no test can read it back: the
    /// `SQLite` gate, the single-session guard, the store, the pass, the
    /// runtime, and then the three settings, none of them behind a branch.
    /// The runtime and its settings are one function, the only one that
    /// makes a runtime, so one made for a session opened anew has them too.
    #[test]
    fn the_open_runs_in_its_order_and_sets_the_hold_on_every_path() {
        let open = shipped(include_str!("open.rs"));
        assert_in_order(
            body_of(open, "fn open_host(", "\n}\n"),
            &[
                "crate::sqlcipher_init::ensure()",
                "LiveSessionGuard::acquire(",
                "SqliteAccountStorage::open_encrypted",
                "pass.sweep(",
                "session_config(&parts, &storage)",
                "build_runtime(&parts, config)?",
                "pass.finish(",
                "SessionHost::assemble(",
            ],
        );
        assert_in_order(
            body_of(open, "fn build_runtime(", "\n}\n"),
            &[
                "AccountDeviceRuntime::open(",
                ".set_periodic_maintenance_policy(PeriodicMaintenancePolicy::Disabled)",
                "runtime.set_reinit_auto_upgrade_tiers(ReInitAutoUpgradeTiers {\n        direct_messages: false,\n        multi_member_groups: false,\n    });",
                "runtime.set_post_quantum_upgrade_hold(Some(POST_QUANTUM_HOLD));",
                "Ok(runtime)",
            ],
        );
        assert_eq!(open.matches("AccountDeviceRuntime::open(").count(), 1);
        assert_eq!(open.matches("build_runtime(").count(), 2);
        assert_eq!(open.matches("set_post_quantum_upgrade_hold(").count(), 1);
        assert_eq!(open.matches("set_reinit_auto_upgrade_tiers(").count(), 1);
        // No ciphersuite setter. Its name is in two pieces because
        // check_no_ciphersuite_override.sh refuses it whole on any line of
        // this tree.
        assert!(!include_str!("open.rs").contains(concat!("supported_", "ciphersuites")));
        assert_eq!(open.matches("SessionHost::assemble(").count(), 1);
        // A step that reads the runtime is lent it shared: nothing in the
        // pass can send, advance or drain.
        assert!(open.contains("dyn Fn(&PassCx<'_>, &Runtime) -> StorageResult<()>"));
        assert!(!open.contains("&mut Runtime"));

        // A hold finishes the pass before it opens the gate.
        let host = shipped(include_str!("host.rs"));
        let hold = body_of(host, "fn hold<'a>(", "\n    }\n");
        let finished = hold.find("self.pass.finish(").expect("the pass");
        assert!(finished < hold.find("self.gate.set(").expect("the gate"));
        assert!(finished < hold.find("self.gate.set_background(").expect("the gate"));
        assert!(finished < hold.find("Ok(Receive").expect("the guard"));

        // A session opened anew runs the pass on the bare handle, lets go of
        // the runtime it had, and only then builds the next with the same
        // function, waiting on nothing while it has none.
        let reopen = body_of(host, "pub async fn reopen_if_outrun(", "\n    }\n");
        assert_in_order(
            reopen,
            &[
                "self.pass.sweep_again(",
                "drop(slot.take());",
                "super::open::session_config(&self.parts, &self.store)",
                "super::open::build_runtime(&self.parts, config)",
                "slot.insert(",
                "route_at_open(",
                "self.pass.caught_up();",
                "self.pass.finish(",
            ],
        );
        let dropped = reopen.find("drop(slot.take());").expect("the drop");
        let stored = reopen.find("slot.insert(").expect("the store-back");
        assert!(!reopen[dropped..stored].contains(".await"));
        assert_eq!(host.matches("build_runtime(").count(), 1);
    }

    /// A shipped open draws from the operating system's entropy: no
    /// parameter of the production entry can name another source, and the
    /// entries that can are compiled for tests alone.
    #[test]
    fn a_shipped_open_can_be_given_no_entropy_source_but_the_operating_systems() {
        let open = shipped(include_str!("open.rs"));
        let entry = body_of(open, "    pub fn open(\n", "\n    }\n");
        let (signature, body) = entry
            .split_once(") -> Result<Self, OpenError> {")
            .expect("the entry's signature");
        for word in [
            "entropy",
            "Entropy",
            "Clock",
            "wall",
            "uptime",
            "TestOpening",
            "Passes",
        ] {
            assert!(!signature.contains(word), "the entry takes {word}");
        }
        assert!(body.contains("entropy: Arc::new(OsEntropy),"));
        assert!(body.contains("passes: Passes::production(),"));

        for test_only in [
            "pub struct TestOpening<'a>",
            "pub struct TestOpenOptions {",
            "impl Default for TestOpenOptions",
            "convergence: Option<Arc<dyn cgka_engine::ConvergenceClock>>,\n    progress",
            "relay_map: Option<crate::test_seams::RelayMap>,\n    #[cfg",
            "relay_map: None,\n            #[cfg",
            "if let Some(map) = o.relay_map {",
            "let config = match o.convergence {",
            "pub fn open_for_test(",
            "pub fn open_unencrypted(",
            "pub(crate) fn open_as_shipped_for_test(",
            "fn open_on(",
            "pub fn open_keyed_for_test(",
            "pub fn open_keyed_reporting_for_test(",
            "pub(super) fn open_with_passes(",
            "impl UpgradeMarker for AtomicBool",
        ] {
            let at = open.find(test_only).expect("the item");
            let before = open[..at].trim_end();
            assert!(
                before.ends_with("#[cfg(any(test, feature = \"test-utils\"))]"),
                "{test_only} is compiled into a shipped build"
            );
        }
        // Nothing else builds an opening or names a source.
        assert_eq!(open.matches("open_host(Opening {").count(), 2);
        assert_eq!(open.matches("with_maintenance_sources(").count(), 1);
        for other in [include_str!("host.rs"), include_str!("reads.rs")] {
            let other = shipped(other);
            for word in [
                "EntropySource",
                "OsEntropy",
                "with_maintenance_sources",
                "open_host(",
            ] {
                assert!(!other.contains(word), "{word} is named outside the open");
            }
        }
    }

    #[tokio::test]
    async fn a_second_session_over_the_same_store_is_refused_until_the_first_is_dropped() {
        let dir = tempfile::TempDir::new().expect("a directory");
        let keys = Keys::generate();
        let first =
            SessionHost::open_unencrypted(dir.path(), &keys, client()).expect("the first opens");

        // Refused before the store is touched: no pass of the second runs.
        let trail = Trail::default();
        let second = SessionHost::open_with_passes(
            opening(dir.path(), &keys, Marker::new(&trail)),
            passes(&trail, None),
        );
        assert!(matches!(second, Err(OpenError::SessionHeld)));
        assert!(trail_of(&trail).is_empty(), "the refused open ran its pass");

        // The guard is the file's, never the process's.
        let elsewhere = tempfile::TempDir::new().expect("a directory");
        let other = SessionHost::open_unencrypted(elsewhere.path(), &keys, client())
            .expect("another store opens beside the first");
        drop(other);

        drop(first);
        SessionHost::open_unencrypted(dir.path(), &keys, client())
            .expect("the store opens again once its session is gone");
    }

    #[test]
    fn a_store_that_does_not_open_is_unreadable_and_names_no_path() {
        let parent = tempfile::TempDir::new().expect("a directory");
        let dir = parent.path().join("NeedleStoreDirQuux9");
        // A directory where the database file should be.
        std::fs::create_dir_all(StorageConfig::new(&dir).database_path()).expect("planted");
        let Err(refused) = SessionHost::open_unencrypted(&dir, &Keys::generate(), client()) else {
            panic!("a directory is not a database");
        };
        assert_eq!(refused, OpenError::StoreUnreadable);
        assert!(!format!("{refused:?}").contains("Quux9"));

        // The refusal released the store's path.
        std::fs::remove_dir_all(StorageConfig::new(&dir).database_path()).expect("removed");
        SessionHost::open_unencrypted(&dir, &Keys::generate(), client())
            .expect("the store opens once it can");
    }

    #[test]
    fn the_session_opens_with_the_pinned_policy() {
        let dir = tempfile::TempDir::new().expect("a directory");
        SessionHost::open_unencrypted(dir.path(), &Keys::generate(), client())
            .expect("a session opens under the pinned convergence policy");
        assert_eq!(
            app_message_past_epoch_limit(),
            V1_APP_MESSAGE_PAST_EPOCH_LIMIT
        );
        assert_eq!(
            app_message_past_epoch_limit(),
            u64::try_from(DEFAULT_MAX_PAST_EPOCHS).expect("a small constant"),
            "Rule 5: the app-message window is the MLS past-epoch window"
        );
        assert_eq!(
            max_rewind_commits(),
            5,
            "Rule 5: convergence policy v1 rewinds 5 commits"
        );
    }

    /// MDK's forensic recorder writes raw group ids and relay URLs: the
    /// session runs the disabled one it is built with.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_session_records_no_forensic_audit() {
        let dir = tempfile::TempDir::new().expect("a directory");
        let host = SessionHost::open_unencrypted(dir.path(), &Keys::generate(), client())
            .expect("a session opens");
        // The recorder's own rendering, which carries one flag and nothing
        // else: the guards keep its trait's name out of the tree.
        let recorder = host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold")
            .local(None, |rt| format!("{:?}", rt.audit_recorder()));
        assert_eq!(recorder, "SharedRecorder { enabled: false, .. }");
    }

    #[test]
    fn a_circles_components_are_mdks_defaults_and_haven_two() {
        let components = haven_app_components();
        assert!(components.is_superset(&default_group_components()));
        assert!(components.contains(&NOSTR_ROUTING_COMPONENT_ID));
        assert!(components.contains(&GROUP_MESSAGE_RETENTION_COMPONENT_ID));
        assert_eq!(components.len(), default_group_components().len() + 2);
        // While a leaf does not list it, MDK refuses a commit that would
        // replace its circle by a successor (T-REINIT-STATE).
        assert!(!components.contains(&GROUP_REINIT_COMPONENT_ID));
    }

    /// The stores an earlier release's engine wrote, one circle each.
    const ENGINE_STORES: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/engine_stores/v0.10.4"
    );

    /// The identity the stores were written under.
    fn store_identity() -> Keys {
        use sha2::{Digest, Sha256};
        (0_u64..)
            .find_map(|counter| {
                let mut hasher = Sha256::new();
                hasher.update(b"probe-0175-identity-v1");
                hasher.update(b"alice");
                hasher.update(counter.to_be_bytes());
                Keys::parse(&hex::encode(hasher.finalize())).ok()
            })
            .expect("a key")
    }

    /// A session of this version over a copy of one of the stores, with what
    /// it told the circle.
    struct Upgraded {
        host: SessionHost,
        notes: Arc<InMemoryCommitNotes>,
        marker: Arc<AtomicBool>,
        circle: GroupId,
        _dir: tempfile::TempDir,
    }

    fn upgraded(store: &str) -> Upgraded {
        upgraded_on(store, Arc::new(SystemWallClock))
    }

    /// [`upgraded`], the session reading `wall` for the time.
    fn upgraded_on(store: &str, wall: Arc<dyn WallClock>) -> Upgraded {
        upgraded_with(store, wall, Passes::production())
    }

    /// [`upgraded_on`], the session's pass made of `passes`.
    fn upgraded_with(store: &str, wall: Arc<dyn WallClock>, passes: Passes) -> Upgraded {
        let from = Path::new(ENGINE_STORES).join(store);
        let dir = tempfile::TempDir::new().expect("a directory");
        let db_path = dir.path().join("store.sqlite");
        std::fs::copy(from.join("store.sqlite"), &db_path).expect("the store is copied");
        let circle = std::fs::read_to_string(from.join("group_id.hex")).expect("the circle's id");
        let circle = GroupId::new(hex::decode(circle.trim()).expect("hex"));
        let notes = Arc::new(InMemoryCommitNotes::default());
        let marker = Arc::new(AtomicBool::new(false));
        let keys = store_identity();
        let host = SessionHost::open_with_passes(
            TestOpening {
                db_path,
                key: SqlCipherKey::new("probe 0175 sqlcipher key").expect("the stores' key"),
                keys: &keys,
                client: client(),
                latch: Arc::default(),
                notes: notes.clone(),
                marker: marker.clone(),
                entropy: Arc::new(OsEntropy),
                options: TestOpenOptions {
                    wall,
                    ..TestOpenOptions::default()
                },
            },
            passes,
        )
        .expect("the store opens");
        Upgraded {
            host,
            notes,
            marker,
            circle,
            _dir: dir,
        }
    }

    /// Reads the circle after one advance and one drain of a full hold:
    /// whether the hold made the advance, whether a commit is pending, and
    /// what the relays were asked meanwhile.
    async fn carried_on(up: &Upgraded) -> (Result<(), NotMade>, bool, CallTally) {
        let mut drive = up.host.drive().await.expect("a hold");
        let advanced = match drive.advance(&up.circle, std::future::pending()).await {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(_)) => panic!("the first advance fails"),
            Err(not_made) => Err(not_made),
        };
        assert!(drive.drain().await.is_ok(), "the first drain fails");
        let asked = up.host.gate().take_tally();
        let pending = drive
            .pending_commit(&up.circle)
            .unwrap_or_else(|_| panic!("the pending commit is read"))
            .is_some();
        drop(drive);
        (advanced, pending, asked)
    }

    fn pending_records(up: &Upgraded) -> usize {
        up.host
            .store()
            .list_outbound_fanouts()
            .unwrap_or_else(|_| panic!("the records are listed"))
            .iter()
            .filter(|record| matches!(record.mls_state(), FanoutMlsState::Pending(_)))
            .count()
    }

    /// A store an earlier release left a pending record in, for a commit
    /// that is no longer staged, is swept before anything can advance it:
    /// the record is gone by the time the session exists, the circle is
    /// told, and the first advance and drain ask no relay for anything.
    #[tokio::test]
    async fn a_record_an_earlier_release_left_for_no_staged_commit_is_gone_before_any_advance() {
        for (store, told) in [
            ("removal-undone", ChangeNote::MayBeOutOfStep),
            ("self-update-superseded", ChangeNote::MayBeOutOfStep),
        ] {
            let up = upgraded(store);
            assert!(!up.host.open_pass_unfinished(), "{store}");
            assert!(up.marker.load(Ordering::Acquire), "{store}");
            assert!(records_left(up.host.store()).is_empty(), "{store}");
            assert_eq!(up.notes.peek(&up.circle), [told], "{store}");
            let view = up.host.view(&up.circle).expect("the circle is read");
            assert_eq!(view.standing, Standing::Live, "{store}");
            assert!(view.pending_commit.is_none(), "{store}");
            assert_eq!(view.members.as_ref().map(Vec::len), Ok(2), "{store}");
            // Nothing is staged behind the circle's roster: nothing is unsent.
            assert!(!view.removal_unsent, "{store}");

            assert_eq!(
                carried_on(&up).await,
                (Ok(()), false, CallTally::default()),
                "{store}"
            );
            assert!(records_left(up.host.store()).is_empty(), "{store}");
        }
    }

    /// A commit an earlier release applied keeps its record, as confirmed:
    /// the relays it was frozen for are still owed it, and nothing is left
    /// pending behind it. Read from the store, not by advancing the circle:
    /// an advance resumes the record's fanout, and the relays it names are
    /// public hosts no test dials.
    #[tokio::test]
    async fn a_record_an_earlier_release_left_for_an_applied_commit_is_kept_as_confirmed() {
        let up = upgraded("removal-applied");
        assert!(!up.host.open_pass_unfinished());
        let records = up
            .host
            .store()
            .list_outbound_fanouts()
            .unwrap_or_else(|_| panic!("the records are listed"));
        assert_eq!(records.len(), 1);
        assert!(matches!(records[0].mls_state(), FanoutMlsState::Confirmed));
        assert!(records[0]
            .target_statuses()
            .iter()
            .any(|status| *status != FanoutTargetStatus::Accepted));
        assert!(up.notes.peek(&up.circle).is_empty());
        let view = up.host.view(&up.circle).expect("the circle is read");
        assert!(view.pending_commit.is_none());
        assert!(!view.removal_unsent);
        assert_eq!(view.members.as_ref().map(Vec::len), Ok(1));
        let rx = up
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        assert!(rx
            .pending_commit(&up.circle)
            .unwrap_or_else(|_| panic!("the pending commit is read"))
            .is_none());
        drop(rx);
        assert_eq!(up.host.gate().take_tally(), CallTally::default());
    }

    /// The control: a commit an earlier release left staged and recorded is
    /// the runtime's to finish. Its record stands and the circle is told
    /// nothing.
    #[tokio::test]
    async fn a_record_an_earlier_release_left_for_a_staged_commit_stands() {
        let up = upgraded("removal-pending");
        assert!(!up.host.open_pass_unfinished());
        assert!(up.marker.load(Ordering::Acquire));
        assert_eq!(pending_records(&up), 1);
        assert!(up.notes.peek(&up.circle).is_empty());
        let view = up.host.view(&up.circle).expect("the circle is read");
        assert_eq!(view.standing, Standing::Live);
        assert!(view.pending_commit.is_some());
        assert_eq!(
            up.host
                .read_groups(|groups| groups.recovery(&up.circle))
                .map(|recovery| recovery.commit),
            Some(crate::nostr::mls::CommitStanding::Recorded)
        );
    }

    /// A commit an earlier release left staged with no record is never sent
    /// by the runtime. A change is told as not made. A removal holds its
    /// circle instead, told as unsent, with no location sealed for it and
    /// no advance made, until it is asked again.
    #[tokio::test]
    async fn a_commit_an_earlier_release_staged_with_no_record_is_told_or_held() {
        for (store, told, commit, sealing, advanced) in [
            (
                "removal-staged",
                vec![],
                CommitStanding::RemovalUnsent,
                Err(SealHeld::RemovalUnsent),
                Err(NotMade::RemovalUnsent),
            ),
            (
                "invite-staged",
                vec![ChangeNote::ChangeUndone],
                CommitStanding::None,
                Ok(()),
                Ok(()),
            ),
        ] {
            let up = upgraded(store);
            // Unrouted: the open could not read the circle's routing component.
            let routing = up.host.routing();
            for held in marmot_session::TransportRoutingPolicy::group_subscriptions(routing) {
                if held.group_id == up.circle {
                    routing.set_circle(held.transport_group_id, None);
                }
            }
            assert!(!up.host.open_pass_unfinished(), "{store}");
            assert!(records_left(up.host.store()).is_empty(), "{store}");
            assert_eq!(up.notes.peek(&up.circle), told, "{store}");
            for _ in 0..2 {
                assert_eq!(
                    up.host
                        .read_groups(|groups| groups.recovery(&up.circle))
                        .map(|recovery| recovery.commit),
                    Some(commit),
                    "{store}"
                );
                let mut rx = up
                    .host
                    .receive(DriveMode::FinishOnly)
                    .await
                    .expect("a hold");
                assert_eq!(rx.sealing(&up.circle).map(|_| ()), sealing, "{store}");
                rx.settled();
                drop(rx);
                assert_eq!(
                    carried_on(&up).await,
                    (advanced, false, CallTally::default()),
                    "{store}"
                );
            }
        }
    }

    /// The removal an earlier release left staged with no record is asked
    /// again, as the user's change, by the first hold once its circle is
    /// routed: held unsent by a hold that may not send, made by the first
    /// that may.
    #[tokio::test]
    async fn a_removal_an_earlier_release_staged_with_no_record_is_asked_again_once_routed() {
        let wall = Arc::new(WallAhead::default());
        let up = upgraded_on("removal-staged", wall.clone());
        let (h, _) = up
            .host
            .view(&up.circle)
            .expect("the circle is read")
            .routing
            .clone()
            .expect("the circle's routing");
        let relay = crate::relay::scripted_relay::ScriptedRelay::start();
        up.host.routing().set_circle(
            h.to_vec(),
            Some(crate::relay::runtime_transport::CircleRoute {
                group: up.circle.clone(),
                relays: vec![cgka_traits::TransportEndpoint(relay.url().to_owned())],
                retained_since: None,
            }),
        );

        let rx = up
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        assert!(rx
            .pending_commit(&up.circle)
            .unwrap_or_else(|_| panic!("the pending commit is read"))
            .is_some());
        drop(rx);
        assert!(
            relay.published().is_empty(),
            "a hold that may not send sent it"
        );
        assert_eq!(up.host.take_asked_again().len(), 1);

        wall.pass();
        let (advanced, pending, _) = carried_on(&up).await;
        assert_eq!((advanced, pending), (Ok(()), false));
        assert_eq!(relay.published().len(), 1, "the removal is not sent");
        assert!(
            !up.host
                .view(&up.circle)
                .expect("the circle is read")
                .removal_unsent
        );
    }

    /// Of a circle's rows, only an event parked raw is handed back, and it is
    /// handed back once. A copy that ended, or halted, keeps every row.
    #[tokio::test]
    async fn only_events_parked_raw_in_a_live_circle_are_handed_back() {
        use cgka_traits::message::MessageRecord;
        use cgka_traits::{Timestamp, TransportEnvelope, TransportMessage, TransportSource};

        let (party, [group]) = party_with_circles().await;
        let store = party.host.store();
        let raw: fn(TransportMessage) -> StoredMessagePayload = StoredMessagePayload::raw_transport;
        let opened: fn(TransportMessage) -> StoredMessagePayload =
            StoredMessagePayload::openmls_wire;
        let planted = [
            (raw, MessageState::Retryable, MessageState::PeelDeferred),
            (opened, MessageState::Retryable, MessageState::Retryable),
            (raw, MessageState::Processed, MessageState::Processed),
            (raw, MessageState::Failed, MessageState::Failed),
        ];
        let id = |n: usize| MessageId::new(vec![u8::try_from(n).expect("few rows"); 32]);
        for (n, (payload, state, _)) in planted.iter().enumerate() {
            let message = TransportMessage {
                id: id(n),
                payload: vec![7; 64],
                timestamp: Timestamp(1),
                causal_deps: vec![],
                source: TransportSource("nostr".to_owned()),
                envelope: TransportEnvelope::GroupMessage {
                    transport_group_id: vec![7; 32],
                },
            };
            store
                .put_message(&MessageRecord {
                    id: id(n),
                    group_id: group.clone(),
                    epoch: EpochId(0),
                    state: *state,
                    payload: payload(message).encode().expect("encodes"),
                    deferred_peel: None,
                })
                .unwrap_or_else(|_| panic!("the row is planted"));
        }
        let states = || {
            [0, 1, 2, 3].map(|n| {
                let row = store.get_message(&id(n));
                row.unwrap_or_else(|_| panic!("the row is read")).state
            })
        };
        let handed_back = || {
            hand_back_parked_input(store, &group).unwrap_or_else(|_| panic!("the circle is read"))
        };

        let live = store.get_group(&group).expect("the record");
        let mut ended = live.clone();
        ended.removed = true;
        let mut halted = live.clone();
        halted.unrecoverable = true;
        for kept in [ended, halted] {
            store.put_group_keeping_roster(&kept).expect("written");
            assert!(!handed_back());
            assert_eq!(states(), planted.map(|(_, before, _)| before));
        }
        store.put_group_keeping_roster(&live).expect("written");

        assert!(handed_back());
        assert_eq!(states(), planted.map(|(.., after)| after));
        assert!(!handed_back(), "handed back twice");
    }

    /// One circle whose record cannot be read holds back neither the pass
    /// nor any other circle, and is told as unread, never as healthy.
    #[tokio::test]
    async fn a_circle_whose_record_cannot_be_read_holds_back_nothing_else() {
        let (party, [broken, sound]) = party_with_circles().await;
        let key = StorageConfig::test_sqlcipher_key().expect("the test key");
        let db = party.db_path();
        let closed = party.closed();
        corrupt_group_record_for_test(&db, &key, &broken).expect("the record is overwritten");
        let party = closed.opened();

        assert!(!party.host.open_pass_unfinished());
        assert_eq!(party.host.session_held(), None);
        assert!(party.host.drive().await.is_ok());
        let recovery = |group: &GroupId| {
            party
                .host
                .read_groups(|groups| groups.recovery(group))
                .expect("the circle is held")
        };
        assert!(!recovery(&sound).unread && !recovery(&sound).quarantined);
        let broken = recovery(&broken);
        assert!(
            broken.unread || broken.quarantined,
            "an unreadable circle read as healthy"
        );
    }
}
