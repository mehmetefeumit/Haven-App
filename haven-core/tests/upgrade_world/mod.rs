//! The world an upgrade fixture holds, built through haven-core's public entry
//! points — the production store opener (`CircleManager::new`, keyed through
//! the keyring as the app keys it) and the driven circle calls — and written
//! out as the app keeps it on disk.
//!
//! Three members: the founder (the "peer") creates the circle with the
//! "member", then adds a third; locations go each way; the member's stores are
//! copied as they stand after that last sync. The third member then sends a
//! location, the founder removes the third member and sends a location in the
//! new epoch: those three events are the transcript the member has not yet
//! seen. The founder's stores are copied at the end.
//!
//! `examples/upgrade_fixture.rs` runs this to write a release's fixture from
//! that release's code; `upgrade_from_release_e2e` runs it against HEAD, so it
//! cannot rot between releases.
//!
//! The production opener takes no clock, and a fixture's events are long past,
//! so a member takes events in on a copy of its stores keyed for the opener
//! that does ([`Member`]). The circle names a relay that resolves nowhere: a
//! location is sealed for it and no relay takes it, and a commit is
//! acknowledged by a loopback relay put in that relay's place
//! ([`Member::acknowledged`]).

#![allow(dead_code, clippy::expect_used, clippy::unwrap_used)]

#[path = "../helpers/mod.rs"]
pub mod helpers;

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use cgka_traits::maintenance::{SystemWallClock, WallClock};
use haven_core::circle::{CircleConfig, CircleManager, MemberKeyPackage, CIRCLES_DB_FILENAME};
use haven_core::location::LocationMessage;
use haven_core::nostr::mls::storage::session_db_path;
use haven_core::nostr::mls::types::{GroupId, LocationMessageResult};
use haven_core::relay::dial_witness::DialWatch;
use haven_core::relay::fanout::{EvolutionStatus, LocationPublish, LocationSeal};
use haven_core::relay::runtime_transport::DriveMode;
use haven_core::relay::scripted_relay::ScriptedRelay;
use haven_core::relay::RelayManager;
use helpers::drive::{self, MemberClocks};
use helpers::stranded::mls_db;
use helpers::{create_key_package_event, joins, CircleMember};
use nostr::prelude::{Event, Keys, RelayUrl};
use serde::{Deserialize, Serialize};

/// The keyring entry the MLS store's key lives under, as the app names it.
pub const KEYRING_SERVICE: &str = "com.oblivioustech.haven";
pub const MLS_KEY_ID: &str = "mls.session.key.v2";
/// Fixed test keys: a fixture is throwaway state, and its stores are
/// encrypted exactly as the app encrypts them, so a change to the cipher
/// parameters is caught too.
const MLS_KEY_HEX: &str = "7a1e5c3b9d2f4a6810c2e4f6a8b0d2e4f6a8c0e2f4a6b8d0e2f4a6c8e0b2d4f6";
const CIRCLES_KEY_HEX: &str = "3c5e7a9b1d2f4e6a8c0b2d4f6e8a0c2b4d6f8e0a2c4b6d8f0e2a4c6b8d0f2e4a";

pub const RELAY: &str = "wss://relay.upgrade-fixture.example.com";
pub const INBOX: &str = "wss://inbox.upgrade-fixture.example.com";
pub const SENTINEL_INBOX: &str = "wss://sentinel-inbox.upgrade-fixture.example.com";
pub const SENTINEL_PETNAME: &str = "Upgrade Sentinel Petname";
pub const SENTINEL_NAME: &str = "Upgrade Sentinel Name";

pub const MEMBER_DIR: &str = "member";
pub const PEER_DIR: &str = "peer";
pub const WORLD_FILE: &str = "world.json";
pub const TRANSCRIPT_FILE: &str = "transcript.json";

/// One location fix.
#[derive(Serialize, Deserialize, Clone, Copy)]
pub struct Fix {
    pub latitude: f64,
    pub longitude: f64,
}

