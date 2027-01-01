//! `SQLite` storage for circle management.
//!
//! This module provides persistent storage for circles, memberships,
//! contacts, and UI state. All data is stored locally on the device
//! and never synced to Nostr relays.
//!
//! # Privacy
//!
//! The contacts table stores locally-assigned display names and avatars.
//! This data is private to the user's device, supporting Haven's
//! privacy-first model where relays never see usernames.

// SQLite operations need to hold the lock for the duration of the operation.
// Dropping the guard earlier would require restructuring all methods.
#![allow(clippy::significant_drop_tightening)]

use std::path::Path;
use std::sync::Mutex;

use rusqlite::{params, Connection, OptionalExtension};

use nostr::prelude::EventId;

use super::error::{CircleError, Result};
use super::types::{
    sanitize_circle_name, Circle, CircleMembership, CircleType, CircleUiState, Contact,
    LastKnownLocation, MembershipStatus,
};
use crate::nostr::mls::types::{GroupId, GroupIdExt};

/// The `user_version` a store carries once this build has opened it.
///
/// [`super::circle_names_preview`] reads a store without opening it for
/// writing, so it runs none of the steps of `initialize_schema` and reads only
/// a store stamped with exactly this value. Raise it with any change to what
/// that read depends on — the `circles`, `circle_memberships` and
/// `circle_selection` tables, or which rows the circle list shows
/// (`the_tables_the_preview_reads_are_the_ones_this_version_names`).
pub(super) const SCHEMA_VERSION: i64 = 1;

/// `SQLite`-based storage for circle data.
///
/// Thread-safe wrapper around a `SQLite` connection for storing
/// circle metadata, membership state, contacts, and UI preferences.
pub struct CircleStorage {
    conn: Mutex<Connection>,
}

/// Presence-only delivery timestamps for one circle.
///
/// Milliseconds since the Unix epoch on the LOCAL clock. `None` means "never
/// observed", which is a different statement from "stopped" — see
/// [`CircleStorage::circle_health`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CircleHealth {
    /// When a relay last acknowledged a location publish for this circle.
    pub last_publish_acked_at_ms: Option<i64>,
    /// When a peer's location for this circle was last decrypted and persisted.
    pub last_peer_event_at_ms: Option<i64>,
}

/// Presence-only epoch-rotation bookkeeping for one circle.
///
/// Milliseconds since the Unix epoch on the LOCAL clock, and nothing else — the
/// gates in [`crate::circle::rotation`] need two ages, not a history. `None`
/// means "never observed", which the gates treat as no evidence rather than as a
/// fresh event.
///
/// Deliberately separate from [`CircleHealth`] even though both live in the
/// `circle_health` row: `CircleHealth` is mirrored across the FFI for the
/// delivery banner, and these two instants have no reader outside the repair
/// decision.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CircleRotationState {
    /// When the engine last reported an `EpochChanged` for this circle.
    pub last_epoch_change_seen_at_ms: Option<i64>,
    /// When a repair rotation for this circle was last CONFIRMED published.
    pub last_rotation_at_ms: Option<i64>,
    /// When this circle last produced an MLS-AUTHENTICATED inbound group event
    /// — see [`CircleStorage::note_inbound_group_event`].
    pub last_inbound_event_at_ms: Option<i64>,
}

/// The sync-cursor stream of the routing id `nostr_group_id`, as the event
/// processor keys it (`STREAM_GROUP_445:{hex}`).
fn group_stream(nostr_group_id: &[u8]) -> String {
    format!(
        "{}:{}",
        crate::relay::cursor::STREAM_GROUP_445,
        hex::encode(nostr_group_id)
    )
}

/// Whether a circle other than `mls_group_id` names `nostr_group_id`, as its
/// routing id or a prior routing's: a Welcome named an id this device held.
fn named_by_another(
    tx: &rusqlite::Transaction<'_>,
    nostr_group_id: &[u8],
    mls_group_id: &GroupId,
) -> rusqlite::Result<bool> {
    tx.query_row(
        "SELECT EXISTS (
             SELECT 1 FROM circles WHERE nostr_group_id = ?1 AND mls_group_id != ?2
             UNION ALL
             SELECT 1 FROM routing_history WHERE nostr_group_id = ?1 AND mls_group_id != ?2)",
        params![nostr_group_id, mls_group_id.as_slice()],
        |row| row.get(0),
    )
}

/// Drops the last-known locations and the delivery-health row (the record of
/// when a circle last worked) kept under routing id `nostr_group_id`. Under an
/// id two circles have named nothing tells whose a row is, so a leaving
/// circle takes them all with it.
fn drop_id_keyed_rows(tx: &rusqlite::Transaction<'_>, nostr_group_id: &[u8]) -> Result<()> {
    // The table names are constants, never input.
    for table in ["last_known_locations", "circle_health"] {
        tx.execute(
            &format!("DELETE FROM {table} WHERE nostr_group_id = ?1"),
            params![nostr_group_id],
        )?;
    }
    Ok(())
}

/// Drops the sync cursor of the routing id `nostr_group_id`, the catch-up
/// state keyed off it and the floors relays owe it: a floor without its
/// cursor would resume a chase inside a window that no longer exists, a hold
/// count without its cursor describes sweeps of an id nobody listens at, and
/// a relay floor asks history of an id nobody listens at.
fn drop_stream_state(tx: &rusqlite::Transaction<'_>, nostr_group_id: &[u8]) -> Result<()> {
    let stream = group_stream(nostr_group_id);
    // The table names are constants, never input.
    for table in [
        "sync_cursors",
        "catchup_backfill_floors",
        "catchup_cutoff_holds",
    ] {
        tx.execute(
            &format!("DELETE FROM {table} WHERE stream = ?1"),
            params![stream],
        )?;
    }
    tx.execute(
        "DELETE FROM relay_floors WHERE nostr_group_id = ?1",
        params![nostr_group_id],
    )?;
    Ok(())
}

/// A circle's routing as it stood before a change: its routing id and
/// relays, the epoch it changed at, and when that is recorded.
pub struct PriorRouting<'a> {
    /// The routing id it used.
    pub nostr_group_id: [u8; 32],
    /// The relays it used.
    pub relays: &'a [String],
    /// The epoch the routing changed at.
    pub until_epoch: u64,
    /// The oldest epoch whose prior routings are kept.
    pub oldest_kept: u64,
    /// When the change is recorded (seconds).
    pub written_at: i64,
}

/// Keeps `prior` as one of `mls_group_id`'s prior routings inside `tx`, and
/// forgets every prior routing no epoch at or after `prior.oldest_kept`
/// used — with the sync state of a routing id no routing it keeps uses any
/// more.
fn keep_prior_routing_in(
    tx: &rusqlite::Transaction<'_>,
    mls_group_id: &GroupId,
    prior: &PriorRouting<'_>,
) -> Result<()> {
    let encoded = serde_json::to_string(prior.relays)
        .map_err(|_| CircleError::Storage("a routing could not be encoded".into()))?;
    let oldest_kept = i64::try_from(prior.oldest_kept).unwrap_or(i64::MAX);
    tx.execute(
        "INSERT OR REPLACE INTO routing_history
         (mls_group_id, until_epoch, nostr_group_id, relays, written_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            mls_group_id.as_slice(),
            i64::try_from(prior.until_epoch).unwrap_or(i64::MAX),
            &prior.nostr_group_id[..],
            encoded,
            prior.written_at
        ],
    )?;
    let forgotten: Vec<Vec<u8>> = tx
        .prepare(
            "SELECT DISTINCT h.nostr_group_id FROM routing_history h
             WHERE h.mls_group_id = ?1 AND h.until_epoch < ?2
             AND h.nostr_group_id NOT IN (SELECT nostr_group_id FROM circles)
             AND NOT EXISTS (SELECT 1 FROM routing_history k
                 WHERE k.mls_group_id = ?1 AND k.until_epoch >= ?2
                 AND k.nostr_group_id = h.nostr_group_id)",
        )?
        .query_map(params![mls_group_id.as_slice(), oldest_kept], |row| {
            row.get(0)
        })?
        .collect::<rusqlite::Result<_>>()?;
    tx.execute(
        "DELETE FROM routing_history WHERE mls_group_id = ?1 AND until_epoch < ?2",
        params![mls_group_id.as_slice(), oldest_kept],
    )?;
    for ngid in &forgotten {
        drop_stream_state(tx, ngid)?;
    }
    Ok(())
}

/// Moves every store keyed by the routing id `prior` to `next` inside `tx`,
/// merging into what the circle already keeps under `next` — a rotation
/// back to an id it used before, or a write made with the id it had then:
/// a peer's last-known location under `prior` wins over one of the same
/// peer under `next` (`prior` is the id the circle has been keeping it
/// under), each delivery-health instant keeps the later of the two (they
/// only advance). `next`'s sync state starts over: every relay floor
/// owed to it is dropped, and its cursor is set at the earlier of
/// `cursor_floor_ms` and `prior`'s own cursor, or — with `None`, when no
/// instant at or before the change is known — unset, so the stream's
/// cold-start width applies.
fn move_routing_in(
    tx: &rusqlite::Transaction<'_>,
    prior: &[u8],
    next: &[u8],
    cursor_floor_ms: Option<i64>,
) -> Result<()> {
    tx.execute(
        "DELETE FROM last_known_locations WHERE nostr_group_id = ?2 AND sender_pubkey IN
         (SELECT sender_pubkey FROM last_known_locations WHERE nostr_group_id = ?1)",
        params![prior, next],
    )?;
    tx.execute(
        "UPDATE last_known_locations SET nostr_group_id = ?2 WHERE nostr_group_id = ?1",
        params![prior, next],
    )?;
    tx.execute(
        "INSERT INTO circle_health (nostr_group_id, last_publish_acked_at_ms,
             last_peer_event_at_ms, last_epoch_change_seen_at_ms, last_rotation_at_ms,
             last_inbound_event_at_ms)
         SELECT ?2, last_publish_acked_at_ms, last_peer_event_at_ms,
             last_epoch_change_seen_at_ms, last_rotation_at_ms, last_inbound_event_at_ms
         FROM circle_health WHERE nostr_group_id = ?1
         ON CONFLICT(nostr_group_id) DO UPDATE SET
           last_publish_acked_at_ms = MAX(COALESCE(last_publish_acked_at_ms,
             excluded.last_publish_acked_at_ms), COALESCE(excluded.last_publish_acked_at_ms,
             last_publish_acked_at_ms)),
           last_peer_event_at_ms = MAX(COALESCE(last_peer_event_at_ms,
             excluded.last_peer_event_at_ms), COALESCE(excluded.last_peer_event_at_ms,
             last_peer_event_at_ms)),
           last_epoch_change_seen_at_ms = MAX(COALESCE(last_epoch_change_seen_at_ms,
             excluded.last_epoch_change_seen_at_ms),
             COALESCE(excluded.last_epoch_change_seen_at_ms, last_epoch_change_seen_at_ms)),
           last_rotation_at_ms = MAX(COALESCE(last_rotation_at_ms,
             excluded.last_rotation_at_ms), COALESCE(excluded.last_rotation_at_ms,
             last_rotation_at_ms)),
           last_inbound_event_at_ms = MAX(COALESCE(last_inbound_event_at_ms,
             excluded.last_inbound_event_at_ms), COALESCE(excluded.last_inbound_event_at_ms,
             last_inbound_event_at_ms))",
        params![prior, next],
    )?;
    tx.execute(
        "DELETE FROM circle_health WHERE nostr_group_id = ?1",
        params![prior],
    )?;
    drop_stream_state(tx, next)?;
    if let Some(floor) = cursor_floor_ms {
        let prior_cursor: Option<i64> = tx
            .query_row(
                "SELECT last_synced_ms FROM sync_cursors WHERE stream = ?1",
                params![group_stream(prior)],
                |row| row.get(0),
            )
            .optional()?;
        tx.execute(
            "INSERT INTO sync_cursors (stream, last_synced_ms) VALUES (?1, ?2)",
            params![
                group_stream(next),
                prior_cursor.map_or(floor, |ms| ms.min(floor))
            ],
        )?;
    }
    Ok(())
}

impl CircleStorage {
    /// [`keep_prior_routing_in`] in a transaction of its own.
    ///
    /// # Errors
    ///
    /// Returns the store's error.
    #[cfg(test)]
    pub(crate) fn keep_prior_routing(
        &self,
        mls_group_id: &GroupId,
        prior: &PriorRouting<'_>,
    ) -> Result<()> {
        let mut conn = self
            .conn()
            .lock()
            .map_err(|_| CircleError::Storage("Failed to acquire database lock".into()))?;
        let tx = conn.transaction()?;
        keep_prior_routing_in(&tx, mls_group_id, prior)?;
        tx.commit()?;
        Ok(())
    }

