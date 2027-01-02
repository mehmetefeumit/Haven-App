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
//! Every member is opened through the app's own open, with clocks and a relay
//! map a test sets ([`Member::open`]): a fixture's events are long past, so a
//! member takes each in at the instant it was made, and each relay the stores
//! name is a loopback relay of this process ([`Relays`]), which takes what the
//! product sends to that address and nothing else.
//!
//! The runtime's clock is paused and held still ([`hold_time`]), so no wait
//! for a relay's answer depends on how fast the machine is.

#![allow(dead_code, clippy::expect_used, clippy::unwrap_used)]

#[path = "../helpers/mod.rs"]
pub mod helpers;

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cgka_traits::maintenance::{SystemWallClock, WallClock};
use haven_core::circle::{CircleConfig, CircleManager, MemberKeyPackage};
use haven_core::location::LocationMessage;
use haven_core::nostr::mls::types::{GroupId, LocationMessageResult};
use haven_core::relay::dial_witness::DialWatch;
use haven_core::relay::fanout::{EvolutionStatus, LocationPublish, LocationSeal};
use haven_core::relay::runtime_transport::DriveMode;
use haven_core::relay::scripted_relay::ScriptedRelay;
use haven_core::test_seams::RelayMap;
use helpers::create_key_package_event;
use helpers::drive::MemberClocks;
use nostr::prelude::{Event, Keys, Kind, RelayUrl};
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

/// Holds the runtime's paused clock still until the answer is dropped. The
/// sockets are real: a clock that ran ahead of them would end every wait for a
/// relay at once. Tokio does not advance a paused clock while a blocking task
/// is outstanding.
#[must_use]
pub fn hold_time() -> impl Sized {
    let (release, held) = std::sync::mpsc::channel::<()>();
    tokio::task::spawn_blocking(move || {
        let _ = held.recv();
    });
    release
}

/// The relays a world names, each a loopback relay of its own that starts when
/// it is first sent to.
#[derive(Clone, Default)]
pub struct Relays(Arc<Mutex<BTreeMap<String, Taken>>>);

/// One of them, and how many of its events were asked about already.
struct Taken {
    relay: ScriptedRelay,
    seen: usize,
}

impl Relays {
    fn map(&self) -> RelayMap {
        let relays = self.clone();
        Arc::new(move |named| {
            // A parsed relay URL is spelled with its root path.
            let named = named.trim_end_matches('/').to_owned();
            let mut held = relays.0.lock().expect("the relays");
            let taken = held.entry(named).or_insert_with(|| Taken {
                relay: ScriptedRelay::start(),
                seen: 0,
            });
            let url = taken.relay.url().to_owned();
            drop(held);
            url
        })
    }

    /// What was sent since this was last asked, with the address it was sent
    /// to by.
    fn sent(&self) -> Vec<(String, Event)> {
        let mut sent = Vec::new();
        for (named, taken) in self.0.lock().expect("the relays").iter_mut() {
            let all = taken.relay.published();
            sent.extend(
                all[taken.seen..]
                    .iter()
                    .map(|event| (named.clone(), event.clone())),
            );
            taken.seen = all.len();
        }
        sent
    }
}

/// The one event of `kind` in `sent`, which went once to each of `named` and
/// to no other relay.
fn the_one<'a>(sent: &'a [(String, Event)], kind: Kind, named: &[impl AsRef<str>]) -> &'a Event {
    let sent: Vec<_> = sent
        .iter()
        .filter(|(_, event)| event.kind == kind)
        .collect();
    let mut named: Vec<&str> = named.iter().map(AsRef::as_ref).collect();
    named.sort_unstable();
    assert!(
        sent.iter().map(|(at, _)| at.as_str()).eq(named),
        "an event did not go once to each relay it is for, and to no other"
    );
    let (_, event) = sent.first().expect("a relay it is for");
    assert!(
        sent.iter().all(|(_, other)| other == event),
        "its relays were sent different events"
    );
    event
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

/// A member, its stores open as the app opens them.
pub struct Member {
    circle: CircleManager,
    keys: Keys,
    clocks: Arc<MemberClocks>,
    wall: Arc<Wall>,
    relays: Relays,
}