/// The public parameters a later build needs to check the fixture.
#[derive(Serialize, Deserialize)]
pub struct World {
    pub mls_key_hex: String,
    pub circles_key_hex: String,
    pub member_secret_hex: String,
    pub peer_secret_hex: String,
    pub third_pubkey: String,
    pub mls_group_id_hex: String,
    pub nostr_group_id_hex: String,
    pub epoch_at_sync: u64,
    pub epoch_final: u64,
    pub roster_at_sync: Vec<String>,
    pub roster_final: Vec<String>,
    /// The peer's fix the member stored before its stores were copied, and
    /// the unix second it was sealed at (its last-known row lives a day).
    pub last_known: Fix,
    pub last_known_at: i64,
    /// What the transcript's two locations carry: the third member's in the
    /// epoch the member stands on, the peer's in the next.
    pub old_epoch_fix: Fix,
    pub new_epoch_fix: Fix,
}

const MEMBER_FIX: Fix = Fix {
    latitude: 12.345_678,
    longitude: 23.456_789,
};
const PEER_FIX: Fix = Fix {
    latitude: 34.567_891,
    longitude: 45.678_912,
};
const THIRD_FIX: Fix = Fix {
    latitude: -56.789_123,
    longitude: 67.891_234,
};
const PEER_NEW_EPOCH_FIX: Fix = Fix {
    latitude: -78.912_345,
    longitude: -89.123_456,
};

/// Installs an in-memory keyring holding the MLS store key `mls_key_hex`, so
/// the production opener reads it instead of minting one.
pub fn install_keyring(mls_key_hex: &str) {
    keyring_core::set_default_store(
        keyring_core::mock::Store::new().expect("mock store creation never fails"),
    );
    keyring_core::Entry::new(KEYRING_SERVICE, MLS_KEY_ID)
        .expect("keyring entry")
        .set_secret(&hex::decode(mls_key_hex).unwrap_or_else(|_| panic!("hex key")))
        .expect("plant the MLS store key");
}

/// Opens a member's stores the way the app does.
pub fn open(dir: &Path, keys: &Keys, circles_key_hex: &str) -> CircleManager {
    CircleManager::new(dir, keys, Some(circles_key_hex), Arc::default()).expect("the stores open")
}

/// A member's wall clock: its clocks', or an instant it is made to read.
struct Wall {
    clocks: Arc<MemberClocks>,
    /// Zero while it reads `clocks`.
    held_ms: AtomicU64,
}

impl WallClock for Wall {
    fn now(&self) -> cgka_traits::Timestamp {
        cgka_traits::Timestamp(self.now_ms() / 1000)
    }

    fn now_ms(&self) -> u64 {
        match self.held_ms.load(Ordering::SeqCst) {
            0 => WallClock::now_ms(&*self.clocks),
            held => held,
        }
    }
}

/// A member on clocks the caller sets, over a copy of the stores the app's
/// opener left.
///
/// Only the keys differ from the app's stores: the opener that takes clocks
/// takes the test keys.
pub struct Member {
    pub on_clocks: CircleMember,
    wall: Arc<Wall>,
    mls_key_hex: String,
    circles_key_hex: String,
}

impl Member {
    /// The member whose stores are closed in `dir`, which is left as it is.
    pub fn over(dir: &Path, keys: &Keys, mls_key_hex: &str, circles_key_hex: &str) -> Self {
        let own = tempfile::TempDir::new().expect("a member's directory");
        copy_tree(dir, own.path());
        rekey_session(own.path(), &passphrase(mls_key_hex), &test_key());
        rekey_circles(own.path(), Some(&raw(circles_key_hex)), None);
        let clocks = MemberClocks::held();
        let wall = Arc::new(Wall {
            clocks: Arc::clone(&clocks),
            held_ms: AtomicU64::new(0),
        });
        let mut options = clocks.options();
        options.wall = Arc::clone(&wall) as Arc<dyn WallClock>;
        let circle = CircleManager::new_on_clocks_for_test(
            own.path(),
            keys,
            Arc::new(RelayManager::new()),
            Arc::default(),
            options,
        )
        .expect("the stores open on the member's clocks");
        Self {
            on_clocks: CircleMember {
                circle: Arc::new(circle),
                keys: keys.clone(),
                dir: own,
                clocks,
            },
            wall,
            mls_key_hex: mls_key_hex.to_owned(),
            circles_key_hex: circles_key_hex.to_owned(),
        }
    }