    /// Each prior routing of the circle that an epoch at or after
    /// `oldest_kept` used, as its routing id and relays — with
    /// `written_since`, only those written at or after that instant and not
    /// after `now` (seconds, both).
    ///
    /// # Errors
    ///
    /// Returns the store's error.
    pub fn prior_routings(
        &self,
        mls_group_id: &GroupId,
        oldest_kept: u64,
        written_since: Option<(i64, i64)>,
    ) -> Result<Vec<([u8; 32], Vec<String>)>> {
        let conn = self
            .conn()
            .lock()
            .map_err(|_| CircleError::Storage("Failed to acquire database lock".into()))?;
        let (since, now) = written_since.unwrap_or((i64::MIN, i64::MAX));
        let mut statement = conn.prepare(
            "SELECT nostr_group_id, relays FROM routing_history
             WHERE mls_group_id = ?1 AND until_epoch >= ?2
             AND written_at >= ?3 AND written_at <= ?4",
        )?;
        let rows = statement
            .query_map(
                params![
                    mls_group_id.as_slice(),
                    i64::try_from(oldest_kept).unwrap_or(i64::MAX),
                    since,
                    now
                ],
                |row| Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, String>(1)?)),
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows.into_iter()
            .map(|(ngid, encoded)| {
                let ngid = <[u8; 32]>::try_from(ngid.as_slice())
                    .map_err(|_| CircleError::Storage("a routing could not be read".into()))?;
                let relays = serde_json::from_str(&encoded)
                    .map_err(|_| CircleError::Storage("a routing could not be read".into()))?;
                Ok((ngid, relays))
            })
            .collect()
    }

    /// The earliest write, at or before `now` and at or after `since`
    /// (seconds, both), of any circle's prior routing, or `None`.
    ///
    /// # Errors
    ///
    /// Returns the store's error.
    pub fn earliest_prior_routing_written(&self, since: i64, now: i64) -> Result<Option<i64>> {
        let conn = self
            .conn()
            .lock()
            .map_err(|_| CircleError::Storage("Failed to acquire database lock".into()))?;
        Ok(conn.query_row(
            "SELECT MIN(written_at) FROM routing_history WHERE written_at >= ?1 AND written_at <= ?2",
            params![since, now],
            |row| row.get(0),
        )?)
    }

    /// Every other circle that names `nostr_group_id`: `None` beside one
    /// whose routing id it is, and the epoch its prior routing stood until
    /// beside one whose prior routing used it. Not `mls_group_id` itself, so
    /// a rotation back to its own prior id is not another's.
    ///
    /// # Errors
    ///
    /// Returns the store's error.
    pub fn routing_id_holders(
        &self,
        nostr_group_id: &[u8; 32],
        mls_group_id: &GroupId,
    ) -> Result<Vec<(GroupId, Option<u64>)>> {
        let conn = self
            .conn()
            .lock()
            .map_err(|_| CircleError::Storage("Failed to acquire database lock".into()))?;
        let mut statement = conn.prepare(
            "SELECT mls_group_id, NULL FROM circles WHERE nostr_group_id = ?1 AND mls_group_id != ?2
             UNION ALL
             SELECT mls_group_id, until_epoch FROM routing_history
             WHERE nostr_group_id = ?1 AND mls_group_id != ?2",
        )?;
        let holders = statement
            .query_map(
                params![&nostr_group_id[..], mls_group_id.as_slice()],
                |row| {
                    Ok((
                        GroupId::from_slice(&row.get::<_, Vec<u8>>(0)?),
                        row.get::<_, Option<i64>>(1)?
                            .map(|until| u64::try_from(until).unwrap_or(0)),
                    ))
                },
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(holders)
    }

    /// The circles whose row names `nostr_group_id` as its routing id: an
    /// index seek, read on every health stamp and last-known write, whatever
    /// the number of circles.
    ///
    /// # Errors
    ///
    /// Returns the store's error.
    pub fn circles_named_by(&self, nostr_group_id: &[u8; 32]) -> Result<Vec<GroupId>> {
        let conn = self
            .conn()
            .lock()
            .map_err(|_| CircleError::Storage("Failed to acquire database lock".into()))?;
        let mut statement =
            conn.prepare("SELECT mls_group_id FROM circles WHERE nostr_group_id = ?1")?;
        let named = statement
            .query_map(params![&nostr_group_id[..]], |row| {
                row.get::<_, Vec<u8>>(0)
                    .map(|group| GroupId::from_slice(&group))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(named)
    }

    /// The circle a prior routing of which used `nostr_group_id`, or `None`.
    ///
    /// # Errors
    ///
    /// Returns the store's error.
    pub fn circle_with_prior_routing_id(
        &self,
        nostr_group_id: &[u8; 32],
    ) -> Result<Option<Circle>> {
        let found: Option<Vec<u8>> = {
            let conn = self
                .conn()
                .lock()
                .map_err(|_| CircleError::Storage("Failed to acquire database lock".into()))?;
            conn.query_row(
                "SELECT mls_group_id FROM routing_history WHERE nostr_group_id = ?1 LIMIT 1",
                params![&nostr_group_id[..]],
                |row| row.get(0),
            )
            .optional()?
        };
        found.map_or_else(
            || Ok(None),
            |group| self.get_circle(&GroupId::from_slice(&group)),
        )
    }

    /// Moves `moved`'s circle row to its routing — `moved.nostr_group_id`
    /// and `moved.relays` — keeping the routing it leaves, `prior`, as a
    /// prior routing; and when the routing id changed, every store keyed by
    /// the id it had with it ([`move_routing_in`], `cursor_floor_ms`). One
    /// transaction: the row never names a routing whose prior is unkept, and
    /// no store is left under an id the row no longer names.
    ///
    /// # Errors
    ///
    /// Returns the store's error; nothing has moved.
    pub(crate) fn follow_routing(
        &self,
        moved: &Circle,
        prior: &PriorRouting<'_>,
        cursor_floor_ms: Option<i64>,
    ) -> Result<()> {
        let relays = serde_json::to_string(&moved.relays)
            .map_err(|_| CircleError::Storage("a routing could not be encoded".into()))?;
        let mut conn = self
            .conn()
            .lock()
            .map_err(|_| CircleError::Storage("Failed to acquire database lock".into()))?;
        let tx = conn.transaction()?;
        keep_prior_routing_in(&tx, &moved.mls_group_id, prior)?;
        if moved.nostr_group_id != prior.nostr_group_id {
            move_routing_in(
                &tx,
                &prior.nostr_group_id,
                &moved.nostr_group_id,
                cursor_floor_ms,
            )?;
        }
        tx.execute(
            "UPDATE circles SET nostr_group_id = ?2, relays = ?3, updated_at = ?4
             WHERE mls_group_id = ?1",
            params![
                moved.mls_group_id.as_slice(),
                &moved.nostr_group_id[..],
                relays,
                moved.updated_at
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Crate-private accessor used by sibling modules
    /// (e.g. [`super::storage_relay_prefs`]) to extend `CircleStorage` with
    /// additional methods that share the single `Mutex<Connection>` design.
    /// Marked `pub(crate)` so external callers cannot reach into the lock.
    ///
    /// # Discipline for new methods using this accessor
    ///
    /// Every method built on top of this accessor MUST follow the
    /// established **lock-once-then-transaction** pattern:
    ///
    /// 1. Acquire the lock once at the top: `let conn = self.conn().lock()...`.
    ///    Convert the poison error to [`super::error::CircleError::Storage`]
    ///    so the FFI boundary cannot leak `MutexGuard` internals.
    /// 2. For multi-statement work that must be atomic, take a single
    ///    transaction (`conn.transaction()`) and either `commit()` it or
    ///    let `?` propagate (which drops the tx and rolls back). Do NOT
    ///    open nested transactions and do NOT release the lock between
    ///    statements that depend on each other (e.g. count-then-delete).
    /// 3. Keep operations short. The lock blocks every other SQLite-bound
    ///    method on the same `CircleStorage`, including those used on
    ///    hot paths (location publish, message receive). If a new
    ///    operation needs significant CPU work, do that work *outside*
    ///    the lock.
    /// 4. Never expose `Connection` (or anything derived from it) to
    ///    callers outside the `circle` module — the `pub(crate)`
    ///    visibility is load-bearing.
    pub(crate) const fn conn(&self) -> &Mutex<Connection> {
        &self.conn
    }

    /// Creates a new storage instance at the given path.
    ///
    /// Creates the database file and tables if they don't exist.
    /// If `encryption_hex_key` is provided, enables `SQLCipher` encryption.
    ///
    /// # Arguments
    ///
    /// * `path` - Path to the database file
    /// * `encryption_hex_key` - Optional 64-character hex key for `SQLCipher` encryption.
    ///   When provided, the database is encrypted with a raw 256-bit AES key.
    ///
    /// # Errors
    ///
    /// Returns an error if the database cannot be created or initialized, or,
    /// with a key, if an existing file does not open with it.
    pub fn new(path: &Path, encryption_hex_key: Option<&str>) -> Result<Self> {
        crate::sqlcipher_init::ensure()?;
        let db_exists = path.exists();

        if let Some(hex_key) = encryption_hex_key {
            // Validate hex key format (defense-in-depth against SQL injection via PRAGMA)
            if hex_key.len() != 64 || !hex_key.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(CircleError::InvalidData(
                    "Encryption key must be exactly 64 hex characters".to_string(),
                ));
            }

            // Attempt to open with encryption
            let conn = Connection::open(path)?;
            // Set hardening PRAGMAs before PRAGMA key so cipher_memory_security
            // binds to the codec.
            Self::apply_hardening_pragmas(&conn)?;
            // hex_key is validated above to contain only hex characters and be exactly
            // 64 chars. Using raw key format avoids PBKDF2 overhead since our key
            // already has 256 bits of entropy from OsRng.
            conn.execute_batch(&format!("PRAGMA key = \"x'{hex_key}'\""))?;

            if db_exists {
                // Verify we can read an existing DB with this key
                if conn
                    .query_row("SELECT count(*) FROM sqlite_master", [], |r| {
                        r.get::<_, i64>(0)
                    })
                    .is_ok()
                {
                    let storage = Self {
                        conn: Mutex::new(conn),
                    };
                    storage.initialize_schema()?;
                    return Ok(storage);
                }
                // Never read without the key: every shipped open of this file is
                // keyed, and a keyless read is the one way a planted plaintext
                // file (with a crafted `-wal`, RUSTSEC-2026-0459) reaches a row.
                return Err(CircleError::Storage(
                    "Database is encrypted with a different key, or not encrypted".to_string(),
                ));
            }

            // New database — schema will be created encrypted
            let storage = Self {
                conn: Mutex::new(conn),
            };
            storage.initialize_schema()?;
            return Ok(storage);
        }

        // No encryption key — open normally
        let conn = Connection::open(path)?;
        Self::apply_hardening_pragmas(&conn)?;
        let storage = Self {
            conn: Mutex::new(conn),
        };
        storage.initialize_schema()?;
        Ok(storage)
    }

    /// Applies hardening PRAGMAs to a freshly opened connection.
    ///
    /// `cipher_memory_security = ON` makes `SQLCipher` wipe its internal page
    /// buffers after use (defense-in-depth on a seized/live-compromised
    /// device); it must be set before `PRAGMA key` to bind to the codec.
    /// `temp_store = MEMORY` keeps temp tables / sorter spills in RAM so no
    /// plaintext (e.g. a large avatar BLOB write) is ever written to an
    /// unencrypted on-disk temp file.
    ///
    /// # Debug/release split for `cipher_memory_security`
    ///
    /// Release builds turn it on. Debug builds leave it off because the setting
    /// is process-wide and one-way (`SQLCipher` ignores `OFF`): in a test
    /// process, whose MLS stores all open with
    /// `StorageConfig::test_storage_options`, `circles.db` must not be the
    /// store that turns it on and serialises every test thread behind
    /// `SQLite`'s allocator mutex (`tests/mls_store_memory_security_off_in_tests.rs`).
    /// The app gains nothing from it: its MLS store turns it on in every build.
    ///
    /// # `busy_timeout` (M7-B defense-in-depth — NOT the fork fix)
    ///
    /// `busy_timeout = 2000` (2 s) is applied to **`circles.db` only**. It is
    /// **defense-in-depth for the marker table alone**: under brief contention
    /// on `circles.db` (e.g. the foreground publish and a background sweep both
    /// touching the staged-commit / last-known-location tables) it stops
    /// `circles.db` writers from spuriously failing-closed under contention. It
    /// does **NOT** fix any MLS-store fork hazard: under the Dark Matter stack the
    /// MLS DB is owned by the single process-global `SessionHost`
    /// (one `tokio::sync::Mutex` over the engine runtime, Rule 14), which is
    /// the sole thing that serializes concurrent MLS writes across isolates.
    ///
    /// A failure to apply them is surfaced so the caller fails closed rather
    /// than running with weaker guarantees.
    pub(super) fn apply_hardening_pragmas(conn: &Connection) -> Result<()> {
        // Off in debug so a test process's `circles.db` never turns the
        // process-wide setting on (doc comment, "Debug/release split").
        #[cfg(debug_assertions)]
        const CIPHER_MEMORY_SECURITY: &str = "OFF";
        #[cfg(not(debug_assertions))]
        const CIPHER_MEMORY_SECURITY: &str = "ON";

        conn.execute_batch(&format!(
            "PRAGMA cipher_memory_security = {CIPHER_MEMORY_SECURITY}; \
             PRAGMA temp_store = MEMORY; \
             PRAGMA busy_timeout = 2000;",
        ))?;
        Ok(())
    }

    /// Creates an in-memory storage instance for testing.
    ///
    /// # Errors
    ///
    /// Returns an error if the database cannot be initialized.
    #[cfg(test)]
    pub fn in_memory() -> Result<Self> {
        crate::sqlcipher_init::ensure()?;
        let conn = Connection::open_in_memory()?;
        let storage = Self {
            conn: Mutex::new(conn),
        };
        storage.initialize_schema()?;
        Ok(storage)
    }

    /// Test-only: writes a legacy `avatar_path` onto a contact row and clears
    /// the migration sentinel, so the next `initialize_schema` run re-triggers
    /// the legacy-avatar migration. Used to exercise the migration path.
    #[cfg(test)]
    fn inject_legacy_avatar_path_for_test(&self, pubkey: &str, path: &str) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        conn.execute(
            "UPDATE contacts SET avatar_path = ?2 WHERE pubkey = ?1",
            params![pubkey, path],
        )?;
        conn.execute(
            "DELETE FROM user_settings WHERE key = ?1",
            params![Self::AVATAR_PATH_MIGRATED_KEY],
        )?;
        Ok(())
    }

    /// Test-only: reads the raw legacy `avatar_path` column for a contact.
    #[cfg(test)]
    fn read_legacy_avatar_path_for_test(&self, pubkey: &str) -> Result<Option<String>> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        conn.query_row(
            "SELECT avatar_path FROM contacts WHERE pubkey = ?1",
            params![pubkey],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()
        .map(Option::flatten)
        .map_err(Into::into)
    }

    /// Test-only: re-runs schema initialization (and thus the migration) on the
    /// same connection.
    ///
    /// `pub(crate)` so sibling modules' tests (e.g.
    /// [`super::storage_profile`]) can exercise their own migrations.
    #[cfg(test)]
    pub(crate) fn reinitialize_for_test(&self) -> Result<()> {
        self.initialize_schema()
    }

    /// Test-only: rebuilds `profiles` in its PRE-miss-cache shape (no
    /// `miss_count` / `next_retry_at`), preserving every existing row, and
    /// clears the migration sentinel.
    ///
    /// This is how a test manufactures a genuine "database created by an older
    /// build" so that [`Self::reinitialize_for_test`] exercises
    /// [`Self::migrate_add_profile_miss_columns`] for real — rather than
    /// asserting against a fresh database that never needed the ALTER.
    #[cfg(test)]
    pub(crate) fn downgrade_profiles_to_pre_miss_columns_for_test(&self) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        // Copy-rename rather than DROP: the point of the fixture is that the
        // pre-existing ROWS are still there when the migration runs.
        conn.execute_batch(
            r"
            BEGIN;
            CREATE TABLE profiles_pre_miss (
                pubkey            TEXT PRIMARY KEY,
                metadata_json     TEXT NOT NULL DEFAULT '{}',
                state             INTEGER NOT NULL DEFAULT 0,
                event_created_at  INTEGER NOT NULL DEFAULT 0,
                fetched_at        INTEGER NOT NULL
            );
            INSERT INTO profiles_pre_miss
                (pubkey, metadata_json, state, event_created_at, fetched_at)
                SELECT pubkey, metadata_json, state, event_created_at, fetched_at
                FROM profiles;
            DROP TABLE profiles;
            ALTER TABLE profiles_pre_miss RENAME TO profiles;
            CREATE INDEX IF NOT EXISTS idx_profiles_fetched
                ON profiles(fetched_at);
            COMMIT;
            ",
        )?;
        conn.execute(
            "DELETE FROM user_settings WHERE key = ?1",
            params![Self::PROFILE_MISS_COLUMNS_KEY],
        )?;
        Ok(())
    }

    /// Test-only: rebuilds `circle_health` in its PRE-rotation shape (no
    /// `last_epoch_change_seen_at_ms` / `last_rotation_at_ms`), preserving every
    /// existing row, and clears the migration sentinel.
    ///
    /// The counterpart of
    /// [`Self::downgrade_profiles_to_pre_miss_columns_for_test`], and for the
    /// same reason: a fresh database never needs the `ALTER`, so only a
    /// manufactured "created by an older build" database proves
    /// [`Self::migrate_add_rotation_columns`] runs and keeps the delivery
    /// history the banner is derived from.
    #[cfg(test)]
    pub(crate) fn downgrade_circle_health_to_pre_rotation_columns_for_test(&self) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        conn.execute_batch(
            r"
            BEGIN;
            CREATE TABLE circle_health_pre_rotation (
                nostr_group_id           BLOB PRIMARY KEY,
                last_publish_acked_at_ms INTEGER,
                last_peer_event_at_ms    INTEGER
            );
            INSERT INTO circle_health_pre_rotation
                (nostr_group_id, last_publish_acked_at_ms, last_peer_event_at_ms)
                SELECT nostr_group_id, last_publish_acked_at_ms, last_peer_event_at_ms
                FROM circle_health;
            DROP TABLE circle_health;
            ALTER TABLE circle_health_pre_rotation RENAME TO circle_health;
            COMMIT;
            ",
        )?;
        conn.execute(
            "DELETE FROM user_settings WHERE key = ?1",
            params![Self::ROTATION_COLUMNS_KEY],
        )?;
        Ok(())
    }

    /// Initializes the database schema.
    #[allow(
        clippy::too_many_lines,
        reason = "single CREATE TABLE block; splitting hides the schema in fragments"
    )]
    fn initialize_schema(&self) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;

        // Memory-safety + concurrency hardening for the connection.
        //
        // `temp_store = MEMORY` keeps SQLite's temp B-trees / sorter spills in
        // RAM instead of an unencrypted on-disk temp file, and
        // `cipher_memory_security` (which a release build turns on here; see
        // `apply_hardening_pragmas`) makes SQLCipher zero sensitive memory
        // (page buffers, allocations) when freed. Together these stop a
        // multi-byte avatar BLOB write from spilling cleartext to an
        // unencrypted temp/rollback sidecar.
        // `busy_timeout = 2000` (M7-B) is marker-table defense-in-depth ONLY —
        // see `apply_hardening_pragmas`.
        //
        // Applied via `apply_hardening_pragmas` so EVERY connection path (`new`
        // encrypted + unencrypted, `new_unencrypted`/`in_memory`) gets the
        // identical set, including `busy_timeout` on `circles.db`. On the
        // encrypted path this runs before `PRAGMA key`, so
        // `cipher_memory_security` binds to the codec.
        //
        // We deliberately do NOT touch `PRAGMA journal_mode`: SQLCipher
        // encrypts the WAL/rollback journal by default, and overriding it
        // could bypass the cipher. (No `journal_mode` override exists anywhere
        // in this file — verified; the M4 assertion test pins that circles.db
        // stays rollback-journal so the concurrency reasoning cannot drift.)
        Self::apply_hardening_pragmas(&conn)?;

        // Runs BEFORE the CREATE batch, unlike every other migration below:
        // `CREATE TABLE IF NOT EXISTS` does not alter an existing table, and
        // SQLite cannot convert a rowid table to WITHOUT ROWID in place, so the
        // legacy shape has to be gone before the declaration below can take
        // effect on an upgraded install.
        super::storage_member_directory::migrate_directory_to_without_rowid(&conn)?;

        conn.execute_batch(
            r"
            -- Circle metadata (app-level, not MLS state)
            CREATE TABLE IF NOT EXISTS circles (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                mls_group_id BLOB NOT NULL UNIQUE,
                nostr_group_id BLOB NOT NULL,
                display_name TEXT NOT NULL,
                circle_type TEXT NOT NULL DEFAULT 'location_sharing',
                relays TEXT NOT NULL DEFAULT '[]',
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_circles_nostr_group_id
                ON circles(nostr_group_id);

            -- Membership state (pending/accepted/declined invitations)
            CREATE TABLE IF NOT EXISTS circle_memberships (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                mls_group_id BLOB NOT NULL UNIQUE,
                status TEXT NOT NULL DEFAULT 'pending',
                inviter_pubkey TEXT,
                invited_at INTEGER NOT NULL,
                responded_at INTEGER,
                FOREIGN KEY (mls_group_id) REFERENCES circles(mls_group_id)
            );

            -- Local contact storage (privacy-first: never synced to relays)
            CREATE TABLE IF NOT EXISTS contacts (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                pubkey TEXT NOT NULL UNIQUE,
                display_name TEXT,
                avatar_path TEXT,
                notes TEXT,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            );

            -- UI state per circle
            CREATE TABLE IF NOT EXISTS circle_ui_state (
                mls_group_id BLOB PRIMARY KEY,
                last_read_message_id TEXT,
                pin_order INTEGER,
                is_muted INTEGER NOT NULL DEFAULT 0
            );

            -- The circle the user last selected (`storage_selection`). At most
            -- one row: none is 'never chosen', a NULL id is the choice of no
            -- circle. A trigger, not a step of `delete_left_circle` and not a
            -- foreign key: it ends the selection with its circle's row
            -- whichever statement deletes that row, and whether or not this
            -- connection enforces foreign keys (a compile-time default of the
            -- bundled SQLite, set nowhere in this crate).
            CREATE TABLE IF NOT EXISTS circle_selection (
                id           INTEGER PRIMARY KEY CHECK (id = 1),
                mls_group_id BLOB
            );
            CREATE TRIGGER IF NOT EXISTS circle_selection_ends_with_its_circle
                AFTER DELETE ON circles
            BEGIN
                DELETE FROM circle_selection WHERE mls_group_id = OLD.mls_group_id;
            END;

            -- Persistent last-known location cache (per circle, per sender).
            -- Survives app restarts and relay TTL so members can see each
            -- other's last known position while offline. Rows are deleted
            -- once `purge_after` passes — the receiver computes it on
            -- insert as `timestamp + LOCATION_RETENTION_SECS` (1 day).
            --
            -- `precision_label` is a legacy column kept for backward compat
            -- with databases created before the privacy feature was removed.
            -- New rows write an empty string; readers ignore it.
            CREATE TABLE IF NOT EXISTS last_known_locations (
                nostr_group_id  BLOB NOT NULL,
                sender_pubkey   TEXT NOT NULL,
                latitude        REAL NOT NULL,
                longitude       REAL NOT NULL,
                geohash         TEXT NOT NULL,
                precision_label TEXT NOT NULL DEFAULT '',
                display_name    TEXT,
                timestamp       INTEGER NOT NULL,
                expires_at      INTEGER NOT NULL,
                purge_after     INTEGER NOT NULL,
                updated_at      INTEGER NOT NULL,
                PRIMARY KEY (nostr_group_id, sender_pubkey)
            );
            CREATE INDEX IF NOT EXISTS idx_lkl_purge_after
                ON last_known_locations(purge_after);
            CREATE INDEX IF NOT EXISTS idx_lkl_group
                ON last_known_locations(nostr_group_id);

            -- Per-circle delivery liveness, so a pipeline that has silently
            -- died stops looking healthy (see
            -- `docs/BACKGROUND_SHARING_FAILURE_ANALYSIS.md`). Every failure
            -- mode analysed there is invisible to the user precisely because
            -- Haven measures FLAGS (a running engine, an enabled toggle) and
            -- never DELIVERY. These two columns are the delivery measurement.
            --
            -- Presence-only by construction: two millisecond instants and
            -- nothing else. No coordinates, no pubkeys, no relay URLs, and the
            -- key is the public `nostr_group_id` the `circles` table already
            -- stores — never the real MLS group id (Security Rule 4). Dropped
            -- with the circle in `delete_circle`, so leaving a circle leaves no
            -- residue saying when it last worked.
            --
            -- Both columns are written from the foreground isolate AND the
            -- Android foreground service, so they advance by monotonic MAX:
            -- the two planes have independent notions of 'now' and can commit
            -- out of order, and a health timestamp that can move backwards
            -- would manufacture an outage that never happened.
            -- `last_epoch_change_seen_at_ms` / `last_rotation_at_ms` join the
            -- same row because they are the same KIND of fact — two more
            -- presence-only instants about one circle, keyed by the same public
            -- id and dropped by the same `delete_circle` — and because the
            -- epoch-rotation repair reads them alongside `last_peer_event_at_ms`
            -- in a single decision (`circle::rotation`). Kept off the `circles`
            -- row deliberately: that row is the `Circle` value the FFI mirrors,
            -- so widening it would push two internal bookkeeping instants across
            -- the language boundary for no caller.
            CREATE TABLE IF NOT EXISTS circle_health (
                nostr_group_id                BLOB PRIMARY KEY,
                last_publish_acked_at_ms      INTEGER,
                last_peer_event_at_ms         INTEGER,
                last_epoch_change_seen_at_ms  INTEGER,
                last_rotation_at_ms           INTEGER,
                last_inbound_event_at_ms      INTEGER
            );

            -- Idempotency cache for NIP-59 gift-wrap (kind 1059) invitation
            -- processing. The invitation poller uses a 2-day lookback window,
            -- so the same gift wrap is re-fetched on every poll cycle. MDK
            -- consumes the referenced KeyPackage on first `process_welcome`
            -- and errors on every subsequent call with `invalid welcome`.
            -- We dedup at the wrapper-event-id boundary so repeat deliveries
            -- of an already-processed gift wrap short-circuit before MDK.
            CREATE TABLE IF NOT EXISTS processed_gift_wraps (
                wrapper_event_id BLOB PRIMARY KEY,
                mls_group_id     BLOB NOT NULL,
                processed_at     INTEGER NOT NULL
            );

            -- User-configurable relay preferences (kind 10050 inbox + kind
            -- 10051 KeyPackage). Each (url, relay_type) pair is unique. URLs
            -- are stored normalized — see storage_relay_prefs::normalize_url.
            -- Seeded with the default relay list (see crate::circle::default_relays)
            -- on first launch via the `relay_prefs_seeded_v1` sentinel in
            -- user_settings; subsequent launches no-op even if the user
            -- removed the defaults.
            CREATE TABLE IF NOT EXISTS user_relays (
                id          INTEGER PRIMARY KEY AUTOINCREMENT,
                url         TEXT NOT NULL,
                relay_type  TEXT NOT NULL,
                created_at  INTEGER NOT NULL,
                UNIQUE (url, relay_type)
            );
            CREATE INDEX IF NOT EXISTS idx_user_relays_type
                ON user_relays(relay_type);

            -- Generic key/value table for user settings (privacy toggles,
            -- seeding sentinels, UI state). Schema versioning sentinels
            -- live here too if we ever need them.
            CREATE TABLE IF NOT EXISTS user_settings (
                key   TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );

            -- Tracks the last published replaceable event id per (kind, d_tag,
            -- pubkey) tuple. Used by `unpublish_relay_list` to construct
            -- best-effort NIP-09 deletions, and by future audit/republish
            -- workflows. Bounded by the small set of replaceable kinds the
            -- user's identity actually publishes.
            CREATE TABLE IF NOT EXISTS published_events (
                kind          INTEGER NOT NULL,
                d_tag         TEXT NOT NULL DEFAULT '',
                event_id      BLOB NOT NULL,
                pubkey        BLOB NOT NULL,
                published_at  INTEGER NOT NULL,
                PRIMARY KEY (kind, d_tag, pubkey)
            );

            -- NOTE: the legacy MLS in-group avatar tables (`avatar_blobs`,
            -- `avatar_assignments`, `circle_salts`) were removed at the
            -- public-profile migration cutover (see
            -- `docs/PUBLIC_PROFILE_MIGRATION_PLAN.md` §4.3). They are dropped
            -- from pre-existing databases by the one-shot, sentinel-guarded
            -- `migrate_drop_legacy_avatar_tables` below. Member pictures now come
            -- from the public-profile cache (`profiles` / `profile_pictures`).

            -- Per-stream relay sync cursor (see crate::relay::cursor). Records
            -- the newest successfully-processed event timestamp per logical
            -- stream ('group_445', 'inbox_1059') so a cold start / resubscribe
            -- never re-opens a `since = NULL` 'send all history' window and
            -- never skips an unprocessed commit (the field epoch-desync bug).
            -- `last_synced_ms` is the raw event/rumor timestamp in
            -- MILLISECONDS; the per-stream lookback buffer (gift-wrap 7d cold
            -- start / 96 h re-anchor for inbox, 10/60s for group) is applied
            -- live at REQ time by
            -- `since_for_stream`, never stored here. Single-identity Haven;
            -- adding an `account_pubkey` column is additive if multi-identity
            -- ever lands. Advance is a per-statement-atomic conditional UPSERT
            -- (monotonic max), serialized today by this struct's single
            -- in-process `Mutex<Connection>`, so the cursor can never move
            -- backward. (Cross-process App-Group access on iOS arrives with the
            -- background work in a later milestone, which will add the matching
            -- busy_timeout/WAL configuration; it is NOT relied on here yet.)
            -- `last_synced_ms` is NOT NULL with no default: every writer
            -- (seed/advance) supplies a value, and dropping the default makes a
            -- stray bare INSERT fail fast rather than silently seed at epoch 0.
            CREATE TABLE IF NOT EXISTS sync_cursors (
                stream         TEXT PRIMARY KEY,
                last_synced_ms INTEGER NOT NULL
            );

            -- Where the catch-up sweep's backward chase RAN OUT of budget, so
            -- the next sweep can resume the descent instead of restarting it at
            -- the newest end (see crate::relay::catchup). Keyed by the SAME
            -- `group_445:{hex}` stream key as the cursor above, because a floor
            -- is meaningless without the cursor whose window it subdivides —
            -- both are dropped together whenever that cursor is dropped (leave,
            -- per-stream reset, logout).
            --
            -- `floor_secs` is a REQ `until` in unix SECONDS that THIS device
            -- issued, always inside the `[since, window open]` band the chase
            -- confines every request to. It is pure derived state: discarding it
            -- costs one sweep of re-fetching and can never skip an event,
            -- because it licenses no cursor advance on its own — the sweep that
            -- resumes at it must complete its own chase over `[since, floor]`
            -- before anything is claimed. The ordinary write is monotonic MIN (a
            -- floor only ever descends), the mirror of `sync_cursors`' monotonic
            -- max; the sweep raises it only by clearing the row first, and only
            -- where it has just established everything beneath it.
            CREATE TABLE IF NOT EXISTS catchup_backfill_floors (
                stream     TEXT PRIMARY KEY,
                floor_secs INTEGER NOT NULL
            );

            -- How many catch-up sweeps IN A ROW have refused to advance this
            -- circle's cursor while some relay's delivery was cut off before its
            -- NIP-01 EOSE (see crate::relay::catchup). A cut-off page is a
            -- prefix of an unknown whole, so it rightly holds the sweep it
            -- happened in; without this counter it would hold EVERY sweep, for
            -- as long as one relay in a user-editable list stayed broken — a
            -- permanent, self-inflicted outage available to anyone who can drop
            -- six bytes. Keyed by the same stream as the cursor, and dropped
            -- with it.
            CREATE TABLE IF NOT EXISTS catchup_cutoff_holds (
                stream TEXT PRIMARY KEY,
                sweeps INTEGER NOT NULL
            );

            -- The legacy removal-deferral table: every commit is now staged
            -- under a durable fanout record, so nothing writes or reads it.
            -- Dropped where an older build created it.
            DROP TABLE IF EXISTS deferred_removal_commits;

            -- Event ids of kind-445s the engine refused for a local resource
            -- bound (`TransportObjectResourceRefused`), each owed a refetch by
            -- id until it is delivered again or every relay asked answers
            -- without it. The engine keeps nothing of the object and the cursor
            -- has passed it, so this row is its only way back across a kill or
            -- a wake deadline. Dropped with the circle.
            -- `seq` is an id's place in the queue it is asked for from: the
            -- back when it is recorded and the back again each time it is
            -- asked for, so that an id that has had its turn waits behind
            -- those that were owed before it and ahead of every one recorded
            -- after — an order nobody who mints ids can put theirs first in.
            CREATE TABLE IF NOT EXISTS refused_redeliveries (
                mls_group_id BLOB NOT NULL,
                event_id BLOB NOT NULL,
                last_tried INTEGER NOT NULL DEFAULT 0,
                attempts INTEGER NOT NULL DEFAULT 0,
                next_due INTEGER NOT NULL DEFAULT 0,
                seq INTEGER NOT NULL,
                PRIMARY KEY (mls_group_id, event_id)
            ) WITHOUT ROWID;

            -- A circle whose refused ids outgrew the per-group cap owes a
            -- refetch of its history up to `until_secs` instead, walked down a
            -- page budget per sweep: the overlapping-range redelivery Marmot
            -- `transports/nostr.md` allows. `walk_secs` is where the walk under
            -- way has got to (NULL: none is), and `unsettled` that something of
            -- that walk is still owed, so reaching the bottom does not end the
            -- range. Dropped with the circle. A settled range keeps its row
            -- with `until_secs` NULL, so `generation` never goes back and a
            -- pass still holding an old read cannot end the next range owed.
            CREATE TABLE IF NOT EXISTS refused_ranges (
                mls_group_id BLOB PRIMARY KEY,
                until_secs INTEGER,
                walk_secs INTEGER,
                unsettled INTEGER NOT NULL DEFAULT 0,
                generation INTEGER NOT NULL DEFAULT 0,
                last_tried INTEGER NOT NULL DEFAULT 0,
                attempts INTEGER NOT NULL DEFAULT 0,
                next_due INTEGER NOT NULL DEFAULT 0
            ) WITHOUT ROWID;

            -- What Haven keeps about a circle's commit under a durable fanout
            -- that MDK's record has no place for: whether the recorded
            -- pending commit is known to remove nobody (only such a commit is
            -- ever undone for want of a reachable relay), and the outcomes
            -- of changes nobody was waiting on, as a set of fixed notes, until
            -- they are read; and how many writes of a note or a held member
            -- there have been, so that a notice read before one drops
            -- nothing. Dropped with the circle.
            CREATE TABLE IF NOT EXISTS commit_notes (
                mls_group_id BLOB PRIMARY KEY,
                removes_nobody INTEGER NOT NULL DEFAULT 0,
                untold INTEGER NOT NULL DEFAULT 0,
                writes INTEGER NOT NULL DEFAULT 0
            ) WITHOUT ROWID;

            -- What the epoch-stall detector gathered about a circle stuck at
            -- one epoch, kept across a restart: the epoch, how many walks of
            -- its history the relays answered in full with nothing that
            -- moved it, whether that already reached a report, and the
            -- instant of the last arm. A group id at rest, here only; dropped
            -- with the circle, at a join, and when an epoch move leaves none;
            -- a peer heard again rewrites it, keeping the instant.
            CREATE TABLE IF NOT EXISTS epoch_stall_evidence (
                mls_group_id BLOB PRIMARY KEY,
                stalled_epoch INTEGER NOT NULL,
                fruitless_completions INTEGER NOT NULL,
                fruitless_reported INTEGER NOT NULL,
                last_arm_at_ms INTEGER NOT NULL
            ) WITHOUT ROWID;

            -- A removal the user asked for that branch selection withdrew and
            -- that was dropped with its members held, by its commit's id:
            -- what a later re-adoption of that commit takes back; or one the
            -- engine refused from its queue while whom it named could not be
            -- read, by the queued change's id. While such a removal is still
            -- in asked_changes, it was not made. Dropped with the circle and
            -- when the re-adoption is told.
            CREATE TABLE IF NOT EXISTS dropped_removals (
                mls_group_id BLOB NOT NULL,
                commit_id BLOB NOT NULL,
                PRIMARY KEY (mls_group_id, commit_id)
            ) WITHOUT ROWID;

            -- A circle whose user-asked repair is being staged: written
            -- before the engine is asked for the self-update and removed when
            -- the hold that staged it ends. One a process left standing tells
            -- the next open that the self-update it clears was the user's
            -- repair. Dropped with the circle.
            CREATE TABLE IF NOT EXISTS repair_marks (
                mls_group_id BLOB PRIMARY KEY
            ) WITHOUT ROWID;

            -- The maintenance obligation MDK holds for a circle's user-asked
            -- repair, from its scheduling until MDK ends it: whichever
            -- process sees it complete charges the repair its 24 hours.
            -- Dropped with the circle.
            CREATE TABLE IF NOT EXISTS asked_repairs (
                mls_group_id BLOB PRIMARY KEY,
                obligation_id BLOB NOT NULL
            ) WITHOUT ROWID;

            -- Upgrade-only (`T-UPGRADE-ONLY`): how long an earlier version
            -- waited before it staged a circle's commit again. MDK schedules
            -- its own, so nothing reads a row.
            DROP TABLE IF EXISTS restage_waits;

            -- Who a removal the user asked for named, when it was taken out
            -- of the engine's queue unmade by a call that could never have
            -- made it: one row per member, for as long as the note that says
            -- so stands (`commit_notes.untold`). While one of them is still
            -- in the circle nothing is sealed for it away from the
            -- foreground. Beside each, the epoch the circle stood on when the
            -- removal was set aside and how often it was asked for again
            -- (decision 180); and, once a commit this device applied took the
            -- member out, the epoch it reached and that commit's id — kept
            -- while branch selection can still withdraw it, then dropped.
            -- Member ids at rest, here only; dropped with the note and with
            -- the circle.
            CREATE TABLE IF NOT EXISTS removal_targets (
                mls_group_id BLOB NOT NULL,
                member BLOB NOT NULL,
                set_aside_epoch INTEGER NOT NULL,
                asks INTEGER NOT NULL,
                gone_epoch INTEGER,
                gone_by BLOB,
                PRIMARY KEY (mls_group_id, member)
            ) WITHOUT ROWID;

            -- The routing a circle used before its routing last changed —
            -- its routing id and relays — and the epoch it changed at, kept
            -- while an epoch that used it can still be fetched (the
            -- retained-history windows): its traffic is fetched again at the
            -- address it was sent to (`app-components/nostr-routing-v1.md`
            -- 56-62), and listened at for a day from the row's own write.
            -- Relay URLs at rest, here only; dropped with the circle.
            CREATE TABLE IF NOT EXISTS routing_history (
                mls_group_id BLOB NOT NULL,
                until_epoch INTEGER NOT NULL,
                nostr_group_id BLOB NOT NULL,
                relays TEXT NOT NULL,
                written_at INTEGER NOT NULL,
                PRIMARY KEY (mls_group_id, until_epoch)
            ) WITHOUT ROWID;
            CREATE INDEX IF NOT EXISTS idx_routing_history_nostr_group_id
                ON routing_history(nostr_group_id);

            -- Upgrade-only (T-UPGRADE-ONLY): the invitees and relays an
            -- earlier version kept. Nothing writes or reads it; the purge at
            -- open and a circle's deletion need it to exist.
            CREATE TABLE IF NOT EXISTS welcome_routes (
                mls_group_id BLOB NOT NULL,
                recipient TEXT NOT NULL,
                relays TEXT NOT NULL,
                not_after INTEGER,
                PRIMARY KEY (mls_group_id, recipient)
            ) WITHOUT ROWID;

            -- A change the user asked for that is not yet made: the id of
            -- the commit that carries it, or of the queued change it will be
            -- made from, and the members it removes (each id behind its
            -- two-byte length; none for any other change), until it is made,
            -- undone or dropped. Dropped with the circle.
            CREATE TABLE IF NOT EXISTS asked_changes (
                mls_group_id BLOB NOT NULL,
                asked BLOB NOT NULL,
                removes BLOB NOT NULL,
                PRIMARY KEY (mls_group_id, asked)
            ) WITHOUT ROWID;

            -- A Welcome whose end its circle was already told, by its id:
            -- every inbox relay refused it as too large, or its time to be
            -- sent passed. Dropped with the circle.
            CREATE TABLE IF NOT EXISTS welcomes_told (
                mls_group_id BLOB NOT NULL,
                message_id BLOB NOT NULL,
                PRIMARY KEY (mls_group_id, message_id)
            ) WITHOUT ROWID;

            -- Upgrade-only (`T-UPGRADE-ONLY`): what an earlier version kept
            -- of a circle's input, each the signed event exactly as a relay
            -- served it (ciphertext under the circle's epoch key), until the
            -- engine has answered for it. No row is added any more; the table
            -- is made in every store so no reader has to ask whether it is
            -- there. `asked` = 2 marks one the engine last had no room for,
            -- which holds no send. Dropped with the circle.
            CREATE TABLE IF NOT EXISTS kept_input (
                event_id BLOB PRIMARY KEY,
                mls_group_id BLOB NOT NULL,
                seq INTEGER NOT NULL,
                change INTEGER NOT NULL,
                asked INTEGER NOT NULL DEFAULT 0,
                event TEXT NOT NULL
            ) WITHOUT ROWID;

            -- Where a relay stopped vouching for a routing id's history:
            -- the `since` of a REQ the relay was left out of the circle's
            -- end-of-stored-events coverage for (not connected when it was
            -- issued, or silent past the bounded wait). The next REQ to that
            -- relay for that id asks from here, and the row goes once the
            -- relay has answered a REQ that reached back this far. A relay
            -- URL at rest, here only; dropped with the circle, and with a
            -- prior routing id once the window forgets it. The inbox stream's
            -- floors are kept under the key `inbox_1059`, which no 32-byte
            -- routing id can be: written for each relay before its inbox REQ,
            -- gone at that REQ's end of stored events.
            CREATE TABLE IF NOT EXISTS relay_floors (
                nostr_group_id BLOB NOT NULL,
                relay TEXT NOT NULL,
                since_secs INTEGER NOT NULL,
                PRIMARY KEY (nostr_group_id, relay)
            ) WITHOUT ROWID;

            -- Groups whose circle has ended on this device and whose MLS
            -- state is still to be forgotten: kept because the engine could
            -- not read them, or for an invitation held unanswered. Asked
            -- about at every foreground drive and every open until forgotten
            -- or joined anew. A group id at rest, here only.
            CREATE TABLE IF NOT EXISTS left_groups (
                mls_group_id BLOB PRIMARY KEY
            ) WITHOUT ROWID;

            -- Gift wraps the user chose to accept, written before the engine
            -- ingests the Welcome and removed when the joined circle's row
            -- commits. A join the engine hands back at an open becomes a
            -- circle only with a row here: the engine joins any Welcome it is
            -- handed, so this is the user's consent, not the engine's — given
            -- to the inviter the invitation showed (`inviter`, the seal
            -- author's raw key), whom the join's MLS-authenticated welcomer
            -- must be.
            CREATE TABLE IF NOT EXISTS accept_intents (
                gift_wrap_id BLOB PRIMARY KEY,
                inviter BLOB NOT NULL
            ) WITHOUT ROWID;

            -- Public-profile (kind-0) metadata cache. Keyed by pubkey (hex);
            -- there is deliberately NO circle/group column (a group id must
            -- never touch a profile row — asserted by a PRAGMA table_info test
            -- in storage_profile.rs). `state` is 0=Unknown / 1=Known (a fetched
            -- but empty `{}` kind-0 is Known). `event_created_at` is the winning
            -- kind-0's created_at (the newer-wins gate); `fetched_at` is the TTL
            -- base. This cache replaced the legacy MLS in-group avatar tables at
            -- the public-profile cutover (D11).
            --
            -- `miss_count` / `next_retry_at` back the miss-aware negative cache
            -- (see storage_profile::record_profile_misses). They are listed here
            -- for a FRESH database; a pre-existing database gets them from the
            -- one-shot `migrate_add_profile_miss_columns` ALTER below. Defaults
            -- 0/0 make a pre-migration row behave exactly as it did before.
            CREATE TABLE IF NOT EXISTS profiles (
                pubkey            TEXT PRIMARY KEY,
                metadata_json     TEXT NOT NULL DEFAULT '{}',
                state             INTEGER NOT NULL DEFAULT 0,
                event_created_at  INTEGER NOT NULL DEFAULT 0,
                fetched_at        INTEGER NOT NULL,
                miss_count        INTEGER NOT NULL DEFAULT 0,
                next_retry_at     INTEGER NOT NULL DEFAULT 0
            );
            CREATE INDEX IF NOT EXISTS idx_profiles_fetched
                ON profiles(fetched_at);

            -- Durable outbox for the local user's OWN kind-0: what has been
            -- saved locally but not yet published, and how far the last publish
            -- actually got. Keyed by pubkey (hex) like every other profile
            -- table, with NO circle/group column.
            --
            -- The row is NEVER deleted while an identity lives — the wipe and
            -- the retraction cancel RESET it in place. Deleting it would restart
            -- `local_version` at 0, so a save made after the delete would look
            -- older than a publish recorded before it and the compare-and-set in
            -- `commit_profile_sync` would clear a pending edit it never
            -- published.
            --
            -- Two coverage counters, because published and readable-by-every-
            -- peer are different facts: `published_version` is the newest
            -- version at least ONE relay acknowledged, `synced_version` the
            -- newest version EVERY usable pool relay serves. A peer's
            -- relay-assignment salt is private to their install, so an edit that
            -- landed on some relays is still the old name for anyone assigned
            -- elsewhere. Hence: pending = `local_version > synced_version`.
            --
            -- `edits_json` is the accumulated `PendingEdits` set, a pending
            -- photo removal included (see crate::profile::outbox),
            -- `picture_staged` marks sanitized bytes
            -- cached with an empty `url` awaiting a Blossom upload, and
            -- `sync_attempts` / `next_retry_at` carry the persisted retry ladder
            -- (crate::profile::PROFILE_SYNC_BACKOFF_SECS) so an auto-retry
            -- trigger cannot re-dial the whole pool on every foreground.
            CREATE TABLE IF NOT EXISTS profile_sync_state (
                pubkey            TEXT PRIMARY KEY,
                local_version     INTEGER NOT NULL DEFAULT 0,
                synced_version    INTEGER NOT NULL DEFAULT 0,
                published_version INTEGER NOT NULL DEFAULT 0,
                edits_json        TEXT    NOT NULL DEFAULT '{}',
                picture_staged    INTEGER NOT NULL DEFAULT 0,
                sync_attempts     INTEGER NOT NULL DEFAULT 0,
                next_retry_at     INTEGER NOT NULL DEFAULT 0,
                -- The usable pool the own profile's coverage was last settled
                -- against (JSON array of relay URLs); NULL until it has been.
                covered_pool_json TEXT
            );

            -- The one signed kind-0 the outbox still owes to part of the pool,
            -- and the pool relays known to serve it (JSON array of URLs). A row
            -- exists only for an event that carries every pending item at
            -- `version` = `profile_sync_state.local_version` and that at least
            -- one relay acknowledged; every write that bumps `local_version`
            -- deletes it, so a retry can never re-send a superseded profile.
            CREATE TABLE IF NOT EXISTS profile_publish_debt (
                pubkey       TEXT    PRIMARY KEY,
                version      INTEGER NOT NULL,
                event_json   TEXT    NOT NULL,
                covered_json TEXT    NOT NULL DEFAULT '[]'
            );

            -- Cached, re-encoded profile pictures. Keyed by pubkey (hex), again
            -- with NO circle/group column. `url` never crosses the FFI (D2);
            -- `sha256` is the raw-download content-address commitment;
            -- `canonical` (512px) and `thumbnail` (256px) are the render tiers,
            -- encrypted at rest by SQLCipher like every other page.
            --
            -- A row with an EMPTY `url` is a STAGED own picture: sanitized bytes
            -- saved locally whose public URL does not exist yet because the
            -- Blossom upload has not succeeded. `commit_profile_sync` re-stamps
            -- the row with the real URL once it does.
            CREATE TABLE IF NOT EXISTS profile_pictures (
                pubkey     TEXT PRIMARY KEY,
                url        TEXT NOT NULL,
                sha256     BLOB NOT NULL,
                canonical  BLOB NOT NULL,
                thumbnail  BLOB NOT NULL,
                updated_at INTEGER NOT NULL
            );

            -- Append-only ledger of relays that have observed this install's
            -- LOCATION-plane traffic, and are therefore permanently excluded
            -- from the profile-plane pool (see crate::profile::relay_pool).
            --
            -- Deliberately a FLAT URL SET: there is NO circle / group column
            -- (structurally asserted by a PRAGMA table_info test in
            -- storage_profile.rs). A per-circle ledger would record which
            -- relays carry WHICH group, i.e. co-membership routing metadata
            -- that not even a local table should hold. Knowing only that a URL
            -- is contaminated is enough to exclude it, so the group linkage is
            -- never stored in the first place.
            --
            -- Append-only by design: contamination is HISTORICAL. A relay that
            -- routed a circle's kind-445 last month saw those events, and
            -- leaving the circle does not un-see them — rows are therefore never
            -- deleted on circle teardown (no `delete_circle` cascade), only on a
            -- full account wipe.
            --
            -- `url` is stored NORMALIZED (storage_relay_prefs::normalize_url) so
            -- a trailing-slash / case variant cannot re-admit a contaminated
            -- relay. `source` records how the relay entered the ledger —
            -- 'circle_routing' | 'inbox' | 'welcome' | 'key_package' — for
            -- diagnostics only; exclusion never branches on it. `first_seen` is
            -- the unix second the relay was first recorded (kept for audit, not
            -- for expiry: contamination never expires).
            CREATE TABLE IF NOT EXISTS contaminated_relays (
                url        TEXT PRIMARY KEY,
                source     TEXT NOT NULL,
                first_seen INTEGER NOT NULL
            );

            -- The local member directory: everyone this device currently shares
            -- a circle with, plus everyone it shared one with in the last
            -- `DIRECTORY_RETENTION_DAYS` (see storage_member_directory).
            --
            -- Deliberately NO circle / group column, and none may ever be added
            -- (`INV-D-DIRECTORY-HOLDS-NO-CIRCLE-IDENTIFIER`; structurally
            -- asserted by a PRAGMA table_info test in
            -- storage_member_directory.rs). The table records PEOPLE, never
            -- which circle a person came from: `sync_co_members` writes the
            -- UNION across all circles in one pass, so no row can be attributed
            -- to a circle even by write timing.
            --
            -- `last_shared_day` is a DAY bucket, never unix seconds: a
            -- second-granularity stamp re-encodes the write cluster that the
            -- union rewrite exists to destroy. `purge_after` is the one derived
            -- second value, and it is day-aligned by construction
            -- (`(last_shared_day + retention) * 86400`), so it discloses
            -- nothing finer either.
            --
            -- WITHOUT ROWID for the same reason, and it is load-bearing: an
            -- implicit rowid is an arrival-order counter, and each sync pass
            -- inserts that pass's NEW pubkeys in sorted order, so a descending
            -- pubkey step between consecutive rowids marks a batch boundary —
            -- these people arrived together, i.e. a circle's roster. That is
            -- the `first_seen_day` partition leak the schema drops, re-created
            -- implicitly by the storage engine. WITHOUT ROWID stores the rows in
            -- primary-key order instead, so no arrival order is recoverable, and
            -- the row is more compact besides. `PRAGMA table_info` never reports
            -- a rowid, so this is pinned by reading `sqlite_master` instead.
            --
            -- `purge_after` is NOT NULL with `9223372036854775807` (i64::MAX)
            -- meaning NEVER — the sentinel a current co-member carries. NULL
            -- was rejected because it breaks every read: `>= now` drops the
            -- row, `ORDER BY` sorts NULLs first, and min()/count(col)/BETWEEN/
            -- NOT IN silently exclude them.
            --
            -- `is_current` and `tier` are kept in lockstep (`is_current = 1`
            -- exactly when `tier = 0`) by the single writer in
            -- storage_member_directory; `rank_key` is the materialized
            -- within-tier sort key. A test pins all three so they cannot drift.
            CREATE TABLE IF NOT EXISTS member_directory (
                pubkey           TEXT PRIMARY KEY,
                is_current       INTEGER NOT NULL DEFAULT 0,
                last_shared_day  INTEGER NOT NULL DEFAULT 0,
                tier             INTEGER NOT NULL,
                rank_key         INTEGER NOT NULL,
                purge_after      INTEGER NOT NULL
            ) WITHOUT ROWID;
            ",
        )?;

        // Best-effort migration off the legacy plaintext `contacts.avatar_path`
        // column. Sentinel-gated so it runs at most once per database.
        Self::migrate_legacy_avatar_paths(&conn)?;

        // One-shot drop of the legacy MLS in-group avatar tables at the
        // public-profile cutover. Sentinel-gated so it runs at most once.
        Self::migrate_drop_legacy_avatar_tables(&conn)?;

        // Profile-plane miss cache: additive ALTER of the EXISTING `profiles`
        // table (never a drop — that would blank every cached display name).
        Self::migrate_add_profile_miss_columns(&conn)?;

        // Epoch-rotation bookkeeping: additive ALTER of the EXISTING
        // `circle_health` table, for the same reason.
        Self::migrate_add_rotation_columns(&conn)?;

        // The pool the own profile's coverage was settled against. NULL on an
        // existing row, deliberately: nothing recorded which relays an earlier
        // build's publish covered, so each install checks once.
        if !Self::table_has_column(&conn, "profile_sync_state", "covered_pool_json")? {
            conn.execute_batch(
                "ALTER TABLE profile_sync_state ADD COLUMN covered_pool_json TEXT;",
            )?;
        }

        // Last, so the stamp says every step above ran. Raised only: a store a
        // later build stamped keeps its stamp, and this build's read-only
        // preview answers "unknown" for it.
        let stamped: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if stamped < SCHEMA_VERSION {
            conn.execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION};"))?;
        }

        Ok(())
    }

    /// Sentinel for whether the `profiles` miss-cache columns have been added.
    const PROFILE_MISS_COLUMNS_KEY: &'static str = "profile_miss_columns_v1";

    /// One-shot, sentinel-guarded addition of the `profiles.miss_count` and
    /// `profiles.next_retry_at` columns backing the miss-aware negative cache
    /// (see [`CircleStorage::record_profile_misses`]).
    ///
    /// `CREATE TABLE IF NOT EXISTS` does **not** alter an existing table, so a
    /// database created before these columns existed would otherwise keep the
    /// old five-column shape forever and every miss-cache statement would fail
    /// with `no such column`. This runs the two `ALTER TABLE … ADD COLUMN`
    /// statements instead.
    ///
    /// # Why `ALTER`, never drop-and-recreate
    ///
    /// `profiles` is a *cache of other people's display names and avatars*. Dropping it would blank every
    /// member name on upgrade and make the first launch refetch the entire
    /// contact set at once — a visible regression AND a burst of relay traffic
    /// that undoes the per-author request spreading this whole feature exists
    /// to provide. `ALTER … ADD COLUMN … NOT NULL DEFAULT 0` keeps every row
    /// and gives it `miss_count = 0` / `next_retry_at = 0`, which makes a
    /// pre-existing row behave exactly as it did before the columns existed
    /// (no recorded miss, no pending backoff).
    ///
    /// Idempotent twice over: the [`Self::PROFILE_MISS_COLUMNS_KEY`] sentinel
    /// makes it once-per-database, and each `ALTER` is additionally guarded by
    /// [`Self::table_has_column`] so a fresh database (whose `CREATE TABLE`
    /// above already declares both columns) is a clean no-op rather than a
    /// `duplicate column name` error.
    fn migrate_add_profile_miss_columns(conn: &Connection) -> Result<()> {
        let already: Option<String> = conn
            .query_row(
                "SELECT value FROM user_settings WHERE key = ?1",
                params![Self::PROFILE_MISS_COLUMNS_KEY],
                |r| r.get::<_, String>(0),
            )
            .optional()?;
        if already.is_some() {
            return Ok(());
        }

        let mut added = 0usize;
        if !Self::table_has_column(conn, "profiles", "miss_count")? {
            conn.execute_batch(
                "ALTER TABLE profiles ADD COLUMN miss_count INTEGER NOT NULL DEFAULT 0;",
            )?;
            added += 1;
        }
        if !Self::table_has_column(conn, "profiles", "next_retry_at")? {
            conn.execute_batch(
                "ALTER TABLE profiles ADD COLUMN next_retry_at INTEGER NOT NULL DEFAULT 0;",
            )?;
            added += 1;
        }

        conn.execute(
            "INSERT OR REPLACE INTO user_settings (key, value) VALUES (?1, '1')",
            params![Self::PROFILE_MISS_COLUMNS_KEY],
        )?;
        if added > 0 {
            log::info!("profile migration: added {added} miss-cache column(s) to `profiles`");
        }
        Ok(())
    }

    /// Sentinel for whether the `circle_health` rotation columns have been
    /// added.
    const ROTATION_COLUMNS_KEY: &'static str = "circle_rotation_columns_v1";

    /// One-shot, sentinel-guarded addition of
    /// `circle_health.last_epoch_change_seen_at_ms` and
    /// `circle_health.last_rotation_at_ms`, the two instants the epoch-rotation
    /// repair gates read (`circle::rotation`).
    ///
    /// `CREATE TABLE IF NOT EXISTS` does not alter an existing table, so a
    /// database created before these columns existed would keep the two-column
    /// shape and every rotation statement would fail with `no such column`.
    /// Additive `ALTER`, never a drop: `circle_health` carries the delivery
    /// timestamps the "sharing paused" banner derives from, and recreating the
    /// table would erase every circle's history of when it last worked — turning
    /// an upgrade into a banner that cannot fire.
    ///
    /// Both columns are nullable with no default, so a pre-existing row reads
    /// exactly as a circle that has never rotated and never been seen to change
    /// epoch — which is the truth, and which the gates treat as "no evidence"
    /// rather than "too recent".
    ///
    /// Idempotent twice over, like [`Self::migrate_add_profile_miss_columns`]:
    /// the sentinel makes it once-per-database and [`Self::table_has_column`]
    /// makes a fresh database (whose `CREATE TABLE` already declares both) a
    /// clean no-op rather than a `duplicate column name` error.
    fn migrate_add_rotation_columns(conn: &Connection) -> Result<()> {
        let already: Option<String> = conn
            .query_row(
                "SELECT value FROM user_settings WHERE key = ?1",
                params![Self::ROTATION_COLUMNS_KEY],
                |r| r.get::<_, String>(0),
            )
            .optional()?;
        if already.is_some() {
            return Ok(());
        }

        let mut added = 0usize;
        for column in [
            "last_epoch_change_seen_at_ms",
            "last_rotation_at_ms",
            "last_inbound_event_at_ms",
        ] {
            if !Self::table_has_column(conn, "circle_health", column)? {
                // The column names are compile-time constants from the array
                // above, never user input.
                conn.execute_batch(&format!(
                    "ALTER TABLE circle_health ADD COLUMN {column} INTEGER;"
                ))?;
                added += 1;
            }
        }

        conn.execute(
            "INSERT OR REPLACE INTO user_settings (key, value) VALUES (?1, '1')",
            params![Self::ROTATION_COLUMNS_KEY],
        )?;
        if added > 0 {
            log::info!("circle migration: added {added} rotation column(s) to `circle_health`");
        }
        Ok(())
    }

    /// Returns whether `table` currently has a column named `column`.
    ///
    /// Used by schema migrations to detect a legacy table shape without failing
    /// on a table that does not exist yet.
    fn table_has_column(conn: &Connection, table: &str, column: &str) -> Result<bool> {
        // `PRAGMA table_info` takes an identifier, not a bind parameter; the
        // arguments here are compile-time constants, never user input.
        let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let name: String = row.get(1)?;
            if name == column {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Sentinel for whether the legacy `avatar_path` migration has run.
    const AVATAR_PATH_MIGRATED_KEY: &'static str = "avatar_path_migrated_v1";

    /// Sentinel for whether the public-profile migration's legacy-table drop has
    /// run.
    const PROFILE_MIGRATION_KEY: &'static str = "profile_migration_v1";

    /// One-shot, sentinel-guarded drop of the legacy MLS in-group avatar tables
    /// (`avatar_assignments`, `circle_salts`, `avatar_blobs`) removed at the
    /// public-profile migration cutover (see
    /// `docs/PUBLIC_PROFILE_MIGRATION_PLAN.md` §4.3 / §4.2).
    ///
    /// `avatar_assignments` carries foreign keys INTO `avatar_blobs` (it is the
    /// child), so the referencing tables (`avatar_assignments`, `circle_salts`)
    /// are dropped BEFORE the referenced `avatar_blobs` — dropping the child
    /// first is FK-safe regardless of whether `foreign_keys` enforcement is on
    /// (this connection leaves it at `SQLite`'s default OFF; the ordering is the
    /// guard the security review asked for, F10). The drops run in one
    /// transaction so a mid-migration crash cannot leave a partially-dropped
    /// set. Idempotent via the [`PROFILE_MIGRATION_KEY`] sentinel in
    /// `user_settings`; `DROP TABLE IF EXISTS` also makes a brand-new database
    /// (which never created these tables) a clean no-op.
    fn migrate_drop_legacy_avatar_tables(conn: &Connection) -> Result<()> {
        let already: Option<String> = conn
            .query_row(
                "SELECT value FROM user_settings WHERE key = ?1",
                params![Self::PROFILE_MIGRATION_KEY],
                |r| r.get::<_, String>(0),
            )
            .optional()?;
        if already.is_some() {
            return Ok(());
        }

        conn.execute_batch(
            r"
            BEGIN;
            DROP TABLE IF EXISTS avatar_assignments;
            DROP TABLE IF EXISTS circle_salts;
            DROP TABLE IF EXISTS avatar_blobs;
            COMMIT;
            ",
        )?;

        conn.execute(
            "INSERT OR REPLACE INTO user_settings (key, value) VALUES (?1, '1')",
            params![Self::PROFILE_MIGRATION_KEY],
        )?;
        log::info!("profile migration: dropped legacy in-group avatar tables");
        Ok(())
    }

    /// Best-effort migration off the legacy plaintext `contacts.avatar_path`
    /// column.
    ///
    /// For every contact row that still carries a non-null `avatar_path`, this
    /// best-effort deletes the referenced on-disk file (same `remove_file`
    /// primitive used by the encryption migration) and nulls the column. It
    /// does **not** import legacy images — users re-pick once post-upgrade —
    /// and it does **not** `DROP COLUMN` (which is SQLite-version-gated);
    /// instead it orphans the column the same way `precision_label` is left in
    /// place. Idempotent via the [`AVATAR_PATH_MIGRATED_KEY`] sentinel in
    /// `user_settings`.
    ///
    /// # Security honesty
    ///
    /// This is **NOT** a secure erase. Rust's std has no secure-delete
    /// primitive, and on flash / F2FS / SSD wear-leveling the prior plaintext
    /// (and any OS-generated thumbnail of it — which may carry GPS EXIF) can
    /// persist in unallocated pages. Disclosed as a residual; see SECURITY.md.
    fn migrate_legacy_avatar_paths(conn: &Connection) -> Result<()> {
        let already: Option<String> = conn
            .query_row(
                "SELECT value FROM user_settings WHERE key = ?1",
                params![Self::AVATAR_PATH_MIGRATED_KEY],
                |r| r.get::<_, String>(0),
            )
            .optional()?;
        if already.is_some() {
            return Ok(());
        }

        // Collect non-null legacy paths. The column may not exist on a
        // brand-new database created after this migration was introduced — but
        // we always create `contacts` with `avatar_path` in the schema above,
        // so the SELECT is safe.
        let paths: Vec<String> = {
            let mut stmt =
                conn.prepare("SELECT avatar_path FROM contacts WHERE avatar_path IS NOT NULL")?;
            let rows = stmt
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            rows
        };

        for path in &paths {
            // Best-effort delete — do not fail the migration if the file is
            // already gone or unreadable. NOT a secure erase (see doc comment).
            let _ = std::fs::remove_file(path);
        }

        // Null the orphaned column and record the sentinel atomically.
        conn.execute("UPDATE contacts SET avatar_path = NULL", [])?;
        conn.execute(
            "INSERT OR REPLACE INTO user_settings (key, value) VALUES (?1, '1')",
            params![Self::AVATAR_PATH_MIGRATED_KEY],
        )?;

        if !paths.is_empty() {
            log::info!(
                "avatar_path migration: nulled {} legacy contact avatar path(s) and \
                 best-effort deleted the referenced files (not a secure erase)",
                crate::log_alias::bucket(paths.len())
            );
        }
        Ok(())
    }

    // ==================== Circle Operations ====================

    /// Saves a circle to the database.
    ///
    /// If a circle with the same `mls_group_id` exists, it will be updated.
    ///
    /// The display name is normalized by [`sanitize_circle_name`] on the way in,
    /// as it is in the other writer ([`Self::record_processed_invitation`]) and
    /// on the way out — the same write-AND-read wiring the kind-0 name cache
    /// uses, and for the same reason: the write side cleans everything stored
    /// from now on, the read side covers rows an upgraded install already holds.
    ///
    /// Returns the circle as it was actually STORED, for the same reason
    /// [`Self::write_profile_row`] does: `create_circle` hands its result
    /// straight back to the UI, so a caller rendering the struct it assembled
    /// would render exactly the text this write had just sanitized away.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn save_circle(&self, circle: &Circle) -> Result<Circle> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;

        // Serialize relays as JSON array
        let relays_json = serde_json::to_string(&circle.relays)
            .map_err(|e| CircleError::Storage(format!("Failed to serialize relays: {e}")))?;

        // Bind the sanitized name once and write THAT, so what is returned and
        // what lands in the row cannot drift apart.
        let circle = Circle {
            mls_group_id: circle.mls_group_id.clone(),
            nostr_group_id: circle.nostr_group_id,
            display_name: sanitize_circle_name(circle.display_name.clone()),
            circle_type: circle.circle_type,
            relays: circle.relays.clone(),
            created_at: circle.created_at,
            updated_at: circle.updated_at,
        };

        conn.execute(
            r"
            INSERT INTO circles (mls_group_id, nostr_group_id, display_name, circle_type, relays, created_at, updated_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
            ON CONFLICT(mls_group_id) DO UPDATE SET
                nostr_group_id = excluded.nostr_group_id,
                display_name = excluded.display_name,
                circle_type = excluded.circle_type,
                relays = excluded.relays,
                updated_at = excluded.updated_at
            ",
            params![
                circle.mls_group_id.as_slice(),
                &circle.nostr_group_id[..],
                &circle.display_name,
                circle.circle_type.as_str(),
                &relays_json,
                circle.created_at,
                circle.updated_at,
            ],
        )?;

        Ok(circle)
    }

    /// Retrieves a circle by its MLS group ID.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn get_circle(&self, mls_group_id: &GroupId) -> Result<Option<Circle>> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;

        let result = conn
            .query_row(
                r"
                SELECT mls_group_id, nostr_group_id, display_name, circle_type, relays, created_at, updated_at
                FROM circles
                WHERE mls_group_id = ?1
                ",
                params![mls_group_id.as_slice()],
                |row| {
                    let mls_group_id: Vec<u8> = row.get(0)?;
                    let nostr_group_id: Vec<u8> = row.get(1)?;
                    let display_name: String = row.get(2)?;
                    let circle_type_str: String = row.get(3)?;
                    let relays_json: String = row.get(4)?;
                    let created_at: i64 = row.get(5)?;
                    let updated_at: i64 = row.get(6)?;

                    Ok((
                        mls_group_id,
                        nostr_group_id,
                        display_name,
                        circle_type_str,
                        relays_json,
                        created_at,
                        updated_at,
                    ))
                },
            )
            .optional()?;

        match result {
            Some((
                mls_group_id,
                nostr_group_id,
                display_name,
                circle_type_str,
                relays_json,
                created_at,
                updated_at,
            )) => {
                let nostr_group_id: [u8; 32] = nostr_group_id.try_into().map_err(|_| {
                    CircleError::InvalidData("Invalid nostr_group_id length".to_string())
                })?;

                let circle_type = CircleType::parse(&circle_type_str).ok_or_else(|| {
                    CircleError::InvalidData(format!("Invalid circle_type: {circle_type_str}"))
                })?;

                let relays: Vec<String> = serde_json::from_str(&relays_json)
                    .map_err(|e| CircleError::InvalidData(format!("Invalid relays JSON: {e}")))?;

                Ok(Some(Circle {
                    mls_group_id: GroupId::from_slice(&mls_group_id),
                    nostr_group_id,
                    // Sanitized on the way OUT as well as in, for the rows an
                    // upgraded install already holds: nothing rewrites a
                    // circle row until its group is renamed, i.e. possibly
                    // never. The sanitizer is idempotent, so a row written by
                    // the current code passes through unchanged.
                    display_name: sanitize_circle_name(display_name),
                    circle_type,
                    relays,
                    created_at,
                    updated_at,
                }))
            }
            None => Ok(None),
        }
    }

    /// Retrieves all circles.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn get_all_circles(&self) -> Result<Vec<Circle>> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        Self::all_circles_in(&conn)
    }

    /// [`Self::get_all_circles`] over a connection the caller holds, so the
    /// read-only preview lists by the same statement and decoding.
    pub(super) fn all_circles_in(conn: &Connection) -> Result<Vec<Circle>> {
        let mut stmt = conn.prepare(
            r"
            SELECT mls_group_id, nostr_group_id, display_name, circle_type, relays, created_at, updated_at
            FROM circles
            ORDER BY updated_at DESC
            ",
        )?;

        let circles = stmt
            .query_map([], |row| {
                let mls_group_id: Vec<u8> = row.get(0)?;
                let nostr_group_id: Vec<u8> = row.get(1)?;
                let display_name: String = row.get(2)?;
                let circle_type_str: String = row.get(3)?;
                let relays_json: String = row.get(4)?;
                let created_at: i64 = row.get(5)?;
                let updated_at: i64 = row.get(6)?;

                Ok((
                    mls_group_id,
                    nostr_group_id,
                    display_name,
                    circle_type_str,
                    relays_json,
                    created_at,
                    updated_at,
                ))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;

        circles
            .into_iter()
            .map(
                |(
                    mls_group_id,
                    nostr_group_id,
                    display_name,
                    circle_type_str,
                    relays_json,
                    created_at,
                    updated_at,
                )| {
                    let nostr_group_id: [u8; 32] = nostr_group_id.try_into().map_err(|_| {
                        CircleError::InvalidData("Invalid nostr_group_id length".to_string())
                    })?;

                    let circle_type = CircleType::parse(&circle_type_str).ok_or_else(|| {
                        CircleError::InvalidData(format!("Invalid circle_type: {circle_type_str}"))
                    })?;

                    let relays: Vec<String> = serde_json::from_str(&relays_json).map_err(|e| {
                        CircleError::InvalidData(format!("Invalid relays JSON: {e}"))
                    })?;

                    Ok(Circle {
                        mls_group_id: GroupId::from_slice(&mls_group_id),
                        nostr_group_id,
                        // See `get_circle`: read-side sanitization covers rows
                        // stored before the sanitizer was wired.
                        display_name: sanitize_circle_name(display_name),
                        circle_type,
                        relays,
                        created_at,
                        updated_at,
                    })
                },
            )
            .collect()
    }

    /// Deletes a circle by its MLS group ID.
    ///
    /// Also deletes associated membership and UI state.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    /// Deletes a circle and every related row atomically: UI state,
    /// memberships, the per-group gift-wrap dedup rows (`processed_gift_wraps`,
    /// except the empty-blob failure sentinels — see below), the M7
    /// staged-commit marker, the per-group sync cursor (`sync_cursors`) with
    /// its catch-up sweep state (`catchup_backfill_floors`,
    /// `catchup_cutoff_holds`), and last-known locations.
    ///
    /// Idempotent: deleting a circle that does not exist is not an error,
    /// it simply logs and returns `Ok(false)`.
    ///
    /// Returns `Ok(true)` if the circle row existed and was removed.
    ///
    /// # Errors
    ///
    /// Returns an error if any step of the cascade fails. The transaction
    /// is rolled back on error so partial state cannot leak.
    pub fn delete_circle(&self, mls_group_id: &GroupId) -> Result<bool> {
        self.delete_left_circle(mls_group_id, false)
    }

    /// [`Self::delete_circle`] for a circle that has been left: when
    /// `group_kept`, its MLS group was kept unforgotten, and it is put on the
    /// list of left groups still to forget ([`Self::left_groups`]) in the
    /// same transaction, so no restart loses it.
    ///
    /// # Errors
    ///
    /// As [`Self::delete_circle`].
    pub fn delete_left_circle(&self, mls_group_id: &GroupId, group_kept: bool) -> Result<bool> {
        let mut conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;

        // Wrap the entire cascade in a transaction so a mid-cascade failure
        // cannot leave orphaned rows (e.g. last_known_locations referencing a
        // circle that has already been removed).
        let tx = conn.transaction()?;

        // Resolve nostr_group_id for last-known-location cleanup before we
        // drop the row (last_known_locations is keyed by nostr_group_id, not
        // mls_group_id).
        let nostr_group_id: Option<Vec<u8>> = tx
            .query_row(
                "SELECT nostr_group_id FROM circles WHERE mls_group_id = ?1",
                params![mls_group_id.as_slice()],
                |row| row.get(0),
            )
            .optional()?;

        let existed = nostr_group_id.is_some();
        // Every routing id the circle names — its own, and each a rotation
        // left it — keys state that goes with the circle: rows under one
        // another circle names too are that circle's as much as this one's.
        let mut ids: Vec<Vec<u8>> = tx
            .prepare("SELECT DISTINCT nostr_group_id FROM routing_history WHERE mls_group_id = ?1")?
            .query_map(params![mls_group_id.as_slice()], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        ids.extend(nostr_group_id);
        for ngid in &ids {
            drop_id_keyed_rows(&tx, ngid)?;
            // A circle coming back under the id re-seeds rather than resuming
            // at a stale floor — unless another circle still listens there.
            if !named_by_another(&tx, ngid, mls_group_id)? {
                drop_stream_state(&tx, ngid)?;
            }
        }

        // Delete in order respecting foreign key constraints
        tx.execute(
            "DELETE FROM circle_ui_state WHERE mls_group_id = ?1",
            params![mls_group_id.as_slice()],
        )?;
        tx.execute(
            "DELETE FROM circle_memberships WHERE mls_group_id = ?1",
            params![mls_group_id.as_slice()],
        )?;
        // The leave markers outlive nothing: a circle that is gone has no
        // leave to be in progress, a stale intent would make a LATER
        // eviction from a re-joined group read as voluntary, and a kept
        // successor would carry on there a leave nobody asked of it.
        tx.execute(
            "DELETE FROM user_settings WHERE key IN (?1, ?2, ?3, ?4, ?5)",
            params![
                Self::leave_press_key(mls_group_id),
                Self::leave_intent_key(mls_group_id),
                Self::leave_recorded_key(mls_group_id),
                Self::leave_successor_key(mls_group_id),
                Self::directory_sever_key(mls_group_id)
            ],
        )?;
        tx.execute(
            "DELETE FROM circles WHERE mls_group_id = ?1",
            params![mls_group_id.as_slice()],
        )?;
        // Wipe-on-LEAVE for the per-group gift-wrap dedup rows. Bound to the
        // fn param `mls_group_id` (not the tx-local `ngid`) and placed
        // alongside the circle/membership deletes so a resolvable circle always
        // purges its dedup rows regardless of the `if let Some(ngid)` branch.
        //
        // FIX-2 boundary: terminal-failure sentinel rows store an EMPTY
        // `mls_group_id` blob (see `record_gift_wrap_failure`), so this
        // per-group delete intentionally does NOT purge them on leave — they
        // age out only via `prune_processed_gift_wraps`' retention window.
        tx.execute(
            "DELETE FROM processed_gift_wraps WHERE mls_group_id = ?1",
            params![mls_group_id.as_slice()],
        )?;
        tx.execute(
            "DELETE FROM refused_redeliveries WHERE mls_group_id = ?1",
            params![mls_group_id.as_slice()],
        )?;
        tx.execute(
            "DELETE FROM refused_ranges WHERE mls_group_id = ?1",
            params![mls_group_id.as_slice()],
        )?;
        tx.execute(
            "DELETE FROM commit_notes WHERE mls_group_id = ?1",
            params![mls_group_id.as_slice()],
        )?;
        tx.execute(
            "DELETE FROM removal_targets WHERE mls_group_id = ?1",
            params![mls_group_id.as_slice()],
        )?;
        // The table names are constants, never input.
        for table in [
            // Upgrade-only (`T-UPGRADE-ONLY`): rows a failed purge left.
            "welcome_routes",
            "routing_history",
            "kept_input",
            "repair_marks",
            "asked_repairs",
            "epoch_stall_evidence",
            "dropped_removals",
            "asked_changes",
            "welcomes_told",
        ] {
            tx.execute(
                &format!("DELETE FROM {table} WHERE mls_group_id = ?1"),
                params![mls_group_id.as_slice()],
            )?;
        }
        if group_kept {
            tx.execute(
                "INSERT OR IGNORE INTO left_groups (mls_group_id) VALUES (?1)",
                params![mls_group_id.as_slice()],
            )?;
        }
        tx.commit()?;

        if !existed {
            log::debug!("delete_circle called for an unknown circle; no-op");
        }
        Ok(existed)
    }

    // ============ Leave intent + directory withdrawal bookkeeping ============

    /// The `user_settings` key carrying the leave-intent marker for one group.
    fn leave_intent_key(mls_group_id: &GroupId) -> String {
        format!("leave_intent_v1:{}", hex::encode(mls_group_id.as_slice()))
    }

    /// Upgrade-only (`T-UPGRADE-ONLY`): nothing writes this key now; an
    /// earlier version's still goes with its circle or its ended leave.
    fn leave_recorded_key(mls_group_id: &GroupId) -> String {
        format!("leave_recorded_v1:{}", hex::encode(mls_group_id.as_slice()))
    }

    fn leave_successor_key(mls_group_id: &GroupId) -> String {
        format!("leave_handover_v1:{}", hex::encode(mls_group_id.as_slice()))
    }

    /// A press of Leave no session has taken yet: its instant in unix
    /// seconds, then the gift wrap id (hex) of each accept that stood when it
    /// was made, which are the earlier choices.
    fn leave_press_key(mls_group_id: &GroupId) -> String {
        format!("leave_pressed_v1:{}", hex::encode(mls_group_id.as_slice()))
    }

    /// The `user_settings` key a removal of this device from the circle is
    /// marked under while it stands: `1` while its co-members' directory
    /// rows are owed their delete, `0` once that is made.
    fn directory_sever_key(mls_group_id: &GroupId) -> String {
        format!(
            "{}{}",
            Self::DIRECTORY_SEVER_PREFIX,
            hex::encode(mls_group_id.as_slice())
        )
    }

    const DIRECTORY_SEVER_PREFIX: &'static str = "directory_sever_v1:";

    /// Deletes every last-known location kept under a routing id the circle
    /// names or named: what its other members shared with this device.
    fn drop_peer_locations(tx: &rusqlite::Transaction<'_>, mls_group_id: &GroupId) -> Result<()> {
        tx.execute(
            "DELETE FROM last_known_locations WHERE nostr_group_id IN (
                 SELECT nostr_group_id FROM circles WHERE mls_group_id = ?1
                 UNION
                 SELECT nostr_group_id FROM routing_history WHERE mls_group_id = ?1)",
            params![mls_group_id.as_slice()],
        )?;
        Ok(())
    }

    /// Deletes what the other members of `mls_group_id` shared with this
    /// device under every routing id the circle has named: the circle ended
    /// for everyone in it. Idempotent.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails: nothing is deleted.
    pub fn delete_peer_locations(&self, mls_group_id: &GroupId) -> Result<()> {
        let mut conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        let tx = conn.transaction()?;
        Self::drop_peer_locations(&tx, mls_group_id)?;
        tx.commit()?;
        Ok(())
    }

    /// What this device keeps of a circle another member removed it from, in
    /// one transaction: the positions the other members shared under every
    /// routing id the circle has named are deleted, and their directory rows
    /// are owed a delete ([`Self::directory_sever_owed`]). Idempotent: a
    /// removal folded again owes no second one, which would delete a row
    /// learnt since.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails: nothing is written.
    pub fn fold_removal(&self, mls_group_id: &GroupId) -> Result<()> {
        let mut conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        let tx = conn.transaction()?;
        Self::drop_peer_locations(&tx, mls_group_id)?;
        tx.execute(
            "INSERT OR IGNORE INTO user_settings (key, value) VALUES (?1, '1')",
            params![Self::directory_sever_key(mls_group_id)],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// The circles whose co-members' directory rows are owed a delete: each
    /// was ended on this device by another member's commit, and no directory
    /// pass has completed since.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn directory_sever_owed(&self) -> Result<Vec<GroupId>> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        let mut stmt =
            conn.prepare("SELECT key FROM user_settings WHERE key LIKE ?1 AND value = '1'")?;
        let keys: Vec<String> = stmt
            .query_map(
                params![format!("{}%", Self::DIRECTORY_SEVER_PREFIX)],
                |row| row.get(0),
            )?
            .collect::<rusqlite::Result<_>>()?;
        Ok(keys
            .iter()
            .filter_map(|key| key.strip_prefix(Self::DIRECTORY_SEVER_PREFIX))
            .filter_map(|group| hex::decode(group).ok())
            .map(|group| GroupId::from_slice(&group))
            .collect())
    }

    /// Ends the debt [`Self::directory_sever_owed`] lists for `groups`: the
    /// delete is made, and not owed again while the removal stands.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn settle_directory_sever(&self, groups: &[GroupId]) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        for group in groups {
            conn.execute(
                "UPDATE user_settings SET value = '0' WHERE key = ?1",
                params![Self::directory_sever_key(group)],
            )?;
        }
        Ok(())
    }

    /// Forgets that this device was removed from the circle, whose copy
    /// stands: a later removal owes its own delete.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn clear_directory_sever(&self, mls_group_id: &GroupId) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        conn.execute(
            "DELETE FROM user_settings WHERE key = ?1",
            params![Self::directory_sever_key(mls_group_id)],
        )?;
        Ok(())
    }

    /// The member the leave of `mls_group_id` hands the circle to before it
    /// is asked (a pubkey, hex), kept by [`Self::mark_leave_intent`].
    ///
    /// # Errors
    ///
    /// As [`Self::mark_leave_intent`].
    pub fn leave_successor(&self, mls_group_id: &GroupId) -> Result<Option<String>> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        Ok(conn
            .query_row(
                "SELECT value FROM user_settings WHERE key = ?1",
                params![Self::leave_successor_key(mls_group_id)],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Records a press of Leave for a circle this device holds, at `at_secs`,
    /// before anything waits for the session: from here on the circle reads as
    /// being left ([`Self::leave_intent_at`]). Whether it was recorded; a
    /// circle with no row has nothing to leave.
    ///
    /// Kept apart from the mark the leave itself makes
    /// ([`Self::mark_leave_intent`]), which takes its place: a press that is
    /// refused leaves none, and a press is the later choice than each accept
    /// that stood when it was made, where a mark is the earlier one.
    ///
    /// # Errors
    ///
    /// As [`Self::mark_leave_intent`].
    pub fn record_leave_press(&self, mls_group_id: &GroupId, at_secs: i64) -> Result<bool> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        let recorded = conn.execute(
            "INSERT OR REPLACE INTO user_settings (key, value)
             SELECT ?1, ?2 || ' ' || COALESCE(
                 (SELECT group_concat(lower(hex(gift_wrap_id)), ' ') FROM accept_intents), '')
             FROM circles WHERE mls_group_id = ?3",
            params![
                Self::leave_press_key(mls_group_id),
                at_secs.to_string(),
                mls_group_id.as_slice()
            ],
        )?;
        Ok(recorded == 1)
    }

    /// Whether a press of Leave no session has taken stands for
    /// `mls_group_id` and was made after the accept of the gift wrap `accept`;
    /// with none named, whether one stands.
    ///
    /// # Errors
    ///
    /// As [`Self::mark_leave_intent`].
    pub fn leave_pressed_after(
        &self,
        mls_group_id: &GroupId,
        accept: Option<&[u8]>,
    ) -> Result<bool> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        let press: Option<String> = conn
            .query_row(
                "SELECT value FROM user_settings WHERE key = ?1",
                params![Self::leave_press_key(mls_group_id)],
                |row| row.get(0),
            )
            .optional()?;
        Ok(press.is_some_and(|press| accept.is_none_or(|id| press.contains(&hex::encode(id)))))
    }

    /// Makes a press of Leave that stands for `mls_group_id` the mark of its
    /// leave, one already marked keeping its instant.
    ///
    /// # Errors
    ///
    /// As [`Self::mark_leave_intent`].
    pub fn take_leave_press(&self, mls_group_id: &GroupId) -> Result<()> {
        let mut conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        let press = Self::leave_press_key(mls_group_id);
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT OR IGNORE INTO user_settings (key, value)
             SELECT ?1, substr(value, 1, instr(value, ' ') - 1)
             FROM user_settings WHERE key = ?2",
            params![Self::leave_intent_key(mls_group_id), press],
        )?;
        tx.execute("DELETE FROM user_settings WHERE key = ?1", params![press])?;
        tx.commit()?;
        Ok(())
    }

    /// Ends a press of Leave that was refused; a leave marked stays marked.
    ///
    /// # Errors
    ///
    /// As [`Self::mark_leave_intent`].
    pub fn drop_leave_press(&self, mls_group_id: &GroupId) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        conn.execute(
            "DELETE FROM user_settings WHERE key = ?1",
            params![Self::leave_press_key(mls_group_id)],
        )?;
        Ok(())
    }

    /// Whether the leave of `mls_group_id` itself is marked, beyond a press of
    /// it no session has taken.
    ///
    /// # Errors
    ///
    /// As [`Self::mark_leave_intent`].
    pub fn leave_is_marked(&self, mls_group_id: &GroupId) -> Result<bool> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        Ok(conn
            .query_row(
                "SELECT 1 FROM user_settings WHERE key = ?1",
                params![Self::leave_intent_key(mls_group_id)],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    /// Records that THIS device asked to leave `mls_group_id`, and when:
    /// `at_secs`, unix seconds, on the caller's clock. One already marked
    /// keeps its instant — the leave's bound is measured from it, and only
    /// [`Self::renew_leave_intent`] moves it.
    ///
    /// `successor` (a pubkey, hex) is the member the leave hands the circle
    /// to first, kept in the same transaction, so that a leave carried on by
    /// another process asks the same hand-over; `None` drops one kept.
    ///
    /// The engine cannot answer the question this marker exists for. A peer's
    /// commit of our own `SelfRemove` and an admin evicting us produce the
    /// identical `Group.removed` flag, which says only that this device's
    /// leaf is gone (`cgka-engine/src/message_processor/mod.rs:125-142`), not
    /// whose commit removed it. Without a local record of the
    /// intent, "I left" is indistinguishable from "they removed me", and the
    /// member directory would delete the co-members of the circle the user just
    /// walked out of — the exact relationship requirement R5 exists to keep.
    ///
    /// It is also what stops every location of the circle from the instant
    /// it is written (`SendHeld::Leaving`), so it is written before the
    /// engine is asked for anything. Durable, because the leave is two-phase:
    /// the proposal is published and the local teardown happens later, and a
    /// process death in between must not lose the intent. Cleared by
    /// [`Self::delete_circle`], which is what every leave finalizer runs, and
    /// by [`Self::clear_leave_intent`] on a refusal no retry can change.
    ///
    /// # Errors
    ///
    /// Returns [`CircleError::Storage`] on lock poisoning and
    /// [`CircleError::Database`] on `SQLite` failure.
    pub fn mark_leave_intent(
        &self,
        mls_group_id: &GroupId,
        at_secs: i64,
        successor: Option<&str>,
    ) -> Result<()> {
        let mut conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT OR IGNORE INTO user_settings (key, value) VALUES (?1, ?2)",
            params![Self::leave_intent_key(mls_group_id), at_secs.to_string()],
        )?;
        let key = Self::leave_successor_key(mls_group_id);
        if let Some(successor) = successor {
            tx.execute(
                "INSERT OR REPLACE INTO user_settings (key, value) VALUES (?1, ?2)",
                params![key, successor],
            )?;
        } else {
            tx.execute("DELETE FROM user_settings WHERE key = ?1", params![key])?;
        }
        tx.execute(
            "DELETE FROM user_settings WHERE key = ?1",
            params![Self::leave_press_key(mls_group_id)],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Moves the instant of a marked leave of `mls_group_id` to `at_secs`:
    /// the user asked again for one that has not left the device. Writes
    /// nothing for a circle not being left.
    ///
    /// # Errors
    ///
    /// As [`Self::mark_leave_intent`].
    pub fn renew_leave_intent(&self, mls_group_id: &GroupId, at_secs: i64) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        conn.execute(
            "UPDATE user_settings SET value = ?2 WHERE key = ?1",
            params![Self::leave_intent_key(mls_group_id), at_secs.to_string()],
        )?;
        Ok(())
    }

    /// Ends the leave intent of `mls_group_id`, with the successor kept for
    /// it: the leave was refused, or a later choice took its place, and the
    /// circle shares again.
    ///
    /// # Errors
    ///
    /// As [`Self::mark_leave_intent`].
    pub fn clear_leave_intent(&self, mls_group_id: &GroupId) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        conn.execute(
            "DELETE FROM user_settings WHERE key IN (?1, ?2, ?3, ?4)",
            params![
                Self::leave_press_key(mls_group_id),
                Self::leave_intent_key(mls_group_id),
                Self::leave_recorded_key(mls_group_id),
                Self::leave_successor_key(mls_group_id)
            ],
        )?;
        Ok(())
    }

    /// When this device asked to leave `mls_group_id`, unix seconds — see
    /// [`Self::mark_leave_intent`] — or, with no leave marked, when it
    /// recorded the press of one ([`Self::record_leave_press`]). A marker an
    /// older build wrote holds no instant and reads as the epoch, whose bound
    /// is long past.
    ///
    /// # Errors
    ///
    /// As [`Self::mark_leave_intent`].
    pub fn leave_intent_at(&self, mls_group_id: &GroupId) -> Result<Option<i64>> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        let found: Option<String> = conn
            .query_row(
                "SELECT value FROM user_settings WHERE key IN (?1, ?2)
                 ORDER BY key = ?1 DESC LIMIT 1",
                params![
                    Self::leave_intent_key(mls_group_id),
                    Self::leave_press_key(mls_group_id)
                ],
                |row| row.get(0),
            )
            .optional()?;
        Ok(found.map(|value| {
            let at = value.split(' ').next().unwrap_or_default();
            at.parse().unwrap_or(0)
        }))
    }

    /// Whether this device asked to leave `mls_group_id` — see
    /// [`Self::mark_leave_intent`].
    ///
    /// # Errors
    ///
    /// As [`Self::mark_leave_intent`].
    pub fn has_leave_intent(&self, mls_group_id: &GroupId) -> Result<bool> {
        Ok(self.leave_intent_at(mls_group_id)?.is_some())
    }

    /// Sentinel recording that the member directory owes a withdrawing sweep.
    const DIRECTORY_WITHDRAWAL_OWED_KEY: &'static str = "directory_withdrawal_owed_v1";

    /// Whether a withdrawal has been observed that no reconcile has yet acted
    /// on.
    ///
    /// The engine keeps no per-commit record of what a superseded commit
    /// created, so the ONLY chance to delete a row a withdrawn commit minted is
    /// the reconcile that follows the withdrawal. That reconcile can decline to
    /// run — any circle mid-publish defers the whole pass, and a mid-publish
    /// circle is most likely precisely during the multi-admin commit race that
    /// produced the withdrawal. Persisting the debt turns "the next reconcile
    /// happens to succeed" into a guarantee.
    ///
    /// # Errors
    ///
    /// As [`Self::mark_leave_intent`].
    pub fn directory_withdrawal_owed(&self) -> Result<bool> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        let found: Option<String> = conn
            .query_row(
                "SELECT value FROM user_settings WHERE key = ?1",
                params![Self::DIRECTORY_WITHDRAWAL_OWED_KEY],
                |row| row.get(0),
            )
            .optional()?;
        Ok(found.is_some())
    }

    /// Sets or clears the withdrawal debt — see
    /// [`Self::directory_withdrawal_owed`].
    ///
    /// # Errors
    ///
    /// As [`Self::mark_leave_intent`].
    pub fn set_directory_withdrawal_owed(&self, owed: bool) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        if owed {
            conn.execute(
                "INSERT OR REPLACE INTO user_settings (key, value) VALUES (?1, '1')",
                params![Self::DIRECTORY_WITHDRAWAL_OWED_KEY],
            )?;
        } else {
            conn.execute(
                "DELETE FROM user_settings WHERE key = ?1",
                params![Self::DIRECTORY_WITHDRAWAL_OWED_KEY],
            )?;
        }
        Ok(())
    }

    // ==================== Membership Operations ====================

    /// Saves a membership to the database.
    ///
    /// If a membership with the same `mls_group_id` exists, it will be updated.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn save_membership(&self, membership: &CircleMembership) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;

        conn.execute(
            r"
            INSERT INTO circle_memberships (mls_group_id, status, inviter_pubkey, invited_at, responded_at)
            VALUES (?1, ?2, ?3, ?4, ?5)
            ON CONFLICT(mls_group_id) DO UPDATE SET
                status = excluded.status,
                inviter_pubkey = excluded.inviter_pubkey,
                invited_at = excluded.invited_at,
                responded_at = excluded.responded_at
            ",
            params![
                membership.mls_group_id.as_slice(),
                membership.status.as_str(),
                &membership.inviter_pubkey,
                membership.invited_at,
                membership.responded_at,
            ],
        )?;

        Ok(())
    }

    /// Retrieves a membership by its MLS group ID.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn get_membership(&self, mls_group_id: &GroupId) -> Result<Option<CircleMembership>> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        Self::membership_in(&conn, mls_group_id)
    }

    /// [`Self::get_membership`] over a connection the caller holds.
    pub(super) fn membership_in(
        conn: &Connection,
        mls_group_id: &GroupId,
    ) -> Result<Option<CircleMembership>> {
        let result = conn
            .query_row(
                r"
                SELECT mls_group_id, status, inviter_pubkey, invited_at, responded_at
                FROM circle_memberships
                WHERE mls_group_id = ?1
                ",
                params![mls_group_id.as_slice()],
                |row| {
                    let mls_group_id: Vec<u8> = row.get(0)?;
                    let status_str: String = row.get(1)?;
                    let inviter_pubkey: Option<String> = row.get(2)?;
                    let invited_at: i64 = row.get(3)?;
                    let responded_at: Option<i64> = row.get(4)?;

                    Ok((
                        mls_group_id,
                        status_str,
                        inviter_pubkey,
                        invited_at,
                        responded_at,
                    ))
                },
            )
            .optional()?;

        match result {
            Some((mls_group_id, status_str, inviter_pubkey, invited_at, responded_at)) => {
                let status = MembershipStatus::parse(&status_str).ok_or_else(|| {
                    CircleError::InvalidData(format!("Invalid status: {status_str}"))
                })?;

                Ok(Some(CircleMembership {
                    mls_group_id: GroupId::from_slice(&mls_group_id),
                    status,
                    inviter_pubkey,
                    invited_at,
                    responded_at,
                }))
            }
            None => Ok(None),
        }
    }

    /// Updates the membership status for a circle.
    ///
    /// Also updates the `responded_at` timestamp if transitioning from pending.
    ///
    /// # Errors
    ///
    /// Returns an error if the membership doesn't exist or the database operation fails.
    pub fn update_membership_status(
        &self,
        mls_group_id: &GroupId,
        status: MembershipStatus,
        responded_at: Option<i64>,
    ) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;

        let rows = conn.execute(
            r"
            UPDATE circle_memberships
            SET status = ?1, responded_at = ?2
            WHERE mls_group_id = ?3
            ",
            params![status.as_str(), responded_at, mls_group_id.as_slice()],
        )?;

        if rows == 0 {
            return Err(CircleError::NotFound(
                "Membership not found for group: <redacted>".to_string(),
            ));
        }

        Ok(())
    }

    // ==================== Contact Operations ====================

    /// Saves a contact to the database.
    ///
    /// If a contact with the same pubkey exists, it will be updated.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn save_contact(&self, contact: &Contact) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;

        // `avatar_path` is a legacy, orphaned column (left in place rather than
        // dropped — see `migrate_legacy_avatar_paths`). New writes never touch
        // it; avatars live in the SQLCipher BLOB avatar store now.
        conn.execute(
            r"
            INSERT INTO contacts (pubkey, display_name, notes, created_at, updated_at)
            VALUES (?1, ?2, ?3, ?4, ?5)
            ON CONFLICT(pubkey) DO UPDATE SET
                display_name = excluded.display_name,
                notes = excluded.notes,
                updated_at = excluded.updated_at
            ",
            params![
                &contact.pubkey,
                &contact.display_name,
                &contact.notes,
                contact.created_at,
                contact.updated_at,
            ],
        )?;

        Ok(())
    }

    /// Retrieves a contact by pubkey.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn get_contact(&self, pubkey: &str) -> Result<Option<Contact>> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;

        let result = conn
            .query_row(
                r"
                SELECT pubkey, display_name, notes, created_at, updated_at
                FROM contacts
                WHERE pubkey = ?1
                ",
                params![pubkey],
                |row| {
                    Ok(Contact {
                        pubkey: row.get(0)?,
                        display_name: row.get(1)?,
                        notes: row.get(2)?,
                        created_at: row.get(3)?,
                        updated_at: row.get(4)?,
                    })
                },
            )
            .optional()?;

        Ok(result)
    }

    /// Retrieves all contacts.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn get_all_contacts(&self) -> Result<Vec<Contact>> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;

        let mut stmt = conn.prepare(
            r"
            SELECT pubkey, display_name, notes, created_at, updated_at
            FROM contacts
            ORDER BY display_name NULLS LAST, pubkey
            ",
        )?;

        let contacts = stmt
            .query_map([], |row| {
                Ok(Contact {
                    pubkey: row.get(0)?,
                    display_name: row.get(1)?,
                    notes: row.get(2)?,
                    created_at: row.get(3)?,
                    updated_at: row.get(4)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;

        Ok(contacts)
    }

    /// Deletes a contact by pubkey.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn delete_contact(&self, pubkey: &str) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;

        conn.execute("DELETE FROM contacts WHERE pubkey = ?1", params![pubkey])?;

        Ok(())
    }

    // ==================== UI State Operations ====================

    /// Saves UI state for a circle.
    ///
    /// If UI state for the circle exists, it will be updated.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn save_ui_state(&self, state: &CircleUiState) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;

        conn.execute(
            r"
            INSERT INTO circle_ui_state (mls_group_id, last_read_message_id, pin_order, is_muted)
            VALUES (?1, ?2, ?3, ?4)
            ON CONFLICT(mls_group_id) DO UPDATE SET
                last_read_message_id = excluded.last_read_message_id,
                pin_order = excluded.pin_order,
                is_muted = excluded.is_muted
            ",
            params![
                state.mls_group_id.as_slice(),
                &state.last_read_message_id,
                state.pin_order,
                i32::from(state.is_muted),
            ],
        )?;

        Ok(())
    }

    /// Retrieves UI state for a circle.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn get_ui_state(&self, mls_group_id: &GroupId) -> Result<Option<CircleUiState>> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;

        let result = conn
            .query_row(
                r"
                SELECT mls_group_id, last_read_message_id, pin_order, is_muted
                FROM circle_ui_state
                WHERE mls_group_id = ?1
                ",
                params![mls_group_id.as_slice()],
                |row| {
                    let mls_group_id: Vec<u8> = row.get(0)?;
                    let last_read_message_id: Option<String> = row.get(1)?;
                    let pin_order: Option<i32> = row.get(2)?;
                    let is_muted: i32 = row.get(3)?;

                    Ok((mls_group_id, last_read_message_id, pin_order, is_muted))
                },
            )
            .optional()?;

        match result {
            Some((mls_group_id, last_read_message_id, pin_order, is_muted)) => {
                Ok(Some(CircleUiState {
                    mls_group_id: GroupId::from_slice(&mls_group_id),
                    last_read_message_id,
                    pin_order,
                    is_muted: is_muted != 0,
                }))
            }
            None => Ok(None),
        }
    }

    // ==================== Last-Known Location Operations ====================

    /// Upserts a last-known location row.
    ///
    /// If a row already exists for `(nostr_group_id, sender_pubkey)`, it is
    /// updated **only** when the incoming fix outranks the stored one. A fix
    /// ranks by `min(timestamp, ceiling)` — the sender's own reading bounded
    /// above by the instant this device received it — and ties break on the
    /// raw `timestamp`. Stale / out-of-order events are silently ignored.
    ///
    /// The bound is what stops a peer whose clock runs fast from pinning its
    /// own row: an hour-ahead `timestamp` ranks at its ARRIVAL, so a fix
    /// captured after that arrival outranks it instead of comparing older for
    /// an hour. Ranking by arrival ALONE would be wrong the other way — a
    /// replayed backlog fix arrives late but is genuinely old, and would
    /// overwrite a fresher row — so the sender's reading still decides
    /// whenever it is in the past. What is STORED is never clamped: a
    /// legitimately skewed peer's own reading is kept verbatim, and the
    /// display layer buckets it.
    ///
    /// The ceiling is `max(excluded.updated_at, <stored>.updated_at)`, i.e.
    /// monotonic per row, because the RECEIVER's clock can step backwards too
    /// (NTP correction, user change). A bare `excluded.updated_at` would then
    /// bound every arriving fix below the stored rank and discard the peer's
    /// whole stream until the clock recovered — and the engine hands
    /// `MessageReceived` back at most once, so those fixes are gone, not
    /// deferred. Under the monotonic ceiling a backward step ties on rank and
    /// the sender's reading breaks the tie.
    ///
    /// Callers are expected to have already derived
    /// `purge_after = timestamp + LOCATION_RETENTION_SECS` (1 day) — the
    /// caller in `CircleManager` is the authoritative computation point.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn upsert_last_known_location(&self, location: &LastKnownLocation) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;

        // `precision_label` is a legacy column (always empty on new writes).
        conn.execute(
            r"
            INSERT INTO last_known_locations (
                nostr_group_id, sender_pubkey, latitude, longitude, geohash,
                precision_label, display_name, timestamp, expires_at,
                purge_after, updated_at
            )
            VALUES (?1, ?2, ?3, ?4, ?5, '', ?6, ?7, ?8, ?9, ?10)
            ON CONFLICT(nostr_group_id, sender_pubkey) DO UPDATE SET
                latitude        = excluded.latitude,
                longitude       = excluded.longitude,
                geohash         = excluded.geohash,
                display_name    = excluded.display_name,
                timestamp       = excluded.timestamp,
                expires_at      = excluded.expires_at,
                purge_after     = excluded.purge_after,
                updated_at      = excluded.updated_at
            WHERE (min(excluded.timestamp,
                       max(excluded.updated_at,
                           last_known_locations.updated_at)),
                   excluded.timestamp)
                > (min(last_known_locations.timestamp,
                       last_known_locations.updated_at),
                   last_known_locations.timestamp)
            ",
            params![
                &location.nostr_group_id[..],
                &location.sender_pubkey,
                location.latitude,
                location.longitude,
                &location.geohash,
                &location.display_name,
                location.timestamp,
                location.expires_at,
                location.purge_after,
                location.updated_at,
            ],
        )?;

        Ok(())
    }

    /// Returns all non-purged last-known locations for a circle.
    ///
    /// Rows whose `purge_after < now_unix_secs` are filtered out. Callers
    /// should pass the current Unix-seconds clock.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn snapshot_last_known_for_circle(
        &self,
        nostr_group_id: &[u8; 32],
        now_unix_secs: i64,
    ) -> Result<Vec<LastKnownLocation>> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;

        // `precision_label` column is no longer surfaced — skip it in SELECT.
        let mut stmt = conn.prepare(
            r"
            SELECT nostr_group_id, sender_pubkey, latitude, longitude, geohash,
                   display_name, timestamp, expires_at,
                   purge_after, updated_at
            FROM last_known_locations
            WHERE nostr_group_id = ?1 AND purge_after >= ?2
            ORDER BY timestamp DESC
            ",
        )?;

        let rows = stmt
            .query_map(params![&nostr_group_id[..], now_unix_secs], |row| {
                let ngid: Vec<u8> = row.get(0)?;
                let sender_pubkey: String = row.get(1)?;
                let latitude: f64 = row.get(2)?;
                let longitude: f64 = row.get(3)?;
                let geohash: String = row.get(4)?;
                let display_name: Option<String> = row.get(5)?;
                let timestamp: i64 = row.get(6)?;
                let expires_at: i64 = row.get(7)?;
                let purge_after: i64 = row.get(8)?;
                let updated_at: i64 = row.get(9)?;

                Ok((
                    ngid,
                    sender_pubkey,
                    latitude,
                    longitude,
                    geohash,
                    display_name,
                    timestamp,
                    expires_at,
                    purge_after,
                    updated_at,
                ))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;

        rows.into_iter()
            .map(
                |(
                    ngid,
                    sender_pubkey,
                    latitude,
                    longitude,
                    geohash,
                    display_name,
                    timestamp,
                    expires_at,
                    purge_after,
                    updated_at,
                )| {
                    let nostr_group_id: [u8; 32] = ngid.try_into().map_err(|_| {
                        CircleError::InvalidData("Invalid nostr_group_id length".to_string())
                    })?;
                    Ok(LastKnownLocation {
                        nostr_group_id,
                        sender_pubkey,
                        latitude,
                        longitude,
                        geohash,
                        display_name,
                        timestamp,
                        expires_at,
                        purge_after,
                        updated_at,
                    })
                },
            )
            .collect()
    }

    /// Removes the last-known location for a single sender in a circle.
    ///
    /// Called when a member is removed from a circle.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn remove_last_known_member(
        &self,
        nostr_group_id: &[u8; 32],
        sender_pubkey: &str,
    ) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;

        conn.execute(
            "DELETE FROM last_known_locations
             WHERE nostr_group_id = ?1 AND sender_pubkey = ?2",
            params![&nostr_group_id[..], sender_pubkey],
        )?;

        Ok(())
    }

    /// Removes every last-known location row for a circle.
    ///
    /// Called when the user leaves / deletes a circle so that no residual
    /// location data for former co-members remains on disk.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn remove_last_known_circle(&self, nostr_group_id: &[u8; 32]) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;

        conn.execute(
            "DELETE FROM last_known_locations WHERE nostr_group_id = ?1",
            params![&nostr_group_id[..]],
        )?;

        Ok(())
    }

    /// Wipes every last-known location row.
    ///
    /// Called from the identity-deletion path so no stale location data
    /// survives a full account wipe.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn wipe_all_last_known_locations(&self) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;

        conn.execute("DELETE FROM last_known_locations", [])?;

        Ok(())
    }

    /// Deletes every row whose `purge_after < now_unix_secs`.
    ///
    /// Returns the number of rows removed. Intended to be called from a
    /// periodic sweep (app start, hourly timer, etc.) so the persistent
    /// cache stays bounded.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn prune_expired_last_known(&self, now_unix_secs: i64) -> Result<usize> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;

        let rows = conn.execute(
            "DELETE FROM last_known_locations WHERE purge_after < ?1",
            params![now_unix_secs],
        )?;

        Ok(rows)
    }

    // ==================== Delivery Health ====================

    /// Records that at least one relay acknowledged a location publish.
    ///
    /// `at_ms` is the LOCAL clock at the moment of the ack, in milliseconds
    /// since the Unix epoch. "Acked" means acked: the caller must have an
    /// affirmative relay OK, never merely a successful send (Security Rule 13's
    /// principle — a publish that no relay accepted delivered nothing).
    ///
    /// Advance is monotonic-max, so a late write from the other isolate cannot
    /// drag the timestamp backwards and invent an outage.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn note_publish_acked(&self, nostr_group_id: &[u8; 32], at_ms: i64) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;

        conn.execute(
            r"
            INSERT INTO circle_health (nostr_group_id, last_publish_acked_at_ms)
            VALUES (?1, ?2)
            ON CONFLICT(nostr_group_id) DO UPDATE SET
                last_publish_acked_at_ms = max(
                    coalesce(circle_health.last_publish_acked_at_ms, excluded.last_publish_acked_at_ms),
                    excluded.last_publish_acked_at_ms
                )
            ",
            params![&nostr_group_id[..], at_ms],
        )?;

        Ok(())
    }

    /// Records that a peer's location was decrypted and persisted for a circle.
    ///
    /// `at_ms` is the LOCAL receipt clock, not the sender's timestamp: this
    /// column answers "is anything still arriving", which a peer's own clock
    /// cannot be trusted to describe. Monotonic-max for the same reason as
    /// [`Self::note_publish_acked`].
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn note_peer_event(&self, nostr_group_id: &[u8; 32], at_ms: i64) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;

        conn.execute(
            r"
            INSERT INTO circle_health (nostr_group_id, last_peer_event_at_ms)
            VALUES (?1, ?2)
            ON CONFLICT(nostr_group_id) DO UPDATE SET
                last_peer_event_at_ms = max(
                    coalesce(circle_health.last_peer_event_at_ms, excluded.last_peer_event_at_ms),
                    excluded.last_peer_event_at_ms
                )
            ",
            params![&nostr_group_id[..], at_ms],
        )?;

        Ok(())
    }

    /// Reads a circle's delivery-health timestamps.
    ///
    /// A circle that has never published or never received returns
    /// [`CircleHealth::default`] (both `None`). That is not the same as "it is
    /// broken", and callers must not treat it as such: a circle whose peer has
    /// simply never shared is indistinguishable here from one whose receive
    /// plane is dead, so only a timestamp that once existed and has since gone
    /// stale is evidence of a fault.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn circle_health(&self, nostr_group_id: &[u8; 32]) -> Result<CircleHealth> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;

        let health = conn
            .query_row(
                "SELECT last_publish_acked_at_ms, last_peer_event_at_ms
                 FROM circle_health WHERE nostr_group_id = ?1",
                params![&nostr_group_id[..]],
                |row| {
                    Ok(CircleHealth {
                        last_publish_acked_at_ms: row.get(0)?,
                        last_peer_event_at_ms: row.get(1)?,
                    })
                },
            )
            .optional()?
            .unwrap_or_default();

        Ok(health)
    }

    /// Records that the group's MLS epoch was observed to change.
    ///
    /// `at_ms` is the LOCAL clock at the moment the engine reported an
    /// `EpochChanged`, which is the only MLS-authenticated statement that the
    /// group's sender ratchets restarted. Monotonic-max for the same
    /// cross-isolate reason as [`Self::note_publish_acked`].
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn note_epoch_change_seen(&self, nostr_group_id: &[u8; 32], at_ms: i64) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;

        conn.execute(
            r"
            INSERT INTO circle_health (nostr_group_id, last_epoch_change_seen_at_ms)
            VALUES (?1, ?2)
            ON CONFLICT(nostr_group_id) DO UPDATE SET
                last_epoch_change_seen_at_ms = max(
                    coalesce(
                        circle_health.last_epoch_change_seen_at_ms,
                        excluded.last_epoch_change_seen_at_ms
                    ),
                    excluded.last_epoch_change_seen_at_ms
                )
            ",
            params![&nostr_group_id[..], at_ms],
        )?;

        Ok(())
    }

    /// Records that another member's traffic arrived for this circle.
    ///
    /// # What may and may not stamp this
    ///
    /// Only what `CircleManager::note_inbound_group_events` counts: another
    /// member's message the engine authenticated, or a commit that lost branch
    /// selection. Deliberately NOT "every kind-445 that arrived":
    ///
    /// * A 445 Haven's pre-auth screen rejected, and a 445 the engine merely
    ///   FAILED on, are both mintable by any observer of the circle's public
    ///   `#h` tag. Letting either stamp this would hand that observer a way to
    ///   hold the epoch-rotation repair permanently shut
    ///   ([`crate::circle::rotation`] gate 4) — a denial channel bought for the
    ///   price of publishing junk.
    /// * An undecryptable application message is exactly what a circle with an
    ///   exhausted sender ratchet receives on every cadence tick. Stamping on it
    ///   would keep the quiescence gate closed forever on precisely the circles
    ///   the repair exists to fix.
    ///
    /// Monotonic-max, like every other column in this table.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn note_inbound_group_event(&self, nostr_group_id: &[u8; 32], at_ms: i64) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;

        conn.execute(
            r"
            INSERT INTO circle_health (nostr_group_id, last_inbound_event_at_ms)
            VALUES (?1, ?2)
            ON CONFLICT(nostr_group_id) DO UPDATE SET
                last_inbound_event_at_ms = max(
                    coalesce(
                        circle_health.last_inbound_event_at_ms,
                        excluded.last_inbound_event_at_ms
                    ),
                    excluded.last_inbound_event_at_ms
                )
            ",
            params![&nostr_group_id[..], at_ms],
        )?;

        Ok(())
    }

    /// Records that a repair rotation for this circle was CONFIRMED published.
    ///
    /// Written on the confirm, never on the stage: a commit no relay accepted
    /// changed nothing, and burning the rate limit for it would leave a stuck
    /// circle unable to retry for a day (Security Rule 13's principle applied to
    /// bookkeeping). Monotonic-max, like every other column in this table.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn note_rotation_confirmed(&self, nostr_group_id: &[u8; 32], at_ms: i64) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;

        conn.execute(
            r"
            INSERT INTO circle_health (nostr_group_id, last_rotation_at_ms)
            VALUES (?1, ?2)
            ON CONFLICT(nostr_group_id) DO UPDATE SET
                last_rotation_at_ms = max(
                    coalesce(circle_health.last_rotation_at_ms, excluded.last_rotation_at_ms),
                    excluded.last_rotation_at_ms
                )
            ",
            params![&nostr_group_id[..], at_ms],
        )?;

        Ok(())
    }

    /// Records `obligation_id`, the maintenance obligation MDK holds for the
    /// user's repair of `mls_group_id`, in place of one recorded before: the
    /// repair is charged ([`Self::note_rotation_confirmed`]) when MDK reports
    /// that obligation complete, in this process or a later one.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn note_repair_asked(&self, mls_group_id: &GroupId, obligation_id: &[u8]) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        conn.execute(
            "INSERT OR REPLACE INTO asked_repairs (mls_group_id, obligation_id) VALUES (?1, ?2)",
            params![mls_group_id.as_slice(), obligation_id],
        )?;
        Ok(())
    }

    /// Every repair recorded and not yet settled: its circle and its
    /// obligation's id ([`Self::note_repair_asked`]).
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn asked_repairs(&self) -> Result<Vec<(GroupId, Vec<u8>)>> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        let mut stmt = conn.prepare("SELECT mls_group_id, obligation_id FROM asked_repairs")?;
        let rows = stmt
            .query_map([], |row| {
                let group: Vec<u8> = row.get(0)?;
                Ok((GroupId::from_slice(&group), row.get(1)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// Settles the repair recorded for `mls_group_id` while it still is
    /// `obligation_id`: one recorded since is another repair's.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn forget_asked_repair(&self, mls_group_id: &GroupId, obligation_id: &[u8]) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        conn.execute(
            "DELETE FROM asked_repairs WHERE mls_group_id = ?1 AND obligation_id = ?2",
            params![mls_group_id.as_slice(), obligation_id],
        )?;
        Ok(())
    }

    /// Reads a circle's epoch-rotation bookkeeping.
    ///
    /// Both `None` for a circle that has never been seen to change epoch and has
    /// never been repaired — which the gates read as "no evidence", never as
    /// "too recent" (see [`crate::circle::rotation::rotation_decision`]).
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn circle_rotation_state(&self, nostr_group_id: &[u8; 32]) -> Result<CircleRotationState> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;

        let state = conn
            .query_row(
                "SELECT last_epoch_change_seen_at_ms, last_rotation_at_ms,
                        last_inbound_event_at_ms
                 FROM circle_health WHERE nostr_group_id = ?1",
                params![&nostr_group_id[..]],
                |row| {
                    Ok(CircleRotationState {
                        last_epoch_change_seen_at_ms: row.get(0)?,
                        last_rotation_at_ms: row.get(1)?,
                        last_inbound_event_at_ms: row.get(2)?,
                    })
                },
            )
            .optional()?
            .unwrap_or_default();

        Ok(state)
    }

    // ==================== Sync Cursors ====================

    /// Reads the persisted sync cursor (raw last-synced timestamp, ms) for a
    /// stream.
    ///
    /// Returns `None` when the stream has no cursor row yet (never seeded).
    /// Callers MUST treat `None` as "unseeded" and seed a floor before
    /// opening any subscription — see [`crate::relay::cursor`] — so a
    /// `since = NULL` full-history window can never open.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn read_sync_cursor(&self, stream: &str) -> Result<Option<i64>> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;

        conn.query_row(
            "SELECT last_synced_ms FROM sync_cursors WHERE stream = ?1",
            params![stream],
            |row| row.get::<_, i64>(0),
        )
        .optional()
        .map_err(Into::into)
    }

    /// Seeds a stream's cursor to `ms`, but only if it has no row yet.
    ///
    /// Idempotent: an already-seeded cursor is never overwritten or moved
    /// backward. Used at bootstrap to install a `now - 24h` floor for field
    /// circles so the first subscription cannot replay full history.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn seed_sync_cursor_if_unset(&self, stream: &str, ms: i64) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;

        conn.execute(
            "INSERT INTO sync_cursors (stream, last_synced_ms) VALUES (?1, ?2) \
             ON CONFLICT(stream) DO NOTHING",
            params![stream, ms],
        )?;
        Ok(())
    }

    /// Advances a stream's cursor to `ms`, but only when `ms` is strictly
    /// greater than the stored value (monotonic max).
    ///
    /// Implemented as a single per-statement-atomic conditional UPSERT
    /// (mirroring [`Self::upsert_last_known_location`]), serialized by this
    /// struct's in-process `Mutex<Connection>`, so an in-process writer can
    /// never lose an update or move the cursor backward. There is
    /// deliberately no unconditional setter: a cursor must only ever move
    /// forward, and only for a successfully-processed event, so a dropped
    /// `Unprocessable` event can never skip an unprocessed commit.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn update_sync_cursor_max(&self, stream: &str, ms: i64) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;

        conn.execute(
            "INSERT INTO sync_cursors (stream, last_synced_ms) VALUES (?1, ?2) \
             ON CONFLICT(stream) DO UPDATE SET last_synced_ms = excluded.last_synced_ms \
             WHERE excluded.last_synced_ms > sync_cursors.last_synced_ms",
            params![stream, ms],
        )?;
        Ok(())
    }

    /// Lowers a stream's cursor to `ms`, but ONLY when the stored value is
    /// strictly greater (monotonic min). Returns whether a row was changed.
    ///
    /// The one sanctioned way to move a cursor BACKWARD, and the direction is
    /// why it is safe: a lower cursor widens the next REQ, so the worst it costs
    /// is a re-fetch of events already held. It exists for exactly one caller —
    /// repairing a cursor parked in the FUTURE.
    ///
    /// # Why a future cursor has to be repaired rather than waited out
    ///
    /// [`crate::relay::cursor::since_for_stream`] caps the derived REQ floor at
    /// `now`, so a cursor above the wall clock does not produce a future-dated
    /// filter — it silently pins EVERY floor at `now` until the clock catches
    /// up. And [`Self::update_sync_cursor_max`] only ever raises, so nothing in
    /// the normal advance path can ever bring such a value back down: without
    /// this, an install that took one future-dated timestamp (from an attacker,
    /// or from a peer with a fast clock) stays pinned for as long as the skew
    /// lasts, which for a deliberately-chosen timestamp is forever.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn clamp_sync_cursor_down_to(&self, stream: &str, ms: i64) -> Result<bool> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;

        let changed = conn.execute(
            "UPDATE sync_cursors SET last_synced_ms = ?2 \
             WHERE stream = ?1 AND last_synced_ms > ?2",
            params![stream, ms],
        )?;
        Ok(changed > 0)
    }

    /// Removes a stream's cursor row — and the catch-up sweep state derived
    /// from it — resetting the stream to the unseeded state.
    ///
    /// Idempotent: resetting an absent cursor is a no-op. Wired into the
    /// wipe-on-logout path so a returning identity re-seeds cleanly.
    ///
    /// The backfill floor and the cut-off-hold count go with it: both only ever
    /// describe a subdivision of the window THIS cursor opens, so a floor left
    /// behind would aim a returning stream's first descent inside a window that
    /// no longer exists.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn reset_sync_cursor(&self, stream: &str) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;

        conn.execute(
            "DELETE FROM sync_cursors WHERE stream = ?1",
            params![stream],
        )?;
        conn.execute(
            "DELETE FROM catchup_backfill_floors WHERE stream = ?1",
            params![stream],
        )?;
        conn.execute(
            "DELETE FROM catchup_cutoff_holds WHERE stream = ?1",
            params![stream],
        )?;
        Ok(())
    }

    /// Removes ALL sync-cursor rows — and every catch-up sweep state derived
    /// from one — for the wipe-on-logout path.
    ///
    /// Idempotent. Complements the per-stream [`Self::reset_sync_cursor`] so a full
    /// account wipe leaves no stale cursor that would resume a returning (or a
    /// different) identity at a stale floor.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn reset_all_sync_cursors(&self) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        conn.execute("DELETE FROM sync_cursors", [])?;
        // Both subdivide the window a cursor opens, so neither can outlive the
        // cursor nor the identity that built it.
        conn.execute("DELETE FROM catchup_backfill_floors", [])?;
        conn.execute("DELETE FROM catchup_cutoff_holds", [])?;
        Ok(())
    }

    // ==================== Catch-up Backfill Floors ====================

    /// Reads the persisted catch-up backfill floor (unix **seconds**) for
    /// `stream`, or `None` when this circle's chase has never run out of budget.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn read_backfill_floor(&self, stream: &str) -> Result<Option<i64>> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;

        conn.query_row(
            "SELECT floor_secs FROM catchup_backfill_floors WHERE stream = ?1",
            params![stream],
            |row| row.get::<_, i64>(0),
        )
        .optional()
        .map_err(Into::into)
    }

    /// Installs `secs` as `stream`'s backfill floor, or lowers an existing one
    /// to it — never raises it (monotonic MIN).
    ///
    /// A single per-statement-atomic conditional UPSERT, the exact mirror of
    /// [`Self::update_sync_cursor_max`] and serialized by the same in-process
    /// `Mutex<Connection>`. The direction is the point: a floor records how far
    /// DOWN a chase reached, so a later sweep that reached less far must not be
    /// able to undo the progress of an earlier one, and the descent is what
    /// bounds how many sweeps a backlog can take.
    ///
    /// # And why the caller still needs a way to RAISE one
    ///
    /// Monotonic-min alone has no repair path: a floor at or below a stream's
    /// REQ floor is unreachable ground, every later sweep refuses to resume into
    /// it, and no write in this direction can ever lift it — so the resume is
    /// disabled for that stream permanently. The sweep therefore raises a floor
    /// by [`clearing`](Self::clear_backfill_floor) it first, and only where it
    /// has just established everything beneath the new value (see
    /// `crate::relay::catchup::sweep_one_circle`).
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn lower_backfill_floor(&self, stream: &str, secs: i64) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;

        conn.execute(
            "INSERT INTO catchup_backfill_floors (stream, floor_secs) VALUES (?1, ?2) \
             ON CONFLICT(stream) DO UPDATE SET floor_secs = excluded.floor_secs \
             WHERE excluded.floor_secs < catchup_backfill_floors.floor_secs",
            params![stream, secs],
        )?;
        Ok(())
    }

    /// Removes `stream`'s backfill floor.
    ///
    /// Idempotent. Called when a sweep established the whole band the floor
    /// described, so there is nothing left below it to resume into.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn clear_backfill_floor(&self, stream: &str) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;

        conn.execute(
            "DELETE FROM catchup_backfill_floors WHERE stream = ?1",
            params![stream],
        )?;
        Ok(())
    }

    // ============ Catch-up Cut-off Holds ============

    /// How many catch-up sweeps in a row have held `stream`'s cursor while a
    /// relay's delivery was cut off before its NIP-01 `EOSE`. `0` when no sweep
    /// is currently held that way.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn read_cutoff_holds(&self, stream: &str) -> Result<i64> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;

        Ok(conn
            .query_row(
                "SELECT sweeps FROM catchup_cutoff_holds WHERE stream = ?1",
                params![stream],
                |row| row.get::<_, i64>(0),
            )
            .optional()?
            .unwrap_or(0))
    }

    /// Records one more consecutive sweep held on a cut-off delivery.
    ///
    /// Saturating rather than wrapping: the count is only ever compared against
    /// a small tolerance, so a stream held for `i64::MAX` sweeps must stay held
    /// rather than roll over into "not held at all".
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn bump_cutoff_holds(&self, stream: &str) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;

        conn.execute(
            "INSERT INTO catchup_cutoff_holds (stream, sweeps) VALUES (?1, 1) \
             ON CONFLICT(stream) DO UPDATE SET sweeps = MIN(sweeps + 1, ?2)",
            params![stream, i64::MAX],
        )?;
        Ok(())
    }

    /// Forgets `stream`'s run of cut-off holds — the sweep either advanced the
    /// cursor or has just spent its tolerance.
    ///
    /// Idempotent.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn clear_cutoff_holds(&self, stream: &str) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;

        conn.execute(
            "DELETE FROM catchup_cutoff_holds WHERE stream = ?1",
            params![stream],
        )?;
        Ok(())
    }

    // ==================== Gift Wrap Idempotency ====================

    /// Checks whether a gift-wrap (kind 1059) wrapper event has already been
    /// processed into an invitation.
    ///
    /// Returns the stored `mls_group_id` if the wrapper ID is known, or
    /// `None` if this is a fresh wrapper the poller has never seen before.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn is_gift_wrap_processed(&self, wrapper_event_id: &EventId) -> Result<Option<Vec<u8>>> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;

        conn.query_row(
            "SELECT mls_group_id FROM processed_gift_wraps WHERE wrapper_event_id = ?1",
            params![wrapper_event_id.as_bytes()],
            |row| row.get::<_, Vec<u8>>(0),
        )
        .optional()
        .map_err(Into::into)
    }

    /// Records a newly-processed gift-wrapped invitation atomically.
    ///
    /// Writes the circle row, the pending membership row, and the dedup
    /// row (`processed_gift_wraps`) in a single `SQLCipher` transaction so
    /// a crash between `mdk.process_welcome` and the Rust-side bookkeeping
    /// cannot leave orphan rows or poison the dedup cache.
    ///
    /// # Errors
    ///
    /// Returns an error if any insert fails; the transaction is rolled back.
    pub fn record_processed_invitation(
        &self,
        wrapper_event_id: &EventId,
        circle: &Circle,
        membership: &CircleMembership,
        processed_at: i64,
    ) -> Result<()> {
        let mut conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        let tx = conn.transaction()?;
        Self::insert_joined_circle(&tx, circle, membership)?;
        tx.execute(
            "INSERT INTO processed_gift_wraps (wrapper_event_id, mls_group_id, processed_at) \
             VALUES (?1, ?2, ?3)",
            params![
                wrapper_event_id.as_bytes(),
                circle.mls_group_id.as_slice(),
                processed_at,
            ],
        )?;
        tx.execute(
            "DELETE FROM accept_intents WHERE gift_wrap_id = ?1",
            params![wrapper_event_id.as_bytes().as_slice()],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Records a circle the engine joined whose invitation is no longer held —
    /// the join MDK handed back at an open because its rows never committed —
    /// with its membership, and spends the accept intent that consented to it
    /// (`gift_wrap_id`), in one transaction.
    ///
    /// # Errors
    ///
    /// Returns an error if a write fails; the transaction is rolled back.
    pub fn record_joined_circle(
        &self,
        circle: &Circle,
        membership: &CircleMembership,
        gift_wrap_id: &[u8],
    ) -> Result<()> {
        let mut conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        let tx = conn.transaction()?;
        Self::insert_joined_circle(&tx, circle, membership)?;
        tx.execute(
            "DELETE FROM accept_intents WHERE gift_wrap_id = ?1",
            params![gift_wrap_id],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Every left group still to be forgotten
    /// ([`Self::delete_left_circle`]).
    ///
    /// # Errors
    ///
    /// Returns a database error on failure.
    pub fn left_groups(&self) -> Result<Vec<GroupId>> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        let mut stmt = conn.prepare("SELECT mls_group_id FROM left_groups")?;
        let groups = stmt
            .query_map([], |row| row.get::<_, Vec<u8>>(0))?
            .map(|id| id.map(|bytes| GroupId::from_slice(&bytes)))
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(groups)
    }

    /// Puts `mls_group_id` on the list of left groups still to forget.
    ///
    /// # Errors
    ///
    /// Returns a database error on failure.
    pub fn mark_left_group(&self, mls_group_id: &GroupId) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        conn.execute(
            "INSERT OR IGNORE INTO left_groups (mls_group_id) VALUES (?1)",
            params![mls_group_id.as_slice()],
        )?;
        Ok(())
    }

    /// Takes `mls_group_id` off the list of left groups still to forget.
    ///
    /// # Errors
    ///
    /// Returns a database error on failure.
    pub fn clear_left_group(&self, mls_group_id: &GroupId) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        conn.execute(
            "DELETE FROM left_groups WHERE mls_group_id = ?1",
            params![mls_group_id.as_slice()],
        )?;
        Ok(())
    }

    /// Records that the user accepted the invitation `gift_wrap_id` from
    /// `inviter` (its raw key), before the engine ingests its Welcome. It is
    /// the later choice than every press of Leave recorded so far, one made
    /// after an earlier accept of the same invitation included.
    ///
    /// # Errors
    ///
    /// Returns a database error on failure; the accept must not proceed.
    pub fn record_accept_intent(&self, gift_wrap_id: &EventId, inviter: &[u8]) -> Result<()> {
        let mut conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT OR IGNORE INTO accept_intents (gift_wrap_id, inviter) VALUES (?1, ?2)",
            params![gift_wrap_id.as_bytes().as_slice(), inviter],
        )?;
        tx.execute(
            "UPDATE user_settings SET value = replace(value, ?1, '')
             WHERE key LIKE 'leave_pressed_v1:%'",
            params![gift_wrap_id.to_hex()],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// The inviter (raw key) the user accepted the invitation whose gift
    /// wrap has this id from, while its circle has not been recorded yet.
    ///
    /// # Errors
    ///
    /// Returns a database error on failure.
    pub fn accept_intent_inviter(&self, gift_wrap_id: &[u8]) -> Result<Option<Vec<u8>>> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        Ok(conn
            .query_row(
                "SELECT inviter FROM accept_intents WHERE gift_wrap_id = ?1",
                params![gift_wrap_id],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Drops the accept intent for `gift_wrap_id`: the invitation was declined
    /// or can never be accepted.
    ///
    /// # Errors
    ///
    /// Returns a database error on failure.
    pub fn clear_accept_intent(&self, gift_wrap_id: &EventId) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        conn.execute(
            "DELETE FROM accept_intents WHERE gift_wrap_id = ?1",
            params![gift_wrap_id.as_bytes().as_slice()],
        )?;
        Ok(())
    }

    fn insert_joined_circle(
        tx: &rusqlite::Transaction<'_>,
        circle: &Circle,
        membership: &CircleMembership,
    ) -> Result<()> {
        let relays_json = serde_json::to_string(&circle.relays)
            .map_err(|e| CircleError::Storage(format!("Failed to serialize relays: {e}")))?;
        tx.execute(
            r"
            INSERT INTO circles (mls_group_id, nostr_group_id, display_name, circle_type, relays, created_at, updated_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
            ON CONFLICT(mls_group_id) DO UPDATE SET
                nostr_group_id = excluded.nostr_group_id,
                display_name = excluded.display_name,
                circle_type = excluded.circle_type,
                relays = excluded.relays,
                updated_at = excluded.updated_at
            ",
            params![
                circle.mls_group_id.as_slice(),
                &circle.nostr_group_id[..],
                // The one path where the name is REMOTE-supplied: a joined
                // circle's `display_name` is verbatim the MLS group-profile
                // name the inviter chose.
                sanitize_circle_name(circle.display_name.clone()),
                circle.circle_type.as_str(),
                &relays_json,
                circle.created_at,
                circle.updated_at,
            ],
        )?;

        tx.execute(
            r"
            INSERT INTO circle_memberships (mls_group_id, status, inviter_pubkey, invited_at, responded_at)
            VALUES (?1, ?2, ?3, ?4, ?5)
            ON CONFLICT(mls_group_id) DO UPDATE SET
                status = excluded.status,
                inviter_pubkey = excluded.inviter_pubkey,
                invited_at = excluded.invited_at,
                responded_at = excluded.responded_at
            ",
            params![
                membership.mls_group_id.as_slice(),
                membership.status.as_str(),
                &membership.inviter_pubkey,
                membership.invited_at,
                membership.responded_at,
            ],
        )?;
        // The copy joined is a member's: a later removal owes its own delete.
        tx.execute(
            "DELETE FROM user_settings WHERE key = ?1",
            params![Self::directory_sever_key(&circle.mls_group_id)],
        )?;

        Ok(())
    }

    /// Records a gift-wrap as terminally failed processing.
    ///
    /// `mdk.process_welcome` consumes the referenced `KeyPackage` on success
    /// and has no recovery path: once the KP material is spent, every
    /// subsequent call errors with `invalid welcome message`. This sentinel
    /// insert lets the idempotency guard short-circuit a re-fetched wrapper
    /// that failed MDK once so the poller does not spam the same error on
    /// every 2-minute cycle.
    ///
    /// The row uses an **empty blob** for `mls_group_id` to distinguish it
    /// from a successfully-processed wrapper (real MLS group IDs are 32
    /// bytes). `is_gift_wrap_processed` still returns `Some(_)` so dedup
    /// fires; callers that need to differentiate can inspect the blob
    /// length.
    ///
    /// Uses `INSERT OR IGNORE`: if another code path has already recorded
    /// success for this wrapper, we keep the success row intact.
    ///
    /// # Errors
    ///
    /// Returns an error if the database lock cannot be acquired or the
    /// `INSERT` fails.
    pub fn record_gift_wrap_failure(
        &self,
        wrapper_event_id: &EventId,
        processed_at: i64,
    ) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;

        conn.execute(
            "INSERT OR IGNORE INTO processed_gift_wraps \
             (wrapper_event_id, mls_group_id, processed_at) \
             VALUES (?1, ?2, ?3)",
            params![wrapper_event_id.as_bytes(), &[] as &[u8], processed_at],
        )?;
        Ok(())
    }

    /// Retention window (seconds) for `processed_gift_wraps` rows.
    ///
    /// A dedup row must outlive the wrapper it dedups: the inbox poller
    /// re-fetches every kind-1059 gift wrap whose `created_at` is within
    /// [`crate::relay::cursor::INBOX_GIFTWRAP_LOOKBACK_SECS`] of the cursor
    /// (7 days, widened by NIP-59's 48h backdating). If we pruned a dedup
    /// row while its wrapper is still re-fetchable, the already-consumed
    /// `KeyPackage` would be re-admitted to MDK and fail with "invalid welcome".
    /// So retention is the inbox lookback plus a 48h margin, referenced from
    /// the lookback const so the two cannot drift apart.
    ///
    /// The inbox lookback is phase-dependent — a re-subscription asks for only
    /// [`crate::relay::cursor::INBOX_RESUBSCRIBE_LOOKBACK_SECS`] — so deriving
    /// retention from the `Initial` constant alone is correct only while that
    /// stays the WIDER of the two. `retention_const_exceeds_inbox_lookback`
    /// pins both halves at compile time.
    pub const PROCESSED_GIFT_WRAP_RETENTION_SECS: i64 =
        crate::relay::cursor::INBOX_GIFTWRAP_LOOKBACK_SECS + 48 * 3600;

    /// Hard cap on the number of `processed_gift_wraps` rows kept.
    ///
    /// A defensive upper bound so the dedup cache cannot grow without limit
    /// (e.g. under a flood of distinct wrappers). When the row count exceeds
    /// this, the oldest rows (by `processed_at`) are evicted. Chosen far above
    /// any realistic in-window wrapper volume so eviction never races a live
    /// re-fetch of a still-relevant wrapper.
    pub const MAX_PROCESSED_GIFT_WRAPS: i64 = 10_000;

    /// Prunes `processed_gift_wraps`: drops rows past the retention window,
    /// then enforces the [`Self::MAX_PROCESSED_GIFT_WRAPS`] row cap.
    ///
    /// Returns the total number of rows removed across both passes. Idempotent
    /// and safe to call on every poll cycle. `now_secs` is the current Unix
    /// **seconds** clock (matching the `processed_at` column, which is written
    /// in seconds).
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn prune_processed_gift_wraps(&self, now_secs: i64) -> Result<u64> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;

        // Pass 1: retention-delete anything older than the window.
        let cutoff = now_secs.saturating_sub(Self::PROCESSED_GIFT_WRAP_RETENTION_SECS);
        let retention_removed = conn.execute(
            "DELETE FROM processed_gift_wraps WHERE processed_at < ?1",
            params![cutoff],
        )?;

        // Pass 2: row-cap. Fast-path a COUNT so the (more expensive) NOT IN
        // eviction only runs when the table is actually over the cap.
        let count: i64 =
            conn.query_row("SELECT COUNT(*) FROM processed_gift_wraps", [], |row| {
                row.get(0)
            })?;

        let cap_removed = if count > Self::MAX_PROCESSED_GIFT_WRAPS {
            conn.execute(
                "DELETE FROM processed_gift_wraps \
                 WHERE wrapper_event_id NOT IN ( \
                     SELECT wrapper_event_id FROM processed_gift_wraps \
                     ORDER BY processed_at DESC LIMIT ?1 \
                 )",
                params![Self::MAX_PROCESSED_GIFT_WRAPS],
            )?
        } else {
            0
        };

        let total = retention_removed.saturating_add(cap_removed);
        Ok(u64::try_from(total).unwrap_or(u64::MAX))
    }

    /// Removes ALL `processed_gift_wraps` rows (wipe-on-logout).
    ///
    /// Idempotent. Subsumed by the whole-file wipe in the logout path, but
    /// kept for symmetry with the other per-table wipes and for testability.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn wipe_all_processed_gift_wraps(&self) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        conn.execute("DELETE FROM processed_gift_wraps", [])?;
        Ok(())
    }

    /// Inserts a `processed_gift_wraps` dedup row with an arbitrary
    /// `mls_group_id` blob, bypassing the circle/membership writes of
    /// [`Self::record_processed_invitation`].
    ///
    /// Only available in tests. Used to exercise the per-group wipe-on-leave
    /// purge (`delete_circle`) against a chosen group id without standing up a
    /// full MLS group.
    ///
    /// # Errors
    ///
    /// Returns an error if the database lock cannot be acquired or the
    /// `INSERT` fails.
    #[cfg(test)]
    pub fn record_gift_wrap_dedup_for_test(
        &self,
        wrapper_event_id: &EventId,
        mls_group_id: &[u8],
        processed_at: i64,
    ) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        conn.execute(
            "INSERT INTO processed_gift_wraps \
             (wrapper_event_id, mls_group_id, processed_at) \
             VALUES (?1, ?2, ?3)",
            params![wrapper_event_id.as_bytes(), mls_group_id, processed_at],
        )?;
        Ok(())
    }
}

