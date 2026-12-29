//! What the UI reads about circles, served from the host's snapshot.
//!
//! Nothing here takes the session lock or awaits: a read returns what the
//! runtime held when a hold last wrote the snapshot, at its end or when it
//! read the snapshot again itself, however long a hold in progress lasts.

use std::sync::{Arc, PoisonError, RwLockReadGuard};

use super::host::{CircleView, SessionHost, Snapshot, Standing};
use super::retention::bounded_retention_secs;
use super::types::{GroupId, MlsGroup};
use crate::nostr::error::{NostrError, Result};

/// The code a read answers with for a circle the session does not hold.
const UNKNOWN_GROUP: &str = "unknown_group";

/// Where a circle's own latest commit stands in the session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommitStanding {
    /// No commit of this device's is staged.
    None,
    /// One is staged and its sending is recorded: it is awaiting its relays.
    Recorded,
    /// A removal is staged and nothing sends it
    /// ([`super::UnsentRemoval`]): no location is sealed until it is asked
    /// again and sent, or the circle moves past it.
    RemovalUnsent,
    /// One is staged with no record of its sending, so nothing sends it.
    StagedWithoutRecord,
}

/// Why the session hands out no hold at all; what every circle shows while
/// it lasts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionHeld {
    /// The open's pass over the store has not finished; each hold asked for
    /// tries it again.
    PassUnfinished,
    /// The pass's once-only steps ran after this session's runtime had read
    /// the store: only a session opened anew is handed a hold.
    UntilReopened,
}

/// The session's half of a circle's recovery card and send hold.
///
/// Haven's own facts — a stall, fetched input not yet taken in, a hold this
/// device placed — are kept beside the session and are not here.
///
/// Every fact but `quarantined` and `unread` reads `false` for a circle the
/// runtime does not answer for: a record it cannot read is no verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent facts the session reports, not states of one machine"
)]
pub struct EngineRecovery {
    /// The runtime set the circle aside at hydrate.
    pub quarantined: bool,
    /// The runtime does not answer for the circle and has not set it aside.
    pub unread: bool,
    /// The circle was disbanded.
    pub disbanded: bool,
    /// This device's copy was removed.
    pub removed: bool,
    /// The circle was replaced by a successor this device does not follow.
    pub reinitialized: bool,
    /// The circle is halted for good.
    pub unrecoverable: bool,
    /// A leave is in progress or owed another drive.
    pub leaving: bool,
    /// This device's own commit.
    pub commit: CommitStanding,
    /// A change of this device's was not delivered and is not yet told.
    pub changes_not_delivered: bool,
    /// The runtime holds input for the circle it has not taken in.
    pub stored_input: bool,
    /// The session hands out no hold, so nothing is sent or taken in for
    /// any circle.
    pub session_held: Option<SessionHeld>,
}

/// One consistent look at every circle: the snapshot, held for the length of
/// the closure [`SessionHost::read_groups`] runs.
pub struct GroupReads<'a> {
    snapshot: RwLockReadGuard<'a, Snapshot>,
    held: Option<SessionHeld>,
}

