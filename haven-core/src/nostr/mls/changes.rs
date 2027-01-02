//! What a circle change and a location send do with a hold in hand, and the
//! one reading of what the runtime returns for them ([`fold_effects`]).
//!
//! MDK stages, records, sends, confirms and undoes every change (Security
//! Rule 13). What is Haven's here is what MDK has no record of: whom a
//! removal named once MDK has undone it, which change the user asked for, the
//! notes a circle is told, and that a location never outlives the call that
//! sealed it.

use std::collections::HashSet;

use cgka_traits::engine::{
    GroupEvent, SendIntent, SupersededIntentKind, SupersededIntentOutcome, SupersededIntentReport,
};
use cgka_traits::message::MessageState;
use cgka_traits::storage::{
    ChangeNotDelivered, ChangeOrigin, GroupStorage, MessageStorage, OutboundFanoutStorage,
    OutboundIntentStorage, StorageError, StorageResult,
};
use cgka_traits::FanoutMlsState;
use marmot_session::AccountResult;
use storage_sqlite::SqliteAccountStorage;

use super::commit_notes::{AskedChange, BroughtBack, ChangeNote, ChangeNotice, CommitNotes};
use super::host::{intent_group, Drive, NotMade, Receive, SealHeld, SessionHost, UnsentRemoval};
use super::receive::{note_taken_out, MAX_REQUEUE_ATTEMPTS};
use super::types::{AccountDeviceEffects, EpochState, GroupId, MemberId, MessageId};
use crate::relay::fanout::reroute_named;

/// MDK's name for a removal's intent kind (`SupersededIntentKind::as_str`,
/// `send_intent_kind_str`), as its records and events carry it.
const REMOVE_MEMBERS: &str = "remove_members";

/// MDK's reason for an event that fits none of its relays.
const EVENT_TOO_LARGE: &str = "event_too_large";

const UNNOTED: &str = "a change's outcome could not be recorded";

/// The key a removal is kept under while its call is in progress: before the
/// call no commit or queued change carries it yet. One per circle, since a
/// circle has one change in progress at a time.
fn unstaged() -> MessageId {
    MessageId::new(Vec::new())
}

// ── Before the runtime reads the store ──────────────────────────────────────

/// Deletes every location a store holds unsent: each queued location and
/// each location's fanout record, in every circle. A location is sent only
/// by the call that sealed it ([`send_location`]); one left by a process that
/// died mid-send is never sent by a later one.
pub(super) fn sweep_location_rows(store: &SqliteAccountStorage) -> StorageResult<()> {
    for group in store.list_groups()? {
        for queued in store.list_queued_outbound_intents(&group)? {
            if matches!(queued.intent, SendIntent::AppMessage { .. }) {
                store.delete_queued_outbound_intent(&queued.id)?;
            }
        }
    }
    for row in store.list_outbound_fanouts()? {
        if row.application_message().is_some() {
            store.delete_outbound_fanout(row.message_id())?;
        }
    }
    Ok(())
}

/// The intents that change a circle, as opposed to a location or the
/// engine's own maintenance.
const fn changes_group(intent: &SendIntent) -> bool {
    matches!(
        intent,
        SendIntent::Invite { .. }
            | SendIntent::RemoveMembers { .. }
            | SendIntent::UpdateAppComponents { .. }
            | SendIntent::UpdateGroupData { .. }
            | SendIntent::EnableDisbanding { .. }
            | SendIntent::Disband { .. }
    )
}

/// Asks already spent on a queued removal: one MDK queued again after
/// branch selection withdrew it has spent them all.
const fn asks_spent(reissue_attempts: u32) -> u32 {
    if reissue_attempts > 0 {
        MAX_REQUEUE_ATTEMPTS
    } else {
        0
    }
}

/// Drops every change an upgraded store holds queued, each circle told first
/// ([`ChangeNote::QueuedChangeDropped`]; for a removal
/// [`ChangeNote::QueuedRemovalDropped`], with whom it names kept beside it,
/// which holds the circle's sends while one of them is listed). Run once, at
/// the first open of a store an earlier version wrote: a change it queued is
/// never made at a later epoch unasked. After that, the queue is MDK's.
///
/// The copy of a change that is being made — a pending commit's own intent
/// carries the same intent — or that was made goes without a word. A change
/// whose circle cannot be told stays queued, with everything queued behind
/// it, and the pass fails, to run again.
pub(super) fn drop_queued_changes(
    store: &SqliteAccountStorage,
    notes: &dyn CommitNotes,
) -> StorageResult<()> {
    let rows = store.list_outbound_fanouts()?;
    for group_id in store.list_groups()? {
        let mut being_made = Vec::new();
        for origin in rows
            .iter()
            .filter(|row| row.group_id() == Some(&group_id))
            .filter(|row| matches!(row.mls_state(), FanoutMlsState::Pending(_)))
            .filter_map(|row| row.pending_origin_message_id())
        {
            being_made.extend(store.own_commit_intent(origin)?.map(|own| own.intent));
        }
        // And the copy of a change already made: MDK keeps a confirmed
        // commit's intent through its rewind horizon. Never of a removal:
        // one asked again for a member invited back since is a new removal.
        for own in store.list_own_commit_intents(Some(&group_id))? {
            if !matches!(own.intent, SendIntent::RemoveMembers { .. })
                && matches!(
                    store.get_message(&own.commit_id).map(|stored| stored.state),
                    Ok(MessageState::Processed)
                )
            {
                being_made.push(own.intent);
            }
        }
        // A circle whose record cannot be read is still told, from epoch 0.
        let epoch = store.get_group(&group_id).map_or(0, |group| group.epoch.0);
        for queued in store.list_queued_outbound_intents(&group_id)? {
            if !changes_group(&queued.intent) {
                continue;
            }
            if !being_made.contains(&queued.intent) {
                let named: &[MemberId] = match &queued.intent {
                    SendIntent::RemoveMembers { members, .. } => members,
                    _ => &[],
                };
                let dropped = if named.is_empty() {
                    ChangeNote::QueuedChangeDropped
                } else {
                    ChangeNote::QueuedRemovalDropped
                };
                let told = (named.is_empty()
                    || notes.keep_removal_targets(
                        &group_id,
                        named,
                        epoch,
                        asks_spent(queued.reissue_attempts),
                    ))
                    && notes.note(&group_id, dropped);
                if !told {
                    return Err(StorageError::Backend(UNNOTED.to_owned()));
                }
            }
            store.delete_queued_outbound_intent(&queued.id)?;
        }
    }
    Ok(())
}

/// Keeps, for each commit an upgraded store holds pending under a record
/// that names no change, the change it carries ([`AskedChange`]), by its
/// stored commit message: MDK keeps no record of such a commit's outcome,
/// so Haven tells an undo of it and holds the circle for whom a removal
/// named. Run once, last in the
/// upgrade's pass, when only records that still describe their circle's
/// pending commit are left.
pub(super) fn mark_legacy_pending(
    store: &SqliteAccountStorage,
    notes: &dyn CommitNotes,
) -> StorageResult<()> {
    for row in store.list_outbound_fanouts()? {
        let (FanoutMlsState::Pending(_), Some(group_id), None, None) = (
            row.mls_state(),
            row.group_id(),
            row.host_change_kind(),
            row.queued_intent_id(),
        ) else {
            continue;
        };
        let Some(origin) = row.pending_origin_message_id() else {
            continue;
        };
        // A commit the engine made by itself names no intent: nobody asked.
        let Some(intent) = store.own_commit_intent(origin)?.map(|own| own.intent) else {
            continue;
        };
        let removes: &[MemberId] = match &intent {
            SendIntent::RemoveMembers { members, .. } => members,
            _ => &[],
        };
        if !notes.keep_asked_change(group_id, origin, removes) {
            return Err(StorageError::Backend(UNNOTED.to_owned()));
        }
    }
    Ok(())
}

// ── A location ──────────────────────────────────────────────────────────────

/// Seals and sends one location for `group`, in whatever hold `rx` is.
///
/// `circle` is its transport group id. The location is pinned to the
/// circle's current epoch, so it is refused rather than queued when the
/// circle cannot take it now, and each of the circle's relays is asked once.
///
/// A location is never kept: its fanout record is deleted when the call
/// returns, or when its future is dropped, while the hold is still held. A
/// location that did not go out now is not sent by a later call.
///
/// # Errors
///
/// [`LocationHeld`]: nothing was sealed. Inside it, MDK's, typed.
pub async fn send_location(
    rx: &mut Receive<'_>,
    host: &SessionHost,
    circle: [u8; 32],
    group: &GroupId,
    payload: Vec<u8>,
) -> Result<AccountResult<AccountDeviceEffects>, LocationHeld> {
    let sends_epoch = host.gate().sends_epoch();
    send_location_read(rx, host, circle, group, payload, sends_epoch)
        .await
        .map(|(sent, _event)| sent)
}

/// [`send_location`], also handing back the event it sent, read from its
/// record before the record is deleted: `None` when nothing was recorded, or
/// the record could not be read.
///
/// No relay is written to once sends have been ended since `sends_epoch` was
/// read ([`PublishGate::ended_since`]).
///
/// [`PublishGate::ended_since`]: crate::relay::runtime_transport::PublishGate::ended_since
///
/// # Errors
///
/// As [`send_location`].
pub async fn send_location_read(
    rx: &mut Receive<'_>,
    host: &SessionHost,
    circle: [u8; 32],
    group: &GroupId,
    payload: Vec<u8>,
    sends_epoch: u64,
) -> Result<
    (
        AccountResult<AccountDeviceEffects>,
        Option<nostr::prelude::Event>,
    ),
    LocationHeld,
> {
    settle_owed_holds(rx, host);
    settle_refused_drains(rx, host);
    if removal_unmade(rx, host, group) {
        return Err(LocationHeld::RemovalUnmade);
    }
    let rt = rx.sealing(group).map_err(LocationHeld::Sealing)?;
    let _rows = LocationRows {
        store: host.store(),
        group,
    };
    let sent = match rt.epoch_pin(group) {
        Ok(pin) => {
            let _permit = host.gate().location_send(circle.to_vec(), sends_epoch);
            Box::pin(rt.send(SendIntent::AppMessage {
                group_id: group.clone(),
                payload,
                expected_epoch: Some(pin),
                only_to_members: None,
            }))
            .await
        }
        Err(error) => Err(error),
    };
    rx.settled();
    // Read while `_rows` still keeps the record.
    let event = sent_location(host.store(), group);
    Ok((sent, event))
}

/// The location event recorded for `group`, if one is.
fn sent_location(store: &SqliteAccountStorage, group: &GroupId) -> Option<nostr::prelude::Event> {
    let rows = store.list_outbound_fanouts_for_group(group).ok()?;
    let row = rows
        .iter()
        .find(|row| row.application_message().is_some())?;
    transport_nostr_peeler::NostrTransportEvent::from_transport_message(&row.request().message)
        .ok()?
        .to_verified_nostr_event()
        .ok()
}

/// Why [`send_location`] sealed nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocationHeld {
    /// As [`Receive::sealing`] answered.
    Sealing(SealHeld),
    /// Somebody a removal set aside unmade named is still listed, or a
    /// removal is kept that no hold was written for, or a queued change its
    /// relays refused for authentication is not settled yet, or the notes or
    /// the roster could not say (decisions 238, 250).
    RemovalUnmade,
}

/// Deletes the circle's location records when dropped: after the send
/// returned, or with its future.
struct LocationRows<'a> {
    store: &'a SqliteAccountStorage,
    group: &'a GroupId,
}

impl Drop for LocationRows<'_> {
    fn drop(&mut self) {
        let Ok(rows) = self.store.list_outbound_fanouts_for_group(self.group) else {
            log::warn!("[Changes] a circle's location records could not be read");
            return;
        };
        for row in rows
            .iter()
            .filter(|row| row.application_message().is_some())
        {
            if self.store.delete_outbound_fanout(row.message_id()).is_err() {
                // The next open's sweep deletes it.
                log::warn!("[Changes] a location record could not be deleted");
            }
        }
    }
}

// ── A change the user asked for ─────────────────────────────────────────────

/// What became of a change the user asked for, read once its call returned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Made {
    /// A relay acknowledged its commit and it is applied.
    Confirmed,
    /// Every relay proved it refused it, or it fits none of them: undone.
    RolledBack,
    /// Its commit is recorded and no relay has acknowledged it yet: MDK
    /// sends it again.
    Unresolved,
    /// It waits for the circle's convergence, and is made by the first hold
    /// that may send.
    Queued,
    /// The circle already is as asked.
    AlreadySo,
}

/// Makes one circle change the user asked for, and folds what the call
/// returned ([`fold_effects`]).
///
/// A removal is kept with whom it names before the call, so that a rollback
/// on this or any later pass holds the circle for them.
///
/// # Errors
///
/// [`NotMade`] when nothing was asked of the runtime; otherwise MDK's, typed:
/// matched by the caller, never formatted. A change whose keeping could not
/// be written or read is not asked for ([`ChangeError::Unkept`]).
pub async fn change(
    d: &mut Drive<'_>,
    host: &SessionHost,
    intent: SendIntent,
) -> Result<(Made, AccountDeviceEffects, Folded), ChangeError> {
    let group = intent_group(&intent).clone();
    let (made, effects) = ask(d, host, intent, false).await?;
    let folded = fold_effects(d, host, &effects);
    // Read here whatever the batch resolved: this circle is named by it.
    settle_asked(d, host, &group);
    Ok((made, effects, folded))
}

/// Asks the runtime for one change the user asked for, kept first as
/// [`change`] keeps it, and keyed to what carries it once the call returns.
/// The batch is the caller's to fold.
///
/// Asked `unattended`, for the user rather than by them, a call that fails
/// with nothing left carrying its removal is told and holds the circle as an
/// undone one does: nobody is there to read the error.
///
/// # Errors
///
/// As [`change`].
pub(super) async fn ask(
    d: &mut Drive<'_>,
    host: &SessionHost,
    intent: SendIntent,
    unattended: bool,
) -> Result<(Made, AccountDeviceEffects), ChangeError> {
    let group = intent_group(&intent).clone();
    let store = host.store();
    let notes = host.notes();
    let removes: Vec<MemberId> = match &intent {
        SendIntent::RemoveMembers { members, .. } => members.clone(),
        _ => Vec::new(),
    };
    // A change kept by a call that never returned is settled first: this
    // call keeps its own under the same key.
    settle_asked(d, host, &group);
    let unsettled = notes
        .asked_changes(&group)
        .is_none_or(|kept| kept.iter().any(|change| change.asked == unstaged()));
    if unsettled {
        return Err(ChangeError::Unkept);
    }
    // Without them, what the call wrote cannot be told from what was there.
    let Some(before) = Before::read(store, &group) else {
        return Err(ChangeError::Unkept);
    };
    // What an undo of it is told as (`undone`), written ahead of it.
    let kept = notes.set_removes_nobody(&group, removes.is_empty())
        && notes.keep_asked_change(&group, &unstaged(), &removes);
    if !kept {
        notes.forget_asked_change(&group, &unstaged());
        return Err(ChangeError::Unkept);
    }
    let effects = match d.send_host_change(intent.clone()).await {
        Ok(Ok(effects)) => effects,
        Ok(Err(error)) => {
            // MDK can fail after it recorded or queued the change: what
            // carries it keeps it.
            let mut made = made_of(store, &group, &before, &intent, None);
            if unattended {
                made = made.and_then(|made| left_undone(made, &d.unsent_removal(&group)));
            }
            rekey_unstaged(
                d,
                host,
                &group,
                made.as_ref(),
                &AccountDeviceEffects::default(),
            );
            return Err(ChangeError::Engine(error));
        }
        Err(not_made) => {
            notes.forget_asked_change(&group, &unstaged());
            return Err(ChangeError::NotMade(not_made));
        }
    };
    let made = made_of(store, &group, &before, &intent, Some(&effects));
    rekey_unstaged(d, host, &group, made.as_ref(), &effects);
    // A store that cannot say what the call made claims nothing of it.
    Ok((made.map_or(Made::Unresolved, |made| made.made), effects))
}

/// Why [`change`] made nothing.
///
/// No `Debug`: MDK's error prints identifiers (Security Rule 15).
pub enum ChangeError {
    /// What an undo of it needs could not be kept or read: not asked.
    Unkept,
    /// The host asked the runtime nothing.
    NotMade(NotMade),
    /// MDK refused it: typed, never formatted.
    Engine(marmot_session::AccountError),
}

/// The circle's commit records and queued changes before a change is asked.
struct Before {
    rows: HashSet<MessageId>,
    queued: HashSet<MessageId>,
}

impl Before {
    /// `None` when the store cannot say.
    fn read(store: &SqliteAccountStorage, group: &GroupId) -> Option<Self> {
        let rows = store
            .list_outbound_fanouts_for_group(group)
            .ok()?
            .into_iter()
            .filter(|row| row.application_message().is_none())
            .map(|row| row.message_id().clone())
            .collect();
        let queued = store
            .list_queued_outbound_intents(group)
            .ok()?
            .into_iter()
            .map(|queued| queued.id)
            .collect();
        Some(Self { rows, queued })
    }
}

/// A change's outcome and what carries it now.
struct Outcome {
    made: Made,
    /// The commit or queued change that carries it.
    carried_by: Option<MessageId>,
}

/// What the call made of `intent`: the commit record it wrote, or the queued
/// change, or what its resolutions say. `effects` is `None` for a call that
/// failed: what it neither recorded nor queued is carried by nothing.
/// `None` when the store cannot say.
fn made_of(
    store: &SqliteAccountStorage,
    group: &GroupId,
    before: &Before,
    intent: &SendIntent,
    effects: Option<&AccountDeviceEffects>,
) -> Option<Outcome> {
    let carried = |made, carrier| {
        Some(Outcome {
            made,
            carried_by: Some(carrier),
        })
    };
    if let Some(queued) = effects
        .into_iter()
        .flat_map(|effects| &effects.queued)
        .find(|queued| queued.group_id == *group)
    {
        return carried(Made::Queued, queued.intent_id.clone());
    }
    let written = store
        .list_outbound_fanouts_for_group(group)
        .ok()?
        .into_iter()
        .filter(|row| row.application_message().is_none() && row.host_change_kind().is_some())
        .find(|row| !before.rows.contains(row.message_id()));
    if let Some(row) = written {
        let made = match row.mls_state() {
            FanoutMlsState::Pending(_) => Made::Unresolved,
            FanoutMlsState::RolledBack => Made::RolledBack,
            FanoutMlsState::Confirmed | FanoutMlsState::NotApplicable => Made::Confirmed,
        };
        return carried(made, row.message_id().clone());
    }
    let Some(effects) = effects else {
        let queued = store
            .list_queued_outbound_intents(group)
            .ok()?
            .into_iter()
            .find(|queued| !before.queued.contains(&queued.id) && queued.intent == *intent);
        return Some(queued.map_or(
            Outcome {
                made: Made::AlreadySo,
                carried_by: None,
            },
            |queued| Outcome {
                made: Made::Queued,
                carried_by: Some(queued.id),
            },
        ));
    };
    // Its record is gone already: what the call resolved says.
    let resolved = |confirmed: bool| {
        effects.pending.iter().any(|resolution| {
            matches!(
                (resolution, confirmed),
                (marmot_session::PendingResolution::Confirmed { .. }, true)
                    | (marmot_session::PendingResolution::RolledBack { .. }, false)
            )
        })
    };
    let made = if resolved(true) {
        Made::Confirmed
    } else if resolved(false) {
        Made::RolledBack
    } else {
        Made::AlreadySo
    };
    Some(Outcome {
        made,
        carried_by: None,
    })
}

