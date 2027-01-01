//! The `KeyPackage` lifecycle on MDK's durable record: one signed event per
//! package, sent again byte for byte; a replaced package's private material
//! kept for the 24 hours after a relay acknowledged its replacement, so that
//! a Welcome already on its way still opens; and deleted then, or at the
//! package's `not_after` if that comes first, whether or not anything can be
//! published (Security Rule 5).
//!
//! Every test drives the app's own [`CircleManager`] over a real `SQLCipher`
//! file, on a clock that stands where the test put it: each bound is checked
//! one second before it and at it. "Is the private material still there?" is
//! read off the store itself, never off the record that says so.

mod helpers;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cgka_engine::key_package::key_package_metadata;
use cgka_traits::maintenance::{
    KeyPackageLifecycleState, MonotonicClock, WallClock, KEY_PACKAGE_REPLACEMENT_GRACE_SECS,
};
use cgka_traits::storage::{KeyPackageBundleStorage as _, StorageProvider as _};
use cgka_traits::transport::Timestamp as MdkTimestamp;
use cgka_traits::DEFAULT_CIPHERSUITE_ID;
use haven_core::circle::{CircleConfig, CircleError, CircleManager, MemberKeyPackage, RelayType};
use haven_core::nostr::mls::types::{KeyPackage, ProtocolProfile};
use haven_core::nostr::mls::{StorageConfig, TestOpenOptions};
use haven_core::relay::maintenance::{
    key_package_from_event, kp_event_d_tag, now_secs, KpMaintenanceAction, KpMaintenanceOutcome,
};
use haven_core::relay::runtime_transport::BackgroundSends;
use haven_core::relay::scripted_relay::{Frame, ScriptedRelay, Verdict};
use haven_core::relay::RelayManager;
use helpers::twin_key_packages::{expired_lifetime, mint_like, pre_migration, Twin};
use helpers::CircleMember;
use nostr::prelude::{Event, Keys, Kind};
use openmls::prelude::OpenMlsProvider;
use openmls_rust_crypto::RustCrypto;
use storage_sqlite::SqliteAccountStorage;
use tempfile::TempDir;

const KEY_PACKAGE: Kind = Kind::Custom(30443);
const HOUR: u64 = 3_600;
const GRACE: u64 = KEY_PACKAGE_REPLACEMENT_GRACE_SECS;
/// Past the latest instant at which MDK replaces a package a Welcome used up.
const REPLACES_A_CONSUMED_ONE: u64 = 60;

/// A device's clocks, standing still between two calls of [`Self::to`].
struct HandClock {
    wall_ms: AtomicU64,
    uptime_ms: AtomicU64,
}

impl HandClock {
    /// The wall reads `secs`, before or after what it read; an hour of uptime
    /// has passed, which never goes back.
    fn to(&self, secs: u64) {
        self.wall_ms.store(secs * 1_000, Ordering::SeqCst);
        self.uptime_ms.fetch_add(HOUR * 1_000, Ordering::SeqCst);
    }
}

impl WallClock for HandClock {
    fn now(&self) -> MdkTimestamp {
        MdkTimestamp(self.now_ms() / 1_000)
    }

    fn now_ms(&self) -> u64 {
        self.wall_ms.load(Ordering::SeqCst)
    }
}

impl MonotonicClock for HandClock {
    fn elapsed(&self) -> Duration {
        Duration::from_millis(self.uptime_ms.load(Ordering::SeqCst))
    }
}

/// An account with one own relay, which keeps and serves what it is sent.
struct Device {
    circle: CircleManager,
    keys: Keys,
    dir: TempDir,
    clock: Arc<HandClock>,
    relay: ScriptedRelay,
}

impl Device {
    fn new() -> Self {
        let clock = Arc::new(HandClock {
            wall_ms: AtomicU64::new(now_secs() * 1_000),
            uptime_ms: AtomicU64::new(0),
        });
        let relay = ScriptedRelay::start();
        relay.serve_kept();
        let (keys, dir) = (Keys::generate(), TempDir::new().expect("temp dir"));
        let circle = Self::open(&dir, &keys, &clock);
        circle
            .add_user_relay(relay.url(), RelayType::KeyPackage)
            .expect("an own relay");
        Self {
            circle,
            keys,
            dir,
            clock,
            relay,
        }
    }

    fn open(dir: &TempDir, keys: &Keys, clock: &Arc<HandClock>) -> CircleManager {
        let mut options = TestOpenOptions::default();
        options.wall = Arc::clone(clock) as Arc<dyn WallClock>;
        options.uptime = Arc::clone(clock) as Arc<dyn MonotonicClock>;
        CircleManager::new_on_clocks_for_test(
            dir.path(),
            keys,
            Arc::new(RelayManager::new()),
            Arc::default(),
            options,
        )
        .expect("the stores open")
    }