    /// A new member, whose stores the app's opener made in `dir`.
    fn new(dir: &Path, keys: &Keys) -> Self {
        drop(open(dir, keys, CIRCLES_KEY_HEX));
        Self::over(dir, keys, MLS_KEY_HEX, CIRCLES_KEY_HEX)
    }

    /// Closes the member and leaves its stores in `out`, in place of what was
    /// there, as the app's opener reads them.
    pub fn close_into(self, out: &Path) {
        let closed = self.on_clocks.closed();
        let own = closed.dir.path();
        rekey_session(own, &test_key(), &passphrase(&self.mls_key_hex));
        rekey_circles(own, None, Some(&raw(&self.circles_key_hex)));
        if out.exists() {
            std::fs::remove_dir_all(out).expect("the old stores go");
        }
        copy_tree(own, out);
    }

    pub fn circle(&self) -> &CircleManager {
        &self.on_clocks.circle
    }

    pub fn epoch(&self, group: &GroupId) -> u64 {
        drive::epoch(&self.on_clocks, group)
    }

    /// The circle's members, sorted.
    pub fn roster(&self, group: &GroupId) -> Vec<String> {
        let mut members = drive::roster(&self.on_clocks, group);
        members.sort();
        members
    }

    /// The circle's relays, sorted.
    pub fn relays(&self, group: &GroupId) -> Vec<String> {
        let mut relays = self
            .circle()
            .get_circles()
            .expect("the circles are read")
            .into_iter()
            .find(|listed| listed.circle.mls_group_id == *group)
            .map(|listed| listed.circle.relays)
            .unwrap_or_default();
        relays.sort();
        relays
    }

    /// Seals `fix` for `group` as the foreground does, and tries its relay
    /// once. Dated now, whatever the member's clocks were stepped by: the
    /// other side reads no clock of this one's.
    ///
    /// The circle's relay resolves nowhere, so the one answer a send of it
    /// can have is that it was not reached.
    pub async fn send_fix(&self, group: &GroupId, fix: Fix) -> Event {
        let circle = self.circle();
        self.wall
            .held_ms
            .store(SystemWallClock.now_ms(), Ordering::SeqCst);
        let sealed = circle
            .seal_location_driven(
                group,
                &LocationMessage::new(fix.latitude, fix.longitude),
                DriveMode::Full,
                // Nothing has ended this member's sends.
                0,
            )
            .await
            .expect("the location seals")
            .seal;
        self.wall.held_ms.store(0, Ordering::SeqCst);
        let LocationSeal::Sealed {
            event: Some(event),
            publish,
            ..
        } = sealed
        else {
            panic!("the location send was held");
        };
        assert!(
            matches!(publish, LocationPublish::Unreachable),
            "the location was not offered to the circle's relay"
        );
        *event
    }

    /// Takes `event` in as the poll plane does, on a clock reading the instant
    /// it was made, lets the circle settle, and returns what both yielded.
    ///
    /// A fixture's locations passed their NIP-40 `expiration` minutes after it
    /// was written; the member's clock, not the system's, is the "now" an
    /// ingest is handed, so the fixture never ages for it.
    pub async fn receive(&self, group: &GroupId, event: &Event) -> Vec<LocationMessageResult> {
        self.wall
            .held_ms
            .store(event.created_at.as_secs() * 1000, Ordering::SeqCst);
        let handed = drive::takes_in(&self.on_clocks, group, std::slice::from_ref(event)).await;
        self.wall.held_ms.store(0, Ordering::SeqCst);
        handed
    }