/// What a failed call nobody reads the error of left of its removal: one
/// nothing carries was undone, unless MDK still holds its commit `unsent`.
/// `None` when that could not be read, so the removal stays kept and holds.
fn left_undone(made: Outcome, unsent: &StorageResult<Option<UnsentRemoval>>) -> Option<Outcome> {
    match unsent {
        Ok(None) if made.carried_by.is_none() => Some(Outcome {
            made: Made::RolledBack,
            ..made
        }),
        Err(_) if made.carried_by.is_none() => None,
        _ => Some(made),
    }
}

/// Moves the change kept under [`unstaged`] to what carries it now, or
/// forgets it once nothing does. One undone in the call is told and held at
/// once. With no `outcome` — the store could not say — it stays as it is,
/// for a later fold to settle.
fn rekey_unstaged(
    rx: &Receive<'_>,
    host: &SessionHost,
    group: &GroupId,
    outcome: Option<&Outcome>,
    effects: &AccountDeviceEffects,
) {
    let notes = host.notes();
    let Some(outcome) = outcome else {
        return;
    };
    let Some(kept) = asked(notes, group, &unstaged()) else {
        return;
    };
    match (&outcome.made, &outcome.carried_by) {
        (Made::RolledBack, carrier) => {
            // Its record may be gone before any later fold reads it.
            let recorded = carrier.as_ref().map_or_else(
                || recorded_in(effects, group),
                |carrier| has_record(host.store(), group, carrier) == Some(true),
            );
            undone(host, group, &kept, recorded);
            if kept.removes.is_empty() || hold(rx, host, group, &kept.removes) != Hold::Unwritten {
                notes.forget_asked_change(group, &unstaged());
            }
        }
        (Made::Unresolved | Made::Queued, Some(carrier)) => {
            if notes.keep_asked_change(group, carrier, &kept.removes) {
                notes.forget_asked_change(group, &unstaged());
            }
        }
        _ => made(host, group, &kept),
    }
}

// ── The fold ────────────────────────────────────────────────────────────────

/// What [`fold_effects`] read of a batch for its caller.
///
/// No `Debug`: it names circles by their MLS group id (Rule 15).
#[derive(Default, Clone, PartialEq, Eq)]
pub struct Folded {
    /// A relay acknowledged a location of the batch.
    pub location_accepted: bool,
    /// The batch re-sent a stored record: a commit, a proposal or a Welcome
    /// an earlier call had begun.
    pub replayed: bool,
    /// The kinds of the user's changes branch selection withdrew in the
    /// batch, each once.
    pub withdrawn: Vec<SupersededIntentKind>,
    /// The invitations this batch told a circle of: a
    /// [`ChangeNote::ReinviteOwed`] or a [`ChangeNote::WelcomeTooLarge`], as
    /// written here, never one that stood.
    pub invites_told: Vec<(GroupId, ChangeNote)>,
}

/// Reads one batch of what the runtime returned, for every circle it names.
///
/// Called inside the hold that made the call, on every plane's batch, each
/// once: whatever call returned it, a change, a location, a receive plane's
/// advance or a drain.
///
/// - A change the user asked for that the batch undid — on any pass, MDK's
///   record or none — holds its circle for whom a removal named while one of
///   them is listed ([`ChangeNote::QueuedRemovalDropped`]), and is told
///   where MDK keeps no record of it.
/// - A queued change MDK refused is told; a removal also holds its circle.
/// - A removal branch selection withdrew and MDK queued again is not made
///   again unattended: its queued copy is deleted, its circle held and told
///   (decision 233).
/// - A queued change whose commit its relays refused for authentication and
///   MDK undid, keeping the change queued, ends as a direct one does: it is
///   deleted and told, and a removal holds its circle (K3.3).
/// - A Welcome every relay of its invitee refused as too large is told once.
///
/// It reads typed fields only: no reason string of MDK's is formatted.
pub fn fold_effects(
    rx: &Receive<'_>,
    host: &SessionHost,
    effects: &AccountDeviceEffects,
) -> Folded {
    settle_owed_holds(rx, host);
    settle_refused_drains(rx, host);
    let store = host.store();
    let notes = host.notes();
    let mut folded = Folded {
        location_accepted: !effects.published_app_messages.is_empty(),
        replayed: !effects.fanout.is_empty(),
        withdrawn: Vec::new(),
        invites_told: Vec::new(),
    };
    let mut named: HashSet<GroupId> = HashSet::new();

    for report in &effects.superseded_intents {
        named.insert(report.group_id.clone());
        if !folded.withdrawn.contains(&report.kind)
            && matches!(
                report.outcome,
                SupersededIntentOutcome::Conflict
                    | SupersededIntentOutcome::Abandoned
                    | SupersededIntentOutcome::ReinviteRequired
            )
        {
            folded.withdrawn.push(report.kind);
        }
        if fold_superseded(rx, host, report) {
            folded
                .invites_told
                .push((report.group_id.clone(), ChangeNote::ReinviteOwed));
        }
    }

    for event in &effects.events {
        match event {
            GroupEvent::QueuedIntentRefused {
                group_id,
                intent_id,
                intent_kind,
                reason,
                ..
            } => {
                named.insert(group_id.clone());
                if intent_kind == REMOVE_MEMBERS {
                    refused_removal(rx, host, group_id, intent_id);
                    continue;
                }
                notes.forget_asked_change(group_id, intent_id);
                if reason == EVENT_TOO_LARGE {
                    notes.note(group_id, ChangeNote::CircleFull);
                } else if has_record(store, group_id, intent_id) != Some(true) {
                    notes.note(group_id, ChangeNote::QueuedChangeDropped);
                }
            }
            GroupEvent::GroupChangeNotDelivered { group_id, .. }
            | GroupEvent::EpochChanged { group_id, .. } => {
                named.insert(group_id.clone());
            }
            _ => {}
        }
    }

    for failure in &effects.failures {
        if failure.oversized.is_some() {
            if let Ok(Some(row)) = store.outbound_fanout(&failure.message_id) {
                if let Some(group_id) = row.group_id() {
                    named.insert(group_id.clone());
                    notes.note(group_id, ChangeNote::CircleFull);
                }
            }
        }
    }

    for failure in &effects.welcome_failures {
        if let (Some(_), Some(group_id)) = (failure.size_class, failure.group_id.as_ref()) {
            if notes.mark_welcome_told(group_id, &failure.message_id) == Some(true)
                && notes.note(group_id, ChangeNote::WelcomeTooLarge)
            {
                folded
                    .invites_told
                    .push((group_id.clone(), ChangeNote::WelcomeTooLarge));
            }
        }
    }

    for queued in &effects.queued {
        named.insert(queued.group_id.clone());
    }
    // A rollback names no circle: every circle with a change kept is read.
    if !effects.pending.is_empty() {
        named.extend(store.list_groups().unwrap_or_default());
    }
    for group_id in named {
        settle_asked(rx, host, &group_id);
    }
    reroute_named(&**rx, host, &[], effects);
    folded
}

/// A queued removal MDK refused: held for whom it named who is still listed
/// and told. Whom it named is gone, or not known — kept by no earlier
/// version of this device's notes — it is told all the same.
fn refused_removal(rx: &Receive<'_>, host: &SessionHost, group: &GroupId, intent: &MessageId) {
    let notes = host.notes();
    let named = named_by(host, group, intent);
    let removes = named.as_deref().unwrap_or_default();
    match hold(rx, host, group, removes) {
        Hold::Held => {}
        // Kept and recorded as not made, or `settle_asked` would take it as
        // made: MDK records no refusal on the settled state.
        Hold::Unwritten => {
            notes.keep_dropped_removal(group, intent);
            return;
        }
        Hold::NobodyListed => {
            if has_record(host.store(), group, intent) != Some(true) {
                let note = if removes.is_empty() {
                    ChangeNote::QueuedRemovalDropped
                } else {
                    ChangeNote::QueuedChangeDropped
                };
                notes.note(group, note);
            }
        }
    }
    if named.is_some() {
        notes.forget_asked_change(group, intent);
    }
}

/// Whom the removal kept as `id`, which was not made, named: nobody when
/// none is kept. `None` while the notes cannot say: its circle is then owed
/// the hold, and the removal stays kept for it ([`settle_owed_holds`]),
/// recorded as not made for a session that opens later ([`not_made`]).
fn named_by(host: &SessionHost, group: &GroupId, id: &MessageId) -> Option<Vec<MemberId>> {
    let Some(kept) = host.notes().asked_changes(group) else {
        host.gate().owe_unread_hold(group, id);
        host.notes().keep_dropped_removal(group, id);
        return None;
    };
    let named = kept.into_iter().find(|kept| kept.asked == *id);
    Some(named.map(|kept| kept.removes).unwrap_or_default())
}

/// What branch selection did with one of this device's commits: a removal
/// MDK queued again is taken back and held (decision 233), a change it
/// dropped is told, an invite it could not replay is owed again: whether
/// this told that last.
fn fold_superseded(rx: &Receive<'_>, host: &SessionHost, report: &SupersededIntentReport) -> bool {
    let notes = host.notes();
    match (report.kind, report.outcome) {
        (SupersededIntentKind::Invite, SupersededIntentOutcome::ReinviteRequired) => {
            return notes.note(&report.group_id, ChangeNote::ReinviteOwed);
        }
        (SupersededIntentKind::RemoveMembers, SupersededIntentOutcome::Reissued) => {
            stop_removal_reissue(rx, host, &report.group_id, &report.commit_id);
        }
        (
            SupersededIntentKind::RemoveMembers,
            SupersededIntentOutcome::Conflict | SupersededIntentOutcome::Abandoned,
        ) => {
            let named = named_by(host, &report.group_id, &report.commit_id);
            let held = hold(
                rx,
                host,
                &report.group_id,
                named.as_deref().unwrap_or_default(),
            );
            notes.keep_dropped_removal(&report.group_id, &report.commit_id);
            // Unwritten, it stays kept: the store then says it is still owed.
            if named.is_some() && held != Hold::Unwritten {
                notes.forget_asked_change(&report.group_id, &report.commit_id);
            }
            notes.note(&report.group_id, ChangeNote::ChangeWithdrawn);
        }
        (_, SupersededIntentOutcome::Conflict | SupersededIntentOutcome::Abandoned) => {
            notes.forget_asked_change(&report.group_id, &report.commit_id);
            notes.note(&report.group_id, ChangeNote::ChangeWithdrawn);
        }
        _ => {}
    }
    false
}

/// Whether `change` is a removal recorded as not made, which still holds its
/// circle for whom it names; `None` while the notes cannot say.
fn not_made(notes: &dyn CommitNotes, group: &GroupId, change: &AskedChange) -> Option<bool> {
    if change.removes.is_empty() {
        return Some(false);
    }
    notes.removal_dropped(group, &change.asked)
}

/// The change kept for the circle as `id`, if it is kept.
fn asked(notes: &dyn CommitNotes, group: &GroupId, id: &MessageId) -> Option<AskedChange> {
    notes
        .asked_changes(group)?
        .into_iter()
        .find(|kept| kept.asked == *id)
}

/// Whether MDK keeps a not-delivered record of the circle's change carried
/// by `id`, which the circle is told from; `None` when the store cannot say.
fn has_record(store: &SqliteAccountStorage, group: &GroupId, id: &MessageId) -> Option<bool> {
    let records = store.changes_not_delivered(group).ok()?;
    Some(records.iter().any(|record| {
        record.commit_id == *id
            || matches!(&record.origin, ChangeOrigin::QueuedIntent { intent_id } if intent_id == id)
    }))
}

/// Whether `effects` announced a not-delivered record of one of the
/// circle's changes.
fn recorded_in(effects: &AccountDeviceEffects, group: &GroupId) -> bool {
    effects.events.iter().any(|event| {
        matches!(event, GroupEvent::GroupChangeNotDelivered { group_id, .. } if group_id == group)
    })
}

/// Settles each change kept for the circle that the store says is no longer
/// in progress: forgotten once made, held and told once undone. A removal
/// recorded as not made ([`not_made`]) stays kept until its hold is written
/// or nobody it names is listed.
pub fn settle_asked(rx: &Receive<'_>, host: &SessionHost, group: &GroupId) {
    let store = host.store();
    let notes = host.notes();
    let Some(kept) = notes.asked_changes(group) else {
        return;
    };
    let unread = host.gate().unread_holds();
    for change in kept {
        // Not made, which nothing below would say: `settle_owed_holds`'s.
        if unread.contains(&(group.clone(), change.asked.clone())) {
            continue;
        }
        if change.asked == unstaged() {
            // A process that died in the call: whatever carries it now.
            settle_unstaged(rx, host, group, &change);
            continue;
        }
        match not_made(notes, group, &change) {
            Some(false) => {}
            Some(true) => {
                if hold(rx, host, group, &change.removes) != Hold::Unwritten {
                    notes.forget_asked_change(group, &change.asked);
                }
                continue;
            }
            None => continue,
        }
        let Ok(row) = store.outbound_fanout(&change.asked) else {
            continue;
        };
        match row.map(|row| row.mls_state()) {
            Some(FanoutMlsState::Pending(_)) => {}
            Some(FanoutMlsState::Confirmed | FanoutMlsState::NotApplicable) => {
                made(host, group, &change);
            }
            Some(FanoutMlsState::RolledBack) => {
                settle_ended(rx, host, group, &change, true);
            }
            None => settle_ended(rx, host, group, &change, false),
        }
    }
}

/// A kept change its commit record no longer shows pending: while MDK holds
/// it queued, or a commit drained from it is pending, it is still carried;
/// otherwise it was made or undone. Undone is read from MDK's not-delivered
/// record, from a record left rolled back, or — for a commit an earlier
/// version staged, kept by its stored commit message — from the state MDK
/// gives that message when it undoes it.
fn settle_ended(
    rx: &Receive<'_>,
    host: &SessionHost,
    group: &GroupId,
    change: &AskedChange,
    rolled_back: bool,
) {
    let store = host.store();
    let queued = store
        .list_queued_outbound_intents(group)
        .map(|queue| queue.iter().any(|queued| queued.id == change.asked));
    let drained = store.list_outbound_fanouts_for_group(group).map(|rows| {
        rows.iter().any(|row| {
            row.queued_intent_id() == Some(&change.asked)
                && matches!(row.mls_state(), FanoutMlsState::Pending(_))
        })
    });
    match (queued, drained) {
        (Ok(false), Ok(false)) => {}
        _ => return,
    }
    let Some(recorded) = has_record(store, group, &change.asked) else {
        return;
    };
    let failed = matches!(
        store
            .get_message(&change.asked)
            .map(|message| message.state),
        Ok(MessageState::Failed)
    );
    if recorded || rolled_back || failed {
        undone(host, group, change, recorded);
        if !change.removes.is_empty() {
            if hold(rx, host, group, &change.removes) != Hold::Unwritten {
                host.notes().forget_asked_change(group, &change.asked);
            }
            return;
        }
    }
    made(host, group, change);
}

/// Forgets a kept change that was made. A removal MDK still keeps the intent
/// of can be withdrawn by branch selection, and MDK then no longer says whom
/// it named: it stays kept, by its commit, until MDK drops that intent.
fn made(host: &SessionHost, group: &GroupId, change: &AskedChange) {
    let notes = host.notes();
    if !change.removes.is_empty() {
        let Ok(own) = host.store().list_own_commit_intents(Some(group)) else {
            return;
        };
        if own.iter().any(|own| own.commit_id == change.asked) {
            return;
        }
        let commit = own.into_iter().rev().find_map(|own| {
            matches!(&own.intent, SendIntent::RemoveMembers { members, .. } if *members == change.removes)
                .then_some(own.commit_id)
        });
        if let Some(commit) = commit {
            if notes.keep_asked_change(group, &commit, &change.removes) {
                notes.forget_asked_change(group, &change.asked);
            }
            return;
        }
    }
    notes.forget_asked_change(group, &change.asked);
}

/// A removal kept before a call that never returned: what carries it now
/// takes it over; with nothing carrying it, whom it named who is still
/// listed holds the circle — it was not made — and one that names nobody
/// listed was made.
fn settle_unstaged(rx: &Receive<'_>, host: &SessionHost, group: &GroupId, change: &AskedChange) {
    let notes = host.notes();
    // A removal asked while another commit is pending is refused by MDK: that
    // commit does not carry it.
    let makes_it = |commit: &MessageId| {
        change.removes.is_empty()
            || host.store().list_own_commit_intents(Some(group)).is_ok_and(|own| {
                own.iter().any(|own| {
                    own.commit_id == *commit
                        && matches!(&own.intent, SendIntent::RemoveMembers { members, .. } if *members == change.removes)
                })
            })
    };
    let carrier = rx.pending_commit(group).ok().flatten().and_then(|pending| {
        (matches!(pending.origin, Some(ChangeOrigin::Direct)) && makes_it(&pending.message_id))
            .then_some(pending.message_id)
    });
    let carrier = carrier.or_else(|| {
        host.store()
            .list_queued_outbound_intents(group)
            .ok()?
            .into_iter()
            .find(|queued| {
                matches!(&queued.intent, SendIntent::RemoveMembers { members, .. } if *members == change.removes)
            })
            .map(|queued| queued.id)
    });
    if let Some(carrier) = carrier {
        if notes.keep_asked_change(group, &carrier, &change.removes) {
            notes.forget_asked_change(group, &unstaged());
        }
    } else {
        match hold(rx, host, group, &change.removes) {
            Hold::Held => notes.forget_asked_change(group, &unstaged()),
            Hold::NobodyListed => made(host, group, change),
            Hold::Unwritten => {}
        }
    }
}

/// Tells the circle a change of the user's was undone, where MDK keeps no
/// record to tell it from.
fn undone(host: &SessionHost, group: &GroupId, change: &AskedChange, recorded: bool) {
    if recorded {
        return;
    }
    let notes = host.notes();
    let note = if !change.removes.is_empty() || !notes.removes_nobody(group) {
        ChangeNote::RemovalUndone
    } else {
        ChangeNote::ChangeUndone
    };
    notes.note(group, note);
}

/// What [`hold`] did.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Hold {
    /// Somebody named is held, and the circle told.
    Held,
    /// Nobody named is listed: nothing to hold.
    NobodyListed,
    /// The hold could not be written, or a commit still pending took whom it
    /// is for off the roster: it is owed ([`settle_owed_holds`]).
    Unwritten,
}