    /// The same device after a kill: its session dropped and opened again.
    fn reopen(self) -> Self {
        let Self {
            circle,
            keys,
            dir,
            clock,
            relay,
        } = self;
        drop(circle);
        Self {
            circle: Self::open(&dir, &keys, &clock),
            keys,
            dir,
            clock,
            relay,
        }
    }

    fn now(&self) -> u64 {
        WallClock::now(&*self.clock).0
    }

    async fn tick_at(&self, secs: u64) -> KpMaintenanceOutcome {
        self.clock.to(secs);
        self.circle
            .maintain_key_package()
            .await
            .expect("the tick runs")
    }

    /// The hold of a wake that may send nothing, at `secs`.
    async fn hold_at(&self, secs: u64) {
        self.clock.to(secs);
        let _ = self
            .circle
            .drive_background(BackgroundSends {
                permitted: false,
                window: None,
                epoch: 0,
            })
            .await
            .expect("a hold");
    }

    /// The `KeyPackage` events the relay kept, in the order it was sent them.
    fn published(&self) -> Vec<Event> {
        self.relay
            .published()
            .into_iter()
            .filter(|event| event.kind == KEY_PACKAGE)
            .collect()
    }

    /// The device's first package, acknowledged.
    async fn publish(&self) -> Event {
        self.tick_at(self.now()).await;
        let [first] = self.published().try_into().expect("one package");
        first
    }

    /// The package the tick at `secs` published in place of the current one.
    async fn replaced_at(&self, secs: u64) -> Event {
        let before = self.published().len();
        let outcome = self.tick_at(secs).await;
        assert_eq!(outcome.action, KpMaintenanceAction::RotatedExpiringMaterial);
        let published = self.published();
        assert_eq!(published.len(), before + 1, "one replacement");
        published.last().expect("the replacement").clone()
    }

    async fn refresh_due(&self) -> u64 {
        self.record().await.refresh_at.expect("a refresh time").0
    }

    /// MDK's record of the package. It holds private material: compared,
    /// never printed.
    async fn record(&self) -> KeyPackageLifecycleState {
        self.circle
            .host()
            .reading()
            .await
            .expect("the session reads")
            .key_package_maintenance_status()
            .unwrap_or_else(|_| panic!("the record is read"))
            .expect("a slot is tracked")
    }

    /// Whether the current package is recorded as used up by a Welcome, and
    /// so owes a replacement.
    async fn owes_a_replacement(&self) -> bool {
        let record = self.record().await;
        record.current_key_package_ref.is_some()
            && record.last_consumed_key_package_ref == record.current_key_package_ref
    }

    fn groups(&self) -> usize {
        self.circle
            .get_circles()
            .expect("the circles are read")
            .len()
    }

    /// A second storage handle on the session's database.
    fn store(&self) -> SqliteAccountStorage {
        haven_core::sqlcipher_init::ensure().expect("SQLite initialises");
        SqliteAccountStorage::open_encrypted_with_options(
            StorageConfig::new(self.dir.path()).database_path(),
            &StorageConfig::test_sqlcipher_key().unwrap_or_else(|_| panic!("the test key is read")),
            StorageConfig::test_storage_options(),
        )
        .expect("open a second handle")
    }

    /// How many packages' private material the store holds.
    fn bundles(&self) -> usize {
        self.store()
            .stored_key_package_bundles()
            .expect("the bundles are listed")
            .len()
    }

    /// Edits the record as the store keeps it.
    fn plant(&self, edit: impl FnOnce(&mut KeyPackageLifecycleState)) {
        let store = self.store();
        let records = store
            .maintenance_storage()
            .expect("the store keeps maintenance records");
        let mut state = records
            .key_package_lifecycle(DEFAULT_CIPHERSUITE_ID)
            .expect("read the record")
            .expect("a slot is tracked");
        edit(&mut state);
        records
            .put_key_package_lifecycle(DEFAULT_CIPHERSUITE_ID, &state)
            .expect("plant the record");
    }

    /// Makes a package whose own lifetime is over the current one, its
    /// private material in the store: a device back after its package's
    /// `not_after`. Returns that `not_after`.
    fn plant_expired_current(&self, template: &Event) -> u64 {
        let store = self.store();
        let lifetime = expired_lifetime();
        let expired = mint_like(
            &Planting {
                crypto: RustCrypto::default(),
                store: &store,
            },
            key_package_from_event(template).expect("a package").bytes(),
            &self.keys,
            Twin {
                lifetime: Some(lifetime),
                last_resort: true,
                without_component: None,
            },
        );
        drop(store);
        self.plant(|state| {
            state.current_key_package = Some(
                KeyPackage::new(expired.bytes).with_protocol_profile(ProtocolProfile::Current),
            );
            state.current_key_package_ref = Some(expired.key_package_ref);
            state.current_not_before = Some(MdkTimestamp(lifetime.not_before()));
            state.current_not_after = Some(MdkTimestamp(lifetime.not_after()));
        });
        lifetime.not_after()
    }

