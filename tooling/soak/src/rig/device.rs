//! One simulated device: a real store, a real manager, a real engine.
//!
//! Nothing here is a stand-in for the subject. A device is a `CircleManager`
//! over its own `SQLCipher` store in its own directory, optionally wrapped in a
//! `LiveSyncCore`. What a circle sends leaves through MDK's runtime and the
//! session's own transport, and what has no send record (relay lists, key
//! packages, profiles) through haven-core's own `RelayManager` — so a Rule-13
//! ack is the same ack production waits for, not one the harness invented.
//!
//! # Secret hygiene, and the one residual
//!
//! Every raw secret byte this harness materialises is `Zeroizing`
//! ([`SimDevice::secret_hex_for_declaration`] is the only place it does).
//! `nostr::Keys` itself CANNOT be zeroized — the type implements no `Zeroize`
//! at the pinned version, so neither `Zeroizing<Keys>` nor a `ZeroizeOnDrop`
//! derive over it compiles — and that residual is recorded rather than papered
//! over with a wrapper that would zero a copy while the original stays.

use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use haven_core::circle::CircleManager;
use haven_core::nostr::mls::build_kp_maintenance_events;
use haven_core::nostr::mls::storage::{is_session_live, StorageConfig};
use haven_core::nostr::mls::types::GroupId;
use haven_core::nostr::mls::CommitStanding;
use haven_core::nostr::mls::TestOpenOptions;
use haven_core::relay::live_sync::config::REDIAL_INTERVAL_SECS;
use haven_core::relay::live_sync::{
    BacklogOutcome, CircleSpec, Claim, LiveSyncCore, LiveSyncEvent,
};
use haven_core::relay::runtime_transport::SendsLatch;
use haven_core::relay::RelayManager;
use haven_core::test_seams::{MonotonicClock, StoredReads, WallClock};
use nostr::prelude::Keys;
use tokio::sync::broadcast::error::TryRecvError;
use tokio::sync::broadcast::Receiver;
use zeroize::Zeroizing;

use crate::clock::{DeviceClocks, PolicyNow, WallNow};
use crate::nemesis::types::DeviceOp;
use crate::rig::address_map::{endpoint_map, AliasBook};
use crate::rig::{CircleTag, DeviceTag, RelayTag, RigError, SimCircle, Step};

/// How often [`SimDevice::unread_input_taken_in`] reads the hold: the
/// scenarios' condition poll.
const HOLD_POLL: std::time::Duration = std::time::Duration::from_millis(20);

/// A circle's roster as one device holds it. No `Debug`: it is a list of
/// public keys.
#[derive(Clone, PartialEq, Eq)]
pub enum Roster {
    /// Every commit of this device's is settled, and this is who is in.
    Converged {
        /// The members, by public key hex.
        members: Vec<String>,
        /// Whether this device's own copy was removed.
        removed: bool,
    },
    /// A commit of this device's is staged and unresolved.
    InFlight,
    /// The session does not answer for the circle.
    Absent,
}

/// What a device has seen on its engine bus.
///
/// Counts only: the bus carries decrypted locations, sender pubkeys and
/// gift-wrap JSON, none of which this type keeps. Its `Debug` buckets even the
/// counts, because an exact magnitude is a fingerprint of the run.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct DeviceLedger {
    locations: u64,
    group_updates: u64,
    welcomes: u64,
    unrecoverable: u64,
    statuses: u64,
    lagged: u64,
    per_circle: std::collections::BTreeMap<CircleTag, u64>,
}

impl DeviceLedger {
    /// Decrypted locations delivered.
    #[must_use]
    pub const fn locations(&self) -> u64 {
        self.locations
    }

    /// Roster/epoch updates delivered.
    #[must_use]
    pub const fn group_updates(&self) -> u64 {
        self.group_updates
    }

    /// Gift-wrapped invitations delivered.
    #[must_use]
    pub const fn welcomes(&self) -> u64 {
        self.welcomes
    }

    /// Terminal per-circle verdicts delivered.
    #[must_use]
    pub const fn unrecoverable(&self) -> u64 {
        self.unrecoverable
    }

    /// Sync-status signals delivered.
    #[must_use]
    pub const fn statuses(&self) -> u64 {
        self.statuses
    }

    /// Bus events dropped because the consumer fell behind. Anything but zero
    /// means the ledger under-counts and a delivery oracle reading it would be
    /// answering from an incomplete record.
    #[must_use]
    pub const fn lagged(&self) -> u64 {
        self.lagged
    }

    /// Locations delivered for one circle.
    #[must_use]
    pub fn deliveries_for(&self, circle: CircleTag) -> u64 {
        self.per_circle.get(&circle).copied().unwrap_or(0)
    }

    /// Everything delivered, of every kind.
    #[must_use]
    pub const fn total(&self) -> u64 {
        self.locations + self.group_updates + self.welcomes + self.unrecoverable + self.statuses
    }
}