impl GroupReads<'_> {
    /// The circle's view, when the session holds the circle.
    #[must_use]
    pub fn view(&self, group: &GroupId) -> Option<&Arc<CircleView>> {
        self.snapshot.circles.get(group)
    }

    /// Why the session hands out no hold, if it does not.
    #[must_use]
    pub const fn session_held(&self) -> Option<SessionHeld> {
        self.held
    }

    /// The view of a circle the runtime answers for.
    fn live(&self, group: &GroupId) -> Option<&CircleView> {
        self.view(group)
            .map(Arc::as_ref)
            .filter(|view| view.standing == Standing::Live)
    }

    fn live_or_unknown(&self, group: &GroupId) -> Result<&CircleView> {
        self.live(group).ok_or(NostrError::MdkError(UNKNOWN_GROUP))
    }

    /// Every circle the runtime answers for.
    #[must_use]
    pub fn live_group_ids(&self) -> Vec<GroupId> {
        self.snapshot
            .circles
            .iter()
            .filter(|(_, view)| view.standing == Standing::Live)
            .map(|(group, _)| group.clone())
            .collect()
    }

    /// The circles the runtime set aside at hydrate.
    #[must_use]
    pub fn quarantined_group_ids(&self) -> Vec<GroupId> {
        self.snapshot.quarantined.clone()
    }

    /// The circles the runtime has not hydrated.
    #[must_use]
    pub fn unhydrated_group_ids(&self) -> Vec<GroupId> {
        self.snapshot.unhydrated.clone()
    }

    /// The record of a circle the runtime answers for.
    #[must_use]
    pub fn find_group(&self, group: &GroupId) -> Option<MlsGroup> {
        self.live(group).and_then(|view| view.record.clone())
    }

    /// The circle's record wherever it is held: the runtime's, or the stored
    /// one of a circle the runtime does not answer for.
    #[must_use]
    pub fn stored_record(&self, group: &GroupId) -> Option<MlsGroup> {
        self.view(group).and_then(|view| view.record.clone())
    }

    /// Whether the circle was disbanded.
    #[must_use]
    pub fn disbanded(&self, group: &GroupId) -> bool {
        self.live(group).is_some_and(|view| view.disbanded)
    }

    /// Whether this device was removed from the circle.
    #[must_use]
    pub fn removed(&self, group: &GroupId) -> bool {
        self.record_flag(group, |record| record.removed)
    }

    /// Whether the circle was replaced by a successor this device does not
    /// follow.
    #[must_use]
    pub fn reinitialized(&self, group: &GroupId) -> bool {
        self.record_flag(group, |record| record.reinitialized.is_some())
    }

    /// Whether the circle is halted for good; `None` for a circle the runtime
    /// does not answer for, which is not a verdict.
    #[must_use]
    pub fn unrecoverable(&self, group: &GroupId) -> Option<bool> {
        self.live(group)
            .and_then(|view| view.record.as_ref())
            .map(|record| record.unrecoverable)
    }

    fn record_flag(&self, group: &GroupId, flag: impl FnOnce(&MlsGroup) -> bool) -> bool {
        self.live(group)
            .and_then(|view| view.record.as_ref())
            .is_some_and(flag)
    }

    /// The circle's members, as hex pubkeys.
    ///
    /// # Errors
    ///
    /// The fixed code of the runtime's refusal, or of an unknown circle.
    pub fn member_pubkeys(&self, group: &GroupId) -> Result<Vec<String>> {
        self.live_or_unknown(group)?
            .members
            .clone()
            .map_err(NostrError::MdkError)
    }

    /// The circle's admins.
    ///
    /// # Errors
    ///
    /// As [`Self::member_pubkeys`].
    pub fn admin_pubkeys(&self, group: &GroupId) -> Result<Vec<[u8; 32]>> {
        self.live_or_unknown(group)?
            .admins
            .clone()
            .map_err(NostrError::MdkError)
    }

    /// The circle's epoch.
    ///
    /// # Errors
    ///
    /// As [`Self::member_pubkeys`].
    pub fn epoch(&self, group: &GroupId) -> Result<u64> {
        self.live_or_unknown(group)?
            .record
            .as_ref()
            .map(|record| record.epoch.0)
            .ok_or(NostrError::MdkError(UNKNOWN_GROUP))
    }

    /// The circle's `h` id and relays, from its routing component.
    ///
    /// # Errors
    ///
    /// As [`Self::member_pubkeys`].
    pub fn group_routing(&self, group: &GroupId) -> Result<([u8; 32], Vec<String>)> {
        self.live_or_unknown(group)?
            .routing
            .clone()
            .map_err(NostrError::MdkError)
    }

    /// The retention the circle declares (component 0x8005), `None` when it
    /// declares none or zero.
    ///
    /// # Errors
    ///
    /// As [`Self::member_pubkeys`].
    pub fn group_message_retention_secs(&self, group: &GroupId) -> Result<Option<u64>> {
        self.live_or_unknown(group)?
            .retention_secs
            .map_err(NostrError::MdkError)
    }

    /// How long a location this device sends to the circle is kept by its
    /// relays: the retention the circle declares, bounded by Haven's own
    /// window ([`bounded_retention_secs`]).
    ///
    /// # Errors
    ///
    /// As [`Self::member_pubkeys`]: a circle the runtime does not answer for
    /// cannot send, so it has no window to report.
    pub fn outgoing_location_expiry_secs(&self, group: &GroupId) -> Result<u64> {
        self.group_message_retention_secs(group)
            .map(bounded_retention_secs)
    }

    /// What the circle's recovery card and the hold on its sends are read
    /// from, as the session holds it; `None` for a circle it does not hold.
    #[must_use]
    pub fn recovery(&self, group: &GroupId) -> Option<EngineRecovery> {
        let view = self.view(group)?;
        let quarantined = view.standing == Standing::Quarantined;
        let live = view.standing == Standing::Live;
        let flag = |flag: fn(&MlsGroup) -> bool| live && view.record.as_ref().is_some_and(flag);
        Some(EngineRecovery {
            quarantined,
            unread: !live && !quarantined,
            disbanded: live && view.disbanded,
            removed: flag(|record| record.removed),
            reinitialized: flag(|record| record.reinitialized.is_some()),
            unrecoverable: flag(|record| record.unrecoverable),
            leaving: live && (view.leaving || view.leave_redrive_owed),
            commit: match (&view.pending_commit, view.removal_unsent, view.staged) {
                _ if !live => CommitStanding::None,
                (Some(_), _, _) => CommitStanding::Recorded,
                (None, true, _) => CommitStanding::RemovalUnsent,
                (None, false, true) => CommitStanding::StagedWithoutRecord,
                (None, false, false) => CommitStanding::None,
            },
            changes_not_delivered: live && view.changes_not_delivered,
            stored_input: live && view.stored_input,
            session_held: self.held,
        })
    }

    /// Whether `pubkey_hex` is on the circle's roster; `false` for a circle
    /// the runtime does not answer for.
    ///
    /// # Errors
    ///
    /// As [`Self::member_pubkeys`], for a circle it does answer for.
    pub fn still_a_member(&self, group: &GroupId, pubkey_hex: &str) -> Result<bool> {
        if self.live(group).is_none() {
            return Ok(false);
        }
        Ok(self
            .member_pubkeys(group)?
            .iter()
            .any(|member| member == pubkey_hex))
    }
}

