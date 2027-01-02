//! MDK's maintenance pass on the session host, and the marks it reads: which
//! circles this session has caught up with, and when the runtime last had
//! work.
//!
//! A pass runs in a hold that may send, foreground or permitted background,
//! and authors no self-update for a circle this session has not caught up
//! with or that the epoch-stall detector holds. Expired `KeyPackage` private
//! material is deleted at the start of every hold, whatever it may send.
//!
//! A pass starts at most one circle's self-update, and the next circle's only
//! after a random gap ([`SessionHost::spaced`]): the commits stay on their
//! relays, and two made in the same second would link their circles. One the
//! engine makes outside a pass, from its queue or as its own rotation after a
//! restored epoch, begins the gap when it is first found made.

use std::collections::HashSet;
use std::sync::{Mutex as StdMutex, MutexGuard, PoisonError};
use std::time::Duration;

use cgka_traits::maintenance::{
    GroupEvolutionSemantic, KeyPackageLifecycleState, MaintenanceObligation, MaintenancePhase,
    MaintenanceTrigger,
};
use cgka_traits::storage::{MaintenanceStorage, OutboundIntentStorage};
use cgka_traits::Timestamp;
use marmot_session::{
    AccountResult, ForeignSlotOutcome, MaintenanceDue, TransportRoutingPolicy as _,
};
use rand::rngs::OsRng;
use rand::RngCore as _;

use super::host::{Drive, Receive, Runtime, RuntimeReads, SessionHost};
use super::key_packages::{self, KeyPackageState, SlotRead};
use super::receive::ReceiveState;
use super::types::{AccountDeviceEffects, EpochState, GroupId, MessageId, SendIntent};
use crate::nostr::error::NostrError;
use crate::relay::runtime_transport::naming_no_key_package_relay;

/// How long after a run owed work, and a stored time that run saw, are tried
/// again: MDK's worker's spacing.
const OWED_RETRY: Duration = Duration::from_secs(15);

/// A held circle's hold ends when its catch-up completes or its stall clears,
/// each of which starts a drive of its own, never at an instant.
const HOLD_HAS_NO_CLOCK_END: Timestamp = Timestamp(u64::MAX);

/// The gap between a pass that started one circle's self-update and a pass
/// that may start another's.
pub const SELF_UPDATE_GAP_MIN_MS: u64 = 2_000;
pub const SELF_UPDATE_GAP_MAX_MS: u64 = 30_000;

/// How long a self-update the engine holds queued keeps every other
/// circle's from being started, from when one is first found: the longest gap
/// and two of the spacings passes are tried at. MDK makes a queued intent at
/// its circle's next advance and never expires one, so with no end a circle
/// whose relays refuse it would hold the rest for good.
const QUEUED_HOLD: Duration = Duration::from_millis(SELF_UPDATE_GAP_MAX_MS)
    .saturating_add(OWED_RETRY)
    .saturating_add(OWED_RETRY);

const UNLISTED: &str = "the circles cannot be listed";
const PASS_FAILED: &str = "the maintenance pass failed";
const UNRECORDED: &str = "the KeyPackage record cannot be written";

/// A run: a hold that found work due, or whose sends the latch cut, whether
/// or not it could make a pass. Its uptime spaces what stays owed; its wall
/// second tells a stored time it saw from one stored since.
#[derive(Clone, Copy)]
struct Run {
    uptime: Duration,
    wall: Timestamp,
}

/// What the host keeps for its maintenance passes.
#[derive(Default)]
pub struct MaintenanceMarks {
    caught_up: StdMutex<HashSet<GroupId>>,
    /// Caught-up circles whose post-join grace this session has started.
    grace_started: StdMutex<HashSet<GroupId>>,
    last_run: StdMutex<Option<Run>>,
    key_package_replaced: StdMutex<Option<Replacement>>,
    spacing: StdMutex<Spacing>,
}

/// An obligation as it stood when its circle had the slot: a repair asked of
/// it since, or a new one, has not had it.
#[derive(Clone, PartialEq, Eq, Hash)]
struct Turn {
    group: GroupId,
    obligation: MessageId,
    /// Where its trigger puts it in MDK's pass.
    rank: u8,
}

/// How this session spaces the self-updates its passes start. Kept in memory:
/// a new session starts with no gap.
#[derive(Default)]
struct Spacing {
    /// The uptime at which the gap after the last self-update ends.
    until: Option<Duration>,
    /// The circle whose start began that gap, whose own retry does not wait
    /// for it; `None` after a self-update made outside a pass.
    of: Option<GroupId>,
    /// The turns taken this round: the next passes leave another circle
    /// unheld first, so one whose self-update MDK will not start starves
    /// none.
    had_slot: HashSet<Turn>,
    /// The uptime since which every look has found a self-update queued,
    /// made outside a pass or waited after, and whether one made past
    /// [`QUEUED_HOLD`] from then has begun a gap, which no later one does.
    outside: Option<(Duration, bool)>,
    /// The self-update commits found made so far; `None` until first read.
    made: Option<HashSet<MessageId>>,
    /// The draw a test's gaps are made from, in place of the CSPRNG's.
    #[cfg(test)]
    draw: Option<u64>,
}

impl Spacing {
    /// Begins the gap at `uptime`, drawn anew, after `of`'s start.
    fn begin_gap(&mut self, uptime: Duration, of: Option<GroupId>) {
        #[cfg(test)]
        let draw = self.draw.unwrap_or_else(|| OsRng.next_u64());
        #[cfg(not(test))]
        let draw = OsRng.next_u64();
        self.until = Some(uptime.saturating_add(gap_of(draw)));
        self.of = of;
    }

    /// At `uptime`: the slot among `ready`, in pass order; the uptime at
    /// which a circle that could start stops waiting for the gap or for a
    /// queued self-update; and whether one waits for a pass because another
    /// has the slot or `made` is unknown.
    ///
    /// A self-update in `made` that no pass noted was made outside one, and
    /// the gap begins here. One `queued` can be made at any advance, so it
    /// holds every circle. Neither may hold them for good: the hold ends
    /// [`QUEUED_HOLD`] after such were first found, and of those found made
    /// later only the first begins a gap.
    fn turn(
        &mut self,
        uptime: Duration,
        ready: &[Turn],
        queued: bool,
        made: Option<HashSet<MessageId>>,
    ) -> (Option<Turn>, Option<Duration>, bool) {
        self.had_slot.retain(|turn| ready.contains(turn));
        let known = made.is_some();
        let mut found = false;
        if let Some(made) = made {
            found = self.made.as_ref().is_some_and(|seen| !made.is_subset(seen));
            self.made = Some(made);
        }
        let waits = |until: Option<Duration>| until.is_some_and(|until| uptime < until);
        let outside = queued || found || (self.of.is_none() && waits(self.until));
        let (since, spent) = self.outside.unwrap_or((uptime, false));
        let end = since.saturating_add(QUEUED_HOLD);
        let late = found && end <= uptime;
        if found && !(late && spent) {
            self.begin_gap(uptime, None);
        }
        self.outside = outside.then_some((since, spent || late));
        let queued_until = queued.then_some(end);
        let others = ready
            .iter()
            .any(|turn| Some(&turn.group) != self.of.as_ref());
        let slot = if !known || waits(queued_until) || (others && waits(self.until)) {
            None
        } else {
            ready
                .iter()
                .find(|turn| !self.had_slot.contains(*turn))
                .or_else(|| ready.first())
                .cloned()
        };
        let gap = [
            self.until.filter(|_| others),
            queued_until.filter(|_| !ready.is_empty()),
        ]
        .into_iter()
        .flatten()
        .max();
        let owed = slot.as_ref().map_or(!known && !ready.is_empty(), |slot| {
            ready
                .iter()
                .any(|turn| turn.group != slot.group && !self.had_slot.contains(turn))
        });
        (slot, gap, owed)
    }
}

/// The gap a CSPRNG draw gives: whole milliseconds, uniform over the range.
const fn gap_of(draw: u64) -> Duration {
    let span = SELF_UPDATE_GAP_MAX_MS - SELF_UPDATE_GAP_MIN_MS + 1;
    Duration::from_millis(SELF_UPDATE_GAP_MIN_MS + draw % span)
}

/// What a pass holds, and what it may start.
struct Spaced {
    /// The circles no self-update is authored for: [`SessionHost::held`]'s,
    /// and every other that owes one but [`Self::slot`].
    held: Vec<GroupId>,
    /// Circles that owe one behind an unsent removal: never the slot, and
    /// held in the pass. Apart from `held`, because to the wait their
    /// self-update stays owed work, tried at the spacing.
    removal_unsent: Vec<GroupId>,
    /// The one circle whose self-update the pass may start.
    slot: Option<Turn>,
    /// The uptime at which a circle whose self-update could be started stops
    /// waiting: for the gap, for a queued one ([`QUEUED_HOLD`]), or after a
    /// refusal (`PublishGate::commit_wait`).
    gap: Option<Duration>,
    /// A circle that could start waits for a pass: another has the slot, or
    /// the store cannot say what was made. Owed work, tried at the spacing.
    owed: bool,
}

/// Whether a pass at `now` starts the obligation's self-update unless
/// something holds it: MDK starts none from a phase that still waits, and one
/// in its jitter only once that has ended.
fn startable(obligation: &MaintenanceObligation, now: Timestamp) -> bool {
    match obligation.phase {
        MaintenancePhase::CatchUp
        | MaintenancePhase::EoseTimeout
        | MaintenancePhase::Grace
        | MaintenancePhase::Quiet
        | MaintenancePhase::Complete
        | MaintenancePhase::Failed => false,
        MaintenancePhase::Jitter => obligation.not_before.is_some_and(|at| at <= now),
        MaintenancePhase::Overdue
        | MaintenancePhase::Paused
        | MaintenancePhase::ClockSkewBlocked
        | MaintenancePhase::PendingPublication
        | MaintenancePhase::Fanout
        | MaintenancePhase::Retry
        | MaintenancePhase::SupersededByConvergence => true,
    }
}

/// The order MDK's pass reaches the obligations in.
fn pass_order(obligation: &MaintenanceObligation) -> (u32, u8, Timestamp, Timestamp) {
    let priority = match obligation.trigger {
        MaintenanceTrigger::Manual => 0,
        MaintenanceTrigger::PostJoin => 1,
        MaintenanceTrigger::Periodic => 2,
    };
    (
        obligation.attempt_count,
        priority,
        obligation.not_before.unwrap_or(obligation.created_at),
        obligation.created_at,
    )
}

/// What a pass that replaced the current `KeyPackage` made current.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Replacement {
    /// A package a Welcome consumed before a relay acknowledged it.
    Consumed,
    /// A package no Welcome has consumed. Ordered last: of the replacements
    /// nobody has asked about yet, it is the one told.
    Unconsumed,
}

impl Replacement {
    /// Whether a Welcome had consumed the package when it became current.
    #[must_use]
    pub const fn consumed(self) -> bool {
        matches!(self, Self::Consumed)
    }
}