// Bucketed: an exact delivery count is a magnitude of the world's behaviour.
impl fmt::Debug for DeviceLedger {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let bucket = |count: u64| crate::rig::sim_magnitude(usize::try_from(count).unwrap_or(5));
        f.debug_struct("DeviceLedger")
            .field("locations", &bucket(self.locations))
            .field("group_updates", &bucket(self.group_updates))
            .field("welcomes", &bucket(self.welcomes))
            .field("unrecoverable", &bucket(self.unrecoverable))
            .field("statuses", &bucket(self.statuses))
            .field("lagged", &bucket(self.lagged))
            .field(
                "per_circle",
                &crate::rig::sim_magnitude(self.per_circle.len()),
            )
            .finish()
    }
}

/// Whether a dial that failed by `failed` no longer keeps the session from
/// dialling again at `now`, both on its uptime.
fn past_the_redial_wait(failed: Duration, now: Duration) -> bool {
    now.saturating_sub(failed) >= Duration::from_secs(REDIAL_INTERVAL_SECS)
}

/// One device in the world.
pub struct SimDevice {
    /// This device's handle — the only spelling of it anywhere.
    pub tag: DeviceTag,
    /// The device's identity. NOT `Zeroizing`: see the module docs.
    pub keys: Keys,
    /// The store's directory, retained so a restart reopens the same `SQLite`
    /// file rather than a fresh one (which would prove nothing).
    pub dir: tempfile::TempDir,
    /// The manager. An `Option` because a restart must be able to DROP it: the
    /// Rule-14 guard is released by the last `Arc` going away, and a field that
    /// cannot be emptied makes every restart arm vacuous.
    pub circle: Option<Arc<CircleManager>>,
    /// The engine. Also an `Option`, and dropped BEFORE the manager on a
    /// restart: it holds `Arc` clones of the manager and of the processor, and
    /// `stop()` takes `&self`, so stopping alone releases nothing.
    pub core: Option<LiveSyncCore>,
    /// The harness's own publish and fetch plane — haven-core's own client, so
    /// a publish is the production publish. Never the session's pool
    /// ([`CircleManager::drive_pool`]), which the engine closes at every pause.
    pub relays: RelayManager,
    /// Whether the engine is paused. "Offline" is realised as the engine's own
    /// pause/resume, which is the only in-process way to stop receiving
    /// without dropping the session.
    pub offline: bool,
    /// How far this device's POLICY clock is stepped from wall time. Never
    /// applied to a cursor, anchor or processor window (see [`crate::clock`]).
    pub policy_offset_secs: i64,
    /// The clocks its session is opened on, kept across a restart. Stepped
    /// with every other device's or not at all ([`crate::clock`]).
    clocks: Arc<DeviceClocks>,
    /// What the bridge ends at a stop of the sharing task: the epoch every
    /// location send of this process is made in.
    sends: Arc<SendsLatch>,
    /// Each plane a send of this device was proved to have found down, and
    /// when, on its session's uptime ([`Self::dial_due`]).
    unreached: Mutex<Vec<(RelayTag, Duration)>>,
    bus_rx: Option<Receiver<LiveSyncEvent>>,
    specs: Vec<CircleSpec>,
    /// The gift-wrap plane its engine subscribes on: its OWN endpoint on the
    /// world's inbox plane, so a welcome crosses the same partition its engine
    /// does. What a member's key package STORES as its inbox relays stays
    /// canonical ([`Self::stored_inbox`]).
    inbox_relays: Vec<String>,
    /// Each plane's STORED address and the device's own endpoint on it: what
    /// the session's sends and the live plane's dials swap a stored address
    /// for (`rig/address_map.rs`).
    routes: Vec<(String, String)>,
    /// The canonical addresses of its inbox and key-package lists, as an
    /// inviter learns them.
    stored_inbox: Vec<String>,
    stored_key_package: Vec<String>,
    /// The endpoints standing for addresses no plane serves, shared by every
    /// address map built for this device and kept across a restart.
    aliases: Arc<AliasBook>,
    ledger: DeviceLedger,
    /// The raw gift wraps its engine handed up as Welcomes, not yet taken: the
    /// app processes the one the bus carries, and so does an arm.
    welcome_wraps: Vec<String>,
    /// Every [`DeviceOp::label`] this device took, in the order it took them:
    /// what `coverage.log` reads, so a triple names an operation that really
    /// happened rather than one a schedule or an arm meant to apply.
    applied_ops: Vec<&'static str>,
}

impl SimDevice {
    /// Opens a fresh device: new keys, new directory, new store. Every relay
    /// in `relays` is its inbox, its key-package list and a plane it dials as
    /// named.
    ///
    /// # Errors
    ///
    /// [`RigError::Core`] with [`Step::OpenStore`] if the store cannot be
    /// opened — which includes another live session already holding it
    /// (Rule 14).
    pub fn open(tag: DeviceTag, relays: &[String]) -> Result<Self, RigError> {
        Self::open_behind(
            tag,
            relays
                .iter()
                .map(|url| (url.clone(), url.clone()))
                .collect(),
            relays.to_vec(),
            (relays.to_vec(), relays.to_vec()),
            Vec::new(),
        )
    }

