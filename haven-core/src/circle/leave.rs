//! Leave-circle planning (pure decision logic).
//!
//! Separates the "what to do" decision from the "do it" side effects in
//! [`CircleManager::leave_circle`]. A [`LeavePlan`] is the complete description
//! of how a given user should exit a given MLS group — the manager reads the
//! plan and then executes the matching sequence of MDK commits and relay
//! publishes.
//!
//! # Why a dedicated planning step
//!
//! The admin-leave path has multiple failure modes (sole admin with members,
//! sole member, orphaned MDK state) that each require a different sequence of
//! protocol steps. Embedding that branching inside the execution path made the
//! previous implementation rely on MDK error-message string matching. Planning
//! first, executing second makes the branching explicit and unit-testable.
//!
//! # Privacy
//!
//! [`LeavePlan`]'s `Debug` impl replaces the successor's public key with a
//! per-process [`log_alias`] handle, so a log line can say "the same peer as
//! that other line" and nothing more: a prefix of a key would still be the key.

use std::collections::BTreeSet;

use nostr::prelude::PublicKey;

use super::error::{CircleError, Result};
use crate::log_alias::{self, PeerPubkey};
use crate::nostr::mls::types::GroupId;
use crate::nostr::mls::{GroupReads, Standing};

/// Planned exit strategy for a single user leaving a single circle.
pub enum LeavePlan {
    /// Caller is a non-admin member — MDK's leave directly
    /// (`SendIntent::Leave`).
    NonAdmin,
    /// Caller is the sole admin and at least one non-self member exists —
    /// promote `successor`, then MDK's step-down-and-leave
    /// (`SendIntent::StepDownAndLeave`).
    AdminHandoff {
        /// Deterministically chosen member to receive admin rights.
        successor: PublicKey,
    },
    /// Caller is one of multiple admins — skip the promotion step and go
    /// straight to MDK's step-down-and-leave. Also the resume path after a
    /// successful promote whose step-down failed.
    AdminDemote,
    /// Caller is the sole remaining member — no one to hand off to. The
    /// group is abandoned: local state is cleaned up with no relay commit.
    Abandon,
    /// MDK has no record of the group (failed finalization or DB reset).
    /// Delete the orphaned local row and surface a non-error to the caller.
    OrphanLocalOnly,
}

impl std::fmt::Debug for LeavePlan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NonAdmin => f.write_str("NonAdmin"),
            Self::AdminHandoff { successor } => f
                .debug_struct("AdminHandoff")
                .field(
                    "successor",
                    &log_alias::peer(PeerPubkey(&successor.to_hex())),
                )
                .finish(),
            Self::AdminDemote => f.write_str("AdminDemote"),
            Self::Abandon => f.write_str("Abandon"),
            Self::OrphanLocalOnly => f.write_str("OrphanLocalOnly"),
        }
    }
}

/// Chooses the [`LeavePlan`] for `self_pubkey` leaving `group_id`, from one
/// look at the session's circles (`groups`): a plan takes no hold.
///
/// Maps the engine's `SelfRemove` admin gating (`AdminCannotSelfRemove` /
/// `AdminDepletion`) onto Haven's leave state machine: an admin must first
/// exit the admin set (self-demote, handing off if they are the sole admin)
/// before the engine will accept their `SendIntent::Leave`.
///
/// # Errors
///
/// Returns [`CircleError::Mls`] when the session holds the circle and cannot
/// read it. A circle it does not answer for — never seen, or set aside at
/// the open — maps to [`LeavePlan::OrphanLocalOnly`].
pub fn plan_leave(
    groups: &GroupReads<'_>,
    group_id: &GroupId,
    self_pubkey: &PublicKey,
) -> Result<LeavePlan> {
    if !on_the_wire(groups.view(group_id).map(|view| view.standing))? {
        return Ok(LeavePlan::OrphanLocalOnly);
    }

    // Admins are raw x-only pubkey bytes (Rule 4: never the MLS group id).
    let self_bytes = self_pubkey.to_bytes();
    let admins = groups
        .admin_pubkeys(group_id)
        .map_err(|e| CircleError::Mls(e.to_string()))?;

    if !admins.iter().any(|a| a == &self_bytes) {
        return Ok(LeavePlan::NonAdmin);
    }

    // Multiple admins — skip promotion and go straight to self-demote.
    // This is also the retry path when a prior handoff's promote succeeded
    // but demote failed: the successor is now an admin, so AdminDemote
    // resumes cleanly without re-promoting.
    if admins.len() > 1 {
        return Ok(LeavePlan::AdminDemote);
    }

    // Sole admin: pick a successor from the remaining roster (or Abandon if we
    // are the only member left).
    let members: BTreeSet<PublicKey> = groups
        .member_pubkeys(group_id)
        .map_err(|e| CircleError::Mls(e.to_string()))?
        .iter()
        .filter_map(|hex| PublicKey::from_hex(hex).ok())
        .collect();

    Ok(
        select_successor(&members, self_pubkey).map_or(LeavePlan::Abandon, |successor| {
            LeavePlan::AdminHandoff { successor }
        }),
    )
}

