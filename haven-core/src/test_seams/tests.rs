use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use cgka_engine::ManualConvergenceClock;
use cgka_traits::ingest::{IngestOutcome, InputRejectionCategory};
use nostr::prelude::{Keys, Kind};
use nostr_sdk::local_relay::LocalRelay;
use storage_sqlite::SqlCipherKey;
use tokio::sync::broadcast::Receiver;

use super::*;
use crate::circle::relay_prefs::RelayType;
use crate::circle::{CircleConfig, MemberKeyPackage};
use crate::location::LocationMessage;
use crate::nostr::mls::storage::{
    delete_openmls_group_state_for_test, openmls_group_keys_for_test,
    set_stored_message_write_fault_naming_for_test, StorageConfig,
};
use crate::nostr::mls::{
    admin_policy_payload_for_test, build_kp_maintenance_events, queue_admin_policy_intent_for_test,
    TestOpenOptions,
};
use crate::relay::fanout::{LocationSeal, SendHeld};
use crate::relay::live_sync::{CircleSpec, Claim, LiveSyncCore, LiveSyncEvent};
use crate::relay::scripted_relay::{ScriptedRelay, Verdict};
use crate::relay::RelayManager;

const DAY: Duration = Duration::from_hours(24);
/// Longer than MDK's convergence window.
const PAST_THE_WINDOW: Duration = Duration::from_secs(2);
const KEY_PACKAGE: Kind = Kind::Custom(30443);

// ── Fixtures ─────────────────────────────────────────────────────────────────

/// Real time plus an offset, the same one for a device's three clocks.
struct Clocks {
    started: Instant,
    started_ms: u64,
    ahead_ms: AtomicU64,
    /// MDK's convergence clock of a device whose window passes only when a
    /// test steps past it ([`device`]).
    window: ManualConvergenceClock,
}

impl Clocks {
    fn step(&self, by: Duration) {
        let by = u64::try_from(by.as_millis()).expect("a test's step");
        self.ahead_ms.fetch_add(by, Ordering::SeqCst);
        self.window.advance_ms(by);
    }

    fn ahead_ms(&self) -> u64 {
        self.ahead_ms.load(Ordering::SeqCst)
    }
}

impl WallClock for Clocks {
    fn now(&self) -> Timestamp {
        Timestamp(self.now_ms() / 1_000)
    }
    fn now_ms(&self) -> u64 {
        SystemWallClock.now_ms() + self.ahead_ms()
    }
}

impl MonotonicClock for Clocks {
    fn elapsed(&self) -> Duration {
        self.started.elapsed() + Duration::from_millis(self.ahead_ms())
    }
}

impl ConvergenceClock for Clocks {
    fn now(&self) -> ConvergenceTime {
        let monotonic_ms = u64::try_from(self.elapsed().as_millis()).expect("a test's run");
        ConvergenceTime {
            monotonic_ms,
            wall_ms: self.started_ms + monotonic_ms,
        }
    }
}

struct Device {
    manager: Arc<CircleManager>,
    keys: Keys,
    clocks: Arc<Clocks>,
    dir: tempfile::TempDir,
}

/// A device whose convergence windows pass only when its clocks are stepped.
fn device() -> Device {
    device_dialling(None)
}

fn device_dialling(relay_map: Option<RelayMap>) -> Device {
    let clocks = clocks();
    let window = Arc::new(clocks.window.clone());
    let dir = tempfile::tempdir().expect("a directory");
    opened_in(dir, Keys::generate(), clocks, window, relay_map)
}

/// A device whose convergence windows pass by themselves, for a live plane.
fn live_device() -> Device {
    let clocks = clocks();
    let dir = tempfile::tempdir().expect("a directory");
    opened_in(dir, Keys::generate(), clocks.clone(), clocks, None)
}

fn clocks() -> Arc<Clocks> {
    let started_ms = SystemWallClock.now_ms();
    Arc::new(Clocks {
        started: Instant::now(),
        started_ms,
        ahead_ms: AtomicU64::new(0),
        window: ManualConvergenceClock::new(0, started_ms),
    })
}

fn opened_in(
    dir: tempfile::TempDir,
    keys: Keys,
    clocks: Arc<Clocks>,
    convergence: Arc<dyn ConvergenceClock>,
    relay_map: Option<RelayMap>,
) -> Device {
    let options = TestOpenOptions {
        wall: clocks.clone(),
        uptime: clocks.clone(),
        convergence: Some(convergence),
        relay_map,
    };
    let relays = Arc::new(RelayManager::new());
    let manager =
        CircleManager::new_on_clocks_for_test(dir.path(), &keys, relays, Arc::default(), options)
            .expect("a manager");
    Device {
        manager: Arc::new(manager),
        keys,
        clocks,
        dir,
    }
}

