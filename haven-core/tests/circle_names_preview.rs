//! The read-only preview of circle names (`circle_names_preview`), against
//! stores made by the production openers.
//!
//! What is held here: the preview lists what the circle list lists and nothing
//! else, it changes nothing on disk whatever it finds, every reason it cannot
//! answer is the one typed `Unknown` — never mistaken for "no circles" — and no
//! name reaches a log line.

mod helpers;

use std::cell::Cell;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Once};

use haven_core::circle::{
    circle_names_preview, Circle, CircleConfig, CircleManager, CircleMembership,
    CircleNamesPreview, CircleStorage, CircleType, DriveHold, MemberKeyPackage, MembershipStatus,
    CIRCLES_DB_FILENAME,
};
use haven_core::nostr::mls::types::{GroupId, GroupIdExt};
use haven_core::relay::fanout::{LeaveStatus, LEAVE_BOUND_MS};
use haven_core::relay::scripted_relay::ScriptedRelay;
use haven_core::storage_reset::reset_pre_v2_storage;
use nostr::prelude::Keys;
use rusqlite::Connection;
use tempfile::TempDir;
use zeroize::Zeroizing;

use helpers::{
    assert_no_needles, assert_some_line_from, capture_haven_log_here, create_key_package_event,
};

/// Hex key for the circle store; the FFI reads it from the keyring, which is
/// not what is under test here.
const KEY: &str = "4f1c2e3d5a6b7c8d9e0f1a2b3c4d5e6f708192a3b4c5d6e7f8091a2b3c4d5e6f";
const OTHER_KEY: &str = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";

/// The storage reset deletes retired keyring ids, and records its deletions
/// done only when it could reach a keyring.
fn install_fake_keyring() {
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| {
        keyring_core::set_default_store(
            keyring_core::mock::Store::new().expect("mock store creation never fails"),
        );
    });
}

/// A data directory whose storage reset has run, as every opener runs it.
fn reset_dir() -> TempDir {
    install_fake_keyring();
    let dir = TempDir::new().expect("temp dir");
    let _ = reset_pre_v2_storage(dir.path());
    dir
}

fn store(dir: &Path) -> CircleStorage {
    CircleStorage::new(&dir.join(CIRCLES_DB_FILENAME), Some(KEY)).expect("the circle store opens")
}

fn preview(dir: &Path) -> CircleNamesPreview {
    circle_names_preview(dir, || Some(Zeroizing::new(KEY.to_string())))
}

fn known(names: &[&str], selected: Option<usize>) -> CircleNamesPreview {
    CircleNamesPreview::Known {
        names: names.iter().map(ToString::to_string).collect(),
        selected,
    }
}

fn group(byte: u8) -> GroupId {
    GroupId::from_slice(&[byte; 32])
}

/// A circle row and its membership row, as a join writes them.
fn save(store: &CircleStorage, byte: u8, name: &str, updated_at: i64, status: MembershipStatus) {
    store
        .save_circle(&Circle {
            mls_group_id: group(byte),
            nostr_group_id: [byte; 32],
            display_name: name.to_string(),
            circle_type: CircleType::LocationSharing,
            relays: vec!["wss://group.example.com".to_string()],
            created_at: 1,
            updated_at,
        })
        .expect("the circle is saved");
    store
        .save_membership(&CircleMembership {
            mls_group_id: group(byte),
            status,
            inviter_pubkey: None,
            invited_at: 1,
            responded_at: None,
        })
        .expect("the membership is saved");
}

/// Every file under `dir` with its bytes.
fn on_disk(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    std::fs::read_dir(dir)
        .expect("the directory lists")
        .map(|entry| {
            let entry = entry.expect("a directory entry");
            (
                entry.file_name().to_string_lossy().into_owned(),
                std::fs::read(entry.path()).expect("a file reads"),
            )
        })
        .collect()
}

/// A second, writing connection to the store, as another isolate holds one.
fn raw_connection(dir: &Path, key: Option<&str>) -> Connection {
    haven_core::sqlcipher_init::ensure().expect("sqlcipher starts");
    let conn = Connection::open(dir.join(CIRCLES_DB_FILENAME)).expect("the store file opens");
    if let Some(key) = key {
        conn.execute_batch(&format!("PRAGMA key = \"x'{key}'\""))
            .expect("the key is set");
    }
    conn
}

fn user_version(dir: &Path) -> i64 {
    raw_connection(dir, Some(KEY))
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("the stamp reads")
}