    /// Drives the member as the app in front does until a relay acknowledges
    /// the commit it owes `group`, staged already or falling due as its clocks
    /// are stepped, and returns that commit as the relay was sent it.
    ///
    /// The relay is a loopback one. The bytes, the record they are sent from
    /// and the confirmation are the product's; only the address written in
    /// that record is this test's.
    pub async fn acknowledged(&self, group: &GroupId) -> Event {
        let (member, relay) = (&self.on_clocks, ScriptedRelay::start());
        let before = self.epoch(group);
        // A drive also publishes the account's KeyPackage: to this relay,
        // never to the lists the stores hold.
        let own = [relay.url().to_owned()];
        let _ = create_key_package_event(member.host(), &member.keys, &own).await;
        member.host().mark_caught_up(group);
        // Each drive takes what is owed one phase further.
        for _ in 0..12 {
            readdress_commit(member, relay.url());
            member.clocks.advance(Duration::from_mins(5));
            let _ = member
                .circle
                .drive_foreground(self.wall.now_ms())
                .await
                .expect("the drive runs");
            if self.epoch(group) > before {
                break;
            }
        }
        // One whose `OK` was not read in time is sent again, the same bytes.
        let mut sent = drive::group_messages(&relay);
        sent.dedup_by_key(|event| event.id);
        let [commit] = <[Event; 1]>::try_from(sent)
            .unwrap_or_else(|_| panic!("other than one commit was sent"));
        assert!(
            self.epoch(group) == before + 1 && drive::staged(member, group).await.is_none(),
            "the acknowledged commit was not confirmed"
        );
        commit
    }
}

/// Puts `url` in place of the one relay each stored send of `member` names.
/// MDK refuses a changed address through its own API, so the row is written.
fn readdress_commit(member: &CircleMember, url: &str) {
    haven_core::sqlcipher_init::ensure().expect("SQLite initialises");
    let (path, _) = mls_db(member.dir.path());
    let store = rusqlite::Connection::open(path).expect("the store opens");
    let run = |sql: &str| {
        store
            .execute_batch(sql)
            .unwrap_or_else(|_| panic!("the send is readdressed"));
    };
    run(&format!("PRAGMA key = {};", test_key()));
    run(&format!(
        "UPDATE cgka_outbound_fanout SET record = CAST(json_set(
             CAST(record AS TEXT), '$.request.target.Group.endpoints[0]', '{url}') AS BLOB)
         WHERE json_extract(CAST(record AS TEXT), '$.request.target.Group.endpoints[0]')
             IS NOT NULL;"
    ));
}

/// A raw `SQLCipher` key, as `PRAGMA key` takes one.
fn raw(key_hex: &str) -> String {
    format!("\"x'{key_hex}'\"")
}

/// The MLS store's key as the app gives it: the keyring's bytes as a hex
/// passphrase.
fn passphrase(key_hex: &str) -> String {
    format!("'{key_hex}'")
}

fn test_key() -> String {
    let key = haven_core::nostr::mls::StorageConfig::test_sqlcipher_key().expect("the test key");
    format!("\"{}\"", key.as_secret_str())
}

/// Moves the MLS store in `dir` from one key to another.
fn rekey_session(dir: &Path, from: &str, to: &str) {
    haven_core::sqlcipher_init::ensure().expect("SQLite initialises");
    rusqlite::Connection::open(session_db_path(dir))
        .expect("the MLS store opens")
        .execute_batch(&format!(
            "PRAGMA key = {from}; PRAGMA journal_mode = DELETE; PRAGMA rekey = {to};"
        ))
        .unwrap_or_else(|_| panic!("the MLS store is rekeyed"));
}

/// Moves the circle store in `dir` from one key to another, `None` being
/// plaintext, which `PRAGMA rekey` neither reads nor writes.
fn rekey_circles(dir: &Path, from: Option<&str>, to: Option<&str>) {
    haven_core::sqlcipher_init::ensure().expect("SQLite initialises");
    let (path, moved) = (dir.join(CIRCLES_DB_FILENAME), dir.join("moved.db"));
    let store = rusqlite::Connection::open(&path).expect("the circle store opens");
    let keyed = from.map_or_else(String::new, |key| format!("PRAGMA key = {key};"));
    let to = to.unwrap_or("''");
    let failed = |_| panic!("the circle store is rekeyed");
    store
        .execute_batch(&format!(
            "{keyed} PRAGMA journal_mode = DELETE; ATTACH '{}' AS moved KEY {to};
             SELECT sqlcipher_export('moved');",
            moved.display()
        ))
        .unwrap_or_else(failed);
    let version: i64 = store
        .query_row("PRAGMA main.user_version", [], |row| row.get(0))
        .unwrap_or_else(|_| panic!("the circle store's version is read"));
    store
        .execute_batch(&format!(
            "PRAGMA moved.user_version = {version}; DETACH moved;"
        ))
        .unwrap_or_else(failed);
    drop(store);
    std::fs::rename(moved, path).expect("the circle store is replaced");
}