fn locked<T>(mutex: &StdMutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl MaintenanceMarks {
    fn note_replaced(&self, replacement: Replacement) {
        let mut kept = locked(&self.key_package_replaced);
        *kept = (*kept).max(Some(replacement));
    }
}

impl SessionHost {
    /// Records that `group` is caught up in this session: one fetch of its
    /// circle has been answered to the end.
    pub fn mark_caught_up(&self, group: &GroupId) {
        locked(&self.marks().caught_up).insert(group.clone());
    }

    /// Forgets that `group` — or, with `None`, every circle — is caught up:
    /// what was fetched may have gone stale since.
    pub fn forget_caught_up(&self, group: Option<&GroupId>) {
        let marks = self.marks();
        let (mut caught_up, mut started) = (locked(&marks.caught_up), locked(&marks.grace_started));
        if let Some(group) = group {
            caught_up.remove(group);
            started.remove(group);
        } else {
            caught_up.clear();
            started.clear();
        }
    }

    /// Whether `group` is caught up in this session.
    #[must_use]
    pub fn is_caught_up(&self, group: &GroupId) -> bool {
        locked(&self.marks().caught_up).contains(group)
    }

    /// What a pass replaced the current `KeyPackage` with since this was last
    /// asked; `None` when none did.
    pub fn take_key_package_replaced(&self) -> Option<Replacement> {
        locked(&self.marks().key_package_replaced).take()
    }

    /// The account's `KeyPackage`, as the runtime keeps it.
    ///
    /// # Errors
    ///
    /// When the record cannot be read.
    pub async fn key_package_state(&self) -> Result<KeyPackageState, NostrError> {
        key_package_state_of(&*self.reading().await?)
    }

    /// How long until a pass has work, from the runtime's own schedule; `None`
    /// when nothing is scheduled, as no first `KeyPackage` is before a tick
    /// gives the store a slot. Arms no timer. A hold that may not send counts
    /// as a run, as MDK's worker counts a gated one, so a timer armed from
    /// this never fires back to back; one is armed only where a hold can make
    /// a pass.
    pub async fn maintenance_wait_ms(&self, state: &ReceiveState) -> Option<u64> {
        let rt = self.reading().await.ok()?;
        self.wait_ms(&*rt, state)
    }

    /// [`Self::maintenance_wait_ms`], read through the lock its caller holds.
    fn wait_ms(&self, rt: &dyn RuntimeReads, state: &ReceiveState) -> Option<u64> {
        let groups = rt.live_group_ids().ok()?;
        let now = rt.wall_clock_now();
        let spaced = self.spaced(state, &groups, now);
        let due = maintenance_due_of(rt, &spaced.held);
        let wait = self.wait(due, now, &spaced)?;
        Some(u64::try_from(wait.as_millis()).unwrap_or(u64::MAX))
    }

    /// [`wait_for`], counting what `spaced` owes a pass for, or sooner the
    /// end of what a circle's self-update waits for ([`gap_wait`]).
    fn wait(&self, mut due: MaintenanceDue, now: Timestamp, spaced: &Spaced) -> Option<Duration> {
        due.retry_while_owed |= spaced.owed;
        let (last, uptime) = (*locked(&self.marks().last_run), self.uptime());
        wait_for(due, now, last, uptime)
            .into_iter()
            .chain(gap_wait(spaced.gap, last, uptime))
            .min()
    }

    fn note_run(&self, wall: Timestamp) {
        *locked(&self.marks().last_run) = Some(Run {
            uptime: self.uptime(),
            wall,
        });
    }

    /// Of `groups`, those a pass authors no self-update for: not caught up in
    /// this session, held behind a stall, or left ([`Receive::left`]).
    fn held(&self, state: &ReceiveState, groups: &[GroupId]) -> Vec<GroupId> {
        let Some(left) = self.notes().left_groups() else {
            return groups.to_vec();
        };
        let caught_up = locked(&self.marks().caught_up);
        let mut held: Vec<GroupId> = groups
            .iter()
            .filter(|group| left.contains(group) || !caught_up.contains(*group))
            .cloned()
            .collect();
        drop(caught_up);
        for stalled in state.stalled_groups(groups) {
            if !held.contains(&stalled) {
                held.push(stalled);
            }
        }
        held
    }

    /// What a pass at `now` holds so that it starts at most one circle's
    /// self-update, and none while the gap after the last one runs:
    /// [`Self::held`] and every other circle that owes a self-update but the
    /// slot.
    ///
    /// The slot goes round the circles whose self-update the pass can start,
    /// in the order MDK's pass reaches them, so the hold changes how many are
    /// started and no circle starves. MDK counts no attempt against an
    /// obligation it finds held and starts it at the first pass that leaves
    /// it unheld.
    ///
    /// The engine makes a queued intent at its circle's next advance, in no
    /// pass, and queues a send behind one: such a circle has no slot. Every
    /// self-update the engine makes is staged under a stored record that
    /// names its event, so one made outside a pass is found here
    /// ([`Spacing::turn`]).
    fn spaced(&self, state: &ReceiveState, groups: &[GroupId], now: Timestamp) -> Spaced {
        let mut held = self.held(state, groups);
        let Ok(mut owed) = self.store().list_maintenance_obligations() else {
            return Spaced {
                held: groups.to_vec(),
                removal_unsent: Vec::new(),
                slot: None,
                gap: None,
                owed: false,
            };
        };
        let (queued, queued_self_update) = self.queued(groups, &held);
        owed.retain(|obligation| {
            !matches!(
                obligation.phase,
                MaintenancePhase::Complete | MaintenancePhase::Failed
            ) && groups.contains(&obligation.group_id)
                && !held.contains(&obligation.group_id)
        });
        // Read from the snapshot, so the wait and the pass it arms judge
        // alike.
        let (removal_unsent, mut owed): (Vec<_>, Vec<_>) =
            owed.into_iter().partition(|obligation| {
                self.view(&obligation.group_id)
                    .is_some_and(|view| view.removal_unsent)
            });
        owed.sort_by_key(pass_order);
        // A refused self-update is made again no sooner than its circle's wait
        // ends, the user's repair too (T-REFUSED-REMAKE).
        let refused_until =
            |obligation: &MaintenanceObligation| self.gate().commit_wait(&obligation.group_id);
        let ready: Vec<Turn> = owed
            .iter()
            .filter(|obligation| {
                startable(obligation, now)
                    && !queued.contains(&obligation.group_id)
                    && refused_until(obligation).is_none()
            })
            .map(|obligation| Turn {
                group: obligation.group_id.clone(),
                obligation: obligation.id.clone(),
                rank: pass_order(obligation).1,
            })
            .collect();
        let wait_ends = owed
            .iter()
            .filter(|obligation| startable(obligation, now))
            .filter_map(refused_until)
            .min();
        let made = self.self_updates_made();
        let (slot, gap, owed_pass) =
            locked(&self.marks().spacing).turn(self.uptime(), &ready, queued_self_update, made);
        for obligation in &owed {
            let group = &obligation.group_id;
            let slot = slot.as_ref().map(|slot| &slot.group);
            if slot != Some(group) && !held.contains(group) {
                held.push(group.clone());
            }
        }
        Spaced {
            held,
            removal_unsent: removal_unsent
                .into_iter()
                .map(|obligation| obligation.group_id)
                .collect(),
            slot,
            gap: [gap, wait_ends].into_iter().flatten().min(),
            owed: owed_pass,
        }
    }

    /// Of `groups` outside `held`, those holding an intent the engine has
    /// queued, and whether any of those is a self-update. A queue that
    /// cannot be read counts as holding one.
    fn queued(&self, groups: &[GroupId], held: &[GroupId]) -> (Vec<GroupId>, bool) {
        let (mut queued, mut self_update) = (Vec::new(), false);
        for group in groups.iter().filter(|group| !held.contains(group)) {
            let Ok(intents) = self.store().list_queued_outbound_intents(group) else {
                queued.push(group.clone());
                self_update = true;
                continue;
            };
            if !intents.is_empty() {
                queued.push(group.clone());
            }
            self_update |= intents
                .iter()
                .any(|queued| matches!(queued.intent, SendIntent::SelfUpdate { .. }));
        }
        (queued, self_update)
    }

    /// The events of the self-updates MDK's store records as made, each
    /// staged under a record that names it; `None` when it cannot say.
    fn self_updates_made(&self) -> Option<HashSet<MessageId>> {
        let evolutions = self.store().list_group_evolutions().ok()?;
        Some(
            evolutions
                .into_iter()
                .filter(|evolution| {
                    matches!(
                        evolution.semantic,
                        GroupEvolutionSemantic::SelfUpdate { .. }
                    )
                })
                .filter_map(|evolution| evolution.signed_message_id)
                .collect(),
        )
    }

    /// Reads the self-updates made before this session's first hold can make
    /// one, so that one its first advance makes is found made by its pass.
    fn note_made_before(&self) {
        if locked(&self.marks().spacing).made.is_some() {
            return;
        }
        let made = self.self_updates_made();
        let mut spacing = locked(&self.marks().spacing);
        spacing.made = spacing.made.take().or(made);
    }

    /// Records that a pass has ended that left `slot` unheld: the gap starts
    /// here if it started the self-update, and the slot goes to the next
    /// circle either way.
    fn note_slot(&self, slot: &Turn, started: bool) {
        let made = self.self_updates_made();
        let mut spacing = locked(&self.marks().spacing);
        if started {
            spacing.begin_gap(self.uptime(), Some(slot.group.clone()));
        }
        // The pass's own is not one made outside it.
        if made.is_some() {
            spacing.made = made;
        }
        if !spacing.had_slot.insert(slot.clone()) {
            // Every circle that could start has had it: a new round.
            spacing.had_slot.clear();
            spacing.had_slot.insert(slot.clone());
        }
    }
}

fn held_until(held: &[GroupId]) -> Vec<(GroupId, Timestamp)> {
    held.iter()
        .map(|group| (group.clone(), HOLD_HAS_NO_CLOCK_END))
        .collect()
}

/// A read that fails is owed work with no stored time, as MDK's worker
/// counts it: tried at the spacing, never back to back.
fn due_or_owed(read: AccountResult<MaintenanceDue>) -> MaintenanceDue {
    read.unwrap_or(MaintenanceDue {
        at: None,
        retry_while_owed: true,
    })
}

/// When the runtime next has work, `held` having none of their own.
///
/// It counts a package to make for any account with an own relay; a store
/// without a slot is one no pass makes any for, so no such wake is owed it
/// (tracker `T-KP-FIRST-CLOCK`). Whatever else is owed is still counted.
fn maintenance_due_of(rt: &dyn RuntimeReads, held: &[GroupId]) -> MaintenanceDue {
    let held = held_until(held);
    let read = || rt.maintenance_due(&held);
    let slotless = key_package_state_of(rt).is_ok_and(|state| state.slot.is_none());
    due_or_owed(if slotless {
        naming_no_key_package_relay(read)
    } else {
        read()
    })
}

/// How long from `now` and `uptime` until `due` gives a pass work, as MDK's
/// worker plans its runs: owed work, and a stored time `last` already saw,
/// once [`OWED_RETRY`] has passed since `last`; a stored time stored since,
/// when it comes. `None` when nothing is due.
fn wait_for(
    due: MaintenanceDue,
    now: Timestamp,
    last: Option<Run>,
    uptime: Duration,
) -> Option<Duration> {
    let spaced = last.map_or(Duration::ZERO, |run| {
        run.uptime.saturating_add(OWED_RETRY).saturating_sub(uptime)
    });
    let owed = due.retry_while_owed.then_some(spaced);
    let timed = due.at.filter(|at| *at != HOLD_HAS_NO_CLOCK_END).map(|at| {
        if last.is_some_and(|run| at <= run.wall) {
            spaced
        } else {
            Duration::from_secs(at.0.saturating_sub(now.0))
        }
    });
    owed.into_iter().chain(timed).min()
}

/// How long until what ends at uptime `gap` lets a pass start the
/// self-update waiting for it; `None` for an end `last` already saw, after
/// which the self-update is owed work like any other.
fn gap_wait(gap: Option<Duration>, last: Option<Run>, uptime: Duration) -> Option<Duration> {
    gap.filter(|until| last.is_none_or(|run| run.uptime < *until))
        .map(|until| until.saturating_sub(uptime))
}

impl Drive<'_> {
    /// The maintenance pass, if the hold may send and the runtime has work:
    /// expired `KeyPackage` material deleted, the `KeyPackage` published or
    /// replaced when due, owed fanouts and Welcomes retried, and the
    /// self-updates MDK owes made. Its effects are folded here, in this hold,
    /// and returned for the caller to deliver, never to fold again.
    ///
    /// # Errors
    ///
    /// When the circles cannot be listed or the pass fails; fixed text.
    pub async fn run_maintenance(
        &mut self,
        state: &ReceiveState,
    ) -> Result<AccountDeviceEffects, NostrError> {
        let host = self.host();
        let now = self.wall_clock_now();
        if host.gate().cut_short() {
            host.note_run(now);
            return Ok(AccountDeviceEffects::default());
        }
        let groups = self
            .live_group_ids()
            .map_err(|_| NostrError::MdkError(UNLISTED))?;
        self.start_post_join_grace(&groups);
        let spaced = host.spaced(state, &groups, now);
        if !self.pass_due(&spaced, now) {
            return Ok(AccountDeviceEffects::default());
        }
        host.note_run(now);
        let Some(permit) = host.gate().open_for_pass() else {
            return Ok(AccountDeviceEffects::default());
        };
        let ran = self.run_spaced(spaced).await;
        drop(permit);
        let effects = ran.map_err(|_| NostrError::MdkError(PASS_FAILED))?;
        state.fold(self, host, &effects);
        crate::nostr::mls::fold_effects(self, host, &effects);
        Ok(effects)
    }

    /// The maintenance that is due, authoring nothing for a circle this
    /// session has not caught up with or that stalls ([`SessionHost::held`],
    /// as [`Self::run_maintenance`] holds): a self-update made from an epoch
    /// the circle has moved past forks it. Self-updates are spaced as there
    /// ([`SessionHost::spaced`]), and the pass is a run as one made there
    /// is: what it leaves owed is tried at the spacing, by any hold. Nothing
    /// is folded here.
    ///
    /// # Errors
    ///
    /// When the circles cannot be listed, run nothing; otherwise MDK's.
    pub async fn run_due_maintenance(
        &mut self,
        state: &ReceiveState,
    ) -> AccountResult<AccountDeviceEffects> {
        let groups = self.live_group_ids()?;
        let (host, now) = (self.host(), self.wall_clock_now());
        let spaced = host.spaced(state, &groups, now);
        host.note_run(now);
        self.run_spaced(spaced).await
    }

    /// [`SessionHost::maintenance_wait_ms`], read in this hold, whose lock
    /// that one would wait for.
    #[must_use]
    pub fn maintenance_wait_ms(&self, state: &ReceiveState) -> Option<u64> {
        self.host().wait_ms(&***self, state)
    }

    /// MDK's pass under `spaced`'s holds, and what it did with the slot
    /// noted. A pass that failed, or whose circle's mark cannot be read,
    /// counts as having started the slot's self-update.
    async fn run_spaced(&mut self, spaced: Spaced) -> AccountResult<AccountDeviceEffects> {
        let slot = spaced.slot.as_ref().map(|slot| &slot.group);
        let before = slot.map(|slot| self.self_update_mark(slot));
        let held = [spaced.held, spaced.removal_unsent].concat();
        let ran = self.run_due_maintenance_holding(&held).await;
        if let (Some(slot), Some(before)) = (&spaced.slot, before) {
            let moved = self.self_update_mark(&slot.group) != before;
            self.host()
                .note_slot(slot, ran.is_err() || before.is_none() || moved);
        }
        ran
    }

    /// What differs after a pass that started `group`'s self-update: MDK
    /// moves the circle's epoch state when it stages or confirms the commit,
    /// and counts an attempt on the obligation for one it made and did not
    /// confirm. `None` when the store cannot say.
    fn self_update_mark(&self, group: &GroupId) -> Option<(Option<EpochState>, u64)> {
        let owed = self
            .host()
            .store()
            .list_maintenance_obligations_for_group(group)
            .ok()?;
        let attempts = owed
            .iter()
            .map(|obligation| u64::from(obligation.attempt_count))
            .sum();
        Some((self.epoch_state(group), attempts))
    }

    /// The current `KeyPackage`'s reference before a pass, `None` when there
    /// is none.
    pub(super) fn package_before_pass(&self) -> AccountResult<Option<Vec<u8>>> {
        self.key_package_maintenance_status()
            .map(|record| record.and_then(|record| record.current_key_package_ref))
    }

    /// Notes what a pass made the current `KeyPackage`, if it is not the one
    /// `before` read; nothing when `before` could not be read, which cannot
    /// tell a replacement from the package already current.
    pub(super) fn note_pass_replaced(&self, before: AccountResult<Option<Vec<u8>>>) {
        let Ok(before) = before else {
            return;
        };
        if let Some((current, replacement)) = current_package(self) {
            if before != Some(current) {
                self.host().marks().note_replaced(replacement);
            }
        }
    }

    /// Starts MDK's post-join grace for each caught-up circle of `groups`
    /// whose grace this session has not started: the self-update a joiner
    /// owes is made only after catch-up. A circle whose mark fails is tried
    /// again at the next pass.
    fn start_post_join_grace(&mut self, groups: &[GroupId]) {
        let marks = self.host().marks();
        let due: Vec<GroupId> = {
            let caught_up = locked(&marks.caught_up);
            let started = locked(&marks.grace_started);
            groups
                .iter()
                .filter(|group| caught_up.contains(*group) && !started.contains(*group))
                .cloned()
                .collect()
        };
        for group in due {
            if self
                .local(Some(&group), |rt| rt.mark_post_join_eose(&group))
                .is_ok()
            {
                locked(&marks.grace_started).insert(group);
            }
        }
    }

    /// Whether the runtime has work at `now` ([`SessionHost::wait`]).
    fn pass_due(&self, spaced: &Spaced, now: Timestamp) -> bool {
        let due = maintenance_due_of(&***self, &spaced.held);
        self.host().wait(due, now, spaced) == Some(Duration::ZERO)
    }

    /// Acts on what the account's own relays were found serving: provisions
    /// the slot of a store that has none, replaces this account's
    /// publications this device did not make, and marks the relays that lost
    /// the current one or serve an older one. The next pass publishes.
    ///
    /// # Errors
    ///
    /// When the record cannot be read or written; fixed text.
    pub async fn note_own_slot_read(
        &mut self,
        read: &SlotRead,
    ) -> Result<ForeignSlotOutcome, NostrError> {
        let host = self.host();
        if let Some(slot) = &read.provision {
            key_packages::provision_slot(host.store(), slot)
                .map_err(|_| NostrError::MdkError(UNRECORDED))?;
        }
        let mut outcome = ForeignSlotOutcome::default();
        if !read.foreign.is_empty() {
            // The replacement deletes what it cannot outrank, by id.
            if let Some(permit) = host.gate().open_for_pass() {
                let replaced = self.replace_foreign_slot_publications(&read.foreign).await;
                drop(permit);
                outcome = replaced.map_err(|_| NostrError::MdkError(UNRECORDED))?;
            }
        }
        self.local(None, |rt| {
            rt.refill_emptied_slot(&read.empty)?;
            rt.replay_key_package_to_stale_relays(&read.stale)
        })
        .map_err(|_| NostrError::MdkError(UNRECORDED))?;
        Ok(outcome)
    }

    /// Has MDK republish the current `KeyPackage` when an own relay is not
    /// among the relays its record publishes it to: one the user added
    /// since, which no pass sends it to (tracker `T-KP-ADDED-RELAY`).
    ///
    /// Called after a pass. A replacement goes to the own relays as they are
    /// when it is sent: MDK republishes nothing while one waits, and is not
    /// asked where it would make one itself, which its passes do when it is
    /// due. A stored event this build's template no longer matches is never
    /// sent: MDK makes a fresh package instead, its own rule, once per
    /// signing build. Once asked, MDK's record names the relay, and what it
    /// did not take MDK's passes send again at their own spacing, so what
    /// fails here is left to them.
    pub async fn republish_key_package_to_added_relays(&mut self) {
        let host = self.host();
        let Ok(Some(record)) = self.key_package_maintenance_status() else {
            return;
        };
        let targets = &record.publication_targets;
        let named = |relay| targets.iter().any(|target| target.endpoint == relay);
        if host
            .routing()
            .key_package_endpoints()
            .into_iter()
            .all(named)
            || self
                .local(None, Runtime::key_package_republish_falls_back)
                .unwrap_or(true)
        {
            return;
        }
        if let Some(permit) = host.gate().open_for_pass() {
            let _ = self.republish_key_package().await;
            drop(permit);
        }
    }
}

fn key_package_state_of(rt: &dyn RuntimeReads) -> Result<KeyPackageState, NostrError> {
    rt.key_package_maintenance_status()
        .map(|record| KeyPackageState::of(record.as_ref()))
        .map_err(|_| NostrError::MdkError(UNRECORDED))
}

/// Whether `record` holds private material MDK's sweep deletes at `now`.
fn has_expired(record: &KeyPackageLifecycleState, now: Timestamp) -> bool {
    let current = record.current_key_package.is_some()
        && record.current_not_after.is_some_and(|at| at <= now);
    let pending = record
        .pending_replacement
        .as_ref()
        .is_some_and(|pending| pending.not_after <= now);
    current
        || pending
        || record
            .retained_private_material
            .iter()
            .any(|kept| kept.delete_at() <= now)
}

/// The current `KeyPackage`'s reference, and what a pass replaced the last
/// with when it made that package current; `None` when there is none or it
/// cannot be read.
fn current_package(rx: &Receive<'_>) -> Option<(Vec<u8>, Replacement)> {
    let record = rx.key_package_maintenance_status().ok().flatten()?;
    let current = record.current_key_package_ref?;
    let replacement = if record.last_consumed_key_package_ref.as_ref() == Some(&current) {
        Replacement::Consumed
    } else {
        Replacement::Unconsumed
    };
    Some((current, replacement))
}

impl Receive<'_> {
    /// [`SessionHost::key_package_state`], as this hold finds it.
    ///
    /// # Errors
    ///
    /// When the record cannot be read.
    pub fn key_package_state(&self) -> Result<KeyPackageState, NostrError> {
        key_package_state_of(&**self)
    }

    /// This hold, once it has deleted the `KeyPackage` private material MDK
    /// judges expired, and that of a replaced package whose grace started
    /// later than the clock reads, sending nothing, when a read of the record
    /// finds any: every hold makes this call first, whatever it may send. What
    /// fails is tried at the next hold.
    pub(super) fn swept(mut self) -> Self {
        self.host().note_made_before();
        let now = self.wall_clock_now();
        let store = self.host().store();
        let mut expired = false;
        for (suite, mut record) in store.list_key_package_lifecycles().unwrap_or_default() {
            if key_packages::end_graces_started_after(&mut record, now) {
                let _ = store.put_key_package_lifecycle(suite, &record);
            }
            expired |= has_expired(&record, now);
        }
        if expired {
            let _ = self.local(None, Runtime::sweep_expired_key_package_private_material);
        }
        self
    }

    /// Forgets `group` on this device without sending anything, through MDK's
    /// `forget_group_local`, with what the planes keep of it.
    ///
    /// # Errors
    ///
    /// When MDK cannot forget it; fixed text.
    pub fn forget_group_local(
        &mut self,
        state: &ReceiveState,
        group: &GroupId,
    ) -> Result<bool, NostrError> {
        let forgot = self
            .local(Some(group), |rt| rt.forget_group_local(group))
            .map_err(|_| NostrError::MdkError("the circle cannot be forgotten"))?;
        state.forget_held_commits(group);
        self.host().forget_caught_up(Some(group));
        Ok(forgot)
    }
}

/// A `KeyPackage` event signed for a test to hand an inviter, and the slot it
/// is in.
#[cfg(any(test, feature = "test-utils"))]
#[derive(Clone)]
pub struct MintedKeyPackage {
    pub event: nostr::prelude::Event,
    pub key_package: cgka_traits::engine::KeyPackage,
    pub d_tag: String,
}

#[cfg(any(test, feature = "test-utils"))]
impl std::fmt::Debug for MintedKeyPackage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MintedKeyPackage").finish_non_exhaustive()
    }
}