/// The `user_settings` key under which the session store's one-time upgrade
/// pass is recorded as finished.
const SESSION_UPGRADED_KEY: &str = "mdk_v024_upgraded";

impl CircleStorage {
    fn read_session_upgraded(&self) -> Result<bool> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| CircleError::Storage("Failed to acquire database lock".into()))?;
        let raw: Option<String> = conn
            .query_row(
                "SELECT value FROM user_settings WHERE key = ?1",
                params![SESSION_UPGRADED_KEY],
                |row| row.get(0),
            )
            .optional()?;
        Ok(raw.as_deref() == Some("1"))
    }

    fn write_session_upgraded(&self) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| CircleError::Storage("Failed to acquire database lock".into()))?;
        conn.execute(
            "INSERT OR REPLACE INTO user_settings (key, value) VALUES (?1, '1')",
            params![SESSION_UPGRADED_KEY],
        )?;
        Ok(())
    }
}

impl crate::nostr::mls::UpgradeMarker for CircleStorage {
    fn upgraded(&self) -> Option<bool> {
        self.read_session_upgraded()
            .inspect_err(|e| log::warn!("the session's upgrade mark was not read: {}", e.code()))
            .ok()
    }

    fn mark_upgraded(&self) -> bool {
        self.write_session_upgraded()
            .inspect_err(|e| log::warn!("the session's upgrade mark was not written: {}", e.code()))
            .is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn create_test_circle(id: u8) -> Circle {
        Circle {
            mls_group_id: GroupId::from_slice(&[id; 32]),
            nostr_group_id: [id; 32],
            display_name: format!("Test Circle {id}"),
            circle_type: CircleType::LocationSharing,
            relays: vec![
                "wss://relay.damus.io".to_string(),
                "wss://relay.primal.net".to_string(),
            ],
            created_at: 1_000_000 + i64::from(id),
            updated_at: 2_000_000 + i64::from(id),
        }
    }

    fn create_test_membership(id: u8) -> CircleMembership {
        CircleMembership {
            mls_group_id: GroupId::from_slice(&[id; 32]),
            status: MembershipStatus::Pending,
            inviter_pubkey: Some(format!("{id:064x}")),
            invited_at: 1_000_000,
            responded_at: None,
        }
    }

    fn create_test_contact(id: u8) -> Contact {
        Contact {
            pubkey: format!("{id:064x}"),
            display_name: Some(format!("Contact {id}")),
            notes: Some(format!("Notes for contact {id}")),
            created_at: 1_000_000,
            updated_at: 2_000_000,
        }
    }

    // ==================== Routing Tests ====================

    fn group_stream_of(id: u8) -> String {
        group_stream(&[id; 32])
    }

    fn prior(
        nostr_group_id: [u8; 32],
        relays: &[String],
        until: u64,
        oldest: u64,
    ) -> PriorRouting<'_> {
        PriorRouting {
            nostr_group_id,
            relays,
            until_epoch: until,
            oldest_kept: oldest,
            written_at: 1,
        }
    }

