//! The shipped session open reports its migration, then that it is loading.
//!
//! `SessionHost::open` takes the keyring's key and MDK's own storage options,
//! which turn `SQLCipher`'s `cipher_memory_security` on. The setting is
//! process-wide and can only be turned on, and while it is on every `SQLite`
//! allocation of the process is `mlock`ed and scrubbed under one mutex
//! (`mls_store_memory_security_off_in_tests`), so this open is the one test of
//! its binary: no fixture store is opened beside it.

use std::sync::Mutex;

use haven_core::nostr::mls::{MigrationCountBucket, OpenProgress, SessionHost};
use nostr::prelude::Keys;
use nostr_sdk::prelude::Client;

/// The shipped entry: the keyring's key, MDK's own storage options, and the
/// migration reported as it runs.
#[test]
fn a_shipped_open_reports_its_migration_and_then_that_it_is_loading() {
    keyring_core::set_default_store(keyring_core::mock::Store::new().expect("a mock keyring"));
    let dir = tempfile::TempDir::new().expect("a directory");
    let keys = Keys::generate();
    let seen = Mutex::new(Vec::new());
    // Never connected: the open sends nothing.
    let host = SessionHost::open_keyed_reporting_for_test(
        dir.path(),
        &keys,
        Client::default(),
        &|progress| seen.lock().expect("the list").push(progress),
    )
    .expect("the session opens");
    let seen = seen.into_inner().expect("the list");
    let (last, migrations) = seen.split_last().expect("progress was reported");
    assert_eq!(*last, OpenProgress::Hydrating);
    assert!(!migrations.is_empty(), "a new store is migrated");
    for (nth, progress) in migrations.iter().enumerate() {
        let done = u32::try_from(nth + 1).expect("few migrations");
        assert_eq!(*progress, OpenProgress::Migrating { done });
    }
    assert_ne!(host.migration_at_open().ran, MigrationCountBucket::None);
    assert!(!host.open_pass_unfinished());
    assert_eq!(host.identity_pubkey(), keys.public_key());
}
