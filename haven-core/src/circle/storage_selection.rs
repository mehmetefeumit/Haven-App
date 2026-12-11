//! The circle the user last selected, on `circles-v2.db` (the
//! `circle_selection` table in [`CircleStorage::initialize_schema`]).
//!
//! Restored at launch (owner decision D1), and kept nowhere but the encrypted
//! circle store: it names a circle. At most one row. No row is "never chosen",
//! a row with no id is the user's choice of no circle, and a row with an id is
//! that circle. The row ends with its circle's: a trigger on `circles`
//! deletes it, so no deletion path has to remember to.

#![allow(clippy::significant_drop_tightening)]

use rusqlite::{params, Connection, OptionalExtension};

use super::error::{CircleError, Result};
use super::storage::CircleStorage;
use crate::nostr::mls::types::{GroupId, GroupIdExt};

/// What the store holds of the user's circle selection.
#[derive(Clone, PartialEq, Eq)]
pub enum CircleSelection {
    /// Nothing was ever chosen, or the circle that was chosen is gone.
    NeverChosen,
    /// The user chose to have no circle selected.
    NoCircle,
    /// The circle with this MLS group id.
    Circle(GroupId),
}

/// The variant alone: the id names a circle (Security Rule 15).
impl std::fmt::Debug for CircleSelection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NeverChosen => "NeverChosen",
            Self::NoCircle => "NoCircle",
            Self::Circle(_) => "Circle(<redacted>)",
        })
    }
}