    /// The lookups every health stamp and last-known write makes by routing
    /// id are index seeks, not reads of every circle.
    #[test]
    fn a_routing_id_is_looked_up_through_its_index() {
        let storage = CircleStorage::in_memory().unwrap();
        let conn = storage.conn().lock().unwrap();
        for (sql, index) in [
            (
                "SELECT mls_group_id FROM circles WHERE nostr_group_id = ?1",
                "idx_circles_nostr_group_id",
            ),
            (
                "SELECT mls_group_id FROM routing_history WHERE nostr_group_id = ?1 LIMIT 1",
                "idx_routing_history_nostr_group_id",
            ),
        ] {
            let plan: Vec<String> = conn
                .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
                .unwrap()
                .query_map([&[0u8; 32][..]], |row| row.get::<_, String>(3))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap();
            assert!(
                plan.iter().any(|step| step.contains(index)),
                "{sql} does not use {index}: {plan:?}",
            );
        }
    }

    /// A circle deleted with a prior routing id another circle names now —
    /// as its current id — takes the locations and the health row under that
    /// id with it, for nothing tells whose they are, and leaves the stream
    /// state the other circle still listens with.
    #[test]
    fn leaving_a_circle_drops_the_rows_under_an_id_another_circle_shares() {
        let storage = CircleStorage::in_memory().unwrap();
        let leaving = create_test_circle(1);
        let staying = create_test_circle(2);
        storage.save_circle(&leaving).unwrap();
        storage.save_circle(&staying).unwrap();
        storage
            .keep_prior_routing(
                &leaving.mls_group_id,
                &prior(staying.nostr_group_id, &leaving.relays, 3, 0),
            )
            .unwrap();
        storage.note_peer_event(&staying.nostr_group_id, 7).unwrap();
        let stream =
            crate::relay::live_sync::group_cursor_stream(&hex::encode(staying.nostr_group_id));
        storage.update_sync_cursor_max(&stream, 9_000).unwrap();
        assert!(storage.delete_circle(&leaving.mls_group_id).unwrap());
        assert_eq!(
            storage
                .circle_health(&staying.nostr_group_id)
                .unwrap()
                .last_peer_event_at_ms,
            None,
            "a leaving circle left a health row under an id it shared",
        );
        assert_eq!(
            storage.read_sync_cursor(&stream).unwrap(),
            Some(9_000),
            "a leaving circle took the stream state another circle listens with",
        );
    }