/// Fails if anything dialled since `watch` was armed is neither loopback nor
/// under the name reserved for examples.
pub fn dialled_no_real_relay(watch: &DialWatch) {
    assert!(
        watch
            .dials()
            .iter()
            .all(|url| RelayUrl::parse(url).is_ok_and(|url| {
                let host = url.host().map(|host| host.to_string()).unwrap_or_default();
                host == "127.0.0.1" || host.ends_with(".example.com")
            })),
        "a relay outside this test's world was dialled"
    );
}

/// Whether `results` carry a location `sender` sealed at `fix`, at `epoch`.
pub fn carries(results: &[LocationMessageResult], sender: &str, fix: Fix, epoch: u64) -> bool {
    results.iter().any(|result| match result {
        LocationMessageResult::Location {
            sender_pubkey,
            content,
            epoch: at,
            ..
        } => {
            // A decode error quotes the fix it could not read (Security Rule 15).
            LocationMessage::from_string(content).is_ok_and(|message| {
                sender_pubkey == sender
                    && *at == epoch
                    && (message.latitude - fix.latitude).abs() < 1e-9
                    && (message.longitude - fix.longitude).abs() < 1e-9
            })
        }
        _ => false,
    })
}

async fn key_package(member: &Member) -> MemberKeyPackage {
    let inbox = vec![INBOX.to_string()];
    let CircleMember { circle, keys, .. } = &member.on_clocks;
    MemberKeyPackage {
        key_package_event: create_key_package_event(circle.host(), keys, &inbox).await,
        inbox_relays: inbox,
        nip65_relays: Vec::new(),
        nip65_write_relays: Vec::new(),
    }
}

/// Copies the tree at `from` into `to`.
pub fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("directory");
    for entry in std::fs::read_dir(from).expect("fixture") {
        let entry = entry.expect("entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("file type").is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).expect("copy");
        }
    }
}