impl Device {
    /// This device's next session, `between` run over its store with none
    /// open.
    fn restarted_over(self, between: impl FnOnce(&Path, &SqlCipherKey)) -> Self {
        let Self {
            manager,
            keys,
            clocks,
            dir,
        } = self;
        drop(manager);
        with_store(dir.path(), between);
        let window = Arc::new(clocks.window.clone());
        opened_in(dir, keys, clocks, window, None)
    }
}

/// Runs `with` over the session's store in `dir`.
fn with_store(dir: &Path, with: impl FnOnce(&Path, &SqlCipherKey)) {
    let key = StorageConfig::test_sqlcipher_key().expect("the test key");
    with(&StorageConfig::new(dir).database_path(), &key);
}

/// The map that dials `to` for `from`, and any other relay where it is.
fn to_instead_of(from: &ScriptedRelay, to: &ScriptedRelay) -> RelayMap {
    let (from, to) = (from.url().to_owned(), to.url().to_owned());
    Arc::new(move |relay| {
        // A parsed relay URL is spelled with its root path.
        if relay.trim_end_matches('/') == from {
            to.clone()
        } else {
            relay.to_owned()
        }
    })
}

/// `device` as someone may invite it, its inbox on `inbox`.
async fn invitable(device: &Device, inbox: &str) -> MemberKeyPackage {
    let packages = ["wss://packages.example.com".to_owned()];
    let minted =
        build_kp_maintenance_events(device.manager.host(), &device.keys, &packages, None, None)
            .await
            .expect("a key package");
    MemberKeyPackage {
        key_package_event: minted.event,
        inbox_relays: vec![inbox.to_owned()],
        nip65_relays: vec![],
        nip65_write_relays: vec![],
    }
}

/// A circle `founder` makes on `relay`, joined by `members`.
async fn circle_of(founder: &Device, members: &[&Device], relay: &str) -> GroupId {
    circle_on(founder, members, &[relay]).await
}

/// [`circle_of`], on each of `relays`.
async fn circle_on(founder: &Device, members: &[&Device], relays: &[&str]) -> GroupId {
    let mut invited = Vec::new();
    for member in members {
        invited.push(invitable(member, "wss://inbox.example.com").await);
    }
    let created = founder
        .manager
        .create_circle(
            &founder.keys,
            invited,
            &CircleConfig::new("Test").with_relays(relays.iter().map(|relay| (*relay).to_owned())),
        )
        .await
        .expect("the circle is created");
    for member in members {
        let own = member.keys.public_key().to_hex();
        let welcome = created
            .welcome_events
            .iter()
            .find(|welcome| welcome.recipient_pubkey == own)
            .expect("a welcome for each member");
        member
            .manager
            .process_gift_wrapped_invitation(&member.keys, &welcome.event)
            .await
            .expect("the invitation is held");
        member
            .manager
            .accept_invitation(&welcome.event.id)
            .await
            .expect("the member joins");
    }
    created.circle.mls_group_id
}

fn epoch(device: &Device, group: &GroupId) -> u64 {
    device
        .manager
        .host()
        .read_groups(|groups| groups.epoch(group))
        .expect("the epoch")
}

/// A location `device` seals and sends as the app in front does.
async fn shares(device: &Device, group: &GroupId, latitude: f64) -> Event {
    device
        .manager
        .seal_location_for_test(group, &LocationMessage::new(latitude, 2.0))
        .await
        .expect("a location is sealed")
        .0
}

/// `device` commits an invitation of someone new, taken by a relay of its own.
async fn commits(device: &Device, group: &GroupId) -> Event {
    let invited = invitable(&self::device(), "wss://inbox.example.com").await;
    device
        .manager
        .add_members_for_test(group, &[invited])
        .await
        .expect("the commit is made")
        .0
}

fn is_location(event: &Event) -> bool {
    event.kind == Kind::MlsGroupMessage && event.tags.expiration().is_some()
}

fn is_change(event: &Event) -> bool {
    event.kind == Kind::MlsGroupMessage && event.tags.expiration().is_none()
}

async fn reads(device: &Device, group: &GroupId, ids: &[[u8; 32]]) -> StoredReads {
    device
        .manager
        .stored_reads_for_test(group, ids)
        .await
        .unwrap_or_else(|_| panic!("the store is read"))
}