#[test]
fn the_listed_names_follow_the_circle_lists_order_and_carry_the_selection() {
    let dir = reset_dir();
    let store = store(dir.path());
    save(&store, 1, "Oldest", 1_000, MembershipStatus::Accepted);
    save(&store, 2, "Newest", 3_000, MembershipStatus::Accepted);
    save(&store, 3, "Middle", 2_000, MembershipStatus::Accepted);

    assert_eq!(
        preview(dir.path()),
        known(&["Newest", "Middle", "Oldest"], None),
        "nothing was ever selected"
    );

    store.set_circle_selection(Some(&group(1))).unwrap();
    assert_eq!(
        preview(dir.path()),
        known(&["Newest", "Middle", "Oldest"], Some(2))
    );

    store.set_circle_selection(None).unwrap();
    assert_eq!(
        preview(dir.path()),
        known(&["Newest", "Middle", "Oldest"], None),
        "the choice of no circle selects no row"
    );
}

#[test]
fn a_store_with_no_circle_is_known_and_empty_not_unknown() {
    let dir = reset_dir();
    drop(store(dir.path()));
    assert_eq!(preview(dir.path()), known(&[], None));
}

#[test]
fn a_circle_that_is_not_an_accepted_membership_is_not_listed_nor_selected() {
    let dir = reset_dir();
    let store = store(dir.path());
    save(&store, 1, "Joined", 1_000, MembershipStatus::Accepted);
    save(&store, 2, "Invited", 3_000, MembershipStatus::Pending);
    save(&store, 3, "Declined", 2_000, MembershipStatus::Declined);
    store
        .save_circle(&Circle {
            mls_group_id: group(4),
            nostr_group_id: [4; 32],
            display_name: "No membership".to_string(),
            circle_type: CircleType::LocationSharing,
            relays: Vec::new(),
            created_at: 1,
            updated_at: 4_000,
        })
        .unwrap();

    store.set_circle_selection(Some(&group(1))).unwrap();
    assert_eq!(preview(dir.path()), known(&["Joined"], Some(0)));

    store.set_circle_selection(Some(&group(2))).unwrap();
    assert_eq!(
        preview(dir.path()),
        known(&["Joined"], None),
        "a selection that names an unlisted circle selects no row"
    );
}

#[test]
fn a_left_circle_is_no_longer_listed() {
    let dir = reset_dir();
    let store = store(dir.path());
    save(&store, 1, "Staying", 1_000, MembershipStatus::Accepted);
    save(&store, 2, "Leaving", 2_000, MembershipStatus::Accepted);
    store.set_circle_selection(Some(&group(2))).unwrap();
    assert_eq!(preview(dir.path()), known(&["Leaving", "Staying"], Some(0)));

    assert!(store.delete_left_circle(&group(2), false).unwrap());
    assert_eq!(preview(dir.path()), known(&["Staying"], None));
}

