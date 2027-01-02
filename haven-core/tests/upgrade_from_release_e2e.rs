//! State a released build wrote still works after the update.
//!
//! Every directory under `tests/fixtures/upgrade/` holds one member's stores as
//! a release left them (SQLCipher-encrypted under fixed test keys, keyed
//! through the keyring as the app keys them), its founder's stores, and the
//! events the member had not yet seen; `tests/upgrade_world` built them, from
//! that release's code (each directory's README says how). This build opens
//! them through the app's own open, on clocks and to relays the test sets
//! (`upgrade_world::Member`) — every migration and first-open pass runs for
//! real — and the member must still hold its circle, roster, epoch, relay,
//! last-known peer fix and local-only settings, and no hold of the session may
//! be left refused. The same session must then follow a location, a commit and
//! a location in the new epoch, and send the circle's relay a fix, which the
//! founder's store reads as that relay holds it.
//!
//! A store the update cannot open or reads as empty fails here, where the app
//! would only show an empty circle list (`docs/LAUNCH_GATE.md`). The same
//! checks run on a world this build makes, so the generator cannot rot.
//!
//! The transcript's locations passed their NIP-40 `expiration` minutes after
//! the fixture was written. Expiration is no receive screen (Marmot
//! `transports/nostr.md`; `cursor_poisoning_e2e` holds it), and each event is
//! taken in with the member's own clock reading the instant it was made
//! (`upgrade_world::Member::receive`), so a check of the "now" an ingest is
//! handed cannot age the fixture. One that read the system's clock itself
//! would fail this test at the first location. That is a receive change to fix
//! where it was made: never regenerate a fixture with newer code, which tests
//! that code against itself.

mod upgrade_world;

use std::path::{Path, PathBuf};

use haven_core::circle::{CircleEngineState, CircleSelection, RelayType, CIRCLES_DB_FILENAME};
use haven_core::nostr::mls::storage::session_db_path;
use haven_core::nostr::mls::types::GroupId;
use haven_core::relay::dial_witness::DialWatch;
use nostr::prelude::{Event, Keys};
use upgrade_world::{
    carries, copy_tree, dialled_only_loopback, hold_time, install_keyring, Fix, Member, Relays,
    World, MEMBER_DIR, PEER_DIR, RELAY, SENTINEL_INBOX, SENTINEL_NAME, SENTINEL_PETNAME,
    TRANSCRIPT_FILE, WORLD_FILE,
};

/// The keyring is process-global, so every test here takes this for its body.
static KEYRING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const AFTER_UPDATE: Fix = Fix {
    latitude: 1.234_567,
    longitude: -2.345_678,
};

fn fixtures() -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/upgrade");
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(root)
        .expect("the upgrade fixtures")
        .map(|entry| entry.expect("entry").path())
        .filter(|path| path.join(WORLD_FILE).is_file())
        .collect();
    dirs.sort();
    dirs
}

/// The first 16 bytes of each store: a `SQLCipher` file's random salt, which
/// a store opened as new would not keep.
fn salts(dir: &Path) -> [[u8; 16]; 2] {
    [session_db_path(dir), dir.join(CIRCLES_DB_FILENAME)].map(|path| {
        let bytes = std::fs::read(&path).expect("a store the release wrote");
        assert!(
            !bytes.starts_with(b"SQLite format 3\0"),
            "a fixture store is not encrypted"
        );
        bytes[..16].try_into().expect("a store header")
    })
}

fn keys(secret_hex: &str) -> Keys {
    Keys::parse(secret_hex).expect("a fixture key")
}