/// The newest `kind` `device` stored opened.
async fn stored(device: &Device, group: &GroupId, kind: OpenMlsContentKind) -> StoredInput {
    device
        .manager
        .stored_input_for_test(group, kind, 0)
        .await
        .unwrap_or_else(|_| panic!("it is stored"))
}

// ── The relay map ────────────────────────────────────────────────────────────

/// A `KeyPackage`, a founding and an invited Welcome, a commit and a location
/// each reach the mapped address, and nothing is offered to the one the
/// account and the circle name.
#[tokio::test(flavor = "multi_thread")]
async fn under_a_relay_map_everything_sent_arrives_only_at_the_mapped_address() {
    let (named, mapped) = (ScriptedRelay::start(), ScriptedRelay::start());
    let alice = device_dialling(Some(to_instead_of(&named, &mapped)));
    alice
        .manager
        .add_user_relay(named.url(), RelayType::KeyPackage)
        .expect("an own relay");
    let _ticked = alice.manager.maintain_key_package().await.expect("ticked");
    let created = alice
        .manager
        .create_circle_driven(
            &[invitable(&device(), named.url()).await],
            &CircleConfig::new("Test").with_relays([named.url().to_owned()]),
        )
        .await
        .expect("created");
    let group = created.circle.mls_group_id;
    let _invited = alice
        .manager
        .add_members_driven(&group, &[invitable(&device(), named.url()).await])
        .await
        .expect("invited");
    let _sent = shares(&alice, &group, 1.0).await;

    let arrived = mapped.published();
    let count = |is: &dyn Fn(&Event) -> bool| arrived.iter().filter(|event| is(event)).count();
    assert!(
        count(&|event| event.kind == KEY_PACKAGE) == 1,
        "one key package"
    );
    assert!(
        count(&|event| event.kind == Kind::GiftWrap) == 2,
        "both Welcomes"
    );
    assert!(count(&is_change) == 1, "one commit");
    assert!(count(&is_location) == 1, "one location");
    assert_eq!(named.offers(), 0);
}

// ── One clock ────────────────────────────────────────────────────────────────

/// Resolves once `device`'s live plane has handed on a location at
/// `latitude`.
async fn hands_on(bus: &mut Receiver<LiveSyncEvent>, latitude: f64) {
    until(bus, |event| {
        matches!(
            event,
            Some(LiveSyncEvent::Location { content, .. })
                if LocationMessage::from_string(content)
                    .is_ok_and(|fix| (fix.latitude - latitude).abs() < 0.001)
        )
    })
    .await;
}

/// Resolves once `core` has taken in what the relay stored for `group`.
async fn catches_up(core: &LiveSyncCore, device: &Device, group: &GroupId) {
    let caught_up = core.settles_until_for_test(|| device.manager.host().is_caught_up(group));
    tokio::time::timeout(Duration::from_mins(1), caught_up)
        .await
        .expect("the backlog's end never came");
}

/// Resolves once `done` holds, asked now and at each event of `bus`.
async fn until(
    bus: &mut Receiver<LiveSyncEvent>,
    done: impl Fn(Option<&LiveSyncEvent>) -> bool + Send + Sync,
) {
    let wait = async {
        if done(None) {
            return;
        }
        while !done(Some(&bus.recv().await.expect("the bus drops nothing"))) {}
    };
    tokio::time::timeout(Duration::from_mins(1), wait)
        .await
        .expect("the signal never came");
}