    /// Opens a device that dials each stored address of `routes` at its own
    /// endpoint, subscribes for its invitations on `inbox_own`, lists the
    /// canonical `(inbox, key package)` addresses an inviter learns, and holds
    /// `aliases` to stand for addresses no plane serves.
    ///
    /// # Errors
    ///
    /// As [`Self::open`].
    pub(crate) fn open_behind(
        tag: DeviceTag,
        routes: Vec<(String, String)>,
        inbox_own: Vec<String>,
        (stored_inbox, stored_key_package): (Vec<String>, Vec<String>),
        aliases: Vec<String>,
    ) -> Result<Self, RigError> {
        let dir = tempfile::TempDir::new().map_err(|_| RigError::Core(Step::OpenStore))?;
        let mut device = Self {
            tag,
            keys: Keys::generate(),
            dir,
            circle: None,
            core: None,
            relays: RelayManager::new(),
            offline: false,
            policy_offset_secs: 0,
            clocks: Arc::new(DeviceClocks::new()),
            sends: Arc::default(),
            unreached: Mutex::default(),
            bus_rx: None,
            specs: Vec::new(),
            inbox_relays: inbox_own,
            routes,
            stored_inbox,
            stored_key_package,
            aliases: AliasBook::new(aliases),
            ledger: DeviceLedger::default(),
            welcome_wraps: Vec::new(),
            applied_ops: Vec::new(),
        };
        device.reopen_manager()?;
        Ok(device)
    }

    /// Opens the device's store, on its own clocks and behind its own address
    /// map, over a drive pool of its own: the one place the rig opens a
    /// session, at the first open and after a kill alike.
    ///
    /// # Errors
    ///
    /// [`RigError::Core`] with [`Step::OpenStore`] if the store cannot be
    /// opened — which includes a live session still holding it (Rule 14).
    pub(crate) fn reopen_manager(&mut self) -> Result<(), RigError> {
        let mut options = TestOpenOptions::default();
        options.wall = Arc::clone(&self.clocks) as _;
        options.uptime = Arc::clone(&self.clocks) as _;
        options.convergence = Some(Arc::clone(&self.clocks) as _);
        options.relay_map = Some(Arc::new(self.endpoint_route()));
        self.sends = Arc::default();
        let manager = CircleManager::new_on_clocks_for_test(
            self.dir.path(),
            &self.keys,
            Arc::new(RelayManager::new()),
            Arc::clone(&self.sends),
            options,
        )
        .map_err(|_| RigError::Core(Step::OpenStore))?;
        self.circle = Some(Arc::new(manager));
        Ok(())
    }

    /// The device's session clocks.
    #[must_use]
    pub const fn clocks(&self) -> &Arc<DeviceClocks> {
        &self.clocks
    }

    /// What its session's wall clock reads, in milliseconds: the instant a
    /// caller hands the calls that take one. Never rendered.
    #[must_use]
    pub fn now_ms(&self) -> u64 {
        self.clocks.now_ms()
    }

    /// The epoch a location send is made in, as the bridge reads it before one.
    #[must_use]
    pub fn sends_epoch(&self) -> u64 {
        self.sends.epoch()
    }

    /// The device's manager.
    ///
    /// # Errors
    ///
    /// [`RigError::SessionNotLive`] if the device is between a kill and its
    /// reopen — a caller reaching for a manager that is deliberately gone is a
    /// rig bug, not a subject defect.
    pub fn manager(&self) -> Result<&Arc<CircleManager>, RigError> {
        self.circle.as_ref().ok_or(RigError::SessionNotLive)
    }

    /// What the device's store holds of `group`, and under each of `ids`.
    ///
    /// # Errors
    ///
    /// [`RigError::Core`] with [`Step::ReadConvergenceState`] if the store
    /// cannot say, or the engine does not answer for the circle
    /// ([`Self::answers_for`]).
    pub async fn stored_reads(
        &self,
        group: &GroupId,
        ids: &[[u8; 32]],
    ) -> Result<StoredReads, RigError> {
        self.manager()?
            .stored_reads_for_test(group, ids)
            .await
            .map_err(|_| RigError::Core(Step::ReadConvergenceState))
    }

    /// Whether the engine answers for `group`: it is hydrated, not
    /// quarantined and not disbanded.
    ///
    /// # Errors
    ///
    /// As [`Self::manager`].
    pub fn answers_for(&self, group: &GroupId) -> Result<bool, RigError> {
        Ok(self.manager()?.host().read_groups(|groups| {
            groups
                .recovery(group)
                .is_some_and(|held| !held.quarantined && !held.unread && !held.disbanded)
        }))
    }

    /// Whether the session holds input for `group` it has not taken in, which
    /// is what gates the circle's sends: the product's own read.
    ///
    /// # Errors
    ///
    /// [`RigError::Core`] with [`Step::ReadGatingRows`] if the session does
    /// not hold the circle.
    pub fn gated(&self, group: &GroupId) -> Result<bool, RigError> {
        self.manager()?
            .host()
            .read_groups(|groups| groups.recovery(group))
            .map(|held| held.stored_input)
            .ok_or(RigError::Core(Step::ReadGatingRows))
    }