    /// A moved routing id keeps the routing it leaves, and the new id's
    /// cursor starts at the earlier of
    /// the prior id's cursor and the floor it is given — at the floor when
    /// the prior id has none, and unset when no floor is known.
    #[test]
    fn a_moved_routing_id_starts_at_the_earlier_cursor() {
        let storage = CircleStorage::in_memory().unwrap();
        let left = vec!["wss://left.example.com".to_string()];
        for (id, prior_cursor, floor, started) in [
            (1, Some(10_000), Some(5_000), Some(5_000)),
            (2, Some(3_000), Some(5_000), Some(3_000)),
            (3, None, Some(5_000), Some(5_000)),
            (4, Some(3_000), None, None),
        ] {
            let circle = create_test_circle(id);
            storage.save_circle(&circle).unwrap();
            if let Some(ms) = prior_cursor {
                storage
                    .update_sync_cursor_max(&group_stream_of(id), ms)
                    .unwrap();
            }
            let moved = Circle {
                nostr_group_id: [id + 100; 32],
                relays: vec!["wss://moved.example.com".to_string()],
                ..circle.clone()
            };
            storage
                .follow_routing(&moved, &prior([id; 32], &left, 3, 0), floor)
                .unwrap();
            let row = storage.get_circle(&circle.mls_group_id).unwrap().unwrap();
            assert_eq!(row.nostr_group_id, moved.nostr_group_id);
            assert_eq!(row.relays, moved.relays);
            assert_eq!(
                storage
                    .read_sync_cursor(&group_stream_of(id + 100))
                    .unwrap(),
                started,
                "circle {id}"
            );
            assert_eq!(
                storage
                    .prior_routings(&circle.mls_group_id, 0, None)
                    .unwrap(),
                vec![([id; 32], left.clone())],
                "circle {id}: the routing it left was not kept with the move"
            );
        }
    }

    /// A rotation back to an id the circle used before, which still has
    /// rows of the circle's under it — residue, or a write made with the id
    /// it had then — moves without a conflict: the peer row under the id it
    /// is leaving wins, each health instant keeps the later, and a peer only
    /// the old id kept stays.
    #[test]
    fn a_rotation_back_to_an_id_with_rows_under_it_merges_them() {
        let storage = CircleStorage::in_memory().unwrap();
        let circle = Circle {
            nostr_group_id: [0xB0; 32],
            ..create_test_circle(1)
        };
        storage.save_circle(&circle).unwrap();
        let (back, current) = ([0xA0; 32], [0xB0; 32]);
        let row = |id: [u8; 32], sender: &str, latitude: f64| LastKnownLocation {
            nostr_group_id: id,
            sender_pubkey: sender.to_string(),
            latitude,
            longitude: 0.0,
            geohash: "s0000000".to_string(),
            display_name: None,
            timestamp: 1_000,
            expires_at: 2_000,
            purge_after: i64::MAX,
            updated_at: 1_000,
        };
        for (id, sender, latitude) in [(back, "aa", 1.0), (back, "cc", 3.0), (current, "aa", 2.0)] {
            storage
                .upsert_last_known_location(&row(id, sender, latitude))
                .unwrap();
        }
        storage.note_publish_acked(&back, 9_000).unwrap();
        storage.note_peer_event(&back, 1_000).unwrap();
        storage.note_publish_acked(&current, 5_000).unwrap();
        storage.note_peer_event(&current, 7_000).unwrap();
        let moved = Circle {
            nostr_group_id: back,
            ..circle.clone()
        };
        storage
            .follow_routing(&moved, &prior(current, &circle.relays, 9, 0), Some(1))
            .expect("a rotation back moves without a conflict");
        let mut kept: Vec<(String, f64)> = storage
            .snapshot_last_known_for_circle(&back, 1_500)
            .unwrap()
            .into_iter()
            .map(|row| (row.sender_pubkey, row.latitude))
            .collect();
        kept.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(kept, vec![("aa".to_string(), 2.0), ("cc".to_string(), 3.0)]);
        assert!(storage
            .snapshot_last_known_for_circle(&current, 1_500)
            .unwrap()
            .is_empty());
        let health = storage.circle_health(&back).unwrap();
        assert_eq!(
            (
                health.last_publish_acked_at_ms,
                health.last_peer_event_at_ms
            ),
            (Some(9_000), Some(7_000))
        );
        assert_eq!(
            storage.circle_health(&current).unwrap(),
            CircleHealth::default()
        );
    }