/// Opens the fixture at `fixture` with this build and checks what the update
/// must keep and what the member must still be able to do.
#[allow(clippy::too_many_lines)]
async fn carries_on_after_the_update(fixture: &Path) {
    let world: World =
        serde_json::from_slice(&std::fs::read(fixture.join(WORLD_FILE)).expect("the world file"))
            .expect("the world");
    let transcript: Vec<Event> = serde_json::from_slice(
        &std::fs::read(fixture.join(TRANSCRIPT_FILE)).expect("the transcript"),
    )
    .expect("the transcript");
    let scratch = tempfile::TempDir::new().expect("scratch");
    copy_tree(fixture, scratch.path());
    let (member_dir, peer_dir) = (
        scratch.path().join(MEMBER_DIR),
        scratch.path().join(PEER_DIR),
    );
    let (member_keys, peer_keys) = (keys(&world.member_secret_hex), keys(&world.peer_secret_hex));
    let (member_hex, peer_hex) = (
        member_keys.public_key().to_hex(),
        peer_keys.public_key().to_hex(),
    );
    let group = GroupId::new(hex::decode(&world.mls_group_id_hex).expect("hex"));
    let nostr_group_id: [u8; 32] = hex::decode(&world.nostr_group_id_hex)
        .expect("hex")
        .try_into()
        .expect("32 bytes");
    install_keyring(&world.mls_key_hex);

    let salts_before = salts(&member_dir);
    let relays = Relays::default();
    let updated = Member::open(&member_dir, &member_keys, &world.circles_key_hex, &relays).await;
    let member = updated.circle();
    assert_eq!(
        salts(&member_dir),
        salts_before,
        "a store was re-created instead of opened"
    );
    assert!(
        member.storage_reset_acknowledged(),
        "the update ran the storage reset over a current store"
    );

    let circles = member.get_circles().expect("the circles are read");
    assert!(
        circles.len() == 1,
        "the circle list is not what the release left"
    );
    let circle = &circles[0];
    assert!(
        circle.circle.mls_group_id == group && circle.circle.nostr_group_id == nostr_group_id,
        "the stored circle is not the release's"
    );
    assert_eq!(
        circle.engine_state,
        CircleEngineState::Live,
        "the engine does not hold the circle live"
    );
    assert!(
        member.circle_selection().expect("the selection is read") == CircleSelection::NeverChosen,
        "a store written before a selection was kept does not read as never chosen"
    );
    member
        .set_circle_selection(Some(&group))
        .expect("the release's circle can be selected");
    assert!(
        member.circle_selection().expect("the selection is read")
            == CircleSelection::Circle(group.clone()),
        "the selection was not kept"
    );
    let mut listed: Vec<String> = circle.members.iter().map(|m| m.pubkey.clone()).collect();
    listed.sort();
    assert!(listed == world.roster_at_sync, "the listed members changed");
    assert!(
        updated.relays(&group) == [RELAY],
        "the circle's relay changed"
    );
    assert!(
        member
            .host()
            .read_groups(|groups| groups.epoch(&group))
            .expect("epoch")
            == world.epoch_at_sync,
        "the member's epoch changed"
    );
    assert!(
        member
            .snapshot_last_known_for_circle(&nostr_group_id, world.last_known_at)
            .expect("the last-known store is read")
            .iter()
            .any(|row| row.sender_pubkey == peer_hex
                && (row.latitude - world.last_known.latitude).abs() < 1e-9
                && (row.longitude - world.last_known.longitude).abs() < 1e-9),
        "the peer's last-known fix is gone"
    );
    assert!(
        member
            .get_contact(&peer_hex)
            .expect("contacts are read")
            .and_then(|contact| contact.display_name)
            .as_deref()
            == Some(SENTINEL_PETNAME),
        "the petname is gone"
    );
    assert!(
        member
            .get_profile(&member_hex)
            .expect("the profile is read")
            .and_then(|profile| profile.metadata.display_name().map(str::to_owned))
            .as_deref()
            == Some(SENTINEL_NAME),
        "the unsent profile edit is gone"
    );
    assert!(
        member
            .list_user_relays(RelayType::Inbox)
            .expect("relay preferences are read")
            .iter()
            .any(|relay| relay == SENTINEL_INBOX),
        "the added inbox relay is gone"
    );

    let [old_epoch, commit, new_epoch] =
        <[Event; 3]>::try_from(transcript).unwrap_or_else(|_| panic!("a three-event transcript"));
    assert!(
        carries(
            &updated.receive(&old_epoch).await,
            &world.third_pubkey,
            world.old_epoch_fix,
            world.epoch_at_sync
        ),
        "the location in the release's epoch did not decrypt"
    );
    let _ = updated.receive(&commit).await;
    assert!(
        updated.epoch(&group) == world.epoch_final,
        "the commit was not applied"
    );
    assert!(
        updated.roster(&group) == world.roster_final,
        "the removal did not take effect"
    );
    assert!(
        carries(
            &updated.receive(&new_epoch).await,
            &peer_hex,
            world.new_epoch_fix,
            world.epoch_final
        ),
        "the location in the new epoch did not decrypt"
    );

    let sealed = updated.send_fix(&group, AFTER_UPDATE, &[RELAY]).await;
    let peer_salts = salts(&peer_dir);
    let peer = Member::open(&peer_dir, &peer_keys, &world.circles_key_hex, &relays).await;
    assert_eq!(
        salts(&peer_dir),
        peer_salts,
        "a store was re-created instead of opened"
    );
    assert!(
        carries(
            &peer.receive(&sealed).await,
            &member_hex,
            AFTER_UPDATE,
            world.epoch_final
        ),
        "the founder's store did not read what the updated member sealed"
    );
}

#[tokio::test(start_paused = true)]
async fn every_released_fixture_opens_and_carries_on() {
    let _keyring = KEYRING.lock().await;
    let _time = hold_time();
    let watch = DialWatch::arm().unwrap_or_else(|_| panic!("one watch at a time"));
    let fixtures = fixtures();
    assert!(
        fixtures.iter().any(|dir| dir.ends_with("v0.1.19")),
        "the v0.1.19 fixture is missing"
    );
    for fixture in fixtures {
        carries_on_after_the_update(&fixture).await;
    }
    dialled_only_loopback(&watch);
}

#[tokio::test(start_paused = true)]
async fn a_world_this_build_makes_opens_and_carries_on() {
    let _keyring = KEYRING.lock().await;
    let _time = hold_time();
    let watch = DialWatch::arm().unwrap_or_else(|_| panic!("one watch at a time"));
    let out = tempfile::TempDir::new().expect("scratch");
    let fixture = out.path().join("head");
    upgrade_world::build(&fixture).await;
    carries_on_after_the_update(&fixture).await;
    dialled_only_loopback(&watch);
}