/// [`CircleStorage::circle_selection`] on `conn`.
pub(super) fn selection_in(conn: &Connection) -> rusqlite::Result<CircleSelection> {
    let row: Option<Option<Vec<u8>>> = conn
        .query_row(
            "SELECT mls_group_id FROM circle_selection WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .optional()?;
    Ok(match row {
        None => CircleSelection::NeverChosen,
        Some(None) => CircleSelection::NoCircle,
        Some(Some(id)) => CircleSelection::Circle(GroupId::from_slice(&id)),
    })
}

impl CircleStorage {
    /// The stored circle selection.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn circle_selection(&self) -> Result<CircleSelection> {
        let conn = self
            .conn()
            .lock()
            .map_err(|_| CircleError::Storage("Failed to acquire database lock".into()))?;
        Ok(selection_in(&conn)?)
    }

    /// Stores the user's selection: `Some` circle, or `None` for the choice
    /// of no circle. "Never chosen" is not something to store; only a
    /// selected circle's deletion returns to it.
    ///
    /// # Errors
    ///
    /// [`CircleError::NotFound`] when the id names no circle row, with
    /// nothing stored and the selection as it was; otherwise an error if the
    /// database operation fails.
    pub fn set_circle_selection(&self, circle: Option<&GroupId>) -> Result<()> {
        let conn = self
            .conn()
            .lock()
            .map_err(|_| CircleError::Storage("Failed to acquire database lock".into()))?;
        // One statement, so no deletion can fall between finding the circle
        // and storing its id.
        let stored = conn.execute(
            "INSERT INTO circle_selection (id, mls_group_id)
             SELECT 1, ?1 WHERE ?1 IS NULL OR EXISTS (SELECT 1 FROM circles WHERE mls_group_id = ?1)
             ON CONFLICT (id) DO UPDATE SET mls_group_id = excluded.mls_group_id",
            params![circle.map(GroupId::as_slice)],
        )?;
        if stored == 0 {
            return Err(CircleError::NotFound(
                "Circle not found: <redacted>".to_string(),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::circle::types::{Circle, CircleType};

    fn circle(byte: u8) -> Circle {
        Circle {
            mls_group_id: GroupId::from_slice(&[byte; 32]),
            nostr_group_id: [byte; 32],
            display_name: "Selection".to_string(),
            circle_type: CircleType::LocationSharing,
            relays: vec![],
            created_at: 1,
            updated_at: 1,
        }
    }

    fn storage_with(circles: &[u8]) -> CircleStorage {
        let storage = CircleStorage::in_memory().unwrap();
        for byte in circles {
            storage.save_circle(&circle(*byte)).unwrap();
        }
        storage
    }

    fn id(byte: u8) -> GroupId {
        GroupId::from_slice(&[byte; 32])
    }

    #[test]
    fn the_three_states_are_told_apart() {
        let storage = storage_with(&[1, 2]);
        assert_eq!(
            storage.circle_selection().unwrap(),
            CircleSelection::NeverChosen
        );

        storage.set_circle_selection(Some(&id(1))).unwrap();
        assert_eq!(
            storage.circle_selection().unwrap(),
            CircleSelection::Circle(id(1))
        );
        storage.set_circle_selection(Some(&id(2))).unwrap();
        assert_eq!(
            storage.circle_selection().unwrap(),
            CircleSelection::Circle(id(2))
        );

        storage.set_circle_selection(None).unwrap();
        assert_eq!(
            storage.circle_selection().unwrap(),
            CircleSelection::NoCircle,
            "deselecting is a choice, not a return to never having chosen"
        );
    }

    #[test]
    fn each_state_survives_a_reopen() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("circles.db");
        let key = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";
        let reopened = || CircleStorage::new(&path, Some(key)).unwrap();

        reopened().save_circle(&circle(1)).unwrap();
        assert_eq!(
            reopened().circle_selection().unwrap(),
            CircleSelection::NeverChosen
        );
        reopened().set_circle_selection(Some(&id(1))).unwrap();
        assert_eq!(
            reopened().circle_selection().unwrap(),
            CircleSelection::Circle(id(1))
        );
        reopened().set_circle_selection(None).unwrap();
        assert_eq!(
            reopened().circle_selection().unwrap(),
            CircleSelection::NoCircle
        );
    }

    #[test]
    fn an_id_that_names_no_circle_is_refused_and_nothing_is_stored() {
        let storage = storage_with(&[1]);
        assert!(matches!(
            storage.set_circle_selection(Some(&id(9))),
            Err(CircleError::NotFound(_))
        ));
        assert_eq!(
            storage.circle_selection().unwrap(),
            CircleSelection::NeverChosen
        );

        // A refusal leaves an earlier selection as it was.
        storage.set_circle_selection(Some(&id(1))).unwrap();
        assert!(matches!(
            storage.set_circle_selection(Some(&id(9))),
            Err(CircleError::NotFound(_))
        ));
        assert_eq!(
            storage.circle_selection().unwrap(),
            CircleSelection::Circle(id(1))
        );
    }

    #[test]
    fn deleting_the_selected_circle_returns_to_never_chosen() {
        for group_kept in [false, true] {
            let storage = storage_with(&[1, 2]);
            storage.set_circle_selection(Some(&id(1))).unwrap();

            // Another circle's deletion is not this one's.
            assert!(storage.delete_circle(&id(2)).unwrap());
            assert_eq!(
                storage.circle_selection().unwrap(),
                CircleSelection::Circle(id(1))
            );

            assert!(storage.delete_left_circle(&id(1), group_kept).unwrap());
            assert_eq!(
                storage.circle_selection().unwrap(),
                CircleSelection::NeverChosen
            );
        }
    }

    #[test]
    fn a_deletion_no_writer_of_this_crate_makes_still_ends_the_selection() {
        // The store's own rule, not a step of `delete_left_circle`: a
        // deletion path added later cannot leave a selection naming a
        // circle that is gone.
        let storage = storage_with(&[1]);
        storage.set_circle_selection(Some(&id(1))).unwrap();
        storage
            .conn()
            .lock()
            .unwrap()
            .execute("DELETE FROM circles", [])
            .unwrap();
        assert_eq!(
            storage.circle_selection().unwrap(),
            CircleSelection::NeverChosen
        );
    }

    #[test]
    fn deleting_a_circle_leaves_the_choice_of_no_circle_standing() {
        let storage = storage_with(&[1]);
        storage.set_circle_selection(None).unwrap();
        assert!(storage.delete_circle(&id(1)).unwrap());
        assert_eq!(
            storage.circle_selection().unwrap(),
            CircleSelection::NoCircle
        );
    }

    #[test]
    fn rewriting_a_circles_row_keeps_it_selected() {
        // Both writers upsert; neither replaces the row.
        let storage = storage_with(&[1]);
        storage.set_circle_selection(Some(&id(1))).unwrap();
        let mut renamed = circle(1);
        renamed.display_name = "Renamed".to_string();
        renamed.updated_at = 2;
        storage.save_circle(&renamed).unwrap();
        assert_eq!(
            storage.circle_selection().unwrap(),
            CircleSelection::Circle(id(1))
        );
    }

    #[test]
    fn a_store_from_before_the_selection_opens_as_never_chosen() {
        // No migration: the open's `CREATE … IF NOT EXISTS` batch is all an
        // existing install needs, for the table and for its trigger.
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("circles.db");
        let key = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";
        {
            let storage = CircleStorage::new(&path, Some(key)).unwrap();
            storage.save_circle(&circle(1)).unwrap();
            storage
                .conn()
                .lock()
                .unwrap()
                .execute_batch(
                    "DROP TRIGGER circle_selection_ends_with_its_circle;
                     DROP TABLE circle_selection;",
                )
                .unwrap();
            assert!(storage.circle_selection().is_err());
        }

        let storage = CircleStorage::new(&path, Some(key)).unwrap();
        assert_eq!(
            storage.circle_selection().unwrap(),
            CircleSelection::NeverChosen
        );
        storage.set_circle_selection(Some(&id(1))).unwrap();
        assert!(storage.delete_circle(&id(1)).unwrap());
        assert_eq!(
            storage.circle_selection().unwrap(),
            CircleSelection::NeverChosen,
            "the trigger is created on an existing store too"
        );
    }

    #[test]
    fn circle_selection_debug_redacts_the_group_id() {
        let group = GroupId::from_slice(&[0xab; 32]);
        let hex = hex::encode(group.as_slice());
        let selection = CircleSelection::Circle(group);
        crate::assert_debug_redacted!(&selection, "CircleSelection", marker = "Circle", &[&hex]);
        assert_eq!(format!("{selection:?}"), "Circle(<redacted>)");
        assert_eq!(format!("{:?}", CircleSelection::NeverChosen), "NeverChosen");
        assert_eq!(format!("{:?}", CircleSelection::NoCircle), "NoCircle");
    }
}