    /// What an accept answers of a Welcome `inviter` builds on `package` for
    /// a circle of its own.
    async fn join_on(&self, inviter: &CircleMember, package: &Event) -> Result<(), CircleError> {
        let welcome = invitation(inviter, package, &self.relay).await;
        self.accept(&welcome).await
    }

    async fn accept(&self, welcome: &Event) -> Result<(), CircleError> {
        self.circle
            .process_gift_wrapped_invitation(&self.keys, welcome)
            .await?;
        self.circle.accept_invitation(&welcome.id).await.map(|_| ())
    }
}

/// The Welcome of a circle `inviter` founds with the owner of `package`.
async fn invitation(inviter: &CircleMember, package: &Event, relay: &ScriptedRelay) -> Event {
    let member = MemberKeyPackage {
        key_package_event: package.clone(),
        inbox_relays: vec![relay.url().to_owned()],
        nip65_relays: Vec::new(),
        nip65_write_relays: Vec::new(),
    };
    let config = CircleConfig::new("Joined").with_relays([relay.url().to_owned()]);
    inviter
        .circle
        .create_circle(&inviter.keys, vec![member], &config)
        .await
        .expect("the circle is created")
        .welcome_events
        .pop()
        .expect("a welcome")
        .event
}

fn needs_a_new_invitation(answer: &Result<(), CircleError>) -> bool {
    matches!(answer, Err(CircleError::NeedsNewInvite))
}

/// An `OpenMLS` provider whose storage is the session's own database, so a
/// package built through it leaves its private bundle where the engine keeps
/// its own.
struct Planting<'a> {
    crypto: RustCrypto,
    store: &'a SqliteAccountStorage,
}

impl OpenMlsProvider for Planting<'_> {
    type CryptoProvider = RustCrypto;
    type StorageProvider = <SqliteAccountStorage as cgka_traits::storage::StorageProvider>::Mls;

    fn storage(&self) -> &Self::StorageProvider {
        self.store.mls_storage()
    }

    fn crypto(&self) -> &Self::CryptoProvider {
        &self.crypto
    }
}

/// A package replaced at its refresh, the one that replaced it, and when.
async fn retained_and_current(device: &Device) -> (Event, Event, u64) {
    let retained = device.publish().await;
    let at = device.refresh_due().await;
    let current = device.replaced_at(at).await;
    let kept = device.record().await.retained_private_material;
    assert!(
        kept.len() == 1 && kept[0].replaced_at.0 == at,
        "premise: the grace starts when a relay acknowledged the replacement"
    );
    assert_eq!(device.bundles(), 2, "premise");
    (retained, current, at)
}

/// Has `relay` hang up on every event before it answers, and keeps what it
/// was sent: a relay may hold each of them.
fn hangs_up_noting(relay: &ScriptedRelay) -> Arc<Mutex<Vec<Event>>> {
    let sent: Arc<Mutex<Vec<Event>>> = Arc::default();
    relay.on_publish({
        let sent = Arc::clone(&sent);
        move |event| {
            sent.lock().expect("the events").push(event.clone());
            Verdict::HangUp
        }
    });
    sent
}

fn last_sent(sent: &Mutex<Vec<Event>>) -> Event {
    let last = sent.lock().expect("the events").last().cloned();
    last.expect("premise: sent and never acknowledged")
}

/// A replacement no relay acknowledged, used by a Welcome of `inviter` if
/// there is one, and set aside for another as one of an older generation is.
/// Returns its event and when the other was staged, which no relay has
/// acknowledged either.
async fn set_aside(device: &Device, inviter: Option<&CircleMember>) -> (Event, u64) {
    device.publish().await;
    let due = device.refresh_due().await;
    let sent = hangs_up_noting(&device.relay);
    device.tick_at(due).await;
    let replacement = last_sent(&sent);
    if let Some(inviter) = inviter {
        device.join_on(inviter, &replacement).await.expect("joins");
    }
    device.plant(|state| {
        let pending = state.pending_replacement.as_mut();
        pending.expect("premise: pending").generation_revision = 0;
    });
    let at = due + HOUR;
    device.tick_at(at).await;
    assert!(last_sent(&sent).id != replacement.id, "premise: another");
    assert_eq!(device.bundles(), 3, "premise: every one is kept");
    (replacement, at)
}

// ── Signed once, and no work lost ────────────────────────────────────────────