/// An invitation is held outside the circle tables until it is accepted, so
/// its circle's name is in no row the preview reads; once accepted the preview
/// lists what the full list lists; once left, neither does.
#[tokio::test]
async fn an_invitation_is_listed_only_once_accepted_and_as_the_full_list_names_it() {
    let founder_dir = reset_dir();
    let invitee_dir = reset_dir();
    let founder_keys = Keys::generate();
    let invitee_keys = Keys::generate();
    let founder =
        CircleManager::new(founder_dir.path(), &founder_keys, Some(KEY), Arc::default()).unwrap();
    let invitee =
        CircleManager::new(invitee_dir.path(), &invitee_keys, Some(KEY), Arc::default()).unwrap();
    let relay = ScriptedRelay::start();
    let relays = vec![relay.url().to_string()];

    let own = invitee
        .create_circle(
            &invitee_keys,
            Vec::new(),
            &CircleConfig::new("  Hiking\u{200b}  Club ").with_relays(relays.clone()),
        )
        .await
        .expect("the invitee's own circle");
    let family = founder
        .create_circle(
            &founder_keys,
            vec![MemberKeyPackage {
                key_package_event: create_key_package_event(invitee.host(), &invitee_keys, &relays)
                    .await,
                inbox_relays: relays.clone(),
                nip65_relays: Vec::new(),
                nip65_write_relays: Vec::new(),
            }],
            &CircleConfig::new("Family").with_relays(relays.clone()),
        )
        .await
        .expect("the founder's circle");
    let welcome = &family.welcome_events.first().expect("one welcome").event;
    invitee
        .process_gift_wrapped_invitation(&invitee_keys, welcome)
        .await
        .expect("the invitation is held");
    assert_eq!(invitee.get_pending_invitations().unwrap().len(), 1);

    let full_list = |circles: Vec<haven_core::circle::CircleWithMembers>| {
        circles
            .into_iter()
            .map(|listed| listed.circle.display_name)
            .collect::<Vec<_>>()
    };
    let previewed = |dir: &Path| match preview(dir) {
        CircleNamesPreview::Known { names, .. } => names,
        CircleNamesPreview::Unknown => panic!("the store is readable"),
    };

    let held = previewed(invitee_dir.path());
    assert_eq!(held, full_list(invitee.get_visible_circles().unwrap()));
    assert_eq!(held.len(), 1, "only the invitee's own circle");
    assert!(!held.contains(&"Family".to_string()));

    let joined = invitee
        .accept_invitation(&welcome.id)
        .await
        .expect("the invitation is accepted");
    let accepted = previewed(invitee_dir.path());
    assert_eq!(accepted, full_list(invitee.get_visible_circles().unwrap()));
    assert!(accepted.contains(&"Family".to_string()));
    assert_eq!(accepted.len(), 2);

    let asked_ms = u64::try_from(haven_core::util::unix_now_millis()).expect("after 1970");
    let asked = invitee
        .leave_circle_driven(&joined.circle.mls_group_id, asked_ms)
        .await
        .expect("the leave is asked for");
    assert!(
        asked.status == LeaveStatus::Proposed,
        "premise: the leave waits for a member to commit it"
    );
    let leaving = previewed(invitee_dir.path());
    assert_eq!(leaving, full_list(invitee.get_visible_circles().unwrap()));
    assert!(
        leaving.contains(&"Family".to_string()),
        "premise: a circle whose leave still waits is listed, so both lists are compared with it in"
    );
    // Nobody commits it, so it ends at its bound.
    let ended = invitee
        .resume_leave_driven(
            &joined.circle.mls_group_id,
            asked_ms + LEAVE_BOUND_MS,
            DriveHold::Foreground,
        )
        .await
        .expect("the leave is carried on");
    assert!(
        ended.status == LeaveStatus::Completed,
        "premise: the leave ends"
    );
    let left = previewed(invitee_dir.path());
    assert_eq!(left, full_list(invitee.get_visible_circles().unwrap()));
    assert_eq!(left, vec![own.circle.display_name]);
}

#[test]
fn a_directory_whose_reset_has_not_run_is_unknown_and_its_key_is_never_read() {
    install_fake_keyring();
    let dir = TempDir::new().unwrap();
    let store = store(dir.path());
    save(&store, 1, "Joined", 1_000, MembershipStatus::Accepted);

    let key_read = Cell::new(false);
    let read_key = || {
        key_read.set(true);
        Some(Zeroizing::new(KEY.to_string()))
    };
    assert_eq!(
        circle_names_preview(dir.path(), read_key),
        CircleNamesPreview::Unknown
    );
    assert!(!key_read.get());

    let _ = reset_pre_v2_storage(dir.path());
    assert_eq!(preview(dir.path()), known(&["Joined"], None));
}

#[test]
fn an_absent_store_is_unknown_and_nothing_is_created_or_read() {
    let dir = reset_dir();
    let before = on_disk(dir.path());
    let key_read = Cell::new(false);
    let read_key = || {
        key_read.set(true);
        Some(Zeroizing::new(KEY.to_string()))
    };

    assert_eq!(
        circle_names_preview(dir.path(), read_key),
        CircleNamesPreview::Unknown
    );
    assert!(!key_read.get(), "no store, so no key is asked for");
    assert_eq!(on_disk(dir.path()), before);
    assert!(!dir.path().join(CIRCLES_DB_FILENAME).exists());

    let missing = dir.path().join("no-such-directory");
    assert_eq!(preview(&missing), CircleNamesPreview::Unknown);
    assert!(!missing.exists());
}