impl Member {
    /// Opens the stores in `dir` in place, on clocks of the member's own,
    /// sending to `relays`.
    pub async fn open(dir: &Path, keys: &Keys, circles_key_hex: &str, relays: &Relays) -> Self {
        let clocks = MemberClocks::held();
        let wall = Arc::new(Wall {
            clocks: Arc::clone(&clocks),
            held_ms: AtomicU64::new(0),
        });
        let mut options = clocks.options();
        options.wall = Arc::clone(&wall) as Arc<dyn WallClock>;
        options.relay_map = Some(relays.map());
        let circle = CircleManager::new_as_shipped_for_test(
            dir,
            keys,
            Some(circles_key_hex),
            Arc::default(),
            options,
        )
        .expect("the stores open");
        // A session whose first-open pass did not finish still opens, for
        // reads: it would show every circle and receive and send nothing.
        assert!(
            circle.host().session_held().is_none()
                && circle.host().receive(DriveMode::FinishOnly).await.is_ok(),
            "the open left the session held"
        );
        Self {
            circle,
            keys: keys.clone(),
            clocks,
            wall,
            relays: relays.clone(),
        }
    }

    pub const fn circle(&self) -> &CircleManager {
        &self.circle
    }

    pub fn epoch(&self, group: &GroupId) -> u64 {
        self.circle
            .host()
            .read_groups(|groups| groups.epoch(group))
            .expect("the epoch is read")
    }

    /// The circle's members, sorted.
    pub fn roster(&self, group: &GroupId) -> Vec<String> {
        let mut members = self
            .circle
            .host()
            .read_groups(|groups| groups.member_pubkeys(group))
            .expect("the roster is read");
        members.sort();
        members
    }

    /// The circle's relays, sorted.
    pub fn relays(&self, group: &GroupId) -> Vec<String> {
        let mut relays = self
            .circle
            .get_circles()
            .expect("the circles are read")
            .into_iter()
            .find(|listed| listed.circle.mls_group_id == *group)
            .map(|listed| listed.circle.relays)
            .unwrap_or_default();
        relays.sort();
        relays
    }

    /// Seals `fix` for `group` as the foreground does and returns it as the
    /// relays `to` hold it: a relay acknowledged it, and it went once to each
    /// of `to` and nowhere else. Dated now, whatever the member's clocks were
    /// stepped by: the other side reads no clock of this one's.
    pub async fn send_fix(
        &self,
        group: &GroupId,
        fix: Fix,
        to: &[impl AsRef<str> + Sync],
    ) -> Event {
        self.wall
            .held_ms
            .store(SystemWallClock.now_ms(), Ordering::SeqCst);
        let sealed = self
            .circle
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
            matches!(publish, LocationPublish::Accepted),
            "no relay of the circle acknowledged the location"
        );
        let sent = self.relays.sent();
        let taken = the_one(&sent, Kind::MlsGroupMessage, to);
        assert!(*taken == *event, "the relay was sent another event");
        taken.clone()
    }

    /// Takes `event` in as the poll plane does, on a clock reading the instant
    /// it was made, lets the circle settle, and returns what both yielded.
    ///
    /// A fixture's locations passed their NIP-40 `expiration` minutes after it
    /// was written; the member's clock, not the system's, is the "now" an
    /// ingest is handed, so the fixture never ages for it.
    pub async fn receive(&self, event: &Event) -> Vec<LocationMessageResult> {
        self.wall
            .held_ms
            .store(event.created_at.as_secs() * 1000, Ordering::SeqCst);
        let settled = self
            .circle
            .ingest_and_settle_for_test(event, || self.clocks.pass_the_window())
            .await
            .expect("the event is taken in");
        self.wall.held_ms.store(0, Ordering::SeqCst);
        assert!(!settled.errored, "the circle's advance was refused");
        settled.replayed
    }

    /// Drives the member as the app in front does, its clocks stepped, until
    /// the commit it owes `group` is made and confirmed, and returns that
    /// commit as the relays `to` hold it.
    pub async fn acknowledged(&self, group: &GroupId, to: &[impl AsRef<str> + Sync]) -> Event {
        let before = self.epoch(group);
        self.circle.host().mark_caught_up(group);
        // Each drive takes what is owed one phase further.
        for _ in 0..12 {
            self.clocks.advance(Duration::from_mins(5));
            let _ = self
                .circle
                .drive_foreground(self.wall.now_ms())
                .await
                .expect("the drive runs");
            if self.epoch(group) > before {
                break;
            }
        }
        assert!(
            self.epoch(group) == before + 1,
            "one commit was not confirmed"
        );
        the_one(&self.relays.sent(), Kind::MlsGroupMessage, to).clone()
    }

    /// Moves the circle onto `onto`: whether a relay acknowledged the commit,
    /// and the commit as the circle's relays were sent it.
    pub async fn change_relays(&self, group: &GroupId, onto: &[String]) -> (bool, Event) {
        let before = self.relays(group);
        let made = self
            .circle
            .update_circle_relays_driven(group, onto)
            .await
            .expect("the relay change is made");
        let commit = the_one(&self.relays.sent(), Kind::MlsGroupMessage, &before).clone();
        (made.status == EvolutionStatus::Confirmed, commit)
    }

    /// Accepts the invitation `welcome` carries.
    async fn joins(&self, welcome: &Event) {
        self.circle
            .process_gift_wrapped_invitation(&self.keys, welcome)
            .await
            .expect("the invitation is held");
        self.circle
            .accept_invitation(&welcome.id)
            .await
            .expect("the invitee joins");
    }
}

