//! What an earlier version kept of a circle's input for the engine: the
//! `kept_input` table in [`CircleStorage::initialize_schema`].
//!
//! Upgrade-only (`T-UPGRADE-ONLY`): nothing writes a row any more. Each is
//! one event exactly as a relay served it, handed to the engine by
//! `CircleManager::hand_over_kept_input` and ended on its answer. One the
//! engine has no room for stays, marked in `asked`, and holds no send. A
//! failure is logged by its storage code alone.

#![allow(clippy::significant_drop_tightening)]

use rusqlite::params;

use super::error::{CircleError, Result};
use super::storage::CircleStorage;
use crate::nostr::mls::types::GroupId;

/// The `asked` of a row the engine last answered it had no room for. Never 1:
/// a release wrote that for a meaning of its own.
const NO_ROOM: i64 = 2;

/// One kept event. **No `Debug`**: an id is an event id and the event is a
/// circle's traffic (Security Rule 15).
pub(super) struct KeptInput {
    pub(super) event_id: Vec<u8>,
    pub(super) group: GroupId,
    /// The signed event as JSON.
    pub(super) event: String,
}

impl CircleStorage {
    /// Every kept event, in the order they were kept.
    pub(super) fn kept_input(&self) -> Result<Vec<KeptInput>> {
        let conn = self
            .conn()
            .lock()
            .map_err(|_| CircleError::Storage("Failed to acquire database lock".into()))?;
        let mut stmt =
            conn.prepare("SELECT event_id, mls_group_id, event FROM kept_input ORDER BY seq")?;
        let rows = stmt
            .query_map([], |row| {
                Ok(KeptInput {
                    event_id: row.get(0)?,
                    group: GroupId::new(row.get::<_, Vec<u8>>(1)?),
                    event: row.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// Whether an event kept for `group` still holds its sends: every one
    /// but those the engine last answered it had no room for.
    pub(super) fn stands_kept_input(&self, group: &GroupId) -> Result<bool> {
        let conn = self
            .conn()
            .lock()
            .map_err(|_| CircleError::Storage("Failed to acquire database lock".into()))?;
        Ok(conn.query_row(
            "SELECT EXISTS (
                 SELECT 1 FROM kept_input WHERE mls_group_id = ?1 AND asked <> ?2)",
            params![group.as_slice(), NO_ROOM],
            |row| row.get(0),
        )?)
    }

    /// Records whether the engine's last answer for a kept event was that it
    /// had no room for it. A write that fails leaves what the row said: one
    /// not yet marked goes on holding its circle's sends.
    pub(super) fn mark_kept_input(&self, event_id: &[u8], no_room: bool) {
        let marked = self
            .conn()
            .lock()
            .map_err(|_| CircleError::Storage("Failed to acquire database lock".into()))
            .and_then(|conn| {
                conn.execute(
                    "UPDATE kept_input SET asked = CASE WHEN ?2 THEN ?3 ELSE 0 END
                     WHERE event_id = ?1 AND (asked = ?3) <> ?2",
                    params![event_id, no_room, NO_ROOM],
                )
                .map_err(CircleError::from)
            });
        if let Err(e) = marked {
            log::warn!("a kept event was not marked: {}", e.code());
        }
    }

    /// Ends one kept event. A write that fails leaves it to be handed over
    /// again, which the engine answers from its own record.
    pub(super) fn end_kept_input(&self, event_id: &[u8]) {
        let ended = self
            .conn()
            .lock()
            .map_err(|_| CircleError::Storage("Failed to acquire database lock".into()))
            .and_then(|conn| {
                conn.execute(
                    "DELETE FROM kept_input WHERE event_id = ?1",
                    params![event_id],
                )
                .map_err(CircleError::from)
            });
        if let Err(e) = ended {
            log::warn!("a kept event was not ended: {}", e.code());
        }
    }
}

#[cfg(test)]
impl CircleStorage {
    /// Plants `event` for `group` as releases v0.1.13 to v0.1.20 kept one.
    pub(super) fn plant_kept_input(
        &self,
        group: &GroupId,
        event_id: &[u8],
        change: bool,
        event: &str,
    ) {
        self.conn()
            .lock()
            .unwrap()
            .execute(
                "INSERT OR IGNORE INTO kept_input
                     (event_id, mls_group_id, seq, change, event)
                 VALUES (?1, ?2, (SELECT COALESCE(MAX(seq), 0) + 1 FROM kept_input), ?3, ?4)",
                params![event_id, group.as_slice(), change, event],
            )
            .unwrap();
    }
}