    /// `group`'s epoch on this device. Never rendered.
    ///
    /// # Errors
    ///
    /// [`RigError::Core`] with [`Step::ReadEpoch`] if the session does not
    /// answer for the circle.
    pub fn epoch(&self, group: &GroupId) -> Result<u64, RigError> {
        self.manager()?
            .group_epoch(group)
            .map_err(|_| RigError::Core(Step::ReadEpoch))
    }

    /// `group`'s roster as this device holds it.
    ///
    /// # Errors
    ///
    /// As [`Self::manager`].
    pub fn roster(&self, group: &GroupId) -> Result<Roster, RigError> {
        Ok(self.manager()?.host().read_groups(|groups| {
            let Some(held) = groups.recovery(group) else {
                return Roster::Absent;
            };
            if held.commit != CommitStanding::None {
                return Roster::InFlight;
            }
            groups
                .member_pubkeys(group)
                .map_or(Roster::Absent, |members| Roster::Converged {
                    members,
                    removed: held.removed,
                })
        }))
    }

    /// The device's engine.
    ///
    /// # Errors
    ///
    /// [`RigError::SessionNotLive`] if no engine is running.
    pub fn engine(&self) -> Result<&LiveSyncCore, RigError> {
        self.core.as_ref().ok_or(RigError::SessionNotLive)
    }

    /// The device's identity public key, hex-encoded — how a welcome names its
    /// recipient. Never rendered.
    #[must_use]
    pub fn pubkey_hex(&self) -> String {
        self.keys.public_key().to_hex()
    }

    /// The device's secret key in the one raw encoding the needle manifest
    /// must be able to search for.
    ///
    /// `Zeroizing` because this is the only place the harness materialises a
    /// secret as bytes, and a declaration that outlives its use in the heap is
    /// exactly what Rule 7 is about.
    #[must_use]
    pub fn secret_hex_for_declaration(&self) -> Zeroizing<String> {
        Zeroizing::new(self.keys.secret_key().to_secret_hex())
    }

    /// The `session.sqlite` path — the key the Rule-14 registry is keyed by.
    ///
    /// Taking the directory instead would compute a key nothing is registered
    /// under, and every liveness answer would be a vacuous `false`.
    #[must_use]
    pub fn session_db_path(&self) -> PathBuf {
        StorageConfig::new(self.dir.path()).database_path()
    }

    /// Whether this device's session is currently held.
    ///
    /// # Errors
    ///
    /// [`RigError::Core`] with [`Step::ReadSessionLiveness`] if the path
    /// cannot be reduced to a registry key.
    pub fn session_is_live(&self) -> Result<bool, RigError> {
        is_session_live(&self.session_db_path())
            .map_err(|_| RigError::Core(Step::ReadSessionLiveness))
    }

    /// How many bytes this device's session store holds on disk: the database
    /// file plus its write-ahead log, which under WAL journalling is where a
    /// flood's rows sit until a checkpoint folds them in.
    ///
    /// A raw count, compared in process and never rendered (decision 0.31).
    ///
    /// # Errors
    ///
    /// [`RigError::Core`] with [`Step::ReadSessionStoreSize`] if the store's
    /// file cannot be measured — a store nothing can measure is one no ceiling
    /// can guard.
    pub fn session_db_bytes(&self) -> Result<u64, RigError> {
        let db = self.session_db_path();
        let main = std::fs::metadata(&db)
            .map(|meta| meta.len())
            .map_err(|_| RigError::Core(Step::ReadSessionStoreSize))?;
        let mut wal = db.into_os_string();
        wal.push("-wal");
        // Absent between checkpoints and after a clean close, which is zero
        // bytes of log rather than a store nothing can measure.
        let wal = std::fs::metadata(wal).map_or(0, |meta| meta.len());
        Ok(main.saturating_add(wal))
    }

    /// The circles this device subscribes to, as it was started with.
    #[must_use]
    pub fn specs(&self) -> &[CircleSpec] {
        &self.specs
    }

    /// The relays this device takes invitations on: its own endpoints.
    #[must_use]
    pub fn inbox_relays(&self) -> &[String] {
        &self.inbox_relays
    }

    /// Its inbox list as an inviter stores it: canonical addresses.
    #[must_use]
    pub fn stored_inbox(&self) -> &[String] {
        &self.stored_inbox
    }

    /// Its key-package list as canonical addresses.
    #[must_use]
    pub fn stored_key_package(&self) -> &[String] {
        &self.stored_key_package
    }

    /// Mints a fresh key package into a new slot, its event naming the
    /// device's key-package list — the shape an invitee hands an inviter.
    ///
    /// # Errors
    ///
    /// [`RigError::Core`] with [`Step::MintKeyPackage`] if the session cannot
    /// mint one.
    pub async fn mint_key_package(&self) -> Result<nostr::prelude::Event, RigError> {
        build_kp_maintenance_events(
            self.manager()?.host(),
            &self.keys,
            &self.stored_key_package,
            None,
            None,
        )
        .await
        .map(|built| built.event)
        .map_err(|_| RigError::Core(Step::MintKeyPackage))
    }