/// Holds the circle for each of `removes` still listed: nothing is sealed
/// for it while one is ([`removal_unmade`]), and it is told the removal was
/// not made ([`ChangeNote::QueuedRemovalDropped`]). A roster that cannot be
/// read holds for every one of them (decision 250); one it does not list
/// holds nothing, and is owed the hold while a commit is pending. Every kept
/// change that names only members so held, now or before, is then forgotten:
/// the holds carry them.
fn hold(rx: &Receive<'_>, host: &SessionHost, group: &GroupId, removes: &[MemberId]) -> Hold {
    let (notes, gate) = (host.notes(), host.gate());
    let (listed, gone): (Vec<MemberId>, Vec<MemberId>) = rx.members(group).map_or_else(
        |_| (removes.to_vec(), Vec::new()),
        |members| {
            removes
                .iter()
                .cloned()
                .partition(|target| members.iter().any(|member| member.id == *target))
        },
    );
    let epoch = rx.group_record(group).map_or(0, |record| record.epoch.0);
    let held = listed.is_empty()
        || (notes.keep_removal_targets(group, &listed, epoch, MAX_REQUEUE_ATTEMPTS)
            && notes.note(group, ChangeNote::QueuedRemovalDropped));
    // MDK takes a member off the roster when it stages the commit, and lists
    // them again if no relay takes it.
    let unsettled = !gone.is_empty()
        && matches!(
            rx.epoch_state(group),
            None | Some(EpochState::PendingPublish(_))
        );
    if !held || unsettled {
        for member in &gone {
            gate.owe_hold(group, Some(member));
        }
    }
    if !held {
        log::warn!("[Changes] a removal not made could not be held");
        for member in &listed {
            gate.owe_hold(group, Some(member));
        }
        return Hold::Unwritten;
    }
    for member in &listed {
        gate.end_owed_hold(group, Some(member));
    }
    if let Some(kept) = notes.asked_changes(group) {
        let held = notes.removal_targets(group).unwrap_or_default();
        for change in kept {
            if change.removes.iter().any(|member| listed.contains(member))
                && change
                    .removes
                    .iter()
                    .all(|member| listed.contains(member) || held.contains(member))
            {
                notes.forget_asked_change(group, &change.asked);
            }
        }
    }
    if !listed.is_empty() {
        Hold::Held
    } else if unsettled {
        Hold::Unwritten
    } else {
        Hold::NobodyListed
    }
}

/// Holds the circle again for every target an applied commit took out, now
/// that branch selection withdrew `by`, and tells it; owed while that cannot
/// be written.
pub(super) fn bring_back(host: &SessionHost, group: &GroupId, by: &MessageId) {
    let (notes, gate) = (host.notes(), host.gate());
    match notes.bring_back_removal_targets(group, by, MAX_REQUEUE_ATTEMPTS) {
        BroughtBack::Unwritten => return gate.owe_hold(group, None),
        BroughtBack::Nobody => {}
        BroughtBack::Somebody => {
            if !notes.note(group, ChangeNote::QueuedRemovalDropped) {
                for member in notes.removal_targets(group).unwrap_or_default() {
                    gate.owe_hold(group, Some(&member));
                }
            }
        }
    }
    gate.end_owed_hold(group, None);
}

/// Writes each hold still owed. Until it is written it holds the circle as a
/// written one does ([`removal_unmade`]). One for a member a settled commit
/// took out is written as taken out, as a written one is by that commit:
/// branch selection can still withdraw it ([`bring_back`]).
///
/// A removal not made, whose record could not be read then, holds its circle
/// until this reads whom it named, and then as [`hold`] says.
pub(super) fn settle_owed_holds(rx: &Receive<'_>, host: &SessionHost) {
    let gate = host.gate();
    for (group, removal) in gate.unread_holds() {
        if host.notes().circle_stands(&group) != Some(false) {
            let Some(removes) = named_by(host, &group, &removal) else {
                continue;
            };
            if hold(rx, host, &group, &removes) != Hold::Unwritten {
                host.notes().forget_asked_change(&group, &removal);
            }
        }
        gate.end_unread_hold(&group, &removal);
    }
    for (group, member) in gate.owed_holds() {
        if host.notes().circle_stands(&group) == Some(false) {
            gate.end_owed_hold(&group, member.as_ref());
            continue;
        }
        let Some(member) = member else {
            // Keyed to no commit: each comes back with its asks spent.
            bring_back(host, &group, &MessageId::new(Vec::new()));
            continue;
        };
        let removed = std::slice::from_ref(&member);
        match hold(rx, host, &group, removed) {
            Hold::Unwritten => continue,
            Hold::Held => {}
            Hold::NobodyListed => {
                let epoch = rx.group_record(&group).map_or(0, |record| record.epoch.0);
                let notes = host.notes();
                if !notes.keep_removal_targets(&group, removed, epoch, MAX_REQUEUE_ATTEMPTS)
                    || !note_taken_out(notes, &group, &member, epoch, None)
                {
                    continue;
                }
                gate.end_owed_hold(&group, Some(&member));
            }
        }
        // Held and told, or taken out, it is the user's to ask for again.
        take_back_reissued(rx, host, &group);
    }
}

/// Whether a removal the user asked for holds every location of the circle.
///
/// It does while somebody is listed whom a removal set aside unmade named
/// (decision 238), the hold for them written or still owed, while whom one
/// named is still to be read, while a removal is kept that nothing carries
/// yet or that was not made, and no hold was written for it, and while a
/// queued change of the circle its relays refused for authentication is not
/// settled. A read that fails holds (decision 250).
pub fn removal_unmade(rx: &Receive<'_>, host: &SessionHost, group: &GroupId) -> bool {
    let gate = host.gate();
    let owed: Vec<Option<MemberId>> = gate
        .owed_holds()
        .into_iter()
        .filter_map(|(owed, member)| (owed == *group).then_some(member))
        .collect();
    let unread = gate.unread_holds().iter().any(|(of, _)| of == group);
    if unread || gate.holds_refused_drain(group) || owed.contains(&None) {
        return true;
    }
    let notes = host.notes();
    let unsettled = notes.asked_changes(group).is_none_or(|kept| {
        kept.iter().any(|change| {
            (change.asked == unstaged() && !change.removes.is_empty())
                || not_made(notes, group, change).unwrap_or(true)
        })
    });
    let Some(mut targets) = notes.removal_targets(group).filter(|_| !unsettled) else {
        return true;
    };
    targets.extend(owed.into_iter().flatten());
    !targets.is_empty()
        && rx.members(group).map_or(true, |members| {
            members.iter().any(|member| targets.contains(&member.id))
        })
}

/// A removal branch selection withdrew and MDK queued again: its circle is
/// held for whom its queued copies name, and told, and the copies are then
/// deleted before any later call drains them (decision 233); a re-adoption
/// of the withdrawn commit takes the hold back (`take_dropped_removal`).
/// Tracker: `T-REISSUE`.
fn stop_removal_reissue(rx: &Receive<'_>, host: &SessionHost, group: &GroupId, commit: &MessageId) {
    if !take_back_reissued(rx, host, group) {
        return;
    }
    let notes = host.notes();
    notes.keep_dropped_removal(group, commit);
    notes.forget_asked_change(group, commit);
    notes.note(group, ChangeNote::ChangeWithdrawn);
}

/// Holds the circle for whom the removals MDK queued again name, and deletes
/// them. `false` when that hold could not be written: the copies stay, since
/// MDK making the removal asked for again is better than a hold a restart
/// would lose (decision 250). Tracker: `T-REISSUE`.
fn take_back_reissued(rx: &Receive<'_>, host: &SessionHost, group: &GroupId) -> bool {
    let store = host.store();
    let Ok(queue) = store.list_queued_outbound_intents(group) else {
        log::warn!("[Changes] a removal queued again could not be read");
        return false;
    };
    let mut copies = Vec::new();
    let mut named = Vec::new();
    for queued in queue {
        if let SendIntent::RemoveMembers { members, .. } = queued.intent {
            if queued.reissue_attempts > 0 {
                copies.push(queued.id);
                for member in members {
                    if !named.contains(&member) {
                        named.push(member);
                    }
                }
            }
        }
    }
    if hold(rx, host, group, &named) == Hold::Unwritten {
        return false;
    }
    for copy in &copies {
        if store.delete_queued_outbound_intent(copy).is_err() {
            log::warn!("[Changes] a removal queued again could not be taken back");
        }
    }
    true
}

/// Ends each queued change a relay refused a drained commit of for
/// authentication, once MDK has undone that commit and kept the change
/// queued: no relay will take it (K3.3), and MDK would drain it again at
/// every hold that may send. It is told and deleted; a removal holds its
/// circle for whom it names who is still listed, and is told by that hold,
/// or told as any other change when nobody it names is.
/// One a pending commit still carries waits; one no longer queued was made,
/// or ended by MDK, and is not this fold's. Each stays until settled, so a
/// hold dropped before its fold leaves it to the next, holding the circle's
/// locations meanwhile ([`removal_unmade`]).
fn settle_refused_drains(rx: &Receive<'_>, host: &SessionHost) {
    let store = host.store();
    let notes = host.notes();
    let gate = host.gate();
    for (group, intent) in gate.refused_drains() {
        let Ok(queue) = store.list_queued_outbound_intents(&group) else {
            continue;
        };
        let Some(queued) = queue.into_iter().find(|queued| queued.id == intent) else {
            gate.forget_refused_drain(&intent);
            continue;
        };
        if !changes_group(&queued.intent) {
            gate.forget_refused_drain(&intent);
            continue;
        }
        let Ok(rows) = store.list_outbound_fanouts_for_group(&group) else {
            continue;
        };
        let carried = rows.iter().any(|row| {
            row.queued_intent_id() == Some(&intent)
                && matches!(row.mls_state(), FanoutMlsState::Pending(_))
        });
        if carried {
            continue;
        }
        let held_or_told = match &queued.intent {
            SendIntent::RemoveMembers { members, .. } => match hold(rx, host, &group, members) {
                Hold::Held => true,
                Hold::NobodyListed => notes.note(&group, ChangeNote::QueuedChangeDropped),
                Hold::Unwritten => false,
            },
            _ => notes.note(&group, ChangeNote::QueuedChangeDropped),
        };
        if held_or_told && store.delete_queued_outbound_intent(&intent).is_ok() {
            notes.forget_asked_change(&group, &intent);
            gate.forget_refused_drain(&intent);
        }
    }
}

// ── What the circle is told ─────────────────────────────────────────────────

/// What the circle has not been told: Haven's notes, and MDK's records of
/// the circle's changes that were undone on a later pass, each as its note.
///
/// Needs no hold. What tells a change, a note or a record, stays until it is
/// acknowledged and never moves from one to the other, and an acknowledgement drops only what its notice read:
/// a write between the two reads is in this notice or in the next. One that
/// overlaps an acknowledgement may still hold what that is dropping, as one
/// read before it would.
pub fn change_notice(host: &SessionHost, group: &GroupId) -> ChangeNotice {
    let mut notice = host.notes().notice(group);
    if let Ok(records) = host.store().changes_not_delivered(group) {
        for record in records {
            notice.add_undelivered(record.commit_id.clone(), note_of(&record));
        }
    }
    notice
}

/// What an MDK not-delivered record is told as.
fn note_of(record: &ChangeNotDelivered) -> ChangeNote {
    let removal = record.intent_kind == REMOVE_MEMBERS;
    match (&record.origin, removal) {
        (_, false) if record.reason == EVENT_TOO_LARGE => ChangeNote::CircleFull,
        (ChangeOrigin::Direct, true) => ChangeNote::RemovalUndone,
        (ChangeOrigin::Direct, false) => ChangeNote::ChangeUndone,
        (ChangeOrigin::QueuedIntent { .. }, true) => ChangeNote::QueuedRemovalDropped,
        (ChangeOrigin::QueuedIntent { .. }, false) => ChangeNote::QueuedChangeDropped,
    }
}

/// Acknowledges what `notice` read of the circle.
///
/// Haven's notes first ([`Receive::acknowledge_change_notice`]), then each
/// MDK record it read. Returns `false`, acknowledging nothing, for a notice
/// a later write superseded.
///
/// # Errors
///
/// When the store or the notes cannot say: nothing is acknowledged.
pub async fn acknowledge_change_notice(
    rx: &mut Receive<'_>,
    group: &GroupId,
    notice: &ChangeNotice,
) -> StorageResult<bool> {
    // A hold written here is newer than `notice`, which then answers nothing.
    settle_owed_holds(rx, rx.host());
    settle_refused_drains(rx, rx.host());
    settle_asked(rx, rx.host(), group);
    if !rx.acknowledge_change_notice(group, notice).await? {
        return Ok(false);
    }
    rx.local(Some(group), |rt| {
        for commit in notice.undelivered() {
            if rt.acknowledge_change_not_delivered(group, commit).is_err() {
                // Shown again with the next notice.
                log::warn!("[Changes] a change's record could not be acknowledged");
            }
        }
    });
    Ok(true)
}

/// Whom a removal set aside unmade named who is still listed, while
/// [`ChangeNote::QueuedRemovalDropped`] stands: whom "remove again" asks for.
/// `None` when the roster or the notes cannot say.
///
/// Needs no hold: the roster is the snapshot's, which a hold in progress may
/// have yet to move.
pub fn unmade_removal_members(host: &SessionHost, group: &GroupId) -> Option<Vec<MemberId>> {
    let notes = host.notes();
    if !notes.stands(group, ChangeNote::QueuedRemovalDropped)? {
        return Some(Vec::new());
    }
    let kept = notes.removal_targets(group)?;
    let members = host
        .read_groups(|groups| groups.member_pubkeys(group))
        .ok()?;
    Some(
        kept.into_iter()
            .filter(|target| members.contains(&hex::encode(target.as_slice())))
            .collect(),
    )
}

#[cfg(test)]
pub mod tests {
    use std::sync::Arc;

    use cgka_traits::app_event::{MarmotAppEvent, MARMOT_APP_EVENT_KIND_CHAT};
    use cgka_traits::engine::{KeyPackage, SupersededIntentReport};
    use cgka_traits::group::ProtocolProfile;
    use cgka_traits::storage::QueuedOutboundIntent;
    use cgka_traits::{EventSizeClass, SystemWallClock, TransportEndpoint, WallClock};
    use marmot_session::{
        OversizedArtifact, OversizedEvent, PublishFailure, WelcomeDeliveryFailure,
    };

    use std::sync::atomic::{AtomicBool, Ordering};

    use super::super::commit_notes::{InMemoryCommitNotes, KeptTarget};
    use super::super::host::tests::{
        a_circle_bob_joined, a_peer_commit, found, found_at, takes_in, Beside, Clocks, Moved,
        Party, UnreadTargets, WallAhead, CIRCLE,
    };
    use super::*;
    use crate::nostr::mls::storage::{
        set_engine_write_fault_for_test, set_fanout_read_fault_for_test,
        set_table_read_fault_for_test, EngineWrite, StorageConfig,
    };
    use crate::nostr::mls::{still_owes_advance, ReceiveState};
    use crate::relay::fanout::tests::seal_a_fix;
    use crate::relay::fanout::{DriveMode, LocationSeal, SendHeld};
    use crate::relay::retick::MAX_CONVERGENCE_RETICKS;
    use crate::relay::runtime_transport::{BackgroundSends, CircleRoute};
    use crate::relay::scripted_relay::{ScriptedRelay, Verdict};
    use cgka_traits::transport::{TransportEnvelope, TransportMessage};
    use cgka_traits::{
        Timestamp, TransportDelivery, TransportDeliveryPlane, TransportDeliverySource,
        TransportSource,
    };
    use transport_nostr_peeler::NostrTransportEvent;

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

    /// Alice's circle on `relay` with Bob in it from its founding.
    async fn with_bob(alice: &Party, bob: &Party, relay: &ScriptedRelay) -> GroupId {
        let inbox = ScriptedRelay::start();
        let invited = key_package(bob, &inbox).await;
        alice
            .host
            .routing()
            .set_inbox(bob.id(), endpoints(&[&inbox]));
        found(alice, &[relay], vec![invited]).await
    }