/// A device a day ahead of the relay and its peer on all three clocks shares
/// its location, and the peer's traffic still reaches both, over each one's
/// live plane as it was opened and once it was opened again.
#[tokio::test(flavor = "multi_thread")]
async fn a_device_stepped_a_day_ahead_shares_with_a_peer_on_real_time() {
    let _ = crate::relay::allow_ws_loopback_for_test();
    let relay = LocalRelay::new();
    relay.run().await.expect("the relay runs");
    let url = relay.url().await.to_string();
    let (ahead, peer) = (live_device(), live_device());
    let group = circle_of(&peer, &[&ahead], &url).await;
    let spec = [CircleSpec {
        group_id_hex: hex::encode(peer.manager.nostr_group_id_for(&group).expect("the id")),
        relays: vec![url.clone()],
    }];
    let (ahead_core, peer_core) = (
        LiveSyncCore::new_local(ahead.manager.clone()),
        LiveSyncCore::new_local(peer.manager.clone()),
    );
    let mut ahead_bus = ahead_core.bus().subscribe();
    let mut peer_bus = peer_core.bus().subscribe();
    ahead.clocks.step(DAY);
    for core in [&ahead_core, &peer_core] {
        core.start(&spec, &[]).await.expect("started");
        core.claim_foreground(Claim::Foreground).await;
    }
    for (core, device) in [(&ahead_core, &ahead), (&peer_core, &peer)] {
        catches_up(core, device, &group).await;
    }

    for latitude in [10.0, 20.0] {
        let shared = shares(&ahead, &group, latitude).await;
        assert!(
            shared.created_at.as_secs() > SystemWallClock.now().0 + DAY.as_secs() / 2,
            "premise: dated by its own clock"
        );
        hands_on(&mut peer_bus, latitude).await;

        let _ordinary = shares(&peer, &group, latitude + 1.0).await;
        hands_on(&mut ahead_bus, latitude + 1.0).await;

        let next = epoch(&peer, &group) + 1;
        let _invited = peer
            .manager
            .add_members_driven(&group, &[invitable(&device(), &url).await])
            .await
            .expect("invited");
        assert!(epoch(&peer, &group) == next, "the peer applied it");
        until(&mut ahead_bus, |_| epoch(&ahead, &group) == next).await;

        // Both stand on the commit: each opens what the other seals there.
        let _after = shares(&peer, &group, latitude + 2.0).await;
        hands_on(&mut ahead_bus, latitude + 2.0).await;
        let _after = shares(&ahead, &group, latitude + 3.0).await;
        hands_on(&mut peer_bus, latitude + 3.0).await;

        for core in [&ahead_core, &peer_core] {
            core.pause_subscriptions().await.expect("paused");
            core.resume_after_background(Claim::Foreground)
                .await
                .expect("opened again");
        }
        for (core, device) in [(&ahead_core, &ahead), (&peer_core, &peer)] {
            catches_up(core, device, &group).await;
        }
    }
    let _ = tokio::join!(ahead_core.stop(), peer_core.stop());
}

// ── The stored state ─────────────────────────────────────────────────────────

/// A commit a relay may hold reads pending under the address the circle
/// names, though a map sent it elsewhere, and what a peer sends meanwhile
/// reads kept unopened; the same bytes accepted, the change reads gone, and
/// the circle holds its secret throughout.
#[tokio::test(flavor = "multi_thread")]
async fn the_stored_reads_follow_a_change_from_pending_to_confirmed() {
    let (named, mapped) = (ScriptedRelay::start(), ScriptedRelay::start());
    let alice = device_dialling(Some(to_instead_of(&named, &mapped)));
    let bob = device();
    let group = circle_of(&alice, &[&bob], named.url()).await;
    let before = reads(&alice, &group, &[]).await;
    assert!(before.fanouts.is_empty() && before.queued_intents == 0);
    assert!(before.holds_group_secret && !before.proposal_pending);

    mapped.on_publish(|_| Verdict::HangUp);
    let _unanswered = alice
        .manager
        .add_members_driven(&group, &[invitable(&device(), named.url()).await])
        .await;
    let pending = reads(&alice, &group, &[]).await;
    let [record] = pending.fanouts.as_slice() else {
        panic!("one change is recorded");
    };
    assert!(record.standing == FanoutStanding::Pending);
    assert!(is_change(&record.event));
    let [(relay, accepted)] = record.relays.as_slice() else {
        panic!("it goes to one relay");
    };
    assert!(relay.trim_end_matches('/') == named.url() && !accepted);
    let commit = record.event.id.to_bytes();
    let row = &reads(&alice, &group, &[commit]).await.ids[0];
    assert!(row
        .row
        .as_ref()
        .is_some_and(|row| row.state == MessageState::Sent && !row.raw));

    let waiting = shares(&bob, &group, 1.0).await;
    let _held = alice
        .manager
        .ingest_for_test(&waiting)
        .await
        .expect("taken in");
    let parked = &reads(&alice, &group, &[waiting.id.to_bytes()]).await.ids[0];
    assert!(parked
        .row
        .as_ref()
        .is_some_and(|row| row.raw && row.state == MessageState::Retryable));
    assert!(!parked.processed);

    mapped.on_publish(|_| Verdict::Keep);
    alice.clocks.step(2 * RESEND_MAX);
    let now_ms = alice.clocks.now_ms();
    let _driven = alice
        .manager
        .drive_foreground(now_ms)
        .await
        .expect("driven");
    assert!(mapped
        .published()
        .iter()
        .any(|event| event.id.to_bytes() == commit));
    let after = reads(&alice, &group, &[commit]).await;
    assert!(after
        .fanouts
        .iter()
        .all(|record| record.standing != FanoutStanding::Pending));
    assert!(after.holds_group_secret);
}

