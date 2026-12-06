//! The world an upgrade fixture holds, built through haven-core's public entry
//! points — the production store opener (`CircleManager::new`, keyed through
//! the keyring as the app keys it) and the fanout driver — and written out as
//! the app keeps it on disk.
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
//! cannot rot between releases. Nothing is dialled: the fanout transport is
//! scripted and accepts what it is sent.

#![allow(dead_code, clippy::expect_used, clippy::unwrap_used)]

use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::Mutex;

use haven_core::circle::{CircleConfig, CircleManager, MemberKeyPackage};
use haven_core::location::LocationMessage;
use haven_core::nostr::mls::types::{GroupId, LocationMessageResult};
use haven_core::relay::fanout::scripted::{not_resent, Answer, FixedClock, ScriptedFanout};
use haven_core::relay::fanout::{
    DriveMode, EvolutionStatus, LocationPublish, LocationSeal, Publishing, UnrecordedAnswer,
    UnrecordedPublisher, WallClock,
};
use haven_core::relay::maintenance::build_kp_maintenance_events;
use nostr::{Event, JsonUtil as _, Keys};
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
    CircleManager::new(dir, keys, Some(circles_key_hex)).expect("the stores open")
}

/// The publisher of what has no record: keeps every event and acknowledges it.
#[derive(Default)]
pub struct Outbox(Mutex<Vec<Event>>);

impl Outbox {
    fn taken(&self) -> Vec<Event> {
        std::mem::take(&mut self.0.lock().expect("outbox"))
    }
}

impl UnrecordedPublisher for Outbox {
    fn publish_unrecorded<'a>(
        &'a self,
        event: &'a Event,
        relays: &'a [String],
    ) -> Pin<Box<dyn Future<Output = Vec<UnrecordedAnswer>> + Send + 'a>> {
        self.0.lock().expect("outbox").push(event.clone());
        Box::pin(async move { UnrecordedAnswer::all(relays, true) })
    }

    fn publish_authenticated<'a>(
        &'a self,
        _signer: std::sync::Arc<haven_core::relay::nip42::Nip42Signer>,
        _event: &'a Event,
        _relay: &'a str,
    ) -> Pin<Box<dyn Future<Output = haven_core::relay::identity::AuthSendOutcome> + Send + 'a>>
    {
        not_resent()
    }
}

/// A scripted transport whose relays acknowledge everything.
pub fn accepting() -> ScriptedFanout {
    let transport = ScriptedFanout::default();
    for relay in [RELAY, INBOX] {
        transport.answer(relay, [Answer::Accepted]);
    }
    transport
}

pub fn driver<'a>(
    transport: &'a ScriptedFanout,
    outbox: &'a Outbox,
    mode: &'a DriveMode,
) -> Publishing<'a, ScriptedFanout> {
    Publishing {
        fanout: transport,
        publisher: outbox,
        clock: &WallClock,
        deadline_ms: None,
        mode,
    }
}

/// Seals `fix` for `group` as the foreground does and sends it once.
pub async fn send_fix(circle: &CircleManager, group: &GroupId, fix: Fix) -> Event {
    let (transport, outbox) = (accepting(), Outbox::default());
    let send = driver(&transport, &outbox, &DriveMode::Full);
    let LocationSeal::Sealed { event, .. } = send
        .seal_location(
            circle,
            group,
            &LocationMessage::new(fix.latitude, fix.longitude),
        )
        .await
        .expect("the location seals")
        .seal
    else {
        panic!("the location send was held");
    };
    assert!(matches!(
        send.publish_location(circle, &event).await,
        LocationPublish::Sent(_)
    ));
    *event
}

