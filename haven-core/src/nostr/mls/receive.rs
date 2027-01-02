//! Receive: what a plane hands MDK's runtime, and what Haven keeps beside it.
//!
//! Every relay event a plane takes in goes through [`ingest`]: Haven's screen
//! before authentication, then one [`TransportDelivery`] built here and
//! nowhere else, then the runtime's own `ingest_delivery` under the plane's
//! [`Receive`] hold. What the runtime hands back is folded by
//! [`ReceiveState::fold`] into what Haven owes it: the refused ids' refetch
//! (Security Rule 12), the epoch-stall detector's evidence, and the circles
//! owed an advance.
//!
//! The state lives beside the host, not in it: the host is one lock around
//! the runtime, and what a plane notes of an ingest must stay readable while
//! another plane holds that lock.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use cgka_engine::openmls_projection::{project_mls_message, OpenMlsContentKind};
use cgka_traits::app_components::{decode_nostr_routing_v1, NOSTR_ROUTING_COMPONENT_ID};
use cgka_traits::engine::{GroupEvent, GroupStateChange, GroupStateInvalidationReason, SendIntent};
use cgka_traits::error::EngineError;
use cgka_traits::group_context::GroupContextSnapshot;
use cgka_traits::ingest::{
    InboundResourceLimit, IngestOutcome, InputRejectionCategory, LocalIngestState, PeeledContent,
};
use cgka_traits::maintenance::DurableTransportFanout;
use cgka_traits::message::{MessageRecord, MessageState, StoredMessagePayload};
use cgka_traits::peeler::{InboxSealer, TransportPeeler};
use cgka_traits::storage::{
    LeaveRequestStorage, MaintenanceStorage, MessageStorage, OutboundFanoutStorage,
    OutboundIntentStorage, StorageResult,
};
use cgka_traits::transport::{TransportEnvelope, TransportMessage, TransportSource};
use cgka_traits::{
    MonotonicClock, OutboundFanout, TransportDelivery, TransportDeliveryPlane,
    TransportDeliverySource, WallClock,
};
use marmot_session::{
    AccountDeviceEffects, AccountIngestEffects, AccountResult, SessionResult,
    TransportRoutingPolicy,
};
use nostr::prelude::{Event, EventId, Kind, PublicKey};
use storage_sqlite::{TransportReconciliationItem, TransportReconciliationRoute};
use transport_nostr_peeler::{NostrTransportEvent, NOSTR_SOURCE};

use super::changes::{bring_back, fold_effects, settle_owed_holds};
use super::commit_notes::{ChangeNote, CommitNotes};
use super::epoch_stall::{BackfillDecision, EpochStallDetector, NoStallEvidence, StallEvidence};
use super::host::{NotMade, Receive, SessionHost};
use super::open::{max_rewind_commits, DEFAULT_EXPORTER_LABEL};
use super::retention::RetentionBoundPeeler;
use super::types::{
    map_mls_err, EpochId, GroupId, LocationMessageResult, MdkErrorKind, MemberId, MessageId,
    PreAuthRejection, ScreenedIngest, WelcomeAcceptance,
};
use super::welcome::WelcomePreview;
use crate::nostr::event::{KIND_GROUP_MESSAGE, KIND_LOCATION_UPDATE};
use crate::nostr::NostrError;
use crate::relay::negentropy::{forget_at, NegMemo};
use crate::relay::VerifiedEvent;

// ── The refused-redelivery ledger (Security Rule 12) ─────────────────────────

/// The most refused ids one circle owes a refetch of by id. Past it the
/// circle owes a refetch of its history range instead, so a flood grows
/// neither the ledger nor the refetch without bound.
pub const MAX_REFUSED_IDS_PER_GROUP: usize = 1024;

/// How long a refused id waits before it is asked for again after its first
/// unsuccessful sweep; each later one doubles the wait, up to
/// [`REFETCH_SPACING_CAP_SECS`].
pub const REFETCH_SPACING_BASE_SECS: i64 = 60;

/// The longest a refused id waits between two sweeps that ask for it.
///
/// An object the engine has no room for becomes one it can take only when
/// its store of what it cannot open drains: at a new epoch, which makes
/// every owed id due at once ([`RefusedRedeliveryLedger::moved`]), or as
/// MDK's own thirty-day residence retires rows. Asking a relay for the same
/// id more than once a day in between buys nothing, and anyone who knows a
/// routing tag decides how many such ids a circle owes.
pub const REFETCH_SPACING_CAP_SECS: i64 = 24 * 60 * 60;

/// The wait a refused id has earned after `attempts` unsuccessful sweeps.
#[must_use]
pub fn refetch_spacing_secs(attempts: u32) -> i64 {
    REFETCH_SPACING_BASE_SECS
        .saturating_mul(1_i64 << attempts.saturating_sub(1).min(32))
        .min(REFETCH_SPACING_CAP_SECS)
}

/// Where the ids of refused transport objects wait for their refetch.
///
/// The engine keeps nothing of a refused object and the cursor has usually
/// passed it, so the id is the object's only way back; it must survive a
/// process kill and a wake deadline. Nothing is given up on a count: an id
/// a sweep could not discharge is asked for again after a wait that doubles
/// ([`refetch_spacing_secs`]), so a relay is not asked for the same id at
/// every sweep for ever (tracker T-REFUSED-REFETCH). Implementations never
/// log an id.
pub trait RefusedRedeliveryLedger: Send + Sync {
    /// Records `ids` as owed a refetch in `group_id`. Past
    /// [`MAX_REFUSED_IDS_PER_GROUP`] owed ids, the rest are owed as a refetch
    /// of the circle's history up to `now_secs` instead: the range is not
    /// ended by a walk that began before this, nor by one in which the
    /// engine took nothing of an event it was handed
    /// ([`Self::settle_owed_range`]). Answers whether every one of them is
    /// on record now: a caller that holds the event's only other copy keeps
    /// it when this says no.
    fn record(&self, group_id: &GroupId, ids: &[EventId], now_secs: i64) -> bool;
    /// Owes a refetch of `group_id`'s history up to `now_secs`, as an
    /// overflow of [`Self::record`] does: the range is opened, or widened and
    /// its generation bumped, so a pass that read it before ends nothing. What
    /// the epoch-stall detector's arm asks for (T-EPOCH-STALL). Answers
    /// whether the write landed.
    fn owe_range(&self, group_id: &GroupId, now_secs: i64) -> bool;
    /// Up to `limit` owed ids whose wait is over at `now_secs`, from the
    /// front of the queue: an id joins at the back when it is recorded and
    /// goes to the back each time it is asked for, so one that has had its
    /// turn is ahead of every id recorded after — an order nobody who mints
    /// ids can put theirs first in. A clock that reads earlier than an id
    /// was last tried at has been stepped back, and that id is due.
    fn owed(&self, group_id: &GroupId, limit: usize, now_secs: i64) -> Vec<EventId>;
    /// Marks `ids` asked for at `now_secs` and still owed: each waits twice
    /// as long as it last did. `wholesale` says the engine had no room for
    /// anything the request brought back: the circle's other ids that have
    /// already been asked for since they last became due at once then wait
    /// at least as long as the soonest of these. One not yet asked for keeps
    /// its turn — it may be the one the engine can open.
    fn tried(&self, group_id: &GroupId, ids: &[EventId], now_secs: i64, wholesale: bool);
    /// Every id `group_id` owes a refetch of, whether its wait is over or not.
    fn owed_ids(&self, group_id: &GroupId) -> HashSet<EventId>;
    /// Discharges `ids`: delivered, or proven gone from every relay asked.
    fn resolve(&self, group_id: &GroupId, ids: &[EventId]);
    /// `group_id` has reached a new epoch: what the engine could not open or
    /// had no room for it may take now, so every owed id and the owed range
    /// are due at once. Nothing ends here: what was refused for want of room
    /// is as a rule an event from an epoch the device has not reached, and
    /// how far ahead it lies is not known.
    fn moved(&self, group_id: &GroupId);
    /// The history range `group_id` owes a refetch of, if any.
    fn owed_range(&self, group_id: &GroupId) -> Option<OwedRange>;
    /// A pass is about to ask for the owed range at `now_secs`: unless it
    /// carries the walk further down, the next waits twice as long as this
    /// one did. A walk that is not under way begins here, at the ceiling.
    fn range_tried(&self, group_id: &GroupId, now_secs: i64);
    /// Records how far the pass that read `read` got, and only if the walk
    /// still stands where that pass found it.
    ///
    /// [`RangePass::Halted`] below where it began carries the walk down, and
    /// the rest is due at once; one that got no further has earned its wait.
    /// [`RangePass::Whole`] ends the range only when nothing in the whole
    /// walk is still owed — no pass of it left an event with the engine
    /// holding nothing of it, and no refusal was recorded since it began.
    /// Otherwise the next pass begins a new walk at the ceiling, after the
    /// wait this one earned. The ceiling is never lowered: `created_at` is
    /// the sender's to choose. A pass that halted on a full page dated
    /// entirely in one second is recorded below that second, owing: events
    /// beyond a relay's page limit that share one second are unreachable by
    /// NIP-01 paging, and everything below them stays reachable.
    fn settle_owed_range(&self, group_id: &GroupId, read: OwedRange, pass: RangePass);
}

/// How far one pass over a circle's owed range got. `owing`: the engine
/// holds nothing of an event the pass brought back — it had no room for it,
/// erred on it with no record of its own, or was never asked.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum RangePass {
    /// It stopped with history below `at_secs` still to ask for.
    Halted { at_secs: i64, owing: bool },
    /// Every relay answered down to the circle's start.
    Whole { owing: bool },
}

/// The history range one circle owes a refetch of, as a pass reads it. No
/// `Debug`: three of its fields are absolute instants (Security Rule 15).
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct OwedRange {
    /// The range's ceiling, unix seconds; its floor is the circle's start.
    pub until_secs: i64,
    /// Where the walk under way has got down to — what the next pass asks
    /// down from; the ceiling when none is under way.
    pub walk_secs: i64,
    /// Bumped by every refusal that widens the range, so a pass ends only
    /// the range it read.
    pub generation: i64,
    /// When a pass last asked for it, unix seconds; zero if none has.
    pub tried_secs: i64,
    /// When it may be asked for again.
    pub due_secs: i64,
}

impl OwedRange {
    /// Whether a pass may ask for the range at `now_secs`: its wait is over,
    /// or the clock reads earlier than its last pass and so was stepped back.
    #[must_use]
    pub const fn is_due(&self, now_secs: i64) -> bool {
        self.due_secs <= now_secs || now_secs < self.tried_secs
    }
}

/// The ledger a bare session keeps until a store is installed: in memory.
#[derive(Default)]
struct InMemoryRefusedLedger(Mutex<InMemoryRefused>);

#[derive(Default)]
struct InMemoryRefused {
    ids: HashMap<GroupId, HashMap<EventId, OwedId>>,
    ranges: HashMap<GroupId, InMemoryRange>,
    /// Outlives a settled range, so a range owed again after one is cleared
    /// never reuses a generation a pass still holds.
    generations: HashMap<GroupId, i64>,
    recorded: u64,
}

impl InMemoryRefused {
    /// Opens `group_id`'s owed range, or widens it to `now_secs` and bumps
    /// its generation.
    fn owe_range(&mut self, group_id: &GroupId, now_secs: i64) {
        let generation = self.generations.entry(group_id.clone()).or_default();
        *generation += 1;
        let generation = *generation;
        let kept = self
            .ranges
            .entry(group_id.clone())
            .or_insert(InMemoryRange {
                range: OwedRange {
                    until_secs: now_secs,
                    walk_secs: now_secs,
                    generation,
                    tried_secs: 0,
                    due_secs: 0,
                },
                walking: false,
                attempts: 0,
                unsettled: true,
            });
        kept.range.until_secs = kept.range.until_secs.max(now_secs);
        kept.range.generation = generation;
        kept.unsettled = true;
        if !kept.walking {
            kept.range.walk_secs = kept.range.until_secs;
        }
    }
}

impl InMemoryRefusedLedger {
    fn held(&self) -> MutexGuard<'_, InMemoryRefused> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// One owed range, as the in-memory ledger keeps it.
#[derive(Clone, Copy)]
struct InMemoryRange {
    range: OwedRange,
    /// Whether a walk is under way: `range.walk_secs` is then where it has
    /// got to, and the ceiling otherwise.
    walking: bool,
    /// Passes since it was last due at once that did not carry a walk down.
    attempts: u32,
    /// Something of the walk under way is still owed.
    unsettled: bool,
}

/// One refused id, as the in-memory ledger keeps it.
#[derive(Default, Clone, Copy)]
struct OwedId {
    tried: i64,
    attempts: u32,
    due: i64,
    /// Its place in the queue ids are asked for from: the back when it is
    /// recorded, and the back again each time it is asked for.
    seq: u64,
}

impl RefusedRedeliveryLedger for InMemoryRefusedLedger {
    fn record(&self, group_id: &GroupId, ids: &[EventId], now_secs: i64) -> bool {
        let mut held = self.held();
        let mut seq = held.recorded;
        let owed = held.ids.entry(group_id.clone()).or_default();
        let mut overflowed = false;
        for id in ids {
            if owed.contains_key(id) {
                continue;
            }
            if owed.len() < MAX_REFUSED_IDS_PER_GROUP {
                seq += 1;
                owed.insert(
                    *id,
                    OwedId {
                        seq,
                        ..OwedId::default()
                    },
                );
            } else {
                overflowed = true;
            }
        }
        held.recorded = seq;
        if overflowed {
            InMemoryRefused::owe_range(&mut held, group_id, now_secs);
        }
        drop(held);
        true
    }

    fn owe_range(&self, group_id: &GroupId, now_secs: i64) -> bool {
        InMemoryRefused::owe_range(&mut self.held(), group_id, now_secs);
        true
    }

    fn owed(&self, group_id: &GroupId, limit: usize, now_secs: i64) -> Vec<EventId> {
        let mut owed: Vec<_> = self
            .held()
            .ids
            .get(group_id)
            .map(|ids| {
                ids.iter()
                    .filter(|(_, owed)| owed.due <= now_secs || now_secs < owed.tried)
                    .map(|(id, owed)| (owed.seq, *id))
                    .collect()
            })
            .unwrap_or_default();
        owed.sort_unstable();
        owed.into_iter().take(limit).map(|(_, id)| id).collect()
    }

    fn tried(&self, group_id: &GroupId, ids: &[EventId], now_secs: i64, wholesale: bool) {
        let mut held = self.held();
        let mut seq = held.recorded;
        if let Some(owed) = held.ids.get_mut(group_id) {
            let mut soonest = None;
            for id in ids {
                if let Some(owed) = owed.get_mut(id) {
                    seq += 1;
                    owed.seq = seq;
                    owed.tried = now_secs;
                    owed.attempts = owed.attempts.saturating_add(1);
                    owed.due = now_secs.saturating_add(refetch_spacing_secs(owed.attempts));
                    soonest = Some(soonest.map_or(owed.due, |due: i64| due.min(owed.due)));
                }
            }
            if let Some(soonest) = soonest.filter(|_| wholesale) {
                for owed in owed.values_mut().filter(|owed| owed.due > 0) {
                    owed.due = owed.due.max(soonest);
                }
            }
        }
        held.recorded = seq;
    }

    fn moved(&self, group_id: &GroupId) {
        let mut held = self.held();
        if let Some(owed) = held.ids.get_mut(group_id) {
            for owed in owed.values_mut() {
                owed.due = 0;
            }
        }
        if let Some(kept) = held.ranges.get_mut(group_id) {
            kept.range.due_secs = 0;
            kept.attempts = 0;
        }
    }

    fn resolve(&self, group_id: &GroupId, ids: &[EventId]) {
        let mut held = self.held();
        if let Some(owed) = held.ids.get_mut(group_id) {
            for id in ids {
                owed.remove(id);
            }
            if owed.is_empty() {
                held.ids.remove(group_id);
            }
        }
    }

    fn owed_ids(&self, group_id: &GroupId) -> HashSet<EventId> {
        self.held()
            .ids
            .get(group_id)
            .map(|ids| ids.keys().copied().collect())
            .unwrap_or_default()
    }

    fn owed_range(&self, group_id: &GroupId) -> Option<OwedRange> {
        self.held().ranges.get(group_id).map(|kept| kept.range)
    }

    fn range_tried(&self, group_id: &GroupId, now_secs: i64) {
        if let Some(kept) = self.held().ranges.get_mut(group_id) {
            kept.attempts = kept.attempts.saturating_add(1);
            kept.range.tried_secs = now_secs;
            kept.range.due_secs = now_secs.saturating_add(refetch_spacing_secs(kept.attempts));
            if !kept.walking {
                kept.walking = true;
                kept.unsettled = false;
            }
        }
    }

    fn settle_owed_range(&self, group_id: &GroupId, read: OwedRange, pass: RangePass) {
        let mut held = self.held();
        let Some(kept) = held
            .ranges
            .get_mut(group_id)
            .filter(|kept| kept.walking && kept.range.walk_secs == read.walk_secs)
        else {
            return;
        };
        match pass {
            RangePass::Halted { at_secs, owing } => {
                kept.unsettled |= owing;
                if at_secs < kept.range.walk_secs {
                    kept.range.walk_secs = at_secs;
                    kept.range.due_secs = 0;
                    kept.attempts = kept.attempts.saturating_sub(1);
                }
            }
            RangePass::Whole { owing }
                if owing || kept.unsettled || kept.range.generation != read.generation =>
            {
                kept.walking = false;
                kept.range.walk_secs = kept.range.until_secs;
            }
            RangePass::Whole { .. } => {
                held.ranges.remove(group_id);
            }
        }
    }
}

// ── Advances ─────────────────────────────────────────────────────────────────

/// The advances a receive plane may take to give every deferred-peel row a try.
///
/// MDK's per-group deferred-peel row cap over the rows one advance retries
/// (`MAX_DEFERRED_ROWS_PER_SWEEP` = 64, `cgka-engine/src/message_processor/mod.rs:272`,
/// crate-private and so restated here; re-read at every MDK bump), plus the
/// advance that finds the store settled (tracker T-FOREGROUND-PEEL).
pub const DEFERRED_PEEL_DRAIN_ADVANCES: usize =
    cgka_engine::message_processor::MAX_PEEL_DEFERRED_ROWS_PER_GROUP.div_ceil(64) + 1;

/// Budget, on the monotonic clock, for a receive plane's deferred-peel drain
/// after its first advance.
///
/// Rows it leaves untried are the next pass's: MDK reports them
/// due now, so the planes' own scheduler re-ticks the group.
pub const DEFERRED_PEEL_DRAIN_BUDGET: std::time::Duration = std::time::Duration::from_secs(1);

/// The groups a runtime batch leaves owing an advance: the runtime's own
/// pending set, plus every group whose epoch the batch moved — an epoch
/// change is exactly what can make a deferred-peel row peelable.
#[must_use]
pub fn groups_owing_advance(effects: &AccountDeviceEffects) -> Vec<GroupId> {
    let mut groups = effects.pending_convergence.clone();
    for event in &effects.events {
        if let GroupEvent::EpochChanged { group_id, .. } = event {
            if !groups.contains(group_id) {
                groups.push(group_id.clone());
            }
        }
    }
    groups
}

/// The groups an ingest leaves owing a receive plane's advance.
///
/// [`groups_owing_advance`] plus the group a `Buffered` or `TransportDeferred`
/// outcome names, whose pending convergence the runtime reports as a cutoff
/// rather than in the effects.
#[must_use]
pub fn groups_owing_service(ingest: &AccountIngestEffects) -> Vec<GroupId> {
    let mut groups = groups_owing_advance(&ingest.effects);
    if let IngestOutcome::Buffered { group_id, .. }
    | IngestOutcome::TransportDeferred { group_id, .. } = &ingest.outcome
    {
        if !groups.contains(group_id) {
            groups.push(group_id.clone());
        }
    }
    groups
}

/// Whether the runtime still owes `group` work an advance does.
///
/// Read after a drain consumed the edge that named it: input still to
/// resolve, or a deferred peel due to be retried NOW. A row that has had its
/// try at the current epoch answers only its remaining residence — up to 30
/// days — and is owed nothing until a new epoch re-arms it: one
/// undecryptable envelope anyone with the public tag can publish must not
/// make every claim point re-advance the circle for a month. A runtime that
/// cannot say reads as yes. A circle left, or held for a removal it owes
/// unsent, is owed nothing: no advance is made for it ([`never_advanced`]).
pub fn still_owes_advance(rx: &mut Receive<'_>, group: &GroupId) -> bool {
    !never_advanced(rx, group)
        && (!matches!(rx.has_pending_convergence_inputs(group), Ok(false))
            || matches!(
                rx.local(Some(group), |rt| rt.deferred_peel_cutoff_delay_ms(group)),
                Ok(Some(0)) | Err(_)
            ))
}

/// Whether the host refuses every advance of `group`: the user left it
/// ([`NotMade::Left`]), or it owes a removal unsent
/// ([`NotMade::RemovalUnsent`]), as it does when the store cannot say.
fn never_advanced(rx: &Receive<'_>, group: &GroupId) -> bool {
    rx.left(group) || rx.unsent_removal(group).map_or(true, |owed| owed.is_some())
}

/// Whether `group` is being left — MDK holds its leave request or a queued
/// leave — with no route of its own on its routing id. An advance would then
/// make the leave's proposal with nowhere to send it, and MDK proposes once
/// per epoch (cgka-engine `message_processor/send.rs` 1697-1729); a leave's
/// own calls lay the circle's route first. Reads that cannot say count as
/// leaving and unrouted.
pub(super) fn leave_unrouted(rx: &Receive<'_>, host: &SessionHost, group: &GroupId) -> bool {
    let leaving = rx.leave_in_progress(group).unwrap_or(true)
        || host
            .store()
            .list_queued_outbound_intents(group)
            .map_or(true, |queued| {
                queued.iter().any(|queued| {
                    matches!(
                        queued.intent,
                        SendIntent::Leave { .. } | SendIntent::StepDownAndLeave { .. }
                    )
                })
            });
    if !leaving {
        return false;
    }
    let Some(routing) = rx
        .app_component(group, NOSTR_ROUTING_COMPONENT_ID)
        .ok()
        .flatten()
        .and_then(|raw| decode_nostr_routing_v1(&raw).ok())
    else {
        return true;
    };
    !host
        .routing()
        .group_subscriptions()
        .iter()
        .any(|held| held.transport_group_id == routing.nostr_group_id && held.group_id == *group)
}

/// Rows remain untried under the current peel context and no convergence
/// pass is collecting, so another advance makes progress now. The pass
/// query can open a pass, so it is asked only when rows are untried.
fn peel_drain_due(rx: &mut Receive<'_>, group: &GroupId) -> bool {
    rx.local(Some(group), |rt| {
        matches!(rt.deferred_peel_cutoff_delay_ms(group), Ok(Some(0)))
            && !matches!(
                rt.prepare_convergence_cutoff_delay_ms(group),
                Ok(Some(ms)) if ms > 0
            )
    })
}

/// How long a receive plane waits before re-advancing `group`.
///
/// `Some` when the runtime owes it a deadline within
/// [`RECEIVE_RETICK_HORIZON`](crate::relay::retick::RECEIVE_RETICK_HORIZON);
/// `None`: nothing is owed that soon.
///
/// MDK's own scheduler (`marmot-app` `client/sync.rs`
/// `convergence_schedule_state`) reads the same three deadlines, with one
/// difference: while a convergence pass is collecting, this waits for the
/// pass to close rather than for a deferred peel that reads as due. An
/// advance returns at the collecting pass before it retries any deferred
/// peel, so that wake would do nothing. A `SelfRemove` auto-commit's
/// deadline counts only for an otherwise idle group, as there, and only when
/// `commits`: the plane's hold may stage it (a
/// [`DriveMode::Full`](crate::relay::fanout::DriveMode::Full) hold of a
/// circle no other change sets aside); any other plane would wake for a
/// commit it will not stage.
///
/// `prepare_convergence_cutoff_delay_ms` is a command, not a read: it may
/// open or rebase the group's convergence pass, exactly as MDK's own host
/// scheduler uses it. A circle left, or held for a removal unsent, is woken
/// for nothing ([`never_advanced`]).
pub fn receive_retick_after(
    rx: &mut Receive<'_>,
    group: &GroupId,
    commits: bool,
) -> Option<std::time::Duration> {
    if never_advanced(rx, group) {
        return None;
    }
    let after = rx.local(Some(group), |rt| {
        let pass_closes = rt.prepare_convergence_cutoff_delay_ms(group).ok().flatten();
        pass_closes.or_else(|| {
            let eviction = if commits {
                rt.scheduled_self_remove_auto_commit_delay_ms(group)
            } else {
                Ok(None)
            };
            [rt.deferred_peel_cutoff_delay_ms(group), eviction]
                .into_iter()
                .filter_map(|delay| delay.ok().flatten())
                .min()
        })
    });
    after
        .map(std::time::Duration::from_millis)
        .filter(|after| *after <= crate::relay::retick::RECEIVE_RETICK_HORIZON)
}

/// The group a runtime event is about. Exhaustive: a variant a later MDK
/// adds is a compile error here.
#[must_use]
pub const fn event_group_id(event: &GroupEvent) -> &GroupId {
    match event {
        GroupEvent::LocalGroupCopyTerminated { group_id, .. }
        | GroupEvent::LocalGroupCopyRestored { group_id }
        | GroupEvent::QueuedIntentRefused { group_id, .. }
        | GroupEvent::GroupChangeNotDelivered { group_id, .. }
        | GroupEvent::GroupMemberLeavesRemoved { group_id, .. }
        | GroupEvent::GroupCreated { group_id }
        | GroupEvent::GroupJoined { group_id, .. }
        | GroupEvent::TransportObjectResourceRefused { group_id, .. }
        | GroupEvent::MessageReceived { group_id, .. }
        | GroupEvent::AppMessageInvalidated { group_id, .. }
        | GroupEvent::GroupStateChanged { group_id, .. }
        | GroupEvent::GroupHydrationQuarantined { group_id, .. }
        | GroupEvent::EpochChanged { group_id, .. }
        | GroupEvent::CommitRolledBack { group_id, .. }
        | GroupEvent::GroupStateInvalidated { group_id, .. }
        | GroupEvent::GroupStateRevalidated { group_id, .. }
        | GroupEvent::GroupUnrecoverable { group_id }
        | GroupEvent::PendingCommitRecovered { group_id, .. }
        | GroupEvent::GroupHydrationRecovered { group_id, .. } => group_id,
    }
}

// ── The screen, and the one delivery ────────────────────────────────────────

/// The engine's transport message for a signed Nostr event: its kind, its
/// routing tag and its self-reported id checked against its own hash. Reads
/// no key, no clock and no storage.
///
/// # Errors
///
/// When the envelope does not parse; fixed text only.
pub fn event_to_transport_message(event: &Event) -> Result<TransportMessage, NostrError> {
    NostrTransportEvent::from_nostr_event(event)
        .and_then(|wire| wire.to_transport_message())
        .map_err(|_| NostrError::MdkError("peeler"))
}

/// Runs Haven's pre-authentication screen over `event` and, if it passes,
/// converts it to the transport message the engine ingests.
///
/// The single implementation of the screen, so the production entry point
/// and every test of it cannot drift: a screen re-implemented beside its
/// caller asserts the copy, not the policy.
///
/// # Errors
///
/// [`PreAuthRejection::Malformed`]: anything but a parseable kind 445.
pub fn screen_before_auth(event: &Event) -> Result<TransportMessage, PreAuthRejection> {
    // ── The pure pre-engine parse, and why its failure is a pre-auth
    //    rejection rather than an un-applied message.
    //
    // The parse reads ONLY already-materialized envelope fields: the kind,
    // the `h`/`p` routing tag, and the self-reported id against the event's
    // own hash. It touches no key material, never looks at the base64
    // `content`, reaches no storage, reads no clock and never calls the
    // engine. Every failure it can return therefore says how the event was
    // SIGNED — a missing, duplicated, valueless or wrong-width routing tag,
    // or an unsupported kind — decided before anything authenticated
    // anything. So it is classified `Malformed`, i.e. terminal, no routing,
    // no persistence, no convergence drain, no cursor advance — and NO
    // HOLD-BACK.
    //
    // # The trade-off this makes, deliberately
    //
    // A circle's `#h` is its PUBLIC `nostr_group_id`, and a conformant relay
    // delivers an event carrying TWO `h` tags to a `#h` subscription for
    // either of them — so any relay observer can mint an unparseable event
    // at a timestamp of its choosing. Read as "un-applied", it would pin the
    // victim's cursor there, for free, indefinitely, in unlimited supply.
    //
    // What is LOST: if a genuine peer ever emits an unparseable commit, this
    // steps over it instead of stalling until someone notices. That cost is
    // accepted because holding never recovers such an event either — the
    // parse is deterministic over the delivered bytes, so re-requesting it
    // forever fails identically forever, while the window it re-opens only
    // widens until saturation freezes the cursor for good (Rule 12). Under
    // BOTH rules the engine never sees the event; only the collateral
    // differs.
    //
    // # The boundary, which must not move
    //
    // Scoped deliberately to THIS parse. The ingest the callers run still
    // propagates its own errors, so an engine-side or decryption-side
    // failure — anything that has already touched key material — keeps
    // holding the cursor. Widening this arm to cover those would hand an
    // attacker a SKIP primitive over authenticated-path failures.
    //
    // # Only group traffic reaches the engine here
    //
    // The engine joins any Welcome it is handed (kind 1059 is a Welcome
    // envelope). A Welcome enters only through [`accept_welcome`], after the
    // user accepted it; anything but a kind 445 is refused here.
    if event.kind != Kind::Custom(KIND_GROUP_MESSAGE) {
        return Err(PreAuthRejection::Malformed);
    }
    event_to_transport_message(event).map_err(|_| PreAuthRejection::Malformed)
}

/// The one delivery Haven hands the runtime for `message`.
///
/// No endpoint and no group hint: with either absent, the runtime cannot
/// match an echo of this device's own commit, so an echo confirms nothing —
/// a commit is confirmed on a relay's `OK` only (Security Rule 13.2) — and
/// no relay URL reaches the runtime's audit context (Rule 15; tracker
/// T-ECHO-CONFIRM).
fn delivery(
    account: MemberId,
    message: TransportMessage,
    plane: TransportDeliveryPlane,
    wall: &dyn WallClock,
) -> TransportDelivery {
    TransportDelivery {
        account_id: account,
        group_id_hint: None,
        message,
        received_at: wall.now(),
        source: TransportDeliverySource {
            transport: TransportSource(NOSTR_SOURCE.to_owned()),
            plane,
            endpoint: None,
            subscription_id: None,
            wire: None,
        },
    }
}

impl SessionHost {
    /// The circle and epoch of the proposal this device sent as `id`, if it
    /// is one.
    pub(crate) fn sent_proposal(&self, id: &MessageId) -> Option<(GroupId, EpochId)> {
        let record = self.store().get_message(id).ok()?;
        (record.state == MessageState::Sent)
            .then(|| proposal_of(record))
            .flatten()
    }