/// A change one of its two relays accepted reads confirmed, each relay with
/// its own answer, while the other is still owed it.
#[tokio::test(flavor = "multi_thread")]
async fn a_confirmed_change_reads_each_relays_own_answer() {
    let (keeps, hangs_up) = (ScriptedRelay::start(), ScriptedRelay::start());
    let alice = device();
    let group = circle_on(&alice, &[&device()], &[keeps.url(), hangs_up.url()]).await;
    let before = epoch(&alice, &group);

    hangs_up.on_publish(|_| Verdict::HangUp);
    let _changed = alice
        .manager
        .add_members_driven(&group, &[invitable(&device(), keeps.url()).await])
        .await
        .expect("invited");

    let read = reads(&alice, &group, &[]).await;
    let changes: Vec<_> = read
        .fanouts
        .iter()
        .filter(|record| is_change(&record.event))
        .collect();
    let [record] = changes.as_slice() else {
        panic!("one change is recorded");
    };
    assert!(record.standing == FanoutStanding::Confirmed);
    let answer_of = |relay: &ScriptedRelay| {
        let named = |(url, _): &&(String, bool)| url.trim_end_matches('/') == relay.url();
        record
            .relays
            .iter()
            .find(named)
            .map(|(_, accepted)| *accepted)
    };
    assert_eq!(
        [answer_of(&keeps), answer_of(&hangs_up)],
        [Some(true), Some(false)]
    );
    assert!(record.relays.len() == 2, "it goes to two relays");
    assert!(epoch(&alice, &group) == before + 1, "applied");
}

/// A circle the engine set aside because it could not load it is an error,
/// never one whose secret is gone.
#[tokio::test(flavor = "multi_thread")]
async fn a_circle_the_engine_did_not_load_is_not_read_as_one_without_its_secret() {
    let alice = device();
    let relay = ScriptedRelay::start();
    let group = circle_of(&alice, &[&device()], relay.url()).await;
    assert!(reads(&alice, &group, &[]).await.holds_group_secret);

    let alice = alice.restarted_over(|db, key| {
        for state in openmls_group_keys_for_test(db, key).expect("its MLS state") {
            assert!(delete_openmls_group_state_for_test(db, key, &state).expect("deleted") > 0);
        }
    });
    assert!(
        alice.manager.host().store().get_group(&group).is_ok(),
        "premise: the circle is still stored"
    );
    let read = alice.manager.stored_reads_for_test(&group, &[]).await;
    assert!(matches!(read, Err(CircleError::Mls(_))));
}

/// A change waiting queued is counted, and a device removed from the circle
/// reads as holding no secret of it.
#[tokio::test(flavor = "multi_thread")]
async fn the_stored_reads_count_a_queued_change_and_say_when_the_secret_is_gone() {
    let (alice, bob) = (device(), device());
    let relay = ScriptedRelay::start();
    let group = circle_of(&alice, &[&bob], relay.url()).await;
    let _removed = alice
        .manager
        .remove_members_driven(&group, &[bob.keys.public_key().to_hex()])
        .await
        .expect("removed");
    let removal = relay.published().into_iter().find(is_change);
    let removal = removal.expect("the removal is sent");
    assert!(reads(&bob, &group, &[]).await.holds_group_secret);
    let _taken = bob
        .manager
        .ingest_and_settle_for_test(&removal, || bob.clocks.step(PAST_THE_WINDOW))
        .await
        .unwrap_or_else(|_| panic!("taken in"));
    assert!(!reads(&bob, &group, &[]).await.holds_group_secret);

    let admins = admin_policy_payload_for_test(&[alice.keys.public_key().to_bytes()]);
    queue_admin_policy_intent_for_test(alice.manager.host(), &group, admins.expect("a payload"))
        .await
        .expect("queued");
    assert!(
        reads(&alice, &group, &[]).await.queued_intents == 1,
        "one waits"
    );
}

/// A proposal taken in reads as pending until a commit carries it, and an
/// event never seen reads as neither stored nor processed.
#[tokio::test(flavor = "multi_thread")]
async fn the_stored_reads_say_a_proposal_waits_and_an_unseen_event_is_unseen() {
    let (alice, bob, carol) = (device(), device(), device());
    let relay = ScriptedRelay::start();
    let group = circle_of(&alice, &[&bob, &carol], relay.url()).await;
    let leave = bob
        .manager
        .propose_leave(&group)
        .await
        .expect("asked")
        .expect("the proposal is sent");

    let sent = stored(&bob, &group, OpenMlsContentKind::Proposal).await;
    assert!(sent.id() == leave.id.as_bytes());
    let id = sent.received_id();

    let unseen = &reads(&carol, &group, &[id]).await;
    assert!(!unseen.proposal_pending);
    assert!(unseen.ids[0].row.is_none() && !unseen.ids[0].processed);

    let _taken = carol
        .manager
        .ingest_for_test(&leave)
        .await
        .expect("taken in");
    let seen = &reads(&carol, &group, &[id, leave.id.to_bytes()]).await;
    assert!(seen.proposal_pending);
    assert!(seen.ids[0].row.as_ref().is_some_and(|row| !row.raw));
    assert!(seen.ids[1].processed);
}