    /// A prior routing the window no longer keeps takes the sync state of its
    /// routing id with it — unless a routing still kept, or a circle's
    /// current routing, uses that id.
    #[test]
    fn a_forgotten_prior_routing_id_takes_its_sync_state_with_it() {
        let storage = CircleStorage::in_memory().unwrap();
        let circle = create_test_circle(1);
        storage.save_circle(&circle).unwrap();
        let group = &circle.mls_group_id;
        let relays = vec!["wss://prior.example.com".to_string()];
        for id in [1, 7, 8] {
            storage
                .update_sync_cursor_max(&group_stream_of(id), 9_000)
                .unwrap();
            storage
                .lower_backfill_floor(&group_stream_of(id), 4)
                .unwrap();
            storage.bump_cutoff_holds(&group_stream_of(id)).unwrap();
            storage
                .owe_relay_floor(&[id; 32], "wss://owed.example.com", 4)
                .unwrap();
        }
        storage
            .keep_prior_routing(group, &prior([7; 32], &relays, 2, 0))
            .unwrap();
        storage
            .keep_prior_routing(group, &prior([1; 32], &relays, 3, 0))
            .unwrap();
        storage
            .keep_prior_routing(group, &prior([8; 32], &relays, 4, 0))
            .unwrap();
        storage
            .keep_prior_routing(group, &prior([8; 32], &relays, 7, 0))
            .unwrap();
        storage
            .keep_prior_routing(group, &prior([9; 32], &relays, 9, 5))
            .unwrap();
        let held = |id: u8| {
            let stream = group_stream_of(id);
            (
                storage.read_sync_cursor(&stream).unwrap().is_some(),
                storage.read_backfill_floor(&stream).unwrap().is_some(),
                storage.read_cutoff_holds(&stream).unwrap() > 0,
                storage
                    .relay_floor(&[id; 32], "wss://owed.example.com")
                    .unwrap()
                    .is_some(),
            )
        };
        assert_eq!(
            held(7),
            (false, false, false, false),
            "a forgotten id kept its state"
        );
        assert_eq!(
            held(1),
            (true, true, true, true),
            "the circle's current id lost its state"
        );
        assert_eq!(
            held(8),
            (true, true, true, true),
            "an id a kept routing uses lost its state"
        );
        let kept: Vec<[u8; 32]> = storage
            .prior_routings(group, 0, None)
            .unwrap()
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        assert_eq!(kept, vec![[8; 32], [9; 32]]);
    }

    // ==================== Circle Tests ====================

    #[test]
    fn save_and_get_circle() {
        let storage = CircleStorage::in_memory().unwrap();
        let circle = create_test_circle(1);

        storage.save_circle(&circle).unwrap();
        let retrieved = storage.get_circle(&circle.mls_group_id).unwrap().unwrap();

        assert_eq!(
            retrieved.mls_group_id.as_slice(),
            circle.mls_group_id.as_slice()
        );
        assert_eq!(retrieved.nostr_group_id, circle.nostr_group_id);
        assert_eq!(retrieved.display_name, circle.display_name);
        assert_eq!(retrieved.circle_type, circle.circle_type);
        assert_eq!(retrieved.created_at, circle.created_at);
        assert_eq!(retrieved.updated_at, circle.updated_at);
    }

    #[test]
    fn get_nonexistent_circle_returns_none() {
        let storage = CircleStorage::in_memory().unwrap();
        let result = storage.get_circle(&GroupId::from_slice(&[99; 32])).unwrap();
        assert!(result.is_none());
    }

    #[test]
    fn save_circle_updates_existing() {
        let storage = CircleStorage::in_memory().unwrap();
        let mut circle = create_test_circle(1);

        storage.save_circle(&circle).unwrap();

        circle.display_name = "Updated Name".to_string();
        circle.updated_at = 3_000_000;
        storage.save_circle(&circle).unwrap();

        let retrieved = storage.get_circle(&circle.mls_group_id).unwrap().unwrap();
        assert_eq!(retrieved.display_name, "Updated Name");
        assert_eq!(retrieved.updated_at, 3_000_000);
    }

    #[test]
    fn get_all_circles_ordered_by_updated_at() {
        let storage = CircleStorage::in_memory().unwrap();

        let circle1 = Circle {
            updated_at: 1_000_000,
            ..create_test_circle(1)
        };
        let circle2 = Circle {
            updated_at: 3_000_000,
            ..create_test_circle(2)
        };
        let circle3 = Circle {
            updated_at: 2_000_000,
            ..create_test_circle(3)
        };

        storage.save_circle(&circle1).unwrap();
        storage.save_circle(&circle2).unwrap();
        storage.save_circle(&circle3).unwrap();

        let ordered = storage.get_all_circles().unwrap();
        assert_eq!(ordered.len(), 3);
        // Should be ordered by updated_at DESC
        assert_eq!(ordered[0].updated_at, 3_000_000);
        assert_eq!(ordered[1].updated_at, 2_000_000);
        assert_eq!(ordered[2].updated_at, 1_000_000);
    }

    #[test]
    fn delete_circle_removes_all_related_data() {
        let storage = CircleStorage::in_memory().unwrap();
        let circle = create_test_circle(1);
        let membership = create_test_membership(1);
        let ui_state = CircleUiState {
            mls_group_id: GroupId::from_slice(&[1; 32]),
            last_read_message_id: Some("msg123".to_string()),
            pin_order: Some(1),
            is_muted: false,
        };

        storage.save_circle(&circle).unwrap();
        storage.save_membership(&membership).unwrap();
        storage.save_ui_state(&ui_state).unwrap();

        storage.delete_circle(&circle.mls_group_id).unwrap();

        assert!(storage.get_circle(&circle.mls_group_id).unwrap().is_none());
        assert!(storage
            .get_membership(&circle.mls_group_id)
            .unwrap()
            .is_none());
        assert!(storage
            .get_ui_state(&circle.mls_group_id)
            .unwrap()
            .is_none());
    }

    #[test]
    fn circle_type_direct_share() {
        let storage = CircleStorage::in_memory().unwrap();
        let circle = Circle {
            circle_type: CircleType::DirectShare,
            ..create_test_circle(1)
        };

        storage.save_circle(&circle).unwrap();
        let retrieved = storage.get_circle(&circle.mls_group_id).unwrap().unwrap();
        assert_eq!(retrieved.circle_type, CircleType::DirectShare);
    }

    // ==================== Circle-name sanitization ====================

    /// The stored `display_name`, read WITHOUT the row mapper — otherwise a
    /// write-side assertion could be satisfied by the read-side sanitizer.
    fn raw_circle_name(storage: &CircleStorage, mls_group_id: &GroupId) -> String {
        let conn = storage.conn.lock().unwrap();
        conn.query_row(
            "SELECT display_name FROM circles WHERE mls_group_id = ?1",
            params![mls_group_id.as_slice()],
            |r| r.get::<_, String>(0),
        )
        .unwrap()
    }