/// Takes `event` in as the poll plane does, on a clock reading the instant it
/// was made, and returns what it yielded.
///
/// A fixture's locations passed their NIP-40 `expiration` minutes after it was
/// written; the drive's clock, not the wall clock, is the "now" an ingest is
/// handed, so the fixture never ages for it.
pub async fn receive(circle: &CircleManager, event: &Event) -> Vec<LocationMessageResult> {
    let (transport, outbox) = (accepting(), Outbox::default());
    let made = FixedClock(event.created_at.as_secs() * 1000);
    Publishing {
        clock: &made,
        ..driver(&transport, &outbox, &DriveMode::FinishOnly)
    }
    .ingest_for_poll(circle, event)
    .await
    .expect("the event is taken in")
    .replayed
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

async fn key_package(circle: &CircleManager, keys: &Keys) -> MemberKeyPackage {
    let inbox = vec![INBOX.to_string()];
    MemberKeyPackage {
        key_package_event: build_kp_maintenance_events(circle.session(), keys, &inbox, None, None)
            .await
            .expect("a key package")
            .event,
        inbox_relays: inbox,
        nip65_relays: Vec::new(),
        nip65_write_relays: Vec::new(),
    }
}

async fn join(circle: &CircleManager, keys: &Keys, welcomes: &[Event]) {
    let me = keys.public_key().to_hex();
    let welcome = welcomes
        .iter()
        .find(|event| {
            event.tags.iter().any(|tag| {
                tag.as_slice().first().is_some_and(|name| name == "p")
                    && tag.as_slice().get(1) == Some(&me)
            })
        })
        .expect("a Welcome for the invitee");
    circle
        .process_gift_wrapped_invitation(keys, welcome)
        .await
        .expect("the invitation is held");
    circle
        .accept_invitation(&welcome.id)
        .await
        .expect("the invitee joins");
}

async fn roster(circle: &CircleManager, group: &GroupId) -> Vec<String> {
    let mut members = circle
        .session()
        .member_pubkeys(group)
        .await
        .expect("roster");
    members.sort();
    members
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

/// Copies every file of a closed member's data directory into `to`.
fn copy_stores(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("fixture directory");
    for entry in std::fs::read_dir(from).expect("data directory") {
        let entry = entry.expect("entry");
        if entry.file_type().expect("file type").is_file() {
            std::fs::copy(entry.path(), to.join(entry.file_name())).expect("copy a store");
        }
    }
}

/// Builds the world and writes it to `out`, which must not exist yet.
///
/// The receive of each commit waits out the engine's own convergence
/// deadline, as every receive plane does (tracker `T-CONVERGENCE-CLOCK`).
#[allow(clippy::too_many_lines)]
pub async fn build(out: &Path) -> World {
    assert!(!out.exists(), "the fixture directory already exists");
    install_keyring(MLS_KEY_HEX);
    let scratch = tempfile::TempDir::new().expect("scratch directory");
    let dir = |name: &str| scratch.path().join(name);
    let (peer_keys, member_keys, third_keys) =
        (Keys::generate(), Keys::generate(), Keys::generate());
    let peer = open(&dir(PEER_DIR), &peer_keys, CIRCLES_KEY_HEX);
    let member = open(&dir(MEMBER_DIR), &member_keys, CIRCLES_KEY_HEX);
    let third = open(&dir("third"), &third_keys, CIRCLES_KEY_HEX);
    let (member_hex, peer_hex) = (
        member_keys.public_key().to_hex(),
        peer_keys.public_key().to_hex(),
    );

    // The founding Welcome, accepted.
    let (transport, outbox) = (accepting(), Outbox::default());
    let created = driver(&transport, &outbox, &DriveMode::Full)
        .create_circle(
            &peer,
            &peer_keys,
            vec![key_package(&member, &member_keys).await],
            &CircleConfig::new("Upgrade fixture").with_relays(vec![RELAY.to_string()]),
        )
        .await
        .expect("the circle is created");
    assert!(
        created.welcomes_sent == 1,
        "the founding Welcome was left owed"
    );
    let group = created.circle.mls_group_id;
    join(&member, &member_keys, &outbox.taken()).await;

    // An Add commit of the third member, which the member takes in.
    let added = driver(&transport, &outbox, &DriveMode::Full)
        .add_members(&peer, &group, &[key_package(&third, &third_keys).await])
        .await
        .expect("the invite is made");
    assert_eq!(added.status, EvolutionStatus::Confirmed);
    assert!(added.welcomes_sent == 1, "the Add's Welcome was left owed");
    join(&third, &third_keys, &outbox.taken()).await;
    let [add] = <[_; 1]>::try_from(transport.calls()).unwrap_or_else(|_| panic!("one commit"));
    let add = Event::from_json(&add.payload).unwrap_or_else(|_| panic!("the commit"));
    let _ = receive(&member, &add).await;
    let epoch_at_sync = member.session().epoch(&group).await.expect("epoch");
    assert!(
        epoch_at_sync == peer.session().epoch(&group).await.expect("epoch"),
        "the member did not follow the Add"
    );
    assert!(
        roster(&member, &group).await.len() == 3,
        "the Add left the roster short"
    );

    // A location each way.
    let to_peer = send_fix(&member, &group, MEMBER_FIX).await;
    assert!(carries(
        &receive(&peer, &to_peer).await,
        &member_hex,
        MEMBER_FIX,
        epoch_at_sync
    ));
    let to_member = send_fix(&peer, &group, PEER_FIX).await;
    assert!(carries(
        &receive(&member, &to_member).await,
        &peer_hex,
        PEER_FIX,
        epoch_at_sync
    ));
    let last_known_at = to_member.created_at.as_secs().cast_signed();

    // Local-only state the update must keep: a petname, an unsent profile
    // edit and an added inbox relay.
    member
        .set_contact(&peer_hex, Some(SENTINEL_PETNAME), None)
        .expect("petname");
    member
        .stage_own_profile_edits(
            &member_hex,
            &haven_core::profile::PendingEdits {
                display_name: Some(SENTINEL_NAME.to_string()),
                ..haven_core::profile::PendingEdits::default()
            },
            last_known_at,
        )
        .expect("profile edit");
    member
        .seed_relay_defaults_if_unseeded()
        .expect("relay defaults");
    member
        .add_user_relay(
            SENTINEL_INBOX,
            haven_core::circle::relay_prefs::RelayType::Inbox,
        )
        .expect("inbox relay");
    let roster_at_sync = roster(&member, &group).await;
    let nostr_group_id = created.circle.nostr_group_id;
    drop(member);
    copy_stores(&dir(MEMBER_DIR), &out.join(MEMBER_DIR));

    // What the member has not seen: a location in its epoch, a commit that
    // removes the third member, and a location in the epoch after it.
    let old_epoch = send_fix(&third, &group, THIRD_FIX).await;
    assert!(carries(
        &receive(&peer, &old_epoch).await,
        &third_keys.public_key().to_hex(),
        THIRD_FIX,
        epoch_at_sync
    ));
    let removed = driver(&transport, &outbox, &DriveMode::Full)
        .remove_members(&peer, &group, &[third_keys.public_key().to_hex()])
        .await
        .expect("the removal is made");
    assert_eq!(removed.status, EvolutionStatus::Confirmed);
    let [removal] = <[_; 1]>::try_from(transport.calls()).unwrap_or_else(|_| panic!("one commit"));
    let removal = Event::from_json(&removal.payload).unwrap_or_else(|_| panic!("the commit"));
    let epoch_final = peer.session().epoch(&group).await.expect("epoch");
    assert!(epoch_final > epoch_at_sync, "the removal advanced no epoch");
    let new_epoch = send_fix(&peer, &group, PEER_NEW_EPOCH_FIX).await;
    let roster_final = roster(&peer, &group).await;
    drop((peer, third));
    copy_stores(&dir(PEER_DIR), &out.join(PEER_DIR));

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