// ── Ingest and settle ────────────────────────────────────────────────────────

/// One call takes a peer's commit in and applies it when `step` carries the
/// convergence clock past its window, and leaves it collecting when it does
/// not.
#[tokio::test(flavor = "multi_thread")]
async fn a_commit_is_applied_in_one_call_when_its_window_is_stepped_past() {
    let (alice, bob, carol) = (device(), device(), device());
    let relay = ScriptedRelay::start();
    let group = circle_of(&alice, &[&bob, &carol], relay.url()).await;
    let before = epoch(&bob, &group);
    let commit = commits(&alice, &group).await;

    let stepped = bob
        .manager
        .ingest_and_settle_for_test(&commit, || bob.clocks.step(PAST_THE_WINDOW))
        .await
        .unwrap_or_else(|_| panic!("taken in"));
    assert!(!stepped.errored);
    let Some(ScreenedIngest::Ingested(answer)) = &stepped.ingest else {
        panic!("the engine answers");
    };
    assert!(!matches!(answer.outcome, IngestOutcome::Ignored { .. }));
    assert!(epoch(&bob, &group) == before + 1, "applied");
    assert!(stepped
        .replayed
        .iter()
        .any(|told| matches!(told, LocationMessageResult::GroupUpdate { .. })));
    let read = reads(&bob, &group, &[commit.id.to_bytes()]).await;
    assert!(read.ids[0].processed);

    let unstepped = carol
        .manager
        .ingest_and_settle_for_test(&commit, || ())
        .await
        .unwrap_or_else(|_| panic!("taken in"));
    assert!(!unstepped.errored);
    assert!(epoch(&carol, &group) == before, "collecting");
}

/// One poll by either entry: whether it erred, where the locations it handed
/// on were, and whether it left the circle owed to the next plane.
async fn polled(seam: bool, device: &Device, group: &GroupId, event: &Event) -> Polled {
    let (errored, replayed) = if seam {
        let settled = device
            .manager
            .ingest_and_settle_for_test(event, || ())
            .await
            .unwrap_or_else(|_| panic!("taken in"));
        (settled.errored, settled.replayed)
    } else {
        let event = VerifiedEvent::from_pool(event.clone());
        let outcome = device
            .manager
            .ingest_polled(DriveMode::FinishOnly, &event)
            .await
            .unwrap_or_else(|_| panic!("taken in"));
        (outcome.errored, outcome.replayed)
    };
    Polled {
        errored,
        latitudes: replayed.iter().filter_map(latitude).collect(),
        owed: device
            .manager
            .receive_state()
            .take_owed_advance()
            .contains(group),
    }
}

#[derive(PartialEq)]
struct Polled {
    errored: bool,
    latitudes: Vec<i32>,
    owed: bool,
}

fn latitude(told: &LocationMessageResult) -> Option<i32> {
    let LocationMessageResult::Location { content, .. } = told else {
        return None;
    };
    let fix = LocationMessage::from_string(content).expect("a location");
    #[allow(clippy::cast_possible_truncation)]
    Some(fix.latitude.round() as i32)
}

/// A poll whose advance errs after its event was read hands the location on,
/// says it erred and owes the circle on, by the product's entry and by the
/// seam alike: the two are polled over the same stored state.
#[tokio::test(flavor = "multi_thread")]
async fn an_advance_that_errs_loses_nothing_the_poll_read_by_either_entry() {
    let mut read = Vec::new();
    for seam in [false, true] {
        let (alice, bob) = (device(), device());
        let relay = ScriptedRelay::start();
        let group = circle_of(&alice, &[&bob], relay.url()).await;
        let parked = shares(&bob, &group, 10.0).await;
        let next = shares(&bob, &group, 20.0).await;

        // Alice's commit is resent and confirmed by the first poll, and the
        // replay of what was parked behind it fails for as long as the fault
        // stands.
        relay.on_publish(|_| Verdict::HangUp);
        let _unanswered = alice
            .manager
            .add_members_driven(&group, &[invitable(&device(), relay.url()).await])
            .await;
        relay.on_publish(|_| Verdict::Keep);
        alice.clocks.step(2 * RESEND_MAX);
        with_store(alice.dir.path(), |db, key| {
            set_stored_message_write_fault_naming_for_test(db, key, parked.id.as_bytes(), true)
                .expect("the fault is set");
        });
        read.push([
            polled(seam, &alice, &group, &parked).await,
            polled(seam, &alice, &group, &next).await,
        ]);
    }
    assert!(read[0] == read[1], "the two entries differ");
    let [_, next] = &read[1];
    assert!(next.errored && next.owed && next.latitudes == [20]);
}