    /// Writes a circle row straight to SQL, bypassing every writer — the shape
    /// of a row an install stored before the sanitizer was wired.
    fn insert_raw_circle(storage: &CircleStorage, circle: &Circle) {
        let conn = storage.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO circles (mls_group_id, nostr_group_id, display_name, circle_type, relays, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, '[]', ?5, ?6)",
            params![
                circle.mls_group_id.as_slice(),
                &circle.nostr_group_id[..],
                &circle.display_name,
                circle.circle_type.as_str(),
                circle.created_at,
                circle.updated_at,
            ],
        )
        .unwrap();
    }

    #[test]
    fn save_circle_sanitizes_the_name_it_stores() {
        let storage = CircleStorage::in_memory().unwrap();
        let circle = Circle {
            display_name: "Fa\u{202E}mi\u{200B}ly".to_string(),
            ..create_test_circle(1)
        };
        storage.save_circle(&circle).unwrap();
        assert_eq!(raw_circle_name(&storage, &circle.mls_group_id), "Family");
    }

    #[test]
    fn a_joined_circles_remote_name_is_sanitized_before_it_is_stored() {
        // `record_processed_invitation` is the write site for a circle whose
        // name Haven did NOT author: it is verbatim the MLS group-profile name
        // the inviter chose.
        let storage = CircleStorage::in_memory().unwrap();
        let circle = Circle {
            display_name: "Ne\u{2066}igh\u{200B}bours".to_string(),
            ..create_test_circle(7)
        };
        let membership = CircleMembership {
            status: MembershipStatus::Accepted,
            ..create_test_membership(7)
        };
        storage
            .record_processed_invitation(
                &EventId::from_byte_array([0; 32]),
                &circle,
                &membership,
                1_700,
            )
            .unwrap();
        assert_eq!(
            raw_circle_name(&storage, &circle.mls_group_id),
            "Neighbours"
        );
    }

    #[test]
    fn a_circle_row_written_before_the_sanitizer_existed_is_sanitized_on_read() {
        // Both read sites, because a row that only ONE of them cleans still
        // reaches a rendered line through the other.
        let storage = CircleStorage::in_memory().unwrap();
        let circle = Circle {
            display_name: "Fa\u{202E}mi\u{200B}ly".to_string(),
            ..create_test_circle(3)
        };
        insert_raw_circle(&storage, &circle);

        let single = storage.get_circle(&circle.mls_group_id).unwrap().unwrap();
        assert_eq!(single.display_name, "Family");

        let all = storage.get_all_circles().unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].display_name, "Family");
    }

    #[test]
    fn an_unbounded_remote_circle_name_is_capped_at_the_display_name_limit() {
        // The picker renders this name on one line; nothing else bounds it.
        let storage = CircleStorage::in_memory().unwrap();
        let circle = Circle {
            display_name: "x".repeat(4_000),
            ..create_test_circle(4)
        };
        storage.save_circle(&circle).unwrap();
        let stored = storage.get_circle(&circle.mls_group_id).unwrap().unwrap();
        assert_eq!(
            stored.display_name.chars().count(),
            crate::directory::DISPLAY_NAME_MAX_GRAPHEMES
        );
    }

    #[test]
    fn two_circle_names_differing_only_by_padding_read_back_identical() {
        // The disambiguator (member-picker plan §7.2.2) decides that a circle
        // "sets a row apart" by comparing names. Padding that renders as
        // nothing must not make two identical-looking names compare unequal.
        let storage = CircleStorage::in_memory().unwrap();
        let honest = Circle {
            display_name: "Family".to_string(),
            ..create_test_circle(5)
        };
        let spoofed = Circle {
            display_name: "Fam\u{200B}ily".to_string(),
            ..create_test_circle(6)
        };
        storage.save_circle(&honest).unwrap();
        storage.save_circle(&spoofed).unwrap();

        let names: Vec<String> = storage
            .get_all_circles()
            .unwrap()
            .into_iter()
            .map(|c| c.display_name)
            .collect();
        assert_eq!(names, vec!["Family".to_string(), "Family".to_string()]);
    }

    // ==================== Membership Tests ====================

    #[test]
    fn save_and_get_membership() {
        let storage = CircleStorage::in_memory().unwrap();
        let circle = create_test_circle(1);
        let membership = create_test_membership(1);

        storage.save_circle(&circle).unwrap();
        storage.save_membership(&membership).unwrap();

        let retrieved = storage
            .get_membership(&membership.mls_group_id)
            .unwrap()
            .unwrap();
        assert_eq!(retrieved.status, MembershipStatus::Pending);
        assert_eq!(retrieved.inviter_pubkey, membership.inviter_pubkey);
        assert_eq!(retrieved.invited_at, membership.invited_at);
        assert!(retrieved.responded_at.is_none());
    }

    #[test]
    fn update_membership_status() {
        let storage = CircleStorage::in_memory().unwrap();
        let circle = create_test_circle(1);
        let membership = create_test_membership(1);

        storage.save_circle(&circle).unwrap();
        storage.save_membership(&membership).unwrap();

        let now = 3_000_000_i64;
        storage
            .update_membership_status(
                &membership.mls_group_id,
                MembershipStatus::Accepted,
                Some(now),
            )
            .unwrap();

        let retrieved = storage
            .get_membership(&membership.mls_group_id)
            .unwrap()
            .unwrap();
        assert_eq!(retrieved.status, MembershipStatus::Accepted);
        assert_eq!(retrieved.responded_at, Some(now));
    }

    #[test]
    fn update_membership_status_nonexistent_fails() {
        let storage = CircleStorage::in_memory().unwrap();
        let result = storage.update_membership_status(
            &GroupId::from_slice(&[99; 32]),
            MembershipStatus::Accepted,
            None,
        );
        assert!(result.is_err());
    }

    #[test]
    fn membership_status_declined() {
        let storage = CircleStorage::in_memory().unwrap();
        let circle = create_test_circle(1);
        let mut membership = create_test_membership(1);
        membership.status = MembershipStatus::Declined;
        membership.responded_at = Some(2_000_000);

        storage.save_circle(&circle).unwrap();
        storage.save_membership(&membership).unwrap();

        let retrieved = storage
            .get_membership(&membership.mls_group_id)
            .unwrap()
            .unwrap();
        assert_eq!(retrieved.status, MembershipStatus::Declined);
        assert_eq!(retrieved.responded_at, Some(2_000_000));
    }

    // ==================== Contact Tests ====================

    #[test]
    fn save_and_get_contact() {
        let storage = CircleStorage::in_memory().unwrap();
        let contact = create_test_contact(1);

        storage.save_contact(&contact).unwrap();
        let retrieved = storage.get_contact(&contact.pubkey).unwrap().unwrap();

        assert_eq!(retrieved.pubkey, contact.pubkey);
        assert_eq!(retrieved.display_name, contact.display_name);
        assert_eq!(retrieved.notes, contact.notes);
    }

    #[test]
    fn get_nonexistent_contact_returns_none() {
        let storage = CircleStorage::in_memory().unwrap();
        let result = storage.get_contact("nonexistent").unwrap();
        assert!(result.is_none());
    }

    #[test]
    fn save_contact_updates_existing() {
        let storage = CircleStorage::in_memory().unwrap();
        let mut contact = create_test_contact(1);

        storage.save_contact(&contact).unwrap();

        contact.display_name = Some("Updated Name".to_string());
        contact.updated_at = 3_000_000;
        storage.save_contact(&contact).unwrap();

        let retrieved = storage.get_contact(&contact.pubkey).unwrap().unwrap();
        assert_eq!(retrieved.display_name, Some("Updated Name".to_string()));
        assert_eq!(retrieved.updated_at, 3_000_000);
    }

    #[test]
    fn contact_with_no_optional_fields() {
        let storage = CircleStorage::in_memory().unwrap();
        let contact = Contact {
            pubkey: "abc123".to_string(),
            display_name: None,
            notes: None,
            created_at: 1_000_000,
            updated_at: 2_000_000,
        };

        storage.save_contact(&contact).unwrap();
        let retrieved = storage.get_contact(&contact.pubkey).unwrap().unwrap();

        assert!(retrieved.display_name.is_none());
        assert!(retrieved.notes.is_none());
    }

    #[test]
    fn get_all_contacts_ordered() {
        let storage = CircleStorage::in_memory().unwrap();

        let contact1 = Contact {
            pubkey: "aaa".to_string(),
            display_name: Some("Zoe".to_string()),
            ..create_test_contact(1)
        };
        let contact2 = Contact {
            pubkey: "bbb".to_string(),
            display_name: Some("Alice".to_string()),
            ..create_test_contact(2)
        };
        let contact3 = Contact {
            pubkey: "ccc".to_string(),
            display_name: None,
            ..create_test_contact(3)
        };

        storage.save_contact(&contact1).unwrap();
        storage.save_contact(&contact2).unwrap();
        storage.save_contact(&contact3).unwrap();

        let ordered = storage.get_all_contacts().unwrap();
        assert_eq!(ordered.len(), 3);
        // Should be ordered by display_name (NULLS LAST), then pubkey
        assert_eq!(ordered[0].display_name, Some("Alice".to_string()));
        assert_eq!(ordered[1].display_name, Some("Zoe".to_string()));
        assert!(ordered[2].display_name.is_none());
    }

    #[test]
    fn delete_contact() {
        let storage = CircleStorage::in_memory().unwrap();
        let contact = create_test_contact(1);

        storage.save_contact(&contact).unwrap();
        storage.delete_contact(&contact.pubkey).unwrap();

        assert!(storage.get_contact(&contact.pubkey).unwrap().is_none());
    }

    #[test]
    fn delete_nonexistent_contact_succeeds() {
        let storage = CircleStorage::in_memory().unwrap();
        // Should not error even if contact doesn't exist
        storage.delete_contact("nonexistent").unwrap();
    }

    // ==================== UI State Tests ====================

    #[test]
    fn save_and_get_ui_state() {
        let storage = CircleStorage::in_memory().unwrap();
        let circle = create_test_circle(1);
        let ui_state = CircleUiState {
            mls_group_id: GroupId::from_slice(&[1; 32]),
            last_read_message_id: Some("msg123".to_string()),
            pin_order: Some(5),
            is_muted: true,
        };

        storage.save_circle(&circle).unwrap();
        storage.save_ui_state(&ui_state).unwrap();

        let retrieved = storage
            .get_ui_state(&ui_state.mls_group_id)
            .unwrap()
            .unwrap();
        assert_eq!(retrieved.last_read_message_id, Some("msg123".to_string()));
        assert_eq!(retrieved.pin_order, Some(5));
        assert!(retrieved.is_muted);
    }

    #[test]
    fn get_nonexistent_ui_state_returns_none() {
        let storage = CircleStorage::in_memory().unwrap();
        let result = storage
            .get_ui_state(&GroupId::from_slice(&[99; 32]))
            .unwrap();
        assert!(result.is_none());
    }

    #[test]
    fn save_ui_state_updates_existing() {
        let storage = CircleStorage::in_memory().unwrap();
        let circle = create_test_circle(1);
        let mut ui_state = CircleUiState {
            mls_group_id: GroupId::from_slice(&[1; 32]),
            last_read_message_id: Some("msg123".to_string()),
            pin_order: Some(5),
            is_muted: false,
        };

        storage.save_circle(&circle).unwrap();
        storage.save_ui_state(&ui_state).unwrap();

        ui_state.last_read_message_id = Some("msg456".to_string());
        ui_state.is_muted = true;
        storage.save_ui_state(&ui_state).unwrap();

        let retrieved = storage
            .get_ui_state(&ui_state.mls_group_id)
            .unwrap()
            .unwrap();
        assert_eq!(retrieved.last_read_message_id, Some("msg456".to_string()));
        assert!(retrieved.is_muted);
    }

    #[test]
    fn ui_state_with_no_optional_fields() {
        let storage = CircleStorage::in_memory().unwrap();
        let circle = create_test_circle(1);
        let ui_state = CircleUiState {
            mls_group_id: GroupId::from_slice(&[1; 32]),
            last_read_message_id: None,
            pin_order: None,
            is_muted: false,
        };

        storage.save_circle(&circle).unwrap();
        storage.save_ui_state(&ui_state).unwrap();

        let retrieved = storage
            .get_ui_state(&ui_state.mls_group_id)
            .unwrap()
            .unwrap();
        assert!(retrieved.last_read_message_id.is_none());
        assert!(retrieved.pin_order.is_none());
        assert!(!retrieved.is_muted);
    }

    // ==================== Encryption Tests ====================

    /// Generates a test hex key (64 hex chars = 32 bytes).
    fn test_hex_key() -> String {
        "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".to_string()
    }

    #[test]
    fn new_encrypted_creates_database() {
        let dir = tempfile::TempDir::new().unwrap();
        let db_path = dir.path().join("encrypted_test.db");

        let storage = CircleStorage::new(&db_path, Some(&test_hex_key()))
            .expect("should create encrypted DB");

        // Verify basic operations work
        let circles = storage.get_all_circles().unwrap();
        assert!(circles.is_empty());
    }

    #[test]
    fn encrypted_db_stores_and_retrieves_data() {
        let dir = tempfile::TempDir::new().unwrap();
        let db_path = dir.path().join("encrypted_data.db");
        let key = test_hex_key();

        // Create encrypted DB and store data
        {
            let storage =
                CircleStorage::new(&db_path, Some(&key)).expect("should create encrypted DB");
            let circle = create_test_circle(1);
            storage.save_circle(&circle).unwrap();
        }

        // Reopen and verify data persists
        {
            let storage =
                CircleStorage::new(&db_path, Some(&key)).expect("should reopen encrypted DB");
            let circles = storage.get_all_circles().unwrap();
            assert_eq!(circles.len(), 1);
            assert_eq!(circles[0].display_name, "Test Circle 1");
        }
    }

    /// A member's petname is promised to stay on the device under the keyring
    /// key: no byte of it may sit in plaintext in the database or a sidecar.
    #[test]
    fn contact_petname_is_encrypted_at_rest() {
        const PETNAME: &str = "PETNAME_AT_REST_SENTINEL_Quillon_Marsh";
        let dir = tempfile::TempDir::new().unwrap();
        let db_path = dir.path().join("circles.db");
        let scan = |phase: &str| {
            let mut scanned = 0;
            for ext in ["", "-wal", "-shm", "-journal"] {
                let path = std::path::PathBuf::from(format!("{}{ext}", db_path.display()));
                let Ok(bytes) = std::fs::read(&path) else {
                    continue;
                };
                scanned += 1;
                assert!(
                    !bytes
                        .windows(PETNAME.len())
                        .any(|w| w == PETNAME.as_bytes()),
                    "petname in plaintext in '{ext}' ({phase})"
                );
            }
            assert!(scanned > 0, "no database file scanned ({phase})");
        };

        {
            let storage = CircleStorage::new(&db_path, Some(&test_hex_key())).unwrap();
            let mut contact = create_test_contact(7);
            contact.display_name = Some(PETNAME.to_string());
            storage.save_contact(&contact).unwrap();
            assert_eq!(
                storage
                    .get_contact(&contact.pubkey)
                    .unwrap()
                    .unwrap()
                    .display_name
                    .as_deref(),
                Some(PETNAME),
                "the petname must round-trip through the cipher"
            );
            scan("open");
        }
        scan("closed");
    }

    /// Reads a scalar PRAGMA value off a storage instance's connection.
    fn pragma_string(storage: &CircleStorage, pragma: &str) -> String {
        let conn = storage.conn().lock().unwrap();
        conn.query_row(&format!("PRAGMA {pragma}"), [], |r| r.get::<_, String>(0))
            .unwrap()
    }

    fn pragma_i64(storage: &CircleStorage, pragma: &str) -> i64 {
        let conn = storage.conn().lock().unwrap();
        conn.query_row(&format!("PRAGMA {pragma}"), [], |r| r.get::<_, i64>(0))
            .unwrap()
    }

    /// M7-B (d): `busy_timeout = 2000` is applied to `circles.db` on the real
    /// ENCRYPTED constructor path (the production path). This is marker-table
    /// defense-in-depth — see `apply_hardening_pragmas`. Verified on-disk
    /// encrypted (not just `in_memory`) so the production path is the one pinned.
    #[test]
    fn m7b_busy_timeout_is_set_on_circles_db() {
        let dir = tempfile::TempDir::new().unwrap();
        let db_path = dir.path().join("busy_timeout.db");
        let storage =
            CircleStorage::new(&db_path, Some(&test_hex_key())).expect("create encrypted DB");
        assert_eq!(
            pragma_i64(&storage, "busy_timeout"),
            2000,
            "circles.db must carry busy_timeout=2000 (M7-B marker defense-in-depth)"
        );
    }

    /// A circle's removal mark is cleared in this database before its
    /// commit's record is written in MDK's (`commit_notes`), and that order
    /// means something across a power loss only if the clear is on disk when
    /// the call that made it returns: `synchronous = FULL`, on the encrypted
    /// path the product opens. `SQLite`'s default; pinned so that a
    /// performance pragma added here later has to argue with this.
    #[test]
    fn a_write_to_circles_db_is_on_disk_when_it_returns() {
        let dir = tempfile::TempDir::new().unwrap();
        let storage = CircleStorage::new(&dir.path().join("sync.db"), Some(&test_hex_key()))
            .expect("create encrypted DB");
        assert_eq!(
            pragma_i64(&storage, "synchronous"),
            2,
            "circles.db no longer syncs each commit before returning: the removal \
             mark's clear-before-record order would not survive a power loss",
        );
    }

    /// M7-B (d): the unencrypted constructor path also applies `busy_timeout`
    /// (it flows through the same `apply_hardening_pragmas`), so the concurrency
    /// posture is identical regardless of encryption.
    #[test]
    fn m7b_busy_timeout_is_set_on_unencrypted_circles_db() {
        let dir = tempfile::TempDir::new().unwrap();
        let db_path = dir.path().join("busy_timeout_plain.db");
        let storage = CircleStorage::new(&db_path, None).expect("create unencrypted DB");
        assert_eq!(pragma_i64(&storage, "busy_timeout"), 2000);
    }

    /// M7-B / M4 assertion (must precede any native background wake): `circles.db`
    /// is ROLLBACK-JOURNAL, NOT WAL. The whole M7 concurrency argument
    /// (`busy_timeout` + the process-global `write_lock`, with MDK's DB kept
    /// pristine at `busy_timeout=0`) rests on `circles.db` NOT being WAL; if a
    /// future change flips it to WAL this fails loudly so the reasoning cannot
    /// silently drift.
    ///
    /// # MDK's `haven_mdk.db` invariant (documented, not asserted here)
    ///
    /// This assertion covers `circles.db` only. The Dark Matter MLS store
    /// (`storage-sqlite`'s `session.sqlite`) is a SEPARATE database owned by the
    /// single process-global `SessionHost`; its concurrent-writer safety comes
    /// from its one `tokio::sync::Mutex` (Rule 14), not from
    /// this crate's PRAGMAs — the sweep's own connection shares those options and lock.
    #[test]
    fn m7b_m4_circles_db_is_rollback_journal_not_wal() {
        let dir = tempfile::TempDir::new().unwrap();
        let db_path = dir.path().join("journal_mode.db");
        let storage =
            CircleStorage::new(&db_path, Some(&test_hex_key())).expect("create encrypted DB");
        let mode = pragma_string(&storage, "journal_mode").to_ascii_lowercase();
        assert!(
            mode == "delete" || mode == "truncate",
            "circles.db MUST be rollback-journal (delete|truncate), got `{mode}`. \
             The M7 concurrency reasoning assumes NON-WAL; do not flip journal_mode \
             without revisiting the write_lock design."
        );
        assert_ne!(mode, "wal", "circles.db must not be WAL (M4 assertion)");
    }

    #[test]
    fn encrypted_db_wrong_key_cannot_read() {
        let dir = tempfile::TempDir::new().unwrap();
        let db_path = dir.path().join("encrypted_wrong_key.db");
        let key1 = test_hex_key();
        let key2 = "abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789".to_string();

        // Create encrypted DB with key1
        {
            let storage =
                CircleStorage::new(&db_path, Some(&key1)).expect("should create encrypted DB");
            let circle = create_test_circle(1);
            storage.save_circle(&circle).unwrap();
        }

        let result = CircleStorage::new(&db_path, Some(&key2));
        assert!(
            result.is_err(),
            "Wrong key should fail to open encrypted DB"
        );
    }

    /// A file the key cannot read is never read without it (RUSTSEC-2026-0459:
    /// a planted plaintext file with a crafted `-wal` reaches a row only
    /// through a keyless read): the keyed open refuses it and leaves it as it
    /// was, with nothing copied out of it.
    #[test]
    fn a_plaintext_file_is_refused_and_left_untouched() {
        let dir = tempfile::TempDir::new().unwrap();
        let db_path = dir.path().join("plaintext.db");
        {
            let storage = CircleStorage::new(&db_path, None).expect("should create unencrypted DB");
            storage.save_circle(&create_test_circle(1)).unwrap();
        }
        let before = std::fs::read(&db_path).unwrap();

        let Err(err) = CircleStorage::new(&db_path, Some(&test_hex_key())) else {
            panic!("a keyed open must refuse a file its key cannot read")
        };
        assert!(matches!(err, CircleError::Storage(_)), "{err:?}");

        assert_eq!(
            std::fs::read(&db_path).unwrap(),
            before,
            "the file was changed"
        );
        let names: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["plaintext.db"], "something was written beside it");
        let storage = CircleStorage::new(&db_path, None).expect("still plaintext");
        assert_eq!(storage.get_all_circles().unwrap().len(), 1);
    }

    #[test]
    fn unencrypted_db_still_works() {
        let dir = tempfile::TempDir::new().unwrap();
        let db_path = dir.path().join("unencrypted_test.db");

        let storage = CircleStorage::new(&db_path, None).expect("should create unencrypted DB");
        let circle = create_test_circle(1);
        storage.save_circle(&circle).unwrap();

        let retrieved = storage.get_all_circles().unwrap();
        assert_eq!(retrieved.len(), 1);
    }

    #[test]
    fn rejects_invalid_hex_key_too_short() {
        let dir = tempfile::TempDir::new().unwrap();
        let db_path = dir.path().join("bad_key.db");

        let result = CircleStorage::new(&db_path, Some("abcdef"));
        let Err(err) = result else {
            panic!("Should reject key shorter than 64 chars")
        };
        // The expected-format hint lives in the variant's PAYLOAD: `Display`
        // renders no payload, because on other variants it is SQLite prose that
        // can echo a bound pubkey (Security Rule 15).
        let CircleError::InvalidData(detail) = &err else {
            panic!("a malformed key is invalid data, not {err:?}")
        };
        assert!(
            detail.contains("64 hex characters"),
            "Error should mention expected format: {detail}"
        );
        assert_eq!(err.to_string(), "Invalid data");
    }

    #[test]
    fn rejects_invalid_hex_key_non_hex() {
        let dir = tempfile::TempDir::new().unwrap();
        let db_path = dir.path().join("bad_key2.db");

        // 64 chars but contains 'g' which is not a hex digit
        let bad_key = "g123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let result = CircleStorage::new(&db_path, Some(bad_key));
        assert!(result.is_err(), "Should reject non-hex characters");
    }

    #[test]
    fn rejects_invalid_hex_key_too_long() {
        let dir = tempfile::TempDir::new().unwrap();
        let db_path = dir.path().join("bad_key3.db");

        // 65 hex chars (one too many)
        let long_key = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0";
        let result = CircleStorage::new(&db_path, Some(long_key));
        assert!(result.is_err(), "Should reject key longer than 64 chars");
    }

    #[test]
    fn a_wrong_key_does_not_corrupt_the_encrypted_db() {
        let dir = tempfile::TempDir::new().unwrap();
        let db_path = dir.path().join("no_corrupt.db");
        let key1 = test_hex_key();
        let key2 = "abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789".to_string();

        // Create encrypted DB with key1 and store data
        {
            let storage =
                CircleStorage::new(&db_path, Some(&key1)).expect("should create encrypted DB");
            let circle = create_test_circle(1);
            storage.save_circle(&circle).unwrap();
        }

        // Attempt to open with key2 — should fail with clear error, NOT corrupt the DB
        let result = CircleStorage::new(&db_path, Some(&key2));
        let Err(err) = result else {
            panic!("Wrong key should fail")
        };
        // Again on the payload, not the rendering (see
        // `rejects_invalid_hex_key_too_short`).
        let CircleError::Storage(detail) = &err else {
            panic!("a wrong key is a storage failure, not {err:?}")
        };
        assert!(
            detail.contains("different key"),
            "Error should indicate wrong key: {detail}"
        );
        assert_eq!(err.to_string(), "Storage error");

        // Verify key1 still works — DB was not corrupted
        {
            let storage =
                CircleStorage::new(&db_path, Some(&key1)).expect("DB should still work with key1");
            let circles = storage.get_all_circles().unwrap();
            assert_eq!(
                circles.len(),
                1,
                "Data should be intact after wrong-key attempt"
            );
        }
    }

    // ==================== Last-Known Location Tests ====================

    fn create_test_last_known(
        group_id_byte: u8,
        sender: &str,
        timestamp: i64,
    ) -> LastKnownLocation {
        LastKnownLocation {
            nostr_group_id: [group_id_byte; 32],
            sender_pubkey: sender.to_string(),
            latitude: 40.7128,
            longitude: -74.0060,
            geohash: "dr5regw".to_string(),
            display_name: Some("Alice".to_string()),
            timestamp,
            expires_at: timestamp + 900,
            purge_after: timestamp + 24 * 60 * 60,
            updated_at: timestamp,
        }
    }

    #[test]
    fn last_known_upsert_and_snapshot() {
        let storage = CircleStorage::in_memory().unwrap();
        let loc = create_test_last_known(1, "alice_pubkey", 1_000_000);

        storage.upsert_last_known_location(&loc).unwrap();

        let snapshot = storage
            .snapshot_last_known_for_circle(&[1; 32], 1_000_000)
            .unwrap();
        assert_eq!(snapshot.len(), 1);
        assert_eq!(snapshot[0], loc);
    }

    #[test]
    fn last_known_upsert_ignores_older_timestamp() {
        let storage = CircleStorage::in_memory().unwrap();
        let newer = create_test_last_known(1, "alice", 2_000_000);
        let older = create_test_last_known(1, "alice", 1_000_000);

        storage.upsert_last_known_location(&newer).unwrap();
        storage.upsert_last_known_location(&older).unwrap();

        let snapshot = storage.snapshot_last_known_for_circle(&[1; 32], 0).unwrap();
        assert_eq!(snapshot.len(), 1);
        assert_eq!(snapshot[0].timestamp, 2_000_000);
    }

    /// Of two fixes of one member dated in the same second the first to
    /// arrive is the one kept: only a strictly fresher fix replaces a row.
    #[test]
    fn last_known_upsert_keeps_the_first_of_two_fixes_dated_in_the_same_second() {
        let storage = CircleStorage::in_memory().unwrap();
        let first = create_test_last_known(1, "alice", 1_000_000);
        let mut second = first.clone();
        second.latitude = 41.0;

        storage.upsert_last_known_location(&first).unwrap();
        storage.upsert_last_known_location(&second).unwrap();

        let snapshot = storage.snapshot_last_known_for_circle(&[1; 32], 0).unwrap();
        assert_eq!(snapshot.len(), 1);
        assert!(
            (snapshot[0].latitude - first.latitude).abs() < f64::EPSILON,
            "a fix no fresher than the one stored replaced it",
        );
    }

    #[test]
    fn last_known_upsert_updates_on_newer_timestamp() {
        let storage = CircleStorage::in_memory().unwrap();
        let mut loc = create_test_last_known(1, "alice", 1_000_000);
        storage.upsert_last_known_location(&loc).unwrap();

        loc.timestamp = 2_000_000;
        loc.latitude = 41.0;
        loc.purge_after = 2_000_000 + 3600;
        storage.upsert_last_known_location(&loc).unwrap();

        let snapshot = storage.snapshot_last_known_for_circle(&[1; 32], 0).unwrap();
        assert_eq!(snapshot.len(), 1);
        assert_eq!(snapshot[0].timestamp, 2_000_000);
        assert!((snapshot[0].latitude - 41.0).abs() < f64::EPSILON);
    }

    #[test]
    fn last_known_upsert_takes_an_honest_fix_after_a_future_dated_one() {
        // A peer whose clock runs an hour fast must not pin its own row: its
        // future-dated fix ranks at the instant it ARRIVED, so the peer's very
        // next honest fix outranks it — not one an hour from now.
        let storage = CircleStorage::in_memory().unwrap();

        let mut ahead = create_test_last_known(1, "alice", 1_003_600);
        ahead.updated_at = 1_000_000; // received an hour before it claims
        ahead.latitude = 1.0;
        storage.upsert_last_known_location(&ahead).unwrap();

        let stored = storage.snapshot_last_known_for_circle(&[1; 32], 0).unwrap();
        assert_eq!(
            stored[0].timestamp, 1_003_600,
            "the sender's own reading is stored verbatim, never clamped"
        );

        let mut honest = create_test_last_known(1, "alice", 1_000_010);
        honest.latitude = 2.0;
        storage.upsert_last_known_location(&honest).unwrap();

        let snapshot = storage.snapshot_last_known_for_circle(&[1; 32], 0).unwrap();
        assert_eq!(snapshot.len(), 1);
        assert!(
            (snapshot[0].latitude - 2.0).abs() < f64::EPSILON,
            "a later-received honest fix must outrank a future-dated one"
        );
    }

    #[test]
    fn last_known_upsert_ignores_a_replayed_old_fix_received_later() {
        // The convergence replay hands back genuinely old peer fixes long after
        // they were captured. Ranking on arrival alone would let one overwrite
        // a fresher row, which is why the sender's reading still decides
        // whenever it is in the past.
        let storage = CircleStorage::in_memory().unwrap();
        let live = create_test_last_known(1, "alice", 2_000_000);
        storage.upsert_last_known_location(&live).unwrap();

        let mut replayed = create_test_last_known(1, "alice", 1_000_000);
        replayed.updated_at = 3_000_000; // arrived long after the live fix
        replayed.latitude = 9.0;
        storage.upsert_last_known_location(&replayed).unwrap();

        let snapshot = storage.snapshot_last_known_for_circle(&[1; 32], 0).unwrap();
        assert_eq!(snapshot.len(), 1);
        assert_eq!(snapshot[0].timestamp, 2_000_000);
        assert!((snapshot[0].latitude - 40.7128).abs() < f64::EPSILON);
    }

    #[test]
    fn last_known_upsert_survives_a_receiver_clock_stepping_backwards() {
        // The RECEIVER's clock can step back (NTP correction, user change). A
        // ceiling taken from the arriving row alone would then bound every
        // fresh fix below the stored rank and discard the peer's whole stream
        // until the clock recovered — and the engine delivers each message at
        // most once, so those fixes are lost, not deferred.
        let storage = CircleStorage::in_memory().unwrap();
        let stored = create_test_last_known(1, "alice", 1_000_000);
        storage.upsert_last_known_location(&stored).unwrap();

        let mut after_step = create_test_last_known(1, "alice", 1_000_010);
        after_step.updated_at = 999_400; // local clock moved back 600 s
        after_step.latitude = 8.0;
        storage.upsert_last_known_location(&after_step).unwrap();

        let snapshot = storage.snapshot_last_known_for_circle(&[1; 32], 0).unwrap();
        assert_eq!(snapshot.len(), 1);
        assert!(
            (snapshot[0].latitude - 8.0).abs() < f64::EPSILON,
            "a fresh peer fix must survive the receiver's own clock going back"
        );
    }

    #[test]
    fn last_known_snapshot_filters_purged_rows() {
        let storage = CircleStorage::in_memory().unwrap();
        let mut loc = create_test_last_known(1, "alice", 1_000_000);
        loc.purge_after = 1_500_000;
        storage.upsert_last_known_location(&loc).unwrap();

        // now = 1_400_000: still retained
        let snap_live = storage
            .snapshot_last_known_for_circle(&[1; 32], 1_400_000)
            .unwrap();
        assert_eq!(snap_live.len(), 1);

        // now = 1_600_000: past purge_after, filtered out
        let snap_dead = storage
            .snapshot_last_known_for_circle(&[1; 32], 1_600_000)
            .unwrap();
        assert_eq!(snap_dead.len(), 0);
    }

    #[test]
    fn last_known_snapshot_scopes_by_group_id() {
        let storage = CircleStorage::in_memory().unwrap();
        let loc_a = create_test_last_known(1, "alice", 1_000_000);
        let loc_b = create_test_last_known(2, "bob", 1_000_000);
        storage.upsert_last_known_location(&loc_a).unwrap();
        storage.upsert_last_known_location(&loc_b).unwrap();

        let snap_a = storage.snapshot_last_known_for_circle(&[1; 32], 0).unwrap();
        assert_eq!(snap_a.len(), 1);
        assert_eq!(snap_a[0].sender_pubkey, "alice");

        let snap_b = storage.snapshot_last_known_for_circle(&[2; 32], 0).unwrap();
        assert_eq!(snap_b.len(), 1);
        assert_eq!(snap_b[0].sender_pubkey, "bob");
    }

    #[test]
    fn last_known_snapshot_orders_by_timestamp_desc() {
        let storage = CircleStorage::in_memory().unwrap();
        storage
            .upsert_last_known_location(&create_test_last_known(1, "alice", 1_000_000))
            .unwrap();
        storage
            .upsert_last_known_location(&create_test_last_known(1, "bob", 3_000_000))
            .unwrap();
        storage
            .upsert_last_known_location(&create_test_last_known(1, "carol", 2_000_000))
            .unwrap();

        let snap = storage.snapshot_last_known_for_circle(&[1; 32], 0).unwrap();
        assert_eq!(snap.len(), 3);
        assert_eq!(snap[0].sender_pubkey, "bob");
        assert_eq!(snap[1].sender_pubkey, "carol");
        assert_eq!(snap[2].sender_pubkey, "alice");
    }

    #[test]
    fn remove_last_known_member_deletes_only_that_sender() {
        let storage = CircleStorage::in_memory().unwrap();
        storage
            .upsert_last_known_location(&create_test_last_known(1, "alice", 1_000_000))
            .unwrap();
        storage
            .upsert_last_known_location(&create_test_last_known(1, "bob", 1_000_000))
            .unwrap();

        storage.remove_last_known_member(&[1; 32], "alice").unwrap();

        let snap = storage.snapshot_last_known_for_circle(&[1; 32], 0).unwrap();
        assert_eq!(snap.len(), 1);
        assert_eq!(snap[0].sender_pubkey, "bob");
    }

    #[test]
    fn remove_last_known_circle_deletes_all_senders_in_group() {
        let storage = CircleStorage::in_memory().unwrap();
        storage
            .upsert_last_known_location(&create_test_last_known(1, "alice", 1_000_000))
            .unwrap();
        storage
            .upsert_last_known_location(&create_test_last_known(1, "bob", 1_000_000))
            .unwrap();
        storage
            .upsert_last_known_location(&create_test_last_known(2, "carol", 1_000_000))
            .unwrap();

        storage.remove_last_known_circle(&[1; 32]).unwrap();

        assert_eq!(
            storage
                .snapshot_last_known_for_circle(&[1; 32], 0)
                .unwrap()
                .len(),
            0
        );
        assert_eq!(
            storage
                .snapshot_last_known_for_circle(&[2; 32], 0)
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn wipe_all_last_known_locations_empties_table() {
        let storage = CircleStorage::in_memory().unwrap();
        storage
            .upsert_last_known_location(&create_test_last_known(1, "alice", 1_000_000))
            .unwrap();
        storage
            .upsert_last_known_location(&create_test_last_known(2, "bob", 1_000_000))
            .unwrap();

        storage.wipe_all_last_known_locations().unwrap();

        assert_eq!(
            storage
                .snapshot_last_known_for_circle(&[1; 32], 0)
                .unwrap()
                .len(),
            0
        );
        assert_eq!(
            storage
                .snapshot_last_known_for_circle(&[2; 32], 0)
                .unwrap()
                .len(),
            0
        );
    }

    #[test]
    fn prune_expired_last_known_returns_count_and_removes_rows() {
        let storage = CircleStorage::in_memory().unwrap();
        let mut expired = create_test_last_known(1, "alice", 1_000_000);
        expired.purge_after = 1_500_000;
        let mut live = create_test_last_known(1, "bob", 1_000_000);
        live.purge_after = 2_500_000;

        storage.upsert_last_known_location(&expired).unwrap();
        storage.upsert_last_known_location(&live).unwrap();

        let removed = storage.prune_expired_last_known(2_000_000).unwrap();
        assert_eq!(removed, 1);

        // Snapshot with now=0 (no filtering) still shows only the live row.
        let snap = storage.snapshot_last_known_for_circle(&[1; 32], 0).unwrap();
        assert_eq!(snap.len(), 1);
        assert_eq!(snap[0].sender_pubkey, "bob");
    }

    #[test]
    fn delete_circle_cascades_to_last_known_locations() {
        let storage = CircleStorage::in_memory().unwrap();
        let circle = create_test_circle(1);
        storage.save_circle(&circle).unwrap();
        storage
            .upsert_last_known_location(&create_test_last_known(1, "alice", 1_000_000))
            .unwrap();

        storage.delete_circle(&circle.mls_group_id).unwrap();

        let snap = storage.snapshot_last_known_for_circle(&[1; 32], 0).unwrap();
        assert_eq!(snap.len(), 0);
    }

    #[test]
    fn delete_circle_cascades_to_what_became_of_its_changes() {
        use crate::nostr::mls::{ChangeNote, CommitNotes};

        let storage = CircleStorage::in_memory().unwrap();
        let circle = create_test_circle(1);
        let kept = create_test_circle(2);
        for row in [&circle, &kept] {
            storage.save_circle(row).unwrap();
            assert!(storage.set_removes_nobody(&row.mls_group_id, true));
            assert!(storage.note(&row.mls_group_id, ChangeNote::ChangeUndone));
            storage
                .note_repair_asked(&row.mls_group_id, &[9; 32])
                .unwrap();
            assert!(storage.keep_removal_targets(
                &row.mls_group_id,
                &[crate::nostr::mls::types::MemberId::new(vec![7; 32])],
                1,
                0,
            ));
            storage.plant_old_welcome_route(&row.mls_group_id);
        }

        storage.delete_circle(&circle.mls_group_id).unwrap();

        assert!(
            !storage.removes_nobody(&circle.mls_group_id)
                && storage.peek(&circle.mls_group_id).is_empty(),
            "a deleted circle left its commit notes behind",
        );
        assert!(
            storage.removal_targets(&circle.mls_group_id) == Some(Vec::new())
                && storage
                    .removal_targets(&kept.mls_group_id)
                    .is_some_and(|targets| targets.len() == 1),
            "a deleted circle left behind who its set-aside removals named, or took another's",
        );
        assert_eq!(
            (
                storage.old_welcome_routes(&circle.mls_group_id),
                storage.old_welcome_routes(&kept.mls_group_id),
            ),
            (0, 1),
            "a deleted circle left an earlier version's Welcome route behind, or took another's",
        );
        assert!(
            storage.asked_repairs().unwrap() == [(kept.mls_group_id.clone(), vec![9; 32])],
            "a deleted circle left its asked repair behind, or took another's",
        );
        assert!(
            storage.removes_nobody(&kept.mls_group_id)
                && storage.peek(&kept.mls_group_id) == [ChangeNote::ChangeUndone],
            "deleting one circle took another's notes",
        );
    }

    /// Opening a store an earlier version wrote drops the waits it kept.
    #[test]
    fn the_waits_an_earlier_version_kept_are_dropped_at_open() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("circles.db");
        let open = || CircleStorage::new(&path, Some(&test_hex_key())).unwrap();
        let kept = |storage: &CircleStorage| {
            storage
                .conn()
                .lock()
                .unwrap()
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE name = 'restage_waits'",
                    [],
                    |row| row.get::<_, u32>(0),
                )
                .unwrap()
        };
        let storage = open();
        storage
            .conn()
            .lock()
            .unwrap()
            .execute_batch(
                "CREATE TABLE restage_waits (
                     mls_group_id BLOB PRIMARY KEY,
                     rollbacks INTEGER NOT NULL,
                     not_before_ms INTEGER NOT NULL
                 ) WITHOUT ROWID;
                 INSERT INTO restage_waits VALUES (x'01', 1, 60000);",
            )
            .unwrap();
        assert_eq!(kept(&storage), 1, "premise");
        drop(storage);

        assert_eq!(kept(&open()), 0);
    }

    /// A leave's markers end with its circle, and with an intent refused for
    /// good, and never another circle's: a stale one would answer a later
    /// leave of a re-joined circle as proposed.
    #[test]
    fn the_leave_markers_end_with_the_circle_and_the_refused_intent() {
        let storage = CircleStorage::in_memory().unwrap();
        let (gone, refused, kept) = (
            create_test_circle(1),
            create_test_circle(2),
            create_test_circle(3),
        );
        // As an earlier version wrote it.
        let recorded_key = |row: &Circle| {
            format!(
                "leave_recorded_v1:{}",
                hex::encode(row.mls_group_id.as_slice())
            )
        };
        let recorded = |row: &Circle| -> i64 {
            storage
                .conn()
                .lock()
                .unwrap()
                .query_row(
                    "SELECT COUNT(*) FROM user_settings WHERE key = ?1",
                    params![recorded_key(row)],
                    |found| found.get(0),
                )
                .unwrap()
        };
        for row in [&gone, &refused, &kept] {
            storage.save_circle(row).unwrap();
            storage
                .mark_leave_intent(&row.mls_group_id, 100, None)
                .unwrap();
            storage
                .conn()
                .lock()
                .unwrap()
                .execute(
                    "INSERT INTO user_settings (key, value) VALUES (?1, '7')",
                    params![recorded_key(row)],
                )
                .unwrap();
            assert_eq!(recorded(row), 1, "premise: an earlier version's mark");
        }

        storage.delete_circle(&gone.mls_group_id).unwrap();
        storage.clear_leave_intent(&refused.mls_group_id).unwrap();

        for row in [&gone, &refused] {
            assert!(
                storage
                    .leave_intent_at(&row.mls_group_id)
                    .unwrap()
                    .is_none()
                    && recorded(row) == 0,
                "a leave's marker outlived its circle or its refused intent",
            );
        }
        assert!(
            storage.leave_intent_at(&kept.mls_group_id).unwrap() == Some(100)
                && recorded(&kept) == 1,
            "ending one circle's leave took another's markers",
        );
    }

    /// A press of Leave reads as a leave until the leave is marked in its
    /// place, the first mark's instant standing, or the press is refused; and
    /// goes with its circle. One is recorded only for a circle with a row.
    #[test]
    fn a_leave_press_stands_until_its_leave_is_marked_or_refused() {
        let storage = CircleStorage::in_memory().unwrap();
        let circle = create_test_circle(1);
        let group = &circle.mls_group_id;
        let stands = || {
            let at = storage.leave_intent_at(group).unwrap();
            let marked = storage.leave_is_marked(group).unwrap();
            let pressed = storage.leave_pressed_after(group, None).unwrap();
            (at, marked, pressed)
        };
        assert!(!storage.record_leave_press(group, 100).unwrap());
        assert_eq!(stands(), (None, false, false), "no circle");

        storage.save_circle(&circle).unwrap();
        for ends in [
            CircleStorage::drop_leave_press,
            CircleStorage::clear_leave_intent,
            |storage: &CircleStorage, group: &GroupId| storage.delete_circle(group).map(|_| ()),
        ] {
            storage.save_circle(&circle).unwrap();
            assert!(storage.record_leave_press(group, 100).unwrap());
            assert_eq!(stands(), (Some(100), false, true));
            ends(&storage, group).unwrap();
            assert_eq!(stands(), (None, false, false));
        }

        storage.save_circle(&circle).unwrap();
        storage.take_leave_press(group).unwrap();
        assert_eq!(stands(), (None, false, false), "nothing was pressed");
        assert!(storage.record_leave_press(group, 100).unwrap());
        storage.take_leave_press(group).unwrap();
        assert_eq!(stands(), (Some(100), true, false));
        assert!(storage.record_leave_press(group, 200).unwrap());
        assert_eq!(stands(), (Some(100), true, true));
        storage.mark_leave_intent(group, 300, None).unwrap();
        assert_eq!(stands(), (Some(100), true, false));
        assert!(storage.record_leave_press(group, 400).unwrap());
        storage.drop_leave_press(group).unwrap();
        assert_eq!(stands(), (Some(100), true, false), "still marked");
    }

    /// A press of Leave is the later choice than each accept that stood when
    /// it was made and than no other: one made since, the same invitation's
    /// again included, comes after it.
    #[test]
    fn a_leave_press_comes_after_the_accepts_that_stood_and_before_the_rest() {
        let storage = CircleStorage::in_memory().unwrap();
        let circle = create_test_circle(1);
        let group = &circle.mls_group_id;
        storage.save_circle(&circle).unwrap();
        let [first, again, since] = [1_u8, 2, 3].map(|id| EventId::from_byte_array([id; 32]));
        let after = |accept: &EventId| {
            storage
                .leave_pressed_after(group, Some(accept.as_bytes()))
                .unwrap()
        };
        storage.record_accept_intent(&first, &[9; 32]).unwrap();
        storage.record_accept_intent(&again, &[9; 32]).unwrap();
        assert!(storage.record_leave_press(group, 100).unwrap());
        assert!(after(&first) && after(&again) && !after(&since));

        storage.record_accept_intent(&since, &[9; 32]).unwrap();
        storage.record_accept_intent(&again, &[9; 32]).unwrap();
        assert!(after(&first) && !after(&again) && !after(&since));
        assert!(storage.record_leave_press(group, 200).unwrap());
        assert!(after(&first) && after(&again) && after(&since));
    }

    /// A leave is marked with its successor or not at all: a mark alone would
    /// have a later process choose another member to hand the circle to.
    #[test]
    fn a_leave_whose_successor_cannot_be_kept_is_not_marked() {
        let storage = CircleStorage::in_memory().unwrap();
        let circle = create_test_circle(1);
        storage.save_circle(&circle).unwrap();
        storage
            .conn()
            .lock()
            .unwrap()
            .execute_batch(
                "CREATE TRIGGER refuse_successor BEFORE INSERT ON user_settings \
                 WHEN NEW.key LIKE 'leave_handover_v1:%' \
                 BEGIN SELECT RAISE(ABORT, 'refused'); END;",
            )
            .unwrap();

        let marked = storage.mark_leave_intent(&circle.mls_group_id, 100, Some("aa"));

        assert!(marked.is_err(), "premise: the successor was refused");
        assert!(!storage.has_leave_intent(&circle.mls_group_id).unwrap());
    }

    /// Leaving a circle destroys what Haven kept of its input: the events
    /// are that circle's traffic (Security Rule 5).
    #[test]
    fn delete_circle_cascades_to_the_input_kept_for_it() {
        let storage = CircleStorage::in_memory().unwrap();
        let circle = create_test_circle(1);
        let other = create_test_circle(2);
        for (row, id) in [(&circle, 7), (&other, 9)] {
            storage.save_circle(row).unwrap();
            storage.plant_kept_input(&row.mls_group_id, &[id; 32], true, "event");
        }

        storage.delete_circle(&circle.mls_group_id).unwrap();

        assert!(
            !storage.stands_kept_input(&circle.mls_group_id).unwrap(),
            "a deleted circle left the input kept for it behind",
        );
        assert!(
            storage.stands_kept_input(&other.mls_group_id).unwrap(),
            "deleting one circle destroyed what was kept for another",
        );
    }

    #[test]
    fn delete_circle_cascades_to_processed_gift_wraps_and_sync_cursor() {
        let storage = CircleStorage::in_memory().unwrap();
        let circle = create_test_circle(1);
        storage.save_circle(&circle).unwrap();

        // Per-group dedup row bound to this circle's mls_group_id.
        let ours = nostr::prelude::EventId::from_byte_array([0x11; 32]);
        storage
            .record_gift_wrap_dedup_for_test(&ours, circle.mls_group_id.as_slice(), 1_000_000)
            .unwrap();

        // Per-group sync cursor (STREAM_GROUP_445:{hex(nostr_group_id)}).
        let cursor_key = format!(
            "{}:{}",
            crate::relay::cursor::STREAM_GROUP_445,
            hex::encode(circle.nostr_group_id)
        );
        storage
            .update_sync_cursor_max(&cursor_key, 1_700_000_000_000)
            .unwrap();
        // ...and the catch-up sweep state keyed off the same stream.
        storage
            .lower_backfill_floor(&cursor_key, 1_699_000_000)
            .unwrap();
        storage.bump_cutoff_holds(&cursor_key).unwrap();

        storage.delete_circle(&circle.mls_group_id).unwrap();

        assert!(
            storage.is_gift_wrap_processed(&ours).unwrap().is_none(),
            "per-group dedup row must be purged by delete_circle"
        );
        assert!(
            storage.read_sync_cursor(&cursor_key).unwrap().is_none(),
            "per-group sync cursor must be purged by delete_circle"
        );
        assert!(
            storage.read_backfill_floor(&cursor_key).unwrap().is_none(),
            "and so must the backfill floor: a circle rejoined under the same \
             nostr_group_id would otherwise resume a descent inside a window \
             that no longer exists"
        );
        assert_eq!(
            storage.read_cutoff_holds(&cursor_key).unwrap(),
            0,
            "and the run of held sweeps, which counts sweeps of a circle that \
             is gone"
        );
    }

    #[test]
    fn delete_circle_preserves_failure_sentinel_and_unrelated_group() {
        // FIX-2 boundary: the empty-blob failure sentinel is NOT keyed to any
        // circle, so an unrelated delete_circle must NOT purge it (it ages out
        // only via prune_processed_gift_wraps). An unrelated group's real
        // dedup row must also survive.
        let storage = CircleStorage::in_memory().unwrap();
        let circle = create_test_circle(1);
        storage.save_circle(&circle).unwrap();

        let failed = nostr::prelude::EventId::from_byte_array([0x33; 32]);
        storage
            .record_gift_wrap_failure(&failed, 1_000_000)
            .unwrap();

        let theirs = nostr::prelude::EventId::from_byte_array([0x22; 32]);
        storage
            .record_gift_wrap_dedup_for_test(&theirs, &[0x99u8; 32], 1_000_000)
            .unwrap();

        storage.delete_circle(&circle.mls_group_id).unwrap();

        assert!(
            storage.is_gift_wrap_processed(&failed).unwrap().is_some(),
            "empty-blob failure sentinel must survive an unrelated delete_circle"
        );
        assert!(
            storage.is_gift_wrap_processed(&theirs).unwrap().is_some(),
            "an unrelated group's dedup row must survive delete_circle"
        );
    }

    #[test]
    fn last_known_persists_across_instances_with_sqlcipher() {
        use tempfile::TempDir;
        let tmp = TempDir::new().unwrap();
        let db_path = tmp.path().join("circles.db");
        let key = test_hex_key();

        {
            let storage = CircleStorage::new(&db_path, Some(&key)).unwrap();
            storage
                .upsert_last_known_location(&create_test_last_known(1, "alice", 1_000_000))
                .unwrap();
        }
        {
            let storage = CircleStorage::new(&db_path, Some(&key)).unwrap();
            let snap = storage.snapshot_last_known_for_circle(&[1; 32], 0).unwrap();
            assert_eq!(snap.len(), 1);
            assert_eq!(snap[0].sender_pubkey, "alice");
        }
    }
    // ==================== Gift Wrap Idempotency Tests ====================

    #[test]
    fn is_gift_wrap_processed_returns_none_for_unknown_id() {
        let storage = CircleStorage::in_memory().unwrap();
        let wrapper_id = EventId::from_byte_array([0; 32]);

        let result = storage.is_gift_wrap_processed(&wrapper_id).unwrap();

        assert!(
            result.is_none(),
            "Unknown wrapper event ID should return None"
        );
    }

    #[test]
    fn record_processed_invitation_and_is_gift_wrap_processed_roundtrip() {
        let storage = CircleStorage::in_memory().unwrap();

        // Use a distinct byte pattern so the test doesn't collide with all-zero IDs.
        let wrapper_bytes = [0xCA; 32];
        let wrapper_id = nostr::prelude::EventId::from_byte_array(wrapper_bytes);

        let circle = create_test_circle(1);
        let membership = create_test_membership(1);
        let processed_at = 1_700_000_000_i64;

        // Nothing stored yet.
        assert!(
            storage
                .is_gift_wrap_processed(&wrapper_id)
                .unwrap()
                .is_none(),
            "should be None before recording"
        );

        storage
            .record_processed_invitation(&wrapper_id, &circle, &membership, processed_at)
            .unwrap();

        // After recording, the call must return the associated mls_group_id.
        let stored_group_id = storage
            .is_gift_wrap_processed(&wrapper_id)
            .unwrap()
            .expect("should return Some after recording");

        assert_eq!(
            stored_group_id,
            circle.mls_group_id.as_slice(),
            "stored mls_group_id must match the circle's group ID"
        );
    }

    #[test]
    fn record_processed_invitation_also_persists_circle_and_membership() {
        let storage = CircleStorage::in_memory().unwrap();
        let wrapper_id = nostr::prelude::EventId::from_byte_array([0xBB; 32]);
        let circle = create_test_circle(2);
        let membership = create_test_membership(2);
        let now = 1_700_000_001_i64;

        storage
            .record_processed_invitation(&wrapper_id, &circle, &membership, now)
            .unwrap();

        // Circle row must be present.
        let got_circle = storage
            .get_circle(&circle.mls_group_id)
            .unwrap()
            .expect("circle row must exist after record_processed_invitation");
        assert_eq!(got_circle.display_name, circle.display_name);

        // Membership row must be present and Pending.
        let got_membership = storage
            .get_membership(&circle.mls_group_id)
            .unwrap()
            .expect("membership row must exist after record_processed_invitation");
        assert_eq!(got_membership.status, MembershipStatus::Pending);
    }

    #[test]
    fn record_processed_invitation_duplicate_wrapper_id_is_rejected() {
        let storage = CircleStorage::in_memory().unwrap();
        let wrapper_id = nostr::prelude::EventId::from_byte_array([0xDD; 32]);

        // First call with circle-1 succeeds.
        let circle1 = create_test_circle(1);
        let membership1 = create_test_membership(1);
        storage
            .record_processed_invitation(&wrapper_id, &circle1, &membership1, 1_000_000)
            .unwrap();

        // Second call with the SAME wrapper_id (different circle byte) must fail on
        // the PRIMARY KEY constraint for processed_gift_wraps.
        let circle2 = create_test_circle(2);
        let membership2 = create_test_membership(2);
        let result =
            storage.record_processed_invitation(&wrapper_id, &circle2, &membership2, 2_000_000);

        assert!(
            result.is_err(),
            "Duplicate wrapper_event_id must be rejected (PRIMARY KEY violation)"
        );

        // The first call's rows must be intact after the failed second call.
        let stored_group_id = storage
            .is_gift_wrap_processed(&wrapper_id)
            .unwrap()
            .expect("first call's dedup row must survive the failed second call");
        assert_eq!(
            stored_group_id,
            circle1.mls_group_id.as_slice(),
            "dedup row must still point to circle1 after failed second call"
        );

        // circle1 still present, circle2 absent (transaction was rolled back).
        assert!(
            storage.get_circle(&circle1.mls_group_id).unwrap().is_some(),
            "circle1 row must survive the rolled-back second call"
        );
        assert!(
            storage.get_circle(&circle2.mls_group_id).unwrap().is_none(),
            "circle2 must not exist — second transaction was rolled back"
        );

        // membership1 still present.
        assert!(
            storage
                .get_membership(&circle1.mls_group_id)
                .unwrap()
                .is_some(),
            "membership1 must survive the rolled-back second call"
        );
    }

    #[test]
    fn record_gift_wrap_failure_stores_empty_group_id_sentinel() {
        let storage = CircleStorage::in_memory().unwrap();
        let wrapper_id = nostr::prelude::EventId::from_byte_array([0xEE; 32]);

        storage
            .record_gift_wrap_failure(&wrapper_id, 1_700_000_000)
            .unwrap();

        // After recording, is_gift_wrap_processed must return Some(empty_blob)
        // so the dedup guard fires, but the empty blob lets callers distinguish
        // a terminal-failure row from a real success row.
        let stored = storage
            .is_gift_wrap_processed(&wrapper_id)
            .unwrap()
            .expect("failure sentinel must be readable as processed");
        assert!(
            stored.is_empty(),
            "failure sentinel must store an empty blob for mls_group_id, got {} bytes",
            stored.len(),
        );

        // The associated circle + membership must NOT exist — the sentinel is
        // purely a dedup marker, not a circle record.
        // (We can't check by mls_group_id since we have no real one; instead
        // verify the caller-visible invariant: the dedup row exists.)
    }

    #[test]
    fn record_gift_wrap_failure_does_not_overwrite_success_row() {
        let storage = CircleStorage::in_memory().unwrap();
        let wrapper_id = nostr::prelude::EventId::from_byte_array([0xAB; 32]);
        let circle = create_test_circle(7);
        let membership = create_test_membership(7);

        // Record a successful invitation first.
        storage
            .record_processed_invitation(&wrapper_id, &circle, &membership, 1_000)
            .unwrap();

        // Now call record_gift_wrap_failure with the SAME wrapper_id — this
        // simulates a second, separate invitation path erroring on MDK for
        // the same wrapper (e.g., concurrent pollers). INSERT OR IGNORE must
        // preserve the success row.
        storage
            .record_gift_wrap_failure(&wrapper_id, 2_000)
            .unwrap();

        let stored = storage
            .is_gift_wrap_processed(&wrapper_id)
            .unwrap()
            .expect("dedup row must still exist");
        assert_eq!(
            stored,
            circle.mls_group_id.as_slice(),
            "success row's mls_group_id must survive a later failure sentinel attempt"
        );
    }

    #[test]
    fn record_gift_wrap_failure_is_idempotent() {
        let storage = CircleStorage::in_memory().unwrap();
        let wrapper_id = nostr::prelude::EventId::from_byte_array([0x77; 32]);

        // Two consecutive failure sentinels for the same wrapper must both
        // succeed (INSERT OR IGNORE) — e.g., poller may retry across sessions
        // if the app crashes between MDK failure and the sentinel insert.
        storage
            .record_gift_wrap_failure(&wrapper_id, 1_000)
            .unwrap();
        storage
            .record_gift_wrap_failure(&wrapper_id, 2_000)
            .unwrap();

        let stored = storage
            .is_gift_wrap_processed(&wrapper_id)
            .unwrap()
            .expect("sentinel row must exist");
        assert!(stored.is_empty());
    }

    #[test]
    fn retention_const_exceeds_inbox_lookback() {
        // FIX-1 invariant: a dedup row must outlive its wrapper's re-fetch
        // window, else a still-refetchable wrapper re-admits a consumed
        // `KeyPackage`. Retention must be STRICTLY greater than the WIDEST
        // inbox lookback any phase can ask for. Retention is derived from the
        // `Initial` constant, so the second assertion is what makes the first
        // one cover the `Resubscribe` phase too. All consts: compile time.
        const {
            assert!(
                CircleStorage::PROCESSED_GIFT_WRAP_RETENTION_SECS
                    > crate::relay::cursor::INBOX_GIFTWRAP_LOOKBACK_SECS,
                "dedup retention must exceed the inbox gift-wrap lookback"
            );
            assert!(
                crate::relay::cursor::INBOX_GIFTWRAP_LOOKBACK_SECS
                    >= crate::relay::cursor::INBOX_RESUBSCRIBE_LOOKBACK_SECS,
                "retention is derived from the Initial lookback, so Initial must \
                 stay the widest inbox phase"
            );
        }
    }

    #[test]
    fn prune_processed_gift_wraps_keeps_recent_drops_expired() {
        let storage = CircleStorage::in_memory().unwrap();

        let now = 1_700_000_000_i64;
        let retention = CircleStorage::PROCESSED_GIFT_WRAP_RETENTION_SECS;

        // Fresh row (1 day old) — must survive.
        let fresh_id = nostr::prelude::EventId::from_byte_array([0x01; 32]);
        storage
            .record_gift_wrap_failure(&fresh_id, now - 24 * 3600)
            .unwrap();

        // Expired row (retention + 1 day old) — must be pruned.
        let stale_id = nostr::prelude::EventId::from_byte_array([0x02; 32]);
        storage
            .record_gift_wrap_failure(&stale_id, now - retention - 24 * 3600)
            .unwrap();

        let removed = storage.prune_processed_gift_wraps(now).unwrap();
        assert_eq!(removed, 1, "exactly the expired row must be removed");

        assert!(
            storage.is_gift_wrap_processed(&fresh_id).unwrap().is_some(),
            "fresh dedup row must survive the prune"
        );
        assert!(
            storage.is_gift_wrap_processed(&stale_id).unwrap().is_none(),
            "expired dedup row must be pruned (re-admits the wrapper)"
        );
    }

    #[test]
    fn prune_processed_gift_wraps_enforces_row_cap() {
        let storage = CircleStorage::in_memory().unwrap();
        let now = 1_700_000_000_i64;

        // Seed cap + 5 rows, all within retention. Their processed_at is
        // monotonic so the "newest MAX" set is deterministic: the last
        // MAX_PROCESSED_GIFT_WRAPS ids inserted are the ones that must survive.
        let over = 5_i64;
        let total = CircleStorage::MAX_PROCESSED_GIFT_WRAPS + over;
        for i in 0..total {
            // 32-byte big-endian counter → distinct wrapper ids.
            let mut bytes = [0u8; 32];
            bytes[24..].copy_from_slice(&i.to_be_bytes());
            let id = nostr::prelude::EventId::from_byte_array(bytes);
            // processed_at increases with i so higher i = newer.
            storage
                .record_gift_wrap_failure(&id, now - total + i)
                .unwrap();
        }

        let removed = storage.prune_processed_gift_wraps(now).unwrap();
        assert_eq!(
            removed,
            u64::try_from(over).unwrap(),
            "row-cap must evict exactly the overflow (oldest) rows"
        );

        // The oldest row (i = 0) must be gone; the newest (i = total-1) kept.
        let mut oldest = [0u8; 32];
        oldest[24..].copy_from_slice(&0_i64.to_be_bytes());
        let mut newest = [0u8; 32];
        newest[24..].copy_from_slice(&(total - 1).to_be_bytes());
        assert!(
            storage
                .is_gift_wrap_processed(&nostr::prelude::EventId::from_byte_array(oldest))
                .unwrap()
                .is_none(),
            "oldest over-cap row must be evicted"
        );
        assert!(
            storage
                .is_gift_wrap_processed(&nostr::prelude::EventId::from_byte_array(newest))
                .unwrap()
                .is_some(),
            "newest row must be retained under the cap"
        );
    }

    #[test]
    fn prune_processed_gift_wraps_is_noop_under_cap_and_in_window() {
        let storage = CircleStorage::in_memory().unwrap();
        let now = 1_700_000_000_i64;

        let id = nostr::prelude::EventId::from_byte_array([0x33; 32]);
        storage.record_gift_wrap_failure(&id, now - 60).unwrap();

        let removed = storage.prune_processed_gift_wraps(now).unwrap();
        assert_eq!(removed, 0, "nothing to prune under cap and in window");
        assert!(storage.is_gift_wrap_processed(&id).unwrap().is_some());
    }

    #[test]
    fn wipe_all_processed_gift_wraps_empties_table() {
        let storage = CircleStorage::in_memory().unwrap();

        for i in 0..3u8 {
            let id = nostr::prelude::EventId::from_byte_array([0xA0 + i; 32]);
            storage
                .record_gift_wrap_failure(&id, 1_700_000_000)
                .unwrap();
        }

        storage.wipe_all_processed_gift_wraps().unwrap();

        for i in 0..3u8 {
            let id = nostr::prelude::EventId::from_byte_array([0xA0 + i; 32]);
            assert!(
                storage.is_gift_wrap_processed(&id).unwrap().is_none(),
                "wipe must remove every dedup row"
            );
        }
    }

    // ==================== Avatar Migration Tests ====================

    #[test]
    fn avatar_path_migration_deletes_file_and_nulls_column() {
        let storage = CircleStorage::in_memory().unwrap();

        // Save a contact (new writes never set avatar_path), then inject a
        // legacy avatar_path pointing at a real temp file.
        let contact = create_test_contact(1);
        storage.save_contact(&contact).unwrap();

        let tmp = tempfile::NamedTempFile::new().unwrap();
        let legacy_path = tmp.path().to_string_lossy().to_string();
        // Write something so the file genuinely exists.
        std::fs::write(&legacy_path, b"legacy avatar bytes").unwrap();
        assert!(std::path::Path::new(&legacy_path).exists());

        storage
            .inject_legacy_avatar_path_for_test(&contact.pubkey, &legacy_path)
            .unwrap();
        assert_eq!(
            storage
                .read_legacy_avatar_path_for_test(&contact.pubkey)
                .unwrap(),
            Some(legacy_path.clone())
        );

        // Re-run schema init → migration runs.
        storage.reinitialize_for_test().unwrap();

        // The legacy file must be best-effort deleted and the column nulled.
        assert!(
            !std::path::Path::new(&legacy_path).exists(),
            "legacy avatar file must be deleted"
        );
        assert_eq!(
            storage
                .read_legacy_avatar_path_for_test(&contact.pubkey)
                .unwrap(),
            None,
            "avatar_path column must be nulled"
        );
    }

    #[test]
    fn avatar_path_migration_is_idempotent_and_tolerates_missing_file() {
        let storage = CircleStorage::in_memory().unwrap();
        let contact = create_test_contact(2);
        storage.save_contact(&contact).unwrap();

        // Point at a path that does NOT exist — migration must not fail.
        storage
            .inject_legacy_avatar_path_for_test(&contact.pubkey, "/no/such/avatar/file.jpg")
            .unwrap();

        storage.reinitialize_for_test().unwrap();
        assert_eq!(
            storage
                .read_legacy_avatar_path_for_test(&contact.pubkey)
                .unwrap(),
            None
        );

        // Running again is a no-op (sentinel set) and must not error.
        storage.reinitialize_for_test().unwrap();
    }

    // ==================== Delivery Health ====================

    #[test]
    fn circle_health_unwritten_reads_as_never_observed() {
        let storage = CircleStorage::in_memory().unwrap();

        // Anti-vacuity for every assertion below, and the distinction the
        // banner depends on: "never observed" is not "stopped".
        assert_eq!(
            storage.circle_health(&[1; 32]).unwrap(),
            CircleHealth::default()
        );
    }

    #[test]
    fn circle_health_round_trips_both_timestamps_independently() {
        let storage = CircleStorage::in_memory().unwrap();

        storage
            .note_publish_acked(&[1; 32], 1_700_000_000_000)
            .unwrap();
        assert_eq!(
            storage.circle_health(&[1; 32]).unwrap(),
            CircleHealth {
                last_publish_acked_at_ms: Some(1_700_000_000_000),
                last_peer_event_at_ms: None,
            },
            "recording a publish ack must not invent a peer event"
        );

        storage
            .note_peer_event(&[1; 32], 1_700_000_050_000)
            .unwrap();
        assert_eq!(
            storage.circle_health(&[1; 32]).unwrap(),
            CircleHealth {
                last_publish_acked_at_ms: Some(1_700_000_000_000),
                last_peer_event_at_ms: Some(1_700_000_050_000),
            },
            "recording a peer event must not clear the publish ack"
        );
    }

    #[test]
    fn the_rotation_columns_migration_keeps_the_delivery_history_it_widens() {
        // A database created before this unit shipped has the two-column
        // `circle_health`. The migration must ALTER it, not recreate it: those
        // rows are the only record of when each circle last worked, and dropping
        // them would turn an upgrade into a "sharing paused" banner that can
        // never fire.
        let storage = CircleStorage::in_memory().unwrap();
        storage
            .note_publish_acked(&[7; 32], 1_700_000_000_000)
            .unwrap();
        storage
            .note_peer_event(&[7; 32], 1_700_000_050_000)
            .unwrap();

        storage
            .downgrade_circle_health_to_pre_rotation_columns_for_test()
            .unwrap();
        // Control: the fixture really did produce the older shape, so the
        // assertions below are attributable to the migration.
        assert!(
            storage.circle_rotation_state(&[7; 32]).is_err(),
            "fixture: the pre-rotation shape must not answer a rotation read"
        );

        storage.reinitialize_for_test().unwrap();

        assert_eq!(
            storage.circle_health(&[7; 32]).unwrap(),
            CircleHealth {
                last_publish_acked_at_ms: Some(1_700_000_000_000),
                last_peer_event_at_ms: Some(1_700_000_050_000),
            },
            "the migration must preserve every delivery timestamp it widens"
        );
        assert_eq!(
            storage.circle_rotation_state(&[7; 32]).unwrap(),
            CircleRotationState::default(),
            "a pre-existing row reads as never rotated and never seen to change epoch"
        );

        // Idempotent: a second open must neither fail nor lose anything.
        storage.reinitialize_for_test().unwrap();
        storage
            .note_rotation_confirmed(&[7; 32], 1_700_000_100_000)
            .unwrap();
        storage
            .note_epoch_change_seen(&[7; 32], 1_700_000_090_000)
            .unwrap();
        assert_eq!(
            storage.circle_rotation_state(&[7; 32]).unwrap(),
            CircleRotationState {
                last_epoch_change_seen_at_ms: Some(1_700_000_090_000),
                last_rotation_at_ms: Some(1_700_000_100_000),
                last_inbound_event_at_ms: None,
            }
        );
    }

    #[test]
    fn rotation_timestamps_never_move_backwards() {
        // Both isolates write these, on independent clocks and out of order. A
        // timestamp that could move backwards would re-open a rotation window
        // that had already closed.
        let storage = CircleStorage::in_memory().unwrap();
        storage.note_rotation_confirmed(&[3; 32], 2_000).unwrap();
        storage.note_rotation_confirmed(&[3; 32], 1_000).unwrap();
        storage.note_epoch_change_seen(&[3; 32], 2_000).unwrap();
        storage.note_epoch_change_seen(&[3; 32], 1_000).unwrap();
        storage.note_inbound_group_event(&[3; 32], 2_000).unwrap();
        storage.note_inbound_group_event(&[3; 32], 1_000).unwrap();
        assert_eq!(
            storage.circle_rotation_state(&[3; 32]).unwrap(),
            CircleRotationState {
                last_epoch_change_seen_at_ms: Some(2_000),
                last_rotation_at_ms: Some(2_000),
                last_inbound_event_at_ms: Some(2_000),
            }
        );
    }

    #[test]
    fn circle_health_is_per_circle() {
        let storage = CircleStorage::in_memory().unwrap();

        storage
            .note_peer_event(&[1; 32], 1_700_000_000_000)
            .unwrap();

        assert_eq!(
            storage.circle_health(&[2; 32]).unwrap(),
            CircleHealth::default(),
            "one healthy circle must not mask another circle's outage"
        );
    }

    #[test]
    fn circle_health_advance_is_monotonic() {
        let storage = CircleStorage::in_memory().unwrap();

        // The foreground isolate and the Android foreground service both write
        // these, with independent clocks and no ordering between them. A late
        // write that moved a timestamp backwards would manufacture an outage.
        storage
            .note_publish_acked(&[1; 32], 1_700_000_100_000)
            .unwrap();
        storage
            .note_publish_acked(&[1; 32], 1_700_000_000_000)
            .unwrap();
        storage
            .note_peer_event(&[1; 32], 1_700_000_100_000)
            .unwrap();
        storage
            .note_peer_event(&[1; 32], 1_700_000_000_000)
            .unwrap();

        assert_eq!(
            storage.circle_health(&[1; 32]).unwrap(),
            CircleHealth {
                last_publish_acked_at_ms: Some(1_700_000_100_000),
                last_peer_event_at_ms: Some(1_700_000_100_000),
            }
        );
    }

    #[test]
    fn delete_circle_removes_the_relay_floors_owed_to_it() {
        let storage = CircleStorage::in_memory().unwrap();
        let circle = create_test_circle(1);
        let other = create_test_circle(2);
        storage.save_circle(&circle).unwrap();
        storage.save_circle(&other).unwrap();
        for owner in [&circle, &other] {
            storage
                .owe_relay_floor(&owner.nostr_group_id, "wss://owed.example.com", 4)
                .unwrap();
        }

        storage.delete_circle(&circle.mls_group_id).unwrap();

        assert!(
            storage
                .relay_floor(&circle.nostr_group_id, "wss://owed.example.com")
                .unwrap()
                .is_none(),
            "a deleted circle left a relay owing it a floor"
        );
        assert!(
            storage
                .relay_floor(&other.nostr_group_id, "wss://owed.example.com")
                .unwrap()
                .is_some(),
            "deleting one circle dropped another's floor"
        );
    }

    #[test]
    fn delete_circle_removes_its_health_row() {
        let storage = CircleStorage::in_memory().unwrap();
        let circle = create_test_circle(1);
        storage.save_circle(&circle).unwrap();
        storage
            .note_publish_acked(&circle.nostr_group_id, 1_700_000_000_000)
            .unwrap();
        storage
            .note_peer_event(&circle.nostr_group_id, 1_700_000_000_000)
            .unwrap();

        storage.delete_circle(&circle.mls_group_id).unwrap();

        assert_eq!(
            storage.circle_health(&circle.nostr_group_id).unwrap(),
            CircleHealth::default(),
            "leaving a circle must leave no record of when it last worked"
        );
    }

    // ==================== Sync Cursors ====================

    #[test]
    fn sync_cursor_unseeded_reads_none() {
        let storage = CircleStorage::in_memory().unwrap();
        assert_eq!(storage.read_sync_cursor("group_445").unwrap(), None);
    }

    #[test]
    fn sync_cursor_seed_if_unset_sets_then_is_idempotent() {
        let storage = CircleStorage::in_memory().unwrap();

        storage
            .seed_sync_cursor_if_unset("group_445", 1_000)
            .unwrap();
        assert_eq!(storage.read_sync_cursor("group_445").unwrap(), Some(1_000));

        // A second seed must NOT overwrite — neither a smaller nor a larger ms.
        storage.seed_sync_cursor_if_unset("group_445", 50).unwrap();
        storage
            .seed_sync_cursor_if_unset("group_445", 9_999)
            .unwrap();
        assert_eq!(storage.read_sync_cursor("group_445").unwrap(), Some(1_000));
    }

    #[test]
    fn sync_cursor_advance_is_monotonic_max() {
        let storage = CircleStorage::in_memory().unwrap();

        // Advancing from unseeded inserts the row.
        storage.update_sync_cursor_max("group_445", 100).unwrap();
        assert_eq!(storage.read_sync_cursor("group_445").unwrap(), Some(100));

        // Forward advance moves it.
        storage.update_sync_cursor_max("group_445", 250).unwrap();
        assert_eq!(storage.read_sync_cursor("group_445").unwrap(), Some(250));

        // A smaller value is a no-op (never moves backward).
        storage.update_sync_cursor_max("group_445", 200).unwrap();
        assert_eq!(storage.read_sync_cursor("group_445").unwrap(), Some(250));

        // An equal value is also a no-op (strictly-greater guard).
        storage.update_sync_cursor_max("group_445", 250).unwrap();
        assert_eq!(storage.read_sync_cursor("group_445").unwrap(), Some(250));
    }

    #[test]
    fn sync_cursor_clamp_lowers_only_a_cursor_above_the_bound() {
        let storage = CircleStorage::in_memory().unwrap();
        storage.update_sync_cursor_max("inbox_1059", 5_000).unwrap();

        // Above the bound ⇒ lowered, and reported as changed.
        assert!(storage
            .clamp_sync_cursor_down_to("inbox_1059", 1_000)
            .unwrap());
        assert_eq!(storage.read_sync_cursor("inbox_1059").unwrap(), Some(1_000));

        // At or below the bound ⇒ untouched. The clamp is a repair for a cursor
        // parked in the future, NOT a general setter: it must never drag a
        // healthy cursor down to `now` and re-open a window already closed.
        assert!(!storage
            .clamp_sync_cursor_down_to("inbox_1059", 4_000)
            .unwrap());
        assert_eq!(storage.read_sync_cursor("inbox_1059").unwrap(), Some(1_000));
        assert!(!storage
            .clamp_sync_cursor_down_to("inbox_1059", 1_000)
            .unwrap());
        assert_eq!(storage.read_sync_cursor("inbox_1059").unwrap(), Some(1_000));
    }

    #[test]
    fn sync_cursor_clamp_never_seeds_an_unseeded_stream() {
        // An UPDATE, not an upsert: repairing a stream that has no row must not
        // conjure one, or a clamp would install a floor no observation window
        // ever earned.
        let storage = CircleStorage::in_memory().unwrap();
        assert!(!storage
            .clamp_sync_cursor_down_to("inbox_1059", 1_000)
            .unwrap());
        assert_eq!(storage.read_sync_cursor("inbox_1059").unwrap(), None);
    }

    #[test]
    fn sync_cursor_clamp_is_the_only_thing_that_can_undo_a_future_cursor() {
        // The migration property. `update_sync_cursor_max` only ever RAISES, so
        // once a pre-fix build took a gift wrap's future-dated `created_at` the
        // cursor could never come back down on its own — and a cursor above the
        // wall clock pins every derived REQ floor at `now` (`since_for_stream`
        // caps there), which on the inbox stream hides even a wrap published
        // this second, because NIP-59 backdates every one of them.
        let storage = CircleStorage::in_memory().unwrap();
        let now_ms = 1_700_000_000_000_i64;
        let poisoned = now_ms + 30 * 86_400 * 1000; // dated a month ahead
        storage
            .update_sync_cursor_max("inbox_1059", poisoned)
            .unwrap();

        // Every forward-only operation leaves the poison in place.
        storage
            .update_sync_cursor_max("inbox_1059", now_ms)
            .unwrap();
        storage
            .seed_sync_cursor_if_unset("inbox_1059", now_ms)
            .unwrap();
        assert_eq!(
            storage.read_sync_cursor("inbox_1059").unwrap(),
            Some(poisoned),
            "precondition: nothing in the normal advance path can lower it"
        );

        assert!(storage
            .clamp_sync_cursor_down_to("inbox_1059", now_ms)
            .unwrap());
        assert_eq!(
            storage.read_sync_cursor("inbox_1059").unwrap(),
            Some(now_ms)
        );
    }

    #[test]
    fn sync_cursor_streams_are_independent() {
        let storage = CircleStorage::in_memory().unwrap();

        storage.update_sync_cursor_max("group_445", 100).unwrap();
        storage.update_sync_cursor_max("inbox_1059", 999).unwrap();

        assert_eq!(storage.read_sync_cursor("group_445").unwrap(), Some(100));
        assert_eq!(storage.read_sync_cursor("inbox_1059").unwrap(), Some(999));
    }

    #[test]
    fn sync_cursor_reset_clears_row() {
        let storage = CircleStorage::in_memory().unwrap();

        storage.update_sync_cursor_max("group_445", 100).unwrap();
        storage.reset_sync_cursor("group_445").unwrap();
        assert_eq!(storage.read_sync_cursor("group_445").unwrap(), None);

        // Resetting an absent cursor is a no-op, not an error.
        storage.reset_sync_cursor("group_445").unwrap();

        // After reset, seeding works again (re-seed cleanly).
        storage.seed_sync_cursor_if_unset("group_445", 42).unwrap();
        assert_eq!(storage.read_sync_cursor("group_445").unwrap(), Some(42));
    }

    /// R11 (wipe-on-logout): the bulk [`reset_all_sync_cursors`] clears EVERY
    /// stream's row — a group cursor AND the inbox cursor — so a returning (or a
    /// different) identity re-seeds from a clean slate and never resumes at a
    /// stale floor. Complements the per-stream `sync_cursor_reset_clears_row`.
    #[test]
    fn reset_all_sync_cursors_clears_every_stream() {
        let storage = CircleStorage::in_memory().unwrap();

        // Seed two distinct streams: a per-circle group cursor and the inbox.
        storage
            .update_sync_cursor_max("group_445:aa00", 1_000)
            .unwrap();
        storage.update_sync_cursor_max("inbox_1059", 2_000).unwrap();
        assert_eq!(
            storage.read_sync_cursor("group_445:aa00").unwrap(),
            Some(1_000)
        );
        assert_eq!(storage.read_sync_cursor("inbox_1059").unwrap(), Some(2_000));

        storage.reset_all_sync_cursors().unwrap();

        // Every stream is back to the unseeded state.
        assert_eq!(storage.read_sync_cursor("group_445:aa00").unwrap(), None);
        assert_eq!(storage.read_sync_cursor("inbox_1059").unwrap(), None);

        // Idempotent: a second bulk reset on the now-empty table is a no-op.
        storage.reset_all_sync_cursors().unwrap();
        assert_eq!(storage.read_sync_cursor("inbox_1059").unwrap(), None);
    }

    /// The backfill floor moves in ONE direction, and it is the opposite of the
    /// cursor's.
    ///
    /// A floor records how far DOWN a catch-up chase reached, so a later sweep
    /// that reached less far must not be able to undo an earlier one's progress
    /// — otherwise a circle whose backlog needs several sweeps could be walked
    /// back up to the top by one bad round and never reach its oldest event.
    #[test]
    fn backfill_floor_write_is_monotonic_min() {
        let storage = CircleStorage::in_memory().unwrap();
        let stream = "group_445:aa00";

        assert_eq!(
            storage.read_backfill_floor(stream).unwrap(),
            None,
            "a circle whose chase never ran out of budget has no floor"
        );

        storage.lower_backfill_floor(stream, 5_000).unwrap();
        assert_eq!(storage.read_backfill_floor(stream).unwrap(), Some(5_000));

        storage.lower_backfill_floor(stream, 4_000).unwrap();
        assert_eq!(
            storage.read_backfill_floor(stream).unwrap(),
            Some(4_000),
            "a deeper descent lowers the floor"
        );

        storage.lower_backfill_floor(stream, 9_000).unwrap();
        assert_eq!(
            storage.read_backfill_floor(stream).unwrap(),
            Some(4_000),
            "and a shallower one leaves it exactly where it was"
        );

        storage.clear_backfill_floor(stream).unwrap();
        assert_eq!(storage.read_backfill_floor(stream).unwrap(), None);
        storage.clear_backfill_floor(stream).unwrap();
        assert_eq!(
            storage.read_backfill_floor(stream).unwrap(),
            None,
            "clearing an absent floor is a no-op, not an error"
        );
    }

    /// A floor and a cut-off-hold count are derived state that must not outlive
    /// the cursor whose window they subdivide: wipe-on-logout clears all three,
    /// so a returning (or different) identity never resumes a descent inside a
    /// window that no longer exists, nor inherits somebody else's patience.
    #[test]
    fn reset_all_sync_cursors_clears_the_catch_up_state_too() {
        let storage = CircleStorage::in_memory().unwrap();
        storage
            .update_sync_cursor_max("group_445:aa00", 1_000)
            .unwrap();
        storage.lower_backfill_floor("group_445:aa00", 900).unwrap();
        storage.lower_backfill_floor("group_445:bb11", 800).unwrap();
        storage.bump_cutoff_holds("group_445:aa00").unwrap();

        storage.reset_all_sync_cursors().unwrap();

        assert_eq!(storage.read_backfill_floor("group_445:aa00").unwrap(), None);
        assert_eq!(storage.read_backfill_floor("group_445:bb11").unwrap(), None);
        assert_eq!(storage.read_cutoff_holds("group_445:aa00").unwrap(), 0);
    }

    /// ...and the PER-STREAM reset drops the same three, for the same reason.
    ///
    /// Without it a stream reset to the unseeded state keeps a floor pointing
    /// inside a window that no longer exists — and, because the floor write only
    /// ever LOWERS, no later sweep can lift it: the resume is refused from then
    /// on and that circle never runs a backfill again.
    #[test]
    fn resetting_one_stream_clears_the_catch_up_state_derived_from_it() {
        let storage = CircleStorage::in_memory().unwrap();
        storage
            .update_sync_cursor_max("group_445:aa00", 1_000)
            .unwrap();
        storage.lower_backfill_floor("group_445:aa00", 900).unwrap();
        storage.bump_cutoff_holds("group_445:aa00").unwrap();
        // A second stream, untouched: the reset is per stream, not a wipe.
        storage.lower_backfill_floor("group_445:bb11", 800).unwrap();
        storage.bump_cutoff_holds("group_445:bb11").unwrap();

        storage.reset_sync_cursor("group_445:aa00").unwrap();

        assert_eq!(storage.read_sync_cursor("group_445:aa00").unwrap(), None);
        assert_eq!(storage.read_backfill_floor("group_445:aa00").unwrap(), None);
        assert_eq!(storage.read_cutoff_holds("group_445:aa00").unwrap(), 0);
        assert_eq!(
            storage.read_backfill_floor("group_445:bb11").unwrap(),
            Some(800),
            "another stream's resume point is none of this reset's business"
        );
        assert_eq!(storage.read_cutoff_holds("group_445:bb11").unwrap(), 1);
    }

    /// The cut-off-hold count is what bounds a hold that would otherwise last
    /// for ever, so it has to survive across sweeps, count consecutive ones, and
    /// be forgettable in one call.
    #[test]
    fn cutoff_holds_count_up_and_are_forgotten_together() {
        let storage = CircleStorage::in_memory().unwrap();
        let stream = "group_445:aa00";

        assert_eq!(
            storage.read_cutoff_holds(stream).unwrap(),
            0,
            "a circle no sweep has ever held reads as zero, not as absent"
        );

        storage.bump_cutoff_holds(stream).unwrap();
        storage.bump_cutoff_holds(stream).unwrap();
        assert_eq!(storage.read_cutoff_holds(stream).unwrap(), 2);

        storage.clear_cutoff_holds(stream).unwrap();
        assert_eq!(
            storage.read_cutoff_holds(stream).unwrap(),
            0,
            "a sweep that advanced (or spent its tolerance) starts the run over"
        );
        storage.clear_cutoff_holds(stream).unwrap();
        assert_eq!(
            storage.read_cutoff_holds(stream).unwrap(),
            0,
            "clearing an absent count is a no-op, not an error"
        );
    }

    /// The cursor must survive a database close + reopen — that persistence is
    /// the whole point. An in-memory-only cursor is exactly what caused the
    /// field epoch-desync (a cold start re-opened a full-history window).
    #[test]
    fn sync_cursor_persists_across_reopen() {
        // 64-char hex test key (not a real secret; SQLCipher raw-key format).
        let key = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";
        let tmp = tempfile::NamedTempFile::new().unwrap();
        let path = tmp.path().to_path_buf();

        {
            let storage = CircleStorage::new(&path, Some(key)).unwrap();
            storage.update_sync_cursor_max("group_445", 12_345).unwrap();
        } // storage dropped → connection closed

        let reopened = CircleStorage::new(&path, Some(key)).unwrap();
        assert_eq!(
            reopened.read_sync_cursor("group_445").unwrap(),
            Some(12_345),
            "cursor must persist across reopen"
        );
    }

    // ==================== profile publish ledger ====================

    fn table_columns(storage: &CircleStorage, table: &str) -> Vec<(String, i64)> {
        let conn = storage.conn().lock().unwrap();
        let mut stmt = conn
            .prepare(&format!("PRAGMA table_info({table})"))
            .unwrap();
        let columns = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(1)?, row.get::<_, i64>(5)?))
            })
            .unwrap()
            .collect::<std::result::Result<Vec<_>, _>>()
            .unwrap();
        columns
    }

    #[test]
    fn the_profile_publish_debt_table_holds_one_signed_event_per_pubkey() {
        let storage = CircleStorage::in_memory().unwrap();
        let columns = table_columns(&storage, "profile_publish_debt");
        assert_eq!(
            columns,
            vec![
                ("pubkey".to_string(), 1),
                ("version".to_string(), 0),
                ("event_json".to_string(), 0),
                ("covered_json".to_string(), 0),
            ],
            "one row per pubkey (the primary key), replaced whole"
        );
        assert!(
            table_columns(&storage, "profile_sync_state")
                .iter()
                .all(|(name, _)| name != "staged_picture_url"),
            "a re-upload of the same bytes is idempotent; no upload URL is persisted"
        );
    }

    #[test]
    fn a_database_created_before_the_ledger_gains_the_table_on_open() {
        // No migration: the open's `CREATE TABLE IF NOT EXISTS` batch is all an
        // existing install needs.
        let dir = tempfile::TempDir::new().unwrap();
        let db_path = dir.path().join("circles.db");
        let key = test_hex_key();
        {
            let storage = CircleStorage::new(&db_path, Some(&key)).unwrap();
            storage
                .conn()
                .lock()
                .unwrap()
                .execute_batch("DROP TABLE profile_publish_debt")
                .unwrap();
            assert!(table_columns(&storage, "profile_publish_debt").is_empty());
        }

        let storage = CircleStorage::new(&db_path, Some(&key)).unwrap();
        assert_eq!(table_columns(&storage, "profile_publish_debt").len(), 4);
    }
}

