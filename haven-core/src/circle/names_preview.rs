//! The circle names a launch can show before the circle store is opened.
//!
//! Opening a data directory can wait seconds for whichever process holds its
//! MLS session (Security Rule 14), and the store that names the user's circles
//! is opened behind that wait. [`circle_names_preview`] reads the names alone
//! from `circles-v2.db`, once, without opening it for writing: it creates no
//! file, no key and no row, runs no migration, takes no session and never
//! touches the MLS database. What it returns is no circle — no id, no roster,
//! no health — so nothing that publishes or reads a position can be built on
//! it, and every reason it cannot answer is the one typed
//! [`CircleNamesPreview::Unknown`].

use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OpenFlags};
use zeroize::Zeroizing;

use super::manager::CIRCLES_DB_FILENAME;
use super::storage::{CircleStorage, SCHEMA_VERSION};
use super::storage_selection::{selection_in, CircleSelection};

/// A reader of a rollback-journal store waits only while a writer commits (one
/// sync, tens of milliseconds); this outlasts that, and a store busier than
/// that is answered "unknown" long before the open the preview stands in for.
const BUSY_TIMEOUT: Duration = Duration::from_millis(100);

const KEY_PRAGMA_OPEN: &str = "PRAGMA key = \"x'";

/// What the circle store says of the circle list, read without opening it.
#[derive(Clone, PartialEq, Eq)]
pub enum CircleNamesPreview {
    /// The store could not be read as this build writes it. Not "no circles".
    Unknown,
    /// The names the circle list will show, in its order.
    Known {
        /// One display name per listed circle.
        names: Vec<String>,
        /// The index in `names` of the stored circle selection, when it names
        /// a listed circle.
        selected: Option<usize>,
    },
}

/// The variant alone: a name identifies a circle, and how many there are tells
/// users apart (Security Rule 15).
impl std::fmt::Debug for CircleNamesPreview {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Unknown => "Unknown",
            Self::Known { .. } => "Known { .. }",
        })
    }
}

/// Reads the display names of the circles `data_dir`'s circle list will show.
///
/// `read_key` returns the store's existing key as 64 hex characters, or `None`
/// when there is none; it must never create one. It is asked only once a store
/// file exists and the storage reset has finished its deletions for `data_dir`
/// in this process — this never runs the reset.
///
/// The names are those of [`super::CircleManager::get_visible_circles`] on the
/// same store: the same rows, order and name normalization. Logs nothing.
#[must_use]
pub fn circle_names_preview(
    data_dir: &Path,
    read_key: impl FnOnce() -> Option<Zeroizing<String>>,
) -> CircleNamesPreview {
    if !crate::storage_reset::deletions_done(data_dir) {
        return CircleNamesPreview::Unknown;
    }
    let path = data_dir.join(CIRCLES_DB_FILENAME);
    if !path.is_file() {
        return CircleNamesPreview::Unknown;
    }
    let listed = read_key()
        .and_then(|key| open_read_only(&path, &key))
        .and_then(|mut conn| listed_names(&mut conn));
    listed.map_or(CircleNamesPreview::Unknown, |(names, selected)| {
        CircleNamesPreview::Known { names, selected }
    })
}

/// A keyed connection that cannot write: `SQLITE_OPEN_READ_ONLY` without
/// `CREATE` neither makes the file nor changes it.
fn open_read_only(path: &Path, hex_key: &str) -> Option<Connection> {
    // As `CircleStorage::new`: the key is spliced into the PRAGMA text.
    if hex_key.len() != 64 || !hex_key.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    crate::sqlcipher_init::ensure().ok()?;
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    // The store's own, so a sort never spills a name to a temp file.
    CircleStorage::apply_hardening_pragmas(&conn).ok()?;
    conn.busy_timeout(BUSY_TIMEOUT).ok()?;
    // Sized up front: a buffer that grew would leave the key in the block it
    // moved out of, which `Zeroizing` never sees.
    let mut key_pragma = Zeroizing::new(String::with_capacity(KEY_PRAGMA_OPEN.len() + 64 + 2));
    key_pragma.push_str(KEY_PRAGMA_OPEN);
    key_pragma.push_str(hex_key);
    key_pragma.push_str("'\"");
    conn.execute_batch(&key_pragma).ok()?;
    Some(conn)
}