/// A package's kind-30443 event is signed once. What a relay refused, what it
/// is sent again after a restart, and what the record keeps once it is
/// acknowledged are the same bytes.
#[tokio::test(flavor = "multi_thread")]
async fn a_kp_republish_is_byte_identical_to_the_frozen_signed_event() {
    let device = Device::new();
    let offered: Arc<Mutex<Vec<Event>>> = Arc::default();
    device.relay.on_publish({
        let offered = Arc::clone(&offered);
        move |event| {
            offered.lock().expect("the offers").push(event.clone());
            Verdict::Refuse("blocked: not now".to_owned())
        }
    });
    let at = device.now();
    device.tick_at(at).await;
    let [signed] = offered
        .lock()
        .expect("the offers")
        .clone()
        .try_into()
        .expect("premise: offered once");
    let pending = device.record().await;
    assert!(
        pending.current_key_package.is_none()
            && pending
                .pending_replacement
                .is_some_and(|pending| pending.signed_event.is_some()),
        "nothing is current until a relay acknowledged it"
    );

    let device = device.reopen();
    device.relay.on_publish(|_| Verdict::Keep);
    device.tick_at(at + HOUR).await;

    let kept = device.published();
    assert!(
        kept.len() == 1 && kept[0].as_json() == signed.as_json(),
        "the package was signed again instead of sent again"
    );
    let record = device.record().await;
    assert!(
        record.pending_replacement.is_none()
            && record.current_key_package.as_ref()
                == Some(&key_package_from_event(&signed).expect("a package"))
            && record.authored_signed_event.is_some_and(|artifact| {
                serde_json::from_slice::<Event>(&artifact.bytes)
                    .is_ok_and(|stored| stored == signed)
            }),
        "the record does not hold what the relay acknowledged"
    );
}

/// A kill between making a replacement and its acknowledgement loses nothing:
/// the acknowledged package stays current until then, and the reopened
/// session sends the same signed event and makes no other.
#[tokio::test(flavor = "multi_thread")]
async fn a_replacement_staged_before_a_kill_is_promoted_after_the_reopen() {
    let device = Device::new();
    device.publish().await;
    let first = device.record().await;
    device.relay.refuse(|_| true);
    let due = device.refresh_due().await;
    device.tick_at(due).await;
    let staged = device
        .record()
        .await
        .pending_replacement
        .expect("premise: a replacement no relay took");
    assert_eq!(device.bundles(), 2, "premise");

    let device = device.reopen();
    assert!(
        device.record().await.current_key_package == first.current_key_package,
        "the acknowledged package stays current until the replacement is"
    );
    device.relay.on_publish(|_| Verdict::Keep);
    device.replaced_at(due + HOUR).await;

    let after = device.record().await;
    assert!(
        after.current_key_package.as_ref() == Some(&staged.key_package)
            && after.authored_signed_event == staged.signed_event,
        "another replacement than the one staged was promoted"
    );
    assert_eq!(device.bundles(), 2, "and nothing more was minted");
}

/// A replacement whose signing a kill cut off is signed by the next tick: the
/// same package, and no second private bundle.
#[tokio::test(flavor = "multi_thread")]
async fn a_replacement_a_kill_left_unsigned_is_signed_not_reminted() {
    let device = Device::new();
    device.publish().await;
    device.relay.refuse(|_| true);
    let due = device.refresh_due().await;
    device.tick_at(due).await;
    let mut staged = None;
    device.plant(|state| {
        let pending = state
            .pending_replacement
            .as_mut()
            .expect("premise: a replacement no relay took");
        pending.signed_event = None;
        staged = Some(pending.key_package.clone());
    });

    let device = device.reopen();
    device.relay.on_publish(|_| Verdict::Keep);
    let replacement = device.replaced_at(due + HOUR).await;

    assert!(
        Some(key_package_from_event(&replacement).expect("a package")) == staged,
        "the package was minted again"
    );
    assert_eq!(device.bundles(), 2);
}

// ── A replaced package's 24 hours ────────────────────────────────────────────

/// A replaced package's private material is kept until 24 hours after a relay
/// acknowledged its replacement, and no second longer. The current package's
/// is not touched.
#[tokio::test(flavor = "multi_thread")]
async fn superseded_kp_material_is_kept_for_the_grace_after_its_confirmed_replacement_and_no_longer(
) {
    let device = Device::new();
    let (_, current, replaced) = retained_and_current(&device).await;

    device.hold_at(replaced + GRACE - 1).await;
    assert_eq!(device.bundles(), 2, "inside the grace it is kept");

    device.hold_at(replaced + GRACE).await;
    assert_eq!(device.bundles(), 1, "at its end it is deleted");
    let record = device.record().await;
    assert!(record.retained_private_material.is_empty());
    let alice = CircleMember::new();
    assert!(
        device.join_on(&alice, &current).await.is_ok(),
        "the key left is not the current package's"
    );
}

/// No relay acknowledges the replacement: no grace has begun, and a package
/// relays may still serve is kept past the 24 hours.
#[tokio::test(flavor = "multi_thread")]
async fn a_package_whose_replacement_no_relay_took_is_kept_past_the_grace() {
    let device = Device::new();
    let first = device.publish().await;
    device.relay.refuse(|_| true);
    let due = device.refresh_due().await;
    device.tick_at(due).await;
    assert_eq!(device.bundles(), 2, "premise: a replacement was made");

    device.hold_at(due + 2 * GRACE).await;

    assert_eq!(device.bundles(), 2);
    let alice = CircleMember::new();
    assert!(
        device.join_on(&alice, &first).await.is_ok(),
        "the package relays still serve no longer opens a Welcome"
    );
}