    /// The circle and epoch of the proposal stored as `id`, whatever
    /// convergence has made of it since; `None` for any other message.
    pub(super) fn stored_proposal(
        &self,
        id: &MessageId,
    ) -> StorageResult<Option<(GroupId, EpochId)>> {
        self.store().get_message(id).map(proposal_of)
    }
}

fn proposal_of(record: MessageRecord) -> Option<(GroupId, EpochId)> {
    let payload = StoredMessagePayload::decode(&record.payload).ok()?;
    let wire = payload.as_openmls_wire()?;
    matches!(
        project_mls_message(&wire.payload),
        Ok(projection) if matches!(projection.kind, OpenMlsContentKind::Proposal)
    )
    .then_some((record.group_id, record.epoch))
}

/// The circle the routing sends `message`'s transport group to, if any.
fn routed_circle(host: &SessionHost, message: &TransportMessage) -> Option<GroupId> {
    let TransportEnvelope::GroupMessage { transport_group_id } = &message.envelope else {
        return None;
    };
    host.routing()
        .group_subscriptions()
        .into_iter()
        .find(|route| &route.transport_group_id == transport_group_id)
        .map(|route| route.group_id)
}

/// The 32-byte routing id a kind-445 message names.
fn transport_route(message: &TransportMessage) -> Option<[u8; 32]> {
    match &message.envelope {
        TransportEnvelope::GroupMessage { transport_group_id } => {
            transport_group_id.as_slice().try_into().ok()
        }
        TransportEnvelope::Welcome { .. } => None,
    }
}

/// Screens one event a verified client handed on and, if it passes, hands it
/// to the runtime in `rx`.
///
/// What it answered is noted ([`ReceiveState::fold`]). `observe`: the hold
/// is a full drive's, whose ingests feed the epoch-stall detector — a plane
/// that only finishes opens no history walk.
///
/// # Errors
///
/// The runtime's, typed to a fixed code: an ingest that erred holds the
/// plane's cursor.
pub async fn ingest(
    rx: &mut Receive<'_>,
    host: &SessionHost,
    state: &ReceiveState,
    event: &VerifiedEvent,
    plane: TransportDeliveryPlane,
    observe: bool,
) -> Result<ScreenedIngest, NostrError> {
    let message = match screen_before_auth(event) {
        Ok(message) => message,
        Err(rejection) => return Ok(ScreenedIngest::RejectedBeforeAuth(rejection)),
    };
    let circle = routed_circle(host, &message);
    let route = transport_route(&message);
    let id = message.id.clone();
    let delivery = delivery(rx.self_id(), message, plane, state.wall.as_ref());
    let result = rx.ingest_delivery(&delivery, circle.as_ref()).await;
    let took_in = took_in(host, &id, &result);
    if took_in {
        state.note_taken_in(&id);
    }
    // Every answer the engine keeps a trace of is judged for the NIP-77 pass
    // — a duplicate too, or every pass would fetch again an event taken in
    // before this inventory existed, and an error the engine recorded the
    // event before, whose refetch could only be a duplicate — but one for a
    // group it does not know: a relay minting events under made-up routing
    // ids grows no inventory and no memory.
    let known = result.as_ref().map_or_else(
        |_| circle.is_some(),
        |ingested| {
            !matches!(
                ingested.outcome,
                IngestOutcome::Ignored {
                    category: InputRejectionCategory::UnknownGroup
                }
            )
        },
    );
    if took_in && known {
        if let Some(route) = route {
            state.judge_taken_in(route, event);
            record_reconciliation_item(host, route, event);
        }
    }
    let ingested = result.map_err(map_mls_err)?;
    if observe {
        state.observe_stall(rx, event.created_at.as_secs(), &id, &ingested);
    }
    state.fold(rx, host, &ingested.effects);
    Ok(ScreenedIngest::Ingested(Box::new(ingested)))
}

/// Whether the runtime answered `id`'s ingest with anything but a want of
/// room: an error counts only when the engine recorded the event first.
fn took_in<E>(
    host: &SessionHost,
    id: &MessageId,
    result: &Result<AccountIngestEffects, E>,
) -> bool {
    result.as_ref().map_or_else(
        |_| host.store().has_processed_transport_id(id).unwrap_or(false),
        |ingested| match ingested.outcome {
            IngestOutcome::ResourceRefused { .. } => false,
            IngestOutcome::Ignored { .. } => true,
            _ => !ingested.left_object_unpersisted,
        },
    )
}

/// The engine's answer for an event an earlier version kept.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum KeptAnswer {
    /// It judged the event, holds it, or has its own record of it: Haven's
    /// copy is no longer needed.
    Ends,
    /// It had no room for the event and holds nothing of it.
    NoRoom,
    /// It erred, with no record of the event.
    Erred,
}

/// Hands the engine `event`, which an earlier version kept for `group`, as
/// a plane that only finishes hands on one a relay served ([`ingest`]), and
/// returns its answer with what the ingest handed back, folded.
///
/// One the engine had no room for is owed a refetch by id, as any refused
/// event is, and its copy stays: a relay may no longer serve it (Security
/// Rule 12). Upgrade-only (`T-UPGRADE-ONLY`).
pub async fn ingest_kept(
    rx: &mut Receive<'_>,
    host: &SessionHost,
    state: &ReceiveState,
    group: &GroupId,
    event: Event,
) -> (KeptAnswer, Vec<GroupEvent>) {
    let event = VerifiedEvent::from_local(event);
    let screened = ingest(
        rx,
        host,
        state,
        &event,
        TransportDeliveryPlane::Group,
        false,
    )
    .await;
    let ingested = match screened {
        // The screen reads the bytes alone: no later asking changes it.
        Ok(ScreenedIngest::RejectedBeforeAuth(_)) => return (KeptAnswer::Ends, Vec::new()),
        Ok(ScreenedIngest::Ingested(ingested)) => Ok(*ingested),
        Err(error) => Err(error),
    };
    let id = MessageId::new(event.id.as_bytes().to_vec());
    let ends = took_in(host, &id, &ingested);
    let Ok(ingested) = ingested else {
        let answer = if ends {
            KeptAnswer::Ends
        } else {
            KeptAnswer::Erred
        };
        return (answer, Vec::new());
    };
    fold_effects(rx, host, &ingested.effects);
    state.owe_advance(&groups_owing_service(&ingested));
    let answer = if ends {
        KeptAnswer::Ends
    } else {
        state.owe_refetch(group, event.id);
        KeptAnswer::NoRoom
    };
    (answer, ingested.effects.events)
}

/// Records `event`, taken in for the circle routed at `route`, where the
/// NIP-77 pass reads what this device holds of that routing, unless it
/// expires: no lasting local trace of a location is kept. MDK's app writes
/// the same row at the same point (`marmot-app/src/client/sync.rs`,
/// `InventoryWrite::Immediate`); its held-only variant reads a seen index
/// only that app writes. Nothing recorded here is ever sent. Written under
/// the hold (the store is the runtime's own connection); a failed write
/// costs one id the pass may ask for again.
fn record_reconciliation_item(host: &SessionHost, route: [u8; 32], event: &Event) {
    if event.tags.expiration().is_some() {
        return;
    }
    let route = TransportReconciliationRoute::Group(route);
    let item = TransportReconciliationItem {
        event_id: event.id.to_bytes(),
        created_at: event.created_at.as_secs(),
    };
    let _ = host
        .store()
        .app_storage()
        .record_reconciliation_items(std::iter::once((&route, &item)));
}

/// The ids MDK's inventory holds of `route`'s window ending at `until`;
/// `None` when the store cannot say. A read beside the lock: the store
/// serialises it on the runtime's own connection.
#[must_use]
pub fn reconciliation_inventory(
    host: &SessionHost,
    route: &[u8; 32],
    until: u64,
) -> Option<HashSet<EventId>> {
    let inventory = host
        .store()
        .app_storage()
        .transport_reconciliation_inventory(&TransportReconciliationRoute::Group(*route), until)
        .ok()?;
    Some(
        inventory
            .items
            .into_iter()
            .map(|item| EventId::from_byte_array(item.event_id))
            .collect(),
    )
}

// ── Ordering a stored batch (T-COMMIT-BEFORE-PROPOSAL) ───────────────────────

/// What one stored `kind:445` is at its circle's current epoch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IngestClass {
    /// A proposal at the circle's current epoch.
    Proposal,
    /// A commit at the circle's current epoch.
    Commit,
    /// Anything else, or what could not be read.
    Other,
}

/// An event whose content is exactly this makes the classification panic,
/// so a test can prove the ordering fails open.
#[cfg(any(test, feature = "test-utils"))]
pub const ORDER_PANIC_FOR_TEST: &str = "haven-test-order-panic";

/// `events`, one circle's stored `kind:445`s, in the order the engine is to
/// take them in, each with its [`IngestClass`].
///
/// Ascending `(created_at, id)`,
/// then every proposal at the circle's current epoch moved, keeping its
/// order, ahead of the rest. MDK drops for good a commit it takes in before
/// the proposal it commits (`docs/MDK_UPSTREAM_TRACKER.md`
/// T-COMMIT-BEFORE-PROPOSAL), and a current-epoch proposal depends on
/// nothing else in the batch.
///
/// Read in the hold that takes them in, so the epoch they are classified at
/// is the one they meet. Fails open: when the circle's exporter cannot be
/// read or the classification panics, `events` come back as given, every one
/// [`IngestClass::Other`]; one that does not peel or parse is `Other` in its
/// sorted place. Nothing is dropped and nothing is logged.
pub fn order_for_ingest(
    rx: &mut Receive<'_>,
    state: &ReceiveState,
    group: &GroupId,
    events: Vec<Event>,
) -> Vec<(IngestClass, Event)> {
    match classify(rx, state, group, &events) {
        Some(classes) => ordered(classes, events),
        None => events
            .into_iter()
            .map(|event| (IngestClass::Other, event))
            .collect(),
    }
}

/// `events` with their `classes`, sorted as [`order_for_ingest`] says.
fn ordered(classes: Vec<IngestClass>, events: Vec<Event>) -> Vec<(IngestClass, Event)> {
    let mut ordered: Vec<(IngestClass, Event)> = classes.into_iter().zip(events).collect();
    ordered.sort_by_key(|(_, event)| (event.created_at, event.id));
    ordered.sort_by_key(|(class, _)| *class != IngestClass::Proposal);
    ordered
}

/// The class of each of `events` at `group`'s current epoch, or `None` when
/// the exporter cannot be read or a peel or parse panics.
///
/// The exporter is copied once, into the snapshot's own zeroizing buffer;
/// both copies are dropped, and so zeroized, before this returns (Rule 7),
/// so before the first ingest of what it ordered. The label is the fixed one
/// (Rule 11).
fn classify(
    rx: &mut Receive<'_>,
    state: &ReceiveState,
    group: &GroupId,
    events: &[Event],
) -> Option<Vec<IngestClass>> {
    let (epoch, secret) = rx
        .local(Some(group), |rt| {
            rt.exporter_secret_with_epoch(group, DEFAULT_EXPORTER_LABEL, 32)
        })
        .ok()?;
    let ctx = GroupContextSnapshot::new(
        epoch,
        HashMap::from([(
            DEFAULT_EXPORTER_LABEL.to_owned(),
            secret.as_slice().to_vec(),
        )]),
        None,
    );
    drop(secret);
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        events
            .iter()
            .map(|event| class_at(&state.peeler, event, epoch, &ctx))
            .collect()
    }))
    .ok()
}

/// What `event` is at `epoch`: only its kind and source epoch are read off
/// the peeled MLS message, which is dropped at once.
fn class_at(
    peeler: &RetentionBoundPeeler,
    event: &Event,
    epoch: EpochId,
    ctx: &GroupContextSnapshot,
) -> IngestClass {
    #[cfg(any(test, feature = "test-utils"))]
    #[allow(clippy::manual_assert)]
    if event.content == ORDER_PANIC_FOR_TEST {
        panic!("injected classification panic (test seam)");
    }
    let Ok(message) = event_to_transport_message(event) else {
        return IngestClass::Other;
    };
    let Ok(prepared) = peeler.prepare_group_message(&message) else {
        return IngestClass::Other;
    };
    let Ok(opened) = peeler.peel_group_message(&prepared, ctx) else {
        return IngestClass::Other;
    };
    let PeeledContent::MlsMessage { bytes } = opened.content else {
        return IngestClass::Other;
    };
    match project_mls_message(&bytes) {
        Ok(projection) if projection.source_epoch == Some(epoch.0) => match projection.kind {
            OpenMlsContentKind::Proposal => IngestClass::Proposal,
            OpenMlsContentKind::Commit => IngestClass::Commit,
            OpenMlsContentKind::Application
            | OpenMlsContentKind::Welcome
            | OpenMlsContentKind::Other => IngestClass::Other,
        },
        _ => IngestClass::Other,
    }
}

// ── What Haven keeps beside the runtime ──────────────────────────────────────

/// What one ingest answer tells the epoch-stall detector.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StallInput {
    /// A deferral, of either lineage: a fork that never resolves is the
    /// wedge that most needs reporting.
    Undecryptable,
    /// The deferred store was full: direct evidence history was not retained.
    Refused,
    /// No evidence, only where the circle now stands.
    Landing,
}

/// The circle an ingest answer names and what it tells the detector; `None`
/// for an answer that names no circle. Only a full deferred store is a
/// refusal that arms: a row retired for its retry or residence budget had
/// its whole try and is no fresh gap (MDK's own rule,
/// `marmot-app/src/client/history_recovery/epoch_backfill.rs:103-111`).
const fn stall_input(outcome: &IngestOutcome) -> Option<(&GroupId, StallInput)> {
    match outcome {
        IngestOutcome::TransportDeferred { group_id, .. } => {
            Some((group_id, StallInput::Undecryptable))
        }
        IngestOutcome::ResourceRefused {
            group_id,
            resource: InboundResourceLimit::TransportDeferredCapacity,
        } => Some((group_id, StallInput::Refused)),
        IngestOutcome::ResourceRefused { group_id, .. }
        | IngestOutcome::Buffered { group_id, .. } => Some((group_id, StallInput::Landing)),
        _ => None,
    }
}

/// The circles holding input this device fetched and has not taken in
/// ([`ReceiveState::holds_unread_input`]).
#[derive(Default)]
struct UnreadInput {
    /// The commits the pager held back for each, by event id, until an
    /// ingest on any plane takes each in or the engine's record shows one
    /// already did.
    pager: HashMap<GroupId, HashSet<Vec<u8>>>,
    /// How many live REQs hold stored replay for each.
    live: HashMap<GroupId, usize>,
}

/// What the receive planes keep beside the session host: one per host, made
/// with it and shared by every plane.
pub struct ReceiveState {
    wall: Arc<dyn WallClock>,
    /// What a drain's budget is measured on: a wall clock set back would
    /// stretch it.
    uptime: Arc<dyn MonotonicClock>,
    peeler: RetentionBoundPeeler,
    refused: Arc<dyn RefusedRedeliveryLedger>,
    stall: Mutex<EpochStallDetector>,
    stall_evidence: Arc<dyn StallEvidence>,
    /// An arm owed a refetch since the last [`Self::take_stall_armed`].
    stall_armed: AtomicBool,
    unread: Mutex<UnreadInput>,
    owed_advance: Mutex<Vec<GroupId>>,
    /// The circles whose leave proposal is watched for, each with the epoch
    /// of the last one a relay took: MDK retires a proposal's fanout record
    /// once its relays have answered ([`Self::leave_taken`]).
    leaves_taken: Mutex<HashMap<GroupId, Option<EpochId>>>,
    negentropy: Mutex<NegMemo>,
    /// Until the first plane claims the recovery of what the runtime held
    /// at the open ([`Self::take_open_recovery`]).
    open_recovery_owed: AtomicBool,
    #[cfg(any(test, feature = "test-utils"))]
    stall_arms: std::sync::atomic::AtomicUsize,
}

impl std::fmt::Debug for ReceiveState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReceiveState").finish_non_exhaustive()
    }
}

impl ReceiveState {
    /// A fresh state over the runtime's clocks, `wall` and `uptime`: an
    /// in-memory ledger and no stored stall evidence until the circle store
    /// is installed ([`Self::install_refused_ledger`],
    /// [`Self::install_stall_evidence`]).
    #[must_use]
    pub fn new(wall: Arc<dyn WallClock>, uptime: Arc<dyn MonotonicClock>) -> Self {
        Self {
            wall,
            uptime,
            peeler: RetentionBoundPeeler::default(),
            refused: Arc::new(InMemoryRefusedLedger::default()),
            stall: Mutex::new(EpochStallDetector::default()),
            stall_evidence: Arc::new(NoStallEvidence),
            stall_armed: AtomicBool::new(false),
            unread: Mutex::default(),
            owed_advance: Mutex::default(),
            leaves_taken: Mutex::default(),
            negentropy: Mutex::default(),
            open_recovery_owed: AtomicBool::new(true),
            #[cfg(any(test, feature = "test-utils"))]
            stall_arms: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    /// Installs the durable store refused ids wait in. Called once, by the
    /// owner of the host, before the state is shared.
    pub fn install_refused_ledger(&mut self, ledger: Arc<dyn RefusedRedeliveryLedger>) {
        self.refused = ledger;
    }

    /// Installs the store the epoch-stall detector's evidence is kept in, and
    /// restores what an earlier process kept: the relays' verdicts on its
    /// history walks, and the instant of the last arm, so a restart neither
    /// erases the evidence nor becomes the re-arm clock.
    pub(crate) fn install_stall_evidence(&mut self, evidence: Arc<dyn StallEvidence>) {
        self.stall()
            .restore_wedge_evidence(evidence.stall_evidence());
        self.stall_evidence = evidence;
    }

    fn now_secs(&self) -> i64 {
        i64::try_from(self.wall.now().0).unwrap_or(i64::MAX)
    }

    fn stall(&self) -> MutexGuard<'_, EpochStallDetector> {
        self.stall.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn unread(&self) -> MutexGuard<'_, UnreadInput> {
        self.unread.lock().unwrap_or_else(PoisonError::into_inner)
    }

    // ── The fold ─────────────────────────────────────────────────────────────

    /// What every runtime batch Haven receives is owed the moment it is
    /// seen, from any plane and any call — an ingest's, an advance's, a
    /// drain's, or what a hold drained beyond its caller's own calls
    /// ([`SessionHost::take_asked_again`]): its groups owed an advance, the
    /// refused objects owed a refetch, and the stall detector's evidence.
    ///
    /// What it notes of a circle's change notes is what the batch's events
    /// say happened ([`note_changes`]): a commit the batch rolls back — the
    /// abandon of a dismissed removal hands one back — is never a "change
    /// undone".
    pub fn fold(&self, rx: &mut Receive<'_>, host: &SessionHost, effects: &AccountDeviceEffects) {
        self.owe_advance(&groups_owing_advance(effects));
        self.note_leaves_taken(host, effects);
        let mut refused: HashMap<GroupId, Vec<EventId>> = HashMap::new();
        for event in &effects.events {
            match event {
                GroupEvent::EpochChanged { group_id, .. } => self.refused.moved(group_id),
                // A transport message id is the Nostr event id's bytes.
                GroupEvent::TransportObjectResourceRefused {
                    group_id,
                    message_id,
                    ..
                } => {
                    if let Ok(id) = EventId::from_slice(message_id.as_slice()) {
                        refused.entry(group_id.clone()).or_default().push(id);
                    }
                }
                _ => {}
            }
        }
        let now = self.now_secs();
        for (group_id, ids) in refused {
            // The engine keeps nothing of these and neither does Haven: a
            // write that fails here costs the id its refetch.
            let _ = self.refused.record(&group_id, &ids, now);
        }
        note_changes(rx, host, &effects.events);
        self.note_stall_evidence(rx, &effects.events);
    }

    /// Owes `group` a refetch of the event `id`. Whether it is on record.
    pub(crate) fn owe_refetch(&self, group: &GroupId, id: EventId) -> bool {
        self.refused.record(group, &[id], self.now_secs())
    }

    /// [`Self::owe_refetch`], for a test of a plane outside this crate.
    #[cfg(any(test, feature = "test-utils"))]
    pub fn owe_refetch_for_test(&self, group: &GroupId, id: EventId) -> bool {
        self.owe_refetch(group, id)
    }

    /// [`Self::fold`] over what holds drained beyond their callers' own
    /// calls since it was last asked ([`SessionHost::take_asked_again`]),
    /// inside the hold `rx`: every plane calls it in each hold it takes.
    pub fn fold_asked_again(
        &self,
        rx: &mut Receive<'_>,
        host: &SessionHost,
    ) -> AccountDeviceEffects {
        let mut all = AccountDeviceEffects::default();
        for effects in host.take_asked_again() {
            self.fold(rx, host, &effects);
            all.absorb_account_effects(effects);
        }
        all
    }

    // ── Owed advances ────────────────────────────────────────────────────────

    /// Claims, once per state, the recovery of what the runtime held at the
    /// open ([`owed_joins`]): run by the first plane before it takes the owed
    /// advances, since the drain it makes is usually the call that collects
    /// the groups the open named.
    pub fn take_open_recovery(&self) -> bool {
        self.open_recovery_owed.swap(false, Ordering::AcqRel)
    }

    /// Whether no plane has claimed the open's recovery yet
    /// ([`Self::take_open_recovery`]). Claims nothing.
    pub(crate) fn open_recovery_unclaimed(&self) -> bool {
        self.open_recovery_owed.load(Ordering::Acquire)
    }

    /// Takes every group the runtime has named as owing an advance since the
    /// last take: the runtime's pending set, which it hands out once, in the
    /// effects of whatever call comes next. Only a plane that drains them
    /// takes them, and it owes back each one it leaves unfinished
    /// ([`Self::owe_advance`]); an advance made for another reason never
    /// takes a group out.
    pub fn take_owed_advance(&self) -> Vec<GroupId> {
        std::mem::take(
            &mut *self
                .owed_advance
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        )
    }

    /// Owes `groups` an advance at the next plane that drains them
    /// ([`Self::take_owed_advance`]).
    pub fn owe_advance(&self, groups: &[GroupId]) {
        let mut owed = self
            .owed_advance
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for group_id in groups {
            if !owed.contains(group_id) {
                owed.push(group_id.clone());
            }
        }
    }

    // ── Leave proposals a relay took ─────────────────────────────────────────

    /// Watches for a relay to take `group`'s leave proposal, from now on.
    pub fn watch_leave(&self, group: &GroupId) {
        self.leaves().entry(group.clone()).or_default();
    }

    /// The epoch of the last leave proposal of `group` a relay was seen to
    /// take since [`Self::watch_leave`].
    pub fn leave_taken(&self, group: &GroupId) -> Option<EpochId> {
        self.leaves().get(group).copied().flatten()
    }

    /// Notes each leave proposal of a watched circle that `effects` say a
    /// relay took: a proposal this device sent at the epoch its circle's
    /// leave request names. A record that cannot be read notes nothing.
    fn note_leaves_taken(&self, host: &SessionHost, effects: &AccountDeviceEffects) {
        if self.leaves().is_empty() {
            return;
        }
        for outcome in &effects.fanout {
            if outcome.accepted_targets == 0 || outcome.mls_confirmation_required {
                continue;
            }
            let Some((group, epoch)) = host.sent_proposal(&outcome.message_id) else {
                continue;
            };
            let asked = host
                .store()
                .leave_request(&group)
                .ok()
                .flatten()
                .and_then(|request| request.last_proposed_epoch);
            if asked != Some(epoch) {
                continue;
            }
            if let Some(taken) = self.leaves().get_mut(&group) {
                *taken = Some(epoch);
            }
        }
    }

    fn leaves(&self) -> MutexGuard<'_, HashMap<GroupId, Option<EpochId>>> {
        self.leaves_taken
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Forgets [`Self::leave_taken`] for a leave that ended.
    pub fn forget_leave_taken(&self, group: &GroupId) {
        self.leaves().remove(group);
    }

    /// A receive plane's advance of `group`: one advance, then more while
    /// deferred-peel rows are untried and no convergence pass is collecting,
    /// up to [`DEFERRED_PEEL_DRAIN_ADVANCES`] and `budget` of the monotonic
    /// clock after the first. Each advance's effects are folded
    /// ([`Self::fold`]) and handed back together.
    ///
    /// The hold is the caller's, its mode decided by the plane: what an
    /// advance may stage and send is the gate's. A rows drain is bounded by
    /// MDK itself (`BACKGROUND_CONVERGENCE_BUDGET_MS` per advance) and by
    /// `budget` here; the hold lasts the whole drain.
    ///
    /// A circle being left with no route of its own ([`leave_unrouted`]) is
    /// not advanced: the call answers as an advance with nothing to do.
    ///
    /// # Errors
    ///
    /// [`NotMade`] or the runtime's when the first advance is not made; a
    /// later failure returns what the earlier advances produced.
    pub async fn advance(
        &self,
        rx: &mut Receive<'_>,
        host: &SessionHost,
        group: &GroupId,
        budget: std::time::Duration,
    ) -> Result<AccountResult<AccountDeviceEffects>, NotMade> {
        if leave_unrouted(rx, host, group) {
            return Ok(Ok(AccountDeviceEffects::default()));
        }
        let started = self.uptime.elapsed();
        let mut all = match self.advance_once(rx, host, group).await? {
            Ok(effects) => effects,
            Err(e) => return Ok(Err(e)),
        };
        for _ in 1..DEFERRED_PEEL_DRAIN_ADVANCES {
            if self.uptime.elapsed().saturating_sub(started) >= budget || !peel_drain_due(rx, group)
            {
                break;
            }
            match self.advance_once(rx, host, group).await {
                Ok(Ok(more)) => all.absorb_account_effects(more),
                Ok(Err(_)) | Err(_) => break,
            }
        }
        Ok(Ok(all))
    }

    async fn advance_once(
        &self,
        rx: &mut Receive<'_>,
        host: &SessionHost,
        group: &GroupId,
    ) -> Result<AccountResult<AccountDeviceEffects>, NotMade> {
        let advanced = rx.advance(group, std::future::pending()).await?;
        if let Ok(effects) = &advanced {
            self.fold(rx, host, effects);
        }
        Ok(advanced)
    }

    // ── Input fetched and not yet taken in (Security Rule 10) ────────────────

    /// Whether `group` holds input this device fetched and has not taken
    /// in: a current-epoch commit the catch-up pager held back from a page,
    /// or stored replay a live REQ holds until its relay's `EOSE`. Such a
    /// commit may remove a member, so no location is sealed for the circle
    /// until it is in.
    ///
    /// A held commit the engine already records as processed is released
    /// here: a hold set after another plane's ingest took it in would
    /// otherwise wait for a refetch nothing owes. A store fault keeps the
    /// hold.
    pub fn holds_unread_input(&self, host: &SessionHost, group: &GroupId) -> bool {
        let held: Vec<Vec<u8>> = self
            .unread()
            .pager
            .get(group)
            .map(|ids| ids.iter().cloned().collect())
            .unwrap_or_default();
        // No store read runs under `unread`.
        let recorded: Vec<Vec<u8>> = held
            .into_iter()
            .filter(|id| {
                host.store()
                    .has_processed_transport_id(&MessageId::new(id.clone()))
                    .unwrap_or(false)
            })
            .collect();
        let mut unread = self.unread();
        if let Some(ids) = unread.pager.get_mut(group) {
            for id in &recorded {
                ids.remove(id);
            }
            if ids.is_empty() {
                unread.pager.remove(group);
            }
        }
        unread.pager.contains_key(group) || unread.live.get(group).is_some_and(|n| *n > 0)
    }

    /// The pager held back `commits`, current-epoch commits of `group`:
    /// each stays unread until an ingest takes it in, whichever plane makes
    /// it, or the engine's record shows one already did
    /// ([`Self::holds_unread_input`]).
    pub fn hold_pager_commits<'a>(
        &self,
        group: &GroupId,
        commits: impl IntoIterator<Item = &'a EventId>,
    ) {
        self.unread()
            .pager
            .entry(group.clone())
            .or_default()
            .extend(commits.into_iter().map(|id| id.as_bytes().to_vec()));
    }