const UNREAD: &str = "the circle could not be read";

/// Whether a circle of this standing has anything to leave on the wire. One
/// the session holds and cannot read has no answer: read as nothing to
/// leave, its row would be deleted while the circle still lists this device.
fn on_the_wire(standing: Option<Standing>) -> Result<bool> {
    match standing {
        None | Some(Standing::Quarantined) => Ok(false),
        Some(Standing::Unread) => Err(CircleError::Mls(UNREAD.to_owned())),
        Some(Standing::Live) => Ok(true),
    }
}

/// Deterministically selects the lexicographically-smallest non-self member.
///
/// The leaving admin and every observer evaluating the same membership view
/// must agree on the same successor. Using the smallest byte-order pubkey
/// gives all nodes the same answer from public group state, so the resulting
/// handoff commit lands in the same epoch for everyone.
///
/// Observers that temporarily disagree on the member set (concurrent admin
/// leaves, a member add landing between two clients' fetch cycles) can still
/// propose different successors in the short term. MDK resolves that through
/// standard MLS commit conflict handling — losing commits retry against the
/// new epoch — so the group is **eventually consistent** after one full
/// observe → commit → retry cycle, not divergence-free in the instant.
#[must_use]
pub fn select_successor(
    members: &BTreeSet<PublicKey>,
    self_pubkey: &PublicKey,
) -> Option<PublicKey> {
    members.iter().find(|m| *m != self_pubkey).copied()
}

#[cfg(test)]
mod tests {
    use nostr::prelude::ToBech32;

    use super::*;

    fn sorted_pks(n: usize) -> Vec<PublicKey> {
        let mut keys: Vec<PublicKey> = (0..n)
            .map(|_| nostr::prelude::Keys::generate().public_key())
            .collect();
        keys.sort();
        keys
    }

    #[test]
    fn a_circle_the_session_cannot_read_has_no_plan() {
        assert!(matches!(on_the_wire(Some(Standing::Live)), Ok(true)));
        assert!(matches!(on_the_wire(None), Ok(false)));
        assert!(matches!(
            on_the_wire(Some(Standing::Quarantined)),
            Ok(false)
        ));
        let Err(CircleError::Mls(said)) = on_the_wire(Some(Standing::Unread)) else {
            panic!("a circle that could not be read was given a plan");
        };
        assert_eq!(said, UNREAD);
    }

    #[test]
    fn select_successor_picks_lex_smallest_non_self() {
        let keys = sorted_pks(3);
        let members: BTreeSet<_> = keys.iter().copied().collect();

        // Self is the middle member — expect the smallest member as successor.
        let successor = select_successor(&members, &keys[1]).expect("successor");
        assert_eq!(successor, keys[0]);
    }

    #[test]
    fn select_successor_excludes_self_even_if_lex_smallest() {
        let keys = sorted_pks(3);
        let members: BTreeSet<_> = keys.iter().copied().collect();

        // Self is the smallest member — expect the next one up.
        let successor = select_successor(&members, &keys[0]).expect("successor");
        assert_eq!(successor, keys[1]);
    }

    #[test]
    fn select_successor_returns_none_when_alone() {
        let self_key = nostr::prelude::Keys::generate().public_key();
        let mut members = BTreeSet::new();
        members.insert(self_key);
        assert!(select_successor(&members, &self_key).is_none());
    }

    #[test]
    fn select_successor_returns_none_for_empty_membership() {
        let self_key = nostr::prelude::Keys::generate().public_key();
        let members = BTreeSet::new();
        assert!(select_successor(&members, &self_key).is_none());
    }

    #[test]
    fn leave_plan_debug_redacts_successor_pubkey() {
        let keys = sorted_pks(2);
        let plan = LeavePlan::AdminHandoff { successor: keys[0] };
        let full_hex = keys[0].to_hex();
        crate::assert_debug_redacted!(
            &plan,
            "LeavePlan",
            marker = "AdminHandoff",
            &[&full_hex, &keys[0].to_bech32().expect("npub renders")]
        );
        let debug_str = format!("{plan:?}");
        assert!(debug_str.contains("peer#"), "{debug_str}");
    }

    #[test]
    fn debug_impl_simple_variants() {
        assert_eq!(format!("{:?}", LeavePlan::NonAdmin), "NonAdmin");
        assert_eq!(format!("{:?}", LeavePlan::AdminDemote), "AdminDemote");
        assert_eq!(format!("{:?}", LeavePlan::Abandon), "Abandon");
        assert_eq!(
            format!("{:?}", LeavePlan::OrphanLocalOnly),
            "OrphanLocalOnly"
        );
    }
}