/// Builds the world and writes it to `out`, which must not exist yet.
#[allow(clippy::too_many_lines)]
pub async fn build(out: &Path) -> World {
    assert!(!out.exists(), "the fixture directory already exists");
    install_keyring(MLS_KEY_HEX);
    let scratch = tempfile::TempDir::new().expect("scratch directory");
    let dir = |name: &str| scratch.path().join(name);
    let (peer_keys, member_keys, third_keys) =
        (Keys::generate(), Keys::generate(), Keys::generate());
    let peer = Member::new(&dir(PEER_DIR), &peer_keys);
    let member = Member::new(&dir(MEMBER_DIR), &member_keys);
    let third = Member::new(&dir("third"), &third_keys);
    let (member_hex, peer_hex) = (
        member_keys.public_key().to_hex(),
        peer_keys.public_key().to_hex(),
    );

    // The founding Welcome, accepted.
    let created = peer
        .circle()
        .create_circle(
            &peer_keys,
            vec![key_package(&member).await],
            &CircleConfig::new("Upgrade fixture").with_relays(vec![RELAY.to_string()]),
        )
        .await
        .expect("the circle is created");
    let [founding] = created.welcome_events.as_slice() else {
        panic!("the founding Welcome was left owed");
    };
    let group = created.circle.mls_group_id;
    joins(&member.on_clocks, &founding.event).await;

    // An Add commit of the third member, which the member takes in.
    let founded_at = peer.epoch(&group);
    let (add, welcomes) = peer
        .circle()
        .add_members_for_test(&group, &[key_package(&third).await])
        .await
        .expect("the invite is made");
    let [welcome] = welcomes.as_slice() else {
        panic!("the Add's Welcome was left owed");
    };
    joins(&third.on_clocks, welcome).await;
    let _ = member.receive(&group, &add).await;
    let epoch_at_sync = member.epoch(&group);
    assert!(
        peer.epoch(&group) == founded_at + 1,
        "the invite was not confirmed"
    );
    assert!(
        epoch_at_sync == peer.epoch(&group),
        "the member did not follow the Add"
    );
    assert!(
        member.roster(&group).len() == 3,
        "the Add left the roster short"
    );

    // A location each way.
    let to_peer = member.send_fix(&group, MEMBER_FIX).await;
    assert!(carries(
        &peer.receive(&group, &to_peer).await,
        &member_hex,
        MEMBER_FIX,
        epoch_at_sync
    ));
    let to_member = peer.send_fix(&group, PEER_FIX).await;
    assert!(carries(
        &member.receive(&group, &to_member).await,
        &peer_hex,
        PEER_FIX,
        epoch_at_sync
    ));
    let last_known_at = to_member.created_at.as_secs().cast_signed();

    // Local-only state the update must keep: a petname, an unsent profile
    // edit and an added inbox relay.
    let kept = member.circle();
    kept.set_contact(&peer_hex, Some(SENTINEL_PETNAME), None)
        .expect("petname");
    kept.stage_own_profile_edits(
        &member_hex,
        &haven_core::profile::PendingEdits {
            display_name: Some(SENTINEL_NAME.to_string()),
            ..haven_core::profile::PendingEdits::default()
        },
        last_known_at,
    )
    .expect("profile edit");
    kept.seed_relay_defaults_if_unseeded()
        .expect("relay defaults");
    kept.add_user_relay(
        SENTINEL_INBOX,
        haven_core::circle::relay_prefs::RelayType::Inbox,
    )
    .expect("inbox relay");
    let roster_at_sync = member.roster(&group);
    let nostr_group_id = created.circle.nostr_group_id;
    member.close_into(&out.join(MEMBER_DIR));

    // What the member has not seen: a location in its epoch, a commit that
    // removes the third member, and a location in the epoch after it.
    let old_epoch = third.send_fix(&group, THIRD_FIX).await;
    assert!(carries(
        &peer.receive(&group, &old_epoch).await,
        &third_keys.public_key().to_hex(),
        THIRD_FIX,
        epoch_at_sync
    ));
    let removed = peer
        .circle()
        .remove_members_driven(&group, &[third_keys.public_key().to_hex()])
        .await
        .expect("the removal is made");
    assert_eq!(
        removed.status,
        EvolutionStatus::Unresolved,
        "no relay was there to answer"
    );
    let removal = peer.acknowledged(&group).await;
    let epoch_final = peer.epoch(&group);
    assert!(epoch_final > epoch_at_sync, "the removal advanced no epoch");
    let new_epoch = peer.send_fix(&group, PEER_NEW_EPOCH_FIX).await;
    let roster_final = peer.roster(&group);
    drop(third);
    peer.close_into(&out.join(PEER_DIR));

    let transcript = serde_json::to_string_pretty(&[old_epoch, removal, new_epoch]).expect("json");
    std::fs::write(out.join(TRANSCRIPT_FILE), transcript).expect("write the transcript");
    let world = World {
        mls_key_hex: MLS_KEY_HEX.to_string(),
        circles_key_hex: CIRCLES_KEY_HEX.to_string(),
        member_secret_hex: member_keys.secret_key().to_secret_hex(),
        peer_secret_hex: peer_keys.secret_key().to_secret_hex(),
        third_pubkey: third_keys.public_key().to_hex(),
        mls_group_id_hex: hex::encode(group.as_slice()),
        nostr_group_id_hex: hex::encode(nostr_group_id),
        epoch_at_sync,
        epoch_final,
        roster_at_sync,
        roster_final,
        last_known: PEER_FIX,
        last_known_at,
        old_epoch_fix: THIRD_FIX,
        new_epoch_fix: PEER_NEW_EPOCH_FIX,
    };
    std::fs::write(
        out.join(WORLD_FILE),
        serde_json::to_string_pretty(&world).expect("json"),
    )
    .expect("write the world");
    world
}