// ── The stagers ──────────────────────────────────────────────────────────────

/// A peer's stored commit staged in a store that never saw it is the row that
/// device writes when it takes the commit in itself, but for its state, and
/// holds the circle's sends as one a kill left does.
#[tokio::test(flavor = "multi_thread")]
async fn a_staged_row_is_the_one_an_ingest_writes_and_gates_the_circle() {
    let (alice, bob, carol) = (device(), device(), device());
    let relay = ScriptedRelay::start();
    let group = circle_of(&alice, &[&bob, &carol], relay.url()).await;
    let commit = commits(&alice, &group).await;
    let input = stored(&alice, &group, OpenMlsContentKind::Commit).await;
    assert!(input.id() == commit.id.as_bytes());
    let _premise = shares(&carol, &group, 1.0).await;

    bob.manager
        .ingest_for_test(&commit)
        .await
        .expect("taken in");
    carol
        .manager
        .stage_stored_input_for_test(&input, MessageState::Retryable, 0)
        .await
        .expect("staged");

    let id = MessageId::new(input.received_id().to_vec());
    let row = |of: &Device| of.manager.host().store().get_message(&id).expect("the row");
    let (natural, staged) = (row(&bob), row(&carol));
    assert!(natural.payload == staged.payload, "the stored bytes differ");
    assert!(natural.epoch == staged.epoch && natural.group_id == staged.group_id);
    let read = &reads(&carol, &group, &[input.received_id()]).await.ids[0];
    assert!(read
        .row
        .as_ref()
        .is_some_and(|row| row.state == MessageState::Retryable && !row.raw));
    let held = carol
        .manager
        .seal_location_driven(
            &group,
            &LocationMessage::new(1.0, 2.0),
            DriveMode::Full,
            carol.manager.host().gate().sends_epoch(),
        )
        .await
        .expect("the seal is asked");
    assert!(matches!(
        held.seal,
        LocationSeal::Deferred(SendHeld::StoredInput)
    ));

    // The event itself, arriving later, is as known to both.
    for device in [&bob, &carol] {
        let again = device
            .manager
            .ingest_and_settle_for_test(&commit, || ())
            .await
            .unwrap_or_else(|_| panic!("taken in"));
        let Some(ScreenedIngest::Ingested(answer)) = &again.ingest else {
            panic!("the engine answers");
        };
        assert!(matches!(
            answer.outcome,
            IngestOutcome::Ignored {
                category: InputRejectionCategory::Duplicate
            }
        ));
    }
}

/// A receiver's row names no event, so the one staged from it leaves the
/// event unprocessed; and it is refused in its sender's store, which keeps
/// the message under the event already.
#[tokio::test(flavor = "multi_thread")]
async fn a_receivers_row_is_staged_without_its_event_and_never_at_its_sender() {
    let (alice, bob, carol) = (device(), device(), device());
    let relay = ScriptedRelay::start();
    let group = circle_of(&alice, &[&bob, &carol], relay.url()).await;
    let commit = commits(&alice, &group).await;
    bob.manager
        .ingest_for_test(&commit)
        .await
        .expect("taken in");
    let input = stored(&bob, &group, OpenMlsContentKind::Commit).await;
    assert!(input.id() == input.received_id());
    let staged_at = |device: &Device| {
        let manager = Arc::clone(&device.manager);
        let input = &input;
        async move {
            manager
                .stage_stored_input_for_test(input, MessageState::Retryable, 0)
                .await
        }
    };

    assert!(staged_at(&carol).await.is_ok());
    let ids = [input.received_id(), commit.id.to_bytes()];
    let read = reads(&carol, &group, &ids).await;
    assert!(read.ids[0].row.is_some() && !read.ids[1].processed);

    assert!(matches!(staged_at(&alice).await, Err(CircleError::Mls(_))));
    let read = reads(&alice, &group, &ids).await;
    assert!(read.ids[0].row.as_ref().is_some_and(|row| row.raw));
}