/// A replacement set aside before any relay acknowledged one has no grace
/// yet, whatever the clock reads: its 24 hours run from the acknowledgement
/// that follows.
#[tokio::test(flavor = "multi_thread")]
async fn a_package_set_aside_before_an_acknowledgement_is_kept_for_the_grace_after_it() {
    let device = Device::new();
    let (unused, at) = set_aside(&device, None).await;
    let acknowledged = at + GRACE + HOUR;
    for before in [at - 1, acknowledged - 1] {
        device.hold_at(before).await;
        assert_eq!(device.bundles(), 3, "no grace has begun");
    }

    device.relay.on_publish(|_| Verdict::Keep);
    device.replaced_at(acknowledged).await;

    device.hold_at(acknowledged + GRACE - 1).await;
    assert_eq!(device.bundles(), 3, "inside the grace it is kept");
    device.hold_at(acknowledged + GRACE).await;
    assert_eq!(device.bundles(), 1, "at its end it is deleted");
    let alice = CircleMember::new();
    assert!(
        needs_a_new_invitation(&device.join_on(&alice, &unused).await),
        "the key left is the one set aside"
    );
}

/// One a Welcome had used by then is kept 24 hours from when it was set
/// aside, and the acknowledgement that follows does not move that.
#[tokio::test(flavor = "multi_thread")]
async fn a_used_package_set_aside_before_an_acknowledgement_is_kept_for_the_grace_after_that() {
    let (alice, carol, device) = (CircleMember::new(), CircleMember::new(), Device::new());
    let (used, at) = set_aside(&device, Some(&alice)).await;
    device.relay.on_publish(|_| Verdict::Keep);
    let acknowledged = at + HOUR;
    device.replaced_at(acknowledged).await;

    device.hold_at(at + GRACE - 1).await;
    assert_eq!(device.bundles(), 3, "inside the grace it is kept");
    device.hold_at(at + GRACE).await;
    assert_eq!(device.bundles(), 2, "at its end it is deleted");
    assert!(
        needs_a_new_invitation(&device.join_on(&carol, &used).await),
        "the key deleted is not the used one's"
    );
    device.hold_at(acknowledged + GRACE).await;
    assert_eq!(device.bundles(), 1, "and the first one's at its own");
}

/// The grace never outlives the package: one whose `not_after` comes first
/// goes at its `not_after`.
#[tokio::test(flavor = "multi_thread")]
async fn a_superseded_package_goes_at_its_not_after_when_that_ends_the_grace_first() {
    let device = Device::new();
    device.publish().await;
    let due = device.refresh_due().await;
    let not_after = due + 2 * HOUR;
    device.plant(|state| state.current_not_after = Some(MdkTimestamp(not_after)));
    device.replaced_at(due).await;
    assert_eq!(device.bundles(), 2, "premise: retained");

    device.hold_at(not_after - 1).await;
    assert_eq!(device.bundles(), 2);
    device.hold_at(not_after).await;
    assert_eq!(device.bundles(), 1, "kept past the package's own lifetime");
}

/// A later replacement leaves an earlier package's grace where it was.
#[tokio::test(flavor = "multi_thread")]
async fn a_second_promotion_never_extends_a_retained_packages_grace() {
    let (alice, device) = (CircleMember::new(), Device::new());
    let (_, second, replaced) = retained_and_current(&device).await;
    device.join_on(&alice, &second).await.expect("joins");
    let again = replaced + 2 * HOUR;
    device.replaced_at(again).await;
    assert_eq!(device.bundles(), 3, "premise: two are retained");

    device.hold_at(replaced + GRACE - 1).await;
    assert_eq!(device.bundles(), 3);
    device.hold_at(replaced + GRACE).await;
    assert_eq!(device.bundles(), 2, "the first goes at its own end");
    device.hold_at(again + GRACE - 1).await;
    assert_eq!(device.bundles(), 2);
    device.hold_at(again + GRACE).await;
    assert_eq!(device.bundles(), 1, "and the second at its own");
}

/// A clock set back below the start of a grace ends it: read earlier than the
/// moment it began, the clock cannot measure it, and would hold the key for
/// as long as it was set back.
#[tokio::test(flavor = "multi_thread")]
async fn a_clock_set_back_below_a_retained_packages_grace_start_ends_it() {
    let device = Device::new();
    let (retained, _, replaced) = retained_and_current(&device).await;
    device.hold_at(replaced).await;
    assert_eq!(device.bundles(), 2, "at its start the grace runs");

    device.hold_at(replaced - 1).await;

    assert_eq!(device.bundles(), 1);
    let alice = CircleMember::new();
    assert!(
        needs_a_new_invitation(&device.join_on(&alice, &retained).await),
        "the key deleted is not the replaced package's"
    );
}