    fn removal(group: &GroupId, bob: &Party) -> SendIntent {
        SendIntent::RemoveMembers {
            group_id: group.clone(),
            members: vec![bob.id()],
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

    fn listed(rx: &Receive<'_>, group: &GroupId, member: &MemberId) -> bool {
        rx.members(group)
            .unwrap_or_else(|_| panic!("the roster is read"))
            .iter()
            .any(|listed| listed.id == *member)
    }

    fn location_rows(host: &SessionHost, group: &GroupId) -> usize {
        host.store()
            .list_outbound_fanouts_for_group(group)
            .unwrap_or_else(|_| panic!("the records are read"))
            .iter()
            .filter(|row| row.application_message().is_some())
            .count()
    }

    fn queued(host: &SessionHost, group: &GroupId) -> Vec<QueuedOutboundIntent> {
        host.store()
            .list_queued_outbound_intents(group)
            .unwrap_or_else(|_| panic!("the queue is read"))
    }

    fn queue(host: &SessionHost, group: &GroupId, id: u8, intent: SendIntent, reissued: u32) {
        host.store()
            .put_queued_outbound_intent(&QueuedOutboundIntent {
                id: MessageId::new(vec![id; 32]),
                group_id: group.clone(),
                intent,
                created_at_ms: 1,
                reissue_attempts: reissued,
            })
            .unwrap_or_else(|_| panic!("the intent is queued"));
    }

    /// A removal staged by a hold that may not send it, so its commit is
    /// recorded and no relay was sent it.
    async fn held_removal(alice: &Party, group: &GroupId, bob: &Party) {
        let mut d = alice
            .host
            .drive_background(BackgroundSends {
                permitted: false,
                window: None,
                epoch: alice.latch.epoch(),
            })
            .await
            .expect("a hold");
        let made = change(&mut d, &alice.host, removal(group, bob))
            .await
            .unwrap_or_else(|_| panic!("the removal is asked"));
        assert_eq!(made.0, Made::Unresolved, "premise: recorded and unsent");
        drop(d);
    }

    /// A location leaves no record behind it: not after its call, and not
    /// when its call is dropped mid-send.
    #[tokio::test]
    async fn a_location_is_never_kept_past_the_call_that_sealed_it() {
        let alice = Party::open();
        let relay = ScriptedRelay::start();
        let group = found(&alice, &[&relay], vec![]).await;

        let mut rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
        let sent = send_location(&mut rx, &alice.host, CIRCLE, &group, a_fix(&alice)).await;
        assert!(matches!(sent, Ok(Ok(_))), "the location is sent");
        assert_eq!(relay.published().len(), 1);
        assert_eq!(
            location_rows(&alice.host, &group),
            0,
            "a sent location was kept"
        );
        drop(rx);

        let (answer, held) = tokio::sync::watch::channel(false);
        let (arrived, mut arrivals) = tokio::sync::mpsc::unbounded_channel();
        relay.on_publish(move |_| {
            let _ = arrived.send(());
            Verdict::HoldThen(held.clone(), Box::new(Verdict::Keep))
        });
        let host = Arc::clone(&alice.host);
        let payload = a_fix(&alice);
        let mut dropped = Box::pin(async {
            let mut rx = host.receive(DriveMode::Full).await.expect("a hold");
            send_location(&mut rx, &host, CIRCLE, &group, payload).await
        });
        tokio::select! {
            biased;
            _ = &mut dropped => panic!("the send ended before its relay answered"),
            arrival = arrivals.recv() => arrival.expect("the relay was sent the location"),
        }
        assert_eq!(location_rows(&alice.host, &group), 1, "premise: in flight");
        drop(dropped);
        answer.send(true).expect("the relay is listening");
        assert_eq!(
            location_rows(&alice.host, &group),
            0,
            "a dropped location send left its record"
        );
    }

    /// A commit whose call is dropped mid-send may be on its relay: the next
    /// hold keeps it pending and sends the same event again (Security Rule
    /// 13.3).
    #[tokio::test]
    async fn a_commit_whose_send_was_dropped_stays_pending_and_is_sent_again_unchanged() {
        let (alice, bob) = (Party::open(), Party::open());
        let relay = ScriptedRelay::start();
        let group = with_bob(&alice, &bob, &relay).await;
        let (answer, held) = tokio::sync::watch::channel(false);
        let (arrived, mut arrivals) = tokio::sync::mpsc::unbounded_channel();
        relay.on_publish(move |event| {
            let _ = arrived.send(event.id);
            Verdict::HoldThen(held.clone(), Box::new(Verdict::Keep))
        });
        let host = Arc::clone(&alice.host);
        let mut dropped = Box::pin(async {
            let mut d = host.drive().await.expect("a hold");
            change(&mut d, &host, removal(&group, &bob)).await.is_ok()
        });
        let sent = tokio::select! {
            biased;
            _ = &mut dropped => panic!("the send ended before its relay answered"),
            arrival = arrivals.recv() => arrival.expect("the relay was sent the commit"),
        };
        drop(dropped);
        answer.send(true).expect("the relay is listening");

        let (again, mut resent) = tokio::sync::mpsc::unbounded_channel();
        relay.on_publish(move |event| {
            let _ = again.send(event.id);
            Verdict::Keep
        });
        // This hold sends only what may have been sent before: a commit read as
        // unsent would be kept back or undone.
        let mut rx = alice
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        let pending = rx.pending_commit(&group).ok().flatten();
        assert!(
            pending.is_some_and(|row| row.message_id.as_slice() == sent.as_bytes()),
            "the dropped commit is no longer pending"
        );
        let _ = rx.advance(&group, std::future::pending()).await;
        assert!(
            resent.try_recv().ok() == Some(sent),
            "the same event was not sent again"
        );
        assert!(
            rx.pending_commit(&group).ok().flatten().is_none(),
            "its acknowledgement did not settle it"
        );
        let members = rx.members(&group).unwrap_or_else(|_| panic!("members"));
        assert!(
            members.iter().all(|member| member.id != bob.id()),
            "the commit was undone, not confirmed"
        );
        drop(rx);
    }

    /// A location for a circle whose own commit no relay has acknowledged is
    /// refused, never queued behind it (Security Rule 13.4).
    #[tokio::test]
    async fn a_location_behind_a_pending_commit_is_refused_and_never_queued() {
        let (alice, bob) = (Party::open(), Party::open());
        let relay = ScriptedRelay::start();
        let group = with_bob(&alice, &bob, &relay).await;
        relay.on_publish(|_| Verdict::KeepSilently);
        let mut d = alice.host.drive().await.expect("a hold");
        let made = change(&mut d, &alice.host, removal(&group, &bob))
            .await
            .unwrap_or_else(|_| panic!("the removal is asked"));
        assert_eq!(
            made.0,
            Made::Unresolved,
            "premise: no relay acknowledged it"
        );
        drop(d);

        let mut rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
        let sent = send_location(&mut rx, &alice.host, CIRCLE, &group, a_fix(&alice)).await;
        assert!(
            matches!(sent, Ok(Err(_))),
            "a location went behind a pending commit"
        );
        assert!(
            queued(&alice.host, &group).is_empty(),
            "a location was queued"
        );
        assert_eq!(location_rows(&alice.host, &group), 0);
        drop(rx);
    }

    /// What an earlier process left of locations is deleted before the
    /// runtime reads the store; a queued change is left to its own step.
    #[tokio::test]
    async fn the_open_deletes_every_location_left_unsent() {
        let alice = Party::open();
        let relay = ScriptedRelay::start();
        let group = found(&alice, &[&relay], vec![]).await;
        relay.on_publish(|_| Verdict::KeepSilently);
        let mut rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
        let rt = rx
            .sealing(&group)
            .unwrap_or_else(|_| panic!("premise: sealable"));
        let sent = Box::pin(rt.send(SendIntent::AppMessage {
            group_id: group.clone(),
            payload: a_fix(&alice),
            expected_epoch: None,
            only_to_members: None,
        }))
        .await;
        rx.settled();
        assert!(sent.is_ok());
        assert_eq!(
            location_rows(&alice.host, &group),
            1,
            "premise: a record left"
        );
        let location = SendIntent::AppMessage {
            group_id: group.clone(),
            payload: a_fix(&alice),
            expected_epoch: None,
            only_to_members: None,
        };
        queue(&alice.host, &group, 1, location, 0);
        let rename = SendIntent::UpdateGroupData {
            group_id: group.clone(),
            name: Some("renamed".to_owned()),
            description: None,
        };
        queue(&alice.host, &group, 2, rename.clone(), 0);

        sweep_location_rows(alice.host.store()).unwrap_or_else(|_| panic!("swept"));
        assert_eq!(location_rows(&alice.host, &group), 0);
        let left: Vec<SendIntent> = queued(&alice.host, &group)
            .into_iter()
            .map(|q| q.intent)
            .collect();
        assert_eq!(left, [rename]);
        drop(rx);
    }

    /// An upgraded store's queued changes are dropped, each circle told, and a
    /// removal's members kept beside its note.
    #[tokio::test]
    async fn an_upgraded_stores_queued_changes_are_dropped_and_told() {
        let (alice, bob) = (Party::open(), Party::open());
        let relay = ScriptedRelay::start();
        let group = with_bob(&alice, &bob, &relay).await;
        let hold = alice.host.receive(DriveMode::Full).await.expect("a hold");
        queue(&alice.host, &group, 1, removal(&group, &bob), 0);
        let rename = SendIntent::UpdateGroupData {
            group_id: group.clone(),
            name: Some("renamed".to_owned()),
            description: None,
        };
        queue(&alice.host, &group, 2, rename, 0);

        let notes = alice.host.notes();
        drop_queued_changes(alice.host.store(), notes).unwrap_or_else(|_| panic!("dropped"));
        assert!(queued(&alice.host, &group).is_empty());
        let told = notes.peek(&group);
        assert!(told.contains(&ChangeNote::QueuedRemovalDropped));
        assert!(told.contains(&ChangeNote::QueuedChangeDropped));
        assert_eq!(notes.removal_targets(&group), Some(vec![bob.id()]));
        drop(hold);
    }

    /// Every kind of change the user may have asked of a circle is found
    /// queued in its circle by the upgrade's sweep, dropped and told there;
    /// the engine's own upkeep of a circle is not one, and stays queued.
    #[tokio::test]
    async fn every_kind_of_queued_change_is_dropped_and_told_in_its_own_circle_at_the_upgrade() {
        use cgka_traits::app_components::{
            encode_nostr_routing_v1, AppComponentData, NostrRoutingV1, NOSTR_ROUTING_COMPONENT_ID,
        };
        type Asks = Box<dyn Fn(GroupId) -> SendIntent>;

        let (alice, bob) = (Party::open(), Party::open());
        let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
        let invited = key_package(&bob, &inbox).await;
        let moved = NostrRoutingV1::new([0x77; 32], vec!["wss://next.example.com".to_owned()])
            .expect("a routing");
        let routing = AppComponentData {
            component_id: NOSTR_ROUTING_COMPONENT_ID,
            data: encode_nostr_routing_v1(&moved).expect("encodes"),
        };
        let gone = bob.id();
        let kinds: [(&str, Asks, Option<ChangeNote>); 7] = [
            (
                "an invite",
                Box::new(move |group_id| SendIntent::Invite {
                    group_id,
                    key_packages: vec![invited.clone()],
                    initial_admins: vec![],
                }),
                Some(ChangeNote::QueuedChangeDropped),
            ),
            (
                "a removal",
                Box::new(move |group_id| SendIntent::RemoveMembers {
                    group_id,
                    members: vec![gone.clone()],
                }),
                Some(ChangeNote::QueuedRemovalDropped),
            ),
            (
                "a relay change",
                Box::new(move |group_id| SendIntent::UpdateAppComponents {
                    group_id,
                    updates: vec![routing.clone()],
                }),
                Some(ChangeNote::QueuedChangeDropped),
            ),
            (
                "a rename",
                Box::new(|group_id| SendIntent::UpdateGroupData {
                    group_id,
                    name: Some("renamed".to_owned()),
                    description: None,
                }),
                Some(ChangeNote::QueuedChangeDropped),
            ),
            (
                "enabling disbanding",
                Box::new(|group_id| SendIntent::EnableDisbanding { group_id }),
                Some(ChangeNote::QueuedChangeDropped),
            ),
            (
                "a disband",
                Box::new(|group_id| SendIntent::Disband { group_id }),
                Some(ChangeNote::QueuedChangeDropped),
            ),
            (
                "a self-update",
                Box::new(|group_id| SendIntent::SelfUpdate { group_id }),
                None,
            ),
        ];
        let mut circles = Vec::new();
        for n in 1..=kinds.len() {
            let n = u8::try_from(n).expect("few circles");
            circles.push((n, found_at(&alice, [n; 32], &[&relay], vec![]).await));
        }
        let hold = alice.host.receive(DriveMode::Full).await.expect("a hold");
        for ((id, circle), (_, asks, _)) in circles.iter().zip(&kinds) {
            queue(&alice.host, circle, *id, asks(circle.clone()), 0);
        }

        let notes = alice.host.notes();
        drop_queued_changes(alice.host.store(), notes).unwrap_or_else(|_| panic!("dropped"));
        for ((_, circle), (kind, _, told)) in circles.iter().zip(&kinds) {
            assert_eq!(
                queued(&alice.host, circle).is_empty(),
                told.is_some(),
                "{kind}: whether it was dropped"
            );
            assert!(
                notes.peek(circle).iter().eq(told),
                "{kind}: what its circle was told"
            );
        }
        drop(hold);
    }

    /// What leaves the circle as it is — the user's own leave, a location —
    /// is no change of it: the upgrade's sweep leaves each queued, and tells
    /// its circle nothing.
    #[tokio::test]
    async fn a_queued_leave_and_a_queued_location_are_no_change_to_the_upgrade() {
        let alice = Party::open();
        let relay = ScriptedRelay::start();
        let leaving = found_at(&alice, [1; 32], &[&relay], vec![]).await;
        let sharing = found_at(&alice, [2; 32], &[&relay], vec![]).await;
        let hold = alice.host.receive(DriveMode::Full).await.expect("a hold");
        let leave = SendIntent::Leave {
            group_id: leaving.clone(),
        };
        let location = SendIntent::AppMessage {
            group_id: sharing.clone(),
            payload: vec![7; 64],
            expected_epoch: None,
            only_to_members: None,
        };
        queue(&alice.host, &leaving, 1, leave, 0);
        queue(&alice.host, &sharing, 2, location, 0);

        let notes = alice.host.notes();
        drop_queued_changes(alice.host.store(), notes).unwrap_or_else(|_| panic!("swept"));

        for (kind, circle) in [("a leave", &leaving), ("a location", &sharing)] {
            assert_eq!(
                queued(&alice.host, circle).len(),
                1,
                "{kind}: whether it stays queued"
            );
            assert!(
                notes.peek(circle).is_empty(),
                "{kind}: its circle was told of a change"
            );
        }
        drop(hold);
    }

    /// A pending commit an earlier version recorded without naming its change
    /// is kept with whom it removes, so its undo is told and held.
    #[tokio::test]
    async fn a_pending_commit_with_no_named_change_is_kept_at_the_upgrade() {
        let (alice, bob) = (Party::open(), Party::open());
        let relay = ScriptedRelay::start();
        let group = with_bob(&alice, &bob, &relay).await;
        relay.on_publish(|_| Verdict::KeepSilently);
        let mut d = alice.host.drive().await.expect("a hold");
        assert!(matches!(d.send(removal(&group, &bob)).await, Ok(Ok(_))));
        let pending = d
            .pending_commit(&group)
            .ok()
            .flatten()
            .expect("premise: pending");
        assert!(
            pending.origin.is_none(),
            "premise: its record names no change"
        );

        mark_legacy_pending(alice.host.store(), alice.host.notes())
            .unwrap_or_else(|_| panic!("marked"));
        let origin = alice
            .host
            .store()
            .outbound_fanout(&pending.message_id)
            .ok()
            .flatten()
            .and_then(|row| row.pending_origin_message_id().cloned())
            .expect("premise: the record names its commit");
        let kept = alice.host.notes().asked_changes(&group).expect("read");
        assert_eq!(kept.len(), 1);
        assert!(kept[0].asked == origin && kept[0].removes == [bob.id()]);
        drop(d);
    }

    /// The one fold of every plane: a removal its own call undid, and one a
    /// receive plane's advance undid on a later pass, each hold the circle
    /// for whom they named and are told.
    #[tokio::test]
    async fn a_removal_undone_in_its_own_call_is_held_and_told() {
        let (alice, bob) = (Party::open(), Party::open());
        let relay = ScriptedRelay::start();
        let group = with_bob(&alice, &bob, &relay).await;
        relay.on_publish(|_| Verdict::Refuse("auth-required: sign in".to_owned()));

        let mut d = alice.host.drive().await.expect("a hold");
        let made = change(&mut d, &alice.host, removal(&group, &bob))
            .await
            .unwrap_or_else(|_| panic!("the removal is asked"));
        assert_eq!(made.0, Made::RolledBack);
        assert!(
            listed(&d, &group, &bob.id()),
            "premise: Bob is still a member"
        );
        let notes = alice.host.notes();
        assert_eq!(
            notes.removal_targets(&group),
            Some(vec![bob.id()]),
            "not held"
        );
        let notice = change_notice(&alice.host, &group);
        assert!(notice.notes.contains(&ChangeNote::QueuedRemovalDropped));
        assert!(
            notice.notes.contains(&ChangeNote::RemovalUndone),
            "not told"
        );
        assert_eq!(notes.asked_changes(&group).map(|kept| kept.len()), Some(0));
        assert_eq!(
            unmade_removal_members(&alice.host, &group),
            Some(vec![bob.id()])
        );

        // Asked again and made: the hold ends with the last member it named,
        // when the batch is folded as every plane folds one.
        relay.on_publish(|_| Verdict::Keep);
        let again = change(&mut d, &alice.host, removal(&group, &bob))
            .await
            .unwrap_or_else(|_| panic!("the removal is asked again"));
        assert_eq!(again.0, Made::Confirmed);
        crate::nostr::mls::ReceiveState::new(
            Arc::new(SystemWallClock),
            Arc::new(marmot_session::SystemMonotonicClock::default()),
        )
        .fold(&mut d, &alice.host, &again.1);
        assert!(!notes
            .peek(&group)
            .contains(&ChangeNote::QueuedRemovalDropped));
        assert!(!listed(&d, &group, &bob.id()));
        drop(d);
    }

    #[tokio::test]
    async fn a_removal_undone_by_a_receive_planes_advance_is_held_and_told() {
        let wall = Arc::new(WallAhead::default());
        let alice = Party::open().closed().opened_with(Clocks {
            wall: wall.clone(),
            ..Clocks::default()
        });
        let bob = Party::open();
        let relay = ScriptedRelay::start();
        let group = with_bob(&alice, &bob, &relay).await;
        held_removal(&alice, &group, &bob).await;
        assert!(alice.host.notes().peek(&group).is_empty());
        relay.on_publish(|_| Verdict::Refuse("auth-required: sign in".to_owned()));
        wall.pass();

        let mut rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
        let effects = rx
            .advance(&group, std::future::pending())
            .await
            .unwrap_or_else(|_| panic!("advanced"))
            .unwrap_or_else(|_| panic!("the advance is made"));
        assert!(relay.offers() > 0, "premise: the commit was sent");
        assert!(
            rx.pending_commit(&group).ok().flatten().is_none(),
            "premise: undone"
        );
        fold_effects(&rx, &alice.host, &effects);

        assert!(listed(&rx, &group, &bob.id()));
        let notes = alice.host.notes();
        assert_eq!(
            notes.removal_targets(&group),
            Some(vec![bob.id()]),
            "not held"
        );
        let notice = change_notice(&alice.host, &group);
        assert!(notice.notes.contains(&ChangeNote::QueuedRemovalDropped));
        assert!(
            notice.notes.contains(&ChangeNote::RemovalUndone),
            "not told"
        );
        assert_eq!(
            notice.undelivered().len(),
            1,
            "MDK's record is the told undo"
        );
        assert_eq!(
            notes.peek(&group),
            [ChangeNote::QueuedRemovalDropped],
            "told twice"
        );

        // Acknowledged: Haven's note and MDK's record both go.
        assert_eq!(
            acknowledge_change_notice(&mut rx, &group, &notice)
                .await
                .ok(),
            Some(true)
        );
        assert!(rx
            .group_changes_not_delivered(&group)
            .is_ok_and(|records| records.is_empty()));
        assert!(notes.peek(&group).is_empty());
        drop(rx);
    }

    /// A queued change MDK refused is told; a queued removal also holds its
    /// circle for whom it named.
    #[tokio::test]
    async fn a_queued_change_mdk_refused_is_told_and_a_removal_held() {
        let (alice, bob) = (Party::open(), Party::open());
        let relay = ScriptedRelay::start();
        let group = with_bob(&alice, &bob, &relay).await;
        let rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
        let refused = |intent: u8, kind: &str| GroupEvent::QueuedIntentRefused {
            group_id: group.clone(),
            intent_id: MessageId::new(vec![intent; 32]),
            intent_kind: kind.to_owned(),
            reason: "not_group_admin".to_owned(),
            artifact: None,
            size_class: None,
        };
        let notes = alice.host.notes();
        assert!(notes.keep_asked_change(&group, &MessageId::new(vec![1; 32]), &[bob.id()]));
        let effects = AccountDeviceEffects {
            events: vec![refused(1, REMOVE_MEMBERS), refused(2, "update_group_data")],
            ..AccountDeviceEffects::default()
        };
        fold_effects(&rx, &alice.host, &effects);
        let told = notes.peek(&group);
        assert!(told.contains(&ChangeNote::QueuedRemovalDropped));
        assert!(told.contains(&ChangeNote::QueuedChangeDropped));
        assert_eq!(notes.removal_targets(&group), Some(vec![bob.id()]));
        assert_eq!(notes.asked_changes(&group).map(|kept| kept.len()), Some(0));
        drop(rx);
    }

    /// A removal branch selection withdrew and MDK queued again is not made
    /// again unattended (decision 233).
    #[tokio::test]
    async fn a_withdrawn_removal_mdk_queued_again_is_taken_back_held_and_told() {
        let (alice, bob) = (Party::open(), Party::open());
        let relay = ScriptedRelay::start();
        let group = with_bob(&alice, &bob, &relay).await;
        let rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
        queue(&alice.host, &group, 3, removal(&group, &bob), 1);
        let rename = SendIntent::UpdateGroupData {
            group_id: group.clone(),
            name: Some("renamed".to_owned()),
            description: None,
        };
        queue(&alice.host, &group, 4, rename.clone(), 1);
        let commit = MessageId::new(vec![7; 32]);
        let effects = AccountDeviceEffects {
            superseded_intents: vec![SupersededIntentReport {
                group_id: group.clone(),
                commit_id: commit.clone(),
                kind: SupersededIntentKind::RemoveMembers,
                outcome: SupersededIntentOutcome::Reissued,
                reason: "reissued",
            }],
            ..AccountDeviceEffects::default()
        };
        fold_effects(&rx, &alice.host, &effects);
        let left: Vec<SendIntent> = queued(&alice.host, &group)
            .into_iter()
            .map(|q| q.intent)
            .collect();
        assert_eq!(left, [rename], "the removal was left to be made again");
        let notes = alice.host.notes();
        assert_eq!(notes.removal_targets(&group), Some(vec![bob.id()]));
        let told = notes.peek(&group);
        assert!(told.contains(&ChangeNote::QueuedRemovalDropped));
        assert!(told.contains(&ChangeNote::ChangeWithdrawn));
        assert_eq!(notes.take_dropped_removal(&group, &commit), Some(true));
        drop(rx);
    }

    /// A Welcome every inbox relay refused as too large is told once, and a
    /// commit too large for its relays is told as a full circle.
    #[tokio::test]
    async fn sizes_relays_refuse_are_told_once_each() {
        let alice = Party::open();
        let relay = ScriptedRelay::start();
        let group = found(&alice, &[&relay], vec![]).await;
        relay.on_publish(|_| Verdict::KeepSilently);
        let mut d = alice.host.drive().await.expect("a hold");
        let updated = d
            .send(SendIntent::SelfUpdate {
                group_id: group.clone(),
            })
            .await;
        assert!(matches!(updated, Ok(Ok(_))));
        let commit = d
            .pending_commit(&group)
            .ok()
            .flatten()
            .expect("premise: pending")
            .message_id;
        let welcome = MessageId::new(vec![8; 32]);
        let too_large = || WelcomeDeliveryFailure {
            message_id: welcome.clone(),
            recipient: MemberId::new(vec![9; 32]),
            group_id: Some(group.clone()),
            reason: String::new(),
            size_class: Some(EventSizeClass::From64To128Kib),
        };
        let effects = AccountDeviceEffects {
            welcome_failures: vec![too_large()],
            failures: vec![PublishFailure {
                message_id: commit,
                reason: String::new(),
                oversized: Some(OversizedEvent {
                    artifact: OversizedArtifact::Commit,
                    size_class: EventSizeClass::From128To256Kib,
                }),
                no_usable_relay: false,
            }],
            ..AccountDeviceEffects::default()
        };
        fold_effects(&d, &alice.host, &effects);
        let notes = alice.host.notes();
        let notice = notes.notice(&group);
        assert!(notice.notes.contains(&ChangeNote::WelcomeTooLarge));
        assert!(notice.notes.contains(&ChangeNote::CircleFull));
        assert!(notes.acknowledge(&group, &notice));

        let again = AccountDeviceEffects {
            welcome_failures: vec![too_large()],
            ..AccountDeviceEffects::default()
        };
        fold_effects(&d, &alice.host, &again);
        assert!(
            notes.peek(&group).is_empty(),
            "the same Welcome was told twice"
        );
        let not_for_size = AccountDeviceEffects {
            welcome_failures: vec![WelcomeDeliveryFailure {
                message_id: MessageId::new(vec![6; 32]),
                size_class: None,
                ..too_large()
            }],
            ..AccountDeviceEffects::default()
        };
        fold_effects(&d, &alice.host, &not_for_size);
        assert!(
            notes.peek(&group).is_empty(),
            "a refusal not for size was told as one"
        );
        drop(d);
    }

    fn refused(group: &GroupId, intent: u8, kind: &str, reason: &str) -> GroupEvent {
        GroupEvent::QueuedIntentRefused {
            group_id: group.clone(),
            intent_id: MessageId::new(vec![intent; 32]),
            intent_kind: kind.to_owned(),
            reason: reason.to_owned(),
            artifact: None,
            size_class: None,
        }
    }

    fn refusing(events: Vec<GroupEvent>) -> AccountDeviceEffects {
        AccountDeviceEffects {
            events,
            ..AccountDeviceEffects::default()
        }
    }

    fn removes_kept(host: &SessionHost, group: &GroupId) -> Vec<Vec<MemberId>> {
        host.notes()
            .asked_changes(group)
            .expect("read")
            .into_iter()
            .map(|kept| kept.removes)
            .collect()
    }

    /// A queued removal MDK refused is told even when whom it named was not
    /// kept.
    #[tokio::test]
    async fn a_queued_removal_refused_with_nobody_kept_is_told() {
        let (alice, bob) = (Party::open(), Party::open());
        let relay = ScriptedRelay::start();
        let group = with_bob(&alice, &bob, &relay).await;
        let rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
        let effects = refusing(vec![refused(&group, 1, REMOVE_MEMBERS, "not_group_admin")]);
        fold_effects(&rx, &alice.host, &effects);
        assert_eq!(
            alice.host.notes().peek(&group),
            [ChangeNote::QueuedRemovalDropped]
        );
        drop(rx);
    }

    /// No location is sealed while somebody a removal set aside unmade named
    /// is listed; once that member is removed the circle seals again.
    #[tokio::test]
    async fn no_location_is_sealed_while_a_removal_set_aside_names_a_listed_member() {
        let (alice, bob) = (Party::open(), Party::open());
        let relay = ScriptedRelay::start();
        let group = with_bob(&alice, &bob, &relay).await;
        let mut rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
        let intent = MessageId::new(vec![1; 32]);
        assert!(alice
            .host
            .notes()
            .keep_asked_change(&group, &intent, &[bob.id()]));
        let effects = refusing(vec![refused(&group, 1, REMOVE_MEMBERS, "not_group_admin")]);
        fold_effects(&rx, &alice.host, &effects);
        let published = relay.published().len();
        let sent = send_location(&mut rx, &alice.host, CIRCLE, &group, a_fix(&alice)).await;
        assert!(matches!(sent, Err(LocationHeld::RemovalUnmade)), "sealed");
        assert_eq!(relay.published().len(), published, "a location was sent");
        assert_eq!(location_rows(&alice.host, &group), 0);
        drop(rx);

        let mut d = alice.host.drive().await.expect("a hold");
        let made = change(&mut d, &alice.host, removal(&group, &bob))
            .await
            .unwrap_or_else(|_| panic!("the removal is asked"));
        assert_eq!(made.0, Made::Confirmed, "premise: Bob is removed");
        drop(d);
        let published = relay.published().len();
        let mut rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
        let sent = send_location(&mut rx, &alice.host, CIRCLE, &group, a_fix(&alice)).await;
        assert!(matches!(sent, Ok(Ok(_))), "the circle was left held");
        assert_eq!(relay.published().len(), published + 1);
        drop(rx);
    }

    /// A circle whose roster cannot be read is held for every member a
    /// refused removal named (decision 250).
    #[tokio::test]
    async fn a_removal_held_against_an_unread_roster_holds_for_everyone_it_named() {
        let (alice, bob) = (Party::open(), Party::open());
        let relay = ScriptedRelay::start();
        let group = with_bob(&alice, &bob, &relay).await;
        let unread = GroupId::new(vec![0xee; 32]);
        let rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
        assert!(rx.members(&unread).is_err(), "premise: no roster");
        let notes = alice.host.notes();
        let intent = MessageId::new(vec![1; 32]);
        assert!(notes.keep_asked_change(&unread, &intent, &[bob.id()]));
        let effects = refusing(vec![refused(&unread, 1, REMOVE_MEMBERS, "not_group_admin")]);
        fold_effects(&rx, &alice.host, &effects);
        assert_eq!(notes.removal_targets(&unread), Some(vec![bob.id()]));
        assert_eq!(notes.peek(&unread), [ChangeNote::QueuedRemovalDropped]);
        assert!(removal_unmade(&rx, &alice.host, &unread));
        assert!(!removal_unmade(&rx, &alice.host, &group), "premise");
        drop(rx);
    }

    /// A removal kept by a call that never returned is settled before the
    /// next change is asked: a change MDK then refuses takes nothing of it,
    /// and its undo on a later pass holds the circle.
    #[tokio::test]
    async fn a_change_refused_behind_an_earlier_removal_leaves_that_removal_kept() {
        let wall = Arc::new(WallAhead::default());
        let alice = Party::open().closed().opened_with(Clocks {
            wall: wall.clone(),
            ..Clocks::default()
        });
        let bob = Party::open();
        let relay = ScriptedRelay::start();
        let group = with_bob(&alice, &bob, &relay).await;
        let notes = alice.host.notes();
        let mut d = alice
            .host
            .drive_background(BackgroundSends {
                permitted: false,
                window: None,
                epoch: alice.latch.epoch(),
            })
            .await
            .expect("a hold");
        // The removal's call, kept as `ask` keeps it and then cut off.
        assert!(notes.keep_asked_change(&group, &unstaged(), &[bob.id()]));
        assert!(matches!(
            d.send_host_change(removal(&group, &bob)).await,
            Ok(Ok(_))
        ));
        let pending = d
            .pending_commit(&group)
            .ok()
            .flatten()
            .expect("premise: pending")
            .message_id;
        let rename = SendIntent::UpdateGroupData {
            group_id: group.clone(),
            name: Some("renamed".to_owned()),
            description: None,
        };
        assert!(
            change(&mut d, &alice.host, rename).await.is_err(),
            "premise: refused behind the pending commit"
        );
        let kept = notes.asked_changes(&group).expect("read");
        assert_eq!(kept.len(), 1, "the removal was not kept");
        assert!(kept[0].asked == pending && kept[0].removes == [bob.id()]);
        drop(d);

        relay.on_publish(|_| Verdict::Refuse("auth-required: sign in".to_owned()));
        wall.pass();
        let mut rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
        let effects = rx
            .advance(&group, std::future::pending())
            .await
            .unwrap_or_else(|_| panic!("advanced"))
            .unwrap_or_else(|_| panic!("the advance is made"));
        assert!(
            rx.pending_commit(&group).ok().flatten().is_none(),
            "premise: undone"
        );
        fold_effects(&rx, &alice.host, &effects);
        assert!(listed(&rx, &group, &bob.id()));
        assert_eq!(
            notes.removal_targets(&group),
            Some(vec![bob.id()]),
            "not held"
        );
        drop(rx);
    }

    /// A removal whose call failed after MDK recorded its commit stays kept,
    /// under that commit.
    #[tokio::test]
    async fn a_removal_whose_call_failed_after_its_record_stays_kept() {
        let (alice, bob) = (Party::open(), Party::open());
        let relay = ScriptedRelay::start();
        let group = with_bob(&alice, &bob, &relay).await;
        let (db, key) = (
            alice.db_path(),
            StorageConfig::test_sqlcipher_key().expect("the test key"),
        );
        let fault = (
            db.clone(),
            StorageConfig::test_sqlcipher_key().expect("the test key"),
        );
        let armed = AtomicBool::new(false);
        relay.on_publish(move |_| {
            if !armed.swap(true, Ordering::AcqRel) {
                set_engine_write_fault_for_test(&fault.0, &fault.1, EngineWrite::FanoutPut, true)
                    .expect("the fault is set");
            }
            Verdict::KeepSilently
        });
        let mut d = alice.host.drive().await.expect("a hold");
        let made = change(&mut d, &alice.host, removal(&group, &bob)).await;
        assert!(
            matches!(made, Err(ChangeError::Engine(_))),
            "premise: the call failed"
        );
        set_engine_write_fault_for_test(&db, &key, EngineWrite::FanoutPut, false)
            .expect("the fault is cleared");
        let pending = d
            .pending_commit(&group)
            .ok()
            .flatten()
            .expect("premise: recorded")
            .message_id;
        let kept = alice.host.notes().asked_changes(&group).expect("read");
        assert_eq!(kept.len(), 1, "the removal was forgotten");
        assert!(kept[0].asked == pending && kept[0].removes == [bob.id()]);
        drop(d);
    }

    /// A change is not asked while the circle's records cannot be read: what
    /// the call would write could not be told from what was there.
    #[tokio::test]
    async fn a_change_is_not_asked_while_its_circles_records_are_unread() {
        let (alice, bob) = (Party::open(), Party::open());
        let relay = ScriptedRelay::start();
        let group = with_bob(&alice, &bob, &relay).await;
        let key = StorageConfig::test_sqlcipher_key().expect("the test key");
        let offered = relay.offers();
        let mut d = alice.host.drive().await.expect("a hold");
        set_fanout_read_fault_for_test(&alice.db_path(), &key, true).expect("the fault is set");
        let made = change(&mut d, &alice.host, removal(&group, &bob)).await;
        set_fanout_read_fault_for_test(&alice.db_path(), &key, false)
            .expect("the fault is cleared");
        assert!(matches!(made, Err(ChangeError::Unkept)));
        assert_eq!(relay.offers(), offered, "sent");
        assert!(d.pending_commit(&group).ok().flatten().is_none(), "staged");
        assert_eq!(
            removes_kept(&alice.host, &group),
            Vec::<Vec<MemberId>>::new()
        );
        drop(d);
    }

    /// A removal whose outcome the store could not say once its call
    /// returned stays kept and holds the circle until a later read settles
    /// it.
    #[tokio::test]
    async fn a_removal_whose_outcome_cannot_be_read_stays_kept_and_holds() {
        let (alice, bob) = (Party::open(), Party::open());
        let relay = ScriptedRelay::start();
        let group = with_bob(&alice, &bob, &relay).await;
        let (db, key) = (
            alice.db_path(),
            StorageConfig::test_sqlcipher_key().expect("the test key"),
        );
        let fault = (
            db.clone(),
            StorageConfig::test_sqlcipher_key().expect("the test key"),
        );
        let armed = AtomicBool::new(false);
        relay.on_publish(move |_| {
            if !armed.swap(true, Ordering::AcqRel) {
                set_fanout_read_fault_for_test(&fault.0, &fault.1, true).expect("the fault is set");
            }
            Verdict::KeepSilently
        });
        let mut d = alice.host.drive().await.expect("a hold");
        let made = change(&mut d, &alice.host, removal(&group, &bob)).await;
        assert!(!matches!(made, Ok((Made::AlreadySo, ..))), "claimed made");
        assert_eq!(removes_kept(&alice.host, &group), [vec![bob.id()]]);
        drop(d);
        let mut rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
        let sent = send_location(&mut rx, &alice.host, CIRCLE, &group, a_fix(&alice)).await;
        assert!(matches!(sent, Err(LocationHeld::RemovalUnmade)), "sealed");
        set_fanout_read_fault_for_test(&db, &key, false).expect("the fault is cleared");
        relay.on_publish(|_| Verdict::KeepSilently);
        let rename = SendIntent::UpdateGroupData {
            group_id: group.clone(),
            name: Some("renamed".to_owned()),
            description: None,
        };
        drop(rx);
        let mut d = alice.host.drive().await.expect("a hold");
        let _ = change(&mut d, &alice.host, rename).await;
        let pending = d
            .pending_commit(&group)
            .ok()
            .flatten()
            .expect("premise: the removal is pending")
            .message_id;
        let kept = alice.host.notes().asked_changes(&group).expect("read");
        assert!(
            kept.iter()
                .any(|kept| kept.asked == pending && kept.removes == [bob.id()]),
            "not settled onto its commit"
        );
        drop(d);
    }

    /// A refused queued change is told when MDK's records cannot be read:
    /// a record nobody can read tells nothing.
    #[tokio::test]
    async fn a_refused_queued_change_is_told_when_mdks_records_are_unread() {
        let alice = Party::open();
        let relay = ScriptedRelay::start();
        let group = found(&alice, &[&relay], vec![]).await;
        let key = StorageConfig::test_sqlcipher_key().expect("the test key");
        let rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
        set_table_read_fault_for_test(&alice.db_path(), &key, "cgka_changes_not_delivered", true)
            .expect("the fault is set");
        let effects = refusing(vec![refused(
            &group,
            2,
            "update_group_data",
            "not_group_admin",
        )]);
        fold_effects(&rx, &alice.host, &effects);
        set_table_read_fault_for_test(&alice.db_path(), &key, "cgka_changes_not_delivered", false)
            .expect("the fault is cleared");
        assert_eq!(
            alice.host.notes().peek(&group),
            [ChangeNote::QueuedChangeDropped]
        );
        drop(rx);
    }

    /// At the upgrade, the queued copy of a change already made goes without
    /// a word; another queued change, and the copy of a removal, are told.
    #[tokio::test]
    async fn an_upgraded_stores_copy_of_a_change_already_made_is_dropped_untold() {
        let (alice, bob) = (Party::open(), Party::open());
        let relay = ScriptedRelay::start();
        let group = with_bob(&alice, &bob, &relay).await;
        let rename = |name: &str| SendIntent::UpdateGroupData {
            group_id: group.clone(),
            name: Some(name.to_owned()),
            description: None,
        };
        let mut d = alice.host.drive().await.expect("a hold");
        for made in [rename("renamed"), removal(&group, &bob)] {
            assert!(matches!(d.send(made).await, Ok(Ok(_))));
            assert!(d.pending_commit(&group).ok().flatten().is_none(), "premise");
        }
        let store = alice.host.store();
        let processed = store
            .list_own_commit_intents(Some(&group))
            .unwrap_or_else(|_| panic!("listed"))
            .iter()
            .filter(|own| {
                matches!(
                    store.get_message(&own.commit_id).map(|stored| stored.state),
                    Ok(MessageState::Processed)
                )
            })
            .count();
        assert_eq!(processed, 2, "premise: both kept as made");
        let notes = alice.host.notes();
        let dropped = |id: u8, intent: SendIntent| {
            queue(&alice.host, &group, id, intent, 0);
            drop_queued_changes(store, notes).unwrap_or_else(|_| panic!("dropped"));
            assert!(queued(&alice.host, &group).is_empty());
            let told = notes.peek(&group);
            for note in [
                ChangeNote::QueuedChangeDropped,
                ChangeNote::QueuedRemovalDropped,
            ] {
                notes.clear(&group, note);
            }
            told
        };
        assert_eq!(
            dropped(1, rename("renamed")),
            Vec::<ChangeNote>::new(),
            "a made change was told"
        );
        assert_eq!(
            dropped(2, rename("other")),
            [ChangeNote::QueuedChangeDropped]
        );
        assert_eq!(
            dropped(3, removal(&group, &bob)),
            [ChangeNote::QueuedRemovalDropped]
        );
        drop(d);
    }

    /// A queued removal MDK records as not delivered while its hold cannot be
    /// written stays kept, and the next pass that names the circle once it
    /// can be written holds Bob and tells Alice, once.
    #[tokio::test]
    async fn an_undelivered_queued_removal_stays_kept_until_its_hold_is_written() {
        let targets = Arc::new(UnreadTargets::default());
        let beside = Beside {
            notes: targets.clone(),
            ..Beside::default()
        };
        let alice = Party::open_beside(Clocks::default(), beside);
        let bob = Party::open();
        let relay = ScriptedRelay::start();
        let group = with_bob(&alice, &bob, &relay).await;
        let rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
        let intent = MessageId::new(vec![1; 32]);
        assert!(targets.keep_asked_change(&group, &intent, &[bob.id()]));
        // As MDK's rollback leaves it: off the queue, and recorded.
        alice
            .host
            .store()
            .put_change_not_delivered(&ChangeNotDelivered {
                group_id: group.clone(),
                commit_id: MessageId::new(vec![7; 32]),
                origin: ChangeOrigin::QueuedIntent { intent_id: intent },
                intent_kind: REMOVE_MEMBERS.to_owned(),
                reason: "not_delivered".to_owned(),
                at_ms: 1,
            })
            .unwrap_or_else(|_| panic!("recorded"));
        targets.unkept.store(true, Ordering::Release);
        let ended = refusing(vec![refused(&group, 1, REMOVE_MEMBERS, "not_delivered")]);
        fold_effects(&rx, &alice.host, &ended);
        assert_eq!(targets.removal_targets(&group), Some(Vec::new()), "premise");
        assert!(
            removes_kept(&alice.host, &group) == [vec![bob.id()]],
            "the removal was forgotten"
        );

        targets.unkept.store(false, Ordering::Release);
        let named = refusing(vec![GroupEvent::EpochChanged {
            group_id: group.clone(),
            from: cgka_traits::types::EpochId(1),
            to: cgka_traits::types::EpochId(1),
        }]);
        fold_effects(&rx, &alice.host, &named);
        assert!(removes_kept(&alice.host, &group).is_empty(), "still kept");
        assert_eq!(targets.peek(&group), [ChangeNote::QueuedRemovalDropped]);
        let told = targets.notice(&group).seen();
        fold_effects(&rx, &alice.host, &named);
        assert!(targets.notice(&group).seen() == told, "held or told again");
        drop(rx);
        held_for(&alice, &relay, &group, &bob).await;
    }

    // ── A hold that could not be written ────────────────────────────────────

    /// What ended the user's removal of Bob while no hold could be written.
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Ended {
        /// Refused from the queue on the circle's settled state.
        Refused,
        /// Dropped by branch selection.
        Dropped,
        /// Undone on a later pass, which MDK recorded.
        Undone,
        /// Its call never returned.
        CutOff,
        /// Withdrawn by branch selection and queued again.
        QueuedAgain,
    }

    impl Ended {
        /// Leaves the circle as `self` does, and the batch that says so.
        fn arrange(self, alice: &Party, group: &GroupId, bob: &Party) -> AccountDeviceEffects {
            let (notes, id) = (alice.host.notes(), MessageId::new(vec![7; 32]));
            let asked = if self == Self::CutOff {
                unstaged()
            } else {
                id.clone()
            };
            assert!(notes.keep_asked_change(group, &asked, &[bob.id()]));
            let superseded = |outcome| AccountDeviceEffects {
                superseded_intents: vec![SupersededIntentReport {
                    group_id: group.clone(),
                    commit_id: id.clone(),
                    kind: SupersededIntentKind::RemoveMembers,
                    outcome,
                    reason: "withdrawn",
                }],
                ..AccountDeviceEffects::default()
            };
            match self {
                Self::Refused => {
                    refusing(vec![refused(group, 7, REMOVE_MEMBERS, "not_group_admin")])
                }
                Self::Dropped => superseded(SupersededIntentOutcome::Abandoned),
                Self::QueuedAgain => {
                    queue(&alice.host, group, 3, removal(group, bob), 1);
                    superseded(SupersededIntentOutcome::Reissued)
                }
                Self::CutOff => names(group),
                Self::Undone => {
                    alice
                        .host
                        .store()
                        .put_change_not_delivered(&ChangeNotDelivered {
                            group_id: group.clone(),
                            commit_id: id.clone(),
                            origin: ChangeOrigin::Direct,
                            intent_kind: REMOVE_MEMBERS.to_owned(),
                            reason: "refused".to_owned(),
                            at_ms: 1,
                        })
                        .unwrap_or_else(|_| panic!("recorded"));
                    names(group)
                }
            }
        }
    }

    /// A batch that names the circle and changes nothing of it.
    fn names(group: &GroupId) -> AccountDeviceEffects {
        refusing(vec![GroupEvent::EpochChanged {
            group_id: group.clone(),
            from: cgka_traits::types::EpochId(1),
            to: cgka_traits::types::EpochId(1),
        }])
    }

    /// Alice, keeping `targets`, her circle with Bob on its relay, the
    /// removal of Bob `ended` and folded while no hold can be written: no
    /// location is sealed for the circle.
    async fn owing_a_hold(
        ended: Ended,
        targets: &Arc<UnreadTargets>,
    ) -> (Party, Party, ScriptedRelay, GroupId) {
        let beside = Beside {
            notes: targets.clone(),
            ..Beside::default()
        };
        let (alice, bob) = (Party::open_beside(Clocks::default(), beside), Party::open());
        let relay = ScriptedRelay::start();
        let group = with_bob(&alice, &bob, &relay).await;
        let effects = ended.arrange(&alice, &group, &bob);
        targets.unkept.store(true, Ordering::Release);
        let mut rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
        fold_effects(&rx, &alice.host, &effects);
        assert_eq!(targets.removal_targets(&group), Some(Vec::new()), "premise");
        for _ in 0..2 {
            let offered = relay.offers();
            let sent = send_location(&mut rx, &alice.host, CIRCLE, &group, a_fix(&alice)).await;
            assert!(matches!(sent, Err(LocationHeld::RemovalUnmade)), "sealed");
            assert_eq!(relay.offers(), offered, "a location was sent");
            // A fold that cannot write it either leaves it owed.
            fold_effects(&rx, &alice.host, &names(&group));
        }
        drop(rx);
        (alice, bob, relay, group)
    }

    /// The hold `ended` owes is written by the next fold that can, told
    /// once, and ends as a written one does, when the user keeps Bob.
    async fn an_owed_hold_is_written_told_once_and_ends_with_the_users_answer(ended: Ended) {
        let targets = Arc::new(UnreadTargets::default());
        let (alice, bob, relay, group) = owing_a_hold(ended, &targets).await;
        targets.unkept.store(false, Ordering::Release);
        let rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
        fold_effects(&rx, &alice.host, &AccountDeviceEffects::default());
        let told = targets.notice(&group).seen();
        fold_effects(&rx, &alice.host, &names(&group));
        assert!(targets.notice(&group).seen() == told, "held or told again");
        assert!(queued(&alice.host, &group).is_empty(), "left to be made");
        drop(rx);
        held_for(&alice, &relay, &group, &bob).await;

        let mut rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
        ends_with_the_users_answer(&alice, &mut rx, &group).await;
        drop(rx);
    }

    /// The user's "keep them" ends the circle's hold, and nothing is told
    /// again.
    pub async fn ends_with_the_users_answer(alice: &Party, rx: &mut Receive<'_>, group: &GroupId) {
        let notice = change_notice(&alice.host, group);
        assert!(notice.notes.contains(&ChangeNote::QueuedRemovalDropped));
        let answered = acknowledge_change_notice(rx, group, &notice).await;
        assert_eq!(answered.ok(), Some(true));
        fold_effects(rx, &alice.host, &names(group));
        let sent = send_location(rx, &alice.host, CIRCLE, group, a_fix(alice)).await;
        assert!(matches!(sent, Ok(Ok(_))), "held once the member was kept");
        assert!(change_notice(&alice.host, group).notes.is_empty(), "told");
    }

    #[tokio::test]
    async fn a_refused_removals_owed_hold_is_kept_until_written() {
        an_owed_hold_is_written_told_once_and_ends_with_the_users_answer(Ended::Refused).await;
    }

    #[tokio::test]
    async fn a_dropped_removals_owed_hold_is_kept_until_written() {
        an_owed_hold_is_written_told_once_and_ends_with_the_users_answer(Ended::Dropped).await;
    }

    #[tokio::test]
    async fn an_undone_removals_owed_hold_is_kept_until_written() {
        an_owed_hold_is_written_told_once_and_ends_with_the_users_answer(Ended::Undone).await;
    }

    #[tokio::test]
    async fn a_cut_off_removals_owed_hold_is_kept_until_written() {
        an_owed_hold_is_written_told_once_and_ends_with_the_users_answer(Ended::CutOff).await;
    }

    #[tokio::test]
    async fn a_removal_queued_agains_owed_hold_is_kept_until_written() {
        an_owed_hold_is_written_told_once_and_ends_with_the_users_answer(Ended::QueuedAgain).await;
    }

    /// An owed hold ends, untold, once the member is off the roster.
    #[tokio::test]
    async fn an_owed_hold_ends_with_the_removal_made() {
        let targets = Arc::new(UnreadTargets::default());
        let (alice, bob, _relay, group) = owing_a_hold(Ended::Refused, &targets).await;
        let mut d = alice.host.drive().await.expect("a hold");
        let made = change(&mut d, &alice.host, removal(&group, &bob)).await;
        assert!(matches!(made, Ok((Made::Confirmed, ..))), "not made");
        let sent = send_location(&mut d, &alice.host, CIRCLE, &group, a_fix(&alice)).await;
        assert!(matches!(sent, Ok(Ok(_))), "held with Bob gone");
        assert!(targets.peek(&group).is_empty(), "told");
        drop(d);
    }

    // ── A removal not made, whose record could not be read ──────────────────

    /// Alice, keeping `targets`, her circle with Bob on its relay, his
    /// removal `ended` and folded while whom it named cannot be read: no
    /// location is sealed for the circle, by any fold, while it cannot.
    async fn owing_an_unread_hold(
        ended: Ended,
        targets: &Arc<UnreadTargets>,
    ) -> (Party, Party, ScriptedRelay, GroupId) {
        let beside = Beside {
            notes: targets.clone(),
            ..Beside::default()
        };
        let (alice, bob) = (Party::open_beside(Clocks::default(), beside), Party::open());
        let relay = ScriptedRelay::start();
        let group = with_bob(&alice, &bob, &relay).await;
        let effects = ended.arrange(&alice, &group, &bob);
        targets.unasked.store(true, Ordering::Release);
        let mut rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
        fold_effects(&rx, &alice.host, &effects);
        assert!(!targets.peek(&group).is_empty(), "not told");
        for _ in 0..2 {
            let offered = relay.offers();
            let sent = send_location(&mut rx, &alice.host, CIRCLE, &group, a_fix(&alice)).await;
            assert!(matches!(sent, Err(LocationHeld::RemovalUnmade)), "sealed");
            assert_eq!(relay.offers(), offered, "a location was sent");
            fold_effects(&rx, &alice.host, &names(&group));
        }
        targets.unasked.store(false, Ordering::Release);
        // A fold that could not read it at its start may at its end.
        settle_asked(&rx, &alice.host, &group);
        assert!(removal_unmade(&rx, &alice.host, &group), "ended unread");
        drop(rx);
        (alice, bob, relay, group)
    }

    /// A removal that was not made, whose record of whom it named cannot be
    /// read then, holds its circle until it can: the first send that reads
    /// it holds the circle for Bob and tells it, until the user answers.
    #[tokio::test]
    async fn a_removal_not_made_holds_while_whom_it_named_cannot_be_read() {
        for ended in [Ended::Refused, Ended::Dropped] {
            let targets = Arc::new(UnreadTargets::default());
            let (alice, bob, relay, group) = owing_an_unread_hold(ended, &targets).await;
            let mut rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
            let sent = send_location(&mut rx, &alice.host, CIRCLE, &group, a_fix(&alice)).await;
            assert!(matches!(sent, Err(LocationHeld::RemovalUnmade)), "sealed");
            drop(rx);
            held_for(&alice, &relay, &group, &bob).await;
            let mut rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
            ends_with_the_users_answer(&alice, &mut rx, &group).await;
            drop(rx);
        }
    }

    /// The hold a removal owes while whom it named cannot be read ends with
    /// the first send that reads it, when nobody it named is listed.
    #[tokio::test]
    async fn an_unread_hold_ends_at_the_first_read_that_names_nobody_listed() {
        for ended in [Ended::Refused, Ended::Dropped] {
            let targets = Arc::new(UnreadTargets::default());
            let (alice, _bob, _relay, group) = owing_an_unread_hold(ended, &targets).await;
            let id = MessageId::new(vec![7; 32]);
            let gone = MemberId::new(vec![0x5e; 32]);
            assert!(targets.keep_asked_change(&group, &id, &[gone]));
            let mut rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
            let sent = send_location(&mut rx, &alice.host, CIRCLE, &group, a_fix(&alice)).await;
            assert!(matches!(sent, Ok(Ok(_))), "still held once read");
            drop(rx);
            assert!(kept_by(&alice.host, &group).is_empty(), "still kept");
        }
    }

    /// `alice`'s session closed and the next opened over the same store and
    /// notes, which can be read again.
    fn restarted(
        alice: Party,
        targets: &Arc<UnreadTargets>,
        group: &GroupId,
        relay: &ScriptedRelay,
    ) -> Party {
        let beside = Beside {
            notes: targets.clone(),
            ..Beside::default()
        };
        let alice = alice.closed().opened_beside(Clocks::default(), beside);
        route(&alice, group, &[relay]);
        assert!(alice.host.gate().unread_holds().is_empty(), "premise");
        assert!(alice.host.gate().owed_holds().is_empty(), "premise");
        alice
    }

    /// The next location the app asks for seals nothing and reaches no
    /// relay, and that one call holds the circle and tells it.
    async fn first_send_holds(
        alice: &Party,
        rx: &mut Receive<'_>,
        relay: &ScriptedRelay,
        group: &GroupId,
    ) {
        let notes = alice.host.notes();
        let held = || notes.removal_targets(group).expect("read").len();
        assert_eq!(held(), 0, "premise");
        let (offered, told) = (relay.offers(), notes.notice(group).seen());
        let seal = seal_a_fix(alice, rx, group).await;
        assert!(
            matches!(seal, LocationSeal::Deferred(SendHeld::RemovalUnmade)),
            "sealed"
        );
        assert_eq!(relay.offers(), offered, "a location was sent");
        assert_eq!(held(), 1, "not held");
        assert!(notes.notice(group).seen() != told, "not told");
    }

    /// The circle of a removal `ended` unmade while whom it named could not
    /// be read is held from the next session's first call on, and told: its
    /// first send writes the hold and seals nothing, and the hold ends with
    /// the user's answer.
    async fn a_removal_not_made_holds_after_a_restart(ended: Ended) {
        let targets = Arc::new(UnreadTargets::default());
        let (alice, bob, relay, group) = owing_an_unread_hold(ended, &targets).await;
        let alice = restarted(alice, &targets, &group, &relay);
        let mut rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
        assert!(removal_unmade(&rx, &alice.host, &group), "not held");
        first_send_holds(&alice, &mut rx, &relay, &group).await;
        drop(rx);
        held_for(&alice, &relay, &group, &bob).await;
        assert!(kept_by(&alice.host, &group).is_empty(), "kept once held");
        let mut rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
        ends_with_the_users_answer(&alice, &mut rx, &group).await;
        drop(rx);
    }

    #[tokio::test]
    async fn a_dropped_removal_not_made_holds_after_a_restart() {
        a_removal_not_made_holds_after_a_restart(Ended::Dropped).await;
    }

    #[tokio::test]
    async fn a_refused_removal_not_made_holds_after_a_restart() {
        a_removal_not_made_holds_after_a_restart(Ended::Refused).await;
    }

    /// The hold for a removal not made, which no write could keep while the
    /// session lasted, is written by the next session's first send, and ends
    /// with the user's answer.
    #[tokio::test]
    async fn a_hold_not_written_before_a_restart_is_written_by_the_first_send_after_it() {
        for ended in [Ended::Dropped, Ended::Refused] {
            let targets = Arc::new(UnreadTargets::default());
            let (alice, bob, relay, group) = owing_a_hold(ended, &targets).await;
            let alice = restarted(alice, &targets, &group, &relay);
            targets.unkept.store(false, Ordering::Release);
            let mut rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
            first_send_holds(&alice, &mut rx, &relay, &group).await;
            drop(rx);
            held_for(&alice, &relay, &group, &bob).await;
            assert!(kept_by(&alice.host, &group).is_empty(), "kept once held");
            let mut rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
            ends_with_the_users_answer(&alice, &mut rx, &group).await;
            drop(rx);
        }
    }

    /// A removal not made stays kept while the hold for it cannot be
    /// written, and across a further restart.
    #[tokio::test]
    async fn a_removal_not_made_stays_kept_until_its_hold_is_written() {
        let targets = Arc::new(UnreadTargets::default());
        let (alice, bob, relay, group) = owing_an_unread_hold(Ended::Dropped, &targets).await;
        let alice = restarted(alice, &targets, &group, &relay);
        targets.unkept.store(true, Ordering::Release);
        let rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
        fold_effects(&rx, &alice.host, &names(&group));
        drop(rx);
        let alice = restarted(alice, &targets, &group, &relay);
        targets.unkept.store(false, Ordering::Release);
        let rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
        fold_effects(&rx, &alice.host, &names(&group));
        drop(rx);
        held_for(&alice, &relay, &group, &bob).await;
    }

    /// What the user reads of a removal not made, before the next session
    /// has held the circle for whom it named, is not their answer to it.
    #[tokio::test]
    async fn a_notice_read_after_a_restart_does_not_answer_a_hold_not_yet_written() {
        let targets = Arc::new(UnreadTargets::default());
        let (alice, bob, relay, group) = owing_an_unread_hold(Ended::Refused, &targets).await;
        let alice = restarted(alice, &targets, &group, &relay);
        let before = change_notice(&alice.host, &group);
        let mut rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
        let answered = acknowledge_change_notice(&mut rx, &group, &before).await;
        assert_eq!(answered.ok(), Some(false));
        drop(rx);
        held_for(&alice, &relay, &group, &bob).await;
    }

    /// A removal not made whose member is gone by the next session holds
    /// nothing there, offers nothing to ask for again, and is kept no longer.
    #[tokio::test]
    async fn a_removal_not_made_is_released_after_a_restart_with_its_member_gone() {
        for ended in [Ended::Refused, Ended::Dropped] {
            let targets = Arc::new(UnreadTargets::default());
            let (alice, _bob, relay, group) = owing_an_unread_hold(ended, &targets).await;
            let id = MessageId::new(vec![7; 32]);
            let gone = MemberId::new(vec![0x5e; 32]);
            assert!(targets.keep_asked_change(&group, &id, &[gone]));
            let alice = restarted(alice, &targets, &group, &relay);
            let mut rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
            let seal = seal_a_fix(&alice, &mut rx, &group).await;
            assert!(
                matches!(seal, LocationSeal::Sealed { .. }),
                "held with the member gone"
            );
            drop(rx);
            assert_eq!(targets.removal_targets(&group), Some(Vec::new()));
            assert!(kept_by(&alice.host, &group).is_empty(), "still kept");
        }
    }

    /// A removal that was made holds the next session for nobody, though it
    /// is still kept while MDK could withdraw it: whoever it took out and is
    /// listed again was invited again.
    #[tokio::test]
    async fn a_made_removal_holds_nobody_invited_again_after_a_restart() {
        let targets = Arc::new(UnreadTargets::default());
        let beside = Beside {
            notes: targets.clone(),
            ..Beside::default()
        };
        let (alice, bob) = (Party::open_beside(Clocks::default(), beside), Party::open());
        let relay = ScriptedRelay::start();
        let group = with_bob(&alice, &bob, &relay).await;
        let inbox = ScriptedRelay::start();
        let invited = key_package(&bob, &inbox).await;
        let mut d = alice.host.drive().await.expect("a hold");
        let made = change(&mut d, &alice.host, removal(&group, &bob)).await;
        assert!(matches!(made, Ok((Made::Confirmed, ..))), "premise: made");
        let again = SendIntent::Invite {
            group_id: group.clone(),
            key_packages: vec![invited],
            initial_admins: vec![],
        };
        let made = change(&mut d, &alice.host, again).await;
        assert!(
            matches!(made, Ok((Made::Confirmed, ..))),
            "premise: invited"
        );
        assert!(listed(&d, &group, &bob.id()), "premise: listed again");
        // Kept as it already is, so the last send alone judges what it holds.
        for commit in withdrawable(&alice.host, &group) {
            assert!(targets.keep_asked_change(&group, &commit, &[bob.id()]));
        }
        assert!(!kept_by(&alice.host, &group).is_empty(), "premise: kept");
        drop(d);

        let alice = restarted(alice, &targets, &group, &relay);
        let mut rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
        let seal = seal_a_fix(&alice, &mut rx, &group).await;
        assert!(
            matches!(seal, LocationSeal::Sealed { .. }),
            "held for a member invited again"
        );
        drop(rx);
        assert!(targets.peek(&group).is_empty(), "told");
    }

    fn receiving() -> ReceiveState {
        ReceiveState::new(
            Arc::new(SystemWallClock),
            Arc::new(marmot_session::SystemMonotonicClock::default()),
        )
    }

    /// A removal branch selection dropped and then made after all holds the
    /// circle for nobody: whoever is listed again was invited again.
    #[tokio::test]
    async fn an_unread_hold_ends_with_its_removal_made_after_all() {
        let targets = Arc::new(UnreadTargets::default());
        let (alice, _bob, _relay, group) = owing_an_unread_hold(Ended::Dropped, &targets).await;
        targets.unasked.store(true, Ordering::Release);
        let mut rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
        let made = refusing(vec![GroupEvent::GroupStateRevalidated {
            group_id: group.clone(),
            epoch: cgka_traits::types::EpochId(1),
            revalidated_commit_id: MessageId::new(vec![7; 32]),
        }]);
        receiving().fold(&mut rx, &alice.host, &made);
        targets.unasked.store(false, Ordering::Release);
        let sent = send_location(&mut rx, &alice.host, CIRCLE, &group, a_fix(&alice)).await;
        assert!(matches!(sent, Ok(Ok(_))), "held for a member invited again");
        drop(rx);
    }

    /// A notice read while a hold is owed is not the user's answer to it:
    /// the hold is written first, and shown.
    #[tokio::test]
    async fn a_notice_read_before_an_owed_hold_was_written_does_not_answer_it() {
        let targets = Arc::new(UnreadTargets::default());
        let (alice, bob, relay, group) = owing_a_hold(Ended::Dropped, &targets).await;
        let before = change_notice(&alice.host, &group);
        targets.unkept.store(false, Ordering::Release);
        let mut rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
        let answered = acknowledge_change_notice(&mut rx, &group, &before).await;
        assert_eq!(answered.ok(), Some(false));
        drop(rx);
        held_for(&alice, &relay, &group, &bob).await;
    }

    /// The hold a removal of two members owes is written for both at once,
    /// so the user's one answer ends it.
    #[tokio::test]
    async fn an_owed_hold_for_two_members_ends_with_the_users_one_answer() {
        let targets = Arc::new(UnreadTargets::default());
        let beside = Beside {
            notes: targets.clone(),
            ..Beside::default()
        };
        let alice = Party::open_beside(Clocks::default(), beside);
        let (bob, carol) = (Party::open(), Party::open());
        let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
        let mut invited = Vec::new();
        for party in [&bob, &carol] {
            invited.push(key_package(party, &inbox).await);
            let routing = alice.host.routing();
            routing.set_inbox(party.id(), endpoints(&[&inbox]));
        }
        let group = found(&alice, &[&relay], invited).await;
        let mut d = alice.host.drive().await.expect("a hold");
        let both = [bob.id(), carol.id()];
        assert!(targets.keep_asked_change(&group, &unstaged(), &both));
        targets.unkept.store(true, Ordering::Release);
        fold_effects(&d, &alice.host, &names(&group));
        assert_eq!(alice.host.gate().owed_holds().len(), 2, "premise: owed");

        targets.unkept.store(false, Ordering::Release);
        fold_effects(&d, &alice.host, &AccountDeviceEffects::default());
        let held = targets.removal_targets(&group).expect("read");
        assert!(both.iter().all(|member| held.contains(member)), "not held");
        ends_with_the_users_answer(&alice, &mut d, &group).await;
        drop(d);
    }

    /// A removal the session asked for again, of which the store cannot say
    /// what its failed call left, stays kept and holds the circle; the next
    /// fold holds and tells it.
    #[tokio::test]
    async fn a_removal_whose_failed_call_cannot_be_read_stays_kept_and_holds() {
        let (alice, bob) = (Party::open(), Party::open());
        let relay = ScriptedRelay::start();
        let group = with_bob(&alice, &bob, &relay).await;
        assert!(alice
            .host
            .notes()
            .keep_asked_change(&group, &unstaged(), &[bob.id()]));
        let mut rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
        let nothing = Outcome {
            made: Made::AlreadySo,
            carried_by: None,
        };
        let unread = Err(StorageError::Backend("unread".to_owned()));
        let left = left_undone(nothing, &unread);
        let none = AccountDeviceEffects::default();
        rekey_unstaged(&rx, &alice.host, &group, left.as_ref(), &none);
        let sent = send_location(&mut rx, &alice.host, CIRCLE, &group, a_fix(&alice)).await;
        assert!(matches!(sent, Err(LocationHeld::RemovalUnmade)), "sealed");
        fold_effects(&rx, &alice.host, &names(&group));
        drop(rx);
        held_for(&alice, &relay, &group, &bob).await;
    }

    /// A removal whose call never returned is not carried by another change
    /// of the circle still pending: it holds the circle and is told.
    #[tokio::test]
    async fn a_cut_off_removal_is_not_carried_by_another_pending_change() {
        let alice = Party::open();
        let bob = Party::open();
        let relay = ScriptedRelay::start();
        let group = with_bob(&alice, &bob, &relay).await;
        let d = alice.host.drive_background(BackgroundSends {
            permitted: false,
            window: None,
            epoch: alice.latch.epoch(),
        });
        let mut d = d.await.expect("a hold");
        let renamed = d.send_host_change(rename(&group)).await;
        assert!(matches!(renamed, Ok(Ok(_))), "premise: asked");
        let pending = d.pending_commit(&group).ok().flatten();
        assert!(pending.is_some(), "premise: pending");
        let notes = alice.host.notes();
        assert!(notes.keep_asked_change(&group, &unstaged(), &[bob.id()]));
        fold_effects(&d, &alice.host, &names(&group));
        drop(d);
        assert_eq!(notes.removal_targets(&group), Some(vec![bob.id()]));
        assert_eq!(notes.peek(&group), [ChangeNote::QueuedRemovalDropped]);
        assert!(kept_by(&alice.host, &group).is_empty(), "keyed to another");
    }

    /// The commits MDK can still withdraw the circle's removals by.
    fn withdrawable(host: &SessionHost, group: &GroupId) -> Vec<MessageId> {
        host.store()
            .list_own_commit_intents(Some(group))
            .unwrap_or_else(|_| panic!("the intents are read"))
            .into_iter()
            .filter(|own| matches!(own.intent, SendIntent::RemoveMembers { .. }))
            .map(|own| own.commit_id)
            .collect()
    }

    /// The commits the circle's removals are kept by.
    fn kept_by(host: &SessionHost, group: &GroupId) -> Vec<MessageId> {
        host.notes()
            .asked_changes(group)
            .expect("read")
            .into_iter()
            .map(|kept| kept.asked)
            .collect()
    }

    /// An owed hold that ends with its member removed leaves that removal
    /// kept while MDK can still withdraw it.
    #[tokio::test]
    async fn an_owed_hold_that_ends_leaves_the_made_removal_kept() {
        let targets = Arc::new(UnreadTargets::default());
        let (alice, bob, _relay, group) = owing_a_hold(Ended::Refused, &targets).await;
        targets.unkept.store(false, Ordering::Release);
        let mut d = alice.host.drive().await.expect("a hold");
        let made = change(&mut d, &alice.host, removal(&group, &bob)).await;
        assert!(matches!(made, Ok((Made::Confirmed, ..))), "not made");
        fold_effects(&d, &alice.host, &names(&group));
        drop(d);
        assert!(alice.host.gate().owed_holds().is_empty(), "still owed");
        let kept = kept_by(&alice.host, &group);
        assert_eq!(kept.len(), 1, "forgotten");
        assert!(kept == withdrawable(&alice.host, &group), "kept by another");
    }

    /// A removal made by a call that never returned is kept as any other
    /// made one is: by its commit, while MDK can still withdraw it.
    #[tokio::test]
    async fn a_removal_made_by_a_cut_off_call_is_kept_by_its_commit() {
        let (alice, bob) = (Party::open(), Party::open());
        let relay = ScriptedRelay::start();
        let group = with_bob(&alice, &bob, &relay).await;
        assert!(alice
            .host
            .notes()
            .keep_asked_change(&group, &unstaged(), &[bob.id()]));
        let mut d = alice.host.drive().await.expect("a hold");
        let sent = d.send_host_change(removal(&group, &bob)).await;
        assert!(matches!(sent, Ok(Ok(_))), "premise: made");
        fold_effects(&d, &alice.host, &names(&group));
        drop(d);
        let kept = kept_by(&alice.host, &group);
        assert_eq!(kept.len(), 1, "forgotten");
        assert!(kept == withdrawable(&alice.host, &group), "kept by another");
    }

    /// A made removal is kept no longer than MDK can withdraw it: once the
    /// circle is past MDK's rewind horizon and its maintenance drops the
    /// removal's intent, the next fold that names the circle forgets it.
    #[tokio::test]
    async fn a_made_removal_is_forgotten_once_mdk_can_no_longer_withdraw_it() {
        let (alice, bob) = (Party::open(), Party::open());
        let relay = ScriptedRelay::start();
        let group = with_bob(&alice, &bob, &relay).await;
        let mut d = alice.host.drive().await.expect("a hold");
        let made = change(&mut d, &alice.host, removal(&group, &bob)).await;
        assert!(matches!(made, Ok((Made::Confirmed, ..))), "not made");
        for past in 0..=super::super::open::max_rewind_commits() {
            assert_eq!(kept_by(&alice.host, &group).len(), 1, "forgotten early");
            let renamed = SendIntent::UpdateGroupData {
                group_id: group.clone(),
                name: Some(format!("name {past}")),
                description: None,
            };
            let made = change(&mut d, &alice.host, renamed).await;
            assert!(matches!(made, Ok((Made::Confirmed, ..))), "premise: moved");
        }
        assert!(d.run_due_maintenance_holding(&[]).await.is_ok(), "premise");
        fold_effects(&d, &alice.host, &names(&group));
        drop(d);
        assert!(withdrawable(&alice.host, &group).is_empty(), "premise");
        assert!(kept_by(&alice.host, &group).is_empty(), "still kept");
    }

    /// A hold owed for a member stands while the commit that takes them off
    /// the roster is staged with no record MDK could write of it.
    #[tokio::test]
    async fn an_owed_hold_stands_while_an_unrecorded_removal_is_staged() {
        let (alice, bob) = (Party::open(), Party::open());
        let relay = ScriptedRelay::start();
        let group = with_bob(&alice, &bob, &relay).await;
        alice.host.gate().owe_hold(&group, Some(&bob.id()));
        let (db, key) = (
            alice.db_path(),
            StorageConfig::test_sqlcipher_key().expect("the test key"),
        );
        let faults = [EngineWrite::FanoutPut, EngineWrite::OwnCommitIntentDelete];
        for write in faults {
            set_engine_write_fault_for_test(&db, &key, write, true).expect("the fault is set");
        }
        let mut d = alice.host.drive().await.expect("a hold");
        let _ = d.send_host_change(removal(&group, &bob)).await;
        assert!(!listed(&d, &group, &bob.id()), "premise: staged");
        assert!(matches!(d.pending_commit(&group), Ok(None)), "premise");
        fold_effects(&d, &alice.host, &names(&group));
        drop(d);
        assert_eq!(alice.host.gate().owed_holds().len(), 1, "ended");
    }

    /// The user's answer to a removal MDK queued and its relays refused is
    /// asked for once: an acknowledgement ends that removal first, so what
    /// the user is shown next is the whole of it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_refused_queued_removal_is_not_told_again_once_answered() {
        let moved = Moved::new();
        let targets = Arc::new(UnreadTargets::default());
        let beside = Beside {
            notes: targets.clone(),
            ..Beside::default()
        };
        let (alice, _bob, relay, group) = a_queued_change(&moved, beside, removal).await;
        relay.on_publish(auth_required);
        targets.unkept.store(true, Ordering::Release);
        moved.pass();
        advance_and_drain(&alice, &group, true).await;
        assert!(
            alice.host.gate().holds_refused_drain(&group),
            "premise: kept"
        );
        let before = change_notice(&alice.host, &group);
        targets.unkept.store(false, Ordering::Release);

        let mut rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
        let answered = acknowledge_change_notice(&mut rx, &group, &before).await;
        assert_eq!(answered.ok(), Some(false), "answered before it was told");
        relay.on_publish(|_| Verdict::Keep);
        ends_with_the_users_answer(&alice, &mut rx, &group).await;
        drop(rx);
        assert!(queued(&alice.host, &group).is_empty(), "still queued");
    }

    // ── A queued change its relays refuse for authentication ────────────────

    fn auth_required(_: &nostr::prelude::Event) -> Verdict {
        Verdict::Refuse("auth-required: sign in".to_owned())
    }

    fn rename(group: &GroupId) -> SendIntent {
        SendIntent::UpdateGroupData {
            group_id: group.clone(),
            name: Some("renamed".to_owned()),
            description: None,
        }
    }

    /// Alice's circle Bob joined, on its relay, with Alice's change `intent`
    /// queued behind Bob's commit she holds unsettled. Her session reads
    /// `moved` and keeps `beside`.
    async fn a_queued_change(
        moved: &Moved,
        beside: Beside,
        intent: impl FnOnce(&GroupId, &Party) -> SendIntent,
    ) -> (Party, Party, ScriptedRelay, GroupId) {
        let alice = Party::open_beside(moved.clocks(), beside);
        let (bob, relay, group) = a_circle_bob_joined(&alice, Clocks::default()).await;
        let commit = a_peer_commit(&bob, &relay, &group).await;
        assert_eq!(takes_in(&alice, &group, &[commit]).await, 0);
        let mut d = alice.host.drive().await.expect("a hold");
        fold_asked_again(&alice, &d);
        let made = change(&mut d, &alice.host, intent(&group, &bob))
            .await
            .unwrap_or_else(|_| panic!("the change is asked"));
        assert_eq!(made.0, Made::Queued, "premise: queued behind Bob's commit");
        drop(d);
        (alice, bob, relay, group)
    }

    /// Folds what holds drained beyond their callers' own calls.
    fn fold_asked_again(party: &Party, rx: &Receive<'_>) {
        for effects in party.host.take_asked_again() {
            fold_effects(rx, &party.host, &effects);
        }
    }

    /// A hold that may send advances the circle and drains, folding each
    /// batch, or none: again while the circle still waits and no change of
    /// its own was sent, as after an advance MDK's own time budget ended.
    async fn advance_and_drain(party: &Party, group: &GroupId, folded: bool) {
        let mut d = party.host.drive().await.expect("a hold");
        let mut batches = party.host.take_asked_again();
        for _ in 0..MAX_CONVERGENCE_RETICKS {
            let advanced = d
                .advance(group, std::future::pending())
                .await
                .unwrap_or_else(|_| panic!("advanced"))
                .unwrap_or_else(|_| panic!("the advance is made"));
            let sent = !advanced.pending.is_empty() || !matches!(d.pending_commit(group), Ok(None));
            batches.push(advanced);
            batches.push(d.drain().await.unwrap_or_else(|_| panic!("drained")));
            let waits = still_owes_advance(&mut d, group)
                || d.local(Some(group), |rt| rt.has_queued_outbound_intents(group))
                    .unwrap_or(true);
            if sent || !waits {
                break;
            }
        }
        if folded {
            for effects in &batches {
                fold_effects(&d, &party.host, effects);
            }
        }
        drop(d);
    }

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

    /// Bob is held and Alice told: no location is sealed for the circle.
    async fn held_for(alice: &Party, relay: &ScriptedRelay, group: &GroupId, bob: &Party) {
        let mut rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
        assert!(listed(&rx, group, &bob.id()), "premise: Bob is a member");
        assert_eq!(
            alice.host.notes().removal_targets(group),
            Some(vec![bob.id()]),
            "not held"
        );
        let notice = change_notice(&alice.host, group);
        assert!(
            notice.notes.contains(&ChangeNote::QueuedRemovalDropped),
            "not told"
        );
        let offered = relay.offers();
        let sent = send_location(&mut rx, &alice.host, CIRCLE, group, a_fix(alice)).await;
        assert!(matches!(sent, Err(LocationHeld::RemovalUnmade)), "sealed");
        assert_eq!(relay.offers(), offered, "a location was sent");
        drop(rx);
    }

    /// A removal MDK queued, whose commit every relay refuses for
    /// authentication, ends as a direct one does (K3.3): off the queue, its
    /// circle held for Bob and told, never sent again; once the user
    /// dismisses the note, locations are sealed again, Bob's included.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_queued_removal_every_relay_refuses_for_authentication_is_ended_held_and_told() {
        let moved = Moved::new();
        let (alice, bob, relay, group) = a_queued_change(&moved, Beside::default(), removal).await;
        relay.on_publish(auth_required);
        let offered = relay.offers();
        moved.pass();
        advance_and_drain(&alice, &group, true).await;
        assert!(relay.offers() > offered, "premise: drained and sent");

        assert!(queued(&alice.host, &group).is_empty(), "still queued");
        assert!(!alice.host.gate().holds_refused_drain(&group));
        held_for(&alice, &relay, &group, &bob).await;

        let offered = relay.offers();
        moved.pass();
        advance_and_drain(&alice, &group, true).await;
        assert_eq!(relay.offers(), offered, "the removal was sent again");
        held_for(&alice, &relay, &group, &bob).await;

        relay.on_publish(|_| Verdict::Keep);
        let mut rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
        let notice = change_notice(&alice.host, &group);
        assert_eq!(
            acknowledge_change_notice(&mut rx, &group, &notice)
                .await
                .ok(),
            Some(true)
        );
        let sent = send_location(&mut rx, &alice.host, CIRCLE, &group, a_fix(&alice)).await;
        assert!(matches!(sent, Ok(Ok(_))), "not sealed once dismissed");
        assert_eq!(relay.offers(), offered + 1, "the location was not sent");
        assert!(listed(&rx, &group, &bob.id()));
        drop(rx);
    }