/// The author's own store keeps the note its commit was confirmed with, and
/// `older_by` moves the date alone.
#[tokio::test(flavor = "multi_thread")]
async fn a_row_staged_in_its_authors_store_keeps_its_note_and_moves_its_date() {
    let alice = device();
    let relay = ScriptedRelay::start();
    let group = circle_of(&alice, &[&device()], relay.url()).await;
    let commit = commits(&alice, &group).await;
    let input = stored(&alice, &group, OpenMlsContentKind::Commit).await;
    let id = MessageId::new(commit.id.to_bytes().to_vec());
    let row = || {
        let record = alice.manager.host().store().get_message(&id);
        let record = record.expect("the row");
        let payload = StoredMessagePayload::decode(&record.payload).expect("a payload");
        let dated = payload.as_openmls_wire().expect("opened").timestamp.0;
        (payload.own_commit_stamp().cloned(), dated, record.state)
    };
    let (note, dated, _) = row();
    assert!(note.is_some(), "premise: a confirmed commit has its note");

    alice
        .manager
        .stage_stored_input_for_test(&input, MessageState::Created, 300)
        .await
        .expect("staged");

    let (kept, moved, state) = row();
    assert!(kept == note && state == MessageState::Created);
    assert!(
        dated.checked_sub(moved) == Some(300),
        "moved by the time asked"
    );
}

/// A real location signed again under a future epoch opens at a peer, which
/// keeps it in its buffer; the genuine one is read and buffers nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_location_naming_a_future_epoch_is_buffered_by_a_peer() {
    let (alice, bob) = (device(), device());
    let relay = ScriptedRelay::start();
    let group = circle_of(&alice, &[&bob], relay.url()).await;
    let sealed = shares(&alice, &group, 1.0).await;
    let forged = alice
        .manager
        .forge_future_epoch_for_test(&group, &sealed, epoch(&alice, &group) + 3)
        .await
        .expect("signed again");
    assert!(forged.verify().is_ok() && forged.id != sealed.id);
    assert!(
        forged.pubkey != sealed.pubkey,
        "an ephemeral key of its own"
    );
    assert!(forged.created_at == sealed.created_at, "its date");
    assert!(
        forged.tags.expiration() == sealed.tags.expiration(),
        "its expiration"
    );

    let read = bob.manager.ingest_for_test(&sealed).await.expect("read");
    assert!(read
        .iter()
        .any(|told| matches!(told, LocationMessageResult::Location { .. })));
    assert!(
        reads(&bob, &group, &[]).await.buffered_inputs == 0,
        "read, not kept"
    );

    let taken = bob
        .manager
        .ingest_and_settle_for_test(&forged, || ())
        .await
        .unwrap_or_else(|_| panic!("taken in"));
    let Some(ScreenedIngest::Ingested(answer)) = &taken.ingest else {
        panic!("the engine answers");
    };
    assert!(matches!(answer.outcome, IngestOutcome::Buffered { .. }));
    assert!(reads(&bob, &group, &[]).await.buffered_inputs == 1, "kept");
}

/// `version || PrivateMessage || group_id<V> || epoch || content_type`.
fn wire(id_len: &[u8], id: usize) -> Vec<u8> {
    let mut wire = vec![0, 1, 0, 2];
    wire.extend_from_slice(id_len);
    wire.extend(std::iter::repeat_n(0xAA, id));
    wire.extend_from_slice(&7_u64.to_be_bytes());
    wire.push(1);
    wire
}

#[test]
fn an_epoch_is_written_over_a_private_messages_own_and_nothing_else_is_touched() {
    for (id_len, id) in [(vec![32], 32), (vec![0x40, 100], 100)] {
        let mut named = wire(&id_len, id);
        let genuine = named.clone();
        name_epoch(&mut named, 0x0102_0304_0506_0708).expect("written");
        let at = 4 + id_len.len() + id;
        assert_eq!(named[at..at + 8], [1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(named[..at], genuine[..at]);
        assert_eq!(named[at + 8..], genuine[at + 8..]);
    }
}

#[test]
fn what_is_no_whole_private_message_is_refused_and_left_as_it_was() {
    let mut public = wire(&[32], 32);
    public[3] = 1;
    let mut cut = wire(&[32], 32);
    cut.truncate(40);
    let longest = [vec![0, 1, 0, 2, 0xBF, 0xFF, 0xFF, 0xFF], vec![0; 16]].concat();
    for refused in [
        public,
        cut,
        longest,
        wire(&[0xC0], 0),
        vec![0, 1, 0, 2],
        vec![0, 1],
    ] {
        let mut named = refused.clone();
        assert!(name_epoch(&mut named, 9).is_none());
        assert_eq!(named, refused);
    }
}