/// A Welcome built on the replaced package joins within its grace. Having
/// been used ends the grace no sooner: another Welcome may be on its way.
#[tokio::test(flavor = "multi_thread")]
async fn a_welcome_built_on_the_superseded_package_joins_within_the_grace_and_its_key_goes_at_its_end(
) {
    let (alice, device) = (CircleMember::new(), Device::new());
    let (retained, _, replaced) = retained_and_current(&device).await;
    device.clock.to(replaced + GRACE - 1);
    device
        .join_on(&alice, &retained)
        .await
        .expect("a Welcome within the grace joins");
    assert_eq!(device.groups(), 1);

    device.hold_at(replaced + GRACE - 1).await;
    assert_eq!(device.bundles(), 2);
    device.hold_at(replaced + GRACE).await;
    assert_eq!(device.bundles(), 1, "the used key is deleted");
    assert!(device.record().await.retained_private_material.is_empty());
}

/// After the grace a Welcome built on the replaced package opens nothing:
/// only a new invitation reaches this device.
#[tokio::test(flavor = "multi_thread")]
async fn a_welcome_built_on_the_superseded_package_needs_a_new_invite_after_the_grace() {
    let (alice, device) = (CircleMember::new(), Device::new());
    let (retained, current, replaced) = retained_and_current(&device).await;
    let on_its_way = invitation(&alice, &retained, &device.relay).await;

    device.hold_at(replaced + GRACE).await;

    assert!(needs_a_new_invitation(&device.accept(&on_its_way).await));
    assert_eq!(device.groups(), 0);
    device
        .join_on(&alice, &current)
        .await
        .expect("a new invitation joins");
}

// ── What a Welcome used up ───────────────────────────────────────────────────

/// Once a Welcome used the published package up, a replacement is published
/// in its slot, and the used one's key goes 24 hours after that.
#[tokio::test(flavor = "multi_thread")]
async fn a_welcome_that_consumed_our_package_owes_a_replacement() {
    let (alice, device) = (CircleMember::new(), Device::new());
    let published = device.publish().await;
    assert!(!device.owes_a_replacement().await);
    device.join_on(&alice, &published).await.expect("joins");
    assert!(device.owes_a_replacement().await);

    let at = device.now() + REPLACES_A_CONSUMED_ONE;
    let replacement = device.replaced_at(at).await;

    assert!(
        kp_event_d_tag(&replacement) == kp_event_d_tag(&published),
        "the replacement is in another slot"
    );
    assert!(!device.owes_a_replacement().await);
    device.hold_at(at + GRACE - 1).await;
    assert_eq!(device.bundles(), 2);
    device.hold_at(at + GRACE).await;
    assert_eq!(device.bundles(), 1, "the used key is deleted");
}

/// A relay may hold a package whose acknowledgement never arrived, and an
/// inviter may use it. When it is acknowledged at last it is current and
/// already used up: its replacement is still owed, and made.
#[tokio::test(flavor = "multi_thread")]
async fn a_package_consumed_before_its_acknowledgement_still_owes_a_replacement() {
    let (alice, device) = (CircleMember::new(), Device::new());
    let sent = hangs_up_noting(&device.relay);
    let at = device.now();
    device.tick_at(at).await;
    let early = last_sent(&sent);
    device.join_on(&alice, &early).await.expect("joins");

    device.relay.on_publish(|_| Verdict::Keep);
    device.tick_at(at + HOUR).await;
    device.tick_at(at + 2 * HOUR).await;

    let published = device.published();
    assert!(
        published.len() == 2 && published[0].id == early.id,
        "the used package, acknowledged, and its replacement"
    );
    assert!(!device.owes_a_replacement().await);
}

/// The end of a replaced package's grace leaves the record that the current
/// one was used up alone: that replacement is still owed, and made.
#[tokio::test(flavor = "multi_thread")]
async fn a_grace_sweep_keeps_the_current_packages_consumption_record() {
    let (alice, device) = (CircleMember::new(), Device::new());
    let (_, current, replaced) = retained_and_current(&device).await;
    device.join_on(&alice, &current).await.expect("joins");
    assert!(device.owes_a_replacement().await, "premise");

    device.hold_at(replaced + GRACE).await;

    assert_eq!(device.bundles(), 1, "premise: the grace ended");
    assert!(device.owes_a_replacement().await);
    device.replaced_at(replaced + GRACE + HOUR).await;
}