    /// Ends the pager's hold on `id`: the engine answered its ingest with
    /// anything but a want of room — processed, rejected, buffered or
    /// retained, it is in, and a commit the engine rejects can never hold
    /// sharing back.
    fn note_taken_in(&self, id: &MessageId) {
        self.unread().pager.retain(|_, ids| {
            ids.remove(id.as_slice());
            !ids.is_empty()
        });
    }

    /// Ends the pager's hold on `group`'s commits: its copy was replaced by
    /// a join, or forgotten, so they are commits it will never take in.
    /// Called at the join or the forget itself, never where a `GroupJoined`
    /// is read later: MDK hands an unacknowledged join out again with the
    /// first batch after every open (`cgka-engine` `engine.rs:1053`,
    /// `:1114`), and announces a consented rejoin's only in a later batch.
    pub fn forget_held_commits(&self, group: &GroupId) {
        self.unread().pager.remove(group);
    }

    /// `group` was joined in this hold over whatever copy `listed` was read
    /// before: that copy's records and owed Welcomes end
    /// ([`end_replaced_copy`]), and so do the pager's hold on its commits and
    /// this session's catch-up with it: the new copy is caught up anew.
    fn replaced(
        &self,
        rx: &mut Receive<'_>,
        host: &SessionHost,
        group: &GroupId,
        listed: &ListedBeforeJoin,
    ) {
        end_replaced_copy(rx, host, group, listed);
        self.forget_held_commits(group);
        host.forget_caught_up(Some(group));
    }

    /// A live REQ began holding stored replay for `group`.
    pub fn hold_live_replay(&self, group: &GroupId) {
        *self.unread().live.entry(group.clone()).or_default() += 1;
    }

    /// A live REQ's stored replay for `group` was taken in.
    pub fn release_live_replay(&self, group: &GroupId) {
        let mut unread = self.unread();
        if let Some(n) = unread.live.get_mut(group) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                unread.live.remove(group);
            }
        }
    }

    // ── What the NIP-77 pass has judged ──────────────────────────────────────

    /// What the NIP-77 pass keeps for the life of the process, among it the
    /// ids judged under each routing: taken in by the engine
    /// ([`ingest`]), or refused by the screen in a plane that fetched them
    /// ([`Self::neg_judge_refused`]). Nothing here is ever sent.
    pub(crate) fn neg_memo(&self) -> MutexGuard<'_, NegMemo> {
        self.negentropy
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Records `event`, which the engine took in for the circle routed at
    /// `route`, as judged under that routing: in memory, so one that expires
    /// leaves no lasting trace.
    fn judge_taken_in(&self, route: [u8; 32], event: &Event) {
        let now_secs = self.wall.now().0;
        self.neg_memo()
            .resolve(route, event.id, forget_at(event, now_secs), now_secs);
    }

    /// Records `event`, which Haven's screen refused before authentication
    /// after a plane fetched it for `routing`, as judged under that routing
    /// alone: the refusal is a property of its bytes, which its id commits to
    /// (every relay event passed `verify()`, Security Rule 16), so no NIP-77
    /// pass of that routing asks for it again. Never under another routing
    /// the event names: what one routing's pass asks may not depend on what
    /// arrived for another, and an event names as many as it likes.
    pub(crate) fn neg_judge_refused(&self, routing: &[u8; 32], event: &Event) {
        let now_secs = self.wall.now().0;
        self.neg_memo()
            .resolve(*routing, event.id, forget_at(event, now_secs), now_secs);
    }

    // ── Refused objects owed a refetch ───────────────────────────────────────

    /// Every id `group` owes a refetch of, due or not: the NIP-77 pass leaves
    /// them to the ledger's own schedule.
    #[must_use]
    pub fn refused_owes(&self, group: &GroupId) -> HashSet<EventId> {
        self.refused.owed_ids(group)
    }

    /// At most `limit` of the ids `group` owes a refetch of whose wait is
    /// over, least recently asked for first. Reading discharges nothing
    /// ([`Self::resolve_refused_redeliveries`]).
    #[must_use]
    pub fn refused_redeliveries(&self, group: &GroupId, limit: usize) -> Vec<EventId> {
        self.refused.owed(group, limit, self.now_secs())
    }

    /// Records that `ids` were asked for and are still owed; `wholesale`
    /// when the engine refused again everything the sweep brought back
    /// ([`RefusedRedeliveryLedger::tried`]).
    pub fn refused_redeliveries_tried(&self, group: &GroupId, ids: &[EventId], wholesale: bool) {
        if !ids.is_empty() {
            self.refused.tried(group, ids, self.now_secs(), wholesale);
        }
    }

    /// Discharges refused ids that were delivered again, or that every relay
    /// asked answered without.
    pub fn resolve_refused_redeliveries(&self, group: &GroupId, ids: &[EventId]) {
        if !ids.is_empty() {
            self.refused.resolve(group, ids);
        }
    }

    /// The history range `group` owes a refetch of, due or not.
    #[must_use]
    pub fn refused_range(&self, group: &GroupId) -> Option<OwedRange> {
        self.refused.owed_range(group)
    }

    /// [`Self::refused_range`] when a pass may ask for it now, marked as
    /// asked: a pass that carries the walk no further makes the next wait
    /// twice as long.
    #[must_use]
    pub fn refused_range_to_ask(&self, group: &GroupId) -> Option<OwedRange> {
        let now_secs = self.now_secs();
        self.refused
            .owed_range(group)
            .filter(|range| range.is_due(now_secs))?;
        self.refused.range_tried(group, now_secs);
        // Read again: the walk stands where this pass will be held to.
        self.refused.owed_range(group)
    }

    /// Records how far the pass that read `read` got
    /// ([`RefusedRedeliveryLedger::settle_owed_range`]).
    pub fn settle_refused_range(&self, group: &GroupId, read: OwedRange, pass: RangePass) {
        self.refused.settle_owed_range(group, read, pass);
    }

    /// Whether `group` owes the refetch of anything the engine refused.
    #[must_use]
    pub fn owes_refetch(&self, group: &GroupId) -> bool {
        !self.refused.owed(group, 1, i64::MAX).is_empty()
            || self.refused.owed_range(group).is_some()
    }

    // ── The epoch-stall detector (T-EPOCH-STALL) ─────────────────────────────

    /// Feeds the detector one full drive's ingest answer, as MDK's app does
    /// on every ingest that moves its cursor: a deferral of either lineage is
    /// evidence the circle fell behind — unless the event predates this
    /// copy's Welcome, which only lands the epoch — and a full deferred
    /// store arms at once. A terminal copy, or one the runtime does not hold
    /// live, is not tracked.
    fn observe_stall(
        &self,
        rx: &Receive<'_>,
        created_at_secs: u64,
        id: &MessageId,
        ingested: &AccountIngestEffects,
    ) {
        let mut observed: Vec<(GroupId, StallInput)> = stall_input(&ingested.outcome)
            .map(|(group_id, input)| (group_id.clone(), input))
            .into_iter()
            .collect();
        for event in &ingested.effects.events {
            if let GroupEvent::TransportObjectResourceRefused {
                group_id,
                resource: InboundResourceLimit::TransportDeferredCapacity,
                ..
            } = event
            {
                observed.push((group_id.clone(), StallInput::Refused));
            }
        }
        let now_ms = self.wall.now_ms();
        for (group_id, input) in observed {
            let Ok(record) = rx.group_record(&group_id) else {
                continue;
            };
            if record.is_terminal() {
                continue;
            }
            let decision = {
                let mut stall = self.stall();
                match input {
                    StallInput::Undecryptable
                        if !record.transport_message_predates_local_copy(
                            cgka_traits::transport::Timestamp(created_at_secs),
                        ) =>
                    {
                        stall.observe_undecryptable(
                            group_id.clone(),
                            hex::encode(id.as_slice()),
                            record.epoch,
                            now_ms,
                        )
                    }
                    StallInput::Refused => {
                        stall.observe_resource_refusal(group_id.clone(), record.epoch, now_ms)
                    }
                    StallInput::Undecryptable | StallInput::Landing => {
                        drop(stall);
                        self.moving_stall(&group_id, |stall| {
                            stall.observe_group_epoch(&group_id, record.epoch);
                        });
                        BackfillDecision::Skip
                    }
                }
            };
            self.armed(&group_id, decision);
        }
    }

    /// Feeds the detector the undecryptable objects the runtime retained at
    /// each live circle's current epoch: a restart, or a plane that only
    /// finishes, sees those objects again only as duplicates, so the live
    /// feed never counts them (MDK's `seed_epoch_stall_from_deferred_rows`;
    /// the engine's read already leaves out any object older than this
    /// copy's Welcome). Called by every full drive before its first ingest, as a
    /// plane that only finishes may have retained some since the last.
    /// Retained rows supply a circle's first arm at an epoch, never a paced
    /// re-arm, so a circle already armed at that epoch is skipped.
    pub fn seed_stall_from_retained(&self, rx: &mut Receive<'_>) {
        let limit = EpochStallDetector::default().threshold();
        for group_id in rx.live_group_ids().unwrap_or_default() {
            let Ok(record) = rx.group_record(&group_id) else {
                continue;
            };
            if record.is_terminal() {
                continue;
            }
            let Ok(evidence) = rx.local(Some(&group_id), |rt| {
                rt.deferred_stall_evidence(&group_id, limit)
            }) else {
                continue;
            };
            if evidence.rows.is_empty() || self.stall().has_signalled_at(&group_id, evidence.epoch)
            {
                continue;
            }
            let now_ms = self.wall.now_ms();
            for row in evidence.rows {
                let decision = self.stall().observe_undecryptable(
                    group_id.clone(),
                    hex::encode(row.message_id.as_slice()),
                    evidence.epoch,
                    now_ms,
                );
                self.armed(&group_id, decision);
            }
        }
    }

    /// An arm owes the circle a walk of its own history
    /// ([`RefusedRedeliveryLedger::owe_range`]), keeps its evidence, and asks
    /// the live plane for a refetch ([`Self::take_stall_armed`]).
    fn armed(&self, group_id: &GroupId, decision: BackfillDecision) {
        if !decision.arms_backfill() {
            return;
        }
        #[cfg(any(test, feature = "test-utils"))]
        self.stall_arms.fetch_add(1, Ordering::SeqCst);
        let _ = self.refused.owe_range(group_id, self.now_secs());
        self.keep_stall_evidence(group_id);
        self.stall_armed.store(true, Ordering::Release);
    }

    /// What every batch tells the detector, from any plane: an epoch
    /// passage, a fork branch selection settled, and the two things that end
    /// a stall run — a join, and a message this device read at its circle's
    /// current epoch. Nothing here arms.
    fn note_stall_evidence(&self, rx: &Receive<'_>, events: &[GroupEvent]) {
        for event in events {
            match event {
                GroupEvent::EpochChanged { group_id, from, to } => {
                    self.moving_stall(group_id, |stall| {
                        stall.observe_epoch_passage(group_id, *from, *to);
                    });
                }
                GroupEvent::GroupStateInvalidated {
                    group_id,
                    reason: GroupStateInvalidationReason::SupersededByBranchSelection,
                    ..
                } => self.stall().observe_convergence_reorg(group_id),
                GroupEvent::GroupJoined { group_id, .. } => self.clear_stall(group_id),
                GroupEvent::MessageReceived {
                    group_id, epoch, ..
                } if rx
                    .epoch_state(group_id)
                    .is_some_and(|state| state.epoch() == *epoch) =>
                {
                    self.peer_heard(group_id);
                }
                _ => {}
            }
        }
    }

    /// Stores what the detector holds of `group_id` across a restart.
    fn keep_stall_evidence(&self, group_id: &GroupId) {
        let evidence = self.stall().wedge_evidence(group_id);
        if let Some(evidence) = evidence {
            let _ = self.stall_evidence.keep_stall_evidence(group_id, evidence);
        }
    }

    /// Moves `group_id`'s stall state by `observe` — an epoch passage or a
    /// landing — and stores what that leaves of its evidence when it changed
    /// it: kept, or forgotten once none is left, so a stall that ended does
    /// not come back with the next open.
    fn moving_stall(&self, group_id: &GroupId, observe: impl FnOnce(&mut EpochStallDetector)) {
        let mut stall = self.stall();
        if !stall.tracks(group_id) {
            return;
        }
        let before = stall.wedge_evidence(group_id);
        observe(&mut stall);
        let after = stall.wedge_evidence(group_id);
        drop(stall);
        if before == after {
            return;
        }
        match after {
            Some(evidence) => {
                let _ = self.stall_evidence.keep_stall_evidence(group_id, evidence);
            }
            None => self.stall_evidence.forget_stall_evidence(group_id),
        }
    }

    /// A peer's message at `group_id`'s current epoch was read: the stall
    /// run and its evidence end, its arm pacing stays. The stored evidence is
    /// rewritten only when there was some to end.
    fn peer_heard(&self, group_id: &GroupId) {
        let mut stall = self.stall();
        let had = stall
            .wedge_evidence(group_id)
            .is_some_and(|evidence| evidence.parts().1 > 0 || evidence.parts().2);
        stall.observe_peer_heard(group_id);
        drop(stall);
        if had {
            self.keep_stall_evidence(group_id);
        }
    }

    /// Ends `group_id`'s stall run for good: a join. Its stored evidence goes
    /// with it.
    fn clear_stall(&self, group_id: &GroupId) {
        let mut stall = self.stall();
        if !stall.tracks(group_id) {
            return;
        }
        stall.clear_recovered_group(group_id);
        drop(stall);
        self.stall_evidence.forget_stall_evidence(group_id);
    }

    /// A walk of `group_id`'s owed history range ended having asked every
    /// relay down to the circle's start (`RangePass::Whole`): `owing` that
    /// something it brought back was not taken in, which re-arms the walk;
    /// otherwise the relays confirmed they hold nothing that moves this
    /// device, one fruitless completion.
    pub fn history_walk_settled(&self, group_id: &GroupId, owing: bool) {
        {
            let mut stall = self.stall();
            if owing {
                stall.rearm_refused_groups(&HashSet::from([group_id.clone()]));
            } else {
                let _ = stall.observe_fruitless_completion([group_id]);
            }
        }
        self.keep_stall_evidence(group_id);
    }

    /// Whether `group_id` reads `Stalled`: relay-confirmed fruitless walks
    /// have reached the detector's report threshold, whether or not the arm
    /// run escalated first — never a count of arms, which a minted flood can
    /// drive.
    #[must_use]
    pub fn stalled(&self, group_id: &GroupId) -> bool {
        self.stall().fruitless_threshold_reached(group_id)
    }

    /// Every circle that reads [`Self::stalled`], of `groups`.
    #[must_use]
    pub fn stalled_groups(&self, groups: &[GroupId]) -> Vec<GroupId> {
        let stall = self.stall();
        groups
            .iter()
            .filter(|group| stall.fruitless_threshold_reached(group))
            .cloned()
            .collect()
    }

    /// Whether an arm owed a refetch since the last ask, clearing it.
    pub fn take_stall_armed(&self) -> bool {
        self.stall_armed.swap(false, Ordering::AcqRel)
    }

    /// How many times the detector armed for this state.
    #[cfg(any(test, feature = "test-utils"))]
    #[must_use]
    pub fn stall_arms_for_test(&self) -> usize {
        self.stall_arms.load(Ordering::SeqCst)
    }
}

// ── Change notes ─────────────────────────────────────────────────────────────

/// How often each member of a removal set aside unmade is asked for again.
///
/// Haven's own bound, the same number as MDK's on re-issuing a withdrawn
/// change (`MAX_OWN_COMMIT_REISSUE_ATTEMPTS`, held equal by a test).
pub const MAX_REQUEUE_ATTEMPTS: u32 = 2;

/// What a batch's events mean for its circles' change notes, the moment any
/// plane sees it: an end to the wait a circle whose epoch moved was serving,
/// a commit cleared at the open that was asked for, and the removals set
/// aside unmade — a member a commit took out, one a re-invite brought back,
/// one a withdrawn commit brought back, one a re-adopted commit took out
/// again.
fn note_changes(rx: &Receive<'_>, host: &SessionHost, events: &[GroupEvent]) {
    // Before a target taken out long enough ago is forgotten below.
    settle_owed_holds(rx, host);
    let notes = host.notes();
    // A member the convergence diff announces as added because this batch
    // withdraws the commit that had taken them out is restored, not
    // re-invited: the withdrawal brings them back keyed.
    let withdrawn: Vec<&MessageId> = events
        .iter()
        .filter_map(|event| match event {
            GroupEvent::GroupStateInvalidated {
                invalidated_commit_id,
                ..
            } => Some(invalidated_commit_id),
            _ => None,
        })
        .collect();
    for event in events {
        match event {
            GroupEvent::EpochChanged { group_id, from, .. } => {
                // From the tip before the pass: one that rewinds announces
                // its withdrawals after this, and may bring back a target
                // taken out at any epoch it rewound.
                notes.forget_gone_removal_targets(
                    group_id,
                    from.0.saturating_sub(max_rewind_commits()),
                );
            }
            // The runtime's open cleared a commit it found staged with no
            // record: nothing sends a commit without one, so the change was
            // undone — told unless nobody had asked for it.
            GroupEvent::PendingCommitRecovered { group_id, .. }
                if !host.take_unasked_clear(group_id) =>
            {
                let _ = notes.note(group_id, ChangeNote::ChangeUndone);
            }
            GroupEvent::GroupStateChanged {
                group_id,
                epoch,
                change:
                    GroupStateChange::MemberRemoved { member } | GroupStateChange::MemberLeft { member },
                origin_commit_id,
                ..
            } => {
                note_taken_out(notes, group_id, member, epoch.0, origin_commit_id.as_ref());
            }
            // A re-invite is the circle's choice, whoever made it and
            // whatever batch it arrives in: nobody it adds is removed
            // unattended — held and told, never asked for.
            GroupEvent::GroupStateChanged {
                group_id,
                change: GroupStateChange::MemberAdded { member },
                ..
            } if !notes
                .taken_out_by(group_id, member)
                .is_some_and(|by| withdrawn.contains(&&by)) =>
            {
                let _ = notes.spend_target_asks(
                    group_id,
                    std::slice::from_ref(member),
                    MAX_REQUEUE_ATTEMPTS,
                );
            }
            // Every member any applied commit took out comes back, not only
            // those keyed to this one: one taken out with no commit named may
            // have gone with the same reorg. Those come back with their asks
            // spent: held and told, never removed unattended.
            GroupEvent::GroupStateInvalidated {
                group_id,
                invalidated_commit_id,
                ..
            } => bring_back(host, group_id, invalidated_commit_id),
            _ => {}
        }
    }
    // After the fold above: a target this same batch brought back is spent
    // with the rest.
    for group_id in passes_of_several_commits(events) {
        let _ = notes.spend_removal_asks(&group_id, MAX_REQUEUE_ATTEMPTS);
    }
    for event in events {
        if let GroupEvent::GroupStateRevalidated {
            group_id,
            revalidated_commit_id,
            ..
        } = event
        {
            // The removal was made after all: nobody is to be held for it.
            host.gate().end_unread_hold(group_id, revalidated_commit_id);
            note_revalidated_removal(rx, notes, group_id, revalidated_commit_id);
        }
    }
}

/// A member a commit this device applied took out no longer holds the
/// circle for a removal set aside unmade, and is not asked for again,
/// whoever removed them. With the last of them the note is taken back.
/// Whether the circle held for them.
pub(super) fn note_taken_out(
    notes: &dyn CommitNotes,
    group_id: &GroupId,
    member: &MemberId,
    epoch: u64,
    by: Option<&MessageId>,
) -> bool {
    let held = notes.take_out_removal_targets(group_id, std::slice::from_ref(member), epoch, by);
    if held
        && notes
            .removal_targets(group_id)
            .is_some_and(|held| held.is_empty())
    {
        notes.settle_removal(group_id);
    }
    held
}

/// Branch selection re-adopted `commit`. When it is a removal of the user's
/// that was dropped with its members held, the removal stands after all:
/// each member it held who is no longer listed is taken out by it, the hold
/// ends with the last of them, and the withdrawal is no longer told. The
/// roster says who is gone, not what MDK re-announces of the commit.
fn note_revalidated_removal(
    rx: &Receive<'_>,
    notes: &dyn CommitNotes,
    group_id: &GroupId,
    commit: &MessageId,
) {
    if notes.take_dropped_removal(group_id, commit) != Some(true) {
        return;
    }
    let (Ok(members), Some(kept)) = (rx.members(group_id), notes.removal_targets(group_id)) else {
        return;
    };
    let gone: Vec<MemberId> = kept
        .into_iter()
        .filter(|target| members.iter().all(|listed| &listed.id != target))
        .collect();
    let epoch = rx.group_record(group_id).map_or(0, |group| group.epoch.0);
    let _ = notes.take_out_removal_targets(group_id, &gone, epoch, Some(commit));
    if notes
        .removal_targets(group_id)
        .is_some_and(|left| left.is_empty())
    {
        notes.settle_removal(group_id);
    }
    notes.clear(group_id, ChangeNote::ChangeWithdrawn);
}

/// The circles in which one convergence pass of `events` accepted more than
/// one commit.
///
/// Such a pass names no origin commit and announces only the NET membership
/// change of its tips, so a member removed and invited back inside it is
/// never announced as removed. MDK announces a pass as `EpochChanged` from
/// the tip before it to the tip it selected, followed by a
/// `GroupStateInvalidated` for each commit it set aside: the commits it
/// accepted number at least the epochs it moved plus the commits it rewound.
/// That over-counts a rival set aside without this device ever applying it
/// — which errs toward spending an ask.
fn passes_of_several_commits(events: &[GroupEvent]) -> Vec<GroupId> {
    let mut passes: Vec<(GroupId, u64)> = Vec::new();
    for event in events {
        match event {
            GroupEvent::EpochChanged { group_id, from, to } => {
                passes.push((group_id.clone(), to.0.saturating_sub(from.0)));
            }
            GroupEvent::GroupStateInvalidated { group_id, .. } => {
                match passes.iter_mut().rev().find(|(group, _)| group == group_id) {
                    Some((_, accepted)) => *accepted += 1,
                    None => passes.push((group_id.clone(), 1)),
                }
            }
            _ => {}
        }
    }
    let mut several: Vec<GroupId> = Vec::new();
    for (group_id, accepted) in passes {
        if accepted >= 2 && !several.contains(&group_id) {
            several.push(group_id);
        }
    }
    several
}

// ── Application outputs ──────────────────────────────────────────────────────

/// A join the runtime still holds unacknowledged ([`owed_joins`]). No
/// `Debug`: every field is an identifier (Security Rule 15).
pub struct OwedJoin {
    pub group_id: GroupId,
    pub via_welcome: MessageId,
    pub welcomer: Option<MemberId>,
}

/// Every join the runtime still holds unacknowledged
/// ([`acknowledge_outputs`]); `None` when they cannot be read. A read beside
/// the lock.
#[must_use]
pub fn owed_joins(host: &SessionHost) -> Option<Vec<OwedJoin>> {
    let events = host.store().list_pending_application_events().ok()?;
    Some(
        events
            .into_iter()
            .filter_map(|event| match event {
                GroupEvent::GroupJoined {
                    group_id,
                    via_welcome,
                    welcomer,
                    ..
                } => Some(OwedJoin {
                    group_id,
                    via_welcome,
                    welcomer,
                }),
                _ => None,
            })
            .collect(),
    )
}

/// Acknowledges application outputs Haven has durably handled, so MDK stops
/// holding them for redelivery.
///
/// MDK keeps each `MessageReceived` and `GroupJoined` until the host
/// acknowledges it, and hands every unacknowledged one out again after each
/// open. The contract is to acknowledge only once the application's own
/// record of it has committed, so a process killed in between gets the
/// output again instead of losing it; a failed acknowledgement only costs a
/// redelivery.
/// A write: made in a hold (`_rx`), so it lands between no two runtime calls
/// of another plane.
pub fn acknowledge_outputs(_rx: &mut Receive<'_>, host: &SessionHost, outputs: &[MessageId]) {
    if outputs.is_empty() {
        return;
    }
    if let Err(e) = host.store().delete_pending_application_events(outputs) {
        log::warn!("application outputs not acknowledged: {}", e.kind());
    }
}

// ── Locations ────────────────────────────────────────────────────────────────