    /// Any other queued change so refused is ended and told; it holds
    /// nothing.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_queued_change_every_relay_refuses_for_authentication_is_ended_and_told() {
        let moved = Moved::new();
        let (alice, _bob, relay, group) =
            a_queued_change(&moved, Beside::default(), |group, _| rename(group)).await;
        relay.on_publish(auth_required);
        let offered = relay.offers();
        moved.pass();
        advance_and_drain(&alice, &group, true).await;
        assert!(relay.offers() > offered, "premise: drained and sent");

        assert!(queued(&alice.host, &group).is_empty(), "still queued");
        let notes = alice.host.notes();
        assert_eq!(notes.peek(&group), [ChangeNote::QueuedChangeDropped]);
        assert_eq!(notes.removal_targets(&group), Some(Vec::new()));
        assert_eq!(notes.asked_changes(&group).map(|kept| kept.len()), Some(0));
        let offered = relay.offers();
        moved.pass();
        advance_and_drain(&alice, &group, true).await;
        assert_eq!(relay.offers(), offered, "the change was sent again");
        let mut rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
        relay.on_publish(|_| Verdict::Keep);
        let sent = send_location(&mut rx, &alice.host, CIRCLE, &group, a_fix(&alice)).await;
        assert!(matches!(sent, Ok(Ok(_))), "held");
        drop(rx);
    }

    /// A queued change that is not one of the circle's — the engine's own
    /// self-update — is left to MDK when its relays refuse it for
    /// authentication: not ended, not told, nothing held.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_queued_self_update_its_relays_refuse_for_authentication_is_left_to_mdk() {
        let moved = Moved::new();
        let alice = Party::open_beside(moved.clocks(), Beside::default());
        let (bob, relay, group) = a_circle_bob_joined(&alice, Clocks::default()).await;
        let commit = a_peer_commit(&bob, &relay, &group).await;
        assert_eq!(takes_in(&alice, &group, &[commit]).await, 0);
        let mut d = alice.host.drive().await.expect("a hold");
        let sent = d
            .send(SendIntent::SelfUpdate {
                group_id: group.clone(),
            })
            .await;
        assert!(
            matches!(&sent, Ok(Ok(effects)) if !effects.queued.is_empty()),
            "premise: queued behind Bob's commit"
        );
        drop(d);
        relay.on_publish(auth_required);
        let offered = relay.offers();
        moved.pass();
        advance_and_drain(&alice, &group, true).await;
        assert!(relay.offers() > offered, "premise: drained and sent");

        assert_eq!(queued(&alice.host, &group).len(), 1, "ended");
        assert!(alice.host.notes().peek(&group).is_empty(), "told");
        assert!(!alice.host.gate().holds_refused_drain(&group));
        let mut rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
        relay.on_publish(|_| Verdict::Keep);
        let sent = send_location(&mut rx, &alice.host, CIRCLE, &group, a_fix(&alice)).await;
        assert!(!matches!(sent, Err(LocationHeld::RemovalUnmade)), "held");
        drop(rx);
    }

    /// A queued removal one relay refused for authentication while another
    /// may hold its commit is not ended while that commit is pending.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_queued_removal_another_relay_may_hold_is_not_ended_while_pending() {
        let moved = Moved::new();
        let (alice, _bob, relay, group) = a_queued_change(&moved, Beside::default(), removal).await;
        let other = ScriptedRelay::start();
        route(&alice, &group, &[&relay, &other]);
        relay.on_publish(auth_required);
        other.on_publish(|_| Verdict::HangUp);
        moved.pass();
        advance_and_drain(&alice, &group, true).await;
        assert!(other.offers() > 0, "premise: sent to the other relay");
        assert!(
            alice.host.gate().holds_refused_drain(&group),
            "premise: the refusal is kept"
        );

        assert_eq!(queued(&alice.host, &group).len(), 1, "ended while pending");
        let notes = alice.host.notes();
        assert!(notes.peek(&group).is_empty(), "told");
        assert_eq!(notes.removal_targets(&group), Some(Vec::new()));
        let rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
        assert!(
            rx.pending_commit(&group).ok().flatten().is_some(),
            "premise: its commit is pending"
        );
        drop(rx);
    }

    /// A queued removal one relay refused for authentication and another
    /// took is made, never ended.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_queued_removal_another_relay_took_is_made_not_ended() {
        let moved = Moved::new();
        let (alice, bob, relay, group) = a_queued_change(&moved, Beside::default(), removal).await;
        let other = ScriptedRelay::start();
        route(&alice, &group, &[&relay, &other]);
        relay.on_publish(auth_required);
        // The other relay answers once the refusal is read: taken first, the
        // commit is confirmed without waiting for it.
        let (release, released) = tokio::sync::watch::channel(false);
        other.on_publish(move |_| Verdict::HoldThen(released.clone(), Box::new(Verdict::Keep)));
        let (host, circle) = (Arc::clone(&alice.host), group.clone());
        let done = Arc::new(AtomicBool::new(false));
        let ended = Arc::clone(&done);
        let releasing = tokio::spawn(async move {
            while !host.gate().holds_refused_drain(&circle) {
                if ended.load(Ordering::Acquire) {
                    return false;
                }
                tokio::task::yield_now().await;
            }
            release.send_replace(true);
            true
        });
        moved.pass();
        advance_and_drain(&alice, &group, true).await;
        done.store(true, Ordering::Release);
        assert!(
            releasing.await.expect("released"),
            "premise: the refusal was kept"
        );
        assert!(!other.published().is_empty(), "premise: taken");

        let rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
        assert!(!listed(&rx, &group, &bob.id()), "not made");
        drop(rx);
        assert!(queued(&alice.host, &group).is_empty());
        assert!(!alice.host.gate().holds_refused_drain(&group));
        let notes = alice.host.notes();
        assert!(notes.peek(&group).is_empty(), "told");
        assert_eq!(notes.removal_targets(&group), Some(Vec::new()));
    }

    /// A refusal whose hold ended before its batch was folded loses nothing:
    /// the circle's locations are held while it cannot be settled, and the
    /// first location asked for once it can settles it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_refused_queued_removal_left_unfolded_holds_until_it_is_settled() {
        let moved = Moved::new();
        let (alice, bob, relay, group) = a_queued_change(&moved, Beside::default(), removal).await;
        relay.on_publish(auth_required);
        moved.pass();
        advance_and_drain(&alice, &group, false).await;
        assert!(
            alice.host.gate().holds_refused_drain(&group),
            "premise: kept"
        );
        assert_eq!(queued(&alice.host, &group).len(), 1, "premise: unsettled");

        let key = StorageConfig::test_sqlcipher_key().expect("the test key");
        set_fanout_read_fault_for_test(&alice.db_path(), &key, true).expect("the fault is set");
        let mut rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
        let offered = relay.offers();
        let sent = send_location(&mut rx, &alice.host, CIRCLE, &group, a_fix(&alice)).await;
        assert!(matches!(sent, Err(LocationHeld::RemovalUnmade)), "sealed");
        assert_eq!(relay.offers(), offered, "a location was sent");
        assert_eq!(queued(&alice.host, &group).len(), 1, "ended unread");
        drop(rx);
        set_fanout_read_fault_for_test(&alice.db_path(), &key, false)
            .expect("the fault is cleared");

        let mut rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
        let sent = send_location(&mut rx, &alice.host, CIRCLE, &group, a_fix(&alice)).await;
        assert!(matches!(sent, Err(LocationHeld::RemovalUnmade)), "sealed");
        drop(rx);
        assert!(queued(&alice.host, &group).is_empty(), "still queued");
        assert!(!alice.host.gate().holds_refused_drain(&group));
        held_for(&alice, &relay, &group, &bob).await;
    }

    /// A removal so refused whose hold cannot be written stays queued and
    /// holds the circle's locations; once it can be written, it is ended and
    /// held.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_refused_queued_removal_whose_hold_cannot_be_written_stays_and_holds() {
        let moved = Moved::new();
        let targets = Arc::new(UnreadTargets::default());
        let beside = Beside {
            notes: targets.clone(),
            ..Beside::default()
        };
        let (alice, bob, relay, group) = a_queued_change(&moved, beside, removal).await;
        relay.on_publish(auth_required);
        targets.unkept.store(true, Ordering::Release);
        moved.pass();
        advance_and_drain(&alice, &group, true).await;
        assert!(
            alice.host.gate().holds_refused_drain(&group),
            "premise: kept"
        );
        assert_eq!(queued(&alice.host, &group).len(), 1, "ended unheld");
        let mut rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
        let offered = relay.offers();
        let sent = send_location(&mut rx, &alice.host, CIRCLE, &group, a_fix(&alice)).await;
        assert!(matches!(sent, Err(LocationHeld::RemovalUnmade)), "sealed");
        assert_eq!(relay.offers(), offered, "a location was sent");
        drop(rx);

        targets.unkept.store(false, Ordering::Release);
        let mut rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
        let sent = send_location(&mut rx, &alice.host, CIRCLE, &group, a_fix(&alice)).await;
        assert!(matches!(sent, Err(LocationHeld::RemovalUnmade)), "sealed");
        drop(rx);
        assert!(queued(&alice.host, &group).is_empty(), "still queued");
        assert!(!alice.host.gate().holds_refused_drain(&group));
        held_for(&alice, &relay, &group, &bob).await;
        relay.on_publish(|_| Verdict::Keep);
        let mut rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
        ends_with_the_users_answer(&alice, &mut rx, &group).await;
        drop(rx);
    }

    /// A refusal whose process ended before its batch was folded loses
    /// nothing: the change is still queued at the next open, and is drained,
    /// refused and ended there.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_refused_queued_removal_whose_process_ended_unfolded_is_ended_at_its_next_refusal() {
        let moved = Moved::new();
        let beside = Beside::default();
        let (alice, bob, relay, group) = a_queued_change(&moved, beside.clone(), removal).await;
        relay.on_publish(auth_required);
        moved.pass();
        advance_and_drain(&alice, &group, false).await;
        assert!(alice.host.gate().holds_refused_drain(&group), "premise");

        let alice = alice.closed().opened_beside(moved.clocks(), beside);
        route(&alice, &group, &[&relay]);
        assert!(!alice.host.gate().holds_refused_drain(&group), "premise");
        assert_eq!(queued(&alice.host, &group).len(), 1, "lost");
        let offered = relay.offers();
        moved.pass();
        advance_and_drain(&alice, &group, true).await;
        assert!(relay.offers() > offered, "not drained again");
        assert!(queued(&alice.host, &group).is_empty(), "still queued");
        held_for(&alice, &relay, &group, &bob).await;
    }

    /// A Welcome to the circle, as `invitee`'s inbox relay hands it over.
    fn welcome_for(invitee: &Party, wrap: &nostr::prelude::Event) -> TransportDelivery {
        let wire = NostrTransportEvent::from_nostr_event(wrap).expect("a signed event");
        let nostr = || TransportSource("nostr".to_owned());
        TransportDelivery {
            account_id: invitee.id(),
            group_id_hint: None,
            message: TransportMessage {
                id: MessageId::new(wrap.id.as_bytes().to_vec()),
                payload: serde_json::to_vec(&wire).expect("serializes"),
                timestamp: Timestamp(wrap.created_at.as_secs()),
                causal_deps: Vec::new(),
                source: nostr(),
                envelope: TransportEnvelope::Welcome {
                    recipient: invitee.id(),
                },
            },
            received_at: SystemWallClock.now(),
            source: TransportDeliverySource {
                transport: nostr(),
                plane: TransportDeliveryPlane::AccountInbox,
                endpoint: None,
                subscription_id: None,
                wire: None,
            },
        }
    }

    /// Alice, Bob and Carol's circle, Alice's queued removal of Bob drained
    /// and refused for authentication by every relay, left unfolded; Bob then
    /// leaves, Carol makes his leave, and Alice's next hold that may send
    /// takes it in while her store cannot delete a queued change, so the
    /// removal stays queued naming nobody listed. Alice's session keeps
    /// `beside`.
    async fn a_refused_removal_of_bob_since_gone(
        beside: Beside,
    ) -> (Party, ScriptedRelay, GroupId) {
        let (moved, carols_clocks) = (Moved::new(), Moved::new());
        let alice = Party::open_beside(moved.clocks(), beside);
        let bob = Party::open();
        let carol = Party::open_beside(carols_clocks.clocks(), Beside::default());
        let (relay, bobs, carols) = (
            ScriptedRelay::start(),
            ScriptedRelay::start(),
            ScriptedRelay::start(),
        );
        let invited = vec![
            key_package(&bob, &bobs).await,
            key_package(&carol, &carols).await,
        ];
        for (party, inbox) in [(&bob, &bobs), (&carol, &carols)] {
            alice
                .host
                .routing()
                .set_inbox(party.id(), endpoints(&[inbox]));
        }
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
        let commit = a_peer_commit(&bob, &relay, &group).await;
        for party in [&alice, &carol] {
            assert_eq!(
                takes_in(party, &group, std::slice::from_ref(&commit)).await,
                0
            );
        }
        let mut d = alice.host.drive().await.expect("a hold");
        fold_asked_again(&alice, &d);
        let made = change(&mut d, &alice.host, removal(&group, &bob))
            .await
            .unwrap_or_else(|_| panic!("the removal is asked"));
        assert_eq!(made.0, Made::Queued, "premise: queued behind Bob's commit");
        drop(d);
        relay.on_publish(auth_required);
        moved.pass();
        advance_and_drain(&alice, &group, false).await;
        assert!(
            alice.host.gate().holds_refused_drain(&group),
            "premise: kept"
        );

        relay.on_publish(|_| Verdict::Keep);
        let before = relay.published().len();
        let mut d = bob.host.drive().await.expect("a hold");
        let left = d
            .send(SendIntent::Leave {
                group_id: group.clone(),
            })
            .await;
        assert!(matches!(left, Ok(Ok(_))), "premise: Bob leaves");
        drop(d);
        assert_eq!(
            takes_in(&carol, &group, &relay.published()[before..]).await,
            0
        );
        for _ in 0..MAX_CONVERGENCE_RETICKS {
            carols_clocks.pass();
            advance_and_drain(&carol, &group, true).await;
            if relay.published().len() > before + 1 {
                break;
            }
        }
        let since = relay.published()[before..].to_vec();
        assert!(since.len() > 1, "premise: Carol made Bob's leave");
        assert_eq!(takes_in(&alice, &group, &since).await, 0);
        moved.pass();
        let (db, key) = (
            alice.db_path(),
            StorageConfig::test_sqlcipher_key().expect("the test key"),
        );
        set_engine_write_fault_for_test(&db, &key, EngineWrite::QueuedIntentDelete, true)
            .expect("the fault is set");
        let mut d = alice.host.drive().await.expect("a hold");
        for _ in 0..MAX_CONVERGENCE_RETICKS {
            let _ = d.advance(&group, std::future::pending()).await;
            if !listed(&d, &group, &bob.id()) {
                break;
            }
        }
        assert!(!listed(&d, &group, &bob.id()), "premise: Bob is gone");
        drop(d);
        set_engine_write_fault_for_test(&db, &key, EngineWrite::QueuedIntentDelete, false)
            .expect("the fault is cleared");
        assert_eq!(queued(&alice.host, &group).len(), 1, "premise: unsettled");
        (alice, relay, group)
    }

    /// A queued removal so refused whose member is gone before it is settled
    /// is ended and told as cancelled, as MDK's own refusal of it is: nobody
    /// is held, and the circle's locations are sealed.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_refused_queued_removal_whose_member_is_gone_is_ended_and_told() {
        let (alice, relay, group) = a_refused_removal_of_bob_since_gone(Beside::default()).await;
        let mut rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
        let offered = relay.offers();
        let sent = send_location(&mut rx, &alice.host, CIRCLE, &group, a_fix(&alice)).await;
        assert!(matches!(sent, Ok(Ok(_))), "held");
        assert_eq!(relay.offers(), offered + 1, "the location was not sent");
        drop(rx);
        assert!(queued(&alice.host, &group).is_empty(), "still queued");
        assert!(!alice.host.gate().holds_refused_drain(&group));
        let notes = alice.host.notes();
        assert_eq!(notes.peek(&group), [ChangeNote::QueuedChangeDropped]);
        assert_eq!(notes.removal_targets(&group), Some(Vec::new()));
        assert_eq!(notes.asked_changes(&group).map(|kept| kept.len()), Some(0));
    }

    /// Notes kept in memory that write no note while `unwritten` is set.
    #[derive(Default)]
    pub struct Unnoted {
        notes: InMemoryCommitNotes,
        pub unwritten: AtomicBool,
    }

    impl CommitNotes for Unnoted {
        fn set_removes_nobody(&self, group: &GroupId, known: bool) -> bool {
            self.notes.set_removes_nobody(group, known)
        }

        fn removes_nobody(&self, group: &GroupId) -> bool {
            self.notes.removes_nobody(group)
        }

        fn note(&self, group: &GroupId, note: ChangeNote) -> bool {
            !self.unwritten.load(Ordering::Acquire) && self.notes.note(group, note)
        }

        fn note_all(&self, groups: &[&GroupId], note: ChangeNote) -> bool {
            !self.unwritten.load(Ordering::Acquire) && self.notes.note_all(groups, note)
        }

        fn peek(&self, group: &GroupId) -> Vec<ChangeNote> {
            self.notes.peek(group)
        }

        fn notice(&self, group: &GroupId) -> ChangeNotice {
            self.notes.notice(group)
        }

        fn acknowledge(&self, group: &GroupId, notice: &ChangeNotice) -> bool {
            self.notes.acknowledge(group, notice)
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
            self.notes
                .keep_removal_targets(group, targets, set_aside_epoch, asks)
        }

        fn removal_targets(&self, group: &GroupId) -> Option<Vec<MemberId>> {
            self.notes.removal_targets(group)
        }

        fn kept_removals(&self, group: &GroupId) -> Option<Vec<KeptTarget>> {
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

    /// A removal so refused whose member is gone, and whose note cannot be
    /// written, stays queued and holds the circle's locations; once the note
    /// can be written, it is ended and told, and the circle seals.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_refused_queued_removal_whose_member_is_gone_and_note_unwritten_stays_and_holds() {
        let notes = Arc::new(Unnoted::default());
        let beside = Beside {
            notes: notes.clone(),
            ..Beside::default()
        };
        let (alice, relay, group) = a_refused_removal_of_bob_since_gone(beside).await;
        notes.unwritten.store(true, Ordering::Release);
        let mut rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
        let offered = relay.offers();
        let sent = send_location(&mut rx, &alice.host, CIRCLE, &group, a_fix(&alice)).await;
        assert!(matches!(sent, Err(LocationHeld::RemovalUnmade)), "sealed");
        assert_eq!(relay.offers(), offered, "a location was sent");
        drop(rx);
        assert_eq!(queued(&alice.host, &group).len(), 1, "ended untold");
        assert!(alice.host.gate().holds_refused_drain(&group), "forgotten");

        notes.unwritten.store(false, Ordering::Release);
        let mut rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
        let sent = send_location(&mut rx, &alice.host, CIRCLE, &group, a_fix(&alice)).await;
        assert!(matches!(sent, Ok(Ok(_))), "held");
        drop(rx);
        assert!(queued(&alice.host, &group).is_empty(), "still queued");
        assert!(!alice.host.gate().holds_refused_drain(&group));
        assert_eq!(notes.peek(&group), [ChangeNote::QueuedChangeDropped]);
    }
}