    /// The address an alias endpoint `slot` stands for, once the device has
    /// named one there.
    #[must_use]
    pub fn alias_address(&self, slot: u16) -> Option<String> {
        self.aliases.stands_for(usize::from(slot))
    }

    /// This device's policy instant for `wall`.
    ///
    /// # Errors
    ///
    /// [`RigError::Clock`] if the accumulated offset moves the instant below
    /// the Unix epoch.
    pub fn policy_now(&self, wall: WallNow) -> Result<PolicyNow, RigError> {
        Ok(PolicyNow::from_wall_with_offset(
            wall,
            self.policy_offset_secs,
        )?)
    }

    /// Steps this device's policy clock. Only ever called between quiescent
    /// phases: stepping under in-flight work would age out rows the world is
    /// still converging.
    pub fn step_policy_offset(&mut self, secs: i64) {
        self.policy_offset_secs = self.policy_offset_secs.saturating_add(secs);
        self.record_op(DeviceOp::StepPolicyOffset { secs });
    }

    /// Records that this device took `op`. Called only once the op has
    /// succeeded.
    pub(crate) fn record_op(&mut self, op: DeviceOp) {
        self.applied_ops.push(op.label());
    }

    /// Every operation this device took, as [`DeviceOp::label`]s, first taken
    /// first.
    #[must_use]
    pub fn applied_ops(&self) -> &[&'static str] {
        &self.applied_ops
    }