/// Fails if anything dialled since `watch` was armed is not loopback.
pub fn dialled_only_loopback(watch: &DialWatch) {
    assert!(
        watch
            .dials()
            .iter()
            .all(|url| RelayUrl::parse(url).is_ok_and(|url| url
                .host()
                .is_some_and(|host| host.to_string() == "127.0.0.1"))),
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
    MemberKeyPackage {
        key_package_event: create_key_package_event(member.circle.host(), &member.keys, &inbox)
            .await,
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
    let relays = Relays::default();
    let peer = Member::open(&dir(PEER_DIR), &peer_keys, CIRCLES_KEY_HEX, &relays).await;
    let member = Member::open(&dir(MEMBER_DIR), &member_keys, CIRCLES_KEY_HEX, &relays).await;
    let third = Member::open(&dir("third"), &third_keys, CIRCLES_KEY_HEX, &relays).await;
    let (member_hex, peer_hex) = (
        member_keys.public_key().to_hex(),
        peer_keys.public_key().to_hex(),
    );

    // The founding Welcome, accepted.
    let created = peer
        .circle()
        .create_circle_driven(
            &[key_package(&member).await],
            &CircleConfig::new("Upgrade fixture").with_relays(vec![RELAY.to_string()]),
        )
        .await
        .expect("the circle is created");
    assert!(
        created.outcome.welcomes_sent == 1,
        "the founding Welcome was left owed"
    );
    let group = created.circle.mls_group_id;
    member
        .joins(the_one(&relays.sent(), Kind::GiftWrap, &[INBOX]))
        .await;

    // An Add commit of the third member, which the member takes in.
    let added = peer
        .circle()
        .add_members_driven(&group, &[key_package(&third).await])
        .await
        .expect("the invite is made");
    assert_eq!(added.status, EvolutionStatus::Confirmed);
    assert!(added.welcomes_sent == 1, "the Add's Welcome was left owed");
    let sent = relays.sent();
    third.joins(the_one(&sent, Kind::GiftWrap, &[INBOX])).await;
    let _ = member
        .receive(the_one(&sent, Kind::MlsGroupMessage, &[RELAY]))
        .await;
    let epoch_at_sync = member.epoch(&group);
    assert!(
        epoch_at_sync == peer.epoch(&group),
        "the member did not follow the Add"
    );
    assert!(
        member.roster(&group).len() == 3,
        "the Add left the roster short"
    );

    // A location each way.
    let to_peer = member.send_fix(&group, MEMBER_FIX, &[RELAY]).await;
    assert!(carries(
        &peer.receive(&to_peer).await,
        &member_hex,
        MEMBER_FIX,
        epoch_at_sync
    ));
    let to_member = peer.send_fix(&group, PEER_FIX, &[RELAY]).await;
    assert!(carries(
        &member.receive(&to_member).await,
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
    drop(member);
    copy_tree(&dir(MEMBER_DIR), &out.join(MEMBER_DIR));

    // What the member has not seen: a location in its epoch, a commit that
    // removes the third member, and a location in the epoch after it.
    let old_epoch = third.send_fix(&group, THIRD_FIX, &[RELAY]).await;
    assert!(carries(
        &peer.receive(&old_epoch).await,
        &third_keys.public_key().to_hex(),
        THIRD_FIX,
        epoch_at_sync
    ));
    let removed = peer
        .circle()
        .remove_members_driven(&group, &[third_keys.public_key().to_hex()])
        .await
        .expect("the removal is made");
    assert_eq!(removed.status, EvolutionStatus::Confirmed);
    let removal = the_one(&relays.sent(), Kind::MlsGroupMessage, &[RELAY]).clone();
    let epoch_final = peer.epoch(&group);
    assert!(epoch_final > epoch_at_sync, "the removal advanced no epoch");
    let new_epoch = peer.send_fix(&group, PEER_NEW_EPOCH_FIX, &[RELAY]).await;
    let roster_final = peer.roster(&group);
    drop((peer, third));
    copy_tree(&dir(PEER_DIR), &out.join(PEER_DIR));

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