#[test]
fn a_missing_or_wrong_key_is_unknown_and_the_store_is_untouched() {
    let dir = reset_dir();
    let store = store(dir.path());
    save(&store, 1, "Joined", 1_000, MembershipStatus::Accepted);
    drop(store);
    let before = on_disk(dir.path());

    assert_eq!(
        circle_names_preview(dir.path(), || None),
        CircleNamesPreview::Unknown
    );
    assert_eq!(
        circle_names_preview(dir.path(), || Some(Zeroizing::new(OTHER_KEY.to_string()))),
        CircleNamesPreview::Unknown
    );
    assert_eq!(
        circle_names_preview(dir.path(), || Some(Zeroizing::new("not a key".to_string()))),
        CircleNamesPreview::Unknown
    );
    assert_eq!(on_disk(dir.path()), before);
    assert_eq!(preview(dir.path()), known(&["Joined"], None));
}

/// A plaintext store is read as unknown and left as it is, as
/// `CircleStorage::new` refuses it with a key.
#[test]
fn a_plaintext_store_is_unknown_and_is_not_migrated() {
    let dir = reset_dir();
    let plain = CircleStorage::new(&dir.path().join(CIRCLES_DB_FILENAME), None).unwrap();
    save(&plain, 1, "Joined", 1_000, MembershipStatus::Accepted);
    drop(plain);
    let before = on_disk(dir.path());

    assert_eq!(preview(dir.path()), CircleNamesPreview::Unknown);
    assert_eq!(on_disk(dir.path()), before);
}

#[test]
fn a_store_another_build_stamped_is_unknown_and_its_stamp_is_left_alone() {
    let dir = reset_dir();
    let store = store(dir.path());
    save(&store, 1, "Joined", 1_000, MembershipStatus::Accepted);
    drop(store);
    let this_build = user_version(dir.path());
    assert!(this_build > 0, "the production opener stamps its store");
    assert_eq!(preview(dir.path()), known(&["Joined"], None));

    for other in [this_build + 1, this_build - 1] {
        raw_connection(dir.path(), Some(KEY))
            .execute_batch(&format!("PRAGMA user_version = {other}"))
            .unwrap();
        let before = on_disk(dir.path());
        assert_eq!(preview(dir.path()), CircleNamesPreview::Unknown);
        assert_eq!(on_disk(dir.path()), before);
        assert_eq!(user_version(dir.path()), other);
    }
}

/// The stamp is the opener's to write, and it only raises it: a later build's
/// store stays unknown to this build's preview after this build opens it, and
/// an earlier build's becomes readable.
#[test]
fn the_opener_raises_an_older_stamp_and_keeps_a_newer_one() {
    let dir = reset_dir();
    let created = store(dir.path());
    save(&created, 1, "Joined", 1_000, MembershipStatus::Accepted);
    drop(created);
    let this_build = user_version(dir.path());

    raw_connection(dir.path(), Some(KEY))
        .execute_batch(&format!("PRAGMA user_version = {}", this_build + 1))
        .unwrap();
    drop(store(dir.path()));
    assert_eq!(user_version(dir.path()), this_build + 1);
    assert_eq!(preview(dir.path()), CircleNamesPreview::Unknown);

    raw_connection(dir.path(), Some(KEY))
        .execute_batch("PRAGMA user_version = 0")
        .unwrap();
    assert_eq!(preview(dir.path()), CircleNamesPreview::Unknown);
    drop(store(dir.path()));
    assert_eq!(user_version(dir.path()), this_build);
    assert_eq!(preview(dir.path()), known(&["Joined"], None));
}

/// A writer holding the store exclusively is the longest a reader can be made
/// to wait. The preview gives up after its own short wait (pinned beside it,
/// `the_preview_connection_cannot_write_and_gives_up_on_a_busy_store_early`)
/// and answers once the writer is done.
#[test]
fn a_store_held_exclusively_is_unknown_until_the_writer_lets_go() {
    let dir = reset_dir();
    let store = store(dir.path());
    save(&store, 1, "Joined", 1_000, MembershipStatus::Accepted);

    let writer = raw_connection(dir.path(), Some(KEY));
    writer.execute_batch("BEGIN EXCLUSIVE").unwrap();
    assert_eq!(preview(dir.path()), CircleNamesPreview::Unknown);

    writer.execute_batch("COMMIT").unwrap();
    assert_eq!(preview(dir.path()), known(&["Joined"], None));
}