/// Folds one runtime event into a [`LocationMessageResult`], or `None` for
/// events with no location-visible meaning.
///
/// - `MessageReceived` → `Location`, carrying the inner content only when the
///   inner event's kind is a location update ([`inner_location_content`]); a
///   foreign inner kind yields the variant with empty content, never a
///   parseable payload and never an error.
/// - `GroupJoined` → `Joined`.
/// - State, epoch, roster and recovery events → `GroupUpdate`.
/// - `AppMessageInvalidated` / `GroupStateInvalidated` → `Invalidated`.
/// - `GroupUnrecoverable` → `Unrecoverable`.
#[must_use]
pub fn location_result_from_event(event: &GroupEvent) -> Option<LocationMessageResult> {
    match event {
        GroupEvent::MessageReceived {
            group_id,
            sender,
            epoch,
            payload,
            ..
        } => Some(LocationMessageResult::Location {
            sender_pubkey: hex::encode(sender.as_slice()),
            content: inner_location_content(payload),
            group_id: group_id.clone(),
            epoch: epoch.0,
        }),
        GroupEvent::GroupJoined { group_id, .. } => Some(LocationMessageResult::Joined {
            group_id: group_id.clone(),
        }),
        // `GroupUpdate` covers a durable state or epoch change AND a Rule-13
        // mandatory resync: `PendingCommitRecovered` (a commit cleared at the
        // open, which relays may hold) and `GroupHydrationRecovered` (a
        // quarantined circle back) both leave this device behind. A copy
        // terminated or restored, and members whose leaves were removed,
        // change who the circle is shared with.
        GroupEvent::GroupStateChanged { group_id, .. }
        | GroupEvent::EpochChanged { group_id, .. }
        | GroupEvent::PendingCommitRecovered { group_id, .. }
        | GroupEvent::GroupHydrationRecovered { group_id, .. }
        | GroupEvent::GroupStateRevalidated { group_id, .. }
        | GroupEvent::LocalGroupCopyTerminated { group_id, .. }
        | GroupEvent::LocalGroupCopyRestored { group_id }
        | GroupEvent::GroupMemberLeavesRemoved { group_id, .. } => {
            Some(LocationMessageResult::GroupUpdate {
                group_id: group_id.clone(),
            })
        }
        GroupEvent::AppMessageInvalidated { group_id, .. }
        | GroupEvent::GroupStateInvalidated { group_id, .. } => {
            Some(LocationMessageResult::Invalidated {
                group_id: group_id.clone(),
            })
        }
        GroupEvent::GroupUnrecoverable { group_id } => Some(LocationMessageResult::Unrecoverable {
            group_id: group_id.clone(),
        }),
        // Exhaustive on purpose: a variant a later MDK adds is a compile
        // error here, never a silent `None`. A quarantine is not a live
        // circle, a rollback's `GroupStateInvalidated` sibling drives the
        // refresh, a refused object is the refetch's, and a refused or
        // undelivered change is the change driver's.
        GroupEvent::GroupCreated { .. }
        | GroupEvent::GroupHydrationQuarantined { .. }
        | GroupEvent::CommitRolledBack { .. }
        | GroupEvent::TransportObjectResourceRefused { .. }
        | GroupEvent::QueuedIntentRefused { .. }
        | GroupEvent::GroupChangeNotDelivered { .. } => None,
    }
}

/// The inner `content` of an application payload **only when the inner
/// event's kind is [`KIND_LOCATION_UPDATE`]**; otherwise the empty string.
///
/// The empty string, rather than `None` or an `Err`, keeps a gated message
/// honest: the fold still reports `LocationMessageResult::Location`, so the
/// caller advances past an authenticated message it cannot use. `None` is
/// how every plane spells "no message arrived", and an error would put a
/// peer's choice of message kind in front of the user.
#[must_use]
pub fn inner_location_content(payload: &[u8]) -> String {
    let Ok(inner) = serde_json::from_slice::<serde_json::Value>(payload) else {
        return String::new();
    };
    if inner.get("kind").and_then(serde_json::Value::as_u64)
        != Some(u64::from(KIND_LOCATION_UPDATE))
    {
        return String::new();
    }
    inner
        .get("content")
        .and_then(|c| c.as_str().map(String::from))
        .unwrap_or_default()
}

// ── Invitations (hold before ingest) ─────────────────────────────────────────

/// Why a held gift wrap is not previewed as an invitation. Fieldless:
/// nothing of the wrap crosses (Security Rule 15).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotAnInvitation {
    /// Not a gift wrap this device can open.
    Unreadable,
    /// It opened to something that is not a Welcome.
    NotAWelcome,
    /// A Welcome whose group state must be fetched from elsewhere: refused
    /// before anything is fetched.
    TreeElsewhere,
    /// No seal author that is a public key.
    NoInviter,
}

/// Opens a held gift wrap WITHOUT handing it to the runtime, for the
/// invitation preview: no lock, no storage, nothing kept. The decrypted
/// Welcome is dropped at once; only the seal author is returned.
///
/// # Errors
///
/// [`NotAnInvitation`]: what the wrap is instead.
pub async fn preview_welcome(
    host: &SessionHost,
    gift_wrap: &VerifiedEvent,
) -> Result<WelcomePreview, NotAnInvitation> {
    if gift_wrap.kind != Kind::GiftWrap {
        return Err(NotAnInvitation::Unreadable);
    }
    let message = event_to_transport_message(gift_wrap).map_err(|_| NotAnInvitation::Unreadable)?;
    let peeled = host
        .sealer()
        .unseal(&message)
        .await
        .map_err(|_| NotAnInvitation::Unreadable)?;
    match peeled.content {
        PeeledContent::Welcome {
            ratchet_tree_reference: None,
            ..
        } => {}
        PeeledContent::Welcome { .. } => return Err(NotAnInvitation::TreeElsewhere),
        PeeledContent::GroupRecovery { .. } | PeeledContent::MlsMessage { .. } => {
            return Err(NotAnInvitation::NotAWelcome)
        }
    }
    Ok(WelcomePreview {
        inviter_pubkey: inviter_from_sender(peeled.sender.as_ref())?,
    })
}

/// The inviter a preview may show, from the seal author the unseal exposed.
///
/// Refuses anything that is not a public key rather than previewing a blank
/// or uncheckable identity: the unseal proves nothing else about an
/// invitation, and the anti-impersonation mitigation on the accept screen is
/// entirely that the user can compare the inviter's npub with what they were
/// handed.
fn inviter_from_sender(sender: Option<&MemberId>) -> Result<String, NotAnInvitation> {
    sender
        .and_then(|member| PublicKey::from_slice(member.as_slice()).ok())
        .map(|key| key.to_hex())
        .ok_or(NotAnInvitation::NoInviter)
}

/// Accepts a held Welcome on the user's consent: the still-sealed gift wrap
/// goes to the runtime, which opens it and joins, and what it hands back is
/// folded ([`ReceiveState::fold`]).
///
/// MDK answers every terminal Welcome failure with `Ignored` (tracker
/// T-WELCOME-KP-REF), and a Welcome
/// that would replace a circle this device still holds with
/// `RejoinConfirmationRequired`, which only the user's confirmation acts on.
/// A repeat (`Duplicate`) of a Welcome whose join this device still holds is
/// an accept whose circle rows never committed: the join's transport record
/// names the circle. A Welcome whose group state must be fetched from
/// elsewhere is never fetched, so it can never be joined here.
///
/// # Errors
///
/// [`NostrError::OwnChangeUnresolved`] while a change of this device's own
/// holds the join; otherwise the runtime's, typed to a fixed code.
pub async fn accept_welcome(
    rx: &mut Receive<'_>,
    host: &SessionHost,
    state: &ReceiveState,
    gift_wrap: &VerifiedEvent,
) -> Result<WelcomeAcceptance, NostrError> {
    let message = event_to_transport_message(gift_wrap)?;
    if !matches!(message.envelope, TransportEnvelope::Welcome { .. }) {
        return Err(NostrError::InvalidWelcome("not a gift wrap".to_owned()));
    }
    let id = message.id.clone();
    let delivery = delivery(
        rx.self_id(),
        message,
        TransportDeliveryPlane::AccountInbox,
        state.wall.as_ref(),
    );
    let listed = ListedBeforeJoin::read(rx, host);
    let accepted = rx.ingest_delivery(&delivery, None).await.map_err(|error| {
        match error.as_engine_error() {
            Some(engine) if awaits_own_change(engine) => NostrError::OwnChangeUnresolved,
            _ => map_mls_err(error),
        }
    })?;
    // Only this Welcome's own join: the first batch after an open also
    // hands out every join MDK still holds unacknowledged, a repeat's
    // among them.
    if matches!(accepted.outcome, IngestOutcome::Processed) {
        for event in &accepted.effects.events {
            if let GroupEvent::GroupJoined {
                group_id,
                via_welcome,
                ..
            } = event
            {
                if via_welcome == &id {
                    state.replaced(rx, host, group_id, &listed);
                }
            }
        }
    }
    state.fold(rx, host, &accepted.effects);
    crate::relay::fanout::reroute_named(&**rx, host, &[], &accepted.effects);
    if accepted.deferred_ratchet_tree_welcome.is_some() {
        return Ok(WelcomeAcceptance::NeedsNewInvite);
    }
    Ok(match accepted.outcome {
        IngestOutcome::Ignored {
            category: InputRejectionCategory::Duplicate,
        } => match live_group_joined_by(rx, host, &id) {
            Some(group_id) => WelcomeAcceptance::AlreadyJoined {
                group_id,
                effects: Box::new(accepted.effects),
            },
            None => WelcomeAcceptance::NeedsNewInvite,
        },
        IngestOutcome::Ignored { .. } => WelcomeAcceptance::NeedsNewInvite,
        IngestOutcome::LocalState {
            state: LocalIngestState::RejoinConfirmationRequired,
        } => WelcomeAcceptance::RejoinConfirmationRequired,
        _ => WelcomeAcceptance::Ingested(Box::new(accepted)),
    })
}

/// Whether MDK refused a join for a change of this device's own that is still
/// being resolved. MDK names the state in fixed strings of a typed error
/// (tracker `T-JOIN-REFUSAL-STATE`): `ActiveMember` is a commit staged on the
/// copy, and is also what a confirmation whose copy moved on is refused with,
/// so a caller that confirms reads the circle's epoch state beside it. The
/// quarantine that lasts until the next open is not one of them.
pub fn awaits_own_change(error: &EngineError) -> bool {
    matches!(
        error,
        EngineError::InvalidTransition(refused) if refused.to == "JoinWelcome"
            && matches!(refused.from, "ActiveMember" | "PendingPublish" | "Merging")
    )
}

/// Joins the circle a held Welcome offers in place of the copy this device
/// still holds, on the user's confirmation with the token they were shown.
///
/// MDK checks the token again in the replacement's own transaction. In the
/// same hold, what the replaced copy left to send ends, and so do the pager's
/// hold on its commits ([`ReceiveState::forget_held_commits`]) and this
/// session's catch-up with the circle. MDK announces the join only in a later
/// batch, so nothing that reads a `GroupJoined` can do either.
///
/// # Errors
///
/// MDK's, typed — a token of another branch, a Welcome that is gone, or the
/// runtime's — with nothing ended: matched by the caller, never formatted.
pub async fn confirm_rejoin(
    rx: &mut Receive<'_>,
    host: &SessionHost,
    state: &ReceiveState,
    welcome: &MessageId,
    token: &[u8],
) -> SessionResult<GroupId> {
    let listed = ListedBeforeJoin::read(rx, host);
    let group = rx.confirm_group_rejoin(welcome, token).await?;
    state.replaced(rx, host, &group, &listed);
    Ok(group)
}

/// What this device held to send, listed in a join's own hold before the
/// join: what a join may replace. No `Debug`: records of group traffic.
struct ListedBeforeJoin {
    outbound: Vec<OutboundFanout>,
    transport: Vec<DurableTransportFanout>,
    welcomes: Vec<(GroupId, TransportMessage)>,
}

impl ListedBeforeJoin {
    /// Read in `rx`, before its join. A list that cannot be read is empty:
    /// nothing is ended that was not listed.
    fn read(rx: &mut Receive<'_>, host: &SessionHost) -> Self {
        let listed = (
            host.store().list_outbound_fanouts(),
            host.store().list_group_transport_fanouts(),
            rx.local(None, |rt| rt.outstanding_welcome_deliveries()),
        );
        if listed.0.is_err() || listed.1.is_err() || listed.2.is_err() {
            log::warn!("[Receive] what a join may replace could not all be listed");
        }
        Self {
            outbound: listed.0.unwrap_or_default(),
            transport: listed.1.unwrap_or_default(),
            welcomes: listed.2.unwrap_or_default(),
        }
    }
}

/// Ends what `group`'s replaced copy left to send: a join over a copy
/// keeps its records (MDK's replacement clears only its live MLS state), and
/// what they would send — a commit, a proposal, a location, a Welcome —
/// belongs to a branch the circle no longer has. Only what `listed` holds,
/// read in the same hold before the join: nothing the join, or anything
/// after it, wrote. A record that cannot be ended is left to the runtime's
/// own end of a group that is gone (tracker T-REPLACED-COPY).
fn end_replaced_copy(
    rx: &mut Receive<'_>,
    host: &SessionHost,
    group: &GroupId,
    listed: &ListedBeforeJoin,
) {
    let mut welcomes_ended = false;
    for row in listed
        .outbound
        .iter()
        .filter(|row| row.group_id() == Some(group))
    {
        if host
            .store()
            .delete_outbound_fanout(row.message_id())
            .is_ok()
        {
            welcomes_ended |= !row.pending_post_confirmation_welcomes().is_empty();
        }
    }
    for record in listed
        .transport
        .iter()
        .filter(|record| record.group_id.as_ref() == Some(group))
    {
        let _ = host.store().delete_transport_fanout(&record.id);
    }
    for (_, welcome) in listed.welcomes.iter().filter(|(owed, _)| owed == group) {
        if rx
            .local(Some(group), |rt| rt.withdraw_welcome(&welcome.id))
            .is_ok()
        {
            welcomes_ended = true;
        }
    }
    if welcomes_ended {
        host.notes().clear(group, ChangeNote::WelcomeOwed);
    }
}