fn listed_names(conn: &mut Connection) -> Option<(Vec<String>, Option<usize>)> {
    // One read transaction: the list and the selection are one moment's.
    let tx = conn.transaction().ok()?;
    let stamped: i64 = tx
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .ok()?;
    if stamped != SCHEMA_VERSION {
        return None;
    }
    let selection = selection_in(&tx).ok()?;
    let mut names = Vec::new();
    let mut selected = None;
    for circle in CircleStorage::all_circles_in(&tx).ok()? {
        let listed = CircleStorage::membership_in(&tx, &circle.mls_group_id)
            .ok()?
            .is_some_and(|membership| membership.status.is_visible());
        if !listed {
            continue;
        }
        if selection == CircleSelection::Circle(circle.mls_group_id) {
            selected = Some(names.len());
        }
        names.push(circle.display_name);
    }
    Some((names, selected))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assert_debug_redacted;

    const KEY: &str = "4f1c2e3d5a6b7c8d9e0f1a2b3c4d5e6f708192a3b4c5d6e7f8091a2b3c4d5e6f";

    #[test]
    fn the_preview_connection_cannot_write_and_gives_up_on_a_busy_store_early() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join(CIRCLES_DB_FILENAME);
        drop(CircleStorage::new(&path, Some(KEY)).unwrap());

        let conn = open_read_only(&path, KEY).expect("the store opens read-only");
        let pragma = |name: &str| -> i64 {
            conn.query_row(&format!("PRAGMA {name}"), [], |row| row.get(0))
                .unwrap()
        };
        assert_eq!(pragma("busy_timeout"), 100);
        assert!(
            pragma("busy_timeout") < 2000,
            "a busy store must not hold the preview for the store's own wait"
        );
        assert_eq!(pragma("temp_store"), 2, "sorts stay in memory");
        assert!(
            conn.execute_batch("PRAGMA user_version = 7").is_err(),
            "the connection must be unable to change the store"
        );
        assert!(conn
            .execute(
                "INSERT INTO user_settings (key, value) VALUES ('k', 'v')",
                []
            )
            .is_err());
    }

    /// What the preview reads. A stamp of `SCHEMA_VERSION` promises a store
    /// laid out like this, so a change here comes with a new version.
    #[test]
    #[allow(
        clippy::significant_drop_tightening,
        reason = "the store's one connection is read for the whole test"
    )]
    fn the_tables_the_preview_reads_are_the_ones_this_version_names() {
        let storage = CircleStorage::in_memory().unwrap();
        let conn = storage.conn().lock().unwrap();
        let columns = |table: &str| -> Vec<String> {
            conn.prepare("SELECT name || ' ' || type FROM pragma_table_info(?1) ORDER BY cid")
                .unwrap()
                .query_map([table], |row| row.get(0))
                .unwrap()
                .map(std::result::Result::unwrap)
                .collect()
        };
        let stamped: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(stamped, SCHEMA_VERSION, "a fresh store carries the stamp");
        assert_eq!(
            SCHEMA_VERSION, 1,
            "pin the tables below again under the new version"
        );
        assert_eq!(
            columns("circles"),
            [
                "id INTEGER",
                "mls_group_id BLOB",
                "nostr_group_id BLOB",
                "display_name TEXT",
                "circle_type TEXT",
                "relays TEXT",
                "created_at INTEGER",
                "updated_at INTEGER",
            ]
        );
        assert_eq!(
            columns("circle_memberships"),
            [
                "id INTEGER",
                "mls_group_id BLOB",
                "status TEXT",
                "inviter_pubkey TEXT",
                "invited_at INTEGER",
                "responded_at INTEGER",
            ]
        );
        assert_eq!(
            columns("circle_selection"),
            ["id INTEGER", "mls_group_id BLOB"]
        );
    }

    #[test]
    fn a_key_that_is_not_64_hex_characters_opens_nothing() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join(CIRCLES_DB_FILENAME);
        drop(CircleStorage::new(&path, Some(KEY)).unwrap());
        assert!(open_read_only(&path, "'; ATTACH DATABASE 'x' AS y; --").is_none());
        assert!(open_read_only(&path, &KEY[..62]).is_none());
    }

    #[test]
    fn circle_names_preview_debug_redacts_the_names_and_their_number() {
        let preview = CircleNamesPreview::Known {
            names: vec!["Marthas Hideaway".to_string(), "Second".to_string()],
            selected: Some(1),
        };
        assert_debug_redacted!(
            preview,
            "CircleNamesPreview",
            marker = "Known",
            &["Marthas Hideaway", "Second"]
        );
        assert_eq!(format!("{preview:?}"), "Known { .. }");
        assert_eq!(format!("{:?}", CircleNamesPreview::Unknown), "Unknown");
    }
}