/// Joins on the replaced package and on the current one, `retained_first` or
/// last, with a kill after them if `killed`: the current one's replacement is
/// owed, the replaced one's use is on its record, its grace is what it was,
/// and the owed replacement is made.
async fn both_used(retained_first: bool, killed: bool) {
    let (alice, mut device) = (CircleMember::new(), Device::new());
    let (retained, current, replaced) = retained_and_current(&device).await;
    let order = if retained_first {
        [&retained, &current]
    } else {
        [&current, &retained]
    };
    for package in order {
        device.join_on(&alice, package).await.expect("joins");
    }
    if killed {
        device = device.reopen();
    }

    assert!(device.owes_a_replacement().await);
    let kept = device.record().await.retained_private_material;
    assert!(kept.len() == 1 && kept[0].consumed && kept[0].replaced_at.0 == replaced);
    device.hold_at(replaced + GRACE - 1).await;
    assert_eq!(device.bundles(), 2);
    device.hold_at(replaced + GRACE).await;
    assert_eq!(device.bundles(), 1, "the replaced package's key is deleted");
    assert!(device.owes_a_replacement().await);
    device.replaced_at(replaced + GRACE + HOUR).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_retained_packages_consumption_survives_a_later_join_on_the_current_package() {
    both_used(true, false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_retained_packages_consumption_survives_a_later_join_and_a_restart() {
    both_used(true, true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_join_on_a_retained_package_keeps_the_current_packages_consumption() {
    both_used(false, true).await;
}

/// A replaced package a Welcome already used opens a second invitation built
/// on it until its grace ends, and none after.
#[tokio::test(flavor = "multi_thread")]
async fn a_second_invitation_on_a_consumed_retained_package_opens_until_the_grace_ends() {
    let (alice, carol, device) = (CircleMember::new(), CircleMember::new(), Device::new());
    let (retained, _, replaced) = retained_and_current(&device).await;
    let third = invitation(&carol, &retained, &device.relay).await;
    device.join_on(&alice, &retained).await.expect("joins");
    device.hold_at(replaced + GRACE - 1).await;
    device
        .join_on(&carol, &retained)
        .await
        .expect("the second joins too");
    assert_eq!(device.groups(), 2);

    device.hold_at(replaced + GRACE).await;

    assert!(needs_a_new_invitation(&device.accept(&third).await));
    assert_eq!(device.groups(), 2);
}

/// A record that names the replaced package as the last one used — as a store
/// written before each package carried its own mark has it — keeps that
/// through the next join, which moves it onto the package it names.
#[tokio::test(flavor = "multi_thread")]
async fn a_consumption_a_kill_left_in_the_record_is_kept_through_the_next_join() {
    let (alice, device) = (CircleMember::new(), Device::new());
    let (_, current, _) = retained_and_current(&device).await;
    device.plant(|state| {
        let kept = &state.retained_private_material[0];
        assert!(!kept.consumed, "premise: its own mark is not set");
        state.last_consumed_key_package_ref = Some(kept.key_package_ref.clone());
    });

    let device = device.reopen();
    device.join_on(&alice, &current).await.expect("joins");

    assert!(device.owes_a_replacement().await);
    assert!(
        device.record().await.retained_private_material[0].consumed,
        "the next join overwrote what the record said of the replaced package"
    );
}

// ── The end of a package's own lifetime ──────────────────────────────────────

/// A current package whose own lifetime is over, as its bytes say it and not
/// only its record, is deleted like any other; the slot stays this device's,
/// and the next tick fills it.
#[tokio::test(flavor = "multi_thread")]
async fn an_expired_key_package_bundle_is_still_deleted() {
    let device = Device::new();
    let template = device.publish().await;
    let not_after = device.plant_expired_current(&template);
    assert!(not_after <= device.now(), "premise: it has expired");
    assert_eq!(
        device.bundles(),
        2,
        "the first package, and the expired one"
    );

    device.hold_at(device.now()).await;

    assert_eq!(device.bundles(), 1, "only the expired one went");
    let record = device.record().await;
    assert!(record.current_key_package.is_none());
    let at = device.now() + HOUR;
    device.tick_at(at).await;
    let published = device.published();
    assert!(
        published.len() == 2 && kp_event_d_tag(&published[1]) == kp_event_d_tag(&template),
        "the slot does not survive for the replacement"
    );
}

/// The `not_after` bound deletes nothing it should not: a package is kept to
/// the last second of its lifetime, past its refresh included, and goes at
/// `not_after` itself. A device with nothing tracked has nothing to delete.
#[tokio::test(flavor = "multi_thread")]
async fn the_expiry_sweep_spares_everything_short_of_not_after() {
    let device = Device::new();
    let start = device.now();
    device.hold_at(start).await;
    assert_eq!(device.bundles(), 0);

    let published = device.publish().await;
    let package = key_package_from_event(&published).expect("a package");
    let not_after = key_package_metadata(&package)
        .unwrap_or_else(|_| panic!("the package is read"))
        .not_after;
    for live in [device.refresh_due().await, not_after - 1] {
        device.hold_at(live).await;
        assert_eq!(device.bundles(), 1, "a live package is kept");
        assert!(
            device.record().await.current_key_package.as_ref() == Some(&package),
            "another package is current"
        );
    }

    device.hold_at(not_after).await;
    assert_eq!(device.bundles(), 0, "the bound is inclusive");
    assert!(device.record().await.current_key_package.is_none());
}

/// An acknowledged replacement becomes current although the package it
/// replaces has expired by its own bytes: an expired one holds no replacement
/// up, and its key goes at its bound.
#[tokio::test(flavor = "multi_thread")]
async fn an_acked_replacement_is_promoted_even_when_a_retired_bundle_has_expired() {
    let device = Device::new();
    let template = device.publish().await;
    device.plant_expired_current(&template);
    let due = device.refresh_due().await;
    let not_after = due + 2 * HOUR;
    device.plant(|state| state.current_not_after = Some(MdkTimestamp(not_after)));

    let replacement = device.replaced_at(due).await;

    assert!(
        device.record().await.current_key_package.as_ref()
            == Some(&key_package_from_event(&replacement).expect("a package")),
        "the acknowledged replacement is not current"
    );
    let held = device.bundles();
    device.hold_at(not_after).await;
    assert_eq!(device.bundles(), held - 1, "the expired one's key stays");
}

// ── What is never advertised, shown or readable ──────────────────────────────

/// A heal re-advertises a package only while it is the one to invite with.
/// Its own relay fell back to an older publication, which is what a heal is
/// for: a package a Welcome used up, and one no inviter accepts any more, are
/// replaced instead of sent again.
#[tokio::test(flavor = "multi_thread")]
async fn a_used_or_outdated_package_is_replaced_and_never_healed() {
    for used in [true, false] {
        let (alice, device) = (CircleMember::new(), Device::new());
        let (first, current, replaced) = retained_and_current(&device).await;
        device
            .relay
            .answer(|_| true, vec![Frame::Event(first), Frame::Eose]);
        if used {
            device.join_on(&alice, &current).await.expect("joins");
        } else {
            let outdated = pre_migration(&device.keys);
            device.plant(|state| {
                state.current_key_package = Some(KeyPackage::new(outdated));
            });
        }

        device.tick_at(replaced + HOUR).await;

        let sent = device.published();
        assert_eq!(sent.len(), 3, "used: {used}");
        assert!(
            sent[2].id != current.id && sent[2].content != current.content,
            "a package nobody can be invited with was sent again, used: {used}"
        );
    }
}

/// The record names a slot, its events, its relays and its packages: none of
/// them renders.
#[tokio::test(flavor = "multi_thread")]
async fn key_package_state_debug_redacts_the_slot_the_events_and_the_relays() {
    let device = Device::new();
    let (retained, current, _) = retained_and_current(&device).await;
    let state = device
        .circle
        .host()
        .key_package_state()
        .await
        .expect("the record is read");
    assert!(
        state
            .current
            .as_ref()
            .is_some_and(|held| held.0 == current.id),
        "premise: the state names the current event"
    );
    let slot = kp_event_d_tag(&current).expect("a slot");
    haven_core::assert_debug_redacted!(
        &state,
        "KeyPackageState",
        &[
            slot.as_str(),
            &retained.id.to_hex(),
            &current.id.to_hex(),
            &device.keys.public_key().to_hex(),
            device.relay.url(),
            &current.content,
        ]
    );
}

/// The record — slot, signed event, package — sits in the MLS database, and
/// none of it is readable in the file or its sidecars.
#[tokio::test(flavor = "multi_thread")]
async fn the_tracked_key_package_is_encrypted_at_rest() {
    let device = Device::new();
    let published = device.publish().await;
    let slot = kp_event_d_tag(&published).expect("a slot");
    let record = device.record().await;
    assert!(
        record.stable_slot_id == slot && record.authored_signed_event.is_some(),
        "premise: the record holds what is scanned for"
    );
    let package = key_package_from_event(&published).expect("a package");
    let needles: [Vec<u8>; 4] = [
        slot.into_bytes(),
        published.id.to_hex().into_bytes(),
        published.sig.to_string().into_bytes(),
        package.bytes().to_vec(),
    ];

    let Device {
        circle, dir, relay, ..
    } = device;
    let db = StorageConfig::new(dir.path()).database_path();
    let scan = |phase: &str| {
        let mut scanned = false;
        for suffix in ["", "-wal", "-shm", "-journal"] {
            let mut path = db.clone().into_os_string();
            path.push(suffix);
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            scanned |= !bytes.is_empty();
            for needle in &needles {
                assert!(
                    !bytes.windows(needle.len()).any(|w| w == needle.as_slice()),
                    "a tracked KeyPackage value is readable at rest ({phase})"
                );
            }
        }
        assert!(scanned, "the scan must have read the database ({phase})");
    };
    scan("session open");
    drop(circle);
    scan("session closed");
    drop(relay);
}