/// A `KeyPackage` of `host`'s account, minted and signed but never sent.
///
/// Minted by its runtime into slot `existing_d` (a fresh one when the store
/// has none and `None` is given) and addressed to `relays`, which become the
/// host's own `KeyPackage` relays; no pass is open, so the publisher writes
/// to no relay.
///
/// # Errors
///
/// When `keys` are not the host's, `existing_d` is not the store's slot, the
/// event is not stamped after `prev_created_at`, or MDK refuses; fixed text.
#[cfg(any(test, feature = "test-utils"))]
pub async fn build_kp_maintenance_events(
    host: &SessionHost,
    keys: &nostr::prelude::Keys,
    relays: &[String],
    existing_d: Option<&str>,
    prev_created_at: Option<i64>,
) -> Result<MintedKeyPackage, NostrError> {
    use marmot_session::TransportRoutingPolicy;

    const UNMINTED: &str = "no KeyPackage was minted";
    if keys.public_key() != host.identity_pubkey() {
        return Err(NostrError::MdkError("another account's keys"));
    }
    let mut drive = host.drive().await?;
    let own = relays
        .iter()
        .cloned()
        .map(cgka_traits::TransportEndpoint)
        .collect();
    host.routing()
        .set_own(host.routing().local_inbox_endpoints(), own);
    let slot = existing_d.map_or_else(key_packages::mint_slot_id, str::to_owned);
    key_packages::provision_slot(host.store(), &slot)
        .map_err(|_| NostrError::MdkError(UNRECORDED))?;
    // Refused before any relay is written; the event is signed and kept.
    let _unsent = drive.publish_fresh_key_package().await;
    let record = drive
        .key_package_maintenance_status()
        .ok()
        .flatten()
        .ok_or(NostrError::MdkError(UNMINTED))?;
    drop(drive);
    if existing_d.is_some_and(|d| d != record.stable_slot_id) {
        return Err(NostrError::MdkError("the store keeps another slot"));
    }
    let pending = record
        .pending_replacement
        .ok_or(NostrError::MdkError(UNMINTED))?;
    let event = pending
        .signed_event
        .and_then(|artifact| {
            serde_json::from_slice::<transport_nostr_peeler::NostrTransportEvent>(&artifact.bytes)
                .ok()
        })
        .and_then(|stored| stored.to_verified_nostr_event().ok())
        .ok_or(NostrError::MdkError(UNMINTED))?;
    let stamped = i64::try_from(event.created_at.as_secs()).unwrap_or(i64::MAX);
    if prev_created_at.is_some_and(|prev| stamped <= prev) {
        return Err(NostrError::MdkError(
            "the event is not stamped after the last",
        ));
    }
    Ok(MintedKeyPackage {
        event,
        key_package: pending.key_package,
        d_tag: record.stable_slot_id,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;

    use base64::Engine as _;
    use cgka_traits::engine::KeyPackage;
    use cgka_traits::group::ProtocolProfile;
    use cgka_traits::maintenance::{
        KeyPackageLifecycleState, MaintenancePhase, MaintenanceTrigger,
    };
    use cgka_traits::storage::{KeyPackageBundleStorage, MaintenanceStorage};
    use cgka_traits::types::MessageId;
    use cgka_traits::{
        SystemWallClock, TransportEndpoint, TransportFanoutAttemptState, WallClock,
        DEFAULT_CIPHERSUITE_ID,
    };
    use marmot_session::ForeignSlotPublication;
    use nostr::prelude::{Event, Kind};

    use super::super::host::tests::{
        a_circle_bob_joined, found, found_at, Beside, Clocks, HandUptime, Party,
    };
    use super::super::receive::accept_welcome;
    use super::super::types::WelcomeAcceptance;
    use super::*;
    use crate::relay::fanout::DriveMode;
    use crate::relay::runtime_transport::BackgroundSends;
    use crate::relay::scripted_relay::{ScriptedRelay, Verdict};
    use crate::relay::VerifiedEvent;

    const DAY: u64 = 86_400;

    /// Wall-clock time that moves only when a test moves it.
    struct HandWall(AtomicU64);

    impl HandWall {
        fn now_secs(&self) -> u64 {
            self.0.load(Ordering::Acquire) / 1_000
        }

        fn set_secs(&self, secs: u64) {
            self.0.store(secs * 1_000, Ordering::Release);
        }
    }

    impl WallClock for HandWall {
        fn now(&self) -> Timestamp {
            Timestamp(self.now_secs())
        }

        fn now_ms(&self) -> u64 {
            self.0.load(Ordering::Acquire)
        }
    }

    /// A session's clocks, both moved by hand, and the receive state beside
    /// it.
    struct Hands {
        wall: Arc<HandWall>,
        uptime: Arc<HandUptime>,
    }

    impl Hands {
        fn new() -> Self {
            Self::at(SystemWallClock.now().0)
        }

        /// Hands whose wall reads `secs` at the start.
        fn at(secs: u64) -> Self {
            Self {
                wall: Arc::new(HandWall(AtomicU64::new(secs * 1_000))),
                uptime: Arc::default(),
            }
        }

        fn clocks(&self) -> Clocks {
            Clocks {
                wall: self.wall.clone(),
                uptime: self.uptime.clone(),
                ..Clocks::default()
            }
        }

        fn party(&self) -> Party {
            Party::open_beside(self.clocks(), Beside::default())
        }

        fn state(&self) -> ReceiveState {
            ReceiveState::new(self.wall.clone(), self.uptime.clone())
        }

        /// To `secs` on the wall, and past the owed work's spacing.
        fn to(&self, secs: u64) {
            self.wall.set_secs(secs);
            self.uptime.advance(OWED_RETRY);
        }
    }

    fn endpoints(relays: &[&ScriptedRelay]) -> Vec<TransportEndpoint> {
        relays
            .iter()
            .map(|relay| TransportEndpoint(relay.url().to_owned()))
            .collect()
    }

    /// `party`'s `KeyPackage`s go to `relays`.
    fn publishing_to(party: &Party, relays: &[&ScriptedRelay]) {
        party
            .host
            .routing()
            .set_own(endpoints(relays), endpoints(relays));
    }

    async fn provisioned(party: &Party) {
        let mut drive = party.host.drive().await.expect("a hold");
        let read = SlotRead {
            provision: Some(key_packages::mint_slot_id()),
            ..SlotRead::default()
        };
        let noted = drive.note_own_slot_read(&read).await;
        drop(drive);
        assert!(noted.is_ok());
    }

    async fn foreground_pass(party: &Party, state: &ReceiveState) -> AccountDeviceEffects {
        let mut drive = party.host.drive().await.expect("a hold");
        drive
            .run_maintenance(state)
            .await
            .unwrap_or_else(|_| panic!("the pass runs"))
    }

    async fn background_pass(party: &Party, state: &ReceiveState, sends: BackgroundSends) {
        let mut drive = party.host.drive_background(sends).await.expect("a hold");
        let ran = drive.run_maintenance(state).await;
        drop(drive);
        assert!(ran.is_ok());
    }

    async fn record(party: &Party) -> Option<KeyPackageLifecycleState> {
        party
            .host
            .reading()
            .await
            .expect("a runtime")
            .key_package_maintenance_status()
            .ok()
            .flatten()
    }

    fn key_packages_on(relay: &ScriptedRelay) -> Vec<Event> {
        relay
            .published()
            .into_iter()
            .filter(|event| event.kind.as_u16() == 30443)
            .collect()
    }

    fn bundles(party: &Party) -> usize {
        party
            .host
            .store()
            .stored_key_package_bundles()
            .expect("the bundles are listed")
            .len()
    }

    /// A party whose first `KeyPackage` was replaced at its refresh time,
    /// and that time.
    async fn a_replaced_package(hands: &Hands) -> (Party, ReceiveState, ScriptedRelay, u64) {
        let (party, state, relay) = (hands.party(), hands.state(), ScriptedRelay::start());
        publishing_to(&party, &[&relay]);
        provisioned(&party).await;
        foreground_pass(&party, &state).await;
        assert_eq!(
            key_packages_on(&relay).len(),
            1,
            "premise: the first is published"
        );
        let refresh = record(&party)
            .await
            .and_then(|record| record.refresh_at)
            .expect("a refresh time");
        hands.to(refresh.0);
        foreground_pass(&party, &state).await;
        assert_eq!(key_packages_on(&relay).len(), 2, "premise: it was replaced");
        let retained = record(&party)
            .await
            .expect("a record")
            .retained_private_material;
        assert_eq!(retained.len(), 1, "premise: the first is retained");
        assert_eq!(
            retained[0].replaced_at.0, refresh.0,
            "replaced when acknowledged"
        );
        (party, state, relay, refresh.0)
    }

    fn retained(record: Option<KeyPackageLifecycleState>) -> usize {
        record.map_or(0, |record| record.retained_private_material.len())
    }

    /// The slot a kind-30443 event is in.
    fn slot_of(event: &Event) -> Option<String> {
        event.tags.iter().find_map(|tag| {
            let tag = tag.clone().to_vec();
            (tag[0] == "d").then(|| tag[1].clone())
        })
    }

    /// The gift wrap of a Welcome to a circle founded with the package
    /// `party` signed into `publication`, as a founder that read it there
    /// founds one.
    async fn invited(party: &Party, publication: &Event) -> VerifiedEvent {
        let founder = Party::open();
        let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
        founder
            .host
            .routing()
            .set_inbox(party.id(), endpoints(&[&inbox]));
        let package = base64::engine::general_purpose::STANDARD
            .decode(&publication.content)
            .expect("base64 content");
        let read_in = MessageId::new(publication.id.to_bytes().to_vec());
        let member = KeyPackage::with_source_event_id(package, read_in)
            .with_protocol_profile(ProtocolProfile::Current);
        found(&founder, &[&relay], vec![member]).await;
        let wraps = inbox.published();
        assert_eq!(wraps.len(), 1, "premise: one Welcome reached the inbox");
        VerifiedEvent::from_pool(wraps[0].clone())
    }

    /// Whether `party`, accepting the Welcome in `wrap`, joins its circle.
    async fn joins(party: &Party, state: &ReceiveState, wrap: &VerifiedEvent) -> bool {
        let mut rx = party
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        let accepted = accept_welcome(&mut rx, &party.host, state, wrap).await;
        let joined = rx.live_group_ids().map_or(0, |groups| groups.len());
        drop(rx);
        matches!(accepted, Ok(WelcomeAcceptance::Ingested(_))) && joined == 1
    }

    /// Rule 5: a replaced package is kept through the 24 h grace from the
    /// acknowledgement of its replacement and deleted at the first pass at
    /// or after its end — the pass is due then, with nothing else owed.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_replaced_package_is_deleted_at_the_first_pass_at_or_after_24_hours() {
        let hands = Hands::new();
        let (party, state, _relay, replaced_at) = a_replaced_package(&hands).await;
        let held = bundles(&party);

        hands.to(replaced_at + DAY - 1);
        foreground_pass(&party, &state).await;
        assert_eq!(
            retained(record(&party).await),
            1,
            "deleted inside its grace"
        );
        assert_eq!(bundles(&party), held);

        hands.wall.set_secs(replaced_at + DAY);
        let wait = party.host.maintenance_wait_ms(&state).await;
        assert_eq!(wait, Some(0), "the deletion is due now");
        foreground_pass(&party, &state).await;
        assert_eq!(retained(record(&party).await), 0, "kept past its grace");
        assert_eq!(bundles(&party), held - 1, "its private material is kept");
    }

    /// A store with an own relay and no slot is owed no wake: no pass makes a
    /// package for it. Given a slot, it is owed one at once, and the pass
    /// publishes.
    #[tokio::test(flavor = "multi_thread")]
    async fn no_maintenance_wake_is_named_without_a_key_package_slot() {
        let hands = Hands::new();
        let (party, state, relay) = (hands.party(), hands.state(), ScriptedRelay::start());
        publishing_to(&party, &[&relay]);
        for _ in 0..2 {
            assert_eq!(party.host.maintenance_wait_ms(&state).await, None);
            foreground_pass(&party, &state).await;
            hands.uptime.advance(OWED_RETRY);
        }
        assert_eq!(relay.offers(), 0);

        provisioned(&party).await;
        assert_eq!(party.host.maintenance_wait_ms(&state).await, Some(0));
        foreground_pass(&party, &state).await;
        assert_eq!(key_packages_on(&relay).len(), 1);
    }

    /// A hold of each plane that may not send.
    #[derive(Clone, Copy, Debug)]
    enum Plane {
        NotPermitted,
        CutByTheLatch,
        Receive,
    }

    /// One hold of `plane`, the pass asked for where a plane would ask.
    async fn a_hold(party: &Party, state: &ReceiveState, plane: Plane) {
        let sends = BackgroundSends {
            permitted: !matches!(plane, Plane::NotPermitted),
            window: None,
            epoch: party.latch.epoch(),
        };
        match plane {
            Plane::NotPermitted => background_pass(party, state, sends).await,
            Plane::CutByTheLatch => {
                party.latch.end();
                background_pass(party, state, sends).await;
            }
            Plane::Receive => drop(
                party
                    .host
                    .receive(DriveMode::FinishOnly)
                    .await
                    .expect("a hold"),
            ),
        }
    }

    /// Rule 5: private material MDK judges expired is deleted at the next
    /// hold of any plane, one that may send nothing included, and no relay
    /// hears of it.
    #[tokio::test(flavor = "multi_thread")]
    async fn expired_key_package_material_is_deleted_at_the_next_hold_of_any_plane() {
        for plane in [Plane::NotPermitted, Plane::CutByTheLatch, Plane::Receive] {
            let hands = Hands::new();
            let (party, state, relay, replaced_at) = a_replaced_package(&hands).await;
            let held = bundles(&party);
            let heard = (relay.offers(), relay.connections());

            hands.to(replaced_at + DAY);
            a_hold(&party, &state, plane).await;
            assert_eq!(retained(record(&party).await), 0, "{plane:?}: kept");
            assert_eq!(bundles(&party), held - 1, "{plane:?}: bundle kept");
            assert_eq!(
                (relay.offers(), relay.connections()),
                heard,
                "{plane:?}: a relay was contacted"
            );
        }
    }

    /// Rule 5: a hold whose clock reads earlier than the acknowledgement that
    /// started a replaced package's grace, however far back, deletes its
    /// private material. The current package is untouched and still opens a
    /// Welcome.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_clock_set_back_before_a_grace_started_deletes_the_replaced_package() {
        for in_1970 in [false, true] {
            let hands = Hands::new();
            let (party, state, relay, replaced_at) = a_replaced_package(&hands).await;
            let packages = key_packages_on(&relay);
            let before = record(&party).await.expect("a record");
            let held = bundles(&party);
            let heard = (relay.offers(), relay.connections());

            hands.to(if in_1970 { 1 } else { replaced_at - 1 });
            a_hold(&party, &state, Plane::Receive).await;
            // Compared, never printed: the record holds private material.
            let mut without_it = before;
            without_it.retained_private_material.clear();
            assert!(record(&party).await == Some(without_it), "kept, or more");
            assert_eq!(bundles(&party), held - 1, "its private material is kept");
            assert_eq!(
                (relay.offers(), relay.connections()),
                heard,
                "a relay was contacted"
            );

            hands.to(replaced_at);
            let (first, current) = (
                invited(&party, &packages[0]).await,
                invited(&party, &packages[1]).await,
            );
            assert!(!joins(&party, &state, &first).await, "its key still opens");
            assert!(joins(&party, &state, &current).await, "the current is gone");
        }
    }

    /// The grace runs while the clock reads its start or later: no hold
    /// touches the record.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_clock_at_or_past_the_start_of_a_grace_keeps_the_replaced_package() {
        let hands = Hands::new();
        let (party, state, _relay, replaced_at) = a_replaced_package(&hands).await;
        let (before, held) = (record(&party).await, bundles(&party));
        for now in [replaced_at, replaced_at + 1] {
            hands.to(now);
            a_hold(&party, &state, Plane::Receive).await;
            // Compared, never printed: the record holds private material.
            assert!(record(&party).await == before, "the grace was ended");
            assert_eq!(bundles(&party), held);
        }
    }

    /// A clock set back touches no package whose grace has not started: a
    /// current one, a replacement no relay took, and a package kept until a
    /// replacement is acknowledged.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_clock_set_back_deletes_no_package_whose_grace_has_not_started() {
        let hands = Hands::new();
        let (party, state, relay) = (hands.party(), hands.state(), ScriptedRelay::start());
        publishing_to(&party, &[&relay]);
        provisioned(&party).await;
        foreground_pass(&party, &state).await;
        relay.on_publish(|_| Verdict::Refuse("blocked: no".to_owned()));
        let refresh = record(&party)
            .await
            .and_then(|record| record.refresh_at)
            .expect("a refresh time");
        hands.to(refresh.0);
        foreground_pass(&party, &state).await;
        let before = record(&party).await.expect("a record");
        assert!(before.pending_replacement.is_some(), "premise: refused");
        assert!(before.retained_private_material.is_empty());
        let held = bundles(&party);
        hands.to(refresh.0 - 1);
        a_hold(&party, &state, Plane::Receive).await;
        // Compared, never printed: the record holds private material.
        assert!(
            record(&party).await == Some(before),
            "a package was touched"
        );
        assert_eq!(bundles(&party), held);

        let (party, state, _relay, replaced_at) = a_replaced_package(&hands).await;
        // Planted as MDK keeps a replacement superseded before any relay
        // acknowledged one.
        as_a_release_kept_it(&party, replaced_at);
        let (before, held) = (record(&party).await, bundles(&party));
        hands.to(replaced_at - 1);
        a_hold(&party, &state, Plane::Receive).await;
        assert!(record(&party).await == before, "its grace had not started");
        assert_eq!(bundles(&party), held);
    }

    /// Makes every write of the `KeyPackage` record fail, or lets them land
    /// again, on a connection of its own.
    fn record_unwritable(party: &Party, armed: bool) {
        tampering(party)
            .execute_batch(if armed {
                "CREATE TRIGGER haven_kp_record_fault
                 BEFORE UPDATE ON cgka_key_package_lifecycle
                 BEGIN SELECT RAISE(ABORT, 'injected'); END;"
            } else {
                "DROP TRIGGER haven_kp_record_fault;"
            })
            .expect("set");
    }

    /// A hold whose write of the record fails is a hold all the same, and
    /// the next one deletes.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_deletion_the_store_refuses_is_made_by_the_next_hold() {
        let hands = Hands::new();
        let (party, state, _relay, replaced_at) = a_replaced_package(&hands).await;
        let (before, held) = (record(&party).await, bundles(&party));
        hands.to(replaced_at - 1);
        record_unwritable(&party, true);
        a_hold(&party, &state, Plane::Receive).await;
        // Compared, never printed: the record holds private material.
        assert!(record(&party).await == before, "premise: the write failed");
        assert_eq!(bundles(&party), held);

        record_unwritable(&party, false);
        a_hold(&party, &state, Plane::Receive).await;
        assert_eq!(retained(record(&party).await), 0, "not tried again");
        assert_eq!(bundles(&party), held - 1);
    }

    /// Rule 5: the current package's private material is deleted at its
    /// `not_after`, by a hold that sends nothing, and a Welcome made for it
    /// opens nothing from then on. A replacement no relay took is kept, its
    /// own life being longer, and what is published next goes into the same
    /// slot.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_current_package_is_deleted_at_its_not_after_and_the_slot_stays() {
        for replacement_refused in [false, true] {
            let hands = Hands::new();
            let (party, state, relay) = (hands.party(), hands.state(), ScriptedRelay::start());
            publishing_to(&party, &[&relay]);
            provisioned(&party).await;
            foreground_pass(&party, &state).await;
            let first = key_packages_on(&relay).pop().expect("published");
            let mut published = record(&party).await.expect("a record");
            // MDK dates a package by the system's clock, which no test moves:
            // this one's end is put a day before that of any made after it.
            let end = published.current_not_after.expect("an end").0 - DAY;
            published.current_not_after = Some(Timestamp(end));
            party
                .host
                .store()
                .put_key_package_lifecycle(DEFAULT_CIPHERSUITE_ID, &published)
                .expect("planted");
            relay.on_publish(|_| Verdict::Refuse("blocked: no".to_owned()));
            if replacement_refused {
                hands.to(published.refresh_at.expect("a refresh time").0);
                foreground_pass(&party, &state).await;
            }
            let wrap = invited(&party, &first).await;
            let held = bundles(&party);
            let heard = (relay.offers(), relay.connections());

            hands.to(end - 1);
            a_hold(&party, &state, Plane::Receive).await;
            // Compared, never printed: the record holds private material.
            let kept = record(&party).await.expect("a record");
            let current = published.current_key_package_ref;
            assert!(kept.current_key_package_ref == current, "gone early");
            assert_eq!(kept.pending_replacement.is_some(), replacement_refused);
            assert_eq!(bundles(&party), held, "deleted before its end");

            hands.to(end);
            a_hold(&party, &state, Plane::Receive).await;
            let ended = record(&party).await.expect("a record");
            assert!(ended.current_key_package.is_none(), "kept past its end");
            assert!(ended.current_key_package_ref.is_none());
            assert_eq!(bundles(&party), held - 1, "its private material is kept");
            assert_eq!(ended.pending_replacement.is_some(), replacement_refused);
            assert_eq!(
                (relay.offers(), relay.connections()),
                heard,
                "a relay was contacted"
            );

            hands.to(end);
            a_hold(&party, &state, Plane::Receive).await;
            assert!(record(&party).await == Some(ended), "deleted twice");
            assert!(!joins(&party, &state, &wrap).await, "its key still opens");

            relay.on_publish(|_| Verdict::Keep);
            hands.to(end + 1);
            foreground_pass(&party, &state).await;
            let packages = key_packages_on(&relay);
            assert_eq!(packages.len(), 2, "no fresh package was published");
            assert!(packages[1].content != first.content, "the same package");
            assert!(slot_of(&first).is_some());
            assert!(slot_of(&packages[1]) == slot_of(&first), "another slot");
        }
    }

    /// A hold finds nothing expired and does not sweep: MDK's sweep, had it
    /// run, would have moved the consumption marker planted here onto the
    /// retained package it names.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_hold_with_nothing_expired_does_not_sweep() {
        let hands = Hands::new();
        let (party, state, _relay, replaced_at) = a_replaced_package(&hands).await;
        let store = party.host.store();
        let suite = DEFAULT_CIPHERSUITE_ID;
        let mut planted = store
            .key_package_lifecycle(suite)
            .expect("read")
            .expect("a record");
        planted.last_consumed_key_package_ref =
            Some(planted.retained_private_material[0].key_package_ref.clone());
        planted.last_consumed_at = Some(Timestamp(replaced_at));
        store
            .put_key_package_lifecycle(suite, &planted)
            .expect("planted");

        hands.to(replaced_at + DAY - 1);
        a_hold(&party, &state, Plane::Receive).await;
        // Compared, never printed: the record holds private material.
        assert!(record(&party).await == Some(planted), "the hold swept");

        hands.to(replaced_at + DAY);
        a_hold(&party, &state, Plane::Receive).await;
        let swept = record(&party).await.expect("a record");
        assert!(swept.retained_private_material.is_empty());
        assert!(
            swept.last_consumed_key_package_ref.is_none(),
            "premise: a sweep moves the marker"
        );
    }

    /// A connection of its own to `party`'s database, while its session stays
    /// open.
    fn tampering(party: &Party) -> rusqlite::Connection {
        crate::sqlcipher_init::ensure().expect("SQLite");
        let key = super::super::storage::StorageConfig::test_sqlcipher_key().expect("the key");
        let conn = rusqlite::Connection::open(party.db_path()).expect("opened");
        conn.pragma_update(None, "cipher_compatibility", 4_i64)
            .expect("compatible");
        conn.pragma_update(None, "key", key.as_secret_str())
            .expect("keyed");
        conn
    }

    /// The `KeyPackage` record overwritten with bytes no reader decodes.
    fn record_unreadable(party: &Party) {
        let changed = tampering(party)
            .execute("UPDATE cgka_key_package_lifecycle SET record = x'00'", [])
            .expect("overwritten");
        assert_eq!(changed, 1, "premise: one record");
    }

    /// Whether a foreground hold ran a pass over the unreadable record: one
    /// that runs fails, and a hold that runs none answers `Ok`.
    async fn pass_ran(party: &Party, state: &ReceiveState) -> bool {
        let mut drive = party.host.drive().await.expect("a hold");
        drive.run_maintenance(state).await.is_err()
    }

    /// A store that cannot say what is due is owed work with no stored time:
    /// a pass is tried at MDK's spacing, never at every hold.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_store_that_cannot_say_what_is_due_is_tried_at_the_spacing() {
        let hands = Hands::new();
        let (party, state, relay) = (hands.party(), hands.state(), ScriptedRelay::start());
        publishing_to(&party, &[&relay]);
        provisioned(&party).await;
        record_unreadable(&party);

        assert!(pass_ran(&party, &state).await, "no pass at the first hold");
        let spacing = u64::try_from(OWED_RETRY.as_millis()).expect("short");
        assert_eq!(party.host.maintenance_wait_ms(&state).await, Some(spacing));
        hands.uptime.advance(Duration::from_secs(14));
        assert!(!pass_ran(&party, &state).await, "a pass within the spacing");
        assert_eq!(party.host.maintenance_wait_ms(&state).await, Some(1_000));
        hands.uptime.advance(Duration::from_secs(1));
        assert!(
            pass_ran(&party, &state).await,
            "no pass once the spacing passed"
        );
        assert_eq!((relay.offers(), relay.connections()), (0, 0));
    }

    /// The wait is MDK's worker's plan: owed work, and a stored time the last
    /// run saw, wait for the spacing since that run; a stored time stored
    /// since is due when it comes, or at once if it has passed.
    #[test]
    fn the_wait_is_spaced_from_the_last_run_as_mdks_worker_spaces_it() {
        let due = |at: Option<u64>, owed: bool| MaintenanceDue {
            at: at.map(Timestamp),
            retry_while_owed: owed,
        };
        let secs = Duration::from_secs;
        let (now, up) = (Timestamp(1_000), secs(100));
        assert_eq!(wait_for(due(None, false), now, None, up), None);
        assert_eq!(wait_for(due(None, true), now, None, up), Some(secs(0)));
        assert_eq!(
            wait_for(due(Some(990), false), now, None, up),
            Some(secs(0))
        );
        assert_eq!(
            wait_for(due(Some(1_030), false), now, None, up),
            Some(secs(30))
        );
        assert_eq!(
            wait_for(due(Some(u64::MAX), true), now, None, up),
            Some(secs(0)),
            "a held circle's hold has no instant"
        );
        assert_eq!(wait_for(due(Some(u64::MAX), false), now, None, up), None);

        let last = Some(Run {
            uptime: secs(95),
            wall: Timestamp(995),
        });
        assert_eq!(wait_for(due(None, true), now, last, up), Some(secs(10)));
        assert_eq!(
            wait_for(due(Some(995), false), now, last, up),
            Some(secs(10)),
            "a time the last run saw is spaced"
        );
        assert_eq!(
            wait_for(due(Some(996), false), now, last, up),
            Some(secs(0)),
            "a time stored since is due"
        );
        assert_eq!(
            wait_for(due(Some(1_004), true), now, last, up),
            Some(secs(4))
        );
        assert_eq!(
            wait_for(due(Some(990), true), now, last, secs(110)),
            Some(secs(0))
        );
    }

    /// The record a released build kept, as this one reads it: no
    /// `awaiting_confirmed_replacement` on a retained package, which MDK
    /// reads as set while it is unconsumed; a consumed one marked by
    /// `replaced_at` 0.
    fn as_a_release_kept_it(party: &Party, replaced_at: u64) {
        let store = party.host.store();
        let mut record = store
            .key_package_lifecycle(DEFAULT_CIPHERSUITE_ID)
            .expect("read")
            .expect("a record");
        for kept in &mut record.retained_private_material {
            kept.awaiting_confirmed_replacement = true;
            kept.consumed = false;
            kept.replaced_at = Timestamp(replaced_at);
        }
        store
            .put_key_package_lifecycle(DEFAULT_CIPHERSUITE_ID, &record)
            .expect("planted");
    }

    /// The upgrade keeps Rule 5 for a package a released build retained: its
    /// 24 h grace still runs from its own replacement, not from the first
    /// replacement after the upgrade.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_package_a_release_retained_is_deleted_24_hours_after_its_replacement() {
        // Replaced before the system's clock reads now, as the upgrade reads it.
        let hands = Hands::at(SystemWallClock.now().0 - 8 * DAY);
        let (party, _, _relay, replaced_at) = a_replaced_package(&hands).await;
        as_a_release_kept_it(&party, replaced_at);
        let party = party
            .closed()
            .opened_beside(hands.clocks(), Beside::default());
        let state = hands.state();
        let held = bundles(&party);

        hands.to(replaced_at + DAY - 1);
        foreground_pass(&party, &state).await;
        assert_eq!(
            retained(record(&party).await),
            1,
            "deleted inside its grace"
        );
        assert_eq!(bundles(&party), held);

        hands.to(replaced_at + DAY);
        foreground_pass(&party, &state).await;
        assert_eq!(
            retained(record(&party).await),
            0,
            "kept until its not_after"
        );
        assert_eq!(bundles(&party), held - 1);
    }

    /// A package a released build retained after a Welcome consumed it is
    /// deleted at the first pass after the upgrade.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_consumed_package_a_release_retained_is_deleted_at_the_first_pass() {
        let hands = Hands::new();
        let (party, _, _relay, replaced_at) = a_replaced_package(&hands).await;
        as_a_release_kept_it(&party, 0);
        let party = party
            .closed()
            .opened_beside(hands.clocks(), Beside::default());
        let state = hands.state();
        let held = bundles(&party);

        hands.to(replaced_at + 1);
        foreground_pass(&party, &state).await;
        assert_eq!(
            retained(record(&party).await),
            0,
            "kept past the first pass"
        );
        assert_eq!(bundles(&party), held - 1);
    }

    /// A package a released build retained, replaced later than the clock
    /// reads at the upgrade, is deleted at the first hold after it: no grace
    /// can be counted from an instant still to come.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_package_a_release_retained_replaced_after_now_is_deleted_at_the_first_hold() {
        let hands = Hands::new();
        let (party, _, relay, replaced_at) = a_replaced_package(&hands).await;
        assert!(
            replaced_at > SystemWallClock.now().0,
            "premise: replaced after the system's clock"
        );
        as_a_release_kept_it(&party, replaced_at);
        let party = party
            .closed()
            .opened_beside(hands.clocks(), Beside::default());
        let held = bundles(&party);
        let offers = relay.offers();

        hands.to(replaced_at + 1);
        drop(
            party
                .host
                .receive(DriveMode::FinishOnly)
                .await
                .expect("a hold"),
        );
        assert_eq!(retained(record(&party).await), 0, "kept into its grace");
        assert_eq!(bundles(&party), held - 1);
        assert_eq!(relay.offers(), offers);
    }

    /// A slot of 32 hex characters, half the width a slot has.
    fn a_short_slot() -> String {
        "ab".repeat(16)
    }

    /// A party whose store keeps [`a_short_slot`], and its `KeyPackage` as
    /// `relay` took it in that slot.
    async fn published_into_a_short_slot(hands: &Hands, relay: &ScriptedRelay) -> (Party, Event) {
        let party = hands.party();
        party
            .host
            .store()
            .put_key_package_lifecycle(
                DEFAULT_CIPHERSUITE_ID,
                &KeyPackageLifecycleState::slot_only(a_short_slot()),
            )
            .expect("planted");
        publishing_to(&party, &[relay]);
        foreground_pass(&party, &hands.state()).await;
        let first = key_packages_on(relay).pop().expect("published");
        assert_eq!(
            slot_of(&first),
            Some(a_short_slot()),
            "premise: published into the short slot"
        );
        (party, first)
    }

    async fn slot(party: &Party) -> Option<String> {
        party.host.key_package_state().await.expect("a state").slot
    }

    /// The upgrade gives up a slot that is not 64 lowercase hex characters:
    /// the next own-relay read provisions a conformant one, the next
    /// replacement is published into it, and the package published into the
    /// slot given up still opens a Welcome made for it through its 24 h
    /// grace. Nothing published into that slot is retracted, and a later
    /// open changes nothing.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_slot_of_another_width_is_given_up_at_the_upgrade_for_a_conformant_one() {
        let hands = Hands::new();
        let relay = ScriptedRelay::start();
        let (party, first) = published_into_a_short_slot(&hands, &relay).await;
        let wrap = invited(&party, &first).await;

        let beside = Beside::default();
        let party = party.closed().opened_beside(hands.clocks(), beside.clone());
        let state = hands.state();
        publishing_to(&party, &[&relay]);
        assert_eq!(slot(&party).await, None, "the short slot is kept");
        assert_eq!(
            record(&party)
                .await
                .and_then(|record| record.authored_event_id),
            Some(MessageId::new(first.id.to_bytes().to_vec())),
            "the package is no longer the current one"
        );
        hands.to(hands.wall.now_secs() + 1);
        foreground_pass(&party, &state).await;
        assert_eq!(key_packages_on(&relay).len(), 1, "published with no slot");

        provisioned(&party).await;
        let conformant = slot(&party).await.expect("a slot");
        assert!(key_packages::is_conformant_slot_id(&conformant));
        let refresh = record(&party)
            .await
            .and_then(|record| record.refresh_at)
            .expect("a refresh time");
        hands.to(refresh.0);
        foreground_pass(&party, &state).await;
        let published = key_packages_on(&relay);
        assert_eq!(published.len(), 2, "no replacement was published");
        assert_eq!(slot_of(&published[1]), Some(conformant.clone()));

        hands.to(refresh.0 + DAY - 1);
        assert!(
            joins(&party, &state, &wrap).await,
            "a Welcome for the package of the slot given up is refused in its grace"
        );
        assert!(
            relay
                .published()
                .iter()
                .all(|event| event.kind != Kind::EventDeletion),
            "a retraction was sent"
        );

        let kept = record(&party).await;
        let party = party.closed().opened_beside(hands.clocks(), beside);
        assert_eq!(slot(&party).await, Some(conformant));
        assert_eq!(
            record(&party).await,
            kept,
            "a later open rewrote the record"
        );
    }

    /// A store as a released build kept it — no relay recorded as having
    /// taken the current package — publishes into the conformant slot at the
    /// first pass after one is provisioned, with no wait for the refresh,
    /// whether or not a pass ran while it had no slot.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_released_builds_store_publishes_into_the_conformant_slot_at_the_first_pass() {
        for pass_with_no_slot in [true, false] {
            let hands = Hands::new();
            let relay = ScriptedRelay::start();
            let (party, first) = published_into_a_short_slot(&hands, &relay).await;
            let store = party.host.store();
            let mut kept = store
                .key_package_lifecycle(DEFAULT_CIPHERSUITE_ID)
                .expect("read")
                .expect("a record");
            for target in &mut kept.publication_targets {
                target.state = TransportFanoutAttemptState::Unattempted;
                target.attempt_count = 0;
                target.last_attempt_at = None;
            }
            store
                .put_key_package_lifecycle(DEFAULT_CIPHERSUITE_ID, &kept)
                .expect("planted");

            let party = party
                .closed()
                .opened_beside(hands.clocks(), Beside::default());
            let state = hands.state();
            publishing_to(&party, &[&relay]);
            assert_eq!(slot(&party).await, None);
            if pass_with_no_slot {
                let offers = relay.offers();
                hands.to(hands.wall.now_secs() + 1);
                foreground_pass(&party, &state).await;
                assert_eq!(relay.offers(), offers, "an event was sent with no slot");
            }

            provisioned(&party).await;
            let conformant = slot(&party).await.expect("a slot");
            hands.to(hands.wall.now_secs() + 1);
            foreground_pass(&party, &state).await;
            let published = key_packages_on(&relay);
            assert_eq!(published.len(), 2, "the replacement waited");
            assert_eq!(slot_of(&published[1]), Some(conformant));
            assert!(published[1].created_at > first.created_at);
            assert!(
                joins(&party, &state, &invited(&party, &first).await).await,
                "the package of the slot given up no longer opens a Welcome"
            );
        }
    }

    /// A replacement signed into the slot given up, which no relay was sent,
    /// is never sent: the one published is signed into the conformant slot.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_replacement_signed_into_the_slot_given_up_is_never_sent() {
        let hands = Hands::new();
        let relay = ScriptedRelay::start();
        let (party, _) = published_into_a_short_slot(&hands, &relay).await;
        let mut drive = party.host.drive().await.expect("a hold");
        let unsent = drive.publish_fresh_key_package().await;
        drop(drive);
        assert!(unsent.is_err(), "premise: no pass, so no relay is sent it");
        let staged = record(&party)
            .await
            .and_then(|record| record.pending_replacement)
            .and_then(|pending| pending.signed_event)
            .expect("premise: signed")
            .id;

        let party = party
            .closed()
            .opened_beside(hands.clocks(), Beside::default());
        let state = hands.state();
        publishing_to(&party, &[&relay]);
        provisioned(&party).await;
        let conformant = slot(&party).await;
        // MDK tries a replacement no relay took again 30 s later.
        hands.to(hands.wall.now_secs() + 30);
        foreground_pass(&party, &state).await;
        let published = key_packages_on(&relay);
        assert_eq!(published.len(), 2, "no replacement was published");
        assert_eq!(slot_of(&published[1]), conformant);
        assert_ne!(published[1].id.as_bytes(), staged.as_slice());
    }

    /// A conformant slot stays through the upgrade, and the next replacement
    /// goes into it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_conformant_slot_is_kept_at_the_upgrade() {
        let hands = Hands::new();
        let (party, state, relay) = (hands.party(), hands.state(), ScriptedRelay::start());
        publishing_to(&party, &[&relay]);
        provisioned(&party).await;
        foreground_pass(&party, &state).await;
        let kept = slot(&party).await;
        assert!(kept.is_some(), "premise: a slot");

        let party = party
            .closed()
            .opened_beside(hands.clocks(), Beside::default());
        publishing_to(&party, &[&relay]);
        assert_eq!(slot(&party).await, kept);
        let refresh = record(&party)
            .await
            .and_then(|record| record.refresh_at)
            .expect("a refresh time");
        hands.to(refresh.0);
        foreground_pass(&party, &hands.state()).await;
        let published = key_packages_on(&relay);
        assert_eq!(published.len(), 2);
        assert_eq!(slot_of(&published[1]), kept);
    }

    /// The slot is judged at the upgrade only: a store already upgraded keeps
    /// the slot it has at a later open.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_store_already_upgraded_keeps_its_slot_at_a_later_open() {
        let hands = Hands::new();
        let relay = ScriptedRelay::start();
        let (party, _) = published_into_a_short_slot(&hands, &relay).await;
        let upgraded = Beside {
            marker: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            ..Beside::default()
        };
        let party = party.closed().opened_beside(hands.clocks(), upgraded);
        assert_eq!(slot(&party).await, Some(a_short_slot()));
    }

    /// A store already upgraded is not rewritten again: a package MDK keeps
    /// waiting for its replacement stays waiting.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_upgraded_store_is_not_rewritten_at_a_later_open() {
        let hands = Hands::new();
        let (party, _, _relay, replaced_at) = a_replaced_package(&hands).await;
        as_a_release_kept_it(&party, replaced_at);
        let upgraded = Beside {
            marker: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            ..Beside::default()
        };
        let party = party.closed().opened_beside(hands.clocks(), upgraded);
        let kept = record(&party)
            .await
            .expect("a record")
            .retained_private_material;
        assert!(kept.iter().all(|kept| kept.awaiting_confirmed_replacement));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_background_hold_not_permitted_publishes_no_key_package() {
        let hands = Hands::new();
        let (party, state, relay) = (hands.party(), hands.state(), ScriptedRelay::start());
        publishing_to(&party, &[&relay]);
        provisioned(&party).await;
        let refused = BackgroundSends {
            permitted: false,
            window: None,
            epoch: party.latch.epoch(),
        };
        background_pass(&party, &state, refused).await;
        assert_eq!((relay.offers(), relay.connections()), (0, 0));
        assert!(record(&party)
            .await
            .and_then(|record| record.authored_event_id)
            .is_none());
        // What it could not do waits as after a pass: no timer armed from the
        // wait fires again at once.
        let spaced = Some(u64::try_from(OWED_RETRY.as_millis()).expect("short"));
        assert_eq!(party.host.maintenance_wait_ms(&state).await, spaced);

        // Cut by the latch: what was permitted when read is no longer.
        let read = BackgroundSends {
            permitted: true,
            window: None,
            epoch: party.latch.epoch(),
        };
        party.latch.end();
        hands.uptime.advance(OWED_RETRY);
        background_pass(&party, &state, read).await;
        assert_eq!((relay.offers(), relay.connections()), (0, 0));
        assert_eq!(party.host.maintenance_wait_ms(&state).await, spaced);

        hands.uptime.advance(OWED_RETRY);
        assert_eq!(party.host.maintenance_wait_ms(&state).await, Some(0));
        let permitted = BackgroundSends {
            permitted: true,
            window: None,
            epoch: party.latch.epoch(),
        };
        background_pass(&party, &state, permitted).await;
        assert_eq!(
            key_packages_on(&relay).len(),
            1,
            "a permitted pass publishes"
        );
    }

    /// A store with no slot — a reset install — publishes nothing from any
    /// pass until the foreground read of its own relays provisions one.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_background_full_pass_on_a_reset_pending_store_publishes_no_key_package() {
        let hands = Hands::new();
        let (party, state, relay) = (hands.party(), hands.state(), ScriptedRelay::start());
        publishing_to(&party, &[&relay]);
        let permitted = BackgroundSends {
            permitted: true,
            window: None,
            epoch: party.latch.epoch(),
        };
        background_pass(&party, &state, permitted).await;
        hands.to(hands.wall.now_secs() + 60);
        foreground_pass(&party, &state).await;
        assert_eq!((relay.offers(), relay.connections()), (0, 0));
        assert!(record(&party).await.is_none(), "a slot was provisioned");

        // A read no relay answered provisions nothing.
        let mut drive = party.host.drive().await.expect("a hold");
        assert!(drive.note_own_slot_read(&SlotRead::default()).await.is_ok());
        drop(drive);
        assert!(record(&party).await.is_none());
        assert_eq!(
            party.host.take_key_package_replaced(),
            None,
            "nothing was replaced"
        );

        provisioned(&party).await;
        hands.to(hands.wall.now_secs() + 60);
        foreground_pass(&party, &state).await;
        assert_eq!(key_packages_on(&relay).len(), 1);
        assert_eq!(
            party.host.take_key_package_replaced(),
            Some(Replacement::Unconsumed),
            "the first is a change"
        );
        assert_eq!(party.host.take_key_package_replaced(), None, "told once");
    }

    /// The obligations of `group` MDK keeps for the join.
    fn post_join(party: &Party, group: &GroupId) -> Vec<MaintenancePhase> {
        party
            .host
            .store()
            .list_maintenance_obligations_for_group(group)
            .expect("listed")
            .into_iter()
            .filter(|obligation| obligation.trigger == MaintenanceTrigger::PostJoin)
            .map(|obligation| obligation.phase)
            .collect()
    }

    fn commits_on(relay: &ScriptedRelay) -> usize {
        relay
            .published()
            .iter()
            .filter(|event| event.kind.as_u16() == 445)
            .count()
    }

    /// A joiner's post-join self-update is made only after its circle is
    /// caught up in this session, and then by the passes alone.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_joiners_self_update_waits_for_catch_up_and_is_then_made() {
        let hands = Hands::new();
        let alice = Party::open();
        let (bob, relay, group) = a_circle_bob_joined(&alice, hands.clocks()).await;
        let state = hands.state();
        assert_eq!(
            post_join(&bob, &group),
            [MaintenancePhase::CatchUp],
            "premise"
        );
        let sent = commits_on(&relay);

        for _ in 0..4 {
            hands.to(hands.wall.now_secs() + 600);
            hands.uptime.advance(std::time::Duration::from_mins(10));
            foreground_pass(&bob, &state).await;
        }
        assert_eq!(post_join(&bob, &group), [MaintenancePhase::CatchUp]);
        assert_eq!(commits_on(&relay), sent, "a self-update before catch-up");

        bob.host.mark_caught_up(&group);
        assert!(bob.host.is_caught_up(&group));
        foreground_pass(&bob, &state).await;
        assert_eq!(post_join(&bob, &group), [MaintenancePhase::Grace]);
        for _ in 0..6 {
            if commits_on(&relay) > sent {
                break;
            }
            hands.to(hands.wall.now_secs() + 600);
            hands.uptime.advance(std::time::Duration::from_mins(10));
            foreground_pass(&bob, &state).await;
        }
        assert_eq!(commits_on(&relay), sent + 1, "the joiner's self-update");
    }

    /// A self-update the user asked for is not authored for a circle this
    /// session has not caught up with: its epoch may be behind the relays'.
    #[tokio::test(flavor = "multi_thread")]
    async fn no_self_update_is_authored_for_a_circle_not_caught_up() {
        let hands = Hands::new();
        let alice = hands.party();
        let (_bob, relay, group) = a_circle_bob_joined(&alice, Clocks::default()).await;
        let state = hands.state();
        let mut rx = alice.host.drive().await.expect("a hold");
        let asked = rx.local(Some(&group), |rt| rt.schedule_manual_self_update(&group));
        drop(rx);
        assert!(asked.is_ok(), "premise: the self-update is owed");
        let sent = commits_on(&relay);

        for _ in 0..4 {
            hands.to(hands.wall.now_secs() + 600);
            hands.uptime.advance(std::time::Duration::from_mins(10));
            foreground_pass(&alice, &state).await;
        }
        assert_eq!(commits_on(&relay), sent, "a self-update before catch-up");

        alice.host.mark_caught_up(&group);
        for _ in 0..4 {
            if commits_on(&relay) > sent {
                break;
            }
            hands.to(hands.wall.now_secs() + 600);
            hands.uptime.advance(std::time::Duration::from_mins(10));
            foreground_pass(&alice, &state).await;
        }
        assert_eq!(commits_on(&relay), sent + 1, "the self-update");
    }

    /// A pause forgets what was caught up: the next pass holds the circle
    /// again until it is caught up anew.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_forgotten_catch_up_holds_the_circle_again() {
        let hands = Hands::new();
        let alice = Party::open();
        let (bob, _relay, group) = a_circle_bob_joined(&alice, hands.clocks()).await;
        let state = hands.state();
        bob.host.mark_caught_up(&group);
        bob.host.forget_caught_up(None);
        assert!(!bob.host.is_caught_up(&group));
        foreground_pass(&bob, &state).await;
        assert_eq!(post_join(&bob, &group), [MaintenancePhase::CatchUp]);

        bob.host.mark_caught_up(&group);
        bob.host.forget_caught_up(Some(&group));
        foreground_pass(&bob, &state).await;
        assert_eq!(post_join(&bob, &group), [MaintenancePhase::CatchUp]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_circle_forgotten_on_this_device_is_gone_with_its_marks() {
        let alice = Party::open();
        let (bob, _relay, group) = a_circle_bob_joined(&alice, Clocks::default()).await;
        let state = ReceiveState::new(
            Arc::new(SystemWallClock),
            Arc::new(marmot_session::SystemMonotonicClock::default()),
        );
        bob.host.mark_caught_up(&group);
        let mut rx = bob.host.drive().await.expect("a hold");
        assert!(matches!(rx.forget_group_local(&state, &group), Ok(true)));
        assert!(rx
            .live_group_ids()
            .is_ok_and(|groups| !groups.contains(&group)));
        drop(rx);
        assert!(!bob.host.is_caught_up(&group));
    }

    /// A circle `party` founded on a relay of its own, routed by `rank` and
    /// caught up in this session.
    async fn a_circle(party: &Party, rank: u8) -> (GroupId, ScriptedRelay) {
        let relay = ScriptedRelay::start();
        let group = found_at(party, [rank; 32], &[&relay], vec![]).await;
        party.host.mark_caught_up(&group);
        (group, relay)
    }

    /// `group` owes a self-update `trigger` asked for, past its quiet window
    /// and its jitter, which ended at `since`: of two asked for alike, MDK's
    /// pass reaches the earlier first.
    async fn owes(party: &Party, group: &GroupId, trigger: MaintenanceTrigger, since: u64) {
        let mut drive = party.host.drive().await.expect("a hold");
        let asked = drive.local(Some(group), |rt| rt.schedule_manual_self_update(group));
        drop(drive);
        assert!(asked.is_ok(), "premise: the self-update is owed");
        let store = party.host.store();
        let owed = store
            .list_maintenance_obligations_for_group(group)
            .expect("listed");
        let open: Vec<_> = owed
            .into_iter()
            .filter(|obligation| obligation.phase != MaintenancePhase::Complete)
            .collect();
        assert_eq!(open.len(), 1, "premise: one obligation");
        for mut obligation in open {
            obligation.trigger = trigger;
            obligation.phase = MaintenancePhase::Jitter;
            obligation.not_before = Some(Timestamp(since));
            store
                .put_maintenance_obligation(&obligation)
                .expect("planted");
        }
    }

    /// `n` circles of `party`, each owing a self-update that is due: the
    /// circles in the order MDK's pass reaches them.
    async fn circles_owing_a_self_update(party: &Party, n: u8) -> Vec<(GroupId, ScriptedRelay)> {
        let mut circles = Vec::new();
        for rank in 0..n {
            let (group, relay) = a_circle(party, rank).await;
            owes(party, &group, MaintenanceTrigger::Periodic, u64::from(rank)).await;
            circles.push((group, relay));
        }
        circles
    }

    /// How many self-updates each circle's relay was sent.
    fn made(circles: &[(GroupId, ScriptedRelay)]) -> Vec<usize> {
        circles.iter().map(|(_, relay)| commits_on(relay)).collect()
    }

    /// Every gap `party` draws from here on lasts `ms`.
    fn drawing_a_gap_of(party: &Party, ms: u64) {
        locked(&party.host.marks().spacing).draw = Some(ms - SELF_UPDATE_GAP_MIN_MS);
    }

    /// The pass a resume makes: no spacing of its own gates it.
    async fn resume_pass(party: &Party, state: &ReceiveState) -> bool {
        let mut drive = party.host.drive().await.expect("a hold");
        let permit = party.host.gate().open_for_pass();
        let ran = drive.run_due_maintenance(state).await;
        drop((permit, drive));
        ran.is_ok()
    }

    async fn wait_ms(party: &Party, state: &ReceiveState) -> Option<u64> {
        party.host.maintenance_wait_ms(state).await
    }

    /// The wait the runtime's own schedule gives, with nothing held and no
    /// gap counted.
    async fn runtimes_own_wait_ms(party: &Party) -> Option<u64> {
        let drive = party.host.drive().await.expect("a hold");
        let due = due_or_owed(drive.maintenance_due(&[]));
        let now = drive.wall_clock_now();
        drop(drive);
        let last = *locked(&party.host.marks().last_run);
        wait_for(due, now, last, party.host.uptime())
            .map(|wait| u64::try_from(wait.as_millis()).expect("short"))
    }

    /// Two circles of one device both owe a self-update that is due: a pass
    /// starts one, so their commits never leave in the same pass.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_pass_starts_one_circles_self_update_when_several_are_due() {
        let hands = Hands::new();
        let (party, state) = (hands.party(), hands.state());
        let circles = circles_owing_a_self_update(&party, 2).await;
        assert_eq!(made(&circles), [0, 0], "premise: none made yet");

        foreground_pass(&party, &state).await;
        assert_eq!(made(&circles), [1, 0], "one pass, one circle");
    }

    /// The resume's pass starts one too, and the foreground pass after it
    /// waits for the gap that one began.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_resumes_pass_starts_one_and_begins_the_gap() {
        let hands = Hands::new();
        let (party, state) = (hands.party(), hands.state());
        let circles = circles_owing_a_self_update(&party, 2).await;
        drawing_a_gap_of(&party, 9_000);

        assert!(resume_pass(&party, &state).await);
        assert_eq!(made(&circles), [1, 0], "one pass, one circle");
        assert_eq!(wait_ms(&party, &state).await, Some(9_000));
        foreground_pass(&party, &state).await;
        assert!(resume_pass(&party, &state).await);
        assert_eq!(made(&circles), [1, 0], "made inside the gap");
    }

    /// The resume's pass is a run, noted at the time it began: a time still
    /// to come is waited for as it stands, and one the pass saw come due and
    /// left, here by failing, is tried at MDK's spacing after it, by the wait
    /// and by another hold's pass alike, never at once.
    #[tokio::test(flavor = "multi_thread")]
    async fn what_a_resumes_pass_saw_due_and_left_is_tried_at_the_spacing() {
        use crate::nostr::mls::storage::{set_table_read_fault_for_test, StorageConfig};

        let hands = Hands::new();
        let (party, state) = (hands.party(), hands.state());
        let (coming, _relay) = a_circle(&party, 0).await;
        let jitter_ends = hands.wall.now_secs() + 5;
        owes(&party, &coming, MaintenanceTrigger::Periodic, jitter_ends).await;
        assert!(resume_pass(&party, &state).await);
        assert_eq!(wait_ms(&party, &state).await, Some(5_000));

        let (due, relay) = a_circle(&party, 1).await;
        owes(&party, &due, MaintenanceTrigger::Periodic, 5).await;
        let key = StorageConfig::test_sqlcipher_key().expect("the test key");
        let fault = |on: bool| {
            set_table_read_fault_for_test(&party.db_path(), &key, "cgka_outbound_fanout", on)
                .expect("the fault is set or cleared");
        };
        fault(true);
        let failed = !resume_pass(&party, &state).await;
        fault(false);
        assert!(failed, "premise: the pass failed");
        let spacing = u64::try_from(OWED_RETRY.as_millis()).expect("short");
        assert_eq!(wait_ms(&party, &state).await, Some(spacing));
        foreground_pass(&party, &state).await;
        assert_eq!(commits_on(&relay), 0, "a pass at once");
    }

    /// The spacing after the resume's pass counts from when the pass began,
    /// as after any other: one that took five seconds is followed by the
    /// rest.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_spacing_after_a_resumes_pass_counts_from_its_start() {
        let hands = Hands::new();
        let (party, state) = (hands.party(), hands.state());
        let (group, relay) = a_circle(&party, 0).await;
        owes(&party, &group, MaintenanceTrigger::Periodic, 0).await;
        let uptime = hands.uptime.clone();
        relay.on_publish(move |_| {
            uptime.advance(Duration::from_secs(5));
            Verdict::HangUp
        });

        assert!(resume_pass(&party, &state).await);
        assert_eq!(relay.offers(), 1, "premise: the pass sent the self-update");
        let rest = u64::try_from(OWED_RETRY.as_millis()).expect("short") - 5_000;
        assert_eq!(wait_ms(&party, &state).await, Some(rest));
    }

    /// Four circles owe a self-update: each pass starts one, in the order
    /// MDK reaches them, and the next is made when the gap drawn after the
    /// last has passed, not a millisecond sooner and no later. None starves.
    #[tokio::test(flavor = "multi_thread")]
    async fn each_circles_self_update_is_made_one_gap_after_the_last() {
        let hands = Hands::new();
        let (party, state) = (hands.party(), hands.state());
        let circles = circles_owing_a_self_update(&party, 4).await;
        let gaps = [2_000, 30_000, 16_000];

        drawing_a_gap_of(&party, gaps[0]);
        foreground_pass(&party, &state).await;
        let mut expected = vec![1, 0, 0, 0];
        assert_eq!(made(&circles), expected);
        for (last, gap) in gaps.into_iter().enumerate() {
            assert_eq!(wait_ms(&party, &state).await, Some(gap));
            hands.uptime.advance(Duration::from_millis(gap - 1));
            foreground_pass(&party, &state).await;
            assert!(resume_pass(&party, &state).await);
            assert_eq!(made(&circles), expected, "made inside the gap");
            assert_eq!(wait_ms(&party, &state).await, Some(1));

            hands.uptime.advance(Duration::from_millis(1));
            assert_eq!(wait_ms(&party, &state).await, Some(0));
            drawing_a_gap_of(&party, gaps.get(last + 1).copied().unwrap_or(gaps[0]));
            foreground_pass(&party, &state).await;
            expected[last + 1] = 1;
            assert_eq!(made(&circles), expected, "made at the gap's end");
        }
        // With none left to start, nothing waits for the gap after the last.
        let own = runtimes_own_wait_ms(&party).await;
        assert_eq!(wait_ms(&party, &state).await, own);
    }

    /// The gap is two to thirty seconds whatever the CSPRNG draws, each
    /// millisecond of the range as likely as the next.
    #[test]
    fn the_gap_is_two_to_thirty_seconds_whatever_is_drawn() {
        let ms = |draw| gap_of(draw).as_millis();
        assert_eq!((ms(0), ms(1), ms(27_999)), (2_000, 2_001, 29_999));
        assert_eq!((ms(28_000), ms(28_001)), (30_000, 2_000));
        for draw in [u64::MAX / 3, u64::MAX / 2, u64::MAX - 1, u64::MAX] {
            assert!((2_000..=30_000).contains(&ms(draw)));
        }
    }

    /// With no draw given, the gap after a started self-update is the
    /// CSPRNG's, and lies in the range.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_gap_after_a_started_self_update_is_drawn_in_the_range() {
        let hands = Hands::new();
        let (party, state) = (hands.party(), hands.state());
        let circles = circles_owing_a_self_update(&party, 2).await;

        foreground_pass(&party, &state).await;
        assert_eq!(made(&circles), [1, 0], "premise: one was started");
        let gap = wait_ms(&party, &state).await.expect("the gap is waited");
        assert!((2_000..=30_000).contains(&gap));
        hands.uptime.advance(Duration::from_millis(gap));
        foreground_pass(&party, &state).await;
        assert_eq!(made(&circles), [1, 1], "made at the gap's end");
    }

    /// `group` owes a removal nothing sends, and the snapshot reads it so.
    async fn owing_an_unsent_removal(party: &Party, group: &GroupId) {
        use cgka_traits::storage::{
            OutboundIntentStorage as _, OwnCommitBaseline, OwnCommitIntent,
        };

        use super::super::types::{MemberId, SendIntent};

        let mut drive = party.host.drive().await.expect("a hold");
        let epoch = drive.group_record(group).expect("the circle").epoch;
        party
            .host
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
        drive.local(Some(group), |_| ());
        drop(drive);
        let view = party.host.view(group).expect("the circle is read");
        assert!(view.removal_unsent, "premise: the removal is unsent");
    }

    /// A circle held for another reason does not take the one slot: with the
    /// first not caught up and the second owing an unsent removal, the pass
    /// starts the third's. The first's is made once it is caught up.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_circle_held_for_another_reason_does_not_take_the_one_slot() {
        let hands = Hands::new();
        let (party, state) = (hands.party(), hands.state());
        let circles = circles_owing_a_self_update(&party, 3).await;
        party.host.forget_caught_up(Some(&circles[0].0));
        owing_an_unsent_removal(&party, &circles[1].0).await;
        drawing_a_gap_of(&party, 5_000);

        foreground_pass(&party, &state).await;
        assert_eq!(made(&circles), [0, 0, 1], "the one that could start");

        party.host.mark_caught_up(&circles[0].0);
        assert_eq!(wait_ms(&party, &state).await, Some(5_000));
        hands.uptime.advance(Duration::from_secs(5));
        foreground_pass(&party, &state).await;
        assert_eq!(made(&circles), [1, 0, 1], "made once caught up");
    }

    /// A circle the snapshot still reads as owing a removal, when the store
    /// no longer does, is held all the same: the pass starts one circle's.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_circle_read_as_owing_a_removal_it_no_longer_owes_is_still_held() {
        use cgka_traits::storage::OutboundIntentStorage as _;

        let hands = Hands::new();
        let (party, state) = (hands.party(), hands.state());
        let circles = circles_owing_a_self_update(&party, 2).await;
        owing_an_unsent_removal(&party, &circles[0].0).await;
        let store = party.host.store();
        for intent in store
            .list_own_commit_intents(Some(&circles[0].0))
            .expect("listed")
        {
            store
                .delete_own_commit_intent(&intent.commit_id)
                .expect("retired");
        }

        foreground_pass(&party, &state).await;
        assert_eq!(made(&circles), [0, 1], "one pass, one circle");
    }

    /// A circle whose jitter has not ended does not take the slot, though
    /// MDK's pass reaches it first.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_circle_still_in_its_jitter_does_not_take_the_one_slot() {
        let hands = Hands::new();
        let (party, state) = (hands.party(), hands.state());
        let (waiting, due) = (a_circle(&party, 0).await, a_circle(&party, 1).await);
        let later = hands.wall.now_secs() + 600;
        owes(&party, &waiting.0, MaintenanceTrigger::Manual, later).await;
        owes(&party, &due.0, MaintenanceTrigger::Periodic, 0).await;

        foreground_pass(&party, &state).await;
        assert_eq!((commits_on(&waiting.1), commits_on(&due.1)), (0, 1));
    }

    /// A self-update every relay refused was still sent: the gap follows it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_self_update_its_relay_refused_is_followed_by_the_gap() {
        let hands = Hands::new();
        let (party, state) = (hands.party(), hands.state());
        let circles = circles_owing_a_self_update(&party, 2).await;
        circles[0]
            .1
            .on_publish(|_| Verdict::Refuse("blocked: full".to_owned()));
        drawing_a_gap_of(&party, 8_000);

        foreground_pass(&party, &state).await;
        assert_eq!(circles[0].1.offers(), 1, "premise: it was sent");
        assert_eq!(wait_ms(&party, &state).await, Some(8_000));
        hands.uptime.advance(Duration::from_millis(7_999));
        assert!(resume_pass(&party, &state).await);
        assert_eq!(commits_on(&circles[1].1), 0, "made inside the gap");
        hands.uptime.advance(Duration::from_millis(1));
        assert!(resume_pass(&party, &state).await);
        assert_eq!(commits_on(&circles[1].1), 1, "made at the gap's end");
    }

    /// The user's repair is a self-update like any other on the wire, so it
    /// waits for another circle's gap and begins one; it is the first made
    /// when the gap ends, ahead of a circle that waited longer.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_users_repair_waits_for_the_gap_and_is_then_the_first_made() {
        let hands = Hands::new();
        let (party, state) = (hands.party(), hands.state());
        let mut circles = circles_owing_a_self_update(&party, 2).await;
        drawing_a_gap_of(&party, 4_000);
        foreground_pass(&party, &state).await;
        assert_eq!(made(&circles), [1, 0], "premise: the gap runs");

        let (repaired, relay) = a_circle(&party, 2).await;
        owes(&party, &repaired, MaintenanceTrigger::Manual, 2).await;
        circles.push((repaired, relay));
        hands.uptime.advance(Duration::from_millis(3_999));
        foreground_pass(&party, &state).await;
        assert!(resume_pass(&party, &state).await);
        assert_eq!(made(&circles), [1, 0, 0], "made inside the gap");

        hands.uptime.advance(Duration::from_millis(1));
        foreground_pass(&party, &state).await;
        assert_eq!(made(&circles), [1, 0, 1], "the repair comes first");
        assert_eq!(wait_ms(&party, &state).await, Some(4_000));
        hands.uptime.advance(Duration::from_secs(4));
        foreground_pass(&party, &state).await;
        assert_eq!(made(&circles), [1, 1, 1], "the other after its gap");
    }

    /// The wait ends with the gap, though the last run is more recent than
    /// the owed work's spacing; a run that saw the gap's end and could start
    /// nothing is followed by that spacing, not by a wait of nothing.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_wait_ends_with_the_gap_and_never_reads_nothing_twice() {
        let hands = Hands::new();
        let (party, state) = (hands.party(), hands.state());
        let circles = circles_owing_a_self_update(&party, 2).await;
        drawing_a_gap_of(&party, 7_000);
        foreground_pass(&party, &state).await;
        assert_eq!(made(&circles), [1, 0], "premise: the gap runs");

        assert_eq!(wait_ms(&party, &state).await, Some(7_000));
        hands.uptime.advance(Duration::from_secs(3));
        assert_eq!(wait_ms(&party, &state).await, Some(4_000));
        hands.uptime.advance(Duration::from_secs(4));
        assert_eq!(wait_ms(&party, &state).await, Some(0));

        // Cut by the latch: the hold counts as a run and sends nothing.
        let read = BackgroundSends {
            permitted: true,
            window: None,
            epoch: party.latch.epoch(),
        };
        party.latch.end();
        background_pass(&party, &state, read).await;
        assert_eq!(made(&circles), [1, 0]);
        let spaced = u64::try_from(OWED_RETRY.as_millis()).expect("short");
        assert_eq!(wait_ms(&party, &state).await, Some(spaced));
        hands.uptime.advance(OWED_RETRY);
        foreground_pass(&party, &state).await;
        assert_eq!(made(&circles), [1, 1], "made at the next run");
    }

    /// The gap starts when the pass that started the self-update ends: a
    /// pass that took five seconds is followed by the whole gap.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_gap_starts_when_the_pass_ends() {
        let hands = Hands::new();
        let (party, state) = (hands.party(), hands.state());
        let circles = circles_owing_a_self_update(&party, 2).await;
        drawing_a_gap_of(&party, 7_000);
        let uptime = hands.uptime.clone();
        circles[0].1.on_publish(move |_| {
            uptime.advance(Duration::from_secs(5));
            Verdict::Keep
        });

        foreground_pass(&party, &state).await;
        assert_eq!(made(&circles), [1, 0], "premise: one was started");
        assert_eq!(wait_ms(&party, &state).await, Some(7_000));
    }

    /// A circle whose self-update MDK will not start — here it waits for a
    /// relay to take the circle's last commit — gives way: the next pass
    /// starts another circle's, with no gap, for nothing was started.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_circle_whose_self_update_is_not_started_gives_way_to_the_next() {
        let hands = Hands::new();
        let (party, state) = (hands.party(), hands.state());
        let (waiting, taking, _refusing) = a_circle_awaiting_delivery(&party, 7).await;
        owes(&party, &waiting, MaintenanceTrigger::Periodic, 0).await;
        let (other, relay) = a_circle(&party, 8).await;
        owes(&party, &other, MaintenanceTrigger::Periodic, 1).await;

        foreground_pass(&party, &state).await;
        assert_eq!((commits_on(&taking), commits_on(&relay)), (1, 0));
        let spaced = u64::try_from(OWED_RETRY.as_millis()).expect("short");
        assert_eq!(wait_ms(&party, &state).await, Some(spaced));
        hands.uptime.advance(OWED_RETRY);
        foreground_pass(&party, &state).await;
        assert_eq!((commits_on(&taking), commits_on(&relay)), (1, 1));
    }

    /// A pass that failed may have started the self-update it was let, so
    /// the gap runs after it and the slot goes on, as after one that did.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_failed_pass_is_followed_by_the_gap() {
        use crate::nostr::mls::storage::{set_table_read_fault_for_test, StorageConfig};

        let hands = Hands::new();
        let (party, state) = (hands.party(), hands.state());
        let circles = circles_owing_a_self_update(&party, 2).await;
        drawing_a_gap_of(&party, 6_000);
        let key = StorageConfig::test_sqlcipher_key().expect("the test key");
        let fault = |on: bool| {
            set_table_read_fault_for_test(&party.db_path(), &key, "cgka_outbound_fanout", on)
                .expect("the fault is set or cleared");
        };

        fault(true);
        let failed = !resume_pass(&party, &state).await;
        fault(false);
        assert!(failed, "premise: the pass failed");
        foreground_pass(&party, &state).await;
        assert_eq!(wait_ms(&party, &state).await, Some(6_000));
        hands.uptime.advance(Duration::from_millis(5_999));
        assert!(resume_pass(&party, &state).await);
        assert_eq!(made(&circles), [0, 0], "made inside the gap");
        hands.uptime.advance(Duration::from_millis(1));
        assert!(resume_pass(&party, &state).await);
        assert_eq!(made(&circles), [0, 1], "the next circle's, at the end");
        hands.uptime.advance(Duration::from_secs(6));
        assert!(resume_pass(&party, &state).await);
        assert_eq!(made(&circles), [1, 1], "and then the first's");
    }

    /// `group` holds `intent` in MDK's queue, not yet made.
    fn queues(party: &Party, group: &GroupId, intent: super::super::types::SendIntent) {
        use cgka_traits::storage::{OutboundIntentStorage as _, QueuedOutboundIntent};

        party
            .host
            .store()
            .put_queued_outbound_intent(&QueuedOutboundIntent {
                id: MessageId::new(vec![0x77; 32]),
                group_id: group.clone(),
                intent,
                created_at_ms: 1,
                reissue_attempts: 0,
            })
            .expect("queued");
    }

    fn a_queued_self_update(party: &Party, group: &GroupId) {
        let group_id = group.clone();
        queues(
            party,
            group,
            super::super::types::SendIntent::SelfUpdate { group_id },
        );
    }

    /// Advances `group` and then runs the pass in one hold, as a full drive
    /// does.
    async fn a_full_drive(party: &Party, state: &ReceiveState, group: &GroupId) {
        let mut drive = party.host.drive().await.expect("a hold");
        let advanced = drive.advance(group, std::future::pending()).await;
        assert!(matches!(advanced, Ok(Ok(_))), "premise: advanced");
        let ran = drive.run_maintenance(state).await;
        drop(drive);
        assert!(ran.is_ok(), "premise: the pass runs");
    }

    /// A self-update MDK holds queued is made by its circle's next advance,
    /// outside any pass. The pass of the drive whose advance made it starts
    /// no other circle's, though the gap before it has ended, and the next
    /// circle's is started one gap later.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_pass_of_a_drive_that_made_a_queued_self_update_starts_no_other() {
        let hands = Hands::new();
        let (party, state) = (hands.party(), hands.state());
        let circles = circles_owing_a_self_update(&party, 2).await;
        a_queued_self_update(&party, &circles[0].0);
        drawing_a_gap_of(&party, 5_000);
        foreground_pass(&party, &state).await;
        assert_eq!(made(&circles), [0, 0], "premise: none made by the pass");

        hands.uptime.advance(Duration::from_secs(5));
        a_full_drive(&party, &state, &circles[0].0).await;
        assert_eq!(made(&circles), [1, 0], "started beside the one made");
        assert!(resume_pass(&party, &state).await);
        assert_eq!(made(&circles), [1, 0], "started beside the one made");

        assert_eq!(wait_ms(&party, &state).await, Some(5_000));
        hands.uptime.advance(Duration::from_secs(5));
        foreground_pass(&party, &state).await;
        assert_eq!(made(&circles), [1, 1], "made at the gap's end");
    }

    /// The first drive of a session finds the queued self-update its advance
    /// made: read before the session's first hold could make one, the store
    /// did not hold it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_sessions_first_drive_that_made_a_queued_self_update_starts_no_other() {
        let hands = Hands::new();
        let (party, state) = (hands.party(), hands.state());
        let (queued, making) = a_circle(&party, 0x21).await;
        let (owing, relay) = a_circle(&party, 0x22).await;
        owes(&party, &owing, MaintenanceTrigger::Periodic, 0).await;
        a_queued_self_update(&party, &queued);
        drawing_a_gap_of(&party, 5_000);

        a_full_drive(&party, &state, &queued).await;
        assert_eq!(commits_on(&making), 1, "premise: made by the advance");
        assert_eq!(commits_on(&relay), 0, "started beside the one made");
        hands.uptime.advance(Duration::from_secs(5));
        assert!(resume_pass(&party, &state).await);
        assert_eq!(commits_on(&relay), 1, "made at the gap's end");
    }

    /// A self-update made outside any pass with nothing queued, as the
    /// engine makes its own rotation after a restored epoch, is found by the
    /// stored record it is staged under: the next pass starts no circle's,
    /// and the gap begins there.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_self_update_made_outside_a_pass_is_followed_by_the_gap() {
        let hands = Hands::new();
        let (party, state) = (hands.party(), hands.state());
        let (rotated, rotating) = a_circle(&party, 0x31).await;
        let (owing, relay) = a_circle(&party, 0x32).await;
        owes(&party, &owing, MaintenanceTrigger::Periodic, 0).await;
        drawing_a_gap_of(&party, 6_000);
        assert_eq!(
            wait_ms(&party, &state).await,
            Some(0),
            "premise: it can start"
        );
        let mut drive = party.host.drive().await.expect("a hold");
        let sent = drive
            .send(super::super::types::SendIntent::SelfUpdate { group_id: rotated })
            .await;
        drop(drive);
        assert!(matches!(sent, Ok(Ok(_))), "premise: sent");
        assert_eq!(commits_on(&rotating), 1, "premise: made outside a pass");

        foreground_pass(&party, &state).await;
        assert_eq!(commits_on(&relay), 0, "started beside the one made");
        assert_eq!(wait_ms(&party, &state).await, Some(6_000));
        hands.uptime.advance(Duration::from_millis(5_999));
        assert!(resume_pass(&party, &state).await);
        assert_eq!(commits_on(&relay), 0, "made inside the gap");
        hands.uptime.advance(Duration::from_millis(1));
        assert!(resume_pass(&party, &state).await);
        assert_eq!(commits_on(&relay), 1, "made at the gap's end");
    }

    /// While a circle's self-update waits in MDK's queue no other circle's
    /// is started; once an advance has made it, the next circle's is started
    /// one gap after the first pass that finds it made.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_queued_self_update_holds_the_others_and_is_followed_by_the_gap() {
        let hands = Hands::new();
        let (party, state) = (hands.party(), hands.state());
        let circles = circles_owing_a_self_update(&party, 2).await;
        a_queued_self_update(&party, &circles[1].0);
        drawing_a_gap_of(&party, 5_000);

        foreground_pass(&party, &state).await;
        assert_eq!(made(&circles), [0, 0], "started while one waits queued");
        hands.uptime.advance(Duration::from_secs(20));
        assert!(resume_pass(&party, &state).await);
        assert_eq!(made(&circles), [0, 0], "started while one waits queued");

        a_full_drive(&party, &state, &circles[1].0).await;
        assert_eq!(made(&circles), [0, 1], "started beside the one made");
        assert_eq!(wait_ms(&party, &state).await, Some(5_000));
        hands.uptime.advance(Duration::from_millis(4_999));
        assert!(resume_pass(&party, &state).await);
        assert_eq!(made(&circles), [0, 1], "made inside the gap");
        hands.uptime.advance(Duration::from_millis(1));
        assert!(resume_pass(&party, &state).await);
        assert_eq!(made(&circles), [1, 1], "made at the gap's end");
    }

    /// A queued self-update MDK does not make holds the others for a minute
    /// from when it was first found, and no longer: theirs are then made,
    /// spaced as ever, while it stays queued.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_self_update_left_queued_holds_the_others_for_a_minute_only() {
        use cgka_traits::storage::OutboundIntentStorage as _;

        let hands = Hands::new();
        let (party, state) = (hands.party(), hands.state());
        let circles = circles_owing_a_self_update(&party, 3).await;
        a_queued_self_update(&party, &circles[0].0);
        drawing_a_gap_of(&party, 3_000);

        foreground_pass(&party, &state).await;
        assert_eq!(made(&circles), [0, 0, 0], "started while one waits queued");
        assert_eq!(wait_ms(&party, &state).await, Some(60_000));
        hands.uptime.advance(Duration::from_millis(59_999));
        assert!(resume_pass(&party, &state).await);
        assert_eq!(made(&circles), [0, 0, 0], "started while one waits queued");

        hands.uptime.advance(Duration::from_millis(1));
        assert_eq!(wait_ms(&party, &state).await, Some(0));
        foreground_pass(&party, &state).await;
        assert_eq!(made(&circles), [0, 1, 0], "held past the minute");
        assert_eq!(wait_ms(&party, &state).await, Some(3_000));
        hands.uptime.advance(Duration::from_secs(3));
        foreground_pass(&party, &state).await;
        assert_eq!(made(&circles), [0, 1, 1], "held past the minute");
        let queue = party
            .host
            .store()
            .list_queued_outbound_intents(&circles[0].0)
            .expect("listed");
        assert_eq!(queue.len(), 1, "premise: it stayed queued");
    }

    /// Past that minute the first self-update found made outside a pass
    /// still begins the gap, and no later one does while any is queued or
    /// waited after: a circle whose queued one is made again and again
    /// cannot keep the others' from being made.
    #[tokio::test(flavor = "multi_thread")]
    async fn past_the_minute_one_self_update_made_outside_a_pass_begins_the_gap() {
        let hands = Hands::new();
        let (party, state) = (hands.party(), hands.state());
        let (queued, making) = a_circle(&party, 0x71).await;
        let circles = circles_owing_a_self_update(&party, 2).await;
        a_queued_self_update(&party, &queued);
        drawing_a_gap_of(&party, 3_000);
        foreground_pass(&party, &state).await;
        hands.uptime.advance(Duration::from_mins(1));
        foreground_pass(&party, &state).await;
        assert_eq!(made(&circles), [1, 0], "premise: one made past the minute");

        hands.uptime.advance(Duration::from_secs(3));
        a_full_drive(&party, &state, &queued).await;
        assert_eq!(commits_on(&making), 1, "premise: made by the advance");
        assert_eq!(made(&circles), [1, 0], "started beside the one made");

        hands.uptime.advance(Duration::from_secs(2));
        let mut drive = party.host.drive().await.expect("a hold");
        let sent = drive
            .send(super::super::types::SendIntent::SelfUpdate { group_id: queued })
            .await;
        drop(drive);
        assert!(matches!(sent, Ok(Ok(_))), "premise: sent");
        assert_eq!(commits_on(&making), 2, "premise: another made outside");
        hands.uptime.advance(Duration::from_secs(1));
        foreground_pass(&party, &state).await;
        assert_eq!(made(&circles), [1, 1], "held past the minute");
    }

    /// A circle whose self-update is made outside a pass before every pass,
    /// as a rotation a peer keeps forcing would be, holds the others for a
    /// minute from the first found and no longer, whatever reads the wait in
    /// between: one of theirs is started at the first pass after that minute
    /// and the one gap that follows it, and the next a minute after it.
    #[tokio::test(flavor = "multi_thread")]
    async fn self_updates_made_outside_every_pass_hold_the_others_a_minute_at_a_time() {
        let hands = Hands::new();
        let (party, state) = (hands.party(), hands.state());
        let (rotated, rotating) = a_circle(&party, 0x31).await;
        let circles = circles_owing_a_self_update(&party, 2).await;
        drawing_a_gap_of(&party, 3_000);
        let mut started = Vec::new();
        for step in 0..28 {
            let mut drive = party.host.drive().await.expect("a hold");
            let sent = drive
                .send(super::super::types::SendIntent::SelfUpdate {
                    group_id: rotated.clone(),
                })
                .await;
            let ran = drive.run_maintenance(&state).await;
            drop(drive);
            assert!(matches!(sent, Ok(Ok(_))), "premise: sent");
            assert!(ran.is_ok(), "premise: the pass runs");
            assert_eq!(commits_on(&rotating), step + 1, "premise: made outside");
            started.push(made(&circles));
            wait_ms(&party, &state).await;
            hands.uptime.advance(Duration::from_secs(5));
        }
        let secs = |circle: usize| {
            let first = started.iter().position(|made| made[circle] == 1);
            first.map(|step| step * 5)
        };
        assert_eq!(
            secs(0),
            Some(65),
            "started inside the minute, or held past it"
        );
        assert_eq!(
            secs(1),
            Some(135),
            "started inside the minute, or held past it"
        );
    }

    /// The minute is counted anew for a self-update queued once none was:
    /// one queued late in a session holds the others as long as the first.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_self_update_queued_later_holds_the_others_as_long() {
        use cgka_traits::storage::OutboundIntentStorage as _;

        let hands = Hands::new();
        let (party, state) = (hands.party(), hands.state());
        let (queued, _making) = a_circle(&party, 0x81).await;
        let circles = circles_owing_a_self_update(&party, 1).await;
        a_queued_self_update(&party, &queued);
        foreground_pass(&party, &state).await;
        assert_eq!(wait_ms(&party, &state).await, Some(60_000));
        hands.uptime.advance(Duration::from_secs(50));
        party
            .host
            .store()
            .delete_queued_outbound_intent(&MessageId::new(vec![0x77; 32]))
            .expect("retired");
        assert_eq!(
            wait_ms(&party, &state).await,
            Some(0),
            "held by none queued"
        );

        hands.uptime.advance(Duration::from_secs(50));
        a_queued_self_update(&party, &queued);
        foreground_pass(&party, &state).await;
        assert_eq!(made(&circles), [0], "started while one waits queued");
        assert_eq!(wait_ms(&party, &state).await, Some(60_000));
    }

    /// A commit of another kind MDK records as made begins no gap: the gap
    /// is between self-updates.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_commit_of_another_kind_begins_no_gap() {
        use cgka_traits::maintenance::{DurableGroupEvolution, GroupEvolutionPhase};

        let hands = Hands::new();
        let (party, state) = (hands.party(), hands.state());
        let circles = circles_owing_a_self_update(&party, 1).await;
        let (other, _relay) = a_circle(&party, 0x33).await;
        let drive = party.host.drive().await.expect("a hold");
        let epoch = drive.group_record(&other).expect("the circle").epoch;
        drop(drive);
        party
            .host
            .store()
            .put_group_evolution(&DurableGroupEvolution {
                id: MessageId::new(vec![0x34; 32]),
                group_id: other,
                source_epoch: epoch,
                target_epoch: epoch,
                phase: GroupEvolutionPhase::Confirmed,
                semantic: GroupEvolutionSemantic::Invite,
                own_leaf_before_hash: None,
                removal_members: Vec::new(),
                signed_message_id: Some(MessageId::new(vec![0x35; 32])),
                pending_ref: None,
            })
            .expect("recorded");

        foreground_pass(&party, &state).await;
        assert_eq!(made(&circles), [1], "held after a commit of another kind");
    }

    /// A circle holding a queued change of another kind does not take the
    /// one slot, and holds no other circle: the pass starts the next one's,
    /// and its own once the queue is empty.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_circle_holding_a_queued_change_does_not_take_the_one_slot() {
        use cgka_traits::storage::OutboundIntentStorage as _;

        let hands = Hands::new();
        let (party, state) = (hands.party(), hands.state());
        let circles = circles_owing_a_self_update(&party, 3).await;
        let first = circles[0].0.clone();
        queues(
            &party,
            &first,
            super::super::types::SendIntent::AppMessage {
                group_id: first.clone(),
                payload: vec![1],
                expected_epoch: None,
                only_to_members: None,
            },
        );
        drawing_a_gap_of(&party, 4_000);

        foreground_pass(&party, &state).await;
        assert_eq!(made(&circles), [0, 1, 0], "the one that could start");
        hands.uptime.advance(Duration::from_secs(4));
        foreground_pass(&party, &state).await;
        assert_eq!(made(&circles), [0, 1, 1], "the round goes on");

        let store = party.host.store();
        assert_eq!(
            store
                .list_queued_outbound_intents(&first)
                .expect("listed")
                .len(),
            1
        );
        store
            .delete_queued_outbound_intent(&MessageId::new(vec![0x77; 32]))
            .expect("retired");
        hands.uptime.advance(Duration::from_secs(4));
        foreground_pass(&party, &state).await;
        assert_eq!(made(&circles), [1, 1, 1], "made once nothing is queued");
    }

    /// What `party` has made so far, a test's premise, is read as made
    /// before this session's first hold.
    fn made_before_this_session(party: &Party) {
        locked(&party.host.marks().spacing).made = None;
    }

    /// A circle MDK holds for the delivery of its last commit, which its
    /// first relay took and its second refused.
    async fn a_circle_awaiting_delivery(
        party: &Party,
        rank: u8,
    ) -> (GroupId, ScriptedRelay, ScriptedRelay) {
        let (taking, refusing) = (ScriptedRelay::start(), ScriptedRelay::start());
        refusing.on_publish(|_| Verdict::Refuse("blocked: full".to_owned()));
        let group = found_at(party, [rank; 32], &[&taking, &refusing], vec![]).await;
        party.host.mark_caught_up(&group);
        let mut drive = party.host.drive().await.expect("a hold");
        let sent = drive
            .send(super::super::types::SendIntent::SelfUpdate {
                group_id: group.clone(),
            })
            .await;
        drop(drive);
        assert!(
            matches!(sent, Ok(Ok(_))),
            "premise: a commit one relay took"
        );
        assert_eq!(commits_on(&taking), 1);
        made_before_this_session(party);
        (group, taking, refusing)
    }

    /// Two circles whose self-update MDK will not start are ahead of one it
    /// will: each takes one pass, a spacing apart, and the third pass makes
    /// the one that can be made. No pass is due back to back, and with none
    /// left that could start the wait is MDK's own again.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_circle_behind_two_mdk_will_not_start_is_made_two_spacings_on() {
        let hands = Hands::new();
        let (party, state) = (hands.party(), hands.state());
        let waiting = [
            a_circle_awaiting_delivery(&party, 0x41).await,
            a_circle_awaiting_delivery(&party, 0x42).await,
        ];
        for (since, (group, ..)) in (0..).zip(&waiting) {
            owes(&party, group, MaintenanceTrigger::Periodic, since).await;
        }
        let (other, relay) = a_circle(&party, 0x43).await;
        owes(&party, &other, MaintenanceTrigger::Periodic, 0x43).await;
        drawing_a_gap_of(&party, 9_000);
        let spaced = Some(u64::try_from(OWED_RETRY.as_millis()).expect("short"));

        for _ in 0..2 {
            foreground_pass(&party, &state).await;
            assert_eq!(commits_on(&relay), 0, "premise: another had the slot");
            assert_eq!(wait_ms(&party, &state).await, spaced);
            hands.uptime.advance(OWED_RETRY);
        }
        foreground_pass(&party, &state).await;
        assert_eq!(commits_on(&relay), 1, "made at the third pass");

        assert_eq!(wait_ms(&party, &state).await, Some(9_000));
        hands.uptime.advance(Duration::from_secs(9));
        foreground_pass(&party, &state).await;
        let own = runtimes_own_wait_ms(&party).await;
        assert_eq!(wait_ms(&party, &state).await, own);
        assert!(
            own.is_some_and(|wait| wait > 15_000),
            "premise: a long hold"
        );
        assert_eq!(commits_on(&relay), 1);
        assert_eq!(
            (commits_on(&waiting[0].1), commits_on(&waiting[1].1)),
            (1, 1)
        );
    }

    /// The user's repair comes first though its circle had the slot in a
    /// round that has ended, ahead of a circle that has not had it since.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_users_repair_comes_first_after_an_earlier_round() {
        let hands = Hands::new();
        let (party, state) = (hands.party(), hands.state());
        let mut circles = circles_owing_a_self_update(&party, 2).await;
        drawing_a_gap_of(&party, 4_000);
        foreground_pass(&party, &state).await;
        hands.uptime.advance(Duration::from_secs(4));
        foreground_pass(&party, &state).await;
        assert_eq!(made(&circles), [1, 1], "premise: a round has ended");

        hands.uptime.advance(Duration::from_hours(3));
        owes(&party, &circles[0].0, MaintenanceTrigger::Manual, 5).await;
        let (newer, relay) = a_circle(&party, 9).await;
        owes(&party, &newer, MaintenanceTrigger::Periodic, 4).await;
        circles.push((newer, relay));
        foreground_pass(&party, &state).await;
        assert_eq!(made(&circles), [2, 1, 0], "the repair comes first");
    }

    /// No turn is kept of a circle that can no longer start: what is kept
    /// does not grow with the self-updates a session makes.
    #[tokio::test(flavor = "multi_thread")]
    async fn no_turn_is_kept_of_a_circle_that_owes_nothing() {
        let hands = Hands::new();
        let (party, state) = (hands.party(), hands.state());
        let circles = circles_owing_a_self_update(&party, 2).await;
        drawing_a_gap_of(&party, 4_000);
        foreground_pass(&party, &state).await;
        hands.uptime.advance(Duration::from_secs(4));
        foreground_pass(&party, &state).await;
        assert_eq!(made(&circles), [1, 1], "premise: a round has ended");

        wait_ms(&party, &state).await;
        assert!(locked(&party.host.marks().spacing).had_slot.is_empty());
    }

    /// The user's repair comes first though its circle has had the slot this
    /// round: asked of an obligation that had its turn, the repair has not.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_users_repair_comes_first_though_its_circle_had_the_slot() {
        let hands = Hands::new();
        let (party, state) = (hands.party(), hands.state());
        let repaired = a_circle_awaiting_delivery(&party, 0x51).await;
        owes(&party, &repaired.0, MaintenanceTrigger::Periodic, 0).await;
        let others = [a_circle(&party, 0x52).await, a_circle(&party, 0x53).await];
        for (since, (group, _)) in (1..).zip(&others) {
            owes(&party, group, MaintenanceTrigger::Periodic, since).await;
        }
        foreground_pass(&party, &state).await;
        assert_eq!(commits_on(&repaired.1), 1, "premise: MDK did not start it");
        assert_eq!(made(&others), [0, 0], "premise: it had the slot");

        // MDK's hold for the delivery of its last commit ends within the hour.
        hands.to(hands.wall.now_secs() + 3_601);
        owes(&party, &repaired.0, MaintenanceTrigger::Manual, 0).await;
        hands.uptime.advance(OWED_RETRY);
        foreground_pass(&party, &state).await;
        assert_eq!(commits_on(&repaired.1), 2, "the repair comes first");
        assert_eq!(made(&others), [0, 0]);
    }

    /// One circle alone whose self-update keeps failing is tried again at
    /// MDK's own time: the gap its own start began never brings a pass
    /// sooner.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_lone_circle_whose_self_update_fails_is_retried_at_mdks_own_time() {
        let hands = Hands::new();
        let (party, state) = (hands.party(), hands.state());
        let (alone, relay) = a_circle(&party, 0x61).await;
        relay.on_publish(|_| Verdict::KeepSilently);
        let mut drive = party.host.drive().await.expect("a hold");
        let sent = drive
            .send(super::super::types::SendIntent::SelfUpdate {
                group_id: alone.clone(),
            })
            .await;
        drop(drive);
        assert!(
            matches!(sent, Ok(Ok(_))),
            "premise: a commit no relay answers"
        );
        made_before_this_session(&party);
        owes(&party, &alone, MaintenanceTrigger::Periodic, 0).await;
        drawing_a_gap_of(&party, 2_000);
        let attempts = |party: &Party| -> u32 {
            let owed = party
                .host
                .store()
                .list_maintenance_obligations_for_group(&alone);
            owed.expect("listed")
                .iter()
                .map(|obligation| obligation.attempt_count)
                .sum()
        };

        for tried in 1..=3 {
            foreground_pass(&party, &state).await;
            assert_eq!(attempts(&party), tried, "premise: tried and failed");
            let own = runtimes_own_wait_ms(&party).await;
            assert_eq!(own, Some(15_000), "premise: MDK's own time");
            assert_eq!(wait_ms(&party, &state).await, own);
            hands.uptime.advance(OWED_RETRY);
        }
    }

    /// A store that cannot say which self-updates were made lets a pass
    /// start none, and begins no gap: nothing could have been started.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_store_that_cannot_say_which_self_updates_were_made_starts_none() {
        use crate::nostr::mls::storage::{set_table_read_fault_for_test, StorageConfig};

        let hands = Hands::new();
        let (party, state) = (hands.party(), hands.state());
        let circles = circles_owing_a_self_update(&party, 2).await;
        let key = StorageConfig::test_sqlcipher_key().expect("the test key");
        let fault = |on: bool| {
            set_table_read_fault_for_test(&party.db_path(), &key, "cgka_group_evolutions", on)
                .expect("the fault is set or cleared");
        };

        fault(true);
        resume_pass(&party, &state).await;
        fault(false);
        assert_eq!(made(&circles), [0, 0], "started with what was made unknown");
        assert!(resume_pass(&party, &state).await);
        assert_eq!(
            made(&circles),
            [1, 0],
            "a gap ran after a pass that started none"
        );
    }

    /// While the store cannot say, a circle that could start is owed a pass
    /// at the spacing: MDK's own schedule, which reads it held, has no time
    /// for it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_circle_waiting_on_a_store_that_cannot_say_is_tried_at_the_spacing() {
        use crate::nostr::mls::storage::{set_table_read_fault_for_test, StorageConfig};

        let hands = Hands::new();
        let (party, state) = (hands.party(), hands.state());
        let waiting = a_circle_awaiting_delivery(&party, 0x91).await;
        owes(&party, &waiting.0, MaintenanceTrigger::Periodic, 0).await;
        foreground_pass(&party, &state).await;
        let own = runtimes_own_wait_ms(&party).await;
        assert_eq!(wait_ms(&party, &state).await, own);
        assert!(
            own.is_some_and(|wait| wait > 15_000),
            "premise: a long hold"
        );

        let key = StorageConfig::test_sqlcipher_key().expect("the test key");
        set_table_read_fault_for_test(&party.db_path(), &key, "cgka_group_evolutions", true)
            .expect("the fault is set");
        assert_eq!(wait_ms(&party, &state).await, Some(15_000));
    }

    /// A circle whose queue cannot be read is held as one holding a queued
    /// self-update: a pass starts none, and one once the queue is read.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_circle_whose_queue_cannot_be_read_holds_every_circle() {
        use crate::nostr::mls::storage::{set_table_read_fault_for_test, StorageConfig};

        let hands = Hands::new();
        let (party, state) = (hands.party(), hands.state());
        let circles = circles_owing_a_self_update(&party, 2).await;
        let key = StorageConfig::test_sqlcipher_key().expect("the test key");
        let fault = |on: bool| {
            set_table_read_fault_for_test(&party.db_path(), &key, "cgka_queued_outbound", on)
                .expect("the fault is set or cleared");
        };

        fault(true);
        resume_pass(&party, &state).await;
        fault(false);
        assert_eq!(made(&circles), [0, 0], "started with a queue unread");
        assert!(resume_pass(&party, &state).await);
        assert_eq!(made(&circles), [1, 0], "held once the queue is read");
    }

    /// When the obligations cannot be listed, a pass holds every circle and
    /// lets none start.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_store_that_cannot_list_what_is_owed_holds_every_circle() {
        use crate::nostr::mls::storage::{set_table_read_fault_for_test, StorageConfig};

        let hands = Hands::new();
        let (party, state) = (hands.party(), hands.state());
        let circles = circles_owing_a_self_update(&party, 2).await;
        let groups: Vec<GroupId> = circles.iter().map(|(group, _)| group.clone()).collect();
        let key = StorageConfig::test_sqlcipher_key().expect("the test key");
        set_table_read_fault_for_test(&party.db_path(), &key, "cgka_maintenance_obligations", true)
            .expect("the fault is set");

        let spaced = party.host.spaced(&state, &groups, hands.wall.now());
        assert!(spaced.slot.is_none(), "a circle may start");
        assert!(groups.iter().all(|group| spaced.held.contains(group)));
    }

    /// A relay found serving an older publication is sent the current one's
    /// exact bytes at the next pass; one of this account's publications too
    /// far ahead to outrank is deleted by id.
    #[tokio::test(flavor = "multi_thread")]
    async fn what_the_own_relays_serve_is_acted_on_through_the_runtime() {
        let hands = Hands::new();
        let (party, state) = (hands.party(), hands.state());
        let (first, behind) = (ScriptedRelay::start(), ScriptedRelay::start());
        publishing_to(&party, &[&first, &behind]);
        provisioned(&party).await;
        foreground_pass(&party, &state).await;
        let current = key_packages_on(&behind).pop().expect("published");
        let offers = behind.offers();

        let ahead = Timestamp(hands.wall.now_secs() + 30 * DAY);
        let foreign = MessageId::new(vec![0xab; 32]);
        let read = SlotRead {
            provision: Some(key_packages::mint_slot_id()),
            empty: Vec::new(),
            stale: endpoints(&[&behind]),
            foreign: vec![ForeignSlotPublication {
                event_id: foreign.clone(),
                created_at: ahead,
            }],
        };
        let mut drive = party.host.drive().await.expect("a hold");
        let outcome = drive.note_own_slot_read(&read).await.expect("acted on");
        drop(drive);
        assert_eq!((outcome.beyond_skew, outcome.deleted), (1, 1));
        let deletions: Vec<Event> = first
            .published()
            .into_iter()
            .filter(|event| event.kind == Kind::EventDeletion)
            .collect();
        assert_eq!(deletions.len(), 1);
        assert!(deletions[0]
            .tags
            .iter()
            .any(|tag| tag.clone().to_vec() == ["e".to_owned(), hex::encode(foreign.as_slice())]));
        let slot = current.tags.iter().find_map(|tag| {
            let tag = tag.clone().to_vec();
            (tag[0] == "d").then(|| tag[1].clone())
        });
        assert_eq!(
            record(&party).await.map(|record| record.stable_slot_id),
            slot,
            "a provisioned slot was replaced"
        );

        hands.to(hands.wall.now_secs() + 1);
        foreground_pass(&party, &state).await;
        let replayed = &behind.published();
        assert!(
            behind.offers() > offers,
            "the relay behind was not sent it again"
        );
        assert!(replayed.iter().any(|event| event.id == current.id));
        assert_eq!(
            key_packages_on(&behind).last().map(|event| event.id),
            record(&party)
                .await
                .and_then(|record| record.authored_event_id)
                .and_then(|id| nostr::prelude::EventId::from_slice(id.as_slice()).ok())
        );
    }

    /// A stored event this build would not make is never sent to an added
    /// relay: MDK publishes a fresh package to every own relay instead, in
    /// the same slot, once.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_added_relay_is_never_sent_an_event_this_build_would_not_make() {
        let hands = Hands::new();
        let (party, state) = (hands.party(), hands.state());
        let (first, added) = (ScriptedRelay::start(), ScriptedRelay::start());
        publishing_to(&party, &[&first]);
        provisioned(&party).await;
        foreground_pass(&party, &state).await;
        let published = key_packages_on(&first).pop().expect("published");
        let mut planted = record(&party).await.expect("a record");
        let artifact = planted.authored_signed_event.as_mut().expect("an event");
        let mut event: serde_json::Value =
            serde_json::from_slice(&artifact.bytes).expect("an event");
        event["tags"]
            .as_array_mut()
            .expect("tags")
            .push(serde_json::json!(["client", "an older build"]));
        artifact.bytes = serde_json::to_vec(&event).expect("written");
        party
            .host
            .store()
            .put_key_package_lifecycle(DEFAULT_CIPHERSUITE_ID, &planted)
            .expect("planted");

        publishing_to(&party, &[&first, &added]);
        for _ in 0..2 {
            let mut drive = party.host.drive().await.expect("a hold");
            drive.republish_key_package_to_added_relays().await;
            drop(drive);
        }

        let sent = key_packages_on(&added);
        assert_eq!(sent.len(), 1);
        assert!(sent[0].id != published.id && sent[0].content != published.content);
        assert!(slot_of(&sent[0]) == slot_of(&published), "another slot");
        assert_eq!(key_packages_on(&first).len(), 2);
    }

    /// MDK stamps a replacement one second after the latest publication
    /// signed into the slot when the clock has not passed it — standing
    /// still, or set back — so a relay never keeps the older one.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_replacement_is_stamped_after_every_earlier_publication_into_the_slot() {
        let hands = Hands::new();
        let (party, relay) = (hands.party(), ScriptedRelay::start());
        publishing_to(&party, &[&relay]);
        provisioned(&party).await;
        let publish = || async {
            let mut drive = party.host.drive().await.expect("a hold");
            let pass = party.host.gate().open_for_pass().expect("a full hold");
            let published = drive.publish_fresh_key_package().await;
            drop((pass, drive));
            assert!(published.is_ok(), "the KeyPackage is published");
        };

        let now = hands.wall.now_secs();
        publish().await;
        publish().await;
        publish().await;
        assert_eq!(hands.wall.now_secs(), now, "premise: the clock stood still");
        hands.wall.set_secs(now - 100);
        publish().await;

        let published = key_packages_on(&relay);
        let stamps: Vec<u64> = published
            .iter()
            .map(|event| event.created_at.as_secs())
            .collect();
        assert_eq!(stamps, [now, now + 1, now + 2, now + 3]);
        let slots: Vec<Option<String>> = published.iter().map(slot_of).collect();
        assert!(slots[0].is_some() && slots.iter().all(|slot| *slot == slots[0]));
    }

    /// A pass that replaces the `KeyPackage` says, once, whether a Welcome
    /// had consumed the package it made current.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_pass_says_once_whether_the_package_it_made_current_was_consumed() {
        let hands = Hands::new();
        let (party, state, relay) = (hands.party(), hands.state(), ScriptedRelay::start());
        let replaced = || party.host.take_key_package_replaced();
        assert_eq!(replaced(), None);
        publishing_to(&party, &[&relay]);
        provisioned(&party).await;
        foreground_pass(&party, &state).await;
        assert_eq!(key_packages_on(&relay).len(), 1, "premise: the first");
        assert_eq!(replaced(), Some(Replacement::Unconsumed));
        assert_eq!(replaced(), None, "told twice");

        // A replacement signed and not sent, and a Welcome made for it.
        let relays = [relay.url().to_owned()];
        let minted = build_kp_maintenance_events(&party.host, &party.keys, &relays, None, None)
            .await
            .expect("minted");
        assert!(joins(&party, &state, &invited(&party, &minted.event).await).await);
        assert_eq!(replaced(), None, "replaced before a relay took it");

        // MDK tries a replacement no relay took again 30 s later.
        hands.to(hands.wall.now_secs() + 30);
        foreground_pass(&party, &state).await;
        assert_eq!(
            key_packages_on(&relay).last().map(|event| event.id),
            Some(minted.event.id),
            "premise: the consumed package was published"
        );
        assert_eq!(replaced(), Some(Replacement::Consumed));
        assert!(Replacement::Consumed.consumed() && !Replacement::Unconsumed.consumed());

        // MDK owes a consumed package a replacement in turn.
        hands.to(hands.wall.now_secs() + 60);
        foreground_pass(&party, &state).await;
        assert_eq!(key_packages_on(&relay).len(), 3, "premise: replaced again");
        assert_eq!(replaced(), Some(Replacement::Unconsumed));

        // A pass whose replacement no relay takes leaves the current package
        // in place, and tells nothing.
        relay.on_publish(|_| Verdict::Refuse("blocked: no".to_owned()));
        let offers = relay.offers();
        let refresh = record(&party)
            .await
            .and_then(|record| record.refresh_at)
            .expect("a refresh time");
        hands.to(refresh.0);
        foreground_pass(&party, &state).await;
        assert!(
            relay.offers() > offers,
            "premise: a replacement was offered"
        );
        assert_eq!(replaced(), None);
    }

    /// A pass that fails after it made a package current still says so.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_pass_failing_after_it_made_a_package_current_still_tells_it() {
        use crate::nostr::mls::storage::{set_table_read_fault_for_test, StorageConfig};

        let hands = Hands::new();
        let (party, state, relay) = (hands.party(), hands.state(), ScriptedRelay::start());
        publishing_to(&party, &[&relay]);
        provisioned(&party).await;
        let key = StorageConfig::test_sqlcipher_key().expect("the test key");
        let fault = |on: bool| {
            set_table_read_fault_for_test(
                &party.db_path(),
                &key,
                "cgka_maintenance_obligations",
                on,
            )
            .expect("the fault is set or cleared");
        };
        let mut drive = party.host.drive().await.expect("a hold");
        fault(true);
        let ran = drive.run_maintenance(&state).await;
        fault(false);
        drop(drive);
        assert!(ran.is_err(), "premise: the pass failed");
        assert_eq!(
            key_packages_on(&relay).len(),
            1,
            "premise: after publishing"
        );
        let replaced = || party.host.take_key_package_replaced();
        assert_eq!(replaced(), Some(Replacement::Unconsumed));
        assert_eq!(replaced(), None, "told twice");
    }

    /// What a pass made current is told against the package before it, and
    /// not at all when that could not be read: a package already current
    /// would read as a replacement.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_pass_whose_package_before_it_was_unread_tells_nothing() {
        let hands = Hands::new();
        let (party, state, relay) = (hands.party(), hands.state(), ScriptedRelay::start());
        publishing_to(&party, &[&relay]);
        provisioned(&party).await;
        foreground_pass(&party, &state).await;
        let replaced = || party.host.take_key_package_replaced();
        assert_eq!(replaced(), Some(Replacement::Unconsumed), "premise");
        let drive = party.host.drive().await.expect("a hold");
        let current = drive.package_before_pass();
        assert!(current.as_ref().is_ok_and(Option::is_some), "premise");
        drive.note_pass_replaced(current);
        assert_eq!(replaced(), None, "the package already current");
        let unread = cgka_traits::storage::StorageError::Backend("unread".to_owned());
        drive.note_pass_replaced(Err(cgka_traits::EngineError::Storage(unread).into()));
        assert_eq!(replaced(), None, "unread before the pass");
        drive.note_pass_replaced(Ok(None));
        drop(drive);
        assert_eq!(
            replaced(),
            Some(Replacement::Unconsumed),
            "premise: a first"
        );
    }

    /// Of the replacements nobody asked about in between, an unconsumed one
    /// is the one told: it ends a wait a consumed one does not.
    #[test]
    fn of_replacements_not_yet_asked_about_an_unconsumed_one_is_told() {
        use Replacement::{Consumed, Unconsumed};
        for (passes, told) in [
            ([Unconsumed, Consumed], Unconsumed),
            ([Consumed, Unconsumed], Unconsumed),
            ([Consumed, Consumed], Consumed),
        ] {
            let marks = MaintenanceMarks::default();
            for replacement in passes {
                marks.note_replaced(replacement);
            }
            assert_eq!(locked(&marks.key_package_replaced).take(), Some(told));
        }
    }

    /// The test mint signs a package of the host's account into its slot and
    /// sends it nowhere.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_test_mint_signs_into_the_slot_and_sends_nothing() {
        let party = Party::open();
        let relay = ScriptedRelay::start();
        let relays = vec![relay.url().to_owned()];
        let slot = key_packages::mint_slot_id();
        let minted =
            build_kp_maintenance_events(&party.host, &party.keys, &relays, Some(&slot), None)
                .await
                .expect("minted");
        assert_eq!(minted.event.kind.as_u16(), 30443);
        assert_eq!(minted.event.pubkey, party.keys.public_key());
        minted.event.verify().expect("signed");
        assert_eq!(minted.d_tag, slot);
        assert!(minted
            .event
            .tags
            .iter()
            .any(|tag| tag.clone().to_vec() == ["d".to_owned(), slot.clone()]));
        assert_eq!((relay.offers(), relay.connections()), (0, 0));
        crate::assert_debug_redacted!(
            minted,
            "MintedKeyPackage",
            &[&slot, &minted.event.id.to_hex()]
        );

        let stamped = i64::try_from(minted.event.created_at.as_secs()).expect("a stamp");
        assert!(build_kp_maintenance_events(
            &party.host,
            &party.keys,
            &relays,
            Some(&slot),
            Some(stamped)
        )
        .await
        .is_err());
        assert!(build_kp_maintenance_events(
            &party.host,
            &party.keys,
            &relays,
            Some(&key_packages::mint_slot_id()),
            None
        )
        .await
        .is_err());
        let stranger = nostr::prelude::Keys::generate();
        assert!(
            build_kp_maintenance_events(&party.host, &stranger, &relays, None, None)
                .await
                .is_err()
        );
        assert_eq!((relay.offers(), relay.connections()), (0, 0));
    }
}