impl SessionHost {
    /// Runs `read` over one consistent look at every circle.
    ///
    /// `read` must not end a hold, nor call this or [`Self::view`]: the
    /// snapshot's lock is held while it runs and is not re-entrant.
    pub fn read_groups<T>(&self, read: impl FnOnce(&GroupReads<'_>) -> T) -> T {
        read(&GroupReads {
            snapshot: self.snapshot.read().unwrap_or_else(PoisonError::into_inner),
            held: self.session_held(),
        })
    }

    /// The circle's view, when the session holds the circle.
    #[must_use]
    pub fn view(&self, group: &GroupId) -> Option<Arc<CircleView>> {
        self.read_groups(|groups| groups.view(group).cloned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::nostr::mls::host::tests::{found, Party};
    use crate::nostr::mls::storage::{
        delete_openmls_group_state_for_test, mark_group_removed_for_test,
        openmls_group_keys_for_test, set_group_unrecoverable_for_test, StorageConfig,
    };
    use crate::relay::scripted_relay::ScriptedRelay;

    #[tokio::test(flavor = "multi_thread")]
    async fn a_circle_is_read_as_live_again_at_the_next_open() {
        let alice = Party::open();
        let relay = ScriptedRelay::start();
        let circle = found(&alice, &[&relay], vec![]).await;
        let alice = alice.reopened();

        assert_eq!(alice.host.groups_at_open(), std::slice::from_ref(&circle));
        alice.host.read_groups(|groups| {
            assert_eq!(groups.live_group_ids(), std::slice::from_ref(&circle));
            assert!(groups.quarantined_group_ids().is_empty());
            assert!(groups.unhydrated_group_ids().is_empty());
            let record = groups.find_group(&circle).expect("the record");
            assert_eq!(groups.epoch(&circle).expect("the epoch"), record.epoch.0);
            assert_eq!(groups.unrecoverable(&circle), Some(false));
            assert!(!groups.disbanded(&circle));
            assert!(!groups.removed(&circle));
            assert!(!groups.reinitialized(&circle));
            assert!(groups
                .still_a_member(&circle, &alice.hex())
                .expect("the roster"));
        });
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_halted_circle_and_one_this_device_was_removed_from_are_read_as_such() {
        let alice = Party::open();
        let relay = ScriptedRelay::start();
        let circle = found(&alice, &[&relay], vec![]).await;
        let key = StorageConfig::test_sqlcipher_key().expect("the test key");
        let db = alice.db_path();

        let dir_keeper = alice.closed();
        set_group_unrecoverable_for_test(&db, &key, &circle, true).expect("the circle is halted");
        let alice = dir_keeper.opened();
        assert_eq!(
            alice
                .host
                .read_groups(|groups| groups.unrecoverable(&circle)),
            Some(true)
        );
        assert!(!alice.host.read_groups(|groups| groups.removed(&circle)));
        let recovery = alice
            .host
            .read_groups(|groups| groups.recovery(&circle))
            .expect("the circle is held");
        assert!(recovery.unrecoverable && !recovery.removed && !recovery.quarantined);

        let dir_keeper = alice.closed();
        mark_group_removed_for_test(&db, &key, &circle).expect("the circle is marked");
        let alice = dir_keeper.opened();
        assert!(alice.host.read_groups(|groups| groups.removed(&circle)));
        assert!(alice
            .host
            .read_groups(|groups| groups.recovery(&circle))
            .is_some_and(|recovery| recovery.removed));
    }

    /// A circle the runtime does not answer for keeps its stored record, and
    /// is nobody's roster: a read of it is not a verdict on the circle.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_circle_the_runtime_does_not_answer_for_keeps_its_record_and_gives_no_verdict() {
        let alice = Party::open();
        let relay = ScriptedRelay::start();
        let circle = found(&alice, &[&relay], vec![]).await;
        let key = StorageConfig::test_sqlcipher_key().expect("the test key");
        let db = alice.db_path();

        let dir_keeper = alice.closed();
        let state = openmls_group_keys_for_test(&db, &key).expect("the circle's MLS state");
        assert_eq!(state.len(), 1, "one circle is stored");
        assert!(delete_openmls_group_state_for_test(&db, &key, &state[0]).expect("deleted") > 0);
        let alice = dir_keeper.opened();

        let view = alice.host.view(&circle).expect("the stored circle is read");
        assert_ne!(view.standing, Standing::Live);
        alice.host.read_groups(|groups| {
            assert!(groups.live_group_ids().is_empty());
            assert!(
                groups.quarantined_group_ids().contains(&circle)
                    || groups.unhydrated_group_ids().contains(&circle)
            );
            assert!(groups.find_group(&circle).is_none());
            assert!(groups.stored_record(&circle).is_some());
            assert_eq!(groups.unrecoverable(&circle), None);
            assert!(!groups.disbanded(&circle));
            assert!(!groups.removed(&circle));
            assert!(groups.member_pubkeys(&circle).is_err());
            assert!(groups.admin_pubkeys(&circle).is_err());
            assert!(groups.group_routing(&circle).is_err());
            assert!(groups.group_message_retention_secs(&circle).is_err());
            assert!(groups.epoch(&circle).is_err());
            assert!(!groups
                .still_a_member(&circle, &alice.hex())
                .expect("no roster is no membership"));
            assert!(groups.outgoing_location_expiry_secs(&circle).is_err());
            let recovery = groups.recovery(&circle).expect("the stored circle");
            assert!(recovery.quarantined || recovery.unread);
            assert_eq!(
                recovery,
                EngineRecovery {
                    quarantined: recovery.quarantined,
                    unread: recovery.unread,
                    disbanded: false,
                    removed: false,
                    reinitialized: false,
                    unrecoverable: false,
                    leaving: false,
                    commit: CommitStanding::None,
                    changes_not_delivered: false,
                    stored_input: false,
                    session_held: None,
                },
                "a circle the runtime does not answer for was given a verdict"
            );
        });
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_circle_the_session_does_not_hold_has_no_window_and_no_recovery() {
        let alice = Party::open();
        let unknown = GroupId::new(vec![4, 5, 6]);
        alice.host.read_groups(|groups| {
            assert!(groups.outgoing_location_expiry_secs(&unknown).is_err());
            assert!(groups.recovery(&unknown).is_none());
        });
    }

    /// A view whose every fact the session could report is set.
    fn everything_set(standing: Standing, staged: bool) -> CircleView {
        CircleView {
            standing,
            record: None,
            disbanded: true,
            members: Err(UNKNOWN_GROUP),
            admins: Err(UNKNOWN_GROUP),
            routing: Err(UNKNOWN_GROUP),
            retention_secs: Err(UNKNOWN_GROUP),
            pending_commit: None,
            staged,
            stable: !staged,
            removal_unsent: false,
            changes_not_delivered: true,
            leaving: true,
            leave_redrive_owed: true,
            stored_input: true,
        }
    }

    /// A commit staged with no record of its sending is told as such, and a
    /// circle the runtime does not answer for is told as unread or set aside
    /// with no other verdict, whatever its last view held.
    #[test]
    fn a_commit_staged_with_no_record_is_told_and_a_circle_not_read_gets_no_verdict() {
        let (staged, unread, set_aside) = (
            GroupId::new(vec![1]),
            GroupId::new(vec![2]),
            GroupId::new(vec![3]),
        );
        let mut snapshot = Snapshot::default();
        for (group, view) in [
            (&staged, everything_set(Standing::Live, true)),
            (&unread, everything_set(Standing::Unread, true)),
            (&set_aside, everything_set(Standing::Quarantined, true)),
        ] {
            snapshot.circles.insert(group.clone(), Arc::new(view));
        }
        let snapshot = std::sync::RwLock::new(snapshot);
        let reads = GroupReads {
            snapshot: snapshot.read().unwrap_or_else(PoisonError::into_inner),
            held: None,
        };

        let live = reads.recovery(&staged).expect("the circle is held");
        assert_eq!(live.commit, CommitStanding::StagedWithoutRecord);
        assert!(live.disbanded && live.leaving && live.stored_input && live.changes_not_delivered);
        assert!(!live.unread && !live.quarantined);

        let none = EngineRecovery {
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
        };
        assert_eq!(
            reads.recovery(&unread),
            Some(EngineRecovery {
                unread: true,
                ..none
            })
        );
        assert_eq!(
            reads.recovery(&set_aside),
            Some(EngineRecovery {
                quarantined: true,
                ..none
            })
        );
        drop(reads);
    }

    /// An unsent removal is told before a commit staged with no record, and
    /// a session that hands out no hold is told for every circle it holds.
    #[test]
    fn an_unsent_removal_and_a_held_session_are_told_for_what_they_hold() {
        let (removing, unread) = (GroupId::new(vec![1]), GroupId::new(vec![2]));
        let mut snapshot = Snapshot::default();
        let mut view = everything_set(Standing::Live, true);
        view.removal_unsent = true;
        snapshot.circles.insert(removing.clone(), Arc::new(view));
        let mut view = everything_set(Standing::Unread, true);
        view.removal_unsent = true;
        snapshot.circles.insert(unread.clone(), Arc::new(view));
        let snapshot = std::sync::RwLock::new(snapshot);

        for held in [
            None,
            Some(SessionHeld::PassUnfinished),
            Some(SessionHeld::UntilReopened),
        ] {
            let reads = GroupReads {
                snapshot: snapshot.read().unwrap_or_else(PoisonError::into_inner),
                held,
            };
            assert_eq!(reads.session_held(), held);
            let live = reads.recovery(&removing).expect("the circle is held");
            assert_eq!(live.commit, CommitStanding::RemovalUnsent);
            assert_eq!(live.session_held, held);
            let not_read = reads.recovery(&unread).expect("the circle is held");
            assert_eq!(not_read.commit, CommitStanding::None);
            assert_eq!(not_read.session_held, held);
            drop(reads);
        }
    }

    /// A location is sealed under Haven's own window when the circle declares
    /// none or a longer one, and under the circle's when it is shorter.
    #[test]
    fn the_window_a_location_is_sealed_under_is_bounded_whatever_the_circle_declares() {
        let mut snapshot = Snapshot::default();
        let declared = [(None, 228), (Some(86_400), 228), (Some(60), 60)];
        for (at, (window, _)) in (0_u8..).zip(declared) {
            let mut view = everything_set(Standing::Live, false);
            view.retention_secs = Ok(window);
            snapshot
                .circles
                .insert(GroupId::new(vec![at]), Arc::new(view));
        }
        let snapshot = std::sync::RwLock::new(snapshot);
        let reads = GroupReads {
            snapshot: snapshot.read().unwrap_or_else(PoisonError::into_inner),
            held: None,
        };
        for (at, (_, sealed)) in (0_u8..).zip(declared) {
            assert_eq!(
                reads
                    .outgoing_location_expiry_secs(&GroupId::new(vec![at]))
                    .expect("a live circle"),
                sealed
            );
        }
        drop(reads);
    }
}
