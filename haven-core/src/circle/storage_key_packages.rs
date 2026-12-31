//! The `KeyPackage` facts that are Haven's own.
//!
//! The `KeyPackage` this device tracks — its slot, its bytes, the signed
//! event a relay acknowledged — lives in MDK's lifecycle record
//! ([`crate::nostr::mls::SessionHost::key_package_state`]), not here. What
//! stays in `circles-v2.db` is what MDK has no notion of: whether an
//! invitation is being held for the user's answer, and whether a relay took a
//! new package that no tick has told of yet.

// Single-shot SQLite ops naturally hold the lock to completion; the parent
// module already disables this lint at the file level for storage.rs.
#![allow(clippy::significant_drop_tightening)]

use rusqlite::{params, OptionalExtension};

use super::error::{CircleError, Result};
use super::storage::CircleStorage;

/// The Marmot `KeyPackage` event kind (NIP-33 addressable, single kind).
pub const KEY_PACKAGE_KIND: u16 = 30443;

/// `user_settings` key recording that an invitation was held and not every
/// held invitation has been answered since.
///
/// The held invitations themselves live in memory only; this survives a
/// restart, when they are gone until the next poll finds them again.
pub const KP_HELD_INVITATION_KEY: &str = "kp_held_invitation_outstanding_v1";

/// `user_settings` key recording that a relay took a new `KeyPackage` no
/// tick has told of yet. Stored, because the session that meets it can be
/// another isolate's than the one that asks
/// (tracker `T-KP-FIRST-CLOCK`).
const KP_NEWLY_ACCEPTED_KEY: &str = "kp_newly_accepted_v1";

/// `user_settings` key under which an earlier build counted how long a
/// consumed `KeyPackage`'s replacement waited for a held invitation. MDK
/// owns the replacement now; the row is deleted at the open.
const RETIRED_CONSUMED_HOLD_KEY: &str = "kp_consumed_hold_since_v1";

impl CircleStorage {
    /// Deletes the row an earlier build kept for its consumed-package hold;
    /// nothing reads it any more.
    ///
    /// # Errors
    ///
    /// Returns a database error on failure.
    pub fn delete_retired_key_package_hold(&self) -> Result<()> {
        let conn = self
            .conn()
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        conn.execute(
            "DELETE FROM user_settings WHERE key = ?1",
            params![RETIRED_CONSUMED_HOLD_KEY],
        )?;
        Ok(())
    }

    /// Records that a relay took a new `KeyPackage` of this device's.
    ///
    /// # Errors
    ///
    /// Returns a database error on failure.
    pub fn note_key_package_accepted(&self) -> Result<()> {
        self.conn()
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?
            .execute(
                "INSERT OR REPLACE INTO user_settings (key, value) VALUES (?1, '1')",
                params![KP_NEWLY_ACCEPTED_KEY],
            )?;
        Ok(())
    }

    /// Whether [`Self::note_key_package_accepted`] was called since this was
    /// last asked.
    ///
    /// # Errors
    ///
    /// Returns a database error on failure.
    pub fn take_key_package_accepted(&self) -> Result<bool> {
        let deleted = self
            .conn()
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?
            .execute(
                "DELETE FROM user_settings WHERE key = ?1",
                params![KP_NEWLY_ACCEPTED_KEY],
            )?;
        Ok(deleted > 0)
    }

    /// Whether an invitation was held that the user has not answered.
    ///
    /// # Errors
    ///
    /// Returns a database error on failure.
    pub fn held_invitation_outstanding(&self) -> Result<bool> {
        Ok(self.held_invitation_count()? > 0)
    }

    /// How many invitations were held unanswered at the last write. A
    /// value this build cannot read counts as one.
    ///
    /// # Errors
    ///
    /// Returns a database error on failure.
    pub fn held_invitation_count(&self) -> Result<usize> {
        let conn = self
            .conn()
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        let raw: Option<String> = conn
            .query_row(
                "SELECT value FROM user_settings WHERE key = ?1",
                params![KP_HELD_INVITATION_KEY],
                |r| r.get::<_, String>(0),
            )
            .optional()?;
        Ok(raw.map_or(0, |value| value.parse().unwrap_or(1)))
    }

    /// Records how many invitations are held unanswered; none clears it.
    ///
    /// # Errors
    ///
    /// Returns a database error on failure.
    pub fn set_held_invitation_count(&self, held: usize) -> Result<()> {
        if held == 0 {
            return self.set_held_invitation_outstanding(false);
        }
        let conn = self
            .conn()
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        conn.execute(
            "INSERT OR REPLACE INTO user_settings (key, value) VALUES (?1, ?2)",
            params![KP_HELD_INVITATION_KEY, held.to_string()],
        )?;
        Ok(())
    }

    /// Records whether an unanswered held invitation is outstanding.
    ///
    /// # Errors
    ///
    /// Returns a database error on failure.
    pub fn set_held_invitation_outstanding(&self, outstanding: bool) -> Result<()> {
        let conn = self
            .conn()
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        if outstanding {
            conn.execute(
                "INSERT OR REPLACE INTO user_settings (key, value) VALUES (?1, '1')",
                params![KP_HELD_INVITATION_KEY],
            )?;
        } else {
            conn.execute(
                "DELETE FROM user_settings WHERE key = ?1",
                params![KP_HELD_INVITATION_KEY],
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn held_invitation_marker_defaults_false_sets_and_clears() {
        let storage = CircleStorage::in_memory().expect("in_memory");
        assert!(!storage.held_invitation_outstanding().expect("default"));
        storage.set_held_invitation_outstanding(true).expect("set");
        assert!(storage.held_invitation_outstanding().expect("set"));
        storage
            .set_held_invitation_outstanding(false)
            .expect("clear");
        assert!(!storage.held_invitation_outstanding().expect("cleared"));
    }

    /// The retired hold's row, whatever an earlier build left in it, is
    /// deleted, and nothing else is.
    #[test]
    fn the_retired_hold_row_is_deleted_and_the_other_markers_kept() {
        // The key an earlier build wrote, spelled out: the row is theirs.
        const EARLIER_BUILDS_KEY: &str = "kp_consumed_hold_since_v1";
        let storage = CircleStorage::in_memory().expect("in_memory");
        storage
            .delete_retired_key_package_hold()
            .expect("nothing to delete");
        storage.set_held_invitation_count(2).expect("held");
        for left in ["1700000123", "18446744073709551615", "soon"] {
            storage
                .conn()
                .lock()
                .expect("lock")
                .execute(
                    "INSERT OR REPLACE INTO user_settings (key, value) VALUES (?1, ?2)",
                    params![EARLIER_BUILDS_KEY, left],
                )
                .expect("planted");
            storage.delete_retired_key_package_hold().expect("deleted");
            let kept: Option<String> = storage
                .conn()
                .lock()
                .expect("lock")
                .query_row(
                    "SELECT value FROM user_settings WHERE key = ?1",
                    params![EARLIER_BUILDS_KEY],
                    |r| r.get(0),
                )
                .optional()
                .expect("read");
            assert_eq!(kept, None, "{left:?}");
        }
        assert_eq!(storage.held_invitation_count().expect("kept"), 2);
    }
}