// ==================== Proptest: Gift Wrap Idempotency ====================
// These live outside the `mod tests` block so they can import proptest
// without bumping into the `#[cfg(test)]` attribute.

#[cfg(test)]
mod proptest_gift_wrap {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #![proptest_config(proptest::test_runner::Config::with_cases(50))]

        /// For any 32-byte wrapper event ID and any 32-byte group ID, round-
        /// tripping through `record_processed_invitation` →
        /// `is_gift_wrap_processed` returns exactly the bytes stored as the
        /// circle's `mls_group_id`. This guards against byte-layout bugs
        /// (endianness, truncation, off-by-one) in the BLOB column handling.
        #[test]
        fn roundtrip_preserves_mls_group_id(
            wrapper_bytes in prop::array::uniform32(0u8..),
            group_id_bytes in prop::array::uniform32(0u8..),
        ) {
            let storage = CircleStorage::in_memory().unwrap();
            let wrapper_id = nostr::prelude::EventId::from_byte_array(wrapper_bytes);

            // Build a circle whose mls_group_id is exactly `group_id_bytes`.
            let circle = Circle {
                mls_group_id: GroupId::from_slice(&group_id_bytes),
                nostr_group_id: [0x42; 32],
                display_name: "Proptest Circle".to_string(),
                circle_type: CircleType::LocationSharing,
                relays: vec![],
                created_at: 1_000_000,
                updated_at: 1_000_000,
            };
            let membership = CircleMembership {
                mls_group_id: GroupId::from_slice(&group_id_bytes),
                status: MembershipStatus::Pending,
                inviter_pubkey: None,
                invited_at: 1_000_000,
                responded_at: None,
            };

            storage
                .record_processed_invitation(&wrapper_id, &circle, &membership, 1_000_000)
                .unwrap();

            let stored = storage
                .is_gift_wrap_processed(&wrapper_id)
                .unwrap()
                .expect("must return Some after recording");

            prop_assert_eq!(
                stored,
                group_id_bytes.to_vec(),
                "stored mls_group_id must match the original group_id_bytes exactly"
            );
        }
    }
}
