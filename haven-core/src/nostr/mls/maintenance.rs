//! MDK's maintenance pass on the session host, and the marks it reads: which
//! circles this session has caught up with, and when the runtime last had
//! work.
//!
//! A pass runs in a hold that may send, foreground or permitted background,
//! and authors no self-update for a circle this session has not caught up
//! with or that the epoch-stall detector holds. Expired `KeyPackage` private
//! material is deleted at the start of every hold, whatever it may send.

use std::collections::HashSet;
use std::sync::{Mutex as StdMutex, MutexGuard, PoisonError};
use std::time::Duration;

use cgka_traits::maintenance::KeyPackageLifecycleState;
use cgka_traits::storage::MaintenanceStorage;
use cgka_traits::Timestamp;
use marmot_session::{AccountResult, ForeignSlotOutcome, MaintenanceDue};

use super::host::{Drive, Receive, Runtime, SessionHost};
use super::key_packages::{self, KeyPackageState, SlotRead};
use super::receive::ReceiveState;
use super::types::{AccountDeviceEffects, GroupId};
use crate::nostr::error::NostrError;

/// How long after a run owed work, and a stored time that run saw, are tried
/// again: MDK's worker's spacing.
const OWED_RETRY: Duration = Duration::from_secs(15);

/// A held circle's hold ends when its catch-up completes or its stall clears,
/// each of which starts a drive of its own, never at an instant.
const HOLD_HAS_NO_CLOCK_END: Timestamp = Timestamp(u64::MAX);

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
        let status = self.reading().await?.key_package_maintenance_status();
        status
            .map(|record| KeyPackageState::of(record.as_ref()))
            .map_err(|_| NostrError::MdkError(UNRECORDED))
    }

    /// How long until a pass has work, from the runtime's own schedule; `None`
    /// when nothing is scheduled. Arms no timer. A hold that may not send
    /// counts as a run, as MDK's worker counts a gated one, so a timer armed
    /// from this never fires back to back; one is armed only where a hold can
    /// make a pass.
    pub async fn maintenance_wait_ms(&self, state: &ReceiveState) -> Option<u64> {
        let rt = self.reading().await.ok()?;
        let groups = rt.live_group_ids().ok()?;
        let due = due_or_owed(rt.maintenance_due(&held_until(&self.held(state, &groups))));
        let now = rt.wall_clock_now();
        drop(rt);
        let wait = wait_for(due, now, *locked(&self.marks().last_run), self.uptime())?;
        Some(u64::try_from(wait.as_millis()).unwrap_or(u64::MAX))
    }

    fn note_run(&self, wall: Timestamp) {
        *locked(&self.marks().last_run) = Some(Run {
            uptime: self.uptime(),
            wall,
        });
    }

    /// Of `groups`, those a pass authors no self-update for: not caught up in
    /// this session, or held behind a stall.
    fn held(&self, state: &ReceiveState, groups: &[GroupId]) -> Vec<GroupId> {
        let caught_up = locked(&self.marks().caught_up);
        let mut held: Vec<GroupId> = groups
            .iter()
            .filter(|group| !caught_up.contains(*group))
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
        let held = host.held(state, &groups);
        if !self.pass_due(&held, now) {
            return Ok(AccountDeviceEffects::default());
        }
        host.note_run(now);
        let Some(permit) = host.gate().open_for_pass() else {
            return Ok(AccountDeviceEffects::default());
        };
        let ran = self.run_due_maintenance_holding(&held).await;
        drop(permit);
        let effects = ran.map_err(|_| NostrError::MdkError(PASS_FAILED))?;
        state.fold(self, host, &effects);
        crate::nostr::mls::fold_effects(self, host, &effects);
        Ok(effects)
    }

    /// The maintenance that is due, authoring nothing for a circle this
    /// session has not caught up with or that stalls ([`SessionHost::held`],
    /// as [`Self::run_maintenance`] holds): a self-update made from an epoch
    /// the circle has moved past forks it. Nothing is folded here.
    ///
    /// # Errors
    ///
    /// When the circles cannot be listed, run nothing; otherwise MDK's.
    pub async fn run_due_maintenance(
        &mut self,
        state: &ReceiveState,
    ) -> AccountResult<AccountDeviceEffects> {
        let groups = self.live_group_ids()?;
        let held = self.host().held(state, &groups);
        self.run_due_maintenance_holding(&held).await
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

    /// Whether the runtime has work at `now` ([`wait_for`]).
    fn pass_due(&self, held: &[GroupId], now: Timestamp) -> bool {
        let host = self.host();
        let due = due_or_owed(self.maintenance_due(&held_until(held)));
        let last = *locked(&host.marks().last_run);
        wait_for(due, now, last, host.uptime()) == Some(Duration::ZERO)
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
    /// This hold, once it has deleted the `KeyPackage` private material MDK
    /// judges expired, sending nothing, when a read of the record finds any:
    /// every hold makes this call first, whatever it may send. What fails is
    /// tried at the next hold.
    pub(super) fn swept(mut self) -> Self {
        let now = self.wall_clock_now();
        let expired = self
            .host()
            .store()
            .list_key_package_lifecycles()
            .is_ok_and(|records| records.iter().any(|(_, record)| has_expired(record, now)));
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
        a_circle_bob_joined, found, Beside, Clocks, HandUptime, Party,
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
                convergence: None,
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

    /// The `KeyPackage` record overwritten with bytes no reader decodes, on
    /// a connection of its own, while `party`'s session stays open.
    fn record_unreadable(party: &Party) {
        crate::sqlcipher_init::ensure().expect("SQLite");
        let key = super::super::storage::StorageConfig::test_sqlcipher_key().expect("the key");
        let conn = rusqlite::Connection::open(party.db_path()).expect("opened");
        conn.pragma_update(None, "cipher_compatibility", 4_i64)
            .expect("compatible");
        conn.pragma_update(None, "key", key.as_secret_str())
            .expect("keyed");
        let changed = conn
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