    /// Each stored (canonical) relay address mapped to this device's own
    /// endpoint on that plane ([`endpoint_map`]).
    pub fn endpoint_route(&self) -> impl Fn(&str) -> String + Send + Sync + 'static {
        endpoint_map(self.routes.clone(), Arc::clone(&self.aliases))
    }

    /// Whether this device named more unserved addresses than it holds
    /// endpoints for.
    #[must_use]
    pub fn aliases_overflowed(&self) -> bool {
        self.aliases.overflowed()
    }

    /// Starts the engine over `specs`, subscribing to this device's inbox.
    ///
    /// # Errors
    ///
    /// [`RigError::Core`] with [`Step::StartEngine`] if a subscription fails.
    pub async fn start_engine(&mut self, specs: Vec<CircleSpec>) -> Result<(), RigError> {
        let core = LiveSyncCore::new_local_with_relay_map_for_test(
            Arc::clone(self.manager()?),
            self.endpoint_route(),
        );
        // Subscribed BEFORE start: a broadcast receiver only sees what is sent
        // after it subscribes, and the first deliveries can land inside start.
        let bus_rx = core.bus().subscribe();
        core.start(&specs, &self.inbox_relays)
            .await
            .map_err(|_| RigError::Core(Step::StartEngine))?;
        // As the app does once it is in front of its user: a started plane
        // has claimed nothing, and a drive's mode reads the claim.
        core.claim_foreground(Claim::Foreground).await;
        self.specs = specs;
        self.bus_rx = Some(bus_rx);
        self.core = Some(core);
        self.offline = false;
        Ok(())
    }

    /// Subscribes the running engine to one more circle, the way the app does
    /// when a circle is created or joined mid-session.
    ///
    /// Kept beside the engine's own spec list so a later restart re-specs the
    /// adopted circle too: `start_engine` reads `specs`, and an engine rebuilt
    /// from a list that predates the adoption would silently drop the circle.
    ///
    /// # Errors
    ///
    /// [`RigError::SessionNotLive`] if no engine is running, or
    /// [`RigError::Core`] with [`Step::StartEngine`] if the subscription fails.
    pub async fn subscribe_circle(&mut self, spec: CircleSpec) -> Result<(), RigError> {
        self.engine()?
            .subscribe_circle(&spec)
            .await
            .map_err(|_| RigError::Core(Step::StartEngine))?;
        self.specs.push(spec);
        Ok(())
    }

    /// Pauses the engine: it keeps its session and stops receiving.
    ///
    /// # Errors
    ///
    /// [`RigError::SessionNotLive`] if no engine is running.
    pub async fn go_offline(&mut self) -> Result<(), RigError> {
        self.pause_engine().await?;
        self.offline = true;
        self.record_op(DeviceOp::GoOffline);
        Ok(())
    }

    /// [`Self::go_offline`]'s pause alone: neither the schedule nor the
    /// device's own state hears of it.
    ///
    /// # Errors
    ///
    /// As [`Self::go_offline`].
    pub(crate) async fn pause_engine(&self) -> Result<(), RigError> {
        self.end_entry_pass().await?;
        let core = self.engine()?;
        // Production's order: settle first, so the convergence traffic a commit
        // provoked lands on a socket that is still open, and only then close
        // every REQ.
        core.settle_before_pause().await;
        core.pause_subscriptions()
            .await
            .map_err(|_| RigError::Core(Step::PauseEngine))
    }

    /// Resumes the engine and re-anchors it.
    ///
    /// # Errors
    ///
    /// [`RigError::Core`] with [`Step::ResumeEngine`] if the re-subscription
    /// fails.
    pub async fn come_online(&mut self) -> Result<(), RigError> {
        self.resume_engine().await?;
        self.offline = false;
        self.record_op(DeviceOp::ComeOnline);
        Ok(())
    }

    /// [`Self::come_online`]'s resume alone, after [`Self::pause_engine`].
    ///
    /// # Errors
    ///
    /// As [`Self::come_online`].
    pub(crate) async fn resume_engine(&self) -> Result<(), RigError> {
        self.engine()?
            .resume_after_background(Claim::Foreground)
            .await
            .map_err(|_| RigError::Core(Step::ResumeEngine))
    }

    /// Waits, inside the product's own burst bound, until the REQs this
    /// device's engine just opened have taken in their stored replay — as a
    /// burst does before its encrypt — and then, bounded, until the NIP-77
    /// pass its foreground entry is owed has ended, whatever came of it.
    /// Until both, the device defers every location seal for the circles
    /// they carry (Security Rule 10, `SendHeld::StoredInput`): what the pass
    /// fetches by id is unread until it is ingested. An op scheduled inside
    /// that window would grade the deferral rather than the device, and a
    /// pause inside it could cut the pass after its spacing was spent. A
    /// relay still silent at the bound is released from its REQs' coverage
    /// by the product, which takes in what it held. Answers whether every
    /// such REQ settled and the pass ended.
    ///
    /// # Errors
    ///
    /// [`RigError::SessionNotLive`] if no engine is running.
    pub async fn take_in_replay(&self) -> Result<bool, RigError> {
        let settled = self.engine()?.wait_backlog_settled().await == BacklogOutcome::Settled;
        Ok(self.end_entry_pass().await? && settled)
    }

    /// [`Self::entry_pass_ended`] inside one undisturbed round trip. What the
    /// rig stops or pauses waits for it: the SDK closes a session cut in
    /// mid-pass with a `CLOSE` for an id no `REQ` opened, which the relay-plane
    /// judge has no row for, and whether a pass is cut would be the machine's
    /// speed to say.
    async fn end_entry_pass(&self) -> Result<bool, RigError> {
        self.entry_pass_ended(crate::oracle::bounds::round_trip(
            crate::oracle::Recovery::Undisturbed,
        ))
        .await
    }

    /// Waits, at most `bound`, until no NIP-77 pass a foreground entry of
    /// this device's engine is owed is pending or under way, and answers
    /// whether that came to hold. A condition on the product's own state,
    /// which a pass that never ends leaves unmet.
    ///
    /// # Errors
    ///
    /// [`RigError::SessionNotLive`] if no engine is running.
    pub async fn entry_pass_ended(&self, bound: std::time::Duration) -> Result<bool, RigError> {
        Ok(self
            .engine()?
            .processor()
            .for_test()
            .entry_pass_ended(bound)
            .await)
    }

    /// Whether a send of this device begun now would dial `plane`, which a send
    /// of it last found down when [`Self::note_unreached`] says: the session
    /// passes over a relay whose dial failed for the first re-dial wait.
    pub(crate) fn dial_due(&self, plane: RelayTag) -> bool {
        let now = self.clocks.elapsed();
        self.unreached
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|(down, _)| *down == plane)
            .all(|(_, at)| past_the_redial_wait(*at, now))
    }

    /// Records that a send of this device just found `plane` down.
    pub(crate) fn note_unreached(&self, plane: RelayTag) {
        self.unreached
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((plane, self.clocks.elapsed()));
    }

    /// Runs `step`, and answers beside what it came to whether `group` held
    /// unread input at any point of it.
    ///
    /// Read each time `step` is resumed and each time it yields, so a hold that
    /// stood when `step` read it is seen even if it ended before `step` did.
    ///
    /// # Errors
    ///
    /// [`RigError::SessionNotLive`] if no session is open.
    pub(crate) async fn watching_unread_input<O>(
        &self,
        group: &GroupId,
        step: impl std::future::Future<Output = O> + Send,
    ) -> Result<(O, bool), RigError> {
        let manager = self.manager()?;
        let held = || {
            manager
                .receive_state()
                .holds_unread_input(manager.host(), group)
        };
        let mut step = std::pin::pin!(step);
        let mut seen = false;
        let output = std::future::poll_fn(|cx| {
            seen |= held();
            let polled = step.as_mut().poll(cx);
            seen |= held();
            polled
        })
        .await;
        Ok((output, seen))
    }

    /// Waits, at most `bound`, until `group` holds no unread input, and
    /// answers whether that came to hold.
    ///
    /// Unread input is what this device fetched and has not taken in: a REQ's
    /// stored replay, or a commit the pager holds back. Until it is taken in
    /// every seal for the circle is deferred (Security Rule 10,
    /// `SendHeld::StoredInput`), and a REQ re-issued after a `CLOSED` opens
    /// that window again outside any device op. A hold that never ends leaves
    /// the condition unmet.
    ///
    /// # Errors
    ///
    /// [`RigError::SessionNotLive`] if no session is open.
    pub async fn unread_input_taken_in(
        &self,
        group: &GroupId,
        bound: std::time::Duration,
    ) -> Result<bool, RigError> {
        let manager = self.manager()?;
        let taken_in = crate::rig::poll_until(bound, HOLD_POLL, || async {
            Ok(!manager
                .receive_state()
                .holds_unread_input(manager.host(), group))
        })
        .await?;
        Ok(taken_in.is_some())
    }

    /// Folds every bus event waiting for this device into its ledger and
    /// returns how many were folded.
    ///
    /// Non-blocking by design: a tick drains what has arrived, and a delivery
    /// that has not arrived yet is the *absence* a bounded wait is for.
    pub fn drain_bus(&mut self, circles: &[SimCircle]) -> usize {
        let Some(rx) = self.bus_rx.as_mut() else {
            return 0;
        };
        let mut drained = 0;
        loop {
            match rx.try_recv() {
                Ok(event) => {
                    drained += 1;
                    match event {
                        LiveSyncEvent::Location {
                            ref nostr_group_id, ..
                        } => {
                            self.ledger.locations += 1;
                            if let Some(circle) = circles.iter().find(|c| {
                                c.nostr_group_id().as_slice() == nostr_group_id.as_slice()
                            }) {
                                *self.ledger.per_circle.entry(circle.tag).or_insert(0) += 1;
                            }
                        }
                        LiveSyncEvent::GroupUpdate { .. } => self.ledger.group_updates += 1,
                        LiveSyncEvent::Welcome { gift_wrap_json } => {
                            self.ledger.welcomes += 1;
                            self.welcome_wraps.push(gift_wrap_json);
                        }
                        LiveSyncEvent::GroupUnrecoverable { .. } => self.ledger.unrecoverable += 1,
                        // The bridge hands a clock verdict to the app as a status.
                        LiveSyncEvent::Status { .. } | LiveSyncEvent::ClockRejected { .. } => {
                            self.ledger.statuses += 1;
                        }
                    }
                }
                // The consumer fell behind: the events are GONE, so the ledger
                // is recorded as incomplete rather than quietly under-counting.
                Err(TryRecvError::Lagged(skipped)) => self.ledger.lagged += skipped,
                Err(TryRecvError::Empty | TryRecvError::Closed) => return drained,
            }
        }
    }

    /// What this device has seen.
    #[must_use]
    pub const fn ledger(&self) -> &DeviceLedger {
        &self.ledger
    }

    /// Takes every gift wrap the bus has carried as a Welcome since the last
    /// take, oldest first.
    pub fn take_welcome_wraps(&mut self) -> Vec<String> {
        std::mem::take(&mut self.welcome_wraps)
    }

    /// Gives the device a new inbox list — `own` the endpoints its engine
    /// subscribes on, `stored` the canonical addresses an inviter learns — and
    /// restarts its engine over the same circles, so the inbox REQs it opens
    /// are new ones.
    ///
    /// # Errors
    ///
    /// [`RigError::SessionNotLive`] if no engine runs, [`RigError::StopTimedOut`]
    /// if the old one does not stop, or as [`Self::start_engine`].
    pub async fn reopen_inbox(
        &mut self,
        own: Vec<String>,
        stored: Vec<String>,
    ) -> Result<(), RigError> {
        self.stop_engine().await?;
        self.inbox_relays = own;
        self.stored_inbox = stored;
        let specs = std::mem::take(&mut self.specs);
        self.start_engine(specs).await
    }

    /// Stops the engine and drops it, once the NIP-77 pass its entry is owed
    /// has ended.
    ///
    /// # Errors
    ///
    /// [`RigError::SessionNotLive`] if no engine runs,
    /// [`RigError::StopTimedOut`] if its tasks did not drain.
    pub(crate) async fn stop_engine(&mut self) -> Result<(), RigError> {
        self.end_entry_pass().await?;
        let core = self.take_engine().ok_or(RigError::SessionNotLive)?;
        if core.stop().await == haven_core::relay::live_sync::StopOutcome::TimedOut {
            // Its tasks still run and still hold the guard.
            return Err(RigError::StopTimedOut);
        }
        Ok(())
    }

    /// Takes the engine out for a restart. The caller must DROP the returned
    /// core: holding it keeps the manager `Arc`s — and the Rule-14 guard —
    /// alive.
    #[must_use]
    pub fn take_engine(&mut self) -> Option<LiveSyncCore> {
        self.bus_rx = None;
        self.core.take()
    }

    /// Takes the manager out for a restart, with the same obligation.
    #[must_use]
    pub const fn take_manager(&mut self) -> Option<Arc<CircleManager>> {
        self.circle.take()
    }
}

