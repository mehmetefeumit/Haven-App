//! `CircleManager::new_as_shipped_for_test` is the app's own open,
//! `CircleManager::new`, with a test's clocks and relay map and nothing else
//! of a test's.
//!
//! The upgrade proofs run on it, and it writes the next release's fixture
//! (`tests/upgrade_world`), so what it leaves on disk has to be what the app
//! leaves. In a binary of its own: the app's open takes its key from the
//! process-wide keyring, and its storage options are process-wide too.

use std::path::Path;
use std::sync::Arc;

use cgka_traits::{SystemWallClock, Timestamp, WallClock};
use haven_core::circle::{CircleManager, RelayType, CIRCLES_DB_FILENAME};
use haven_core::nostr::mls::storage::session_db_path;
use haven_core::nostr::mls::TestOpenOptions;
use haven_core::relay::scripted_relay::ScriptedRelay;
use nostr::prelude::{Keys, Kind};
use rusqlite::types::Value;

const MLS_KEY_HEX: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
const CIRCLES_KEY_HEX: &str = "1f1e1d1c1b1a191817161514131211100f0e0d0c0b0a09080706050403020100";

/// A wall clock that reads one second for ever.
struct Held(u64);

impl WallClock for Held {
    fn now(&self) -> Timestamp {
        Timestamp(self.0)
    }
    fn now_ms(&self) -> u64 {
        self.0 * 1_000
    }
}

/// What the store file at `path` is made of: its settings, then its schema.
fn made_of(path: &Path, key: &str) -> Vec<Vec<Value>> {
    haven_core::sqlcipher_init::ensure().expect("SQLite initialises");
    let store = rusqlite::Connection::open(path).expect("the store opens");
    store
        .execute_batch(&format!("PRAGMA key = {key};"))
        .unwrap_or_else(|_| panic!("the store is keyed"));
    [
        "PRAGMA journal_mode",
        "PRAGMA page_size",
        "PRAGMA auto_vacuum",
        "PRAGMA encoding",
        "PRAGMA application_id",
        "PRAGMA user_version",
        "PRAGMA page_count",
        "PRAGMA freelist_count",
        "SELECT type, name, tbl_name, sql FROM sqlite_schema ORDER BY type, name",
    ]
    .iter()
    .flat_map(|read| {
        let mut read = store.prepare(read).expect("the store is read");
        let columns = read.column_count();
        let rows = read
            .query_map([], |row| (0..columns).map(|at| row.get(at)).collect())
            .expect("the store is read");
        rows.collect::<Result<Vec<Vec<Value>>, _>>()
            .expect("the store is read")
    })
    .collect()
}

#[tokio::test(start_paused = true)]
async fn it_leaves_the_files_the_app_leaves_and_runs_on_the_options_given() {
    // The sockets are real: with a blocking task outstanding, Tokio does not
    // run the paused clock ahead of them.
    let (_still, held) = std::sync::mpsc::channel::<()>();
    tokio::task::spawn_blocking(move || {
        let _ = held.recv();
    });
    keyring_core::set_default_store(
        keyring_core::mock::Store::new().expect("mock store creation never fails"),
    );
    keyring_core::Entry::new("com.oblivioustech.haven", "mls.session.key.v2")
        .expect("keyring entry")
        .set_secret(&hex::decode(MLS_KEY_HEX).expect("hex"))
        .expect("plant the MLS store key");
    let keys = Keys::generate();
    let (app, test) = (tempfile::tempdir(), tempfile::tempdir());
    let (app, test) = (app.expect("a directory"), test.expect("a directory"));
    let open_as_the_app = |dir: &Path| {
        CircleManager::new(dir, &keys, Some(CIRCLES_KEY_HEX), Arc::default())
            .expect("the app's open")
    };
    let (named, mapped) = (ScriptedRelay::start(), ScriptedRelay::start());
    // A day ahead: no reading of the system's clock.
    let held = SystemWallClock.now().0 + 86_400;
    let open_for_the_test = |dir: &Path| {
        let dialled = mapped.url().to_owned();
        let mut options = TestOpenOptions::default();
        options.wall = Arc::new(Held(held));
        options.relay_map = Some(Arc::new(move |_| dialled.clone()));
        CircleManager::new_as_shipped_for_test(
            dir,
            &keys,
            Some(CIRCLES_KEY_HEX),
            Arc::default(),
            options,
        )
        .expect("the test's open")
    };

    drop(open_as_the_app(app.path()));
    drop(open_for_the_test(test.path()));
    let session = format!("'{MLS_KEY_HEX}'");
    let circles = format!("\"x'{CIRCLES_KEY_HEX}'\"");
    assert!(
        made_of(&session_db_path(app.path()), &session)
            == made_of(&session_db_path(test.path()), &session),
        "the MLS store is not the file the app makes"
    );
    assert!(
        made_of(&app.path().join(CIRCLES_DB_FILENAME), &circles)
            == made_of(&test.path().join(CIRCLES_DB_FILENAME), &circles),
        "the circle store is not the file the app makes"
    );

    // Each reads what the other made, under the keys the app holds.
    drop(open_as_the_app(test.path()));
    let manager = open_for_the_test(app.path());
    manager
        .add_user_relay(named.url(), RelayType::KeyPackage)
        .expect("an own relay");
    let _ticked = manager.maintain_key_package().await.expect("ticked");
    let packages: Vec<_> = mapped
        .published()
        .into_iter()
        .filter(|event| event.kind == Kind::Custom(30443))
        .collect();
    let [package] = packages.as_slice() else {
        panic!("the relay the map names was not sent one KeyPackage");
    };
    assert!(named.offers() == 0, "the map was passed by");
    assert!(
        package.created_at.as_secs() == held,
        "the session does not read the clock it was given"
    );
}