/// A process killed while its write was reaching the store leaves it half
/// written beside the rollback journal that undoes it. Rolling back is a
/// write, so it is the opener's: the preview reads such a store as unknown
/// and leaves both files as they are.
#[test]
fn a_store_a_writer_died_on_is_unknown_and_its_journal_is_left_for_the_opener() {
    let dir = reset_dir();
    let live = store(dir.path());
    save(&live, 1, "Joined", 1_000, MembershipStatus::Accepted);
    drop(live);
    // A page cache too small for the write, so pages reach the store file,
    // behind a synced journal, before the transaction ends.
    let writer = raw_connection(dir.path(), Some(KEY));
    writer
        .execute_batch(
            "PRAGMA cache_size = 1;
             BEGIN IMMEDIATE;
             UPDATE circles SET display_name = 'Renamed';
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 400)
             INSERT INTO user_settings (key, value) SELECT 'k' || i, hex(zeroblob(2000)) FROM n;",
        )
        .unwrap();

    // The files as the dead writer's process left them: no lock comes with a
    // copy, so the journal beside the store is one nobody is still writing.
    let died = reset_dir();
    for (name, bytes) in on_disk(dir.path()) {
        std::fs::write(died.path().join(name), bytes).unwrap();
    }
    let before = on_disk(died.path());
    let journal = before
        .iter()
        .find(|(name, _)| name.ends_with("-journal"))
        .expect("the writer's journal was not on disk to copy");
    assert_ne!(
        journal.1.first(),
        Some(&0),
        "the journal was never synced, so the store was never written behind it"
    );

    assert_eq!(preview(died.path()), CircleNamesPreview::Unknown);
    assert_eq!(on_disk(died.path()), before);

    drop(store(died.path()));
    assert_eq!(
        preview(died.path()),
        known(&["Joined"], None),
        "the opener rolls the dead write back, and the store reads again"
    );
}

/// The preview's connection is gone when it returns: this process holds no
/// descriptor on the store file afterwards.
#[cfg(target_os = "linux")]
#[test]
fn no_handle_on_the_store_outlives_the_preview() {
    let dir = reset_dir();
    let store = store(dir.path());
    save(&store, 1, "Joined", 1_000, MembershipStatus::Accepted);
    drop(store);
    let db = std::fs::canonicalize(dir.path().join(CIRCLES_DB_FILENAME)).unwrap();
    let open_on_store = || {
        std::fs::read_dir("/proc/self/fd")
            .unwrap()
            .filter_map(|fd| std::fs::read_link(fd.ok()?.path()).ok())
            .filter(|target| *target == db)
            .count()
    };
    assert_eq!(open_on_store(), 0);

    let held = raw_connection(dir.path(), Some(KEY));
    let _: i64 = held
        .query_row("SELECT count(*) FROM circles", [], |row| row.get(0))
        .unwrap();
    assert_eq!(open_on_store(), 1, "an open connection is seen");
    drop(held);

    assert_eq!(preview(dir.path()), known(&["Joined"], None));
    assert_eq!(open_on_store(), 0);
}

/// Rule 15: neither a listed name, nor one filtered out, nor the directory
/// reaches a log line, whether the preview answers or not. The reset's own
/// line (an old tile cache is planted for it to delete) shows the capture was
/// live.
#[tokio::test]
async fn no_name_and_no_path_reaches_a_log_line() {
    const LISTED: &str = "Marthas Hideaway";
    const UNLISTED: &str = "Pemberton Reunion";
    install_fake_keyring();
    let dir = TempDir::new().unwrap();
    let dir_text = dir.path().to_string_lossy().into_owned();
    std::fs::write(dir.path().join("tiles.db"), b"an old tile cache").unwrap();

    let lines = capture_haven_log_here(async {
        let _ = reset_pre_v2_storage(dir.path());
        let store = store(dir.path());
        save(&store, 1, LISTED, 2_000, MembershipStatus::Accepted);
        save(&store, 2, UNLISTED, 1_000, MembershipStatus::Pending);
        store.set_circle_selection(Some(&group(1))).unwrap();
        assert_eq!(preview(dir.path()), known(&[LISTED], Some(0)));
        assert_eq!(
            circle_names_preview(dir.path(), || Some(Zeroizing::new(OTHER_KEY.to_string()))),
            CircleNamesPreview::Unknown
        );
        let writer = raw_connection(dir.path(), Some(KEY));
        writer.execute_batch("BEGIN EXCLUSIVE").unwrap();
        assert_eq!(preview(dir.path()), CircleNamesPreview::Unknown);
    })
    .await;

    assert_some_line_from(&lines, "haven_core");
    assert_no_needles(
        &lines,
        &[
            LISTED,
            "Marthas",
            "Hideaway",
            UNLISTED,
            "Pemberton",
            &dir_text,
            &hex::encode([1u8; 32]),
        ],
    );
}