// Presence-only: the keys, the store path and the roster are all identifiers.
impl fmt::Debug for SimDevice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SimDevice")
            .field("tag", &self.tag)
            .field("offline", &self.offline)
            .field("ledger", &self.ledger)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rig::CircleTag;

    fn device(ordinal: u32) -> SimDevice {
        SimDevice::open(DeviceTag::new(ordinal), &["ws://127.0.0.1:1".to_string()])
            .expect("device opens")
    }

    #[test]
    fn a_devices_debug_renders_its_handle_and_nothing_it_holds() {
        let device = device(4);
        let rendered = format!("{device:?}");
        assert!(rendered.contains("simdev#4"), "{rendered}");
        assert!(!rendered.contains(&device.pubkey_hex()), "{rendered}");
        assert!(
            !rendered.contains(device.secret_hex_for_declaration().as_str()),
            "{rendered}"
        );
        assert!(
            !rendered.contains(device.dir.path().to_string_lossy().as_ref()),
            "{rendered}"
        );
        assert!(!rendered.contains("ws://"), "{rendered}");
    }

    #[test]
    fn the_declarable_secret_is_this_devices_own_key_in_the_raw_encoding() {
        let one = device(0);
        let other = device(1);
        let secret = one.secret_hex_for_declaration();
        assert_eq!(
            secret.len(),
            64,
            "the needle manifest searches for this form"
        );
        assert!(secret.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(*secret, *other.secret_hex_for_declaration());
        assert_ne!(one.pubkey_hex(), other.pubkey_hex());
    }

    #[test]
    fn a_session_path_is_the_database_file_the_registry_is_keyed_by() {
        let device = device(0);
        let path = device.session_db_path();
        assert_eq!(
            path.file_name().map(std::ffi::OsStr::to_string_lossy),
            Some(std::borrow::Cow::Borrowed("session-v2.sqlite")),
            "the registry key is the file; a directory answers `not live` for ever"
        );
        assert!(device.session_is_live().expect("liveness"));
    }

    #[test]
    fn a_session_store_is_measured_from_its_file_and_its_log_together() {
        let device = device(0);
        let measured = device
            .session_db_bytes()
            .expect("an opened store has a file to measure");
        let db = device.session_db_path();
        let main = std::fs::metadata(&db).expect("the file exists").len();
        let mut wal = db.into_os_string();
        wal.push("-wal");
        // The log is where WAL journalling puts what a checkpoint has not
        // folded in yet, so a measurement that read the main file alone would
        // call a flood weightless until the next checkpoint. Read, never
        // written: the log belongs to the open store.
        let log = std::fs::metadata(wal).map_or(0, |meta| meta.len());
        assert!(measured > 0, "an opened session store is not empty on disk");
        assert_eq!(
            measured,
            main + log,
            "the store is its file and its write-ahead log together"
        );

        let gone = SimDevice::open(DeviceTag::new(9), &[]).expect("device opens");
        std::fs::remove_file(gone.session_db_path()).expect("the file is removable");
        assert!(
            gone.session_db_bytes().is_err(),
            "a store whose file is gone is one no ceiling can guard, and it says so"
        );
    }

    #[test]
    fn a_ledger_counts_exactly_and_renders_buckets() {
        let mut ledger = DeviceLedger {
            locations: 7,
            lagged: 2,
            ..DeviceLedger::default()
        };
        ledger.per_circle.insert(CircleTag::new(0), 7);
        assert_eq!(ledger.locations(), 7);
        assert_eq!(ledger.total(), 7);
        assert_eq!(ledger.deliveries_for(CircleTag::new(0)), 7);
        assert_eq!(ledger.deliveries_for(CircleTag::new(1)), 0);

        let rendered = format!("{ledger:?}");
        assert!(rendered.contains("5+"), "{rendered}");
        assert!(!rendered.contains('7'), "{rendered}");
        assert!(rendered.contains("DeviceLedger"), "{rendered}");
    }

    #[test]
    fn a_plane_found_down_is_dialled_again_only_after_the_first_redial_wait() {
        let wait = Duration::from_secs(REDIAL_INTERVAL_SECS);
        let failed = Duration::from_secs(3);
        assert!(!past_the_redial_wait(failed, failed));
        assert!(!past_the_redial_wait(
            failed,
            failed + wait - Duration::from_millis(1)
        ));
        assert!(past_the_redial_wait(failed, failed + wait));

        let device = device(0);
        let (down, other) = (RelayTag::new(0), RelayTag::new(1));
        device.note_unreached(down);
        device.clocks.step(wait);
        assert!(device.dial_due(down), "the wait has passed");
        device.note_unreached(down);
        assert!(device.dial_due(other), "another plane was never found down");
    }

    #[test]
    fn a_policy_offset_accumulates_and_never_wraps() {
        let mut device = device(0);
        device.step_policy_offset(288);
        device.step_policy_offset(288);
        assert_eq!(device.policy_offset_secs, 576);
        device.step_policy_offset(i64::MAX);
        assert_eq!(device.policy_offset_secs, i64::MAX);
    }

    #[test]
    fn a_device_records_each_op_it_took_by_label_and_nothing_more() {
        let mut device = device(0);
        assert!(
            device.applied_ops().is_empty(),
            "a device that took nothing reaches no coverage triple"
        );
        device.step_policy_offset(288);
        device.step_policy_offset(288);
        assert_eq!(
            device.applied_ops(),
            ["step-policy-offset", "step-policy-offset"],
            "every op taken, by its label alone: the seconds stepped are not kept"
        );
    }
}