/// The circle the Welcome `welcome` joined, while this device holds it as a
/// live member.
fn live_group_joined_by(
    rx: &Receive<'_>,
    host: &SessionHost,
    welcome: &MessageId,
) -> Option<GroupId> {
    let group_id = host.store().get_message(welcome).ok()?.group_id;
    rx.group_record(&group_id)
        .is_ok_and(|group| !group.is_terminal() && !group.unrecoverable)
        .then_some(group_id)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicU64;

    use cgka_traits::app_event::MarmotAppEvent;
    use cgka_traits::engine::{GroupMemberLeaf, KeyPackage, SendIntent};
    use cgka_traits::group::ProtocolProfile;
    use cgka_traits::ingest::DeferralLineage;
    use cgka_traits::{SystemWallClock, Timestamp, TransportEndpoint};
    use nostr::prelude::{
        EventBuilder, FinalizeEvent, FinalizeUnsignedEvent, Keys, Tag, UnsignedEvent,
    };

    use super::super::epoch_stall::{
        EpochStallEvidence, EPOCH_STALL_BACKFILL_THRESHOLD, EPOCH_STALL_ESCALATION_ARM_THRESHOLD,
        EPOCH_STALL_FRUITLESS_COMPLETION_THRESHOLD, EPOCH_STALL_WEDGE_REARM_INTERVAL_MS,
    };
    use super::super::host::tests::{
        found, found_at, Clocks, HandUptime, Party, WallAhead, CIRCLE,
    };
    use super::super::ledger_test_support;
    use super::*;
    use crate::relay::fanout::DriveMode;
    use crate::relay::runtime_transport::CircleRoute;
    use crate::relay::scripted_relay::ScriptedRelay;

    fn a_state() -> ReceiveState {
        ReceiveState::new(
            Arc::new(SystemWallClock),
            Arc::new(marmot_session::SystemMonotonicClock::default()),
        )
    }

    fn endpoints(relays: &[&ScriptedRelay]) -> Vec<TransportEndpoint> {
        relays
            .iter()
            .map(|relay| TransportEndpoint(relay.url().to_owned()))
            .collect()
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

    /// Alice's circle on `relay`, Bob invited to it through `inbox`; the
    /// gift wrap is the inbox relay's one event.
    async fn bob_invited(alice: &Party, bob: &Party) -> (ScriptedRelay, GroupId, VerifiedEvent) {
        bob_invited_at(alice, bob, CIRCLE).await
    }

    /// [`bob_invited`], to a circle routed by `routing_id`.
    async fn bob_invited_at(
        alice: &Party,
        bob: &Party,
        routing_id: [u8; 32],
    ) -> (ScriptedRelay, GroupId, VerifiedEvent) {
        let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
        let invited = key_package(bob, &inbox).await;
        alice
            .host
            .routing()
            .set_inbox(bob.id(), endpoints(&[&inbox]));
        let group = found_at(alice, routing_id, &[&relay], vec![invited]).await;
        let wraps = inbox.published();
        assert_eq!(wraps.len(), 1, "premise: one Welcome reached the inbox");
        (relay, group, VerifiedEvent::from_pool(wraps[0].clone()))
    }

    /// Bob's acceptance of `wrap`, in a hold of its own.
    async fn accepted(
        bob: &Party,
        state: &ReceiveState,
        wrap: &VerifiedEvent,
    ) -> WelcomeAcceptance {
        let mut rx = bob
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        let accepted = accept_welcome(&mut rx, &bob.host, state, wrap).await;
        drop(rx);
        accepted.unwrap_or_else(|_| panic!("the Welcome is handed to the runtime"))
    }

    /// `party`'s self-update of `group`, as `relay` was sent it.
    async fn a_commit(party: &Party, relay: &ScriptedRelay, group: &GroupId) -> Event {
        let before = relay.published().len();
        let mut drive = party.host.drive().await.expect("a hold");
        let sent = drive
            .send(SendIntent::SelfUpdate {
                group_id: group.clone(),
            })
            .await;
        assert!(matches!(sent, Ok(Ok(_))), "the commit is sent");
        drop(drive);
        let published = relay.published();
        assert_eq!(published.len(), before + 1);
        published[before].clone()
    }

    /// `party`'s application message in `group`, as `relay` was sent it.
    async fn a_message(party: &Party, relay: &ScriptedRelay, group: &GroupId) -> Event {
        let before = relay.published().len();
        let payload = MarmotAppEvent::new(
            party.hex(),
            party.host.clocks().0.now().0,
            u64::from(KIND_LOCATION_UPDATE),
            vec![],
            "{}".to_owned(),
        )
        .encode()
        .expect("a payload");
        let mut rx = party
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        let sent =
            crate::nostr::mls::send_location(&mut rx, &party.host, CIRCLE, group, payload).await;
        drop(rx);
        assert!(matches!(sent, Ok(Ok(_))), "the message is sent");
        let published = relay.published();
        assert_eq!(published.len(), before + 1);
        published[before].clone()
    }

    /// A wall clock `behind` seconds behind the system's, which a test moves.
    struct WallBehind(AtomicU64);

    impl WallClock for WallBehind {
        fn now(&self) -> Timestamp {
            Timestamp(SystemWallClock.now().0 - self.0.load(Ordering::Acquire))
        }

        fn now_ms(&self) -> u64 {
            SystemWallClock.now_ms() - self.0.load(Ordering::Acquire) * 1_000
        }
    }

    /// A party whose convergence clock moves only when a test moves it.
    fn still_convergence() -> (Arc<cgka_engine::ManualConvergenceClock>, Party) {
        still_convergence_on(Arc::new(SystemWallClock))
    }

    /// [`still_convergence`], on the wall clock `wall`.
    fn still_convergence_on(
        wall: Arc<dyn WallClock>,
    ) -> (Arc<cgka_engine::ManualConvergenceClock>, Party) {
        let convergence = Arc::new(cgka_engine::ManualConvergenceClock::new(
            0,
            SystemWallClock.now_ms(),
        ));
        let party = Party::open().closed().opened_with(Clocks {
            wall,
            convergence: Some(convergence.clone()),
            ..Clocks::default()
        });
        (convergence, party)
    }

    /// Lets `group`'s convergence pass close and advances it: what `party`
    /// took in is applied.
    async fn settle(
        party: &Party,
        convergence: &cgka_engine::ManualConvergenceClock,
        group: &GroupId,
    ) {
        convergence.advance_ms(2 * cgka_engine::canonicalization::V1_SETTLEMENT_QUIESCENCE_MS);
        let mut rx = party
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        assert!(matches!(
            a_state()
                .advance(&mut rx, &party.host, group, DEFERRED_PEEL_DRAIN_BUDGET)
                .await,
            Ok(Ok(_))
        ));
    }

    /// Stall evidence kept as a circle store keeps it, across a restart.
    #[derive(Default)]
    struct KeptEvidence(Mutex<HashMap<GroupId, EpochStallEvidence>>);

    impl StallEvidence for KeptEvidence {
        fn stall_evidence(&self) -> Vec<(GroupId, EpochStallEvidence)> {
            self.0
                .lock()
                .unwrap()
                .iter()
                .map(|(group, evidence)| (group.clone(), *evidence))
                .collect()
        }

        fn keep_stall_evidence(&self, group_id: &GroupId, evidence: EpochStallEvidence) -> bool {
            self.0.lock().unwrap().insert(group_id.clone(), evidence);
            true
        }

        fn forget_stall_evidence(&self, group_id: &GroupId) {
            self.0.lock().unwrap().remove(group_id);
        }
    }

    // ── The stall detector's inputs ───────────────────────────────────────────

    /// MDK's rules for what an ingest answer tells the stall detector: a
    /// deferral of EITHER lineage is evidence the circle fell behind (a fork
    /// that never resolves is the wedge that most needs reporting,
    /// `marmot-app/src/client/sync.rs`), a want of room arms at once, a
    /// buffered answer only lands the epoch, and an answer that names no
    /// circle tells it nothing.
    #[test]
    fn a_contested_fork_deferral_still_counts() {
        let group = GroupId::new(vec![7; 16]);
        for lineage in [DeferralLineage::Uncontested, DeferralLineage::ContestedFork] {
            assert_eq!(
                stall_input(&IngestOutcome::TransportDeferred {
                    group_id: group.clone(),
                    lineage,
                }),
                Some((&group, StallInput::Undecryptable)),
                "a deferral of lineage {lineage:?} is stall evidence"
            );
        }
        assert_eq!(
            stall_input(&IngestOutcome::ResourceRefused {
                group_id: group.clone(),
                resource: InboundResourceLimit::TransportDeferredCapacity,
            }),
            Some((&group, StallInput::Refused))
        );
        assert_eq!(
            stall_input(&IngestOutcome::Buffered {
                group_id: group.clone(),
                epoch: EpochId(3),
            }),
            Some((&group, StallInput::Landing))
        );
        assert_eq!(stall_input(&IngestOutcome::Processed), None);
    }

    /// A row the engine retired for its retry or residence budget had its
    /// whole try: it is no fresh gap and arms nothing (MDK's own rule,
    /// `marmot-app/src/client/history_recovery/epoch_backfill.rs:103-111`),
    /// though it is still owed its refetch.
    #[test]
    fn a_row_retired_for_its_budget_only_lands_the_epoch() {
        let group = GroupId::new(vec![7; 16]);
        for resource in [
            InboundResourceLimit::TransportDeferredRetryBudget,
            InboundResourceLimit::TransportDeferredResidenceBudget,
        ] {
            assert_eq!(
                stall_input(&IngestOutcome::ResourceRefused {
                    group_id: group.clone(),
                    resource,
                }),
                Some((&group, StallInput::Landing)),
                "a {resource:?} retirement armed the detector"
            );
        }
    }

    /// A circle whose relays confirmed three fruitless walks reads `Stalled`
    /// even when its arm run escalated first: three refusals each re-armed by
    /// an owing walk raise MDK's one report off the arm count, and a minted
    /// flood can drive exactly that. The report itself is still made once.
    #[test]
    fn three_fruitless_walks_name_a_circle_stalled_after_its_arm_run_escalated() {
        let state = a_state();
        let circle = GroupId::new(vec![0x5e; 32]);
        let now_ms = 1_700_000_000_000;
        let mut escalated = false;
        for arm in 1..=EPOCH_STALL_ESCALATION_ARM_THRESHOLD {
            let decision =
                state
                    .stall()
                    .observe_resource_refusal(circle.clone(), EpochId(7), now_ms);
            escalated |= matches!(decision, BackfillDecision::ArmAndEscalate { .. });
            assert!(decision.arms_backfill(), "refusal {arm} did not arm");
            state.history_walk_settled(&circle, true);
        }
        assert!(escalated, "premise: the arm run escalated");
        for _ in 0..EPOCH_STALL_FRUITLESS_COMPLETION_THRESHOLD {
            assert!(
                !state.stalled(&circle),
                "a circle read Stalled before its walks earned it"
            );
            state.history_walk_settled(&circle, false);
        }
        assert!(
            state.stalled(&circle),
            "a circle whose arm run escalated first was never named Stalled",
        );
        assert!(
            state
                .stall()
                .observe_fruitless_completion([&circle])
                .is_empty(),
            "the run reported twice",
        );
    }

    /// Only a full deferred store arms the detector, whether the ingest
    /// answers it or a refusal event reports it; a row retired for its retry
    /// or residence budget arms nothing, and every refused row is still owed
    /// its refetch.
    #[tokio::test(flavor = "multi_thread")]
    async fn only_a_full_deferred_store_arms_and_every_refusal_is_owed_its_refetch() {
        let alice = Party::open();
        let relay = ScriptedRelay::start();
        let group = found(&alice, &[&relay], vec![]).await;
        let state = a_state();
        let mut rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
        let answer = |outcome, events| AccountIngestEffects {
            outcome,
            left_object_unpersisted: false,
            effects: AccountDeviceEffects {
                events,
                ..AccountDeviceEffects::default()
            },
            deferred_ratchet_tree_welcome: None,
        };
        let refused_event = |seed: u8, resource| GroupEvent::TransportObjectResourceRefused {
            group_id: group.clone(),
            message_id: MessageId::new(vec![seed; 32]),
            resource,
        };
        let id = MessageId::new(vec![0x99; 32]);
        for (seed, resource) in [
            (1, InboundResourceLimit::TransportDeferredRetryBudget),
            (2, InboundResourceLimit::TransportDeferredResidenceBudget),
        ] {
            let ingested = answer(
                IngestOutcome::ResourceRefused {
                    group_id: group.clone(),
                    resource,
                },
                vec![refused_event(seed, resource)],
            );
            state.observe_stall(&rx, SystemWallClock.now().0, &id, &ingested);
            state.fold(&mut rx, &alice.host, &ingested.effects);
        }
        assert_eq!(
            state.stall_arms_for_test(),
            0,
            "a row retired for its budget armed the detector"
        );
        let full = InboundResourceLimit::TransportDeferredCapacity;
        state.observe_stall(
            &rx,
            SystemWallClock.now().0,
            &id,
            &answer(IngestOutcome::Processed, vec![refused_event(3, full)]),
        );
        assert_eq!(
            state.stall_arms_for_test(),
            1,
            "a full store's refusal event did not arm"
        );
        assert!(state.take_stall_armed() && state.refused_range(&group).is_some());
        drop(rx);
        let fresh = a_state();
        let rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
        fresh.observe_stall(
            &rx,
            SystemWallClock.now().0,
            &id,
            &answer(
                IngestOutcome::ResourceRefused {
                    group_id: group.clone(),
                    resource: full,
                },
                vec![],
            ),
        );
        drop(rx);
        assert_eq!(
            fresh.stall_arms_for_test(),
            1,
            "a full store's answer did not arm"
        );
        // `assert!`, not `assert_eq!`: an id is never formatted (Security Rule 15).
        let owed = state.refused_redeliveries(&group, 8);
        assert!(
            owed.len() == 2
                && [1_u8, 2]
                    .iter()
                    .all(|seed| owed.contains(&EventId::from_byte_array([*seed; 32]))),
            "a row the engine let go was not owed its refetch",
        );
    }

    /// An object the engine lets go for want of room is owed its refetch
    /// (Security Rule 12), whatever ran out; the fold is what owes it.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_event_the_engine_lets_go_is_owed_its_refetch() {
        let alice = Party::open();
        let state = a_state();
        let circle = GroupId::new(vec![0x4c; 32]);
        let resources = [
            InboundResourceLimit::TransportDeferredCapacity,
            InboundResourceLimit::TransportDeferredRetryBudget,
            InboundResourceLimit::TransportDeferredResidenceBudget,
        ];
        let events = resources
            .iter()
            .enumerate()
            .map(
                |(seed, resource)| GroupEvent::TransportObjectResourceRefused {
                    group_id: circle.clone(),
                    message_id: MessageId::new(vec![u8::try_from(seed).unwrap() + 0x11; 32]),
                    resource: *resource,
                },
            )
            .collect();
        let mut rx = alice
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        state.fold(
            &mut rx,
            &alice.host,
            &AccountDeviceEffects {
                events,
                ..AccountDeviceEffects::default()
            },
        );
        drop(rx);
        // `assert!`, not `assert_eq!`: an id is never formatted (Security Rule 15).
        let owed = state.refused_redeliveries(&circle, 8);
        assert!(
            owed.len() == resources.len()
                && (0x11_u8..0x14).all(|seed| owed.contains(&EventId::from_byte_array([seed; 32]))),
            "an object the engine let go was not owed its refetch",
        );
        assert!(state.owes_refetch(&circle));
    }

    /// A passage that ends a stall run forgets the evidence stored for it, so
    /// a stall that ended does not come back with the next open. A
    /// convergence reorg can pass two epochs in one event: off the epoch the
    /// run armed at, and off the next.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_passage_that_ends_a_stall_run_forgets_its_stored_evidence() {
        let alice = Party::open();
        let storage = Arc::new(KeptEvidence::default());
        let circle = GroupId::new(vec![0x4d; 32]);
        assert!(storage.keep_stall_evidence(
            &circle,
            EpochStallEvidence {
                stalled_epoch: 10,
                fruitless_completions: 3,
                fruitless_reported: true,
                last_arm_at_ms: 1_700_000_000_000,
            },
        ));
        let open = || {
            let mut state = a_state();
            state.install_stall_evidence(storage.clone());
            state
        };
        let state = open();
        assert!(
            state.stalled(&circle),
            "premise: the stored stall is restored"
        );
        let mut rx = alice
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        state.fold(
            &mut rx,
            &alice.host,
            &AccountDeviceEffects {
                events: vec![GroupEvent::EpochChanged {
                    group_id: circle.clone(),
                    from: EpochId(10),
                    to: EpochId(12),
                }],
                ..AccountDeviceEffects::default()
            },
        );
        drop(rx);
        assert!(
            !state.stalled(&circle),
            "premise: the passage ended the run"
        );
        drop(state);
        assert!(
            storage.stall_evidence().is_empty(),
            "an ended run's evidence was kept"
        );
        assert!(
            !open().stalled(&circle),
            "a stall that ended came back with the next open"
        );
    }

    /// Bob, joined, with Alice's undecryptable messages past a commit he never
    /// saw: `EPOCH_STALL_BACKFILL_THRESHOLD` rows to retain. Alice's clock is
    /// behind while she invites, so the rows are no older than Bob's copy: an
    /// object that predates the copy's Welcome is no evidence (the test after
    /// these).
    async fn rows_past_a_missing_commit() -> (Party, GroupId, Vec<Event>) {
        let behind = Arc::new(WallBehind(AtomicU64::new(3_600)));
        let alice = Party::open().closed().opened_with(Clocks {
            wall: behind.clone(),
            ..Clocks::default()
        });
        let bob = Party::open();
        let (relay, group, wrap) = bob_invited(&alice, &bob).await;
        assert!(matches!(
            accepted(&bob, &a_state(), &wrap).await,
            WelcomeAcceptance::Ingested(_)
        ));
        route(&bob, &group, &[&relay]);
        behind.0.store(0, Ordering::Release);
        let _skipped = a_commit(&alice, &relay, &group).await;
        let mut rows = Vec::new();
        for _ in 0..EPOCH_STALL_BACKFILL_THRESHOLD {
            rows.push(a_message(&alice, &relay, &group).await);
        }
        (bob, group, rows)
    }

    /// `rows` taken in by a plane that only finishes, under `state`.
    async fn retained_by_a_finishing_plane(bob: &Party, state: &ReceiveState, rows: &[Event]) {
        let mut rx = bob
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        for row in rows {
            let taken = ingest(
                &mut rx,
                &bob.host,
                state,
                &VerifiedEvent::from_pool(row.clone()),
                TransportDeliveryPlane::Group,
                false,
            )
            .await;
            assert!(
                matches!(&taken, Ok(ScreenedIngest::Ingested(effects))
                    if matches!(effects.outcome, IngestOutcome::TransportDeferred { .. })),
                "premise: a row past the commit Bob never took in is retained"
            );
        }
        drop(rx);
    }

    /// What the runtime retained undecryptable is seen again after a restart
    /// only as duplicates, so the live feed never counts it: the seed does,
    /// at every full drive, so what a plane that only finishes retained after
    /// the state's first drive is counted too, and once at its epoch.
    #[tokio::test(flavor = "multi_thread")]
    async fn retained_undecryptable_rows_arm_at_the_next_full_drive_once_at_their_epoch() {
        let (bob, group, rows) = rows_past_a_missing_commit().await;

        // The state's first full drive seeds before anything was retained.
        let state = a_state();
        let mut rx = bob.host.receive(DriveMode::Full).await.expect("a hold");
        state.seed_stall_from_retained(&mut rx);
        drop(rx);
        retained_by_a_finishing_plane(&bob, &state, &rows).await;
        assert_eq!(state.stall_arms_for_test(), 0, "a finishing plane armed");
        let mut rx = bob.host.receive(DriveMode::Full).await.expect("a hold");
        state.seed_stall_from_retained(&mut rx);
        assert_eq!(
            state.stall_arms_for_test(),
            1,
            "rows a finishing plane retained after the first drive did not arm"
        );
        state.seed_stall_from_retained(&mut rx);
        assert_eq!(state.stall_arms_for_test(), 1, "an epoch was seeded twice");
        assert!(state.stall().has_signalled_at(
            &group,
            rx.group_record(&group)
                .map_or_else(|_| panic!("the circle is read"), |record| record.epoch)
        ));
        drop(rx);

        let bob = bob.reopened();
        let restarted = a_state();
        let mut rx = bob.host.receive(DriveMode::Full).await.expect("a hold");
        for row in &rows {
            assert!(ingest(
                &mut rx,
                &bob.host,
                &restarted,
                &VerifiedEvent::from_pool(row.clone()),
                TransportDeliveryPlane::Group,
                true,
            )
            .await
            .is_ok());
        }
        assert_eq!(
            restarted.stall_arms_for_test(),
            0,
            "a duplicate counted live"
        );
        restarted.seed_stall_from_retained(&mut rx);
        assert_eq!(
            restarted.stall_arms_for_test(),
            1,
            "a restart lost the evidence"
        );
    }

    /// Retained rows supply a circle's first arm at an epoch, never a paced
    /// re-arm: a circle the live feed armed at the epoch is not armed again
    /// by them, even once a paced re-arm would be due.
    #[tokio::test(flavor = "multi_thread")]
    async fn retained_undecryptable_rows_never_make_a_paced_rearm() {
        let (bob, group, rows) = rows_past_a_missing_commit().await;
        retained_by_a_finishing_plane(&bob, &a_state(), &rows).await;
        let armed = a_state();
        let mut rx = bob.host.receive(DriveMode::Full).await.expect("a hold");
        let at = rx
            .group_record(&group)
            .map_or_else(|_| panic!("the circle is read"), |record| record.epoch);
        let long_ago = SystemWallClock.now_ms() - 2 * EPOCH_STALL_WEDGE_REARM_INTERVAL_MS;
        assert!(armed
            .stall()
            .observe_resource_refusal(group.clone(), at, long_ago)
            .arms_backfill());
        armed.seed_stall_from_retained(&mut rx);
        drop(rx);
        assert_eq!(
            armed.stall_arms_for_test(),
            0,
            "retained rows made a paced re-arm"
        );
    }

    /// An undecryptable object that predates this copy's Welcome is history
    /// from before the join, not a gap: it lands the epoch and arms nothing,
    /// live or retained.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_object_older_than_the_copys_welcome_is_no_stall_evidence() {
        let (alice, bob) = (Party::open(), Party::open());
        let (relay, group, wrap) = bob_invited(&alice, &bob).await;
        assert!(matches!(
            accepted(&bob, &a_state(), &wrap).await,
            WelcomeAcceptance::Ingested(_)
        ));
        route(&bob, &group, &[&relay]);
        let _skipped = a_commit(&alice, &relay, &group).await;
        let mut rows = Vec::new();
        for _ in 0..EPOCH_STALL_BACKFILL_THRESHOLD {
            rows.push(a_message(&alice, &relay, &group).await);
        }
        let state = a_state();
        let mut rx = bob.host.receive(DriveMode::Full).await.expect("a hold");
        for row in &rows {
            assert!(
                matches!(
                    ingest(
                        &mut rx,
                        &bob.host,
                        &state,
                        &VerifiedEvent::from_pool(row.clone()),
                        TransportDeliveryPlane::Group,
                        true,
                    )
                    .await,
                    Ok(ScreenedIngest::Ingested(effects))
                        if matches!(effects.outcome, IngestOutcome::TransportDeferred { .. })
                ),
                "premise: a row past the commit Bob never took in is retained"
            );
        }
        state.seed_stall_from_retained(&mut rx);
        drop(rx);
        assert_eq!(
            state.stall_arms_for_test(),
            0,
            "history from before the join armed the detector"
        );
    }

    // ── The refused ledger a bare state keeps ─────────────────────────────────

    fn refused_ids(seeds: std::ops::Range<u16>) -> Vec<EventId> {
        seeds
            .map(|seed| {
                let mut bytes = [0u8; 32];
                bytes[..2].copy_from_slice(&seed.to_be_bytes());
                EventId::from_byte_array(bytes)
            })
            .collect()
    }

    #[test]
    fn a_bare_sessions_refused_id_backs_off_and_is_never_forgotten() {
        ledger_test_support::assert_a_refused_id_backs_off_and_is_never_forgotten(
            &InMemoryRefusedLedger::default(),
        );
    }

    #[test]
    fn a_bare_sessions_wholesale_refusal_makes_only_the_asked_wait() {
        ledger_test_support::assert_a_wholesale_refusal_makes_only_the_asked_wait(
            &InMemoryRefusedLedger::default(),
        );
    }

    #[test]
    fn a_bare_sessions_ledger_lets_no_id_be_minted_to_the_front_of_the_queue() {
        ledger_test_support::assert_no_id_can_be_minted_to_the_front_of_the_queue(
            &InMemoryRefusedLedger::default(),
        );
    }

    #[test]
    fn a_bare_sessions_ledger_leaves_nothing_waiting_on_a_clock_stepped_back() {
        ledger_test_support::assert_a_clock_stepped_back_leaves_nothing_waiting(
            &InMemoryRefusedLedger::default(),
        );
    }

    #[test]
    fn a_bare_sessions_owed_range_keeps_its_own_schedule() {
        ledger_test_support::assert_the_owed_range_keeps_its_own_schedule(
            &InMemoryRefusedLedger::default(),
        );
    }

    #[test]
    fn a_bare_sessions_refused_ledger_rotates_caps_and_never_drops_an_owed_id() {
        let ledger = InMemoryRefusedLedger::default();
        let circle = GroupId::new(vec![1; 32]);
        let cap = u16::try_from(MAX_REFUSED_IDS_PER_GROUP).unwrap();

        ledger.record(&circle, &refused_ids(0..3), 100);
        assert_eq!(ledger.owed(&circle, 2, 100), refused_ids(0..2));
        ledger.tried(&circle, &refused_ids(0..2), 200, false);
        assert_eq!(
            ledger.owed(&circle, 2, 200 + REFETCH_SPACING_BASE_SECS)[0],
            refused_ids(2..3)[0],
            "the id that waited longest goes first"
        );

        ledger.record(&circle, &refused_ids(3..cap + 2), 300);
        assert_eq!(
            ledger.owed(&circle, usize::MAX, i64::MAX).len(),
            MAX_REFUSED_IDS_PER_GROUP
        );
        assert!(
            ledger
                .owed_range(&circle)
                .is_some_and(|range| range.until_secs == 300),
            "the overflow is not owed as the history up to its refusal",
        );
        ledger.resolve(&circle, &refused_ids(0..cap));
        assert!(ledger.owed(&circle, usize::MAX, i64::MAX).is_empty());
    }

    #[test]
    fn a_bare_sessions_range_ends_only_when_a_whole_walk_owes_nothing() {
        ledger_test_support::assert_a_range_ends_only_when_a_whole_walk_owes_nothing(
            &InMemoryRefusedLedger::default(),
        );
    }

    #[test]
    fn a_bare_sessions_ledger_never_lets_a_stale_read_settle_a_later_range() {
        ledger_test_support::assert_a_stale_read_never_settles_a_later_range(
            &InMemoryRefusedLedger::default(),
        );
    }

    // ── Owed advances ─────────────────────────────────────────────────────────

    /// The open's recovery is owed once per state; an advance is owed once
    /// per naming, however often a group is named before a plane takes it.
    #[test]
    fn the_open_recovery_is_claimed_once_and_an_owed_advance_is_taken_once_per_naming() {
        let state = a_state();
        assert!(state.take_open_recovery(), "a fresh state owes it");
        assert!(
            !state.take_open_recovery(),
            "a second claim in the same state must be refused"
        );
        let (a, b) = (GroupId::new(vec![0xa1; 32]), GroupId::new(vec![0xb2; 32]));
        assert!(
            state.take_owed_advance().is_empty(),
            "nothing named, nothing owed"
        );
        state.owe_advance(&[a.clone(), b.clone()]);
        state.owe_advance(std::slice::from_ref(&a));
        assert_eq!(
            state.take_owed_advance(),
            vec![a, b.clone()],
            "a group named twice is owed one advance",
        );
        assert!(
            state.take_owed_advance().is_empty(),
            "a taken group is owed again only when named again"
        );
        state.owe_advance(std::slice::from_ref(&b));
        assert_eq!(
            state.take_owed_advance(),
            vec![b],
            "a group named again is owed again"
        );
    }

    /// A batch owes an advance to the runtime's pending set and to every
    /// group whose epoch it moved; an ingest also to the group its buffered
    /// or deferred answer names, which the runtime reports only as a cutoff.
    #[test]
    fn a_moved_epoch_and_a_held_answer_owe_their_group_an_advance() {
        let (pending, moved, held) = (
            GroupId::new(vec![1; 32]),
            GroupId::new(vec![2; 32]),
            GroupId::new(vec![3; 32]),
        );
        let effects = AccountDeviceEffects {
            pending_convergence: vec![pending.clone()],
            events: vec![GroupEvent::EpochChanged {
                group_id: moved.clone(),
                from: EpochId(1),
                to: EpochId(2),
            }],
            ..AccountDeviceEffects::default()
        };
        assert_eq!(
            groups_owing_advance(&effects),
            vec![pending.clone(), moved.clone()]
        );
        for outcome in [
            IngestOutcome::Buffered {
                group_id: held.clone(),
                epoch: EpochId(4),
            },
            IngestOutcome::TransportDeferred {
                group_id: held.clone(),
                lineage: DeferralLineage::Uncontested,
            },
        ] {
            let ingested = AccountIngestEffects {
                outcome,
                left_object_unpersisted: false,
                effects: effects.clone(),
                deferred_ratchet_tree_welcome: None,
            };
            assert_eq!(
                groups_owing_service(&ingested),
                vec![pending.clone(), moved.clone(), held.clone()]
            );
        }
    }

    /// An idle circle owes nothing and wakes no plane; a convergence pass
    /// collecting what came in is waited for — within its settlement window,
    /// whatever else is due — and owes the circle an advance until it closes
    /// and is applied.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_collecting_pass_is_waited_for_and_an_idle_circle_wakes_nothing() {
        let (convergence, bob) = still_convergence();
        let alice = Party::open();
        let (relay, group, wrap) = bob_invited(&alice, &bob).await;
        assert!(matches!(
            accepted(&bob, &a_state(), &wrap).await,
            WelcomeAcceptance::Ingested(_)
        ));
        route(&bob, &group, &[&relay]);
        settle(&bob, &convergence, &group).await;
        let mut rx = bob.host.receive(DriveMode::Full).await.expect("a hold");
        for commits in [false, true] {
            assert_eq!(receive_retick_after(&mut rx, &group, commits), None);
        }
        assert!(
            !still_owes_advance(&mut rx, &group),
            "an idle circle owes an advance"
        );
        drop(rx);

        let commit = a_commit(&alice, &relay, &group).await;
        let state = a_state();
        let mut rx = bob.host.receive(DriveMode::Full).await.expect("a hold");
        let Ok(ScreenedIngest::Ingested(buffered)) = ingest(
            &mut rx,
            &bob.host,
            &state,
            &VerifiedEvent::from_pool(commit),
            TransportDeliveryPlane::Group,
            true,
        )
        .await
        else {
            panic!("the commit is not taken in");
        };
        assert!(
            matches!(buffered.outcome, IngestOutcome::Buffered { .. })
                && groups_owing_service(&buffered).contains(&group),
            "a buffered commit owed its circle no advance"
        );
        let window = std::time::Duration::from_millis(
            cgka_engine::canonicalization::V1_SETTLEMENT_QUIESCENCE_MS,
        );
        assert!(
            receive_retick_after(&mut rx, &group, true).is_some_and(|after| after <= window),
            "a collecting pass was not waited for"
        );
        assert!(still_owes_advance(&mut rx, &group));
        drop(rx);
        settle(&bob, &convergence, &group).await;
        let mut rx = bob.host.receive(DriveMode::Full).await.expect("a hold");
        assert!(
            !still_owes_advance(&mut rx, &group),
            "an applied pass still owed"
        );
        assert_eq!(receive_retick_after(&mut rx, &group, true), None);
    }

    // ── Ordering a stored batch ───────────────────────────────────────────────

    fn at(secs: u64, content: &str) -> Event {
        EventBuilder::new(Kind::Custom(KIND_GROUP_MESSAGE), content)
            .custom_created_at(nostr::prelude::Timestamp::from_secs(secs))
            .finalize(&Keys::generate())
            .expect("signed")
    }

    /// Ascending `(created_at, id)`, then every current-epoch proposal ahead
    /// of the rest in its sorted order: a commit never meets the engine
    /// before the proposal it commits (T-COMMIT-BEFORE-PROPOSAL).
    #[test]
    fn current_epoch_proposals_go_first_and_the_rest_keep_their_sorted_order() {
        let events = vec![
            at(5, "c5"),
            at(4, "p4"),
            at(1, "c1"),
            at(3, "p3"),
            at(2, "o2"),
        ];
        let classes = vec![
            IngestClass::Commit,
            IngestClass::Proposal,
            IngestClass::Commit,
            IngestClass::Proposal,
            IngestClass::Other,
        ];
        let order: Vec<String> = ordered(classes, events)
            .into_iter()
            .map(|(_, event)| event.content)
            .collect();
        assert_eq!(order, ["p3", "p4", "c1", "o2", "c5"]);
    }

    /// A commit is classified at the epoch it meets, in the hold that takes
    /// it in; a batch whose classification panics comes back as given, every
    /// event `Other`, nothing dropped.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_commit_is_classified_at_the_epoch_it_meets_and_a_panic_fails_open() {
        let (alice, bob) = (Party::open(), Party::open());
        let (relay, group, wrap) = bob_invited(&alice, &bob).await;
        let state = a_state();
        assert!(matches!(
            accepted(&bob, &state, &wrap).await,
            WelcomeAcceptance::Ingested(_)
        ));
        let commit = a_commit(&alice, &relay, &group).await;
        let garbage = at(commit.created_at.as_secs() + 1, "!!!!");
        let mut rx = bob
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        let classes: Vec<IngestClass> = order_for_ingest(
            &mut rx,
            &state,
            &group,
            vec![garbage.clone(), commit.clone()],
        )
        .into_iter()
        .map(|(class, _)| class)
        .collect();
        assert_eq!(classes, [IngestClass::Commit, IngestClass::Other]);

        let panics = at(1, ORDER_PANIC_FOR_TEST);
        let given = vec![garbage, panics, commit];
        let ordered = order_for_ingest(&mut rx, &state, &group, given.clone());
        drop(rx);
        assert!(
            ordered
                .iter()
                .all(|(class, _)| *class == IngestClass::Other)
                && ordered
                    .iter()
                    .map(|(_, event)| event.id)
                    .eq(given.iter().map(|e| e.id)),
            "a classification that panicked did not fail open"
        );
    }

    // ── The screen ────────────────────────────────────────────────────────────
    //
    // These pin the CLASSIFICATION boundary at its source: exactly which
    // inputs `ingest` may screen out before the engine, and — just as
    // importantly — which it may not.

    /// A signed `kind:445` routed at `h`, minted by a throwaway key that
    /// belongs to no member — what any observer of a circle's public `#h` can
    /// produce.
    fn signed_445(tags: Vec<Tag>, content: &str) -> Event {
        EventBuilder::new(Kind::Custom(KIND_GROUP_MESSAGE), content)
            .tags(tags)
            .finalize(&Keys::generate())
            .expect("sign 445")
    }

    fn h_tag(hex_value: &str) -> Tag {
        Tag::parse(["h", hex_value]).expect("h tag")
    }

    /// `event` through the screen and, if it passes, the runtime.
    async fn screened(party: &Party, event: &Event) -> Result<ScreenedIngest, NostrError> {
        screened_by(party, &a_state(), event).await
    }

    /// [`screened`] under `state`.
    async fn screened_by(
        party: &Party,
        state: &ReceiveState,
        event: &Event,
    ) -> Result<ScreenedIngest, NostrError> {
        let mut rx = party
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        let screened = ingest(
            &mut rx,
            &party.host,
            state,
            &VerifiedEvent::from_pool(event.clone()),
            TransportDeliveryPlane::Group,
            false,
        )
        .await;
        drop(rx);
        screened
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_duplicate_routing_tag_is_screened_as_malformed() {
        // The cheapest reachable shape, and the reason this classification
        // exists: `#h` matches an event carrying MORE than one `h` tag, so a
        // conformant relay delivers this to a victim subscribed on the first
        // one. The peeler DTO then refuses it ("exactly one h tag"), before
        // the engine and before any key material is touched.
        let party = Party::open();
        let ev = signed_445(
            vec![
                h_tag(&hex::encode([0xAAu8; 32])),
                h_tag(&hex::encode([0x11u8; 32])),
            ],
            "b3BhcXVl",
        );
        assert!(
            matches!(
                screened(&party, &ev).await,
                Ok(ScreenedIngest::RejectedBeforeAuth(
                    PreAuthRejection::Malformed
                ))
            ),
            "an envelope the pure pre-engine parse cannot read is a \
             PRE-AUTHENTICATION rejection, not an un-applied message"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn every_pre_engine_parse_failure_is_screened_as_malformed() {
        // The full set the parse can reject, so a future peeler bump that
        // adds one is not silently split across the two classifications.
        // Each of these is an envelope-shape judgement: no ciphertext, no key
        // material.
        let party = Party::open();
        let good_h = hex::encode([0xAAu8; 32]);
        let cases: Vec<(&str, Event)> = vec![
            ("no h tag at all", signed_445(vec![], "b3BhcXVl")),
            (
                "two h tags",
                signed_445(
                    vec![h_tag(&good_h), h_tag(&hex::encode([1u8; 32]))],
                    "b3BhcXVl",
                ),
            ),
            (
                "valueless h tag",
                signed_445(vec![Tag::parse(["h"]).expect("bare h")], "b3BhcXVl"),
            ),
            (
                "h tag of the wrong width",
                signed_445(vec![h_tag("abcd")], "b3BhcXVl"),
            ),
            (
                "h tag that is not hex",
                signed_445(vec![h_tag(&"z".repeat(64))], "b3BhcXVl"),
            ),
            (
                // The INNER location kind, worn as an OUTER event kind: the
                // transport carries 445 (and the gift wrap), nothing else, so
                // a rumor kind escaping onto a relay is screened before the
                // engine.
                "a kind the transport does not carry",
                EventBuilder::new(Kind::Custom(KIND_LOCATION_UPDATE), "hi")
                    .tags(vec![h_tag(&good_h)])
                    .finalize(&Keys::generate())
                    .expect("sign the inner kind as an outer event"),
            ),
        ];
        for (label, ev) in cases {
            assert!(
                event_to_transport_message(&ev).is_err(),
                "precondition: `{label}` must really fail the pre-engine parse, \
                 or the assertion below proves nothing",
            );
            assert!(
                matches!(
                    screened(&party, &ev).await,
                    Ok(ScreenedIngest::RejectedBeforeAuth(
                        PreAuthRejection::Malformed
                    ))
                ),
                "`{label}` must be screened as Malformed",
            );
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_parseable_envelope_reaches_the_engine_and_is_never_screened() {
        // THE BOUNDARY, at its source: the screen is a function of the
        // ENVELOPE alone. This event's `content` is not base64 — garbage to
        // the engine — but the pre-engine parse never looks at `content`, so
        // nothing here may be screened. Whatever the engine then makes of it
        // is an engine disposition, and the cursor planes must keep holding
        // on it.
        let party = Party::open();
        let ev = signed_445(
            vec![h_tag(&hex::encode([0xAAu8; 32]))],
            "!!!!not-base64!!!!",
        );
        assert!(
            event_to_transport_message(&ev).is_ok(),
            "precondition: the ENVELOPE is well-formed — only its content is \
             junk — so any failure this event produces is the engine's"
        );
        assert!(
            matches!(screened(&party, &ev).await, Ok(ScreenedIngest::Ingested(_))),
            "a parseable envelope must reach the engine: only the pre-engine \
             parse may reject before authentication"
        );
    }

    /// The engine joins any Welcome it is handed: a gift wrap a relay sends a
    /// receive plane never reaches it, however well formed. It enters only
    /// through [`accept_welcome`], on the user's consent.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_gift_wrap_handed_to_a_receive_plane_never_reaches_the_engine() {
        let (alice, bob) = (Party::open(), Party::open());
        let (_relay, group, wrap) = bob_invited(&alice, &bob).await;
        assert!(
            event_to_transport_message(&wrap).is_ok(),
            "precondition: the wrap is a well-formed transport envelope"
        );
        assert!(matches!(
            screened(&bob, &wrap).await,
            Ok(ScreenedIngest::RejectedBeforeAuth(
                PreAuthRejection::Malformed
            ))
        ));
        assert!(
            bob.host.view(&group).is_none() && owed_joins(&bob.host).is_some_and(|j| j.is_empty()),
            "a gift wrap a relay sent joined a circle without the user's consent"
        );
    }

    /// Nothing is recorded where the NIP-77 pass reads what this device
    /// holds for a group the engine does not know, so a relay sending events
    /// under made-up routing ids grows no inventory.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_event_for_a_group_nobody_knows_is_not_recorded_for_negentropy() {
        let party = Party::open();
        let state = a_state();
        let (route, other) = ([0x5a; 32], [0x11; 32]);
        let stranger = signed_445(vec![h_tag(&hex::encode(route))], "b3BhcXVl");
        assert!(
            matches!(
                &screened_by(&party, &state, &stranger).await,
                Ok(ScreenedIngest::Ingested(effects)) if matches!(
                    effects.outcome,
                    IngestOutcome::Ignored {
                        category: InputRejectionCategory::UnknownGroup
                    }
                )
            ),
            "premise: the engine knows no such group"
        );
        assert!(
            reconciliation_inventory(&party.host, &route, SystemWallClock.now().0)
                .is_some_and(|held| held.is_empty())
        );
        assert!(!state.neg_memo().is_resolved(&route, &stranger.id));

        let refused = signed_445(
            vec![h_tag(&hex::encode(route)), h_tag(&hex::encode(other))],
            "b3BhcXVl",
        );
        assert!(matches!(
            screened_by(&party, &state, &refused).await,
            Ok(ScreenedIngest::RejectedBeforeAuth(_))
        ));
        assert_eq!(
            state.neg_memo().judged_routings(),
            0,
            "the screen judged an event no plane fetched for a routing"
        );
        state.neg_judge_refused(&route, &refused);
        let judged = {
            let memo = state.neg_memo();
            (
                memo.is_resolved(&route, &refused.id),
                memo.is_resolved(&other, &refused.id),
            )
        };
        assert_eq!(
            judged,
            (true, false),
            "a refused event is judged under the routing it was fetched for, and no other"
        );
    }

    /// An event naming any number of routing ids grows the NIP-77 memory by
    /// one routing at most: the many tags an outsider can sign cost nothing.
    #[test]
    fn an_event_with_many_routing_tags_is_judged_under_one_routing() {
        let state = a_state();
        let tags: Vec<Tag> = (0..200u8)
            .map(|seed| h_tag(&hex::encode([seed; 32])))
            .collect();
        let many = signed_445(tags, "bWFueQ");
        state.neg_judge_refused(&[7; 32], &many);
        assert_eq!(state.neg_memo().judged_routings(), 1);
    }

    /// An ingest the runtime answers with an error after the engine recorded
    /// the event is judged and recorded for the NIP-77 pass as one it
    /// answered: its refetch could only be a duplicate.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_event_recorded_before_its_ingest_erred_is_judged_for_negentropy() {
        use super::super::storage::{set_table_read_fault_for_test, StorageConfig};
        let alice = Party::open();
        let bob = Party::open();
        let (relay, group, wrap) = bob_invited(&alice, &bob).await;
        assert!(matches!(
            accepted(&bob, &a_state(), &wrap).await,
            WelcomeAcceptance::Ingested(_)
        ));
        route(&bob, &group, &[&relay]);
        let before = relay.published().len();
        let mut drive = bob.host.drive().await.expect("a hold");
        let left = drive
            .send(SendIntent::Leave {
                group_id: group.clone(),
            })
            .await;
        assert!(matches!(left, Ok(Ok(_))), "Bob's leave is sent");
        drop(drive);
        let proposal = relay.published()[before].clone();

        // Read by Alice's runtime after the engine took a valid proposal in.
        let key = StorageConfig::test_sqlcipher_key().expect("the test key");
        let table = "cgka_maintenance_obligations";
        set_table_read_fault_for_test(&alice.db_path(), &key, table, true).expect("set aside");
        let state = a_state();
        let taken = screened_by(&alice, &state, &proposal).await;
        set_table_read_fault_for_test(&alice.db_path(), &key, table, false).expect("put back");
        assert!(taken.is_err(), "premise: the runtime erred");
        assert!(
            alice
                .host
                .store()
                .has_processed_transport_id(&MessageId::new(proposal.id.to_bytes().to_vec()))
                .unwrap_or(false),
            "premise: after the engine recorded the event"
        );
        assert!(state.neg_memo().is_resolved(&CIRCLE, &proposal.id));
        assert!(
            reconciliation_inventory(&alice.host, &CIRCLE, SystemWallClock.now().0 + 1)
                .is_some_and(|held| held.contains(&proposal.id)),
            "an event the engine recorded before its ingest erred is fetched again by every pass"
        );
    }

    /// The engine's own answer that it kept no durable trace of an object
    /// leaves it owed: not taken in, so neither the pager's hold nor the
    /// NIP-77 pass lets it go.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_object_the_engine_left_unpersisted_is_not_taken_in() {
        let party = Party::open();
        let id = MessageId::new(vec![0x71; 32]);
        let answered = |left_object_unpersisted| -> AccountResult<AccountIngestEffects> {
            Ok(AccountIngestEffects {
                outcome: IngestOutcome::Buffered {
                    group_id: GroupId::new(vec![0x72; 32]),
                    epoch: EpochId(1),
                },
                left_object_unpersisted,
                effects: AccountDeviceEffects::default(),
                deferred_ratchet_tree_welcome: None,
            })
        };
        assert!(took_in(&party.host, &id, &answered(false)));
        assert!(!took_in(&party.host, &id, &answered(true)));
    }

    /// An event a circle took in is recorded for the NIP-77 pass under the
    /// routing it came by — a commit, which never expires — and a location,
    /// which expires, leaves no lasting trace there.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_commit_taken_in_is_recorded_for_negentropy_and_a_location_is_not() {
        let (convergence, bob) = still_convergence();
        let alice = Party::open();
        let (relay, group, wrap) = bob_invited(&alice, &bob).await;
        assert!(matches!(
            accepted(&bob, &a_state(), &wrap).await,
            WelcomeAcceptance::Ingested(_)
        ));
        route(&bob, &group, &[&relay]);
        let commit = a_commit(&alice, &relay, &group).await;
        let location = a_message(&alice, &relay, &group).await;
        let state = a_state();
        for event in [&commit, &location] {
            assert!(matches!(
                screened_by(&bob, &state, event).await,
                Ok(ScreenedIngest::Ingested(effects))
                    if !matches!(effects.outcome, IngestOutcome::Ignored { .. })
            ));
            // In memory, whatever it is: nothing of a location outlives
            // the process.
            assert!(
                state.neg_memo().is_resolved(&CIRCLE, &event.id),
                "an event the engine took in is fetched again by every pass"
            );
        }
        settle(&bob, &convergence, &group).await;
        let held = reconciliation_inventory(&bob.host, &CIRCLE, SystemWallClock.now().0 + 1)
            .expect("the inventory reads");
        assert!(
            held.contains(&commit.id) && !held.contains(&location.id),
            "the inventory holds the wrong events"
        );

        // An event the runtime took in before the inventory recorded it — a
        // store older than the inventory — is recorded when it comes again,
        // or every pass would fetch it again.
        let earlier = a_commit(&alice, &relay, &group).await;
        let mut rx = bob
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        let direct = delivery(
            rx.self_id(),
            event_to_transport_message(&earlier).expect("a message"),
            TransportDeliveryPlane::Group,
            &SystemWallClock,
        );
        assert!(rx.ingest_delivery(&direct, Some(&group)).await.is_ok());
        drop(rx);
        settle(&bob, &convergence, &group).await;
        let unrecorded = |id| {
            !reconciliation_inventory(&bob.host, &CIRCLE, SystemWallClock.now().0 + 1)
                .expect("the inventory reads")
                .contains(id)
        };
        assert!(unrecorded(&earlier.id), "premise: nothing recorded it");
        assert!(matches!(
            screened(&bob, &earlier).await,
            Ok(ScreenedIngest::Ingested(effects)) if matches!(
                effects.outcome,
                IngestOutcome::Ignored { category: InputRejectionCategory::Duplicate }
            )
        ));
        assert!(
            !unrecorded(&earlier.id),
            "a duplicate was left to be fetched again"
        );
    }

    // ── The one delivery ──────────────────────────────────────────────────────

    /// Haven's delivery names no relay and no circle: an echo of this
    /// device's own commit can then confirm nothing (a commit is confirmed on
    /// a relay's `OK` only, Security Rule 13.2), and no relay URL reaches the
    /// runtime's audit context (Rule 15).
    #[test]
    fn a_delivery_names_no_relay_and_no_circle() {
        let event = signed_445(vec![h_tag(&hex::encode(CIRCLE))], "b3BhcXVl");
        let message = event_to_transport_message(&event).expect("a message");
        for plane in [
            TransportDeliveryPlane::Group,
            TransportDeliveryPlane::AccountInbox,
        ] {
            let made = delivery(
                MemberId::new(vec![0xAB; 32]),
                message.clone(),
                plane,
                &SystemWallClock,
            );
            assert!(made.group_id_hint.is_none() && made.source.endpoint.is_none());
            assert!(made.source.subscription_id.is_none() && made.source.wire.is_none());
            assert_eq!(made.source.plane, plane);
            assert_eq!(made.source.transport.0, NOSTR_SOURCE);
        }
    }

    // ── Input fetched and not yet taken in ────────────────────────────────────

    /// A commit the pager held back holds its circle until an ingest takes
    /// it in — whichever plane makes it — or the engine's record shows one
    /// already did; live stored replay holds it until every REQ that held it
    /// released it.
    #[tokio::test(flavor = "multi_thread")]
    async fn input_fetched_and_not_taken_in_holds_its_circle_until_it_is_in() {
        let (convergence, bob) = still_convergence();
        let alice = Party::open();
        let (relay, group, wrap) = bob_invited(&alice, &bob).await;
        let state = a_state();
        assert!(matches!(
            accepted(&bob, &state, &wrap).await,
            WelcomeAcceptance::Ingested(_)
        ));
        route(&bob, &group, &[&relay]);
        let first = a_commit(&alice, &relay, &group).await;
        assert!(!state.holds_unread_input(&bob.host, &group));
        state.hold_pager_commits(&group, [&first.id]);
        assert!(state.holds_unread_input(&bob.host, &group));

        // Another state's plane takes it in and the circle's convergence
        // applies it: the engine's record releases the hold here.
        let other = a_state();
        let mut rx = bob
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        let taken = ingest(
            &mut rx,
            &bob.host,
            &other,
            &VerifiedEvent::from_pool(first.clone()),
            TransportDeliveryPlane::Group,
            false,
        )
        .await;
        drop(rx);
        assert!(taken.is_ok());
        settle(&bob, &convergence, &group).await;
        assert!(
            !state.holds_unread_input(&bob.host, &group),
            "a commit the engine records as taken in still held its circle"
        );

        // This state's own ingest releases what it held, whatever the engine
        // made of it: here a commit past one Bob never saw, which it can only
        // retain, so no record of it being processed exists.
        let _skipped = a_commit(&alice, &relay, &group).await;
        let second = a_commit(&alice, &relay, &group).await;
        state.hold_pager_commits(&group, [&second.id]);
        let mut rx = bob
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        let taken = ingest(
            &mut rx,
            &bob.host,
            &state,
            &VerifiedEvent::from_pool(second.clone()),
            TransportDeliveryPlane::Group,
            false,
        )
        .await;
        drop(rx);
        assert!(
            matches!(&taken, Ok(ScreenedIngest::Ingested(effects))
                if matches!(effects.outcome, IngestOutcome::TransportDeferred { .. })),
            "premise: a commit past one never seen is retained"
        );
        assert!(!state.holds_unread_input(&bob.host, &group));

        state.hold_live_replay(&group);
        state.hold_live_replay(&group);
        state.release_live_replay(&group);
        assert!(state.holds_unread_input(&bob.host, &group));
        state.release_live_replay(&group);
        assert!(!state.holds_unread_input(&bob.host, &group));
    }

    /// A commit the engine let go for want of room is not in: its hold stays.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_refused_commit_keeps_its_hold() {
        let party = Party::open();
        let state = a_state();
        let group = GroupId::new(vec![0x4c; 32]);
        let id = MessageId::new(vec![0x11; 32]);
        state.hold_pager_commits(&group, [&EventId::from_byte_array([0x11; 32])]);
        let refused: AccountResult<AccountIngestEffects> = Ok(AccountIngestEffects {
            outcome: IngestOutcome::ResourceRefused {
                group_id: group.clone(),
                resource: InboundResourceLimit::TransportDeferredCapacity,
            },
            left_object_unpersisted: true,
            effects: AccountDeviceEffects::default(),
            deferred_ratchet_tree_welcome: None,
        });
        assert!(!took_in(&party.host, &id, &refused));
        assert!(state.holds_unread_input(&party.host, &group));
    }

    // ── Invitations ───────────────────────────────────────────────────────────

    #[test]
    fn a_welcome_preview_carries_the_seal_author_as_canonical_hex() {
        let keys = Keys::generate();
        let sender = MemberId::new(keys.public_key().to_bytes().to_vec());
        assert_eq!(
            inviter_from_sender(Some(&sender)).expect("a real author previews"),
            keys.public_key().to_hex()
        );
    }

    #[test]
    fn a_welcome_with_no_usable_seal_author_is_refused_not_previewed_blank() {
        // The seal author is the ONLY thing a transient peel proves about an
        // invitation, and the anti-impersonation mitigation on the accept
        // screen is entirely that the user can check the inviter's npub
        // against what they were handed. A blank author would reach the FFI
        // as a blank npub — an unattributable request to share live
        // location, rendered beside an Accept button. A refusal the user can
        // act on is the weaker failure.
        for unusable in [
            None,
            Some(MemberId::new(Vec::new())),
            Some(MemberId::new(vec![0xAB; 16])),
        ] {
            assert_eq!(
                inviter_from_sender(unusable.as_ref()),
                Err(NotAnInvitation::NoInviter)
            );
        }
    }

    /// The preview opens the wrap and joins nothing; the accept joins, its
    /// join is held for the app until acknowledged, and a repeat of the
    /// accept — rows that never committed — names the circle already joined.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_previewed_welcome_joins_only_when_accepted_and_a_repeat_names_the_circle() {
        let (alice, bob) = (Party::open(), Party::open());
        let (relay, group, wrap) = bob_invited(&alice, &bob).await;
        let preview = preview_welcome(&bob.host, &wrap)
            .await
            .unwrap_or_else(|_| panic!("the Welcome previews"));
        assert!(
            preview.inviter_pubkey == alice.hex(),
            "the preview names the wrong inviter"
        );
        assert!(
            bob.host.view(&group).is_none() && !bob.host.is_held(),
            "the preview joined or held the session"
        );
        let commit = VerifiedEvent::from_pool(a_commit(&alice, &relay, &group).await);
        assert_eq!(
            preview_welcome(&bob.host, &commit).await.err(),
            Some(NotAnInvitation::Unreadable)
        );

        let state = a_state();
        let WelcomeAcceptance::Ingested(joined) = accepted(&bob, &state, &wrap).await else {
            panic!("the Welcome is not joined");
        };
        assert!(joined.effects.events.iter().any(
            |event| matches!(event, GroupEvent::GroupJoined { group_id, .. } if *group_id == group)
        ));
        let owed = owed_joins(&bob.host).expect("the joins read");
        assert!(owed.len() == 1 && owed[0].group_id == group);
        let mut rx = bob
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        acknowledge_outputs(&mut rx, &bob.host, &[owed[0].via_welcome.clone()]);
        drop(rx);
        assert!(
            owed_joins(&bob.host).is_some_and(|owed| owed.is_empty()),
            "an acknowledged join is handed out again"
        );

        assert!(
            matches!(
                accepted(&bob, &state, &wrap).await,
                WelcomeAcceptance::AlreadyJoined { group_id, .. } if group_id == group
            ),
            "a repeated accept did not name the circle it joined"
        );
    }

    // ── Locations ─────────────────────────────────────────────────────────────

    /// MDK's chat kind (`MARMOT_APP_EVENT_KIND_CHAT`), which Haven must never
    /// emit and does not read.
    const MDK_CHAT_KIND: u16 = 9;

    fn received(group_id: GroupId, sender: MemberId, payload: Vec<u8>) -> GroupEvent {
        GroupEvent::MessageReceived {
            group_id,
            message_id: MessageId::new(vec![0x5A; 32]),
            sender,
            sender_leaf_index: None,
            epoch: EpochId(4),
            payload,
            retention: None,
            authority: None,
            encrypted_media_secret: None,
        }
    }

    /// Content passes the gate VERBATIM, whether or not it parses as a
    /// `LocationMessage`: a peer on a newer content schema must still surface
    /// as a `Location` the caller advances past, not be re-classified by
    /// shape.
    #[test]
    fn location_result_from_message_received_extracts_inner_content() {
        let sender = MemberId::new(vec![0xAB; 32]);
        let inner = EventBuilder::new(Kind::Custom(KIND_LOCATION_UPDATE), r#"{"lat":1.5}"#)
            .finalize_unsigned(Keys::generate().public_key());
        let event = received(
            GroupId::new(vec![7, 7, 7]),
            sender.clone(),
            inner.as_json().into_bytes(),
        );
        match location_result_from_event(&event) {
            Some(LocationMessageResult::Location {
                sender_pubkey,
                content,
                epoch,
                ..
            }) => {
                assert_eq!(sender_pubkey, hex::encode(sender.as_slice()));
                assert!(content.contains("lat"));
                assert_eq!(epoch, 4);
            }
            other => panic!("expected Location, got {other:?}"),
        }
    }

    #[test]
    fn location_result_maps_state_and_join_events() {
        let gid = GroupId::new(vec![1]);
        assert!(matches!(
            location_result_from_event(&GroupEvent::EpochChanged {
                group_id: gid.clone(),
                from: EpochId(1),
                to: EpochId(2),
            }),
            Some(LocationMessageResult::GroupUpdate { .. })
        ));
        assert!(matches!(
            location_result_from_event(&GroupEvent::GroupJoined {
                group_id: gid.clone(),
                via_welcome: MessageId::new(vec![0xAA; 32]),
                welcomer: None,
                explicitly_confirmed: false,
                forwarded: cgka_traits::engine::ForwardedInvitation::default(),
            }),
            Some(LocationMessageResult::Joined { .. })
        ));
        assert!(matches!(
            location_result_from_event(&GroupEvent::GroupUnrecoverable {
                group_id: gid.clone(),
            }),
            Some(LocationMessageResult::Unrecoverable { .. })
        ));
        // A bookkeeping event with no location-visible meaning folds to None.
        assert!(location_result_from_event(&GroupEvent::GroupCreated { group_id: gid }).is_none());
    }

    #[test]
    fn a_revalidated_group_refreshes_the_circle() {
        // MDK re-adopts a commit a branch selection had withdrawn
        // (`GroupStateRevalidated`); the circle must refresh exactly as it
        // did for the withdrawal, or its roster stays on the losing branch.
        assert!(matches!(
            location_result_from_event(&GroupEvent::GroupStateRevalidated {
                group_id: GroupId::new(vec![3]),
                epoch: EpochId(4),
                revalidated_commit_id: MessageId::new(vec![0x6B; 32]),
            }),
            Some(LocationMessageResult::GroupUpdate { .. })
        ));
    }

    #[test]
    fn location_result_maps_recovery_events_to_group_update() {
        // Rule 13 resync: the hydrate-emitted PendingCommitRecovered and the
        // quarantine-retry GroupHydrationRecovered MUST surface a GroupUpdate
        // (drive a catch-up) — not fold to a dropped None.
        let gid = GroupId::new(vec![5, 5, 5]);
        assert!(matches!(
            location_result_from_event(&GroupEvent::PendingCommitRecovered {
                group_id: gid.clone(),
                recovered_epoch: EpochId(3),
            }),
            Some(LocationMessageResult::GroupUpdate { .. })
        ));
        assert!(matches!(
            location_result_from_event(&GroupEvent::GroupHydrationRecovered {
                group_id: gid.clone(),
                recovered_epoch: EpochId(3),
            }),
            Some(LocationMessageResult::GroupUpdate { .. })
        ));
        // A losing-branch rollback stays None (its EpochChanged /
        // GroupStateInvalidated sibling drives the refresh).
        assert!(location_result_from_event(&GroupEvent::CommitRolledBack {
            group_id: gid,
            invalidated_commit_id: MessageId::new(vec![1; 32]),
        })
        .is_none());
    }

    /// A copy of the circle ended or restored, and members whose leaves were
    /// removed, change who the circle is shared with: each refreshes it.
    #[test]
    fn a_copy_ended_or_restored_and_removed_leaves_refresh_the_circle() {
        let gid = GroupId::new(vec![6]);
        for event in [
            GroupEvent::LocalGroupCopyTerminated {
                group_id: gid.clone(),
                voluntary: false,
            },
            GroupEvent::LocalGroupCopyRestored {
                group_id: gid.clone(),
            },
            GroupEvent::GroupMemberLeavesRemoved {
                group_id: gid.clone(),
                epoch: EpochId(2),
                leaves: Vec::<GroupMemberLeaf>::new(),
                departed_members: vec![MemberId::new(vec![0xAB; 32])],
            },
        ] {
            assert!(
                matches!(
                    location_result_from_event(&event),
                    Some(LocationMessageResult::GroupUpdate { ref group_id }) if *group_id == gid
                ),
                "a roster change did not refresh the circle"
            );
        }
    }

    // `location_result_from_event` folds every authenticated inner app
    // message into `Location`. What varies — and what these pin — is whether
    // the inner CONTENT is carried through, because content is what becomes
    // a marker on the map. A foreign kind must yield the variant with EMPTY
    // content: the caller still learns a message arrived at this position (so
    // it advances past it), gets no error to show a user, and gets nothing
    // that can parse.

    /// The folded `Location` content, asserting the variant on the way
    /// through: a foreign kind must not collapse to `None`, which is how the
    /// planes spell "no message".
    fn folded_location_content(rumor: &UnsignedEvent) -> String {
        let event = received(
            GroupId::new(vec![7, 7, 7]),
            MemberId::new(vec![0xAB; 32]),
            rumor.as_json().into_bytes(),
        );
        match location_result_from_event(&event) {
            Some(LocationMessageResult::Location {
                sender_pubkey,
                content,
                group_id,
                epoch,
            }) => {
                // The caller's bookkeeping must survive the gate intact, or a
                // gated message would damage cursor/roster state on its way
                // past.
                assert_eq!(sender_pubkey, hex::encode([0xABu8; 32]));
                assert_eq!(group_id, GroupId::new(vec![7, 7, 7]));
                assert_eq!(epoch, 4);
                content
            }
            other => panic!("expected a Location result, got {other:?}"),
        }
    }

    /// A real serialized `LocationMessage` — the exact shape that renders a
    /// member marker.
    fn location_payload() -> String {
        crate::location::LocationMessage::new(52.370_216, 4.895_168)
            .to_string()
            .expect("serialize location")
    }

    fn parses_as_a_marker(content: &str) -> bool {
        serde_json::from_str::<crate::location::LocationMessage>(content).is_ok()
    }

    /// The inner event a Haven sender seals: the location kind, no tags.
    fn haven_rumor(content: String) -> UnsignedEvent {
        EventBuilder::new(Kind::Custom(KIND_LOCATION_UPDATE), content)
            .finalize_unsigned(Keys::generate().public_key())
    }

    #[test]
    fn a_location_update_rumor_is_folded_as_a_location() {
        let payload = location_payload();
        let content = folded_location_content(&haven_rumor(payload.clone()));
        assert_eq!(content, payload);
        assert!(
            parses_as_a_marker(&content),
            "the whole point of the kind: this one must reach the map"
        );
    }

    #[test]
    fn a_kind_9_rumor_wearing_the_location_hashtag_is_not_folded_as_a_location() {
        // Kind 9 WITH the `["t","location"]` hashtag is a chat message
        // whatever it carries: the hashtag is a sender-chosen tag any client
        // can lift a `#location` into, so it qualifies nothing.
        let payload = location_payload();
        let rumor = EventBuilder::new(Kind::Custom(MDK_CHAT_KIND), payload)
            .tags([Tag::hashtag("location")])
            .finalize_unsigned(Keys::generate().public_key());
        let content = folded_location_content(&rumor);
        assert!(
            content.is_empty() && !parses_as_a_marker(&content),
            "kind 9 wearing the hashtag must carry no content out of the gate"
        );
    }

    #[test]
    fn foreign_inner_events_never_carry_content_out_of_the_gate() {
        // Realistic co-member traffic in a shared Marmot group. The kind-9
        // row is a White Noise chat message, and its plaintext must not reach
        // the caller.
        let sender = Keys::generate().public_key();
        let cases = [
            (
                "White Noise chat message",
                EventBuilder::new(Kind::Custom(9), "hey").finalize_unsigned(sender),
            ),
            (
                "reaction",
                EventBuilder::new(Kind::Custom(7), "+").finalize_unsigned(sender),
            ),
            (
                "group system row",
                EventBuilder::new(Kind::Custom(1210), "{}").finalize_unsigned(sender),
            ),
            (
                "a kind-9 chat message wearing an unrelated hashtag",
                EventBuilder::new(Kind::Custom(9), "hey")
                    .tags([Tag::hashtag("nostr")])
                    .finalize_unsigned(sender),
            ),
        ];
        for (label, rumor) in cases {
            let content = folded_location_content(&rumor);
            assert!(
                content.is_empty(),
                "`{label}` must carry no content out of the gate, got {content:?}"
            );
        }
    }

    #[test]
    fn a_location_shaped_payload_under_a_foreign_kind_never_becomes_a_marker() {
        // `LocationMessage` carries no `deny_unknown_fields` (deliberately,
        // for wire compatibility), so without the kind gate ANY inner event
        // whose content happened to deserialize would render as a member
        // marker on the map.
        let payload = location_payload();
        assert!(
            parses_as_a_marker(&payload),
            "precondition: this payload really would render, or the \
             assertions below prove nothing"
        );
        let sender = Keys::generate().public_key();
        for kind in [7u16, 1210, 1, 25443] {
            let rumor =
                EventBuilder::new(Kind::Custom(kind), payload.clone()).finalize_unsigned(sender);
            let content = folded_location_content(&rumor);
            assert!(
                content.is_empty() && !parses_as_a_marker(&content),
                "a location-shaped payload at kind {kind} must not reach the map"
            );
        }
        // Including under the chat kind: that is a White Noise chat message,
        // not a Haven rumor.
        let chat =
            EventBuilder::new(Kind::Custom(MDK_CHAT_KIND), payload).finalize_unsigned(sender);
        assert!(folded_location_content(&chat).is_empty());
    }

    #[test]
    fn a_foreign_kind_carrying_the_location_hashtag_is_not_a_location() {
        // The hashtag qualifies NOTHING: read at all, it would open the exact
        // hole the kind gate closes — one sender-chosen tag admitting any
        // authenticated inner event to the map.
        let payload = location_payload();
        let sender = Keys::generate().public_key();
        for kind in [MDK_CHAT_KIND, 7u16, 1210, 25443] {
            let rumor = EventBuilder::new(Kind::Custom(kind), payload.clone())
                .tags([Tag::hashtag("location")])
                .finalize_unsigned(sender);
            let content = folded_location_content(&rumor);
            assert!(
                content.is_empty() && !parses_as_a_marker(&content),
                "kind {kind} wearing `[\"t\",\"location\"]` must carry no \
                 content out of the gate, got {content:?}"
            );
        }
    }

    #[test]
    fn inner_location_content_is_empty_for_garbage() {
        assert_eq!(inner_location_content(b"not json"), "");
        assert_eq!(inner_location_content(br#"{"no_content":1}"#), "");
        // Well-formed JSON, no kind field at all: the gate must fail closed
        // rather than default the kind in.
        assert_eq!(inner_location_content(br#"{"content":"x"}"#), "");
        // A kind that is not a number, and a tags field that is not an array.
        assert_eq!(
            inner_location_content(br#"{"kind":"25442","content":"x"}"#),
            ""
        );
        assert_eq!(
            inner_location_content(br#"{"kind":9,"tags":"location","content":"x"}"#),
            ""
        );
    }

    // ── A join that replaces a copy ──────────────────────────────────────────

    /// What Bob's copy of a circle he founded holds when it is replaced: the
    /// record of a location no relay answered, and the Welcome owed to Carol,
    /// whose inbox refuses it. Alice, an admin too, has removed him and
    /// invited him back, with `rejoin`.
    struct ReplacedCopy {
        relay: ScriptedRelay,
        carol_inbox: ScriptedRelay,
        group: GroupId,
        location: EventId,
        removal: Event,
        rejoin: VerifiedEvent,
        carol: String,
    }

    fn gift_wraps(inbox: &ScriptedRelay) -> Vec<Event> {
        inbox
            .published()
            .into_iter()
            .filter(|event| event.kind == Kind::GiftWrap)
            .collect()
    }

    /// The Welcomes `party` owes to `group`'s invitees.
    async fn owed_welcomes(party: &Party, group: &GroupId) -> usize {
        let mut rx = party
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        rx.local(None, |rt| rt.outstanding_welcome_deliveries())
            .unwrap_or_else(|_| panic!("the Welcomes are listed"))
            .iter()
            .filter(|(owed, _)| owed == group)
            .count()
    }

    fn records_of(party: &Party, group: &GroupId) -> usize {
        use cgka_traits::storage::OutboundFanoutStorage as _;
        party
            .host
            .store()
            .list_outbound_fanouts_for_group(group)
            .expect("the records are listed")
            .len()
    }

    async fn a_replaced_copy(bob: &Party) -> ReplacedCopy {
        let (relay, alice_inbox, bob_inbox, carol_inbox) = (
            ScriptedRelay::start(),
            ScriptedRelay::start(),
            ScriptedRelay::start(),
            ScriptedRelay::start(),
        );
        let (alice, carol) = (Party::open(), Party::open());
        let alice_package = key_package(&alice, &alice_inbox).await;
        let carol_package = key_package(&carol, &carol_inbox).await;
        carol_inbox.on_publish(|_| {
            crate::relay::scripted_relay::Verdict::Refuse("blocked: no".to_owned())
        });
        bob.host
            .routing()
            .set_inbox(alice.id(), endpoints(&[&alice_inbox]));
        bob.host
            .routing()
            .set_inbox(carol.id(), endpoints(&[&carol_inbox]));
        let mut request = super::super::host::tests::circle_request(
            &endpoints(&[&relay]),
            vec![alice_package, carol_package],
        );
        request.initial_admins = vec![bob.id(), alice.id()];
        let (group, _) = bob
            .host
            .drive()
            .await
            .expect("a hold")
            .create_group(request)
            .await
            .unwrap_or_else(|_| panic!("the circle is created"));
        route(bob, &group, &[&relay]);
        let wrap = gift_wraps(&alice_inbox).pop().expect("Alice's Welcome");
        assert!(matches!(
            accepted(&alice, &a_state(), &VerifiedEvent::from_pool(wrap)).await,
            WelcomeAcceptance::Ingested(_)
        ));
        route(&alice, &group, &[&relay]);
        let location = a_location_left_unacknowledged(bob, &relay, &group).await;
        assert_eq!(
            owed_welcomes(bob, &group).await,
            1,
            "premise: Carol's Welcome is owed"
        );

        let before = relay.published().len();
        let mut drive = alice.host.drive().await.expect("a hold");
        let removed = drive
            .send(SendIntent::RemoveMembers {
                group_id: group.clone(),
                members: vec![bob.id()],
            })
            .await;
        assert!(matches!(removed, Ok(Ok(_))), "Alice removes Bob");
        drop(drive);
        let removal = relay.published()[before].clone();
        let invited = key_package(bob, &bob_inbox).await;
        alice
            .host
            .routing()
            .set_inbox(bob.id(), endpoints(&[&bob_inbox]));
        let mut drive = alice.host.drive().await.expect("a hold");
        let invite = drive
            .send(SendIntent::Invite {
                group_id: group.clone(),
                key_packages: vec![invited],
                initial_admins: vec![],
            })
            .await;
        assert!(matches!(invite, Ok(Ok(_))), "Alice invites Bob back");
        drop(drive);
        let rejoin = VerifiedEvent::from_pool(gift_wraps(&bob_inbox).pop().expect("the Welcome"));
        let carol = carol.hex();
        // What the Welcome's delivery keeps while it is owed.
        let _ = bob.host.notes().note(&group, ChangeNote::WelcomeOwed);
        let copy = ReplacedCopy {
            relay,
            carol_inbox,
            group,
            location,
            removal,
            rejoin,
            carol,
        };
        assert!(owed_welcome_noted(bob, &copy), "premise: the note stands");
        copy
    }

    /// Whether `copy`'s owed Welcome is still noted.
    fn owed_welcome_noted(bob: &Party, copy: &ReplacedCopy) -> bool {
        bob.host
            .notes()
            .stands(&copy.group, ChangeNote::WelcomeOwed)
            != Some(false)
    }

    /// `bob`'s location in `group`, whose record stands, listed last: `relay`
    /// hangs up on it.
    async fn a_location_left_unacknowledged(
        bob: &Party,
        relay: &ScriptedRelay,
        group: &GroupId,
    ) -> EventId {
        let before = records_of(bob, group);
        relay.on_publish(|_| crate::relay::scripted_relay::Verdict::HangUp);
        let payload = MarmotAppEvent::new(
            bob.hex(),
            bob.host.clocks().0.now().0,
            u64::from(KIND_LOCATION_UPDATE),
            vec![],
            "{}".to_owned(),
        )
        .encode()
        .expect("a payload");
        let mut rx = bob
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        // Planted past `send_location`, which keeps no location's record.
        if let Ok(rt) = rx.sealing(group) {
            let _ = Box::pin(rt.send(SendIntent::AppMessage {
                group_id: group.clone(),
                payload,
                expected_epoch: None,
                only_to_members: None,
            }))
            .await;
        }
        rx.settled();
        drop(rx);
        relay.on_publish(|_| crate::relay::scripted_relay::Verdict::Keep);
        let rows = bob
            .host
            .store()
            .list_outbound_fanouts_for_group(group)
            .expect("the records are listed");
        assert_eq!(
            rows.len(),
            before + 1,
            "premise: the location's record stands"
        );
        EventId::from_slice(rows[before].message_id().as_slice()).expect("an event id")
    }

    /// Nothing the replaced copy owed is sent by what the new copy's holds
    /// make after the join: a full drive's advance and drain, and its
    /// maintenance, run once `wall` is past MDK's wait to send again what no
    /// relay answered (and still inside the location's expiry).
    async fn nothing_of_the_replaced_copy_is_sent(
        bob: &Party,
        copy: &ReplacedCopy,
        wall: &WallAhead,
    ) {
        wall.pass();
        let (welcomes, sent) = (
            gift_wraps(&copy.carol_inbox).len(),
            copy.relay.published().len(),
        );
        let state = a_state();
        let mut drive = bob.host.drive().await.expect("a hold");
        let _ = state
            .advance(
                &mut drive,
                &bob.host,
                &copy.group,
                DEFERRED_PEEL_DRAIN_BUDGET,
            )
            .await;
        let _ = drive.drain().await;
        let _ = drive.run_due_maintenance_holding(&[]).await;
        drop(drive);
        assert_eq!(
            gift_wraps(&copy.carol_inbox).len(),
            welcomes,
            "the replaced copy's Welcome was sent again"
        );
        assert!(
            copy.relay.published()[sent..]
                .iter()
                .all(|event| event.id != copy.location),
            "the replaced copy's location was sent again"
        );
    }

    /// A Welcome accepted over this device's removed copy of its circle:
    /// what that copy left to send — a location's record, a Welcome owed to
    /// an invitee — goes with the join, in its own hold, and nothing of it
    /// is sent after.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_join_over_a_removed_copy_ends_what_that_copy_owed() {
        let wall = Arc::new(WallAhead::default());
        let (convergence, bob) = still_convergence_on(wall.clone());
        let copy = a_replaced_copy(&bob).await;
        let state = a_state();
        let mut rx = bob
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        let taken = ingest(
            &mut rx,
            &bob.host,
            &state,
            &VerifiedEvent::from_pool(copy.removal.clone()),
            TransportDeliveryPlane::Group,
            false,
        )
        .await;
        assert!(taken.is_ok());
        drop(rx);
        settle(&bob, &convergence, &copy.group).await;
        assert!(
            bob.host
                .reading()
                .await
                .expect("a runtime")
                .group_record(&copy.group)
                .is_ok_and(|group| group.removed),
            "premise: Bob's copy reads removed"
        );

        let held = EventId::from_byte_array([0x3b; 32]);
        state.hold_pager_commits(&copy.group, [&held]);
        assert!(matches!(
            accepted(&bob, &state, &copy.rejoin).await,
            WelcomeAcceptance::Ingested(_)
        ));

        assert!(
            !state.holds_unread_input(&bob.host, &copy.group),
            "a commit held back for the replaced copy still holds the circle"
        );
        assert_eq!(
            records_of(&bob, &copy.group),
            0,
            "a record of the replaced copy survived"
        );
        assert_eq!(
            owed_welcomes(&bob, &copy.group).await,
            0,
            "a Welcome the replaced copy owed is still owed"
        );
        assert!(
            !owed_welcome_noted(&bob, &copy),
            "the replaced copy's owed Welcome is still noted"
        );
        nothing_of_the_replaced_copy_is_sent(&bob, &copy, &wall).await;
    }

    /// `bob`'s self-update of `group`, whose record stands: `relay` hangs up
    /// on it, however often it is sent. Unlike a location's, which every open
    /// deletes, a commit's record outlives an open, for a relay may hold it.
    async fn a_commit_left_unacknowledged(bob: &Party, relay: &ScriptedRelay, group: &GroupId) {
        relay.on_publish(|_| crate::relay::scripted_relay::Verdict::HangUp);
        let mut drive = bob.host.drive().await.expect("a hold");
        let sent = drive
            .send(SendIntent::SelfUpdate {
                group_id: group.clone(),
            })
            .await;
        assert!(matches!(sent, Ok(Ok(_))), "the commit is sent");
        drop(drive);
        assert_eq!(
            records_of(bob, group),
            1,
            "premise: the commit's record stands"
        );
    }

    /// Whether `effects` hand out `group`'s join again.
    fn joins(effects: &AccountDeviceEffects, group: &GroupId) -> bool {
        effects.events.iter().any(
            |event| matches!(event, GroupEvent::GroupJoined { group_id, .. } if group_id == group),
        )
    }

    /// A join ends only the copy its own Welcome replaced. The first batch
    /// after an open hands every unacknowledged join out again: a repeat of
    /// the Welcome already joined, or another Welcome's join, made then ends
    /// nothing of the copy that join made.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_repeated_or_another_join_ends_nothing_of_a_copy_already_joined() {
        let (alice, bob) = (Party::open(), Party::open());
        let state = a_state();
        let (relay, group, wrap) = bob_invited(&alice, &bob).await;
        assert!(matches!(
            accepted(&bob, &state, &wrap).await,
            WelcomeAcceptance::Ingested(_)
        ));
        route(&bob, &group, &[&relay]);
        a_commit_left_unacknowledged(&bob, &relay, &group).await;
        let held = EventId::from_byte_array([0x3f; 32]);
        state.hold_pager_commits(&group, [&held]);

        let bob = bob.reopened();
        assert_eq!(
            records_of(&bob, &group),
            1,
            "premise: the commit's record outlives the open before the repeat"
        );
        let repeat = accepted(&bob, &state, &wrap).await;
        assert!(
            matches!(&repeat, WelcomeAcceptance::AlreadyJoined { effects, .. }
                if joins(effects, &group)),
            "premise: the repeat hands the join out again"
        );
        assert_eq!(
            records_of(&bob, &group),
            1,
            "a repeat ended a record of the copy already joined"
        );
        let bob = bob.reopened();
        let (_other_relay, other, other_wrap) = bob_invited_at(&alice, &bob, [0x5b; 32]).await;
        let another = accepted(&bob, &state, &other_wrap).await;
        assert!(
            matches!(&another, WelcomeAcceptance::Ingested(ingested)
                if joins(&ingested.effects, &group) && joins(&ingested.effects, &other)),
            "premise: another join hands the first out again"
        );

        assert_eq!(
            records_of(&bob, &group),
            1,
            "a join ended a record of a copy it did not replace"
        );
        assert!(
            state.holds_unread_input(&bob.host, &group),
            "a join ended the pager's hold on a copy it did not replace"
        );
    }

    /// The rejoin `party` holds an offer of for `group`: the Welcome's id
    /// and the token of the copy it would replace.
    fn the_offer(rx: &mut Receive<'_>, group: &GroupId) -> (MessageId, Vec<u8>) {
        let offer = rx
            .local(None, |rt| rt.pending_group_rejoins_for(group))
            .unwrap_or_else(|_| panic!("the offers are listed"))
            .pop()
            .expect("an offer");
        let token = offer.rejoin.expect("a rejoin").local_state_token;
        (offer.message_id, token)
    }

    /// A Welcome that replaces this device's still-active copy, joined on
    /// the user's confirmation: what that copy left to send goes with the
    /// join, in the confirmation's own hold, as do the commits the pager
    /// held back for it — MDK announces this join only in a later batch —
    /// and nothing of it is sent after.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_consented_rejoin_ends_what_the_replaced_copy_owed() {
        let wall = Arc::new(WallAhead::default());
        let bob = Party::open().closed().opened_with(Clocks {
            wall: wall.clone(),
            ..Clocks::default()
        });
        let copy = a_replaced_copy(&bob).await;
        let state = a_state();
        let held = EventId::from_byte_array([0x3c; 32]);
        state.hold_pager_commits(&copy.group, [&held]);
        assert!(matches!(
            accepted(&bob, &state, &copy.rejoin).await,
            WelcomeAcceptance::RejoinConfirmationRequired
        ));
        assert!(state.holds_unread_input(&bob.host, &copy.group));

        let mut rx = bob
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        let (welcome, token) = the_offer(&mut rx, &copy.group);
        let joined = confirm_rejoin(&mut rx, &bob.host, &state, &welcome, &token).await;
        assert_eq!(joined.ok(), Some(copy.group.clone()));
        assert_eq!(
            records_of(&bob, &copy.group),
            0,
            "a record of the replaced copy survived the confirmation's hold"
        );
        drop(rx);

        assert!(
            !state.holds_unread_input(&bob.host, &copy.group),
            "a commit held back for the replaced copy still holds the circle"
        );
        assert_eq!(
            owed_welcomes(&bob, &copy.group).await,
            0,
            "a Welcome the replaced copy owed is still owed"
        );
        assert!(
            !owed_welcome_noted(&bob, &copy),
            "the replaced copy's owed Welcome is still noted"
        );
        nothing_of_the_replaced_copy_is_sent(&bob, &copy, &wall).await;
    }

    /// Bob's circle on `relay`, which `alice` joined and administers too.
    async fn bobs_circle_with(
        bob: &Party,
        alice: &Party,
        relay: &ScriptedRelay,
        alice_inbox: &ScriptedRelay,
    ) -> GroupId {
        let mut request = super::super::host::tests::circle_request(
            &endpoints(&[relay]),
            vec![key_package(alice, alice_inbox).await],
        );
        request.initial_admins = vec![bob.id(), alice.id()];
        let (group, _) = bob
            .host
            .drive()
            .await
            .expect("a hold")
            .create_group(request)
            .await
            .unwrap_or_else(|_| panic!("the circle is created"));
        route(bob, &group, &[relay]);
        let wrap = gift_wraps(alice_inbox).pop().expect("Alice's Welcome");
        assert!(matches!(
            accepted(alice, &a_state(), &VerifiedEvent::from_pool(wrap)).await,
            WelcomeAcceptance::Ingested(_)
        ));
        route(alice, &group, &[relay]);
        group
    }

    /// An invite whose hand-over stopped part-way holds its Welcomes in its
    /// commit's record, and one withdrawn since is owed by nothing else. A
    /// rejoin over that copy ends them with the record, whatever records are
    /// listed after it, so the circle is no longer told that a Welcome is
    /// owed.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_rejoin_ends_the_welcomes_only_an_invites_record_holds() {
        use super::super::storage::{set_welcome_record_write_fault_for_test, StorageConfig};
        use cgka_traits::storage::OutboundFanoutStorage as _;

        let (relay, alice_inbox, bob_inbox, carol_inbox) = (
            ScriptedRelay::start(),
            ScriptedRelay::start(),
            ScriptedRelay::start(),
            ScriptedRelay::start(),
        );
        let (alice, bob, carol) = (Party::open(), Party::open(), Party::open());
        for (host, who, inbox) in [
            (&bob.host, alice.id(), &alice_inbox),
            (&bob.host, carol.id(), &carol_inbox),
            (&alice.host, bob.id(), &bob_inbox),
        ] {
            host.routing().set_inbox(who, endpoints(&[inbox]));
        }
        let group = bobs_circle_with(&bob, &alice, &relay, &alice_inbox).await;

        // Bob's invite of Carol: made, and its Welcome handed to nobody.
        let invite = |package| SendIntent::Invite {
            group_id: group.clone(),
            key_packages: vec![package],
            initial_admins: vec![],
        };
        let carols = key_package(&carol, &carol_inbox).await;
        let key = StorageConfig::test_sqlcipher_key().expect("the test key");
        let hand_over_fails = |on: bool| {
            set_welcome_record_write_fault_for_test(&bob.db_path(), &key, 0, on)
                .expect("the fault is set or cleared");
        };
        hand_over_fails(true);
        let mut drive = bob.host.drive().await.expect("a hold");
        let sent = drive.send(invite(carols)).await;
        hand_over_fails(false);
        assert!(sent.is_ok(), "premise: the invite is asked");
        let owed = drive
            .local(None, |rt| rt.outstanding_welcome_deliveries())
            .unwrap_or_else(|_| panic!("the Welcomes are listed"));
        for (_, welcome) in &owed {
            let withdrawn = drive.local(Some(&group), |rt| rt.withdraw_welcome(&welcome.id));
            assert!(withdrawn.is_ok(), "premise: the Welcome is withdrawn");
        }
        drop(drive);
        let _location = a_location_left_unacknowledged(&bob, &relay, &group).await;

        // Alice removes him and invites him back.
        let bobs = key_package(&bob, &bob_inbox).await;
        for change in [
            SendIntent::RemoveMembers {
                group_id: group.clone(),
                members: vec![bob.id()],
            },
            invite(bobs),
        ] {
            let mut drive = alice.host.drive().await.expect("a hold");
            let made = drive.send(change).await;
            assert!(matches!(made, Ok(Ok(_))), "premise: Alice's change is made");
            drop(drive);
        }
        let rejoin = VerifiedEvent::from_pool(gift_wraps(&bob_inbox).pop().expect("the Welcome"));
        let state = a_state();
        assert!(matches!(
            accepted(&bob, &state, &rejoin).await,
            WelcomeAcceptance::RejoinConfirmationRequired
        ));

        assert!(bob.host.notes().note(&group, ChangeNote::WelcomeOwed));
        assert_eq!(
            owed_welcomes(&bob, &group).await,
            0,
            "premise: MDK lists no Welcome as owed"
        );
        let held: Vec<usize> = bob
            .host
            .store()
            .list_outbound_fanouts_for_group(&group)
            .expect("the records are listed")
            .iter()
            .map(|row| row.pending_post_confirmation_welcomes().len())
            .collect();
        assert_eq!(
            held,
            [1, 0],
            "premise: the invite's record holds Carol's Welcome, the last none"
        );

        let mut rx = bob
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        let (welcome, token) = the_offer(&mut rx, &group);
        let joined = confirm_rejoin(&mut rx, &bob.host, &state, &welcome, &token).await;
        assert!(joined.is_ok_and(|joined| joined == group));
        drop(rx);

        assert_eq!(records_of(&bob, &group), 0, "the invite's record survived");
        assert_eq!(
            bob.host.notes().stands(&group, ChangeNote::WelcomeOwed),
            Some(false),
            "a Welcome that will never be sent is still told as owed"
        );
        assert!(gift_wraps(&carol_inbox).is_empty());
    }

    /// A consented rejoin over a copy this session had caught up with is not
    /// caught up: a self-update the user asks for waits until the new copy
    /// is, as it would for any circle not caught up.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_consented_rejoin_is_caught_up_anew() {
        let (wall, uptime) = (
            Arc::new(WallAhead::default()),
            Arc::new(HandUptime::default()),
        );
        let bob = Party::open().closed().opened_with(Clocks {
            wall: wall.clone(),
            uptime: uptime.clone(),
            ..Clocks::default()
        });
        let copy = a_replaced_copy(&bob).await;
        let state = a_state();
        bob.host.mark_caught_up(&copy.group);
        assert!(matches!(
            accepted(&bob, &state, &copy.rejoin).await,
            WelcomeAcceptance::RejoinConfirmationRequired
        ));
        let mut rx = bob
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        let (welcome, token) = the_offer(&mut rx, &copy.group);
        let joined = confirm_rejoin(&mut rx, &bob.host, &state, &welcome, &token).await;
        assert!(
            joined.is_ok_and(|group| group == copy.group),
            "premise: rejoined"
        );
        drop(rx);
        assert!(
            !bob.host.is_caught_up(&copy.group),
            "the replaced copy's catch-up stands for the new one"
        );

        let mut drive = bob.host.drive().await.expect("a hold");
        let asked = drive.local(Some(&copy.group), |rt| {
            rt.schedule_manual_self_update(&copy.group)
        });
        drop(drive);
        assert!(asked.is_ok(), "premise: the self-update is owed");
        let commits = || {
            copy.relay
                .published()
                .iter()
                .filter(|event| event.kind.as_u16() == 445)
                .count()
        };
        let sent = commits();
        let passes = |n: usize| {
            let (bob, state, wall, uptime) = (&bob, &state, &wall, &uptime);
            async move {
                for _ in 0..n {
                    for _ in 0..10 {
                        wall.pass();
                    }
                    uptime.advance(std::time::Duration::from_mins(10));
                    let mut drive = bob.host.drive().await.expect("a hold");
                    let ran = drive.run_maintenance(state).await;
                    drop(drive);
                    assert!(ran.is_ok());
                }
            }
        };
        passes(4).await;
        assert_eq!(commits(), sent, "a self-update before catch-up");

        bob.host.mark_caught_up(&copy.group);
        passes(4).await;
        assert!(commits() > sent, "no self-update once caught up");
    }

    /// Only what was listed before the join goes with it: a record written
    /// after the list was read is not the replaced copy's, and is kept.
    #[tokio::test(flavor = "multi_thread")]
    async fn only_records_listed_before_the_join_are_ended() {
        use cgka_traits::storage::OutboundFanoutStorage as _;
        let party = Party::open();
        let relay = ScriptedRelay::start();
        let group = found(&party, &[&relay], vec![]).await;
        let mut rx = party
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        let listed = ListedBeforeJoin::read(&mut rx, &party.host);
        party
            .host
            .store()
            .put_outbound_fanout(&super::super::host::tests::pending_record(&group, 9))
            .expect("a record is written");
        end_replaced_copy(&mut rx, &party.host, &group, &listed);
        drop(rx);
        assert_eq!(records_of(&party, &group), 1);
    }

    /// A transport record of a group message of `group`, for the event
    /// whose id is `id` repeated.
    fn a_transport_record(group: &GroupId, id: u8) -> DurableTransportFanout {
        DurableTransportFanout {
            id: MessageId::new(vec![id; 32]),
            group_id: Some(group.clone()),
            evolution_id: None,
            exact_message: TransportMessage {
                id: MessageId::new(vec![id; 32]),
                payload: vec![1, 2, 3],
                timestamp: Timestamp(1),
                causal_deps: Vec::new(),
                source: TransportSource("nostr".to_owned()),
                envelope: TransportEnvelope::GroupMessage {
                    transport_group_id: vec![id; 32],
                },
            },
            pow_message: None,
            target: cgka_traits::TransportPublishTarget::Group {
                group_id: group.clone(),
                transport_group_id: vec![id; 32],
                endpoints: Vec::new(),
            },
            targets: Vec::new(),
            required_acks: 1,
            evolution_confirmed: true,
            possible_exposure: false,
            created_at: Timestamp(1),
            bounded_until: None,
        }
    }

    /// The replaced copy's transport records go with the join: only those
    /// of its group, and only those listed before the join.
    #[tokio::test(flavor = "multi_thread")]
    async fn only_the_replaced_copys_transport_records_listed_before_the_join_are_ended() {
        let party = Party::open();
        let relay = ScriptedRelay::start();
        let group = found(&party, &[&relay], vec![]).await;
        let other = found(&party, &[&relay], vec![]).await;
        let store = party.host.store();
        for record in [
            a_transport_record(&group, 0x51),
            a_transport_record(&other, 0x52),
        ] {
            store
                .put_transport_fanout(&record)
                .expect("a record is written");
        }
        let mut rx = party
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        let listed = ListedBeforeJoin::read(&mut rx, &party.host);
        store
            .put_transport_fanout(&a_transport_record(&group, 0x53))
            .expect("a record is written");
        end_replaced_copy(&mut rx, &party.host, &group, &listed);
        drop(rx);
        let kept = |id: u8| {
            store
                .transport_fanout(&MessageId::new(vec![id; 32]))
                .expect("the record is read")
                .is_some()
        };
        assert_eq!(
            (kept(0x51), kept(0x52), kept(0x53)),
            (false, true, true),
            "the replaced copy's record listed before the join, alone, is ended"
        );
    }

    /// A join whose list of what it may replace cannot be read logs one
    /// fixed line, which names nothing of the copy it is about — no circle,
    /// record, event, relay or invitee — and formats no error; what it could
    /// not list is not ended.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_join_that_cannot_list_what_it_may_replace_logs_no_identifier() {
        use super::super::storage::{set_fanout_read_fault_for_test, StorageConfig};
        let bob = Party::open();
        let copy = a_replaced_copy(&bob).await;
        let state = a_state();
        assert!(matches!(
            accepted(&bob, &state, &copy.rejoin).await,
            WelcomeAcceptance::RejoinConfirmationRequired
        ));
        let owed: Vec<String> = {
            let mut rx = bob
                .host
                .receive(DriveMode::FinishOnly)
                .await
                .expect("a hold");
            rx.local(None, |rt| rt.outstanding_welcome_deliveries())
                .unwrap_or_else(|_| panic!("the Welcomes are listed"))
                .iter()
                .map(|(_, welcome)| hex::encode(welcome.id.as_slice()))
                .collect()
        };
        assert_eq!(owed.len(), 1, "premise: Carol's Welcome is owed");
        let key = StorageConfig::test_sqlcipher_key().expect("the test key");
        let lines = crate::test_log::capture_log_lines(async {
            let mut rx = bob
                .host
                .receive(DriveMode::FinishOnly)
                .await
                .expect("a hold");
            let (welcome, token) = the_offer(&mut rx, &copy.group);
            set_fanout_read_fault_for_test(&bob.db_path(), &key, true).expect("the fault is set");
            let joined = confirm_rejoin(&mut rx, &bob.host, &state, &welcome, &token).await;
            set_fanout_read_fault_for_test(&bob.db_path(), &key, false)
                .expect("the fault is cleared");
            drop(rx);
            assert_eq!(joined.ok(), Some(copy.group.clone()), "premise: the join");
        })
        .await;
        assert_eq!(
            records_of(&bob, &copy.group),
            1,
            "a record that was never listed was ended"
        );

        assert_eq!(
            lines
                .iter()
                .filter(|line| line.contains("what a join may replace could not all be listed"))
                .count(),
            1,
            "the unread list is logged once"
        );
        let mut planted = vec![
            hex::encode(copy.group.as_slice()),
            hex::encode(&copy.group.as_slice()[..4]),
            copy.location.to_hex(),
            copy.location.to_hex()[..8].to_owned(),
            copy.removal.id.to_hex(),
            copy.rejoin.id.to_hex(),
            copy.carol.clone(),
            copy.carol[..8].to_owned(),
            bob.hex(),
            copy.relay.url().to_owned(),
            copy.carol_inbox.url().to_owned(),
            "127.0.0.1".to_owned(),
        ];
        for id in owed {
            planted.push(id[..8].to_owned());
            planted.push(id);
        }
        for relay in [&copy.relay, &copy.carol_inbox] {
            let port = relay.url().rsplit(':').next().expect("a port");
            planted.push(format!(":{port}"));
        }
        for line in &lines {
            for identifier in &planted {
                assert!(
                    !line.contains(identifier.as_str()),
                    "a log line names something of the copy"
                );
            }
            assert!(
                !line.contains("cgka_outbound_fanout"),
                "a store error was formatted"
            );
        }
    }

    // ── The pager's hold across a join ──────────────────────────────────────

    /// A `GroupJoined` read in a later batch — MDK hands an unacknowledged
    /// join out again after every open until it is acknowledged — is no
    /// join: a commit the pager held back since stays held.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_replayed_join_keeps_the_commits_the_pager_held() {
        let party = Party::open();
        let relay = ScriptedRelay::start();
        let group = found(&party, &[&relay], vec![]).await;
        let state = a_state();
        let held = EventId::from_byte_array([0x3d; 32]);
        state.hold_pager_commits(&group, [&held]);
        let replayed = AccountDeviceEffects {
            events: vec![GroupEvent::GroupJoined {
                group_id: group.clone(),
                via_welcome: MessageId::new(vec![0x3e; 32]),
                welcomer: None,
                explicitly_confirmed: false,
                forwarded: cgka_traits::engine::ForwardedInvitation::default(),
            }],
            ..AccountDeviceEffects::default()
        };
        let mut rx = party
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        state.fold(&mut rx, &party.host, &replayed);
        drop(rx);
        assert!(state.holds_unread_input(&party.host, &group));
    }

    // ── Change notes ──────────────────────────────────────────────────────────

    /// `events` folded as one batch, in a hold of `party`'s.
    async fn folded(party: &Party, state: &ReceiveState, events: Vec<GroupEvent>) {
        let mut rx = party
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        state.fold(
            &mut rx,
            &party.host,
            &AccountDeviceEffects {
                events,
                ..AccountDeviceEffects::default()
            },
        );
    }

    fn taken_out(
        circle: &GroupId,
        member: &MemberId,
        epoch: u64,
        by: Option<&MessageId>,
    ) -> GroupEvent {
        GroupEvent::GroupStateChanged {
            group_id: circle.clone(),
            epoch: EpochId(epoch),
            actor: None,
            change: GroupStateChange::MemberRemoved {
                member: member.clone(),
            },
            origin_commit_id: by.cloned(),
        }
    }

    fn withdrawn(circle: &GroupId, commit: &MessageId) -> GroupEvent {
        GroupEvent::GroupStateInvalidated {
            group_id: circle.clone(),
            epoch: EpochId(3),
            invalidated_commit_id: commit.clone(),
            reason: GroupStateInvalidationReason::SupersededByBranchSelection,
        }
    }

    fn moved(circle: &GroupId, from: u64, to: u64) -> GroupEvent {
        GroupEvent::EpochChanged {
            group_id: circle.clone(),
            from: EpochId(from),
            to: EpochId(to),
        }
    }

    fn asks_of(notes: &dyn CommitNotes, circle: &GroupId, member: &MemberId) -> Option<u32> {
        notes
            .kept_removals(circle)
            .expect("read")
            .into_iter()
            .find(|kept| &kept.member == member)
            .map(|kept| kept.asks)
    }

    #[test]
    fn the_requeue_bound_is_the_number_mdk_bounds_its_own_reissue_by() {
        // Haven's bound, kept at MDK's number: an MDK bump that moves its own
        // turns this red, and the documents that say "the same number" with
        // it.
        assert_eq!(
            MAX_REQUEUE_ATTEMPTS,
            cgka_engine::own_commit_intent::MAX_OWN_COMMIT_REISSUE_ATTEMPTS,
        );
    }

    /// A member a commit this device applied took out no longer holds the
    /// circle, whichever plane's batch carried the commit: with the last of
    /// them the note is taken back. Any withdrawal brings back every member
    /// an applied commit took out — with the ask the circle owes them only
    /// for the one keyed to the commit withdrawn; one taken out with no
    /// commit named comes back held and told, its asks spent, never to be
    /// removed unattended.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_withdrawal_brings_back_every_target_and_spends_the_asks_of_those_it_cannot_key() {
        let party = Party::open();
        let (state, notes) = (a_state(), party.host.notes());
        let circle = GroupId::new(vec![0x4c; 32]);
        let (keyed, unkeyed) = (MemberId::new(vec![0x11; 32]), MemberId::new(vec![0x22; 32]));
        let commit = MessageId::new(vec![0x33; 32]);
        assert!(
            notes.note(&circle, ChangeNote::QueuedRemovalDropped)
                && notes.keep_removal_targets(&circle, &[keyed.clone(), unkeyed.clone()], 3, 0)
        );
        folded(
            &party,
            &state,
            vec![
                taken_out(&circle, &keyed, 4, Some(&commit)),
                taken_out(&circle, &unkeyed, 4, None),
            ],
        )
        .await;
        assert!(
            notes
                .removal_targets(&circle)
                .is_some_and(|held| held.is_empty())
                && !notes
                    .peek(&circle)
                    .contains(&ChangeNote::QueuedRemovalDropped),
            "a batch that took both out left the hold, or its note",
        );
        folded(&party, &state, vec![withdrawn(&circle, &commit)]).await;
        assert!(
            notes
                .removal_targets(&circle)
                .is_some_and(|held| held.len() == 2)
                && notes
                    .peek(&circle)
                    .contains(&ChangeNote::QueuedRemovalDropped)
                && asks_of(notes, &circle, &keyed) == Some(0)
                && asks_of(notes, &circle, &unkeyed) == Some(MAX_REQUEUE_ATTEMPTS),
            "a withdrawal did not bring back every member taken out, or did not say so, or \
             spent the asks of the one keyed to it, or kept those of one it cannot key",
        );
    }

    /// A member an applied commit took out, whom a withdrawal brings back
    /// while no hold can be written, is held for all the same: no location
    /// is sealed until the hold is written, which the next fold that can
    /// does, telling it once, and the user's answer then ends it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_member_brought_back_is_held_for_while_the_hold_cannot_be_written() {
        use super::super::changes::LocationHeld;
        use super::super::changes::{acknowledge_change_notice, change_notice, send_location};
        use super::super::host::tests::{a_circle_bob_joined, Beside, UnreadTargets};
        let notes = Arc::new(UnreadTargets::default());
        let beside = Beside {
            notes: notes.clone(),
            ..Beside::default()
        };
        let alice = Party::open_beside(Clocks::default(), beside);
        let (bob, relay, group) = a_circle_bob_joined(&alice, Clocks::default()).await;
        let (state, commit) = (a_state(), MessageId::new(vec![0x33; 32]));
        let a_fix = || {
            MarmotAppEvent::new(alice.hex(), 1, 9, vec![], "a fix".to_owned())
                .encode()
                .expect("a payload")
        };
        assert!(
            notes.note(&group, ChangeNote::QueuedRemovalDropped)
                && notes.keep_removal_targets(&group, &[bob.id()], 1, 0)
        );
        let out = taken_out(&group, &bob.id(), 2, Some(&commit));
        folded(&alice, &state, vec![out]).await;
        assert_eq!(notes.removal_targets(&group), Some(Vec::new()), "premise");

        notes.unkept.store(true, Ordering::Release);
        folded(&alice, &state, vec![withdrawn(&group, &commit)]).await;
        for _ in 0..2 {
            let mut rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
            let offered = relay.offers();
            let sent = send_location(&mut rx, &alice.host, CIRCLE, &group, a_fix()).await;
            assert!(matches!(sent, Err(LocationHeld::RemovalUnmade)), "sealed");
            assert_eq!(relay.offers(), offered, "a location was sent");
            drop(rx);
            folded(&alice, &state, vec![moved(&group, 2, 2)]).await;
        }

        notes.unkept.store(false, Ordering::Release);
        folded(&alice, &state, vec![moved(&group, 2, 2)]).await;
        assert_eq!(notes.removal_targets(&group), Some(vec![bob.id()]));
        assert_eq!(notes.peek(&group), [ChangeNote::QueuedRemovalDropped]);
        let told = notes.notice(&group).seen();
        folded(&alice, &state, vec![moved(&group, 2, 2)]).await;
        assert!(notes.notice(&group).seen() == told, "held or told again");

        let mut rx = alice.host.receive(DriveMode::Full).await.expect("a hold");
        let sent = send_location(&mut rx, &alice.host, CIRCLE, &group, a_fix()).await;
        assert!(matches!(sent, Err(LocationHeld::RemovalUnmade)), "sealed");
        let notice = change_notice(&alice.host, &group);
        let answered = acknowledge_change_notice(&mut rx, &group, &notice).await;
        assert_eq!(answered.ok(), Some(true));
        let sent = send_location(&mut rx, &alice.host, CIRCLE, &group, a_fix()).await;
        assert!(matches!(sent, Ok(Ok(_))), "held once Bob was kept");
        drop(rx);
    }

    /// A hold still owed for a member a commit took out ends untold and holds
    /// nothing, and holds again, told, once branch selection withdraws that
    /// commit, as a written one does.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_owed_hold_for_a_member_taken_out_holds_again_once_withdrawn() {
        let party = Party::open();
        let relay = ScriptedRelay::start();
        let group = found(&party, &[&relay], vec![]).await;
        let (state, notes) = (a_state(), party.host.notes());
        let member = MemberId::new(vec![0x11; 32]);
        party.host.gate().owe_hold(&group, Some(&member));
        folded(&party, &state, vec![moved(&group, 2, 2)]).await;
        assert!(party.host.gate().owed_holds().is_empty(), "still owed");
        assert_eq!(notes.removal_targets(&group), Some(Vec::new()));
        assert!(notes.peek(&group).is_empty(), "told");

        let commit = MessageId::new(vec![0x33; 32]);
        folded(&party, &state, vec![withdrawn(&group, &commit)]).await;
        assert!(
            notes.removal_targets(&group) == Some(vec![member]),
            "not held"
        );
        assert_eq!(notes.peek(&group), [ChangeNote::QueuedRemovalDropped]);
    }

    /// A pass that accepted more than one commit — the epochs it moved and
    /// the commits it rewound number two or more — spends the asks of every
    /// target that holds: the membership it announces is a net change, which
    /// can hide a member removed and invited back. A pass of one commit
    /// spends nothing.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_pass_of_several_commits_spends_every_held_targets_asks() {
        let party = Party::open();
        let (state, notes) = (a_state(), party.host.notes());
        let member = MemberId::new(vec![0x11; 32]);
        let circles: Vec<GroupId> = (1..=4).map(|seed| GroupId::new(vec![seed; 32])).collect();
        for circle in &circles {
            assert!(notes.keep_removal_targets(circle, std::slice::from_ref(&member), 3, 0));
        }
        let other = MessageId::new(vec![0x44; 32]);
        folded(&party, &state, vec![moved(&circles[0], 4, 6)]).await;
        folded(
            &party,
            &state,
            vec![moved(&circles[1], 4, 5), withdrawn(&circles[1], &other)],
        )
        .await;
        folded(&party, &state, vec![moved(&circles[2], 4, 5)]).await;
        folded(
            &party,
            &state,
            vec![moved(&circles[3], 4, 5), moved(&circles[3], 5, 6)],
        )
        .await;
        assert!(
            asks_of(notes, &circles[0], &member) == Some(MAX_REQUEUE_ATTEMPTS)
                && asks_of(notes, &circles[1], &member) == Some(MAX_REQUEUE_ATTEMPTS),
            "a pass of several commits — two epochs, or one epoch and a rewound commit — left \
             a held target's asks unspent",
        );
        assert!(
            asks_of(notes, &circles[2], &member) == Some(0)
                && asks_of(notes, &circles[3], &member) == Some(0),
            "a pass of one commit, or two passes of one commit each, spent an ask",
        );
    }

    /// This device's own removal X took a member out, keyed. A pass of
    /// several commits sets X aside and brings the member back keyed to X in
    /// the same batch. The spend runs after that bring-back, so the member
    /// comes back with their asks spent and is never removed again
    /// unattended.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_member_brought_back_by_the_pass_that_spends_is_spent_with_the_rest() {
        let party = Party::open();
        let (state, notes) = (a_state(), party.host.notes());
        let circle = GroupId::new(vec![0x4c; 32]);
        let member = MemberId::new(vec![0x11; 32]);
        let own = MessageId::new(vec![0x33; 32]);
        assert!(notes.keep_removal_targets(&circle, std::slice::from_ref(&member), 3, 1));
        folded(
            &party,
            &state,
            vec![taken_out(&circle, &member, 4, Some(&own))],
        )
        .await;
        folded(
            &party,
            &state,
            vec![moved(&circle, 4, 5), withdrawn(&circle, &own)],
        )
        .await;
        assert_eq!(
            asks_of(notes, &circle, &member),
            Some(MAX_REQUEUE_ATTEMPTS),
            "a member the pass of several commits brought back kept an ask",
        );
        assert!(
            notes.removal_targets(&circle) == Some(vec![member]),
            "the member brought back does not hold the circle",
        );
    }

    /// An applied commit that adds a kept target — a re-invite by anyone, in
    /// any batch, on any plane — spends that target's asks, held or taken
    /// out, and no other's: the circle chose to keep them.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_target_any_applied_commit_adds_is_never_asked_for_again() {
        let party = Party::open();
        let (state, notes) = (a_state(), party.host.notes());
        let circle = GroupId::new(vec![0x4c; 32]);
        let (added, other, gone) = (
            MemberId::new(vec![0x11; 32]),
            MemberId::new(vec![0x22; 32]),
            MemberId::new(vec![0x33; 32]),
        );
        assert!(notes.keep_removal_targets(
            &circle,
            &[added.clone(), other.clone(), gone.clone()],
            3,
            1
        ));
        let keyed = MessageId::new(vec![0x44; 32]);
        folded(
            &party,
            &state,
            vec![taken_out(&circle, &gone, 4, Some(&keyed))],
        )
        .await;
        let added_event = |member: &MemberId| GroupEvent::GroupStateChanged {
            group_id: circle.clone(),
            epoch: EpochId(5),
            actor: None,
            change: GroupStateChange::MemberAdded {
                member: member.clone(),
            },
            origin_commit_id: None,
        };
        folded(
            &party,
            &state,
            vec![added_event(&added), added_event(&gone)],
        )
        .await;
        // Brought back keyed to its own commit, a target keeps the asks it
        // held when it went: the add's spend shows here.
        folded(&party, &state, vec![withdrawn(&circle, &keyed)]).await;
        assert!(
            asks_of(notes, &circle, &added) == Some(MAX_REQUEUE_ATTEMPTS)
                && asks_of(notes, &circle, &gone) == Some(MAX_REQUEUE_ATTEMPTS),
            "a target an applied commit added kept an ask",
        );
        assert_eq!(
            asks_of(notes, &circle, &other),
            Some(1),
            "another target's ask was spent"
        );
    }

    /// A reorg deeper than the rewind horizon past its own tip still brings
    /// back what it undid: what is forgotten is measured from the tip before
    /// the pass, not the one it reached, and the pass announces its
    /// withdrawals after its epoch change.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_deep_reorg_brings_back_a_target_before_anything_forgets_it() {
        let party = Party::open();
        let (state, notes) = (a_state(), party.host.notes());
        let circle = GroupId::new(vec![0x4c; 32]);
        let member = MemberId::new(vec![0x11; 32]);
        let commit = MessageId::new(vec![0x33; 32]);
        assert!(notes.keep_removal_targets(&circle, std::slice::from_ref(&member), 3, 0));
        let rewind = max_rewind_commits();
        folded(
            &party,
            &state,
            vec![taken_out(&circle, &member, 11, Some(&commit))],
        )
        .await;
        folded(
            &party,
            &state,
            vec![
                moved(&circle, 11 + rewind - 1, 11 + rewind + 2),
                withdrawn(&circle, &commit),
            ],
        )
        .await;
        assert!(
            notes.removal_targets(&circle) == Some(vec![member.clone()]),
            "a reorg past the horizon from the tip it reached forgot a target before its \
             withdrawal could bring it back",
        );
        // A target taken out further back than any rewind is forgotten.
        folded(
            &party,
            &state,
            vec![moved(&circle, 11 + rewind + 2, 11 + rewind + 3)],
        )
        .await;
        folded(
            &party,
            &state,
            vec![taken_out(&circle, &member, 12, Some(&commit))],
        )
        .await;
        folded(
            &party,
            &state,
            vec![moved(&circle, 13 + rewind, 13 + rewind + 1)],
        )
        .await;
        folded(&party, &state, vec![withdrawn(&circle, &commit)]).await;
        assert!(
            notes
                .removal_targets(&circle)
                .is_some_and(|held| held.is_empty()),
            "a target taken out past every rewind came back",
        );
    }

    /// A removal of the user's that branch selection dropped with its members
    /// held stands after all when the commit is re-adopted: each member it
    /// held who is no longer listed is taken out, the hold ends with the
    /// last, and the withdrawal is no longer told.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_readopted_removal_takes_out_whom_the_roster_no_longer_lists() {
        let party = Party::open();
        let relay = ScriptedRelay::start();
        let group = found(&party, &[&relay], vec![]).await;
        let (state, notes) = (a_state(), party.host.notes());
        let gone = MemberId::new(vec![0x5e; 32]);
        let commit = MessageId::new(vec![0x5f; 32]);
        assert!(notes.keep_removal_targets(&group, std::slice::from_ref(&gone), 0, 0));
        assert!(notes.note(&group, ChangeNote::QueuedRemovalDropped));
        assert!(notes.note(&group, ChangeNote::ChangeWithdrawn));
        assert!(notes.keep_dropped_removal(&group, &commit));
        folded(
            &party,
            &state,
            vec![GroupEvent::GroupStateRevalidated {
                group_id: group.clone(),
                epoch: EpochId(0),
                revalidated_commit_id: commit,
            }],
        )
        .await;
        assert!(
            notes
                .removal_targets(&group)
                .is_some_and(|held| held.is_empty()),
            "a member the re-adopted removal took out still holds the circle"
        );
        assert_eq!(
            notes.peek(&group),
            [],
            "a re-adopted removal is still told as dropped or withdrawn"
        );
    }

    /// A commit a batch rolls back is no change undone: the abandon of a
    /// removal the user dismissed hands such a batch to every plane's fold
    /// ([`ReceiveState::fold_asked_again`] folds each through
    /// [`ReceiveState::fold`]), and tells nothing. A commit the runtime's
    /// open cleared is undone, and told.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_rolled_back_commit_is_no_change_undone_and_one_cleared_at_the_open_is() {
        let party = Party::open();
        let (state, notes) = (a_state(), party.host.notes());
        let circle = GroupId::new(vec![0x4c; 32]);
        let mut rx = party
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        state.fold(
            &mut rx,
            &party.host,
            &AccountDeviceEffects {
                events: vec![
                    GroupEvent::GroupChangeNotDelivered {
                        group_id: circle.clone(),
                        commit_id: MessageId::new(vec![0x6a; 32]),
                        intent_kind: "self_update".to_owned(),
                        reason: "not_delivered".to_owned(),
                    },
                    GroupEvent::CommitRolledBack {
                        group_id: circle.clone(),
                        invalidated_commit_id: MessageId::new(vec![0x6a; 32]),
                    },
                ],
                pending: vec![marmot_session::PendingResolution::RolledBack {
                    pending: cgka_traits::engine_state::PendingStateRef::new(1),
                }],
                ..AccountDeviceEffects::default()
            },
        );
        drop(rx);
        assert_eq!(notes.peek(&circle), [], "a rolled-back commit was told");
        folded(
            &party,
            &state,
            vec![GroupEvent::PendingCommitRecovered {
                group_id: circle.clone(),
                recovered_epoch: EpochId(2),
            }],
        )
        .await;
        assert_eq!(notes.peek(&circle), [ChangeNote::ChangeUndone]);
    }

    /// A commit the runtime's open cleared that nobody had asked for — a
    /// self-update an earlier session staged on its own — is not told as
    /// undone; the next one is.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_cleared_commit_nobody_asked_for_is_not_told() {
        use cgka_traits::maintenance::{
            DurableGroupEvolution, GroupEvolutionPhase, GroupEvolutionSemantic, MaintenanceTrigger,
        };
        let party = Party::open();
        let relay = ScriptedRelay::start();
        let group = found(&party, &[&relay], vec![]).await;
        party
            .host
            .store()
            .put_group_evolution(&DurableGroupEvolution {
                id: MessageId::new(vec![0x6b; 32]),
                group_id: group.clone(),
                source_epoch: EpochId(0),
                target_epoch: EpochId(1),
                phase: GroupEvolutionPhase::Prepared,
                semantic: GroupEvolutionSemantic::SelfUpdate {
                    trigger: MaintenanceTrigger::Manual,
                    obligation_id: None,
                },
                own_leaf_before_hash: None,
                removal_members: Vec::new(),
                signed_message_id: Some(MessageId::new(vec![0x6b; 32])),
                pending_ref: None,
            })
            .expect("an evolution is written");
        let party = party.reopened();
        let state = a_state();
        let recovered = || {
            vec![GroupEvent::PendingCommitRecovered {
                group_id: group.clone(),
                recovered_epoch: EpochId(0),
            }]
        };
        folded(&party, &state, recovered()).await;
        assert_eq!(
            party.host.notes().peek(&group),
            [],
            "a cleared self-update nobody asked for was told as undone"
        );
        folded(&party, &state, recovered()).await;
        assert_eq!(party.host.notes().peek(&group), [ChangeNote::ChangeUndone]);
    }

    // ── A circle held for an unsent removal ──────────────────────────────────

    /// A circle held for a removal it owes unsent is refused every advance
    /// ([`NotMade::RemovalUnsent`]), so it is owed none and woken for none,
    /// whatever its runtime would otherwise owe; so is one whose store
    /// cannot say, as the gate refuses it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_circle_held_for_an_unsent_removal_is_owed_no_advance() {
        use cgka_traits::storage::{
            OutboundIntentStorage as _, OwnCommitBaseline, OwnCommitIntent,
        };
        let (_convergence, bob) = still_convergence();
        let alice = Party::open();
        let (relay, group, wrap) = bob_invited(&alice, &bob).await;
        assert!(matches!(
            accepted(&bob, &a_state(), &wrap).await,
            WelcomeAcceptance::Ingested(_)
        ));
        route(&bob, &group, &[&relay]);
        let commit = a_commit(&alice, &relay, &group).await;
        assert!(screened(&bob, &commit).await.is_ok());
        let mut rx = bob
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        assert!(
            still_owes_advance(&mut rx, &group)
                && receive_retick_after(&mut rx, &group, true).is_some(),
            "premise: a collecting pass owes the circle an advance"
        );
        drop(rx);

        // A store that cannot say whether one is owed reads as owing one.
        let key = super::super::storage::StorageConfig::test_sqlcipher_key().expect("the test key");
        let table = "cgka_own_commit_intents";
        let fault = |on| {
            super::super::storage::set_table_read_fault_for_test(&bob.db_path(), &key, table, on)
                .expect("the table is moved");
        };
        fault(true);
        let mut rx = bob
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        let unsaid = (
            rx.unsent_removal(&group).is_err(),
            still_owes_advance(&mut rx, &group),
            receive_retick_after(&mut rx, &group, true),
        );
        drop(rx);
        fault(false);
        assert_eq!(unsaid, (true, false, None));

        let mut rx = bob
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        let epoch = rx.group_record(&group).expect("the circle").epoch;
        bob.host
            .store()
            .put_own_commit_intent(&OwnCommitIntent {
                commit_id: MessageId::new(vec![0x91; 32]),
                group_id: group.clone(),
                source_epoch: epoch,
                intent: SendIntent::RemoveMembers {
                    group_id: group.clone(),
                    members: vec![MemberId::new(vec![0x92; 32])],
                },
                baseline: OwnCommitBaseline::None,
                reinvite: None,
                reissue_attempts: 0,
                created_at_ms: 0,
            })
            .expect("the intent is written");
        assert!(
            rx.unsent_removal(&group).ok().flatten().is_some(),
            "premise: the circle owes a removal unsent"
        );
        assert!(!still_owes_advance(&mut rx, &group));
        assert_eq!(receive_retick_after(&mut rx, &group, true), None);
        drop(rx);
    }

    // ── The drain's budget ───────────────────────────────────────────────────

    /// A wall clock set back an hour at every read.
    struct SetBackEachRead(AtomicU64);

    impl WallClock for SetBackEachRead {
        fn now(&self) -> Timestamp {
            Timestamp(SystemWallClock.now().0 - self.0.fetch_add(3_600, Ordering::AcqRel))
        }

        fn now_ms(&self) -> u64 {
            SystemWallClock.now_ms() - self.0.fetch_add(3_600, Ordering::AcqRel) * 1_000
        }
    }

    /// A monotonic clock that moves `step` at every read.
    struct Stepping {
        at: Mutex<std::time::Duration>,
        step: std::time::Duration,
    }

    impl MonotonicClock for Stepping {
        fn elapsed(&self) -> std::time::Duration {
            let mut at = self.at.lock().unwrap();
            *at += self.step;
            *at
        }
    }

    /// A drain's budget is measured on the monotonic clock: a wall clock set
    /// back while it runs does not stretch it. One row more than MDK retries
    /// in one advance is retained past a commit Bob takes in late: the first
    /// advance applies the commit and reads all but one, and only a second
    /// advance reads the last. With room in the budget it runs, and with the
    /// budget spent it does not, however far the wall clock went back.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_wall_clock_set_back_does_not_stretch_a_drains_budget() {
        const ONE_ADVANCES_ROWS: usize = 64;
        for (step, read_all) in [(0, true), (2, false)] {
            let (convergence, bob) = still_convergence();
            let alice = Party::open();
            let (relay, group, wrap) = bob_invited(&alice, &bob).await;
            assert!(matches!(
                accepted(&bob, &a_state(), &wrap).await,
                WelcomeAcceptance::Ingested(_)
            ));
            route(&bob, &group, &[&relay]);
            let commit = a_commit(&alice, &relay, &group).await;
            let mut rows = Vec::new();
            for _ in 0..=ONE_ADVANCES_ROWS {
                rows.push(a_message(&alice, &relay, &group).await);
            }
            retained_by_a_finishing_plane(&bob, &a_state(), &rows).await;
            assert!(screened(&bob, &commit).await.is_ok());
            convergence.advance_ms(2 * cgka_engine::canonicalization::V1_SETTLEMENT_QUIESCENCE_MS);

            let state = ReceiveState::new(
                Arc::new(SetBackEachRead(AtomicU64::new(0))),
                Arc::new(Stepping {
                    at: Mutex::default(),
                    step: std::time::Duration::from_secs(step),
                }),
            );
            let mut rx = bob
                .host
                .receive(DriveMode::FinishOnly)
                .await
                .expect("a hold");
            let (mut applied, mut read) = (false, 0);
            // MDK ends an advance on its own clock too, so on a slow machine
            // a drain may read nothing yet: the one judged is the first that
            // reads.
            for _ in 0..crate::relay::retick::MAX_CONVERGENCE_RETICKS {
                let drained = state
                    .advance(
                        &mut rx,
                        &bob.host,
                        &group,
                        std::time::Duration::from_secs(1),
                    )
                    .await;
                let Ok(Ok(effects)) = drained else {
                    panic!("the drain is made");
                };
                applied |= effects
                    .events
                    .iter()
                    .any(|event| matches!(event, GroupEvent::EpochChanged { .. }));
                read = effects
                    .events
                    .iter()
                    .filter(|event| matches!(event, GroupEvent::MessageReceived { .. }))
                    .count();
                if read > 0 || !still_owes_advance(&mut rx, &group) {
                    break;
                }
            }
            drop(rx);
            assert!(applied, "premise: a drain applies the commit");
            assert_eq!(
                read == rows.len(),
                read_all,
                "with {step}s at every read of a 1s budget"
            );
            assert!(read > 0, "premise: a drain reads rows");
        }
    }

    /// Only a join MDK refuses for a change of this device's own waits for that
    /// change: never one refused for the quarantine until the next open.
    #[test]
    fn only_a_join_behind_this_devices_own_change_awaits_it() {
        use cgka_traits::engine_state::InvalidTransition;
        let refused = |from, to| {
            EngineError::InvalidTransition(InvalidTransition {
                from,
                to,
                reason: "",
            })
        };
        for from in ["ActiveMember", "PendingPublish", "Merging"] {
            assert!(awaits_own_change(&refused(from, "JoinWelcome")), "{from}");
            assert!(!awaits_own_change(&refused(from, "Stable")), "{from}");
        }
        for from in ["RewindRestoreFailed", "Recovering", "Unrecoverable"] {
            assert!(!awaits_own_change(&refused(from, "JoinWelcome")), "{from}");
        }
        assert!(!awaits_own_change(&EngineError::InvalidWelcome));
    }

    /// The state holds circles' ids and the ids of events they owe; its
    /// rendering names none of them (Security Rule 15).
    #[test]
    fn receive_state_debug_redacts_every_circle_and_event_it_holds() {
        let state = a_state();
        let circle = GroupId::new(vec![0x4e; 32]);
        let event = EventId::from_byte_array([0x6f; 32]);
        state.hold_pager_commits(&circle, [&event]);
        state.hold_live_replay(&circle);
        state.owe_advance(std::slice::from_ref(&circle));
        assert!(state.refused.record(&circle, &[event], 1));
        let _ = state
            .stall()
            .observe_resource_refusal(circle.clone(), EpochId(7), 1);
        crate::assert_debug_redacted!(
            state,
            "ReceiveState",
            &[&hex::encode(circle.as_slice()), &event.to_hex()]
        );
    }
}
