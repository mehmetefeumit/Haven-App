//! High-level circle management API.
//!
//! This module provides the [`CircleManager`] which combines MLS operations
//! (via [`SessionHost`]) with application-level storage ([`CircleStorage`])
//! to provide a unified API for circle management.
//!
//! # Privacy Model
//!
//! Haven uses a privacy-first approach where:
//! - User profiles (kind 0) are public-by-default; all other group metadata
//!   stays local
//! - Contact info (petnames) is stored locally only
//! - Relays only see pubkeys and the pseudonymous `nostr_group_id`
//!
//! # The session
//!
//! The circle layer sits on one [`SessionHost`] (Security Rule 14): a call
//! that changes the engine's state takes a hold of it, and a read for the
//! screen takes none — it reads the host's snapshot of every circle, so it
//! never waits behind a hold. The engine owns convergence, out-of-order
//! sequencing and publish-before-apply.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};

use cgka_traits::TransportEndpoint;
use nostr::prelude::{Event, EventId, Keys, PublicKey};

use super::contamination::ContaminationSource;
use super::error::{CircleError, Result};
use super::leave::{plan_leave, LeavePlan};
use super::rotation::{rotation_decision, RotationDecision, RotationInputs, SkipReason};
use super::storage::{CircleStorage, PriorRouting};
use super::storage_kept_input::KeptInput;
use super::storage_member_directory::DirectoryTier;
use super::storage_relay_floor::INBOX_FLOOR_KEY;
use super::types::{
    Circle, CircleConfig, CircleEngineState, CircleMember, CircleMembership, CircleType,
    CircleWithMembers, Contact, GiftWrappedWelcome, Invitation, MemberKeyPackage, MembershipStatus,
};
use crate::location::LocationMessage;
use crate::log_alias::{self, bucket, EventIdHex};
use crate::nostr::mls::types::{
    map_mls_err, ConvergedRoster, ConvergenceSweep, GroupEvent, GroupId, GroupIdExt,
    GroupStateChange, KeyPackage, LocationMessageResult, MemberId, MessageId, RejoinOffer,
    WelcomeAcceptance,
};
use crate::nostr::mls::KeptAnswer;
use crate::nostr::mls::{bounded_retention_secs, redact_hex_sequences};
use crate::nostr::mls::{ChangeNote, GroupReads, OpenError, ReceiveState, SessionHost, Standing};
use crate::nostr::mls::{PendingWelcome, PendingWelcomeStore};
use crate::nostr::mls::{Receive, RuntimeReads};
use crate::relay::fanout::DriveMode;
use crate::relay::fanout::{
    CircleRows, PollOutcome, Publishing, RecoveryCause, RoutingClaim, RowsUnread,
};
use crate::relay::runtime_transport::{BackgroundSends, SendsLatch};
use crate::relay::{RelayManager, VerifiedEvent};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};

use cgka_engine::openmls_projection::{project_mls_message, OpenMlsContentKind};
use cgka_traits::app_components::{
    encode_nostr_routing_v1, AppComponentData, NostrRoutingV1,
    GROUP_MESSAGE_RETENTION_COMPONENT_ID, NOSTR_ROUTING_COMPONENT_ID,
};
use cgka_traits::app_event::MarmotAppEvent;
use cgka_traits::engine::{CreateGroupRequest, SendIntent};
use cgka_traits::error::EngineError;
use cgka_traits::maintenance::MaintenancePhase;
use cgka_traits::message::{MessageState, StoredMessagePayload};
use cgka_traits::storage::{
    GroupStorage as _, MessageStorage as _, OutboundIntentStorage as _, StorageError, StorageResult,
};
use marmot_session::{AccountDeviceEffects, AccountError, SessionError};
use nostr::prelude::{Filter, Kind};
use rand::rngs::OsRng;
use rand::RngCore as _;
use storage_sqlite::SqliteAccountStorage;

use crate::location::LOCATION_MESSAGE_RETENTION_SECS;
use crate::nostr::mls::types::{EpochId, KeyPackageAdmissionRule};
use crate::nostr::mls::{max_rewind_commits, owed_joins, Drive, OwedJoin};
use crate::nostr::KIND_LOCATION_UPDATE;
use crate::relay::fanout::{
    CreateOutcome, EvolutionOutcome, InboxLookup, LeaveOutcome, LeaveStatus, MemberFound, Reinvite,
    ReinviteLookup, ResumeOutcome, SealOutcome, SendHeld,
};
use crate::relay::maintenance::{
    classify_own_slot, probe_verdict, serves_tracked_package, KpMaintenanceAction,
    KpMaintenanceOutcome, OwnHold, OwnKind, Probed, KIND_MARMOT_KEY_PACKAGE,
};

/// How long a prior routing keeps a standing REQ after its row was written
/// (decision 237): a day.
const PRIOR_ROUTING_STANDS_SECS: i64 = 86_400;

/// How many epochs back a prior routing stays an address its traffic is
/// fetched at: the wider of the engine's two retained-history windows, the
/// rewind horizon for commits and proposals and the past-epoch window for
/// application messages.
fn routing_retained_epochs() -> u64 {
    crate::nostr::mls::max_rewind_commits()
        .max(u64::try_from(crate::nostr::mls::DEFAULT_MAX_PAST_EPOCHS).unwrap_or(u64::MAX))
}

/// The entries of a circle's routing component this device may dial.
///
/// Another client's admin writes that component, and MDK admits any spelling
/// that parses to `ws` or `wss`, on any host, into it. An entry that fails
/// Haven's rule for another client's relays
/// ([`crate::relay::foreign_relay_dialable`]: `wss` to a public host) is
/// dropped HERE, where the circle's own relay list is derived — never
/// the list, and never the component: every publish validates its whole target
/// list and the live-sync engine its whole session, so one plaintext entry
/// would otherwise stop every publish to the circle, the relay update that
/// repairs it, and receiving for every other circle on the device.
fn usable_relays(named: Vec<String>) -> Vec<String> {
    named
        .into_iter()
        .filter(|relay| crate::relay::foreign_relay_dialable(relay))
        .collect()
}

/// The wall clock in Unix seconds, floored at the epoch.
///
/// `unsigned_abs()` would be the obvious conversion and is wrong: on a device
/// whose clock has slipped before 1970 it turns a small negative timestamp into
/// a huge positive one, and every age comparison built on it then reports every
/// stored row as ancient — mass-retiring rows that are seconds old. Saturating
/// to `0` instead makes a pre-epoch clock retire NOTHING, which is the direction
/// a clock this broken should fail in.
fn now_secs() -> u64 {
    u64::try_from(crate::util::unix_now_secs()).unwrap_or(0)
}

/// The instant a leave is marked with, in the seconds its row holds.
fn leave_secs(at_ms: u64) -> i64 {
    i64::try_from(at_ms / 1_000).unwrap_or(i64::MAX)
}

/// Converts a stored millisecond instant to Unix seconds, dropping a pre-epoch
/// value rather than wrapping it.
///
/// Same fail-safe direction as [`now_secs`]: a negative stamp is a clock this
/// device cannot trust, and reading it as "never observed" makes the rotation
/// gates fall back on the gates that do not depend on it.
fn secs_from_ms(at_ms: Option<i64>) -> Option<u64> {
    at_ms
        .and_then(|ms| u64::try_from(ms).ok())
        .map(|ms| ms / 1_000)
}

/// Re-renders a storage error with any hex sequence removed.
///
/// A `rusqlite::Error` message can quote the failing statement and its bound
/// parameters, and on the circle tables those parameters carry the circle's
/// `nostr_group_id`. Rule 8 keeps that off the FFI boundary, so a storage
/// failure crosses it as prose that says what broke and nothing about which
/// circle it broke on.
fn redact_storage_error(err: &CircleError) -> CircleError {
    CircleError::Storage(redact_hex_sequences(&err.to_string()))
}

/// A session that did not open, at the circle boundary: each cause as the
/// session error it has always been there, whose sentence carries no
/// payload. A store another live session holds keeps its own sentence
/// (Security Rule 14).
fn open_refused(error: OpenError) -> CircleError {
    use crate::nostr::NostrError;
    CircleError::from_session(match error {
        OpenError::SessionHeld => NostrError::SessionBusy,
        OpenError::StoreUnreadable => NostrError::StorageError("store".to_owned()),
        OpenError::Keyring => NostrError::StorageError("keyring".to_owned()),
        OpenError::Engine => NostrError::MdkError("open"),
    })
}

/// The account's stored inbox list and its stored NIP-65 list, in that
/// order, as the endpoints the session is told: each relay held to the one
/// relay policy (`relay::url_norm::may_dial`).
fn stored_own_endpoints(
    storage: &CircleStorage,
) -> Result<(Vec<TransportEndpoint>, Vec<TransportEndpoint>)> {
    use super::relay_prefs::RelayType;
    let own = |relay_type| -> Result<Vec<TransportEndpoint>> {
        Ok(storage
            .list_user_relays(relay_type)?
            .into_iter()
            .filter(|relay| crate::relay::url_norm::may_dial_str(relay))
            .map(TransportEndpoint)
            .collect())
    };
    Ok((own(RelayType::Inbox)?, own(RelayType::KeyPackage)?))
}

/// Where the session holds `group`, as every circle read reports it. A
/// record the engine cannot read is not a verdict: it reads live.
fn engine_state_of(groups: &GroupReads<'_>, group: &GroupId) -> CircleEngineState {
    if groups
        .view(group)
        .is_some_and(|view| view.standing == Standing::Quarantined)
    {
        CircleEngineState::Quarantined
    } else if groups.disbanded(group) {
        CircleEngineState::Disbanded
    } else if groups.removed(group) {
        CircleEngineState::Removed
    } else if groups.unrecoverable(group) == Some(true) {
        CircleEngineState::Unrecoverable
    } else {
        CircleEngineState::Live
    }
}

/// File name of the encrypted circle-metadata database. New with the MDK
/// v0.10.4 store, so a pre-migration file is never opened
/// (`crate::storage_reset` deletes it).
pub const CIRCLES_DB_FILENAME: &str = "circles-v2.db";

/// What [`CircleManager::during_next_profile_sync_for_test`] runs.
#[cfg(any(test, feature = "test-utils"))]
type MidProfileSync = Box<dyn FnOnce(&CircleManager) + Send>;

/// High-level API for circle management.
///
/// Combines MLS operations with application-level storage to provide a unified
/// interface for creating and managing circles.
pub struct CircleManager {
    /// The single, process-global session (Rule 14: one live [`SessionHost`]
    /// per DB file across ALL isolates — the background catch-up path MUST
    /// reuse this handle, never open a second session).
    host: Arc<SessionHost>,
    /// What the receive planes keep between holds: one per manager, as the
    /// session is.
    receive: ReceiveState,
    /// The relay pools. The session's transport sends on this manager's
    /// publish client and nothing else's, so a pause that drops this pool's
    /// connections drops the session's with them.
    relays: Arc<RelayManager>,
    /// Hold-before-ingest pending-welcome store (F3): the still-encrypted 1059
    /// gift wraps awaiting the user's accept / decline. In-memory; re-seeded
    /// from relays on each poll (gift wraps are permanent on relays).
    pending_welcomes: PendingWelcomeStore,
    /// The data directory both stores live in, where the storage reset's
    /// notice marker is read (`crate::storage_reset`).
    data_dir: std::path::PathBuf,
    /// Fired whenever a circle's row moved to new relays, by whichever plane
    /// applied the change: the live session's follow waits on it
    /// ([`Self::routing_moved`]).
    routing_moved: tokio::sync::Notify,
    /// A test's stand-in for a process killed between a commit and its
    /// persist: the next follow at the persist is not made.
    #[cfg(any(test, feature = "test-utils"))]
    skip_next_follow: std::sync::atomic::AtomicBool,
    /// A test's stand-in for an edit saved while a sync is between its
    /// outbox read and its staged-picture read: the next sync runs it there.
    #[cfg(any(test, feature = "test-utils"))]
    mid_profile_sync: Mutex<Option<MidProfileSync>>,
    /// Serializes everything that publishes or retracts the OWN public profile
    /// — see [`Self::profile_sync_lock`].
    profile_sync_lock: tokio::sync::Mutex<()>,
    /// Serializes the member-directory reconcile's read-union → write-union
    /// against itself and against [`Self::remove_members`]' row delete.
    ///
    /// Without it the walk is invoked concurrently from live sync, catch-up and
    /// the Dart FFI with no ordering: a pass that read a circle's roster before
    /// the user tapped Remove would re-insert the removed person afterwards, and
    /// because the union rewrite DEMOTES rather than deletes, they would come
    /// back with a three-day timer instead of being gone (owner decision D3).
    directory_lock: tokio::sync::Mutex<()>,
    /// Single-flight state for [`Self::reconcile_member_directory_best_effort`].
    ///
    /// A peer leaving a circle of M produces up to M−1 competing auto-commits,
    /// and each reconcile walks every circle through
    /// `has_pending_convergence_inputs`, which deserialises every retained MLS
    /// message at epoch ≥ tip−5 — a circle's whole location history, because a
    /// circle's epoch only advances on a membership commit. Collapsing a storm
    /// into one walk (carrying the strongest verdict asked for while it ran) is
    /// what keeps that off the latency of Add / Remove / Create Member, whose
    /// drive Dart awaits inline through the fanout driver's confirm.
    directory_flight: Mutex<DirectoryFlight>,
    /// How many invitations were held unanswered when this process opened
    /// (`usize::MAX` when that could not be read): until as many are held
    /// again, some may not have been polled back yet.
    held_at_open: usize,
    /// Whether as many invitations as were held at the open have been held
    /// again since.
    held_polled_back: std::sync::atomic::AtomicBool,
    /// The identity key's answer to a relay's NIP-42 challenge, and nothing
    /// else: built from the same keys as the session, here, so no key is
    /// handed anywhere new (Security Rules 7 and 9).
    nip42_signer: Arc<crate::relay::nip42::Nip42Signer>,
    /// What each own relay serves of the user's own events, as the
    /// maintenance passes last found it — see [`Self::own_relay_board`].
    own_relay_board: crate::relay::maintenance::OwnRelayBoard,
    /// Serializes [`Self::maintain_key_package`]: a tick reads its relays
    /// before it takes the session's hold, and acts in it on what it read.
    key_package_tick: tokio::sync::Mutex<()>,
    /// Whether the groups no circle row names were put on the left-groups
    /// list in this session.
    orphans_marked: AtomicBool,
    /// Whether the session was last told own endpoints the store could not
    /// read: the next `KeyPackage` tick tells it again.
    own_endpoints_unread: AtomicBool,
    /// What the session's open handed back is still to be taken in
    /// ([`Self::recover_owed_outputs`]): asked for, and not yet done.
    recovery_owed: AtomicBool,
    /// Input an earlier version kept may still be on record: cleared by the
    /// first read that finds none ([`Self::hand_over_kept_input`]).
    kept_input_owed: AtomicBool,
    /// The invitations whose accept the leave in progress has ended
    /// ([`Self::leave_circle_driven`]); empty outside one.
    consents_out: Mutex<Vec<EventId>>,
    /// The circles that ended for this device whose kept positions could
    /// not be deleted: nothing of them is served, and each delete is made
    /// again at the next batch stored.
    purge_owed: Mutex<HashMap<GroupId, Ending>>,
    /// The members a commit of this device's removed, whose directory rows
    /// the next reconcile deletes before it reads a roster.
    own_removals: Mutex<Vec<String>>,
    pub(crate) storage: Arc<CircleStorage>,
}

/// Single-flight bookkeeping for the member-directory reconcile.
///
/// `running` and `owed` are read and written under ONE lock so a runner that
/// finds nothing owed and a caller that queues a verdict cannot interleave into
/// a lost wake-up: the runner clears `running` in the same critical section in
/// which it observes `owed` empty.
#[derive(Default)]
struct DirectoryFlight {
    /// A walk is in progress and will drain `owed` before it finishes.
    running: bool,
    /// The strongest verdict asked for while a walk was in progress.
    owed: Option<DirectoryReconcile>,
}

/// The relay set an admin asked for, canonical — each entry normalized as the
/// user's own relay list is (a relay Haven may dial), on a public host
/// ([`crate::relay::foreign_relay_dialable`]: every member's client dials it),
/// sorted and deduplicated — and one MDK's routing component takes
/// (`NostrRoutingV1::new`: at most 16 relays, each a bounded `ws`/`wss` URL
/// with a host and no credentials or fragment). The refusals are fixed text:
/// MDK's names the count, and no refusal names a relay.
fn circle_relays(new_relays: &[String]) -> Result<Vec<String>> {
    let mut canonical: Vec<String> = Vec::with_capacity(new_relays.len());
    for relay in new_relays {
        let relay = super::storage_relay_prefs::normalize_url(relay)?;
        if !crate::relay::foreign_relay_dialable(&relay) {
            return Err(CircleError::InvalidData(
                "A circle relay must be on a public host".to_string(),
            ));
        }
        canonical.push(relay);
    }
    canonical.sort();
    canonical.dedup();
    if canonical.is_empty() {
        return Err(CircleError::InvalidData(
            "A circle must have at least one relay".to_string(),
        ));
    }
    cgka_traits::app_components::NostrRoutingV1::new([0; 32], canonical)
        .map(|routing| routing.relays)
        .map_err(|_| CircleError::InvalidData("A circle cannot carry this relay set".to_string()))
}

impl CircleManager {
    /// Creates a new circle manager bound to the device identity `keys`.
    ///
    /// Opens the circle storage and the session at the given path. The
    /// identity keys bind the engine's account identity, its NIP-59 welcome
    /// signer, and its hardened account-identity-proof signer (Rule 1). The
    /// session sends on this manager's own relay pools ([`Self::drive_pool`]),
    /// and `latch` is the process's one latch that ends background sends.
    ///
    /// # Arguments
    ///
    /// * `data_dir` - Base directory for all Haven data
    /// * `keys` - The device's Nostr identity keys
    /// * `circle_db_hex_key` - Optional hex-encoded encryption key for
    ///   circles.db. When provided, the database is encrypted with `SQLCipher`.
    /// * `latch` - The process's latch on background sends
    ///
    /// # Errors
    ///
    /// Returns an error if initialization fails; a store another live
    /// session holds is refused (Security Rule 14).
    pub fn new(
        data_dir: &Path,
        keys: &Keys,
        circle_db_hex_key: Option<&str>,
        latch: Arc<SendsLatch>,
    ) -> Result<Self> {
        std::fs::create_dir_all(data_dir)
            .map_err(|e| CircleError::Storage(format!("Failed to create data directory: {e}")))?;
        // Before either store opens, in every isolate: whichever process opens
        // first on an upgraded install is the one that clears the old stores.
        let _ = crate::storage_reset::reset_pre_v2_storage(data_dir);

        // The circle store first: the session's open notes what it finds in
        // it.
        let db_path = data_dir.join(CIRCLES_DB_FILENAME);
        let storage = Arc::new(CircleStorage::new(&db_path, circle_db_hex_key)?);
        let relays = Arc::new(RelayManager::new());
        let host = SessionHost::open(
            data_dir,
            keys,
            relays.publish_client().clone(),
            latch,
            storage.clone(),
            storage.clone(),
            &|_| {},
        )
        .map_err(open_refused)?;
        crate::relay::send_pool::list_open(host.send_pool());
        Ok(Self::over(data_dir, keys, storage, relays, Arc::new(host)))
    }

    /// The manager over an opened store and session: what every constructor
    /// does once both are open, before anything can take a hold.
    fn over(
        data_dir: &Path,
        keys: &Keys,
        storage: Arc<CircleStorage>,
        relays: Arc<RelayManager>,
        host: Arc<SessionHost>,
    ) -> Self {
        // The row of a hold no build keeps any more: nothing reads it.
        if let Err(e) = storage.delete_retired_key_package_hold() {
            log::debug!("a retired setting was not deleted: {}", e.code());
        }
        // Upgrade-only (`T-UPGRADE-ONLY`): an earlier version's rows name
        // invitees, and nothing reads them.
        if let Err(e) = storage.purge_welcome_routes_once() {
            log::debug!("the kept Welcome routes were not purged: {}", e.code());
        }
        let held_at_open = storage.held_invitation_count().unwrap_or(usize::MAX);
        let mut receive = ReceiveState::new(
            Arc::new(marmot_session::SystemWallClock),
            Arc::new(marmot_session::SystemMonotonicClock::default()),
        );
        receive.install_refused_ledger(storage.clone());
        receive.install_stall_evidence(storage.clone());
        Self::backfill_contamination_ledger(&storage);
        Self::prune_retired_profile_pool(&storage);
        Self::retire_gated_inbox_seed(&storage);
        Self::sweep_expired_directory_members(&storage);

        let manager = Self {
            host,
            receive,
            relays,
            pending_welcomes: PendingWelcomeStore::new(),
            data_dir: data_dir.to_path_buf(),
            routing_moved: tokio::sync::Notify::new(),
            #[cfg(any(test, feature = "test-utils"))]
            skip_next_follow: std::sync::atomic::AtomicBool::new(false),
            #[cfg(any(test, feature = "test-utils"))]
            mid_profile_sync: Mutex::new(None),
            profile_sync_lock: tokio::sync::Mutex::new(()),
            directory_lock: tokio::sync::Mutex::new(()),
            directory_flight: Mutex::new(DirectoryFlight::default()),
            held_at_open,
            kept_input_owed: AtomicBool::new(true),
            held_polled_back: std::sync::atomic::AtomicBool::new(held_at_open == 0),
            nip42_signer: Arc::new(crate::relay::nip42::Nip42Signer::new(keys)),
            own_relay_board: crate::relay::maintenance::OwnRelayBoard::default(),
            key_package_tick: tokio::sync::Mutex::new(()),
            orphans_marked: AtomicBool::new(false),
            own_endpoints_unread: AtomicBool::new(false),
            recovery_owed: AtomicBool::new(false),
            consents_out: Mutex::default(),
            purge_owed: Mutex::new(HashMap::new()),
            own_removals: Mutex::new(Vec::new()),
            storage,
        };
        // After the inbox seed's retirement above, and before any hold: the
        // session publishes a `KeyPackage` only where these say.
        if let Err(e) = manager.refresh_own_endpoints() {
            log::warn!("the account's own relays were not read: {}", e.code());
        }
        manager
    }

    /// Runs the startup contamination fold, best-effort.
    ///
    /// Backfills installs that predate the per-event write sites: their circles,
    /// inbox relays and `KeyPackage` relays already carry location-plane traffic
    /// but have no ledger rows, so without this their profile pool would happily
    /// include a relay that has been routing their kind-445 for months. On a
    /// current install every URL is already present and the fold is a no-op.
    ///
    /// It is also the ONLY write site for the discovery plane, which has no
    /// per-query recorder because the discovery set is a process constant — see
    /// [`CircleStorage::refresh_contamination_ledger`].
    ///
    /// Failure is logged rather than propagated: a manager that refuses to open
    /// because a diagnostic backfill failed would take location sharing down
    /// with it. The fold is idempotent, so the next launch retries. The
    /// per-event write sites remain fail-closed (they propagate), so this is a
    /// net for HISTORY, never the primary guarantee.
    fn backfill_contamination_ledger(storage: &CircleStorage) {
        match storage.refresh_contamination_ledger(crate::util::unix_now_secs()) {
            Ok(0) => {}
            Ok(n) => log::info!(
                "contamination ledger: backfilled {} relay(s) at startup",
                bucket(n)
            ),
            Err(e) => log::warn!(
                "contamination ledger backfill failed (retries next launch): {}",
                e.code()
            ),
        }
    }

    /// Runs the startup retired-relay prune, best-effort.
    ///
    /// Removes relays retired from the curated profile pool
    /// ([`crate::profile::RETIRED_PROFILE_RELAYS`]) from the stored Profile
    /// category, so an upgraded install stops assigning authors to relays that
    /// vetting proved dead or write-rejecting. See
    /// [`CircleStorage::prune_retired_profile_relays`].
    ///
    /// Failure is logged rather than propagated for the same reason the
    /// contamination fold's is: the prune is idempotent and retries next
    /// launch, and a manager that refuses to open over it would take location
    /// sharing down with a profile-plane repair.
    fn prune_retired_profile_pool(storage: &CircleStorage) {
        match storage.prune_retired_profile_relays() {
            Ok(0) => {}
            Ok(n) => log::info!(
                "profile pool: pruned {} retired relay row(s) at startup",
                bucket(n)
            ),
            Err(e) => log::warn!(
                "retired profile-relay prune failed (retries next launch): {}",
                e.code()
            ),
        }
    }

    /// Runs the one-time retirement of the read-gated relay from an inbox list
    /// still exactly the old seed, best-effort; see
    /// [`CircleStorage::retire_gated_inbox_seed`].
    ///
    /// Failure is logged rather than propagated, as the profile prune's is: its
    /// sentinel is written only with its change, so the next launch retries.
    fn retire_gated_inbox_seed(storage: &CircleStorage) {
        match storage.retire_gated_inbox_seed() {
            Ok(0) => {}
            Ok(_) => log::info!("inbox relays: retired a read-gated seed relay at startup"),
            Err(e) => log::warn!(
                "inbox seed retirement failed (retries next launch): {}",
                e.code()
            ),
        }
    }

    /// Enforces the member directory's retention deadline at process start,
    /// best-effort.
    ///
    /// The three-day window is a promise about the DISK, and every other caller
    /// of the purge needs something to happen first: a membership change, a
    /// publish resolution, a welcome accept, or the user opening the picker. An
    /// install with a stable circle produces none of those, so without this a
    /// departed co-member's pubkey outlives the window by however long the user
    /// goes without inviting anyone.
    ///
    /// Process start is the trigger because it is the one an idle device still
    /// produces — every foreground launch and every background wake builds a
    /// manager — and because a bare purge is a single indexed DELETE on
    /// `circles.db`: no roster read, no MLS session, nothing that could make it
    /// a new wake or a new battery cost. It rides an open this constructor was
    /// already performing, beside the maintenance passes above it.
    ///
    /// Failure is logged rather than propagated, as they are: the next launch
    /// retries, the ranked read sweeps the same rows before it can show one, and
    /// a manager that refused to open over a retention sweep would take location
    /// sharing down with the picker's index.
    fn sweep_expired_directory_members(storage: &CircleStorage) {
        match storage.prune_expired_directory_members(crate::util::unix_now_secs()) {
            Ok(0) => {}
            Ok(n) => log::info!(
                "member directory: purged {} expired row(s) at startup",
                bucket(n)
            ),
            Err(e) => log::warn!(
                "member directory retention sweep failed (retries next launch): {}",
                e.code()
            ),
        }
    }

    /// Creates a new circle manager with a fixed-key (test) MLS session,
    /// over a latch and relay pools of its own.
    ///
    /// # Warning
    ///
    /// Uses a constant passphrase for the encrypted session DB. Only for
    /// testing or development.
    ///
    /// # Errors
    ///
    /// Returns an error if initialization fails.
    #[cfg(any(test, feature = "test-utils"))]
    pub fn new_unencrypted(data_dir: &Path, keys: &Keys) -> Result<Self> {
        Self::new_with_relays_for_test(
            data_dir,
            keys,
            Arc::new(RelayManager::new()),
            Arc::default(),
        )
    }

    /// [`Self::new_unencrypted`] over the caller's relay pools and latch:
    /// how a test holds the pool the session sends on, and ends its
    /// background sends.
    ///
    /// # Errors
    ///
    /// Returns an error if initialization fails.
    #[cfg(any(test, feature = "test-utils"))]
    pub fn new_with_relays_for_test(
        data_dir: &Path,
        keys: &Keys,
        relays: Arc<RelayManager>,
        latch: Arc<SendsLatch>,
    ) -> Result<Self> {
        use crate::nostr::mls::{StorageConfig, TestOpening};
        std::fs::create_dir_all(data_dir)
            .map_err(|e| CircleError::Storage(format!("Failed to create data directory: {e}")))?;

        let db_path = data_dir.join(CIRCLES_DB_FILENAME);
        let storage = Arc::new(CircleStorage::new(&db_path, None)?);
        let host = SessionHost::open_for_test(TestOpening {
            db_path: StorageConfig::new(data_dir).database_path(),
            key: StorageConfig::test_sqlcipher_key().map_err(CircleError::from_session)?,
            keys,
            client: relays.publish_client().clone(),
            latch,
            notes: storage.clone(),
            marker: storage.clone(),
            wall: Arc::new(marmot_session::SystemWallClock),
            uptime: Arc::new(marmot_session::SystemMonotonicClock::default()),
            entropy: Arc::new(marmot_session::OsEntropy),
            #[cfg(test)]
            convergence: None,
        })
        .map_err(open_refused)?;
        Ok(Self::over(data_dir, keys, storage, relays, Arc::new(host)))
    }

    /// Whether no storage-reset notice is waiting for the user
    /// ([`crate::storage_reset::storage_reset_acknowledged`]). While one is, no
    /// relay list is published.
    #[must_use]
    pub fn storage_reset_acknowledged(&self) -> bool {
        crate::storage_reset::storage_reset_acknowledged(&self.data_dir)
    }

    /// Retries hydrating a quarantined circle (MDK
    /// `retry_hydrate_quarantined_group`: non-destructive, never re-joins).
    /// `true` when the circle is live again, and it is then routed in the
    /// same hold: nothing is sent or received for it before its route
    /// stands.
    ///
    /// # Errors
    ///
    /// [`CircleError::EngineHeld`] when no hold was to be had, and the
    /// runtime's when the circle is not quarantined or the retry failed.
    pub async fn retry_quarantined_circle(&self, mls_group_id: &GroupId) -> Result<bool> {
        let mut rx = self
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .map_err(|_| CircleError::EngineHeld)?;
        let live = rx
            .local(Some(mls_group_id), |rt| {
                rt.retry_hydrate_quarantined_group(mls_group_id)
            })
            .map_err(|e| CircleError::from_session(map_mls_err(e)))?;
        if live {
            self.route_against_rows(&rx, mls_group_id);
        }
        drop(rx);
        Ok(live)
    }

    /// The session: every hold of the engine, and every snapshot read.
    #[must_use]
    pub fn host(&self) -> &SessionHost {
        &self.host
    }

    /// What the receive planes keep between holds.
    #[must_use]
    pub const fn receive_state(&self) -> &ReceiveState {
        &self.receive
    }

    /// The relay pools the session sends on: a caller that connects a pool
    /// for the session's sends uses this one. One that closes it asks
    /// [`SessionHost::send_pool`], which cuts no send under way.
    #[must_use]
    pub fn drive_pool(&self) -> Arc<RelayManager> {
        Arc::clone(&self.relays)
    }

    /// Opens the session anew, in place, when its open's once-only steps
    /// outran its runtime, then takes in what that open owes
    /// ([`Self::recover_owed_outputs`]). Whether it was reopened: `false`
    /// when nothing was outrun, and when it could not be reopened yet — the
    /// next foreground drive asks again.
    pub async fn ensure_session(&self) -> bool {
        if !matches!(self.host.reopen_if_outrun().await, Ok(true)) {
            return false;
        }
        self.recover_owed_outputs().await;
        true
    }

    /// What follows a maintenance pass, whichever plane ran it: a pass that
    /// replaced the `KeyPackage` ends the wait for the invitations held
    /// from before a restart, unless a Welcome had consumed the package it
    /// made current ([`Self::note_key_package_replaced`]). The one reader
    /// of that fact, so no plane's pass loses it to another's.
    pub fn after_maintenance(&self) {
        if let Some(replacement) = self.host.take_key_package_replaced() {
            self.note_key_package_replaced(replacement.consumed());
        }
        self.charge_confirmed_repairs();
    }

    /// Tells the session where this account's own events go: its stored
    /// inbox list and its stored NIP-65 list, each relay held to the one
    /// relay policy (`relay::url_norm::may_dial`). Run at the open and after
    /// every write of either list.
    ///
    /// # Errors
    ///
    /// Returns the store's error, with both lists cleared: a list that
    /// cannot be read names no relay, so nothing is published to one the
    /// user has since removed.
    pub fn refresh_own_endpoints(&self) -> Result<()> {
        let read = stored_own_endpoints(&self.storage);
        self.own_endpoints_unread
            .store(read.is_err(), Ordering::Release);
        let (inbox, key_package) = read.as_ref().cloned().unwrap_or_default();
        self.host.routing().set_own(inbox, key_package);
        read.map(|_| ())
    }

    /// What the user is told first about `mls_group_id`, read in a hold of
    /// `mode`. While the session hands out no hold at all, every circle
    /// answers [`RecoveryCause::Quarantined`], read without one.
    ///
    /// # Errors
    ///
    /// [`CircleError::NotFound`] when the session holds no record of the
    /// circle, [`CircleError::EngineHeld`] when no hold was to be had.
    pub async fn circle_recovery(
        &self,
        mls_group_id: &GroupId,
        mode: DriveMode,
    ) -> Result<Option<RecoveryCause>> {
        if self.host.session_held().is_some() {
            return Ok(Some(RecoveryCause::Quarantined));
        }
        let mut rx = self
            .host
            .receive(mode)
            .await
            .map_err(|_| CircleError::EngineHeld)?;
        Publishing {
            host: &self.host,
            state: &self.receive,
            circles: self,
        }
        .circle_recovery(&mut rx, mls_group_id)
    }

    /// The signer that answers a relay's NIP-42 challenge with the identity
    /// key and signs nothing else, for `relay::identity`'s connections.
    #[must_use]
    pub fn nip42_signer(&self) -> Arc<crate::relay::nip42::Nip42Signer> {
        Arc::clone(&self.nip42_signer)
    }

    /// Returns the current MLS epoch for a group.
    ///
    /// The epoch is a monotonic commit counter: it advances by exactly one for
    /// every applied commit (membership change or key update). It carries no
    /// key material and no group identifier, so it is safe to surface in the
    /// UI — the circle-details sheet shows it so members can compare epochs
    /// when messages stop decrypting.
    ///
    /// # Errors
    ///
    /// Returns [`CircleError::NotFound`] if the group does not exist, or
    /// [`CircleError::Mls`] if the query fails.
    pub fn group_epoch(&self, mls_group_id: &GroupId) -> Result<u64> {
        self.host
            .read_groups(|groups| groups.find_group(mls_group_id))
            .map(|group| group.epoch.0)
            .ok_or_else(|| CircleError::NotFound("Group not found: <redacted>".to_string()))
    }

    /// The NIP-40 window Haven asks relays to keep the location messages **this
    /// device** sends into `mls_group_id`.
    ///
    /// This is the EFFECTIVE value — [`bounded_retention_secs`] applied to the
    /// group's declared `0x8005` component — and not the declaration itself,
    /// because it is the number that actually reaches the wire on this device's
    /// own 445s, and the two differ in both directions: an undeclared or
    /// over-long group policy collapses to Haven's own window, and a shorter one
    /// is honoured as declared. It is never zero and never absent.
    ///
    /// The circle-details sheet surfaces it so a foreign creator's very short
    /// window — which has relays dropping this device's location almost
    /// immediately — is visible rather than indistinguishable from a bug.
    ///
    /// The group lookup is not redundant with the component read: a circle with
    /// no live MLS group would otherwise report an undeclared policy, i.e.
    /// Haven's own window, for a circle that cannot send at all.
    ///
    /// # Errors
    ///
    /// Returns [`CircleError::NotFound`] if the group does not exist, or
    /// [`CircleError::Mls`] if the component cannot be read.
    pub fn outgoing_location_expiry_secs(&self, mls_group_id: &GroupId) -> Result<u64> {
        self.host.read_groups(|groups| {
            if groups.find_group(mls_group_id).is_none() {
                return Err(CircleError::NotFound(
                    "Group not found: <redacted>".to_string(),
                ));
            }
            let declared = groups
                .group_message_retention_secs(mls_group_id)
                .map_err(CircleError::from_session)?;
            Ok(bounded_retention_secs(declared))
        })
    }

    /// Returns whether `pubkey_hex` is still present in the group's current
    /// roster — the REV-1 leaver-backstop liveness predicate.
    ///
    /// Fails SAFE to `false` when the group is gone or the caller has been
    /// evicted, so a removed leaver stops re-issuing.
    ///
    /// # Errors
    ///
    /// Returns [`CircleError::Mls`] if the roster cannot be read.
    pub fn still_a_member(&self, mls_group_id: &GroupId, pubkey_hex: &str) -> Result<bool> {
        self.host
            .read_groups(|groups| groups.still_a_member(mls_group_id, pubkey_hex))
            .map_err(CircleError::from_session)
    }

    // ==================== Circle Lifecycle ====================

    /// Appends `relays` to the append-only contamination ledger.
    ///
    /// Called at every point a relay is handed location-plane traffic, so the
    /// profile pool can subtract it forever after (see
    /// [`super::contamination`]). The error is PROPAGATED rather than logged: a
    /// silently-dropped ledger write leaves a relay looking clean while it
    /// carries the user's encrypted traffic, which is exactly the fail-open the
    /// plane separation exists to prevent. The ledger shares circles.db with the
    /// row being written alongside it, so a failure here means that write was
    /// not durable either.
    fn record_contaminated(&self, relays: &[String], source: ContaminationSource) -> Result<()> {
        self.storage
            .record_contaminated_relays(relays, source, crate::util::unix_now_secs())
    }

    /// Retrieves a circle with its members.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn get_circle(&self, mls_group_id: &GroupId) -> Result<Option<CircleWithMembers>> {
        let Some(circle) = self.storage.get_circle(mls_group_id)? else {
            return Ok(None);
        };

        let membership = self.storage.get_membership(mls_group_id)?.ok_or_else(|| {
            CircleError::NotFound("Membership not found for circle: <redacted>".to_string())
        })?;

        let engine_state = self.engine_state(mls_group_id);
        let members = if engine_state.follows() {
            self.get_members(mls_group_id)?
        } else {
            Vec::new()
        };

        Ok(Some(CircleWithMembers {
            circle,
            membership,
            members,
            engine_state,
        }))
    }

    /// Where MDK holds `mls_group_id` ([`engine_state_of`]).
    pub(crate) fn engine_state(&self, mls_group_id: &GroupId) -> CircleEngineState {
        self.host
            .read_groups(|groups| engine_state_of(groups, mls_group_id))
    }

    /// Retrieves all circles.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn get_circles(&self) -> Result<Vec<CircleWithMembers>> {
        let mut listed = Vec::new();
        for circle in self.storage.get_all_circles()? {
            if let Some(membership) = self.storage.get_membership(&circle.mls_group_id)? {
                listed.push((circle, membership));
            }
        }
        // One look at the session's circles for the whole list, so no two
        // rows are read across a change. It takes no hold: the screen never
        // waits behind one.
        let read = self.host.read_groups(|groups| {
            listed
                .iter()
                .map(|(circle, _)| {
                    let group = &circle.mls_group_id;
                    // A record the engine cannot read is not a verdict: one
                    // circle never fails the list (AM-R3-5).
                    let engine_state = engine_state_of(groups, group);
                    let roster = if engine_state.follows() {
                        groups.member_pubkeys(group).ok().map(|members| {
                            (members, groups.admin_pubkeys(group).unwrap_or_default())
                        })
                    } else {
                        None
                    };
                    (engine_state, roster)
                })
                .collect::<Vec<_>>()
        });

        let mut result = Vec::with_capacity(listed.len());
        for ((circle, membership), (engine_state, roster)) in listed.into_iter().zip(read) {
            let members = roster
                .and_then(|(members, admins)| self.members_with_contacts(members, &admins).ok())
                .unwrap_or_default();
            result.push(CircleWithMembers {
                circle,
                membership,
                members,
                engine_state,
            });
        }

        Ok(result)
    }

    /// The visible circles a receive plane follows and a sweep reads: those
    /// that read live or removed ([`CircleEngineState::follows`], MDK's own
    /// reads). Not a
    /// disbanded circle, whose traffic nobody sends any more; not one MDK
    /// holds unrecoverable, which applies nothing it receives until a
    /// Welcome — which arrives on the inbox — repairs it; and not one MDK
    /// holds quarantined, which failed to load in this process. (Haven opens
    /// its session with every group hydrated at the open, so none is left
    /// unhydrated.) Nothing of a circle left out is advanced or ended by its
    /// absence: a plane that reads it again takes it up from where it stood.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub(crate) fn routable_circles(&self) -> Result<Vec<CircleWithMembers>> {
        Ok(self
            .get_visible_circles()?
            .into_iter()
            .filter(|circle| circle.engine_state.follows())
            .collect())
    }

    /// Who disbanded the circle of `mls_group_id`, as lowercase hex, for the
    /// notice the user is shown (`app-components/group-lifecycle-v1.md` 97);
    /// `None` for a circle not disbanded. Never logged.
    pub fn disbanded_by(&self, mls_group_id: &GroupId) -> Option<String> {
        let tombstone = self
            .host
            .read_groups(|groups| groups.find_group(mls_group_id))?
            .disbanded?;
        Some(hex::encode(tombstone.actor.as_slice()))
    }

    /// Clears what Haven keeps for a disbanded circle that nothing can use
    /// any more: the notes that a Welcome or a re-invite is owed. MDK's
    /// settle deleted its own (records, queued changes, offers,
    /// `cgka-engine/src/disband.rs` 557-604), and a location's record never
    /// outlives its send. Idempotent, and it reads nothing of the event: run
    /// at each disband seen and for every circle whose stored record carries
    /// the tombstone when a session opens.
    pub(crate) fn reconcile_disbanded(&self, mls_group_id: &GroupId) {
        let notes = self.host.notes();
        // Upgrade-only (`T-UPGRADE-ONLY`): only an earlier version wrote it.
        notes.clear(mls_group_id, ChangeNote::WelcomeOwed);
        notes.clear(mls_group_id, ChangeNote::ReinviteOwed);
    }

    /// Retrieves visible circles (excludes declined invitations).
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn get_visible_circles(&self) -> Result<Vec<CircleWithMembers>> {
        let circles = self.get_circles()?;
        Ok(circles
            .into_iter()
            .filter(|c| c.membership.status.is_visible())
            .collect())
    }

    /// Classifies what the caller must do to leave the circle.
    ///
    /// See [`LeavePlan`]. Admin exits are gated by the engine's `SelfRemove` rules
    /// (`AdminCannotSelfRemove`/`AdminDepletion`): an admin exits the admin set
    /// first.
    ///
    /// # Errors
    ///
    /// Returns [`CircleError::Mls`] if the session holds the circle and
    /// cannot read it ("group not found" maps to `OrphanLocalOnly`).
    pub fn plan_leave(&self, mls_group_id: &GroupId, self_pubkey: &PublicKey) -> Result<LeavePlan> {
        self.host
            .read_groups(|groups| plan_leave(groups, mls_group_id, self_pubkey))
    }

    /// The relay set an admin asked for, canonical, checked and recorded as
    /// carrying this device's group traffic.
    fn new_circle_relays(&self, new_relays: &[String]) -> Result<Vec<String>> {
        let canonical = circle_relays(new_relays)?;
        // Recorded for the NEW set before the change is applied, and whether
        // or not it ever is: the ledger errs towards a relay that was only
        // named, never towards one that carried traffic unrecorded. Never for
        // a set the engine would refuse.
        self.record_contaminated(&canonical, ContaminationSource::CircleRouting)?;
        Ok(canonical)
    }

    /// Re-derives the app-level circle row — its routing id and its
    /// `circle.relays` — from the engine's routing component after a commit.
    /// Idempotent; an EMPTY component never overwrites a non-empty
    /// `circle.relays` (never bricks 445 routing).
    ///
    /// The row holds the component's entries this device may dial
    /// ([`usable_relays`]). A component that names relays and none of them
    /// usable leaves the row empty: the circle then has no relay, and saying
    /// so is the truth — keeping the previous list would send its traffic to
    /// relays the circle no longer names.
    ///
    /// A routing id another client's admin rotated
    /// (`app-components/nostr-routing-v1.md` 44-63) is followed: the row
    /// and every store keyed by the id move to the new one, with the
    /// routing it leaves kept as a prior routing, in one transaction
    /// ([`CircleStorage::follow_routing`]). Except onto an id another circle
    /// on this device holds, now or as a prior routing: MDK has then given
    /// that id's route to this group, so the other circle no longer hears
    /// its traffic, and both circles' sends are held
    /// ([`ChangeNote::RoutingCollision`](crate::nostr::mls::ChangeNote::RoutingCollision)).
    ///
    /// Run after every commit a plane applies and, so that a follow a kill
    /// or an error missed is made later, for every circle at each start,
    /// sweep and burst open ([`Self::reconcile_routing`]).
    ///
    /// Returns whether the row's routing changed.
    ///
    /// # Errors
    ///
    /// Returns an error if the engine or storage access fails.
    fn resync_circle_relays_from_mdk(&self, mls_group_id: &GroupId) -> Result<bool> {
        let (routing_id, named) = self
            .host
            .read_groups(|groups| groups.group_routing(mls_group_id))
            .map_err(CircleError::from_session)?;
        self.follow_routing(mls_group_id, routing_id, named, || {
            self.host
                .read_groups(|groups| groups.epoch(mls_group_id))
                .map_err(CircleError::from_session)
        })
    }

    /// [`Self::resync_circle_relays_from_mdk`] from what a hold reads, for
    /// the hold that applied the change: the row moves in the same pass
    /// (AMENDMENTS v2.1 item 8, O1).
    fn follow_routing_in(&self, reads: &dyn RuntimeReads, group: &GroupId) -> Result<bool> {
        let (routing_id, named) = routing_read(reads, group)?;
        self.follow_routing(group, routing_id, named, || {
            reads
                .group_record(group)
                .map(|record| record.epoch.0)
                .map_err(|e| CircleError::from_session(map_mls_err(e)))
        })
    }

    /// Moves the circle's row onto `routing_id` and the relays `named`, the
    /// routing its engine component lists at `epoch`.
    fn follow_routing(
        &self,
        mls_group_id: &GroupId,
        routing_id: [u8; 32],
        named: Vec<String>,
        epoch: impl FnOnce() -> Result<u64>,
    ) -> Result<bool> {
        let Some(circle) = self.storage.get_circle(mls_group_id)? else {
            return Ok(false);
        };

        let mut current = circle.relays.clone();
        current.sort();
        current.dedup();
        let from_engine = !named.is_empty();
        let engine_relays = if from_engine {
            let mut engine_relays = usable_relays(named);
            engine_relays.sort();
            engine_relays.dedup();
            engine_relays
        } else {
            current.clone()
        };
        let rotated = routing_id != circle.nostr_group_id;
        if current == engine_relays && !rotated {
            return Ok(false);
        }
        // The receiving end of an admin's relay update: a non-admin member
        // learns the new routing set from the engine's component rather than
        // from `update_circle_relays`, so this is that member's write site.
        // Before the collision check: the engine sends the circle's traffic
        // to these relays whether or not the row follows.
        let recorded = if from_engine {
            self.record_contaminated(&engine_relays, ContaminationSource::CircleRouting)
        } else {
            Ok(())
        };
        // The route install is what notes a collision, and holds both
        // circles: the row of a circle it holds stays where it was, and so
        // does one whose new id another row may hold.
        if rotated
            && (self
                .host
                .notes()
                .stands(mls_group_id, ChangeNote::RoutingCollision)
                != Some(false)
                || !self
                    .storage
                    .routing_id_holders(&routing_id, mls_group_id)?
                    .is_empty())
        {
            return recorded.map(|()| false);
        }
        recorded?;
        // The routing it leaves served every epoch before this one: kept, in
        // the move's own transaction, while those can still be fetched, so
        // their traffic is fetched again where it was sent.
        let epoch = epoch()?;
        let oldest_kept = epoch.saturating_sub(routing_retained_epochs());
        let prior = PriorRouting {
            nostr_group_id: circle.nostr_group_id,
            relays: &current,
            until_epoch: epoch,
            oldest_kept,
            written_at: crate::util::unix_now_secs(),
        };
        // The new id is asked from the oldest instant the engine keeps of the
        // circle's recent epochs — the rotating commit's among them, however
        // late it was applied — or, when nothing it keeps says, from the
        // stream's cold start.
        let cursor_floor_ms = if rotated {
            oldest_kept_transport_secs(self.host.store(), mls_group_id, oldest_kept)
                .map(|secs| i64::try_from(secs).unwrap_or(i64::MAX).saturating_mul(1000))
        } else {
            None
        };
        let mut moved = circle;
        moved.relays = engine_relays;
        moved.nostr_group_id = routing_id;
        moved.updated_at = crate::util::unix_now_secs();
        self.storage
            .follow_routing(&moved, &prior, cursor_floor_ms)?;
        self.routing_moved.notify_one();
        Ok(true)
    }

    /// Follows, for every circle this device holds, the routing its engine
    /// state names and its row does not: a follow a kill between a commit
    /// and its persist missed, or one an error stopped. Best-effort; one
    /// line says how many failed, in buckets, and names none.
    pub async fn reconcile_routing(&self) {
        // An open's recovery that could not run is made before the pass the
        // caller is about to run.
        self.recover_if_owed().await;
        self.retry_owed_purges();
        let circles = match self.storage.get_all_circles() {
            Ok(circles) => circles,
            Err(e) => {
                log::debug!("routing reconcile: the circles were not read: {}", e.code());
                return;
            }
        };
        let mut failed = 0;
        for circle in circles {
            if self
                .resync_circle_relays_from_mdk(&circle.mls_group_id)
                .is_err()
            {
                failed += 1;
            }
        }
        if failed > 0 {
            log::debug!(
                "routing reconcile: {} circle(s) not followed (retried at the next)",
                bucket(failed)
            );
        }
    }

    /// The circle routed by `routing_id`: the one whose routing id it is, or
    /// one a prior routing of which used it — what an event still addressed
    /// to a rotated circle's prior `#h` is for.
    ///
    /// # Errors
    ///
    /// Returns the store's error.
    pub(crate) fn circle_routed_by(&self, routing_id: &[u8; 32]) -> Result<Option<Circle>> {
        let found = match self.storage.circles_named_by(routing_id)?.as_slice() {
            [] => self.storage.circle_with_prior_routing_id(routing_id)?,
            [one] => self.storage.get_circle(one)?,
            // Two rows name the id — a Welcome named one this device already
            // held: neither circle is told what the other's traffic or writes
            // said.
            _ => None,
        };
        // A circle held for a routing collision is routed by nothing: its
        // id's traffic may be the other circle's, which would then be
        // published to this one's relays or mark it caught up. A note that
        // cannot be read holds it too.
        Ok(found.filter(|circle| {
            self.host
                .notes()
                .stands(&circle.mls_group_id, ChangeNote::RoutingCollision)
                == Some(false)
        }))
    }

    /// Resolves once a circle's row has moved to new relays since the last
    /// time it resolved, whichever plane applied the change: one wake held
    /// for a waiter not yet waiting, never a queue of them.
    pub(crate) async fn routing_moved(&self) {
        self.routing_moved.notified().await;
    }

    /// Where `mls_group_id`'s traffic of an epoch that can still be fetched
    /// was sent: `current`, its relays now, and the relays of every prior
    /// routing an epoch inside the retained-history windows used
    /// (`app-components/nostr-routing-v1.md` 56-62), each held to the one
    /// relay policy. A store that cannot say gives `current` alone.
    pub fn routing_addresses(&self, mls_group_id: &GroupId, current: &[String]) -> Vec<String> {
        let mut addresses = current.to_vec();
        for (_, relays) in self.prior_routings(mls_group_id, None) {
            addresses.extend(relays);
        }
        addresses.sort();
        addresses.dedup();
        addresses
    }

    /// Each routing id `mls_group_id` is listened for at now (`now`,
    /// seconds), with the relays it is listened at: `routing_id`, its id now,
    /// at `current` first; then each id a prior routing used, at the relays
    /// it was used with — a prior relay set of the same id joins
    /// `routing_id`'s — for a day from that routing's own write (a clock
    /// reading earlier than the write reads as the day over) and while an
    /// epoch inside the window still used it (decision 237). A routing left
    /// keeps no standing REQ for longer, though its traffic is still fetched
    /// there by id ([`Self::routing_addresses`]); and an id is asked for only
    /// where it was sent, so a relay that never carried a rotated circle's
    /// new id is not told it.
    pub fn standing_routings(
        &self,
        mls_group_id: &GroupId,
        routing_id: [u8; 32],
        current: &[String],
        now: i64,
    ) -> Vec<([u8; 32], Vec<String>)> {
        self.routings(
            mls_group_id,
            routing_id,
            current,
            Some((now.saturating_sub(PRIOR_ROUTING_STANDS_SECS), now)),
        )
    }

    /// [`Self::standing_routings`] without the day: each routing id the
    /// circle's traffic of an epoch that can still be fetched was sent under,
    /// with the relays it was sent to — what a refetch of a range of its
    /// history asks, one id at its own relays at a time.
    pub fn kept_routings(
        &self,
        mls_group_id: &GroupId,
        routing_id: [u8; 32],
        current: &[String],
    ) -> Vec<([u8; 32], Vec<String>)> {
        self.routings(mls_group_id, routing_id, current, None)
    }

    fn routings(
        &self,
        mls_group_id: &GroupId,
        routing_id: [u8; 32],
        current: &[String],
        written_since: Option<(i64, i64)>,
    ) -> Vec<([u8; 32], Vec<String>)> {
        let mut routings = vec![(routing_id, current.to_vec())];
        for (id, relays) in self.prior_routings(mls_group_id, written_since) {
            match routings.iter_mut().find(|(seen, _)| *seen == id) {
                Some((_, kept)) => kept.extend(relays),
                None => routings.push((id, relays)),
            }
        }
        for (_, relays) in &mut routings {
            relays.sort();
            relays.dedup();
        }
        routings
    }

    /// The first second, after `now`, at which a prior routing that stands
    /// now no longer does: where the session's follow wakes by itself, so a
    /// day is a day and not "until the next follow". `None` when none
    /// stands, or the store cannot say.
    pub(crate) fn next_prior_routing_end(&self, now: i64) -> Option<i64> {
        self.storage
            .earliest_prior_routing_written(now.saturating_sub(PRIOR_ROUTING_STANDS_SECS), now)
            .ok()
            .flatten()
            .map(|written| written.saturating_add(PRIOR_ROUTING_STANDS_SECS + 1))
    }

    /// Wakes the session's follow as a routing move would, with no row
    /// moved: after the app changes what the session lists, and when a
    /// circle is left.
    pub(crate) fn wake_routing_follow(&self) {
        self.routing_moved.notify_one();
    }

    /// Keeps a circle row routed by `nostr_group_id` with no engine group
    /// behind it: what a test of a store keyed by routing id writes under.
    ///
    /// # Panics
    ///
    /// When the store refuses the row: a test's setup.
    #[cfg(any(test, feature = "test-utils"))]
    pub fn keep_circle_row_for_test(&self, nostr_group_id: [u8; 32]) {
        self.storage
            .save_circle(&Circle {
                mls_group_id: GroupId::from_slice(&nostr_group_id),
                nostr_group_id,
                display_name: "Test".to_string(),
                circle_type: CircleType::LocationSharing,
                relays: Vec::new(),
                created_at: 1,
                updated_at: 1,
            })
            .expect("the row is kept");
    }

    /// Makes the next follow a persist would make not happen, as a process
    /// killed between the engine's commit and Haven's persist would leave it.
    #[cfg(any(test, feature = "test-utils"))]
    pub fn skip_next_follow_for_test(&self) {
        self.skip_next_follow
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// Runs `edit` once, inside the next own-profile sync, after it has read
    /// the outbox and before it reads the staged picture.
    #[cfg(any(test, feature = "test-utils"))]
    pub fn during_next_profile_sync_for_test(&self, edit: impl FnOnce(&Self) + Send + 'static) {
        *self
            .mid_profile_sync
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Box::new(edit));
    }

    /// The edit [`Self::during_next_profile_sync_for_test`] queued, if any.
    #[cfg(any(test, feature = "test-utils"))]
    pub(super) fn take_mid_profile_sync(&self) -> Option<MidProfileSync> {
        self.mid_profile_sync
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    }

    /// [`Self::wake_routing_follow`], for a test that dated a routing.
    #[cfg(any(test, feature = "test-utils"))]
    pub fn wake_routing_follow_for_test(&self) {
        self.wake_routing_follow();
    }

    /// One polled event taken in through [`Publishing::ingest_for_poll`], in
    /// a hold of `mode`, and the member directory brought to what the call
    /// folded: a poll has no plane to ask for that pass.
    ///
    /// # Errors
    ///
    /// As [`Publishing::ingest_for_poll`].
    pub async fn ingest_polled(
        &self,
        mode: DriveMode,
        event: &VerifiedEvent,
    ) -> Result<PollOutcome> {
        let outcome = self.publishing().ingest_for_poll(mode, event).await?;
        if let Some(verdict) = DirectoryReconcile::for_receive_results(&outcome.replayed) {
            self.reconcile_member_directory_best_effort(verdict).await;
        }
        Ok(outcome)
    }

    /// `event` taken in as the app's foreground poll takes one: in a full
    /// hold, so what the engine stages is recorded and sent by the session's
    /// own transport. What the call folded.
    ///
    /// # Errors
    ///
    /// As [`Self::ingest_polled`].
    #[cfg(any(test, feature = "test-utils"))]
    pub async fn ingest_staging_for_test(
        &self,
        event: &Event,
    ) -> Result<Vec<LocationMessageResult>> {
        self.ingest_as_for_test(DriveMode::Full, event).await
    }

    #[cfg(any(test, feature = "test-utils"))]
    async fn ingest_as_for_test(
        &self,
        mode: DriveMode,
        event: &Event,
    ) -> Result<Vec<LocationMessageResult>> {
        let event = VerifiedEvent::from_pool(event.clone());
        Ok(self.ingest_polled(mode, &event).await?.replayed)
    }

    /// Why the circle cannot share, read in a hold of the mode a caller in
    /// front of its user (`foreground`) or behind takes.
    ///
    /// # Errors
    ///
    /// As [`Self::circle_recovery`].
    #[cfg(any(test, feature = "test-utils"))]
    pub async fn circle_recovery_for_test(
        &self,
        mls_group_id: &GroupId,
        foreground: bool,
    ) -> Result<Option<RecoveryCause>> {
        let mode = if foreground {
            DriveMode::Full
        } else {
            DriveMode::FinishOnly
        };
        self.circle_recovery(mls_group_id, mode).await
    }

    /// `event` taken in as a receive plane that only finishes takes one.
    /// What the call folded.
    ///
    /// # Errors
    ///
    /// As [`Self::ingest_polled`].
    #[cfg(any(test, feature = "test-utils"))]
    pub async fn ingest_for_test(&self, event: &Event) -> Result<Vec<LocationMessageResult>> {
        self.ingest_as_for_test(DriveMode::FinishOnly, event).await
    }

    /// Every routing id `mls_group_id` has used that a prior routing it keeps
    /// names, beside the one it has now, standing or not: what a listing of
    /// the circle can hold.
    pub(crate) fn routing_ids_of(&self, mls_group_id: &GroupId) -> Vec<[u8; 32]> {
        let mut ids: Vec<[u8; 32]> = self.nostr_group_id_for(mls_group_id).into_iter().collect();
        if let Ok(prior) = self.storage.prior_routings(mls_group_id, 0, None) {
            for (id, _) in prior {
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
        }
        ids
    }

    fn prior_routings(
        &self,
        mls_group_id: &GroupId,
        written_since: Option<(i64, i64)>,
    ) -> Vec<([u8; 32], Vec<String>)> {
        let Ok(epoch) = self.host.read_groups(|groups| groups.epoch(mls_group_id)) else {
            return Vec::new();
        };
        match self.storage.prior_routings(
            mls_group_id,
            epoch.saturating_sub(routing_retained_epochs()),
            written_since,
        ) {
            Ok(prior) => prior
                .into_iter()
                .map(|(id, relays)| (id, usable_relays(relays)))
                .collect(),
            Err(e) => {
                log::warn!("a circle's prior routing was not read: {}", e.code());
                Vec::new()
            }
        }
    }

    /// Moves the instant every prior routing of `mls_group_id` was written
    /// to `written_at` (seconds): how a test ages a routing change, or plants
    /// one written after a clock that has since been set back.
    ///
    /// # Panics
    ///
    /// When the store's lock is poisoned or the write fails: a test's setup.
    #[cfg(any(test, feature = "test-utils"))]
    pub fn date_prior_routing_for_test(&self, mls_group_id: &GroupId, written_at: i64) {
        self.storage
            .conn()
            .lock()
            .expect("the store's lock")
            .execute(
                "UPDATE routing_history SET written_at = ?2 WHERE mls_group_id = ?1",
                rusqlite::params![mls_group_id.as_slice(), written_at],
            )
            .expect("the routing history is dated");
    }

    // ==================== Epoch-rotation repair (C4) ========================

    /// When this device asked to leave `mls_group_id`, unix seconds on the
    /// clock that asked ([`CircleStorage::mark_leave_intent`]).
    ///
    /// # Errors
    ///
    /// Returns the store's error.
    pub fn leave_intent_at(&self, mls_group_id: &GroupId) -> Result<Option<i64>> {
        self.storage.leave_intent_at(mls_group_id)
    }

    /// Whether an invitation from one of `members` may be held unanswered.
    /// Until as many invitations are held again as were held before a
    /// restart, one not yet polled back counts, and so does a store that
    /// cannot say.
    fn reinvite_may_be_held(&self, members: &[MemberId]) -> bool {
        let held = self.pending_welcomes.previews();
        if held.is_empty() || !self.held_polled_back(held.len()) {
            return !matches!(self.storage.held_invitation_outstanding(), Ok(false));
        }
        held.iter().any(|(_, preview)| {
            hex::decode(&preview.inviter_pubkey).map_or(true, |inviter| {
                members.iter().any(|member| member.as_slice() == inviter)
            })
        })
    }

    /// Whether as many invitations as were held when this process opened are
    /// held again (`held` now), latched once they have been.
    fn held_polled_back(&self, held: usize) -> bool {
        use std::sync::atomic::Ordering;
        if held >= self.held_at_open {
            self.held_polled_back.store(true, Ordering::Release);
        }
        self.held_polled_back.load(Ordering::Acquire)
    }

    /// The count of held invitations to keep durably for `held` now: never
    /// fewer than were held at the open until those have been polled back,
    /// so a second restart still knows of them.
    fn held_to_record(&self, held: usize) -> usize {
        if self.held_polled_back(held) {
            held
        } else {
            held.max(self.held_at_open)
        }
    }

    // ==================== Publish-before-apply (Rule 13) ====================

    /// Stamps a circle's "a peer's fix arrived" time for every location a
    /// resolution replayed and this fold persisted.
    ///
    /// The receive planes' callers stamp what they route; a fix replayed
    /// inside a resolution has no such caller, and unstamped it leaves the
    /// circle reading as one nothing arrives in. Best-effort: an unrecorded
    /// arrival only makes that reading more cautious.
    fn note_replayed_fixes(&self, folded: &[LocationMessageResult]) {
        let now_ms = crate::util::unix_now_millis();
        let mut stamped: Vec<&GroupId> = Vec::new();
        for result in folded {
            let LocationMessageResult::Location { group_id, .. } = result else {
                continue;
            };
            if stamped.contains(&group_id) {
                continue;
            }
            stamped.push(group_id);
            if let Ok(Some(circle)) = self.storage.get_circle(group_id) {
                let _ = self.storage.note_peer_event(&circle.nostr_group_id, now_ms);
            }
        }
    }

    /// Deletes `member_pubkeys` from the member directory, best-effort.
    fn forget_removed(&self, member_pubkeys: &[String]) {
        for pubkey_hex in member_pubkeys {
            if let Err(e) = self.storage.delete_directory_member(pubkey_hex) {
                log::warn!(
                    "member directory: removal row not deleted (the next reconcile \
                     demotes it instead of deleting it): {}",
                    e.code()
                );
            }
        }
    }

    /// Re-derives the row of every circle `results` report updated
    /// ([`Self::resync_circle_relays_from_mdk`]). Best-effort: the next
    /// commit the circle applies retries it.
    fn resync_updated_circles(&self, results: &[LocationMessageResult]) {
        #[cfg(any(test, feature = "test-utils"))]
        if results
            .iter()
            .any(|result| matches!(result, LocationMessageResult::GroupUpdate { .. }))
            && self
                .skip_next_follow
                .swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            return;
        }
        let mut updated: Vec<&GroupId> = Vec::new();
        for result in results {
            if let LocationMessageResult::GroupUpdate { group_id } = result {
                if !updated.contains(&group_id) {
                    updated.push(group_id);
                }
            }
        }
        for group_id in updated {
            if let Err(e) = self.resync_circle_relays_from_mdk(group_id) {
                log::debug!(
                    "relay re-sync failed (will retry on next commit): {}",
                    e.code()
                );
            }
        }
    }

    // ==================== Member Management ====================

    /// Stamps the circle row as changed now.
    fn touch_circle(&self, mls_group_id: &GroupId) -> Result<()> {
        if let Some(mut circle) = self.storage.get_circle(mls_group_id)? {
            circle.updated_at = crate::util::unix_now_secs();
            self.storage.save_circle(&circle)?;
        }
        Ok(())
    }

    /// Gets members of a circle with resolved contact info.
    ///
    /// # Errors
    ///
    /// Returns an error if retrieving members fails.
    pub fn get_members(&self, mls_group_id: &GroupId) -> Result<Vec<CircleMember>> {
        let (member_hexes, admins) = self
            .host
            .read_groups(|groups| {
                groups.member_pubkeys(mls_group_id).map(|members| {
                    (
                        members,
                        groups.admin_pubkeys(mls_group_id).unwrap_or_default(),
                    )
                })
            })
            .map_err(CircleError::from_session)?;
        self.members_with_contacts(member_hexes, &admins)
    }

    /// A roster as the engine read it, each member with the contact stored
    /// for it.
    fn members_with_contacts(
        &self,
        member_hexes: Vec<String>,
        admins: &[[u8; 32]],
    ) -> Result<Vec<CircleMember>> {
        // Admin pubkeys are raw x-only bytes; hex-encode to compare with members.
        let admin_hexes: std::collections::HashSet<String> =
            admins.iter().map(hex::encode).collect();

        let mut members = Vec::with_capacity(member_hexes.len());
        for pubkey_hex in member_hexes {
            let is_admin = admin_hexes.contains(&pubkey_hex);
            let contact = self.storage.get_contact(&pubkey_hex)?;
            members.push(CircleMember {
                pubkey: pubkey_hex,
                display_name: contact.as_ref().and_then(|c| c.display_name.clone()),
                is_admin,
            });
        }

        Ok(members)
    }

    // ==================== Contact Management ====================

    /// Sets or updates a contact (stored locally only, never synced to relays).
    ///
    /// # Errors
    ///
    /// Returns an error if saving the contact fails.
    pub fn set_contact(
        &self,
        pubkey: &str,
        display_name: Option<&str>,
        notes: Option<&str>,
    ) -> Result<Contact> {
        let now = crate::util::unix_now_secs();
        let existing = self.storage.get_contact(pubkey)?;
        let created_at = existing.as_ref().map_or(now, |c| c.created_at);

        let contact = Contact {
            pubkey: pubkey.to_string(),
            display_name: display_name.map(ToString::to_string),
            notes: notes.map(ToString::to_string),
            created_at,
            updated_at: now,
        };

        self.storage.save_contact(&contact)?;
        Ok(contact)
    }

    /// Gets a contact by pubkey.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn get_contact(&self, pubkey: &str) -> Result<Option<Contact>> {
        self.storage.get_contact(pubkey)
    }

    /// Gets all contacts.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn get_all_contacts(&self) -> Result<Vec<Contact>> {
        self.storage.get_all_contacts()
    }

    /// Deletes a contact.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn delete_contact(&self, pubkey: &str) -> Result<()> {
        self.storage.delete_contact(pubkey)
    }

    // ==================== Member directory (picker) ====================

    /// Rewrites the local member directory from the union of current
    /// co-members across every visible circle, then sweeps expired rows.
    ///
    /// Returns `false` when the pass DEFERRED: a circle's membership commit is
    /// still in flight, so its roster is the engine's optimistic projection and
    /// nothing was written or purged. The caller simply reads the directory as
    /// it stands; the next membership change reconciles again.
    ///
    /// Passing the union — never a per-circle roster — is also what keeps the
    /// table free of circle attribution: every current co-member is stamped in
    /// one pass, so no row can be tied to a circle even by write timing.
    ///
    /// # Circles this pass refuses to trust
    ///
    /// Two engine states answer a roster read `Ok` while the answer is not
    /// applied state, and both SKIP rather than defer — deferring on either
    /// would freeze the whole directory for the life of the session, which is
    /// the failure the skip exists to avoid, reached from the other side. Their
    /// members age out on the ordinary window and are restored by the first
    /// reconcile after the group recovers:
    ///
    /// * a circle quarantined at session-open hydration, which cannot heal
    ///   before the next session open; and
    /// * a circle the engine has reported `Unrecoverable`, whose roster is
    ///   frozen at its last stable epoch — re-stamping it every pass would pin
    ///   those people `Current` with the never-purge sentinel for ever, and no
    ///   removal there could ever be observed. It never heals on its own:
    ///   only joining a replacement Welcome (a re-invite) clears the halt.
    ///
    /// # What may enter it
    ///
    /// Only rosters from groups the engine reports settled
    /// ([`ConvergedRoster::Converged`]). A roster read while a commit is staged
    /// is the engine's optimistic projection, and branch selection can withdraw
    /// a commit that was already published and confirmed — a row created from
    /// that state would describe a co-membership that never happened.
    ///
    /// [`DirectoryReconcile::RewriteWithdrawing`] is the other half of that
    /// rule: when the engine HAS withdrawn state, anyone who drops out of the
    /// union is deleted rather than aged out, because storage cannot tell a
    /// withdrawn add from an ordinary departure (the schema carries no
    /// `first_seen_day` — it is a partition leak) and the fold that surfaces the
    /// withdrawal keeps only the group id, so the individual superseded commit
    /// is not recoverable either. That verdict is DURABLE: it is recorded before
    /// the pass runs and cleared only by a withdrawing pass that completed, so a
    /// deferral, an error or a process death re-arms it instead of losing it.
    ///
    /// # What this does NOT promise
    ///
    /// It is not all-or-nothing. Nothing is written while any roster is still
    /// unread, so a partial union can never be persisted, and an error before
    /// the deletes leaves the directory exactly as it was. The retire set lands
    /// as ONE transaction, so it is applied whole or not at all; a failure
    /// after it still leaves those rows deleted, which is the safe direction —
    /// an over-eager delete costs a convenience the next successful pass
    /// restores, while the alternative leaves someone whose membership ended
    /// still offered as a co-member.
    ///
    /// # Errors
    ///
    /// Returns [`CircleError::Mls`] if a circle's roster read failed for any
    /// reason other than the engine not holding that group, and
    /// [`CircleError::Database`]/[`CircleError::Storage`] on a directory write
    /// failure.
    pub async fn reconcile_member_directory(
        &self,
        mode: DirectoryReconcile,
        now_unix_secs: i64,
    ) -> Result<bool> {
        // Serializes the read-union → write-union against every other reconcile
        // and against `remove_members` (see [`Self::directory_lock`]).
        let _serialized = self.directory_lock.lock().await;
        // A member a commit of this device's removed is deleted, not aged
        // out: this pass would only demote the row it found. Anyone another
        // circle still has is written back below.
        let removed = std::mem::take(
            &mut *self
                .own_removals
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        self.forget_removed(&removed);

        // A withdrawal is owed until a withdrawing pass actually completes.
        // Recorded BEFORE any read, because the reasons this pass may not finish
        // — a circle mid-publish, a transient backend failure — are exactly the
        // conditions a multi-admin commit race produces, i.e. the conditions
        // that generate withdrawals in the first place.
        if mode == DirectoryReconcile::RewriteWithdrawing {
            self.storage.set_directory_withdrawal_owed(true)?;
        }
        let mode = if self.storage.directory_withdrawal_owed()? {
            DirectoryReconcile::RewriteWithdrawing
        } else {
            mode
        };

        // Read before any roster: a circle ended while this pass runs keeps
        // its debt for the next.
        let sever_owed = self.storage.directory_sever_owed()?;

        let mut union: BTreeSet<String> = BTreeSet::new();
        // Rosters of circles another member's commit removed this device
        // from. Their members are former co-members whose relationship was
        // severed without the user's say (owner decision D3, the "they remove
        // you" direction), so they are deleted rather than aged out — but
        // only if no live circle still puts them in the union.
        let mut severed: BTreeSet<String> = BTreeSet::new();
        let mut settled: Vec<GroupId> = Vec::new();

        for circle in self.storage.get_all_circles()? {
            let group_id = &circle.mls_group_id;
            // A quarantined circle answers nothing. A disbanded circle is
            // neither a live roster nor a removal: its former members age
            // out as after a leave. An unrecoverable circle answers roster
            // reads with the roster frozen at its last stable epoch:
            // trusting it would re-stamp those people present on every pass,
            // and no removal there could ever be observed.
            let Some(view) = self.host.view(group_id) else {
                continue;
            };
            let Some(record) = view
                .record
                .as_ref()
                .filter(|_| view.standing == Standing::Live)
            else {
                continue;
            };
            if view.disbanded || record.unrecoverable {
                continue;
            }
            let Some(membership) = self.storage.get_membership(group_id)? else {
                continue;
            };
            if !membership.status.is_visible() {
                continue;
            }
            if record.removed {
                // Only a copy another member's commit ended
                // (`LocalGroupCopyTerminated`, not voluntary) owes the
                // delete: the co-members of a circle the user chose to leave
                // age out on the ordinary window. A roster that cannot be
                // read keeps the debt.
                if sever_owed.contains(group_id) {
                    if let Ok(members) = &view.members {
                        severed.extend(members.iter().cloned());
                        settled.push(group_id.clone());
                    }
                }
                continue;
            }
            match self.converged_roster(group_id)? {
                ConvergedRoster::Converged {
                    member_pubkeys_hex, ..
                } => union.extend(member_pubkeys_hex),
                // No live group behind this circle row: nothing to read, and an
                // empty roster is not evidence that its members left.
                ConvergedRoster::Absent => {}
                ConvergedRoster::NotConverged => return Ok(false),
            }
        }

        // Every roster contains this device. The directory is a list of OTHER
        // people; a self row would offer the user to themselves in "members of
        // your circles".
        let own_hex = self.host.identity_pubkey().to_hex();
        union.remove(&own_hex);
        severed.remove(&own_hex);

        // One deduplicated delete pass over both destructive sets, rather than
        // one loop each: under the withdrawing verdict the severed set is
        // largely a subset of the sweep set, and a person can only be deleted
        // once.
        let withdrawn: Vec<String> = if mode == DirectoryReconcile::RewriteWithdrawing {
            self.storage
                .ranked_directory_members(now_unix_secs)?
                .into_iter()
                .filter(|entry| entry.tier == DirectoryTier::Current)
                .map(|entry| entry.pubkey_hex)
                .filter(|pubkey_hex| !union.contains(pubkey_hex))
                .collect()
        } else {
            Vec::new()
        };
        let retire: Vec<String> = severed
            .difference(&union)
            .chain(&withdrawn)
            .collect::<BTreeSet<&String>>()
            .into_iter()
            .cloned()
            .collect();
        self.storage.delete_directory_members(&retire)?;

        let union: Vec<String> = union.into_iter().collect();
        self.storage.sync_co_members(&union, now_unix_secs)?;
        self.storage
            .prune_expired_directory_members(now_unix_secs)?;
        if mode == DirectoryReconcile::RewriteWithdrawing {
            self.storage.set_directory_withdrawal_owed(false)?;
        }
        self.storage.settle_directory_sever(&settled)?;
        Ok(true)
    }

    /// The circle's roster, when it is one to act on (decision Q-6): the
    /// runtime holds the circle at a settled epoch with no commit of this
    /// device's pending or staged and no input it has not taken in. Anything
    /// else is the engine's projection of a change that may not stand.
    ///
    /// # Errors
    ///
    /// The runtime's fixed code when the roster of a settled circle cannot
    /// be read.
    pub(crate) fn converged_roster(&self, group_id: &GroupId) -> Result<ConvergedRoster> {
        let Some(view) = self.host.view(group_id) else {
            return Ok(ConvergedRoster::Absent);
        };
        let Some(record) = view
            .record
            .as_ref()
            .filter(|_| view.standing == Standing::Live)
        else {
            return Ok(ConvergedRoster::Absent);
        };
        if !view.stable || view.pending_commit.is_some() || view.staged || view.stored_input {
            return Ok(ConvergedRoster::NotConverged);
        }
        let member_pubkeys_hex = view
            .members
            .clone()
            .map_err(|code| CircleError::Mls(code.to_owned()))?;
        Ok(ConvergedRoster::Converged {
            member_pubkeys_hex,
            removed: record.removed,
        })
    }

    /// The whole member directory in picker order — current co-members first,
    /// then recent ones.
    ///
    /// Deletes everyone past the retention window before selecting, so the
    /// three days hold on an install that never reaches
    /// [`Self::reconcile_member_directory`] — nothing here hides a row it
    /// leaves on disk (owner decision D3). `now_unix_secs` is the current Unix
    /// seconds clock.
    ///
    /// # Errors
    ///
    /// Returns an error if the database read fails.
    pub fn ranked_directory_members(
        &self,
        now_unix_secs: i64,
    ) -> Result<Vec<super::DirectoryEntry>> {
        self.storage.ranked_directory_members(now_unix_secs)
    }

    /// Runs a reconcile as a best-effort side effect of a write site, logging a
    /// failure instead of failing the operation that triggered it.
    ///
    /// The directory is a convenience surface: a membership change must not fail
    /// because the picker's index could not be refreshed. A deferral is silent
    /// (a commit in flight is ordinary); a genuine failure is logged, because
    /// while it persists a departed co-member keeps reading as current.
    pub(crate) async fn reconcile_member_directory_best_effort(&self, mode: DirectoryReconcile) {
        self.reconcile_member_directory_at(mode, crate::util::unix_now_secs())
            .await;
    }

    /// [`Self::reconcile_member_directory_best_effort`] against a caller-owned
    /// clock, single-flighted.
    ///
    /// At most one walk runs at a time. A caller that arrives while one is in
    /// progress leaves its verdict behind — folded to the STRONGEST asked for,
    /// so a withdrawal is never downgraded by an ordinary rewrite queued beside
    /// it — and returns immediately; the running walk drains the slot before it
    /// finishes. That is what collapses a commit storm (a peer leaving a circle
    /// of M produces up to M−1 competing auto-commits, each of which would
    /// otherwise walk every circle) and a catch-up backlog into one pass.
    ///
    /// A verdict picked up by an in-flight walk is reconciled against THAT
    /// walk's clock, not the queuing caller's — the two are the same wall clock
    /// in production, and only a caller that owns its clock (the leave path)
    /// passes anything else, at a moment when nothing else is running.
    async fn reconcile_member_directory_at(&self, mode: DirectoryReconcile, now_unix_secs: i64) {
        {
            let mut flight = self
                .directory_flight
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            flight.owed = Some(flight.owed.map_or(mode, |owed| owed.max(mode)));
            if flight.running {
                return;
            }
            flight.running = true;
        }
        loop {
            // `owed` is taken and `running` cleared in ONE critical section, so
            // a caller that queues a verdict either sees `running` and is
            // adopted by this walk, or finds it clear and runs the walk itself.
            // Splitting them would drop a verdict queued in the gap.
            let next = {
                let mut flight = self
                    .directory_flight
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let taken = flight.owed.take();
                if taken.is_none() {
                    flight.running = false;
                }
                drop(flight);
                taken
            };
            let Some(next) = next else { return };
            if let Err(e) = self.reconcile_member_directory(next, now_unix_secs).await {
                log::warn!(
                    "member directory reconcile failed (retries on the next membership change): {}",
                    e.code()
                );
            }
        }
    }

    /// The directory verdict for a raw engine event batch.
    ///
    /// Records nothing: what a batch says of a circle's epoch and traffic is
    /// [`Self::note_inbound_group_events`]'s to record, and whether a group
    /// is unrecoverable is MDK's persisted flag, read where it is needed.
    #[allow(clippy::unused_self)]
    pub(crate) fn directory_verdict_for_events(
        &self,
        events: &[GroupEvent],
    ) -> Option<DirectoryReconcile> {
        DirectoryReconcile::for_group_events(events)
    }

    /// Records what an engine batch says of each circle it names: that
    /// another member's traffic arrived, and that the epoch changed.
    ///
    /// Called ONCE per batch: by the receive planes, which store theirs
    /// through [`Self::persist_for_routing`], and by [`CircleRows::persist`]
    /// for this device's own calls and the polls. Two properties decide what counts as an arrival:
    ///
    /// * **Only authenticated events stamp it.** An object the engine refused
    ///   for want of room is one an observer of the circle's public `#h` can
    ///   mint, and would hold the repair gate shut for free
    ///   (`circle::rotation` gate 4).
    /// * **Only another member's traffic stamps it.** This device's own
    ///   message and its own confirmed commit do not. `EpochChanged` names
    ///   no author, so it is left to gate 3, which reads the stamp written
    ///   here for it first and for longer; a commit that lost branch
    ///   selection may leave the epoch's number as it was, and counts.
    pub(crate) fn note_inbound_group_events(&self, events: &[GroupEvent]) {
        let own = self.host.identity_pubkey().to_bytes();
        self.note_arrivals(events.iter().filter(|event| match event {
            GroupEvent::MessageReceived { sender, .. } => sender.as_slice() != own.as_slice(),
            GroupEvent::CommitRolledBack { .. } => true,
            _ => false,
        }));
        self.note_epoch_changes(events);
    }

    /// One arrival stamp per distinct circle named in `events`.
    fn note_arrivals<'a>(&self, events: impl Iterator<Item = &'a GroupEvent>) {
        let now_ms = crate::util::unix_now_millis();
        let mut stamped: HashSet<&GroupId> = HashSet::new();
        for event in events {
            let group_id = crate::nostr::mls::event_group_id(event);
            if !stamped.insert(group_id) {
                continue;
            }
            match self.storage.get_circle(group_id) {
                Ok(Some(circle)) => {
                    if let Err(e) = self
                        .storage
                        .note_inbound_group_event(&circle.nostr_group_id, now_ms)
                    {
                        log::warn!("inbound group-event observation not recorded: {}", e.code());
                    }
                }
                Ok(None) => {}
                Err(e) => log::warn!(
                    "inbound group-event observation: circle lookup failed: {}",
                    e.code()
                ),
            }
        }
    }

    /// Records the wall-clock instant of the `EpochChanged` in `events`, once
    /// per distinct circle.
    ///
    /// `EpochChanged` is the ONLY MLS-authenticated statement that a group's
    /// sender ratchets restarted, and the engine emits it from all three places
    /// an epoch can move: applying a peer's commit, confirming our own, and a
    /// convergence reorg. The folded [`LocationMessageResult::GroupUpdate`]
    /// cannot stand in for it — that variant also covers `PendingCommitRecovered`
    /// and `GroupHydrationRecovered`, neither of which resets a ratchet, and
    /// treating them as epoch changes would park a genuinely stuck circle behind
    /// gate 3 for a day for no reason.
    ///
    /// Best-effort: an unrecorded epoch change only makes the repair gate more
    /// permissive on the next tap, which the rate limit and the quiescence gate
    /// still bound.
    fn note_epoch_changes(&self, events: &[GroupEvent]) {
        let now_ms = chrono::Utc::now().timestamp_millis();
        let mut stamped: HashSet<&GroupId> = HashSet::new();
        for event in events {
            let GroupEvent::EpochChanged { group_id, .. } = event else {
                continue;
            };
            if !stamped.insert(group_id) {
                continue;
            }
            match self.storage.get_circle(group_id) {
                Ok(Some(circle)) => {
                    if let Err(e) = self
                        .storage
                        .note_epoch_change_seen(&circle.nostr_group_id, now_ms)
                    {
                        log::warn!("epoch-change observation not recorded: {}", e.code());
                    }
                }
                // A group with no circle row (a create still mid-flight, or a
                // circle already deleted) has nothing to record against.
                Ok(None) => {}
                Err(e) => log::warn!(
                    "epoch-change observation: circle lookup failed: {}",
                    e.code()
                ),
            }
        }
    }

    /// The routing ids of the circles the engine holds unrecoverable: MDK's
    /// persisted verdict, read from the session's snapshot.
    pub fn unrecoverable_circles(&self) -> Vec<[u8; 32]> {
        let circles = self.storage.get_all_circles().unwrap_or_default();
        self.host.read_groups(|groups| {
            circles
                .iter()
                .filter(|circle| groups.unrecoverable(&circle.mls_group_id) == Some(true))
                .map(|circle| circle.nostr_group_id)
                .collect()
        })
    }

    // ==================== Invitation Handling ====================

    /// Processes a gift-wrapped Welcome event (kind 1059) into a held pending
    /// welcome (hold-before-ingest, F3).
    ///
    /// The still-encrypted 1059 is held locally and a non-secret preview is
    /// derived via a transient peel. Pre-join, the kind-444 rumor carries only
    /// the `KeyPackage` `e` tag and the `relays` tag, and the MLS Welcome's
    /// `GroupInfo` is encrypted — so the full roster and group name are
    /// unavailable by design. The one member the preview DOES prove is the
    /// inviter, the NIP-59 seal author, and that identity is the whole of what
    /// an [`Invitation`] may claim: a roster size cannot be derived from an
    /// encrypted roster. Nothing is ingested until [`Self::accept_invitation`];
    /// declining leaves no on-wire trace (Rule 10).
    ///
    /// # Errors
    ///
    /// Returns [`CircleError::AlreadyProcessed`] for a duplicate, or
    /// [`CircleError::Mls`] if the gift wrap cannot be peeled.
    pub async fn process_gift_wrapped_invitation(
        &self,
        _recipient_keys: &Keys,
        gift_wrap_event: &Event,
    ) -> Result<Invitation> {
        log::debug!(
            "[CircleManager] process_gift_wrapped_invitation: wrapper={} kind={}",
            log_alias::event(EventIdHex(&gift_wrap_event.id.to_hex())),
            gift_wrap_event.kind.as_u16(),
        );

        // A resolved (accepted/declined) wrap is skipped; a still-held one is a
        // no-op (the store is idempotent per gift-wrap id).
        if self
            .storage
            .is_gift_wrap_processed(&gift_wrap_event.id)?
            .is_some()
        {
            return Err(CircleError::AlreadyProcessed);
        }
        if self.pending_welcomes.contains(&gift_wrap_event.id) {
            return Err(CircleError::AlreadyProcessed);
        }

        // Peel a non-secret preview WITHOUT ingesting; the encrypted 1059 is held
        // verbatim (the decrypted welcome bytes carry MLS join secrets and are
        // never stored — F3).
        let wrap = checked_wrap(gift_wrap_event)?;
        let preview = crate::nostr::mls::preview_welcome(&self.host, &wrap)
            .await
            .map_err(|_| not_an_invitation())?;
        let inviter_pubkey = preview.inviter_pubkey.clone();

        // Durable before the invitation is held: the held copy is gone after a
        // restart, and the `KeyPackage` it was made for must outlive that.
        self.pending_welcomes.insert_marked(
            PendingWelcome::new(gift_wrap_event.clone(), preview),
            |held| {
                self.storage
                    .set_held_invitation_count(self.held_to_record(held))
            },
        )?;

        let now = crate::util::unix_now_secs();
        Ok(Invitation {
            // Pre-join the real MLS group id is unavailable (it lives inside the
            // still-encrypted welcome). Key the invitation by the gift-wrap id as
            // a stand-in until Accept ingests and `GroupJoined` yields the real
            // id. DM-4: the Dart accept path passes the gift-wrap id.
            mls_group_id: GroupId::from_slice(gift_wrap_event.id.as_bytes()),
            circle_name: "New Circle".to_string(),
            inviter_pubkey,
            invited_at: now,
        })
    }

    /// Gets all pending invitations (from the held-welcome store).
    ///
    /// Each entry carries only what the transient peel proves — the
    /// NIP-59-seal-authenticated inviter — see
    /// [`Self::process_gift_wrapped_invitation`].
    ///
    /// # Errors
    ///
    /// Never errors; the `Result` is kept for API stability.
    pub fn get_pending_invitations(&self) -> Result<Vec<Invitation>> {
        Ok(self
            .pending_welcomes
            .previews()
            .into_iter()
            .map(|(id, preview)| Invitation {
                mls_group_id: GroupId::from_slice(id.as_bytes()),
                circle_name: "New Circle".to_string(),
                inviter_pubkey: preview.inviter_pubkey,
                invited_at: 0,
            })
            .collect())
    }

    /// Accepts an invitation to join a circle by ingesting the held welcome.
    ///
    /// Feeds the still-encrypted 1059 to the engine, which peels + joins and
    /// emits `GroupJoined` carrying the real MLS group id. Haven then
    /// materializes the circle row + accepted membership and drops the held
    /// welcome.
    ///
    /// # Errors
    ///
    /// Returns [`CircleError::NotFound`] if no welcome is held for `gift_wrap_id`,
    /// or [`CircleError::Mls`] if the join fails.
    pub async fn accept_invitation(&self, gift_wrap_id: &EventId) -> Result<CircleWithMembers> {
        let held = self
            .pending_welcomes
            .get(gift_wrap_id)
            .ok_or_else(|| CircleError::NotFound("No held welcome for invitation".to_string()))?;
        // The preview's inviter is a NIP-59 seal author, always 32 bytes of
        // hex (`inviter_from_sender`); anything else can match no welcomer.
        let inviter = hex::decode(&held.preview().inviter_pubkey).unwrap_or_default();
        // An intent already standing is an earlier accept's whose circle was
        // never recorded: recording one clears it in the same transaction.
        let unrecorded = self
            .storage
            .accept_intent_inviter(gift_wrap_id.as_bytes())?
            .is_some();
        // The user's consent, durable before the engine can join: a join
        // handed back at the next open is shown only with it.
        self.storage.record_accept_intent(gift_wrap_id, &inviter)?;

        // One hold from the join to its rows: no plane's hold, and no forget
        // of a circle left before, runs between the two.
        let mut rx = self
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .map_err(|_| CircleError::EngineHeld)?;
        let joined = self
            .accept_in(&mut rx, gift_wrap_id, &held, &inviter, unrecorded)
            .await;
        // An ended circle kept for this invitation is let go of, or forgotten
        // if nothing else keeps it.
        self.forget_left_groups(&mut rx);
        drop(rx);
        let (group_id, replaced) = joined?;
        if replaced {
            self.wake_routing_follow();
        }

        // Accepting is what makes the roster real, so it is the directory write
        // site — never the preview above, which is seal-authenticated only
        // (anyone can gift-wrap a welcome) and where a row would break
        // decline-leaves-no-trace. Placed after the storage write so the circle
        // the union is about to read is already persisted.
        self.reconcile_member_directory_best_effort(DirectoryReconcile::Rewrite)
            .await;

        self.get_circle(&group_id)?
            .ok_or_else(|| CircleError::NotFound("Circle not found after acceptance".to_string()))
    }

    /// [`Self::accept_invitation`] in the hold `rx`: the join, the check of
    /// who wrote the Welcome, and the circle's rows. The circle joined, and
    /// whether a row from before the join stood: a copy the Welcome
    /// replaced in place, which no plane followed.
    async fn accept_in(
        &self,
        rx: &mut Receive<'_>,
        gift_wrap_id: &EventId,
        held: &PendingWelcome,
        inviter: &[u8],
        unrecorded: bool,
    ) -> Result<(GroupId, bool)> {
        // The held copy is the one checked when it was first handed in.
        let wrap = VerifiedEvent::from_local(held.gift_wrap().clone());
        let via = MessageId::new(gift_wrap_id.to_bytes().to_vec());
        let accepted = crate::nostr::mls::accept_welcome(rx, &self.host, &self.receive, &wrap)
            .await
            .map_err(CircleError::from_session)?;
        let (group_id, events, welcomer) = match accepted {
            WelcomeAcceptance::Ingested(ingest) => {
                let (group_id, welcomer) = ingest
                    .effects
                    .events
                    .iter()
                    .find_map(|event| match event {
                        GroupEvent::GroupJoined {
                            group_id, welcomer, ..
                        } => Some((group_id.clone(), welcomer.clone())),
                        _ => None,
                    })
                    .ok_or_else(|| {
                        CircleError::Mls("welcome accept did not yield a joined group".to_string())
                    })?;
                (group_id, ingest.effects.events, Some(welcomer))
            }
            // An earlier accept joined, and its rows never committed: record
            // the circle now instead of telling the user to ask again. Who
            // wrote the Welcome is read from the join the engine still owes.
            WelcomeAcceptance::AlreadyJoined { group_id, effects } => {
                let welcomer = owed_joins(&self.host).and_then(|owed| {
                    owed.into_iter()
                        .find(|join| join.via_welcome == via)
                        .map(|join| join.welcomer)
                });
                (group_id, effects.events, welcomer)
            }
            // Terminal: the same Welcome can never succeed, so it is resolved
            // exactly as a decline is — held copy dropped, gift wrap marked so
            // the next poll does not surface it again, nothing on the wire.
            WelcomeAcceptance::NeedsNewInvite => {
                self.resolve_invitation(gift_wrap_id);
                return Err(CircleError::NeedsNewInvite);
            }
            // Held, not declined: the Welcome stays valid for the explicit
            // replacement consent MDK requires.
            WelcomeAcceptance::RejoinConfirmationRequired => {
                return Err(CircleError::RejoinConfirmationRequired);
            }
        };
        match welcomer {
            Some(Some(welcomer)) if welcomer.as_slice() == inviter => {}
            Some(Some(_)) => {
                self.undo_unconsented_join(rx, &group_id, gift_wrap_id)?;
                crate::nostr::mls::acknowledge_outputs(rx, &self.host, &[via]);
                // After the undo, so nothing of the refused join lands in a
                // row it deleted; the rest of the batch is still stored
                // (Security Rule 12).
                drop(self.persist_batch(rx, &events));
                return Err(CircleError::NeedsNewInvite);
            }
            // The join is no longer owed and no earlier accept stood
            // unrecorded: it was recorded, and its record was checked.
            None if !unrecorded => {}
            // Who wrote it cannot be told now — a join no longer owed though
            // an accept stood unrecorded, or one MDK names no author for:
            // nothing is written and nothing undone.
            Some(None) | None => {
                return Err(CircleError::Storage(
                    "the inviter of a joined circle was not read".into(),
                ))
            }
        }
        if !self.end_earlier_leave(rx, &group_id)? {
            self.resolve_invitation(gift_wrap_id);
            crate::nostr::mls::acknowledge_outputs(rx, &self.host, &[via]);
            drop(self.persist_batch(rx, &events));
            return Err(CircleError::NeedsNewInvite);
        }
        self.end_accepts(&group_id, Some(&via))?;

        let (circle, membership) = Self::joined_circle_rows(
            &**rx,
            &group_id,
            Some(held.preview().inviter_pubkey.clone()),
        )?;
        let replaced = matches!(self.storage.get_circle(&group_id), Ok(Some(_)));
        // A joined circle carries the INVITER's routing relays, which is the
        // most common way a relay this user never chose starts seeing their
        // kind-445. Recorded before the row: without the record there is no
        // circle to send to.
        self.record_contaminated(&circle.relays, ContaminationSource::CircleRouting)?;
        // The circle, its membership and the dedup row in one transaction,
        // then the held welcome is dropped (terminal).
        self.storage.record_processed_invitation(
            gift_wrap_id,
            &circle,
            &membership,
            circle.created_at,
        )?;
        self.release_invitation(gift_wrap_id);
        self.route_against_rows(rx, &group_id);
        // The join is recorded, so the batch's persist acknowledges it, with
        // its locations; a join an earlier accept left owed is not in this
        // batch, and is acknowledged here.
        drop(self.persist_batch(rx, &events));
        crate::nostr::mls::acknowledge_outputs(rx, &self.host, &[via]);
        Ok((group_id, replaced))
    }

    /// Ends a leave of `group_id` asked before the user accepted an
    /// invitation to it: the later choice wins. Ended before the join's row
    /// is written, so that no drive carries the leave on into the circle
    /// joined. `false`, with nothing ended, while MDK holds a request to
    /// leave, which no call of its own takes back for a circle that can be
    /// left: that leave goes on.
    fn end_earlier_leave(&self, rx: &Receive<'_>, group_id: &GroupId) -> Result<bool> {
        if rx
            .leave_in_progress(group_id)
            .map_err(|e| CircleError::from_session(map_mls_err(e)))?
        {
            return Ok(false);
        }
        self.storage.clear_leave_intent(group_id)?;
        self.host.gate().forget_leave(group_id);
        Ok(true)
    }

    /// Ends the consent to every join of `group_id` still owed its row but
    /// the one `kept` made: a later choice of the user's took its place.
    /// Each invitation whose consent it ended, with its inviter.
    fn end_accepts(
        &self,
        group_id: &GroupId,
        kept: Option<&MessageId>,
    ) -> Result<Vec<(EventId, Vec<u8>)>> {
        let mut ended = Vec::new();
        let owed = owed_joins(&self.host)
            .ok_or_else(|| CircleError::Storage("the joins still owed were not read".to_owned()))?;
        for join in owed {
            if join.group_id != *group_id || Some(&join.via_welcome) == kept {
                continue;
            }
            let Ok(gift_wrap_id) = EventId::from_slice(join.via_welcome.as_slice()) else {
                continue;
            };
            if let Some(inviter) = self
                .storage
                .accept_intent_inviter(gift_wrap_id.as_bytes())?
            {
                self.storage.clear_accept_intent(&gift_wrap_id)?;
                ended.push((gift_wrap_id, inviter));
            }
        }
        Ok(ended)
    }

    /// Decides the circle's route over the routing ids the rows hold: an id
    /// another circle of this device holds routes neither
    /// (`fanout::reroute`). A join's own hold installs its route before the
    /// row stands, with no claim read.
    fn route_against_rows(&self, rx: &Receive<'_>, group_id: &GroupId) {
        match self.routing_claims() {
            Ok(claims) => crate::relay::fanout::reroute(&**rx, &self.host, &claims, group_id),
            Err(RowsUnread) => log::warn!("a circle's routing id was not checked"),
        }
    }

    /// The replacement offers MDK holds for the held invitation
    /// `gift_wrap_id` — what an accept answered
    /// [`CircleError::RejoinConfirmationRequired`] for: joining it would
    /// discard this device's still-active copy of its circle, which MDK does
    /// only on the user's explicit consent ([`Self::confirm_group_rejoin`]).
    ///
    /// An offer is matched by the gift wrap it arrived in; MDK keeps the
    /// first wrapper's id for the same content (`ingest.rs` 293-313), so one
    /// arriving in another is matched by its author, the inviter the
    /// invitation showed. An offer whose author is not that inviter, or for
    /// a circle this device has asked to leave — or whose leave MDK still
    /// holds a request for, which a rejoin would carry into the new branch
    /// (`docs/MDK_UPSTREAM_TRACKER.md` T-REJOIN-LEAVE) — is declined, with
    /// the invitation, and answered [`CircleError::NeedsNewInvite`]. Haven
    /// never joins one without the user's press.
    ///
    /// # Errors
    ///
    /// [`CircleError::NotFound`] when no such invitation is held, and as
    /// above.
    pub async fn rejoin_offers_for_invitation(
        &self,
        gift_wrap_id: &EventId,
    ) -> Result<Vec<RejoinOffer>> {
        let mut rx = self.finishing_hold().await?;
        let (inviter, offers) = self.offers_for(&mut rx, gift_wrap_id, None)?;
        let mut shown = Vec::with_capacity(offers.len());
        for offer in offers {
            if offer.welcomer.as_slice() == inviter.as_slice()
                && !self.being_left(&rx, &offer.group_id)
            {
                shown.push(offer);
            } else {
                let _ = Self::decline_offer(&mut rx, &offer);
                self.resolve_invitation(gift_wrap_id);
                return Err(CircleError::NeedsNewInvite);
            }
        }
        Ok(shown)
    }

    /// The user's consent to the replacement offer of the held invitation
    /// `gift_wrap_id` whose local-branch token is `local_state_token`, as
    /// [`Self::rejoin_offers_for_invitation`] showed it: the circle is joined
    /// again on the new branch, its row follows MDK's record, and the
    /// discarded copy's records go with it.
    ///
    /// # Errors
    ///
    /// [`CircleError::RejoinConfirmationRequired`] when the local branch moved
    /// since the token was read — nothing changed, and the offer is read
    /// again; [`CircleError::NeedsNewInvite`] when MDK no longer holds the
    /// offer, or [`Self::rejoin_offers_for_invitation`] would decline it; and
    /// the store's or engine's error otherwise.
    pub async fn confirm_group_rejoin(
        &self,
        gift_wrap_id: &EventId,
        local_state_token: &[u8],
    ) -> Result<CircleWithMembers> {
        let mut rx = self.finishing_hold().await?;
        let rejoined = self
            .confirm_rejoin_in(&mut rx, gift_wrap_id, local_state_token)
            .await;
        // A left circle kept for this invitation is asked about again
        // (Security Rule 5): the invitation is answered either way.
        self.forget_left_groups(&mut rx);
        drop(rx);
        let group_id = rejoined?;
        // The new branch may route where the old copy did not.
        self.wake_routing_follow();
        self.reconcile_member_directory_best_effort(DirectoryReconcile::Rewrite)
            .await;
        self.get_circle(&group_id)?
            .ok_or_else(|| CircleError::NotFound("Circle not found after rejoin".to_string()))
    }

    /// A hold that stages nothing of this device's own: what an
    /// invitation's answer, and a repair of what the engine keeps, run in.
    async fn finishing_hold(&self) -> Result<Receive<'_>> {
        self.host
            .receive(DriveMode::FinishOnly)
            .await
            .map_err(|_| CircleError::EngineHeld)
    }

    /// [`Self::confirm_group_rejoin`] in the hold `rx`: the confirmation and
    /// the replaced circle's rows.
    async fn confirm_rejoin_in(
        &self,
        rx: &mut Receive<'_>,
        gift_wrap_id: &EventId,
        local_state_token: &[u8],
    ) -> Result<GroupId> {
        let (inviter, offers) = self.offers_for(rx, gift_wrap_id, Some(local_state_token))?;
        let Some(offer) = offers.into_iter().next() else {
            return Err(CircleError::RejoinConfirmationRequired);
        };
        if offer.welcomer.as_slice() != inviter.as_slice() || self.being_left(rx, &offer.group_id) {
            let _ = Self::decline_offer(rx, &offer);
            self.resolve_invitation(gift_wrap_id);
            return Err(CircleError::NeedsNewInvite);
        }
        let confirmed = crate::nostr::mls::confirm_rejoin(
            rx,
            &self.host,
            &self.receive,
            &offer.welcome_id,
            local_state_token,
        )
        .await;
        let group_id = match confirmed {
            Ok(group_id) => group_id,
            // The copy moved on since the token was shown: asked again.
            Err(SessionError::Engine(EngineError::InvalidTransition(transition)))
                if transition.from == "ActiveMember" && transition.to == "JoinWelcome" =>
            {
                return Err(CircleError::RejoinConfirmationRequired)
            }
            // The Welcome is gone: nothing is left to confirm.
            Err(SessionError::Engine(EngineError::InvalidWelcome)) => {
                self.resolve_invitation(gift_wrap_id);
                return Err(CircleError::NeedsNewInvite);
            }
            Err(e) => return Err(CircleError::from_session(map_mls_err(e))),
        };
        // `being_left` read no leave above but one that may still wait for
        // its hand-over.
        self.end_earlier_leave(rx, &group_id)?;
        self.end_accepts(&group_id, Some(&offer.welcome_id))?;
        let (circle, membership) =
            Self::joined_circle_rows(&**rx, &group_id, Some(hex::encode(&inviter)))?;
        self.record_contaminated(&circle.relays, ContaminationSource::CircleRouting)?;
        self.storage.record_processed_invitation(
            gift_wrap_id,
            &circle,
            &membership,
            circle.created_at,
        )?;
        self.release_invitation(gift_wrap_id);
        self.route_against_rows(rx, &group_id);
        crate::nostr::mls::acknowledge_outputs(
            rx,
            &self.host,
            std::slice::from_ref(&offer.welcome_id),
        );
        Ok(group_id)
    }

    /// Declines `offer` in MDK: it is not offered again.
    fn decline_offer(rx: &mut Receive<'_>, offer: &RejoinOffer) -> Result<()> {
        rx.local(Some(&offer.group_id), |rt| {
            rt.decline_group_rejoin(&offer.welcome_id)
        })
        .map_err(|e| CircleError::from_session(map_mls_err(e)))
    }

    /// Declines every replacement offer of the held invitation
    /// `gift_wrap_id`, and the invitation with them: redelivery opens none
    /// again, and nothing is sent.
    ///
    /// # Errors
    ///
    /// [`CircleError::NotFound`] when no such invitation is held; the
    /// engine's error when an offer could not be declined, the invitation
    /// then still held.
    pub async fn decline_group_rejoin(&self, gift_wrap_id: &EventId) -> Result<()> {
        let mut rx = self.finishing_hold().await?;
        let (_, offers) = self.offers_for(&mut rx, gift_wrap_id, None)?;
        for offer in offers {
            Self::decline_offer(&mut rx, &offer)?;
        }
        self.resolve_invitation(gift_wrap_id);
        // A left circle kept for this invitation is forgotten now that it is
        // answered (Security Rule 5).
        self.forget_left_groups(&mut rx);
        Ok(())
    }

    /// The rejoin offers MDK holds for the invitation `gift_wrap_id`, read in
    /// the hold `rx`, and the inviter its preview showed.
    ///
    /// An offer is the invitation's when its Welcome is the held gift wrap;
    /// while none is, one from the previewed inviter. With `token`, only the
    /// offers of the branch the user was shown.
    fn offers_for(
        &self,
        rx: &mut Receive<'_>,
        gift_wrap_id: &EventId,
        token: Option<&[u8]>,
    ) -> Result<(Vec<u8>, Vec<RejoinOffer>)> {
        let held = self
            .pending_welcomes
            .get(gift_wrap_id)
            .ok_or_else(|| CircleError::NotFound("No held welcome for invitation".to_string()))?;
        let inviter = hex::decode(&held.preview().inviter_pubkey).unwrap_or_default();
        let wrap = MessageId::new(gift_wrap_id.to_bytes().to_vec());
        let offers = Self::rejoin_offers(rx)?;
        let by_wrap: Vec<RejoinOffer> = offers
            .iter()
            .filter(|offer| offer.welcome_id == wrap)
            .cloned()
            .collect();
        let mut matched = if by_wrap.is_empty() {
            offers
                .into_iter()
                .filter(|offer| offer.welcomer.as_slice() == inviter.as_slice())
                .collect()
        } else {
            by_wrap
        };
        if let Some(token) = token {
            matched.retain(|offer| offer.local_state_token.as_slice() == token);
        }
        Ok((inviter, matched))
    }

    /// Every Welcome MDK holds that would replace a circle this device still
    /// holds. A circle whose offers cannot be read offers none.
    fn rejoin_offers(rx: &mut Receive<'_>) -> Result<Vec<RejoinOffer>> {
        let live = rx
            .live_group_ids()
            .map_err(|e| CircleError::from_session(map_mls_err(e)))?;
        let mut offers = Vec::new();
        for group_id in live {
            let pending = rx
                .local(None, |rt| rt.pending_group_rejoins_for(&group_id))
                .unwrap_or_default();
            offers.extend(pending.into_iter().filter_map(|welcome| {
                let rejoin = welcome.rejoin?;
                Some(RejoinOffer {
                    welcome_id: welcome.message_id,
                    group_id: welcome.group_id,
                    welcomer: rejoin.welcomer,
                    local_state_token: rejoin.local_state_token,
                })
            }));
        }
        Ok(offers)
    }

    /// Whether a leave of the circle this device asked for is past taking
    /// back: the row's leave mark or MDK's own request. One that still waits
    /// for its hand-over is not, and a later accept ends it
    /// ([`Self::end_earlier_leave`]). A store that cannot say reads as
    /// leaving.
    fn being_left(&self, rx: &Receive<'_>, group_id: &GroupId) -> bool {
        let waits = matches!(self.storage.leave_successor(group_id), Ok(Some(_)));
        (!waits && !matches!(self.storage.has_leave_intent(group_id), Ok(false)))
            || !matches!(rx.leave_in_progress(group_id), Ok(false))
    }

    /// The accept's consent and join with none of its rows: what a process
    /// killed between the two leaves the next open.
    ///
    /// # Errors
    ///
    /// As [`Self::accept_invitation`].
    #[cfg(any(test, feature = "test-utils"))]
    pub async fn accept_and_die_for_test(&self, gift_wrap_id: &EventId) -> Result<()> {
        let held = self
            .pending_welcomes
            .get(gift_wrap_id)
            .ok_or_else(|| CircleError::NotFound("No held welcome for invitation".to_string()))?;
        let inviter = hex::decode(&held.preview().inviter_pubkey).unwrap_or_default();
        self.storage.record_accept_intent(gift_wrap_id, &inviter)?;
        let wrap = VerifiedEvent::from_local(held.gift_wrap().clone());
        let mut rx = self.finishing_hold().await?;
        crate::nostr::mls::accept_welcome(&mut rx, &self.host, &self.receive, &wrap)
            .await
            .map_err(CircleError::from_session)?;
        Ok(())
    }

    /// Forgets a group a Welcome the user did not consent to joined: the
    /// previewed inviter is not who wrote it, or the user has declined it
    /// since. Its invitation is resolved,
    /// and a row a replaced copy left goes with what it kept.
    fn undo_unconsented_join(
        &self,
        rx: &mut Receive<'_>,
        group_id: &GroupId,
        gift_wrap_id: &EventId,
    ) -> Result<()> {
        rx.forget_group_local(&self.receive, group_id)
            .map_err(CircleError::from_session)?;
        let claims = self.routing_claims().unwrap_or_default();
        crate::relay::fanout::reroute(&**rx, &self.host, &claims, group_id);
        self.resolve_invitation(gift_wrap_id);
        if self.storage.get_circle(group_id)?.is_some() {
            self.end_leave(group_id)
                .map_err(|RowsUnread| CircleError::Storage("the circle was not deleted".into()))?;
        }
        Ok(())
    }

    /// The rows of a circle this device has joined, from what the hold
    /// reads of it: its routing component and its record.
    fn joined_circle_rows(
        reads: &dyn RuntimeReads,
        group_id: &GroupId,
        inviter_pubkey: Option<String>,
    ) -> Result<(Circle, CircleMembership)> {
        let (nostr_group_id, relays) = routing_read(reads, group_id)?;
        let group = reads
            .group_record(group_id)
            .map_err(|e| CircleError::from_session(map_mls_err(e)))?;

        let now = crate::util::unix_now_secs();
        let resolved_name = if group.name.is_empty() {
            "New Circle".to_string()
        } else {
            group.name
        };
        let circle = Circle {
            mls_group_id: group_id.clone(),
            nostr_group_id,
            display_name: resolved_name,
            circle_type: CircleType::LocationSharing,
            // Never topped up from the account's own relays: an empty list
            // is a circle with no relay, not a circle on the identity plane.
            relays: usable_relays(relays),
            created_at: now,
            updated_at: now,
        };
        let membership = CircleMembership {
            mls_group_id: group_id.clone(),
            status: MembershipStatus::Accepted,
            inviter_pubkey,
            invited_at: now,
            responded_at: Some(now),
        };
        Ok((circle, membership))
    }

    /// Declines an invitation: drops the held 1059 locally, with the
    /// replacement offer MDK holds for this gift wrap, if any — the offer
    /// keeps the replacement branch's decrypted state, and nothing could
    /// confirm it once the invitation is gone (Rule 5). Only the offer keyed
    /// by this wrap: one matched by its inviter may be another invitation's.
    ///
    /// The welcome is never ingested, so there is no join commit, no
    /// self-remove, nothing on the wire (Rule 10). One an accept did ingest,
    /// whose circle was never recorded, has its join undone, unless a newer
    /// invitation accepted since joined the circle anew. The gift wrap is
    /// marked resolved so a re-poll does not re-surface it.
    ///
    /// # Errors
    ///
    /// The engine's error when the offer could not be declined, the
    /// invitation then still held; and an error when a join of it could not
    /// be read or undone.
    pub async fn decline_invitation(&self, gift_wrap_id: &EventId) -> Result<()> {
        let wrap = MessageId::new(gift_wrap_id.to_bytes().to_vec());
        let mut rx = self.finishing_hold().await?;
        for offer in Self::rejoin_offers(&mut rx)? {
            if offer.welcome_id == wrap {
                Self::decline_offer(&mut rx, &offer)?;
            }
        }
        // A standing intent is an accept whose circle was never recorded.
        if self
            .storage
            .accept_intent_inviter(gift_wrap_id.as_bytes())?
            .is_some()
        {
            let owed = owed_joins(&self.host).ok_or_else(|| {
                CircleError::Storage("the joins still owed were not read".to_owned())
            })?;
            if let Some(at) = owed.iter().position(|join| join.via_welcome == wrap) {
                let (join, later) = (&owed[at], &owed[at + 1..]);
                // A newer invitation to the circle accepted since joined it
                // anew: the circle is that accept's, not this one's to undo.
                if !later
                    .iter()
                    .any(|other| other.group_id == join.group_id && self.consented(other))
                {
                    self.undo_unconsented_join(&mut rx, &join.group_id, gift_wrap_id)?;
                }
                crate::nostr::mls::acknowledge_outputs(&mut rx, &self.host, &[wrap]);
            }
        }
        self.resolve_invitation(gift_wrap_id);
        // A left circle kept for this invitation is forgotten now that it is
        // answered (Security Rule 5).
        self.forget_left_groups(&mut rx);
        Ok(())
    }

    /// Drops the held invitation `gift_wrap_id` and marks it resolved, for a
    /// path that has already answered its replacement offers.
    fn resolve_invitation(&self, gift_wrap_id: &EventId) {
        self.release_invitation(gift_wrap_id);
        let _ = self.storage.clear_accept_intent(gift_wrap_id);
        let now = crate::util::unix_now_secs();
        // Reuse the failure-sentinel row as a "resolved, do not re-surface" mark.
        let _ = self.storage.record_gift_wrap_failure(gift_wrap_id, now);
    }

    /// Whether an invitation is being held for the user's answer — in memory
    /// now, or durably from before a restart that has not polled it back yet.
    ///
    /// # Errors
    ///
    /// Returns a database error on failure.
    pub fn held_invitations_outstanding(&self) -> Result<bool> {
        Ok(!self.pending_welcomes.is_empty() || self.storage.held_invitation_outstanding()?)
    }

    /// A replacement `KeyPackage` was acknowledged and promoted.
    ///
    /// The durable held-invitation marker goes when nothing is held in
    /// memory: the wait for invitations held before a restart ends with the
    /// replacement. One polled back later may still open, since MDK keeps a
    /// superseded package no Welcome consumed for its 24 hour grace; nothing
    /// waits for it. The marker stays when `replacement_consumed`: the
    /// package just promoted was itself consumed while its publish was in
    /// flight, and an invitation from before a restart may be the other one
    /// made for it.
    pub fn note_key_package_replaced(&self, replacement_consumed: bool) {
        if !replacement_consumed {
            self.pending_welcomes.unmark_if_empty(|| {
                // The replacement is made: nothing held before the restart
                // is waited for any more.
                self.held_polled_back
                    .store(true, std::sync::atomic::Ordering::Release);
                let _ = self.storage.set_held_invitation_outstanding(false);
            });
        }
    }

    /// Drops the held invitation `gift_wrap_id`, and the durable marker with
    /// the last one.
    fn release_invitation(&self, gift_wrap_id: &EventId) {
        self.pending_welcomes
            .remove_recording(gift_wrap_id, |held| {
                // A failed write only keeps a left circle's state for an
                // invitation no longer held; the next answer or acknowledged
                // replacement clears it.
                let _ = self
                    .storage
                    .set_held_invitation_count(self.held_to_record(held));
            });
    }

    // ==================== Location Sharing ====================

    /// Forgets that the circle routed by `ngid` is caught up
    /// ([`SessionHost::forget_caught_up`]).
    pub(crate) fn forget_caught_up(&self, ngid: &[u8; 32]) {
        // A store that cannot say which circle is meant forgets them all.
        match self.circle_routed_by(ngid) {
            Ok(Some(circle)) => self.host.forget_caught_up(Some(&circle.mls_group_id)),
            Ok(None) => {}
            Err(_) => self.host.forget_caught_up(None),
        }
    }

    /// Records the circle routed by `ngid` as caught up in this session
    /// ([`SessionHost::mark_caught_up`]) — unless another routing id of
    /// the circle's is still owed its end of stored events
    /// (`awaits_eose`, by hex): a commit sealed under a prior id by a member
    /// that had not yet taken the rotation in is a branch at the circle's
    /// epoch like any other.
    pub(crate) fn note_caught_up(&self, ngid: &[u8; 32], awaits_eose: impl Fn(&str) -> bool) {
        let Ok(Some(circle)) = self.circle_routed_by(ngid) else {
            return;
        };
        if !self
            .routing_ids_of(&circle.mls_group_id)
            .iter()
            .any(|id| id != ngid && awaits_eose(&hex::encode(id)))
        {
            self.host.mark_caught_up(&circle.mls_group_id);
        }
    }

    /// Records that `relay` owes the routing id `group_id_hex` its history
    /// from `since_secs` (Security Rule 12). Whether it was recorded: a relay
    /// whose debt could not be written must stay in its REQ's coverage.
    pub(crate) fn owe_relay_floor(&self, group_id_hex: &str, relay: &str, since_secs: i64) -> bool {
        let Some(id) = routing_id_of_hex(group_id_hex) else {
            return false;
        };
        self.storage
            .owe_relay_floor(&id, relay, since_secs)
            .inspect_err(|_| log::warn!("a relay's owed floor was not recorded"))
            .is_ok()
    }

    /// The floor `relay` owes the routing id `group_id_hex`, if any. A store
    /// that cannot say answers none, said in the log.
    pub(crate) fn relay_floor(&self, group_id_hex: &str, relay: &str) -> Option<i64> {
        let id = routing_id_of_hex(group_id_hex)?;
        self.storage
            .relay_floor(&id, relay)
            .inspect_err(|_| log::warn!("a relay's owed floor was not read"))
            .ok()
            .flatten()
    }

    /// [`Self::relay_floor`], for a test.
    #[cfg(any(test, feature = "test-utils"))]
    #[must_use]
    pub fn relay_floor_for_test(&self, group_id_hex: &str, relay: &str) -> Option<i64> {
        self.relay_floor(group_id_hex, relay)
    }

    /// Ends the floor `relay` owes `group_id_hex` once a REQ it answered to
    /// its end asked from `covered_since` or earlier.
    pub(crate) fn clear_relay_floor(&self, group_id_hex: &str, relay: &str, covered_since: i64) {
        if let Some(id) = routing_id_of_hex(group_id_hex) {
            if self
                .storage
                .clear_relay_floor(&id, relay, covered_since)
                .is_err()
            {
                log::warn!("a relay's owed floor was not cleared");
            }
        }
    }

    /// Records that `relay` owes the inbox stream its history from
    /// `since_secs` (Security Rule 12), keeping an earlier floor. Whether it
    /// was recorded.
    pub(crate) fn owe_inbox_floor(&self, relay: &str, since_secs: i64) -> bool {
        self.storage
            .owe_relay_floor(INBOX_FLOOR_KEY, relay, since_secs)
            .inspect_err(|_| log::warn!("a relay's owed inbox floor was not recorded"))
            .is_ok()
    }

    /// The floor `relay` owes the inbox stream, if any. A store that cannot
    /// say answers none, said in the log.
    pub(crate) fn inbox_floor(&self, relay: &str) -> Option<i64> {
        self.storage
            .relay_floor(INBOX_FLOOR_KEY, relay)
            .inspect_err(|_| log::warn!("a relay's owed inbox floor was not read"))
            .ok()
            .flatten()
    }

    /// [`Self::inbox_floor`], for a test.
    #[cfg(any(test, feature = "test-utils"))]
    #[must_use]
    pub fn inbox_floor_for_test(&self, relay: &str) -> Option<i64> {
        self.inbox_floor(relay)
    }

    /// Ends the floor `relay` owes the inbox stream once a REQ it answered to
    /// its end asked from `covered_since` or earlier.
    pub(crate) fn clear_inbox_floor(&self, relay: &str, covered_since: i64) {
        if self
            .storage
            .clear_relay_floor(INBOX_FLOOR_KEY, relay, covered_since)
            .is_err()
        {
            log::warn!("a relay's owed inbox floor was not cleared");
        }
    }

    /// Gives a terminal disposition to stored convergence inputs the relay can
    /// no longer redeliver, across every circle, and reports what is still
    /// gating outbound sends.
    ///
    /// The entrypoint a "repair sharing" affordance calls. `now_secs` is the
    /// wall clock in Unix seconds. Made in a hold: nothing of the runtime's
    /// is in flight against the store while this writes.
    ///
    /// # Errors
    ///
    /// [`CircleError::EngineHeld`] when no hold was to be had, and an error
    /// if the MLS message store cannot be read or written.
    pub async fn sweep_unresolvable_inputs(&self, now_secs: u64) -> Result<ConvergenceSweep> {
        let rx = self.finishing_hold().await?;
        let store = self.host.store();
        let swept = store.list_groups().and_then(|groups| {
            let mut total = ConvergenceSweep::default();
            for group in &groups {
                total.absorb(retire_unresolvable_inputs(store, group, now_secs)?);
            }
            Ok(total)
        });
        drop(rx);
        swept.map_err(|e| CircleError::from_session(map_mls_err(e)))
    }

    /// The group relays a `kind:445` routes to, resolved from its `#h`
    /// (`nostr_group_id`) tag against the local circle rows.
    ///
    /// Used by the fanout driver to send a proposal no record could be
    /// written for to its circle's relays. Returns `None` (fail closed — the
    /// proposal is then sent nowhere) when the `#h` tag is absent/malformed
    /// or no local circle matches.
    #[must_use]
    pub fn relays_for_commit_event(&self, event: &Event) -> Option<Vec<String>> {
        let ngid = nostr_group_id_from_commit_event(event)?;
        self.circle_routed_by(&ngid)
            .ok()
            .flatten()
            .map(|c| c.relays)
    }

    // ==================== Last-Known Location Cache ====================

    /// The circle's public `nostr_group_id` for an MLS group id, or `None` when
    /// this device holds no circle row for it.
    pub(crate) fn nostr_group_id_for(&self, group_id: &GroupId) -> Option<[u8; 32]> {
        self.storage
            .get_circle(group_id)
            .ok()
            .flatten()
            .map(|circle| circle.nostr_group_id)
    }

    /// Makes sure a `GroupJoined` the user consented to has its circle, in
    /// the hold `rx`. Whether the join is settled; `false` leaves it owed.
    ///
    /// A join MDK handed back at an open because the accept that made it died
    /// before its rows committed would otherwise leave the user a member the
    /// app never shows — and the next accept of the same invitation a repeat
    /// MDK refuses. Consent is the accept intent recorded for its gift wrap
    /// (`via_welcome`, the Welcome's transport id): the engine joins any
    /// Welcome it is handed, so a join with no intent — a Welcome nobody
    /// accepted, or a circle since left whose join was handed back again — is
    /// acknowledged and kept hidden, never turned into a circle that would be
    /// sent the user's location.
    fn record_unrecorded_join(
        &self,
        rx: &mut Receive<'_>,
        group_id: &GroupId,
        via_welcome: &MessageId,
        welcomer: Option<&MemberId>,
    ) -> bool {
        // Read first: a standing intent means the join's circle was never
        // recorded, whatever row a replaced copy left — recording one clears
        // the intent in the same transaction.
        let inviter = match self.storage.accept_intent_inviter(via_welcome.as_slice()) {
            Ok(Some(inviter)) => inviter,
            Ok(None) => return !self.consent_is_out(via_welcome),
            Err(_) => return false,
        };
        if self.storage.get_circle(group_id).is_err() {
            return false;
        }
        // A group since left or lost is no circle to show: the join is spent.
        let live = rx.group_record(group_id).is_ok_and(|record| {
            !record.removed && !record.unrecoverable && record.disbanded.is_none()
        });
        if !live {
            return true;
        }
        // Consent was given to the inviter the invitation showed: a Welcome
        // someone else wrote is undone, as at the accept. One MDK names no
        // author for is not known yet, and stays owed.
        let Some(welcomer) = welcomer else {
            return false;
        };
        if welcomer.as_slice() != inviter.as_slice() {
            let Ok(gift_wrap_id) = EventId::from_slice(via_welcome.as_slice()) else {
                return false;
            };
            return self
                .undo_unconsented_join(rx, group_id, &gift_wrap_id)
                .is_ok();
        }
        match self.end_earlier_leave(rx, group_id) {
            Ok(true) => {}
            // The leave goes on, and the join is spent.
            Ok(false) => return self.end_accepts(group_id, None).is_ok(),
            Err(_) => return false,
        }
        let Ok((circle, membership)) = Self::joined_circle_rows(&**rx, group_id, None) else {
            return false;
        };
        // The relays first: without their record there is no circle to send to.
        if self
            .record_contaminated(&circle.relays, ContaminationSource::CircleRouting)
            .is_err()
            || self
                .storage
                .record_joined_circle(&circle, &membership, via_welcome.as_slice())
                .is_err()
        {
            return false;
        }
        self.route_against_rows(rx, group_id);
        true
    }

    fn set_consents_out(&self, wraps: Vec<EventId>) {
        *self
            .consents_out
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = wraps;
    }

    /// Whether the leave in progress ended the consent to the join
    /// `via_welcome`: the join stays owed, and is settled after the leave by
    /// whether that consent was put back.
    fn consent_is_out(&self, via_welcome: &MessageId) -> bool {
        self.consents_out
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .any(|wrap| wrap.as_bytes() == via_welcome.as_slice())
    }

    /// Takes in what the runtime handed back at this session's open — every
    /// output an earlier process never acknowledged — through the shared
    /// persist site, then forgets every group no circle row names and
    /// settles what a circle ended before the open still keeps. Asked for
    /// once per session, by the first receive plane, before it reads the
    /// circle list and before any maintenance pass, which sends whatever a
    /// live group owes.
    ///
    /// Made in a hold that stages nothing. When no hold is to be had, or the
    /// store cannot say, it stays owed, and is made before the next batch
    /// stored and at the next routing reconcile.
    pub async fn recover_owed_outputs(&self) {
        // Owed before it is claimed: no screen reads it as neither.
        self.recovery_owed.store(true, Ordering::Release);
        self.receive.take_open_recovery();
        self.recover_if_owed().await;
    }

    /// The recovery the session's open is owed, made if it still is: before
    /// the hold of a plane's maintenance pass and of a change the user asks
    /// for, whichever comes first in the session. Never with a hold or the
    /// member directory's lock held, both of which it takes.
    pub(crate) async fn recover_open_outputs(&self) {
        if self.receive.open_recovery_unclaimed() {
            self.recover_owed_outputs().await;
        } else {
            self.recover_if_owed().await;
        }
        self.hand_over_kept_input().await;
    }

    /// Hands the engine every event an earlier version kept for it, circle
    /// by circle, and ends each one the engine answered for: before a
    /// plane's own hold, so what a relay serves meets them already read. On
    /// a device that keeps none, only a session's first call reads the table.
    ///
    /// Upgrade-only (`T-UPGRADE-ONLY`). Made in a hold that stages nothing.
    /// An event stays, and no location is sealed for its circle, while no
    /// hold is to be had, the circle cannot be read or the engine erred with
    /// no record of it. One the engine has no room for stays too, but holds
    /// no send: anyone who knows the routing tag can fill that room. Each
    /// that stays is asked again here and at the next open.
    async fn hand_over_kept_input(&self) {
        if !self.kept_input_owed.load(Ordering::Acquire) {
            return;
        }
        let kept = match self.storage.kept_input() {
            Ok(kept) => kept,
            Err(e) => {
                log::warn!("the kept input was not read: {}", e.code());
                return;
            }
        };
        if kept.is_empty() {
            self.kept_input_owed.store(false, Ordering::Release);
            return;
        }
        let Ok((mut rx, owed)) =
            crate::relay::retick::plane_hold(&self.host, &self.receive, DriveMode::FinishOnly)
                .await
        else {
            return;
        };
        let mut events = owed.events;
        let mut circles: Vec<(GroupId, Vec<KeptInput>)> = Vec::new();
        for row in kept {
            match circles.iter_mut().find(|(group, _)| *group == row.group) {
                Some((_, rows)) => rows.push(row),
                None => circles.push((row.group.clone(), vec![row])),
            }
        }
        for (group, rows) in circles {
            events.extend(self.hand_over_kept_for(&mut rx, &group, rows).await);
        }
        drop(self.persist(&mut rx, &events));
        drop(rx);
        if let Some(mode) = DirectoryReconcile::for_group_events(&events) {
            self.reconcile_member_directory_best_effort(mode).await;
        }
    }

    /// [`Self::hand_over_kept_input`] for `group`'s `rows`: what the engine
    /// handed back. A row that no longer holds the event it names becomes a
    /// refetch owed by that name.
    async fn hand_over_kept_for(
        &self,
        rx: &mut Receive<'_>,
        group: &GroupId,
        rows: Vec<KeptInput>,
    ) -> Vec<GroupEvent> {
        match rx.group_record(group) {
            Ok(_) => {}
            // The device holds no such circle: nothing could read these.
            Err(
                AccountError::Session(SessionError::Engine(EngineError::Storage(
                    StorageError::NotFound,
                )))
                | AccountError::Engine(EngineError::Storage(StorageError::NotFound)),
            ) => {
                for row in rows {
                    self.storage.end_kept_input(&row.event_id);
                }
                return Vec::new();
            }
            // Quarantined, or unread: the engine could not judge them now.
            Err(_) => return Vec::new(),
        }
        let mut signed = Vec::new();
        for row in rows {
            let whole = Event::from_json(&row.event)
                .ok()
                .filter(|event| event.id.as_bytes() == row.event_id.as_slice())
                .filter(|event| event.verify().is_ok());
            if let Some(event) = whole {
                signed.push(event);
            } else if EventId::from_slice(&row.event_id)
                .is_ok_and(|id| self.receive.owe_refetch(group, id))
            {
                self.storage.end_kept_input(&row.event_id);
            }
        }
        let mut events = Vec::new();
        for (_, event) in crate::nostr::mls::order_for_ingest(rx, &self.receive, group, signed) {
            let id = event.id;
            let (answer, handed_back) =
                crate::nostr::mls::ingest_kept(rx, &self.host, &self.receive, group, event).await;
            events.extend(handed_back);
            match answer {
                KeptAnswer::Ends => self.storage.end_kept_input(id.as_bytes()),
                KeptAnswer::NoRoom => self.storage.mark_kept_input(id.as_bytes(), true),
                KeptAnswer::Erred => self.storage.mark_kept_input(id.as_bytes(), false),
            }
        }
        events
    }

    /// Whether a plane's maintenance pass may run in the hold `rx`:
    /// [`Publishing::may_run_maintenance`].
    pub(crate) fn may_run_maintenance(&self, rx: &mut Receive<'_>) -> bool {
        self.publishing().may_run_maintenance(rx)
    }

    /// [`Self::recover_owed_outputs`], when it is still owed.
    async fn recover_if_owed(&self) {
        if !self.recovery_owed.load(Ordering::Acquire) {
            return;
        }
        let Ok((mut rx, owed)) =
            crate::relay::retick::plane_hold(&self.host, &self.receive, DriveMode::FinishOnly)
                .await
        else {
            return;
        };
        let directory = self.recover_in(&mut rx, owed).await;
        drop(rx);
        if let Some(mode) = directory {
            self.reconcile_member_directory_best_effort(mode).await;
        }
    }

    /// The recovery in the hold `rx`, which owed `owed` before it. What the
    /// batch asks of the member directory.
    async fn recover_in(
        &self,
        rx: &mut Receive<'_>,
        owed: AccountDeviceEffects,
    ) -> Option<DirectoryReconcile> {
        let mut events = owed.events;
        let drained = rx.drain_events().await.ok();
        if let Some(drained) = &drained {
            self.receive.fold(rx, &self.host, drained);
            crate::nostr::mls::fold_effects(rx, &self.host, drained);
            if let Ok(claims) = self.routing_claims() {
                crate::relay::fanout::reroute_named(&**rx, &self.host, &claims, drained);
            }
            events.extend(drained.events.iter().cloned());
        }
        // A join recovered here has its row before the sweep reads the rows.
        drop(self.persist_batch(rx, &events));
        self.mark_orphaned_groups(rx);
        self.forget_left_groups(rx);
        let rows = self.storage.get_all_circles();
        for circle in rows.iter().flatten() {
            let group = &circle.mls_group_id;
            let Ok(record) = rx.group_record(group) else {
                continue;
            };
            if record.disbanded.is_some() {
                self.reconcile_disbanded(group);
            }
            // One that ended before this open, whatever was folded then.
            if record.disbanded.is_some() || record.reinitialized.is_some() {
                self.purge(group, Ending::ForEveryone);
            }
            // A removal folded by a process that ended before its rows were,
            // or one undone in it.
            if !record.removed {
                self.end_removal(group);
            } else if matches!(self.storage.has_leave_intent(group), Ok(false)) {
                self.purge(group, Ending::Removed);
            }
        }
        if drained.is_some() && rows.is_ok() && self.orphans_marked.load(Ordering::Acquire) {
            self.recovery_owed.store(false, Ordering::Release);
        }
        DirectoryReconcile::for_group_events(&events)
    }

    /// Deletes what the other members of a circle that ended for this device
    /// shared with it, and for a removal (D-REMOVED-PURGE) owes their
    /// directory rows a delete, in one transaction. A write that fails is
    /// owed: nothing of the circle is shown meanwhile
    /// ([`Self::fixes_withheld`]), and it is made again before the next
    /// batch is stored and at the next open. Haven's own: MDK keeps no
    /// position (T-ENDED-CIRCLE-PURGE).
    fn purge(&self, group: &GroupId, ending: Ending) {
        let purged = match ending {
            Ending::Removed => self.storage.fold_removal(group),
            Ending::ForEveryone => self.storage.delete_peer_locations(group),
        };
        let mut owed = self
            .purge_owed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match purged {
            Ok(()) => {
                owed.remove(group);
            }
            Err(e) => {
                log::warn!("what an ended circle kept was not deleted: {}", e.code());
                owed.insert(group.clone(), ending);
            }
        }
    }

    /// Ends the mark of a removal the circle's copy was restored from: a
    /// later removal owes the directory a delete of its own.
    fn end_removal(&self, group: &GroupId) {
        if let Err(e) = self.storage.clear_directory_sever(group) {
            log::warn!("a removal that was undone stays marked: {}", e.code());
        }
    }

    fn retry_owed_purges(&self) {
        let owed = self
            .purge_owed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        for (group, ending) in &owed {
            self.purge(group, *ending);
        }
    }

    /// Whether nothing kept under `nostr_group_id` may be shown: a circle
    /// whose row holds the id is one another member removed this device
    /// from, or one that ended for everyone, whose kept positions are
    /// deleted, or owed their delete. A routing collision holds the circle's
    /// traffic, not this answer.
    fn fixes_withheld(&self, nostr_group_id: &[u8; 32]) -> Result<bool> {
        let mut holders = self.storage.circles_named_by(nostr_group_id)?;
        if holders.is_empty() {
            holders.extend(
                self.storage
                    .circle_with_prior_routing_id(nostr_group_id)?
                    .map(|circle| circle.mls_group_id),
            );
        }
        for group in &holders {
            let (removed, over) = self.host.read_groups(|groups| {
                (
                    groups.removed(group),
                    groups.disbanded(group) || groups.reinitialized(group),
                )
            });
            if over || (removed && !self.storage.has_leave_intent(group)?) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// [`Self::persist_for_routing`] for a plane that routes raw engine
    /// events and folds no results of its own (the catch-up sweep).
    pub(crate) async fn persist_replayed_locations(&self, events: &[GroupEvent]) {
        drop(self.persist_for_routing(events).await);
    }

    /// Stores a batch a receive plane drained, once the plane has released
    /// the hold it drained it in, and returns each event's own result for a
    /// plane that routes per event (the live plane), minus the fixes that
    /// were declined ([`Self::persist_batch`]).
    ///
    /// Made in a hold of its own that stages nothing: the batch is judged
    /// against the circles as that hold reads them, and its outputs are
    /// acknowledged in it. With no hold to be had nothing is stored or
    /// acknowledged and no fix is handed on: the runtime hands each back at
    /// the next open.
    pub(crate) async fn persist_for_routing(
        &self,
        events: &[GroupEvent],
    ) -> Vec<LocationMessageResult> {
        self.recover_if_owed().await;
        if events.is_empty() {
            return Vec::new();
        }
        let Ok(mut rx) = self.host.receive(DriveMode::FinishOnly).await else {
            return events
                .iter()
                .filter(|event| !matches!(event, GroupEvent::MessageReceived { .. }))
                .filter_map(crate::nostr::mls::location_result_from_event)
                .collect();
        };
        self.persist_batch(&mut rx, events)
    }

    /// Persists a last-known-location row (authoritative retention-window and
    /// display-name sanitization enforcement point).
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn upsert_last_known_location(&self, location: &super::LastKnownLocation) -> Result<()> {
        let retention_i64 =
            i64::try_from(crate::location::LOCATION_RETENTION_SECS).unwrap_or(i64::MAX);
        let derived_purge_after = location.timestamp.saturating_add(retention_i64);

        // Under the id the circle's row names now, whatever id the caller
        // read it under; an id no circle holds writes nothing.
        let Some(circle) = self.circle_routed_by(&location.nostr_group_id)? else {
            return Ok(());
        };
        let mut clamped = location.clone();
        clamped.nostr_group_id = circle.nostr_group_id;
        clamped.purge_after = derived_purge_after;
        clamped.display_name = crate::directory::sanitize_display_name(clamped.display_name);

        self.storage.upsert_last_known_location(&clamped)
    }

    /// Returns all non-purged last-known locations for a circle (display names
    /// re-sanitized on read).
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn snapshot_last_known_for_circle(
        &self,
        nostr_group_id: &[u8; 32],
        now_unix_secs: i64,
    ) -> Result<Vec<super::LastKnownLocation>> {
        if self.fixes_withheld(nostr_group_id)? {
            return Ok(Vec::new());
        }
        let mut rows = self
            .storage
            .snapshot_last_known_for_circle(nostr_group_id, now_unix_secs)?;
        for row in &mut rows {
            row.display_name = crate::directory::sanitize_display_name(row.display_name.take());
        }
        Ok(rows)
    }

    // ==================== Delivery Health ====================

    /// Records a relay-acknowledged location publish for a circle (presence only).
    ///
    /// The three delivery-health entries take whatever routing id the caller
    /// read the circle under and act on the circle it routes to, under the id
    /// its row names now: a stamp made with an id a rotation has since moved
    /// lands on the circle, never on an orphan row, and an id no circle holds
    /// writes nothing.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn note_publish_acked(&self, nostr_group_id: &[u8; 32], at_ms: i64) -> Result<()> {
        match self.circle_routed_by(nostr_group_id)? {
            Some(circle) => self
                .storage
                .note_publish_acked(&circle.nostr_group_id, at_ms),
            None => Ok(()),
        }
    }

    /// Records a decrypted, persisted peer location for a circle (presence
    /// only).
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn note_peer_event(&self, nostr_group_id: &[u8; 32], at_ms: i64) -> Result<()> {
        match self.circle_routed_by(nostr_group_id)? {
            Some(circle) => self.storage.note_peer_event(&circle.nostr_group_id, at_ms),
            None => Ok(()),
        }
    }

    /// Reads a circle's delivery-health timestamps. A circle held for a
    /// routing collision reads as unknown, with no instant: the row under the
    /// shared id is either circle's to have written.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn circle_health(&self, nostr_group_id: &[u8; 32]) -> Result<super::CircleHealth> {
        match self.circle_routed_by(nostr_group_id)? {
            Some(circle) => self.storage.circle_health(&circle.nostr_group_id),
            None => Ok(super::CircleHealth::default()),
        }
    }

    /// How long each stage of this manager's session open took, to a fixed
    /// bucket ([`SessionHost::open_timings`]).
    #[must_use]
    pub fn session_open_timings(&self) -> crate::nostr::mls::SessionOpenBuckets {
        self.host.open_timings()
    }

    /// The circle the user last selected, as the store holds it
    /// ([`CircleStorage::circle_selection`]).
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn circle_selection(&self) -> Result<super::CircleSelection> {
        self.storage.circle_selection()
    }

    /// Stores the user's selection: `Some` circle, or `None` for the choice
    /// of no circle ([`CircleStorage::set_circle_selection`]).
    ///
    /// # Errors
    ///
    /// [`CircleError::NotFound`] when the id names no circle row, with
    /// nothing stored; otherwise an error if the database operation fails.
    pub fn set_circle_selection(&self, circle: Option<&GroupId>) -> Result<()> {
        self.storage.set_circle_selection(circle)
    }

    /// Reads a circle's epoch-rotation stamps.
    ///
    /// Test-only. A harness that steps a policy clock must compute what a
    /// rotation gate will decide from the stamps the WRITE side actually
    /// recorded — which it stamps from real time
    /// ([`Self::note_inbound_group_events`], `charge_confirmed_repairs`) —
    /// and never from the offset it applied, because the two are different
    /// clocks. The stamps are milliseconds and the gates take seconds;
    /// convert at the call site.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    #[cfg(any(test, feature = "test-utils"))]
    pub fn circle_rotation_state(
        &self,
        nostr_group_id: &[u8; 32],
    ) -> Result<super::CircleRotationState> {
        self.storage.circle_rotation_state(nostr_group_id)
    }

    /// Removes the last-known location for a single sender in a circle.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn remove_last_known_member(
        &self,
        nostr_group_id: &[u8; 32],
        sender_pubkey: &str,
    ) -> Result<()> {
        self.storage
            .remove_last_known_member(nostr_group_id, sender_pubkey)
    }

    /// Removes every last-known location row for a circle.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn remove_last_known_circle(&self, nostr_group_id: &[u8; 32]) -> Result<()> {
        self.storage.remove_last_known_circle(nostr_group_id)
    }

    /// Wipes every last-known location row.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn wipe_all_last_known_locations(&self) -> Result<()> {
        self.storage.wipe_all_last_known_locations()
    }

    /// Deletes every row whose `purge_after < now_unix_secs`.
    ///
    /// # Errors
    ///
    /// Returns an error if the database operation fails.
    pub fn prune_expired_last_known(&self, now_unix_secs: i64) -> Result<usize> {
        self.storage.prune_expired_last_known(now_unix_secs)
    }

    // ==================== Sync Cursors ====================

    /// Reads the persisted relay sync cursor (raw ms) for `stream`.
    ///
    /// # Errors
    ///
    /// Propagates storage errors.
    pub fn read_sync_cursor(&self, stream: &str) -> Result<Option<i64>> {
        self.storage.read_sync_cursor(stream)
    }

    /// Seeds `stream`'s cursor to `ms` only if it is currently unseeded.
    ///
    /// # Errors
    ///
    /// Propagates storage errors.
    pub fn seed_sync_cursor_if_unset(&self, stream: &str, ms: i64) -> Result<()> {
        self.storage.seed_sync_cursor_if_unset(stream, ms)
    }

    /// Advances `stream`'s cursor to `ms` (monotonic max; never backward).
    ///
    /// # Errors
    ///
    /// Propagates storage errors.
    pub fn advance_sync_cursor(&self, stream: &str, ms: i64) -> Result<()> {
        self.storage.update_sync_cursor_max(stream, ms)
    }

    /// Lowers `stream`'s cursor to `ms` if it is currently ABOVE it (monotonic
    /// min). Returns whether a row changed.
    ///
    /// The only sanctioned backward move, and only for repairing a cursor
    /// parked in the future — see
    /// [`CircleStorage::clamp_sync_cursor_down_to`] for why the normal advance
    /// path can never undo one.
    ///
    /// # Errors
    ///
    /// Propagates storage errors.
    pub fn clamp_sync_cursor_down_to(&self, stream: &str, ms: i64) -> Result<bool> {
        self.storage.clamp_sync_cursor_down_to(stream, ms)
    }

    /// Resets `stream`'s cursor to the unseeded state.
    ///
    /// # Errors
    ///
    /// Propagates storage errors.
    pub fn reset_sync_cursor(&self, stream: &str) -> Result<()> {
        self.storage.reset_sync_cursor(stream)
    }

    /// Removes ALL sync-cursor rows — and the catch-up backfill floors derived
    /// from them — for the wipe-on-logout path.
    ///
    /// # Errors
    ///
    /// Returns an error if the storage write fails.
    pub fn reset_all_sync_cursors(&self) -> Result<()> {
        self.storage.reset_all_sync_cursors()
    }

    /// Reads `stream`'s catch-up backfill floor (unix seconds), if any.
    ///
    /// # Errors
    ///
    /// Propagates storage errors.
    pub fn read_backfill_floor(&self, stream: &str) -> Result<Option<i64>> {
        self.storage.read_backfill_floor(stream)
    }

    /// Installs or lowers `stream`'s catch-up backfill floor (monotonic min).
    ///
    /// # Errors
    ///
    /// Propagates storage errors.
    pub fn lower_backfill_floor(&self, stream: &str, secs: i64) -> Result<()> {
        self.storage.lower_backfill_floor(stream, secs)
    }

    /// Clears `stream`'s catch-up backfill floor.
    ///
    /// # Errors
    ///
    /// Propagates storage errors.
    pub fn clear_backfill_floor(&self, stream: &str) -> Result<()> {
        self.storage.clear_backfill_floor(stream)
    }

    /// Prunes the `processed_gift_wraps` dedup cache. Returns the number removed.
    ///
    /// # Errors
    ///
    /// Returns an error if the storage write fails.
    pub fn prune_processed_gift_wraps(&self, now_secs: i64) -> Result<u64> {
        self.storage.prune_processed_gift_wraps(now_secs)
    }

    /// Removes ALL `processed_gift_wraps` rows (wipe-on-logout).
    ///
    /// # Errors
    ///
    /// Returns an error if the storage write fails.
    pub fn wipe_all_processed_gift_wraps(&self) -> Result<()> {
        self.storage.wipe_all_processed_gift_wraps()
    }

    // ==================== Relay Preferences ====================

    /// See [`CircleStorage::seed_defaults_if_unseeded`].
    ///
    /// # Errors
    ///
    /// Propagates database errors.
    pub fn seed_relay_defaults_if_unseeded(&self) -> Result<bool> {
        let seeded = self.storage.seed_defaults_if_unseeded()?;
        if seeded {
            self.refresh_own_endpoints()?;
        }
        Ok(seeded)
    }

    /// See [`CircleStorage::list_user_relays`].
    ///
    /// # Errors
    ///
    /// Propagates database errors.
    pub fn list_user_relays(
        &self,
        relay_type: super::relay_prefs::RelayType,
    ) -> Result<Vec<String>> {
        self.storage.list_user_relays(relay_type)
    }

    /// See [`CircleStorage::add_user_relay`].
    ///
    /// # Errors
    ///
    /// Returns [`CircleError::InvalidRelayInput`] for malformed URLs and
    /// database errors otherwise.
    pub fn add_user_relay(
        &self,
        url: &str,
        relay_type: super::relay_prefs::RelayType,
    ) -> Result<()> {
        self.storage.add_user_relay(url, relay_type)?;
        self.relay_list_edited(relay_type, Some(url));
        Ok(())
    }

    /// See [`CircleStorage::remove_user_relay`].
    ///
    /// # Errors
    ///
    /// Returns [`CircleError::InvalidRelayInput`] when the URL is invalid
    /// ([`LastInCategory`](crate::circle::RelayInputRejection::LastInCategory) when the removal would empty the
    /// category). Database errors otherwise.
    pub fn remove_user_relay(
        &self,
        url: &str,
        relay_type: super::relay_prefs::RelayType,
    ) -> Result<bool> {
        let removed = self.storage.remove_user_relay(url, relay_type)?;
        self.relay_list_edited(relay_type, Some(url));
        Ok(removed)
    }

    /// See [`CircleStorage::restore_defaults_for`] (non-destructive).
    ///
    /// # Errors
    ///
    /// Propagates database errors.
    pub fn restore_relay_defaults_for(
        &self,
        relay_type: super::relay_prefs::RelayType,
    ) -> Result<()> {
        self.storage.restore_defaults_for(relay_type)?;
        self.relay_list_edited(relay_type, None);
        Ok(())
    }

    /// See [`CircleStorage::wipe_and_reset_defaults_for`] (destructive).
    ///
    /// # Errors
    ///
    /// Propagates database errors.
    pub fn wipe_and_reset_relay_defaults_for(
        &self,
        relay_type: super::relay_prefs::RelayType,
    ) -> Result<()> {
        self.storage.wipe_and_reset_defaults_for(relay_type)?;
        self.relay_list_edited(relay_type, None);
        Ok(())
    }

    /// The own-relay board ([`crate::relay::maintenance::OwnRelayBoard`]):
    /// written by the maintenance passes, read by the relay settings page.
    #[must_use]
    pub const fn own_relay_board(&self) -> &crate::relay::maintenance::OwnRelayBoard {
        &self.own_relay_board
    }

    /// Forgets what the board says of a list that just changed, in the same
    /// call as the write: a relay list is current only when it names exactly
    /// the configured list, so every cell of its kind was judged against the
    /// old one. A `KeyPackage` stays what it was on every relay but the one
    /// added or removed (`edited`; every relay for a restore or a wipe). An
    /// inbox edit also forgets every gift-wrap answer, so a warning a removed
    /// relay raised never stands for the list that replaced it. The
    /// session's own endpoints follow the write
    /// ([`Self::refresh_own_endpoints`]).
    fn relay_list_edited(&self, relay_type: super::relay_prefs::RelayType, edited: Option<&str>) {
        use super::relay_prefs::RelayType;
        use crate::relay::maintenance::OwnKind;
        if let Err(e) = self.refresh_own_endpoints() {
            log::warn!("the account's own relays were not read: {}", e.code());
        }
        let board = &self.own_relay_board;
        match relay_type {
            RelayType::KeyPackage => {
                board.clear(OwnKind::RelayList);
                match edited {
                    Some(relay) => board.forget(OwnKind::KeyPackage, relay),
                    None => board.clear(OwnKind::KeyPackage),
                }
            }
            RelayType::Inbox => {
                board.clear(OwnKind::InboxRelayList);
                board.clear_inbox_reads();
            }
            RelayType::Profile => {}
        }
    }

    /// See [`CircleStorage::get_publish_kp_relay_list`].
    ///
    /// # Errors
    ///
    /// Propagates database errors.
    pub fn get_publish_kp_relay_list(&self) -> Result<bool> {
        self.storage.get_publish_kp_relay_list()
    }

    /// See [`CircleStorage::set_publish_kp_relay_list`].
    ///
    /// # Errors
    ///
    /// Propagates database errors.
    pub fn set_publish_kp_relay_list(&self, value: bool) -> Result<()> {
        self.storage.set_publish_kp_relay_list(value)
    }

    /// See [`CircleStorage::get_publish_inbox_relay_list`].
    ///
    /// # Errors
    ///
    /// Propagates database errors.
    pub fn get_publish_inbox_relay_list(&self) -> Result<bool> {
        self.storage.get_publish_inbox_relay_list()
    }

    /// See [`CircleStorage::set_publish_inbox_relay_list`].
    ///
    /// # Errors
    ///
    /// Propagates database errors.
    pub fn set_publish_inbox_relay_list(&self, value: bool) -> Result<()> {
        self.storage.set_publish_inbox_relay_list(value)
    }

    /// See [`CircleStorage::record_published_event`].
    ///
    /// # Errors
    ///
    /// Propagates database errors.
    pub fn record_published_event(
        &self,
        kind: u16,
        d_tag: &str,
        event_id: &nostr::prelude::EventId,
        pubkey: &nostr::prelude::PublicKey,
        published_at: i64,
    ) -> Result<()> {
        self.storage
            .record_published_event(kind, d_tag, event_id, pubkey, published_at)
    }

    /// See [`CircleStorage::last_published_event`].
    ///
    /// # Errors
    ///
    /// Propagates database errors.
    pub fn last_published_event(
        &self,
        kind: u16,
        d_tag: &str,
        pubkey: &nostr::prelude::PublicKey,
    ) -> Result<Option<super::storage_relay_prefs::PublishedEventRecord>> {
        self.storage.last_published_event(kind, d_tag, pubkey)
    }

    // ==================== KeyPackage maintenance (storage) ====================

    // ==================== Public-profile cache (storage) ====================

    /// The lock every own-profile PUBLISH and RETRACTION must hold for its whole
    /// body.
    ///
    /// [`Self::sync_own_profile`] takes it internally. The retraction paths live
    /// in the FFI layer (they build the blank kind-0 and the NIP-09 deletion),
    /// so they take it through this accessor — BEFORE their
    /// `has_published_profile` gate read, or the gate would be evaluated against
    /// state an in-flight sync is about to change.
    ///
    /// Skipping it re-opens the resurrection race: a sync that started before a
    /// retraction would republish the deleted metadata with a NEWER
    /// `created_at`, so relays would serve the profile the user just deleted
    /// while every local check reported the delete had succeeded.
    #[must_use]
    pub const fn profile_sync_lock(&self) -> &tokio::sync::Mutex<()> {
        &self.profile_sync_lock
    }

    /// See [`CircleStorage::stage_own_profile_edits`].
    ///
    /// # Errors
    ///
    /// Propagates database errors.
    pub fn stage_own_profile_edits(
        &self,
        pubkey_hex: &str,
        edits: &crate::profile::PendingEdits,
        now: i64,
    ) -> Result<crate::profile::CachedProfile> {
        self.storage.stage_own_profile_edits(pubkey_hex, edits, now)
    }

    /// See [`CircleStorage::stage_own_profile_picture`].
    ///
    /// # Errors
    ///
    /// Propagates database errors.
    pub fn stage_own_profile_picture(
        &self,
        pubkey_hex: &str,
        picture: &crate::avatar::StagedPicture,
        now: i64,
    ) -> Result<()> {
        self.storage
            .stage_own_profile_picture(pubkey_hex, picture, now)
    }

    /// See [`CircleStorage::pending_profile_sync`].
    ///
    /// # Errors
    ///
    /// Propagates database errors.
    pub fn pending_profile_sync(
        &self,
        pubkey_hex: &str,
    ) -> Result<Option<crate::profile::PendingSnapshot>> {
        self.storage.pending_profile_sync(pubkey_hex)
    }

    /// See [`CircleStorage::commit_profile_sync`].
    ///
    /// # Errors
    ///
    /// Propagates database errors.
    pub fn commit_profile_sync(
        &self,
        commit: &super::storage_profile_sync::ProfileSyncCommit<'_>,
    ) -> Result<crate::profile::CachedProfile> {
        self.storage.commit_profile_sync(commit)
    }

    /// See [`CircleStorage::record_profile_sync_attempt`].
    ///
    /// # Errors
    ///
    /// Propagates database errors.
    pub fn record_profile_sync_attempt(&self, pubkey_hex: &str, now: i64) -> Result<()> {
        self.storage.record_profile_sync_attempt(pubkey_hex, now)
    }

    /// Whether the own profile has a save to publish or a pool relay its
    /// coverage was never settled against, and when the retry ladder next
    /// permits a pass. See [`CircleStorage::profile_owing_state`].
    ///
    /// # Errors
    ///
    /// Propagates database errors.
    pub fn profile_pending_state(
        &self,
        pubkey_hex: &str,
        now: i64,
    ) -> Result<super::storage_profile_sync::ProfilePendingState> {
        let owed = self.own_profile_owes_sync(pubkey_hex)?;
        self.storage.profile_owing_state(pubkey_hex, now, owed)
    }

    /// See [`CircleStorage::profile_picture_is_staged`].
    ///
    /// # Errors
    ///
    /// Propagates database errors.
    pub fn profile_picture_is_staged(&self, pubkey_hex: &str) -> Result<bool> {
        self.storage.profile_picture_is_staged(pubkey_hex)
    }

    /// See [`CircleStorage::stage_own_picture_removal`].
    ///
    /// # Errors
    ///
    /// Propagates database errors.
    pub fn stage_own_picture_removal(
        &self,
        pubkey_hex: &str,
        now: i64,
    ) -> Result<crate::profile::CachedProfile> {
        self.storage.stage_own_picture_removal(pubkey_hex, now)
    }

    /// See [`CircleStorage::profile_publish_debt`].
    ///
    /// # Errors
    ///
    /// Propagates database errors.
    pub fn profile_publish_debt(
        &self,
        own: &PublicKey,
        version: i64,
    ) -> Result<Option<super::storage_profile_sync::ProfileDebt>> {
        self.storage.profile_publish_debt(own, version)
    }

    /// See [`CircleStorage::discard_profile_publish_debt`]. For a test that
    /// builds the outbox a build without the owed-event ledger left behind.
    ///
    /// # Errors
    ///
    /// Propagates database errors.
    #[cfg(any(test, feature = "test-utils"))]
    pub fn discard_profile_publish_debt(&self, pubkey_hex: &str, version: i64) -> Result<()> {
        self.storage
            .discard_profile_publish_debt(pubkey_hex, version)
    }

    /// See [`CircleStorage::clear_profile_sync_state`].
    ///
    /// # Errors
    ///
    /// Propagates database errors.
    pub fn clear_profile_sync_state(&self, pubkey_hex: &str) -> Result<()> {
        self.storage.clear_profile_sync_state(pubkey_hex)
    }

    /// See [`CircleStorage::upsert_profile`], including why the row is returned
    /// as STORED rather than as assembled.
    ///
    /// # Errors
    ///
    /// Propagates database errors.
    pub fn upsert_profile(
        &self,
        cached: &crate::profile::CachedProfile,
    ) -> Result<crate::profile::CachedProfile> {
        self.storage.upsert_profile(cached)
    }

    /// See [`CircleStorage::upsert_profile_if_newer`].
    ///
    /// # Errors
    ///
    /// Propagates database errors.
    pub fn upsert_profile_if_newer(&self, cached: &crate::profile::CachedProfile) -> Result<bool> {
        self.storage.upsert_profile_if_newer(cached)
    }

    /// See [`CircleStorage::get_profile`].
    ///
    /// # Errors
    ///
    /// Propagates database errors.
    pub fn get_profile(&self, pubkey_hex: &str) -> Result<Option<crate::profile::CachedProfile>> {
        self.storage.get_profile(pubkey_hex)
    }

    /// See [`CircleStorage::get_profiles`].
    ///
    /// # Errors
    ///
    /// Propagates database errors.
    pub fn get_profiles(
        &self,
        pubkeys_hex: &[String],
    ) -> Result<Vec<crate::profile::CachedProfile>> {
        self.storage.get_profiles(pubkeys_hex)
    }

    /// See [`CircleStorage::profiles_due`].
    ///
    /// # Errors
    ///
    /// Propagates database errors.
    pub fn profiles_due(
        &self,
        pubkeys_hex: &[String],
        now_unix_secs: i64,
        max_age_secs: i64,
    ) -> Result<Vec<(String, u8)>> {
        self.storage
            .profiles_due(pubkeys_hex, now_unix_secs, max_age_secs)
    }

    /// See [`CircleStorage::profile_retry_due`].
    ///
    /// # Errors
    ///
    /// Propagates database errors.
    pub fn profile_retry_due(&self, pubkey_hex: &str, now_unix_secs: i64) -> Result<bool> {
        self.storage.profile_retry_due(pubkey_hex, now_unix_secs)
    }

    /// See [`CircleStorage::touch_profiles_hit`].
    ///
    /// Pairs with [`Self::record_profile_misses`]: under one-relay-per-member
    /// assignment the hit/miss split is load-bearing, so callers must never
    /// collapse the two back into a single "stamp every attempted author" call
    /// (the deleted `touch_profiles_fetched_at`) — that is what pinned a member
    /// `Unknown` for a whole staleness tier after one relay's miss.
    ///
    /// # Errors
    ///
    /// Propagates database errors.
    pub fn touch_profiles_hit(&self, pubkeys_hex: &[String], now_unix_secs: i64) -> Result<()> {
        self.storage.touch_profiles_hit(pubkeys_hex, now_unix_secs)
    }

    /// See [`CircleStorage::record_profile_misses`].
    ///
    /// # Errors
    ///
    /// Propagates database errors.
    pub fn record_profile_misses(&self, pubkeys_hex: &[String], now_unix_secs: i64) -> Result<()> {
        self.storage
            .record_profile_misses(pubkeys_hex, now_unix_secs)
    }

    /// See [`CircleStorage::upsert_profile_picture`].
    ///
    /// # Errors
    ///
    /// Propagates database errors.
    pub fn upsert_profile_picture(
        &self,
        pubkey_hex: &str,
        url: &str,
        sha256: &[u8],
        canonical: &[u8],
        thumbnail: &[u8],
        updated_at: i64,
    ) -> Result<()> {
        self.storage
            .upsert_profile_picture(pubkey_hex, url, sha256, canonical, thumbnail, updated_at)
    }

    /// See [`CircleStorage::get_profile_thumbnail`].
    ///
    /// # Errors
    ///
    /// Propagates database errors.
    pub fn get_profile_thumbnail(
        &self,
        pubkey_hex: &str,
    ) -> Result<Option<zeroize::Zeroizing<Vec<u8>>>> {
        self.storage.get_profile_thumbnail(pubkey_hex)
    }

    /// See [`CircleStorage::get_profile_picture`].
    ///
    /// # Errors
    ///
    /// Propagates database errors.
    pub fn get_profile_picture(
        &self,
        pubkey_hex: &str,
    ) -> Result<Option<zeroize::Zeroizing<Vec<u8>>>> {
        self.storage.get_profile_picture(pubkey_hex)
    }

    /// See [`CircleStorage::get_profile_picture_url`].
    ///
    /// # Errors
    ///
    /// Propagates database errors.
    pub fn get_profile_picture_url(&self, pubkey_hex: &str) -> Result<Option<String>> {
        self.storage.get_profile_picture_url(pubkey_hex)
    }

    /// See [`CircleStorage::get_profile_picture_sha256_hex`].
    ///
    /// # Errors
    ///
    /// Propagates database errors.
    pub fn get_profile_picture_sha256_hex(&self, pubkey_hex: &str) -> Result<Option<String>> {
        self.storage.get_profile_picture_sha256_hex(pubkey_hex)
    }

    /// See [`CircleStorage::has_current_picture`].
    ///
    /// # Errors
    ///
    /// Propagates database errors.
    pub fn has_current_picture(&self, pubkey_hex: &str, current_url: Option<&str>) -> Result<bool> {
        self.storage.has_current_picture(pubkey_hex, current_url)
    }

    /// See [`CircleStorage::delete_profile_picture`].
    ///
    /// # Errors
    ///
    /// Propagates database errors.
    pub fn delete_profile_picture(&self, pubkey_hex: &str) -> Result<()> {
        self.storage.delete_profile_picture(pubkey_hex)
    }

    /// See [`CircleStorage::has_published_profile`].
    ///
    /// # Errors
    ///
    /// Propagates database errors.
    pub fn has_published_profile(&self, pubkey: &PublicKey) -> Result<bool> {
        self.storage.has_published_profile(pubkey)
    }

    /// See [`CircleStorage::wipe_all_profiles`].
    ///
    /// # Errors
    ///
    /// Propagates database errors.
    pub fn wipe_all_profiles(
        &self,
        own_pubkey: &PublicKey,
        blank: &Event,
        covered: &[String],
        pool: &[String],
        now: i64,
    ) -> Result<()> {
        self.storage
            .wipe_all_profiles(own_pubkey, blank, covered, pool, now)
    }

    // ==================== Profile plane (relays + salt) ====================
    //
    // This block is the ONLY bridge between the circle layer and the profile
    // plane, and it is deliberately narrow: bare relay URLs and an opaque salt,
    // in and out. Nothing here names a circle, a group, or an MLS identifier.
    //
    // That is a hard requirement, not a style preference. The FFI wrappers for
    // these two methods live inside the profile block of
    // `haven/rust_builder/src/api.rs`, which `scripts/ci/check_profile_privacy_
    // boundaries.sh` (Check 2) scans for the tokens `nostr_group_id`,
    // `MlsGroupId`, `mls_group_id`, `GroupId`, `circle_id`, `circleId` and
    // `CircleId`. A signature that took or returned any circle type would force
    // the FFI caller to spell one and break that gate — which is the gate doing
    // its job, because the profile plane must stay unlinkable to circles at the
    // source level.

    /// The profile-plane relays that are safe to use right now.
    ///
    /// The curated pool unioned with the user's stored profile relays, minus
    /// every relay in the append-only contamination ledger. Returns bare URLs;
    /// see [`CircleStorage::usable_profile_relays`] for the union rationale.
    ///
    /// # Errors
    ///
    /// Returns [`crate::profile::ProfileError::PoolUnderflow`] when fewer than
    /// [`crate::profile::PROFILE_POOL_MIN`] relays survive exclusion.
    ///
    /// Underflow is TERMINAL. A caller MUST surface the failure, never
    /// substitute the discovery plane, the account seed, or an excluded relay:
    /// that fallback would route profile lookups to a relay already holding this
    /// account's encrypted location traffic, handing one observer both halves of
    /// the join the plane separation exists to break.
    pub fn usable_profile_relays(&self) -> crate::profile::Result<Vec<String>> {
        self.storage.usable_profile_relays()
    }

    /// See [`CircleStorage::get_or_create_profile_relay_salt`].
    ///
    /// # Errors
    ///
    /// Propagates database errors.
    pub fn profile_relay_salt(&self) -> Result<crate::profile::ProfileRelaySalt> {
        self.storage.get_or_create_profile_relay_salt()
    }

    /// See [`CircleStorage::refresh_contamination_ledger`].
    ///
    /// Already run once per process by [`Self::new`] / `Self::new_unencrypted`;
    /// exposed so a caller can re-fold after a bulk configuration change.
    ///
    /// # Errors
    ///
    /// Propagates database errors.
    pub fn refresh_contamination_ledger(&self, now: i64) -> Result<usize> {
        self.storage.refresh_contamination_ledger(now)
    }

    /// See [`CircleStorage::list_contaminated_relays`].
    ///
    /// # Errors
    ///
    /// Propagates database errors.
    pub fn list_contaminated_relays(&self) -> Result<Vec<String>> {
        self.storage.list_contaminated_relays()
    }

    // NOTE: there is deliberately no `clear_contaminated_relays`. The ledger is
    // append-only in the strongest sense available — no API can remove a row.
    // The one legitimate "forget" (logout, where the identity those relays
    // observed is itself destroyed) happens by deleting the `circles.db` file,
    // so it needs no method here. See `circle::contamination`'s module docs.
}

/// The recipient of a gift-wrapped Welcome: the identity its `p` tag names.
#[cfg(any(test, feature = "test-utils"))]
fn welcome_recipient(event: &Event) -> Option<PublicKey> {
    event.tags.iter().find_map(|tag| {
        let v = tag.as_slice();
        if v.len() >= 2 && v[0] == "p" {
            PublicKey::from_hex(&v[1]).ok()
        } else {
            None
        }
    })
}

/// Where one invitee's Welcome is delivered: their kind-10050 inbox relays
/// that may be dialled (the foreign-relay filter, applied here whatever the
/// caller resolved), else nowhere — and then the invite is refused rather
/// than sent with a Welcome that cannot arrive.
///
/// No other tier. Marmot sends a Welcome to the recipient's 10050 list
/// (`transports/nostr.md` 209-215); a NIP-65 hint reaches no Haven invitee,
/// whose app fetches and subscribes to gift wraps on its inbox list alone;
/// and the sender's own inbox would hand the invitee's gift wrap to relays
/// the invitee never reads (`welcome_never_sent_to_sender_inbox`).
fn welcome_route(member: &MemberKeyPackage) -> Result<Vec<String>> {
    let relays = crate::relay::retain_dialable_foreign_relays(
        member.inbox_relays.iter().map(String::as_str),
    );
    if relays.is_empty() {
        Err(CircleError::MissingWelcomeRelays)
    } else {
        Ok(relays)
    }
}

/// The servers ([`location_pool::relay_authority`]s) that see an invitee's
/// pubkey: their inbox and both halves of their NIP-65 list. A new circle
/// avoids them while enough other relays remain.
///
/// [`location_pool::relay_authority`]: crate::circle::location_pool::relay_authority
fn invitee_relay_authorities(members: &[MemberKeyPackage]) -> BTreeSet<String> {
    members
        .iter()
        .flat_map(|member| {
            member
                .inbox_relays
                .iter()
                .chain(&member.nip65_relays)
                .chain(&member.nip65_write_relays)
        })
        .filter_map(|relay| crate::circle::location_pool::relay_authority(relay))
        .collect()
}

/// The engine's [`KeyPackage`] of each of `members`.
pub fn key_packages_of(members: &[MemberKeyPackage]) -> Result<Vec<KeyPackage>> {
    let events: Vec<Event> = members
        .iter()
        .map(|member| member.key_package_event.clone())
        .collect();
    parse_key_packages(&events)
}

/// Parses invitee `KeyPackage` events (kind 30443) into engine [`KeyPackage`]s.
fn parse_key_packages(events: &[Event]) -> Result<Vec<KeyPackage>> {
    events
        .iter()
        .map(|e| {
            crate::relay::maintenance::key_package_from_event(e)
                .map_err(|err| CircleError::Mls(redact_hex_sequences(&err.to_string())))
        })
        .collect()
}

/// The routing id a REQ's `#h` hex names; `None` when it names none.
fn routing_id_of_hex(group_id_hex: &str) -> Option<[u8; 32]> {
    hex::decode(group_id_hex)
        .ok()
        .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
}

/// Reads the 32-byte `nostr_group_id` from a `kind:445` event's `#h` tag
/// (`["h", "<hex>"]`), or `None` if the tag is absent / malformed. Never exposes
/// the real MLS group id (Rule 4) — the `#h` tag carries only the pseudonymous
/// routing id.
fn nostr_group_id_from_commit_event(event: &Event) -> Option<[u8; 32]> {
    let hex_str = event.tags.iter().find_map(|t| {
        let slice = t.as_slice();
        if slice.first().map(String::as_str) == Some("h") {
            slice.get(1).cloned()
        } else {
            None
        }
    })?;
    let bytes = hex::decode(hex_str).ok()?;
    bytes.try_into().ok()
}

/// What the test fixture `CircleManager::create_circle` hands back.
pub struct CircleCreationResult {
    /// The created circle.
    pub circle: Circle,
    /// Gift-wrapped Welcome events (engine-produced 1059s), as a relay was
    /// sent them.
    pub welcome_events: Vec<GiftWrappedWelcome>,
}

impl std::fmt::Debug for CircleCreationResult {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CircleCreationResult")
            .field("circle", &"<redacted>")
            .field("welcome_events", &bucket(self.welcome_events.len()))
            .finish_non_exhaustive()
    }
}

/// The folded outcome of one engine batch.
///
/// What a fold of a received `kind:445`, an advance, or a fanout
/// resolution's replay hands on. It carries no commit: every hold that hands
/// a batch to the fold records what it stages.
#[derive(Default)]
pub struct DecryptedIngest {
    /// The folded location-facing results (locations, joins, updates, …).
    pub results: Vec<LocationMessageResult>,
    /// Bare proposals to publish — no pending ref, nothing to confirm. At MDK
    /// `fcc85edd` this is the local user's own re-proposed leave, re-minted for
    /// the epoch a peer's commit just accepted; dropping it leaves the device
    /// behind the engine's leave send gate with no proposal in flight.
    ///
    /// Usually empty, and NOT dead code. The fold is not atomic — it takes and
    /// releases the session mutex once per call — so a `Leave` another task
    /// proposes between a resolution and the fold's next `advance_convergence`
    /// lands in the engine's global auto-proposal buffer, of which this fold is
    /// the one drain. Narrow window, real one, and a silently dropped user leave
    /// is the worse failure (Rule 12). See the "NOT TESTED, and why" note in
    /// `tests/commit_gap_replay_e2e.rs` before deleting this.
    pub proposals: Vec<Event>,
}

impl std::fmt::Debug for DecryptedIngest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DecryptedIngest")
            .field("results", &bucket(self.results.len()))
            .field("proposals", &bucket(self.proposals.len()))
            .finish()
    }
}

/// How strongly a receive batch asks the member directory to be rewritten.
///
/// Ordered by strength: `Rewrite < RewriteWithdrawing`, so a batch carrying both
/// an ordinary departure and a withdrawal folds — through `Option::max` over the
/// derived [`Ord`] — to the withdrawing verdict, and no reconcile ever runs
/// mid-drain on a partial view.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum DirectoryReconcile {
    /// Re-derive the union; anyone who drops out of it is demoted to a recent
    /// contact and expires on the ordinary retention window.
    Rewrite,
    /// The engine has WITHDRAWN state it previously surfaced, so a pubkey that
    /// drops out of the union may be someone a superseded commit added and who
    /// was never a member. Delete them instead of ageing them out: storage
    /// cannot tell the two apart (the schema carries no `first_seen_day` — a
    /// partition leak), and the fold keeps only the group id, so the individual
    /// superseded commit is not recoverable either.
    RewriteWithdrawing,
}

impl DirectoryReconcile {
    /// The strongest verdict a folded receive batch implies, or `None` when
    /// nothing in it is a membership signal.
    ///
    /// * `Invalidated` → [`Self::RewriteWithdrawing`]. Deliberately not named
    ///   after commits: the fold collapses `AppMessageInvalidated` into the same
    ///   result, so this also fires for a dropped application message. Harmless
    ///   for a re-read, and the engine has already written the rolled-back state
    ///   by the time the app can drain the event.
    /// * `GroupUpdate` / `Joined` → [`Self::Rewrite`].
    /// * `Location` → `None`. An application message may be sealed up to
    ///   `app_message_past_epoch_limit` epochs behind the tip, so treating its
    ///   sender as a co-member would resurrect someone removed several epochs
    ///   ago.
    /// * `Unrecoverable` → `None`. That group's roster is frozen at its last
    ///   stable epoch; reading it is what
    ///   [`CircleManager::reconcile_member_directory`] skips, so asking for a
    ///   pass on its account would achieve nothing.
    #[must_use]
    pub fn for_receive_results(results: &[LocationMessageResult]) -> Option<Self> {
        results.iter().fold(None, |verdict, result| {
            let implied = match result {
                LocationMessageResult::Invalidated { .. } => Some(Self::RewriteWithdrawing),
                LocationMessageResult::GroupUpdate { .. }
                | LocationMessageResult::Joined { .. } => Some(Self::Rewrite),
                LocationMessageResult::Location { .. }
                | LocationMessageResult::Unrecoverable { .. } => None,
            };
            verdict.max(implied)
        })
    }

    /// [`Self::for_receive_results`] over a raw engine event batch.
    ///
    /// Callers inside `haven-core` should prefer
    /// [`CircleManager::directory_verdict_for_events`], which additionally
    /// records the `Unrecoverable` groups the reconcile must skip.
    #[must_use]
    pub fn for_group_events(events: &[GroupEvent]) -> Option<Self> {
        events.iter().fold(None, |verdict, event| {
            let implied = crate::nostr::mls::location_result_from_event(event)
                .and_then(|result| Self::for_receive_results(&[result]));
            verdict.max(implied)
        })
    }
}

// ==================== Send side ====================

/// A circle a create founded, as its row is stored, and what became of its
/// Welcomes.
///
/// No `Debug`: it names the circle.
pub struct CircleCreated {
    /// The stored row.
    pub circle: Circle,
    /// What the create sent; `send_owed` while a later drive owes the rest.
    pub outcome: CreateOutcome,
}

/// What a repair the user asked for did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepairOutcome {
    /// MDK holds the self-update as a maintenance obligation of the circle:
    /// a later maintenance pass makes it, spaced like any other.
    Scheduled,
    /// Not asked of MDK: the circle is not in a state a repair helps.
    Skipped(SkipReason),
    /// Not asked of MDK: something holds the circle's sends, and a drive
    /// that resolves it comes first.
    Deferred,
    /// MDK refused to schedule it.
    Refused,
}

/// What the hold a leave is carried on in may send.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriveHold {
    /// The app is in front: everything.
    Foreground,
    /// A background plane: what it read it may.
    Background(BackgroundSends),
}

/// A circle whose leave ended, by both ids it had: its row is gone, and
/// nothing maps one to the other any more.
///
/// No `Debug`: each names the circle.
#[derive(Clone, PartialEq, Eq)]
pub struct LeftCircle {
    /// Its MLS group.
    pub group: GroupId,
    /// The routing id its row named last.
    pub nostr_group_id: [u8; 32],
}

/// What a foreground drive did.
///
/// No `Debug`: what it replayed names circles.
pub struct ForegroundDrive {
    /// What the drive's resume did.
    pub resumed: ResumeOutcome,
    /// The circles whose leave ended in this drive.
    pub left: Vec<LeftCircle>,
    /// The re-invites MDK owed, and what became of each.
    pub reinvited: Vec<Reinvite>,
}

/// An invitee lookup that enters the relays it found in the contamination
/// ledger before it answers, so no Welcome is routed to a relay the ledger
/// does not hold; a relay set that could not be recorded is not answered.
pub struct LedgeredLookup<'a, L: ?Sized = RelayManager> {
    /// Where the invitee is looked up.
    pub relays: &'a L,
    /// The ledger's store.
    pub storage: &'a CircleStorage,
}

impl<L: ?Sized> LedgeredLookup<'_, L> {
    fn recorded(&self, inbox: &[TransportEndpoint]) -> bool {
        self.storage
            .record_contaminated_relays(
                &urls(inbox),
                ContaminationSource::Welcome,
                chrono::Utc::now().timestamp(),
            )
            .is_ok()
    }
}

impl<L: InboxLookup + ?Sized> InboxLookup for LedgeredLookup<'_, L> {
    fn inbox<'a>(
        &'a self,
        recipient: &'a str,
    ) -> Pin<Box<dyn Future<Output = Option<Vec<TransportEndpoint>>> + Send + 'a>> {
        Box::pin(async move {
            let inbox = self.relays.inbox(recipient).await?;
            self.recorded(&inbox).then_some(inbox)
        })
    }
}

impl<L: ReinviteLookup + ?Sized> ReinviteLookup for LedgeredLookup<'_, L> {
    fn member<'a>(
        &'a self,
        invitee: &'a str,
        admit: &'a KeyPackageAdmissionRule,
    ) -> MemberFound<'a> {
        Box::pin(async move {
            let (package, inbox) = self.relays.member(invitee, admit).await?;
            self.recorded(&inbox).then_some((package, inbox))
        })
    }
}

fn urls(endpoints: &[TransportEndpoint]) -> Vec<String> {
    endpoints
        .iter()
        .map(|endpoint| endpoint.0.clone())
        .collect()
}

fn member_id(pubkey: &PublicKey) -> MemberId {
    MemberId::new(pubkey.to_bytes().to_vec())
}

/// The members `pubkeys` (hex) name; one that is no key names nobody.
fn parse_member_ids(pubkeys: &[String]) -> Vec<MemberId> {
    pubkeys
        .iter()
        .filter_map(|pubkey| PublicKey::from_hex(pubkey).ok())
        .map(|pubkey| member_id(&pubkey))
        .collect()
}

/// The routing component of a circle routed by `routing_id` on `relays`.
///
/// # Errors
///
/// In fixed text, naming no relay: a relay Haven would not name to other
/// members, or a set MDK's component refuses.
fn routing_of(routing_id: [u8; 32], relays: &[String]) -> Result<NostrRoutingV1> {
    if !relays
        .iter()
        .all(|relay| crate::relay::foreign_relay_dialable(relay))
    {
        return Err(CircleError::Mls(
            "group relay is not a wss URL on a public host".to_owned(),
        ));
    }
    NostrRoutingV1::new(routing_id, relays.to_vec())
        .map_err(|_| CircleError::Mls("invalid group routing".to_owned()))
}

/// A gift wrap handed in from outside the session, as the session takes
/// one: its id and signature are checked here, whoever fetched it (Security
/// Rule 16). The wrap is a signed kind 1059; the unsigned Welcome inside it
/// is never checked so (Security Rule 3).
fn checked_wrap(gift_wrap: &Event) -> Result<VerifiedEvent> {
    gift_wrap.verify().map_err(|_| not_an_invitation())?;
    Ok(VerifiedEvent::from_pool(gift_wrap.clone()))
}

/// What is said of a gift wrap that is no invitation: fixed text.
fn not_an_invitation() -> CircleError {
    CircleError::Mls("Failed to preview welcome".to_owned())
}

/// The circle's `h` id and relays as a hold reads its routing component.
fn routing_read(reads: &dyn RuntimeReads, group: &GroupId) -> Result<([u8; 32], Vec<String>)> {
    let raw = reads
        .app_component(group, NOSTR_ROUTING_COMPONENT_ID)
        .map_err(|e| CircleError::from_session(map_mls_err(e)))?
        .ok_or_else(|| CircleError::Mls("group has no nostr routing component".to_owned()))?;
    let routing = cgka_traits::app_components::decode_nostr_routing_v1(&raw)
        .map_err(|_| CircleError::Mls("routing decode failed".to_owned()))?;
    Ok((routing.nostr_group_id, routing.relays))
}

/// Whether the runtime answered that it holds no record of the group.
fn not_held(error: &AccountError) -> bool {
    matches!(
        error.as_engine_error(),
        Some(EngineError::Storage(StorageError::NotFound))
    )
}

/// Whether the engine keeps a proposal of `group` a commit could still
/// carry: one stored unresolved whose epoch is the circle's own or within
/// the rewind window above it. One whose epoch cannot be read counts: it
/// cannot be shown to be superseded.
fn pending_proposal_in_window(
    store: &SqliteAccountStorage,
    group: &GroupId,
) -> StorageResult<bool> {
    let record = match store.get_group(group) {
        Ok(record) => record,
        Err(StorageError::NotFound) => return Ok(false),
        Err(e) => return Err(e),
    };
    let rewind = max_rewind_commits();
    let anchor = EpochId(record.epoch.0.saturating_sub(rewind));
    let ceiling = record.epoch.0.saturating_add(rewind);
    for stored in store.list_messages(group, anchor)? {
        if !matches!(
            stored.state,
            MessageState::Created | MessageState::Retryable
        ) {
            continue;
        }
        let Some(projection) = StoredMessagePayload::decode(&stored.payload)
            .ok()
            .as_ref()
            .and_then(StoredMessagePayload::as_openmls_wire)
            .and_then(|message| project_mls_message(&message.payload).ok())
        else {
            continue;
        };
        if projection.kind == OpenMlsContentKind::Proposal
            && projection
                .source_epoch
                .is_none_or(|epoch| epoch >= record.epoch.0 && epoch <= ceiling)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether a relay was asked to take a Welcome of `group`: an invitee may
/// then hold it. An attempt that found no relay to ask is none. `None` when
/// the runtime cannot say.
fn welcome_reached_a_relay(rx: &mut Receive<'_>, group: &GroupId) -> Option<bool> {
    let invites = rx
        .local(None, |rt| rt.welcome_delivery_outcomes(Some(group), None))
        .ok()?;
    Some(invites.iter().flatten().any(|welcome| {
        let asked = welcome.record.relays;
        welcome.record.accepted_at.is_some()
            || asked.accepted + asked.refused + asked.unreachable > 0
    }))
}

/// Gives the stored application messages of `group` a relay no longer
/// holds a terminal state, discards its queued location intents, and counts
/// the stored input that still gates its sends.
///
/// The count is the engine's own per-row rule: the rewind window around the
/// circle's epoch and the `Created`/`Retryable` states; a commit always
/// gates, an application message only while an earlier source epoch holds
/// two or more distinct commits. Only an application message is ever
/// disposed of: it changes no group state, and a queued fix is older than
/// the next one sent.
fn retire_unresolvable_inputs(
    store: &SqliteAccountStorage,
    group: &GroupId,
    now_secs: u64,
) -> StorageResult<ConvergenceSweep> {
    let record = match store.get_group(group) {
        Ok(record) => record,
        Err(StorageError::NotFound) => return Ok(ConvergenceSweep::default()),
        Err(e) => return Err(e),
    };
    let rewind = max_rewind_commits();
    let anchor = EpochId(record.epoch.0.saturating_sub(rewind));
    let ceiling = record.epoch.0.saturating_add(rewind);

    let mut sweep = ConvergenceSweep::default();
    let mut commit_edges: BTreeMap<u64, BTreeSet<[u8; 32]>> = BTreeMap::new();
    let mut candidates: Vec<(OpenMlsContentKind, u64)> = Vec::new();
    for stored in store.list_messages(group, anchor)? {
        // The engine builds its commit-edge context from every retained
        // state it classifies, not only the gating ones.
        if !matches!(
            stored.state,
            MessageState::Sent
                | MessageState::Created
                | MessageState::Retryable
                | MessageState::ConvergenceDeferred
                | MessageState::Processed
        ) {
            continue;
        }
        let Some((created_at, projection)) = StoredMessagePayload::decode(&stored.payload)
            .ok()
            .as_ref()
            .and_then(StoredMessagePayload::as_openmls_wire)
            .and_then(|message| {
                let projection = project_mls_message(&message.payload).ok()?;
                Some((message.timestamp.0, projection))
            })
        else {
            continue;
        };
        let may_gate = matches!(
            stored.state,
            MessageState::Created | MessageState::Retryable
        );
        if may_gate
            && projection.kind == OpenMlsContentKind::Application
            && crate::nostr::mls::types::beyond_relay_retention(created_at, now_secs)
        {
            // Wherever the row sits: a message its relay has deleted can
            // never become applicable.
            store.update_message_state(&stored.id, MessageState::Failed)?;
            sweep.disposed_messages += 1;
            continue;
        }
        let Some(source_epoch) = projection.source_epoch.filter(|epoch| *epoch <= ceiling) else {
            continue;
        };
        if projection.kind == OpenMlsContentKind::Commit {
            commit_edges
                .entry(source_epoch)
                .or_default()
                .insert(projection.message_digest);
        }
        if may_gate {
            candidates.push((projection.kind, source_epoch));
        }
    }
    sweep.gating_rows = candidates
        .into_iter()
        .filter(|(kind, source_epoch)| match kind {
            OpenMlsContentKind::Commit => true,
            OpenMlsContentKind::Application => commit_edges
                .range(..*source_epoch)
                .any(|(_, edges)| edges.len() > 1),
            _ => false,
        })
        .count();

    for queued in store.list_queued_outbound_intents(group)? {
        if matches!(queued.intent, SendIntent::AppMessage { .. }) {
            store.delete_queued_outbound_intent(&queued.id)?;
            sweep.discarded_intents += 1;
        }
    }
    Ok(sweep)
}

/// The oldest transport `created_at` (seconds) of what the engine keeps of
/// `group` at or after `from_epoch`. `None` when it keeps nothing, and when
/// any payload does not decode: the oldest of the rest could be later than
/// the one unread, and no floor is the stream's cold start. A payload that
/// carries no transport message has no instant and is passed over.
fn oldest_kept_transport_secs(
    store: &SqliteAccountStorage,
    group: &GroupId,
    from_epoch: u64,
) -> Option<u64> {
    let mut oldest: Option<u64> = None;
    for stored in store.list_messages(group, EpochId(from_epoch)).ok()? {
        let payload = StoredMessagePayload::decode(&stored.payload).ok()?;
        if let Some(message) = payload.into_message() {
            oldest = Some(oldest.map_or(message.timestamp.0, |secs| secs.min(message.timestamp.0)));
        }
    }
    oldest
}

/// How many of the account's own kind-30443 events one relay is asked for.
const KEY_PACKAGE_READ_LIMIT: usize = 64;

impl CircleManager {
    fn publishing(&self) -> Publishing<'_> {
        Publishing {
            host: &self.host,
            state: &self.receive,
            circles: self,
        }
    }

    async fn full_hold(&self) -> Result<Drive<'_>> {
        self.host.drive().await.map_err(|_| CircleError::EngineHeld)
    }

    // ---------- Create ----------

    /// Founds a circle with `members` and sends each their Welcome, through
    /// [`Publishing::create_circle`] in one full hold.
    ///
    /// Every invitee must list an inbox relay Haven may dial; the circle's
    /// relays and the invitees' inboxes are entered in the contamination
    /// ledger before any is routed; and the circle's row is written in one
    /// transaction after MDK prepared the group and before anything of it
    /// is sent. `Ok` is a created circle, whose Welcomes a later drive still
    /// owes while `outcome.send_owed`; `Err` leaves no circle.
    ///
    /// # Errors
    ///
    /// [`CircleError::MissingWelcomeRelays`] for an invitee with no inbox
    /// relay, [`CircleError::NoLocationRelay`] when no relay can be drawn,
    /// [`CircleError::EngineHeld`] when it cannot be made now, a storage
    /// error when the ledger or the row could not be written, and MDK's
    /// refusal by its kind.
    pub async fn create_circle_driven(
        &self,
        members: &[MemberKeyPackage],
        config: &CircleConfig,
    ) -> Result<CircleCreated> {
        let inboxes = invitee_inboxes(members)?;
        self.create_with(
            members,
            config,
            inboxes,
            Some(LOCATION_MESSAGE_RETENTION_SECS),
        )
        .await
    }

    async fn create_with(
        &self,
        members: &[MemberKeyPackage],
        config: &CircleConfig,
        inboxes: Vec<(MemberId, Vec<TransportEndpoint>)>,
        retention_secs: Option<u64>,
    ) -> Result<CircleCreated> {
        // Picked before the group exists, so a refusal leaves nothing behind.
        let relays = if config.relays.is_empty() {
            crate::circle::location_pool::pick_location_relays(
                &self.storage.identity_relay_authorities()?,
                &invitee_relay_authorities(members),
            )?
        } else {
            config.relays.clone()
        };
        // Fresh for every circle, and never the MLS group id (Rule 4).
        let mut routing_id = [0_u8; 32];
        OsRng.fill_bytes(&mut routing_id);
        let routing = encode_nostr_routing_v1(&routing_of(routing_id, &relays)?)
            .map_err(|_| CircleError::Mls("invalid group routing".to_owned()))?;
        let mut app_components = vec![AppComponentData {
            component_id: NOSTR_ROUTING_COMPONENT_ID,
            data: routing,
        }];
        if let Some(secs) = retention_secs {
            app_components.push(AppComponentData {
                component_id: GROUP_MESSAGE_RETENTION_COMPONENT_ID,
                data: secs.to_be_bytes().to_vec(),
            });
        }
        let request = CreateGroupRequest {
            name: config.name.clone(),
            description: config.description.clone().unwrap_or_default(),
            members: key_packages_of(members)?,
            required_features: Vec::new(),
            app_components,
            initial_admins: vec![member_id(&self.host.identity_pubkey())],
        };
        let record_relays =
            |circle: &[TransportEndpoint], inboxes: &[TransportEndpoint]| -> Result<()> {
                self.record_contaminated(&urls(circle), ContaminationSource::CircleRouting)?;
                self.record_contaminated(&urls(inboxes), ContaminationSource::Welcome)
            };
        let written = Mutex::new(None);
        let before_publish = |group: &GroupId| -> Result<()> {
            let now = chrono::Utc::now().timestamp();
            let circle = Circle {
                mls_group_id: group.clone(),
                nostr_group_id: routing_id,
                display_name: config.name.clone(),
                circle_type: config.circle_type,
                relays: relays.clone(),
                created_at: now,
                updated_at: now,
            };
            // One transaction: a write that fails leaves no row of the circle.
            self.storage.record_joined_circle(
                &circle,
                &CircleMembership {
                    mls_group_id: group.clone(),
                    status: MembershipStatus::Accepted,
                    inviter_pubkey: None,
                    invited_at: now,
                    responded_at: Some(now),
                },
                &[],
            )?;
            *written
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(circle);
            Ok(())
        };
        self.recover_open_outputs().await;
        let mut d = self.full_hold().await?;
        let outcome = self
            .publishing()
            .create_circle(&mut d, request, inboxes, &record_relays, &before_publish)
            .await?;
        drop(d);
        self.reconcile_member_directory_best_effort(DirectoryReconcile::Rewrite)
            .await;
        // As stored, where the row can be read back: its name is sanitized.
        // A read that fails is no failed create.
        let circle = self
            .storage
            .get_circle(&outcome.group_id)
            .ok()
            .flatten()
            .or_else(|| written.into_inner().ok().flatten())
            .ok_or_else(|| CircleError::NotFound("Circle not found: <redacted>".to_owned()))?;
        Ok(CircleCreated { circle, outcome })
    }

    // ---------- Changes ----------

    /// What every change of a circle owes once its hold is released: the
    /// row follows the routing the engine now holds, and the member
    /// directory is reconciled, whatever the change did.
    async fn after_change(
        &self,
        group: &GroupId,
        made: Result<EvolutionOutcome>,
    ) -> Result<EvolutionOutcome> {
        if let Ok(outcome) = &made {
            self.resync_updated_circles(&outcome.replayed);
            if let Err(e) = self.resync_circle_relays_from_mdk(group) {
                log::debug!("a circle's row did not follow its routing: {}", e.code());
            }
        }
        self.reconcile_member_directory_best_effort(DirectoryReconcile::Rewrite)
            .await;
        made
    }

    /// Invites `members` to the circle, through [`Publishing::add_members`]
    /// in one full hold.
    ///
    /// Every invitee must list an inbox relay Haven may dial, and those
    /// relays are entered in the contamination ledger before anything is
    /// staged: failing either, nothing is asked of MDK.
    ///
    /// # Errors
    ///
    /// [`CircleError::MissingWelcomeRelays`], a storage error when the
    /// ledger could not be written, and as [`Publishing::add_members`].
    pub async fn add_members_driven(
        &self,
        group: &GroupId,
        members: &[MemberKeyPackage],
    ) -> Result<EvolutionOutcome> {
        let inboxes = invitee_inboxes(members)?;
        let invitees = inboxes
            .into_iter()
            .zip(key_packages_of(members)?)
            .map(|((member, inbox), package)| (member, package, inbox))
            .collect();
        self.add_with(group, invitees).await
    }

    async fn add_with(
        &self,
        group: &GroupId,
        invitees: Vec<(MemberId, KeyPackage, Vec<TransportEndpoint>)>,
    ) -> Result<EvolutionOutcome> {
        // Recorded whether or not the invite is ever made: the ledger errs
        // towards a relay that was only named.
        for (_, _, inbox) in &invitees {
            self.record_contaminated(&urls(inbox), ContaminationSource::Welcome)?;
        }
        self.touch_circle(group)?;
        self.recover_open_outputs().await;
        let mut d = self.full_hold().await?;
        let made = self.publishing().add_members(&mut d, group, invitees).await;
        drop(d);
        self.after_change(group, made).await
    }

    /// Removes `member_pubkeys` (hex) from the circle, through
    /// [`Publishing::remove_members`] in one full hold.
    ///
    /// Their member-directory rows are deleted before the removal is asked
    /// of MDK (owner decision D3): from then on nobody removed is one tap
    /// from this device's live location, whatever becomes of the commit. The
    /// reconcile that follows writes back anyone a circle still holds.
    ///
    /// # Errors
    ///
    /// A storage error when a row could not be deleted, in which case
    /// nothing was asked of MDK, and as [`Publishing::remove_members`].
    pub async fn remove_members_driven(
        &self,
        group: &GroupId,
        member_pubkeys: &[String],
    ) -> Result<EvolutionOutcome> {
        self.recover_open_outputs().await;
        let made = async {
            // No reconcile between the delete and the removal: it would
            // write the rows back.
            let _directory = self.directory_lock.lock().await;
            self.touch_circle(group)?;
            for pubkey in member_pubkeys {
                self.storage.delete_directory_member(pubkey)?;
            }
            let mut d = self.full_hold().await?;
            self.publishing()
                .remove_members(&mut d, group, parse_member_ids(member_pubkeys))
                .await
        }
        .await;
        self.after_change(group, made).await
    }

    /// Moves the circle onto `new_relays`, through
    /// [`Publishing::update_relays`] in one full hold. The set is checked
    /// and entered in the contamination ledger before anything is staged.
    ///
    /// # Errors
    ///
    /// As [`circle_relays`], a storage error when the ledger could not be
    /// written, and as [`Publishing::update_relays`].
    pub async fn update_circle_relays_driven(
        &self,
        group: &GroupId,
        new_relays: &[String],
    ) -> Result<EvolutionOutcome> {
        let relays = self.new_circle_relays(new_relays)?;
        self.touch_circle(group)?;
        self.recover_open_outputs().await;
        let mut d = self.full_hold().await?;
        let made = self.publishing().update_relays(&mut d, group, relays).await;
        drop(d);
        self.after_change(group, made).await
    }

    /// Makes `successor` an admin of the circle beside this device, through
    /// [`Publishing::admin_handoff`] in one full hold.
    ///
    /// # Errors
    ///
    /// As [`Publishing::admin_handoff`].
    pub async fn admin_handoff_driven(
        &self,
        group: &GroupId,
        successor: &PublicKey,
    ) -> Result<EvolutionOutcome> {
        self.recover_open_outputs().await;
        let mut d = self.full_hold().await?;
        let made = self
            .publishing()
            .admin_handoff(&mut d, group, successor.to_bytes())
            .await;
        drop(d);
        self.after_change(group, made).await
    }

    /// Takes this device out of the circle's admins, through
    /// [`Publishing::self_demote`] in one full hold.
    ///
    /// # Errors
    ///
    /// As [`Publishing::self_demote`].
    pub async fn self_demote_driven(&self, group: &GroupId) -> Result<EvolutionOutcome> {
        self.recover_open_outputs().await;
        let mut d = self.full_hold().await?;
        let made = self.publishing().self_demote(&mut d, group).await;
        drop(d);
        self.after_change(group, made).await
    }

    // ---------- Leave ----------

    /// The user's press of Leave, in one full hold: see [`Self::leave_in`].
    /// Pressed again, a leave no relay can hold yet
    /// ([`Publishing::leave_unsent`]) is given its whole bound anew. Never
    /// the way to carry a leave on ([`Self::resume_leave_driven`]).
    ///
    /// Whatever fails, a press that leaves the circle marked is answered
    /// [`LeaveStatus::Pending`]: sharing is held and a later drive carries
    /// the leave on, so it is never told as one that did not happen.
    ///
    /// # Errors
    ///
    /// Only when no leave of the circle is read to stand: as
    /// [`Self::leave_in`], [`CircleError::EngineHeld`] when no hold can be
    /// taken, and a storage error when an accept made before the leave could
    /// not be ended (nothing is asked of MDK).
    pub async fn leave_circle_driven(&self, group: &GroupId, now_ms: u64) -> Result<LeaveOutcome> {
        let mut d = match self.full_hold().await {
            Ok(d) => d,
            Err(held) => return self.pressed(group, Err(held)),
        };
        let asked = self.press_leave(&mut d, group, now_ms).await;
        let outcome = self.pressed(group, asked);
        drop(d);
        self.reconcile_member_directory_best_effort(DirectoryReconcile::Rewrite)
            .await;
        outcome
    }

    /// `asked`, or a pending leave where it failed and the leave of `group`
    /// is read to stand marked. A mark that cannot be read leaves the error
    /// as it is: told a leave is pending that was never marked, the user
    /// would not ask again, and the circle would go on being shared with.
    fn pressed(&self, group: &GroupId, asked: Result<LeaveOutcome>) -> Result<LeaveOutcome> {
        match asked {
            Err(_) if matches!(self.storage.has_leave_intent(group), Ok(true)) => {
                Ok(LeaveOutcome {
                    status: LeaveStatus::Pending,
                    retry_after_ms: None,
                    clock_rejected: None,
                })
            }
            asked => asked,
        }
    }

    /// The press of [`Self::leave_circle_driven`], in its hold.
    async fn press_leave(
        &self,
        d: &mut Drive<'_>,
        group: &GroupId,
        now_ms: u64,
    ) -> Result<LeaveOutcome> {
        if self.publishing().leave_unsent(d, group) {
            self.storage.renew_leave_intent(group, leave_secs(now_ms))?;
        }
        // Not where a leave is carried on: what that makes again is paced
        // (T-REFUSED-REMAKE).
        self.host.gate().press_leave(group);
        // Asked now, the leave is a later choice than any accept made. Ended
        // here and not where a leave is carried on, which a drive does too:
        // a consent that stands beside a leave is then always the later one.
        let ended = self.end_accepts(group, None)?;
        // This hold may be the first handed their joins: one settled while
        // its consent is out would leave a consent put back nothing to record.
        self.set_consents_out(ended.iter().map(|(wrap, _)| *wrap).collect());
        let outcome = self.leave_in(d, group, now_ms).await;
        // A leave that was refused, and that nothing carries on, takes no
        // consent with it.
        if outcome.is_err() && matches!(self.storage.has_leave_intent(group), Ok(false)) {
            for (gift_wrap_id, inviter) in &ended {
                let _ = self.storage.record_accept_intent(gift_wrap_id, inviter);
            }
        }
        self.set_consents_out(Vec::new());
        outcome
    }

    /// Carries on the leave of `group` the user asked for, in one hold of
    /// its own: see [`Self::leave_in`]. It asks for no leave itself
    /// ([`LeaveStatus::NotLeaving`] when none stands) and ends no accept: one
    /// made after the leave is the later choice, and ends the leave here as
    /// it does in a drive.
    ///
    /// # Errors
    ///
    /// [`CircleError::EngineHeld`] when no hold can be taken;
    /// [`CircleError::ForegroundOnly`] in a background hold that may not send
    /// while MDK or a successor has still to be asked: nothing is asked and
    /// nothing of the leave is forgotten; and as [`Self::leave_in`].
    pub async fn resume_leave_driven(
        &self,
        group: &GroupId,
        now_ms: u64,
        hold: DriveHold,
    ) -> Result<LeaveOutcome> {
        let mut d = match hold {
            DriveHold::Foreground => self.full_hold().await?,
            DriveHold::Background(sends) => self
                .host
                .drive_background(sends)
                .await
                .map_err(|_| CircleError::EngineHeld)?,
        };
        self.forget_left_groups(&mut d);
        let outcome = if self.storage.has_leave_intent(group)? {
            self.leave_in(&mut d, group, now_ms).await
        } else {
            Ok(LeaveOutcome {
                status: LeaveStatus::NotLeaving,
                retry_after_ms: None,
                clock_rejected: None,
            })
        };
        drop(d);
        self.reconcile_member_directory_best_effort(DirectoryReconcile::Rewrite)
            .await;
        outcome
    }

    /// One step of the circle's leave, in the hold `d`.
    ///
    /// A circle with nothing to leave on the wire ends here: one that has
    /// ended ([`Publishing::over`]), and one the engine holds no group for. A
    /// leave MDK was asked for carries on through
    /// [`Publishing::resume_leave`]. Any other is planned from the roster: a
    /// sole admin with other members hands the circle over first
    /// ([`Publishing::hand_over_and_leave`]), and anyone else leaves through
    /// [`Publishing::leave`]; either marks the leave before it asks MDK
    /// anything. [`LeaveStatus::Pending`] is a leave to ask again, never one
    /// that is done. When the leave ends, the group's MLS state is forgotten
    /// in the same hold ([`Self::forget_left_groups`]).
    ///
    /// A press whose hand-over fails is not carried on: the caller is told it
    /// did not happen, so the mark it made goes with its successor, unless
    /// that hand-over stands ([`Self::hand_over_stands`]), which a later
    /// drive finishes. Any other leave once marked, by this call or before
    /// it, stays marked and is carried on whatever the call answers; a press
    /// then answers it as pending ([`Self::leave_circle_driven`]).
    ///
    /// # Errors
    ///
    /// A storage error when the rows cannot say whether a leave was asked
    /// (nothing is asked of MDK), a roster that cannot be read, and as the
    /// `Publishing` call made.
    async fn leave_in(
        &self,
        d: &mut Drive<'_>,
        group: &GroupId,
        now_ms: u64,
    ) -> Result<LeaveOutcome> {
        let publishing = self.publishing();
        let marked = self.storage.has_leave_intent(group)?;
        let asked = if Publishing::over(d, group) {
            publishing.end_here(group)
        } else if marked && d.leave_in_progress(group).unwrap_or(true) {
            publishing.resume_leave(d, group, now_ms).await
        } else {
            let own = self.host.identity_pubkey();
            let listed = |member: &PublicKey| {
                self.host
                    .read_groups(|groups| groups.still_a_member(group, &member.to_hex()))
            };
            let (asked, successor) = loop {
                let plan = self
                    .host
                    .read_groups(|groups| plan_leave(groups, group, &own));
                let kept = self
                    .kept_successor(group)?
                    .filter(|kept| listed(kept).unwrap_or(false));
                // Only an admin hands over: the kept successor while one is
                // kept and still a member, so a retry asks the same hand-over.
                let successor = match (&plan, kept) {
                    (Ok(LeavePlan::AdminHandoff { .. } | LeavePlan::AdminDemote), Some(kept)) => {
                        Some(kept)
                    }
                    (Ok(LeavePlan::AdminHandoff { successor }), None) => Some(*successor),
                    _ => None,
                };
                let asked = match (plan, successor) {
                    (Ok(LeavePlan::OrphanLocalOnly), _) => publishing.end_here(group),
                    (_, Some(successor)) => {
                        publishing
                            .hand_over_and_leave(d, group, successor.to_bytes(), now_ms)
                            .await
                    }
                    (Ok(_), None) => publishing.leave(d, group, now_ms).await,
                    (Err(_), None) if marked => publishing.resume_leave(d, group, now_ms).await,
                    (Err(unread), None) => Err(unread),
                };
                // MDK makes a removal it owes before the hand-over, and the
                // successor may be who it removed: planned again from the
                // roster without them, so never twice from one roster.
                if asked.is_ok() {
                    break (asked, successor);
                }
                d.refresh_reads();
                if !successor.is_some_and(|to| matches!(listed(&to), Ok(false))) {
                    break (asked, successor);
                }
            };
            if asked.is_err()
                && !marked
                && successor.is_some_and(|successor| !Self::hand_over_stands(d, group, &successor))
            {
                let _ = self.storage.clear_leave_intent(group);
                self.host.gate().forget_leave(group);
            }
            asked
        };
        let outcome = asked?;
        if outcome.status == LeaveStatus::Completed {
            self.forget_left_groups(d);
        }
        Ok(outcome)
    }

    /// Carries on every leave this device asked for and has not ended: each
    /// row marked leaving. The circles whose leave ended.
    async fn resume_leaves(&self, d: &mut Drive<'_>, now_ms: u64) -> Vec<LeftCircle> {
        let mut left = Vec::new();
        for circle in self.storage.get_all_circles().unwrap_or_default() {
            let group = circle.mls_group_id;
            if !matches!(self.storage.has_leave_intent(&group), Ok(true)) {
                continue;
            }
            match self.leave_in(d, &group, now_ms).await {
                Ok(outcome) if outcome.status == LeaveStatus::Completed => left.push(LeftCircle {
                    group,
                    nostr_group_id: circle.nostr_group_id,
                }),
                Ok(_) => {}
                Err(e) => log::debug!("a leave was not carried on: {}", e.code()),
            }
        }
        left
    }

    /// The successor kept for a leave of `group` that hands the circle over
    /// first.
    fn kept_successor(&self, group: &GroupId) -> Result<Option<PublicKey>> {
        Ok(self
            .storage
            .leave_successor(group)?
            .and_then(|hex| PublicKey::from_hex(&hex).ok()))
    }

    /// Whether a hand-over to `successor` stands: MDK holds a commit of the
    /// circle unresolved or a change of it queued, or the successor is an
    /// admin. Only what is read counts.
    fn hand_over_stands(d: &mut Drive<'_>, group: &GroupId, successor: &PublicKey) -> bool {
        matches!(d.pending_commit(group), Ok(Some(_)))
            || d.local(None, |rt| rt.has_queued_outbound_intents(group))
                .unwrap_or(false)
            || d.admin_pubkeys(group)
                .is_ok_and(|admins| admins.contains(&successor.to_bytes()))
    }

    /// Forgets the MLS state of each group on the durable left-groups list
    /// (Security Rule 5), in the hold `d`, and drops its route in the same
    /// hold. A group a circle row names again was joined anew and is let
    /// go of, as is a disbanded one, whose tombstone the engine keeps; one
    /// the engine cannot read, and one from whose roster an invitation may
    /// be held unanswered, are kept and asked about again. While the rows'
    /// routing claims cannot be read nothing is forgotten: the route
    /// decision after a forget reads them.
    fn forget_left_groups(&self, rx: &mut Receive<'_>) {
        let Some(owed) = owed_joins(&self.host) else {
            return;
        };
        // A leave ends the consents before it
        // ([`Self::leave_circle_driven`]): one that stands is the later
        // choice, whose accept did not live to end the leave a drive would
        // now carry on.
        for join in &owed {
            if self.consented(join) {
                let _ = self.end_earlier_leave(rx, &join.group_id);
            }
        }
        let Ok(kept) = self.storage.left_groups() else {
            return;
        };
        // A join the user consented to whose row is still owed is a circle
        // joined anew: it is kept, and let go of once its row stands. One
        // whose consent a leave ended keeps nothing, and a consent that
        // cannot be read counts as standing.
        for group in kept {
            if owed.iter().any(|join| {
                join.group_id == group
                    && !matches!(
                        self.storage
                            .accept_intent_inviter(join.via_welcome.as_slice()),
                        Ok(None)
                    )
            }) {
                continue;
            }
            match self.storage.get_circle(&group) {
                Ok(Some(_)) => {
                    let _ = self.storage.clear_left_group(&group);
                }
                Ok(None) => self.forget_left_group(rx, &group),
                Err(_) => {}
            }
        }
    }

    /// Whether the user's accept of the Welcome that made `join` stands, and
    /// the inviter it showed wrote it.
    fn consented(&self, join: &OwedJoin) -> bool {
        self.storage
            .accept_intent_inviter(join.via_welcome.as_slice())
            .is_ok_and(|inviter| {
                inviter.is_some()
                    && inviter.as_deref() == join.welcomer.as_ref().map(MemberId::as_slice)
            })
    }

    fn forget_left_group(&self, d: &mut Receive<'_>, group: &GroupId) {
        let members: Vec<MemberId> = match d.group_record(group) {
            // The engine deleted the live state at the disband and keeps
            // the tombstone; a group it holds no record of is forgotten.
            Ok(record) if record.disbanded.is_some() => {
                let _ = self.storage.clear_left_group(group);
                return;
            }
            Ok(record) => record.members.into_iter().map(|member| member.id).collect(),
            Err(error) if not_held(&error) => {
                let _ = self.storage.clear_left_group(group);
                return;
            }
            Err(_) => return,
        };
        if self.reinvite_may_be_held(&members) {
            return;
        }
        let Ok(claims) = self.routing_claims() else {
            return;
        };
        if d.forget_group_local(&self.receive, group).is_ok() {
            crate::relay::fanout::reroute(&**d, &self.host, &claims, group);
            let _ = self.storage.clear_left_group(group);
        }
    }

    /// Puts every group the session held at its open that no circle row
    /// names and no consented join is owed for on the left-groups list
    /// (Security Rule 5), once per session. One that cannot be settled is
    /// asked about again, with the others settled meanwhile.
    ///
    /// One already on the list, as every circle the user left is, is
    /// settled as it stands and never named. While the list cannot be read
    /// nothing is listed or named.
    ///
    /// One of them a relay was asked to take a Welcome of is never listed:
    /// an invitee may hold that Welcome and join, so the group is kept and
    /// given its row ([`Self::name_invited_group`]).
    fn mark_orphaned_groups(&self, rx: &mut Receive<'_>) {
        if self.orphans_marked.load(Ordering::Acquire) {
            return;
        }
        let Some(owed) = owed_joins(&self.host) else {
            return;
        };
        let Ok(left) = self.storage.left_groups() else {
            return;
        };
        let mut all_settled = true;
        for group in self.host.groups_at_open() {
            if left.contains(group) || owed.iter().any(|join| &join.group_id == group) {
                continue;
            }
            all_settled &= match self.storage.get_circle(group) {
                Ok(Some(_)) => true,
                // The engine keeps the tombstone, and no row is given it.
                Ok(None)
                    if rx
                        .group_record(group)
                        .is_ok_and(|record| record.disbanded.is_some()) =>
                {
                    true
                }
                Ok(None) => match welcome_reached_a_relay(rx, group) {
                    Some(true) => self.name_invited_group(rx, group),
                    Some(false) => self.storage.mark_left_group(group).is_ok(),
                    None => false,
                },
                Err(_) => false,
            };
        }
        if all_settled {
            self.orphans_marked.store(true, Ordering::Release);
        }
    }

    /// Writes the row of a group this device founded and invited to that no
    /// row names, from what the hold reads of it, its relays entered in the
    /// contamination ledger first. Whether the row stands.
    fn name_invited_group(&self, rx: &Receive<'_>, group: &GroupId) -> bool {
        let Ok((circle, membership)) = Self::joined_circle_rows(&**rx, group, None) else {
            return false;
        };
        if self
            .record_contaminated(&circle.relays, ContaminationSource::CircleRouting)
            .is_err()
            || self
                .storage
                .record_joined_circle(&circle, &membership, &[])
                .is_err()
        {
            return false;
        }
        self.route_against_rows(rx, group);
        log::warn!("a circle whose invitations were sent had no row: its row is written");
        true
    }

    /// The Rule 5 sweep in a full hold of its own: groups no row names are
    /// forgotten with what they owe, and every group on the left-groups
    /// list is asked about again. For a caller that runs a maintenance pass
    /// in a hold of its own: before the session's first.
    ///
    /// # Errors
    ///
    /// [`CircleError::EngineHeld`] when no hold can be taken: nothing was
    /// swept.
    pub async fn sweep_orphaned_groups(&self) -> Result<()> {
        let mut d = self.full_hold().await?;
        self.mark_orphaned_groups(&mut d);
        self.forget_left_groups(&mut d);
        Ok(())
    }

    // ---------- Locations ----------

    /// Seals `location` for the circle and sends it once to each of its
    /// relays, through [`Publishing::seal_location`] in a hold of `mode`.
    /// Whatever holds the circle's sends is told as
    /// [`LocationSeal::Deferred`], with nothing sealed and nothing kept.
    ///
    /// `sends_epoch` is the token of the process's [`SendsLatch`], read
    /// before the caller read whether it may share: a stop that lands while
    /// the call waits, for the session or for a relay, sends nothing and is
    /// told as [`LocationSeal::Stopped`].
    ///
    /// # Errors
    ///
    /// [`CircleError::NotFound`] for a circle with no row,
    /// [`CircleError::EngineHeld`] when no hold can be taken, and as
    /// [`Publishing::seal_location`].
    ///
    /// [`LocationSeal::Deferred`]: crate::relay::fanout::LocationSeal::Deferred
    /// [`LocationSeal::Stopped`]: crate::relay::fanout::LocationSeal::Stopped
    pub async fn seal_location_driven(
        &self,
        group: &GroupId,
        location: &LocationMessage,
        mode: DriveMode,
        sends_epoch: u64,
    ) -> Result<SealOutcome> {
        if self.storage.get_circle(group)?.is_none() {
            return Err(CircleError::NotFound(
                "Circle not found: <redacted>".to_owned(),
            ));
        }
        let content = location
            .to_string()
            .map_err(|_| CircleError::Mls("Failed to serialize location".to_owned()))?;
        let payload = MarmotAppEvent::new(
            self.host.identity_pubkey().to_hex(),
            now_secs(),
            u64::from(KIND_LOCATION_UPDATE),
            vec![],
            content,
        )
        .encode()
        .map_err(|_| CircleError::Mls("Failed to encode location".to_owned()))?;
        let mut rx = self
            .host
            .receive(mode)
            .await
            .map_err(|_| CircleError::EngineHeld)?;
        // The relays a circle's routing names are entered in the
        // contamination ledger before anything is sealed for them: a row its
        // routing has outrun is moved here, and a move that fails seals
        // nothing.
        self.follow_routing_in(&*rx, group)?;
        let sealed = self
            .publishing()
            .seal_location(&mut rx, group, payload, sends_epoch)
            .await;
        drop(rx);
        sealed
    }

    // ---------- Repair ----------

    /// The user's repair of a circle: asks MDK for a self-update of this
    /// device's leaf (`schedule_manual_self_update`), which a later
    /// maintenance pass makes, spaced like every other self-update.
    ///
    /// Declined ([`RepairOutcome::Skipped`]) when the circle is halted, its
    /// epoch changed or traffic arrived moments ago, a proposal waits for a
    /// commit, or a repair was confirmed in the last 24 hours; deferred
    /// while anything holds the circle's sends. The 24 hours are charged
    /// only when MDK reports the self-update confirmed
    /// ([`Self::charge_confirmed_repairs`]), in this process or a later
    /// one: the obligation's id is kept in the rows before the hold ends.
    ///
    /// # Errors
    ///
    /// [`CircleError::NotFound`] for a circle with no row, a storage error
    /// when its rotation state cannot be read or the obligation's id could
    /// not be kept (MDK holds the obligation, and asking again keeps it),
    /// and [`CircleError::EngineHeld`] when no hold can be taken.
    pub async fn repair_epoch_rotation(
        &self,
        group: &GroupId,
        now_secs: u64,
    ) -> Result<RepairOutcome> {
        let circle = self
            .storage
            .get_circle(group)
            .map_err(|e| redact_storage_error(&e))?
            .ok_or_else(|| CircleError::NotFound("Circle not found: <redacted>".to_owned()))?;
        let state = self
            .storage
            .circle_rotation_state(&circle.nostr_group_id)
            .map_err(|e| redact_storage_error(&e))?;
        let mut d = self.full_hold().await?;
        // A proposal MDK is about to commit itself, or one a member's
        // commit could still carry; unread, the repair is declined.
        let pending_proposal = d
            .local(Some(group), |rt| {
                rt.scheduled_self_remove_auto_commit_delay_ms(group)
            })
            .map_or(true, |delay| delay.is_some())
            || pending_proposal_in_window(self.host.store(), group).unwrap_or(true);
        let decision = rotation_decision(&RotationInputs {
            group_is_unrecoverable: d
                .group_record(group)
                .map_or(true, |record| record.unrecoverable),
            last_epoch_change_at: secs_from_ms(state.last_epoch_change_seen_at_ms),
            last_rotation_at: secs_from_ms(state.last_rotation_at_ms),
            last_inbound_event_at: secs_from_ms(state.last_inbound_event_at_ms),
            pending_proposal,
            now: now_secs,
        });
        if let RotationDecision::Skip(reason) = decision {
            return Ok(RepairOutcome::Skipped(reason));
        }
        if self.publishing().send_held(&mut d, group) != SendHeld::Nothing {
            return Ok(RepairOutcome::Deferred);
        }
        let Ok(obligation) = d.local(Some(group), |rt| rt.schedule_manual_self_update(group))
        else {
            return Ok(RepairOutcome::Refused);
        };
        // The user asked: no wait from an earlier refusal stands before it
        // (T-REFUSED-REMAKE).
        self.host.gate().end_commit_wait(group);
        // In the hold: no pass completes the obligation before its id is
        // kept.
        self.storage
            .note_repair_asked(group, obligation.as_slice())
            .map_err(|e| redact_storage_error(&e))?;
        drop(d);
        Ok(RepairOutcome::Scheduled)
    }

    /// Charges the 24 hours to each circle whose repair MDK reports made
    /// and confirmed — its maintenance obligation complete — and lets go of
    /// one MDK ended any other way. One still open, or unread, is asked
    /// about again after the next maintenance pass, in whichever process
    /// runs it.
    fn charge_confirmed_repairs(&self) {
        use cgka_traits::storage::MaintenanceStorage as _;
        for (group, obligation) in self.storage.asked_repairs().unwrap_or_default() {
            let Ok(owed) = self
                .host
                .store()
                .list_maintenance_obligations_for_group(&group)
            else {
                continue;
            };
            let phase = owed
                .iter()
                .find(|owed| owed.id.as_slice() == obligation)
                .map(|owed| owed.phase);
            let settled = match phase {
                Some(MaintenancePhase::Complete) => {
                    // Unwritten, it is charged after the next pass.
                    self.storage
                        .get_circle(&group)
                        .and_then(|circle| {
                            circle.map_or(Ok(()), |circle| {
                                self.storage.note_rotation_confirmed(
                                    &circle.nostr_group_id,
                                    chrono::Utc::now().timestamp_millis(),
                                )
                            })
                        })
                        .is_ok()
                }
                Some(MaintenancePhase::Failed) | None => true,
                Some(_) => false,
            };
            if settled {
                let _ = self.storage.forget_asked_repair(&group, &obligation);
            }
        }
    }

    // ---------- Foreground drive ----------

    /// The drive the app makes in front: one full hold that forgets what
    /// Rule 5 says must go, resumes everything MDK owes
    /// ([`Publishing::resume`]) and carries on every leave asked for; then,
    /// with the hold released, the Welcomes that found no route and the
    /// re-invites MDK owes, each looked up through a [`LedgeredLookup`].
    ///
    /// A group no row names is forgotten before the resume, and what it
    /// owed goes with it. Only that stops a founding Welcome its create
    /// left unsealed: the resume's pass seals one and sends it where its
    /// invitee's inbox is routed. One whose forget is deferred, its routing
    /// claims unread or an invitation held unanswered from its roster,
    /// stays live through the resume, which withdraws a sealed Welcome of
    /// it before its pass ([`Publishing::withdraw_unwanted_welcomes`]) and
    /// does not list an unsealed one. While the open's recovery is owed the
    /// drive runs no maintenance pass and withdraws no Welcome of a group no
    /// row names ([`Publishing::may_run_maintenance`]). `resumed` is handed back whole: its
    /// `retry_after_ms` and `maintenance_after_ms` say when MDK next has
    /// something due, and the manager holds no drive back on either.
    ///
    /// # Errors
    ///
    /// [`CircleError::EngineHeld`] when no hold can be taken: nothing was
    /// done.
    pub async fn drive_foreground(&self, now_ms: u64) -> Result<ForegroundDrive> {
        self.ensure_session().await;
        self.recover_open_outputs().await;
        let publishing = self.publishing();
        let mut d = self.full_hold().await?;
        let resumed = self.resume_in(&mut d).await;
        let left = self.resume_leaves(&mut d, now_ms).await;
        drop(d);
        self.after_maintenance();
        self.resync_updated_circles(&resumed.replayed);
        let lookup = LedgeredLookup {
            relays: &*self.relays,
            storage: &self.storage,
        };
        // A hold refused here leaves both owed to the next drive.
        let _ = publishing.route_welcomes(&lookup).await;
        let reinvited = publishing
            .reinvite(&lookup, now_ms)
            .await
            .unwrap_or_default();
        self.reconcile_member_directory_best_effort(DirectoryReconcile::Rewrite)
            .await;
        Ok(ForegroundDrive {
            resumed,
            left,
            reinvited,
        })
    }

    /// What every drive does first in its hold: what Rule 5 says must go is
    /// forgotten, then everything MDK owes is resumed.
    async fn resume_in(&self, d: &mut Drive<'_>) -> ResumeOutcome {
        self.mark_orphaned_groups(d);
        self.forget_left_groups(d);
        self.receive.seed_stall_from_retained(d);
        self.publishing().resume(d).await
    }

    /// The drive a background wake makes: [`Self::drive_foreground`]'s first
    /// hold, in what `sends` lets it send, over a session it opens anew when
    /// that was outrun. A drive allowed to send makes what that hold's resume
    /// makes: it delivers an owed Welcome whose route is known, and advances
    /// a circle whose leave MDK holds. It begins no leave step, looks up no
    /// route and makes no re-invite: each waits for the app in front.
    ///
    /// The window of `sends` runs from this call: what the steps before the
    /// hold and the wait for it take is gone from it
    /// (tracker `T-BACKGROUND-DRIVE`).
    ///
    /// # Errors
    ///
    /// [`CircleError::EngineHeld`] when no hold can be taken: nothing was
    /// sent.
    pub async fn drive_background(&self, sends: BackgroundSends) -> Result<ResumeOutcome> {
        let asked = self.host.uptime();
        self.ensure_session().await;
        self.recover_open_outputs().await;
        let spent = self.host.uptime().saturating_sub(asked);
        let sends = BackgroundSends {
            window: sends.window.map(|window| window.saturating_sub(spent)),
            ..sends
        };
        let mut d = self
            .host
            .drive_background(sends)
            .await
            .map_err(|_| CircleError::EngineHeld)?;
        let resumed = self.resume_in(&mut d).await;
        drop(d);
        self.after_maintenance();
        self.resync_updated_circles(&resumed.replayed);
        self.reconcile_member_directory_best_effort(DirectoryReconcile::Rewrite)
            .await;
        Ok(resumed)
    }

    // ---------- KeyPackage ----------

    /// One tick of the account's `KeyPackage` upkeep: the own relays are
    /// read for the slot, with no hold taken; MDK is told what they serve;
    /// and one maintenance pass in a full hold provisions, republishes or
    /// replaces as MDK decides. The hold forgets what Rule 5 says must go
    /// before the pass, as [`Self::drive_foreground`] does before its own,
    /// and withdraws each sealed Welcome owed that no row names
    /// ([`Publishing::withdraw_unwanted_welcomes`]); while one of those is
    /// left that is not known to be of a circle a row names, or the open's
    /// recovery is owed, the tick runs no pass, as when none is due. A founding Welcome a create left
    /// unsealed is not among them: only the forget stops it, and where the
    /// forget is deferred the pass seals it and sends it where its
    /// invitee's inbox is routed.
    ///
    /// A session that was told no own endpoints, because the stored lists
    /// could not be read, is told them again first. While the storage-reset
    /// notice is unanswered the tick stops there: a `KeyPackage` is found
    /// only through the relay list that waits for the answer. An own list
    /// never seeded is seeded; one the user emptied is left empty.
    ///
    /// Ticks take turns. The own-relay board says one is running from the
    /// call to the return, and holds, once it ends, what each relay was
    /// found serving or acknowledged, or why nothing was published; a tick
    /// that failed before it could judge, or whose list was edited under
    /// it, leaves no verdict of its own.
    ///
    /// # Errors
    ///
    /// A storage error when the own relay list cannot be read,
    /// [`CircleError::EngineHeld`] when no hold can be taken, and the pass's
    /// error by its kind.
    pub async fn maintain_key_package(&self) -> Result<KpMaintenanceOutcome> {
        let board = &self.own_relay_board;
        let _running = board.running();
        let _turn = self.key_package_tick.lock().await;
        if self.own_endpoints_unread.load(Ordering::Acquire) {
            let _ = self.refresh_own_endpoints();
        }
        // Before the list is read: an edit after that supersedes this tick.
        let seen = board.generation(OwnKind::KeyPackage);
        if !self.storage_reset_acknowledged() {
            board.hold(
                OwnKind::KeyPackage,
                seen,
                OwnHold::AwaitingResetAcknowledgement,
            );
            return Ok(KpMaintenanceOutcome {
                action: KpMaintenanceAction::AwaitingResetAcknowledgement,
                ..KpMaintenanceOutcome::no_op(0, 0)
            });
        }
        let (_, mut own_relays) = stored_own_endpoints(&self.storage)?;
        if own_relays.is_empty() && self.seed_relay_defaults_if_unseeded()? {
            (_, own_relays) = stored_own_endpoints(&self.storage)?;
        }
        #[cfg(test)]
        send_tests::after_the_own_list_is_read(self);
        if own_relays.is_empty() {
            board.hold(OwnKind::KeyPackage, seen, OwnHold::NoRelaysConfigured);
            return Ok(KpMaintenanceOutcome::no_op(0, 0));
        }
        // Dropped unjudged, it takes its cells with it.
        let mut pass = board.begin(OwnKind::KeyPackage, seen, &urls(&own_relays));
        let own = self.host.identity_pubkey();
        let filter = Filter::new()
            .kind(Kind::Custom(KIND_MARMOT_KEY_PACKAGE))
            .author(own)
            .limit(KEY_PACKAGE_READ_LIMIT);
        // A read that failed answered nothing: no slot is provisioned on it.
        let answers = self
            .relays
            .fetch_events_per_relay(filter, &urls(&own_relays))
            .await
            .unwrap_or_default();
        let mut before = self
            .host
            .key_package_state()
            .await
            .map_err(CircleError::from_session)?;
        let read = classify_own_slot(&answers, &own, &before);
        self.recover_open_outputs().await;
        let mut d = self.full_hold().await?;
        // The pass sends whatever a live group owes, a row or none.
        self.mark_orphaned_groups(&mut d);
        self.forget_left_groups(&mut d);
        let may_maintain = self.may_run_maintenance(&mut d);
        let _retracted = d
            .note_own_slot_read(&read)
            .await
            .map_err(CircleError::from_session)?;
        // A relay the read found without the package owes a new `OK`: one it
        // gives from here is this tick's.
        let noted = d.key_package_state().map_err(CircleError::from_session)?;
        before
            .accepted
            .retain(|relay| noted.accepted.contains(relay));
        let ran = if may_maintain {
            // The pass folded what it did; its events are the rows' to keep.
            let ran = d.run_maintenance(&self.receive).await;
            Some(ran.map(|effects| drop(self.persist(&mut d, &effects.events))))
        } else {
            None
        };
        let after = d.key_package_state();
        drop(d);
        self.after_maintenance();
        let after = after.map_err(CircleError::from_session)?;
        let took: Vec<_> = KpMaintenanceOutcome::took(&before, &after).collect();
        pass.judge(&answers, |answer| {
            if took.iter().any(|relay| relay.0 == answer.relay_url) {
                return Probed::Current;
            }
            probe_verdict(
                answer,
                &own,
                Kind::Custom(KIND_MARMOT_KEY_PACKAGE),
                &|mine| serves_tracked_package(mine, &own, &after),
            )
        });
        if let Some(ran) = ran {
            ran.map_err(CircleError::from_session)?;
        }
        Ok(KpMaintenanceOutcome::of_tick(&answers, &before, &after))
    }
}

/// Each invitee and the inbox relays their Welcome goes to.
///
/// # Errors
///
/// [`CircleError::MissingWelcomeRelays`] for one who lists no inbox relay
/// Haven may dial.
fn invitee_inboxes(
    members: &[MemberKeyPackage],
) -> Result<Vec<(MemberId, Vec<TransportEndpoint>)>> {
    members
        .iter()
        .map(|member| {
            let inbox = welcome_route(member)?
                .into_iter()
                .map(TransportEndpoint)
                .collect();
            Ok((member_id(&member.key_package_event.pubkey), inbox))
        })
        .collect()
}

/// Runs `work`, whose sockets are real, with a paused test clock held
/// still: one that ran ahead of them would end every wait at once. Tokio
/// does not advance a paused clock while a blocking task is outstanding.
#[cfg(any(test, feature = "test-utils"))]
async fn at_socket_pace<T>(work: impl Future<Output = T>) -> T {
    let (release, held) = std::sync::mpsc::channel::<()>();
    let holding = tokio::task::spawn_blocking(move || {
        let _ = held.recv();
    });
    let done = work.await;
    drop(release);
    let _ = holding.await;
    done
}

#[cfg(any(test, feature = "test-utils"))]
impl CircleManager {
    /// Founds a circle as [`Self::create_circle_driven`] does, with a
    /// loopback relay standing in for every invitee's inbox, and hands back
    /// each Welcome as that relay was sent it.
    ///
    /// # Errors
    ///
    /// As [`Self::create_circle_driven`].
    pub async fn create_circle(
        &self,
        sender_keys: &Keys,
        members: Vec<MemberKeyPackage>,
        config: &CircleConfig,
    ) -> Result<CircleCreationResult> {
        debug_assert_eq!(sender_keys.public_key(), self.host.identity_pubkey());
        self.create_circle_declaring_retention(
            members,
            config,
            Some(LOCATION_MESSAGE_RETENTION_SECS),
        )
        .await
    }

    /// [`Self::create_circle`], with the circle's retention component as a
    /// test declares it: `None` for a circle that carries none.
    ///
    /// # Errors
    ///
    /// As [`Self::create_circle_driven`].
    pub async fn create_circle_declaring_retention(
        &self,
        members: Vec<MemberKeyPackage>,
        config: &CircleConfig,
        retention_secs: Option<u64>,
    ) -> Result<CircleCreationResult> {
        for member in &members {
            welcome_route(member)?;
        }
        let capture = crate::relay::scripted_relay::ScriptedRelay::start();
        let inboxes = members
            .iter()
            .map(|member| {
                (
                    member_id(&member.key_package_event.pubkey),
                    vec![TransportEndpoint(capture.url().to_owned())],
                )
            })
            .collect();
        let created =
            at_socket_pace(self.create_with(&members, config, inboxes, retention_secs)).await?;
        let welcome_events = capture
            .published()
            .into_iter()
            .filter(|event| event.kind == Kind::GiftWrap)
            .filter_map(|event| {
                let recipient = welcome_recipient(&event)?;
                let member = members
                    .iter()
                    .find(|member| member.key_package_event.pubkey == recipient)?;
                Some(GiftWrappedWelcome {
                    recipient_pubkey: recipient.to_hex(),
                    recipient_relays: member.inbox_relays.clone(),
                    event,
                })
            })
            .collect();
        Ok(CircleCreationResult {
            circle: created.circle,
            welcome_events,
        })
    }

    /// Routes the circle's sends to `capture` until its route is next
    /// decided: how a fixture reads what a change sent.
    fn route_to(
        &self,
        group: &GroupId,
        capture: &crate::relay::scripted_relay::ScriptedRelay,
    ) -> Result<()> {
        let (routing_id, _) = self
            .host
            .read_groups(|groups| groups.group_routing(group))
            .map_err(CircleError::from_session)?;
        self.host.routing().set_circle(
            routing_id.to_vec(),
            Some(crate::relay::runtime_transport::CircleRoute {
                group: group.clone(),
                relays: vec![TransportEndpoint(capture.url().to_owned())],
                retained_since: None,
            }),
        );
        Ok(())
    }

    /// Invites `members` as [`Self::add_members_driven`] does, over a
    /// loopback relay that acknowledges: the commit and the Welcomes as it
    /// was sent them.
    ///
    /// # Errors
    ///
    /// As [`Self::add_members_driven`], and when no commit was sent.
    pub async fn add_members_for_test(
        &self,
        group: &GroupId,
        members: &[MemberKeyPackage],
    ) -> Result<(Event, Vec<Event>)> {
        let capture = crate::relay::scripted_relay::ScriptedRelay::start();
        let invitees = members
            .iter()
            .zip(key_packages_of(members)?)
            .map(|(member, package)| {
                (
                    member_id(&member.key_package_event.pubkey),
                    package,
                    vec![TransportEndpoint(capture.url().to_owned())],
                )
            })
            .collect();
        self.route_to(group, &capture)?;
        let _made = at_socket_pace(self.add_with(group, invitees)).await?;
        let (commits, welcomes): (Vec<Event>, Vec<Event>) = capture
            .published()
            .into_iter()
            .partition(|event| event.kind == Kind::MlsGroupMessage);
        let commit = commits
            .into_iter()
            .next()
            .ok_or_else(|| CircleError::Mls("no commit was sent".to_owned()))?;
        Ok((commit, welcomes))
    }

    /// Moves the circle onto `relays` as
    /// [`Self::update_circle_relays_driven`] does, over a loopback relay
    /// that acknowledges: the commit as it was sent it.
    ///
    /// # Errors
    ///
    /// As [`Self::update_circle_relays_driven`], and when no commit was
    /// sent.
    pub async fn update_relays_for_test(
        &self,
        group: &GroupId,
        relays: &[String],
    ) -> Result<Event> {
        let capture = crate::relay::scripted_relay::ScriptedRelay::start();
        self.route_to(group, &capture)?;
        let _made = at_socket_pace(self.update_circle_relays_driven(group, relays)).await?;
        capture
            .published()
            .into_iter()
            .find(|event| event.kind == Kind::MlsGroupMessage)
            .ok_or_else(|| CircleError::Mls("no commit was sent".to_owned()))
    }

    /// Asks to leave the circle as [`Self::leave_circle_driven`] does, over
    /// a loopback relay that acknowledges: the proposal as it was sent it,
    /// `None` when the call sent none.
    ///
    /// # Errors
    ///
    /// As [`Self::leave_circle_driven`].
    pub async fn propose_leave(&self, group: &GroupId) -> Result<Option<Event>> {
        let capture = crate::relay::scripted_relay::ScriptedRelay::start();
        self.route_to(group, &capture)?;
        let now_ms = now_secs().saturating_mul(1_000);
        at_socket_pace(self.leave_circle_driven(group, now_ms)).await?;
        Ok(capture
            .published()
            .into_iter()
            .find(|event| event.kind == Kind::MlsGroupMessage))
    }

    /// Seals `location` as [`Self::seal_location_driven`] does in a full
    /// hold: the sealed event, the routing id it is tagged with and the
    /// row's relays.
    ///
    /// # Errors
    ///
    /// As [`Self::seal_location_driven`], and when the circle's sends are
    /// held.
    pub async fn seal_location_for_test(
        &self,
        group: &GroupId,
        location: &LocationMessage,
    ) -> Result<(Event, [u8; 32], Vec<String>)> {
        use crate::relay::fanout::LocationSeal;
        let relays = self
            .storage
            .get_circle(group)?
            .map(|circle| circle.relays)
            .unwrap_or_default();
        let outcome = self
            .seal_location_driven(
                group,
                location,
                DriveMode::Full,
                self.host.gate().sends_epoch(),
            )
            .await?;
        match outcome.seal {
            LocationSeal::Sealed {
                event: Some(event),
                nostr_group_id,
                ..
            } => Ok((*event, nostr_group_id, relays)),
            _ => Err(CircleError::Mls("the location was not sealed".to_owned())),
        }
    }

    /// A manager over a session a test opened itself, with rows of its own
    /// in memory: none of the session's circles has one.
    ///
    /// # Panics
    ///
    /// When the in-memory rows cannot be opened: a test's setup.
    #[cfg(test)]
    pub(crate) fn over_host_for_test(host: Arc<SessionHost>, keys: &Keys) -> Self {
        let storage = Arc::new(CircleStorage::in_memory().expect("rows in memory"));
        Self::over(
            Path::new(""),
            keys,
            storage,
            Arc::new(RelayManager::new()),
            host,
        )
    }

    /// Keeps a row for `group`, a circle the host already holds.
    #[cfg(test)]
    pub(crate) fn keep_circle_for_test(&self, group: &GroupId, routing_id: [u8; 32]) {
        self.storage
            .save_circle(&Circle {
                mls_group_id: group.clone(),
                nostr_group_id: routing_id,
                display_name: "Test".to_owned(),
                circle_type: CircleType::LocationSharing,
                relays: Vec::new(),
                created_at: 1,
                updated_at: 1,
            })
            .expect("the row is kept");
    }

    /// The successor kept for a leave of `group`, for a test outside this
    /// module.
    #[cfg(test)]
    pub(crate) fn kept_successor_for_test(&self, group: &GroupId) -> Option<PublicKey> {
        self.kept_successor(group).expect("the rows are read")
    }
}

// ── The circle rows the session's send side reads and writes ────────────────

impl CircleManager {
    /// Each circle `events` carry a message for, as the hold `reads` is of
    /// leaves it: a change any batch of the hold applied, this one's
    /// included, is judged with the message.
    fn batch_circles(
        &self,
        reads: &dyn RuntimeReads,
        events: &[GroupEvent],
    ) -> HashMap<GroupId, BatchCircle> {
        let mut circles = HashMap::new();
        for event in events {
            let GroupEvent::MessageReceived { group_id, .. } = event else {
                continue;
            };
            if circles.contains_key(group_id) {
                continue;
            }
            let roster = reads.members(group_id).ok().map(|members| {
                members
                    .iter()
                    .map(|member| hex::encode(member.id.as_slice()))
                    .collect()
            });
            // A leave the user asked for keeps its rows until it ends; a
            // store that cannot say whether one was is not read as one.
            let ended = reads.group_record(group_id).is_ok_and(|record| {
                record.disbanded.is_some()
                    || record.reinitialized.is_some()
                    || (record.removed
                        && !matches!(self.storage.has_leave_intent(group_id), Ok(true)))
            });
            circles.insert(group_id.clone(), BatchCircle { roster, ended });
        }
        circles
    }

    /// Stores the peer location `event` carries, if it carries one this
    /// device keeps.
    fn persist_location(
        &self,
        event: &GroupEvent,
        own_hex: &str,
        circles: &HashMap<GroupId, BatchCircle>,
    ) -> Persisted {
        let Some(LocationMessageResult::Location {
            sender_pubkey,
            content,
            group_id,
            ..
        }) = crate::nostr::mls::location_result_from_event(event)
        else {
            return Persisted::Stored;
        };
        if circles
            .get(&group_id)
            .is_some_and(|circle| circle.declines(&sender_pubkey))
        {
            return Persisted::Declined;
        }
        if sender_pubkey == own_hex {
            return Persisted::Stored;
        }
        let nostr_group_id = match self.storage.get_circle(&group_id) {
            Ok(Some(circle)) => circle.nostr_group_id,
            // Its circle's row may yet be written: the fix waits for it.
            Ok(None)
                if owed_joins(&self.host)
                    .is_none_or(|owed| owed.iter().any(|join| join.group_id == group_id)) =>
            {
                return Persisted::NotStored
            }
            Ok(None) => return Persisted::Stored,
            Err(_) => return Persisted::NotStored,
        };
        let Ok(msg) = serde_json::from_str::<LocationMessage>(&content) else {
            return Persisted::Stored;
        };
        let row = super::LastKnownLocation {
            nostr_group_id,
            sender_pubkey,
            latitude: msg.latitude,
            longitude: msg.longitude,
            geohash: msg.geohash,
            display_name: msg.display_name,
            timestamp: msg.timestamp.timestamp(),
            expires_at: msg.expires_at.timestamp(),
            purge_after: 0, // recomputed authoritatively by upsert
            updated_at: chrono::Utc::now().timestamp(),
        };
        match self.upsert_last_known_location(&row) {
            Ok(()) => Persisted::Stored,
            Err(e) => {
                log::warn!("a peer location was not stored: {}", e.code());
                Persisted::NotStored
            }
        }
    }

    /// Stores what `events` carry for the circles, in the hold `rx` they are
    /// judged in, and returns each event's own result, minus the fixes that
    /// were declined. The ONE persist site every plane shares.
    ///
    /// * A location is stored for a sender the circle's roster names as the
    ///   hold reads it, and declined for any other, for a circle another
    ///   member removed this device from and for one that ended for
    ///   everyone. A roster that cannot be read declines nothing (Security
    ///   Rule 12).
    /// * An output is acknowledged to the runtime only once its row is
    ///   stored or it is declined: one whose row could not be written is
    ///   handed back at the next open.
    /// * A join the user consented to is given its circle, a disband clears
    ///   what the circle no longer owes, and a removal of this device by
    ///   another member (D-REMOVED-PURGE), a disband or a replacement of the
    ///   circle (T-ENDED-CIRCLE-PURGE) deletes what the circle's members
    ///   shared with it, in this hold.
    /// * A circle whose routing a commit of the batch moved has its row
    ///   moved here, before the hold is released.
    fn persist_batch(
        &self,
        rx: &mut Receive<'_>,
        events: &[GroupEvent],
    ) -> Vec<LocationMessageResult> {
        self.retry_owed_purges();
        if events.is_empty() {
            return Vec::new();
        }
        let own = self.host.identity_pubkey().to_bytes();
        let own_hex = hex::encode(own);
        let circles = self.batch_circles(&**rx, events);
        let mut handled: Vec<MessageId> = Vec::new();
        let mut results = Vec::new();
        for event in events {
            match event {
                GroupEvent::MessageReceived { message_id, .. } => {
                    let kept = self.persist_location(event, &own_hex, &circles);
                    if kept != Persisted::NotStored {
                        handled.push(message_id.clone());
                    }
                    // One decision for both halves: a fix that is declined
                    // is not handed on, or the caller's side would store it.
                    if kept == Persisted::Declined {
                        continue;
                    }
                }
                GroupEvent::GroupJoined {
                    group_id,
                    via_welcome,
                    welcomer,
                    ..
                } => {
                    if self.record_unrecorded_join(rx, group_id, via_welcome, welcomer.as_ref()) {
                        handled.push(via_welcome.clone());
                    }
                }
                GroupEvent::GroupStateChanged {
                    group_id,
                    change:
                        change @ (GroupStateChange::GroupDisbanded
                        | GroupStateChange::GroupReinitialized { .. }),
                    ..
                } => {
                    if matches!(change, GroupStateChange::GroupDisbanded) {
                        self.reconcile_disbanded(group_id);
                    }
                    self.purge(group_id, Ending::ForEveryone);
                }
                // The row of a member this device's own commit removed is
                // deleted by the next directory pass, which would otherwise
                // only demote it.
                GroupEvent::GroupStateChanged {
                    actor: Some(actor),
                    change: GroupStateChange::MemberRemoved { member },
                    ..
                } if actor.as_slice() == own.as_slice() => self
                    .own_removals
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push(hex::encode(member.as_slice())),
                GroupEvent::LocalGroupCopyTerminated {
                    group_id,
                    voluntary: false,
                } => self.purge(group_id, Ending::Removed),
                GroupEvent::LocalGroupCopyRestored { group_id } => self.end_removal(group_id),
                _ => {}
            }
            results.extend(crate::nostr::mls::location_result_from_event(event));
        }
        // Durable before the hold ends: a withdrawal is owed until a
        // withdrawing pass completes, whatever becomes of this process.
        if DirectoryReconcile::for_group_events(events)
            == Some(DirectoryReconcile::RewriteWithdrawing)
        {
            if let Err(e) = self.storage.set_directory_withdrawal_owed(true) {
                log::warn!("a directory withdrawal was not recorded: {}", e.code());
            }
        }
        self.follow_routing_of(rx, events);
        // Only now, with the rows committed.
        crate::nostr::mls::acknowledge_outputs(rx, &self.host, &handled);
        results
    }

    /// Moves the row of each circle `events` name onto the routing the hold
    /// reads for it (O1). A move whose relays could not be entered in the
    /// contamination ledger is not made: the routing reconcile of every
    /// start, burst and sweep makes it again, and no location is sealed for
    /// the circle before it stands ([`Self::seal_location_driven`]).
    fn follow_routing_of(&self, rx: &Receive<'_>, events: &[GroupEvent]) {
        let reads: &dyn RuntimeReads = &**rx;
        let mut followed: Vec<&GroupId> = Vec::new();
        for event in events {
            if matches!(
                event,
                GroupEvent::MessageReceived { .. }
                    | GroupEvent::AppMessageInvalidated { .. }
                    | GroupEvent::TransportObjectResourceRefused { .. }
            ) {
                continue;
            }
            let group = crate::nostr::mls::event_group_id(event);
            if followed.contains(&group) {
                continue;
            }
            followed.push(group);
            // A circle the runtime holds no routing for has none to follow.
            if !matches!(
                reads.app_component(group, NOSTR_ROUTING_COMPONENT_ID),
                Ok(Some(_))
            ) {
                continue;
            }
            // The route first, decided over what the rows hold: a plane's
            // own fold routed the circle with no claim read.
            self.route_against_rows(rx, group);
            if let Err(e) = self.follow_routing_in(reads, group) {
                log::warn!("a circle's row did not follow its routing: {}", e.code());
            }
        }
    }
}

/// A circle as the hold reads it once a batch is applied.
struct BatchCircle {
    /// Its members, hex; `None` when the roster could not be read.
    roster: Option<HashSet<String>>,
    /// Another member's commit removed this device from it, or it ended for
    /// everyone.
    ended: bool,
}

/// How a circle ended for this device by another's hand, which decides what
/// goes with it ([`CircleManager::purge`]).
#[derive(Clone, Copy)]
enum Ending {
    /// Another member removed this device.
    Removed,
    /// It was disbanded, or replaced by a successor, for everyone: its
    /// members stay this device's recent contacts.
    ForEveryone,
}

impl BatchCircle {
    /// Whether a fix `sender` shared is neither kept nor handed on.
    fn declines(&self, sender: &str) -> bool {
        self.ended
            || self
                .roster
                .as_ref()
                .is_some_and(|roster| !roster.contains(sender))
    }
}

/// What [`CircleManager::persist_location`] made of one message.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Persisted {
    /// Its row is written, or it is one Haven keeps no row for: the
    /// account's own echo, a circle with no row, content that is no fix.
    Stored,
    /// Nothing of it is kept and nothing handed on.
    Declined,
    /// Its row could not be written, or its circle's could not be read or
    /// is still owed: the output stays owed.
    NotStored,
}

impl CircleRows for CircleManager {
    fn persist(&self, rx: &mut Receive<'_>, events: &[GroupEvent]) -> Vec<LocationMessageResult> {
        let handed = self.persist_batch(rx, events);
        // A fix a call of this device's own replayed has no plane to stamp
        // its arrival.
        self.note_replayed_fixes(&handed);
        self.note_inbound_group_events(events);
        handed
    }

    fn leave_asked_at(&self, group: &GroupId) -> std::result::Result<Option<u64>, RowsUnread> {
        let asked = self
            .storage
            .leave_intent_at(group)
            .map_err(|_| RowsUnread)?;
        // An instant before the epoch is one no clock that asked could have
        // read: it counts as the epoch, whose bound is long past.
        Ok(asked.map(|secs| secs.max(0).unsigned_abs().saturating_mul(1_000)))
    }

    fn mark_leave(
        &self,
        group: &GroupId,
        at_ms: u64,
        successor: Option<[u8; 32]>,
    ) -> std::result::Result<(), RowsUnread> {
        let successor = successor.map(hex::encode);
        self.storage
            .mark_leave_intent(group, leave_secs(at_ms), successor.as_deref())
            .map_err(|_| RowsUnread)
    }

    fn end_leave(&self, group: &GroupId) -> std::result::Result<(), RowsUnread> {
        self.storage
            .delete_left_circle(group, true)
            .map_err(|_| RowsUnread)?;
        self.host.gate().forget_leave(group);
        // Every routing id the circle held is now no one's: the session's
        // follow stops listening for each.
        self.wake_routing_follow();
        Ok(())
    }

    fn routing_claims(&self) -> std::result::Result<Vec<RoutingClaim>, RowsUnread> {
        let rows = self.storage.routing_id_rows().map_err(|_| RowsUnread)?;
        Ok(self
            .host
            .read_groups(|groups| claims_of(rows, |group| groups.epoch(group).ok())))
    }

    fn recovery_owed(&self) -> bool {
        self.receive.open_recovery_unclaimed() || self.recovery_owed.load(Ordering::Acquire)
    }

    // The row itself, not its claims: a final "no" withdraws the circle's
    // Welcomes, so it is said only of a group no row holds.
    fn names(&self, group: &GroupId) -> std::result::Result<bool, RowsUnread> {
        self.storage
            .get_circle(group)
            .map(|row| row.is_some())
            .map_err(|_| RowsUnread)
    }
}

/// The routing ids `rows` hold: each circle's own (no epoch beside it), and
/// each a prior routing of it used while an epoch that used it is retained
/// (`app-components/nostr-routing-v1.md` 56-62). A circle that has ended on
/// this device claims like any other while its rows are kept: two circles
/// that shared an id stay held until each is left, whichever ended first. A
/// circle whose epoch cannot be read holds every id it ever named: the
/// window cannot be placed, and an id read as free could be given to
/// another circle.
fn claims_of(
    rows: Vec<super::storage_commit_notes::RoutingIdRow>,
    epoch_of: impl Fn(&GroupId) -> Option<u64>,
) -> Vec<RoutingClaim> {
    let retained = routing_retained_epochs();
    rows.into_iter()
        .filter(|(group, _, until_epoch)| {
            until_epoch.is_none_or(|until_epoch| {
                epoch_of(group).is_none_or(|epoch| until_epoch >= epoch.saturating_sub(retained))
            })
        })
        .map(|(group_id, routing_id, _)| RoutingClaim {
            group_id,
            routing_id,
        })
        .collect()
}

// ── The spine's tests: the open, the session reads, the circle rows ─────────
//
// A module of its own, outside `mod tests` below.
#[cfg(test)]
mod spine_tests {
    use futures::FutureExt as _;
    use marmot_session::TransportRoutingPolicy as _;

    use super::*;
    use crate::circle::relay_prefs::RelayType;
    use crate::circle::storage::PriorRouting;
    use crate::circle::types::CircleType;
    use crate::nostr::mls::host_tests::circle_request_at;
    use crate::nostr::mls::{ready_to_publish, StorageConfig, TestOpening, UpgradeMarker};
    use crate::relay::scripted_relay::ScriptedRelay;

    const ROUTING: [u8; 32] = [0x5b; 32];

    fn opened_in(dir: &tempfile::TempDir, keys: &Keys) -> CircleManager {
        CircleManager::new_unencrypted(dir.path(), keys).expect("the manager opens")
    }

    fn opened() -> (CircleManager, Keys, tempfile::TempDir) {
        let dir = tempfile::TempDir::new().expect("a directory");
        let keys = Keys::generate();
        let manager = opened_in(&dir, &keys);
        (manager, keys, dir)
    }

    /// The circle store of `dir`, as a process that is not running holds it.
    fn store_of(dir: &tempfile::TempDir) -> CircleStorage {
        CircleStorage::new(&dir.path().join(CIRCLES_DB_FILENAME), None).expect("the store opens")
    }

    fn row(manager: &CircleManager, group: &GroupId, routing_id: [u8; 32]) {
        manager
            .storage
            .save_circle(&Circle {
                mls_group_id: group.clone(),
                nostr_group_id: routing_id,
                display_name: "Test".to_string(),
                circle_type: CircleType::LocationSharing,
                relays: Vec::new(),
                created_at: 1,
                updated_at: 1,
            })
            .expect("the row is kept");
        manager
            .storage
            .save_membership(&CircleMembership {
                mls_group_id: group.clone(),
                status: MembershipStatus::Accepted,
                inviter_pubkey: None,
                invited_at: 1,
                responded_at: None,
            })
            .expect("the membership is kept");
    }

    /// A circle the session holds, founded on `relay`, with its row.
    async fn founded(manager: &CircleManager, relay: &ScriptedRelay) -> GroupId {
        let on = [TransportEndpoint(relay.url().to_owned())];
        let request = circle_request_at(ROUTING, &on, vec![]);
        let (group, _unread) = manager
            .host()
            .drive()
            .await
            .expect("a hold")
            .create_group(request)
            .await
            .unwrap_or_else(|_| panic!("the circle is created"));
        row(manager, &group, ROUTING);
        group
    }

    /// A row no session group stands behind: its roster and epoch cannot be
    /// read.
    fn unread_circle(manager: &CircleManager, routing_id: [u8; 32]) -> GroupId {
        let group = GroupId::from_slice(&routing_id);
        row(manager, &group, routing_id);
        group
    }

    fn member(byte: u8) -> MemberId {
        MemberId::new(vec![byte; 32])
    }

    /// The hold a batch is persisted in.
    async fn hold(manager: &CircleManager) -> Receive<'_> {
        manager
            .host()
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold")
    }

    fn location_from(group: &GroupId, sender: &MemberId, message: u8) -> GroupEvent {
        let fix = serde_json::to_string(&LocationMessage::new(48.2, 16.3)).expect("a fix");
        let inner = serde_json::json!({
            "kind": crate::nostr::KIND_LOCATION_UPDATE,
            "content": fix,
        });
        GroupEvent::MessageReceived {
            group_id: group.clone(),
            message_id: crate::nostr::mls::types::MessageId::new(vec![message; 32]),
            sender: sender.clone(),
            sender_leaf_index: None,
            epoch: cgka_traits::types::EpochId(0),
            payload: inner.to_string().into_bytes(),
            retention: None,
            authority: None,
            encrypted_media_secret: None,
        }
    }

    fn roster_change(group: &GroupId, change: GroupStateChange) -> GroupEvent {
        GroupEvent::GroupStateChanged {
            group_id: group.clone(),
            epoch: cgka_traits::types::EpochId(1),
            actor: None,
            change,
            origin_commit_id: None,
        }
    }

    /// The senders whose fix is stored under `routing_id`.
    fn stored_senders(manager: &CircleManager, routing_id: &[u8; 32]) -> Vec<String> {
        let mut senders: Vec<String> = manager
            .snapshot_last_known_for_circle(routing_id, chrono::Utc::now().timestamp())
            .expect("the rows are read")
            .into_iter()
            .map(|row| row.sender_pubkey)
            .collect();
        senders.sort();
        senders
    }

    fn locations(results: &[LocationMessageResult]) -> Vec<String> {
        results
            .iter()
            .filter_map(|result| match result {
                LocationMessageResult::Location { sender_pubkey, .. } => {
                    Some(sender_pubkey.clone())
                }
                _ => None,
            })
            .collect()
    }

    fn poison(storage: &Arc<CircleStorage>) {
        let storage = Arc::clone(storage);
        let _ = std::thread::spawn(move || {
            let _held = storage.conn().lock();
            panic!("the test poisons the store's lock");
        })
        .join();
    }

    fn claimed(claims: &[RoutingClaim]) -> Vec<(Vec<u8>, [u8; 32])> {
        let mut claimed: Vec<_> = claims
            .iter()
            .map(|claim| (claim.group_id.as_slice().to_vec(), claim.routing_id))
            .collect();
        claimed.sort();
        claimed
    }

    fn own_endpoints(manager: &CircleManager) -> (Vec<String>, Vec<String>) {
        let routing = manager.host().routing();
        let urls = |endpoints: Vec<TransportEndpoint>| {
            endpoints.into_iter().map(|endpoint| endpoint.0).collect()
        };
        (
            urls(routing.local_inbox_endpoints()),
            urls(routing.key_package_endpoints()),
        )
    }

    fn stored(manager: &CircleManager, relay_type: RelayType) -> Vec<String> {
        manager.list_user_relays(relay_type).expect("the list")
    }

    // ── The open ─────────────────────────────────────────────────────────────

    #[tokio::test]
    async fn the_retired_key_package_hold_row_is_deleted_at_open() {
        const RETIRED: &str = "kp_consumed_hold_since_v1";
        let dir = tempfile::TempDir::new().expect("a directory");
        let held = |storage: &CircleStorage| -> i64 {
            storage
                .conn()
                .lock()
                .expect("the store's lock")
                .query_row(
                    "SELECT COUNT(*) FROM user_settings WHERE key = ?1",
                    [RETIRED],
                    |row| row.get(0),
                )
                .expect("counted")
        };
        let before = store_of(&dir);
        before
            .conn()
            .lock()
            .expect("the store's lock")
            .execute(
                "INSERT INTO user_settings (key, value) VALUES (?1, '1700000000')",
                [RETIRED],
            )
            .expect("an earlier build's row");
        assert_eq!(held(&before), 1, "premise: the row is there");
        drop(before);

        let manager = opened_in(&dir, &Keys::generate());

        assert_eq!(held(&manager.storage), 0);
    }

    /// Security Rule 14: a second manager over the same store is refused
    /// while the first lives, in the fixed sentence a busy session has
    /// always had, and opens once the first is gone.
    #[tokio::test]
    async fn a_second_manager_on_the_same_store_is_refused_as_a_held_session() {
        let (first, keys, dir) = opened();

        let Err(refused) = CircleManager::new_unencrypted(dir.path(), &keys) else {
            panic!("a second session was opened on a held store");
        };

        let CircleError::Mls(said) = &refused else {
            panic!("a held store was not refused as a session error");
        };
        assert_eq!(said, &crate::nostr::NostrError::SessionBusy.to_string());
        drop(first);
        let _second = opened_in(&dir, &keys);
    }

    /// A store another session holds is told apart from every other failed
    /// open, and no cause's sentence carries anything of the store.
    #[test]
    fn a_held_store_is_the_only_failed_open_told_as_a_busy_session() {
        let busy = crate::nostr::NostrError::SessionBusy.to_string();
        let said = |cause| match open_refused(cause) {
            CircleError::Mls(said) => said,
            _ => panic!("a failed open was not a session error"),
        };

        assert_eq!(said(OpenError::SessionHeld), busy);
        for cause in [
            OpenError::StoreUnreadable,
            OpenError::Engine,
            OpenError::Keyring,
        ] {
            assert!(!said(cause).is_empty());
            assert_ne!(said(cause), busy);
        }
        assert_ne!(said(OpenError::Engine), said(OpenError::StoreUnreadable));
        assert_eq!(said(OpenError::Engine), "MDK error");
        assert_eq!(said(OpenError::Keyring), "Storage error");
    }

    /// The session's upgrade marker is the circle store's: the first open
    /// writes it there, and the next reads it and is handed its holds.
    #[tokio::test]
    async fn the_sessions_upgrade_marker_is_kept_in_the_circle_store() {
        let dir = tempfile::TempDir::new().expect("a directory");
        let keys = Keys::generate();
        assert_eq!(store_of(&dir).upgraded(), Some(false), "premise: unmarked");

        let first = opened_in(&dir, &keys);
        assert_eq!(first.storage.upgraded(), Some(true));
        assert_eq!(first.host().session_held(), None);
        drop(first);

        let again = opened_in(&dir, &keys);
        assert_eq!(again.storage.upgraded(), Some(true));
        assert_eq!(again.host().session_held(), None);
        assert!(again.host().drive().await.is_ok());
    }

    #[tokio::test]
    async fn old_welcome_route_rows_are_purged_once_at_open() {
        let dir = tempfile::TempDir::new().expect("a directory");
        let keys = Keys::generate();
        let group = GroupId::from_slice(&[7; 32]);
        let before = store_of(&dir);
        before.plant_old_welcome_route(&group);
        assert_eq!(
            before.old_welcome_routes(&group),
            1,
            "premise: an earlier version's row"
        );
        drop(before);

        let manager = opened_in(&dir, &keys);
        assert_eq!(manager.storage.old_welcome_routes(&group), 0);

        // Once: a row written after the purge is not this purge's to delete.
        manager.storage.plant_old_welcome_route(&group);
        drop(manager);
        assert_eq!(opened_in(&dir, &keys).storage.old_welcome_routes(&group), 1);
    }

    #[tokio::test]
    async fn the_managers_open_timings_are_its_sessions() {
        let (manager, _keys, _dir) = opened();

        assert_eq!(
            manager.session_open_timings(),
            manager.host().open_timings()
        );
    }

    // ── The account's own endpoints ──────────────────────────────────────────

    #[tokio::test]
    async fn the_key_package_endpoints_are_the_stored_nip65_list_after_open() {
        let dir = tempfile::TempDir::new().expect("a directory");
        let keys = Keys::generate();
        let first = opened_in(&dir, &keys);
        first
            .add_user_relay("wss://packages.example", RelayType::KeyPackage)
            .expect("added");
        first
            .add_user_relay("wss://inbox.example", RelayType::Inbox)
            .expect("added");
        drop(first);

        let manager = opened_in(&dir, &keys);

        let (inbox, key_package) = own_endpoints(&manager);
        assert_eq!(key_package, stored(&manager, RelayType::KeyPackage));
        assert_eq!(inbox, stored(&manager, RelayType::Inbox));
        assert!(key_package
            .iter()
            .any(|relay| relay.contains("packages.example")));
        assert!(inbox.iter().any(|relay| relay.contains("inbox.example")));
        assert!(!key_package
            .iter()
            .any(|relay| relay.contains("inbox.example")));
    }

    #[tokio::test]
    async fn an_own_list_write_moves_the_endpoints() {
        let (manager, _keys, _dir) = opened();
        let agree = |after: &str| {
            let (inbox, key_package) = own_endpoints(&manager);
            assert_eq!(
                key_package,
                stored(&manager, RelayType::KeyPackage),
                "{after}"
            );
            assert_eq!(inbox, stored(&manager, RelayType::Inbox), "{after}");
        };

        manager.seed_relay_defaults_if_unseeded().expect("seeded");
        agree("a seed");
        assert!(
            !own_endpoints(&manager).1.is_empty(),
            "premise: a seeded list"
        );

        manager
            .add_user_relay("wss://added.example", RelayType::KeyPackage)
            .expect("added");
        agree("an add");
        assert!(own_endpoints(&manager)
            .1
            .iter()
            .any(|relay| relay.contains("added.example")));

        manager
            .remove_user_relay("wss://added.example", RelayType::KeyPackage)
            .expect("removed");
        agree("a removal");
        assert!(!own_endpoints(&manager)
            .1
            .iter()
            .any(|relay| relay.contains("added.example")));

        manager
            .add_user_relay("wss://inbox-added.example", RelayType::Inbox)
            .expect("added");
        agree("an inbox add");
        manager
            .wipe_and_reset_relay_defaults_for(RelayType::Inbox)
            .expect("wiped");
        agree("a wipe");
        assert!(!own_endpoints(&manager)
            .0
            .iter()
            .any(|relay| relay.contains("inbox-added")));
        manager
            .restore_relay_defaults_for(RelayType::KeyPackage)
            .expect("restored");
        agree("a restore");
    }

    #[tokio::test]
    async fn an_undialable_own_relay_is_not_an_endpoint() {
        let (manager, _keys, _dir) = opened();
        manager
            .add_user_relay("wss://dialable.example", RelayType::KeyPackage)
            .expect("added");
        // A row no current write path would make: plain `ws` to a public host.
        manager
            .storage
            .conn()
            .lock()
            .expect("the store's lock")
            .execute(
                "UPDATE user_relays SET url = 'ws://plain.example' WHERE url LIKE '%dialable%'",
                [],
            )
            .expect("the row is rewritten");
        manager
            .add_user_relay("wss://dialable.example", RelayType::KeyPackage)
            .expect("added");
        assert!(
            stored(&manager, RelayType::KeyPackage)
                .iter()
                .any(|relay| relay.starts_with("ws://plain.example")),
            "premise: the stored list names it"
        );

        manager.refresh_own_endpoints().expect("the lists are read");

        let (_, key_package) = own_endpoints(&manager);
        assert!(key_package
            .iter()
            .any(|relay| relay.contains("dialable.example")));
        assert!(!key_package
            .iter()
            .any(|relay| relay.contains("plain.example")));
        // What the session is told, before its own read filters it again.
        let (_, told) = stored_own_endpoints(&manager.storage).expect("the lists are read");
        assert!(told
            .iter()
            .any(|relay| relay.0.contains("dialable.example")));
        assert!(!told.iter().any(|relay| relay.0.contains("plain.example")));
    }

    /// A list that cannot be read names no relay: nothing stays published
    /// to one the user has since removed.
    #[tokio::test]
    async fn own_lists_that_cannot_be_read_leave_no_endpoint() {
        let (manager, _keys, _dir) = opened();
        manager
            .add_user_relay("wss://packages.example", RelayType::KeyPackage)
            .expect("added");
        assert!(
            !own_endpoints(&manager).1.is_empty(),
            "premise: an endpoint"
        );
        poison(&manager.storage);

        assert!(manager.refresh_own_endpoints().is_err());

        assert_eq!(own_endpoints(&manager), (Vec::new(), Vec::new()));
    }

    /// The session sends on the pool its owner holds: a `KeyPackage` goes to
    /// the stored own relay, and once the held pool is shut down the session
    /// reaches no relay.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_session_transport_client_is_the_drive_pool() {
        let dir = tempfile::TempDir::new().expect("a directory");
        let relays = Arc::new(RelayManager::new());
        let manager = CircleManager::new_with_relays_for_test(
            dir.path(),
            &Keys::generate(),
            Arc::clone(&relays),
            Arc::default(),
        )
        .expect("the manager opens");
        assert!(Arc::ptr_eq(&manager.drive_pool(), &relays));
        let relay = ScriptedRelay::start();
        manager
            .add_user_relay(relay.url(), RelayType::KeyPackage)
            .expect("the own relay is stored");

        let mut drive = manager.host().drive().await.expect("a hold");
        let _pass = ready_to_publish(&drive);
        drive
            .publish_fresh_key_package()
            .await
            .unwrap_or_else(|_| panic!("the KeyPackage is published"));
        let took = relay.published().len();
        assert_eq!(took, 1, "the stored own relay took the KeyPackage");

        relays.publish_client().shutdown().await;
        let _unsent = drive.publish_fresh_key_package().await;
        drop(drive);

        assert_eq!(relay.published().len(), took);
    }

    /// Only a pass that replaced the `KeyPackage` ends the wait for the
    /// invitations held from before a restart, and it is told once.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_pass_that_replaced_the_key_package_ends_the_wait_for_held_invitations() {
        let (manager, _keys, _dir) = opened();
        let relay = ScriptedRelay::start();
        manager
            .add_user_relay(relay.url(), RelayType::KeyPackage)
            .expect("the own relay is stored");
        let wait = |held: bool| {
            manager
                .storage
                .set_held_invitation_outstanding(held)
                .expect("the marker is written");
        };
        let waiting = || manager.held_invitations_outstanding().expect("read");
        wait(true);

        manager.after_maintenance();
        assert!(waiting(), "no pass replaced anything");

        let mut drive = manager.host().drive().await.expect("a hold");
        drop(ready_to_publish(&drive));
        let ran = drive.run_maintenance(manager.receive_state()).await;
        drop(drive);
        assert!(ran.is_ok());
        assert_eq!(relay.published().len(), 1, "premise: a first KeyPackage");
        manager.after_maintenance();
        assert!(!waiting());

        wait(true);
        manager.after_maintenance();
        assert!(waiting(), "one replacement ends one wait");
    }

    /// A pass that made current a `KeyPackage` a Welcome had already consumed
    /// does not end the wait: an invitation held from before a restart may be
    /// another made for that package.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_pass_that_made_a_consumed_key_package_current_does_not_end_the_wait() {
        use cgka_traits::storage::MaintenanceStorage as _;

        let (manager, keys, _dir) = opened();
        let relay = ScriptedRelay::start();
        manager
            .add_user_relay(relay.url(), RelayType::KeyPackage)
            .expect("the own relay is stored");
        manager
            .storage
            .set_held_invitation_outstanding(true)
            .expect("the marker is written");

        // Signed and not sent, then consumed as MDK records it of a Welcome,
        // and tried long enough ago that MDK tries it again at once.
        let relays = [relay.url().to_owned()];
        crate::nostr::mls::build_kp_maintenance_events(manager.host(), &keys, &relays, None, None)
            .await
            .expect("minted");
        let store = manager.host().store();
        let suite = cgka_traits::DEFAULT_CIPHERSUITE_ID;
        let mut record = store
            .key_package_lifecycle(suite)
            .expect("read")
            .expect("a record");
        let unsent = record
            .pending_replacement
            .as_mut()
            .expect("premise: unsent");
        for target in &mut unsent.targets {
            target.last_attempt_at = Some(cgka_traits::Timestamp(1));
        }
        let unsent = unsent.key_package_ref.clone();
        record.record_consumed_key_package(&unsent, cgka_traits::Timestamp(1));
        store
            .put_key_package_lifecycle(suite, &record)
            .expect("planted");

        let mut drive = manager.host().drive().await.expect("a hold");
        let ran = drive.run_maintenance(manager.receive_state()).await;
        drop(drive);
        assert!(ran.is_ok());
        assert_eq!(relay.published().len(), 1, "premise: it was published");
        manager.after_maintenance();
        assert!(manager.held_invitations_outstanding().expect("read"));
    }

    // ── Reads for the screen ─────────────────────────────────────────────────

    #[tokio::test(flavor = "multi_thread")]
    async fn ui_reads_do_not_wait_for_a_hold() {
        let (manager, keys, _dir) = opened();
        let relay = ScriptedRelay::start();
        let group = founded(&manager, &relay).await;
        let own_hex = keys.public_key().to_hex();

        // Taken for the whole test: each read answers while it stands, or
        // the test does not go on.
        let hold = manager.host().drive().await.expect("a hold");

        let circles = manager.get_circles().expect("the list");
        assert_eq!(circles.len(), 1);
        assert_eq!(circles[0].engine_state, CircleEngineState::Live);
        assert_eq!(circles[0].members.len(), 1);
        let circle = manager
            .get_circle(&group)
            .expect("the circle")
            .expect("held");
        assert_eq!(circle.members[0].pubkey, own_hex);
        assert!(circle.members[0].is_admin);
        assert_eq!(manager.get_members(&group).expect("members").len(), 1);
        assert!(manager.group_epoch(&group).is_ok());
        assert!(manager.still_a_member(&group, &own_hex).expect("read"));
        assert_eq!(manager.engine_state(&group), CircleEngineState::Live);
        assert_eq!(manager.disbanded_by(&group), None);
        assert_eq!(
            manager.outgoing_location_expiry_secs(&group).expect("read"),
            228
        );
        let plan = manager
            .plan_leave(&group, &keys.public_key())
            .expect("a plan");
        assert!(matches!(plan, LeavePlan::Abandon));
        assert!(!manager.routing_claims().unwrap_or_default().is_empty());
        drop(hold);
    }

    /// What the session does not hold is told as it always was: no circle,
    /// no member, and a leave that only removes the row.
    #[tokio::test]
    async fn a_circle_the_session_does_not_hold_reads_as_not_found() {
        let (manager, keys, _dir) = opened();
        let group = unread_circle(&manager, ROUTING);

        assert!(matches!(
            manager.group_epoch(&group),
            Err(CircleError::NotFound(_))
        ));
        assert!(matches!(
            manager.outgoing_location_expiry_secs(&group),
            Err(CircleError::NotFound(_))
        ));
        assert_eq!(
            manager
                .still_a_member(&group, &keys.public_key().to_hex())
                .ok(),
            Some(false)
        );
        assert!(manager.get_members(&group).is_err());
        assert_eq!(manager.disbanded_by(&group), None);
        assert_eq!(manager.engine_state(&group), CircleEngineState::Live);
        assert!(matches!(
            manager.plan_leave(&group, &keys.public_key()),
            Ok(LeavePlan::OrphanLocalOnly)
        ));
        let listed = manager.get_circles().expect("the list");
        assert_eq!(listed.len(), 1, "one circle never fails the list");
        assert!(listed[0].members.is_empty());
    }

    // ── The session-held card ────────────────────────────────────────────────

    /// A marker that can neither be read nor written: the open's pass over
    /// the store stays unfinished, and the session hands out no hold.
    struct Unmarked;

    impl UpgradeMarker for Unmarked {
        fn upgraded(&self) -> Option<bool> {
            None
        }

        fn mark_upgraded(&self) -> bool {
            false
        }
    }

    #[tokio::test]
    async fn a_held_session_shows_a_card_for_every_circle_without_a_hold() {
        let dir = tempfile::TempDir::new().expect("a directory");
        let keys = Keys::generate();
        let storage = Arc::new(store_of(&dir));
        let relays = Arc::new(RelayManager::new());
        let host = SessionHost::open_for_test(TestOpening {
            db_path: StorageConfig::new(dir.path()).database_path(),
            key: StorageConfig::test_sqlcipher_key().expect("the test key"),
            keys: &keys,
            client: relays.publish_client().clone(),
            latch: Arc::default(),
            notes: storage.clone(),
            marker: Arc::new(Unmarked),
            wall: Arc::new(marmot_session::SystemWallClock),
            uptime: Arc::new(marmot_session::SystemMonotonicClock::default()),
            entropy: Arc::new(marmot_session::OsEntropy),
            convergence: None,
        })
        .unwrap_or_else(|_| panic!("a pass that did not finish does not fail the open"));
        let manager = CircleManager::over(dir.path(), &keys, storage, relays, Arc::new(host));
        assert!(manager.host().session_held().is_some(), "premise: no hold");
        let circles = [
            unread_circle(&manager, [1; 32]),
            unread_circle(&manager, [2; 32]),
        ];

        // With the session's lock taken: the card waits for nothing.
        let lock = manager.host().reading().await.expect("a runtime");
        for circle in &circles {
            for mode in [DriveMode::Full, DriveMode::FinishOnly] {
                let card = manager
                    .circle_recovery(circle, mode)
                    .now_or_never()
                    .expect("the card waited for the session")
                    .expect("a card");
                assert_eq!(card, Some(RecoveryCause::Quarantined));
            }
        }
        drop(lock);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_session_that_hands_out_holds_reads_each_circles_own_card() {
        let (manager, _keys, _dir) = opened();
        let relay = ScriptedRelay::start();
        let group = founded(&manager, &relay).await;
        assert_eq!(
            manager.host().session_held(),
            None,
            "premise: holds are had"
        );

        let live = manager.circle_recovery(&group, DriveMode::Full).await;
        let unknown = manager
            .circle_recovery(&GroupId::from_slice(&[9; 32]), DriveMode::Full)
            .await;

        assert_eq!(live.expect("a card"), None);
        assert!(matches!(unknown, Err(CircleError::NotFound(_))));
    }

    // ── The circle rows ──────────────────────────────────────────────────────

    #[tokio::test]
    async fn a_leave_asked_twice_keeps_the_earlier_instant() {
        let (manager, _keys, _dir) = opened();
        let rows: &dyn CircleRows = &manager;
        let (leaving, staying) = (GroupId::from_slice(&[1; 32]), GroupId::from_slice(&[2; 32]));
        assert!(matches!(rows.leave_asked_at(&leaving), Ok(None)));

        assert!(rows.mark_leave(&leaving, 5_000, None).is_ok());
        assert!(rows.mark_leave(&leaving, 9_000, None).is_ok());

        assert!(matches!(rows.leave_asked_at(&leaving), Ok(Some(5_000))));
        assert!(matches!(rows.leave_asked_at(&staying), Ok(None)));
    }

    #[tokio::test]
    async fn ending_a_leave_puts_the_circle_on_the_durable_forget_list() {
        let dir = tempfile::TempDir::new().expect("a directory");
        let manager = opened_in(&dir, &Keys::generate());
        let (leaving, staying) = (
            unread_circle(&manager, [1; 32]),
            unread_circle(&manager, [2; 32]),
        );
        let rows: &dyn CircleRows = &manager;
        assert!(rows.mark_leave(&leaving, 5_000, None).is_ok());

        assert!(rows.end_leave(&leaving).is_ok());

        assert!(manager
            .storage
            .get_circle(&leaving)
            .expect("read")
            .is_none());
        assert!(manager
            .storage
            .get_circle(&staying)
            .expect("read")
            .is_some());
        assert!(matches!(rows.leave_asked_at(&leaving), Ok(None)));
        // The session's follow is woken: the left circle's ids are no one's.
        assert!(manager.routing_moved().now_or_never().is_some());
        drop(manager);
        assert_eq!(store_of(&dir).left_groups().expect("the list"), [leaving]);
    }

    #[tokio::test]
    async fn an_unreadable_store_answers_rows_unread_for_every_predicate() {
        let (manager, _keys, _dir) = opened();
        let group = unread_circle(&manager, ROUTING);
        let rows: &dyn CircleRows = &manager;
        assert!(rows.mark_leave(&group, 5_000, None).is_ok());
        assert!(rows.routing_claims().is_ok(), "premise: a store that reads");
        poison(&manager.storage);

        assert!(rows.leave_asked_at(&group).is_err());
        assert!(rows.mark_leave(&group, 6_000, None).is_err());
        assert!(rows.end_leave(&group).is_err());
        assert!(rows.routing_claims().is_err());
        // Nothing is stored, and nothing but the store is consulted.
        let peer = member(0x33);
        let mut rx = hold(&manager).await;
        assert_eq!(
            rows.persist(&mut rx, &[location_from(&group, &peer, 1)])
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn persist_writes_each_location_once() {
        let (manager, keys, _dir) = opened();
        let group = unread_circle(&manager, ROUTING);
        let (peer, own) = (
            member(0x33),
            MemberId::new(keys.public_key().to_bytes().to_vec()),
        );
        let batch = [
            location_from(&group, &peer, 1),
            location_from(&group, &own, 2),
            location_from(&GroupId::from_slice(&[9; 32]), &peer, 3),
        ];
        let peer_hex = hex::encode(peer.as_slice());

        let mut rx = hold(&manager).await;
        let first = manager.persist(&mut rx, &batch);
        let replayed = manager.persist(&mut rx, &batch);
        drop(rx);

        // The peer's fix has one row; this device's own echo and a circle
        // with no row have none.
        assert_eq!(stored_senders(&manager, &ROUTING), [peer_hex]);
        assert_eq!(stored_senders(&manager, &[9; 32]), Vec::<String>::new());
        assert_eq!(locations(&first).len(), 3);
        assert_eq!(locations(&first), locations(&replayed));
    }

    /// A fix is judged against the roster the hold reads, which is the one
    /// its batch leaves: a roster event the batch merely carries admits
    /// nobody, and a fix that is not stored is not handed on either.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_location_is_judged_against_the_roster_its_batch_leaves() {
        let (manager, _keys, _dir) = opened();
        let relay = ScriptedRelay::start();
        let group = founded(&manager, &relay).await;
        let stranger = member(0x31);

        let batch = [
            location_from(&group, &stranger, 1),
            roster_change(
                &group,
                GroupStateChange::MemberAdded {
                    member: stranger.clone(),
                },
            ),
            location_from(&group, &stranger, 2),
        ];
        let mut rx = hold(&manager).await;
        let handed = manager.persist(&mut rx, &batch);
        drop(rx);

        assert_eq!(stored_senders(&manager, &ROUTING), Vec::<String>::new());
        assert_eq!(locations(&handed), Vec::<String>::new());
        // What is not a location is handed on whatever the roster says.
        let others = batch
            .iter()
            .filter(|event| !matches!(event, GroupEvent::MessageReceived { .. }))
            .filter_map(crate::nostr::mls::location_result_from_event)
            .count();
        assert!(others > 0, "premise: the batch holds more than fixes");
        assert_eq!(handed.len(), others);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_routing_claims_are_each_rows_own_id_and_its_prior_ids() {
        let (manager, _keys, _dir) = opened();
        let relay = ScriptedRelay::start();
        let live = founded(&manager, &relay).await;
        let set_aside = unread_circle(&manager, [0x21; 32]);
        let prior = |id: u8, until_epoch| PriorRouting {
            nostr_group_id: [id; 32],
            relays: &[],
            until_epoch,
            oldest_kept: 0,
            written_at: 1,
        };
        manager
            .storage
            .keep_prior_routing(&live, &prior(0x11, 0))
            .expect("kept");
        manager
            .storage
            .keep_prior_routing(&set_aside, &prior(0x22, 0))
            .expect("kept");

        let claims = manager
            .routing_claims()
            .unwrap_or_else(|_| panic!("the rows are read"));

        let of = |group: &GroupId| group.as_slice().to_vec();
        let mut expected = vec![
            (of(&live), ROUTING),
            (of(&live), [0x11; 32]),
            (of(&set_aside), [0x21; 32]),
            (of(&set_aside), [0x22; 32]),
        ];
        expected.sort();
        assert_eq!(claimed(&claims), expected);
    }

    /// A circle that has ended on this device, and one the session set aside
    /// at its open, are read as such, and each still claims every routing id
    /// its rows name.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_ended_circle_is_read_as_ended_and_still_claims_its_routing_ids() {
        use crate::nostr::mls::storage::{
            delete_openmls_group_state_for_test, mark_group_removed_for_test,
            openmls_group_keys_for_test, set_group_unrecoverable_for_test,
        };
        let dir = tempfile::TempDir::new().expect("a directory");
        let keys = Keys::generate();
        let manager = opened_in(&dir, &keys);
        let relay = ScriptedRelay::start();
        let group = founded(&manager, &relay).await;
        manager
            .storage
            .keep_prior_routing(
                &group,
                &PriorRouting {
                    nostr_group_id: [0x11; 32],
                    relays: &[],
                    until_epoch: 0,
                    oldest_kept: 0,
                    written_at: 1,
                },
            )
            .expect("kept");
        let of = group.as_slice().to_vec();
        let both = [(of.clone(), [0x11; 32]), (of, ROUTING)];
        let claims = |manager: &CircleManager| {
            claimed(
                &manager
                    .routing_claims()
                    .unwrap_or_else(|_| panic!("the rows are read")),
            )
        };
        let listed = |manager: &CircleManager| {
            let mut listed = manager.get_circles().expect("the list");
            assert_eq!(listed.len(), 1);
            listed.remove(0)
        };
        assert_eq!(claims(&manager), both, "premise: a live circle's claims");
        assert_eq!(listed(&manager).engine_state, CircleEngineState::Live);
        let db = StorageConfig::new(dir.path()).database_path();
        let key = StorageConfig::test_sqlcipher_key().expect("the test key");
        drop(manager);

        set_group_unrecoverable_for_test(&db, &key, &group, true).expect("halted");
        let manager = opened_in(&dir, &keys);
        assert_eq!(
            manager.engine_state(&group),
            CircleEngineState::Unrecoverable
        );
        assert!(listed(&manager).members.is_empty());
        assert_eq!(claims(&manager), both);
        drop(manager);

        mark_group_removed_for_test(&db, &key, &group).expect("marked");
        let manager = opened_in(&dir, &keys);
        assert_eq!(manager.engine_state(&group), CircleEngineState::Removed);
        assert_eq!(listed(&manager).engine_state, CircleEngineState::Removed);
        assert_eq!(claims(&manager), both);
        drop(manager);

        let state = openmls_group_keys_for_test(&db, &key).expect("the circle's MLS state");
        assert!(delete_openmls_group_state_for_test(&db, &key, &state[0]).expect("deleted") > 0);
        let manager = opened_in(&dir, &keys);
        let set_aside = listed(&manager);
        assert_eq!(set_aside.engine_state, CircleEngineState::Quarantined);
        assert!(set_aside.members.is_empty());
        assert_eq!(claims(&manager), both);
        assert!(matches!(
            manager.plan_leave(&group, &keys.public_key()),
            Ok(LeavePlan::OrphanLocalOnly)
        ));
    }

    /// A prior id is claimed while an epoch that used it is retained, and no
    /// longer; a circle whose epoch cannot be read — one that has ended on
    /// this device among them — claims every id it named, for as long as its
    /// row is kept.
    #[test]
    fn a_prior_routing_id_is_claimed_only_inside_its_window() {
        let retained = routing_retained_epochs();
        let epoch = retained + 10;
        let group = GroupId::from_slice(&[1; 32]);
        let rows = || {
            vec![
                (group.clone(), [0xa0; 32], None),
                (group.clone(), [0xa1; 32], Some(epoch)),
                (group.clone(), [0xa2; 32], Some(epoch - retained)),
                (group.clone(), [0xa3; 32], Some(epoch - retained - 1)),
                (group.clone(), [0xa4; 32], Some(0)),
            ]
        };
        let ids = |claims: Vec<RoutingClaim>| -> Vec<u8> {
            claims.iter().map(|claim| claim.routing_id[0]).collect()
        };

        assert_eq!(ids(claims_of(rows(), |_| Some(epoch))), [0xa0, 0xa1, 0xa2]);
        assert_eq!(
            ids(claims_of(rows(), |_| None)),
            [0xa0, 0xa1, 0xa2, 0xa3, 0xa4]
        );
        // A young circle has retained every epoch it had.
        assert_eq!(
            ids(claims_of(rows(), |_| Some(retained))),
            [0xa0, 0xa1, 0xa2, 0xa3, 0xa4]
        );
    }

    // ── Security Rule 15 ─────────────────────────────────────────────────────

    /// Nothing the open, the own-endpoint path or the circle rows log names
    /// a circle, a routing id, a key or a relay.
    #[tokio::test(flavor = "current_thread")]
    async fn the_open_and_the_own_endpoints_log_no_identifier() {
        let dir = tempfile::TempDir::new().expect("a directory");
        let keys = Keys::generate();
        let planted_group = [0x41_u8; 32];
        let planted_routing = [0x42_u8; 32];
        let before = opened_in(&dir, &keys);
        before
            .add_user_relay("wss://planted-relay.example", RelayType::KeyPackage)
            .expect("added");
        before
            .add_user_relay("wss://planted-inbox.example", RelayType::Inbox)
            .expect("added");
        row(
            &before,
            &GroupId::from_slice(&planted_group),
            planted_routing,
        );
        drop(before);

        let mut refusal = String::new();
        let mut lines = Box::pin(crate::test_log::capture_log_lines(async {
            let manager = opened_in(&dir, &keys);
            let group = GroupId::from_slice(&planted_group);
            let Err(refused) = CircleManager::new_unencrypted(dir.path(), &keys) else {
                panic!("a second session was opened on a held store");
            };
            refusal = format!("{refused} / {refused:?}");
            manager
                .add_user_relay("wss://planted-added.example", RelayType::KeyPackage)
                .expect("added");
            let mut rx = hold(&manager).await;
            let _ = manager.persist(&mut rx, &[location_from(&group, &member(0x43), 1)]);
            drop(rx);
            let _ = manager.routing_claims();
            let _ = manager.circle_recovery(&group, DriveMode::FinishOnly).await;
            poison(&manager.storage);
            assert!(manager.refresh_own_endpoints().is_err());
            manager.relay_list_edited(RelayType::Inbox, None);
            let mut rx = hold(&manager).await;
            let _ = manager.persist(&mut rx, &[location_from(&group, &member(0x43), 2)]);
            drop(rx);
            assert!(manager.mark_leave(&group, 1, None).is_err());
        }))
        .await;
        // What a refused open says of itself is held to the same rule.
        lines.push(refusal);

        assert!(
            lines
                .iter()
                .any(|line| line.contains("own relays were not read")),
            "premise: the failed read was logged"
        );
        let own = keys.public_key();
        let forbidden = [
            hex::encode(planted_group)[..8].to_owned(),
            hex::encode(planted_routing)[..8].to_owned(),
            hex::encode([0x43_u8; 32])[..8].to_owned(),
            own.to_hex()[..8].to_owned(),
            "planted".to_owned(),
            "wss://".to_owned(),
            "npub1".to_owned(),
            dir.path().to_string_lossy().into_owned(),
        ];
        for line in &lines {
            for planted in &forbidden {
                assert!(
                    !line.contains(planted.as_str()),
                    "a line named an identifier"
                );
            }
        }
    }
}

#[cfg(test)]
mod send_tests {
    use std::sync::atomic::{AtomicI64, AtomicUsize};

    use cgka_engine::ManualConvergenceClock;
    use cgka_traits::engine::SendIntent;
    use cgka_traits::storage::MaintenanceStorage as _;
    use cgka_traits::{SystemWallClock, Timestamp, TransportDeliveryPlane, WallClock};
    use marmot_session::TransportRoutingPolicy as _;

    use super::*;
    use crate::circle::relay_prefs::RelayType;
    use crate::circle::types::CircleType;
    use crate::nostr::mls::epoch_stall::EPOCH_STALL_BACKFILL_THRESHOLD;
    use crate::nostr::mls::host_tests::circle_request_at;
    use crate::nostr::mls::types::{IngestOutcome, WelcomeAcceptance};
    use crate::nostr::mls::{accept_welcome, build_kp_maintenance_events, ingest, ScreenedIngest};
    use crate::relay::fanout::{
        welcome_states, EvolutionStatus, LocationPublish, LocationSeal, WelcomeState,
        LEAVE_BOUND_MS,
    };
    use crate::relay::maintenance::{
        key_package_from_event, KpMaintenanceAction, OwnCell, OwnHold,
    };
    use crate::relay::scripted_relay::{Frame, ScriptedRelay, Verdict};
    use crate::relay::VerifiedEvent;

    const ROUTING: [u8; 32] = [0x6d; 32];
    const NOW_MS: u64 = 1_900_000_000_000;

    struct Device {
        manager: CircleManager,
        keys: Keys,
        dir: tempfile::TempDir,
    }

    fn device() -> Device {
        let dir = tempfile::tempdir().expect("a directory");
        let keys = Keys::generate();
        let manager = CircleManager::new_unencrypted(dir.path(), &keys).expect("a manager");
        Device { manager, keys, dir }
    }

    /// The same account in a new process: the session and the rows reopened.
    fn restarted(device: Device) -> Device {
        let Device { manager, keys, dir } = device;
        drop(manager);
        let manager = CircleManager::new_unencrypted(dir.path(), &keys).expect("reopened");
        Device { manager, keys, dir }
    }

    fn endpoint(relay: &ScriptedRelay) -> TransportEndpoint {
        TransportEndpoint(relay.url().to_owned())
    }

    /// `device` as someone may invite it, listing `inbox` as its inbox.
    async fn invitable(device: &Device, inbox: &[&str]) -> MemberKeyPackage {
        let relays: Vec<String> = inbox.iter().map(|&relay| relay.to_owned()).collect();
        let minted = build_kp_maintenance_events(
            device.manager.host(),
            &device.keys,
            &["wss://packages.example.com".to_owned()],
            None,
            None,
        )
        .await
        .expect("a key package");
        MemberKeyPackage {
            key_package_event: minted.event,
            inbox_relays: relays,
            nip65_relays: vec![],
            nip65_write_relays: vec![],
        }
    }

    async fn package_of(device: &Device) -> KeyPackage {
        let member = invitable(device, &["wss://inbox.example.com"]).await;
        key_package_from_event(&member.key_package_event).expect("a package")
    }

    fn row(manager: &CircleManager, group: &GroupId, routing_id: [u8; 32]) {
        let circle = Circle {
            mls_group_id: group.clone(),
            nostr_group_id: routing_id,
            display_name: "Test".to_owned(),
            circle_type: CircleType::LocationSharing,
            relays: Vec::new(),
            created_at: 1,
            updated_at: 1,
        };
        let membership = CircleMembership {
            mls_group_id: group.clone(),
            status: MembershipStatus::Accepted,
            inviter_pubkey: None,
            invited_at: 1,
            responded_at: Some(1),
        };
        manager
            .storage
            .record_joined_circle(&circle, &membership, &[])
            .expect("the row is kept");
    }

    /// A circle founded straight on the session with `members`, routed on
    /// `relay`, and its row.
    async fn founded(
        manager: &CircleManager,
        relay: &ScriptedRelay,
        members: Vec<KeyPackage>,
    ) -> GroupId {
        let request = circle_request_at(ROUTING, &[endpoint(relay)], members);
        let mut d = manager.host().drive().await.expect("a hold");
        let (group, _unread) = d
            .create_group(request)
            .await
            .unwrap_or_else(|_| panic!("the circle is created"));
        row(manager, &group, ROUTING);
        crate::relay::fanout::reroute(&**d, manager.host(), &[], &group);
        drop(d);
        group
    }

    /// Every insert into `table` fails from here on.
    fn fail_writes_to(manager: &CircleManager, table: &str) {
        manager
            .storage
            .conn()
            .lock()
            .expect("the store")
            .execute_batch(&format!(
                "CREATE TRIGGER refuse_{table} BEFORE INSERT ON {table} \
                 BEGIN SELECT RAISE(ABORT, 'refused'); END;"
            ))
            .expect("the trigger");
    }

    fn allow_writes_to(manager: &CircleManager, table: &str) {
        manager
            .storage
            .conn()
            .lock()
            .expect("the store")
            .execute_batch(&format!("DROP TRIGGER refuse_{table};"))
            .expect("the trigger is dropped");
    }

    fn poison(storage: &Arc<CircleStorage>) {
        let storage = Arc::clone(storage);
        let _ = std::thread::spawn(move || {
            let _held = storage.conn().lock();
            panic!("the test poisons the store's lock");
        })
        .join();
    }

    // The method's path is not general over the reads' borrow.
    #[allow(clippy::redundant_closure_for_method_calls)]
    fn live(manager: &CircleManager) -> Vec<GroupId> {
        manager.host().read_groups(|groups| groups.live_group_ids())
    }

    fn rows(manager: &CircleManager) -> usize {
        manager.storage.get_all_circles().expect("the rows").len()
    }

    fn of_kind(relay: &ScriptedRelay, kind: Kind) -> usize {
        relay
            .published()
            .iter()
            .filter(|event| event.kind == kind)
            .count()
    }

    fn commits_on(relay: &ScriptedRelay) -> usize {
        of_kind(relay, Kind::MlsGroupMessage)
    }

    fn ledger(manager: &CircleManager) -> Vec<String> {
        manager
            .storage
            .list_contaminated_relays()
            .expect("the ledger")
    }

    fn routed(manager: &CircleManager, group: &GroupId) -> bool {
        manager
            .host()
            .routing()
            .group_subscriptions()
            .iter()
            .any(|held| held.group_id == *group)
    }

    fn epoch(manager: &CircleManager, group: &GroupId) -> u64 {
        manager
            .host()
            .read_groups(|groups| groups.epoch(group))
            .expect("the epoch")
    }

    fn config(relays: &[&str]) -> CircleConfig {
        CircleConfig::new("Family").with_relays(relays.iter().map(|&relay| relay.to_owned()))
    }

    // ---------- Create ----------

    #[tokio::test(flavor = "multi_thread")]
    async fn two_creates_draw_different_routing_ids_and_neither_is_the_mls_group_id() {
        let alice = device();
        let relays = config(&["wss://circle.example.com"]);
        let mut made = Vec::new();
        for _ in 0..2 {
            let created = alice
                .manager
                .create_circle_driven(&[], &relays)
                .await
                .expect("created");
            made.push(created.circle);
        }
        assert_ne!(made[0].nostr_group_id, made[1].nostr_group_id);
        for circle in &made {
            assert_ne!(
                circle.nostr_group_id.as_slice(),
                circle.mls_group_id.as_slice()
            );
            let (engine_id, engine_relays) = alice
                .manager
                .host()
                .read_groups(|groups| groups.group_routing(&circle.mls_group_id))
                .expect("the routing");
            assert_eq!(
                engine_id, circle.nostr_group_id,
                "the row holds the engine's id"
            );
            assert_eq!(engine_relays, ["wss://circle.example.com"]);
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_create_names_its_creator_admin() {
        let alice = device();
        let created = alice
            .manager
            .create_circle_driven(&[], &config(&["wss://circle.example.com"]))
            .await
            .expect("created");
        let admins = alice
            .manager
            .host()
            .read_groups(|groups| groups.admin_pubkeys(&created.circle.mls_group_id))
            .expect("the admins");
        assert_eq!(admins, [alice.keys.public_key().to_bytes()]);
    }

    /// `relay` named beside one Haven may use, first and last.
    fn beside_a_usable_one(relay: &str) -> [[&str; 2]; 2] {
        let usable = "wss://circle.example.com";
        [[relay, usable], [usable, relay]]
    }

    /// Haven founds no circle on `relays`: the create is refused, typed, and
    /// leaves no group, no row and no relay in the contamination ledger. The
    /// text the refusal carries.
    async fn refused_a_circle_on(relays: &[&str]) -> String {
        let alice = device();
        let recorded = ledger(&alice.manager);
        let refused = alice
            .manager
            .create_circle_driven(&[], &config(relays))
            .await;
        let Err(refused) = refused else {
            panic!("a circle was founded on a relay Haven may not name to its members");
        };
        let CircleError::Mls(said) = refused else {
            panic!("refused for another reason");
        };
        assert!(live(&alice.manager).is_empty(), "a group was left");
        assert_eq!(rows(&alice.manager), 0, "a row was left");
        assert!(
            ledger(&alice.manager) == recorded,
            "a relay the circle was never routed on was recorded"
        );
        said
    }

    /// Whether `said` names one of `relays`.
    fn names_a_relay(said: &str, relays: &[&str]) -> bool {
        said.contains("://")
            || relays.iter().any(|relay| {
                let (_, host) = relay.split_once(':').expect("a scheme");
                said.contains(host.trim_matches(['/', '[', ']']))
            })
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_circle_is_never_created_on_a_plaintext_relay() {
        for relay in [
            "ws://plain.example",
            "WS://plain.example",
            "ws:plain.example",
        ] {
            for relays in beside_a_usable_one(relay) {
                let said = refused_a_circle_on(&relays).await;
                assert!(!names_a_relay(&said, &relays), "the refusal names a relay");
            }
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_circle_is_never_created_on_a_relay_with_a_non_public_host() {
        for relay in [
            "wss://127.0.0.1",
            "wss://10.0.0.1",
            "wss://192.168.1.1",
            "wss://169.254.169.254",
            "wss://[fe80::1]",
            "wss://[::1]",
            "wss://localhost",
        ] {
            for relays in beside_a_usable_one(relay) {
                let said = refused_a_circle_on(&relays).await;
                assert!(!names_a_relay(&said, &relays), "the refusal names a relay");
            }
        }
    }

    async fn declared_retention(manager: &CircleManager, group: &GroupId) -> Option<Vec<u8>> {
        manager
            .host()
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold")
            .app_component(group, GROUP_MESSAGE_RETENTION_COMPONENT_ID)
            .expect("the components")
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_created_circle_declares_the_location_retention() {
        let alice = device();
        let relays = config(&["wss://circle.example.com"]);
        let created = alice
            .manager
            .create_circle_driven(&[], &relays)
            .await
            .expect("created");
        assert_eq!(
            declared_retention(&alice.manager, &created.circle.mls_group_id).await,
            Some(LOCATION_MESSAGE_RETENTION_SECS.to_be_bytes().to_vec())
        );

        let bare = alice
            .manager
            .create_circle_declaring_retention(vec![], &relays, None)
            .await
            .expect("created");
        assert_eq!(
            declared_retention(&alice.manager, &bare.circle.mls_group_id).await,
            None,
            "the seam founds a circle that declares none"
        );
    }

    /// The row is the create's own: its ids, name, type and relays, with an
    /// accepted membership, and the invitee's Welcome reaches their inbox.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_created_circles_row_is_written_from_the_create_outcome() {
        let (alice, bob) = (device(), device());
        let inbox = ScriptedRelay::start();
        let member = invitable(&bob, &["wss://inbox.example.com"]).await;
        let inboxes = vec![(member_id(&bob.keys.public_key()), vec![endpoint(&inbox)])];

        let created = alice
            .manager
            .create_with(
                &[member],
                &config(&["wss://circle.example.com"]),
                inboxes,
                Some(LOCATION_MESSAGE_RETENTION_SECS),
            )
            .await
            .expect("created");

        let stored = alice
            .manager
            .storage
            .get_circle(&created.outcome.group_id)
            .expect("the rows")
            .expect("the row");
        assert_eq!(stored.mls_group_id, created.circle.mls_group_id);
        assert_eq!(stored.display_name, "Family");
        assert_eq!(stored.circle_type, CircleType::LocationSharing);
        assert_eq!(stored.relays, ["wss://circle.example.com"]);
        let membership = alice
            .manager
            .storage
            .get_membership(&stored.mls_group_id)
            .expect("the rows")
            .expect("the membership");
        assert_eq!(membership.status, MembershipStatus::Accepted);
        assert_eq!(created.outcome.welcomes_total, 1);
        assert_eq!(created.outcome.welcomes_sent, 1);
        assert_eq!(of_kind(&inbox, Kind::GiftWrap), 1);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn welcome_cascade_relays_are_recorded_as_contaminated() {
        let (alice, bob) = (device(), device());
        let inbox = ScriptedRelay::start();
        let member = invitable(&bob, &["wss://inbox.example.com"]).await;
        let inboxes = vec![(member_id(&bob.keys.public_key()), vec![endpoint(&inbox)])];
        let before = ledger(&alice.manager);
        assert!(!before.contains(&inbox.url().to_owned()), "premise");

        alice
            .manager
            .create_with(
                &[member],
                &config(&["wss://circle.example.com"]),
                inboxes,
                None,
            )
            .await
            .expect("created");

        let recorded = ledger(&alice.manager);
        assert!(recorded.contains(&"wss://circle.example.com".to_owned()));
        assert!(recorded.contains(&inbox.url().to_owned()));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_failed_ledger_write_creates_nothing_and_sends_nothing() {
        let (alice, bob) = (device(), device());
        let inbox = ScriptedRelay::start();
        let member = invitable(&bob, &["wss://inbox.example.com"]).await;
        let inboxes = vec![(member_id(&bob.keys.public_key()), vec![endpoint(&inbox)])];
        fail_writes_to(&alice.manager, "contaminated_relays");

        let refused = alice
            .manager
            .create_with(
                &[member],
                &config(&["wss://circle.example.com"]),
                inboxes,
                None,
            )
            .await;

        assert!(refused.is_err());
        assert_eq!(rows(&alice.manager), 0);
        assert!(live(&alice.manager).is_empty());
        assert!(inbox.published().is_empty());
    }

    /// The circle's row is one transaction: a write that fails after the
    /// circle's own row went in leaves no row, no group and no Welcome.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_row_write_that_fails_part_way_creates_nothing_and_sends_nothing() {
        let (alice, bob) = (device(), device());
        let inbox = ScriptedRelay::start();
        let member = invitable(&bob, &["wss://inbox.example.com"]).await;
        let inboxes = vec![(member_id(&bob.keys.public_key()), vec![endpoint(&inbox)])];
        fail_writes_to(&alice.manager, "circle_memberships");

        let refused = alice
            .manager
            .create_with(
                &[member],
                &config(&["wss://circle.example.com"]),
                inboxes,
                None,
            )
            .await;

        assert!(refused.is_err());
        let kept: i64 = alice
            .manager
            .storage
            .conn()
            .lock()
            .expect("the store")
            .query_row("SELECT COUNT(*) FROM circles", [], |row| row.get(0))
            .expect("counted");
        assert_eq!(kept, 0, "the circle's own row went with the failed write");
        assert!(live(&alice.manager).is_empty());
        assert!(inbox.published().is_empty());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn add_members_with_welcomes_fails_closed_with_no_relays() {
        let (alice, bob) = (device(), device());
        let relay = ScriptedRelay::start();
        let group = founded(&alice.manager, &relay, vec![]).await;
        let before = epoch(&alice.manager, &group);
        let member = invitable(&bob, &[]).await;

        let added = alice
            .manager
            .add_members_driven(&group, std::slice::from_ref(&member))
            .await;
        assert!(matches!(added, Err(CircleError::MissingWelcomeRelays)));
        let created = alice
            .manager
            .create_circle_driven(&[member], &config(&["wss://circle.example.com"]))
            .await;
        assert!(matches!(created, Err(CircleError::MissingWelcomeRelays)));

        assert_eq!(epoch(&alice.manager, &group), before);
        assert_eq!(commits_on(&relay), 0);
        assert_eq!(rows(&alice.manager), 1);
        assert_eq!(live(&alice.manager), [group]);
    }

    // ---------- Changes ----------

    #[tokio::test(flavor = "multi_thread")]
    async fn an_added_members_inbox_is_recorded_before_the_add_is_staged() {
        let (alice, bob) = (device(), device());
        let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
        let group = founded(&alice.manager, &relay, vec![]).await;
        let invitee = || async {
            vec![(
                member_id(&bob.keys.public_key()),
                package_of(&bob).await,
                vec![endpoint(&inbox)],
            )]
        };

        fail_writes_to(&alice.manager, "contaminated_relays");
        let refused = alice.manager.add_with(&group, invitee().await).await;
        assert!(refused.is_err());
        assert_eq!(commits_on(&relay), 0, "nothing was staged");
        assert!(inbox.published().is_empty());

        allow_writes_to(&alice.manager, "contaminated_relays");
        let made = alice
            .manager
            .add_with(&group, invitee().await)
            .await
            .expect("added");
        assert!(matches!(made.status, EvolutionStatus::Confirmed));
        assert!(ledger(&alice.manager).contains(&inbox.url().to_owned()));
        assert_eq!(commits_on(&relay), 1);
        assert_eq!(of_kind(&inbox, Kind::GiftWrap), 1);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_relay_change_is_recorded_before_it_is_staged_and_the_row_follows_it() {
        let alice = device();
        let relay = ScriptedRelay::start();
        let group = founded(&alice.manager, &relay, vec![]).await;
        let next = ["wss://next.example.com".to_owned()];

        fail_writes_to(&alice.manager, "contaminated_relays");
        let refused = alice
            .manager
            .update_circle_relays_driven(&group, &next)
            .await;
        assert!(refused.is_err());
        assert_eq!(commits_on(&relay), 0, "nothing was staged");

        allow_writes_to(&alice.manager, "contaminated_relays");
        let made = alice
            .manager
            .update_circle_relays_driven(&group, &next)
            .await
            .expect("changed");
        assert!(matches!(made.status, EvolutionStatus::Confirmed));
        assert_eq!(commits_on(&relay), 1);
        assert!(ledger(&alice.manager).contains(&next[0]));
        let stored = alice
            .manager
            .storage
            .get_circle(&group)
            .expect("the rows")
            .expect("the row");
        assert_eq!(stored.relays, next);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn removing_a_member_deletes_their_row_before_the_commit_is_published() {
        let (alice, bob) = (device(), device());
        let relay = ScriptedRelay::start();
        let group = founded(&alice.manager, &relay, vec![package_of(&bob).await]).await;
        let bob_hex = bob.keys.public_key().to_hex();
        let today = chrono::Utc::now().timestamp();
        alice
            .manager
            .storage
            .sync_co_members(std::slice::from_ref(&bob_hex), today)
            .expect("a directory row");
        let listed = |storage: &CircleStorage| {
            storage
                .ranked_directory_members(today)
                .expect("the directory")
                .iter()
                .any(|entry| entry.pubkey_hex == bob_hex)
        };
        assert!(listed(&alice.manager.storage), "premise");
        // What the directory held each time the relay was sent a commit.
        let seen = Arc::new(AtomicUsize::new(0));
        let (storage, at_publish, watched) = (
            Arc::clone(&alice.manager.storage),
            Arc::clone(&seen),
            bob_hex.clone(),
        );
        relay.on_publish(move |event| {
            let held = storage
                .ranked_directory_members(today)
                .is_ok_and(|rows| rows.iter().any(|entry| entry.pubkey_hex == watched));
            if event.kind == Kind::MlsGroupMessage && held {
                at_publish.fetch_add(1, Ordering::SeqCst);
            }
            Verdict::Keep
        });

        let made = alice
            .manager
            .remove_members_driven(&group, std::slice::from_ref(&bob_hex))
            .await
            .expect("removed");

        assert!(matches!(made.status, EvolutionStatus::Confirmed));
        assert_eq!(commits_on(&relay), 1, "premise: the removal was published");
        assert_eq!(seen.load(Ordering::SeqCst), 0, "the row was gone first");
        assert!(!listed(&alice.manager.storage));
    }

    // ---------- Leave ----------

    #[tokio::test(flavor = "multi_thread")]
    async fn a_forgotten_circle_has_no_route_in_the_same_hold() {
        let alice = device();
        let relay = ScriptedRelay::start();
        let group = founded(&alice.manager, &relay, vec![]).await;
        let mut d = alice.manager.host().drive().await.expect("a hold");
        assert!(
            routed(&alice.manager, &group),
            "premise: the circle is routed"
        );

        let outcome = alice
            .manager
            .leave_in(&mut d, &group, NOW_MS)
            .await
            .expect("left");

        assert_eq!(outcome.status, LeaveStatus::Completed);
        assert!(
            !routed(&alice.manager, &group),
            "unrouted before the hold ends"
        );
        assert!(
            d.group_record(&group).is_err(),
            "the MLS state is forgotten"
        );
        drop(d);
        assert_eq!(rows(&alice.manager), 0);
        assert!(alice
            .manager
            .storage
            .left_groups()
            .expect("the list")
            .is_empty());
    }

    /// A group kept because an invitation may be held from its roster is
    /// asked about again at every foreground drive, and forgotten by the
    /// first that finds nothing held.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_left_group_kept_for_a_held_invitation_is_forgotten_at_the_next_foreground_drive() {
        let alice = device();
        let relay = ScriptedRelay::start();
        let group = founded(&alice.manager, &relay, vec![]).await;
        alice
            .manager
            .storage
            .set_held_invitation_outstanding(true)
            .expect("marked");
        alice
            .manager
            .held_polled_back
            .store(false, Ordering::Release);

        let outcome = alice
            .manager
            .leave_circle_driven(&group, NOW_MS)
            .await
            .expect("left");
        assert_eq!(outcome.status, LeaveStatus::Completed);
        assert_eq!(
            live(&alice.manager),
            std::slice::from_ref(&group),
            "kept while one may be held"
        );
        assert_eq!(
            alice.manager.storage.left_groups().expect("the list"),
            [group]
        );

        alice
            .manager
            .storage
            .set_held_invitation_outstanding(false)
            .expect("cleared");
        let _drive = alice
            .manager
            .drive_foreground(NOW_MS)
            .await
            .expect("driven");
        assert!(live(&alice.manager).is_empty());
        assert!(alice
            .manager
            .storage
            .left_groups()
            .expect("the list")
            .is_empty());
    }

    /// A group the session held at its open that no row names is forgotten
    /// by the first foreground drive, and one a row names is kept.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_group_no_row_names_is_forgotten_by_the_first_foreground_drive() {
        let alice = device();
        let relay = ScriptedRelay::start();
        let named = founded(&alice.manager, &relay, vec![]).await;
        let request = circle_request_at([0x7e; 32], &[endpoint(&relay)], vec![]);
        let (orphan, _unread) = alice
            .manager
            .host()
            .drive()
            .await
            .expect("a hold")
            .create_group(request)
            .await
            .unwrap_or_else(|_| panic!("the group is created"));
        let alice = restarted(alice);
        let mut held = live(&alice.manager);
        held.sort_by(|a, b| a.as_slice().cmp(b.as_slice()));
        let mut both = vec![named.clone(), orphan];
        both.sort_by(|a, b| a.as_slice().cmp(b.as_slice()));
        assert_eq!(held, both, "premise: the session opened with both");

        let _drive = alice
            .manager
            .drive_foreground(NOW_MS)
            .await
            .expect("driven");

        assert_eq!(live(&alice.manager), [named]);
    }

    /// A sole admin's leave hands the circle over first. While no relay has
    /// taken the hand-over the leave stands marked beside its successor, and
    /// MDK is not asked for it: after a restart the next foreground drive
    /// hands the circle to the same successor and asks to leave it, with
    /// nobody asking again.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_sole_admins_leave_is_carried_on_after_a_restart_in_the_middle() {
        let (alice, bob) = (device(), device());
        let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
        let bob_id = member_id(&bob.keys.public_key());
        let routing = alice.manager.host().routing();
        routing.set_inbox(bob_id.clone(), vec![endpoint(&inbox)]);
        let group = founded(&alice.manager, &relay, vec![package_of(&bob).await]).await;
        relay.on_publish(|event| {
            if event.kind == Kind::MlsGroupMessage {
                Verdict::Refuse("blocked: not now".to_owned())
            } else {
                Verdict::Keep
            }
        });

        let asked = alice
            .manager
            .leave_circle_driven(&group, NOW_MS)
            .await
            .expect("asked");
        assert_eq!(asked.status, LeaveStatus::Pending);
        assert!(alice
            .manager
            .storage
            .has_leave_intent(&group)
            .expect("read"));
        assert_eq!(
            alice.manager.kept_successor(&group).expect("read"),
            Some(bob.keys.public_key()),
            "premise: the hand-over is unmade"
        );

        let (alice, window) = restarted_a_minute_on(alice);
        alice
            .manager
            .host()
            .routing()
            .set_inbox(bob_id, vec![endpoint(&inbox)]);
        relay.on_publish(|_| Verdict::Keep);
        let _drive = alice
            .manager
            .drive_foreground(NOW_MS)
            .await
            .expect("driven");

        let admins = alice
            .manager
            .host()
            .read_groups(|groups| groups.admin_pubkeys(&group))
            .expect("the admins");
        assert!(
            admins.contains(&bob.keys.public_key().to_bytes()),
            "the circle was handed to the successor"
        );
        assert!(alice
            .manager
            .storage
            .has_leave_intent(&group)
            .expect("read"));
        assert_eq!(alice.manager.kept_successor(&group).expect("read"), None);

        // Nobody commits the removal: the leave ends at its bound.
        window.advance_ms(60_000);
        let drive = driven_at(&alice.manager, NOW_MS + LEAVE_BOUND_MS).await;
        assert_eq!(drive.left.len(), 1);
        assert_eq!(rows(&alice.manager), 0);
        assert!(live(&alice.manager).is_empty());
    }

    // ---------- Locations ----------

    /// The floor a rotated routing id is asked from is the oldest transport
    /// instant the engine keeps of the circle's retained epochs, and none
    /// when it keeps nothing from them.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_rotations_cursor_floor_is_the_oldest_kept_epochs_transport_time() {
        let alice = device();
        let relay = ScriptedRelay::start();
        let group = founded(&alice.manager, &relay, vec![]).await;
        let store = alice.manager.host().store();
        assert_eq!(
            oldest_kept_transport_secs(store, &group, 0),
            None,
            "premise"
        );
        let began = now_secs();
        let next = ["wss://next.example.com".to_owned()];
        let made = alice
            .manager
            .update_circle_relays_driven(&group, &next)
            .await
            .expect("changed");
        assert!(matches!(made.status, EvolutionStatus::Confirmed));
        let ended = now_secs();

        let floor = oldest_kept_transport_secs(store, &group, 0).expect("a kept message");
        assert!((began..=ended).contains(&floor));
        let later = epoch(&alice.manager, &group) + 1;
        assert_eq!(oldest_kept_transport_secs(store, &group, later), None);
    }

    /// The floor is the oldest instant of every kept row or none at all: one
    /// row that does not decode, wherever it is listed, may be older than all
    /// the rest, so it leaves the rotated id to the stream's cold start.
    #[tokio::test(flavor = "multi_thread")]
    async fn one_kept_row_that_does_not_decode_leaves_a_rotation_no_cursor_floor() {
        use cgka_traits::message::MessageRecord;
        use cgka_traits::{TransportEnvelope, TransportMessage, TransportSource};

        let sent_at = |secs: u64| {
            StoredMessagePayload::raw_transport(TransportMessage {
                id: MessageId::new(vec![1; 32]),
                payload: vec![7; 64],
                timestamp: Timestamp(secs),
                causal_deps: vec![],
                source: TransportSource("nostr".to_owned()),
                envelope: TransportEnvelope::GroupMessage {
                    transport_group_id: ROUTING.to_vec(),
                },
            })
            .encode()
            .expect("encodes")
        };
        for unread_at in [None, Some(0), Some(1), Some(2)] {
            let alice = device();
            let relay = ScriptedRelay::start();
            let group = founded(&alice.manager, &relay, vec![]).await;
            let store = alice.manager.host().store();
            let mut kept = vec![sent_at(2_000), sent_at(1_000)];
            if let Some(at) = unread_at {
                kept.insert(at, b"not a payload".to_vec());
            }
            for (id, payload) in (1..).zip(kept) {
                store
                    .put_message(&MessageRecord {
                        id: MessageId::new(vec![id; 32]),
                        group_id: group.clone(),
                        epoch: EpochId(0),
                        state: MessageState::Processed,
                        payload,
                        deferred_peel: None,
                    })
                    .expect("the row is kept");
            }
            assert_eq!(
                oldest_kept_transport_secs(store, &group, 0),
                unread_at.is_none().then_some(1_000),
                "the floor with the unread row at {unread_at:?}"
            );
        }
    }

    // ---------- The rows ----------

    #[tokio::test(flavor = "multi_thread")]
    async fn the_rows_name_a_circle_active_leaving_or_ended_and_no_other() {
        let alice = device();
        let relay = ScriptedRelay::start();
        let active = founded(&alice.manager, &relay, vec![]).await;
        let leaving = GroupId::from_slice(&[0x11; 32]);
        row(&alice.manager, &leaving, [0x11; 32]);
        alice
            .manager
            .storage
            .mark_leave_intent(&leaving, 1, None)
            .expect("marked");
        // A row whose group the session no longer holds live, as a disbanded
        // circle's is.
        let ended = GroupId::from_slice(&[0x12; 32]);
        row(&alice.manager, &ended, [0x12; 32]);

        for group in [&active, &leaving, &ended] {
            assert_eq!(alice.manager.names(group).ok(), Some(true));
        }
        let unknown = GroupId::from_slice(&[0x13; 32]);
        assert_eq!(alice.manager.names(&unknown).ok(), Some(false));

        poison(&alice.manager.storage);
        assert!(alice.manager.names(&active).is_err());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_disbanded_circles_owed_notes_are_cleared_each_time_it_is_reconciled() {
        let alice = device();
        let relay = ScriptedRelay::start();
        let group = founded(&alice.manager, &relay, vec![]).await;
        let notes = alice.manager.host().notes();
        assert!(notes.note(&group, ChangeNote::WelcomeOwed));
        assert!(notes.note(&group, ChangeNote::ReinviteOwed));
        assert!(notes.note(&group, ChangeNote::ChangeUndone));

        for _ in 0..2 {
            alice.manager.reconcile_disbanded(&group);
            assert_eq!(notes.stands(&group, ChangeNote::WelcomeOwed), Some(false));
            assert_eq!(notes.stands(&group, ChangeNote::ReinviteOwed), Some(false));
            assert_eq!(notes.stands(&group, ChangeNote::ChangeUndone), Some(true));
        }
    }

    // ---------- Repair ----------

    fn charged(manager: &CircleManager) -> Option<i64> {
        manager
            .storage
            .circle_rotation_state(&ROUTING)
            .expect("the rotation state")
            .last_rotation_at_ms
    }

    /// Leaves the rate limit alone to decline a repair: the epoch a confirmed
    /// one moved declines it first, for as long.
    fn forget_epoch_change(manager: &CircleManager) {
        manager
            .storage
            .conn()
            .lock()
            .expect("the store")
            .execute(
                "UPDATE circle_health SET last_epoch_change_seen_at_ms = NULL",
                [],
            )
            .expect("forgotten");
    }

    /// The circle's open maintenance obligations, as MDK's store holds them.
    fn obligations(manager: &CircleManager, group: &GroupId) -> Vec<MaintenancePhase> {
        manager
            .host()
            .store()
            .list_maintenance_obligations_for_group(group)
            .expect("listed")
            .into_iter()
            .map(|obligation| obligation.phase)
            .collect()
    }

    /// The repair MDK holds for `group` is due now: past its quiet window
    /// and its jitter.
    fn due(manager: &CircleManager, group: &GroupId) {
        let store = manager.host().store();
        for mut obligation in store
            .list_maintenance_obligations_for_group(group)
            .expect("listed")
        {
            obligation.phase = MaintenancePhase::Jitter;
            obligation.not_before = Some(cgka_traits::Timestamp(0));
            store
                .put_maintenance_obligation(&obligation)
                .expect("planted");
        }
        manager.host().mark_caught_up(group);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_scheduled_repair_mdk_never_authors_charges_nothing() {
        let alice = device();
        let relay = ScriptedRelay::start();
        let group = founded(&alice.manager, &relay, vec![]).await;

        let asked = alice
            .manager
            .repair_epoch_rotation(&group, now_secs())
            .await
            .expect("asked");
        assert_eq!(asked, RepairOutcome::Scheduled);
        assert_eq!(obligations(&alice.manager, &group).len(), 1);

        alice.manager.after_maintenance();
        assert_eq!(charged(&alice.manager), None);
        assert_eq!(commits_on(&relay), 0);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_confirmed_repair_records_the_rate_limit_and_a_rolled_back_one_does_not() {
        let alice = device();
        let relay = ScriptedRelay::start();
        let group = founded(&alice.manager, &relay, vec![]).await;
        let asked = alice
            .manager
            .repair_epoch_rotation(&group, now_secs() - 3_600)
            .await
            .expect("asked");
        assert_eq!(asked, RepairOutcome::Scheduled);
        due(&alice.manager, &group);

        relay.on_publish(|_| Verdict::Refuse("blocked: not now".to_owned()));
        let _drive = alice
            .manager
            .drive_foreground(NOW_MS)
            .await
            .expect("driven");
        assert_eq!(
            commits_on(&relay),
            0,
            "premise: no relay kept the self-update"
        );
        assert_eq!(
            charged(&alice.manager),
            None,
            "an unconfirmed repair is not charged"
        );

        // The wait the refusal began ends when the user asks again.
        let asked = alice
            .manager
            .repair_epoch_rotation(&group, now_secs() - 3_600)
            .await
            .expect("asked");
        assert_eq!(asked, RepairOutcome::Scheduled);
        relay.on_publish(|_| Verdict::Keep);
        due(&alice.manager, &group);
        let before = epoch(&alice.manager, &group);
        let from_ms = chrono::Utc::now().timestamp_millis();
        let _drive = alice
            .manager
            .drive_foreground(NOW_MS)
            .await
            .expect("driven");
        let until_ms = chrono::Utc::now().timestamp_millis();
        assert_eq!(
            commits_on(&relay),
            1,
            "premise: the self-update was confirmed"
        );
        assert!(epoch(&alice.manager, &group) > before);
        let charged_at = charged(&alice.manager).expect("a confirmed repair is charged");
        assert!(
            (from_ms..=until_ms).contains(&charged_at),
            "charged at the confirm, not when it was asked for"
        );
        let state = alice
            .manager
            .storage
            .circle_rotation_state(&ROUTING)
            .expect("the rotation state");
        assert!(state.last_epoch_change_seen_at_ms.is_some());
        assert_eq!(
            state.last_inbound_event_at_ms, None,
            "this device's own commit, rolled back or confirmed, is not inbound traffic"
        );

        forget_epoch_change(&alice.manager);
        let again = alice
            .manager
            .repair_epoch_rotation(&group, now_secs() + 3_600)
            .await
            .expect("asked");
        assert_eq!(again, RepairOutcome::Skipped(SkipReason::RotatedRecently));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn recent_inbound_traffic_declines_the_repair() {
        let alice = device();
        let relay = ScriptedRelay::start();
        let group = founded(&alice.manager, &relay, vec![]).await;
        let now = now_secs();
        alice
            .manager
            .storage
            .note_inbound_group_event(&ROUTING, i64::try_from(now * 1_000).expect("an instant"))
            .expect("stamped");

        let asked = alice
            .manager
            .repair_epoch_rotation(&group, now)
            .await
            .expect("asked");

        assert_eq!(
            asked,
            RepairOutcome::Skipped(SkipReason::RecentInboundTraffic)
        );
        assert!(obligations(&alice.manager, &group).is_empty());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_send_gated_circle_defers_the_repair_instead_of_reporting_no_work() {
        let alice = device();
        let relay = ScriptedRelay::start();
        let group = founded(&alice.manager, &relay, vec![]).await;
        alice
            .manager
            .storage
            .mark_leave_intent(&group, 1, None)
            .expect("marked");

        let asked = alice
            .manager
            .repair_epoch_rotation(&group, now_secs())
            .await
            .expect("asked");

        assert_eq!(asked, RepairOutcome::Deferred);
        assert!(
            obligations(&alice.manager, &group).is_empty(),
            "nothing was scheduled"
        );
    }

    // ---------- Lookups ----------

    struct Found(Vec<TransportEndpoint>, Option<KeyPackage>);

    impl InboxLookup for Found {
        fn inbox<'a>(
            &'a self,
            _recipient: &'a str,
        ) -> Pin<Box<dyn Future<Output = Option<Vec<TransportEndpoint>>> + Send + 'a>> {
            Box::pin(async move { Some(self.0.clone()) })
        }
    }

    impl ReinviteLookup for Found {
        fn member<'a>(
            &'a self,
            _invitee: &'a str,
            _admit: &'a KeyPackageAdmissionRule,
        ) -> MemberFound<'a> {
            Box::pin(async move { Some((self.1.clone()?, self.0.clone())) })
        }
    }

    /// The rule a circle of `device` admits an invitee's key package by.
    async fn admission(device: &Device) -> KeyPackageAdmissionRule {
        let relay = ScriptedRelay::start();
        let group = founded(&device.manager, &relay, vec![]).await;
        let d = device.manager.host().drive().await.expect("a hold");
        KeyPackageAdmissionRule(
            d.invite_key_package_requirements(&group)
                .unwrap_or_else(|_| panic!("the circle's requirements")),
        )
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_looked_up_inbox_is_recorded_before_the_welcome_is_routed() {
        let alice = device();
        let found = Found(
            vec![TransportEndpoint("wss://inbox.example.com".to_owned())],
            None,
        );
        let lookup = LedgeredLookup {
            relays: &found,
            storage: &alice.manager.storage,
        };

        let answered = lookup.inbox("someone").await.expect("answered");

        assert_eq!(answered, found.0);
        assert!(ledger(&alice.manager).contains(&"wss://inbox.example.com".to_owned()));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_failed_ledger_write_routes_no_welcome() {
        let (alice, bob) = (device(), device());
        let found = Found(
            vec![TransportEndpoint("wss://inbox.example.com".to_owned())],
            Some(package_of(&bob).await),
        );
        let lookup = LedgeredLookup {
            relays: &found,
            storage: &alice.manager.storage,
        };
        let admit = admission(&alice).await;
        fail_writes_to(&alice.manager, "contaminated_relays");

        assert!(lookup.inbox("someone").await.is_none());
        assert!(lookup.member("someone", &admit).await.is_none());
        allow_writes_to(&alice.manager, "contaminated_relays");
        assert!(!ledger(&alice.manager).contains(&"wss://inbox.example.com".to_owned()));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_reinvite_inbox_is_recorded_before_the_invite_is_queued() {
        let (alice, bob) = (device(), device());
        let found = Found(
            vec![TransportEndpoint("wss://inbox.example.com".to_owned())],
            Some(package_of(&bob).await),
        );
        let lookup = LedgeredLookup {
            relays: &found,
            storage: &alice.manager.storage,
        };
        let admit = admission(&alice).await;

        let (_package, inbox) = lookup.member("someone", &admit).await.expect("answered");

        assert_eq!(inbox, found.0);
        assert!(ledger(&alice.manager).contains(&"wss://inbox.example.com".to_owned()));
    }

    // ---------- KeyPackage ----------

    #[tokio::test(flavor = "multi_thread")]
    async fn a_fresh_install_provisions_a_slot_and_publishes_a_key_package() {
        let alice = device();
        let relay = ScriptedRelay::start();
        alice
            .manager
            .add_user_relay(relay.url(), RelayType::KeyPackage)
            .expect("an own relay");
        alice
            .manager
            .add_user_relay(relay.url(), RelayType::Inbox)
            .expect("an inbox relay");
        let before = alice
            .manager
            .host()
            .key_package_state()
            .await
            .expect("read");
        assert!(
            before.slot.is_none(),
            "premise: a fresh install has no slot"
        );

        let outcome = alice.manager.maintain_key_package().await.expect("ticked");

        assert_eq!(outcome.relays_targeted, 1);
        let after = alice
            .manager
            .host()
            .key_package_state()
            .await
            .expect("read");
        assert!(after.slot.is_some());
        let published: Vec<Event> = relay
            .published()
            .into_iter()
            .filter(|event| event.kind == Kind::Custom(KIND_MARMOT_KEY_PACKAGE))
            .collect();
        assert_eq!(published.len(), 1);
        assert_eq!(published[0].pubkey, alice.keys.public_key());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn no_slot_is_provisioned_when_no_relay_answered() {
        let alice = device();
        // A port nothing listens on.
        let gone = {
            let relay = ScriptedRelay::start();
            relay.url().to_owned()
        };
        alice
            .manager
            .add_user_relay(&gone, RelayType::KeyPackage)
            .expect("an own relay");

        let _outcome = alice.manager.maintain_key_package().await.expect("ticked");

        let after = alice
            .manager
            .host()
            .key_package_state()
            .await
            .expect("read");
        assert!(after.slot.is_none());
    }

    /// A manager whose first `KeyPackage` the next maintenance pass makes
    /// current, with the durable held-invitation marker set.
    async fn owing_a_first_key_package(relay: &ScriptedRelay) -> Device {
        let alice = device();
        alice
            .manager
            .add_user_relay(relay.url(), RelayType::KeyPackage)
            .expect("an own relay");
        alice
            .manager
            .storage
            .set_held_invitation_outstanding(true)
            .expect("marked");
        let read = crate::nostr::mls::SlotRead {
            provision: Some(crate::nostr::mls::mint_slot_id()),
            ..crate::nostr::mls::SlotRead::default()
        };
        let mut d = alice.manager.host().drive().await.expect("a hold");
        assert!(d.note_own_slot_read(&read).await.is_ok(), "premise");
        drop(d);
        alice
    }

    fn marked(manager: &CircleManager) -> bool {
        manager
            .storage
            .held_invitation_outstanding()
            .expect("the marker")
    }

    /// A plane runs its maintenance pass in a hold of its own and then
    /// calls `after_maintenance`: the replacement the pass made ends the
    /// wait for invitations held before a restart.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_plane_pass_that_replaced_the_key_package_clears_the_held_invitation_marker() {
        let relay = ScriptedRelay::start();
        let alice = owing_a_first_key_package(&relay).await;
        let mut d = alice.manager.host().drive().await.expect("a hold");
        let ran = d.run_maintenance(alice.manager.receive_state()).await;
        drop(d);
        assert!(ran.is_ok(), "premise: the pass ran");
        assert_eq!(
            of_kind(&relay, Kind::Custom(KIND_MARMOT_KEY_PACKAGE)),
            1,
            "premise: the package was published"
        );
        assert!(marked(&alice.manager), "premise: nothing took the fact yet");

        alice.manager.after_maintenance();

        assert!(!marked(&alice.manager));
    }

    /// The same when a drive's resume makes the replacement, the
    /// foreground's or a background wake's.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_resume_that_replaced_the_key_package_clears_the_held_invitation_marker() {
        for in_front in [true, false] {
            let relay = ScriptedRelay::start();
            let alice = owing_a_first_key_package(&relay).await;

            if in_front {
                let _drive = driven_at(&alice.manager, NOW_MS).await;
            } else {
                let _resumed = alice.manager.drive_background(ALLOWED).await;
            }

            assert_eq!(
                of_kind(&relay, Kind::Custom(KIND_MARMOT_KEY_PACKAGE)),
                1,
                "in front {in_front}, premise: the package was published"
            );
            assert!(!marked(&alice.manager), "in front {in_front}");
        }
    }

    /// What a background wake the user's choices let send, and no window
    /// bounds, is given.
    const ALLOWED: BackgroundSends = BackgroundSends {
        permitted: true,
        window: None,
        epoch: 0,
    };

    /// A background drive leaves a leave MDK was not asked for where it
    /// stands, though its sends are allowed: nothing is sent for it, and the
    /// next foreground drive makes it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_background_drive_begins_no_leave() {
        let relay = ScriptedRelay::start();
        let (alice, _bob, group) = no_admin(&[&relay]).await;
        mark(&alice.manager, &group, NOW_MS);
        let offered = relay.offers();

        let _resumed = alice
            .manager
            .drive_background(ALLOWED)
            .await
            .expect("driven");

        assert_eq!(relay.offers(), offered);
        assert!(held_as_leaving(&alice.manager, &group).await);
        let _drive = driven_at(&alice.manager, NOW_MS).await;
        assert!(relay.offers() > offered, "control: the foreground asks");
    }

    /// The user's choice holds in a background drive: neither one that was
    /// never allowed to send, nor one allowed before sharing was ended,
    /// sends anything of what is owed. Allowed since, the same drive sends
    /// it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_background_drive_the_user_did_not_allow_or_has_since_ended_sends_nothing() {
        let latch = Arc::new(SendsLatch::default());
        let alice = device_ended_by(&latch);
        let bob = device();
        let relay = ScriptedRelay::start();
        let group = founded(&alice.manager, &relay, vec![package_of(&bob).await]).await;
        let payload = crate::nostr::mls::admin_policy_payload_for_test(&[
            alice.keys.public_key().to_bytes(),
            bob.keys.public_key().to_bytes(),
        ])
        .expect("a payload");
        crate::nostr::mls::queue_admin_policy_intent_for_test(
            alice.manager.host(),
            &group,
            payload,
        )
        .await
        .expect("queued");
        let offered = relay.offers();
        let allowed = || BackgroundSends {
            epoch: latch.epoch(),
            ..ALLOWED
        };
        let ended = allowed();
        latch.end();
        let refused = BackgroundSends {
            permitted: false,
            ..allowed()
        };

        for (sends, sent) in [(refused, 0), (ended, 0), (allowed(), 1)] {
            let _resumed = alice.manager.drive_background(sends).await.expect("driven");
            assert_eq!(relay.offers() - offered, sent);
        }
    }

    /// A background drive looks up no inbox for a Welcome that has no route:
    /// the lookup stays owed to the foreground.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_background_drive_looks_up_no_welcome_route() {
        let relay = ScriptedRelay::start();
        let (alice, bob) = (device(), device());
        let _group = founded(&alice.manager, &relay, vec![package_of(&bob).await]).await;

        let _resumed = alice
            .manager
            .drive_background(ALLOWED)
            .await
            .expect("driven");

        let mut d = alice.manager.host().drive().await.expect("a hold");
        let owed = d
            .local(None, |rt| rt.plan_welcome_route_lookups(1, &[]))
            .unwrap_or_else(|_| panic!("planned"));
        drop(d);
        assert_eq!(owed.start, [member_id(&bob.keys.public_key())]);
    }

    /// A session told no own endpoints, because the stored lists could not
    /// be read, is told them by the next tick.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_tick_tells_the_session_its_own_endpoints_again_after_a_failed_read() {
        let unread = device();
        poison(&unread.manager.storage);
        assert!(unread.manager.refresh_own_endpoints().is_err());
        assert!(unread.manager.own_endpoints_unread.load(Ordering::Acquire));

        let alice = device();
        let relay = ScriptedRelay::start();
        alice
            .manager
            .storage
            .add_user_relay(relay.url(), RelayType::KeyPackage)
            .expect("stored, and the session not told");
        alice
            .manager
            .own_endpoints_unread
            .store(true, Ordering::Release);
        let told = |manager: &CircleManager| manager.host().routing().key_package_endpoints();
        assert!(!told(&alice.manager).contains(&endpoint(&relay)), "premise");

        let _outcome = alice.manager.maintain_key_package().await.expect("ticked");

        assert!(told(&alice.manager).contains(&endpoint(&relay)));
        assert!(!alice.manager.own_endpoints_unread.load(Ordering::Acquire));
    }

    /// What the board says of the account's `KeyPackage`.
    fn key_package_board(manager: &CircleManager) -> crate::relay::maintenance::OwnKindSnapshot {
        manager.own_relay_board().snapshot().key_package
    }

    /// Each relay the board has a cell for, with what the cell says.
    fn cells(manager: &CircleManager) -> Vec<(String, OwnCell)> {
        key_package_board(manager)
            .cells
            .into_iter()
            .map(|cell| (cell.relay_url, cell.status))
            .collect()
    }

    fn own_relay(device: &Device) -> ScriptedRelay {
        let own = ScriptedRelay::start();
        own.serve_kept();
        device
            .manager
            .add_user_relay(own.url(), RelayType::KeyPackage)
            .expect("an own relay");
        own
    }

    /// While the storage-reset notice is unanswered a tick dials no relay
    /// and publishes nothing; the first one after the answer reads and
    /// publishes.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_tick_waits_for_the_storage_reset_notice_to_be_answered() {
        let alice = device();
        let own = own_relay(&alice);
        std::fs::write(
            alice
                .dir
                .path()
                .join(crate::storage_reset::STORAGE_RESET_NOTICE_MARKER),
            b"",
        )
        .expect("the notice is owed");

        let waited = alice.manager.maintain_key_package().await.expect("ticked");

        assert_eq!(
            waited.action,
            KpMaintenanceAction::AwaitingResetAcknowledgement
        );
        assert_eq!((own.connections(), own.offers()), (0, 0));
        let board = key_package_board(&alice.manager);
        assert_eq!(board.hold, Some(OwnHold::AwaitingResetAcknowledgement));
        assert_eq!(board.cells.len(), 0);

        crate::storage_reset::acknowledge_storage_reset(alice.dir.path()).expect("answered");
        let ticked = alice.manager.maintain_key_package().await.expect("ticked");

        assert_eq!(ticked.action, KpMaintenanceAction::RepublishedStableD);
        assert_eq!(of_kind(&own, Kind::Custom(KIND_MARMOT_KEY_PACKAGE)), 1);
        assert_eq!(key_package_board(&alice.manager).hold, None);
    }

    /// Every default relay the seed writes is `relay` instead: a test dials
    /// no public relay.
    fn defaults_are(manager: &CircleManager, relay: &ScriptedRelay) {
        exec_on(
            manager,
            &format!(
                "CREATE TRIGGER local_defaults AFTER INSERT ON user_relays \
                 WHEN NEW.url <> '{url}' BEGIN \
                 DELETE FROM user_relays WHERE id = NEW.id; \
                 INSERT OR IGNORE INTO user_relays (url, relay_type, created_at) \
                 VALUES ('{url}', NEW.relay_type, NEW.created_at); END;",
                url = relay.url()
            ),
        );
    }

    fn exec_on(manager: &CircleManager, sql: &str) {
        manager
            .storage
            .conn()
            .lock()
            .expect("the store")
            .execute_batch(sql)
            .expect("executed");
    }

    /// A list never seeded is seeded by the tick, which publishes to the
    /// seeded relays at once. A list the user emptied stays empty: nothing
    /// is sent, and the board says why.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_tick_seeds_a_list_never_seeded_and_never_one_the_user_emptied() {
        let alice = device();
        let own = ScriptedRelay::start();
        defaults_are(&alice.manager, &own);

        let seeded = alice.manager.maintain_key_package().await.expect("ticked");

        assert_eq!(seeded.relays_targeted, 1);
        assert_eq!(of_kind(&own, Kind::Custom(KIND_MARMOT_KEY_PACKAGE)), 1);

        exec_on(
            &alice.manager,
            &format!(
                "DELETE FROM user_relays WHERE relay_type = '{}';",
                RelayType::KeyPackage.as_str()
            ),
        );
        let (dialled, offered) = (own.connections(), own.offers());
        let emptied = alice.manager.maintain_key_package().await.expect("ticked");

        assert_eq!(emptied, KpMaintenanceOutcome::no_op(0, 0));
        assert_eq!(
            alice
                .manager
                .list_user_relays(RelayType::KeyPackage)
                .expect("the list"),
            Vec::<String>::new()
        );
        assert_eq!((own.connections(), own.offers()), (dialled, offered));
        let board = key_package_board(&alice.manager);
        assert_eq!(board.hold, Some(OwnHold::NoRelaysConfigured));
        assert_eq!(board.cells.len(), 0);
    }

    /// A relay reads current by its `OK` or by serving the package, missing
    /// when it answered without it and took nothing, whatever it took
    /// before, and unanswered when it said nothing.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_tick_writes_what_each_own_relay_serves_to_the_board() {
        let alice = device();
        let (serving, refusing) = (own_relay(&alice), own_relay(&alice));
        refusing.refuse(|_| true);
        // A port nothing listens on.
        let gone = own_relay(&alice).url().to_owned();
        let expected = [
            (serving.url().to_owned(), OwnCell::Current),
            (refusing.url().to_owned(), OwnCell::Missing),
            (gone, OwnCell::NoAnswer),
        ];

        for by in ["its OK", "serving it"] {
            let _outcome = alice.manager.maintain_key_package().await.expect("ticked");
            assert_eq!(cells(&alice.manager), expected, "current by {by}");
            assert_eq!(key_package_board(&alice.manager).checked_secs_ago, Some(0));
        }
        assert_eq!(of_kind(&serving, Kind::Custom(KIND_MARMOT_KEY_PACKAGE)), 1);

        serving.answer(|_| true, vec![Frame::Eose]);
        let _outcome = alice.manager.maintain_key_package().await.expect("ticked");
        assert_eq!(cells(&alice.manager)[0].1, OwnCell::Missing, "lost since");
    }

    type Edit = Box<dyn FnOnce(&CircleManager)>;

    thread_local! {
        static LIST_READ: std::cell::Cell<Option<Edit>> = const { std::cell::Cell::new(None) };
    }

    /// Runs what a test left for the moment the tick has read its list.
    pub(super) fn after_the_own_list_is_read(manager: &CircleManager) {
        if let Some(edit) = LIST_READ.take() {
            edit(manager);
        }
    }

    /// An edit that lands once the tick has read the list leaves the board
    /// as the edit left it: the tick judges relays the list may not name.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_edit_of_the_list_during_the_tick_supersedes_its_board_writes() {
        let alice = device();
        let own = own_relay(&alice);
        defaults_are(&alice.manager, &own);
        LIST_READ.set(Some(Box::new(|manager| {
            manager
                .wipe_and_reset_relay_defaults_for(RelayType::KeyPackage)
                .expect("edited");
        })));

        let _outcome = alice.manager.maintain_key_package().await.expect("ticked");

        assert_eq!(of_kind(&own, Kind::Custom(KIND_MARMOT_KEY_PACKAGE)), 1);
        assert_eq!(cells(&alice.manager), []);

        let _outcome = alice.manager.maintain_key_package().await.expect("ticked");
        assert_eq!(
            cells(&alice.manager),
            [(own.url().to_owned(), OwnCell::Current)]
        );
    }

    /// A tick that gets no hold leaves no verdict on the board, an earlier
    /// tick's included, and nothing running.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_tick_with_no_hold_to_be_had_leaves_no_verdict_and_nothing_running() {
        let alice = device();
        let own = own_relay(&alice);
        let _outcome = alice.manager.maintain_key_package().await.expect("ticked");
        assert_eq!(
            cells(&alice.manager),
            [(own.url().to_owned(), OwnCell::Current)],
            "premise"
        );
        alice.manager.host().outrun_for_test();

        let refused = alice.manager.maintain_key_package().await;

        assert!(refused.is_err());
        assert_eq!(cells(&alice.manager), []);
        assert!(!alice.manager.own_relay_board().snapshot().running);
    }

    /// The board says a tick is running for as long as one is, and two
    /// asked for together take turns: the second reads what the first
    /// published, and sends nothing.
    #[tokio::test(flavor = "multi_thread")]
    async fn ticks_asked_for_together_take_turns() {
        let alice = Arc::new(device());
        let own = own_relay(&alice);
        let ran = Arc::new(AtomicBool::new(false));
        own.on_publish({
            let (alice, ran) = (alice.clone(), ran.clone());
            move |_| {
                let running = alice.manager.own_relay_board().snapshot().running;
                ran.store(running, Ordering::Release);
                Verdict::Keep
            }
        });

        let (first, second) = tokio::join!(
            alice.manager.maintain_key_package(),
            alice.manager.maintain_key_package()
        );

        assert_eq!(first.expect("ticked").relays_healed, 1);
        let second = second.expect("ticked");
        assert_eq!((second.canonical_on_relays, second.relays_healed), (1, 0));
        assert_eq!(own.offers(), 1);
        assert!(ran.load(Ordering::Acquire));
        assert!(!alice.manager.own_relay_board().snapshot().running);
    }

    // ---------- Fixtures ----------

    /// The fixtures the planes' tests build on work over a circle whose
    /// relays no test can reach: each hands back what a relay was sent.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_fixtures_hand_back_what_a_relay_was_sent() {
        let (alice, bob, carol) = (device(), device(), device());
        let relays = ["wss://relay.test.com"];
        let creation = alice
            .manager
            .create_circle(
                &alice.keys,
                vec![invitable(&bob, &relays).await],
                &config(&relays),
            )
            .await
            .expect("created");
        let group = creation.circle.mls_group_id.clone();
        assert_eq!(creation.welcome_events.len(), 1);
        assert_eq!(creation.welcome_events[0].event.kind, Kind::GiftWrap);
        assert_eq!(
            creation.welcome_events[0].recipient_pubkey,
            bob.keys.public_key().to_hex()
        );

        let before = epoch(&alice.manager, &group);
        let commit = alice
            .manager
            .update_relays_for_test(&group, &["wss://relay.test.com".to_owned()])
            .await
            .expect("a commit");
        assert_eq!(commit.kind, Kind::MlsGroupMessage);
        assert_eq!(epoch(&alice.manager, &group), before + 1);

        let (commit, welcomes) = alice
            .manager
            .add_members_for_test(&group, &[invitable(&carol, &relays).await])
            .await
            .expect("an invite");
        assert_eq!(commit.kind, Kind::MlsGroupMessage);
        assert_eq!(welcomes.len(), 1);
        assert_eq!(epoch(&alice.manager, &group), before + 2);

        let (sealed, routing_id, row_relays) = alice
            .manager
            .seal_location_for_test(&group, &LocationMessage::new(48.2, 16.3))
            .await
            .expect("sealed");
        assert_eq!(sealed.kind, Kind::MlsGroupMessage);
        assert_eq!(routing_id, creation.circle.nostr_group_id);
        assert_eq!(row_relays, relays);
    }

    // ---------- Logs ----------

    /// Nothing a create, an invite, a removal, a repair, a relay change or
    /// a leave logs names the circle, a member or a relay, the two lines
    /// the send side writes itself included (Security Rule 15).
    #[tokio::test(flavor = "multi_thread")]
    async fn the_send_side_logs_no_circle_member_or_relay() {
        let (alice, bob) = (device(), device());
        let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
        let bob_hex = bob.keys.public_key().to_hex();
        let package = package_of(&bob).await;
        let mut planted = vec![
            bob_hex.clone(),
            alice.keys.public_key().to_hex(),
            relay.url().to_owned(),
            inbox.url().to_owned(),
            "circle.example.com".to_owned(),
            hex::encode(ROUTING),
        ];

        let ids = std::sync::Mutex::new(Vec::new());
        let lines = Box::pin(crate::test_log::capture_log_lines(async {
            let created = alice
                .manager
                .create_circle_driven(&[], &config(&["wss://circle.example.com"]))
                .await
                .expect("created");
            let group = founded(&alice.manager, &relay, vec![]).await;
            ids.lock().expect("ids").extend([
                hex::encode(created.circle.mls_group_id.as_slice()),
                hex::encode(created.circle.nostr_group_id),
                hex::encode(group.as_slice()),
            ]);
            let invitee = vec![(
                member_id(&bob.keys.public_key()),
                package,
                vec![endpoint(&inbox)],
            )];
            let _added = alice
                .manager
                .add_with(&group, invitee)
                .await
                .expect("added");
            let _repair = alice
                .manager
                .repair_epoch_rotation(&group, now_secs())
                .await
                .expect("asked");
            let _removed = alice
                .manager
                .remove_members_driven(&group, std::slice::from_ref(&bob_hex))
                .await
                .expect("removed");
            // The change is made and its row cannot follow: the first line.
            fail_writes_to(&alice.manager, "routing_history");
            let _moved = alice
                .manager
                .update_circle_relays_driven(&group, &["wss://moved.example.com".to_owned()])
                .await
                .expect("changed");
            allow_writes_to(&alice.manager, "routing_history");
            fail_writes_to(&alice.manager, "contaminated_relays");
            let _refused = alice
                .manager
                .update_circle_relays_driven(&group, &["wss://next.example.com".to_owned()])
                .await;
            let _left = alice.manager.leave_circle_driven(&group, NOW_MS).await;
            // A leave past its bound whose row cannot be deleted: the second.
            alice
                .manager
                .storage
                .mark_leave_intent(&created.circle.mls_group_id, 1, None)
                .expect("marked");
            fail_deletes_from(&alice.manager, "circles");
            let _drive = alice.manager.drive_foreground(NOW_MS).await;
        }))
        .await;

        for reached in [
            "a circle's row did not follow its routing",
            "a leave was not carried on",
        ] {
            assert!(
                lines.iter().any(|line| line.contains(reached)),
                "premise: the line was reached"
            );
        }
        planted.extend(ids.into_inner().expect("ids"));
        planted.extend([
            "next.example.com".to_owned(),
            "moved.example.com".to_owned(),
        ]);
        for line in &lines {
            for identifier in &planted {
                assert!(
                    !line.contains(identifier.as_str()),
                    "a log line names an identifier"
                );
                assert!(
                    !line.contains(&identifier[..identifier.len().min(16)]),
                    "a log line names a truncated identifier"
                );
            }
        }
    }

    // ---------- Clocks ----------

    /// The system's wall clock, moved by the seconds a test sets.
    #[derive(Default)]
    struct WallMoved(AtomicI64);

    impl WallClock for WallMoved {
        fn now(&self) -> Timestamp {
            Timestamp(
                SystemWallClock
                    .now()
                    .0
                    .saturating_add_signed(self.0.load(Ordering::Acquire)),
            )
        }

        fn now_ms(&self) -> u64 {
            SystemWallClock
                .now_ms()
                .saturating_add_signed(self.0.load(Ordering::Acquire) * 1_000)
        }
    }

    /// A manager over `dir` whose session reads `wall` for the time, opened
    /// as [`CircleManager::new_unencrypted`] opens one on the system's.
    fn opened_on(
        dir: &Path,
        keys: &Keys,
        wall: Arc<dyn WallClock>,
        window: Option<Arc<ManualConvergenceClock>>,
    ) -> CircleManager {
        use crate::nostr::mls::{StorageConfig, TestOpening};
        let storage =
            Arc::new(CircleStorage::new(&dir.join(CIRCLES_DB_FILENAME), None).expect("the rows"));
        let relays = Arc::new(RelayManager::new());
        let host = SessionHost::open_for_test(TestOpening {
            db_path: StorageConfig::new(dir).database_path(),
            key: StorageConfig::test_sqlcipher_key().unwrap_or_else(|_| panic!("a key")),
            keys,
            client: relays.publish_client().clone(),
            latch: Arc::default(),
            notes: storage.clone(),
            marker: storage.clone(),
            wall,
            uptime: Arc::new(marmot_session::SystemMonotonicClock::default()),
            entropy: Arc::new(marmot_session::OsEntropy),
            convergence: window.map(|window| window as Arc<dyn cgka_engine::ConvergenceClock>),
        })
        .unwrap_or_else(|_| panic!("a session"));
        CircleManager::over(dir, keys, storage, relays, Arc::new(host))
    }

    /// [`device`], its session reading `wall`.
    fn device_on(wall: Arc<dyn WallClock>) -> Device {
        let dir = tempfile::tempdir().expect("a directory");
        let keys = Keys::generate();
        let manager = opened_on(dir.path(), &keys, wall, None);
        Device { manager, keys, dir }
    }

    /// [`restarted`], the new process a minute on: past every relay's retry
    /// wait. MDK's convergence window stands still until the clock returned
    /// is moved.
    fn restarted_a_minute_on(device: Device) -> (Device, Arc<ManualConvergenceClock>) {
        let Device { manager, keys, dir } = device;
        drop(manager);
        let window = Arc::new(ManualConvergenceClock::new(0, SystemWallClock.now_ms()));
        let manager = opened_on(
            dir.path(),
            &keys,
            Arc::new(WallMoved(AtomicI64::new(60))),
            Some(window.clone()),
        );
        (Device { manager, keys, dir }, window)
    }

    // ---------- Groups no row names ----------

    /// What a kill between a create's prepare and its row write leaves the
    /// next process: a group that owes its invitee a founding Welcome,
    /// sealed and unsent, with the invitee's inbox routed to `inbox` as
    /// another circle of theirs routes it. With `named`, the row was
    /// written.
    async fn killed_inside_a_create(inbox: &ScriptedRelay, named: bool) -> (Device, GroupId) {
        killed_in_a_create(inbox, named, true).await
    }

    /// [`killed_inside_a_create`]; not `sealed`, the create left its
    /// founding Welcome unsealed, as a kill inside the prepare does: none
    /// is listed as owed, and MDK's next pass seals it and sends it.
    async fn killed_in_a_create(
        inbox: &ScriptedRelay,
        named: bool,
        sealed: bool,
    ) -> (Device, GroupId) {
        let (alice, bob) = (device(), device());
        let request = circle_request_at(
            [0x7e; 32],
            &[TransportEndpoint("wss://circle.example.com".to_owned())],
            vec![package_of(&bob).await],
        );
        let mut d = alice.manager.host().drive().await.expect("a hold");
        if !sealed {
            d.local(None, |rt| {
                rt.fail_next_founding_welcome_ref_lookup_for_test();
            });
        }
        let prepared = d
            .prepare_create_group(request)
            .await
            .unwrap_or_else(|_| panic!("the group is founded"));
        drop(d);
        if named {
            row(&alice.manager, &prepared.group_id, [0x7e; 32]);
        }
        let alice = restarted(alice);
        alice
            .manager
            .host()
            .routing()
            .set_inbox(member_id(&bob.keys.public_key()), vec![endpoint(inbox)]);
        (alice, prepared.group_id)
    }

    /// The tick's maintenance pass sends whatever a live group owes, so the
    /// tick forgets a group no row names first and its founding Welcome
    /// never leaves, sealed by its create or not; the Welcome of a group a
    /// row names is sent by that pass, which seals it first where the
    /// create had not. Either way the tick publishes the account's first
    /// package.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_key_package_tick_forgets_a_group_no_row_names_before_its_pass() {
        // No screen lists an unsealed one: its legs go first.
        for (named, sealed) in [(true, false), (false, false), (true, true), (false, true)] {
            let (inbox, own) = (ScriptedRelay::start(), ScriptedRelay::start());
            let (alice, group) = killed_in_a_create(&inbox, named, sealed).await;
            assert_eq!(
                welcomes(&alice.manager, &group).await.len(),
                usize::from(sealed),
                "premise: a Welcome is listed only once sealed"
            );
            alice
                .manager
                .add_user_relay(own.url(), RelayType::KeyPackage)
                .expect("an own relay");

            let outcome = alice.manager.maintain_key_package().await.expect("ticked");

            assert_eq!(of_kind(&inbox, Kind::GiftWrap), usize::from(named));
            assert_eq!(live(&alice.manager).contains(&group), named);
            assert_eq!(of_kind(&own, Kind::Custom(KIND_MARMOT_KEY_PACKAGE)), 1);
            assert_eq!(outcome.action, KpMaintenanceAction::RepublishedStableD);
            assert_eq!(outcome.relays_healed, 1);
        }
    }

    /// Whether a Welcome's withdrawal fails in `device`'s session store.
    fn withdrawals_fail(device: &Device, armed: bool) {
        use crate::nostr::mls::storage::set_stored_message_write_fault_for_test;
        use crate::nostr::mls::StorageConfig;
        set_stored_message_write_fault_for_test(
            &StorageConfig::new(device.dir.path()).database_path(),
            &StorageConfig::test_sqlcipher_key().unwrap_or_else(|_| panic!("a key")),
            armed,
        )
        .unwrap_or_else(|_| panic!("the fault is set or cleared"));
    }

    /// Where the founding Welcomes of `group` stand.
    async fn welcomes(manager: &CircleManager, group: &GroupId) -> Vec<WelcomeState> {
        let mut d = manager.host().drive().await.expect("a hold");
        welcome_states(&mut d, group)
            .into_iter()
            .map(|(_, state)| state)
            .collect()
    }

    /// The foreground drive forgets a group no row names before its resume:
    /// the resume meets no Welcome of it, so one its create left unsealed
    /// is never sealed and sent, and the resume reads as made though a
    /// sealed one could not have been withdrawn. The Welcome of a group a
    /// row names is sent by the same drive, sealed first where the create
    /// had not.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_foreground_drive_forgets_a_group_no_row_names_before_its_resume() {
        // No screen lists an unsealed one: its legs go first.
        for (named, sealed) in [(true, false), (false, false), (true, true), (false, true)] {
            let inbox = ScriptedRelay::start();
            let (alice, group) = killed_in_a_create(&inbox, named, sealed).await;
            assert_eq!(
                welcomes(&alice.manager, &group).await.len(),
                usize::from(sealed),
                "premise: a Welcome is listed only once sealed"
            );
            if !named && sealed {
                withdrawals_fail(&alice, true);
            }

            let drive = alice
                .manager
                .drive_foreground(NOW_MS)
                .await
                .expect("driven");

            assert_eq!(of_kind(&inbox, Kind::GiftWrap), usize::from(named));
            assert!(!drive.resumed.errored, "the resume met the group");
            assert_eq!(live(&alice.manager).contains(&group), named);
        }
    }

    /// A group no row names whose forget is deferred stays live through the
    /// drive's resume, which withdraws its sealed Welcome for good; the
    /// next drive that can forgets the group.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_group_whose_forget_is_deferred_has_its_welcome_withdrawn_by_the_drive() {
        let inbox = ScriptedRelay::start();
        let (alice, group) = killed_inside_a_create(&inbox, false).await;
        assert_eq!(
            welcomes(&alice.manager, &group).await,
            [WelcomeState::Pending],
            "premise: the Welcome is owed"
        );
        set_aside(&alice.manager, "routing_history");

        let _drive = alice
            .manager
            .drive_foreground(NOW_MS)
            .await
            .expect("driven");

        assert!(
            live(&alice.manager).contains(&group),
            "premise: the forget was deferred"
        );
        assert_eq!(
            welcomes(&alice.manager, &group).await,
            [WelcomeState::NotDeliverable]
        );
        assert_eq!(of_kind(&inbox, Kind::GiftWrap), 0);

        put_back(&alice.manager, "routing_history");
        let _drive = alice
            .manager
            .drive_foreground(NOW_MS)
            .await
            .expect("driven");
        assert!(!live(&alice.manager).contains(&group));
        assert_eq!(of_kind(&inbox, Kind::GiftWrap), 0);
    }

    /// Every delete from `table` fails from here on.
    fn fail_deletes_from(manager: &CircleManager, table: &str) {
        manager
            .storage
            .conn()
            .lock()
            .expect("the store")
            .execute_batch(&format!(
                "CREATE TRIGGER keep_{table} BEFORE DELETE ON {table} \
                 BEGIN SELECT RAISE(ABORT, 'refused'); END;"
            ))
            .expect("the trigger");
    }

    fn allow_deletes_from(manager: &CircleManager, table: &str) {
        manager
            .storage
            .conn()
            .lock()
            .expect("the store")
            .execute_batch(&format!("DROP TRIGGER keep_{table};"))
            .expect("the trigger is dropped");
    }

    fn set_aside(manager: &CircleManager, table: &str) {
        manager
            .storage
            .conn()
            .lock()
            .expect("the store")
            .execute_batch(&format!("ALTER TABLE {table} RENAME TO {table}_away;"))
            .expect("set aside");
    }

    fn put_back(manager: &CircleManager, table: &str) {
        manager
            .storage
            .conn()
            .lock()
            .expect("the store")
            .execute_batch(&format!("ALTER TABLE {table}_away RENAME TO {table};"))
            .expect("put back");
    }

    fn left_list(manager: &CircleManager) -> Vec<GroupId> {
        manager.storage.left_groups().expect("the list")
    }

    /// The route decision after a forget reads the rows' routing claims:
    /// while they cannot be read a left group's MLS state is kept, and it
    /// is forgotten by the first sweep that reads them.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_left_group_is_not_forgotten_while_the_routing_claims_cannot_be_read() {
        let alice = device();
        let relay = ScriptedRelay::start();
        let group = founded(&alice.manager, &relay, vec![]).await;
        alice
            .manager
            .storage
            .delete_left_circle(&group, true)
            .expect("the row is deleted");
        set_aside(&alice.manager, "routing_history");
        assert!(alice.manager.routing_claims().is_err(), "premise");

        alice.manager.sweep_orphaned_groups().await.expect("swept");
        assert_eq!(live(&alice.manager), std::slice::from_ref(&group));
        assert_eq!(left_list(&alice.manager), std::slice::from_ref(&group));

        put_back(&alice.manager, "routing_history");
        alice.manager.sweep_orphaned_groups().await.expect("swept");
        assert!(live(&alice.manager).is_empty());
        assert!(left_list(&alice.manager).is_empty());
    }

    /// A group is listed for forgetting only on a read that says no row
    /// names it: while the rows cannot be read nothing is listed.
    #[tokio::test(flavor = "multi_thread")]
    async fn no_group_is_listed_for_forgetting_while_the_rows_cannot_be_read() {
        let alice = device();
        let relay = ScriptedRelay::start();
        let group = founded(&alice.manager, &relay, vec![]).await;
        let alice = restarted(alice);
        set_aside(&alice.manager, "circles");
        assert!(alice.manager.storage.get_circle(&group).is_err(), "premise");

        alice.manager.sweep_orphaned_groups().await.expect("swept");
        put_back(&alice.manager, "circles");

        assert!(left_list(&alice.manager).is_empty());
        alice.manager.sweep_orphaned_groups().await.expect("swept");
        assert_eq!(live(&alice.manager), [group]);
    }

    /// `alice` joined, by `carol`'s Welcome, to a circle `carol` founds on
    /// `routing_id`: the circle, and its relay.
    async fn joined_by_welcome(alice: &Device, carol: &Device) -> (ScriptedRelay, GroupId) {
        let (hers, her_inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
        let invited = package_of(alice).await;
        carol.manager.host().routing().set_inbox(
            member_id(&alice.keys.public_key()),
            vec![endpoint(&her_inbox)],
        );
        let joined = founded(&carol.manager, &hers, vec![invited]).await;
        let wraps = her_inbox.published();
        assert_eq!(wraps.len(), 1, "premise: one Welcome reached the inbox");
        let wrap = VerifiedEvent::from_local(wraps[0].clone());
        let host = alice.manager.host();
        let mut rx = host.receive(DriveMode::FinishOnly).await.expect("a hold");
        let accepted = accept_welcome(&mut rx, host, alice.manager.receive_state(), &wrap).await;
        drop(rx);
        assert!(
            matches!(accepted, Ok(WelcomeAcceptance::Ingested(_))),
            "premise: joined"
        );
        (hers, joined)
    }

    /// A join the user consented to whose row is still owed, as a kill
    /// between the accept and the row's write leaves it, is not a group no
    /// row names: the sweep keeps it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_group_whose_join_is_owed_is_not_listed_for_forgetting() {
        let (alice, carol) = (device(), device());
        let (_hers, joined) = joined_by_welcome(&alice, &carol).await;
        let alice = restarted(alice);
        let owed = owed_joins(alice.manager.host()).expect("read");
        assert!(
            owed.iter().any(|join| join.group_id == joined),
            "premise: the join is owed"
        );

        alice.manager.sweep_orphaned_groups().await.expect("swept");

        assert_eq!(live(&alice.manager), [joined]);
        assert!(left_list(&alice.manager).is_empty());
    }

    /// A left group a circle row names again was joined anew: it is let go
    /// of, and its MLS state kept.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_left_group_a_row_names_again_is_kept() {
        let alice = device();
        let relay = ScriptedRelay::start();
        let group = founded(&alice.manager, &relay, vec![]).await;
        alice
            .manager
            .storage
            .mark_left_group(&group)
            .expect("listed");

        alice.manager.sweep_orphaned_groups().await.expect("swept");

        assert_eq!(live(&alice.manager), [group]);
        assert!(left_list(&alice.manager).is_empty());
    }

    /// The tombstone of a disbanded circle, written to the engine's record
    /// of `group` as the engine writes it at the disband.
    fn disbanded(manager: &CircleManager, group: &GroupId) {
        use cgka_traits::storage::GroupStorage as _;
        let store = manager.host().store();
        let mut record = store.get_group(group).expect("the record");
        record.disbanded = Some(cgka_traits::group::DisbandTombstone {
            epoch: record.epoch,
            actor: member_id(&manager.host().identity_pubkey()),
            origin_commit_id: None,
            commit_digest: [0; 32],
            local_was_committer_leaf: true,
            former_members: Vec::new(),
            announced: true,
        });
        store
            .put_group_keeping_roster(&record)
            .expect("the tombstone is kept");
    }

    /// A disbanded circle is never handed to MDK's forget: the list lets go
    /// of it, and the engine keeps its tombstone.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_disbanded_circle_is_let_go_of_and_its_tombstone_kept() {
        let alice = device();
        let relay = ScriptedRelay::start();
        let group = founded(&alice.manager, &relay, vec![]).await;
        disbanded(&alice.manager, &group);
        alice
            .manager
            .storage
            .delete_left_circle(&group, true)
            .expect("the row is deleted");
        assert_eq!(
            left_list(&alice.manager),
            std::slice::from_ref(&group),
            "premise"
        );

        alice.manager.sweep_orphaned_groups().await.expect("swept");

        assert!(left_list(&alice.manager).is_empty());
        let record = alice
            .manager
            .host()
            .drive()
            .await
            .expect("a hold")
            .group_record(&group);
        assert!(
            record.is_ok_and(|record| record.disbanded.is_some()),
            "the tombstone is gone"
        );
    }

    // ---------- Changes, the second round ----------

    fn is_member(manager: &CircleManager, group: &GroupId, pubkey: &PublicKey) -> bool {
        manager
            .host()
            .read_groups(|groups| groups.still_a_member(group, &pubkey.to_hex()))
            .expect("the roster")
    }

    fn admins(manager: &CircleManager, group: &GroupId) -> Vec<[u8; 32]> {
        manager
            .host()
            .read_groups(|groups| groups.admin_pubkeys(group))
            .expect("the admins")
    }

    /// A directory row that could not be deleted stops the removal before
    /// anything is asked of MDK.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_directory_row_that_cannot_be_deleted_stops_the_removal() {
        let (alice, bob) = (device(), device());
        let relay = ScriptedRelay::start();
        let group = founded(&alice.manager, &relay, vec![package_of(&bob).await]).await;
        let bob_hex = bob.keys.public_key().to_hex();
        alice
            .manager
            .storage
            .sync_co_members(
                std::slice::from_ref(&bob_hex),
                chrono::Utc::now().timestamp(),
            )
            .expect("a directory row");
        fail_deletes_from(&alice.manager, "member_directory");

        let refused = alice
            .manager
            .remove_members_driven(&group, std::slice::from_ref(&bob_hex))
            .await;

        assert!(refused.is_err());
        assert_eq!(commits_on(&relay), 0, "nothing was staged");
        assert!(is_member(&alice.manager, &group, &bob.keys.public_key()));
    }

    // ---------- Leave, the second round ----------

    fn kept(manager: &CircleManager, group: &GroupId) -> Option<PublicKey> {
        manager.kept_successor(group).expect("read")
    }

    fn leaving(manager: &CircleManager, group: &GroupId) -> bool {
        manager.storage.has_leave_intent(group).expect("read")
    }

    async fn waits_for_a_relay(manager: &CircleManager, group: &GroupId) -> bool {
        let d = manager.host().drive().await.expect("a hold");
        matches!(d.pending_commit(group), Ok(Some(_)))
    }

    /// A sole admin's leave of a circle a routing collision holds, the
    /// process restarted while the hand-over waits for its relay: the next
    /// foreground drive confirms the hand-over and asks to leave, nobody
    /// asking again, by the circle's own relay only; the leave then ends at
    /// its bound.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_collided_circles_leave_is_carried_on_after_a_restart_with_its_hand_over_pending() {
        let (alice, bob, carol) = (device(), device(), device());
        let relay = ScriptedRelay::start();
        let group = founded(&alice.manager, &relay, vec![package_of(&bob).await]).await;
        let (hers, joined) = joined_by_welcome(&alice, &carol).await;
        row(&alice.manager, &joined, ROUTING);
        let fix = LocationMessage::new(48.2, 16.3);
        let held = alice
            .manager
            .seal_location_driven(&group, &fix, DriveMode::Full, 0)
            .await
            .expect("answered");
        assert!(
            matches!(
                held.seal,
                LocationSeal::Deferred(SendHeld::RoutingCollision)
            ),
            "premise: the two circles collide"
        );
        let offered = hers.offers();
        relay.on_publish(|_| Verdict::HangUp);

        let asked = alice
            .manager
            .leave_circle_driven(&group, NOW_MS)
            .await
            .expect("asked");
        assert_eq!(asked.status, LeaveStatus::Pending);
        assert!(leaving(&alice.manager, &group));
        assert!(
            waits_for_a_relay(&alice.manager, &group).await,
            "premise: the hand-over waits for its relay"
        );
        assert_eq!(kept(&alice.manager, &group), Some(bob.keys.public_key()));

        let (alice, window) = restarted_a_minute_on(alice);
        relay.on_publish(|_| Verdict::Keep);
        let _drive = alice
            .manager
            .drive_foreground(NOW_MS)
            .await
            .expect("driven");

        assert!(
            admins(&alice.manager, &group).contains(&bob.keys.public_key().to_bytes()),
            "the circle was handed to the successor"
        );
        assert!(leaving(&alice.manager, &group));
        assert_eq!(kept(&alice.manager, &group), None);
        window.advance_ms(60_000);
        let drive = driven_at(&alice.manager, NOW_MS + LEAVE_BOUND_MS).await;
        assert_eq!(drive.left.len(), 1);
        assert_eq!(live(&alice.manager), [joined]);
        assert_eq!(
            hers.offers(),
            offered,
            "the other circle's relay was offered"
        );
    }

    /// Every write of a leave mark after the first fails: the press's own
    /// is kept, and the one that asks to leave, its hand-over made, is not.
    fn refuse_the_second_leave_mark(manager: &CircleManager) {
        manager
            .storage
            .conn()
            .lock()
            .expect("the store")
            .execute_batch(
                "CREATE TRIGGER refuse_leave_mark BEFORE INSERT ON user_settings \
                 WHEN NEW.key LIKE 'leave_intent_v1:%' \
                 AND EXISTS (SELECT 1 FROM user_settings WHERE key = NEW.key) \
                 BEGIN SELECT RAISE(ABORT, 'refused'); END;",
            )
            .expect("the trigger");
    }

    /// A leave that fails after its hand-over was applied is answered as
    /// pending, never as refused, and is carried on:
    /// the mark and the successor are kept, him an admin already, and the
    /// first foreground drive that can asks to leave without handing over
    /// again.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_leave_that_fails_after_its_hand_over_is_pending_and_carried_on() {
        let (alice, bob) = (device(), device());
        let (alice, window) = restarted_a_minute_on(alice);
        let relay = ScriptedRelay::start();
        let group = founded(&alice.manager, &relay, vec![package_of(&bob).await]).await;
        let him = bob.keys.public_key();
        refuse_the_second_leave_mark(&alice.manager);

        assert_eq!(
            asked_to_leave(&alice.manager, &group, NOW_MS).await,
            LeaveStatus::Pending
        );
        assert!(
            admins(&alice.manager, &group).contains(&him.to_bytes()),
            "premise: the hand-over was applied"
        );
        assert!(leaving(&alice.manager, &group));
        assert_eq!(kept(&alice.manager, &group), Some(him));

        // The plan is a step-down now, and the kept successor an admin.
        let drive = alice
            .manager
            .drive_foreground(NOW_MS)
            .await
            .expect("driven");
        assert!(drive.left.is_empty());
        assert_eq!(kept(&alice.manager, &group), Some(him), "still owed");

        alice
            .manager
            .storage
            .conn()
            .lock()
            .expect("the store")
            .execute_batch("DROP TRIGGER refuse_leave_mark;")
            .expect("the trigger is dropped");
        let _drive = alice
            .manager
            .drive_foreground(NOW_MS)
            .await
            .expect("driven");
        assert!(leaving(&alice.manager, &group));
        assert_eq!(kept(&alice.manager, &group), None);

        window.advance_ms(60_000);
        let drive = driven_at(&alice.manager, NOW_MS + LEAVE_BOUND_MS).await;
        assert_eq!(drive.left.len(), 1);
    }

    /// A kept successor who is no longer a member is not handed the circle:
    /// the retry plans from the roster as it stands and hands over to a
    /// member.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_kept_successor_who_left_the_roster_is_not_handed_the_circle() {
        let (alice, bob, carol) = (device(), device(), device());
        let relay = ScriptedRelay::start();
        let invited = vec![package_of(&bob).await, package_of(&carol).await];
        let group = founded(&alice.manager, &relay, invited).await;
        relay.on_publish(|_| Verdict::Refuse("blocked: not now".to_owned()));
        let asked = alice
            .manager
            .leave_circle_driven(&group, NOW_MS)
            .await
            .expect("asked");
        assert_eq!(asked.status, LeaveStatus::Pending);
        let first = kept(&alice.manager, &group).expect("premise: a successor is kept");
        let others = [bob.keys.public_key(), carol.keys.public_key()];
        assert!(others.contains(&first), "premise: a member is chosen");
        // The one kept is no member any more.
        let gone = Keys::generate().public_key();
        alice
            .manager
            .storage
            .mark_leave_intent(&group, 0, Some(&gone.to_hex()))
            .expect("kept");
        assert_eq!(kept(&alice.manager, &group), Some(gone), "premise");
        relay.on_publish(|_| Verdict::Keep);

        let _asked = alice
            .manager
            .leave_circle_driven(&group, NOW_MS)
            .await
            .expect("asked");

        let now = admins(&alice.manager, &group);
        assert!(others.iter().any(|member| now.contains(&member.to_bytes())));
        assert!(!now.contains(&gone.to_bytes()));
        assert!(leaving(&alice.manager, &group));
    }

    /// A leave that failed with nothing staged and nothing marked is not
    /// carried on: its successor is forgotten in the same call, and a later
    /// foreground drive hands nothing over and leaves nothing, until the
    /// leave is asked again.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_leave_that_failed_with_nothing_staged_is_not_carried_on() {
        let (alice, bob) = (device(), device());
        let relay = ScriptedRelay::start();
        let group = founded(&alice.manager, &relay, vec![package_of(&bob).await]).await;
        let me = alice.keys.public_key().to_bytes();
        fail_writes_to(&alice.manager, "asked_changes");

        let failed = alice.manager.leave_circle_driven(&group, NOW_MS).await;

        assert!(failed.is_err());
        assert_eq!(commits_on(&relay), 0, "premise: nothing was staged");
        assert!(
            !leaving(&alice.manager, &group),
            "the refused leave stayed marked"
        );
        assert!(!alice.manager.host.gate().marks_leave(&group));
        assert_eq!(kept(&alice.manager, &group), None);

        allow_writes_to(&alice.manager, "asked_changes");
        let drive = alice
            .manager
            .drive_foreground(NOW_MS)
            .await
            .expect("driven");
        assert!(drive.left.is_empty());
        assert_eq!(commits_on(&relay), 0, "the drive handed the circle over");
        assert_eq!(admins(&alice.manager, &group), [me]);
        assert!(!leaving(&alice.manager, &group));

        let _asked = alice
            .manager
            .leave_circle_driven(&group, NOW_MS)
            .await
            .expect("asked again");
        assert!(
            leaving(&alice.manager, &group),
            "premise: the leave could be made"
        );
    }

    async fn stands(manager: &CircleManager, group: &GroupId, successor: &PublicKey) -> bool {
        let mut d = manager.host().drive().await.expect("a hold");
        CircleManager::hand_over_stands(&mut d, group, successor)
    }

    /// A hand-over stands while MDK holds a commit of the circle unresolved
    /// or a change of it queued, and once its successor is an admin; with
    /// none of the three it does not.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_hand_over_stands_while_mdk_holds_it_or_its_successor_is_an_admin() {
        use cgka_traits::storage::OutboundIntentStorage as _;
        let (alice, bob, carol) = (device(), device(), device());
        let relay = ScriptedRelay::start();
        let invited = vec![package_of(&bob).await, package_of(&carol).await];
        let group = founded(&alice.manager, &relay, invited).await;
        let (him, her) = (bob.keys.public_key(), carol.keys.public_key());
        assert!(!stands(&alice.manager, &group, &him).await);

        let handed = alice
            .manager
            .admin_handoff_driven(&group, &him)
            .await
            .expect("handed");
        assert!(
            matches!(handed.status, EvolutionStatus::Confirmed),
            "premise"
        );
        assert!(stands(&alice.manager, &group, &him).await, "an admin");
        assert!(!stands(&alice.manager, &group, &her).await);

        relay.on_publish(|_| Verdict::HangUp);
        let waiting = alice
            .manager
            .admin_handoff_driven(&group, &her)
            .await
            .expect("asked");
        assert!(
            matches!(waiting.status, EvolutionStatus::Unresolved),
            "premise"
        );
        assert!(
            stands(&alice.manager, &group, &her).await,
            "a commit unresolved"
        );

        let dana = device();
        let own = founded(&dana.manager, &relay, vec![]).await;
        assert!(!stands(&dana.manager, &own, &him).await);
        dana.manager
            .host()
            .store()
            .put_queued_outbound_intent(&cgka_traits::storage::QueuedOutboundIntent {
                id: MessageId::new(vec![0x51; 32]),
                group_id: own.clone(),
                intent: SendIntent::SelfUpdate {
                    group_id: own.clone(),
                },
                created_at_ms: 0,
                reissue_attempts: 0,
            })
            .expect("queued");
        assert!(stands(&dana.manager, &own, &him).await, "a change queued");
    }

    /// The kept successor goes with the circle's row, in the row's own
    /// delete: a circle joined again under the same group id hands nothing
    /// over.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_deleted_circles_kept_successor_goes_with_its_row() {
        let (alice, bob) = (device(), device());
        let relay = ScriptedRelay::start();
        let group = founded(&alice.manager, &relay, vec![package_of(&bob).await]).await;
        let me = alice.keys.public_key().to_bytes();
        relay.on_publish(|_| Verdict::Refuse("blocked: not now".to_owned()));
        let asked = alice
            .manager
            .leave_circle_driven(&group, NOW_MS)
            .await
            .expect("asked");
        assert_eq!(asked.status, LeaveStatus::Pending);
        assert_eq!(
            kept(&alice.manager, &group),
            Some(bob.keys.public_key()),
            "premise"
        );
        relay.on_publish(|_| Verdict::Keep);
        // One transaction: a row that stays keeps its successor.
        fail_deletes_from(&alice.manager, "circles");
        assert!(alice.manager.storage.delete_circle(&group).is_err());
        assert_eq!(kept(&alice.manager, &group), Some(bob.keys.public_key()));
        allow_deletes_from(&alice.manager, "circles");

        assert!(alice
            .manager
            .storage
            .delete_circle(&group)
            .expect("deleted"));
        row(&alice.manager, &group, ROUTING);

        assert_eq!(kept(&alice.manager, &group), None);
        let drive = alice
            .manager
            .drive_foreground(NOW_MS)
            .await
            .expect("driven");
        assert!(drive.left.is_empty());
        assert_eq!(commits_on(&relay), 0, "the drive handed the circle over");
        assert_eq!(admins(&alice.manager, &group), [me]);
        assert!(!leaving(&alice.manager, &group));
    }

    // ---------- Repair, across a restart ----------

    fn asked_repairs(manager: &CircleManager) -> usize {
        manager.storage.asked_repairs().expect("the rows").len()
    }

    /// The 24 hours hold across a restart between a repair's scheduling and
    /// its confirmation: the next process charges it when MDK reports it
    /// made, and declines a second inside the day.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_repair_scheduled_before_a_restart_is_charged_when_confirmed_after_it() {
        let alice = device();
        let relay = ScriptedRelay::start();
        let group = founded(&alice.manager, &relay, vec![]).await;
        let asked = alice
            .manager
            .repair_epoch_rotation(&group, now_secs())
            .await
            .expect("asked");
        assert_eq!(asked, RepairOutcome::Scheduled);

        let alice = restarted(alice);
        assert_eq!(charged(&alice.manager), None, "premise: not charged yet");
        due(&alice.manager, &group);
        let _drive = alice
            .manager
            .drive_foreground(NOW_MS)
            .await
            .expect("driven");

        assert_eq!(
            commits_on(&relay),
            1,
            "premise: the self-update was confirmed"
        );
        assert!(charged(&alice.manager).is_some());
        assert_eq!(asked_repairs(&alice.manager), 0);
        forget_epoch_change(&alice.manager);
        let again = alice
            .manager
            .repair_epoch_rotation(&group, now_secs() + 3_600)
            .await
            .expect("asked");
        assert_eq!(again, RepairOutcome::Skipped(SkipReason::RotatedRecently));
    }

    /// A confirmed repair whose charge cannot be written stays asked
    /// about, and is charged after the next pass that can write it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_confirmed_repair_whose_charge_cannot_be_written_is_charged_later() {
        let alice = device();
        let relay = ScriptedRelay::start();
        let group = founded(&alice.manager, &relay, vec![]).await;
        let asked = alice
            .manager
            .repair_epoch_rotation(&group, now_secs())
            .await
            .expect("asked");
        assert_eq!(asked, RepairOutcome::Scheduled);
        due(&alice.manager, &group);
        fail_writes_to(&alice.manager, "circle_health");

        let _drive = alice
            .manager
            .drive_foreground(NOW_MS)
            .await
            .expect("driven");

        assert_eq!(
            commits_on(&relay),
            1,
            "premise: the self-update was confirmed"
        );
        assert_eq!(
            charged(&alice.manager),
            None,
            "premise: the charge was not written"
        );
        assert_eq!(asked_repairs(&alice.manager), 1);

        allow_writes_to(&alice.manager, "circle_health");
        alice.manager.after_maintenance();

        assert!(charged(&alice.manager).is_some());
        assert_eq!(asked_repairs(&alice.manager), 0);
        let again = alice
            .manager
            .repair_epoch_rotation(&group, now_secs() + 3_600)
            .await
            .expect("asked");
        assert_eq!(again, RepairOutcome::Skipped(SkipReason::RotatedRecently));
    }

    /// A repair scheduled before a restart that MDK has not made is asked
    /// about again and charges nothing; one MDK ended unmade, or holds no
    /// obligation for, is let go of and charges nothing.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_repair_scheduled_before_a_restart_and_never_made_is_not_charged() {
        let alice = device();
        let relay = ScriptedRelay::start();
        let group = founded(&alice.manager, &relay, vec![]).await;
        let asked = alice
            .manager
            .repair_epoch_rotation(&group, now_secs())
            .await
            .expect("asked");
        assert_eq!(asked, RepairOutcome::Scheduled);

        let alice = restarted(alice);
        alice.manager.after_maintenance();
        assert_eq!(charged(&alice.manager), None);
        assert_eq!(asked_repairs(&alice.manager), 1, "still asked about");

        let store = alice.manager.host().store();
        for mut obligation in store
            .list_maintenance_obligations_for_group(&group)
            .expect("listed")
        {
            obligation.phase = MaintenancePhase::Failed;
            store
                .put_maintenance_obligation(&obligation)
                .expect("planted");
        }
        alice.manager.after_maintenance();
        assert_eq!(charged(&alice.manager), None);
        assert_eq!(asked_repairs(&alice.manager), 0);

        alice
            .manager
            .storage
            .note_repair_asked(&group, &[0x33; 32])
            .expect("kept");
        alice.manager.after_maintenance();
        assert_eq!(
            charged(&alice.manager),
            None,
            "an obligation MDK does not hold"
        );
        assert_eq!(asked_repairs(&alice.manager), 0);
        assert_eq!(commits_on(&relay), 0, "premise: no self-update was made");
    }

    /// A repair whose obligation could not be recorded is told as failed,
    /// and asking again records the obligation MDK already holds.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_repair_whose_obligation_was_not_recorded_is_recorded_when_asked_again() {
        let alice = device();
        let relay = ScriptedRelay::start();
        let group = founded(&alice.manager, &relay, vec![]).await;
        fail_writes_to(&alice.manager, "asked_repairs");

        let failed = alice
            .manager
            .repair_epoch_rotation(&group, now_secs())
            .await;
        assert!(failed.is_err());
        assert_eq!(
            obligations(&alice.manager, &group).len(),
            1,
            "premise: MDK holds it"
        );

        allow_writes_to(&alice.manager, "asked_repairs");
        let asked = alice
            .manager
            .repair_epoch_rotation(&group, now_secs())
            .await
            .expect("asked");
        assert_eq!(asked, RepairOutcome::Scheduled);
        assert_eq!(
            obligations(&alice.manager, &group).len(),
            1,
            "the same obligation"
        );
        assert_eq!(asked_repairs(&alice.manager), 1);
        due(&alice.manager, &group);
        let _drive = alice
            .manager
            .drive_foreground(NOW_MS)
            .await
            .expect("driven");
        assert!(charged(&alice.manager).is_some());
    }

    // ---------- Two devices ----------

    /// Alice's circle on `relay` with Bob joined by her Welcome, each with
    /// its row. Alice reads `wall`.
    async fn joined_pair(wall: Arc<dyn WallClock>) -> (Device, Device, ScriptedRelay, GroupId) {
        let (alice, bob) = (device_on(wall), device());
        let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
        let invited = package_of(&bob).await;
        alice
            .manager
            .host()
            .routing()
            .set_inbox(member_id(&bob.keys.public_key()), vec![endpoint(&inbox)]);
        let group = founded(&alice.manager, &relay, vec![invited]).await;
        let wraps = inbox.published();
        assert_eq!(wraps.len(), 1, "premise: one Welcome reached the inbox");
        let wrap = VerifiedEvent::from_local(wraps[0].clone());
        let host = bob.manager.host();
        let mut rx = host.receive(DriveMode::FinishOnly).await.expect("a hold");
        let accepted = accept_welcome(&mut rx, host, bob.manager.receive_state(), &wrap).await;
        drop(rx);
        assert!(
            matches!(accepted, Ok(WelcomeAcceptance::Ingested(_))),
            "premise: joined"
        );
        row(&bob.manager, &group, ROUTING);
        let d = host.drive().await.expect("a hold");
        crate::relay::fanout::reroute(&**d, host, &[], &group);
        drop(d);
        (alice, bob, relay, group)
    }

    /// `event` taken in by `device` on a plane that only finishes.
    async fn taken_in(device: &Device, event: &Event) -> IngestOutcome {
        let host = device.manager.host();
        let mut rx = host.receive(DriveMode::FinishOnly).await.expect("a hold");
        let taken = ingest(
            &mut rx,
            host,
            device.manager.receive_state(),
            &VerifiedEvent::from_pool(event.clone()),
            TransportDeliveryPlane::Group,
            false,
        )
        .await;
        drop(rx);
        match taken {
            Ok(ScreenedIngest::Ingested(effects)) => effects.outcome,
            _ => panic!("premise: the event is handed to the runtime"),
        }
    }

    /// What a session retained undecryptable, past a commit it never took
    /// in, is seen after a restart only as duplicates: the first foreground
    /// drive of the new process feeds it to the stall detector, which arms.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_restart_with_retained_undecryptable_input_arms_the_stall() {
        // Behind while she invites: what she sends after is no older than
        // Bob's copy, and so counts.
        let wall = Arc::new(WallMoved(AtomicI64::new(-3_600)));
        let (alice, bob, relay, group) = joined_pair(wall.clone()).await;
        wall.0.store(0, Ordering::Release);
        let mut d = alice.manager.host().drive().await.expect("a hold");
        let unseen = d
            .send(SendIntent::SelfUpdate {
                group_id: group.clone(),
            })
            .await;
        drop(d);
        assert!(
            matches!(unseen, Ok(Ok(_))),
            "premise: a commit Bob never takes in"
        );
        let before = relay.published().len();
        let fix = LocationMessage::new(48.2, 16.3);
        for _ in 0..EPOCH_STALL_BACKFILL_THRESHOLD {
            let sent = alice
                .manager
                .seal_location_driven(&group, &fix, DriveMode::Full, 0)
                .await
                .expect("sealed");
            assert!(matches!(sent.seal, LocationSeal::Sealed { .. }), "premise");
        }
        let rows = relay.published().split_off(before);
        assert_eq!(rows.len(), EPOCH_STALL_BACKFILL_THRESHOLD, "premise");
        for row in &rows {
            assert!(
                matches!(
                    taken_in(&bob, row).await,
                    IngestOutcome::TransportDeferred { .. }
                ),
                "premise: a row past the commit Bob never took in is retained"
            );
        }

        let bob = restarted(bob);
        assert_eq!(
            bob.manager.receive_state().stall_arms_for_test(),
            0,
            "premise"
        );
        let _drive = bob.manager.drive_foreground(NOW_MS).await.expect("driven");

        assert_eq!(bob.manager.receive_state().stall_arms_for_test(), 1);
    }

    /// A member's leave proposal the engine holds uncommitted declines the
    /// repair: any member's commit may carry it, and a self-update beside
    /// it would be a second commit at the same epoch.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_uncommitted_peer_proposal_declines_the_repair() {
        let (alice, bob, _relay, group) = joined_pair(Arc::new(SystemWallClock)).await;
        let store = alice.manager.host().store();
        assert!(
            matches!(pending_proposal_in_window(store, &group), Ok(false)),
            "premise: nothing is held"
        );
        let proposal = bob
            .manager
            .propose_leave(&group)
            .await
            .expect("proposed")
            .expect("a proposal");

        let _taken = taken_in(&alice, &proposal).await;

        assert!(matches!(
            pending_proposal_in_window(store, &group),
            Ok(true)
        ));
        let asked = alice
            .manager
            .repair_epoch_rotation(&group, now_secs() + 86_400)
            .await
            .expect("asked");
        assert_eq!(asked, RepairOutcome::Skipped(SkipReason::PendingProposal));
        assert!(
            obligations(&alice.manager, &group).is_empty(),
            "nothing was scheduled"
        );
        let unknown = GroupId::from_slice(&[0x21; 32]);
        assert!(matches!(
            pending_proposal_in_window(store, &unknown),
            Ok(false)
        ));
    }

    // ---------- KeyPackage, the second round ----------

    /// The tick's own pass is followed as any plane's is: the replacement
    /// it made ends the wait for invitations held before a restart.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_tick_that_replaced_the_key_package_clears_the_held_invitation_marker() {
        let relay = ScriptedRelay::start();
        let alice = owing_a_first_key_package(&relay).await;

        let _outcome = alice.manager.maintain_key_package().await.expect("ticked");

        assert_eq!(
            of_kind(&relay, Kind::Custom(KIND_MARMOT_KEY_PACKAGE)),
            1,
            "premise: the package was published"
        );
        assert!(!marked(&alice.manager));
    }

    // ---------- Locations, every cause ----------

    /// What holds a fix for `group` in a hold of `mode`; `relay` is sent
    /// nothing for one held, and the fix nothing holds.
    async fn held_by(
        device: &Device,
        relay: &ScriptedRelay,
        group: &GroupId,
        mode: DriveMode,
    ) -> SendHeld {
        let before = relay.published().len();
        let answered = device
            .manager
            .seal_location_driven(group, &LocationMessage::new(48.2, 16.3), mode, 0)
            .await
            .expect("answered");
        match answered.seal {
            LocationSeal::Deferred(cause) => {
                assert_eq!(relay.published().len(), before, "a held fix was sent");
                cause
            }
            LocationSeal::Sealed { .. } => {
                assert_eq!(
                    relay.published().len(),
                    before + 1,
                    "a free fix was not sent"
                );
                SendHeld::Nothing
            }
            LocationSeal::Stopped => panic!("nobody ended the sends"),
        }
    }

    /// Every cause the manager's seal can be made to meet here answers
    /// [`LocationSeal::Deferred`] with that cause, and nothing is sealed or
    /// sent for the circle; a group the session holds that no row names is
    /// refused.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_send_held_for_each_cause_seals_nothing() {
        let relay = ScriptedRelay::start();
        let circle = || async {
            let alice = device();
            let group = founded(&alice.manager, &relay, vec![]).await;
            (alice, group)
        };

        let (alice, group) = circle().await;
        assert_eq!(
            held_by(&alice, &relay, &group, DriveMode::Full).await,
            SendHeld::Nothing,
            "premise: a free circle's fix is sealed"
        );
        alice.manager.receive_state().hold_live_replay(&group);
        assert_eq!(
            held_by(&alice, &relay, &group, DriveMode::Full).await,
            SendHeld::StoredInput
        );

        let (alice, group) = circle().await;
        alice
            .manager
            .storage
            .mark_leave_intent(&group, 1, None)
            .expect("marked");
        assert_eq!(
            held_by(&alice, &relay, &group, DriveMode::Full).await,
            SendHeld::Leaving
        );

        let (alice, group) = circle().await;
        disbanded(&alice.manager, &group);
        assert_eq!(
            held_by(&alice, &relay, &group, DriveMode::Full).await,
            SendHeld::Disbanded
        );

        let (alice, group) = circle().await;
        let notes = alice.manager.host().notes();
        assert!(notes.note(&group, ChangeNote::AwaitsForeground));
        assert_eq!(
            held_by(&alice, &relay, &group, DriveMode::FinishOnly).await,
            SendHeld::AwaitsForeground
        );
        assert!(notes.note(&group, ChangeNote::RoutingCollision));
        assert_eq!(
            held_by(&alice, &relay, &group, DriveMode::Full).await,
            SendHeld::RoutingCollision
        );

        let (alice, bob) = (device(), device());
        let group = founded(&alice.manager, &relay, vec![package_of(&bob).await]).await;
        let him = member_id(&bob.keys.public_key());
        let at = epoch(&alice.manager, &group);
        assert!(alice
            .manager
            .host()
            .notes()
            .keep_removal_targets(&group, &[him], at, 0));
        assert_eq!(
            held_by(&alice, &relay, &group, DriveMode::Full).await,
            SendHeld::RemovalUnmade
        );

        let (orphaned, unnamed) = killed_inside_a_create(&relay, false).await;
        let refused = orphaned
            .manager
            .seal_location_driven(
                &unnamed,
                &LocationMessage::new(48.2, 16.3),
                DriveMode::Full,
                0,
            )
            .await;
        assert!(
            matches!(refused, Err(CircleError::NotFound(_))),
            "a group no row names"
        );
    }

    /// A circle whose change waits for its relay, and one a member's leave
    /// is due in, are sent no fix either.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_send_held_behind_a_waiting_change_or_a_due_departure_seals_nothing() {
        let (alice, bob, relay, group) = joined_pair(Arc::new(SystemWallClock)).await;
        let proposal = bob
            .manager
            .propose_leave(&group)
            .await
            .expect("proposed")
            .expect("a proposal");
        let _taken = taken_in(&alice, &proposal).await;
        assert_eq!(
            held_by(&alice, &relay, &group, DriveMode::FinishOnly).await,
            SendHeld::DepartureDue
        );

        let waiting = device();
        let own = ScriptedRelay::start();
        let circle = founded(&waiting.manager, &own, vec![]).await;
        own.on_publish(|_| Verdict::HangUp);
        let moved = waiting
            .manager
            .update_circle_relays_driven(&circle, &["wss://next.example.com".to_owned()])
            .await
            .expect("asked");
        assert!(
            matches!(moved.status, EvolutionStatus::Unresolved),
            "premise"
        );
        assert_eq!(
            held_by(&waiting, &own, &circle, DriveMode::Full).await,
            SendHeld::AwaitingRelays
        );
    }

    // ---------- The tick's Welcome screen ----------

    /// A group no row names whose forget is deferred has its sealed
    /// Welcome withdrawn by the tick before its pass, which does its upkeep
    /// and sends no gift wrap.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_tick_withdraws_the_welcome_of_a_group_whose_forget_is_deferred() {
        let (inbox, own) = (ScriptedRelay::start(), ScriptedRelay::start());
        let (alice, group) = killed_inside_a_create(&inbox, false).await;
        alice
            .manager
            .add_user_relay(own.url(), RelayType::KeyPackage)
            .expect("an own relay");
        set_aside(&alice.manager, "routing_history");

        let _outcome = alice.manager.maintain_key_package().await.expect("ticked");

        assert!(
            live(&alice.manager).contains(&group),
            "premise: the forget was deferred"
        );
        assert_eq!(
            welcomes(&alice.manager, &group).await,
            [WelcomeState::NotDeliverable]
        );
        assert_eq!(of_kind(&inbox, Kind::GiftWrap), 0);
        assert_eq!(of_kind(&own, Kind::Custom(KIND_MARMOT_KEY_PACKAGE)), 1);
    }

    /// While a sealed Welcome no row names cannot be withdrawn the tick
    /// runs no pass: no gift wrap leaves and no key package is published.
    /// The first tick that can withdraw it does the upkeep.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_tick_runs_no_pass_while_a_welcome_no_row_names_cannot_be_withdrawn() {
        let (inbox, own) = (ScriptedRelay::start(), ScriptedRelay::start());
        let (alice, group) = killed_inside_a_create(&inbox, false).await;
        alice
            .manager
            .add_user_relay(own.url(), RelayType::KeyPackage)
            .expect("an own relay");
        set_aside(&alice.manager, "routing_history");
        withdrawals_fail(&alice, true);

        let held = alice.manager.maintain_key_package().await.expect("ticked");
        withdrawals_fail(&alice, false);

        assert_eq!(
            welcomes(&alice.manager, &group).await,
            [WelcomeState::Pending],
            "premise: the Welcome was not withdrawn"
        );
        assert_eq!(of_kind(&inbox, Kind::GiftWrap), 0);
        assert_eq!(of_kind(&own, Kind::Custom(KIND_MARMOT_KEY_PACKAGE)), 0);
        assert_eq!(held.relays_healed, 0);
        assert!(!held.published_current);

        let outcome = alice.manager.maintain_key_package().await.expect("ticked");

        assert_eq!(of_kind(&own, Kind::Custom(KIND_MARMOT_KEY_PACKAGE)), 1);
        assert_eq!(outcome.relays_healed, 1);
        assert_eq!(of_kind(&inbox, Kind::GiftWrap), 0);
        assert_eq!(
            welcomes(&alice.manager, &group).await,
            [WelcomeState::NotDeliverable]
        );
    }

    // ---------- A leave holds from its press ----------

    const HOUR_MS: u64 = 60 * 60 * 1_000;

    async fn seal_of(manager: &CircleManager, group: &GroupId) -> LocationSeal {
        manager
            .seal_location_driven(group, &LocationMessage::new(48.2, 16.3), DriveMode::Full, 0)
            .await
            .expect("answered")
            .seal
    }

    async fn held_as_leaving(manager: &CircleManager, group: &GroupId) -> bool {
        matches!(
            seal_of(manager, group).await,
            LocationSeal::Deferred(SendHeld::Leaving)
        )
    }

    async fn driven_at(manager: &CircleManager, now_ms: u64) -> ForegroundDrive {
        manager.drive_foreground(now_ms).await.expect("driven")
    }

    async fn asked_to_leave(manager: &CircleManager, group: &GroupId, now_ms: u64) -> LeaveStatus {
        manager
            .leave_circle_driven(group, now_ms)
            .await
            .expect("asked")
            .status
    }

    /// Alice in a circle of Bob's and hers whose only admin is Bob.
    async fn no_admin(relays: &[&ScriptedRelay]) -> (Device, Device, GroupId) {
        let (alice, bob) = (device(), device());
        let endpoints: Vec<TransportEndpoint> =
            relays.iter().map(|&relay| endpoint(relay)).collect();
        let request = circle_request_at(ROUTING, &endpoints, vec![package_of(&bob).await]);
        let mut d = alice.manager.host().drive().await.expect("a hold");
        let (group, _unread) = d
            .create_group(request)
            .await
            .unwrap_or_else(|_| panic!("the circle is created"));
        row(&alice.manager, &group, ROUTING);
        crate::relay::fanout::reroute(&**d, alice.manager.host(), &[], &group);
        drop(d);
        let handed = alice
            .manager
            .admin_handoff_driven(&group, &bob.keys.public_key())
            .await
            .expect("handed");
        assert!(
            matches!(handed.status, EvolutionStatus::Confirmed),
            "premise"
        );
        let demoted = alice
            .manager
            .self_demote_driven(&group)
            .await
            .expect("demoted");
        assert!(
            matches!(demoted.status, EvolutionStatus::Confirmed),
            "premise"
        );
        (alice, bob, group)
    }

    /// From the press of Leave nothing is sealed for the circle, whatever
    /// its relay makes of the hand-over a sole admin's leave needs first:
    /// not at the first answer, not in a new process, not beside a drive.
    /// The leave then ends at its bound, counted from the press.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_sole_admins_leave_holds_every_seal_from_its_press_until_it_ends() {
        for silent in [false, true] {
            let (alice, bob) = (device(), device());
            let relay = ScriptedRelay::start();
            let group = founded(&alice.manager, &relay, vec![package_of(&bob).await]).await;
            let locations = Arc::new(AtomicUsize::new(0));
            let seen = Arc::clone(&locations);
            relay.on_publish(move |event| {
                // Only a location carries an expiration.
                if event.tags.expiration().is_some() {
                    seen.fetch_add(1, Ordering::SeqCst);
                }
                if silent {
                    Verdict::HangUp
                } else {
                    Verdict::Refuse("blocked: not now".to_owned())
                }
            });

            assert_eq!(
                asked_to_leave(&alice.manager, &group, NOW_MS).await,
                LeaveStatus::Pending,
                "premise: no relay took the hand-over"
            );
            assert!(
                held_as_leaving(&alice.manager, &group).await,
                "silent {silent}: at the press"
            );

            let alice = restarted(alice);
            assert!(
                held_as_leaving(&alice.manager, &group).await,
                "silent {silent}: after a restart"
            );
            let drive = driven_at(&alice.manager, NOW_MS + LEAVE_BOUND_MS - 1_000).await;
            assert!(drive.left.is_empty());
            assert!(
                held_as_leaving(&alice.manager, &group).await,
                "silent {silent}: after a drive"
            );
            assert!(alice
                .manager
                .remove_members_driven(&group, &[bob.keys.public_key().to_hex()])
                .await
                .is_err());

            let drive = driven_at(&alice.manager, NOW_MS + LEAVE_BOUND_MS).await;
            assert_eq!(
                drive.left.len(),
                1,
                "silent {silent}: the leave did not end"
            );
            assert_eq!(rows(&alice.manager), 0);
            assert!(live(&alice.manager).is_empty());
            assert_eq!(locations.load(Ordering::SeqCst), 0, "a location was sent");
        }
    }

    /// Pressing Leave again on a leave no relay was sent gives it its whole
    /// bound from the new press: one still waiting for its hand-over, and
    /// one whose request never left the device.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_second_press_renews_a_leave_no_relay_was_sent() {
        for sole_admin in [true, false] {
            let relay = ScriptedRelay::start();
            let (alice, _bob, group) = if sole_admin {
                let (alice, bob) = (device(), device());
                let group = founded(&alice.manager, &relay, vec![package_of(&bob).await]).await;
                (alice, bob, group)
            } else {
                no_admin(&[&relay]).await
            };
            drop(relay);
            assert_eq!(
                asked_to_leave(&alice.manager, &group, NOW_MS).await,
                LeaveStatus::Pending,
                "premise: no relay is in reach"
            );

            let again = NOW_MS + 23 * HOUR_MS;
            assert_eq!(
                asked_to_leave(&alice.manager, &group, again).await,
                LeaveStatus::Pending
            );

            let drive = driven_at(&alice.manager, NOW_MS + 25 * HOUR_MS).await;
            assert!(
                drive.left.is_empty(),
                "sole admin {sole_admin}: the first press's bound ended it"
            );
            assert!(held_as_leaving(&alice.manager, &group).await);
            let drive = driven_at(&alice.manager, again + LEAVE_BOUND_MS).await;
            assert_eq!(drive.left.len(), 1);
        }
    }

    /// A leave a relay took, or may hold, keeps the bound of its first
    /// press: pressing again does not hold the circle longer.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_second_press_keeps_the_instant_of_a_leave_a_relay_may_hold() {
        for taken in [true, false] {
            let relay = ScriptedRelay::start();
            let (alice, _bob, group) = no_admin(&[&relay]).await;
            if !taken {
                relay.on_publish(|_| Verdict::HangUp);
            }
            let _asked = asked_to_leave(&alice.manager, &group, NOW_MS).await;

            let _again = asked_to_leave(&alice.manager, &group, NOW_MS + 23 * HOUR_MS).await;

            let drive = driven_at(&alice.manager, NOW_MS + LEAVE_BOUND_MS).await;
            assert_eq!(drive.left.len(), 1, "taken {taken}");
        }
    }

    /// A leave past its bound is ended by a hold only once that hold has
    /// itself offered the request to every relay still owed it: a request
    /// made before the app closed that no relay answered, and one its
    /// process never got to make.
    /// It ends whether or not a relay takes it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_leave_past_its_bound_ends_only_after_a_last_try_at_every_relay() {
        for (asked, taken) in [(true, false), (false, false), (true, true), (false, true)] {
            let (one, two) = (ScriptedRelay::start(), ScriptedRelay::start());
            let (alice, _bob, group) = no_admin(&[&one, &two]).await;
            for relay in [&one, &two] {
                relay.on_publish(|_| Verdict::HangUp);
            }
            if asked {
                assert_eq!(
                    asked_to_leave(&alice.manager, &group, NOW_MS).await,
                    LeaveStatus::Pending,
                    "premise: no relay answered"
                );
            } else {
                mark(&alice.manager, &group, NOW_MS);
            }
            let alice = restarted(alice);
            if taken {
                for relay in [&one, &two] {
                    relay.on_publish(|_| Verdict::Keep);
                }
            }
            let offered = (one.offers(), two.offers());

            let drive = driven_at(&alice.manager, NOW_MS + 25 * HOUR_MS).await;

            assert!(
                one.offers() > offered.0 && two.offers() > offered.1,
                "asked {asked}, taken {taken}: ended with a relay not tried"
            );
            assert_eq!(drive.left.len(), 1, "asked {asked}, taken {taken}");
            assert_eq!(rows(&alice.manager), 0);
        }
    }

    /// MDK stops waiting at the first acknowledgement: a relay still
    /// connecting then was sent nothing, and the last try sends to it before
    /// the leave ends.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_last_try_sends_to_a_relay_the_first_answer_left_behind() {
        use cgka_traits::storage::OutboundFanoutStorage as _;

        for asked in [true, false] {
            let (one, two) = (ScriptedRelay::start(), ScriptedRelay::start());
            let (alice, _bob, group) = no_admin(&[&one, &two]).await;
            // What the steps before the leave still owe the second relay is
            // let go of: only the request is left to send.
            let store = alice.manager.host().store();
            for row in store.list_outbound_fanouts().expect("the rows") {
                store
                    .delete_outbound_fanout(row.message_id())
                    .expect("let go of");
            }
            if asked {
                for relay in [&one, &two] {
                    relay.on_publish(|_| Verdict::HangUp);
                }
                assert_eq!(
                    asked_to_leave(&alice.manager, &group, NOW_MS).await,
                    LeaveStatus::Pending,
                    "premise: no relay answered"
                );
                for relay in [&one, &two] {
                    relay.on_publish(|_| Verdict::Keep);
                }
            } else {
                mark(&alice.manager, &group, NOW_MS);
            }
            let alice = restarted(alice);
            let offered = two.offers();
            let (connects, held) = tokio::sync::watch::channel(false);
            two.hold_dials(held);
            // The second relay connects only once the first one's answer is
            // stored, which MDK does as it stops waiting, and MDK's next pass
            // over that send is under way: the second attempt of this drive.
            let next_pass = if asked { 3 } else { 2 };
            let slow = async {
                while !alice
                    .manager
                    .host()
                    .store()
                    .list_outbound_fanouts()
                    .is_ok_and(|rows| {
                        rows.iter().any(|row| {
                            row.outcome().accepted_targets > 0
                                && (0..2).any(|at| {
                                    row.target_endpoint(at) == Some(&endpoint(&two))
                                        && row.target_attempt_count(at) >= next_pass
                                })
                        })
                    })
                {
                    tokio::task::yield_now().await;
                }
                connects.send_replace(true);
                std::future::pending::<()>().await;
            };

            let drive = tokio::select! {
                drive = driven_at(&alice.manager, NOW_MS + 25 * HOUR_MS) => drive,
                () = slow => unreachable!("it only waits"),
            };

            assert!(two.offers() > offered, "asked {asked}: never sent");
            assert_eq!(drive.left.len(), 1, "asked {asked}");
        }
    }

    /// The last try of a sole admin's leave no relay had taken goes all the
    /// way: the hand-over, the step-down, then the request, each sent before
    /// the leave ends.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_sole_admins_last_try_sends_every_step_before_the_leave_ends() {
        let (alice, bob) = (device(), device());
        let relay = ScriptedRelay::start();
        let group = founded(&alice.manager, &relay, vec![package_of(&bob).await]).await;
        relay.on_publish(|_| Verdict::Refuse("blocked: not now".to_owned()));
        assert_eq!(
            asked_to_leave(&alice.manager, &group, NOW_MS).await,
            LeaveStatus::Pending,
            "premise: the relay took no hand-over"
        );
        let alice = restarted(alice);
        relay.on_publish(|_| Verdict::Keep);
        let before = of_kind(&relay, Kind::MlsGroupMessage);

        let drive = driven_at(&alice.manager, NOW_MS + 25 * HOUR_MS).await;

        assert_eq!(drive.left.len(), 1);
        assert_eq!(of_kind(&relay, Kind::MlsGroupMessage) - before, 3);
    }

    // ---------- The session's pool, closed between its sends ----------

    /// How many relays of the pool `manager`'s session sends on are connected.
    async fn connected(manager: &CircleManager) -> usize {
        manager
            .drive_pool()
            .get_relay_status()
            .await
            .iter()
            .filter(|relay| relay.status == crate::relay::RelayStatus::Connected)
            .count()
    }

    /// `relay` answers each event with `verdict` once the switch is thrown;
    /// the receiver reads `true` once an event has reached it.
    fn answers_when_told(
        relay: &ScriptedRelay,
        verdict: fn() -> Verdict,
    ) -> (
        tokio::sync::watch::Sender<bool>,
        tokio::sync::watch::Receiver<bool>,
    ) {
        let (answer, told) = tokio::sync::watch::channel(false);
        let (reached, written) = tokio::sync::watch::channel(false);
        relay.on_publish(move |_| {
            reached.send_replace(true);
            Verdict::HoldThen(told.clone(), Box::new(verdict()))
        });
        (answer, written)
    }

    async fn written(mut to: tokio::sync::watch::Receiver<bool>) {
        to.wait_for(|written| *written)
            .await
            .expect("the relay runs");
    }

    /// With no live session, whoever asks for the pool to be closed after a
    /// location went out leaves none of its relays connected.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_close_after_a_send_with_no_live_session_leaves_no_relay_connected() {
        let relay = ScriptedRelay::start();
        let alice = device();
        let group = founded(&alice.manager, &relay, vec![]).await;
        assert_eq!(
            held_by(&alice, &relay, &group, DriveMode::FinishOnly).await,
            SendHeld::Nothing
        );
        assert_eq!(
            connected(&alice.manager).await,
            1,
            "premise: a socket is up"
        );

        let pool = alice.manager.host().send_pool();
        pool.close_when_idle(crate::relay::send_pool::CloseUntil::Closed)
            .await;

        assert_eq!(connected(&alice.manager).await, 0);
    }

    /// A pause while a relay holds the `OK` of a commit the user asked for
    /// returns with the answer still out: the answer then confirms the commit
    /// on the socket it was written to, and the pool ends empty. A stop
    /// returns with it out too and gives it up: the commit stays pending as
    /// one the relay may hold, the pool is already empty, and the next drive
    /// sends the relay the same bytes.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_pause_keeps_a_commits_answer_and_a_stop_gives_it_up_and_neither_waits() {
        use cgka_traits::storage::OutboundFanoutStorage as _;
        for stops in [false, true] {
            let relay = ScriptedRelay::start();
            let (alice, bob) = (device(), device());
            let group = founded(&alice.manager, &relay, vec![package_of(&bob).await]).await;
            let manager = Arc::new(alice.manager);
            let core = crate::relay::live_sync::LiveSyncCore::new_local(Arc::clone(&manager));
            let offered = relay.offers();
            let (answer, reached) = answers_when_told(&relay, || Verdict::Keep);
            let successor = bob.keys.public_key();

            let (handed, answer) =
                tokio::join!(manager.admin_handoff_driven(&group, &successor), async {
                    written(reached).await;
                    if stops {
                        let _ = core.stop().await;
                    } else {
                        core.pause_subscriptions().await.expect("paused");
                        assert_eq!(connected(&manager).await, 1, "cut");
                        // Only here does the relay answer: the call above did
                        // not wait for it.
                        answer.send_replace(true);
                    }
                    answer
                });

            let handed = handed.expect("handed").status;
            assert_eq!(relay.offers() - offered, 1, "stops {stops}: sent again");
            manager.host().send_pool().close_ended().await;
            assert_eq!(connected(&manager).await, 0, "stops {stops}: left up");
            if !stops {
                assert!(matches!(handed, EvolutionStatus::Confirmed));
                continue;
            }
            assert!(!*answer.borrow(), "the relay has not answered yet");
            assert!(matches!(handed, EvolutionStatus::Unresolved));
            let owed = manager
                .host()
                .store()
                .list_outbound_fanouts_for_group(&group)
                .expect("the records");
            assert!(owed
                .iter()
                .any(cgka_traits::OutboundFanout::possible_exposure));
            assert!(!admins(&manager, &group).contains(&successor.to_bytes()));
        }
    }

    /// A stop that has to wait for whoever holds the session's lifecycle ends
    /// the sends under way before that wait, since the holder may be waiting
    /// for one, and those begun during it before it joins its tasks.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_stop_ends_a_send_before_and_after_its_wait_for_the_lifecycle() {
        for begun_during_the_wait in [false, true] {
            let relay = ScriptedRelay::start();
            let (alice, bob) = (device(), device());
            let group = founded(&alice.manager, &relay, vec![package_of(&bob).await]).await;
            let manager = Arc::new(alice.manager);
            let core = crate::relay::live_sync::LiveSyncCore::new_local(Arc::clone(&manager));
            let (_never, reached) = answers_when_told(&relay, || Verdict::Keep);
            let successor = bob.keys.public_key();
            let lifecycle = core.hold_lifecycle_for_test().await;
            let stop = core.stop();
            futures::pin_mut!(stop);
            if begun_during_the_wait {
                assert!(futures::poll!(&mut stop).is_pending(), "it waits");
            }
            let began = std::time::Instant::now();
            let handed = manager.admin_handoff_driven(&group, &successor);
            futures::pin_mut!(handed);
            tokio::select! {
                _ = &mut handed => panic!("ended before the stop"),
                () = written(reached) => {}
            }

            let handed = if begun_during_the_wait {
                drop(lifecycle);
                futures::join!(&mut stop, handed).1
            } else {
                assert!(futures::poll!(&mut stop).is_pending(), "it waits");
                let handed = handed.await;
                drop(lifecycle);
                let _ = stop.await;
                handed
            };

            assert!(matches!(
                handed.expect("handed").status,
                EvolutionStatus::Unresolved
            ));
            assert!(
                began.elapsed() < crate::relay::runtime_transport::CHANGE_BUDGET.answer,
                "begun during the wait {begun_during_the_wait}: it waited for the relay"
            );
        }
    }

    /// A stop gives up a location where it stands: what a relay may hold is
    /// told as the send it was, never as one that was stopped.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_location_a_stop_cuts_is_told_as_what_a_relay_may_hold() {
        let relay = ScriptedRelay::start();
        let alice = device();
        let group = founded(&alice.manager, &relay, vec![]).await;
        let manager = Arc::new(alice.manager);
        let core = crate::relay::live_sync::LiveSyncCore::new_local(Arc::clone(&manager));
        let (_never, reached) = answers_when_told(&relay, || Verdict::Keep);
        let fix = LocationMessage::new(48.2, 16.3);

        let (sealed, _) = tokio::join!(
            manager.seal_location_driven(&group, &fix, DriveMode::Full, 0),
            async {
                written(reached).await;
                core.stop().await
            }
        );

        assert!(matches!(
            sealed.expect("answered").seal,
            LocationSeal::Sealed {
                publish: LocationPublish::Unreachable,
                ..
            }
        ));
        manager.host().send_pool().close_ended().await;
        assert_eq!(connected(&manager).await, 0);
    }

    /// MDK stops waiting at the first acknowledgement and drops the send a
    /// silent relay still holds: after a pause during it, that socket is
    /// closed with the rest.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_silent_relay_keeps_no_socket_after_a_pause_and_the_first_acknowledgement() {
        let (answering, silent) = (ScriptedRelay::start(), ScriptedRelay::start());
        let (alice, bob) = (device(), device());
        let request = circle_request_at(
            ROUTING,
            &[endpoint(&answering), endpoint(&silent)],
            vec![package_of(&bob).await],
        );
        let mut d = alice.manager.host().drive().await.expect("a hold");
        let (group, _unread) = d
            .create_group(request)
            .await
            .unwrap_or_else(|_| panic!("the circle is created"));
        row(&alice.manager, &group, ROUTING);
        crate::relay::fanout::reroute(&**d, alice.manager.host(), &[], &group);
        drop(d);
        let manager = Arc::new(alice.manager);
        let core = crate::relay::live_sync::LiveSyncCore::new_local(Arc::clone(&manager));
        let (answer, reached) = answers_when_told(&answering, || Verdict::Keep);
        let (_never, reached_silent) = answers_when_told(&silent, || Verdict::Keep);
        let successor = bob.keys.public_key();

        let (handed, ()) = tokio::join!(manager.admin_handoff_driven(&group, &successor), async {
            written(reached).await;
            written(reached_silent).await;
            core.pause_subscriptions().await.expect("paused");
            assert_eq!(connected(&manager).await, 2, "a send was cut");
            answer.send_replace(true);
        });

        assert!(matches!(
            handed.expect("handed").status,
            EvolutionStatus::Confirmed
        ));
        manager.host().send_pool().close_ended().await;
        assert_eq!(connected(&manager).await, 0);
    }

    /// A pause stands until the next open: each attempt made after it closes
    /// the pool behind itself, several of one hold included.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_send_after_a_pause_leaves_no_socket() {
        let relay = ScriptedRelay::start();
        let alice = device();
        let group = founded(&alice.manager, &relay, vec![]).await;
        let manager = Arc::new(alice.manager);
        let core = crate::relay::live_sync::LiveSyncCore::new_local(Arc::clone(&manager));
        core.pause_subscriptions().await.expect("paused");
        let offered = relay.offers();
        let payload = MarmotAppEvent::new(
            manager.host().identity_pubkey().to_hex(),
            now_secs(),
            u64::from(KIND_LOCATION_UPDATE),
            vec![],
            LocationMessage::new(48.2, 16.3).to_string().expect("a fix"),
        )
        .encode()
        .expect("a payload");

        let mut hold = manager
            .host()
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        for sent in 1..=2 {
            let answered = manager
                .publishing()
                .seal_location(&mut hold, &group, payload.clone(), 0)
                .await
                .expect("answered");

            assert!(matches!(answered.seal, LocationSeal::Sealed { .. }));
            assert_eq!(relay.offers() - offered, sent);
            manager.host().send_pool().close_ended().await;
            assert_eq!(connected(&manager).await, 0, "attempt {sent}");
        }
        drop(hold);
    }

    /// The app returns while a commit's answer still holds the pause's close
    /// back: the close is withdrawn, so neither the commit nor anything the
    /// foreground sends after it is cut.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_return_to_the_foreground_withdraws_the_close_a_send_held_back() {
        let relay = ScriptedRelay::start();
        let (alice, bob) = (device(), device());
        let group = founded(&alice.manager, &relay, vec![package_of(&bob).await]).await;
        let manager = Arc::new(alice.manager);
        let core = crate::relay::live_sync::LiveSyncCore::new_local(Arc::clone(&manager));
        let dialled = relay.connections();
        let (answer, reached) = answers_when_told(&relay, || Verdict::Keep);
        let successor = bob.keys.public_key();

        let (handed, ()) = tokio::join!(manager.admin_handoff_driven(&group, &successor), async {
            written(reached).await;
            core.pause_subscriptions().await.expect("paused");
            core.resume_after_background(crate::relay::live_sync::Claim::Foreground)
                .await
                .expect("resumed");
            answer.send_replace(true);
        });

        assert!(matches!(
            handed.expect("handed").status,
            EvolutionStatus::Confirmed
        ));
        manager.host().send_pool().close_ended().await;
        assert_eq!(connected(&manager).await, 1, "the foreground's socket");
        assert!(relay.connections() <= dialled + 1, "the pool was closed");
    }

    /// A session started after another was stopped withdraws the close that
    /// stop left standing: what is sent from then on keeps its socket.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_start_withdraws_the_close_an_earlier_stop_left_standing() {
        use crate::relay::live_sync::LiveSyncCore;
        let relay = ScriptedRelay::start();
        let alice = device();
        let group = founded(&alice.manager, &relay, vec![]).await;
        let manager = Arc::new(alice.manager);
        let _ = LiveSyncCore::new_local(Arc::clone(&manager)).stop().await;
        let next = LiveSyncCore::new_local(Arc::clone(&manager));
        let fix = LocationMessage::new(48.2, 16.3);

        for started in [false, true] {
            if started {
                next.start(&[], &[]).await.expect("started");
            }
            let _sealed = manager
                .seal_location_driven(&group, &fix, DriveMode::Full, 0)
                .await
                .expect("answered");
            manager.host().send_pool().close_ended().await;
            assert_eq!(connected(&manager).await, usize::from(started));
        }
        let _ = next.stop().await;
    }

    /// After a network change no socket the old network carried is left
    /// listed as connected: at once when nothing is being sent, else once
    /// the send under way has ended, which is not cut. The next send dials
    /// every relay anew.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_network_change_leaves_no_socket_of_the_old_network_after_the_send_under_way() {
        use crate::relay::live_sync::{Claim, LiveSyncCore};
        for sending in [false, true] {
            let (one, two) = (ScriptedRelay::start(), ScriptedRelay::start());
            let (alice, bob) = (device(), device());
            let request = circle_request_at(
                ROUTING,
                &[endpoint(&one), endpoint(&two)],
                vec![package_of(&bob).await],
            );
            let mut d = alice.manager.host().drive().await.expect("a hold");
            let (group, _unread) = d
                .create_group(request)
                .await
                .unwrap_or_else(|_| panic!("the circle is created"));
            row(&alice.manager, &group, ROUTING);
            crate::relay::fanout::reroute(&**d, alice.manager.host(), &[], &group);
            drop(d);
            let manager = Arc::new(alice.manager);
            let core = LiveSyncCore::new_local(Arc::clone(&manager));
            let changes = || async {
                core.reconnect_after_network_change(Claim::Foreground)
                    .await
                    .expect("re-dialled");
            };
            let share = |at| {
                let manager = Arc::clone(&manager);
                let group = group.clone();
                async move {
                    let fix = LocationMessage::new(at, 16.3);
                    let _sealed = manager
                        .seal_location_driven(&group, &fix, DriveMode::Full, 0)
                        .await
                        .expect("answered");
                }
            };
            share(48.2).await;
            assert_eq!(connected(&manager).await, 2, "premise: both are up");

            if sending {
                let (answer, reached) = answers_when_told(&one, || Verdict::Keep);
                let (_never, reached_two) = answers_when_told(&two, || Verdict::Keep);
                let successor = bob.keys.public_key();
                let (handed, ()) =
                    tokio::join!(manager.admin_handoff_driven(&group, &successor), async {
                        written(reached).await;
                        written(reached_two).await;
                        changes().await;
                        assert_eq!(connected(&manager).await, 2, "a send was cut");
                        answer.send_replace(true);
                    });
                assert!(matches!(
                    handed.expect("handed").status,
                    EvolutionStatus::Confirmed
                ));
                for relay in [&one, &two] {
                    relay.on_publish(|_| Verdict::Keep);
                }
            } else {
                changes().await;
            }
            manager.host().send_pool().close_ended().await;
            assert_eq!(connected(&manager).await, 0, "sending {sending}");

            let dialled = (one.connections(), two.connections());
            share(48.3).await;
            assert_eq!(
                (one.connections(), two.connections()),
                (dialled.0 + 1, dialled.1 + 1),
                "sending {sending}: not dialled anew"
            );
            assert_eq!(connected(&manager).await, 2, "sending {sending}");
        }
    }

    // ---------- A location stopped ----------

    /// A device whose sends `latch` ends.
    fn device_ended_by(latch: &Arc<SendsLatch>) -> Device {
        let dir = tempfile::tempdir().expect("a directory");
        let keys = Keys::generate();
        let relays = Arc::new(RelayManager::new());
        let manager =
            CircleManager::new_with_relays_for_test(dir.path(), &keys, relays, Arc::clone(latch))
                .expect("a manager");
        Device { manager, keys, dir }
    }

    /// A stop that lands while a location waits for the session sends
    /// nothing, and dials nobody: it is not even sealed. Without one the same
    /// wait ends in one frame, and so does the next send asked for since.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_stop_while_a_location_waits_for_the_session_seals_nothing() {
        let fix = LocationMessage::new(48.2, 16.3);
        for stopped in [false, true] {
            let latch = Arc::new(SendsLatch::default());
            let alice = device_ended_by(&latch);
            let relay = ScriptedRelay::start();
            let group = founded(&alice.manager, &relay, vec![]).await;
            alice
                .manager
                .host()
                .send_pool()
                .close_when_idle(crate::relay::send_pool::CloseUntil::Closed)
                .await;
            let (offered, dialled) = (relay.offers(), relay.connections());
            let other = alice.manager.host().drive().await.expect("a hold");
            let send = alice.manager.seal_location_driven(
                &group,
                &fix,
                DriveMode::FinishOnly,
                latch.epoch(),
            );
            futures::pin_mut!(send);
            assert!(futures::poll!(&mut send).is_pending(), "it waits");

            if stopped {
                latch.end();
            }
            drop(other);
            let answered = send.await.expect("answered");

            let frames = usize::from(!stopped);
            assert_eq!(relay.offers() - offered, frames);
            assert_eq!(relay.connections() - dialled, frames);
            assert_eq!(matches!(answered.seal, LocationSeal::Stopped), stopped);

            let resumed = alice
                .manager
                .seal_location_driven(&group, &fix, DriveMode::FinishOnly, latch.epoch())
                .await
                .expect("answered");
            assert!(matches!(
                resumed.seal,
                LocationSeal::Sealed {
                    publish: LocationPublish::Accepted,
                    ..
                }
            ));
            assert_eq!(relay.offers() - offered, frames + 1);
        }
    }

    /// A stop that lands while the relay's handshake is under way sends
    /// nothing once it completes. A stop once another relay has the location
    /// leaves that send told as it is, and the slow relay is sent nothing.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_stop_while_a_relay_is_dialled_writes_nothing_to_it() {
        let fix = LocationMessage::new(48.2, 16.3);
        for (stopped, taken) in [(false, false), (true, false), (true, true)] {
            let latch = Arc::new(SendsLatch::default());
            let alice = device_ended_by(&latch);
            let (quick, slow) = (ScriptedRelay::start(), ScriptedRelay::start());
            let mut endpoints = vec![endpoint(&slow)];
            if taken {
                endpoints.push(endpoint(&quick));
            }
            let mut d = alice.manager.host().drive().await.expect("a hold");
            let (group, _unread) = d
                .create_group(circle_request_at(ROUTING, &endpoints, vec![]))
                .await
                .unwrap_or_else(|_| panic!("the circle is created"));
            row(&alice.manager, &group, ROUTING);
            crate::relay::fanout::reroute(&**d, alice.manager.host(), &[], &group);
            drop(d);
            alice
                .manager
                .host()
                .send_pool()
                .close_when_idle(crate::relay::send_pool::CloseUntil::Closed)
                .await;
            let (connects, held) = tokio::sync::watch::channel(false);
            slow.hold_dials(held);
            let (answer, reached) = answers_when_told(&quick, || Verdict::Keep);
            let offered = slow.offers();

            let (answered, ()) = tokio::join!(
                alice.manager.seal_location_driven(
                    &group,
                    &fix,
                    DriveMode::FinishOnly,
                    latch.epoch()
                ),
                async {
                    // The slow relay is being dialled, and the quick one has
                    // the frame.
                    while alice.manager.drive_pool().get_relay_status().await.len()
                        < endpoints.len()
                    {
                        tokio::task::yield_now().await;
                    }
                    if taken {
                        written(reached).await;
                    }
                    if stopped {
                        latch.end();
                    }
                    connects.send_replace(true);
                    answer.send_replace(true);
                }
            );

            let answered = answered.expect("answered");
            assert_eq!(slow.offers() - offered, usize::from(!stopped));
            if stopped && !taken {
                assert!(matches!(answered.seal, LocationSeal::Stopped));
            } else {
                assert!(matches!(
                    answered.seal,
                    LocationSeal::Sealed {
                        publish: LocationPublish::Accepted,
                        ..
                    }
                ));
            }
        }
    }

    // ---------- A leave carried on ----------

    /// A background hold whose sends the user's choices allow, or not.
    const fn background(permitted: bool) -> DriveHold {
        DriveHold::Background(BackgroundSends {
            permitted,
            window: None,
            epoch: 0,
        })
    }

    async fn carried_on(
        manager: &CircleManager,
        group: &GroupId,
        now_ms: u64,
        hold: DriveHold,
    ) -> Result<LeaveStatus> {
        manager
            .resume_leave_driven(group, now_ms, hold)
            .await
            .map(|outcome| outcome.status)
    }

    /// Carrying on leaves alone a circle nobody asked to leave: nothing is
    /// marked, nothing is sent and it goes on sharing.
    #[tokio::test(flavor = "multi_thread")]
    async fn carrying_on_starts_no_leave() {
        let (alice, bob) = (device(), device());
        let relay = ScriptedRelay::start();
        let group = founded(&alice.manager, &relay, vec![package_of(&bob).await]).await;
        let offered = relay.offers();

        for hold in [DriveHold::Foreground, background(true), background(false)] {
            assert_eq!(
                carried_on(&alice.manager, &group, NOW_MS, hold)
                    .await
                    .expect("answered"),
                LeaveStatus::NotLeaving
            );
        }

        assert!(!leaving(&alice.manager, &group));
        assert_eq!(relay.offers(), offered);
        assert!(!held_as_leaving(&alice.manager, &group).await);
    }

    /// A background hold that may not send forgets nothing of a leave that
    /// still waits for its hand-over, however long ago it was asked, and
    /// does not end it: the next foreground drive hands the circle over and
    /// asks to leave.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_background_carry_on_keeps_a_hand_over_for_the_next_foreground_drive() {
        let (alice, bob) = (device(), device());
        let relay = ScriptedRelay::start();
        let group = founded(&alice.manager, &relay, vec![package_of(&bob).await]).await;
        let him = bob.keys.public_key();
        relay.on_publish(|_| Verdict::Refuse("blocked: not now".to_owned()));
        assert_eq!(
            asked_to_leave(&alice.manager, &group, NOW_MS).await,
            LeaveStatus::Pending,
            "premise: the relay took no hand-over"
        );
        let (alice, window) = restarted_a_minute_on(alice);
        relay.on_publish(|_| Verdict::Keep);
        let offered = relay.offers();

        for now_ms in [NOW_MS, NOW_MS + 25 * HOUR_MS] {
            assert!(matches!(
                carried_on(&alice.manager, &group, now_ms, background(false)).await,
                Err(CircleError::ForegroundOnly)
            ));
            assert_eq!(relay.offers(), offered, "something was sent");
            assert_eq!(kept(&alice.manager, &group), Some(him));
            assert!(held_as_leaving(&alice.manager, &group).await);
        }

        let _drive = driven_at(&alice.manager, NOW_MS).await;
        assert!(admins(&alice.manager, &group).contains(&him.to_bytes()));
        assert!(alice
            .manager
            .host()
            .drive()
            .await
            .expect("a hold")
            .leave_in_progress(&group)
            .expect("read"));
        window.advance_ms(60_000);
        let drive = driven_at(&alice.manager, NOW_MS + LEAVE_BOUND_MS).await;
        assert_eq!(drive.left.len(), 1);
    }

    /// Past its bound a leave is ended by a background hold the user's
    /// choices let send, once it has asked the relay, and by no other.
    #[tokio::test(flavor = "multi_thread")]
    async fn only_a_background_hold_that_may_send_ends_a_leave_past_its_bound() {
        let relay = ScriptedRelay::start();
        let (alice, _bob, group) = no_admin(&[&relay]).await;
        relay.on_publish(|_| Verdict::HangUp);
        assert_eq!(
            asked_to_leave(&alice.manager, &group, NOW_MS).await,
            LeaveStatus::Pending,
            "premise: no relay answered"
        );
        let alice = restarted(alice);
        let past = NOW_MS + 25 * HOUR_MS;

        assert_eq!(
            carried_on(&alice.manager, &group, past, background(false))
                .await
                .expect("answered"),
            LeaveStatus::Pending
        );
        assert!(held_as_leaving(&alice.manager, &group).await);
        let offered = relay.offers();
        assert_eq!(
            carried_on(&alice.manager, &group, past, background(true))
                .await
                .expect("answered"),
            LeaveStatus::Completed
        );
        assert!(relay.offers() > offered, "ended with the relay not tried");
        assert_eq!(rows(&alice.manager), 0);
    }

    /// A drive names each circle whose leave ended by both ids it had, the
    /// routing id as its row held it before it went.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_drive_names_a_left_circle_by_the_routing_id_its_row_held() {
        let relay = ScriptedRelay::start();
        let (alice, _bob, group) = no_admin(&[&relay]).await;
        let _asked = asked_to_leave(&alice.manager, &group, NOW_MS).await;

        let drive = driven_at(&alice.manager, NOW_MS + LEAVE_BOUND_MS).await;

        assert_eq!(rows(&alice.manager), 0, "premise: its row is gone");
        assert_eq!(drive.left.len(), 1);
        assert!(drive.left.iter().all(|left| left.group == group));
        assert_eq!(drive.left[0].nostr_group_id, ROUTING);
    }

    // ---------- Leaving a circle that has ended ----------

    /// How a circle ended for everyone in it.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum EndedAs {
        Disbanded,
        Reinitialized,
    }

    const EVERY_ENDING: [EndedAs; 2] = [EndedAs::Disbanded, EndedAs::Reinitialized];

    fn ended_as(manager: &CircleManager, group: &GroupId, ending: EndedAs) {
        match ending {
            EndedAs::Disbanded => disbanded(manager, group),
            EndedAs::Reinitialized => reinitialized(manager, group),
        }
    }

    /// The tombstone of a circle a successor replaced, written to the
    /// engine's record of `group` as the engine writes it.
    fn reinitialized(manager: &CircleManager, group: &GroupId) {
        use cgka_traits::storage::GroupStorage as _;
        let store = manager.host().store();
        let mut record = store.get_group(group).expect("the record");
        record.reinitialized = Some(replaced_by(
            record.epoch,
            member_id(&manager.host().identity_pubkey()),
        ));
        store
            .put_group_keeping_roster(&record)
            .expect("the tombstone is kept");
    }

    fn fixes(manager: &CircleManager) -> usize {
        manager
            .storage
            .snapshot_last_known_for_circle(&ROUTING, now_secs_i64())
            .expect("the fixes")
            .len()
    }

    fn now_secs_i64() -> i64 {
        chrono::Utc::now().timestamp()
    }

    fn a_kept_fix(manager: &CircleManager, sender: &PublicKey) {
        manager
            .upsert_last_known_location(&crate::circle::LastKnownLocation {
                nostr_group_id: ROUTING,
                sender_pubkey: sender.to_hex(),
                latitude: 48.2,
                longitude: 16.3,
                geohash: "u2ed".to_owned(),
                display_name: None,
                timestamp: now_secs_i64(),
                expires_at: now_secs_i64() + 60,
                purge_after: 0,
                updated_at: now_secs_i64(),
            })
            .expect("kept");
        assert_eq!(fixes(manager), 1, "premise: a fix is kept");
    }

    /// What is left of a circle that had ended once its leave is done: no
    /// row, no fix, nothing owed; a disbanded circle's tombstone, and
    /// nothing of a replaced one.
    async fn nothing_but_a_tombstone(manager: &CircleManager, group: &GroupId, ending: EndedAs) {
        assert_eq!(rows(manager), 0, "{ending:?}");
        assert_eq!(fixes(manager), 0, "{ending:?}");
        assert!(!leaving(manager, group), "{ending:?}");
        assert_eq!(kept(manager, group), None, "{ending:?}");
        assert!(left_list(manager).is_empty(), "{ending:?}");
        let record = manager
            .host()
            .drive()
            .await
            .expect("a hold")
            .group_record(group);
        assert_eq!(
            record.is_ok_and(|record| record.disbanded.is_some()),
            ending == EndedAs::Disbanded,
            "{ending:?}"
        );
        assert!(
            ending == EndedAs::Disbanded || !live(manager).contains(group),
            "{ending:?}: the circle is still live"
        );
    }

    /// Leaving a circle that has ended for everyone ends on this device in
    /// the call, whether or not a leave was asked before it ended, and sends
    /// nothing.
    #[tokio::test(flavor = "multi_thread")]
    async fn leaving_a_circle_that_has_ended_ends_at_once_and_sends_nothing() {
        for ending in EVERY_ENDING {
            for asked_before in [false, true] {
                let (alice, bob) = (device(), device());
                let relay = ScriptedRelay::start();
                let group = founded(&alice.manager, &relay, vec![package_of(&bob).await]).await;
                a_kept_fix(&alice.manager, &bob.keys.public_key());
                if asked_before {
                    mark(&alice.manager, &group, NOW_MS);
                }
                ended_as(&alice.manager, &group, ending);
                let offered = relay.offers();

                let left = alice.manager.leave_circle_driven(&group, NOW_MS).await;

                assert!(
                    left.is_ok_and(|left| left.status == LeaveStatus::Completed),
                    "{ending:?}, asked before {asked_before}: the leave did not end"
                );
                assert_eq!(relay.offers(), offered, "{ending:?}: something was sent");
                nothing_but_a_tombstone(&alice.manager, &group, ending).await;

                let alice = restarted(alice);
                let _drive = driven_at(&alice.manager, NOW_MS).await;
                nothing_but_a_tombstone(&alice.manager, &group, ending).await;
                assert_eq!(relay.offers(), offered, "{ending:?}: something was sent");
            }
        }
    }

    /// A process that dies between the end of the leave and the forget
    /// leaves only the forget owed, which the next open's drive makes.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_leave_of_an_ended_circle_cut_short_owes_only_its_forget() {
        for ending in EVERY_ENDING {
            let (alice, bob) = (device(), device());
            let relay = ScriptedRelay::start();
            let group = founded(&alice.manager, &relay, vec![package_of(&bob).await]).await;
            a_kept_fix(&alice.manager, &bob.keys.public_key());
            ended_as(&alice.manager, &group, ending);
            alice
                .manager
                .storage
                .delete_left_circle(&group, true)
                .expect("the row is deleted");
            assert_eq!(rows(&alice.manager), 0);
            assert_eq!(fixes(&alice.manager), 0);
            let offered = relay.offers();

            let alice = restarted(alice);
            assert_eq!(
                left_list(&alice.manager),
                std::slice::from_ref(&group),
                "premise: the forget is owed"
            );
            let _drive = driven_at(&alice.manager, NOW_MS).await;

            nothing_but_a_tombstone(&alice.manager, &group, ending).await;
            assert_eq!(relay.offers(), offered);
        }
    }

    /// The leave marked at `at_ms` with nothing asked of MDK, as a process
    /// that ends there leaves it.
    fn mark(manager: &CircleManager, group: &GroupId, at_ms: u64) {
        let at_secs = i64::try_from(at_ms / 1_000).expect("a time");
        manager
            .storage
            .mark_leave_intent(group, at_secs, None)
            .expect("marked");
    }

    /// The tombstone of a circle `creator` replaced at `epoch`.
    pub(super) fn replaced_by(
        epoch: EpochId,
        creator: MemberId,
    ) -> cgka_traits::group::ReInitTombstone {
        cgka_traits::group::ReInitTombstone {
            old_group_epoch: epoch,
            old_ciphersuite: 1,
            new_group_id: GroupId::from_slice(&[0x77; 32]),
            new_version: 1,
            new_ciphersuite: 1,
            new_extensions_tls: Vec::new(),
            primary_creator: creator,
            old_creator_leaf_index: 0,
            primary_creator_signature_key: Vec::new(),
            local_was_committer_leaf: false,
            old_leaf_keys: Vec::new(),
            former_members: Vec::new(),
            origin_commit_id: None,
            commit_digest: [0; 32],
            openmls_reinit_info: None,
            resumption_psk_erased: false,
            staged_creator_offers: None,
            settled_at: 0,
            abandonment_deadline: 0,
            dismissed: false,
            announced: true,
            accepted_reinit_welcomes: Vec::new(),
        }
    }
}

// ── The receive side's tests: persist, recovery, invitations, the directory ──
//
// A module of its own, outside `mod tests` below.
#[cfg(test)]
mod receive_tests {
    use std::sync::atomic::AtomicI64;
    use std::time::Duration;

    use cgka_engine::ManualConvergenceClock;
    use cgka_traits::{SystemWallClock, Timestamp, TransportDeliveryPlane, WallClock};

    use super::*;
    use crate::circle::relay_prefs::RelayType;
    use crate::circle::types::CircleType;
    use crate::nostr::mls::host_tests::{circle_request_at, HandUptime};
    use crate::nostr::mls::{build_kp_maintenance_events, ingest, ScreenedIngest};
    use crate::relay::fanout::{welcome_states, EvolutionStatus, LocationSeal, WelcomeState};
    use crate::relay::maintenance::{key_package_from_event, OwnCell};
    use crate::relay::runtime_transport::MaintenanceStopped;
    use crate::relay::scripted_relay::{Frame, ScriptedRelay, Verdict};

    const ROUTING: [u8; 32] = [0x3c; 32];

    /// The system's wall clock, moved by as many seconds as a test says.
    #[derive(Default)]
    struct Wall(AtomicI64);

    impl Wall {
        /// To `secs` of unix time, from where it runs on.
        fn to(&self, secs: u64) {
            let ahead = i64::try_from(secs).expect("a time")
                - i64::try_from(SystemWallClock.now().0).expect("a time");
            self.0.store(ahead, Ordering::Release);
        }
    }

    impl WallClock for Wall {
        fn now(&self) -> Timestamp {
            Timestamp(
                SystemWallClock
                    .now()
                    .0
                    .saturating_add_signed(self.0.load(Ordering::Acquire)),
            )
        }

        fn now_ms(&self) -> u64 {
            SystemWallClock
                .now_ms()
                .saturating_add_signed(self.0.load(Ordering::Acquire) * 1_000)
        }
    }

    /// An account on a device of its own. Its session reads `wall` for the
    /// time and `window` for MDK's convergence window, which stands still
    /// until a test moves it.
    struct Device {
        manager: CircleManager,
        keys: Keys,
        dir: tempfile::TempDir,
        wall: Arc<Wall>,
        uptime: Arc<HandUptime>,
        window: Arc<ManualConvergenceClock>,
    }

    impl Device {
        fn hex(&self) -> String {
            self.keys.public_key().to_hex()
        }

        fn id(&self) -> MemberId {
            member_id(&self.keys.public_key())
        }

        /// To `secs` on the wall, and past the spacing of the session's
        /// maintenance passes.
        fn to(&self, secs: u64) {
            self.wall.to(secs);
            self.uptime.advance(Duration::from_mins(1));
        }
    }

    /// A manager over `dir`, opened as [`CircleManager::new_unencrypted`]
    /// opens one, on the clocks given.
    fn opened(
        dir: &Path,
        keys: &Keys,
        wall: Arc<Wall>,
        uptime: Arc<HandUptime>,
        window: Arc<ManualConvergenceClock>,
    ) -> CircleManager {
        use crate::nostr::mls::{StorageConfig, TestOpening};
        let storage =
            Arc::new(CircleStorage::new(&dir.join(CIRCLES_DB_FILENAME), None).expect("the rows"));
        let relays = Arc::new(RelayManager::new());
        let host = SessionHost::open_for_test(TestOpening {
            db_path: StorageConfig::new(dir).database_path(),
            key: StorageConfig::test_sqlcipher_key().unwrap_or_else(|_| panic!("a key")),
            keys,
            client: relays.publish_client().clone(),
            latch: Arc::default(),
            notes: storage.clone(),
            marker: storage.clone(),
            wall,
            uptime,
            entropy: Arc::new(marmot_session::OsEntropy),
            convergence: Some(window),
        })
        .unwrap_or_else(|_| panic!("a session"));
        CircleManager::over(dir, keys, storage, relays, Arc::new(host))
    }

    fn device() -> Device {
        let dir = tempfile::tempdir().expect("a directory");
        let keys = Keys::generate();
        let wall = Arc::new(Wall::default());
        let uptime = Arc::new(HandUptime::default());
        let window = Arc::new(ManualConvergenceClock::new(0, SystemWallClock.now_ms()));
        let manager = opened(
            dir.path(),
            &keys,
            wall.clone(),
            uptime.clone(),
            window.clone(),
        );
        Device {
            manager,
            keys,
            dir,
            wall,
            uptime,
            window,
        }
    }

    /// The same account in a new process, the session and the rows
    /// reopened, with `between` run on the closed session store.
    fn restarted_after(
        device: Device,
        between: impl FnOnce(&Path, &storage_sqlite::SqlCipherKey),
    ) -> Device {
        use crate::nostr::mls::StorageConfig;
        let Device {
            manager,
            keys,
            dir,
            wall,
            uptime,
            window,
        } = device;
        drop(manager);
        between(
            &StorageConfig::new(dir.path()).database_path(),
            &StorageConfig::test_sqlcipher_key().unwrap_or_else(|_| panic!("a key")),
        );
        let manager = opened(
            dir.path(),
            &keys,
            wall.clone(),
            uptime.clone(),
            window.clone(),
        );
        Device {
            manager,
            keys,
            dir,
            wall,
            uptime,
            window,
        }
    }

    fn restarted(device: Device) -> Device {
        restarted_after(device, |_, _| {})
    }

    fn endpoint(relay: &ScriptedRelay) -> TransportEndpoint {
        TransportEndpoint(relay.url().to_owned())
    }

    async fn package_of(device: &Device) -> KeyPackage {
        let minted = build_kp_maintenance_events(
            device.manager.host(),
            &device.keys,
            &["wss://packages.example.com".to_owned()],
            None,
            None,
        )
        .await
        .expect("a key package");
        key_package_from_event(&minted.event).expect("a package")
    }

    fn row(manager: &CircleManager, group: &GroupId, routing_id: [u8; 32]) {
        let circle = Circle {
            mls_group_id: group.clone(),
            nostr_group_id: routing_id,
            display_name: "Test".to_owned(),
            circle_type: CircleType::LocationSharing,
            relays: Vec::new(),
            created_at: 1,
            updated_at: 1,
        };
        let membership = CircleMembership {
            mls_group_id: group.clone(),
            status: MembershipStatus::Accepted,
            inviter_pubkey: None,
            invited_at: 1,
            responded_at: Some(1),
        };
        manager
            .storage
            .record_joined_circle(&circle, &membership, &[])
            .expect("the row is kept");
    }

    /// A circle founded straight on the session with `members`, routed on
    /// `relay`, and its row.
    async fn founded(
        manager: &CircleManager,
        relay: &ScriptedRelay,
        members: Vec<KeyPackage>,
    ) -> GroupId {
        let request = circle_request_at(ROUTING, &[endpoint(relay)], members);
        let mut d = manager.host().drive().await.expect("a hold");
        let (group, _unread) = d
            .create_group(request)
            .await
            .unwrap_or_else(|_| panic!("the circle is created"));
        row(manager, &group, ROUTING);
        crate::relay::fanout::reroute(&**d, manager.host(), &[], &group);
        drop(d);
        group
    }

    /// A location `sender` sent to `group`, as the runtime hands one back.
    fn location_from(group: &GroupId, sender: &MemberId, message: u8) -> GroupEvent {
        let fix = serde_json::to_string(&LocationMessage::new(48.2, 16.3)).expect("a fix");
        let inner = serde_json::json!({
            "kind": crate::nostr::KIND_LOCATION_UPDATE,
            "content": fix,
        });
        GroupEvent::MessageReceived {
            group_id: group.clone(),
            message_id: MessageId::new(vec![message; 32]),
            sender: sender.clone(),
            sender_leaf_index: None,
            epoch: cgka_traits::types::EpochId(0),
            payload: inner.to_string().into_bytes(),
            retention: None,
            authority: None,
            encrypted_media_secret: None,
        }
    }

    /// The senders whose fix is stored under `routing_id`.
    fn stored_senders(manager: &CircleManager, routing_id: &[u8; 32]) -> Vec<String> {
        let mut senders: Vec<String> = manager
            .storage
            .snapshot_last_known_for_circle(routing_id, chrono::Utc::now().timestamp())
            .expect("the rows are read")
            .into_iter()
            .map(|row| row.sender_pubkey)
            .collect();
        senders.sort();
        senders
    }

    fn locations(results: &[LocationMessageResult]) -> Vec<String> {
        results
            .iter()
            .filter_map(|result| match result {
                LocationMessageResult::Location { sender_pubkey, .. } => {
                    Some(sender_pubkey.clone())
                }
                _ => None,
            })
            .collect()
    }

    // ---------- Two devices and three ----------

    /// The gift wraps `inbox` was sent, oldest first.
    fn wraps(inbox: &ScriptedRelay) -> Vec<Event> {
        inbox
            .published()
            .into_iter()
            .filter(|event| event.kind == Kind::GiftWrap)
            .collect()
    }

    /// The circle's group messages `relay` was sent, oldest first.
    fn messages(relay: &ScriptedRelay) -> Vec<Event> {
        relay
            .published()
            .into_iter()
            .filter(|event| event.kind == Kind::MlsGroupMessage)
            .collect()
    }

    /// Alice's circle on `relay`, founded with `invited`, each of whom is
    /// sent their Welcome on an inbox of their own: the circle, and each
    /// invitee's gift wrap in the order invited.
    async fn invited(
        alice: &Device,
        relay: &ScriptedRelay,
        invited: &[&Device],
    ) -> (GroupId, Vec<Event>) {
        let mut packages = Vec::new();
        let mut inboxes = Vec::new();
        for device in invited {
            let inbox = ScriptedRelay::start();
            alice
                .manager
                .host()
                .routing()
                .set_inbox(member_id(&device.keys.public_key()), vec![endpoint(&inbox)]);
            packages.push(package_of(device).await);
            inboxes.push(inbox);
        }
        let group = founded(&alice.manager, relay, packages).await;
        let welcomes = inboxes
            .iter()
            .map(|inbox| {
                let sent = wraps(inbox);
                assert_eq!(sent.len(), 1, "premise: one Welcome reached the inbox");
                sent[0].clone()
            })
            .collect();
        (group, welcomes)
    }

    /// `device` shown the invitation `wrap` carries, and accepting it.
    async fn joins(device: &Device, wrap: &Event) -> CircleWithMembers {
        let _shown = device
            .manager
            .process_gift_wrapped_invitation(&device.keys, wrap)
            .await
            .expect("the invitation is shown");
        device
            .manager
            .accept_invitation(&wrap.id)
            .await
            .expect("joined")
    }

    /// `event` with every byte its own but the signature, once with another
    /// event's and once with another key's over its id: only the signature
    /// tells either from the event (Security Rule 16).
    fn wrongly_signed(event: &Event) -> [Event; 2] {
        use nostr::prelude::{EventBuilder, FinalizeEvent as _};

        let other = Keys::generate();
        let elsewhere = EventBuilder::new(Kind::TextNote, "another event")
            .finalize(&other)
            .expect("signed");
        [elsewhere.sig, other.sign_schnorr(event.id.as_bytes())].map(|sig| {
            let mut forged = event.clone();
            forged.sig = sig;
            assert!(
                forged.verify_id() && !forged.verify_signature(),
                "premise: only the signature is wrong"
            );
            forged
        })
    }

    /// `event` with a field changed under its own id and signature, once its
    /// content and once its tags: the signature covers the id alone, so only
    /// the id tells either from the event (Security Rule 16).
    fn altered(event: &Event) -> [Event; 2] {
        let mut content = event.clone();
        content.content.push('A');
        let mut tag = event.clone();
        tag.tags.push(nostr::prelude::Tag::hashtag("altered"));
        for forged in [&content, &tag] {
            assert!(
                forged.verify_signature() && !forged.verify_id(),
                "premise: only the id is wrong"
            );
        }
        [content, tag]
    }

    /// Alice's circle on a relay with Bob joined through his invitation.
    async fn pair() -> (Device, Device, ScriptedRelay, GroupId) {
        let (alice, bob) = (device(), device());
        let relay = ScriptedRelay::start();
        let (group, welcomes) = invited(&alice, &relay, &[&bob]).await;
        let _circle = joins(&bob, &welcomes[0]).await;
        (alice, bob, relay, group)
    }

    /// A location `device` seals for the circle now.
    async fn fix_from(device: &Device, group: &GroupId) -> Event {
        device
            .manager
            .seal_location_for_test(group, &LocationMessage::new(48.2, 16.3))
            .await
            .expect("sealed")
            .0
    }

    /// Alice's removal of `member`: the commit as the circle's relay was
    /// sent it.
    async fn removal(
        alice: &Device,
        relay: &ScriptedRelay,
        group: &GroupId,
        member: &Device,
    ) -> Event {
        let before = messages(relay).len();
        let removed = alice
            .manager
            .remove_members_driven(group, &[member.hex()])
            .await
            .expect("removed");
        assert!(
            matches!(removed.status, EvolutionStatus::Confirmed),
            "premise: the removal is confirmed"
        );
        let sent = messages(relay).split_off(before);
        assert_eq!(sent.len(), 1, "premise: one commit");
        sent[0].clone()
    }

    /// `event` taken in by `device` in the hold `rx` as a plane takes one
    /// in: what the runtime handed back, stored by nothing yet.
    async fn drained(device: &Device, rx: &mut Receive<'_>, event: &Event) -> Vec<GroupEvent> {
        let taken = ingest(
            rx,
            device.manager.host(),
            device.manager.receive_state(),
            &VerifiedEvent::from_pool(event.clone()),
            TransportDeliveryPlane::Group,
            false,
        )
        .await;
        match taken {
            Ok(ScreenedIngest::Ingested(ingested)) => ingested.effects.events,
            _ => panic!("premise: the event is handed to the runtime"),
        }
    }

    /// What a peer decrypts of a location this device sent: an unsigned inner
    /// event of the location kind, naming this device, with no tags — the
    /// kind alone says what it is.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_sent_location_reads_as_the_location_kind_with_no_tags_and_its_sender() {
        let (alice, bob, relay, group) = pair().await;
        let before = messages(&relay).len();
        let fix = LocationMessage::new(48.2, 16.3);
        let sent = alice
            .manager
            .seal_location_driven(&group, &fix, DriveMode::Full, 0)
            .await
            .expect("answered");
        assert!(
            matches!(sent.seal, LocationSeal::Sealed { .. }),
            "premise: the location is sealed"
        );
        let left = messages(&relay).split_off(before);
        assert_eq!(left.len(), 1, "premise: one event left the device");

        let mut rx = bob
            .manager
            .host()
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        let events = drained(&bob, &mut rx, &left[0]).await;
        drop(rx);
        let read: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                GroupEvent::MessageReceived {
                    sender, payload, ..
                } => Some((sender, payload)),
                _ => None,
            })
            .collect();
        let [(sender, payload)] = read[..] else {
            panic!("premise: Bob reads one message");
        };
        assert!(*sender == alice.id(), "another member is named the sender");
        let inner: serde_json::Value = serde_json::from_slice(payload).expect("an inner event");
        assert_eq!(inner["kind"], KIND_LOCATION_UPDATE);
        assert!(
            inner["tags"].as_array().is_some_and(Vec::is_empty),
            "the location carries a tag"
        );
        assert!(
            inner["pubkey"] == alice.hex(),
            "the inner event names another sender"
        );
        assert!(inner.get("sig").is_none(), "the inner event is signed");
        assert!(
            inner["content"] == fix.to_string().expect("a fix"),
            "another location was read"
        );
    }

    /// A gift wrap handed in under a signature that does not verify, or with
    /// a field its id does not cover, is no invitation: the answer is the
    /// fixed one, nothing is held or joined, and the wrap itself is still an
    /// invitation after it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_gift_wrap_whose_id_or_signature_does_not_verify_is_no_invitation() {
        let (alice, bob) = (device(), device());
        let relay = ScriptedRelay::start();
        let (group, welcomes) = invited(&alice, &relay, &[&bob]).await;
        let shown = |wrap: Event| {
            let bob = &bob;
            async move {
                bob.manager
                    .process_gift_wrapped_invitation(&bob.keys, &wrap)
                    .await
            }
        };
        let CircleError::Mls(fixed) = not_an_invitation() else {
            panic!("no invitation is not a session error");
        };
        let forgeries = wrongly_signed(&welcomes[0])
            .into_iter()
            .chain(altered(&welcomes[0]));
        for forged in forgeries {
            // MDK's own check would give the same answer to a preview, so
            // Haven's is asked by itself: nothing reaches the session
            // without what it returns.
            assert!(
                checked_wrap(&forged).is_err(),
                "a forged gift wrap is taken for a verified one"
            );
            let Err(refused) = shown(forged).await else {
                panic!("a forged gift wrap was shown as an invitation");
            };
            assert!(
                matches!(refused, CircleError::Mls(said) if said == fixed),
                "refused in other words"
            );
            assert!(
                bob.manager.pending_welcomes.is_empty(),
                "a forged gift wrap is held"
            );
        }
        assert!(
            shown(welcomes[0].clone()).await.is_ok(),
            "the forgeries cost Bob his invitation"
        );
        let joined = bob
            .manager
            .accept_invitation(&welcomes[0].id)
            .await
            .expect("joined");
        assert!(
            joined.circle.mls_group_id == group,
            "the wrap itself joined another circle"
        );
    }

    // ---------- Persist ----------

    /// A hold folds more than one batch. The session's snapshot is read
    /// again only when a hold ends, so a batch is judged against what the
    /// hold itself reads: a removal an earlier batch of the hold applied
    /// declines the removed member's fix in a later one.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_roster_change_in_an_earlier_batch_of_a_hold_is_seen_by_a_later_batchs_persist() {
        let (alice, bob) = (device(), device());
        let relay = ScriptedRelay::start();
        let group = founded(&alice.manager, &relay, vec![package_of(&bob).await]).await;
        let bob_id = member_id(&bob.keys.public_key());
        let bob_hex = bob.keys.public_key().to_hex();
        let snapshot_lists_bob = || {
            alice
                .manager
                .host()
                .read_groups(|groups| groups.member_pubkeys(&group))
                .is_ok_and(|members| members.contains(&bob_hex))
        };

        let mut d = alice.manager.host().drive().await.expect("a hold");
        let earlier = alice
            .manager
            .persist(&mut d, &[location_from(&group, &bob_id, 1)]);
        assert_eq!(locations(&earlier), [bob_hex.as_str()], "premise: a member");
        let removed = alice
            .manager
            .publishing()
            .remove_members(&mut d, &group, vec![bob_id.clone()])
            .await
            .expect("removed");
        assert!(matches!(removed.status, EvolutionStatus::Confirmed));
        assert!(
            snapshot_lists_bob(),
            "premise: the snapshot is the one from before the hold"
        );
        alice
            .manager
            .storage
            .remove_last_known_circle(&ROUTING)
            .expect("the earlier fix is taken out");

        let later = alice
            .manager
            .persist(&mut d, &[location_from(&group, &bob_id, 2)]);
        drop(d);

        assert_eq!(locations(&later), Vec::<String>::new());
        assert_eq!(
            stored_senders(&alice.manager, &ROUTING),
            Vec::<String>::new()
        );
        assert!(!snapshot_lists_bob());
    }

    /// How often `circle_health` has been written since the first call.
    fn health_writes(manager: &CircleManager) -> i64 {
        let conn = manager.storage.conn().lock().expect("the store");
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS test_health_writes (n INTEGER);
             CREATE TRIGGER IF NOT EXISTS test_count_health BEFORE INSERT ON circle_health
             BEGIN INSERT INTO test_health_writes VALUES (1); END;",
        )
        .expect("the counter");
        conn.query_row("SELECT count(*) FROM test_health_writes", [], |row| {
            row.get(0)
        })
        .expect("counted")
    }

    /// The repair gates' two facts are written once per circle and batch,
    /// whichever path took the batch in; a call of this device's own also
    /// stamps the peer's fix, which no plane does for it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_batch_stamps_each_repair_gates_fact_once_on_every_path() {
        for (plane, writes) in [(true, 2), (false, 3)] {
            let (alice, bob) = (device(), device());
            let relay = ScriptedRelay::start();
            let group = founded(&alice.manager, &relay, vec![package_of(&bob).await]).await;
            let bob_id = member_id(&bob.keys.public_key());
            let moved = |from: u64| GroupEvent::EpochChanged {
                group_id: group.clone(),
                from: cgka_traits::types::EpochId(from),
                to: cgka_traits::types::EpochId(from + 1),
            };
            let batch = [
                location_from(&group, &bob_id, 1),
                moved(1),
                location_from(&group, &bob_id, 2),
                moved(2),
            ];
            assert_eq!(health_writes(&alice.manager), 0, "premise");

            if plane {
                let _handed = alice.manager.persist_for_routing(&batch).await;
                assert_eq!(health_writes(&alice.manager), 0, "stored and stamped");
                alice.manager.note_inbound_group_events(&batch);
            } else {
                let mut d = alice.manager.host().drive().await.expect("a hold");
                let _handed = alice.manager.persist(&mut d, &batch);
                drop(d);
            }

            assert_eq!(health_writes(&alice.manager), writes, "plane: {plane}");
            let state = alice
                .manager
                .circle_rotation_state(&ROUTING)
                .expect("the rotation state");
            assert!(state.last_inbound_event_at_ms.is_some());
            assert!(state.last_epoch_change_seen_at_ms.is_some());
        }
    }

    /// Only what another member sent is inbound traffic to the repair gate:
    /// not this device's own message, nor its own commit, nor an object the
    /// engine refused unread, which anyone can send.
    #[tokio::test(flavor = "multi_thread")]
    async fn only_another_members_authenticated_traffic_is_inbound_to_the_repair_gate() {
        use cgka_traits::types::EpochId;

        let (alice, bob) = (device(), device());
        let relay = ScriptedRelay::start();
        let group = founded(&alice.manager, &relay, vec![package_of(&bob).await]).await;
        let own = member_id(&alice.keys.public_key());
        let inbound_at = || {
            alice
                .manager
                .circle_rotation_state(&ROUTING)
                .expect("the rotation state")
                .last_inbound_event_at_ms
        };
        let none_of_it = [
            location_from(&group, &own, 1),
            GroupEvent::EpochChanged {
                group_id: group.clone(),
                from: EpochId(1),
                to: EpochId(2),
            },
            GroupEvent::GroupStateChanged {
                group_id: group.clone(),
                epoch: EpochId(2),
                actor: Some(own),
                change: GroupStateChange::GroupAvatarChanged,
                origin_commit_id: None,
            },
            GroupEvent::TransportObjectResourceRefused {
                group_id: group.clone(),
                message_id: MessageId::new(vec![2; 32]),
                resource: cgka_traits::ingest::InboundResourceLimit::TransportDeferredCapacity,
            },
        ];
        let mut d = alice.manager.host().drive().await.expect("a hold");
        let _handed = alice.manager.persist(&mut d, &none_of_it);
        alice.manager.note_inbound_group_events(&none_of_it);
        assert_eq!(inbound_at(), None);

        let lost = GroupEvent::CommitRolledBack {
            group_id: group.clone(),
            invalidated_commit_id: MessageId::new(vec![3; 32]),
        };
        for theirs in [
            location_from(&group, &member_id(&bob.keys.public_key()), 4),
            lost,
        ] {
            alice
                .manager
                .storage
                .conn()
                .lock()
                .expect("the store")
                .execute("DELETE FROM circle_health", [])
                .expect("cleared");
            let _handed = alice.manager.persist(&mut d, &[theirs]);
            assert!(inbound_at().is_some());
        }
        drop(d);
    }

    /// What a receive plane in `mode` does with `event`, MDK's convergence
    /// window passed over it: the event ingested and its circle advanced in
    /// one hold, then, the hold released, the batch handed to the manager
    /// and the directory pass it asks for run. What the plane was handed.
    async fn taken_in_as(
        device: &Device,
        group: &GroupId,
        event: &Event,
        mode: DriveMode,
    ) -> Vec<LocationMessageResult> {
        let host = device.manager.host();
        let mut rx = host.receive(mode).await.expect("a hold");
        let mut batch = drained(device, &mut rx, event).await;
        device.window.advance_ms(10_000);
        let advanced = device
            .manager
            .receive_state()
            .advance(&mut rx, host, group, Duration::from_secs(5))
            .await;
        if let Ok(Ok(more)) = advanced {
            let _folded = crate::nostr::mls::fold_effects(&rx, host, &more);
            batch.extend(more.events);
        }
        drop(rx);
        let handed = device.manager.persist_for_routing(&batch).await;
        device.manager.note_inbound_group_events(&batch);
        if let Some(verdict) = device.manager.directory_verdict_for_events(&batch) {
            device
                .manager
                .reconcile_member_directory_best_effort(verdict)
                .await;
        }
        handed
    }

    /// [`taken_in_as`] on a plane that only finishes.
    async fn takes_in(
        device: &Device,
        group: &GroupId,
        event: &Event,
    ) -> Vec<LocationMessageResult> {
        taken_in_as(device, group, event, DriveMode::FinishOnly).await
    }

    /// How many outputs the runtime still holds for `device` to store.
    fn owed_outputs(device: &Device) -> usize {
        device
            .manager
            .host()
            .store()
            .list_pending_application_events()
            .expect("the outputs")
            .len()
    }

    /// A fix of Bob's that Alice's runtime has handed out and nothing has
    /// stored: the pair, their relay, the circle and the batch.
    async fn an_unstored_fix() -> (Device, Device, ScriptedRelay, GroupId, Vec<GroupEvent>) {
        let (alice, bob, relay, group) = pair().await;
        let fix = fix_from(&bob, &group).await;
        let mut rx = alice
            .manager
            .host()
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        let batch = drained(&alice, &mut rx, &fix).await;
        drop(rx);
        assert!(
            matches!(batch.as_slice(), [GroupEvent::MessageReceived { .. }]),
            "premise: one location"
        );
        assert_eq!(owed_outputs(&alice), 1, "premise: the runtime holds it");
        (alice, bob, relay, group, batch)
    }

    /// A location the runtime hands back at an open is judged against the
    /// circle as it then stands: its sender, removed since the fix was
    /// handed out, has nothing stored, and the output is settled.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_replayed_location_is_filtered_against_the_circles_current_roster() {
        let (alice, bob, relay, group, _batch) = an_unstored_fix().await;
        let _commit = removal(&alice, &relay, &group, &bob).await;
        let alice = restarted(alice);
        assert_eq!(owed_outputs(&alice), 1, "premise: handed back at the open");

        alice.manager.recover_owed_outputs().await;

        assert_eq!(
            stored_senders(&alice.manager, &ROUTING),
            Vec::<String>::new()
        );
        assert_eq!(owed_outputs(&alice), 0, "a declined fix is settled");
    }

    /// The same recovery stores the fix of a sender the circle still names.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_replayed_location_of_a_member_is_stored_and_acknowledged() {
        let (alice, bob, _relay, _group, _batch) = an_unstored_fix().await;
        let alice = restarted(alice);

        alice.manager.recover_owed_outputs().await;

        assert_eq!(stored_senders(&alice.manager, &ROUTING), [bob.hex()]);
        assert_eq!(owed_outputs(&alice), 0);
    }

    /// A batch holding a member's fix and that member's removal stores
    /// nothing for them and hands nothing of theirs on, whichever came
    /// first: the batch is judged against the circle it leaves.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_removal_and_its_members_location_in_one_batch_store_nothing_for_them() {
        for removal_first in [false, true] {
            let (alice, bob, carol) = (device(), device(), device());
            let relay = ScriptedRelay::start();
            let (group, welcomes) = invited(&alice, &relay, &[&bob, &carol]).await;
            let _bobs = joins(&bob, &welcomes[0]).await;
            let _carols = joins(&carol, &welcomes[1]).await;
            let fix = fix_from(&carol, &group).await;
            let commit = removal(&alice, &relay, &group, &carol).await;

            let host = bob.manager.host();
            let mut rx = host.receive(DriveMode::FinishOnly).await.expect("a hold");
            let location = drained(&bob, &mut rx, &fix).await;
            assert!(
                matches!(location.as_slice(), [GroupEvent::MessageReceived { .. }]),
                "premise: her fix, drained while she is a member"
            );
            let _held = drained(&bob, &mut rx, &commit).await;
            bob.window.advance_ms(10_000);
            let applied = bob
                .manager
                .receive_state()
                .advance(&mut rx, host, &group, Duration::from_secs(5))
                .await
                .unwrap_or_else(|_| panic!("advanced"))
                .unwrap_or_else(|_| panic!("advanced"))
                .events;
            assert!(
                applied.iter().any(|event| matches!(
                    event,
                    GroupEvent::GroupStateChanged {
                        change: GroupStateChange::MemberRemoved { .. },
                        ..
                    }
                )),
                "premise: the removal is in the batch"
            );
            let batch: Vec<GroupEvent> = if removal_first {
                applied.into_iter().chain(location).collect()
            } else {
                location.into_iter().chain(applied).collect()
            };

            let handed = bob.manager.persist(&mut rx, &batch);
            drop(rx);

            assert_eq!(locations(&handed), Vec::<String>::new());
            assert_eq!(stored_senders(&bob.manager, &ROUTING), Vec::<String>::new());
            assert_eq!(owed_outputs(&bob), 0, "the declined fix is settled");
        }
    }

    /// An output is acknowledged to the runtime only once its row is stored
    /// (Security Rule 12): while the row cannot be written the fix is still
    /// handed on, nothing is acknowledged, and the next open hands it back.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_output_whose_row_was_not_written_is_handed_back_at_the_next_open() {
        let (alice, bob, _relay, _group, batch) = an_unstored_fix().await;
        alice
            .manager
            .storage
            .conn()
            .lock()
            .expect("the store")
            .execute_batch(
                "CREATE TRIGGER refuse_fixes BEFORE INSERT ON last_known_locations \
                 BEGIN SELECT RAISE(ABORT, 'refused'); END;",
            )
            .expect("the trigger");

        let handed = alice.manager.persist_for_routing(&batch).await;

        assert_eq!(locations(&handed), [bob.hex()], "still shown this session");
        assert_eq!(
            stored_senders(&alice.manager, &ROUTING),
            Vec::<String>::new()
        );
        assert_eq!(owed_outputs(&alice), 1, "not acknowledged");

        alice
            .manager
            .storage
            .conn()
            .lock()
            .expect("the store")
            .execute_batch("DROP TRIGGER refuse_fixes;")
            .expect("the trigger is dropped");
        let alice = restarted(alice);
        alice.manager.recover_owed_outputs().await;

        assert_eq!(stored_senders(&alice.manager, &ROUTING), [bob.hex()]);
        assert_eq!(owed_outputs(&alice), 0);
    }

    /// A batch a plane hands over once its hold is released is stored and
    /// acknowledged in a hold of the manager's own.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_batch_a_plane_hands_over_is_stored_and_acknowledged() {
        let (alice, bob, _relay, _group, batch) = an_unstored_fix().await;

        let handed = alice.manager.persist_for_routing(&batch).await;

        assert_eq!(locations(&handed), [bob.hex()]);
        assert_eq!(stored_senders(&alice.manager, &ROUTING), [bob.hex()]);
        assert_eq!(owed_outputs(&alice), 0);
    }

    /// With no hold to be had nothing is stored, acknowledged or handed on:
    /// the fix is the next open's.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_batch_handed_over_while_no_hold_is_to_be_had_stores_nothing() {
        let (alice, _bob, _relay, _group, batch) = an_unstored_fix().await;
        alice.manager.host().outrun_for_test();

        let handed = alice.manager.persist_for_routing(&batch).await;

        assert_eq!(locations(&handed), Vec::<String>::new());
        assert_eq!(
            stored_senders(&alice.manager, &ROUTING),
            Vec::<String>::new()
        );
        assert_eq!(owed_outputs(&alice), 1);
    }

    /// An open's recovery that no hold could run stays owed, and is made
    /// before the next routing reconcile and before the next batch a plane
    /// hands over: both precede any pass a plane runs next.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_recovery_no_hold_could_run_is_made_at_the_next_reconcile_or_batch() {
        for by_reconcile in [true, false] {
            let (alice, bob, _relay, _group, _batch) = an_unstored_fix().await;
            let alice = restarted(alice);
            alice.manager.host().outrun_for_test();

            alice.manager.recover_owed_outputs().await;

            assert_eq!(
                stored_senders(&alice.manager, &ROUTING),
                Vec::<String>::new(),
                "premise: no hold was to be had"
            );
            assert!(
                matches!(alice.manager.host().reopen_if_outrun().await, Ok(true)),
                "premise: holds are to be had again"
            );

            if by_reconcile {
                alice.manager.reconcile_routing().await;
            } else {
                let _handed = alice.manager.persist_for_routing(&[]).await;
            }

            assert_eq!(stored_senders(&alice.manager, &ROUTING), [bob.hex()]);
            assert_eq!(owed_outputs(&alice), 0);

            // Made once: a later reconcile takes no hold for it.
            assert!(!alice.manager.recovery_owed.load(Ordering::Acquire));
        }
    }

    /// A fix handed out before its circle's join has its row is kept owed
    /// with the join, and stored by the open that writes the row.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_location_of_a_join_still_owed_its_row_is_stored_once_the_row_stands() {
        let (alice, bob) = (device(), device());
        let relay = ScriptedRelay::start();
        let (group, welcomes) = invited(&alice, &relay, &[&bob]).await;
        handed(&bob, &welcomes[0]).await;
        bob.manager
            .accept_and_die_for_test(&welcomes[0].id)
            .await
            .expect("joined");
        let fix = fix_from(&alice, &group).await;
        let mut rx = bob
            .manager
            .host()
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        let _batch = drained(&bob, &mut rx, &fix).await;
        drop(rx);
        let bob = restarted(bob);
        assert_eq!(owed_outputs(&bob), 2, "premise: the join and the fix");
        refuse(&bob.manager, "INSERT", "contaminated_relays");

        bob.manager.recover_owed_outputs().await;

        assert_eq!(owed_outputs(&bob), 2);
        assert!(stored_senders(&bob.manager, &ROUTING).is_empty());

        allow(&bob.manager, "INSERT", "contaminated_relays");
        let bob = restarted(bob);
        bob.manager.recover_owed_outputs().await;

        assert_eq!(stored_senders(&bob.manager, &ROUTING), [alice.hex()]);
        assert_eq!(owed_outputs(&bob), 0);
    }

    // ---------- Routing ----------

    const MOVED: &str = "wss://moved.example.com";

    fn exec(manager: &CircleManager, sql: &str) {
        manager
            .storage
            .conn()
            .lock()
            .expect("the store")
            .execute_batch(sql)
            .expect("the statement runs");
    }

    /// Every `op` (`INSERT` or `DELETE`) on `table` of the rows fails from
    /// here on.
    fn refuse(manager: &CircleManager, op: &str, table: &str) {
        exec(
            manager,
            &format!(
                "CREATE TRIGGER refuse_{op}_{table} BEFORE {op} ON {table} \
                 BEGIN SELECT RAISE(ABORT, 'refused'); END;"
            ),
        );
    }

    fn allow(manager: &CircleManager, op: &str, table: &str) {
        exec(manager, &format!("DROP TRIGGER refuse_{op}_{table};"));
    }

    fn ledger(manager: &CircleManager) -> Vec<String> {
        manager
            .storage
            .list_contaminated_relays()
            .expect("the ledger")
    }

    /// The relays a receive plane would ask for the circle.
    fn asked_relays(manager: &CircleManager, group: &GroupId) -> Vec<String> {
        manager
            .routable_circles()
            .expect("the circles")
            .into_iter()
            .find(|listed| listed.circle.mls_group_id == *group)
            .map(|listed| listed.circle.relays)
            .unwrap_or_default()
    }

    /// Alice's move of the circle onto [`MOVED`]: the commit as the
    /// circle's relay was sent it.
    async fn relay_change(alice: &Device, relay: &ScriptedRelay, group: &GroupId) -> Event {
        let before = messages(relay).len();
        let moved = alice
            .manager
            .update_circle_relays_driven(group, &[MOVED.to_owned()])
            .await
            .expect("moved");
        assert!(
            matches!(moved.status, EvolutionStatus::Confirmed),
            "premise: the change is confirmed"
        );
        let sent = messages(relay).split_off(before);
        assert_eq!(sent.len(), 1, "premise: one commit");
        sent[0].clone()
    }

    /// What holds a location Bob would seal in a hold of `mode`.
    async fn seal_held(device: &Device, group: &GroupId, mode: DriveMode) -> SendHeld {
        let mut rx = device.manager.host().receive(mode).await.expect("a hold");
        device.manager.publishing().send_held(&mut rx, group)
    }

    /// A peer admin's relay change is followed in the call that applies it:
    /// on return the circle's row lists the new relays, so a plane asks them
    /// at once, and the routing follow is woken.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_relay_change_in_a_batch_is_routable_on_return() {
        use futures::FutureExt as _;
        for foreground in [false, true] {
            let (alice, bob, relay, group) = pair().await;
            let commit = relay_change(&alice, &relay, &group).await;
            assert_ne!(asked_relays(&bob.manager, &group), [MOVED], "premise");
            assert!(
                bob.manager.routing_moved().now_or_never().is_none(),
                "premise"
            );

            let mode = if foreground {
                DriveMode::Full
            } else {
                DriveMode::FinishOnly
            };
            let _handed = taken_in_as(&bob, &group, &commit, mode).await;

            assert_eq!(asked_relays(&bob.manager, &group), [MOVED]);
            assert!(bob.manager.routing_moved().now_or_never().is_some());
        }
    }

    /// The relays a peer admin moved the circle onto are in the
    /// contamination ledger once the change is applied.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_peer_admins_relay_change_enters_the_ledger() {
        let (alice, bob, relay, group) = pair().await;
        let commit = relay_change(&alice, &relay, &group).await;
        assert!(!ledger(&bob.manager).contains(&MOVED.to_owned()), "premise");

        let _handed = takes_in(&bob, &group, &commit).await;

        assert!(ledger(&bob.manager).contains(&MOVED.to_owned()));
    }

    /// While the ledger cannot take the relays a peer admin moved the circle
    /// onto, the circle's row stays where it was and no location is sealed
    /// for it; the next routing reconcile that can write the entry moves the
    /// row, and the circle seals again.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_relay_change_the_ledger_cannot_take_moves_no_row_and_seals_nothing() {
        let (alice, bob, relay, group) = pair().await;
        let commit = relay_change(&alice, &relay, &group).await;
        let before = asked_relays(&bob.manager, &group);
        refuse(&bob.manager, "INSERT", "contaminated_relays");

        let _handed = takes_in(&bob, &group, &commit).await;

        assert_eq!(asked_relays(&bob.manager, &group), before);
        let fix = LocationMessage::new(48.2, 16.3);
        let sealed = bob
            .manager
            .seal_location_driven(&group, &fix, DriveMode::Full, 0)
            .await;
        assert!(sealed.is_err(), "nothing is sealed for relays not recorded");

        allow(&bob.manager, "INSERT", "contaminated_relays");
        bob.manager.reconcile_routing().await;

        assert_eq!(asked_relays(&bob.manager, &group), [MOVED]);
        assert!(ledger(&bob.manager).contains(&MOVED.to_owned()));
        let sealed = bob
            .manager
            .seal_location_driven(&group, &fix, DriveMode::Full, 0)
            .await
            .expect("answered");
        assert!(matches!(sealed.seal, LocationSeal::Sealed { .. }));
    }

    /// A relay change applied by the seal's own advance: nothing is sealed
    /// for the new relays in that call, nor in a later one until the ledger
    /// has taken them.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_relay_change_the_seals_own_advance_applies_waits_for_the_ledger() {
        use crate::nostr::mls::types::{AppComponentData, SendIntent};
        use cgka_traits::app_components::{encode_nostr_routing_v1, NostrRoutingV1};
        let (alice, bob, relay, group) = pair().await;
        let onto = ScriptedRelay::start();
        let before = messages(&relay).len();
        let routing = NostrRoutingV1::new(ROUTING, vec![onto.url().to_owned()]).expect("a routing");
        let mut d = alice.manager.host().drive().await.expect("a hold");
        let made = d
            .send_host_change(SendIntent::UpdateAppComponents {
                group_id: group.clone(),
                updates: vec![AppComponentData {
                    component_id: NOSTR_ROUTING_COMPONENT_ID,
                    data: encode_nostr_routing_v1(&routing).expect("encodes"),
                }],
            })
            .await;
        assert!(matches!(made, Ok(Ok(_))), "premise: the move is made");
        drop(d);
        let commit = messages(&relay).split_off(before).remove(0);
        // Taken in, and applied only once its window has passed.
        let mut rx = bob
            .manager
            .host()
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        let _batch = drained(&bob, &mut rx, &commit).await;
        drop(rx);
        bob.window.advance_ms(10_000);
        refuse(&bob.manager, "INSERT", "contaminated_relays");
        let taken = messages(&onto).len();
        let fix = LocationMessage::new(48.2, 16.3);
        let seal = || {
            bob.manager
                .seal_location_driven(&group, &fix, DriveMode::Full, 0)
        };

        let sealed = seal().await.expect("answered");
        assert!(matches!(
            sealed.seal,
            LocationSeal::Deferred(SendHeld::StoredInput)
        ));
        assert!(
            seal().await.is_err(),
            "the ledger has not taken the new relays"
        );
        assert_eq!(messages(&onto).len(), taken);

        allow(&bob.manager, "INSERT", "contaminated_relays");
        assert!(matches!(
            seal().await.expect("answered").seal,
            LocationSeal::Sealed { .. }
        ));
        assert!(ledger(&bob.manager).contains(&onto.url().to_owned()));
        assert_eq!(messages(&onto).len(), taken + 1);
    }

    /// A relay change applied away from the foreground moves the row in the
    /// same call, and holds the circle's sends for the foreground: nothing
    /// is sealed for the new relays before a full drive has followed them.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_relay_change_applied_in_the_background_holds_the_circles_sends_for_the_foreground() {
        let (alice, bob, relay, group) = pair().await;
        let commit = relay_change(&alice, &relay, &group).await;
        assert_eq!(
            seal_held(&bob, &group, DriveMode::FinishOnly).await,
            SendHeld::Nothing,
            "premise"
        );

        let _handed = takes_in(&bob, &group, &commit).await;

        assert_eq!(asked_relays(&bob.manager, &group), [MOVED]);
        let sealed = bob
            .manager
            .seal_location_driven(
                &group,
                &LocationMessage::new(48.2, 16.3),
                DriveMode::FinishOnly,
                0,
            )
            .await
            .expect("answered");
        assert!(matches!(
            sealed.seal,
            LocationSeal::Deferred(SendHeld::AwaitsForeground)
        ));
    }

    /// Alice's move of `group` onto the routing id `onto`, as an admin on
    /// another client makes one: the commit as the circle's relay was sent
    /// it.
    async fn rotation(
        alice: &Device,
        relay: &ScriptedRelay,
        group: &GroupId,
        onto: [u8; 32],
    ) -> Event {
        use crate::nostr::mls::types::{AppComponentData, SendIntent};
        use cgka_traits::app_components::{encode_nostr_routing_v1, NostrRoutingV1};
        let before = messages(relay).len();
        let routing = NostrRoutingV1::new(onto, vec![relay.url().to_owned()]).expect("a routing");
        let mut d = alice.manager.host().drive().await.expect("a hold");
        let made = d
            .send_host_change(SendIntent::UpdateAppComponents {
                group_id: group.clone(),
                updates: vec![AppComponentData {
                    component_id: NOSTR_ROUTING_COMPONENT_ID,
                    data: encode_nostr_routing_v1(&routing).expect("encodes"),
                }],
            })
            .await;
        assert!(matches!(made, Ok(Ok(_))), "premise: the move is made");
        drop(d);
        let _drive = alice
            .manager
            .drive_foreground(NOW_MS)
            .await
            .expect("driven");
        let sent = messages(relay).split_off(before);
        assert_eq!(sent.len(), 1, "premise: one commit");
        sent[0].clone()
    }

    /// A peer admin's move of a circle onto the routing id of another
    /// circle this device holds is told as a collision in the call that
    /// stores the batch: the row stays where it was, and nothing is sealed
    /// for either circle.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_peers_move_onto_another_circles_routing_id_holds_both() {
        let (alice, bob, relay, group) = pair().await;
        let wrap = another_invitation(&alice, &bob).await;
        handed(&bob, &wrap).await;
        let other = bob
            .manager
            .accept_invitation(&wrap.id)
            .await
            .expect("joined")
            .circle;
        assert_eq!(other.nostr_group_id, [0x4d; 32], "premise");
        let commit = rotation(&alice, &relay, &group, other.nostr_group_id).await;

        let _handed = takes_in(&bob, &group, &commit).await;

        assert_eq!(
            bob.manager
                .host()
                .notes()
                .stands(&group, ChangeNote::RoutingCollision),
            Some(true)
        );
        let row = bob
            .manager
            .storage
            .get_circle(&group)
            .expect("read")
            .expect("a row");
        assert_eq!(row.nostr_group_id, ROUTING);
        for held in [&group, &other.mls_group_id] {
            assert_eq!(
                seal_held(&bob, held, DriveMode::Full).await,
                SendHeld::RoutingCollision
            );
        }
    }

    /// The same when the id is one only a row holds: the other circle is
    /// quarantined, so no route of its own says so, and the batch's persist
    /// reads the rows.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_peers_move_onto_a_routing_id_only_a_row_holds_is_held() {
        use crate::nostr::mls::storage::{
            openmls_group_keys_for_test, stash_openmls_group_state_for_test,
        };
        use crate::nostr::mls::StorageConfig;
        let (alice, bob, relay, group) = pair().await;
        let db = StorageConfig::new(bob.dir.path()).database_path();
        let key = StorageConfig::test_sqlcipher_key().unwrap_or_else(|_| panic!("a key"));
        let before = openmls_group_keys_for_test(&db, &key).unwrap_or_else(|_| panic!("listed"));
        let wrap = another_invitation(&alice, &bob).await;
        handed(&bob, &wrap).await;
        let other = bob
            .manager
            .accept_invitation(&wrap.id)
            .await
            .expect("joined")
            .circle;
        let bob = restarted_after(bob, |db, key| {
            let joined: Vec<_> = openmls_group_keys_for_test(db, key)
                .unwrap_or_else(|_| panic!("listed"))
                .into_iter()
                .filter(|held| !before.contains(held))
                .collect();
            assert_eq!(joined.len(), 1, "premise: the circle joined last");
            stash_openmls_group_state_for_test(db, key, &joined[0])
                .unwrap_or_else(|_| panic!("moved aside"));
        });
        assert!(
            bob.manager
                .host()
                .read_groups(|groups| groups.quarantined_group_ids().contains(&other.mls_group_id)),
            "premise: quarantined"
        );
        assert!(
            !routed(&bob.manager, &other.mls_group_id),
            "premise: unrouted"
        );
        let commit = rotation(&alice, &relay, &group, other.nostr_group_id).await;

        let _handed = takes_in(&bob, &group, &commit).await;

        assert_eq!(
            bob.manager
                .host()
                .notes()
                .stands(&group, ChangeNote::RoutingCollision),
            Some(true)
        );
        assert!(!routed(&bob.manager, &group));
        let row = bob
            .manager
            .storage
            .get_circle(&group)
            .expect("read")
            .expect("a row");
        assert_eq!(row.nostr_group_id, ROUTING);
        assert_eq!(
            seal_held(&bob, &group, DriveMode::Full).await,
            SendHeld::RoutingCollision
        );
    }

    // ---------- Removed by another member ----------

    /// How many fixes the app would be shown for the circle.
    fn shown(manager: &CircleManager) -> usize {
        manager
            .snapshot_last_known_for_circle(&ROUTING, chrono::Utc::now().timestamp())
            .expect("the fixes")
            .len()
    }

    /// Bob holding a fix of Alice's, and Alice's removal of him, which he
    /// has not taken in.
    async fn about_to_be_removed() -> (Device, Device, GroupId, Event) {
        let (alice, bob, relay, group) = pair().await;
        let fix = fix_from(&alice, &group).await;
        let _handed = takes_in(&bob, &group, &fix).await;
        assert_eq!(
            stored_senders(&bob.manager, &ROUTING),
            [alice.hex()],
            "premise: her fix is kept"
        );
        assert_eq!(shown(&bob.manager), 1, "premise: and shown");
        let commit = removal(&alice, &relay, &group, &bob).await;
        (alice, bob, group, commit)
    }

    /// When another member removes this device from a circle, what the
    /// circle's members shared with it is deleted in the call that takes
    /// the removal in, and stays deleted after a restart (D-REMOVED-PURGE).
    #[tokio::test(flavor = "multi_thread")]
    async fn being_removed_from_a_circle_deletes_its_members_positions_at_once_and_for_good() {
        let (_alice, bob, group, commit) = about_to_be_removed().await;

        let _handed = takes_in(&bob, &group, &commit).await;

        assert!(
            bob.manager
                .host()
                .read_groups(|groups| groups.removed(&group)),
            "premise: the removal is applied"
        );
        assert_eq!(stored_senders(&bob.manager, &ROUTING), Vec::<String>::new());
        assert_eq!(shown(&bob.manager), 0);

        let bob = restarted(bob);
        bob.manager.recover_owed_outputs().await;
        assert_eq!(stored_senders(&bob.manager, &ROUTING), Vec::<String>::new());
        assert_eq!(shown(&bob.manager), 0);
    }

    /// A delete that fails is owed: nothing of the circle is shown
    /// meanwhile, and it is made by the next routing reconcile or batch
    /// that can.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_removals_delete_that_fails_is_owed_and_nothing_is_shown_until_it_is_made() {
        for by_reconcile in [true, false] {
            let (_alice, bob, group, commit) = about_to_be_removed().await;
            refuse(&bob.manager, "DELETE", "last_known_locations");

            let _handed = takes_in(&bob, &group, &commit).await;

            assert_eq!(
                stored_senders(&bob.manager, &ROUTING).len(),
                1,
                "premise: the delete failed"
            );
            assert_eq!(shown(&bob.manager), 0);

            allow(&bob.manager, "DELETE", "last_known_locations");
            if by_reconcile {
                bob.manager.reconcile_routing().await;
            } else {
                let mut rx = bob
                    .manager
                    .host()
                    .receive(DriveMode::FinishOnly)
                    .await
                    .expect("a hold");
                let _handed = bob.manager.persist(&mut rx, &[]);
            }

            assert_eq!(stored_senders(&bob.manager, &ROUTING), Vec::<String>::new());
            assert_eq!(shown(&bob.manager), 0);
        }
    }

    /// A delete still failing when the process ends is made by the next
    /// open's recovery, and nothing is shown before it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_removals_delete_owed_at_a_restart_is_made_by_the_opens_recovery() {
        let (_alice, bob, group, commit) = about_to_be_removed().await;
        refuse(&bob.manager, "DELETE", "last_known_locations");
        let _handed = takes_in(&bob, &group, &commit).await;
        allow(&bob.manager, "DELETE", "last_known_locations");

        let bob = restarted(bob);
        assert_eq!(
            stored_senders(&bob.manager, &ROUTING).len(),
            1,
            "premise: still kept"
        );
        assert_eq!(shown(&bob.manager), 0, "and not shown");

        bob.manager.recover_owed_outputs().await;

        assert_eq!(stored_senders(&bob.manager, &ROUTING), Vec::<String>::new());
    }

    /// Between the hold that applies the removal and the manager's own,
    /// which deletes, nothing of the circle is shown.
    #[tokio::test(flavor = "multi_thread")]
    async fn nothing_of_a_circle_is_shown_between_its_removal_and_the_delete() {
        let (_alice, bob, group, commit) = about_to_be_removed().await;
        let host = bob.manager.host();
        let mut rx = host.receive(DriveMode::FinishOnly).await.expect("a hold");
        let mut batch = drained(&bob, &mut rx, &commit).await;
        bob.window.advance_ms(10_000);
        let applied = bob
            .manager
            .receive_state()
            .advance(&mut rx, host, &group, Duration::from_secs(5))
            .await
            .unwrap_or_else(|_| panic!("advanced"))
            .unwrap_or_else(|_| panic!("advanced"));
        batch.extend(applied.events);

        drop(rx);

        assert_eq!(
            stored_senders(&bob.manager, &ROUTING).len(),
            1,
            "premise: nothing has been handed to the manager"
        );
        assert_eq!(shown(&bob.manager), 0);

        let _handed = bob.manager.persist_for_routing(&batch).await;
        assert_eq!(stored_senders(&bob.manager, &ROUTING), Vec::<String>::new());
    }

    /// A fix one plane drained before the removal and hands over after
    /// another plane has folded it is neither kept nor handed on, and its
    /// output is settled.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_fix_handed_over_after_its_circles_removal_is_not_kept() {
        let (alice, bob, relay, group) = pair().await;
        let fix = fix_from(&alice, &group).await;
        let mut rx = bob
            .manager
            .host()
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        let late = drained(&bob, &mut rx, &fix).await;
        drop(rx);
        assert!(
            matches!(late.as_slice(), [GroupEvent::MessageReceived { .. }]),
            "premise: one location, stored by nothing yet"
        );
        let commit = removal(&alice, &relay, &group, &bob).await;
        let _handed = takes_in(&bob, &group, &commit).await;
        assert!(
            bob.manager
                .host()
                .read_groups(|groups| groups.removed(&group)),
            "premise: the removal is applied"
        );

        let handed = bob.manager.persist_for_routing(&late).await;

        assert!(locations(&handed).is_empty());
        assert_eq!(stored_senders(&bob.manager, &ROUTING), Vec::<String>::new());
        assert_eq!(owed_outputs(&bob), 0);
    }

    /// The same while the circle is held for a routing collision: what its
    /// id's traffic may be another circle's does not change whose the kept
    /// positions are.
    #[tokio::test(flavor = "multi_thread")]
    async fn nothing_of_a_removed_circle_is_shown_while_a_collision_holds_it() {
        let (_alice, bob, group, commit) = about_to_be_removed().await;
        refuse(&bob.manager, "DELETE", "last_known_locations");
        let _handed = takes_in(&bob, &group, &commit).await;
        assert_eq!(
            stored_senders(&bob.manager, &ROUTING).len(),
            1,
            "premise: the delete failed"
        );

        let _noted = bob
            .manager
            .host()
            .notes()
            .note(&group, ChangeNote::RoutingCollision);

        assert!(
            bob.manager
                .circle_routed_by(&ROUTING)
                .expect("read")
                .is_none(),
            "premise: held"
        );
        assert_eq!(shown(&bob.manager), 0);
    }

    /// The same however many circles name the routing id: the removed one is
    /// found behind two that stand.
    #[tokio::test(flavor = "multi_thread")]
    async fn nothing_of_a_removed_circle_is_shown_while_two_others_name_its_routing_id() {
        let (_alice, bob, group, commit) = about_to_be_removed().await;
        refuse(&bob.manager, "DELETE", "last_known_locations");
        let _handed = takes_in(&bob, &group, &commit).await;
        assert_eq!(
            stored_senders(&bob.manager, &ROUTING).len(),
            1,
            "premise: the delete failed"
        );
        for other in [[1; 32], [2; 32]] {
            row(&bob.manager, &GroupId::from_slice(&other), ROUTING);
        }
        // The removed circle's row, listed after the other two.
        exec(
            &bob.manager,
            &format!(
                "UPDATE circles SET id = 100 WHERE mls_group_id = X'{}';",
                hex::encode(group.as_slice())
            ),
        );
        assert_eq!(
            bob.manager
                .storage
                .get_all_circles()
                .expect("the circles")
                .len(),
            3,
            "premise"
        );

        assert_eq!(shown(&bob.manager), 0);
    }

    /// MDK makes no request to leave while a commit it just took in settles:
    /// a leave past its bound that finds the circle so has asked no relay,
    /// and ends only once it has.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_leave_past_its_bound_waits_for_a_circle_still_settling() {
        use crate::relay::fanout::LEAVE_BOUND_MS;
        let (alice, bob, relay, group) = pair().await;
        let made = alice
            .manager
            .admin_handoff_driven(&group, &bob.keys.public_key())
            .await
            .expect("handed");
        assert!(matches!(made.status, EvolutionStatus::Confirmed), "premise");
        let commit = messages(&relay).pop().expect("the commit");
        let mut rx = bob
            .manager
            .host()
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        let _unsettled = drained(&bob, &mut rx, &commit).await;
        drop(rx);
        bob.manager
            .storage
            .mark_leave_intent(&group, i64::try_from(NOW_MS / 1_000).expect("a time"), None)
            .expect("marked");
        let offered = relay.offers();

        driven(&bob, NOW_MS + LEAVE_BOUND_MS).await;
        assert_eq!(relay.offers(), offered, "premise: nothing could be asked");
        assert!(!gone(&bob.manager, &group), "ended with no relay asked");
        assert!(!shares(&bob, &group).await);

        bob.window.advance_ms(60_000);
        driven(&bob, NOW_MS + LEAVE_BOUND_MS).await;
        assert!(relay.offers() > offered);
        assert!(gone(&bob.manager, &group));
    }

    /// Bob's own commit of the circle, handed to Alice, whose copy of the
    /// circle settles until her convergence window has passed.
    async fn settles_a_commit_of(
        alice: &Device,
        bob: &Device,
        relay: &ScriptedRelay,
        group: &GroupId,
    ) {
        let before = messages(relay).len();
        let mut d = bob.manager.host().drive().await.expect("a hold");
        let asked = d
            .send_host_change(SendIntent::SelfUpdate {
                group_id: group.clone(),
            })
            .await;
        assert!(matches!(asked, Ok(Ok(_))), "premise: asked");
        let made = bob
            .manager
            .receive_state()
            .advance(&mut d, bob.manager.host(), group, Duration::from_secs(5))
            .await;
        assert!(matches!(made, Ok(Ok(_))), "premise: advanced");
        drop(d);
        let sent = messages(relay).split_off(before);
        assert_eq!(sent.len(), 1, "premise: one commit");
        let mut rx = alice
            .manager
            .host()
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        let _unsettled = drained(alice, &mut rx, &sent[0]).await;
        drop(rx);
    }

    /// An admin's leave past its bound waits for the circle to settle as a
    /// member's does: MDK makes neither the hand-over nor the step-down
    /// before, so ending there would ask no relay. Once settled, every step
    /// still owed is sent, and then the leave ends.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_admins_leave_past_its_bound_waits_for_a_circle_still_settling() {
        use crate::relay::fanout::LEAVE_BOUND_MS;
        // The steps a leave takes: a sole admin's hand-over, step-down and
        // request, or a co-admin's last two.
        for (co_admin, refused_first, steps) in
            [(false, true, 3), (false, false, 3), (true, false, 2)]
        {
            let arm = format!("co-admin {co_admin}, refused first {refused_first}");
            let (alice, bob, relay, group) = pair().await;
            if co_admin {
                let made = alice
                    .manager
                    .admin_handoff_driven(&group, &bob.keys.public_key())
                    .await
                    .expect("handed");
                assert!(matches!(made.status, EvolutionStatus::Confirmed), "premise");
                let commit = messages(&relay).pop().expect("the commit");
                let _handed = takes_in(&bob, &group, &commit).await;
                bob.window.advance_ms(60_000);
            }
            let press = || alice.manager.leave_circle_driven(&group, NOW_MS);
            if refused_first {
                relay.on_publish(|_| Verdict::Refuse("blocked: not now".to_owned()));
                let left = press().await.expect("asked");
                assert_eq!(left.status, LeaveStatus::Pending, "{arm}");
                relay.on_publish(|_| Verdict::Keep);
            }
            settles_a_commit_of(&alice, &bob, &relay, &group).await;
            let (offered, sent) = (relay.offers(), messages(&relay).len());
            if !refused_first {
                let left = press().await.expect("asked");
                assert_eq!(left.status, LeaveStatus::Pending, "{arm}");
            }

            for drive in 0..2 {
                driven(&alice, NOW_MS + LEAVE_BOUND_MS).await;
                assert_eq!(relay.offers(), offered, "premise: {arm}, {drive}");
                assert!(
                    !gone(&alice.manager, &group),
                    "{arm}, {drive}: ended with no relay asked"
                );
            }
            assert!(!shares(&alice, &group).await, "{arm}");

            alice.window.advance_ms(60_000);
            driven(&alice, NOW_MS + LEAVE_BOUND_MS).await;
            assert_eq!(messages(&relay).len() - sent, steps, "{arm}");
            assert!(gone(&alice.manager, &group), "{arm}");
        }
    }

    /// An accept made after the leave is the later choice whoever carries the
    /// leave on, and in whichever hold: the leave ends and the circle stands.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_accept_made_after_a_leave_survives_its_carry_on() {
        use crate::relay::runtime_transport::BackgroundSends;
        for hold in [
            DriveHold::Foreground,
            DriveHold::Background(BackgroundSends {
                permitted: false,
                window: None,
                epoch: 0,
            }),
        ] {
            let (_alice, bob, _relay, group, wrap) = invited_while_leaving().await;
            bob.manager
                .accept_and_die_for_test(&wrap.id)
                .await
                .expect("joined");
            let bob = restarted(bob);
            assert!(
                bob.manager.leave_intent_at(&group).expect("read").is_some(),
                "premise: the accept did not live to end the leave"
            );

            let carried = bob
                .manager
                .resume_leave_driven(&group, NOW_MS + 1_000, hold)
                .await
                .expect("answered");

            assert_eq!(carried.status, LeaveStatus::NotLeaving);
            assert!(bob.manager.leave_intent_at(&group).expect("read").is_none());
            bob.manager.recover_owed_outputs().await;
            assert!(shares(&bob, &group).await, "the accept was undone");
        }
    }

    // ---------- A background drive ----------

    /// What a background wake that may send for `window` is given.
    const fn for_window(window: Duration) -> BackgroundSends {
        BackgroundSends {
            permitted: true,
            window: Some(window),
            epoch: 0,
        }
    }

    /// Bob's promotion, queued on `alice`'s device as MDK queues a change it
    /// cannot make yet: the next hold that may make changes sends it.
    async fn promotion_queued(alice: &Device, bob: &Device, group: &GroupId) {
        let payload = crate::nostr::mls::admin_policy_payload_for_test(&[
            alice.keys.public_key().to_bytes(),
            bob.keys.public_key().to_bytes(),
        ])
        .expect("a payload");
        crate::nostr::mls::queue_admin_policy_intent_for_test(alice.manager.host(), group, payload)
            .await
            .expect("queued");
    }

    /// A wake that finds its session outrun opens it anew and sends what the
    /// circle owes, with nobody bringing the app to the front.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_background_drive_opens_an_outrun_session_anew() {
        let (alice, bob, relay, group) = pair().await;
        promotion_queued(&alice, &bob, &group).await;
        alice.manager.host().outrun_for_test();
        assert!(
            alice.manager.host().drive().await.is_err(),
            "premise: no hold is to be had"
        );
        let before = messages(&relay).len();

        let resumed = alice
            .manager
            .drive_background(for_window(Duration::from_mins(1)))
            .await
            .expect("driven");

        assert!(!resumed.errored);
        assert_eq!(messages(&relay).len() - before, 1);
        assert!(alice.manager.host().drive().await.is_ok());
    }

    /// What a background drive's own commit changed is written down as a
    /// foreground one's is: the row's relays are the circle's, and the
    /// directory lists its members.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_background_drive_keeps_the_row_and_the_directory_in_step() {
        let (alice, bob, relay, group) = pair().await;
        let relays = || {
            let row = alice.manager.storage.get_circle(&group).expect("read");
            row.expect("the row").relays
        };
        assert!(relays().is_empty(), "premise: the row names no relay");
        assert_eq!(
            directory_tier(&alice.manager, &bob.hex()),
            None,
            "premise: nothing listed him"
        );
        promotion_queued(&alice, &bob, &group).await;

        let _resumed = alice
            .manager
            .drive_background(for_window(Duration::from_mins(1)))
            .await
            .expect("driven");

        assert_eq!(relays(), [relay.url()]);
        assert_eq!(
            directory_tier(&alice.manager, &bob.hex()),
            Some(DirectoryTier::Current)
        );
    }

    /// The window runs from the call: a wait for the session that outlasts
    /// it leaves nothing to send in, and what the circle owes stays owed to
    /// the next wake. One that does not is spent.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_background_drive_that_waited_past_its_window_sends_nothing() {
        let window = Duration::from_mins(1);
        let (alice, bob, relay, group) = pair().await;
        promotion_queued(&alice, &bob, &group).await;
        let before = messages(&relay).len();

        for (waited, sent) in [(window, 0), (Duration::from_secs(1), 1)] {
            let other = alice.manager.host().drive().await.expect("a hold");
            let driven = alice.manager.drive_background(for_window(window));
            futures::pin_mut!(driven);
            assert!(futures::poll!(&mut driven).is_pending(), "it waits");
            alice.uptime.advance(waited);
            drop(other);

            let _resumed = driven.await.expect("driven");

            assert_eq!(messages(&relay).len() - before, sent, "{waited:?} waited");
        }
    }

    /// How far the session's own drive has come with a commit it owes a relay
    /// that never answers, when the session is stopped.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum StopLands {
        WhileDialling,
        AtTheWrite,
        TwoSecondsAfterIt,
    }

    /// A stop ends the send the session's own drive has under way and is
    /// answered by its first call. The commit stays pending, as one the relay
    /// may hold once it was written, and the next drive sends the same bytes.
    #[tokio::test]
    async fn a_stop_waits_for_no_relay_of_the_sessions_own_drive() {
        use crate::relay::live_sync::{Claim, LiveSyncCore, StopOutcome};
        use cgka_traits::storage::OutboundFanoutStorage as _;
        for lands in [
            StopLands::WhileDialling,
            StopLands::AtTheWrite,
            StopLands::TwoSecondsAfterIt,
        ] {
            let was_written = lands != StopLands::WhileDialling;
            let (alice, bob, relay, group) = pair().await;
            promotion_queued(&alice, &bob, &group).await;
            let pool = alice.manager.host().send_pool();
            pool.close_when_idle(crate::relay::send_pool::CloseUntil::Closed)
                .await;
            let (reached, mut offered) = tokio::sync::watch::channel(false);
            relay.on_publish(move |_| {
                reached.send_replace(true);
                Verdict::KeepSilently
            });
            let (connects, held) = tokio::sync::watch::channel(was_written);
            relay.hold_dials(held);
            let before = messages(&relay).len();
            let manager = Arc::new(alice.manager);
            let core = LiveSyncCore::new_local(Arc::clone(&manager));
            core.start(&[], &[]).await.expect("started");
            core.claim_foreground(Claim::Foreground).await;
            if was_written {
                offered.wait_for(|told| *told).await.expect("it runs");
            } else {
                while manager.drive_pool().get_relay_status().await.is_empty() {
                    tokio::task::yield_now().await;
                }
            }
            if lands == StopLands::TwoSecondsAfterIt {
                tokio::time::pause();
                tokio::time::advance(Duration::from_secs(2)).await;
                tokio::time::resume();
            }

            assert_eq!(core.stop().await, StopOutcome::Drained, "{lands:?}");

            manager.host().send_pool().close_ended().await;
            assert!(manager.drive_pool().get_relay_status().await.is_empty());
            let owed = manager
                .host()
                .store()
                .list_outbound_fanouts_for_group(&group)
                .expect("the records");
            assert_eq!(owed.len(), 1, "{lands:?}: rolled back");
            assert_eq!(owed[0].possible_exposure(), was_written, "{lands:?}");
            assert_eq!(messages(&relay).len() - before, usize::from(was_written));

            connects.send_replace(true);
            relay.on_publish(|_| Verdict::Keep);
            alice.wall.to(now_secs() + 600);
            alice.uptime.advance(Duration::from_mins(2));
            let _drive = manager.drive_foreground(NOW_MS).await.expect("driven");

            let sent = messages(&relay).split_off(before);
            assert_eq!(sent.len(), 1 + usize::from(was_written), "{lands:?}");
            assert!(
                sent.iter()
                    .all(|event| event.id.as_bytes() == owed[0].message_id().as_slice()),
                "{lands:?}: other bytes"
            );
        }
    }

    // ---------- A circle that ended for everyone ----------

    /// How a circle ended for everyone in it.
    #[derive(Clone, Copy, Debug)]
    enum EndedAs {
        Disbanded,
        Reinitialized,
    }

    /// Bob holding a fix of Alice's, and the batch the engine hands him when
    /// the circle ends `ending`: his record carries the tombstone, and
    /// nothing has stored the batch.
    async fn about_to_end(ending: EndedAs) -> (Device, Device, Vec<GroupEvent>) {
        use cgka_traits::engine::GroupStateChange;
        use cgka_traits::storage::GroupStorage as _;
        let (alice, bob, relay, group) = pair().await;
        let fix = fix_from(&alice, &group).await;
        let _handed = takes_in(&bob, &group, &fix).await;
        assert_eq!(shown(&bob.manager), 1, "premise: her fix is shown");
        let host = bob.manager.host();
        let batch = match ending {
            EndedAs::Disbanded => {
                let before = messages(&relay).len();
                let mut d = alice.manager.host().drive().await.expect("a hold");
                let asked = d
                    .send_host_change(SendIntent::Disband {
                        group_id: group.clone(),
                    })
                    .await;
                assert!(matches!(asked, Ok(Ok(_))), "premise: disbanded");
                // MDK makes the commit of the request in the circle's advance.
                let made = alice
                    .manager
                    .receive_state()
                    .advance(&mut d, alice.manager.host(), &group, Duration::from_secs(5))
                    .await;
                assert!(matches!(made, Ok(Ok(_))), "premise: advanced");
                drop(d);
                let sent = messages(&relay).split_off(before);
                assert_eq!(sent.len(), 1, "premise: one commit");
                let mut rx = host.receive(DriveMode::FinishOnly).await.expect("a hold");
                let mut batch = drained(&bob, &mut rx, &sent[0]).await;
                bob.window.advance_ms(10_000);
                let applied = bob
                    .manager
                    .receive_state()
                    .advance(&mut rx, host, &group, Duration::from_secs(5))
                    .await
                    .unwrap_or_else(|_| panic!("advanced"))
                    .unwrap_or_else(|_| panic!("advanced"));
                drop(rx);
                batch.extend(applied.events);
                batch
            }
            EndedAs::Reinitialized => {
                // Written in a hold that touches the circle, as the engine
                // settles one.
                let mut rx = host.receive(DriveMode::FinishOnly).await.expect("a hold");
                let store = host.store();
                let mut record = store.get_group(&group).expect("the record");
                let epoch = record.epoch;
                record.reinitialized = Some(super::send_tests::replaced_by(epoch, alice.id()));
                rx.local(Some(&group), |_| store.put_group_keeping_roster(&record))
                    .expect("the tombstone is kept");
                drop(rx);
                vec![GroupEvent::GroupStateChanged {
                    group_id: group.clone(),
                    epoch,
                    actor: Some(alice.id()),
                    change: GroupStateChange::GroupReinitialized {
                        new_group_id: GroupId::from_slice(&[0x77; 32]),
                        new_ciphersuite: 1,
                    },
                    origin_commit_id: None,
                }]
            }
        };
        assert_eq!(
            stored_senders(&bob.manager, &ROUTING),
            [alice.hex()],
            "premise: her fix is still kept"
        );
        assert!(
            bob.manager.host().read_groups(|groups| match ending {
                EndedAs::Disbanded => groups.disbanded(&group),
                EndedAs::Reinitialized => groups.reinitialized(&group),
            }),
            "premise: the circle has ended"
        );
        (alice, bob, batch)
    }

    /// When a circle ends for everyone, what its members shared with this
    /// device is deleted with the batch that says so and stays deleted, and
    /// before that nothing of it is shown. They stay in the directory as
    /// the recent contacts they are.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_circle_that_ends_for_everyone_deletes_its_members_positions_at_once() {
        for ending in [EndedAs::Disbanded, EndedAs::Reinitialized] {
            let (alice, bob, batch) = about_to_end(ending).await;
            assert_eq!(shown(&bob.manager), 0, "{ending:?}: shown once ended");

            let _handed = bob.manager.persist_for_routing(&batch).await;

            assert_eq!(
                stored_senders(&bob.manager, &ROUTING),
                Vec::<String>::new(),
                "{ending:?}"
            );
            let owed = bob.manager.storage.directory_sever_owed().expect("read");
            assert!(owed.is_empty(), "{ending:?}: her directory row is owed");
            assert!(directory_tier(&bob.manager, &alice.hex()).is_some());
            let bob = restarted(bob);
            bob.manager.recover_owed_outputs().await;
            assert_eq!(shown(&bob.manager), 0, "{ending:?}");
        }
    }

    /// A delete that fails is owed: nothing of the circle is shown
    /// meanwhile, and the next batch or routing reconcile makes it.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_ended_circles_delete_that_fails_is_owed_and_nothing_is_shown_until_it_is_made() {
        for ending in [EndedAs::Disbanded, EndedAs::Reinitialized] {
            let (_alice, bob, batch) = about_to_end(ending).await;
            refuse(&bob.manager, "DELETE", "last_known_locations");

            let _handed = bob.manager.persist_for_routing(&batch).await;

            assert_eq!(
                stored_senders(&bob.manager, &ROUTING).len(),
                1,
                "premise: the delete failed"
            );
            assert_eq!(shown(&bob.manager), 0, "{ending:?}");

            allow(&bob.manager, "DELETE", "last_known_locations");
            bob.manager.reconcile_routing().await;

            assert_eq!(
                stored_senders(&bob.manager, &ROUTING),
                Vec::<String>::new(),
                "{ending:?}"
            );
            let owed = bob.manager.storage.directory_sever_owed().expect("read");
            assert!(owed.is_empty(), "{ending:?}: her directory row is owed");
        }
    }

    /// A position read in the batch that ends its circle, after the event
    /// that says so, is neither stored nor handed on.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_position_in_the_batch_that_ends_its_circle_is_not_stored() {
        for ending in [EndedAs::Disbanded, EndedAs::Reinitialized] {
            let (alice, bob, mut batch) = about_to_end(ending).await;
            let row = bob
                .manager
                .storage
                .get_all_circles()
                .expect("read")
                .remove(0);
            batch.push(location_from(&row.mls_group_id, &alice.id(), 9));

            let handed = bob.manager.persist_for_routing(&batch).await;

            assert_eq!(locations(&handed), Vec::<String>::new(), "{ending:?}");
            assert_eq!(
                stored_senders(&bob.manager, &ROUTING),
                Vec::<String>::new(),
                "{ending:?}"
            );
        }
    }

    /// A circle that had ended already when the store opens is purged by the
    /// open's recovery, whatever said so then, and shows nothing before it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_circle_that_ended_earlier_is_purged_by_the_opens_recovery() {
        for ending in [EndedAs::Disbanded, EndedAs::Reinitialized] {
            let (alice, bob, batch) = about_to_end(ending).await;
            drop(batch);
            let bob = restarted(bob);
            assert_eq!(
                stored_senders(&bob.manager, &ROUTING),
                [alice.hex()],
                "premise: still kept"
            );
            assert_eq!(shown(&bob.manager), 0, "{ending:?}");

            bob.manager.recover_owed_outputs().await;

            assert_eq!(
                stored_senders(&bob.manager, &ROUTING),
                Vec::<String>::new(),
                "{ending:?}"
            );
        }
    }

    // ---------- The member directory ----------

    fn now() -> i64 {
        chrono::Utc::now().timestamp()
    }

    /// Where `pubkey_hex` stands in the member directory now.
    fn directory_tier(manager: &CircleManager, pubkey_hex: &str) -> Option<DirectoryTier> {
        manager
            .ranked_directory_members(now())
            .expect("the directory")
            .into_iter()
            .find(|entry| entry.pubkey_hex == pubkey_hex)
            .map(|entry| entry.tier)
    }

    /// The account in a new process with `group` halted, as MDK leaves a
    /// circle it can select no branch for.
    fn restarted_halted(device: Device, group: &GroupId) -> Device {
        restarted_after(device, |db, key| {
            crate::nostr::mls::storage::set_group_unrecoverable_for_test(db, key, group, true)
                .unwrap_or_else(|_| panic!("the circle is halted"));
        })
    }

    /// Another member's removal of this device deletes that circle's
    /// members from the directory with the batch that carries it: they are
    /// not kept as recent contacts.
    #[tokio::test(flavor = "multi_thread")]
    async fn being_removed_from_a_circle_deletes_its_co_members_immediately() {
        let (alice, bob, relay, group) = pair().await;
        assert_eq!(
            directory_tier(&bob.manager, &alice.hex()),
            Some(DirectoryTier::Current),
            "premise: the join listed her"
        );
        let commit = removal(&alice, &relay, &group, &bob).await;

        let _handed = takes_in(&bob, &group, &commit).await;

        assert_eq!(directory_tier(&bob.manager, &alice.hex()), None);
        assert!(bob
            .manager
            .storage
            .directory_sever_owed()
            .expect("read")
            .is_empty());
    }

    /// The delete is owed durably from the hold that stored the removal: a
    /// process that ends before the directory pass makes it at the next.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_removals_directory_delete_survives_a_restart_before_its_pass() {
        let (alice, bob, relay, group) = pair().await;
        let commit = removal(&alice, &relay, &group, &bob).await;
        let host = bob.manager.host();
        let mut rx = host.receive(DriveMode::FinishOnly).await.expect("a hold");
        let mut batch = drained(&bob, &mut rx, &commit).await;
        bob.window.advance_ms(10_000);
        let applied = bob
            .manager
            .receive_state()
            .advance(&mut rx, host, &group, Duration::from_secs(5))
            .await
            .unwrap_or_else(|_| panic!("advanced"))
            .unwrap_or_else(|_| panic!("advanced"));
        batch.extend(applied.events);
        let _handed = bob.manager.persist(&mut rx, &batch);
        drop(rx);
        assert_eq!(
            directory_tier(&bob.manager, &alice.hex()),
            Some(DirectoryTier::Current),
            "premise: no pass has run"
        );

        let bob = restarted(bob);
        assert!(bob
            .manager
            .reconcile_member_directory(DirectoryReconcile::Rewrite, now())
            .await
            .expect("reconciled"));

        assert_eq!(directory_tier(&bob.manager, &alice.hex()), None);
    }

    /// The delete is owed once for a removal. A person met again elsewhere
    /// since is not deleted by a later open; and once the circle is joined
    /// again, another removal from it owes its own.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_removal_owes_the_directory_delete_once_and_a_later_removal_its_own() {
        let (alice, bob, relay, group) = pair().await;
        let (commit, wrap) = invited_again(&alice, &relay, &group, &bob).await;
        let _handed = takes_in(&bob, &group, &commit).await;
        assert_eq!(
            directory_tier(&bob.manager, &alice.hex()),
            None,
            "premise: the delete is made"
        );
        bob.manager
            .storage
            .sync_co_members(&[alice.hex()], now())
            .expect("met again");

        let bob = restarted(bob);
        bob.manager.recover_owed_outputs().await;
        assert!(bob
            .manager
            .storage
            .directory_sever_owed()
            .expect("read")
            .is_empty());
        assert!(bob
            .manager
            .reconcile_member_directory(DirectoryReconcile::Rewrite, now())
            .await
            .expect("reconciled"));
        assert!(directory_tier(&bob.manager, &alice.hex()).is_some());

        let _circle = joins(&bob, &wrap).await;
        assert_eq!(
            directory_tier(&bob.manager, &alice.hex()),
            Some(DirectoryTier::Current),
            "premise: a co-member again"
        );
        let commit = removal(&alice, &relay, &group, &bob).await;
        let _handed = takes_in(&bob, &group, &commit).await;
        assert_eq!(directory_tier(&bob.manager, &alice.hex()), None);
    }

    /// A copy restored since it was ended ends that removal's mark, with
    /// the batch that says so or at the next open: a later removal owes the
    /// directory a delete of its own.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_restored_copy_ends_its_removals_mark() {
        for by_batch in [true, false] {
            let (_alice, bob, _relay, group) = pair().await;
            let rows = &bob.manager.storage;
            rows.fold_removal(&group).expect("marked");
            rows.settle_directory_sever(std::slice::from_ref(&group))
                .expect("settled");

            if by_batch {
                let restored = GroupEvent::LocalGroupCopyRestored {
                    group_id: group.clone(),
                };
                let _handed = bob.manager.persist_for_routing(&[restored]).await;
            } else {
                bob.manager.recover_owed_outputs().await;
            }

            rows.fold_removal(&group).expect("marked");
            assert_eq!(rows.directory_sever_owed().expect("read"), [group]);
        }
    }

    /// What ends this device's copy decides what becomes of the circle's
    /// members in the directory: a copy another member's commit ended
    /// deletes them, and one ended by a leave the user asked for keeps them
    /// as recent contacts for the ordinary window.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_terminated_copy_severs_or_demotes_by_voluntary() {
        for asked_to_leave in [false, true] {
            let (alice, bob, relay, group) = pair().await;
            let commit = removal(&alice, &relay, &group, &bob).await;
            let host = bob.manager.host();
            let mut rx = host.receive(DriveMode::FinishOnly).await.expect("a hold");
            let mut batch = drained(&bob, &mut rx, &commit).await;
            bob.window.advance_ms(10_000);
            let applied = bob
                .manager
                .receive_state()
                .advance(&mut rx, host, &group, Duration::from_secs(5))
                .await
                .unwrap_or_else(|_| panic!("advanced"))
                .unwrap_or_else(|_| panic!("advanced"));
            batch.extend(applied.events);
            drop(rx);
            let mut ended = 0;
            for event in &mut batch {
                if let GroupEvent::LocalGroupCopyTerminated { voluntary, .. } = event {
                    assert!(!*voluntary, "premise: he never asked to leave");
                    *voluntary = asked_to_leave;
                    ended += 1;
                }
            }
            assert_eq!(ended, 1, "premise: the batch ends his copy");

            let _handed = bob.manager.persist_for_routing(&batch).await;
            assert!(bob
                .manager
                .reconcile_member_directory(DirectoryReconcile::Rewrite, now())
                .await
                .expect("reconciled"));

            let kept = if asked_to_leave {
                Some(DirectoryTier::Recent)
            } else {
                None
            };
            assert_eq!(directory_tier(&bob.manager, &alice.hex()), kept);
        }
    }

    /// A batch in which the engine withdraws state it had handed out owes
    /// the directory a withdrawing pass from the hold that stored it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_batch_that_withdraws_state_owes_the_directory_its_pass_durably() {
        let (alice, _bob, _relay, group) = pair().await;
        let withdrawn = GroupEvent::AppMessageInvalidated {
            group_id: group,
            message_id: MessageId::new(vec![7; 32]),
            epoch: cgka_traits::types::EpochId(1),
            reason: cgka_traits::engine::AppMessageInvalidationReason::LosingBranch,
            decrypted_payload_ref: None,
        };
        assert!(!alice
            .manager
            .storage
            .directory_withdrawal_owed()
            .expect("read"));

        let _handed = alice.manager.persist_for_routing(&[withdrawn]).await;

        let alice = restarted(alice);
        assert!(alice
            .manager
            .storage
            .directory_withdrawal_owed()
            .expect("read"));
    }

    /// The roster is acted on only while the circle is settled: not while a
    /// commit of this device's waits for its relays, and not while the
    /// engine holds input it has not taken in.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_converged_roster_is_withheld_while_a_commit_is_pending_or_input_is_held() {
        let (alice, bob, relay, group) = pair().await;
        let settled = |manager: &CircleManager| {
            matches!(
                manager.converged_roster(&group),
                Ok(ConvergedRoster::Converged { removed: false, .. })
            )
        };
        let withheld = |manager: &CircleManager| {
            matches!(
                manager.converged_roster(&group),
                Ok(ConvergedRoster::NotConverged)
            )
        };
        assert!(settled(&alice.manager) && settled(&bob.manager), "premise");

        // Input held: a commit inside MDK's convergence window.
        let commit = relay_change(&alice, &relay, &group).await;
        let mut rx = bob
            .manager
            .host()
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        let _held = drained(&bob, &mut rx, &commit).await;
        drop(rx);
        assert!(withheld(&bob.manager));
        assert!(!bob
            .manager
            .reconcile_member_directory(DirectoryReconcile::Rewrite, now())
            .await
            .expect("answered"));
        let _handed = takes_in(&bob, &group, &commit).await;
        assert!(settled(&bob.manager));

        // A commit of this device's own that no relay has acknowledged.
        relay.on_publish(|_| Verdict::HangUp);
        let pending = alice
            .manager
            .remove_members_driven(&group, &[bob.hex()])
            .await
            .expect("asked");
        assert!(
            matches!(pending.status, EvolutionStatus::Unresolved),
            "premise: the removal waits for its relay"
        );
        assert!(withheld(&alice.manager));
        assert!(!alice
            .manager
            .reconcile_member_directory(DirectoryReconcile::Rewrite, now())
            .await
            .expect("answered"));
    }

    /// A circle the runtime holds at no settled epoch has no roster to act
    /// on. The state planted is the halted one, the only unsettled state a
    /// test can make stand on cue.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_recovering_circle_has_no_converged_roster() {
        let (_alice, bob, _relay, group) = pair().await;
        let bob = restarted_halted(bob, &group);

        assert!(matches!(
            bob.manager.converged_roster(&group),
            Ok(ConvergedRoster::NotConverged)
        ));
        let absent = GroupId::from_slice(&[0x55; 32]);
        assert!(matches!(
            bob.manager.converged_roster(&absent),
            Ok(ConvergedRoster::Absent)
        ));
    }

    /// A halted circle answers with the roster of its last settled epoch.
    /// The directory pass leaves it out, and still completes: its members
    /// stop reading as present and age out on the ordinary window.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_unrecoverable_circle_stops_re_stamping_its_members() {
        let (alice, bob, _relay, group) = pair().await;
        assert_eq!(
            directory_tier(&bob.manager, &alice.hex()),
            Some(DirectoryTier::Current),
            "premise"
        );
        let bob = restarted_halted(bob, &group);
        assert_eq!(
            bob.manager.unrecoverable_circles(),
            [ROUTING],
            "premise: the circle reads halted"
        );

        assert!(bob
            .manager
            .reconcile_member_directory(DirectoryReconcile::Rewrite, now())
            .await
            .expect("reconciled"));

        assert_eq!(
            directory_tier(&bob.manager, &alice.hex()),
            Some(DirectoryTier::Recent)
        );
    }

    /// A removal deletes its member's directory row before it is staged. One
    /// its relay refuses leaves the member in the circle, and the directory
    /// pass lists them again.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_refused_removal_leaves_its_member_in_the_directory() {
        let (alice, bob, relay, group) = pair().await;
        assert!(alice
            .manager
            .reconcile_member_directory(DirectoryReconcile::Rewrite, now())
            .await
            .expect("reconciled"));
        assert_eq!(
            directory_tier(&alice.manager, &bob.hex()),
            Some(DirectoryTier::Current),
            "premise"
        );
        relay.on_publish(|_| Verdict::Refuse("auth-required: members only".to_owned()));
        relay.accept_auth();

        let refused = alice
            .manager
            .remove_members_driven(&group, &[bob.hex()])
            .await
            .expect("answered");
        assert!(
            matches!(refused.status, EvolutionStatus::RolledBack),
            "premise: the removal was refused and undone"
        );
        alice
            .manager
            .storage
            .delete_directory_member(&bob.hex())
            .expect("as the removal left it before it was staged");
        assert!(alice
            .manager
            .reconcile_member_directory(DirectoryReconcile::Rewrite, now())
            .await
            .expect("reconciled"));

        assert_eq!(
            directory_tier(&alice.manager, &bob.hex()),
            Some(DirectoryTier::Current)
        );
    }

    // ---------- Invitations ----------

    const NOW_MS: u64 = 1_900_000_000_000;

    /// The groups the runtime holds live.
    async fn live(manager: &CircleManager) -> Vec<GroupId> {
        let rx = manager
            .host()
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        rx.live_group_ids()
            .unwrap_or_else(|_| panic!("the groups are listed"))
    }

    fn held_invitations(manager: &CircleManager) -> usize {
        manager.get_pending_invitations().expect("read").len()
    }

    async fn handed(device: &Device, wrap: &Event) {
        let _shown = device
            .manager
            .process_gift_wrapped_invitation(&device.keys, wrap)
            .await
            .expect("the invitation is shown");
    }

    /// A circle of `founder`'s on `routing`, founded with `package` of
    /// `member`'s: the gift wrap the member's inbox is sent.
    async fn invitation_with(
        founder: &Device,
        member: &Device,
        package: KeyPackage,
        routing: [u8; 32],
    ) -> Event {
        let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
        founder
            .manager
            .host()
            .routing()
            .set_inbox(member.id(), vec![endpoint(&inbox)]);
        let request = circle_request_at(routing, &[endpoint(&relay)], vec![package]);
        let mut d = founder.manager.host().drive().await.expect("a hold");
        let (circle, _unread) = d
            .create_group(request)
            .await
            .unwrap_or_else(|_| panic!("the circle is created"));
        row(&founder.manager, &circle, routing);
        drop(d);
        let sent = wraps(&inbox);
        assert_eq!(sent.len(), 1, "premise: one Welcome reached the inbox");
        sent[0].clone()
    }

    /// Another circle of Alice's, on a routing id of its own, that she
    /// invites Bob to: his gift wrap.
    async fn another_invitation(alice: &Device, bob: &Device) -> Event {
        invitation_with(alice, bob, package_of(bob).await, [0x4d; 32]).await
    }

    /// Alice removing Bob and inviting him again while his device still
    /// holds its copy: the removal, and the new invitation's gift wrap.
    async fn invited_again(
        alice: &Device,
        relay: &ScriptedRelay,
        group: &GroupId,
        bob: &Device,
    ) -> (Event, Event) {
        let removal = removal(alice, relay, group, bob).await;
        let inbox = ScriptedRelay::start();
        let invitee = (bob.id(), package_of(bob).await, vec![endpoint(&inbox)]);
        let made = alice
            .manager
            .add_with(group, vec![invitee])
            .await
            .expect("invited");
        assert!(
            matches!(made.status, EvolutionStatus::Confirmed),
            "premise: the invite is confirmed"
        );
        let sent = wraps(&inbox);
        assert_eq!(sent.len(), 1, "premise: one Welcome reached the inbox");
        (removal, sent[0].clone())
    }

    /// The Welcome in `wrap`, sealed and wrapped for `device` again by
    /// `sender`, its tags as `retagged` leaves them. The Welcome stays
    /// unsigned.
    async fn wrapped_again(
        device: &Device,
        sender: &Keys,
        wrap: &Event,
        retagged: impl FnOnce(Vec<nostr::prelude::Tag>) -> Vec<nostr::prelude::Tag>,
    ) -> Event {
        use nostr::nips::nip59::GiftWrapBuilder;
        use nostr::prelude::{FinalizeEvent, UnsignedEvent};
        let welcome = crate::nostr::giftwrap::unwrap_welcome(&device.keys, wrap)
            .await
            .unwrap_or_else(|_| panic!("the Welcome is unwrapped"));
        let rumor = UnsignedEvent::new(
            sender.public_key(),
            welcome.rumor.created_at,
            welcome.rumor.kind,
            retagged(welcome.rumor.tags.iter().cloned().collect()),
            welcome.rumor.content.clone(),
        );
        GiftWrapBuilder::new(device.keys.public_key(), rumor)
            .finalize(sender)
            .expect("wrapped")
    }

    /// [`wrapped_again`] whole: an invitation shown as `sender`'s for a
    /// circle they did not write the Welcome of.
    async fn forwarded(device: &Device, sender: &Keys, wrap: &Event) -> Event {
        wrapped_again(device, sender, wrap, |tags| tags).await
    }

    /// The relays of a joined circle are in the contamination ledger before
    /// its row is written: a join the ledger cannot take writes no row and
    /// keeps its invitation, and the next accept that can records both.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_join_the_ledger_cannot_take_writes_no_row_until_it_can() {
        let (alice, bob) = (device(), device());
        let relay = ScriptedRelay::start();
        let (group, welcomes) = invited(&alice, &relay, &[&bob]).await;
        handed(&bob, &welcomes[0]).await;
        assert!(
            !ledger(&bob.manager).contains(&relay.url().to_owned()),
            "premise"
        );
        refuse(&bob.manager, "INSERT", "contaminated_relays");

        let refused = bob.manager.accept_invitation(&welcomes[0].id).await;

        assert!(refused.is_err());
        assert!(bob
            .manager
            .storage
            .get_circle(&group)
            .expect("read")
            .is_none());
        assert!(asked_relays(&bob.manager, &group).is_empty());
        assert_eq!(held_invitations(&bob.manager), 1);

        allow(&bob.manager, "INSERT", "contaminated_relays");
        let joined = bob
            .manager
            .accept_invitation(&welcomes[0].id)
            .await
            .expect("joined");

        assert_eq!(joined.circle.relays, [relay.url()]);
        assert!(ledger(&bob.manager).contains(&relay.url().to_owned()));
        assert_eq!(held_invitations(&bob.manager), 0);
    }

    /// A join is consented to as the invitation of who sent it. One whose
    /// Welcome another member wrote is undone in the accept's own hold:
    /// no circle is kept, nothing of it stays owed, and the invitation is
    /// answered as needing a new one.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_join_whose_welcome_its_sender_did_not_write_is_undone() {
        let (alice, bob) = (device(), device());
        let relay = ScriptedRelay::start();
        let (group, welcomes) = invited(&alice, &relay, &[&bob]).await;
        let sender = Keys::generate();
        let wrap = forwarded(&bob, &sender, &welcomes[0]).await;
        handed(&bob, &wrap).await;

        let refused = bob.manager.accept_invitation(&wrap.id).await;

        assert!(matches!(refused, Err(CircleError::NeedsNewInvite)));
        assert!(!live(&bob.manager).await.contains(&group));
        assert!(bob
            .manager
            .storage
            .get_circle(&group)
            .expect("read")
            .is_none());
        assert!(asked_relays(&bob.manager, &group).is_empty());
        assert_eq!(held_invitations(&bob.manager), 0);
        assert_eq!(owed_outputs(&bob), 0);
        assert_eq!(directory_tier(&bob.manager, &alice.hex()), None);
    }

    /// The same of a join an accept made and did not live to record: the
    /// next accept of that invitation undoes it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_join_made_before_its_accept_ended_is_undone_by_the_next_accept() {
        let (alice, bob) = (device(), device());
        let relay = ScriptedRelay::start();
        let (group, welcomes) = invited(&alice, &relay, &[&bob]).await;
        let wrap = forwarded(&bob, &Keys::generate(), &welcomes[0]).await;
        handed(&bob, &wrap).await;
        bob.manager
            .accept_and_die_for_test(&wrap.id)
            .await
            .expect("joined");
        assert!(live(&bob.manager).await.contains(&group), "premise: joined");

        let refused = bob.manager.accept_invitation(&wrap.id).await;

        assert!(matches!(refused, Err(CircleError::NeedsNewInvite)));
        assert!(!live(&bob.manager).await.contains(&group));
        assert!(bob
            .manager
            .storage
            .get_circle(&group)
            .expect("read")
            .is_none());
        assert_eq!(held_invitations(&bob.manager), 0);
        assert_eq!(owed_outputs(&bob), 0);
    }

    /// And when the process ended between that join and its record, the
    /// next open's recovery undoes it: no circle is written for it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_join_made_before_a_restart_is_undone_by_the_opens_recovery() {
        let (alice, bob) = (device(), device());
        let relay = ScriptedRelay::start();
        let (group, welcomes) = invited(&alice, &relay, &[&bob]).await;
        let wrap = forwarded(&bob, &Keys::generate(), &welcomes[0]).await;
        handed(&bob, &wrap).await;
        bob.manager
            .accept_and_die_for_test(&wrap.id)
            .await
            .expect("joined");
        let bob = restarted(bob);
        assert!(live(&bob.manager).await.contains(&group), "premise: joined");

        bob.manager.recover_owed_outputs().await;

        assert!(!live(&bob.manager).await.contains(&group));
        assert!(bob
            .manager
            .storage
            .get_circle(&group)
            .expect("read")
            .is_none());
        assert_eq!(owed_outputs(&bob), 0);
    }

    /// The same of a Welcome that joins anew a circle this device was
    /// removed from: the row the ended copy left goes with what it kept.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_undone_join_of_a_circle_joined_before_leaves_no_row_of_it() {
        let (alice, bob, relay, group) = pair().await;
        let fix = fix_from(&alice, &group).await;
        let _handed = takes_in(&bob, &group, &fix).await;
        let (removal, wrap) = invited_again(&alice, &relay, &group, &bob).await;
        let _handed = takes_in(&bob, &group, &removal).await;
        assert!(
            bob.manager
                .storage
                .get_circle(&group)
                .expect("read")
                .is_some(),
            "premise: the ended copy's row stands"
        );
        let wrap = forwarded(&bob, &Keys::generate(), &wrap).await;
        handed(&bob, &wrap).await;

        let refused = bob.manager.accept_invitation(&wrap.id).await;

        assert!(matches!(refused, Err(CircleError::NeedsNewInvite)));
        assert!(!live(&bob.manager).await.contains(&group));
        assert!(bob
            .manager
            .storage
            .get_circle(&group)
            .expect("read")
            .is_none());
        assert_eq!(stored_senders(&bob.manager, &ROUTING), Vec::<String>::new());
        assert_eq!(held_invitations(&bob.manager), 0);
        assert_eq!(owed_outputs(&bob), 0);
    }

    /// A circle this device left is kept while an invitation from one of
    /// its members is held unanswered, and forgotten in the call that
    /// declines that invitation (Security Rule 5).
    #[tokio::test(flavor = "multi_thread")]
    async fn a_left_circle_kept_for_a_held_invitation_is_forgotten_when_that_invitation_is_declined(
    ) {
        use crate::relay::fanout::{LeaveStatus, LEAVE_BOUND_MS};
        let (alice, bob, _relay, group) = pair().await;
        let wrap = another_invitation(&alice, &bob).await;
        handed(&bob, &wrap).await;
        let asked = bob
            .manager
            .leave_circle_driven(&group, NOW_MS)
            .await
            .expect("asked");
        assert_eq!(asked.status, LeaveStatus::Proposed, "premise");
        let ended = bob
            .manager
            .leave_circle_driven(&group, NOW_MS + LEAVE_BOUND_MS)
            .await
            .expect("ended");
        assert_eq!(ended.status, LeaveStatus::Completed, "premise");
        assert!(
            live(&bob.manager).await.contains(&group),
            "premise: kept for the invitation held"
        );

        bob.manager
            .decline_invitation(&wrap.id)
            .await
            .expect("declined");

        assert!(!live(&bob.manager).await.contains(&group));
        assert!(!routed(&bob.manager, &group));
        assert!(bob.manager.storage.left_groups().expect("read").is_empty());
    }

    /// The same circle is let go of, not forgotten, when the invitation
    /// held is one to that circle and the user accepts it: the join's row
    /// is written in the hold that asks.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_left_circle_joined_anew_is_let_go_of_and_keeps_its_state() {
        use crate::relay::fanout::{LeaveStatus, LEAVE_BOUND_MS};
        let (alice, bob, relay, group) = pair().await;
        let (removal, wrap) = invited_again(&alice, &relay, &group, &bob).await;
        handed(&bob, &wrap).await;
        let asked = bob
            .manager
            .leave_circle_driven(&group, NOW_MS)
            .await
            .expect("asked");
        assert_eq!(asked.status, LeaveStatus::Proposed, "premise");
        let _handed = takes_in(&bob, &group, &removal).await;
        let ended = bob
            .manager
            .leave_circle_driven(&group, NOW_MS + LEAVE_BOUND_MS)
            .await
            .expect("ended");
        assert_eq!(ended.status, LeaveStatus::Completed, "premise");
        assert_eq!(
            bob.manager.storage.left_groups().expect("read"),
            std::slice::from_ref(&group),
            "premise: kept for the invitation held"
        );

        let joined = bob.manager.accept_invitation(&wrap.id).await;

        assert!(joined.is_ok());
        assert!(live(&bob.manager).await.contains(&group));
        assert!(bob
            .manager
            .storage
            .get_circle(&group)
            .expect("read")
            .is_some());
        assert!(bob.manager.storage.left_groups().expect("read").is_empty());
    }

    /// A Welcome for a circle this device still holds a copy of joins
    /// nothing until the user confirms. Declined, it is declined in MDK:
    /// the copy stands, no offer is left, and the same gift wrap handed in
    /// again shows nothing.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_declined_rejoin_is_declined_in_mdk_and_not_offered_again() {
        let (alice, bob, relay, group) = pair().await;
        let (_removal, wrap) = invited_again(&alice, &relay, &group, &bob).await;
        handed(&bob, &wrap).await;
        let held = bob.manager.accept_invitation(&wrap.id).await;
        assert!(
            matches!(held, Err(CircleError::RejoinConfirmationRequired)),
            "premise: the join waits for the user's confirmation"
        );
        let offers = bob
            .manager
            .rejoin_offers_for_invitation(&wrap.id)
            .await
            .expect("offers");
        assert_eq!(offers.len(), 1, "premise: one offer");

        bob.manager
            .decline_group_rejoin(&wrap.id)
            .await
            .expect("declined");

        let mut rx = bob
            .manager
            .host()
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        let left = rx
            .local(None, |rt| rt.pending_group_rejoins_for(&group))
            .unwrap_or_else(|_| panic!("the offers are listed"));
        drop(rx);
        assert!(left.is_empty());
        assert_eq!(held_invitations(&bob.manager), 0);
        let again = bob
            .manager
            .process_gift_wrapped_invitation(&bob.keys, &wrap)
            .await;
        assert!(matches!(again, Err(CircleError::AlreadyProcessed)));
        assert!(live(&bob.manager).await.contains(&group));
        assert!(bob
            .manager
            .storage
            .get_circle(&group)
            .expect("read")
            .is_some());
    }

    /// Confirmed, the same offer joins the circle anew: its row follows the
    /// new copy, its relays are in the ledger, and the invitation is
    /// answered.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_confirmed_rejoin_joins_the_circle_anew() {
        let (alice, bob, relay, group) = pair().await;
        let (_removal, wrap) = invited_again(&alice, &relay, &group, &bob).await;
        handed(&bob, &wrap).await;
        let _held = bob.manager.accept_invitation(&wrap.id).await;
        let offers = bob
            .manager
            .rejoin_offers_for_invitation(&wrap.id)
            .await
            .expect("offers");
        assert_eq!(offers.len(), 1, "premise: one offer");

        let rejoined = bob
            .manager
            .confirm_group_rejoin(&wrap.id, &offers[0].local_state_token)
            .await
            .expect("rejoined");

        assert_eq!(rejoined.circle.mls_group_id, group);
        assert_eq!(held_invitations(&bob.manager), 0);
        assert!(
            !bob.manager
                .host()
                .read_groups(|groups| groups.removed(&group)),
            "the copy joined anew is a member's"
        );
        assert_eq!(asked_relays(&bob.manager, &group), [relay.url()]);
    }

    // ---------- KeyPackage retention (K2) ----------

    const DAY: u64 = 86_400;
    const HOUR: u64 = 3_600;

    /// A relay `device` publishes its `KeyPackage` to and reads its slot
    /// from.
    fn own_relay(device: &Device) -> ScriptedRelay {
        let own = ScriptedRelay::start();
        own.serve_kept();
        device
            .manager
            .add_user_relay(own.url(), RelayType::KeyPackage)
            .expect("an own relay");
        own
    }

    fn key_packages_on(relay: &ScriptedRelay) -> Vec<Event> {
        relay
            .published()
            .into_iter()
            .filter(|event| event.kind == Kind::Custom(KIND_MARMOT_KEY_PACKAGE))
            .collect()
    }

    async fn tick(device: &Device) {
        let _outcome = device.manager.maintain_key_package().await.expect("ticked");
    }

    /// When MDK replaces the device's current package, and when each
    /// package it keeps past its replacement was replaced: unix seconds.
    async fn schedule(device: &Device) -> (Option<u64>, Vec<u64>) {
        let record = device
            .manager
            .host()
            .reading()
            .await
            .expect("a runtime")
            .key_package_maintenance_status()
            .ok()
            .flatten()
            .expect("a record");
        let replaced = record
            .retained_private_material
            .iter()
            .map(|kept| kept.replaced_at.0)
            .collect();
        (record.refresh_at.map(|at| at.0), replaced)
    }

    /// Bob, his own relay, and his first published `KeyPackage`.
    async fn publishing_a_key_package() -> (Device, ScriptedRelay, Event) {
        let bob = device();
        let own = own_relay(&bob);
        tick(&bob).await;
        let published = key_packages_on(&own);
        assert_eq!(published.len(), 1, "premise: the first is published");
        (bob, own, published[0].clone())
    }

    /// Bob's package replaced at its refresh time: when.
    async fn replaced_at_its_refresh(bob: &Device, own: &ScriptedRelay) -> u64 {
        let before = key_packages_on(own).len();
        let (refresh, _) = schedule(bob).await;
        bob.to(refresh.expect("a refresh time"));
        tick(bob).await;
        assert_eq!(
            key_packages_on(own).len(),
            before + 1,
            "premise: the package is replaced"
        );
        let (_, replaced) = schedule(bob).await;
        assert_eq!(replaced.len(), 1, "premise: the replaced one is kept");
        replaced[0]
    }

    /// A relay found serving the package the current one replaced is sent
    /// the current one again, and reads current by its new `OK`.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_relay_that_takes_the_current_key_package_again_reads_current() {
        let (bob, own, first) = publishing_a_key_package().await;
        let replaced = replaced_at_its_refresh(&bob, &own).await;
        own.answer(|_| true, vec![Frame::Event(first), Frame::Eose]);
        bob.to(replaced + HOUR);

        let outcome = bob.manager.maintain_key_package().await.expect("ticked");

        let sent = key_packages_on(&own);
        assert_eq!(sent.len(), 3, "premise: sent again");
        assert_eq!(sent[1].id, sent[2].id, "premise: the current one");
        assert_eq!(outcome.relays_healed, 1);
        let cells = bob.manager.own_relay_board().snapshot().key_package.cells;
        assert_eq!(cells.len(), 1);
        assert_eq!(cells[0].status, OwnCell::Current);
    }

    /// An invitation held unanswered opens for 24 hours after the
    /// `KeyPackage` it was made for is replaced. Accepted after that, it is
    /// answered as needing a new invitation, and is no longer held.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_held_invitation_opens_until_24h_after_its_packages_replacement_then_needs_a_new_invite(
    ) {
        for past_the_day in [false, true] {
            let alice = device();
            let (bob, own, first) = publishing_a_key_package().await;
            let package = key_package_from_event(&first).expect("a package");
            let wrap = invitation_with(&alice, &bob, package, ROUTING).await;
            handed(&bob, &wrap).await;
            let replaced = replaced_at_its_refresh(&bob, &own).await;
            bob.to(if past_the_day {
                replaced + DAY
            } else {
                replaced + DAY - HOUR
            });
            tick(&bob).await;

            let answered = bob.manager.accept_invitation(&wrap.id).await;

            if past_the_day {
                assert!(matches!(answered, Err(CircleError::NeedsNewInvite)));
                assert_eq!(held_invitations(&bob.manager), 0);
                let again = bob
                    .manager
                    .process_gift_wrapped_invitation(&bob.keys, &wrap)
                    .await;
                assert!(matches!(again, Err(CircleError::AlreadyProcessed)));
            } else {
                assert!(answered.is_ok());
            }
        }
    }

    /// Two invitations made for one `KeyPackage`: accepting the first uses
    /// the package up and MDK replaces it, and the second still opens for
    /// 24 hours after that replacement, then needs a new invitation.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_invitation_on_a_package_another_accept_consumed_dies_24h_after_the_replacement() {
        for past_the_day in [false, true] {
            let (alice, carol) = (device(), device());
            let (bob, own, first) = publishing_a_key_package().await;
            let package = || key_package_from_event(&first).expect("a package");
            let hers = invitation_with(&alice, &bob, package(), ROUTING).await;
            let other = invitation_with(&carol, &bob, package(), [0x4d; 32]).await;
            handed(&bob, &hers).await;
            handed(&bob, &other).await;
            let _joined = bob
                .manager
                .accept_invitation(&hers.id)
                .await
                .expect("joined");
            // MDK replaces a package a Welcome used up within half a minute.
            bob.to(bob.wall.now().0 + 60);
            tick(&bob).await;
            assert_eq!(
                key_packages_on(&own).len(),
                2,
                "premise: the package used up is replaced"
            );
            let (_, replaced) = schedule(&bob).await;
            assert_eq!(replaced.len(), 1, "premise: the replaced one is kept");
            bob.to(if past_the_day {
                replaced[0] + DAY
            } else {
                replaced[0] + DAY - HOUR
            });
            tick(&bob).await;

            let answered = bob.manager.accept_invitation(&other.id).await;

            if past_the_day {
                assert!(matches!(answered, Err(CircleError::NeedsNewInvite)));
                assert_eq!(held_invitations(&bob.manager), 0);
            } else {
                assert!(answered.is_ok());
            }
        }
    }

    /// MDK's schedule is followed with an invitation held unanswered, in
    /// this process or from before a restart: the package is replaced at
    /// its refresh time, and one a Welcome used up within the minute.
    #[tokio::test(flavor = "multi_thread")]
    async fn haven_declines_no_key_package_replacement_while_an_invitation_is_held() {
        let (alice, carol) = (device(), device());
        let (bob, own, first) = publishing_a_key_package().await;
        let package = key_package_from_event(&first).expect("a package");
        let held = invitation_with(&carol, &bob, package, [0x4d; 32]).await;
        handed(&bob, &held).await;

        let bob = restarted(bob);
        assert!(
            bob.manager.held_invitations_outstanding().expect("read"),
            "premise: an invitation from before the restart is held"
        );
        let _replaced = replaced_at_its_refresh(&bob, &own).await;

        handed(&bob, &held).await;
        let second = key_packages_on(&own)[1].clone();
        let package = key_package_from_event(&second).expect("a package");
        let hers = invitation_with(&alice, &bob, package, ROUTING).await;
        handed(&bob, &hers).await;
        let _joined = bob
            .manager
            .accept_invitation(&hers.id)
            .await
            .expect("joined");
        assert_eq!(held_invitations(&bob.manager), 1, "premise: one still held");
        bob.to(bob.wall.now().0 + 60);
        tick(&bob).await;

        assert_eq!(key_packages_on(&own).len(), 3);
    }

    fn tag_named(tag: &nostr::prelude::Tag, name: &str) -> bool {
        tag.clone().to_vec()[0] == name
    }

    /// A Welcome names the `KeyPackage` it was made for by its event. One
    /// that names nothing is no invitation: it is never held. One that
    /// names only the package's reference is held, and accepted after the
    /// package is gone it is answered as needing a new invitation and is no
    /// longer held.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_welcome_naming_no_key_package_after_its_bundle_is_gone_needs_a_new_invite() {
        let alice = device();
        let (bob, own, first) = publishing_a_key_package().await;
        let package = key_package_from_event(&first).expect("a package");
        let named = invitation_with(&alice, &bob, package, ROUTING).await;
        let unnamed = |mut tags: Vec<nostr::prelude::Tag>| {
            let before = tags.len();
            tags.retain(|tag| !tag_named(tag, "e"));
            assert_eq!(tags.len() + 1, before, "premise: it named the event");
            tags
        };
        let naming_nothing = wrapped_again(&bob, &alice.keys, &named, unnamed).await;
        let refused = bob
            .manager
            .process_gift_wrapped_invitation(&bob.keys, &naming_nothing)
            .await;
        assert!(refused.is_err());
        assert_eq!(held_invitations(&bob.manager), 0);

        let reference = first
            .tags
            .iter()
            .find(|tag| tag_named(tag, "i"))
            .cloned()
            .expect("premise: the publication carries its package's reference");
        let wrap = wrapped_again(&bob, &alice.keys, &named, |tags| {
            let mut tags = unnamed(tags);
            tags.push(reference);
            tags
        })
        .await;
        handed(&bob, &wrap).await;
        let replaced = replaced_at_its_refresh(&bob, &own).await;
        bob.to(replaced + DAY);
        tick(&bob).await;

        let answered = bob.manager.accept_invitation(&wrap.id).await;

        assert!(matches!(answered, Err(CircleError::NeedsNewInvite)));
        assert_eq!(held_invitations(&bob.manager), 0);
        let again = bob
            .manager
            .process_gift_wrapped_invitation(&bob.keys, &wrap)
            .await;
        assert!(matches!(again, Err(CircleError::AlreadyProcessed)));
    }

    // ---------- What the user left or declined ----------

    /// Alice's circle left by her, its forget deferred by an invitation of
    /// Bob's she holds unanswered. With `asked_of_mdk` the leave ran its
    /// bound out; without, MDK holds no request for it, as a leave an
    /// earlier version ended leaves it.
    async fn left_with_its_forget_deferred(
        asked_of_mdk: bool,
    ) -> (Device, Device, ScriptedRelay, GroupId) {
        use crate::relay::fanout::LEAVE_BOUND_MS;
        let (alice, bob, relay, group) = pair().await;
        let wrap = another_invitation(&bob, &alice).await;
        handed(&alice, &wrap).await;
        if asked_of_mdk {
            let _asked = alice
                .manager
                .leave_circle_driven(&group, NOW_MS)
                .await
                .expect("asked");
            alice.window.advance_ms(60_000);
            driven(&alice, NOW_MS + LEAVE_BOUND_MS).await;
        } else {
            alice
                .manager
                .storage
                .delete_left_circle(&group, true)
                .expect("left");
            alice
                .manager
                .host()
                .routing()
                .set_circle(ROUTING.to_vec(), None);
        }
        assert!(gone(&alice.manager, &group), "premise: she left");
        assert_eq!(
            alice.manager.storage.left_groups().expect("read"),
            std::slice::from_ref(&group),
            "premise: its forget is deferred"
        );
        (alice, bob, relay, group)
    }

    /// The circle is no circle of `manager`'s: it has no row, and no plane
    /// asks a relay for it.
    fn gone(manager: &CircleManager, group: &GroupId) -> bool {
        manager.storage.get_circle(group).expect("read").is_none()
            && manager
                .routable_circles()
                .expect("the circles")
                .iter()
                .all(|listed| listed.circle.mls_group_id != *group)
    }

    /// A circle the user left stays left whatever is still owed of it. One
    /// whose forget waits is given no row by the next process, whichever
    /// plane runs first, though a relay was asked to take a Welcome of it;
    /// and what its members share afterwards is neither stored nor shown.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_circle_the_user_left_stays_left_after_a_restart() {
        for by_drive in [false, true] {
            let (alice, bob, _relay, group) = left_with_its_forget_deferred(true).await;
            let alice = restarted(alice);

            if by_drive {
                let _drive = alice
                    .manager
                    .drive_foreground(NOW_MS)
                    .await
                    .expect("driven");
            } else {
                alice.manager.recover_owed_outputs().await;
            }

            assert!(gone(&alice.manager, &group));
            assert_eq!(
                alice.manager.storage.left_groups().expect("read"),
                std::slice::from_ref(&group)
            );
            assert!(alice.manager.orphans_marked.load(Ordering::Acquire));

            let fix = fix_from(&bob, &group).await;
            let _handed = takes_in(&alice, &group, &fix).await;
            assert_eq!(
                stored_senders(&alice.manager, &ROUTING),
                Vec::<String>::new()
            );
            assert_eq!(shown(&alice.manager), 0);
        }
    }

    /// No location is sealed for a circle the user left, though MDK was
    /// never asked for the leave and holds nothing back itself.
    #[tokio::test(flavor = "multi_thread")]
    async fn no_location_is_sealed_for_a_left_circle_mdk_was_not_asked_to_leave() {
        use cgka_traits::LeaveRequestStorage as _;
        let (alice, _bob, relay, group) = left_with_its_forget_deferred(false).await;
        assert!(
            alice
                .manager
                .host()
                .store()
                .leave_request(&group)
                .expect("read")
                .is_none(),
            "premise: MDK holds no leave of it"
        );
        let alice = restarted(alice);
        let _drive = alice
            .manager
            .drive_foreground(NOW_MS)
            .await
            .expect("driven");
        assert!(live(&alice.manager).await.contains(&group), "premise: kept");
        let before = messages(&relay).len();

        let sealed = alice
            .manager
            .seal_location_driven(
                &group,
                &LocationMessage::new(48.2, 16.3),
                DriveMode::Full,
                0,
            )
            .await;

        assert_eq!(messages(&relay).len(), before);
        assert!(matches!(sealed, Err(CircleError::NotFound(_))));
    }

    /// While the list of left circles cannot be read no group is given a
    /// row: it may be one the user left. It is asked about again.
    #[tokio::test(flavor = "multi_thread")]
    async fn no_group_is_given_a_row_while_the_left_circles_cannot_be_read() {
        let (alice, _bob, _relay, group) = left_with_its_forget_deferred(true).await;
        let alice = restarted(alice);
        exec(
            &alice.manager,
            "ALTER TABLE left_groups RENAME TO left_groups_away;",
        );

        alice.manager.recover_owed_outputs().await;

        assert!(gone(&alice.manager, &group));
        assert!(alice.manager.recovery_owed.load(Ordering::Acquire));

        exec(
            &alice.manager,
            "ALTER TABLE left_groups_away RENAME TO left_groups;",
        );
        alice.manager.reconcile_routing().await;

        assert!(gone(&alice.manager, &group));
        assert!(!alice.manager.recovery_owed.load(Ordering::Acquire));
    }

    /// A leave ends every consent given before it: a join of the circle the
    /// user had accepted, whose row was still owed when the leave ended, is
    /// given none by the next open, and the group is forgotten.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_leave_ends_the_consent_of_a_join_still_owed_its_row() {
        use crate::relay::fanout::{LeaveStatus, LEAVE_BOUND_MS};
        let (alice, bob, relay, group) = pair().await;
        let (removal, wrap) = invited_again(&alice, &relay, &group, &bob).await;
        let _handed = takes_in(&bob, &group, &removal).await;
        handed(&bob, &wrap).await;
        refuse(&bob.manager, "INSERT", "contaminated_relays");
        assert!(bob.manager.accept_invitation(&wrap.id).await.is_err());
        allow(&bob.manager, "INSERT", "contaminated_relays");
        assert_eq!(owed_outputs(&bob), 1, "premise: the join is owed");
        let _asked = bob
            .manager
            .leave_circle_driven(&group, NOW_MS)
            .await
            .expect("asked");
        let ended = bob
            .manager
            .leave_circle_driven(&group, NOW_MS + LEAVE_BOUND_MS)
            .await
            .expect("ended");
        assert_eq!(ended.status, LeaveStatus::Completed, "premise");
        assert!(gone(&bob.manager, &group), "premise: left");

        let bob = restarted(bob);
        bob.manager.recover_owed_outputs().await;

        assert!(gone(&bob.manager, &group));
        assert_eq!(owed_outputs(&bob), 0);
        bob.manager.note_key_package_replaced(false);
        bob.manager.sweep_orphaned_groups().await.expect("swept");
        assert!(!live(&bob.manager).await.contains(&group));
    }

    /// The other order: a circle left, then joined again by an invitation
    /// the user accepted, is not forgotten while the join's row is owed,
    /// whatever else would let its forget run; and it is given its row.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_left_circle_joined_anew_is_not_forgotten_while_its_row_is_owed() {
        let (_alice, bob, _relay, group) = left_then_joined_anew().await;
        refuse(&bob.manager, "INSERT", "contaminated_relays");
        bob.manager.recover_owed_outputs().await;
        assert_eq!(
            bob.manager.storage.left_groups().expect("read"),
            std::slice::from_ref(&group),
            "premise: still on the list"
        );
        // Nothing is waited for on the held invitation's account any more.
        bob.manager.note_key_package_replaced(false);

        bob.manager.recover_owed_outputs().await;

        assert!(live(&bob.manager).await.contains(&group));

        allow(&bob.manager, "INSERT", "contaminated_relays");
        let bob = restarted(bob);
        bob.manager.recover_owed_outputs().await;

        assert!(!gone(&bob.manager, &group));
        assert!(live(&bob.manager).await.contains(&group));
        assert!(bob.manager.storage.left_groups().expect("read").is_empty());
    }

    /// The same while the user's consent to the join cannot be read: it
    /// counts as standing.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_left_circle_is_not_forgotten_while_the_consent_to_its_join_cannot_be_read() {
        let (_alice, bob, _relay, group) = left_then_joined_anew().await;
        exec(
            &bob.manager,
            "ALTER TABLE accept_intents RENAME TO accept_intents_away;",
        );
        // Nothing is waited for on the held invitation's account any more.
        bob.manager.note_key_package_replaced(false);

        bob.manager.recover_owed_outputs().await;

        assert!(live(&bob.manager).await.contains(&group));
        assert_eq!(
            bob.manager.storage.left_groups().expect("read"),
            std::slice::from_ref(&group)
        );

        exec(
            &bob.manager,
            "ALTER TABLE accept_intents_away RENAME TO accept_intents;",
        );
        let bob = restarted(bob);
        bob.manager.recover_owed_outputs().await;

        assert!(stands(&bob, &group).await);
        assert!(bob.manager.storage.left_groups().expect("read").is_empty());
    }

    /// Bob in the process after one that died in his accept of an invitation
    /// to a circle he had left: the circle is on the left-groups list, and
    /// its join is owed its row.
    async fn left_then_joined_anew() -> (Device, Device, ScriptedRelay, GroupId) {
        use crate::relay::fanout::{LeaveStatus, LEAVE_BOUND_MS};
        let (alice, bob, relay, group) = pair().await;
        let (removal, wrap) = invited_again(&alice, &relay, &group, &bob).await;
        handed(&bob, &wrap).await;
        let _asked = bob
            .manager
            .leave_circle_driven(&group, NOW_MS)
            .await
            .expect("asked");
        let _handed = takes_in(&bob, &group, &removal).await;
        let ended = bob
            .manager
            .leave_circle_driven(&group, NOW_MS + LEAVE_BOUND_MS)
            .await
            .expect("ended");
        assert_eq!(ended.status, LeaveStatus::Completed, "premise");
        bob.manager
            .accept_and_die_for_test(&wrap.id)
            .await
            .expect("joined");
        (alice, restarted(bob), relay, group)
    }

    /// An invitation declined after an accept that joined and could not
    /// record its circle leaves no membership: the join is undone, nothing
    /// of it is owed, and the invitation is not offered again.
    #[tokio::test(flavor = "multi_thread")]
    async fn declining_an_invitation_undoes_a_join_its_accept_did_not_record() {
        let (alice, bob) = (device(), device());
        let relay = ScriptedRelay::start();
        let (group, welcomes) = invited(&alice, &relay, &[&bob]).await;
        handed(&bob, &welcomes[0]).await;
        refuse(&bob.manager, "INSERT", "contaminated_relays");
        assert!(bob
            .manager
            .accept_invitation(&welcomes[0].id)
            .await
            .is_err());
        allow(&bob.manager, "INSERT", "contaminated_relays");
        assert!(live(&bob.manager).await.contains(&group), "premise: joined");

        bob.manager
            .decline_invitation(&welcomes[0].id)
            .await
            .expect("declined");

        assert!(!live(&bob.manager).await.contains(&group));
        assert!(!routed(&bob.manager, &group));
        assert_eq!(owed_outputs(&bob), 0);
        assert!(gone(&bob.manager, &group));
        assert_eq!(held_invitations(&bob.manager), 0);
        let again = bob
            .manager
            .process_gift_wrapped_invitation(&bob.keys, &welcomes[0])
            .await;
        assert!(matches!(again, Err(CircleError::AlreadyProcessed)));
        let bob = restarted(bob);
        bob.manager.recover_owed_outputs().await;
        assert!(gone(&bob.manager, &group));
    }

    // ---------- The later of a leave and an accept ----------

    /// Whether a location is sealed for the circle now and sent.
    async fn shares(device: &Device, group: &GroupId) -> bool {
        device
            .manager
            .seal_location_driven(group, &LocationMessage::new(48.2, 16.3), DriveMode::Full, 0)
            .await
            .is_ok_and(|sent| matches!(sent.seal, LocationSeal::Sealed { .. }))
    }

    /// The circle is one of `device`'s: listed, live, shared with, and not
    /// being left.
    async fn stands(device: &Device, group: &GroupId) -> bool {
        use cgka_traits::LeaveRequestStorage as _;
        let manager = &device.manager;
        !gone(manager, group)
            && live(manager).await.contains(group)
            && manager.leave_intent_at(group).expect("read").is_none()
            && manager
                .host()
                .store()
                .leave_request(group)
                .expect("read")
                .is_none()
            && shares(device, group).await
    }

    /// Accepts the invitation `wrap` with none of its rows written.
    async fn accepts_unrecorded(device: &Device, wrap: &Event) {
        refuse(&device.manager, "INSERT", "contaminated_relays");
        assert!(device.manager.accept_invitation(&wrap.id).await.is_err());
        allow(&device.manager, "INSERT", "contaminated_relays");
    }

    /// Bob asked to leave Alice's circle; her removal of him is taken in and
    /// her new invitation shown while the leave is still pending.
    async fn invited_while_leaving() -> (Device, Device, ScriptedRelay, GroupId, Event) {
        let (alice, bob, relay, group) = pair().await;
        let _asked = bob
            .manager
            .leave_circle_driven(&group, NOW_MS)
            .await
            .expect("asked");
        let (removal, wrap) = invited_again(&alice, &relay, &group, &bob).await;
        let _handed = takes_in(&bob, &group, &removal).await;
        handed(&bob, &wrap).await;
        assert!(
            bob.manager.leave_intent_at(&group).expect("read").is_some(),
            "premise: the leave is pending"
        );
        (alice, bob, relay, group, wrap)
    }

    /// Every read and write of MDK's table `table` on `device` fails (`on`),
    /// or succeeds again.
    fn mdk_table_fails(device: &Device, table: &str, on: bool) {
        use crate::nostr::mls::storage::set_table_read_fault_for_test;
        use crate::nostr::mls::StorageConfig;
        let db = StorageConfig::new(device.dir.path()).database_path();
        let key = StorageConfig::test_sqlcipher_key().unwrap_or_else(|_| panic!("a key"));
        set_table_read_fault_for_test(&db, &key, table, on).expect("the fault");
    }

    /// Bob leaves the circle in a call that asks MDK for nothing: it cannot
    /// read whether MDK holds the request.
    async fn leaves_unasked(bob: &Device, group: &GroupId, now_ms: u64) -> LeaveStatus {
        use cgka_traits::LeaveRequestStorage as _;
        mdk_table_fails(bob, "cgka_leave_requests", true);
        let asked = bob.manager.leave_circle_driven(group, now_ms).await;
        mdk_table_fails(bob, "cgka_leave_requests", false);

        assert!(
            bob.manager
                .host()
                .store()
                .leave_request(group)
                .expect("read")
                .is_none(),
            "premise: MDK was not asked"
        );
        asked.expect("asked").status
    }

    /// Bob is made the only admin of Alice's circle.
    async fn made_sole_admin(alice: &Device, bob: &Device, relay: &ScriptedRelay, group: &GroupId) {
        let before = messages(relay).len();
        let handed = alice
            .manager
            .admin_handoff_driven(group, &bob.keys.public_key())
            .await
            .expect("handed");
        let stepped_down = alice
            .manager
            .self_demote_driven(group)
            .await
            .expect("stepped down");
        for made in [handed, stepped_down] {
            assert!(matches!(made.status, EvolutionStatus::Confirmed), "premise");
        }
        for commit in messages(relay).split_off(before) {
            let _handed = takes_in(bob, group, &commit).await;
        }
    }

    /// Bob, removed and invited again, accepted with none of the rows
    /// written; the row of the copy he was removed from still lists the
    /// circle.
    async fn accepted_unrecorded() -> (Device, Device, ScriptedRelay, GroupId, Event) {
        let (alice, bob, relay, group) = pair().await;
        let (removal, wrap) = invited_again(&alice, &relay, &group, &bob).await;
        let _handed = takes_in(&bob, &group, &removal).await;
        handed(&bob, &wrap).await;
        accepts_unrecorded(&bob, &wrap).await;
        (alice, bob, relay, group, wrap)
    }

    /// `bob` in a new process that finds the state of its circle aside, so
    /// that the open quarantines it.
    fn restarted_set_aside(bob: Device, group: &GroupId) -> Device {
        use crate::nostr::mls::storage::{
            openmls_group_keys_for_test, stash_openmls_group_state_for_test,
        };
        let bob = restarted_after(bob, |db, key| {
            let held = openmls_group_keys_for_test(db, key).unwrap_or_else(|_| panic!("listed"));
            assert_eq!(held.len(), 1, "premise: one circle");
            stash_openmls_group_state_for_test(db, key, &held[0])
                .unwrap_or_else(|_| panic!("set aside"));
        });
        assert!(
            bob.manager
                .host()
                .read_groups(|groups| groups.quarantined_group_ids().contains(group)),
            "premise: quarantined"
        );
        bob
    }

    /// `bob` in a new process that reads the circle again.
    fn restarted_put_back(bob: Device) -> Device {
        restarted_after(bob, |db, key| {
            crate::nostr::mls::storage::restore_openmls_group_state_for_test(db, key)
                .unwrap_or_else(|_| panic!("put back"));
        })
    }

    async fn driven(device: &Device, now_ms: u64) {
        let _drive = device
            .manager
            .drive_foreground(now_ms)
            .await
            .expect("driven");
    }

    /// An invitation accepted while a leave of its circle is pending ends
    /// the leave: nothing asks to leave the circle joined, it is shared with
    /// at once, and it stands past the leave's bound. A later removal by a
    /// peer is a removal, not that leave.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_accept_ends_a_leave_still_pending() {
        use crate::relay::fanout::LEAVE_BOUND_MS;
        for restart in [false, true] {
            let (alice, bob, relay, group, wrap) = invited_while_leaving().await;

            let _joined = bob
                .manager
                .accept_invitation(&wrap.id)
                .await
                .expect("joined");
            let bob = if restart { restarted(bob) } else { bob };

            assert!(stands(&bob, &group).await);
            driven(&bob, NOW_MS + 1_000).await;
            assert!(stands(&bob, &group).await);
            driven(&bob, NOW_MS + LEAVE_BOUND_MS).await;
            assert!(stands(&bob, &group).await);

            let removal = removal(&alice, &relay, &group, &bob).await;
            let _handed = takes_in(&bob, &group, &removal).await;
            driven(&bob, NOW_MS + LEAVE_BOUND_MS).await;
            assert!(!gone(&bob.manager, &group));
            assert!(!shares(&bob, &group).await);
        }
    }

    /// The same when the accept joined and none of its rows were written:
    /// the leave's bound passes, and the next open gives the circle its row.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_accept_whose_rows_failed_outlives_the_leave_before_it() {
        use crate::relay::fanout::LEAVE_BOUND_MS;
        let (_alice, bob, _relay, group, wrap) = invited_while_leaving().await;

        accepts_unrecorded(&bob, &wrap).await;
        driven(&bob, NOW_MS + LEAVE_BOUND_MS).await;
        let bob = restarted(bob);
        bob.manager.recover_owed_outputs().await;

        assert!(stands(&bob, &group).await);
        assert_eq!(owed_outputs(&bob), 0);
    }

    /// The same when the process ended between the join and its rows,
    /// whichever of the drive that would carry the leave on and the
    /// recovery that writes the row runs first.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_accept_its_process_did_not_outlive_ends_the_leave_before_it() {
        use crate::relay::fanout::LEAVE_BOUND_MS;
        for drives_first in [vec![], vec![NOW_MS + 1_000], vec![NOW_MS + LEAVE_BOUND_MS]] {
            let (_alice, bob, _relay, group, wrap) = invited_while_leaving().await;
            bob.manager
                .accept_and_die_for_test(&wrap.id)
                .await
                .expect("joined");
            let bob = restarted(bob);

            for now_ms in drives_first {
                driven(&bob, now_ms).await;
            }
            bob.manager.recover_owed_outputs().await;

            assert!(stands(&bob, &group).await);
            driven(&bob, NOW_MS + LEAVE_BOUND_MS).await;
            assert!(stands(&bob, &group).await);
        }
    }

    /// And when the write that ends the leave fails: the accept is told it
    /// failed, no drive carries the leave on once the write can be made,
    /// and the next open gives the circle its row.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_accept_that_could_not_end_the_leave_ends_it_before_the_next_drive() {
        use crate::relay::fanout::LEAVE_BOUND_MS;
        let (_alice, bob, _relay, group, wrap) = invited_while_leaving().await;
        refuse(&bob.manager, "DELETE", "user_settings");
        assert!(bob.manager.accept_invitation(&wrap.id).await.is_err());
        assert!(
            bob.manager.leave_intent_at(&group).expect("read").is_some(),
            "premise: the leave still stands"
        );
        allow(&bob.manager, "DELETE", "user_settings");

        driven(&bob, NOW_MS + 1_000).await;
        assert!(stands(&bob, &group).await);
        driven(&bob, NOW_MS + LEAVE_BOUND_MS).await;
        let bob = restarted(bob);
        bob.manager.recover_owed_outputs().await;

        assert!(stands(&bob, &group).await);
    }

    /// A Welcome the shown inviter did not write is no consent: while its
    /// join is not undone yet, in this process or the next, the leave before
    /// it goes on and nothing is shared.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_accept_of_a_welcome_its_sender_did_not_write_ends_no_leave() {
        use crate::relay::fanout::LEAVE_BOUND_MS;
        for restart in [false, true] {
            let (alice, bob, relay, group) = pair().await;
            let _asked = bob
                .manager
                .leave_circle_driven(&group, NOW_MS)
                .await
                .expect("asked");
            let (removal, wrap) = invited_again(&alice, &relay, &group, &bob).await;
            let _handed = takes_in(&bob, &group, &removal).await;
            let wrap = forwarded(&bob, &Keys::generate(), &wrap).await;
            handed(&bob, &wrap).await;
            bob.manager
                .accept_and_die_for_test(&wrap.id)
                .await
                .expect("joined");
            let bob = if restart { restarted(bob) } else { bob };

            driven(&bob, NOW_MS + 1_000).await;
            assert!(!shares(&bob, &group).await);
            driven(&bob, NOW_MS + LEAVE_BOUND_MS).await;

            assert!(gone(&bob.manager, &group));
            let bob = restarted(bob);
            bob.manager.recover_owed_outputs().await;
            assert!(gone(&bob.manager, &group));
            assert!(!live(&bob.manager).await.contains(&group));
        }
    }

    /// A leave asked after an accept, or an invitation declined after one,
    /// is the later choice again: the circle is left, and no open brings it
    /// back. So is a leave the user only declined an invitation during.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_leave_or_a_decline_after_an_accept_leaves_the_circle() {
        use crate::relay::fanout::LEAVE_BOUND_MS;
        for (accepted, left_again) in [(true, true), (true, false), (false, false)] {
            let (_alice, bob, _relay, group, wrap) = invited_while_leaving().await;
            if accepted {
                accepts_unrecorded(&bob, &wrap).await;
            }

            if left_again {
                let _asked = bob
                    .manager
                    .leave_circle_driven(&group, NOW_MS + 1_000)
                    .await
                    .expect("asked");
            } else {
                bob.manager
                    .decline_invitation(&wrap.id)
                    .await
                    .expect("declined");
            }
            assert!(!shares(&bob, &group).await);
            driven(&bob, NOW_MS + 1_000 + LEAVE_BOUND_MS).await;

            assert!(gone(&bob.manager, &group));
            let bob = restarted(bob);
            bob.manager.recover_owed_outputs().await;
            assert!(gone(&bob.manager, &group));
            assert!(!shares(&bob, &group).await);
        }
    }

    /// A leave is the later choice from the instant it is marked: an open
    /// before MDK is asked for it gives a join accepted earlier no row, and
    /// ends no leave.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_leave_its_process_did_not_outlive_ends_the_accept_before_it() {
        use crate::relay::fanout::LEAVE_BOUND_MS;
        let (_alice, bob, _relay, group, wrap) = invited_while_leaving().await;
        accepts_unrecorded(&bob, &wrap).await;
        let _asked = leaves_unasked(&bob, &group, NOW_MS).await;
        let bob = restarted(bob);

        bob.manager.recover_owed_outputs().await;

        assert!(!shares(&bob, &group).await);
        driven(&bob, NOW_MS + LEAVE_BOUND_MS).await;
        assert!(gone(&bob.manager, &group));
        // Nothing is waited for on the held invitation's account any more.
        bob.manager.note_key_package_replaced(false);
        bob.manager.sweep_orphaned_groups().await.expect("swept");
        assert!(!live(&bob.manager).await.contains(&group));
    }

    /// A leave asked again stands though the accept before it, whose process
    /// ended before its row, had not ended the first leave yet.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_leave_asked_again_outlasts_an_accept_its_process_did_not_outlive() {
        use crate::relay::fanout::LEAVE_BOUND_MS;
        let (_alice, bob, _relay, group, wrap) = invited_while_leaving().await;
        bob.manager
            .accept_and_die_for_test(&wrap.id)
            .await
            .expect("joined");
        let bob = restarted(bob);

        let _asked = bob
            .manager
            .leave_circle_driven(&group, NOW_MS + 1_000)
            .await
            .expect("asked");
        driven(&bob, NOW_MS + 2_000).await;
        bob.manager.recover_owed_outputs().await;

        assert!(!shares(&bob, &group).await);
        driven(&bob, NOW_MS + 1_000 + LEAVE_BOUND_MS).await;
        assert!(gone(&bob.manager, &group));
    }

    /// The same when that call asks MDK for nothing, the runtime's leave
    /// request being unreadable, before the first leave's bound or at it:
    /// the accept is still the earlier choice, for the next drive and the
    /// next open.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_leave_asked_again_stands_though_mdk_was_not_asked_for_it() {
        use crate::relay::fanout::{LeaveStatus, LEAVE_BOUND_MS};
        for at_bound in [false, true] {
            let (_alice, bob, _relay, group, wrap) = invited_while_leaving().await;
            bob.manager
                .accept_and_die_for_test(&wrap.id)
                .await
                .expect("joined");
            let bob = restarted(bob);

            let at = if at_bound { LEAVE_BOUND_MS } else { 1_000 };
            let asked = leaves_unasked(&bob, &group, NOW_MS + at).await;
            assert_eq!(asked, LeaveStatus::Pending, "premise");

            driven(&bob, NOW_MS + 2_000).await;
            assert!(!shares(&bob, &group).await);
            let bob = restarted(bob);
            bob.manager.recover_owed_outputs().await;
            assert!(!shares(&bob, &group).await);
            driven(&bob, NOW_MS + LEAVE_BOUND_MS).await;

            assert!(gone(&bob.manager, &group));
            assert_eq!(owed_outputs(&bob), 0);
            bob.manager.note_key_package_replaced(false);
            bob.manager.sweep_orphaned_groups().await.expect("swept");
            assert!(!live(&bob.manager).await.contains(&group));
            assert!(!routed(&bob.manager, &group));
        }
    }

    /// A leave that waits for its hand-over is a leave: an accept before it,
    /// recorded or not, does not end it, in the next drives or the next
    /// process, and the circle is left once the hand-over is made.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_leave_waiting_for_its_hand_over_outlasts_the_accept_before_it() {
        use crate::relay::fanout::{LeaveStatus, LEAVE_BOUND_MS};
        for (recorded, restart) in [(true, false), (false, false), (false, true)] {
            let (alice, bob, relay, group, wrap) = accepted_unrecorded().await;
            if recorded {
                let _joined = bob
                    .manager
                    .accept_invitation(&wrap.id)
                    .await
                    .expect("joined");
            }
            made_sole_admin(&alice, &bob, &relay, &group).await;
            relay.on_publish(|_| Verdict::HangUp);
            let asked = bob
                .manager
                .leave_circle_driven(&group, NOW_MS)
                .await
                .expect("asked");
            assert_eq!(asked.status, LeaveStatus::Pending, "premise");
            assert!(
                bob.manager.kept_successor(&group).expect("read").is_some(),
                "premise: the leave waits for its hand-over"
            );
            relay.on_publish(|_| Verdict::Keep);
            let bob = if restart { restarted(bob) } else { bob };

            for step in 1..4 {
                bob.to(now_secs() + 600 * step);
                bob.window.advance_ms(60_000);
                driven(&bob, NOW_MS + step * 600_000).await;
                bob.manager.recover_owed_outputs().await;
                assert!(!shares(&bob, &group).await);
            }
            driven(&bob, NOW_MS + 2 * LEAVE_BOUND_MS).await;

            assert!(gone(&bob.manager, &group));
            let bob = restarted(bob);
            bob.manager.recover_owed_outputs().await;
            assert!(gone(&bob.manager, &group));
        }
    }

    /// A circle set aside at the open is left at once, with nothing asked of
    /// MDK: an open that reads it again gives a join accepted earlier no row.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_leave_of_a_circle_set_aside_ends_the_accept_before_it() {
        for recovered in [false, true] {
            let (_alice, bob, _relay, group, _wrap) = accepted_unrecorded().await;
            let bob = restarted_set_aside(bob, &group);
            if recovered {
                bob.manager.recover_owed_outputs().await;
            }
            let _asked = bob
                .manager
                .leave_circle_driven(&group, NOW_MS)
                .await
                .expect("left");
            assert!(gone(&bob.manager, &group), "premise: left");

            let bob = restarted_put_back(bob);
            bob.manager.recover_owed_outputs().await;

            assert!(gone(&bob.manager, &group));
            assert!(!shares(&bob, &group).await);
        }
    }

    /// The write a leave is refused at in the test below.
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum RefusedAt {
        /// Ending the consents before it.
        Consent,
        /// Marking the leave.
        Mark,
        /// Keeping the successor of its hand-over.
        Successor,
        /// The hand-over itself.
        HandOver,
        /// Deleting the row of a circle set aside.
        Row,
    }

    /// A leave the user is told was refused costs nothing: the circle whose
    /// accept is still owed its row is given it at the next open, no drive
    /// leaves it, and declining its invitation still undoes the join.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_refused_leave_takes_no_accept_with_it() {
        use crate::relay::fanout::LEAVE_BOUND_MS;
        for at in [
            RefusedAt::Consent,
            RefusedAt::Mark,
            RefusedAt::Successor,
            RefusedAt::HandOver,
            RefusedAt::Row,
        ] {
            for declined in [false, true] {
                let (alice, bob, relay, group, wrap) = accepted_unrecorded().await;
                if matches!(at, RefusedAt::Successor | RefusedAt::HandOver) {
                    made_sole_admin(&alice, &bob, &relay, &group).await;
                }
                let bob = if at == RefusedAt::Row {
                    restarted_set_aside(bob, &group)
                } else {
                    bob
                };
                let (op, table) = match at {
                    RefusedAt::Consent => ("DELETE", "accept_intents"),
                    RefusedAt::Mark | RefusedAt::Successor => ("INSERT", "user_settings"),
                    RefusedAt::HandOver => ("INSERT", "asked_changes"),
                    RefusedAt::Row => ("DELETE", "circles"),
                };

                refuse(&bob.manager, op, table);
                assert!(bob
                    .manager
                    .leave_circle_driven(&group, NOW_MS)
                    .await
                    .is_err());
                allow(&bob.manager, op, table);

                let bob = if at == RefusedAt::Row {
                    restarted_put_back(bob)
                } else {
                    bob
                };
                if declined {
                    bob.manager
                        .decline_invitation(&wrap.id)
                        .await
                        .expect("declined");
                    assert!(gone(&bob.manager, &group));
                    assert!(!shares(&bob, &group).await);
                    continue;
                }
                driven(&bob, NOW_MS + 1_000).await;
                assert!(stands(&bob, &group).await);
                let bob = restarted(bob);
                bob.manager.recover_owed_outputs().await;
                assert!(stands(&bob, &group).await);
                assert_eq!(owed_outputs(&bob), 0);
                driven(&bob, NOW_MS + LEAVE_BOUND_MS).await;
                assert!(stands(&bob, &group).await);
            }
        }
    }

    /// The same in a process whose first call is that leave, which is handed
    /// the join its open found owed: refused, it leaves the join and its
    /// consent as they were, so the circle stands, and its invitation can
    /// still be accepted or declined.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_leave_refused_before_the_opens_recovery_takes_no_accept_with_it() {
        #[derive(Debug, PartialEq, Eq)]
        enum Then {
            Nothing,
            Accepted,
            Declined,
        }
        for then in [Then::Nothing, Then::Accepted, Then::Declined] {
            let (alice, bob, relay, group, wrap) = accepted_unrecorded().await;
            made_sole_admin(&alice, &bob, &relay, &group).await;
            let bob = restarted(bob);
            refuse(&bob.manager, "INSERT", "asked_changes");
            assert!(bob
                .manager
                .leave_circle_driven(&group, NOW_MS)
                .await
                .is_err());
            allow(&bob.manager, "INSERT", "asked_changes");

            handed(&bob, &wrap).await;
            match then {
                Then::Nothing => {}
                Then::Accepted => {
                    let _joined = bob
                        .manager
                        .accept_invitation(&wrap.id)
                        .await
                        .expect("joined");
                }
                Then::Declined => {
                    bob.manager
                        .decline_invitation(&wrap.id)
                        .await
                        .expect("declined");
                    assert!(gone(&bob.manager, &group));
                    assert!(!shares(&bob, &group).await);
                    continue;
                }
            }
            assert!(stands(&bob, &group).await, "{then:?}");
            let bob = restarted(bob);
            bob.manager.recover_owed_outputs().await;
            assert!(stands(&bob, &group).await, "{then:?}");
            assert_eq!(owed_outputs(&bob), 0, "{then:?}");
        }
    }

    /// A leave asked before the open's recovery is the later choice still:
    /// the join it was handed is left, its MLS state is forgotten in the same
    /// process, and no later open shows it again.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_leave_asked_before_the_opens_recovery_outlasts_the_accept_owed() {
        use crate::relay::fanout::LEAVE_BOUND_MS;
        let (_alice, bob, _relay, group, _wrap) = accepted_unrecorded().await;
        let bob = restarted(bob);

        let _asked = bob
            .manager
            .leave_circle_driven(&group, NOW_MS)
            .await
            .expect("asked");

        assert!(!shares(&bob, &group).await);
        driven(&bob, NOW_MS + LEAVE_BOUND_MS).await;
        // No invitation held before the restart is waited for any more.
        bob.manager.note_key_package_replaced(false);
        driven(&bob, NOW_MS + LEAVE_BOUND_MS).await;
        assert!(!live(&bob.manager).await.contains(&group));
        assert!(!bob
            .manager
            .storage
            .left_groups()
            .expect("read")
            .contains(&group));

        let bob = restarted(bob);
        bob.manager.recover_owed_outputs().await;
        assert!(!shares(&bob, &group).await);
        assert_eq!(owed_outputs(&bob), 0);
        driven(&bob, NOW_MS + LEAVE_BOUND_MS).await;
        assert!(gone(&bob.manager, &group));
    }

    /// A leave that failed though it stands marked, pressed again or once
    /// its hand-over was made, is carried on by the next drive: the accept
    /// before it stays the earlier choice.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_failed_leave_that_is_carried_on_outlasts_the_accept_before_it() {
        use crate::relay::fanout::LEAVE_BOUND_MS;
        for again in [true, false] {
            let bob;
            let group;
            let _others;
            if again {
                let (alice, leaving, relay, circle, wrap) = invited_while_leaving().await;
                leaving
                    .manager
                    .accept_and_die_for_test(&wrap.id)
                    .await
                    .expect("joined");
                bob = restarted(leaving);
                group = circle;
                _others = (alice, relay);
            } else {
                let (alice, joined, relay, circle, _wrap) = accepted_unrecorded().await;
                made_sole_admin(&alice, &joined, &relay, &circle).await;
                bob = joined;
                group = circle;
                _others = (alice, relay);
            }
            // The mark stands, and MDK is not asked.
            exec(
                &bob.manager,
                "CREATE TRIGGER refuse_mark BEFORE INSERT ON user_settings \
                     WHEN NEW.key LIKE 'leave_intent%' \
                     AND EXISTS (SELECT 1 FROM user_settings WHERE key = NEW.key) \
                     BEGIN SELECT RAISE(ABORT, 'refused'); END;",
            );
            let failed = bob
                .manager
                .leave_circle_driven(&group, NOW_MS + LEAVE_BOUND_MS)
                .await
                .expect("answered as the leave that stands");
            assert_eq!(failed.status, LeaveStatus::Pending);
            assert!(
                bob.manager.leave_intent_at(&group).expect("read").is_some(),
                "premise"
            );
            exec(&bob.manager, "DROP TRIGGER refuse_mark;");

            driven(&bob, NOW_MS + LEAVE_BOUND_MS).await;
            bob.manager.recover_owed_outputs().await;
            assert!(!shares(&bob, &group).await);
            driven(&bob, NOW_MS + 2 * LEAVE_BOUND_MS).await;

            assert!(gone(&bob.manager, &group));
            let bob = restarted(bob);
            bob.manager.recover_owed_outputs().await;
            assert!(gone(&bob.manager, &group));
        }
    }

    /// A press that fails with its leave marked is answered as the pending
    /// leave it is, and the next drive carries it on, MDK having no request
    /// of it: a member whom MDK refused the request, an admin whose refused
    /// hand-over could not be unmarked, and one pressing again whose bound
    /// could not be renewed or with no hold to be had.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_press_that_fails_with_its_leave_marked_is_pending_and_is_carried_on() {
        use crate::relay::fanout::LEAVE_BOUND_MS;
        use cgka_traits::LeaveRequestStorage as _;
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        enum Fails {
            Request,
            Unmark,
            Renewal,
            Hold,
        }
        for at in [Fails::Request, Fails::Unmark, Fails::Renewal, Fails::Hold] {
            let (alice, bob, relay, group) = pair().await;
            let device = if at == Fails::Request { bob } else { alice };
            let press = || device.manager.leave_circle_driven(&group, NOW_MS);
            if matches!(at, Fails::Renewal | Fails::Hold) {
                relay.on_publish(|_| Verdict::Refuse("blocked: not now".to_owned()));
                let first = press().await.expect("asked");
                assert_eq!(first.status, LeaveStatus::Pending, "premise: {at:?}");
                relay.on_publish(|_| Verdict::Keep);
            }
            match at {
                Fails::Request => mdk_table_fails(&device, "cgka_messages", true),
                Fails::Unmark => {
                    refuse(&device.manager, "INSERT", "asked_changes");
                    refuse(&device.manager, "DELETE", "user_settings");
                }
                Fails::Renewal => refuse(&device.manager, "UPDATE", "user_settings"),
                Fails::Hold => device.manager.host().outrun_for_test(),
            }
            let offered = relay.offers();

            let pressed = press().await;

            assert!(
                pressed.is_ok_and(|left| left.status == LeaveStatus::Pending),
                "{at:?}: told it did not happen"
            );
            assert_eq!(relay.offers(), offered, "premise: {at:?}");
            match at {
                Fails::Request => mdk_table_fails(&device, "cgka_messages", false),
                Fails::Unmark => {
                    allow(&device.manager, "INSERT", "asked_changes");
                    allow(&device.manager, "DELETE", "user_settings");
                }
                Fails::Renewal => allow(&device.manager, "UPDATE", "user_settings"),
                Fails::Hold => {}
            }
            let device = if at == Fails::Hold {
                restarted(device)
            } else {
                device
            };
            let asked = |device: &Device| {
                device
                    .manager
                    .host()
                    .store()
                    .leave_request(&group)
                    .expect("read")
                    .is_some()
            };
            assert!(!asked(&device), "premise: {at:?}: MDK was not asked");
            assert!(!shares(&device, &group).await, "{at:?}");

            device.window.advance_ms(60_000);
            driven(&device, NOW_MS + 60_000).await;
            assert!(asked(&device), "{at:?}: not carried on");
            assert!(relay.offers() > offered, "{at:?}: nothing was sent");
            assert!(!shares(&device, &group).await, "{at:?}");
            driven(&device, NOW_MS + LEAVE_BOUND_MS).await;
            assert!(gone(&device.manager, &group), "{at:?}");
        }
    }

    /// A press that cannot read whether its leave stands is answered as the
    /// failure it met, never as a pending leave: nothing may have been
    /// marked, and the user is to ask again.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_press_whose_mark_cannot_be_read_is_not_told_as_a_leave() {
        let (_alice, bob, relay, group) = pair().await;
        let offered = relay.offers();
        exec(
            &bob.manager,
            "ALTER TABLE user_settings RENAME TO user_settings_away;",
        );

        let pressed = bob.manager.leave_circle_driven(&group, NOW_MS).await;

        assert!(pressed.is_err());
        assert_eq!(relay.offers(), offered, "premise: nothing was asked");
        exec(
            &bob.manager,
            "ALTER TABLE user_settings_away RENAME TO user_settings;",
        );
        assert_eq!(bob.manager.leave_intent_at(&group).expect("read"), None);
    }

    /// A second press that cannot read whether a relay may hold the request
    /// takes it as one that may: the first press's instant stands.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_second_press_that_cannot_read_the_request_keeps_its_instant() {
        let (_alice, bob, _relay, group) = pair().await;
        let first = bob.manager.leave_circle_driven(&group, NOW_MS).await;
        assert_eq!(first.expect("asked").status, LeaveStatus::Proposed);
        let instant = bob.manager.leave_intent_at(&group).expect("read");
        assert!(instant.is_some(), "premise: marked");

        mdk_table_fails(&bob, "cgka_leave_requests", true);
        let _again = bob
            .manager
            .leave_circle_driven(&group, NOW_MS + 3_600_000)
            .await;
        mdk_table_fails(&bob, "cgka_leave_requests", false);

        assert_eq!(bob.manager.leave_intent_at(&group).expect("read"), instant);
    }

    /// A store that cannot say whether a circle is being left, Haven's or
    /// MDK's, holds its locations as one that says it is.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_leave_that_cannot_be_read_holds_the_seal() {
        for of_mdk in [false, true] {
            let (alice, _bob, relay, group) = pair().await;
            let fails = |on: bool| {
                if of_mdk {
                    mdk_table_fails(&alice, "cgka_leave_requests", on);
                } else {
                    let (from, to) = if on {
                        ("user_settings", "user_settings_away")
                    } else {
                        ("user_settings_away", "user_settings")
                    };
                    exec(
                        &alice.manager,
                        &format!("ALTER TABLE {from} RENAME TO {to};"),
                    );
                }
            };
            let offered = relay.offers();

            fails(true);
            let sent = alice
                .manager
                .seal_location_driven(
                    &group,
                    &LocationMessage::new(48.2, 16.3),
                    DriveMode::Full,
                    0,
                )
                .await;
            fails(false);

            assert!(
                sent.is_ok_and(|sent| matches!(
                    sent.seal,
                    LocationSeal::Deferred(SendHeld::Leaving)
                )),
                "MDK's {of_mdk}"
            );
            assert_eq!(relay.offers(), offered, "MDK's {of_mdk}: a location left");
            assert!(shares(&alice, &group).await, "MDK's {of_mdk}");
        }
    }

    /// The process of a newer accept ended before it could end the consent
    /// of an older one. Before the next recovery, declining the older
    /// invitation undoes nothing of the circle the newer one joined, unless
    /// that Welcome is not from the inviter it showed; declining the newer
    /// one leaves the circle.
    #[tokio::test(flavor = "multi_thread")]
    async fn declining_one_of_two_accepts_still_owed_follows_the_newer_one() {
        for (newer_declined, forged) in [(false, false), (true, false), (false, true)] {
            let (alice, bob, relay, group, older) = accepted_unrecorded().await;
            let (removal, newer) = invited_again(&alice, &relay, &group, &bob).await;
            let _handed = takes_in(&bob, &group, &removal).await;
            let newer = if forged {
                forwarded(&bob, &Keys::generate(), &newer).await
            } else {
                newer
            };
            handed(&bob, &newer).await;
            bob.manager
                .accept_and_die_for_test(&newer.id)
                .await
                .expect("joined");
            let bob = restarted(bob);
            assert_eq!(owed_outputs(&bob), 2, "premise: both joins are owed");

            let declined = if newer_declined { &newer } else { &older };
            bob.manager
                .decline_invitation(&declined.id)
                .await
                .expect("declined");
            let left = newer_declined || forged;
            assert_eq!(gone(&bob.manager, &group), left);
            bob.manager.recover_owed_outputs().await;

            if left {
                assert!(gone(&bob.manager, &group));
                assert!(!shares(&bob, &group).await);
            } else {
                assert!(stands(&bob, &group).await);
            }
            assert_eq!(owed_outputs(&bob), 0);
        }
    }

    /// A leave that waits for its hand-over is ended by a later accept too,
    /// a rejoin the user confirmed included.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_accept_ends_a_leave_that_waited_for_its_hand_over() {
        for confirmed in [false, true] {
            let (alice, bob, relay, group) = pair().await;
            bob.manager
                .storage
                .mark_leave_intent(
                    &group,
                    i64::try_from(NOW_MS / 1_000).expect("a time"),
                    Some(&alice.hex()),
                )
                .expect("kept");
            let (removal, wrap) = invited_again(&alice, &relay, &group, &bob).await;
            if !confirmed {
                let _handed = takes_in(&bob, &group, &removal).await;
            }
            handed(&bob, &wrap).await;

            let accepted = bob.manager.accept_invitation(&wrap.id).await;
            assert_eq!(accepted.is_ok(), !confirmed, "premise");
            if confirmed {
                let _rejoined = confirms(&bob, &wrap).await;
            }

            driven(&bob, NOW_MS).await;
            assert!(stands(&bob, &group).await);
        }
    }

    /// Bob confirming the one replacement offer of the invitation `wrap`.
    async fn confirms(bob: &Device, wrap: &Event) -> CircleWithMembers {
        let offers = bob
            .manager
            .rejoin_offers_for_invitation(&wrap.id)
            .await
            .expect("offers");
        assert_eq!(offers.len(), 1, "premise: one offer");
        bob.manager
            .confirm_group_rejoin(&wrap.id, &offers[0].local_state_token)
            .await
            .expect("rejoined")
    }

    /// MDK takes back no request to leave a circle that can be left. A join
    /// that would carry one along is not reported as made: the user is told
    /// a new invitation is needed, and the leave goes on.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_accept_mdk_would_leave_again_needs_a_new_invite() {
        use crate::relay::fanout::LEAVE_BOUND_MS;
        for halted in [false, true] {
            let (alice, bob, relay, group) = pair().await;
            let (removal, wrap) = invited_again(&alice, &relay, &group, &bob).await;
            if !halted {
                // The Welcome joined before the leave is accepted again.
                let _handed = takes_in(&bob, &group, &removal).await;
                handed(&bob, &wrap).await;
                accepts_unrecorded(&bob, &wrap).await;
            }
            let _asked = bob
                .manager
                .leave_circle_driven(&group, NOW_MS)
                .await
                .expect("asked");
            // A halted copy cannot apply its removal, and a Welcome replaces
            // it with no confirmation.
            let bob = if halted {
                let bob = restarted_halted(bob, &group);
                handed(&bob, &wrap).await;
                bob
            } else {
                bob
            };

            let accepted = bob.manager.accept_invitation(&wrap.id).await;

            assert!(matches!(accepted, Err(CircleError::NeedsNewInvite)));
            assert_eq!(held_invitations(&bob.manager), 0);
            assert!(!shares(&bob, &group).await);
            driven(&bob, NOW_MS + LEAVE_BOUND_MS).await;
            assert!(gone(&bob.manager, &group));
            let bob = restarted(bob);
            bob.manager.recover_owed_outputs().await;
            assert!(gone(&bob.manager, &group));
        }
    }

    /// The same found by the recovery of an accept its process did not
    /// outlive: no circle is reported joined that MDK goes on leaving.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_recovered_join_mdk_would_leave_again_leaves_the_leave_standing() {
        use crate::relay::fanout::LEAVE_BOUND_MS;
        let (alice, bob, relay, group) = pair().await;
        let (_removal, wrap) = invited_again(&alice, &relay, &group, &bob).await;
        let _asked = bob
            .manager
            .leave_circle_driven(&group, NOW_MS)
            .await
            .expect("asked");
        let bob = restarted_halted(bob, &group);
        handed(&bob, &wrap).await;
        bob.manager
            .accept_and_die_for_test(&wrap.id)
            .await
            .expect("joined");
        let bob = restarted(bob);

        bob.manager.recover_owed_outputs().await;

        assert!(bob.manager.leave_intent_at(&group).expect("read").is_some());
        assert_eq!(owed_outputs(&bob), 0);
        driven(&bob, NOW_MS + LEAVE_BOUND_MS).await;
        assert!(gone(&bob.manager, &group));
    }

    /// Accepting the Welcome of a join again, after a leave MDK was not
    /// asked for yet, ends that leave: the accept is the later choice.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_repeated_accept_ends_a_leave_mdk_was_not_asked_for() {
        use crate::relay::fanout::LEAVE_BOUND_MS;
        let (_alice, bob, _relay, group, wrap) = invited_while_leaving().await;
        accepts_unrecorded(&bob, &wrap).await;
        let _asked = leaves_unasked(&bob, &group, NOW_MS).await;
        assert!(!shares(&bob, &group).await, "premise: being left");

        let _joined = bob
            .manager
            .accept_invitation(&wrap.id)
            .await
            .expect("joined");

        driven(&bob, NOW_MS + LEAVE_BOUND_MS).await;
        assert!(stands(&bob, &group).await);
    }

    /// How a later invitation to a circle is answered in the tests below.
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Later {
        Accepted,
        /// Accepted, with none of its rows written.
        Unrecorded,
        /// Accepted over a copy that stands, and confirmed.
        Confirmed,
    }

    /// Declining an older invitation whose join is still owed its row undoes
    /// nothing of the circle a newer accept joined, before a restart and
    /// after it, though the newer one's own rows were not written yet.
    #[tokio::test(flavor = "multi_thread")]
    async fn declining_an_older_invitation_keeps_the_circle_a_newer_accept_joined() {
        for later in [Later::Accepted, Later::Unrecorded, Later::Confirmed] {
            for joined_before in [false, true] {
                let (alice, bob) = (device(), device());
                let relay = ScriptedRelay::start();
                let (group, welcomes) = invited(&alice, &relay, &[&bob]).await;
                let older = if joined_before {
                    let _circle = joins(&bob, &welcomes[0]).await;
                    let (removal, wrap) = invited_again(&alice, &relay, &group, &bob).await;
                    let _handed = takes_in(&bob, &group, &removal).await;
                    wrap
                } else {
                    welcomes[0].clone()
                };
                handed(&bob, &older).await;
                accepts_unrecorded(&bob, &older).await;

                let (removal, newer) = invited_again(&alice, &relay, &group, &bob).await;
                if later != Later::Confirmed {
                    let _handed = takes_in(&bob, &group, &removal).await;
                }
                handed(&bob, &newer).await;
                match later {
                    Later::Accepted => {
                        let _joined = bob
                            .manager
                            .accept_invitation(&newer.id)
                            .await
                            .expect("joined");
                    }
                    Later::Unrecorded => accepts_unrecorded(&bob, &newer).await,
                    Later::Confirmed => {
                        let held = bob.manager.accept_invitation(&newer.id).await;
                        assert!(
                            matches!(held, Err(CircleError::RejoinConfirmationRequired)),
                            "premise"
                        );
                        let _rejoined = confirms(&bob, &newer).await;
                    }
                }

                bob.manager
                    .decline_invitation(&older.id)
                    .await
                    .expect("declined");

                assert!(live(&bob.manager).await.contains(&group));
                if later != Later::Unrecorded {
                    assert!(stands(&bob, &group).await);
                }
                let bob = restarted(bob);
                bob.manager.recover_owed_outputs().await;
                assert!(stands(&bob, &group).await);
                assert_eq!(owed_outputs(&bob), 0);
            }
        }
    }

    // ---------- Groups no row names ----------

    /// What a kill inside a create leaves the next process: Alice's group
    /// on `relay` owing its invitee a founding Welcome nothing was asked to
    /// take, the invitee's inbox routed to `inbox` as another circle of
    /// theirs routes it. With `named` the row was written; not `sealed`,
    /// the create left the Welcome unsealed, and MDK's next pass seals it
    /// and sends it.
    async fn killed_in_a_create(
        relay: &ScriptedRelay,
        inbox: &ScriptedRelay,
        named: bool,
        sealed: bool,
    ) -> (Device, GroupId) {
        let (alice, bob) = (device(), device());
        let request = circle_request_at(ROUTING, &[endpoint(relay)], vec![package_of(&bob).await]);
        let mut d = alice.manager.host().drive().await.expect("a hold");
        if !sealed {
            d.local(None, |rt| {
                rt.fail_next_founding_welcome_ref_lookup_for_test();
            });
        }
        let prepared = d
            .prepare_create_group(request)
            .await
            .unwrap_or_else(|_| panic!("the group is founded"));
        drop(d);
        if named {
            row(&alice.manager, &prepared.group_id, ROUTING);
        }
        let alice = restarted(alice);
        alice
            .manager
            .host()
            .routing()
            .set_inbox(bob.id(), vec![endpoint(inbox)]);
        (alice, prepared.group_id)
    }

    /// Alice's group on `relay` whose founding Welcome `inbox` was asked to
    /// take, and no row, in the next process.
    async fn invited_with_no_row(
        relay: &ScriptedRelay,
        inbox: &ScriptedRelay,
    ) -> (Device, GroupId) {
        let (alice, bob) = (device(), device());
        alice
            .manager
            .host()
            .routing()
            .set_inbox(bob.id(), vec![endpoint(inbox)]);
        let request = circle_request_at(ROUTING, &[endpoint(relay)], vec![package_of(&bob).await]);
        let mut d = alice.manager.host().drive().await.expect("a hold");
        let (group, _unread) = d
            .create_group(request)
            .await
            .unwrap_or_else(|_| panic!("the circle is created"));
        drop(d);
        let alice = restarted(alice);
        alice
            .manager
            .host()
            .routing()
            .set_inbox(bob.id(), vec![endpoint(inbox)]);
        (alice, group)
    }

    /// Where the founding Welcomes of `group` stand.
    async fn welcomes(manager: &CircleManager, group: &GroupId) -> Vec<WelcomeState> {
        let mut d = manager.host().drive().await.expect("a hold");
        welcome_states(&mut d, group)
            .into_iter()
            .map(|(_, state)| state)
            .collect()
    }

    /// A group no row names that a relay was asked to take a Welcome of is
    /// kept: an invitee may hold that Welcome. The open's recovery writes
    /// its row from what the engine holds of it, and the circle is asked
    /// for like any other.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_rowless_group_whose_welcomes_were_attempted_is_kept_and_given_a_row() {
        for taken in [true, false] {
            let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
            if !taken {
                inbox.on_publish(|_| Verdict::Refuse("blocked: not now".to_owned()));
            }
            let (alice, group) = invited_with_no_row(&relay, &inbox).await;
            assert_eq!(wraps(&inbox).len(), usize::from(taken), "premise");
            assert!(
                alice
                    .manager
                    .storage
                    .get_circle(&group)
                    .expect("read")
                    .is_none(),
                "premise: no row"
            );

            alice.manager.recover_owed_outputs().await;

            let named = alice
                .manager
                .storage
                .get_circle(&group)
                .expect("read")
                .expect("a row");
            assert_eq!(named.nostr_group_id, ROUTING);
            assert_eq!(asked_relays(&alice.manager, &group), [relay.url()]);
            assert!(ledger(&alice.manager).contains(&relay.url().to_owned()));
            assert!(live(&alice.manager).await.contains(&group));
            assert!(alice
                .manager
                .storage
                .left_groups()
                .expect("read")
                .is_empty());
        }
    }

    /// The row of such a group is written only once its relays are in the
    /// contamination ledger: until then the group is kept, unlisted, and
    /// the next recovery that can write the entry writes the row.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_rowless_groups_row_waits_for_its_relays_to_enter_the_ledger() {
        let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
        let (alice, group) = invited_with_no_row(&relay, &inbox).await;
        refuse(&alice.manager, "INSERT", "contaminated_relays");

        alice.manager.recover_owed_outputs().await;

        assert!(alice
            .manager
            .storage
            .get_circle(&group)
            .expect("read")
            .is_none());
        assert!(live(&alice.manager).await.contains(&group));
        assert!(alice
            .manager
            .storage
            .left_groups()
            .expect("read")
            .is_empty());

        allow(&alice.manager, "INSERT", "contaminated_relays");
        alice.manager.reconcile_routing().await;

        assert!(alice
            .manager
            .storage
            .get_circle(&group)
            .expect("read")
            .is_some());
        assert!(ledger(&alice.manager).contains(&relay.url().to_owned()));
    }

    /// Groups no row names are settled one by one: one that cannot be yet
    /// hides none after it, and is asked about again.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_rowless_group_that_cannot_be_settled_hides_none_after_it() {
        let alice = device();
        let relay = ScriptedRelay::start();
        for routing in [ROUTING, [0x4d; 32]] {
            let request = circle_request_at(routing, &[endpoint(&relay)], vec![]);
            let mut d = alice.manager.host().drive().await.expect("a hold");
            let _unread = d
                .create_group(request)
                .await
                .unwrap_or_else(|_| panic!("the circle is created"));
            drop(d);
        }
        let alice = restarted(alice);
        let [first, later] = alice.manager.host().groups_at_open() else {
            panic!("premise: two groups");
        };
        // The first in the order they are asked about, whichever it is.
        exec(
            &alice.manager,
            &format!(
                "CREATE TRIGGER refuse_first BEFORE INSERT ON left_groups \
                 WHEN NEW.mls_group_id = X'{}' BEGIN SELECT RAISE(ABORT, 'refused'); END;",
                hex::encode(first.as_slice())
            ),
        );

        alice.manager.recover_owed_outputs().await;

        assert_eq!(live(&alice.manager).await, std::slice::from_ref(first));
        assert!(!live(&alice.manager).await.contains(later));
        assert!(alice.manager.recovery_owed.load(Ordering::Acquire));

        exec(&alice.manager, "DROP TRIGGER refuse_first;");
        alice.manager.reconcile_routing().await;

        assert!(live(&alice.manager).await.is_empty());
        assert!(!alice.manager.recovery_owed.load(Ordering::Acquire));
    }

    /// A disbanded circle the user left keeps its tombstone and is given no
    /// row, though a relay was asked to take a Welcome of it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_disbanded_circle_no_row_names_is_given_none_and_is_settled() {
        use cgka_traits::storage::GroupStorage as _;
        let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
        let (alice, group) = invited_with_no_row(&relay, &inbox).await;
        let store = alice.manager.host().store();
        let mut record = store.get_group(&group).expect("the record");
        record.disbanded = Some(cgka_traits::group::DisbandTombstone {
            epoch: record.epoch,
            actor: alice.id(),
            origin_commit_id: None,
            commit_digest: [0; 32],
            local_was_committer_leaf: true,
            former_members: Vec::new(),
            announced: true,
        });
        store
            .put_group_keeping_roster(&record)
            .expect("the tombstone is kept");

        alice.manager.recover_owed_outputs().await;

        assert!(gone(&alice.manager, &group));
        assert!(!alice.manager.recovery_owed.load(Ordering::Acquire));
        assert!(store
            .get_group(&group)
            .expect("the record")
            .disbanded
            .is_some());
    }

    /// A group no row names that no relay was asked to take a Welcome of
    /// is forgotten by the open's recovery, with what it owes: its founding
    /// Welcome, sealed by its create or not, is never sent.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_rowless_group_no_relay_was_asked_for_is_forgotten_with_its_welcome() {
        for sealed in [false, true] {
            let (relay, inbox, own) = (
                ScriptedRelay::start(),
                ScriptedRelay::start(),
                ScriptedRelay::start(),
            );
            let (alice, group) = killed_in_a_create(&relay, &inbox, false, sealed).await;
            alice
                .manager
                .add_user_relay(own.url(), RelayType::KeyPackage)
                .expect("an own relay");

            alice.manager.recover_owed_outputs().await;

            assert!(!live(&alice.manager).await.contains(&group));
            assert!(!routed(&alice.manager, &group));
            assert!(alice
                .manager
                .storage
                .get_circle(&group)
                .expect("read")
                .is_none());
            tick(&alice).await;
            assert_eq!(
                key_packages_on(&own).len(),
                1,
                "premise: the tick's pass ran"
            );
            assert_eq!(wraps(&inbox).len(), 0);
        }
    }

    /// Keeping wins over withdrawing: a Welcome a relay was asked to take,
    /// and did not, is still owed once the recovery has written its group's
    /// row, and the screen of Welcomes no row names leaves it be.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_welcome_a_relay_was_asked_to_take_is_kept_owed_once_its_group_has_a_row() {
        let (relay, inbox, own) = (
            ScriptedRelay::start(),
            ScriptedRelay::start(),
            ScriptedRelay::start(),
        );
        inbox.on_publish(|_| Verdict::Refuse("blocked: not now".to_owned()));
        let (alice, group) = invited_with_no_row(&relay, &inbox).await;
        alice
            .manager
            .add_user_relay(own.url(), RelayType::KeyPackage)
            .expect("an own relay");
        assert_eq!(
            welcomes(&alice.manager, &group).await,
            [WelcomeState::Pending],
            "premise: the Welcome is owed"
        );

        alice.manager.recover_owed_outputs().await;
        tick(&alice).await;

        assert_eq!(
            key_packages_on(&own).len(),
            1,
            "premise: the tick ran its pass"
        );
        assert!(alice
            .manager
            .storage
            .get_circle(&group)
            .expect("read")
            .is_some());
        assert_ne!(
            welcomes(&alice.manager, &group).await,
            [WelcomeState::NotDeliverable]
        );
    }

    /// Each catch-up plane makes the open's recovery before its first
    /// maintenance pass, which sends whatever a live group owes: a group no
    /// row names is forgotten first, and its founding Welcome, left
    /// unsealed by its create, never leaves. The same pass sends the
    /// Welcome of a group a row names.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_catch_up_plane_recovers_before_its_first_maintenance_pass() {
        use crate::relay::catchup::{run_catchup_in_background, run_catchup_in_foreground};
        use crate::relay::runtime_transport::BackgroundSends;
        for (in_front, named) in [(true, true), (true, false), (false, true), (false, false)] {
            let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
            let (alice, group) = killed_in_a_create(&relay, &inbox, named, false).await;
            let relays = RelayManager::new();

            let _swept = if in_front {
                run_catchup_in_foreground(&alice.manager, &relays, 5).await
            } else {
                let sends = BackgroundSends {
                    permitted: true,
                    window: None,
                    epoch: 0,
                };
                run_catchup_in_background(&alice.manager, &relays, 5, sends).await
            };

            assert_eq!(wraps(&inbox).len(), usize::from(named));
            assert_eq!(live(&alice.manager).await.contains(&group), named);
        }
    }

    /// A plane whose hold runs the runtime's maintenance pass.
    #[derive(Clone, Copy, Debug)]
    enum Maintaining {
        ForegroundCatchUp,
        BackgroundCatchUp,
        LiveDrive,
        Burst,
        WakeWithNoSession,
    }

    impl Maintaining {
        const ALL: [Self; 5] = [
            Self::ForegroundCatchUp,
            Self::BackgroundCatchUp,
            Self::LiveDrive,
            Self::Burst,
            Self::WakeWithNoSession,
        ];

        /// One pass of the plane, and nothing of the session's before it.
        async fn runs(self, manager: &Arc<CircleManager>) {
            use crate::relay::catchup::{run_catchup_in_background, run_catchup_in_foreground};
            use crate::relay::live_sync::processor::EngineProcessor;
            use crate::relay::live_sync::{EventBus, LiveDriver};
            use crate::relay::runtime_transport::BackgroundSends;
            let relays = RelayManager::new();
            let live = || {
                EngineProcessor::with_driver(
                    Arc::clone(manager),
                    EventBus::new(),
                    LiveDriver::default(),
                )
            };
            match self {
                Self::ForegroundCatchUp => {
                    let _swept = run_catchup_in_foreground(manager, &relays, 5).await;
                }
                Self::BackgroundCatchUp => {
                    let sends = BackgroundSends {
                        permitted: true,
                        window: None,
                        epoch: 0,
                    };
                    let _swept = run_catchup_in_background(manager, &relays, 5, sends).await;
                }
                Self::LiveDrive => {
                    let processor = live();
                    processor.for_test().set_background_burst(false);
                    processor.for_test().drive_due().await;
                }
                Self::Burst => {
                    let processor = live();
                    processor.for_test().set_background_burst(true);
                    let _ran = processor.for_test().burst_maintenance(0).await;
                }
                Self::WakeWithNoSession => {
                    let sends = for_window(Duration::from_mins(1));
                    let _resumed = manager.drive_background(sends).await;
                }
            }
        }
    }

    fn stopped(manager: &CircleManager) -> Option<MaintenanceStopped> {
        manager.host().gate().maintenance_stopped()
    }

    /// The live plane, and a wake with no live session, make the open's
    /// recovery before their maintenance pass though no other pass of the session came first: the founding Welcome
    /// of a group no row names never leaves, and that of a group a row names
    /// does.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_live_pass_recovers_before_its_maintenance_whatever_ran_before_it() {
        for plane in [
            Maintaining::LiveDrive,
            Maintaining::Burst,
            Maintaining::WakeWithNoSession,
        ] {
            for named in [true, false] {
                let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
                let (alice, group) = killed_in_a_create(&relay, &inbox, named, false).await;
                let manager = Arc::new(alice.manager);

                plane.runs(&manager).await;

                assert_eq!(wraps(&inbox).len(), usize::from(named), "{plane:?}");
                assert_eq!(live(&manager).await.contains(&group), named, "{plane:?}");
            }
        }
    }

    /// While the open's recovery cannot be made, no plane runs its
    /// maintenance pass, and none withdraws a Welcome whose group is owed
    /// its row: the stop is told, and the next pass that can recover gives
    /// the group its row and ends it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_recovery_that_cannot_be_made_stops_every_planes_maintenance_and_withdraws_nothing() {
        for plane in Maintaining::ALL {
            let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
            inbox.on_publish(|_| Verdict::Refuse("blocked: not now".to_owned()));
            let (alice, group) = invited_with_no_row(&relay, &inbox).await;
            refuse(&alice.manager, "INSERT", "contaminated_relays");
            let uptime = alice.uptime.clone();
            let manager = Arc::new(alice.manager);

            plane.runs(&manager).await;

            assert_eq!(
                stopped(&manager),
                Some(MaintenanceStopped::RecoveryOwed),
                "{plane:?}"
            );
            assert_eq!(
                welcomes(&manager, &group).await,
                [WelcomeState::Pending],
                "{plane:?}"
            );

            allow(&manager, "INSERT", "contaminated_relays");
            uptime.advance(Duration::from_mins(1));
            plane.runs(&manager).await;

            assert_eq!(stopped(&manager), None, "{plane:?}");
            assert!(
                manager.storage.get_circle(&group).expect("read").is_some(),
                "{plane:?}"
            );
            assert_ne!(
                welcomes(&manager, &group).await,
                [WelcomeState::NotDeliverable],
                "{plane:?}"
            );
        }
    }

    /// Alice's group no row names, its Welcome asked of `inbox` and refused,
    /// in a process whose open cannot be recovered: the ledger write that
    /// goes before the group's row fails. `inbox` takes the next one, and
    /// `own` is Alice's own relay.
    async fn owed_its_row(
        relay: &ScriptedRelay,
        inbox: &ScriptedRelay,
        own: &ScriptedRelay,
    ) -> (Device, GroupId) {
        inbox.on_publish(|_| Verdict::Refuse("blocked: not now".to_owned()));
        let (alice, group) = invited_with_no_row(relay, inbox).await;
        alice
            .manager
            .add_user_relay(own.url(), RelayType::KeyPackage)
            .expect("an own relay");
        refuse(&alice.manager, "INSERT", "contaminated_relays");
        inbox.on_publish(|_| Verdict::Keep);
        alice.to(now_secs() + 600);
        (alice, group)
    }

    /// The recovery is still owed, and the group's Welcome with it: neither
    /// withdrawn nor sent.
    async fn kept_for_the_recovery(alice: &Device, group: &GroupId, inbox: &ScriptedRelay) {
        assert_eq!(
            stopped(&alice.manager),
            Some(MaintenanceStopped::RecoveryOwed)
        );
        assert_eq!(
            welcomes(&alice.manager, group).await,
            [WelcomeState::Pending]
        );
        assert_eq!(wraps(inbox).len(), 0);
    }

    /// The recovery was made: the group has its row, and its Welcome was
    /// sent.
    async fn named_and_sent(alice: &Device, group: &GroupId, inbox: &ScriptedRelay) {
        assert_eq!(stopped(&alice.manager), None);
        assert!(alice
            .manager
            .storage
            .get_circle(group)
            .expect("read")
            .is_some());
        assert_eq!(welcomes(&alice.manager, group).await, [WelcomeState::Sent]);
        assert_eq!(wraps(inbox).len(), 1);
    }

    /// A foreground drive that cannot make the open's recovery withdraws no
    /// Welcome of a group owed its row, in its resume or its route lookups,
    /// and runs no maintenance; the first that can writes the row and sends
    /// the Welcome.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_foreground_drive_keeps_the_welcome_of_a_group_owed_its_row() {
        let (relay, inbox, own) = (
            ScriptedRelay::start(),
            ScriptedRelay::start(),
            ScriptedRelay::start(),
        );
        let (alice, group) = owed_its_row(&relay, &inbox, &own).await;

        driven(&alice, NOW_MS).await;

        kept_for_the_recovery(&alice, &group, &inbox).await;
        allow(&alice.manager, "INSERT", "contaminated_relays");
        driven(&alice, NOW_MS).await;
        named_and_sent(&alice, &group, &inbox).await;
    }

    /// The same of the `KeyPackage` tick, which publishes no package either
    /// until the recovery is made.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_key_package_tick_keeps_the_welcome_of_a_group_owed_its_row() {
        let (relay, inbox, own) = (
            ScriptedRelay::start(),
            ScriptedRelay::start(),
            ScriptedRelay::start(),
        );
        let (alice, group) = owed_its_row(&relay, &inbox, &own).await;

        tick(&alice).await;

        kept_for_the_recovery(&alice, &group, &inbox).await;
        assert_eq!(key_packages_on(&own).len(), 0);
        allow(&alice.manager, "INSERT", "contaminated_relays");
        tick(&alice).await;
        named_and_sent(&alice, &group, &inbox).await;
        assert_eq!(key_packages_on(&own).len(), 1);
    }

    /// The write of the row a group founded on [`ROUTING`] is owed fails,
    /// and nothing else does.
    const REFUSE_ITS_ROW: &str = "CREATE TRIGGER refuse_its_row BEFORE INSERT ON circles \
         WHEN hex(NEW.nostr_group_id) = \
         '3C3C3C3C3C3C3C3C3C3C3C3C3C3C3C3C3C3C3C3C3C3C3C3C3C3C3C3C3C3C3C3C' \
         BEGIN SELECT RAISE(ABORT, 'refused'); END;";

    /// The group owed its row, once the inbox takes its Welcome, is sent it
    /// by the next drive.
    async fn sent_by_the_next_drive(alice: &Device, group: &GroupId, inbox: &ScriptedRelay) {
        assert_eq!(
            welcomes(&alice.manager, group).await,
            [WelcomeState::Pending]
        );
        inbox.on_publish(|_| Verdict::Keep);
        alice.to(now_secs() + 600);
        driven(alice, NOW_MS).await;
        named_and_sent(alice, group, inbox).await;
    }

    /// A create that is the first call of its process recovers the open
    /// first, so a group owed its row keeps its Welcome. While the recovery
    /// cannot be made the create is refused and leaves nothing; asked again
    /// once it can, it is made, with no other pass in between.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_create_first_in_its_process_keeps_the_welcome_of_a_group_owed_its_row() {
        for recoverable in [true, false] {
            let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
            inbox.on_publish(|_| Verdict::Refuse("blocked: not now".to_owned()));
            let (alice, group) = invited_with_no_row(&relay, &inbox).await;
            let config = CircleConfig::new("Other").with_relays([relay.url().to_owned()]);

            if !recoverable {
                exec(&alice.manager, REFUSE_ITS_ROW);
                let refused = alice.manager.create_circle_driven(&[], &config).await;
                assert!(matches!(refused, Err(CircleError::EngineHeld)));
                assert_eq!(live(&alice.manager).await, std::slice::from_ref(&group));
                assert!(alice
                    .manager
                    .storage
                    .get_all_circles()
                    .expect("read")
                    .is_empty());
                kept_for_the_recovery(&alice, &group, &inbox).await;
                exec(&alice.manager, "DROP TRIGGER refuse_its_row;");
            }
            let created = alice
                .manager
                .create_circle_driven(&[], &config)
                .await
                .expect("created");

            assert!(live(&alice.manager)
                .await
                .contains(&created.circle.mls_group_id));
            sent_by_the_next_drive(&alice, &group, &inbox).await;
        }
    }

    /// Another circle of Alice's, founded straight on the session: no call
    /// of the manager's, so nothing is recovered by it.
    async fn founded_beside(alice: &Device, relay: &ScriptedRelay) -> GroupId {
        const OTHER: [u8; 32] = [0x4d; 32];
        let request = circle_request_at(OTHER, &[endpoint(relay)], Vec::new());
        let mut d = alice.manager.host().drive().await.expect("a hold");
        let (other, _unread) = d
            .create_group(request)
            .await
            .unwrap_or_else(|_| panic!("the circle is created"));
        row(&alice.manager, &other, OTHER);
        crate::relay::fanout::reroute(&**d, alice.manager.host(), &[], &other);
        drop(d);
        other
    }

    /// Every other change of a circle recovers the open first too, whatever
    /// becomes of the change: a group owed its row has it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_change_first_in_its_process_makes_the_opens_recovery() {
        #[derive(Clone, Copy, Debug)]
        enum Change {
            Remove,
            Relays,
            HandOff,
            Demote,
        }
        for change in [
            Change::Remove,
            Change::Relays,
            Change::HandOff,
            Change::Demote,
        ] {
            let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
            let (alice, group) = invited_with_no_row(&relay, &inbox).await;
            let other = founded_beside(&alice, &relay).await;
            let stranger = Keys::generate().public_key();

            let _made = match change {
                Change::Remove => {
                    alice
                        .manager
                        .remove_members_driven(&other, &[stranger.to_hex()])
                        .await
                }
                Change::Relays => {
                    alice
                        .manager
                        .update_circle_relays_driven(&other, &[MOVED.to_owned()])
                        .await
                }
                Change::HandOff => alice.manager.admin_handoff_driven(&other, &stranger).await,
                Change::Demote => alice.manager.self_demote_driven(&other).await,
            };

            assert!(
                alice
                    .manager
                    .storage
                    .get_circle(&group)
                    .expect("read")
                    .is_some(),
                "{change:?}"
            );
        }
    }

    /// The same as of a create, of an invite to another circle.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_invite_first_in_its_process_keeps_the_welcome_of_a_group_owed_its_row() {
        for recoverable in [true, false] {
            let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
            inbox.on_publish(|_| Verdict::Refuse("blocked: not now".to_owned()));
            let (alice, group) = invited_with_no_row(&relay, &inbox).await;
            let other = founded_beside(&alice, &relay).await;
            let (carol, hers) = (device(), ScriptedRelay::start());
            let invitee = (carol.id(), package_of(&carol).await, vec![endpoint(&hers)]);

            if !recoverable {
                exec(&alice.manager, REFUSE_ITS_ROW);
                let refused = alice.manager.add_with(&other, vec![invitee.clone()]).await;
                assert!(matches!(refused, Err(CircleError::EngineHeld)));
                assert!(welcomes(&alice.manager, &other).await.is_empty());
                assert_eq!(wraps(&hers).len(), 0);
                kept_for_the_recovery(&alice, &group, &inbox).await;
                exec(&alice.manager, "DROP TRIGGER refuse_its_row;");
            }
            let made = alice
                .manager
                .add_with(&other, vec![invitee])
                .await
                .expect("invited");

            assert!(matches!(made.status, EvolutionStatus::Confirmed));
            assert_eq!(wraps(&hers).len(), 1);
            sent_by_the_next_drive(&alice, &group, &inbox).await;
        }
    }

    /// A screen in a session whose open's recovery nothing has asked for yet
    /// judges no Welcome by a missing row, and leaves the recovery to be
    /// claimed.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_screen_before_the_recovery_is_claimed_withdraws_no_welcome() {
        let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
        inbox.on_publish(|_| Verdict::Refuse("blocked: not now".to_owned()));
        let (alice, group) = invited_with_no_row(&relay, &inbox).await;

        let mut d = alice.manager.host().drive().await.expect("a hold");
        let all_named = alice
            .manager
            .publishing()
            .withdraw_unwanted_welcomes(&mut d);
        drop(d);

        assert!(!all_named);
        kept_for_the_recovery(&alice, &group, &inbox).await;
        sent_by_the_next_drive(&alice, &group, &inbox).await;
    }

    /// A founding Welcome its create left unsealed is listed by no screen:
    /// neither the drive nor the tick runs the pass that would seal and send
    /// it while the recovery that forgets its group cannot be made.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_unsealed_welcome_does_not_leave_while_the_recovery_is_owed() {
        for ticks in [false, true] {
            let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
            let own = ScriptedRelay::start();
            let (alice, group) = killed_in_a_create(&relay, &inbox, false, false).await;
            alice
                .manager
                .add_user_relay(own.url(), RelayType::KeyPackage)
                .expect("an own relay");
            refuse(&alice.manager, "INSERT", "left_groups");

            for _ in 0..2 {
                if ticks {
                    tick(&alice).await;
                } else {
                    driven(&alice, NOW_MS).await;
                }
                assert!(live(&alice.manager).await.contains(&group), "premise");
                assert_eq!(wraps(&inbox).len(), 0, "ticks: {ticks}");
                assert_eq!(
                    stopped(&alice.manager),
                    Some(MaintenanceStopped::RecoveryOwed),
                    "ticks: {ticks}"
                );
                alice.uptime.advance(Duration::from_mins(1));
            }

            allow(&alice.manager, "INSERT", "left_groups");
            if ticks {
                tick(&alice).await;
            } else {
                driven(&alice, NOW_MS).await;
            }
            assert!(!live(&alice.manager).await.contains(&group));
            assert_eq!(stopped(&alice.manager), None, "ticks: {ticks}");
            assert_eq!(wraps(&inbox).len(), 0, "ticks: {ticks}");
        }
    }

    /// Alice's group on `relay`, founded in a session whose open is
    /// recovered, owing its invitee a founding Welcome no relay was asked to
    /// take; its row written when `named`.
    async fn founded_owing_a_welcome(
        relay: &ScriptedRelay,
        inbox: &ScriptedRelay,
        named: bool,
    ) -> (Device, GroupId) {
        let (alice, bob) = (device(), device());
        alice.manager.receive_state().take_open_recovery();
        alice.manager.recover_owed_outputs().await;
        let request = circle_request_at(ROUTING, &[endpoint(relay)], vec![package_of(&bob).await]);
        let mut d = alice.manager.host().drive().await.expect("a hold");
        let prepared = d
            .prepare_create_group(request)
            .await
            .unwrap_or_else(|_| panic!("the group is founded"));
        drop(d);
        if named {
            row(&alice.manager, &prepared.group_id, ROUTING);
        }
        alice
            .manager
            .host()
            .routing()
            .set_inbox(bob.id(), vec![endpoint(inbox)]);
        alice.uptime.advance(Duration::from_mins(1));
        (alice, prepared.group_id)
    }

    /// Every plane withdraws a Welcome of a group no row names before its
    /// maintenance pass, which would send it, and sends that of a group a
    /// row names.
    #[tokio::test(flavor = "multi_thread")]
    async fn no_planes_maintenance_sends_a_welcome_of_a_group_no_row_names() {
        for plane in Maintaining::ALL {
            for named in [true, false] {
                let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
                let (alice, group) = founded_owing_a_welcome(&relay, &inbox, named).await;
                let manager = Arc::new(alice.manager);

                plane.runs(&manager).await;

                assert_eq!(wraps(&inbox).len(), usize::from(named), "{plane:?}");
                assert_eq!(
                    welcomes(&manager, &group).await == [WelcomeState::NotDeliverable],
                    !named,
                    "{plane:?}"
                );
                assert_eq!(stopped(&manager), None, "{plane:?}");
            }
        }
    }

    /// While the rows cannot be read, no plane runs its maintenance pass and
    /// the Welcome stays owed; the stop is told until a pass can judge it,
    /// which sends it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_welcome_that_cannot_be_judged_stops_every_planes_maintenance() {
        for plane in Maintaining::ALL {
            let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
            let (alice, group) = founded_owing_a_welcome(&relay, &inbox, true).await;
            let uptime = alice.uptime.clone();
            let manager = Arc::new(alice.manager);
            exec(&manager, "ALTER TABLE circles RENAME TO circles_aside;");

            plane.runs(&manager).await;

            assert_eq!(
                stopped(&manager),
                Some(MaintenanceStopped::WelcomeUnnamed),
                "{plane:?}"
            );
            assert_eq!(wraps(&inbox).len(), 0, "{plane:?}");
            assert_eq!(
                welcomes(&manager, &group).await,
                [WelcomeState::Pending],
                "{plane:?}"
            );

            exec(&manager, "ALTER TABLE circles_aside RENAME TO circles;");
            uptime.advance(Duration::from_mins(1));
            plane.runs(&manager).await;

            assert_eq!(stopped(&manager), None, "{plane:?}");
            assert_eq!(wraps(&inbox).len(), 1, "{plane:?}");
        }
    }

    // ---------- Quarantine, what a copy leaves owed, the sweep ----------

    fn routed(manager: &CircleManager, group: &GroupId) -> bool {
        use marmot_session::TransportRoutingPolicy as _;
        manager
            .host()
            .routing()
            .group_subscriptions()
            .iter()
            .any(|held| held.group_id == *group)
    }

    /// A quarantined circle a retry brings back is routed in the retry's
    /// own hold: its route stands when the call returns.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_retried_quarantined_circle_is_routed_in_the_same_hold() {
        use crate::nostr::mls::storage::{
            openmls_group_keys_for_test, restore_openmls_group_state_for_test,
            stash_openmls_group_state_for_test,
        };
        use crate::nostr::mls::StorageConfig;
        let alice = device();
        let relay = ScriptedRelay::start();
        let group = founded(&alice.manager, &relay, vec![]).await;
        let alice = restarted_after(alice, |db, key| {
            let held = openmls_group_keys_for_test(db, key)
                .unwrap_or_else(|_| panic!("the group's state is listed"));
            assert_eq!(held.len(), 1, "premise: one group");
            stash_openmls_group_state_for_test(db, key, &held[0])
                .unwrap_or_else(|_| panic!("moved aside"));
        });
        assert!(
            alice
                .manager
                .host()
                .read_groups(|groups| groups.quarantined_group_ids().contains(&group)),
            "premise: the circle is quarantined"
        );
        assert!(!routed(&alice.manager, &group), "premise: and not routed");
        restore_openmls_group_state_for_test(
            &StorageConfig::new(alice.dir.path()).database_path(),
            &StorageConfig::test_sqlcipher_key().unwrap_or_else(|_| panic!("a key")),
        )
        .unwrap_or_else(|_| panic!("put back"));

        let live = alice
            .manager
            .retry_quarantined_circle(&group)
            .await
            .expect("retried");

        assert!(live);
        assert!(routed(&alice.manager, &group));
    }

    /// How many records of something to send the store holds for `group`.
    fn send_records(device: &Device, group: &GroupId) -> usize {
        use cgka_traits::storage::OutboundFanoutStorage as _;
        device
            .manager
            .host()
            .store()
            .list_outbound_fanouts_for_group(group)
            .expect("the records are listed")
            .len()
    }

    /// A copy another member's commit ends leaves nothing of its own to
    /// send: no record of a location it sealed stands, and no later drive
    /// sends anything for the circle.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_terminated_copy_leaves_no_application_fanout_row() {
        let (alice, bob, relay, group) = pair().await;
        let commit = removal(&alice, &relay, &group, &bob).await;
        relay.on_publish(|_| Verdict::HangUp);
        let sealed = bob
            .manager
            .seal_location_driven(
                &group,
                &LocationMessage::new(48.2, 16.3),
                DriveMode::Full,
                0,
            )
            .await
            .expect("answered");
        assert!(
            matches!(sealed.seal, LocationSeal::Sealed { .. }),
            "premise: a location of his was sealed, and no relay took it"
        );
        relay.on_publish(|_| Verdict::Keep);
        let before = messages(&relay).len();

        let _handed = takes_in(&bob, &group, &commit).await;

        assert!(
            bob.manager
                .host()
                .read_groups(|groups| groups.removed(&group)),
            "premise: his copy is ended"
        );
        assert_eq!(send_records(&bob, &group), 0);
        bob.uptime.advance(Duration::from_mins(2));
        let _drive = bob.manager.drive_foreground(NOW_MS).await.expect("driven");
        assert_eq!(messages(&relay).len(), before);
    }

    /// How many stored messages of `group` the store holds in `state`.
    fn stored_in(device: &Device, group: &GroupId, state: MessageState) -> usize {
        device
            .manager
            .host()
            .store()
            .list_messages(group, EpochId(0))
            .expect("the messages are listed")
            .into_iter()
            .filter(|stored| stored.state == state)
            .count()
    }

    /// The sweep disposes of nothing the engine still holds to open later:
    /// a location sealed at an epoch this device has not reached, and one
    /// taken in while a commit of this device's waits for its relay, are
    /// both kept however old the sweep is told they are (Security Rule 12).
    #[tokio::test(flavor = "multi_thread")]
    async fn the_sweep_keeps_what_the_engine_holds_for_a_later_epoch_or_behind_a_pending_commit() {
        use crate::nostr::mls::types::UNRESOLVABLE_INPUT_MAX_AGE_SECS;
        let late = now_secs() + UNRESOLVABLE_INPUT_MAX_AGE_SECS + 60;

        let (alice, bob, carol) = (device(), device(), device());
        let relay = ScriptedRelay::start();
        let (group, welcomes) = invited(&alice, &relay, &[&bob, &carol]).await;
        let _circle = joins(&bob, &welcomes[0]).await;
        let _ahead = removal(&alice, &relay, &group, &carol).await;
        let fix = fix_from(&alice, &group).await;
        let mut rx = bob
            .manager
            .host()
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        let handed = drained(&bob, &mut rx, &fix).await;
        drop(rx);
        assert!(handed.is_empty(), "premise: kept unopened");
        assert_eq!(
            stored_in(&bob, &group, MessageState::PeelDeferred),
            1,
            "premise: held for the epoch it was sealed at"
        );

        let swept = bob
            .manager
            .sweep_unresolvable_inputs(late)
            .await
            .expect("swept");

        assert_eq!(swept.disposed_messages, 0);
        assert_eq!(stored_in(&bob, &group, MessageState::PeelDeferred), 1);

        let (alice, bob, relay, group) = pair().await;
        let fix = fix_from(&bob, &group).await;
        relay.on_publish(|_| Verdict::HangUp);
        let waiting = alice
            .manager
            .update_circle_relays_driven(&group, &[MOVED.to_owned()])
            .await
            .expect("asked");
        assert!(
            matches!(waiting.status, EvolutionStatus::Unresolved),
            "premise: a commit of hers waits for its relay"
        );
        let mut rx = alice
            .manager
            .host()
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        let handed = drained(&alice, &mut rx, &fix).await;
        drop(rx);
        assert!(handed.is_empty(), "premise: held behind the commit");
        assert_eq!(
            stored_in(&alice, &group, MessageState::Retryable),
            1,
            "premise: kept to be read once the commit is resolved"
        );

        let swept = alice
            .manager
            .sweep_unresolvable_inputs(late)
            .await
            .expect("swept");

        assert_eq!(swept.disposed_messages, 0);
        assert_eq!(stored_in(&alice, &group, MessageState::Retryable), 1);
    }

    // ---------- Input an earlier version kept ----------

    /// `event` kept for `group` as an earlier version kept one.
    fn keeps(device: &Device, group: &GroupId, event: &Event) {
        device.manager.storage.plant_kept_input(
            group,
            event.id.as_bytes(),
            event.tags.expiration().is_none(),
            &event.as_json(),
        );
    }

    fn kept_rows(device: &Device) -> usize {
        device.manager.storage.kept_input().expect("read").len()
    }

    /// What a plane does before its own hold.
    async fn plane_starts(device: &Device) {
        device.manager.recover_open_outputs().await;
    }

    /// `device`'s circle advanced past MDK's convergence window.
    async fn settles(device: &Device, group: &GroupId) {
        device.window.advance_ms(10_000);
        let mut rx = device
            .manager
            .host()
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        let advanced = device
            .manager
            .receive_state()
            .advance(
                &mut rx,
                device.manager.host(),
                group,
                Duration::from_secs(5),
            )
            .await;
        drop(rx);
        assert!(matches!(advanced, Ok(Ok(_))), "premise: advanced");
    }

    fn epoch_of(device: &Device, group: &GroupId) -> u64 {
        device
            .manager
            .host()
            .read_groups(|groups| groups.epoch(group))
            .expect("the epoch is read")
    }

    fn members(device: &Device, group: &GroupId) -> usize {
        device
            .manager
            .host()
            .read_groups(|groups| groups.member_pubkeys(group))
            .expect("the roster is read")
            .len()
    }

    /// Whether `device` seals a location for `group` when it is asked to.
    async fn seals(device: &Device, group: &GroupId) -> bool {
        let sealed = device
            .manager
            .seal_location_driven(group, &LocationMessage::new(48.2, 16.3), DriveMode::Full, 0)
            .await
            .expect("answered");
        match sealed.seal {
            LocationSeal::Sealed { .. } => true,
            LocationSeal::Deferred(SendHeld::StoredInput) => false,
            LocationSeal::Deferred(_) | LocationSeal::Stopped => panic!("held by something else"),
        }
    }

    fn mls_store(device: &Device) -> (std::path::PathBuf, storage_sqlite::SqlCipherKey) {
        use crate::nostr::mls::StorageConfig;
        (
            StorageConfig::new(device.dir.path()).database_path(),
            StorageConfig::test_sqlcipher_key().unwrap_or_else(|_| panic!("a key")),
        )
    }

    /// A commit an earlier version kept is taken in before the first plane of
    /// the next open, with no relay asked for it, and its row is gone; the
    /// next drive makes the advance that applies it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_kept_commit_is_applied_at_the_next_open() {
        let (alice, bob, relay, group) = pair().await;
        let commit = relay_change(&alice, &relay, &group).await;
        keeps(&bob, &group, &commit);
        let bob = restarted(bob);
        let before = epoch_of(&bob, &group);

        plane_starts(&bob).await;
        assert_eq!(kept_rows(&bob), 0);
        bob.window.advance_ms(10_000);
        driven(&bob, NOW_MS).await;

        assert_eq!(epoch_of(&bob, &group), before + 1);
    }

    /// While an event stands kept the circle seals no location, the card
    /// says why, and both end with it; the location it carried is stored.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_kept_location_is_stored_and_holds_the_circles_sends_until_then() {
        let (alice, bob, _relay, group) = pair().await;
        let fix = fix_from(&alice, &group).await;
        keeps(&bob, &group, &fix);
        let bob = restarted(bob);
        assert!(!seals(&bob, &group).await);
        assert_eq!(
            seal_held(&bob, &group, DriveMode::Full).await,
            SendHeld::StoredInput
        );
        assert_eq!(kept_rows(&bob), 1, "premise: nothing asked yet");

        plane_starts(&bob).await;

        assert_eq!(kept_rows(&bob), 0);
        assert_eq!(stored_senders(&bob.manager, &ROUTING), [alice.hex()]);
        assert_eq!(
            seal_held(&bob, &group, DriveMode::Full).await,
            SendHeld::Nothing
        );
        assert!(seals(&bob, &group).await);
    }

    /// What was kept for a circle this device no longer holds ends, and the
    /// engine is asked nothing: a location it could read is not read.
    #[tokio::test(flavor = "multi_thread")]
    async fn what_was_kept_for_a_circle_no_longer_held_ends_unasked() {
        let (alice, bob, _relay, group) = pair().await;
        let fix = fix_from(&alice, &group).await;
        keeps(&bob, &GroupId::new(vec![0x77; 16]), &fix);
        let bob = restarted(bob);

        plane_starts(&bob).await;

        assert_eq!(kept_rows(&bob), 0);
        assert!(stored_senders(&bob.manager, &ROUTING).is_empty());
    }

    /// An event the engine erred on with no record of it stays, and holds
    /// the circle's sends; the next open asks again and it is taken in.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_kept_event_the_store_failed_on_is_asked_again_at_the_next_open() {
        use crate::nostr::mls::storage::set_new_stored_message_fault_naming_for_test;
        let (alice, bob, _relay, group) = pair().await;
        let fix = fix_from(&alice, &group).await;
        keeps(&bob, &group, &fix);
        let (db, key) = mls_store(&bob);
        let failing = |armed| {
            set_new_stored_message_fault_naming_for_test(&db, &key, fix.id.as_bytes(), armed)
                .expect("the fault");
        };
        failing(true);
        let bob = restarted(bob);

        plane_starts(&bob).await;
        assert_eq!(kept_rows(&bob), 1);
        assert!(stored_senders(&bob.manager, &ROUTING).is_empty());
        assert!(!seals(&bob, &group).await);

        failing(false);
        let bob = restarted(bob);
        plane_starts(&bob).await;

        assert_eq!(kept_rows(&bob), 0);
        assert_eq!(stored_senders(&bob.manager, &ROUTING), [alice.hex()]);
    }

    /// A circle the engine cannot answer for — its records unreadable, or
    /// quarantined — is held, not gone: what was kept for it stays until it
    /// can be read again.
    #[tokio::test(flavor = "multi_thread")]
    async fn what_was_kept_for_a_circle_that_cannot_be_read_stays_until_it_can() {
        use crate::nostr::mls::storage::set_group_read_fault_for_test;
        let (alice, bob, _relay, group) = pair().await;
        let fix = fix_from(&alice, &group).await;
        keeps(&bob, &group, &fix);

        let bob = restarted_set_aside(bob, &group);
        plane_starts(&bob).await;
        assert_eq!(kept_rows(&bob), 1, "quarantined");

        let bob = restarted_put_back(bob);
        let (db, key) = mls_store(&bob);
        set_group_read_fault_for_test(&db, &key, true).expect("the fault");
        plane_starts(&bob).await;
        assert_eq!(kept_rows(&bob), 1, "unreadable");

        set_group_read_fault_for_test(&db, &key, false).expect("the fault");
        plane_starts(&bob).await;
        assert_eq!(kept_rows(&bob), 0);
        assert_eq!(stored_senders(&bob.manager, &ROUTING), [alice.hex()]);
    }

    /// A device that keeps nothing takes no hold for it, and reads once: a
    /// row that appears after that read is not looked for.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_device_that_keeps_nothing_reads_once_and_takes_no_hold() {
        use futures::FutureExt as _;
        let (alice, bob, _relay, group) = pair().await;
        let fix = fix_from(&alice, &group).await;
        let bob = restarted(bob);
        let hold = bob
            .manager
            .host()
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        let asks = || bob.manager.hand_over_kept_input().now_or_never().is_some();

        assert!(asks(), "an empty table waited for a hold");
        keeps(&bob, &group, &fix);
        assert!(asks(), "read a second time");
        drop(hold);

        let bob = restarted(bob);
        let hold = bob
            .manager
            .host()
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        assert!(
            bob.manager.hand_over_kept_input().now_or_never().is_none(),
            "premise: with an event kept, a hold is asked for"
        );
        drop(hold);
    }

    /// Of what was kept at one epoch, a proposal meets the engine before the
    /// commit that commits it, though the commit was kept first: the member
    /// who left is out (`T-COMMIT-BEFORE-PROPOSAL`).
    #[tokio::test(flavor = "multi_thread")]
    async fn a_kept_proposal_goes_before_the_commit_kept_ahead_of_it() {
        let (alice, bob, carol) = (device(), device(), device());
        let relay = ScriptedRelay::start();
        let (group, welcomes) = invited(&alice, &relay, &[&bob, &carol]).await;
        let _circle = joins(&bob, &welcomes[0]).await;
        let _circle = joins(&carol, &welcomes[1]).await;
        let proposal = carol
            .manager
            .propose_leave(&group)
            .await
            .expect("asked")
            .expect("a proposal");
        let before = messages(&relay).len();
        let _taken = taken_in_as(&alice, &group, &proposal, DriveMode::Full).await;
        alice.window.advance_ms(60_000);
        alice.uptime.advance(Duration::from_mins(1));
        driven(&alice, NOW_MS).await;
        let sent = messages(&relay).split_off(before);
        assert_eq!(sent.len(), 1, "premise: her leave is committed");
        assert_eq!(members(&alice, &group), 2, "premise");
        keeps(&bob, &group, &sent[0]);
        keeps(&bob, &group, &proposal);
        let bob = restarted(bob);

        plane_starts(&bob).await;
        assert_eq!(kept_rows(&bob), 0);
        settles(&bob, &group).await;

        assert_eq!(members(&bob, &group), 2);
        assert_eq!(epoch_of(&bob, &group), epoch_of(&alice, &group));
    }

    /// An event nobody in the circle could have sealed, large, so that few
    /// fill what the engine keeps of them.
    fn undecryptable() -> Event {
        use base64::Engine as _;
        use nostr::prelude::{EventBuilder, FinalizeEvent as _, Tag};
        let mut bytes = vec![0u8; 1 << 20];
        OsRng.fill_bytes(&mut bytes);
        EventBuilder::new(
            Kind::MlsGroupMessage,
            base64::engine::general_purpose::STANDARD.encode(bytes),
        )
        .tags([Tag::custom("h", [hex::encode(ROUTING)])])
        .finalize(&Keys::generate())
        .expect("signed")
    }

    /// Fills what the engine keeps of the circle's events it could not open, as
    /// anyone who knows the routing tag can.
    async fn fills(bob: &Device) {
        use crate::nostr::mls::types::IngestOutcome;
        use cgka_engine::message_processor::MAX_PEEL_DEFERRED_BYTES_PER_GROUP;
        for filled in 0.. {
            let mut rx = bob
                .manager
                .host()
                .receive(DriveMode::FinishOnly)
                .await
                .expect("a hold");
            let answer = ingest(
                &mut rx,
                bob.manager.host(),
                bob.manager.receive_state(),
                &VerifiedEvent::from_local(undecryptable()),
                TransportDeliveryPlane::Group,
                false,
            )
            .await;
            drop(rx);
            let Ok(ScreenedIngest::Ingested(ingested)) = answer else {
                panic!("the engine answers");
            };
            if matches!(ingested.outcome, IngestOutcome::ResourceRefused { .. }) {
                break;
            }
            assert!(
                filled <= MAX_PEEL_DEFERRED_BYTES_PER_GROUP >> 20,
                "the engine never ran out of room"
            );
        }
    }

    /// Bob, whose engine has no room for the event kept for him, and that
    /// event; nothing is asked yet.
    async fn kept_with_no_room() -> (Device, GroupId, Event) {
        let (_alice, bob, _relay, group) = pair().await;
        fills(&bob).await;
        let kept = undecryptable();
        keeps(&bob, &group, &kept);
        (restarted(bob), group, kept)
    }

    fn room_is_made(bob: &Device, group: &GroupId) {
        let store = bob.manager.host().store();
        for held in store.list_messages(group, EpochId(0)).expect("listed") {
            store.delete_message(&held.id).expect("room is made");
        }
    }

    /// An event the engine has no room for keeps its row and is owed a
    /// refetch by id (Security Rule 12), and the circle's locations go out
    /// all the same: nobody outside it can stop them. Once there is room it
    /// is taken in.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_kept_event_the_engine_has_no_room_for_stays_and_is_owed_a_refetch() {
        let (bob, group, kept) = kept_with_no_room().await;
        assert!(!seals(&bob, &group).await, "premise: held until asked");

        plane_starts(&bob).await;

        assert_eq!(kept_rows(&bob), 1);
        assert!(bob
            .manager
            .receive_state()
            .refused_owes(&group)
            .contains(&kept.id));
        assert_eq!(
            seal_held(&bob, &group, DriveMode::Full).await,
            SendHeld::Nothing
        );
        assert!(seals(&bob, &group).await);

        room_is_made(&bob, &group);
        let bob = restarted(bob);
        plane_starts(&bob).await;

        assert_eq!(kept_rows(&bob), 0);
        assert_eq!(stored_in(&bob, &group, MessageState::PeelDeferred), 1);
    }

    /// The sends are released by the engine's answer alone: a refetch ledger
    /// that takes no id does not hold them.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_refetch_ledger_that_takes_nothing_does_not_hold_the_sends() {
        let (bob, group, kept) = kept_with_no_room().await;
        refuse(&bob.manager, "INSERT", "refused_redeliveries");

        plane_starts(&bob).await;

        assert!(
            !bob.manager
                .receive_state()
                .refused_owes(&group)
                .contains(&kept.id),
            "premise"
        );
        assert_eq!(kept_rows(&bob), 1);
        assert!(seals(&bob, &group).await);
    }

    /// The `asked = 1` a release wrote is no answer of this version's: the
    /// row holds the sends until the engine has been asked.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_kept_row_a_release_marked_asked_holds_the_sends_until_the_engine_answers() {
        let (bob, group, _kept) = kept_with_no_room().await;
        exec(&bob.manager, "UPDATE kept_input SET asked = 1;");
        assert!(!seals(&bob, &group).await);

        plane_starts(&bob).await;

        assert_eq!(kept_rows(&bob), 1);
        assert!(seals(&bob, &group).await);
    }

    /// What the engine had no room for holds no send in the next process
    /// either, before anything is asked again, and is still handed over.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_kept_event_with_no_room_holds_nothing_after_a_restart_and_is_handed_over() {
        let (bob, group, _kept) = kept_with_no_room().await;
        plane_starts(&bob).await;
        room_is_made(&bob, &group);
        let bob = restarted(bob);

        assert_eq!(kept_rows(&bob), 1, "premise: not yet asked again");
        assert!(!bob.manager.host().notes().keeps_input(&group));

        plane_starts(&bob).await;
        assert_eq!(kept_rows(&bob), 0);
    }

    /// While the answer cannot be written the row goes on holding the sends,
    /// and the next plane writes it.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_answer_that_cannot_be_written_leaves_the_sends_held() {
        let (bob, group, _kept) = kept_with_no_room().await;
        refuse(&bob.manager, "UPDATE", "kept_input");

        plane_starts(&bob).await;
        assert!(!seals(&bob, &group).await);

        allow(&bob.manager, "UPDATE", "kept_input");
        plane_starts(&bob).await;

        assert_eq!(kept_rows(&bob), 1);
        assert!(seals(&bob, &group).await);
    }

    /// The mark is the engine's last answer: an event it had no room for and
    /// later errs on, with no record of it, holds the sends again.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_kept_event_the_engine_errs_on_after_it_had_no_room_holds_the_sends_again() {
        use crate::nostr::mls::storage::set_new_stored_message_fault_naming_for_test;
        let (bob, group, kept) = kept_with_no_room().await;
        plane_starts(&bob).await;
        assert!(seals(&bob, &group).await, "premise: marked");
        room_is_made(&bob, &group);
        let (db, key) = mls_store(&bob);
        set_new_stored_message_fault_naming_for_test(&db, &key, kept.id.as_bytes(), true)
            .expect("the fault");
        let bob = restarted(bob);

        plane_starts(&bob).await;

        assert_eq!(kept_rows(&bob), 1);
        assert!(!seals(&bob, &group).await);
    }

    /// With no hold to be had nothing is judged: the row stays, and the next
    /// session takes the location in.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_kept_event_stays_while_no_hold_is_to_be_had() {
        let (alice, bob, _relay, group) = pair().await;
        let fix = fix_from(&alice, &group).await;
        keeps(&bob, &group, &fix);
        let bob = restarted(bob);
        bob.manager.host().outrun_for_test();

        plane_starts(&bob).await;
        assert_eq!(kept_rows(&bob), 1);

        let bob = restarted(bob);
        plane_starts(&bob).await;
        assert_eq!(kept_rows(&bob), 0);
        assert_eq!(stored_senders(&bob.manager, &ROUTING), [alice.hex()]);
    }

    /// A table that cannot be read says nothing about what it holds: the
    /// sends are held, and the same session asks again.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_kept_table_that_cannot_be_read_holds_the_sends_and_is_read_again() {
        let (alice, bob, _relay, group) = pair().await;
        let fix = fix_from(&alice, &group).await;
        keeps(&bob, &group, &fix);
        let bob = restarted(bob);
        exec(&bob.manager, "ALTER TABLE kept_input RENAME TO unread;");

        plane_starts(&bob).await;
        assert!(!seals(&bob, &group).await);

        exec(&bob.manager, "ALTER TABLE unread RENAME TO kept_input;");
        plane_starts(&bob).await;
        assert_eq!(kept_rows(&bob), 0);
        assert_eq!(stored_senders(&bob.manager, &ROUTING), [alice.hex()]);
        assert!(seals(&bob, &group).await);
    }

    /// A row that holds no event the engine could be handed ends only as a
    /// refetch owed by its id.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_kept_row_that_does_not_parse_becomes_a_refetch() {
        let (_alice, bob, _relay, group) = pair().await;
        let id = [0x5a; 32];
        bob.manager
            .storage
            .plant_kept_input(&group, &id, true, "not an event");
        let bob = restarted(bob);
        refuse(&bob.manager, "INSERT", "refused_redeliveries");

        plane_starts(&bob).await;
        assert_eq!(kept_rows(&bob), 1, "ended with nothing owed");

        allow(&bob.manager, "INSERT", "refused_redeliveries");
        plane_starts(&bob).await;

        assert_eq!(kept_rows(&bob), 0);
        assert!(bob
            .manager
            .receive_state()
            .refused_owes(&group)
            .contains(&EventId::from_byte_array(id)));
    }

    /// A row whose event is another than the one it names, or is that one
    /// damaged, is a refetch owed by the row's own id: the engine is handed
    /// neither.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_kept_row_that_is_not_the_event_it_names_becomes_a_refetch() {
        let (alice, bob, _relay, group) = pair().await;
        let (another, fix) = (
            fix_from(&alice, &group).await,
            fix_from(&alice, &group).await,
        );
        let named = EventId::from_byte_array([0x5a; 32]);
        let mut damaged: serde_json::Value =
            serde_json::from_str(&fix.as_json()).expect("an object");
        damaged["content"] = "AAAA".into();
        let storage = &bob.manager.storage;
        storage.plant_kept_input(&group, named.as_bytes(), false, &another.as_json());
        storage.plant_kept_input(&group, fix.id.as_bytes(), false, &damaged.to_string());
        let bob = restarted(bob);

        plane_starts(&bob).await;

        assert_eq!(kept_rows(&bob), 0);
        let owed = bob.manager.receive_state().refused_owes(&group);
        assert!(owed.contains(&named) && owed.contains(&fix.id));
        assert!(stored_senders(&bob.manager, &ROUTING).is_empty());
    }

    /// A kept row that holds the event it names, under a signature that does
    /// not verify, is a refetch owed by the row's id: the engine is never
    /// handed it, so it still takes in the event itself.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_kept_row_whose_signature_does_not_verify_becomes_a_refetch() {
        let (alice, bob, _relay, group) = pair().await;
        let fixes = [
            fix_from(&alice, &group).await,
            fix_from(&alice, &group).await,
        ];
        for (which, fix) in fixes.iter().enumerate() {
            let forged = &wrongly_signed(fix)[which];
            bob.manager.storage.plant_kept_input(
                &group,
                fix.id.as_bytes(),
                false,
                &forged.as_json(),
            );
        }
        let bob = restarted(bob);
        assert_eq!(kept_rows(&bob), 2, "premise: both rows are kept");

        plane_starts(&bob).await;

        assert_eq!(kept_rows(&bob), 0);
        let owed = bob.manager.receive_state().refused_owes(&group);
        assert!(
            fixes.iter().all(|fix| owed.contains(&fix.id)),
            "a forged row is not fetched again"
        );
        assert!(
            stored_senders(&bob.manager, &ROUTING).is_empty(),
            "a location was read from a forged row"
        );
        for fix in &fixes {
            let mut rx = bob
                .manager
                .host()
                .receive(DriveMode::FinishOnly)
                .await
                .expect("a hold");
            let events = drained(&bob, &mut rx, fix).await;
            drop(rx);
            assert!(
                events
                    .iter()
                    .any(|event| matches!(event, GroupEvent::MessageReceived { .. })),
                "the engine had already taken the event in from its forged row"
            );
        }
    }

    // ---------- Logs ----------

    /// No line about an earlier version's kept input names the circle or an
    /// event (Security Rule 15): a table that cannot be read, a row that
    /// cannot be marked, and one that cannot be ended.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_kept_input_lines_name_no_circle_and_no_event() {
        let (alice, bob, _relay, group) = pair().await;
        let fix = fix_from(&alice, &group).await;
        fills(&bob).await;
        let unread = undecryptable();
        keeps(&bob, &group, &fix);
        keeps(&bob, &group, &unread);
        let bob = restarted(bob);

        let lines = Box::pin(crate::test_log::capture_log_lines(async {
            exec(&bob.manager, "ALTER TABLE kept_input RENAME TO unread;");
            plane_starts(&bob).await;
            assert!(!seals(&bob, &group).await);
            exec(&bob.manager, "ALTER TABLE unread RENAME TO kept_input;");
            refuse(&bob.manager, "UPDATE", "kept_input");
            refuse(&bob.manager, "DELETE", "kept_input");
            plane_starts(&bob).await;
        }))
        .await;

        for reached in [
            "the kept input was not read",
            "a circle's kept input was not read",
            "a kept event was not marked",
            "a kept event was not ended",
        ] {
            assert!(
                lines.iter().any(|line| line.contains(reached)),
                "premise: the line was reached"
            );
        }
        let planted = [
            hex::encode(group.as_slice()),
            hex::encode(ROUTING),
            fix.id.to_hex(),
            unread.id.to_hex(),
        ];
        for line in &lines {
            for identifier in &planted {
                assert!(
                    !line.contains(&identifier[..8]),
                    "a log line names an identifier"
                );
            }
        }
    }

    /// Nothing a join, a decline, a relay change the ledger cannot take or
    /// a removal whose delete fails logs names a circle, a member, a relay
    /// or an invitation (Security Rule 15).
    #[tokio::test(flavor = "multi_thread")]
    async fn the_receive_side_logs_no_circle_member_relay_or_invitation() {
        let (alice, bob) = (device(), device());
        let relay = ScriptedRelay::start();
        let (group, welcomes) = invited(&alice, &relay, &[&bob]).await;
        let other = another_invitation(&alice, &bob).await;
        let (admin, removed, ended, commit) = about_to_be_removed().await;
        let mut planted = vec![
            hex::encode(group.as_slice()),
            hex::encode(ROUTING),
            hex::encode([0x4d_u8; 32]),
            alice.hex(),
            bob.hex(),
            hex::encode(ended.as_slice()),
            admin.hex(),
            removed.hex(),
            relay.url().to_owned(),
            relay.url().trim_start_matches("ws://").to_owned(),
            "moved.example.com".to_owned(),
            welcomes[0].id.to_hex(),
            other.id.to_hex(),
            "npub1".to_owned(),
            "wss://".to_owned(),
        ];

        let lines = Box::pin(crate::test_log::capture_log_lines(async {
            let _joined = joins(&bob, &welcomes[0]).await;
            handed(&bob, &other).await;
            bob.manager
                .decline_invitation(&other.id)
                .await
                .expect("declined");
            let fix = fix_from(&alice, &group).await;
            let _handed = takes_in(&bob, &group, &fix).await;
            // The relay change is applied and its row cannot follow.
            let moved = relay_change(&alice, &relay, &group).await;
            refuse(&bob.manager, "INSERT", "contaminated_relays");
            let _handed = takes_in(&bob, &group, &moved).await;
            allow(&bob.manager, "INSERT", "contaminated_relays");
            bob.manager.reconcile_routing().await;
            // The removal is applied and what the circle kept cannot go.
            refuse(&removed.manager, "DELETE", "last_known_locations");
            let _handed = takes_in(&removed, &ended, &commit).await;
            allow(&removed.manager, "DELETE", "last_known_locations");
            removed.manager.reconcile_routing().await;
        }))
        .await;

        for reached in [
            "a circle's row did not follow its routing",
            "what an ended circle kept was not deleted",
        ] {
            assert!(
                lines.iter().any(|line| line.contains(reached)),
                "premise: the line was reached"
            );
        }
        planted.extend(
            [&bob, &removed].map(|device| device.dir.path().to_string_lossy().into_owned()),
        );
        for line in &lines {
            for identifier in &planted {
                assert!(
                    !line.contains(identifier.as_str()),
                    "a log line names an identifier"
                );
                assert!(
                    !line.contains(&identifier[..identifier.len().min(16)]),
                    "a log line names a truncated identifier"
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::circle::types::LastKnownLocation;
    use crate::nostr::mls::host_tests::{HandUptime, Moved};
    use crate::nostr::mls::types::LocationMessageResult;
    use crate::relay::fanout::{EvolutionStatus, LeaveStatus, SendHeld, LEAVE_BOUND_MS};
    use crate::relay::maintenance::{build_kp_maintenance_events, key_package_from_event};
    use crate::relay::scripted_relay::{ScriptedRelay, Verdict};
    use cgka_traits::storage::MaintenanceStorage as _;
    use nostr::prelude::FinalizeEvent as _;
    use tempfile::TempDir;

    /// Independent detector for a contiguous hex run >= 16 chars (the shape of
    /// a circle's `nostr_group_id`). Written from scratch — NOT via the
    /// redactor — so it cannot mask a redactor regression.
    fn has_hex_run_ge16(s: &str) -> bool {
        let mut run = 0usize;
        for b in s.bytes() {
            if b.is_ascii_hexdigit() {
                run += 1;
                if run >= 16 {
                    return true;
                }
            } else {
                run = 0;
            }
        }
        false
    }

    /// Rule 8: a storage failure on the repair surface crosses the FFI boundary
    /// as prose, and a rusqlite message can quote the failing statement — which
    /// on `circles` and `circle_health` carries the circle's `nostr_group_id`.
    #[test]
    fn a_storage_error_carrying_a_group_id_is_redacted_on_the_repair_surface() {
        let group_id_hex = hex::encode([0xab_u8; 32]);
        assert!(
            has_hex_run_ge16(&group_id_hex),
            "detector sanity: a 32-byte id is a >=16 hex run"
        );
        let sqlite_prose = format!(
            "no such column in UPDATE circle_health SET ... WHERE nostr_group_id = \
             x'{group_id_hex}'"
        );
        // Fixture sanity on the SYNTHETIC prose, not on an error's rendering:
        // `CircleError`'s `Display` no longer carries a payload at all, so a
        // control that required one would forbid the stronger guarantee.
        assert!(
            has_hex_run_ge16(&sqlite_prose),
            "fixture sanity: the raw SQLite prose DOES carry the id"
        );
        assert!(
            !has_hex_run_ge16(&redact_hex_sequences(&sqlite_prose)),
            "redactor sanity: the run is collapsed"
        );

        let raw = CircleError::Storage(sqlite_prose);
        let surfaced = redact_storage_error(&raw);
        let rendered = surfaced.to_string();

        // Two independent layers, both asserted: the variant still says a
        // storage failure happened (what the two async siblings read as "the
        // map_err is on the path"), and NEITHER rendering carries the id — the
        // detail now lives only in the payload, which nothing renders.
        assert!(matches!(surfaced, CircleError::Storage(_)), "{rendered}");
        crate::assert_display_redacted!(
            &surfaced,
            "CircleError",
            marker = "Storage error",
            &[&group_id_hex, "circle_health"]
        );
        crate::assert_debug_redacted!(&surfaced, "CircleError", &[&group_id_hex, "circle_health"]);
        assert!(
            !has_hex_run_ge16(&rendered),
            "a long hex run survived redaction: {rendered}"
        );
    }

    /// The `circles` read is on the same surface and needs its own proof.
    ///
    /// Its query failure is a `rusqlite::Error`, which reaches `CircleError`
    /// as `Database` through the `#[from]` — a different variant from the lock
    /// path's `Storage` two lines above it. So `Storage` here can only mean the
    /// value passed through the redactor, and dropping the `map_err` shows up
    /// as `Database`, which no string assertion could catch.
    #[tokio::test]
    async fn a_broken_circles_read_arrives_redacted_not_raw() {
        let (manager, keys, temp_dir) = create_test_manager();
        let (group_id, _member) = create_confirmed_circle(&manager, &keys, "Circles").await;

        crate::sqlcipher_init::ensure().expect("SQLite initialises");
        let conn = rusqlite::Connection::open(temp_dir.path().join(CIRCLES_DB_FILENAME)).unwrap();
        conn.execute_batch("ALTER TABLE circles RENAME TO circles_x")
            .unwrap();
        drop(conn);

        let err = manager
            .repair_epoch_rotation(&group_id, now_secs())
            .await
            .expect_err("a missing table must not read as an absent circle");

        assert!(
            matches!(err, CircleError::Storage(_)),
            "the circles read bypassed the redactor: {err:?}"
        );
        assert!(
            !has_hex_run_ge16(&err.to_string()),
            "a long hex run reached the boundary: {err}"
        );
    }

    /// The mapping is ON the path, not merely defined beside it.
    ///
    /// `circle_rotation_state` returns `CircleError::Database` natively, so a
    /// real storage failure reaching the caller as `Database` would prove the
    /// `map_err` had been dropped — which no string assertion could catch,
    /// because rusqlite's own message for a missing table carries no hex.
    #[tokio::test]
    async fn a_storage_failure_on_the_repair_surface_arrives_redacted_not_raw() {
        let (manager, keys, temp_dir) = create_test_manager();
        let (group_id, _member) = create_confirmed_circle(&manager, &keys, "Redaction").await;

        // Break the table the rotation-state read depends on, from a second
        // connection to the same unencrypted file.
        crate::sqlcipher_init::ensure().expect("SQLite initialises");
        let conn = rusqlite::Connection::open(temp_dir.path().join(CIRCLES_DB_FILENAME)).unwrap();
        conn.execute_batch("DROP TABLE circle_health").unwrap();
        drop(conn);

        let err = manager
            .repair_epoch_rotation(&group_id, now_secs())
            .await
            .expect_err("a missing table must not read as a clean rotation state");

        assert!(
            matches!(err, CircleError::Storage(_)),
            "the storage error bypassed the redactor: {err:?}"
        );
        assert!(
            !has_hex_run_ge16(&err.to_string()),
            "a long hex run reached the boundary: {err}"
        );
    }

    // ── Construction helpers (new-stack idiom) ───────────────────────────────

    fn create_test_manager() -> (CircleManager, Keys, TempDir) {
        let temp_dir = TempDir::new().unwrap();
        let keys = Keys::generate();
        let manager = CircleManager::new_unencrypted(temp_dir.path(), &keys).unwrap();
        (manager, keys, temp_dir)
    }

    /// A session's clocks, its uptime among them, which only a test moves.
    struct Hands {
        moved: Moved,
        uptime: Arc<HandUptime>,
    }

    impl Hands {
        fn new() -> Self {
            Self {
                moved: Moved::new(),
                uptime: Arc::default(),
            }
        }

        /// Past MDK's convergence window, every relay's retry wait and the
        /// spacing of the session's maintenance passes.
        fn pass(&self) {
            self.moved.pass();
            self.uptime.advance(std::time::Duration::from_mins(1));
        }
    }

    /// The manager of `keys` over `dir`, its session reading `moved`'s
    /// clocks: a test passes MDK's convergence window and every relay's
    /// retry wait instead of sleeping through them.
    fn manager_on(dir: &Path, keys: &Keys, moved: &Hands) -> CircleManager {
        use crate::nostr::mls::{StorageConfig, TestOpening};
        let clocks = moved.moved.clocks();
        let storage = Arc::new(CircleStorage::new(&dir.join(CIRCLES_DB_FILENAME), None).unwrap());
        let relays = Arc::new(RelayManager::new());
        let host = SessionHost::open_for_test(TestOpening {
            db_path: StorageConfig::new(dir).database_path(),
            key: StorageConfig::test_sqlcipher_key().unwrap(),
            keys,
            client: relays.publish_client().clone(),
            latch: Arc::default(),
            notes: storage.clone(),
            marker: storage.clone(),
            wall: clocks.wall,
            uptime: moved.uptime.clone(),
            entropy: Arc::new(marmot_session::OsEntropy),
            convergence: clocks.convergence,
        })
        .unwrap_or_else(|_| panic!("the session opens"));
        CircleManager::over(dir, keys, storage, relays, Arc::new(host))
    }

    /// `event` taken in by `manager` as a receive plane takes it, and its
    /// circle advanced past MDK's convergence window: what was handed on.
    async fn applies(
        manager: &CircleManager,
        moved: &Hands,
        group: &GroupId,
        event: &Event,
    ) -> Vec<LocationMessageResult> {
        let mut handed = manager.ingest_for_test(event).await.expect("taken in");
        handed.extend(advances(manager, moved, group).await);
        handed
    }

    /// `group` advanced by a receive plane past MDK's convergence window.
    async fn advances(
        manager: &CircleManager,
        moved: &Hands,
        group: &GroupId,
    ) -> Vec<LocationMessageResult> {
        let batch = advanced(manager, moved, group).await;
        let handed = manager.persist_for_routing(&batch).await;
        manager.note_inbound_group_events(&batch);
        if let Some(verdict) = manager.directory_verdict_for_events(&batch) {
            manager
                .reconcile_member_directory_best_effort(verdict)
                .await;
        }
        handed
    }

    /// What MDK reports when `group` is advanced past its convergence window
    /// in a hold that only finishes.
    async fn advanced(manager: &CircleManager, moved: &Hands, group: &GroupId) -> Vec<GroupEvent> {
        moved.pass();
        let mut rx = manager
            .host()
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        let advanced = manager
            .receive_state()
            .advance(
                &mut rx,
                manager.host(),
                group,
                std::time::Duration::from_secs(5),
            )
            .await;
        let Ok(Ok(effects)) = advanced else {
            return Vec::new();
        };
        let _folded = crate::nostr::mls::fold_effects(&rx, manager.host(), &effects);
        drop(rx);
        effects.events
    }

    // The method's path is not general over the reads' borrow.
    #[allow(clippy::redundant_closure_for_method_calls)]
    fn quarantined(manager: &CircleManager) -> Vec<GroupId> {
        manager
            .host()
            .read_groups(|groups| groups.quarantined_group_ids())
    }

    /// The group messages `relay` has been sent.
    fn messages(relay: &ScriptedRelay) -> Vec<Event> {
        relay
            .published()
            .into_iter()
            .filter(|event| event.kind == Kind::MlsGroupMessage)
            .collect()
    }

    /// The one group message `relay` was sent after its first `before`.
    fn the_message_after(relay: &ScriptedRelay, before: usize) -> Event {
        let mut sent = messages(relay).split_off(before);
        assert_eq!(sent.len(), 1, "premise: one group message was sent");
        sent.remove(0)
    }

    fn members_of(manager: &CircleManager, group: &GroupId) -> Vec<String> {
        manager
            .host()
            .read_groups(|groups| groups.member_pubkeys(group))
            .expect("the roster")
    }

    fn epoch_of(manager: &CircleManager, group: &GroupId) -> u64 {
        manager
            .host()
            .read_groups(|groups| groups.epoch(group))
            .expect("the epoch")
    }

    fn admins_of(manager: &CircleManager, group: &GroupId) -> Vec<[u8; 32]> {
        let mut admins = manager
            .host()
            .read_groups(|groups| groups.admin_pubkeys(group))
            .expect("the admins");
        admins.sort_unstable();
        admins
    }

    /// Whether `group` stands at an epoch with no commit pending.
    fn settled(manager: &CircleManager, group: &GroupId) -> bool {
        manager
            .host()
            .view(group)
            .is_some_and(|view| view.stable && view.pending_commit.is_none())
    }

    /// Mints a signed kind-30443 `KeyPackage` event via the maintenance
    /// builder (the real publish path), so `create_group`/`add_members` consume a
    /// `KeyPackage` the receiver actually produced, exactly as in production.
    async fn make_kp_event(manager: &CircleManager, keys: &Keys, relays: &[String]) -> Event {
        build_kp_maintenance_events(manager.host(), keys, relays, None, None)
            .await
            .expect("build key package event")
            .event
    }

    /// Builds a `MemberKeyPackage` for a fresh identity with caller-controlled
    /// delivery relays, for exercising the Welcome-delivery cascade. The member's
    /// throwaway session is dropped after minting the KP event.
    async fn make_member_with_relays(
        inbox_relays: Vec<String>,
        nip65_relays: Vec<String>,
    ) -> MemberKeyPackage {
        let kp_relays = vec!["wss://kp.example.com".to_string()];
        let member_keys = Keys::generate();
        let kp_dir = TempDir::new().unwrap();
        let member = CircleManager::new_unencrypted(kp_dir.path(), &member_keys).unwrap();
        let event = make_kp_event(&member, &member_keys, &kp_relays).await;
        MemberKeyPackage {
            key_package_event: event,
            inbox_relays,
            nip65_relays,
            nip65_write_relays: Vec::new(),
        }
    }

    /// A two-party circle. What either device sends for it goes to `relay`
    /// ([`Self::rerouted`]).
    struct TwoPartyCircle {
        alice: CircleManager,
        _alice_dir: TempDir,
        alice_keys: Keys,
        alice_clocks: Hands,
        bob: CircleManager,
        _bob_dir: TempDir,
        bob_keys: Keys,
        bob_clocks: Hands,
        relay: ScriptedRelay,
        mls_group_id: GroupId,
        nostr_group_id: [u8; 32],
        relays: Vec<String>,
    }

    impl TwoPartyCircle {
        /// Routes the circle on both devices to the test's relay: a change
        /// that lands routes it by its component again, whose relay no test
        /// dials.
        fn rerouted(&self) {
            for manager in [&self.alice, &self.bob] {
                manager.route_to(&self.mls_group_id, &self.relay).unwrap();
            }
        }

        /// Alice's removal of Bob: the commit as the relay was sent it.
        async fn bob_removed(&self) -> Event {
            self.rerouted();
            let before = messages(&self.relay).len();
            let removed = self
                .alice
                .remove_members_driven(&self.mls_group_id, &[self.bob_keys.public_key().to_hex()])
                .await
                .expect("the removal is made");
            assert_eq!(removed.status, EvolutionStatus::Confirmed, "premise");
            the_message_after(&self.relay, before)
        }

        /// A change of Alice's that leaves the roster and the routing as
        /// they were: the commit as the relay was sent it.
        async fn alice_moves_the_epoch(&self) -> Event {
            use crate::nostr::mls::types::SendIntent;
            self.alice_changes(SendIntent::UpdateGroupData {
                group_id: self.mls_group_id.clone(),
                name: Some("renamed".to_owned()),
                description: None,
            })
            .await
        }

        /// A change another client's admin could make, made on Alice's side:
        /// the commit as the relay was sent it.
        async fn alice_changes(&self, change: crate::nostr::mls::types::SendIntent) -> Event {
            self.rerouted();
            let before = messages(&self.relay).len();
            let mut d = self.alice.host().drive().await.expect("a hold");
            let made = d.send_host_change(change).await;
            drop(d);
            assert!(matches!(made, Ok(Ok(_))), "premise: the change is made");
            the_message_after(&self.relay, before)
        }

        async fn alice_applies(&self, event: &Event) -> Vec<LocationMessageResult> {
            applies(&self.alice, &self.alice_clocks, &self.mls_group_id, event).await
        }

        async fn bob_applies(&self, event: &Event) -> Vec<LocationMessageResult> {
            applies(&self.bob, &self.bob_clocks, &self.mls_group_id, event).await
        }
    }

    /// Establishes a two-party circle: Alice founds it with Bob's `KeyPackage`
    /// (canonical at once), then Bob holds and accepts the gift-wrapped (1059)
    /// welcome as his inbox relay was sent it.
    async fn setup_two_party_circle() -> TwoPartyCircle {
        two_party_circle(false).await
    }

    /// [`setup_two_party_circle`], its routing component naming the test's
    /// relay: a foreground drive, which routes each circle by its component,
    /// then sends there. Founded on the session, since Haven's own create
    /// refuses a loopback relay.
    async fn setup_drivable_two_party_circle() -> TwoPartyCircle {
        two_party_circle(true).await
    }

    async fn two_party_circle(on_the_tests_relay: bool) -> TwoPartyCircle {
        let relay = ScriptedRelay::start();
        let relays = vec![if on_the_tests_relay {
            relay.url().to_owned()
        } else {
            "wss://relay.test.com".to_string()
        }];

        let alice_dir = TempDir::new().unwrap();
        let alice_keys = Keys::generate();
        let alice_clocks = Hands::new();
        let alice = manager_on(alice_dir.path(), &alice_keys, &alice_clocks);

        let bob_dir = TempDir::new().unwrap();
        let bob_keys = Keys::generate();
        let bob_clocks = Hands::new();
        let bob = manager_on(bob_dir.path(), &bob_keys, &bob_clocks);

        let bob_member = MemberKeyPackage {
            key_package_event: make_kp_event(&bob, &bob_keys, &relays).await,
            inbox_relays: relays.clone(),
            nip65_relays: vec![],
            nip65_write_relays: vec![],
        };
        let (mls_group_id, nostr_group_id, welcome) = if on_the_tests_relay {
            founded_on_the_session(&alice, &relays, bob_member).await
        } else {
            let config = CircleConfig::new("Test Circle").with_relays(relays.clone());
            let mut creation = alice
                .create_circle(&alice_keys, vec![bob_member], &config)
                .await
                .expect("create two-party circle");
            (
                creation.circle.mls_group_id,
                creation.circle.nostr_group_id,
                creation.welcome_events.remove(0).event,
            )
        };
        bob.process_gift_wrapped_invitation(&bob_keys, &welcome)
            .await
            .expect("bob holds welcome");
        bob.accept_invitation(&welcome.id)
            .await
            .expect("bob accepts welcome");

        let circle = TwoPartyCircle {
            alice,
            _alice_dir: alice_dir,
            alice_keys,
            alice_clocks,
            bob,
            _bob_dir: bob_dir,
            bob_keys,
            bob_clocks,
            relay,
            mls_group_id,
            nostr_group_id,
            relays,
        };
        circle.rerouted();
        circle
    }

    /// A circle founded with `invitee` straight on `manager`'s session, with
    /// its row, and the Welcome as the invitee's inbox relay was sent it.
    async fn founded_on_the_session(
        manager: &CircleManager,
        relays: &[String],
        invitee: MemberKeyPackage,
    ) -> (GroupId, [u8; 32], Event) {
        let routing_id = [0x2b; 32];
        let inbox = ScriptedRelay::start();
        manager.host().routing().set_inbox(
            member_id(&invitee.key_package_event.pubkey),
            vec![TransportEndpoint(inbox.url().to_owned())],
        );
        let endpoints: Vec<_> = relays.iter().cloned().map(TransportEndpoint).collect();
        let request = crate::nostr::mls::host_tests::circle_request_at(
            routing_id,
            &endpoints,
            key_packages_of(&[invitee]).expect("a key package"),
        );
        let mut d = manager.host().drive().await.expect("a hold");
        let (group, _unread) = d
            .create_group(request)
            .await
            .unwrap_or_else(|_| panic!("the circle is created"));
        drop(d);
        manager
            .storage
            .record_joined_circle(
                &Circle {
                    mls_group_id: group.clone(),
                    nostr_group_id: routing_id,
                    display_name: "Test Circle".to_string(),
                    circle_type: CircleType::LocationSharing,
                    relays: relays.to_vec(),
                    created_at: 1,
                    updated_at: 1,
                },
                &CircleMembership {
                    mls_group_id: group.clone(),
                    status: MembershipStatus::Accepted,
                    inviter_pubkey: None,
                    invited_at: 1,
                    responded_at: None,
                },
                &[],
            )
            .expect("the row is kept");
        let mut wraps = inbox.published();
        assert_eq!(wraps.len(), 1, "premise: one Welcome reached the inbox");
        (group, routing_id, wraps.remove(0))
    }

    #[tokio::test]
    async fn one_batch_persists_each_location_under_its_own_circle() {
        // Keying the persist off anything but each event's own `group_id` files
        // a peer under the wrong circle — visible to members of a circle that
        // peer is not in, which is the privacy failure, not merely a wrong pin.
        // The batch is two real events of two circles, stored together.
        let tp = setup_two_party_circle().await;
        let carol_dir = TempDir::new().unwrap();
        let carol_keys = Keys::generate();
        let carol = CircleManager::new_unencrypted(carol_dir.path(), &carol_keys).unwrap();
        let carol_member = MemberKeyPackage {
            key_package_event: make_kp_event(&carol, &carol_keys, &tp.relays).await,
            inbox_relays: tp.relays.clone(),
            nip65_relays: vec![],
            nip65_write_relays: vec![],
        };
        let sibling = tp
            .alice
            .create_circle(
                &tp.alice_keys,
                vec![carol_member],
                &CircleConfig::new("Sibling").with_relays(tp.relays.clone()),
            )
            .await
            .expect("create the sibling circle");
        let welcome = sibling.welcome_events.first().expect("one welcome");
        carol
            .process_gift_wrapped_invitation(&carol_keys, &welcome.event)
            .await
            .expect("carol holds the welcome");
        carol
            .accept_invitation(&welcome.event.id)
            .await
            .expect("carol accepts");

        let bob_fix = LocationMessage::new(51.5, -0.12);
        let carol_fix = LocationMessage::new(-33.86, 151.21);
        let (bob_event, _, _) = tp
            .bob
            .seal_location_for_test(&tp.mls_group_id, &bob_fix)
            .await
            .expect("bob sends");
        let (carol_event, _, _) = carol
            .seal_location_for_test(&sibling.circle.mls_group_id, &carol_fix)
            .await
            .expect("carol sends");
        let mut batch = Vec::new();
        let host = tp.alice.host();
        let mut rx = host.receive(DriveMode::FinishOnly).await.expect("a hold");
        for event in [&bob_event, &carol_event] {
            let taken = crate::nostr::mls::ingest(
                &mut rx,
                host,
                tp.alice.receive_state(),
                &VerifiedEvent::from_pool(event.clone()),
                cgka_traits::TransportDeliveryPlane::Group,
                false,
            )
            .await;
            let Ok(crate::nostr::mls::ScreenedIngest::Ingested(taken)) = taken else {
                panic!("an authenticated location");
            };
            batch.extend(taken.effects.events);
        }
        let results = tp.alice.persist(&mut rx, &batch);
        drop(rx);
        assert_eq!(
            results
                .iter()
                .filter(|r| matches!(r, LocationMessageResult::Location { .. }))
                .count(),
            2,
            "precondition: one batch really carried both circles' locations"
        );

        let now = crate::util::unix_now_secs();
        let bob_hex = tp.bob_keys.public_key().to_hex();
        let carol_hex = carol_keys.public_key().to_hex();
        let first = tp
            .alice
            .snapshot_last_known_for_circle(&tp.nostr_group_id, now)
            .expect("first circle's rows");
        let second = tp
            .alice
            .snapshot_last_known_for_circle(&sibling.circle.nostr_group_id, now)
            .expect("sibling circle's rows");
        let row = |rows: &[LastKnownLocation], hex: &str| {
            rows.iter().find(|r| r.sender_pubkey == hex).cloned()
        };
        assert!((row(&first, &bob_hex).expect("bob's row").latitude - 51.5).abs() < 1e-9);
        assert!((row(&second, &carol_hex).expect("carol's row").latitude - (-33.86)).abs() < 1e-9);
        assert!(
            row(&first, &carol_hex).is_none() && row(&second, &bob_hex).is_none(),
            "and neither peer appears under the other circle's id"
        );
    }

    fn sorted_relays(v: &[String]) -> Vec<String> {
        let mut out = v.to_vec();
        out.sort();
        out.dedup();
        out
    }

    /// A random 32-byte `GroupId` for storage-only fixtures (no live MLS group).
    fn random_group_id() -> GroupId {
        GroupId::from_slice(&Keys::generate().public_key().to_bytes())
    }

    /// Returns the first `Location` result (or panics) in a decrypt batch.
    fn expect_location(results: &[LocationMessageResult]) -> (&str, &str) {
        for r in results {
            if let LocationMessageResult::Location {
                sender_pubkey,
                content,
                ..
            } = r
            {
                return (sender_pubkey, content);
            }
        }
        panic!("expected a Location result, got {results:?}");
    }

    fn save_stored_circle(manager: &CircleManager, status: MembershipStatus) {
        let now = crate::util::unix_now_secs();
        let gid = random_group_id();
        let circle = Circle {
            mls_group_id: gid.clone(),
            nostr_group_id: [1u8; 32],
            display_name: "Stored".to_string(),
            circle_type: CircleType::LocationSharing,
            relays: vec!["wss://relay.test.com".to_string()],
            created_at: now,
            updated_at: now,
        };
        manager.storage.save_circle(&circle).unwrap();
        manager
            .storage
            .save_membership(&CircleMembership {
                mls_group_id: gid,
                status,
                inviter_pubkey: None,
                invited_at: now,
                responded_at: Some(now),
            })
            .unwrap();
    }

    // ── Member directory (picker plan §5/§6) ─────────────────────────────────

    /// Day 20 000 (2024-10-04) as unix seconds. Every directory test drives the
    /// clock as an explicit `i64` so retention lands on exact values, never a
    /// band, and never on wall-clock chance.
    const DIR_DAY: i64 = 20_000;
    const DIR_NOW: i64 = DIR_DAY * 86_400;
    /// [`DIRECTORY_RETENTION_SECS`] restated where the assertions read it, so a
    /// change to the window fails these tests rather than sliding past them.
    const DIR_RETENTION: i64 = 3 * 86_400;
    /// Day 40 000 (2079-07-27) as unix seconds — beyond any wall clock a test
    /// run can hold.
    ///
    /// Used by the two tests that must distinguish DELETED from DEMOTED across
    /// a production write site, whose own reconcile necessarily runs on the wall
    /// clock. A row stamped here is demoted with a deadline three days past day
    /// 40 000, which no wall-clock purge can reach — so "the row is gone" can
    /// only mean something deleted it, never that it quietly expired.
    const DIR_FAR_FUTURE: i64 = 40_000 * 86_400;

    /// One row as it stands at [`DIR_FAR_FUTURE`] — see that constant for why
    /// the two severed-path tests read there rather than at [`DIR_NOW`].
    fn far_future_row(
        manager: &CircleManager,
        pubkey_hex: &str,
    ) -> Option<crate::circle::DirectoryEntry> {
        manager
            .ranked_directory_members(DIR_FAR_FUTURE)
            .expect("directory read")
            .into_iter()
            .find(|e| e.pubkey_hex == pubkey_hex)
    }

    /// Reads the directory at [`DIR_NOW`], which is inside the window of every
    /// row these tests write — so the read's own retention sweep can never
    /// remove a row, and a missing row is always attributable to the code under
    /// test rather than to the act of looking.
    fn directory_of(manager: &CircleManager) -> Vec<(String, DirectoryTier)> {
        manager
            .ranked_directory_members(DIR_NOW)
            .expect("directory read")
            .into_iter()
            .map(|e| (e.pubkey_hex, e.tier))
            .collect()
    }

    /// One row, read at [`DIR_NOW`] for the reason on [`directory_of`].
    fn directory_row(
        manager: &CircleManager,
        pubkey_hex: &str,
    ) -> Option<crate::circle::DirectoryEntry> {
        manager
            .ranked_directory_members(DIR_NOW)
            .expect("directory read")
            .into_iter()
            .find(|e| e.pubkey_hex == pubkey_hex)
    }

    /// Runs `sql` against the engine's `session.sqlite` under the test
    /// passphrase, to inject a storage fault the engine cannot produce on
    /// demand.
    ///
    /// If this stops finding a table, MDK renamed it at the pinned rev — the
    /// invariant under test is unchanged, only the injection needs re-aiming.
    fn tamper_session_db(data_dir: &std::path::Path, sql: &str) {
        let key = crate::nostr::mls::StorageConfig::test_sqlcipher_key().expect("test key");
        crate::sqlcipher_init::ensure().expect("SQLite initialises");
        let conn =
            rusqlite::Connection::open(crate::nostr::mls::storage::session_db_path(data_dir))
                .expect("open");
        conn.pragma_update(None, "cipher_compatibility", 4i64)
            .expect("cipher compatibility");
        conn.pragma_update(None, "key", key.as_secret_str())
            .expect("sqlcipher key");
        conn.execute_batch(sql).expect("tamper");
    }

    /// Creates and confirms a circle with one freshly-minted invitee, returning
    /// its group id and the invitee's pubkey hex.
    async fn create_confirmed_circle(
        manager: &CircleManager,
        keys: &Keys,
        name: &str,
    ) -> (GroupId, String) {
        let relays = vec!["wss://relay.test.com".to_string()];
        let member = make_member_with_relays(relays.clone(), vec![]).await;
        let member_hex = member.key_package_event.pubkey.to_hex();
        let config = CircleConfig::new(name).with_relays(relays.clone());
        let creation = manager
            .create_circle(keys, vec![member], &config)
            .await
            .expect("create circle");
        (creation.circle.mls_group_id, member_hex)
    }

    /// `manager` leaves the circle, and its leave ends at its bound.
    async fn left_for_good(manager: &CircleManager, group: &GroupId) {
        let asked = now_secs() * 1_000;
        manager
            .leave_circle_driven(group, asked)
            .await
            .expect("the leave is asked");
        let ended = manager
            .leave_circle_driven(group, asked + LEAVE_BOUND_MS)
            .await
            .expect("the leave is asked again");
        assert!(
            matches!(
                ended.status,
                LeaveStatus::Completed | LeaveStatus::NotLeaving
            ),
            "premise: the leave has ended"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_staged_add_is_never_written_to_the_directory() {
        // An add no relay has acknowledged is not yet a membership: its
        // invitee must not reach the directory until the commit is applied.
        let dir = TempDir::new().unwrap();
        let keys = Keys::generate();
        let moved = Hands::new();
        let manager = manager_on(dir.path(), &keys, &moved);
        let relay = ScriptedRelay::start();
        let founder = make_member_with_relays(vec!["wss://relay.test.com".into()], vec![]).await;
        let founder_hex = founder.key_package_event.pubkey.to_hex();
        let (group_id, _, _) =
            founded_on_the_session(&manager, &[relay.url().to_owned()], founder).await;
        let before = directory_of(&manager);
        let member = make_member_with_relays(vec!["wss://relay.test.com".into()], vec![]).await;
        let member_hex = member.key_package_event.pubkey.to_hex();
        relay.on_publish(|_| Verdict::HangUp);
        manager.route_to(&group_id, &relay).unwrap();
        let invitee = (
            member_id(&member.key_package_event.pubkey),
            key_packages_of(&[member]).unwrap().remove(0),
            vec![TransportEndpoint(relay.url().to_owned())],
        );
        let added = manager
            .add_with(&group_id, vec![invitee])
            .await
            .expect("the add is staged");
        assert_eq!(added.status, EvolutionStatus::Unresolved, "premise");

        assert!(matches!(
            manager.converged_roster(&group_id),
            Ok(ConvergedRoster::NotConverged)
        ));
        assert!(
            !manager
                .reconcile_member_directory(DirectoryReconcile::Rewrite, DIR_NOW)
                .await
                .unwrap(),
            "a circle mid-publish must defer the whole reconcile"
        );
        assert_eq!(
            directory_of(&manager),
            before,
            "nothing may be written from a commit no relay has taken"
        );
        assert!(!before.iter().any(|(pubkey, _)| pubkey == &member_hex));

        relay.on_publish(|_| Verdict::Keep);
        moved.pass();
        let _drive = manager.drive_foreground(1).await.expect("driven");
        assert!(
            members_of(&manager, &group_id).contains(&member_hex),
            "premise: the add lands"
        );
        assert!(manager
            .reconcile_member_directory(DirectoryReconcile::Rewrite, DIR_NOW)
            .await
            .unwrap());
        let written = directory_of(&manager);
        assert_eq!(
            written.len(),
            2,
            "and everything may be written once the commit is applied"
        );
        for pubkey in [founder_hex, member_hex] {
            assert!(written.contains(&(pubkey, DirectoryTier::Current)));
        }
    }

    #[tokio::test]
    async fn opening_the_manager_erases_a_row_no_reconcile_would_have_reached() {
        // The three days are a promise about the DISK. Every other purge caller
        // needs something to happen first — a membership change, a publish
        // resolution, a welcome accept, or the user opening the picker — and an
        // install with a stable circle produces none of them, so without a sweep
        // at process start a departed co-member's pubkey outlives the window by
        // however long the user goes without inviting anyone.
        //
        // The rows are stamped at unix second 0, so their deadline is
        // 1970-01-04: past for any clock a test run can hold, which is what lets
        // this assert against the constructor's real wall clock without a
        // timing race. The read is RAW — going through `ranked_directory_members`
        // would sweep the same row itself and prove nothing about the open.
        let dir = TempDir::new().unwrap();
        let keys = Keys::generate();
        {
            let manager = CircleManager::new_unencrypted(dir.path(), &keys).unwrap();
            manager
                .storage
                .sync_co_members(&["aa".to_string(), "bb".to_string()], 0)
                .unwrap();
            manager
                .storage
                .sync_co_members(&["bb".to_string()], 0)
                .unwrap();
        } // dropped: nothing is running, and nothing has reconciled.

        let manager = CircleManager::new_unencrypted(dir.path(), &keys).unwrap();
        let conn = manager.storage.conn().lock().unwrap();
        let mut stmt = conn
            .prepare("SELECT pubkey FROM member_directory ORDER BY pubkey")
            .unwrap();
        let stored = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        drop(stmt);
        drop(conn);
        assert_eq!(
            stored,
            vec!["bb".to_string()],
            "the expired row must be off the disk by the time the manager is \
             usable, and the current co-member must survive — a sweep that \
             emptied the table would pass a one-sided assertion"
        );
    }

    #[tokio::test]
    async fn an_ordinary_departure_ages_out_over_the_retention_window() {
        let circle = setup_two_party_circle().await;
        let bob_hex = circle.bob_keys.public_key().to_hex();
        assert!(circle
            .alice
            .reconcile_member_directory(DirectoryReconcile::Rewrite, DIR_NOW)
            .await
            .unwrap());
        assert_eq!(
            directory_row(&circle.alice, &bob_hex).unwrap().tier,
            DirectoryTier::Current
        );

        // The circle's row goes: Bob drops out of the union without anything
        // being withdrawn.
        circle
            .alice
            .storage
            .delete_left_circle(&circle.mls_group_id, true)
            .unwrap();
        assert!(circle
            .alice
            .reconcile_member_directory(DirectoryReconcile::Rewrite, DIR_NOW)
            .await
            .unwrap());

        let row = directory_row(&circle.alice, &bob_hex).expect("recent contact retained");
        assert_eq!(row.tier, DirectoryTier::Recent);
        assert_eq!(row.last_shared_day, DIR_DAY);
        assert_eq!(row.purge_after, DIR_NOW + DIR_RETENTION);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn leaving_a_circle_gives_its_co_members_a_real_deadline() {
        // Deleting a circle's row does not touch the directory: the call that
        // ends the leave has to, or the co-members of the circle just left keep
        // the never-purge sentinel and are offered as current for good.
        let circle = setup_two_party_circle().await;
        let alice_hex = circle.alice_keys.public_key().to_hex();
        let today = chrono::Utc::now().timestamp();
        let row = |now| {
            circle
                .bob
                .ranked_directory_members(now)
                .unwrap()
                .into_iter()
                .find(|entry| entry.pubkey_hex == alice_hex)
        };
        assert!(circle
            .bob
            .reconcile_member_directory(DirectoryReconcile::Rewrite, today)
            .await
            .unwrap());
        assert_eq!(
            row(today).unwrap().purge_after,
            crate::circle::DIRECTORY_PURGE_NEVER,
            "precondition: a current co-member has no deadline"
        );

        left_for_good(&circle.bob, &circle.mls_group_id).await;

        // Read with no further reconcile: the leave itself has to have done it.
        let after = chrono::Utc::now().timestamp();
        let midnight = |secs: i64| secs - secs % 86_400;
        let kept = row(today).expect("kept as a recent contact");
        assert_eq!(
            kept.tier,
            DirectoryTier::Recent,
            "leaving must stop claiming them as a current member"
        );
        assert!(
            (midnight(today)..=midnight(after)).contains(&(kept.purge_after - DIR_RETENTION)),
            "and must give them a real deadline, not the never-sentinel"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_voluntary_leave_does_not_delete_its_co_members() {
        // A peer's commit takes this device out both when the user asked to
        // leave and when an admin removes them. Only Haven's own record of the
        // request tells the two apart, and without it the person the user just
        // left a circle with is deleted at once instead of kept for three days.
        let circle = setup_two_party_circle().await;
        let alice_hex = circle.alice_keys.public_key().to_hex();
        // Bob asks to leave. The request is durable before a relay takes it.
        let elsewhere = ScriptedRelay::start();
        elsewhere.on_publish(|_| Verdict::HangUp);
        circle
            .bob
            .route_to(&circle.mls_group_id, &elsewhere)
            .unwrap();
        circle
            .bob
            .leave_circle_driven(&circle.mls_group_id, now_secs() * 1_000)
            .await
            .expect("bob asks to leave");
        assert!(
            circle
                .bob
                .storage
                .has_leave_intent(&circle.mls_group_id)
                .unwrap(),
            "precondition: asking to leave records the intent"
        );

        // Stamped after the request, whose own reconcile runs on the wall
        // clock.
        circle
            .bob
            .storage
            .sync_co_members(std::slice::from_ref(&alice_hex), DIR_FAR_FUTURE)
            .unwrap();
        let commit = circle.bob_removed().await;
        circle.bob_applies(&commit).await;

        assert!(
            matches!(
                circle.bob.converged_roster(&circle.mls_group_id),
                Ok(ConvergedRoster::Converged { removed: true, .. })
            ),
            "precondition: the engine reports the state it reports for an eviction"
        );
        let row = far_future_row(&circle.bob, &alice_hex)
            .expect("a circle you chose to leave keeps its co-members for three days");
        assert_eq!(row.tier, DirectoryTier::Recent);
        assert!(
            row.purge_after < crate::circle::DIRECTORY_PURGE_NEVER,
            "and gives them a deadline rather than pinning them current"
        );
    }

    #[tokio::test]
    async fn a_withdrawn_add_is_deleted_rather_than_kept_as_a_recent_contact() {
        // §5.2: a commit can be withdrawn by branch selection AFTER it was
        // published and confirmed, so a row written from it describes a
        // co-membership that never happened. Storage cannot tell that from a
        // departure — the schema deliberately carries no `first_seen_day` — so
        // the caller must delete instead of demote. Driving a real branch
        // selection needs two concurrent publishers (covered black-box by the
        // F2 convergence gate); what is asserted here is the half this layer
        // owns: under the withdrawing verdict, dropping out of the union DELETES.
        let circle = setup_two_party_circle().await;
        let bob_hex = circle.bob_keys.public_key().to_hex();
        assert!(circle
            .alice
            .reconcile_member_directory(DirectoryReconcile::Rewrite, DIR_NOW)
            .await
            .unwrap());
        assert!(directory_row(&circle.alice, &bob_hex).is_some());

        // The circle row goes directly, NOT through the leave API: a leave
        // finalizer runs its own ordinary rewrite, which would demote Bob to a
        // recent contact before the withdrawing pass could see him as current —
        // and the withdrawing sweep's subject is exactly a row that is still
        // current and has just dropped out of the union.
        circle
            .alice
            .storage
            .delete_circle(&circle.mls_group_id)
            .unwrap();
        assert!(circle
            .alice
            .reconcile_member_directory(DirectoryReconcile::RewriteWithdrawing, DIR_NOW)
            .await
            .unwrap());

        assert!(
            directory_row(&circle.alice, &bob_hex).is_none(),
            "a withdrawn add must leave no durable row, not a three-day one"
        );
        // And it stays gone: the row is deleted, not hidden by a read filter.
        assert_eq!(
            circle
                .alice
                .storage
                .prune_expired_directory_members(DIR_NOW)
                .unwrap(),
            0
        );
    }

    #[tokio::test]
    async fn a_publish_outcome_carrying_a_withdrawal_is_not_downgraded_to_a_rewrite() {
        // A call that publishes a change drains the engine with it, so what it
        // hands back can withdraw a state it had handed out: read as an ordinary
        // rewrite, somebody who never was a member gets a three-day row.
        let (manager, _keys, _dir) = create_test_manager();
        let group_id = random_group_id();
        let moved = GroupEvent::EpochChanged {
            group_id: group_id.clone(),
            from: crate::nostr::mls::types::EpochId(1),
            to: crate::nostr::mls::types::EpochId(2),
        };
        let withdrawn = GroupEvent::GroupStateInvalidated {
            group_id,
            epoch: crate::nostr::mls::types::EpochId(1),
            invalidated_commit_id: crate::nostr::mls::types::MessageId::new(vec![1]),
            reason: cgka_traits::engine::GroupStateInvalidationReason::SupersededByBranchSelection,
        };
        let owed = || manager.storage.directory_withdrawal_owed().unwrap();

        for ordinary in [vec![], vec![moved.clone()]] {
            let mut d = manager.host().drive().await.expect("a hold");
            manager.persist(&mut d, &ordinary);
            drop(d);
            assert!(!owed(), "an ordinary outcome withdraws nothing");
        }
        // Persisted in the publishing call's own hold, whose directory pass
        // asks for an ordinary rewrite.
        let mut d = manager.host().drive().await.expect("a hold");
        manager.persist(&mut d, &[moved, withdrawn]);
        drop(d);
        assert!(
            owed(),
            "a withdrawal that arrives through a publish outcome is a withdrawal"
        );
        let member = "cc".repeat(32);
        manager
            .storage
            .sync_co_members(std::slice::from_ref(&member), DIR_NOW)
            .unwrap();
        assert!(manager
            .reconcile_member_directory(DirectoryReconcile::Rewrite, DIR_NOW)
            .await
            .unwrap());
        assert!(
            directory_row(&manager, &member).is_none(),
            "and the ordinary rewrite behind it deletes rather than ages out"
        );
    }

    #[tokio::test]
    async fn a_deferred_withdrawal_is_re_armed_rather_than_lost() {
        // ANY circle mid-publish returns the whole pass without writing, and a
        // circle is most likely mid-publish during exactly the multi-admin
        // commit race that produces a withdrawal. The debt is therefore durable
        // and upgrades the next ordinary rewrite.
        let dir = TempDir::new().unwrap();
        let keys = Keys::generate();
        let relays = vec!["wss://elsewhere.test.com".to_string()];
        let manager = CircleManager::new_unencrypted(dir.path(), &keys).unwrap();

        let (settled_gid, member_hex) = create_confirmed_circle(&manager, &keys, "Settled").await;
        assert!(manager
            .reconcile_member_directory(DirectoryReconcile::Rewrite, DIR_NOW)
            .await
            .unwrap());
        assert_eq!(
            directory_row(&manager, &member_hex).unwrap().tier,
            DirectoryTier::Current
        );

        // A second circle stuck mid-publish — a relay update staged and no
        // relay answered: from here every pass defers.
        let (staged_gid, _) = create_confirmed_circle(&manager, &keys, "Staged").await;
        let silent = ScriptedRelay::start();
        silent.on_publish(|_| Verdict::HangUp);
        manager.route_to(&staged_gid, &silent).unwrap();
        let staged = manager
            .update_circle_relays_driven(&staged_gid, &relays)
            .await
            .expect("stage a relay update");
        assert_eq!(staged.status, EvolutionStatus::Unresolved, "premise");
        // The settled circle's member drops out of the union.
        manager.storage.delete_circle(&settled_gid).unwrap();

        assert!(
            !manager
                .reconcile_member_directory(DirectoryReconcile::RewriteWithdrawing, DIR_NOW)
                .await
                .unwrap(),
            "the withdrawal arrives while another circle is mid-publish"
        );
        assert_eq!(
            directory_row(&manager, &member_hex).unwrap().tier,
            DirectoryTier::Current,
            "a deferral writes nothing at all"
        );
        assert!(
            manager.storage.directory_withdrawal_owed().unwrap(),
            "and leaves the withdrawal owed"
        );

        // The mid-publish circle resolves; the NEXT pass asks only for an
        // ordinary rewrite.
        manager.storage.delete_circle(&staged_gid).unwrap();
        assert!(manager
            .reconcile_member_directory(DirectoryReconcile::Rewrite, DIR_NOW)
            .await
            .unwrap());
        assert!(
            directory_row(&manager, &member_hex).is_none(),
            "the owed withdrawal must upgrade it, deleting rather than ageing out"
        );
        assert!(
            !manager.storage.directory_withdrawal_owed().unwrap(),
            "and only a completed withdrawing pass clears the debt"
        );
    }

    #[tokio::test]
    async fn an_unrecoverable_circle_stops_re_stamping_its_members() {
        // §5.3's second detector. An unrecoverable group is still "live", so
        // `converged_member_pubkeys` answers `Ok` with the roster frozen at its
        // last stable epoch — which would re-stamp those people `Current` with
        // the never-purge sentinel on every pass, so they could never age out
        // and a removal there could never be observed. The verdict is MDK's
        // persisted flag, set here the way MDK leaves it and read after an
        // open.
        let dir = TempDir::new().unwrap();
        let keys = Keys::generate();
        let manager = CircleManager::new_unencrypted(dir.path(), &keys).unwrap();
        let (event_gid, member_hex) = create_confirmed_circle(&manager, &keys, "Doomed").await;
        assert!(manager
            .reconcile_member_directory(DirectoryReconcile::Rewrite, DIR_NOW)
            .await
            .unwrap());
        assert_eq!(
            directory_row(&manager, &member_hex).unwrap().purge_after,
            crate::circle::DIRECTORY_PURGE_NEVER,
            "precondition: a current co-member is pinned against every clock"
        );
        assert_eq!(
            manager.directory_verdict_for_events(&[GroupEvent::GroupUnrecoverable {
                group_id: event_gid.clone(),
            }]),
            None,
            "the event itself asks for no pass — the group it names is now unreadable"
        );
        drop(manager);
        crate::nostr::mls::storage::set_group_unrecoverable_for_test(
            &crate::nostr::mls::StorageConfig::new(dir.path()).database_path(),
            &crate::nostr::mls::StorageConfig::test_sqlcipher_key().unwrap(),
            &event_gid,
            true,
        )
        .unwrap();
        let manager = CircleManager::new_unencrypted(dir.path(), &keys).unwrap();

        assert!(manager
            .reconcile_member_directory(DirectoryReconcile::Rewrite, DIR_NOW)
            .await
            .unwrap());
        {
            let row = directory_row(&manager, &member_hex).expect("still a recent contact");
            assert_eq!(
                row.tier,
                DirectoryTier::Recent,
                "an unrecoverable group's frozen roster must stop asserting present membership"
            );
            assert_eq!(
                row.purge_after,
                DIR_NOW + DIR_RETENTION,
                "and its members must age out on the ordinary window"
            );
        }
    }

    #[tokio::test]
    async fn a_reconcile_cannot_interleave_with_a_removal() {
        // The walk reads every circle's roster and then writes the union, and it
        // is driven concurrently by live sync, catch-up and the Dart FFI. A walk
        // that read a roster before the user tapped Remove would re-insert the
        // person `remove_members` had just deleted — and because the rewrite
        // DEMOTES, they would return with a three-day timer instead of being
        // gone, which is exactly what owner decision D3 forbids.
        let circle = setup_two_party_circle().await;
        let bob_hex = circle.bob_keys.public_key().to_hex();
        assert!(circle
            .alice
            .reconcile_member_directory(DirectoryReconcile::Rewrite, DIR_NOW)
            .await
            .unwrap());
        assert!(directory_row(&circle.alice, &bob_hex).is_some());

        // Stands in for a walk that is mid-read: it holds the seam.
        let walk = circle.alice.directory_lock.lock().await;

        let removal = circle
            .alice
            .remove_members_driven(&circle.mls_group_id, std::slice::from_ref(&bob_hex));
        futures::pin_mut!(removal);
        assert!(
            futures::poll!(&mut removal).is_pending(),
            "a removal must WAIT for the walk rather than deleting a row it is \
             about to rewrite"
        );
        // ...and so must a second walk.
        let second = circle
            .alice
            .reconcile_member_directory(DirectoryReconcile::Rewrite, DIR_NOW);
        futures::pin_mut!(second);
        assert!(
            futures::poll!(&mut second).is_pending(),
            "two walks must not read and write the union at the same time"
        );
        assert!(
            directory_row(&circle.alice, &bob_hex).is_some(),
            "nothing has happened while the seam is held"
        );

        drop(walk);
        let (removed, walked) = futures::join!(removal, second);
        assert_eq!(
            removed
                .expect("the removal completes once the seam frees")
                .status,
            EvolutionStatus::Confirmed
        );
        walked.expect("and so does the second walk");
        assert!(
            directory_row(&circle.alice, &bob_hex).is_none(),
            "and the row is gone, with no walk able to have re-inserted it"
        );
    }

    #[tokio::test]
    async fn a_reconcile_storm_collapses_into_one_walk_at_the_strongest_verdict() {
        // `has_pending_convergence_inputs` deserialises every retained MLS
        // message at epoch ≥ tip−5 — a circle's whole location history, because
        // a circle's epoch only advances on a membership commit — per circle,
        // per pass, under the session mutex. A peer leaving a circle of M
        // produces up to M−1 competing auto-commits, and the fanout driver's
        // confirm is awaited inline from Dart, so an un-coalesced walk lands on
        // the visible latency of Add / Remove / Create Member.
        let dir = TempDir::new().unwrap();
        let keys = Keys::generate();
        let manager = CircleManager::new_unencrypted(dir.path(), &keys).unwrap();

        let departing = "ee".repeat(32);
        manager
            .storage
            .sync_co_members(std::slice::from_ref(&departing), DIR_NOW)
            .unwrap();

        // A walk is in progress; everything that arrives now must be folded into
        // it rather than starting its own.
        manager
            .directory_flight
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .running = true;

        manager
            .reconcile_member_directory_at(DirectoryReconcile::RewriteWithdrawing, DIR_NOW)
            .await;
        manager
            .reconcile_member_directory_at(DirectoryReconcile::Rewrite, DIR_NOW)
            .await;
        assert_eq!(
            directory_row(&manager, &departing).unwrap().tier,
            DirectoryTier::Current,
            "a queued request must not walk on its own"
        );
        assert_eq!(
            manager
                .directory_flight
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .owed,
            Some(DirectoryReconcile::RewriteWithdrawing),
            "and an ordinary rewrite queued beside a withdrawal must never \
             downgrade it"
        );

        // The walk finishes; the next caller adopts the whole backlog.
        manager
            .directory_flight
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .running = false;
        manager
            .reconcile_member_directory_at(DirectoryReconcile::Rewrite, DIR_NOW)
            .await;

        assert!(
            directory_row(&manager, &departing).is_none(),
            "three requests, one walk, resolved at the strongest verdict asked for"
        );
        let flight = manager
            .directory_flight
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (running, owed) = (flight.running, flight.owed);
        drop(flight);
        assert!(!running, "the runner must release the flight");
        assert_eq!(owed, None, "and must leave nothing owed behind it");
    }

    #[tokio::test]
    async fn a_quarantined_circle_is_skipped_without_aborting_the_union() {
        // A group quarantined at session-open hydration is indistinguishable
        // from an unknown one on every engine accessor. Skipping it must not
        // stop the rest of the union from being written — an aborting reconcile
        // would freeze every peer's timestamp for the life of the session.
        let dir = TempDir::new().unwrap();
        let keys = Keys::generate();
        let (quarantined_gid, stranded_hex) = {
            let manager = CircleManager::new_unencrypted(dir.path(), &keys).unwrap();
            create_confirmed_circle(&manager, &keys, "Quarantined").await
        };
        // Destroy the group-scoped OpenMLS state (leaving the Marmot record and
        // the account's own signer intact) so the next open enumerates the group
        // and fails to hydrate it.
        tamper_session_db(
            dir.path(),
            "DELETE FROM openmls_values WHERE group_key IS NOT NULL;",
        );

        let manager = CircleManager::new_unencrypted(dir.path(), &keys).unwrap();
        assert_eq!(
            quarantined(&manager),
            vec![quarantined_gid],
            "precondition: hydration quarantined the tampered group"
        );

        let (_healthy_gid, healthy_hex) = create_confirmed_circle(&manager, &keys, "Healthy").await;
        assert!(
            manager
                .reconcile_member_directory(DirectoryReconcile::Rewrite, DIR_NOW)
                .await
                .unwrap(),
            "a quarantined circle is a skip, never an abort"
        );

        assert_eq!(
            directory_row(&manager, &healthy_hex).unwrap().tier,
            DirectoryTier::Current
        );
        assert_eq!(
            directory_row(&manager, &stranded_hex).unwrap().tier,
            DirectoryTier::Recent,
            "the quarantined circle contributes nobody, so its members age out \
             on the ordinary window and are restored when the next session open \
             re-hydrates the group"
        );
    }

    #[tokio::test]
    async fn a_read_failure_aborts_the_rewrite_and_the_purge_together() {
        // A pubkey missing because its circle could not be read is
        // indistinguishable from one who left, so a partial union must write
        // nothing — AND sweep nothing, or the abort would still act on stale
        // retention it can no longer justify.
        let dir = TempDir::new().unwrap();
        let keys = Keys::generate();
        let manager = CircleManager::new_unencrypted(dir.path(), &keys).unwrap();
        let (gid, member_hex) = create_confirmed_circle(&manager, &keys, "Readable").await;

        // A departed contact whose retention has already elapsed at the clock
        // the aborting reconcile will be handed.
        let departed = "aa".repeat(32);
        manager
            .storage
            .sync_co_members(&[member_hex.clone(), departed.clone()], DIR_NOW)
            .unwrap();
        manager
            .storage
            .sync_co_members(std::slice::from_ref(&member_hex), DIR_NOW)
            .unwrap();

        // Inject a genuine backend read failure into the next hold's read of
        // the circle.
        tamper_session_db(dir.path(), "DROP TABLE cgka_messages;");
        let _failed = manager
            .receive_state()
            .advance(
                &mut manager.host().drive().await.expect("a hold"),
                manager.host(),
                &gid,
                std::time::Duration::from_secs(5),
            )
            .await;
        let reconciled = manager
            .reconcile_member_directory(DirectoryReconcile::Rewrite, DIR_NOW + DIR_RETENTION + 1)
            .await;
        assert!(
            !matches!(reconciled, Ok(true)),
            "a circle that could not be read must stop the pass, not be swallowed"
        );

        assert_eq!(
            directory_row(&manager, &departed).unwrap().tier,
            DirectoryTier::Recent,
            "the purge must not run on a union the reconcile refused to trust"
        );
        assert_eq!(
            directory_row(&manager, &member_hex).unwrap().tier,
            DirectoryTier::Current,
            "and neither may the rewrite"
        );
    }

    #[tokio::test]
    async fn the_reconcile_sweeps_expired_rows_at_the_exact_boundary() {
        let dir = TempDir::new().unwrap();
        let keys = Keys::generate();
        let manager = CircleManager::new_unencrypted(dir.path(), &keys).unwrap();

        let departed = "bb".repeat(32);
        manager
            .storage
            .sync_co_members(std::slice::from_ref(&departed), DIR_NOW)
            .unwrap();
        manager.storage.sync_co_members(&[], DIR_NOW).unwrap();

        assert!(manager
            .reconcile_member_directory(DirectoryReconcile::Rewrite, DIR_NOW + DIR_RETENTION)
            .await
            .unwrap());
        assert!(
            directory_row(&manager, &departed).is_some(),
            "the boundary second is still inside the window"
        );

        assert!(manager
            .reconcile_member_directory(DirectoryReconcile::Rewrite, DIR_NOW + DIR_RETENTION + 1)
            .await
            .unwrap());
        assert!(
            directory_row(&manager, &departed).is_none(),
            "the next second is outside it"
        );
    }

    #[tokio::test]
    async fn the_picker_read_sweeps_on_an_install_where_no_reconcile_ever_runs() {
        // The clock the caller passes must reach the DELETE. A device that sees
        // no membership change, no ingest and no catch-up runs nothing but this
        // read, so it is the whole of the three-day promise there.
        let dir = TempDir::new().unwrap();
        let keys = Keys::generate();
        let manager = CircleManager::new_unencrypted(dir.path(), &keys).unwrap();

        let departed = "dd".repeat(32);
        manager
            .storage
            .sync_co_members(std::slice::from_ref(&departed), DIR_NOW)
            .unwrap();
        manager.storage.sync_co_members(&[], DIR_NOW).unwrap();
        assert!(directory_row(&manager, &departed).is_some());

        assert!(
            manager
                .ranked_directory_members(DIR_NOW + DIR_RETENTION + 1)
                .expect("directory read")
                .is_empty(),
            "past the window, the read must offer nobody"
        );
        // Read back at a clock that cannot sweep: a display filter would still
        // have the row here.
        assert!(
            directory_row(&manager, &departed).is_none(),
            "and must have deleted them, not hidden them"
        );
    }

    #[tokio::test]
    async fn a_location_message_never_touches_the_directory() {
        // Decrypting a kind-445 is not a membership signal: an application
        // message may be sealed several epochs behind the tip, so treating a sender as a co-member would
        // resurrect someone removed several epochs ago.
        let circle = setup_two_party_circle().await;
        let bob_hex = circle.bob_keys.public_key().to_hex();
        let send = || async {
            circle
                .bob
                .seal_location_for_test(&circle.mls_group_id, &LocationMessage::new(1.0, 2.0))
                .await
                .expect("bob sends")
                .0
        };
        let live = send().await;
        let held_back = send().await;

        // A tripwire only a reconcile can move: this pubkey is in no circle, so
        // any rewrite demotes it out of `Current`.
        let tripwire = "cc".repeat(32);
        circle
            .alice
            .storage
            .sync_co_members(&[bob_hex.clone(), tripwire.clone()], DIR_NOW)
            .unwrap();

        let results = circle.alice.ingest_for_test(&live).await.unwrap();
        assert!(
            results
                .iter()
                .any(|r| matches!(r, LocationMessageResult::Location { .. })),
            "precondition: the message really decrypted"
        );
        assert_eq!(
            directory_row(&circle.alice, &tripwire).unwrap().tier,
            DirectoryTier::Current,
            "a decrypted location must not trigger a rewrite"
        );

        // Now Bob is removed and his row is gone; the message he sealed at the
        // earlier epoch cannot bring it back.
        circle.bob_removed().await;
        assert!(directory_row(&circle.alice, &bob_hex).is_none());

        circle
            .alice
            .ingest_for_test(&held_back)
            .await
            .expect("the past-epoch message is handled, whatever the verdict");
        assert!(
            directory_row(&circle.alice, &bob_hex).is_none(),
            "a past-epoch message from a removed member must not resurrect them"
        );
    }

    #[tokio::test]
    async fn the_union_spans_every_circle_in_one_pass() {
        // Constraint §4.3: callers pass the union across all circles, never a
        // per-circle partition — which is also what stops a row being tied to a
        // circle by its write time.
        let dir = TempDir::new().unwrap();
        let keys = Keys::generate();
        let manager = CircleManager::new_unencrypted(dir.path(), &keys).unwrap();
        let (_first, first_hex) = create_confirmed_circle(&manager, &keys, "First").await;
        let (_second, second_hex) = create_confirmed_circle(&manager, &keys, "Second").await;

        assert!(manager
            .reconcile_member_directory(DirectoryReconcile::Rewrite, DIR_NOW)
            .await
            .unwrap());

        let first = directory_row(&manager, &first_hex).expect("first circle's member");
        let second = directory_row(&manager, &second_hex).expect("second circle's member");
        assert_eq!(first.tier, DirectoryTier::Current);
        assert_eq!(second.tier, DirectoryTier::Current);
        assert_eq!(
            (first.tier, first.last_shared_day, first.purge_after),
            (second.tier, second.last_shared_day, second.purge_after),
            "one pass across all circles: every field the row stores is equal, \
             so no member of one circle is stamped apart from a member of another"
        );
    }

    #[tokio::test]
    async fn the_local_identity_is_never_its_own_directory_entry() {
        let circle = setup_two_party_circle().await;
        assert!(circle
            .alice
            .reconcile_member_directory(DirectoryReconcile::Rewrite, DIR_NOW)
            .await
            .unwrap());

        let entries = directory_of(&circle.alice);
        assert!(entries
            .iter()
            .any(|(pk, _)| *pk == circle.bob_keys.public_key().to_hex()));
        assert!(
            !entries
                .iter()
                .any(|(pk, _)| *pk == circle.alice_keys.public_key().to_hex()),
            "the directory lists other people; a self row would offer the user \
             to themselves"
        );
    }

    #[tokio::test]
    async fn a_welcome_preview_writes_no_directory_row() {
        // Pre-accept a welcome is seal-authenticated only — anyone can gift-wrap
        // one — and a row written here would break decline-leaves-no-trace.
        let relays = vec!["wss://relay.test.com".to_string()];
        let alice_dir = TempDir::new().unwrap();
        let alice_keys = Keys::generate();
        let alice = CircleManager::new_unencrypted(alice_dir.path(), &alice_keys).unwrap();
        let bob_dir = TempDir::new().unwrap();
        let bob_keys = Keys::generate();
        let bob = CircleManager::new_unencrypted(bob_dir.path(), &bob_keys).unwrap();

        let bob_kp_event = make_kp_event(&bob, &bob_keys, &relays).await;
        let config = CircleConfig::new("Preview").with_relays(relays.clone());
        let creation = alice
            .create_circle(
                &alice_keys,
                vec![MemberKeyPackage {
                    key_package_event: bob_kp_event,
                    inbox_relays: relays.clone(),
                    nip65_relays: vec![],
                    nip65_write_relays: vec![],
                }],
                &config,
            )
            .await
            .expect("create circle");
        let welcome = creation.welcome_events.first().expect("one welcome");

        bob.process_gift_wrapped_invitation(&bob_keys, &welcome.event)
            .await
            .expect("bob holds the welcome");
        assert!(
            directory_of(&bob).is_empty(),
            "holding a welcome must write nobody"
        );

        bob.accept_invitation(&welcome.event.id)
            .await
            .expect("bob accepts");
        assert!(
            directory_row(&bob, &alice_keys.public_key().to_hex()).is_some(),
            "accepting is what makes the roster real"
        );
    }

    #[test]
    fn only_membership_signals_ask_for_a_directory_rewrite() {
        let location = || LocationMessageResult::Location {
            sender_pubkey: "aa".repeat(32),
            content: String::new(),
            group_id: random_group_id(),
            epoch: 1,
        };
        let update = || LocationMessageResult::GroupUpdate {
            group_id: random_group_id(),
        };
        let joined = || LocationMessageResult::Joined {
            group_id: random_group_id(),
        };
        let invalidated = || LocationMessageResult::Invalidated {
            group_id: random_group_id(),
        };
        let unrecoverable = || LocationMessageResult::Unrecoverable {
            group_id: random_group_id(),
        };

        assert_eq!(DirectoryReconcile::for_receive_results(&[]), None);
        assert_eq!(
            DirectoryReconcile::for_receive_results(&[location()]),
            None,
            "a decrypted kind-445 may be up to five epochs old and is never a \
             membership signal"
        );
        assert_eq!(
            DirectoryReconcile::for_receive_results(&[unrecoverable()]),
            None,
            "an unrecoverable group's roster is frozen at its last stable epoch"
        );
        assert_eq!(
            DirectoryReconcile::for_receive_results(&[update()]),
            Some(DirectoryReconcile::Rewrite)
        );
        assert_eq!(
            DirectoryReconcile::for_receive_results(&[joined()]),
            Some(DirectoryReconcile::Rewrite)
        );
        assert_eq!(
            DirectoryReconcile::for_receive_results(&[invalidated()]),
            Some(DirectoryReconcile::RewriteWithdrawing)
        );
        assert_eq!(
            DirectoryReconcile::for_receive_results(&[
                location(),
                update(),
                invalidated(),
                unrecoverable()
            ]),
            Some(DirectoryReconcile::RewriteWithdrawing),
            "a withdrawal in the batch outranks an ordinary rewrite"
        );
    }

    #[test]
    fn the_engine_event_verdict_matches_the_folded_one() {
        let group_id = random_group_id();
        assert_eq!(
            DirectoryReconcile::for_group_events(&[GroupEvent::GroupCreated {
                group_id: group_id.clone()
            }]),
            None,
            "a local create is not an inbound membership change"
        );
        assert_eq!(
            DirectoryReconcile::for_group_events(&[GroupEvent::EpochChanged {
                group_id: group_id.clone(),
                from: crate::nostr::mls::types::EpochId(1),
                to: crate::nostr::mls::types::EpochId(2),
            }]),
            Some(DirectoryReconcile::Rewrite)
        );
        assert_eq!(
            DirectoryReconcile::for_group_events(&[
                GroupEvent::GroupUnrecoverable {
                    group_id: group_id.clone()
                },
                GroupEvent::GroupStateInvalidated {
                    group_id,
                    epoch: crate::nostr::mls::types::EpochId(1),
                    invalidated_commit_id: crate::nostr::mls::types::MessageId::new(vec![1]),
                    reason: cgka_traits::engine::GroupStateInvalidationReason::
                        SupersededByBranchSelection,
                },
            ]),
            Some(DirectoryReconcile::RewriteWithdrawing)
        );
    }

    #[tokio::test]
    async fn an_unknown_group_reads_as_absent_rather_than_a_read_failure() {
        // A stored circle row with no live group must be skipped by the
        // directory pass instead of aborting every reconcile.
        let (manager, _keys, _dir) = create_test_manager();
        assert!(matches!(
            manager.converged_roster(&random_group_id()),
            Ok(ConvergedRoster::Absent)
        ));
        assert!(quarantined(&manager).is_empty());
    }

    #[tokio::test]
    async fn a_circle_row_with_no_live_group_is_skipped_not_treated_as_empty() {
        let dir = TempDir::new().unwrap();
        let keys = Keys::generate();
        let manager = CircleManager::new_unencrypted(dir.path(), &keys).unwrap();
        let (_gid, member_hex) = create_confirmed_circle(&manager, &keys, "Live").await;
        // A stored circle whose MLS group the engine never held.
        save_stored_circle(&manager, MembershipStatus::Accepted);

        assert!(manager
            .reconcile_member_directory(DirectoryReconcile::Rewrite, DIR_NOW)
            .await
            .unwrap());
        assert_eq!(
            directory_of(&manager),
            vec![(member_hex, DirectoryTier::Current)]
        );
    }

    /// A restore or a wipe may change every entry of the list it resets, so
    /// it forgets every cell of that list's kinds, the `KeyPackage` cells of a
    /// `KeyPackage`-list reset included, and nothing of the other list.
    #[tokio::test]
    async fn a_restore_or_a_wipe_forgets_every_cell_of_the_kinds_its_list_carries() {
        use crate::circle::relay_prefs::RelayType;
        use crate::relay::maintenance::{OwnKind, Probed};
        let relays = [
            "wss://a.example.com".to_owned(),
            "wss://b.example.com".to_owned(),
        ];
        let answers: Vec<_> = relays
            .iter()
            .map(|relay_url| crate::relay::RelayFetchOutcome {
                relay_url: relay_url.clone(),
                responded: true,
                drained: true,
                refused: false,
                events: Vec::new(),
            })
            .collect();
        let resets: [fn(&CircleManager, RelayType) -> Result<()>; 2] = [
            CircleManager::restore_relay_defaults_for,
            CircleManager::wipe_and_reset_relay_defaults_for,
        ];
        for reset in resets {
            let (manager, _keys, _dir) = create_test_manager();
            let board = manager.own_relay_board();
            for kind in [
                OwnKind::KeyPackage,
                OwnKind::RelayList,
                OwnKind::InboxRelayList,
            ] {
                let mut pass = board.begin(kind, board.generation(kind), &relays);
                pass.judge(&answers, |_| Probed::Current);
            }

            reset(&manager, RelayType::KeyPackage).expect("reset the KeyPackage list");
            let after = board.snapshot();
            assert!(after.key_package.cells.is_empty(), "{after:?}");
            assert!(after.relay_list.cells.is_empty(), "{after:?}");
            assert_eq!(after.inbox_relay_list.cells.len(), 2, "{after:?}");

            reset(&manager, RelayType::Inbox).expect("reset the inbox list");
            assert!(board.snapshot().inbox_relay_list.cells.is_empty());
        }
    }

    // ── Welcome-delivery cascade ─────────────────────────────────────────────

    #[tokio::test]
    async fn welcome_delivery_goes_to_the_invitees_inbox_relays_alone() {
        // Haven listens for gift wraps only on its kind-10050 inbox relays, so a
        // Welcome sent to a NIP-65 relay or to the sender's own inbox is lost.
        let dir = TempDir::new().unwrap();
        let alice_keys = Keys::generate();
        let alice = CircleManager::new_unencrypted(dir.path(), &alice_keys).unwrap();
        alice
            .add_user_relay(
                "wss://creator-inbox.example.com",
                crate::circle::relay_prefs::RelayType::Inbox,
            )
            .unwrap();
        let config = CircleConfig::new("Inbox Circle")
            .with_relays(vec!["wss://group.example.com".to_string()]);

        let member = make_member_with_relays(
            vec!["wss://member-inbox.example.com".to_string()],
            vec!["wss://member-nip65.example.com".to_string()],
        )
        .await;
        let result = alice
            .create_circle(&alice_keys, vec![member], &config)
            .await
            .expect("creation routes the Welcome to the invitee's inbox");
        assert_eq!(
            result.welcome_events[0].recipient_relays,
            vec!["wss://member-inbox.example.com".to_string()]
        );

        let without_inbox =
            make_member_with_relays(vec![], vec!["wss://member-nip65.example.com".to_string()])
                .await;
        let err = alice
            .create_circle(&alice_keys, vec![without_inbox], &config)
            .await
            .expect_err("neither a NIP-65 relay nor the creator's inbox is a route");
        assert!(matches!(err, CircleError::MissingWelcomeRelays));
        assert_eq!(alice.get_circles().expect("get_circles").len(), 1);
    }

    #[tokio::test]
    async fn welcome_delivery_drops_an_inbox_relay_haven_may_not_dial() {
        // The invitee wrote that list, not this device's user: an entry that
        // steers a socket at a plain-text, private or loopback host is dropped
        // whatever the caller resolved.
        let dir = TempDir::new().unwrap();
        let alice_keys = Keys::generate();
        let alice = CircleManager::new_unencrypted(dir.path(), &alice_keys).unwrap();
        let config = CircleConfig::new("Filtered Circle")
            .with_relays(vec!["wss://group.example.com".to_string()]);
        let undialable = [
            "ws://plain.example.com",
            "wss://10.0.0.1",
            "wss://127.0.0.1",
            "https://not-a-relay.example.com",
        ]
        .map(String::from);

        let mut inbox = undialable.to_vec();
        inbox.push("wss://member-inbox.example.com".to_string());
        let member = make_member_with_relays(inbox, vec![]).await;
        // What every create and every invite routes its Welcomes by.
        let routed = invitee_inboxes(&[member]).expect("the dialable inbox relay is a route");
        assert_eq!(
            routed[0].1,
            [TransportEndpoint(
                "wss://member-inbox.example.com".to_owned()
            )]
        );

        let member = make_member_with_relays(undialable.to_vec(), vec![]).await;
        let err = alice
            .create_circle(&alice_keys, vec![member], &config)
            .await
            .expect_err("no inbox relay Haven may dial is no route");
        assert!(matches!(err, CircleError::MissingWelcomeRelays));
    }

    #[tokio::test]
    async fn welcome_delivery_errors_when_no_relays() {
        let dir = TempDir::new().unwrap();
        let alice_keys = Keys::generate();
        let alice = CircleManager::new_unencrypted(dir.path(), &alice_keys).unwrap();

        let member = make_member_with_relays(vec![], vec![]).await;
        let config = CircleConfig::new("Fail Closed Circle")
            .with_relays(vec!["wss://group.example.com".to_string()]);

        let err = alice
            .create_circle(&alice_keys, vec![member], &config)
            .await
            .expect_err("creation must fail closed when no delivery relay exists");
        assert!(matches!(err, CircleError::MissingWelcomeRelays));
        assert_eq!(err.to_string(), "No reachable relay for welcome delivery");
        // No phantom state: failing closed persists NO circle.
        let circles = alice.get_circles().expect("get_circles");
        assert!(
            circles.is_empty(),
            "fail-closed create_circle must leave no circle in storage"
        );
    }

    // ── Group-relay-set derivation (`circle.relays`, `create_circle`) ────────
    //
    // A relay set the caller names is the circle's, verbatim; an empty one is
    // drawn from the location pool (`circle::location_pool`, proved end to end
    // in `tests/location_pool_e2e.rs`) and never from the creator's own lists.

    #[tokio::test]
    async fn create_circle_relays_are_the_passed_relays_not_the_creator_inbox() {
        // A named set is honoured as-is, even one the pick would avoid (here an
        // invitee's inbox). The creator's OWN configured inbox relay is a
        // DIFFERENT URL, so a passing assertion can only be explained by the
        // passed-in value winning — never by anything read from storage.
        const INVITEE_RELAY: &str = "wss://invitee.example.com";
        const CREATOR_INBOX_RELAY: &str = "wss://creator-inbox.example.com";

        let dir = TempDir::new().unwrap();
        let alice_keys = Keys::generate();
        let alice = CircleManager::new_unencrypted(dir.path(), &alice_keys).unwrap();
        alice
            .add_user_relay(
                CREATOR_INBOX_RELAY,
                crate::circle::relay_prefs::RelayType::Inbox,
            )
            .unwrap();

        let member = make_member_with_relays(vec![INVITEE_RELAY.to_string()], vec![]).await;
        let config =
            CircleConfig::new("Invitee Relay Circle").with_relays(vec![INVITEE_RELAY.to_string()]);

        let creation = alice
            .create_circle(&alice_keys, vec![member], &config)
            .await
            .expect("create");

        assert_eq!(
            creation.circle.relays,
            vec![INVITEE_RELAY.to_string()],
            "a non-empty passed-in relay set must be used as-is"
        );
        assert!(
            !creation
                .circle
                .relays
                .contains(&CREATOR_INBOX_RELAY.to_string()),
            "the creator's own configured inbox relay must NOT appear when the \
             caller named the relays"
        );
    }

    #[tokio::test]
    async fn create_circle_returns_the_name_as_stored_not_as_typed() {
        // The returned struct is itself a rendering path — the caller draws the
        // new circle from it before anything re-reads storage — so asserting on
        // a re-read here would prove nothing about what gets drawn. Bidi
        // override + zero-width space: exactly what `sanitize_circle_name`
        // strips, so an unsanitized return cannot pass by accident.
        const TYPED: &str = "Fa\u{202E}mi\u{200B}ly";

        let relays = vec!["wss://relay.test.com".to_string()];
        let dir = TempDir::new().unwrap();
        let alice_keys = Keys::generate();
        let alice = CircleManager::new_unencrypted(dir.path(), &alice_keys).unwrap();

        let member = make_member_with_relays(relays.clone(), vec![]).await;
        let config = CircleConfig::new(TYPED).with_relays(relays.clone());

        let creation = alice
            .create_circle(&alice_keys, vec![member], &config)
            .await
            .expect("create");

        assert_eq!(
            creation.circle.display_name, "Family",
            "create_circle must hand back the sanitized name it stored, not the \
             raw one it was handed"
        );
    }

    // ── Founding create: canonical on return (Rule 13) ───────────────────────

    #[tokio::test]
    async fn create_circle_is_canonical_without_a_confirm() {
        // A create stages no commit: the group is live and settled at once,
        // with nothing to confirm, and it survives a restart.
        let relays = vec!["wss://relay.test.com".to_string()];
        let dir = TempDir::new().unwrap();
        let alice_keys = Keys::generate();
        let alice = CircleManager::new_unencrypted(dir.path(), &alice_keys).unwrap();

        let member = make_member_with_relays(relays.clone(), vec![]).await;
        let config = CircleConfig::new("Founded Circle").with_relays(relays.clone());
        let creation = alice
            .create_circle(&alice_keys, vec![member], &config)
            .await
            .expect("create");
        let gid = creation.circle.mls_group_id;

        assert_eq!(alice.get_circles().unwrap().len(), 1);
        assert!(
            settled(&alice, &gid),
            "a founded group is Stable on return — nothing is pending"
        );

        drop(alice);
        let reopened = CircleManager::new_unencrypted(dir.path(), &alice_keys).unwrap();
        assert_eq!(reopened.get_circles().unwrap().len(), 1);
        assert!(
            settled(&reopened, &gid),
            "the founded group survives a restart: hydrate has nothing to roll back"
        );
    }

    /// The remedy the partial-send copy offers: an invitee whose invitation was
    /// never sent is still in the circle's tree (the commit that added them is
    /// applied), so they are removed, then invited again with a fresh
    /// `KeyPackage`, and that second invitation joins them.
    #[tokio::test]
    async fn an_invitee_whose_invitation_was_never_sent_can_be_removed_and_invited_again() {
        remove_an_unsent_invitee_and_invite_again(false).await;
    }

    /// The remedy as the app runs it: re-adding fetches the invitee's package
    /// again, and a last-resort package is the very same event.
    #[tokio::test]
    async fn re_inviting_with_the_same_key_package_event_joins_the_invitee() {
        remove_an_unsent_invitee_and_invite_again(true).await;
    }

    async fn remove_an_unsent_invitee_and_invite_again(same_event: bool) {
        let relays = vec!["wss://relay.test.com".to_string()];
        let alice_dir = TempDir::new().unwrap();
        let alice_keys = Keys::generate();
        let alice = CircleManager::new_unencrypted(alice_dir.path(), &alice_keys).unwrap();
        let bob_dir = TempDir::new().unwrap();
        let bob_keys = Keys::generate();
        let bob = CircleManager::new_unencrypted(bob_dir.path(), &bob_keys).unwrap();
        let bob_hex = bob_keys.public_key().to_hex();
        let member = |event| MemberKeyPackage {
            key_package_event: event,
            inbox_relays: relays.clone(),
            nip65_relays: vec![],
            nip65_write_relays: vec![],
        };

        let first_kp = make_kp_event(&bob, &bob_keys, &relays).await;
        let created = alice
            .create_circle(
                &alice_keys,
                vec![member(first_kp.clone())],
                &CircleConfig::new("Remedy Circle").with_relays(relays.clone()),
            )
            .await
            .expect("create");
        let gid = created.circle.mls_group_id.clone();
        // The Welcome is never published: Bob never hears of the circle.

        let relay = ScriptedRelay::start();
        alice.route_to(&gid, &relay).unwrap();
        let removed = alice
            .remove_members_driven(&gid, std::slice::from_ref(&bob_hex))
            .await
            .expect("an unsent invitee can be removed");
        assert_eq!(removed.status, EvolutionStatus::Confirmed);
        assert!(!members_of(&alice, &gid).contains(&bob_hex));

        let second_kp = if same_event {
            first_kp
        } else {
            make_kp_event(&bob, &bob_keys, &relays).await
        };
        let readded = alice
            .add_members_for_test(&gid, &[member(second_kp)])
            .await
            .expect("and invited again");
        let welcome = &readded.1[0];
        bob.process_gift_wrapped_invitation(&bob_keys, welcome)
            .await
            .expect("bob receives the new invitation");
        bob.accept_invitation(&welcome.id)
            .await
            .expect("and the second invitation joins him");
        assert!(members_of(&bob, &gid).contains(&bob_hex));
    }

    /// Every identifier a two-party circle's log lines could leak.
    fn two_party_needles(tp: &TwoPartyCircle) -> Vec<String> {
        vec![
            hex::encode(tp.mls_group_id.as_slice()),
            hex::encode(tp.nostr_group_id),
            tp.alice_keys.public_key().to_hex(),
            tp.bob_keys.public_key().to_hex(),
            "relay.test.com".to_string(),
        ]
    }

    /// No line carries a needle or its first eight characters.
    fn assert_no_identifier(lines: &[String], needles: &[String]) {
        for line in lines {
            for needle in needles {
                let prefix: String = needle.chars().take(8).collect();
                assert!(
                    !line.contains(needle.as_str()) && !line.contains(&prefix),
                    "a log line carries an identifier: {line}"
                );
            }
        }
    }

    #[tokio::test]
    async fn fold_surfaces_pending_commit_recovered_as_group_update() {
        // The clearing of a commit at an open must reach the caller as a
        // GroupUpdate (it drives a resync), not be dropped by the persist.
        use crate::nostr::mls::types::EpochId;
        let (manager, _keys, _dir) = create_test_manager();
        let folded = manager
            .persist_for_routing(&[GroupEvent::PendingCommitRecovered {
                group_id: GroupId::new(vec![7, 7, 7]),
                recovered_epoch: EpochId(2),
            }])
            .await;
        assert!(
            matches!(
                folded.as_slice(),
                [LocationMessageResult::GroupUpdate { .. }]
            ),
            "a drained PendingCommitRecovered must fold to a GroupUpdate, got {folded:?}"
        );
    }

    // ── Basic construction / empty getters ───────────────────────────────────

    #[test]
    fn new_creates_manager() {
        let (_manager, _keys, _dir) = create_test_manager();
    }

    #[tokio::test]
    async fn get_circles_returns_empty_initially() {
        let (manager, _keys, _dir) = create_test_manager();
        assert!(manager.get_circles().unwrap().is_empty());
    }

    #[tokio::test]
    async fn get_visible_circles_returns_empty_initially() {
        let (manager, _keys, _dir) = create_test_manager();
        assert!(manager.get_visible_circles().unwrap().is_empty());
    }

    #[test]
    fn get_pending_invitations_returns_empty_initially() {
        let (manager, _keys, _dir) = create_test_manager();
        assert!(manager.get_pending_invitations().unwrap().is_empty());
    }

    #[tokio::test]
    async fn pending_invitation_reports_the_seal_authenticated_inviter() {
        // FE-2 regression pin: a processed-but-unaccepted welcome must surface
        // the ONE identity a pre-join peel proves — the NIP-59 seal author —
        // through BOTH the process return and the pending list. It must surface
        // nothing else: the roster is inside the still-encrypted Welcome, so a
        // member count here could only ever have been a fabricated constant.
        let relays = vec!["wss://relay.test.com".to_string()];
        let alice_dir = TempDir::new().unwrap();
        let alice_keys = Keys::generate();
        let alice = CircleManager::new_unencrypted(alice_dir.path(), &alice_keys).unwrap();
        let bob_dir = TempDir::new().unwrap();
        let bob_keys = Keys::generate();
        let bob = CircleManager::new_unencrypted(bob_dir.path(), &bob_keys).unwrap();
        let bob_kp_event = make_kp_event(&bob, &bob_keys, &relays).await;
        let bob_member = MemberKeyPackage {
            key_package_event: bob_kp_event,
            inbox_relays: relays.clone(),
            nip65_relays: vec![],
            nip65_write_relays: vec![],
        };
        let config = CircleConfig::new("Test Circle").with_relays(relays.clone());
        let creation = alice
            .create_circle(&alice_keys, vec![bob_member], &config)
            .await
            .expect("create circle");
        let welcome = creation.welcome_events.first().expect("one welcome");

        let processed = bob
            .process_gift_wrapped_invitation(&bob_keys, &welcome.event)
            .await
            .expect("bob holds welcome");
        assert_eq!(processed.inviter_pubkey, alice_keys.public_key().to_hex());

        let pending = bob.get_pending_invitations().unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(
            pending[0].inviter_pubkey,
            alice_keys.public_key().to_hex(),
            "the pending list must preserve the seal-authenticated inviter"
        );
    }

    #[test]
    fn get_all_contacts_returns_empty_initially() {
        let (manager, _keys, _dir) = create_test_manager();
        assert!(manager.get_all_contacts().unwrap().is_empty());
    }

    // ── Contacts (local-only, sync) ──────────────────────────────────────────

    #[test]
    fn set_and_get_contact() {
        let (manager, _keys, _dir) = create_test_manager();
        let pk = Keys::generate().public_key().to_hex();
        let contact = manager
            .set_contact(&pk, Some("Alice"), Some("note"))
            .unwrap();
        assert_eq!(contact.display_name.as_deref(), Some("Alice"));
        let fetched = manager.get_contact(&pk).unwrap().unwrap();
        assert_eq!(fetched.display_name.as_deref(), Some("Alice"));
        assert_eq!(fetched.notes.as_deref(), Some("note"));
    }

    #[test]
    fn set_contact_updates_existing() {
        let (manager, _keys, _dir) = create_test_manager();
        let pk = Keys::generate().public_key().to_hex();
        let first = manager.set_contact(&pk, Some("Old"), None).unwrap();
        let second = manager.set_contact(&pk, Some("New"), None).unwrap();
        assert_eq!(second.display_name.as_deref(), Some("New"));
        assert_eq!(first.created_at, second.created_at, "created_at preserved");
    }

    #[test]
    fn delete_contact_removes_it() {
        let (manager, _keys, _dir) = create_test_manager();
        let pk = Keys::generate().public_key().to_hex();
        manager.set_contact(&pk, Some("X"), None).unwrap();
        manager.delete_contact(&pk).unwrap();
        assert!(manager.get_contact(&pk).unwrap().is_none());
    }

    #[test]
    fn get_contact_nonexistent_returns_none() {
        let (manager, _keys, _dir) = create_test_manager();
        let pk = Keys::generate().public_key().to_hex();
        assert!(manager.get_contact(&pk).unwrap().is_none());
    }

    #[tokio::test]
    async fn get_circle_nonexistent_returns_none() {
        let (manager, _keys, _dir) = create_test_manager();
        assert!(manager.get_circle(&random_group_id()).unwrap().is_none());
    }

    // ── Stored-data getters (storage-only, no live MLS group) ─────────────────

    #[tokio::test]
    async fn get_circles_with_stored_data() {
        let (manager, _keys, _dir) = create_test_manager();
        save_stored_circle(&manager, MembershipStatus::Accepted);
        let circles = manager.get_circles().unwrap();
        assert_eq!(circles.len(), 1);
        // A stored-only circle (no live MLS group) tolerates an empty roster.
        assert!(circles[0].members.is_empty());
    }

    #[tokio::test]
    async fn get_visible_circles_filters_declined() {
        let (manager, _keys, _dir) = create_test_manager();
        save_stored_circle(&manager, MembershipStatus::Accepted);
        save_stored_circle(&manager, MembershipStatus::Declined);
        assert_eq!(manager.get_circles().unwrap().len(), 2);
        assert_eq!(manager.get_visible_circles().unwrap().len(), 1);
    }

    // ── MIP-01 group-relay update (admin) + member convergence ───────────────

    #[tokio::test(flavor = "multi_thread")]
    async fn admin_relay_update_converges_admin_and_member() {
        let tp = setup_drivable_two_party_circle().await;
        let new_relays = vec![
            "wss://relay.test.com".to_string(),
            "wss://relay2.test.com".to_string(),
        ];
        let row_relays = |manager: &CircleManager| {
            manager
                .storage
                .get_circle(&tp.mls_group_id)
                .unwrap()
                .unwrap()
                .relays
        };

        tp.relay.on_publish(|_| Verdict::HangUp);
        let staged = tp
            .alice
            .update_circle_relays_driven(&tp.mls_group_id, &new_relays)
            .await
            .expect("admin must be allowed to update relays");
        assert_eq!(staged.status, EvolutionStatus::Unresolved, "premise");
        assert_eq!(
            row_relays(&tp.alice),
            tp.relays,
            "circle.relays must not change before the commit is confirmed"
        );

        tp.relay.on_publish(|_| Verdict::Keep);
        tp.alice_clocks.pass();
        let _drive = tp.alice.drive_foreground(1).await.expect("driven");
        let update = the_message_after(&tp.relay, 0);

        let expected = sorted_relays(&new_relays);
        assert_eq!(
            row_relays(&tp.alice),
            expected,
            "admin circle.relays must converge to the new set after confirm"
        );

        // The member (Bob) processes the commit through the real consumer path.
        let results = tp.bob_applies(&update).await;
        assert!(
            results
                .iter()
                .any(|r| matches!(r, LocationMessageResult::GroupUpdate { .. })),
            "a routing-component commit must surface as GroupUpdate, got {results:?}"
        );
        assert_eq!(
            row_relays(&tp.bob),
            expected,
            "member circle.relays must converge to the new set"
        );
    }

    #[tokio::test]
    async fn admin_relay_replacement_drops_old_relay_and_converges() {
        let tp = setup_two_party_circle().await;
        let new_relays = vec!["wss://relay2.test.com".to_string()];

        let update = tp
            .alice
            .update_relays_for_test(&tp.mls_group_id, &new_relays)
            .await
            .expect("admin replaces the relay set");

        let expected = sorted_relays(&new_relays);
        let dropped = "wss://relay.test.com".to_string();

        let alice_after = tp
            .alice
            .storage
            .get_circle(&tp.mls_group_id)
            .unwrap()
            .unwrap();
        assert_eq!(alice_after.relays, expected);
        assert!(!alice_after.relays.contains(&dropped));

        let results = tp.bob_applies(&update).await;
        assert!(results
            .iter()
            .any(|r| matches!(r, LocationMessageResult::GroupUpdate { .. })));
        let bob_after = tp
            .bob
            .storage
            .get_circle(&tp.mls_group_id)
            .unwrap()
            .unwrap();
        assert_eq!(bob_after.relays, expected);
        assert!(!bob_after.relays.contains(&dropped));
        assert_eq!(alice_after.relays, bob_after.relays);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn non_admin_relay_update_is_rejected_and_changes_nothing() {
        let tp = setup_two_party_circle().await;
        // Bob is a plain member — the engine enforces admin-only routing commits.
        let result = tp
            .bob
            .update_circle_relays_driven(&tp.mls_group_id, &["wss://relay2.test.com".to_string()])
            .await;
        assert!(
            matches!(result, Err(CircleError::Mls(_))),
            "the engine must reject a non-admin relay update"
        );
        assert!(messages(&tp.relay).is_empty(), "nothing was sent");
        let bob_circle = tp
            .bob
            .storage
            .get_circle(&tp.mls_group_id)
            .unwrap()
            .unwrap();
        assert_eq!(bob_circle.relays, tp.relays);
    }

    #[tokio::test]
    async fn update_circle_relays_rejects_empty_set() {
        let tp = setup_two_party_circle().await;
        assert!(matches!(
            tp.alice
                .update_circle_relays_driven(&tp.mls_group_id, &[])
                .await,
            Err(CircleError::InvalidData(_))
        ));
        let circle = tp
            .alice
            .storage
            .get_circle(&tp.mls_group_id)
            .unwrap()
            .unwrap();
        assert_eq!(circle.relays, tp.relays, "no commit staged on rejection");
    }

    #[tokio::test]
    async fn update_circle_relays_rejects_oversized_set() {
        let tp = setup_two_party_circle().await;
        let ledger = tp.alice.storage.list_contaminated_relays().unwrap();
        let many: Vec<String> = (0..17)
            .map(|i| format!("wss://relay{i}.test.com"))
            .collect();
        assert!(matches!(
            tp.alice
                .update_circle_relays_driven(&tp.mls_group_id, &many)
                .await,
            Err(CircleError::InvalidData(_))
        ));
        assert_eq!(
            tp.alice.storage.list_contaminated_relays().unwrap(),
            ledger,
            "a refused relay set was recorded as carrying group traffic",
        );
    }

    /// A relay set MDK's routing component would refuse — more than 16
    /// relays, or an entry too long to carry —
    /// is refused typed, before anything is recorded or staged; 16 is taken.
    #[tokio::test]
    async fn a_relay_set_the_engine_would_refuse_is_refused_typed_before_anything_is_recorded() {
        let tp = setup_two_party_circle().await;
        let ledger = tp.alice.storage.list_contaminated_relays().unwrap();
        let named = |count: usize| -> Vec<String> {
            (0..count)
                .map(|i| format!("wss://relay{i}.test.com"))
                .collect()
        };
        let long = vec![format!("wss://{}.test.com", "r".repeat(512))];
        for refused in [named(17), named(20), long] {
            assert!(
                matches!(
                    tp.alice
                        .update_circle_relays_driven(&tp.mls_group_id, &refused)
                        .await,
                    Err(CircleError::InvalidData(_))
                ),
                "a set the engine would refuse was not refused typed",
            );
            assert_eq!(
                tp.alice.storage.list_contaminated_relays().unwrap(),
                ledger,
                "a refused relay set was recorded as carrying group traffic",
            );
            assert!(
                settled(&tp.alice, &tp.mls_group_id) && messages(&tp.relay).is_empty(),
                "a refused relay set staged a commit",
            );
        }
        assert!(circle_relays(&named(16)).is_ok_and(|set| set.len() == 16));
    }

    /// One relay entry an admin might type: valid, upper-case and slashed,
    /// plaintext, another scheme, with credentials or a fragment, hostless,
    /// too long, a duplicate, or on a loopback, private or link-local host.
    fn relay_entry() -> impl proptest::strategy::Strategy<Value = String> {
        use proptest::prelude::*;
        prop_oneof![
            "[a-z]{1,8}".prop_map(|h| format!("wss://{h}.example.com")),
            "[a-z]{1,8}".prop_map(|h| format!("WSS://{h}.Example.com/")),
            "[a-z]{1,8}".prop_map(|h| format!("ws://{h}.example.com")),
            "[a-z]{1,8}".prop_map(|h| format!("https://{h}.example.com")),
            "[a-z]{1,8}".prop_map(|h| format!("wss://user:pw@{h}.example.com")),
            "[a-z]{1,8}".prop_map(|h| format!("wss://{h}.example.com/#frag")),
            Just("wss://".to_string()),
            Just(format!("wss://{}.example.com", "r".repeat(500))),
            Just("wss://dup.example.com".to_string()),
            "[a-z]{1,8}".prop_map(|h| format!("wss://{h}.localhost")),
            Just("wss://10.0.0.1".to_string()),
            Just("wss://[fe80::1]".to_string()),
        ]
    }

    proptest::proptest! {
        /// The circle's relay check accepts exactly what every entry's
        /// normalization, Haven's rule for a relay another client dials and
        /// MDK's routing component accept, and what it accepts round-trips
        /// MDK's codec (V17).
        #[test]
        fn routing_validation_matches_the_engine(
            entries in proptest::collection::vec(relay_entry(), 0..=24)
        ) {
            use cgka_traits::app_components::{
                decode_nostr_routing_v1, encode_nostr_routing_v1, NostrRoutingV1,
            };
            let normalized: Option<Vec<String>> = entries
                .iter()
                .map(|entry| super::super::storage_relay_prefs::normalize_url(entry).ok())
                .collect();
            let expected = normalized.and_then(|set| {
                let mut set = set;
                set.sort();
                set.dedup();
                (!set.is_empty()
                    && set.iter().all(|relay| crate::relay::foreign_relay_dialable(relay)))
                .then_some(set)
                .and_then(|set| NostrRoutingV1::new([7; 32], set).ok())
            });
            let got = circle_relays(&entries);
            proptest::prop_assert_eq!(got.is_ok(), expected.is_some());
            if let (Ok(set), Some(routing)) = (got, expected) {
                proptest::prop_assert_eq!(&set, &routing.relays);
                let decoded = decode_nostr_routing_v1(
                    &encode_nostr_routing_v1(&routing).expect("an accepted set encodes"),
                )
                .expect("an accepted set decodes");
                proptest::prop_assert_eq!(decoded.relays, set);
            }
        }
    }

    #[tokio::test]
    async fn update_circle_relays_rejects_plaintext_ws() {
        let tp = setup_two_party_circle().await;
        // Shares `normalize_url` with the user relay list, so the rejection is
        // the typed, user-presentable one rather than the opaque bucket.
        let err = tp
            .alice
            .update_circle_relays_driven(&tp.mls_group_id, &["ws://relay.test.com".to_string()])
            .await
            .expect_err("a plaintext ws:// circle relay must be rejected");
        assert!(
            matches!(
                err,
                CircleError::InvalidRelayInput(crate::circle::RelayInputRejection::PlaintextWs)
            ),
            "expected the plaintext-ws rejection, got {err:?}"
        );
    }

    #[tokio::test]
    async fn resync_is_idempotent_noop_when_already_converged() {
        let tp = setup_two_party_circle().await;
        let before = tp
            .alice
            .storage
            .get_circle(&tp.mls_group_id)
            .unwrap()
            .unwrap();
        tp.alice
            .resync_circle_relays_from_mdk(&tp.mls_group_id)
            .expect("resync");
        let after = tp
            .alice
            .storage
            .get_circle(&tp.mls_group_id)
            .unwrap()
            .unwrap();
        assert_eq!(before.relays, after.relays);
    }

    /// A circle whose routing changed keeps the relays it left as an address
    /// its traffic is fetched at — on the member that applied the change and
    /// on the admin that made it — for as long as an epoch that used them can
    /// still be fetched (the wider retained-history window), and no longer
    /// (`app-components/nostr-routing-v1.md` 56-62). The change here is of
    /// relays; a rotated routing id is kept the same way
    /// (`foreign_routing_entry_e2e`).
    #[tokio::test]
    async fn a_prior_routing_is_an_address_until_its_epochs_age_out() {
        let tp = setup_two_party_circle().await;
        let before = tp
            .alice
            .get_circle(&tp.mls_group_id)
            .unwrap()
            .unwrap()
            .circle
            .relays;
        let renamed = vec!["wss://renamed.relay-canary7d2a.example.com".to_string()];
        let update = tp
            .alice
            .update_relays_for_test(&tp.mls_group_id, &renamed)
            .await
            .expect("alice makes the relay change");
        tp.bob_applies(&update).await;
        let mut both = [before.clone(), renamed.clone()].concat();
        both.sort();
        for (who, member) in [("the admin", &tp.alice), ("the member", &tp.bob)] {
            assert_eq!(
                member.routing_addresses(&tp.mls_group_id, &renamed),
                both,
                "{who} does not fetch at the relays the circle left",
            );
        }
        for _ in 0..=routing_retained_epochs() {
            tp.alice_moves_the_epoch().await;
        }
        assert_eq!(
            tp.alice.routing_addresses(&tp.mls_group_id, &renamed),
            renamed,
            "a prior routing outlived the epochs that used it",
        );
    }

    /// A routing whose prior cannot be kept is not followed at all — the row
    /// never names a routing whose prior is lost — and that is said in a
    /// line that names no circle and no relay; once the store can keep it
    /// again, the next reconcile follows. A prior routing that cannot be
    /// read is said the same way, and the circle's current relays are still
    /// its address.
    #[tokio::test]
    async fn a_prior_routing_not_kept_or_read_is_said_without_an_identifier() {
        let tp = setup_two_party_circle().await;
        let schema: String = tp
            .alice
            .storage
            .conn()
            .lock()
            .unwrap()
            .query_row(
                "SELECT sql FROM sqlite_master WHERE name = 'routing_history'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let tamper = |sql: &str| {
            tp.alice
                .storage
                .conn()
                .lock()
                .unwrap()
                .execute_batch(sql)
                .unwrap();
        };
        tamper(
            "CREATE TRIGGER no_prior BEFORE INSERT ON routing_history \
             BEGIN SELECT RAISE(ABORT, 'refused'); END;",
        );
        let renamed = vec!["wss://renamed.relay-canary8f3b.example.com".to_string()];
        let relays_now = || {
            tp.alice
                .storage
                .get_circle(&tp.mls_group_id)
                .unwrap()
                .unwrap()
                .relays
        };
        let lines = Box::pin(crate::test_log::capture_log_lines(async {
            tp.alice
                .update_relays_for_test(&tp.mls_group_id, &renamed)
                .await
                .expect("alice changes the relays");
            tamper("DROP TABLE routing_history;");
            assert_eq!(
                tp.alice.routing_addresses(&tp.mls_group_id, &renamed),
                renamed,
            );
        }))
        .await;
        assert_ne!(
            relays_now(),
            renamed,
            "the row followed a routing whose prior was not kept",
        );
        for expected in [
            "a circle's row did not follow its routing",
            "a circle's prior routing was not read",
        ] {
            assert!(
                lines.iter().any(|line| line.contains(expected)),
                "a prior routing's failure was not said: {expected}",
            );
        }
        let mut needles = two_party_needles(&tp);
        needles.push("relay-canary8f3b".to_string());
        assert_no_identifier(&lines, &needles);

        tamper(&schema);
        tp.alice.reconcile_routing().await;
        assert_eq!(relays_now(), renamed, "the reconcile did not follow");
    }

    /// A resync that finds the circle's routing as its row has it writes
    /// nothing: a contamination ledger that cannot be written fails no
    /// reconcile of a circle that did not move.
    #[tokio::test]
    async fn a_resync_that_changes_nothing_writes_nothing() {
        let tp = setup_two_party_circle().await;
        tp.bob
            .storage
            .conn()
            .lock()
            .unwrap()
            .execute_batch("ALTER TABLE contaminated_relays RENAME TO contaminated_unwritable;")
            .unwrap();
        assert!(
            !tp.bob
                .resync_circle_relays_from_mdk(&tp.mls_group_id)
                .expect("a resync of an unmoved circle needs no write"),
            "an unmoved circle was followed",
        );
    }

    /// The routing reconcile's two lines name no circle, member or relay:
    /// one circle whose follow fails beside one that follows, and a store
    /// whose circles cannot be read at all.
    #[tokio::test]
    async fn the_routing_reconcile_says_what_failed_without_an_identifier() {
        let tp = setup_two_party_circle().await;
        // A row with no engine group behind it: its follow cannot be made.
        let stray = [0x5e; 32];
        tp.alice.keep_circle_row_for_test(stray);
        let mut needles = two_party_needles(&tp);
        needles.push(hex::encode(stray));

        let lines =
            crate::test_log::capture_log_lines(async { tp.alice.reconcile_routing().await }).await;
        assert!(
            lines
                .iter()
                .any(|line| line.contains("routing reconcile:") && line.contains("not followed")),
            "a reconcile with a circle it could not follow did not say so",
        );
        assert_no_identifier(&lines, &needles);

        tp.alice
            .storage
            .conn()
            .lock()
            .unwrap()
            .execute_batch("ALTER TABLE circles RENAME TO circles_unread;")
            .unwrap();
        let lines =
            crate::test_log::capture_log_lines(async { tp.alice.reconcile_routing().await }).await;
        assert!(
            lines
                .iter()
                .any(|line| line.contains("routing reconcile: the circles were not read")),
            "a reconcile that could not read the circles did not say so",
        );
        assert_no_identifier(&lines, &needles);
    }

    /// Alice's commit rotating the circle's routing id to `rotated`, as
    /// another client's admin would make it.
    async fn alice_rotates_to(tp: &TwoPartyCircle, rotated: [u8; 32]) -> Event {
        use crate::nostr::mls::types::{AppComponentData, SendIntent};
        use cgka_traits::app_components::{encode_nostr_routing_v1, NostrRoutingV1};
        let routing = NostrRoutingV1::new(rotated, tp.relays.clone()).unwrap();
        tp.alice_changes(SendIntent::UpdateAppComponents {
            group_id: tp.mls_group_id.clone(),
            updates: vec![AppComponentData {
                component_id: NOSTR_ROUTING_COMPONENT_ID,
                data: encode_nostr_routing_v1(&routing).unwrap(),
            }],
        })
        .await
    }

    /// A routing id a circle has used before is its own to move back to: the
    /// move is followed, and nothing holds the circle.
    #[tokio::test]
    async fn a_rotation_back_to_a_circles_own_prior_routing_id_is_followed_not_held() {
        let tp = setup_two_party_circle().await;
        for id in [[0x77; 32], tp.nostr_group_id] {
            let commit = alice_rotates_to(&tp, id).await;
            tp.bob_applies(&commit).await;
            assert_eq!(tp.bob.nostr_group_id_for(&tp.mls_group_id), Some(id));
        }
        let mut d = tp.bob.host().drive().await.expect("a hold");
        assert_eq!(
            tp.bob.publishing().send_held(&mut d, &tp.mls_group_id),
            SendHeld::Nothing
        );
    }

    /// A rotated id starts at the oldest instant the engine keeps, and, when
    /// one kept row does not decode, with no cursor at all: a start read from
    /// the rest could pass over what that row says is still to be asked for.
    #[tokio::test]
    async fn a_rotation_past_a_kept_row_that_does_not_decode_starts_the_new_id_cold() {
        let rotated = [0x77; 32];
        let stream = crate::relay::live_sync::processor::group_cursor_stream(&hex::encode(rotated));
        for unread in [false, true] {
            let tp = setup_two_party_circle().await;
            let store = tp.bob.host().store();
            let epoch = store.get_group(&tp.mls_group_id).expect("the circle").epoch;
            if unread {
                store
                    .put_message(&cgka_traits::message::MessageRecord {
                        id: MessageId::new(vec![3; 32]),
                        group_id: tp.mls_group_id.clone(),
                        epoch,
                        state: MessageState::Processed,
                        payload: b"not a payload".to_vec(),
                        deferred_peel: None,
                    })
                    .expect("the row is kept");
            }

            // The follow is asked by itself: whether the engine takes a
            // commit in beside such a row depends on the row's state.
            let followed =
                tp.bob
                    .follow_routing(&tp.mls_group_id, rotated, tp.relays.clone(), || Ok(epoch.0));
            assert!(followed.is_ok_and(|moved| moved), "premise: followed");
            let cursor = tp.bob.read_sync_cursor(&stream).expect("read");
            assert_eq!(cursor.is_none(), unread, "with an unread row: {unread}");
        }
    }

    /// A store that cannot say whether a rotated id is another circle's is
    /// answered as an error: nothing is followed, no collision is claimed in
    /// a line, the rotated circle IS held, and once the store answers again,
    /// naming no other circle by the id, the next reconcile follows and the
    /// hold ends.
    #[tokio::test]
    async fn a_store_that_cannot_say_whether_an_id_is_taken_follows_nothing_and_holds_the_circle() {
        let tp = setup_two_party_circle().await;
        let schema: String = tp
            .bob
            .storage
            .conn()
            .lock()
            .unwrap()
            .query_row(
                "SELECT sql FROM sqlite_master WHERE name = 'routing_history'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        tp.bob
            .storage
            .conn()
            .lock()
            .unwrap()
            .execute_batch("DROP TABLE routing_history;")
            .unwrap();
        let rotated = [0x6Bu8; 32];
        let commit = alice_rotates_to(&tp, rotated).await;
        let lines = Box::pin(crate::test_log::capture_log_lines(async {
            tp.bob_applies(&commit).await;
        }))
        .await;
        let row_id = || {
            tp.bob
                .storage
                .get_circle(&tp.mls_group_id)
                .unwrap()
                .unwrap()
                .nostr_group_id
        };
        assert_eq!(
            row_id(),
            tp.nostr_group_id,
            "a rotation was followed unread"
        );
        assert!(
            lines
                .iter()
                .any(|line| line.contains("a circle's row did not follow its routing"))
                && !lines
                    .iter()
                    .any(|line| line.contains("onto one another circle holds")),
            "a store error was not said, or was said as a collision",
        );
        let held = || async {
            let mut rx = tp
                .bob
                .host()
                .receive(DriveMode::Full)
                .await
                .expect("a hold");
            tp.bob.publishing().send_held(&mut rx, &tp.mls_group_id)
                == crate::relay::fanout::SendHeld::RoutingCollision
        };
        assert!(
            held().await,
            "a routing id MDK gave the circle that the store could not check left it sharing",
        );
        let mut needles = two_party_needles(&tp);
        needles.push(hex::encode(rotated));
        assert_no_identifier(&lines, &needles);

        tp.bob
            .storage
            .conn()
            .lock()
            .unwrap()
            .execute_batch(&schema)
            .unwrap();
        tp.bob.reconcile_routing().await;
        assert_eq!(row_id(), rotated, "the reconcile did not follow");
        assert!(
            !held().await,
            "a circle that shares its routing id with no other stayed held"
        );
    }

    /// A member learns an admin's relay change from the commit, and the fold
    /// that applied it writes the circle's row. When that write fails the
    /// commit stands, the fold goes on, and one line says so — naming no
    /// circle and no relay.
    #[tokio::test]
    async fn a_relay_resync_that_fails_in_the_fold_is_said_without_an_identifier() {
        let tp = setup_two_party_circle().await;
        let renamed = vec!["wss://renamed.relay-canary5e1c.example.com".to_string()];
        let update = tp
            .alice
            .update_relays_for_test(&tp.mls_group_id, &renamed)
            .await
            .expect("alice stages the relay change");
        tp.bob
            .storage
            .conn()
            .lock()
            .unwrap()
            .execute_batch(
                "CREATE TRIGGER test_circle_update_fault BEFORE UPDATE ON circles
                 BEGIN SELECT RAISE(ABORT, 'injected'); END;",
            )
            .unwrap();

        let lines = Box::pin(crate::test_log::capture_log_lines(async {
            tp.bob_applies(&update).await;
        }))
        .await;

        assert!(
            lines
                .iter()
                .any(|line| line.contains("a circle's row did not follow its routing")),
            "a circle row that could not follow its commit was not reported"
        );
        let mut needles = two_party_needles(&tp);
        needles.push("relay-canary5e1c".to_string());
        assert_no_identifier(&lines, &needles);
        assert_eq!(
            tp.bob
                .host()
                .read_groups(|groups| groups.group_routing(&tp.mls_group_id))
                .unwrap()
                .1,
            renamed,
            "premise: the engine holds the new list"
        );
        assert_eq!(
            tp.bob
                .storage
                .get_circle(&tp.mls_group_id)
                .unwrap()
                .unwrap()
                .relays,
            tp.relays,
            "premise: the row could not follow"
        );
    }

    // ── Leave planning + local teardown ──────────────────────────────────────

    #[tokio::test]
    async fn plan_leave_non_admin_member_returns_non_admin() {
        let tp = setup_two_party_circle().await;
        let plan = tp
            .bob
            .plan_leave(&tp.mls_group_id, &tp.bob_keys.public_key())
            .expect("plan_leave for non-admin");
        assert!(matches!(plan, LeavePlan::NonAdmin));
    }

    #[tokio::test]
    async fn plan_leave_sole_admin_with_member_returns_handoff() {
        let tp = setup_two_party_circle().await;
        let plan = tp
            .alice
            .plan_leave(&tp.mls_group_id, &tp.alice_keys.public_key())
            .expect("plan_leave for sole admin");
        let LeavePlan::AdminHandoff { successor } = plan else {
            panic!("expected AdminHandoff, got {plan:?}");
        };
        assert_eq!(successor, tp.bob_keys.public_key());
    }

    #[tokio::test]
    async fn plan_leave_nonexistent_group_returns_orphan() {
        let (manager, _keys, _dir) = create_test_manager();
        let self_pk = Keys::generate().public_key();
        let plan = manager
            .plan_leave(&GroupId::from_slice(&[0u8; 32]), &self_pk)
            .expect("plan_leave should succeed for missing group");
        assert!(matches!(plan, LeavePlan::OrphanLocalOnly));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn admin_handoff_end_to_end() {
        // The full `LeavePlan::AdminHandoff` sequence: promote Bob, self-demote
        // Alice, then leave. Each step is read on BOTH sides, so a commit that
        // Alice applies locally but that Bob cannot take in would fail here.
        let tp = setup_two_party_circle().await;
        let group = &tp.mls_group_id;
        let alice_pk = tp.alice_keys.public_key().to_bytes();
        let bob_pk = tp.bob_keys.public_key().to_bytes();
        assert_eq!(
            admins_of(&tp.alice, group),
            vec![alice_pk],
            "the creator starts as the sole admin"
        );

        // Step 1 — promote Bob. The policy is additive: Alice stays an admin so
        // the group is never admin-less at an intermediate epoch.
        let promoted = tp
            .alice
            .admin_handoff_driven(group, &tp.bob_keys.public_key())
            .await
            .expect("promote successor");
        assert_eq!(promoted.status, EvolutionStatus::Confirmed);
        tp.bob_applies(&the_message_after(&tp.relay, 0)).await;
        let mut both = vec![alice_pk, bob_pk];
        both.sort_unstable();
        for (who, manager) in [("alice", &tp.alice), ("bob", &tp.bob)] {
            assert_eq!(
                admins_of(manager, group),
                both,
                "{who} must see BOTH admins after promote"
            );
        }

        // Step 2 — Alice demotes herself, leaving Bob as sole admin.
        tp.rerouted();
        let demoted = tp
            .alice
            .self_demote_driven(group)
            .await
            .expect("self demote");
        assert_eq!(demoted.status, EvolutionStatus::Confirmed);
        tp.bob_applies(&the_message_after(&tp.relay, 1)).await;
        for (who, manager) in [("alice", &tp.alice), ("bob", &tp.bob)] {
            assert_eq!(
                admins_of(manager, group),
                vec![bob_pk],
                "{who} must see Bob as the sole admin after Alice's self-demote"
            );
        }

        // Step 3 — a sole admin's leave is refused; the hand-over cleared
        // that, which is what this proposal proves.
        tp.alice
            .propose_leave(group)
            .await
            .expect("a demoted admin may leave")
            .expect("a first leave in this epoch proposes");
    }

    #[tokio::test]
    async fn propose_self_demote_by_sole_admin_is_rejected() {
        // The group must never be left admin-less: demoting without first
        // promoting a successor fails closed rather than emitting an empty
        // admin policy (which would brick every future membership commit).
        let tp = setup_two_party_circle().await;
        let err = tp
            .alice
            .self_demote_driven(&tp.mls_group_id)
            .await
            .expect_err("the last admin must not be able to demote herself");
        assert!(matches!(err, CircleError::AdminSelfDemoteRequired));
        assert!(
            !err.to_string()
                .to_lowercase()
                .contains(&hex::encode(tp.mls_group_id.as_slice())),
            "the last-admin error must not embed the MLS group id"
        );
        // The admin set is untouched — the rejection is a no-op, not a partial
        // apply that leaves the group in a half-demoted state.
        assert_eq!(
            admins_of(&tp.alice, &tp.mls_group_id),
            vec![tp.alice_keys.public_key().to_bytes()],
        );
    }

    // ── Epoch-rotation repair (Unit E / C4) ──────────────────────────────────

    /// A clock far enough past every rotation window for gates 3, 4 and 6 to be
    /// open on a circle whose rows were written "now".
    fn past_every_rotation_window() -> u64 {
        now_secs() + crate::circle::rotation::ROTATION_MIN_EPOCH_AGE_SECS + 3_600
    }

    /// The `nostr_group_id` of an in-flight `EpochChanged` observation.
    fn rotation_state(
        manager: &CircleManager,
        ngid: &[u8; 32],
    ) -> crate::circle::CircleRotationState {
        manager
            .storage
            .circle_rotation_state(ngid)
            .expect("rotation state")
    }

    /// `manager`'s circle repaired, by the pass MDK makes when the repair
    /// falls due: the commit as the relay was sent it.
    async fn repaired(tp: &TwoPartyCircle, manager: &CircleManager) -> Event {
        let asked = manager
            .repair_epoch_rotation(&tp.mls_group_id, past_every_rotation_window())
            .await
            .expect("asked");
        assert_eq!(asked, RepairOutcome::Scheduled, "premise: a quiet circle");
        repair_falls_due(tp, manager).await
    }

    /// The repair MDK holds for the circle made in one foreground drive: the
    /// commit as the relay was sent it.
    async fn repair_falls_due(tp: &TwoPartyCircle, manager: &CircleManager) -> Event {
        tp.rerouted();
        let before = messages(&tp.relay).len();
        due(manager, &tp.mls_group_id);
        driven(manager).await;
        the_message_after(&tp.relay, before)
    }

    async fn driven(manager: &CircleManager) {
        let _drive = manager
            .drive_foreground(now_secs() * 1_000)
            .await
            .expect("driven");
    }

    /// Past the quiet window and the jitter MDK gives what it owes `group`.
    fn due(manager: &CircleManager, group: &GroupId) {
        let store = manager.host().store();
        for mut owed in obligations(manager, group) {
            owed.phase = MaintenancePhase::Jitter;
            owed.not_before = Some(cgka_traits::Timestamp(0));
            store.put_maintenance_obligation(&owed).expect("planted");
        }
        manager.host().mark_caught_up(group);
    }

    fn obligations(
        manager: &CircleManager,
        group: &GroupId,
    ) -> Vec<cgka_traits::maintenance::MaintenanceObligation> {
        manager
            .host()
            .store()
            .list_maintenance_obligations_for_group(group)
            .expect("listed")
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_member_repairs_a_quiet_circle_and_the_peer_applies_the_commit() {
        let tp = setup_drivable_two_party_circle().await;
        let before = epoch_of(&tp.alice, &tp.mls_group_id);

        let commit = repaired(&tp, &tp.alice).await;
        tp.bob_applies(&commit).await;

        for (who, mgr) in [("alice", &tp.alice), ("bob", &tp.bob)] {
            assert_eq!(
                epoch_of(mgr, &tp.mls_group_id),
                before + 1,
                "{who} must have applied the rotation"
            );
        }
        // A self-update changes this device's leaf alone, so the admin set is
        // unchanged — not a membership or permission change.
        assert_eq!(
            admins_of(&tp.bob, &tp.mls_group_id),
            vec![tp.alice_keys.public_key().to_bytes()],
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_repair_no_relay_acked_applies_nothing_and_leaves_the_circle_sending() {
        // Publish-before-apply (Rule 13) on the rotation path. A commit that
        // every relay refused must roll back to the SAME epoch — otherwise the
        // author is a branch ahead of every peer — and the circle must still
        // be able to send afterwards.
        let tp = setup_drivable_two_party_circle().await;
        let before = epoch_of(&tp.alice, &tp.mls_group_id);
        let asked = tp
            .alice
            .repair_epoch_rotation(&tp.mls_group_id, past_every_rotation_window())
            .await
            .expect("asked");
        assert_eq!(asked, RepairOutcome::Scheduled, "premise");

        tp.relay
            .on_publish(|_| Verdict::Refuse("blocked: not now".to_owned()));
        let offered = tp.relay.offers();
        due(&tp.alice, &tp.mls_group_id);
        driven(&tp.alice).await;
        assert!(
            tp.relay.offers() > offered && messages(&tp.relay).is_empty(),
            "premise: the relay was offered the rotation and refused it",
        );

        assert_eq!(
            epoch_of(&tp.alice, &tp.mls_group_id),
            before,
            "a rotation no relay acked must leave the epoch exactly where it was"
        );
        assert_eq!(
            epoch_of(&tp.bob, &tp.mls_group_id),
            before,
            "control: the peer never saw the commit, so it cannot have moved either"
        );

        // The circle still SENDS — a rolled-back rotation must not leave the
        // group pinned in `PendingPublish`, where every later send would fail.
        assert!(settled(&tp.alice, &tp.mls_group_id));
        tp.relay.on_publish(|_| Verdict::Keep);
        let (event, ngid, _relays) = tp
            .alice
            .seal_location_for_test(&tp.mls_group_id, &LocationMessage::new(51.5, -0.12))
            .await
            .expect("a rolled-back rotation must not gate the next location send");
        assert_eq!(ngid, tp.nostr_group_id);
        let results = tp
            .bob
            .ingest_for_test(&event)
            .await
            .expect("bob ingests the location");
        assert!(
            results
                .iter()
                .any(|r| matches!(r, LocationMessageResult::Location { .. })),
            "the peer must still decrypt what the author sends after a rolled-back repair"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_repair_emits_no_phantom_group_state_change_on_either_side() {
        // A self-update changes no membership, admin or group datum, so neither
        // the author nor the peer may synthesize a kind-1210 state-change row. A
        // phantom one would tell every member that something about the circle
        // changed when nothing did — a documentation-accuracy failure the user
        // reads directly.
        use crate::nostr::mls::types::SendIntent;
        let tp = setup_two_party_circle().await;

        // Author side: what MDK reports of the self-update a repair makes.
        let mut d = tp.alice.host().drive().await.expect("a hold");
        let made = d
            .send(SendIntent::SelfUpdate {
                group_id: tp.mls_group_id.clone(),
            })
            .await;
        drop(d);
        let Ok(Ok(author)) = made else {
            panic!("premise: the self-update is made");
        };
        assert!(
            !author
                .events
                .iter()
                .any(|e| matches!(e, GroupEvent::GroupStateChanged { .. })),
            "the author's confirm must emit no GroupStateChanged"
        );
        assert!(
            author
                .events
                .iter()
                .any(|e| matches!(e, GroupEvent::EpochChanged { .. })),
            "control: the confirm must still report the epoch change"
        );

        // Peer side: the ingest and the advance that applies the commit once
        // its convergence pass closes.
        let commit = the_message_after(&tp.relay, 0);
        let host = tp.bob.host();
        let mut rx = host.receive(DriveMode::FinishOnly).await.expect("a hold");
        let taken = crate::nostr::mls::ingest(
            &mut rx,
            host,
            tp.bob.receive_state(),
            &VerifiedEvent::from_pool(commit),
            cgka_traits::TransportDeliveryPlane::Group,
            false,
        )
        .await;
        drop(rx);
        let Ok(crate::nostr::mls::ScreenedIngest::Ingested(taken)) = taken else {
            panic!("the commit reached the engine");
        };
        let mut events = taken.effects.events;
        events.extend(advanced(&tp.bob, &tp.bob_clocks, &tp.mls_group_id).await);
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, GroupEvent::GroupStateChanged { .. })),
            "the peer's apply must emit no GroupStateChanged"
        );
        assert!(
            events
                .iter()
                .any(|e| matches!(e, GroupEvent::EpochChanged { .. })),
            "control: the peer must still report the epoch change"
        );
    }

    /// A proposal event whose content and `h` tag are recognisable, so a
    /// `Debug` that printed the wrapped event would be caught by the needles.
    const PROPOSAL_CONTENT: &str = "PROPOSAL-CIPHERTEXT-8f1c2d3e4a5b6c7d";
    const PROPOSAL_H_TAG: &str = "5e4d3c2b1a0f9e8d7c6b5a4938271605f4e3d2c1b0a99887766554433221100f";

    fn leaky_proposal() -> Event {
        let keys = Keys::generate();
        nostr::prelude::EventBuilder::new(nostr::prelude::Kind::Custom(445), PROPOSAL_CONTENT)
            .tag(nostr::prelude::Tag::custom("h", [PROPOSAL_H_TAG]))
            .finalize(&keys)
            .expect("sign the fixture proposal")
    }

    #[tokio::test]
    async fn decrypted_ingest_debug_redacts_the_fold_it_carries() {
        // The fold it carries holds a sender pubkey, the decrypted location
        // JSON and the MLS group id; only the magnitude may render, and
        // bucketed, because a result count is how many peers just moved.
        let sender = "3a2b1c0d9e8f7a6b5c4d3e2f1a0b9c8d7e6f5a4b3c2d1e0f9a8b7c6d5e4f3a2b";
        let ingest = DecryptedIngest {
            results: vec![LocationMessageResult::Location {
                sender_pubkey: sender.to_string(),
                content: r#"{"latitude":37.7749,"longitude":-122.4194}"#.to_string(),
                group_id: GroupId::from_slice(&[0x7A; 32]),
                epoch: 14,
            }],
            proposals: vec![leaky_proposal()],
        };
        crate::assert_debug_redacted!(
            &ingest,
            "DecryptedIngest",
            &[
                sender,
                "37.7749",
                "122.4194",
                &hex::encode([0x7Au8; 32]),
                PROPOSAL_CONTENT,
                PROPOSAL_H_TAG
            ]
        );
        assert_eq!(
            format!("{ingest:?}"),
            "DecryptedIngest { results: \"1\", proposals: \"1\" }"
        );
    }

    #[tokio::test]
    async fn a_circle_creations_debug_redacts_the_circle_and_its_invitee() {
        // It wraps the circle's row, whose routing id is every event's `h`
        // tag, and Welcomes that name the invitee.
        let relays = vec!["wss://relay.test.com".to_string()];
        let (manager, keys, _dir) = create_test_manager();
        let first = make_member_with_relays(relays.clone(), vec![]).await;
        let first_hex = first.key_package_event.pubkey.to_hex();
        let config = CircleConfig::new("Bramble Family").with_relays(relays);
        let creation: CircleCreationResult = manager
            .create_circle(&keys, vec![first], &config)
            .await
            .expect("create circle");
        let group_hex = hex::encode(creation.circle.nostr_group_id);
        let welcome_hex = creation.welcome_events[0].event.id.to_hex();
        let needles = [
            "Bramble Family",
            "wss://relay.test.com",
            first_hex.as_str(),
            group_hex.as_str(),
            welcome_hex.as_str(),
        ];
        crate::assert_debug_redacted!(&creation, "CircleCreationResult", &needles);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_non_admin_can_rotate() {
        // A self-update needs no admin (`protocol-core/group-setup.md` 92): a
        // stuck member repairs their own circle. Confirmed on the relay's
        // acknowledgement, applied by the admin, and both sides read each
        // other afterwards.
        let tp = setup_drivable_two_party_circle().await;
        let before = epoch_of(&tp.bob, &tp.mls_group_id);
        let leaf_rotated_at = || {
            tp.bob
                .host()
                .store()
                .group_maintenance(&tp.mls_group_id)
                .expect("read")
                .expect("a record")
                .last_own_leaf_rotation_at
        };
        let leaf_before = leaf_rotated_at();
        tp.bob_clocks.pass();

        let commit = repaired(&tp, &tp.bob).await;
        assert!(
            leaf_rotated_at() > leaf_before,
            "the repair is a self-update: it rotates the repairer's leaf",
        );
        tp.alice_applies(&commit).await;
        for (who, mgr) in [("alice", &tp.alice), ("bob", &tp.bob)] {
            assert_eq!(
                epoch_of(mgr, &tp.mls_group_id),
                before + 1,
                "{who} applied the repair",
            );
        }
        tp.rerouted();
        for (from, to, latitude) in [(&tp.bob, &tp.alice, 12.5), (&tp.alice, &tp.bob, 13.5)] {
            let (event, _, _) = from
                .seal_location_for_test(&tp.mls_group_id, &LocationMessage::new(latitude, 1.0))
                .await
                .expect("a seal after the repair");
            let results = to.ingest_for_test(&event).await.expect("ingest");
            assert!(
                results
                    .iter()
                    .any(|r| matches!(r, LocationMessageResult::Location { .. })),
                "each side reads the other after a non-admin's repair",
            );
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_group_with_a_commit_already_staged_declines_the_repair_as_busy() {
        // A second commit beside one still awaiting its relay would be two at
        // one epoch: the repair is declined, and nothing is scheduled.
        let tp = setup_drivable_two_party_circle().await;
        tp.relay.on_publish(|_| Verdict::HangUp);
        let handed = tp
            .alice
            .admin_handoff_driven(&tp.mls_group_id, &tp.bob_keys.public_key())
            .await
            .expect("asked");
        assert_eq!(
            handed.status,
            EvolutionStatus::Unresolved,
            "premise: a handoff commit no relay answered"
        );
        let owed = obligations(&tp.alice, &tp.mls_group_id).len();

        let asked = tp
            .alice
            .repair_epoch_rotation(&tp.mls_group_id, past_every_rotation_window())
            .await
            .expect("a busy group is a typed outcome, never an opaque MLS error");
        assert_eq!(
            asked,
            RepairOutcome::Deferred,
            "a group with a commit already staged must decline the repair as busy"
        );
        assert_eq!(
            obligations(&tp.alice, &tp.mls_group_id).len(),
            owed,
            "nothing was scheduled"
        );

        // Control, so the assertion above is attributable to the staged commit
        // and not to some other gate: once it lands, the very same call
        // succeeds.
        tp.relay.on_publish(|_| Verdict::Keep);
        tp.alice_clocks.pass();
        driven(&tp.alice).await;
        assert!(
            settled(&tp.alice, &tp.mls_group_id),
            "premise: the handoff landed"
        );
        let asked = tp
            .alice
            .repair_epoch_rotation(&tp.mls_group_id, past_every_rotation_window())
            .await
            .expect("asked");
        assert_eq!(asked, RepairOutcome::Scheduled);
    }

    #[tokio::test]
    async fn a_recent_rotation_record_declines_the_repair() {
        // Gate 6 on its own, with every other gate open: the rate limit must
        // hold even on a circle whose epoch-change observation is missing (a
        // circle repaired on another device, a storage row lost).
        let tp = setup_two_party_circle().await;
        let now = past_every_rotation_window();
        tp.alice
            .storage
            .note_rotation_confirmed(
                &tp.nostr_group_id,
                i64::try_from(now).expect("clock fits") * 1_000,
            )
            .expect("seed a rotation record");

        assert_eq!(
            tp.alice
                .repair_epoch_rotation(&tp.mls_group_id, now)
                .await
                .expect("outcome"),
            RepairOutcome::Skipped(SkipReason::RotatedRecently)
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_epoch_change_is_recorded_by_the_author_and_by_the_peer() {
        // The durable input gate 3 reads. Both sides must record it, because
        // either device may be the one holding the exhausted ratchet.
        let tp = setup_drivable_two_party_circle().await;
        assert_eq!(
            rotation_state(&tp.alice, &tp.nostr_group_id).last_epoch_change_seen_at_ms,
            None,
            "control: creating a circle is not an epoch CHANGE"
        );
        assert_eq!(
            rotation_state(&tp.bob, &tp.nostr_group_id).last_epoch_change_seen_at_ms,
            None,
        );

        let commit = repaired(&tp, &tp.alice).await;
        tp.bob_applies(&commit).await;

        assert!(
            rotation_state(&tp.alice, &tp.nostr_group_id)
                .last_epoch_change_seen_at_ms
                .is_some(),
            "the author records the epoch change its own confirm applied"
        );
        assert!(
            rotation_state(&tp.bob, &tp.nostr_group_id)
                .last_epoch_change_seen_at_ms
                .is_some(),
            "the peer records the epoch change it ingested"
        );

        // Gate 3 now declines a repair on the CURRENT clock, without needing the
        // rotation record: an epoch that just moved has fresh ratchets.
        assert_eq!(
            tp.alice
                .repair_epoch_rotation(&tp.mls_group_id, now_secs())
                .await
                .expect("outcome"),
            RepairOutcome::Skipped(SkipReason::RecentEpochChange)
        );
    }

    #[tokio::test]
    async fn a_decrypted_peer_location_is_the_inbound_traffic_the_gate_counts() {
        // The stamp is written from the RECEIVE funnel, on the engine's own
        // authenticated event batch — not from a bare "a kind-445 arrived", and
        // not from the delivery-health column, which is stamped by Dart only
        // after a location was decrypted AND persisted and is therefore
        // structurally absent on the very circles this repair exists to fix.
        let tp = setup_two_party_circle().await;
        assert_eq!(
            rotation_state(&tp.alice, &tp.nostr_group_id).last_inbound_event_at_ms,
            None,
            "control: nothing has been received yet"
        );

        let (event, _ngid, _relays) = tp
            .bob
            .seal_location_for_test(&tp.mls_group_id, &LocationMessage::new(48.85, 2.35))
            .await
            .expect("bob sends");
        tp.alice
            .ingest_for_test(&event)
            .await
            .expect("alice receives");

        let stamped = rotation_state(&tp.alice, &tp.nostr_group_id)
            .last_inbound_event_at_ms
            .expect("receiving a peer location must stamp the inbound observation");
        // And the gate reads it: a circle that just heard from a peer is not
        // quiescent, whatever the rotation windows say.
        let now = secs_from_ms(Some(stamped)).expect("a positive stamp");
        assert_eq!(
            tp.alice
                .repair_epoch_rotation(&tp.mls_group_id, now)
                .await
                .expect("outcome"),
            RepairOutcome::Skipped(SkipReason::RecentInboundTraffic)
        );
    }

    /// One `SelfUpdate` commit of Bob's, as the relay was sent it.
    async fn bob_self_update(tp: &TwoPartyCircle) -> Event {
        tp.rerouted();
        let before = messages(&tp.relay).len();
        let mut d = tp.bob.host().drive().await.expect("a hold");
        let made = d
            .send(crate::nostr::mls::types::SendIntent::SelfUpdate {
                group_id: tp.mls_group_id.clone(),
            })
            .await;
        drop(d);
        assert!(matches!(made, Ok(Ok(_))), "premise: bob self-updates");
        the_message_after(&tp.relay, before)
    }

    /// Alice — still the circle's sole admin — holding two commits of Bob's
    /// and having applied neither: the second is sealed one epoch above her
    /// tip, and the first is still within MDK's convergence window. Nothing is
    /// sent for the circle until both are applied ([`unblocked`]).
    async fn send_gated_sole_admin_circle() -> TwoPartyCircle {
        let tp = setup_drivable_two_party_circle().await;
        let behind = epoch_of(&tp.alice, &tp.mls_group_id);
        let first = bob_self_update(&tp).await;
        let second = bob_self_update(&tp).await;
        assert_eq!(
            epoch_of(&tp.bob, &tp.mls_group_id),
            behind + 2,
            "fixture: bob must be two commits ahead of the sole admin"
        );
        for commit in [&second, &first] {
            tp.alice.ingest_for_test(commit).await.expect("taken in");
        }
        assert_eq!(send_held(&tp).await, SendHeld::StoredInput, "fixture");
        tp.rerouted();
        tp
    }

    /// What holds a location of Alice's in a hold that may send.
    async fn send_held(tp: &TwoPartyCircle) -> SendHeld {
        let mut d = tp.alice.host().drive().await.expect("a hold");
        tp.alice.publishing().send_held(&mut d, &tp.mls_group_id)
    }

    /// Alice applies the commits she holds.
    async fn unblocked(tp: &TwoPartyCircle) {
        let ahead = epoch_of(&tp.bob, &tp.mls_group_id);
        for _ in 0..4 {
            advances(&tp.alice, &tp.alice_clocks, &tp.mls_group_id).await;
        }
        assert_eq!(
            epoch_of(&tp.alice, &tp.mls_group_id),
            ahead,
            "the circle converges on Bob's two commits and nothing else"
        );
        tp.rerouted();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_rotation_racing_a_departure_at_one_epoch_resolves_to_the_rotation() {
        // What closes the same-epoch race for a proposal that reached a peer
        // but not us is the engine. The repair is a commit at the epoch and
        // the departure only a proposal: the commit takes the epoch on every
        // replica, the proposal goes stale with it, and the departure is asked
        // again one epoch later. The cost is the one extra epoch, never a
        // fork.
        let tp = setup_drivable_two_party_circle().await;
        let start = epoch_of(&tp.alice, &tp.mls_group_id);

        // Alice repairs without having seen Bob's proposal; Bob departs at the
        // SAME source epoch, on a device that has not seen the rotation.
        let rotation = repaired(&tp, &tp.alice).await;
        let proposal = tp
            .bob
            .propose_leave(&tp.mls_group_id)
            .await
            .expect("bob proposes to leave")
            .expect("a first leave in this epoch proposes");

        tp.rerouted();
        tp.bob_applies(&rotation).await;
        tp.alice_applies(&proposal).await;

        assert_eq!(epoch_of(&tp.alice, &tp.mls_group_id), start + 1);
        assert_eq!(
            epoch_of(&tp.bob, &tp.mls_group_id),
            start + 1,
            "the peer must land on the rotation's epoch, not on a competing branch"
        );
        assert_departure_completes_one_epoch_later(&tp).await;
    }

    /// The second half of the race test: the losing departure is not dropped —
    /// Bob's leave is proposed again at the new epoch, and Alice commits that.
    async fn assert_departure_completes_one_epoch_later(tp: &TwoPartyCircle) {
        let bob_hex = tp.bob_keys.public_key().to_hex();
        // Bob's proposal was made at the OLD epoch, so the rotation superseded
        // it: nothing Alice can commit.
        tp.rerouted();
        let before = messages(&tp.relay).len();
        tp.alice_clocks.pass();
        driven(&tp.alice).await;
        assert_eq!(
            messages(&tp.relay).len(),
            before,
            "a proposal below the tip is superseded, not committable"
        );
        assert!(
            members_of(&tp.alice, &tp.mls_group_id).contains(&bob_hex),
            "control: bob is still a member at this point, so the assertion below is real"
        );

        tp.bob_clocks.pass();
        driven(&tp.bob).await;
        let again = the_message_after(&tp.relay, before);
        tp.alice_applies(&again).await;
        tp.alice_clocks.pass();
        driven(&tp.alice).await;
        assert_eq!(
            messages(&tp.relay).len(),
            before + 2,
            "alice commits the departure, on an ack"
        );
        assert!(
            !members_of(&tp.alice, &tp.mls_group_id).contains(&bob_hex),
            "the departure must complete one epoch later, never be dropped"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_repair_is_possible_again_once_the_departure_commits() {
        // The pending-proposal gate must CLEAR. A stored proposal row stops
        // counting when the group moves past the epoch it was made for. If that
        // ever stopped working, every circle that has ever had a departure
        // would become permanently unrepairable, and silently, because a skip
        // is indistinguishable from a healthy circle.
        let tp = setup_drivable_two_party_circle().await;
        let proposal = tp
            .bob
            .propose_leave(&tp.mls_group_id)
            .await
            .expect("bob proposes to leave")
            .expect("a first leave in this epoch proposes");
        tp.alice_applies(&proposal).await;
        assert_eq!(
            tp.alice
                .repair_epoch_rotation(&tp.mls_group_id, past_every_rotation_window())
                .await
                .expect("outcome"),
            RepairOutcome::Skipped(SkipReason::PendingProposal),
            "a circle owing an eviction must not also be repaired"
        );

        let before = messages(&tp.relay).len();
        tp.alice_clocks.pass();
        driven(&tp.alice).await;
        assert_eq!(
            messages(&tp.relay).len(),
            before + 1,
            "premise: the eviction lands"
        );
        assert_eq!(
            members_of(&tp.alice, &tp.mls_group_id),
            [tp.alice_keys.public_key().to_hex()],
            "premise: it is the eviction"
        );

        assert!(
            matches!(
                pending_proposal_in_window(tp.alice.host().store(), &tp.mls_group_id),
                Ok(false)
            ),
            "moving past the proposal's epoch must clear the gate"
        );
        assert_eq!(
            tp.alice
                .repair_epoch_rotation(&tp.mls_group_id, past_every_rotation_window())
                .await
                .expect("outcome"),
            RepairOutcome::Scheduled
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_future_epoch_proposal_still_gates_the_repair() {
        // The proposal bound is `source_epoch >= tip`, not `== tip`, and the
        // upper half matters: a proposal sealed ABOVE this device's tip becomes
        // committable the moment the device catches up, so narrowing the bound
        // to equality would let a repair race a departure the device is already
        // holding but has not yet caught up to.
        //
        // The row is a REAL one Bob's device stored, copied verbatim into a
        // device whose tip is below it.
        use cgka_traits::storage::MessageStorage as _;
        let tp = setup_two_party_circle().await;
        bob_self_update(&tp).await;
        let ahead = epoch_of(&tp.bob, &tp.mls_group_id);
        assert!(
            ahead > epoch_of(&tp.alice, &tp.mls_group_id),
            "fixture: bob must be ahead of alice, so his proposal is sealed above her tip"
        );
        let store = tp.alice.host().store();
        assert!(
            matches!(
                pending_proposal_in_window(store, &tp.mls_group_id),
                Ok(false)
            ),
            "control: nothing gates before the proposal is staged"
        );

        tp.bob
            .propose_leave(&tp.mls_group_id)
            .await
            .expect("bob proposes to leave at his own, higher epoch")
            .expect("a first leave in this epoch proposes");
        let mut row = tp
            .bob
            .host()
            .store()
            .list_messages(&tp.mls_group_id, EpochId(ahead))
            .expect("bob's rows")
            .into_iter()
            .find(|row| {
                StoredMessagePayload::decode(&row.payload)
                    .ok()
                    .as_ref()
                    .and_then(StoredMessagePayload::as_openmls_wire)
                    .and_then(|wire| project_mls_message(&wire.payload).ok())
                    .is_some_and(|message| {
                        message.kind == OpenMlsContentKind::Proposal
                            && message.source_epoch == Some(ahead)
                    })
            })
            .expect("bob's own proposal row at the higher epoch");
        row.state = MessageState::Created;
        store.put_message(&row).expect("stored");

        assert_eq!(
            tp.alice
                .repair_epoch_rotation(&tp.mls_group_id, past_every_rotation_window())
                .await
                .expect("outcome"),
            RepairOutcome::Skipped(SkipReason::PendingProposal),
            "a proposal above the tip is still committable once this device catches up"
        );
    }

    #[tokio::test]
    async fn the_pending_proposal_gate_survives_a_process_restart() {
        // The gate reads DURABLE storage, not the engine's in-memory
        // auto-commit schedule — which is exactly why it still holds after the
        // force-stop-and-relaunch that is the only lever a user actually has.
        let dir = TempDir::new().unwrap();
        let alice_keys = Keys::generate();
        let bob_dir = TempDir::new().unwrap();
        let bob_keys = Keys::generate();
        let relays = vec!["wss://relay.test.com".to_string()];

        let mls_group_id = {
            let alice = CircleManager::new_unencrypted(dir.path(), &alice_keys).unwrap();
            let bob = CircleManager::new_unencrypted(bob_dir.path(), &bob_keys).unwrap();
            let bob_kp_event = make_kp_event(&bob, &bob_keys, &relays).await;
            let creation = alice
                .create_circle(
                    &alice_keys,
                    vec![MemberKeyPackage {
                        key_package_event: bob_kp_event,
                        inbox_relays: relays.clone(),
                        nip65_relays: vec![],
                        nip65_write_relays: vec![],
                    }],
                    &CircleConfig::new("Restart Circle").with_relays(relays.clone()),
                )
                .await
                .expect("create");
            let welcome = creation.welcome_events.first().expect("one welcome");
            bob.process_gift_wrapped_invitation(&bob_keys, &welcome.event)
                .await
                .expect("bob holds welcome");
            bob.accept_invitation(&welcome.event.id)
                .await
                .expect("bob accepts");

            let gid = creation.circle.mls_group_id.clone();
            let proposal = bob
                .propose_leave(&gid)
                .await
                .expect("bob proposes to leave")
                .expect("a first leave in this epoch proposes");
            // The proposal is taken in by a hold that only finishes, so the
            // eviction it asks for is scheduled and not staged: exactly the
            // state a process killed mid-departure leaves.
            alice
                .ingest_for_test(&proposal)
                .await
                .expect("alice ingests the proposal");
            gid
        };

        // Both managers are dropped here: the session guard is released, every
        // in-memory schedule is gone, and only SQLCipher survives.
        let alice = CircleManager::new_unencrypted(dir.path(), &alice_keys)
            .expect("reopen the same database");
        assert_eq!(
            alice
                .repair_epoch_rotation(&mls_group_id, past_every_rotation_window())
                .await
                .expect("outcome"),
            RepairOutcome::Skipped(SkipReason::PendingProposal),
            "a stored proposal must still gate after a restart"
        );
    }

    #[tokio::test]
    async fn an_undecryptable_peer_message_does_not_hold_the_repair_shut() {
        // The inbound stamp is written from the engine's AUTHENTICATED event
        // batch rather than from "a kind-445 arrived": a circle that receives
        // a peer publish on every cadence tick and decrypts none of them is
        // one the repair exists to fix, so those must not stamp the gate.
        let tp = setup_two_party_circle().await;
        // A 445 for this circle that no member can decrypt: real routing, real
        // kind, ciphertext the engine cannot peel.
        let (real, _ngid, _relays) = tp
            .bob
            .seal_location_for_test(&tp.mls_group_id, &LocationMessage::new(1.0, 2.0))
            .await
            .expect("bob sends");
        let forged =
            nostr::prelude::EventBuilder::new(real.kind, "ZGVmaW5pdGVseSBub3QgY2lwaGVydGV4dA==")
                .tags(real.tags.clone())
                .finalize(&Keys::generate())
                .expect("sign the undecryptable event");
        let _ = tp.alice.ingest_for_test(&forged).await;

        assert_eq!(
            rotation_state(&tp.alice, &tp.nostr_group_id).last_inbound_event_at_ms,
            None,
            "an event the engine could not authenticate must not stamp the quiescence gate — \
             it is mintable by any observer of the circle's public `h` tag"
        );
        assert_eq!(
            tp.alice
                .repair_epoch_rotation(&tp.mls_group_id, past_every_rotation_window())
                .await
                .expect("outcome"),
            RepairOutcome::Scheduled
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_send_gated_repair_banks_no_rotation_however_often_it_is_tapped() {
        // A user tapping Repair on a stalled circle must not bank one epoch
        // bump per tap, all landing in a burst the moment the circle unblocks:
        // a deferred repair leaves nothing behind.
        let tp = send_gated_sole_admin_circle().await;
        let owed = obligations(&tp.alice, &tp.mls_group_id).len();
        for tap in 1..=5 {
            assert_eq!(
                tp.alice
                    .repair_epoch_rotation(&tp.mls_group_id, past_every_rotation_window())
                    .await
                    .expect("outcome"),
                RepairOutcome::Deferred,
                "tap {tap} must defer"
            );
            assert_eq!(
                obligations(&tp.alice, &tp.mls_group_id).len(),
                owed,
                "tap {tap} left a self-update banked"
            );
        }

        let before = messages(&tp.relay).len();
        unblocked(&tp).await;
        due(&tp.alice, &tp.mls_group_id);
        driven(&tp.alice).await;
        assert_eq!(
            messages(&tp.relay).len(),
            before,
            "unblocking a circle that was tapped five times must make no self-update"
        );

        // And the repair still works once, deliberately, afterwards.
        repaired(&tp, &tp.alice).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_location_queued_behind_the_send_gate_is_discarded_never_sent_later() {
        // A fix is ephemeral: one that cannot be sent now and was released when
        // the circle unblocks would publish a stale position — one per publish
        // cycle the circle was stalled for.
        use cgka_traits::storage::OutboundIntentStorage as _;
        let tp = send_gated_sole_admin_circle().await;
        let before = messages(&tp.relay).len();

        let answered = tp
            .alice
            .seal_location_driven(
                &tp.mls_group_id,
                &LocationMessage::new(48.85, 2.35),
                DriveMode::Full,
                0,
            )
            .await
            .expect("answered");
        assert!(
            matches!(
                answered.seal,
                crate::relay::fanout::LocationSeal::Deferred(SendHeld::StoredInput)
            ),
            "the gated send is deferred"
        );
        assert!(tp
            .alice
            .host()
            .store()
            .list_queued_outbound_intents(&tp.mls_group_id)
            .expect("read the queue")
            .is_empty());

        unblocked(&tp).await;
        driven(&tp.alice).await;
        assert_eq!(
            messages(&tp.relay).len(),
            before,
            "unblocking the circle must publish no location it held while stalled"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_send_gated_repair_leaves_a_queued_membership_change_alone() {
        // A real membership change parked behind the same send gate is durable
        // user intent: a repair that is deferred must leave it, and it is made
        // when the circle unblocks.
        let tp = send_gated_sole_admin_circle().await;
        queue_a_handoff(&tp).await;

        assert_eq!(
            tp.alice
                .repair_epoch_rotation(&tp.mls_group_id, past_every_rotation_window())
                .await
                .expect("outcome"),
            RepairOutcome::Deferred
        );
        assert_eq!(
            queued_handoffs(&tp),
            1,
            "the repair must not touch a queued membership change"
        );

        unblocked(&tp).await;
        driven(&tp.alice).await;
        assert_eq!(
            queued_handoffs(&tp),
            0,
            "the released handoff left the queue"
        );
        assert!(
            admins_of(&tp.alice, &tp.mls_group_id).contains(&tp.bob_keys.public_key().to_bytes()),
            "the queued handoff is made"
        );
    }

    /// Bob's promotion, queued on Alice's device as MDK queues a change it
    /// cannot make yet.
    async fn queue_a_handoff(tp: &TwoPartyCircle) {
        let payload = crate::nostr::mls::admin_policy_payload_for_test(&[
            tp.alice_keys.public_key().to_bytes(),
            tp.bob_keys.public_key().to_bytes(),
        ])
        .expect("payload");
        crate::nostr::mls::queue_admin_policy_intent_for_test(
            tp.alice.host(),
            &tp.mls_group_id,
            payload,
        )
        .await
        .expect("queue the intent");
    }

    fn queued_handoffs(tp: &TwoPartyCircle) -> usize {
        crate::nostr::mls::queued_admin_policy_payloads_for_test(tp.alice.host(), &tp.mls_group_id)
            .expect("read the queue")
            .len()
    }

    #[tokio::test]
    async fn propose_admin_handoff_rejects_a_non_member_successor() {
        // Admin is a capability over group state; granting it to someone with no
        // member leaf would create an admin nobody can remove and who holds no
        // ratchet position. The engine fail-closes and Haven surfaces it
        // redacted.
        let tp = setup_two_party_circle().await;
        let outsider = Keys::generate().public_key();
        let err = tp
            .alice
            .admin_handoff_driven(&tp.mls_group_id, &outsider)
            .await
            .expect_err("a non-member must not be promotable to admin");
        assert!(matches!(err, CircleError::Mls(_)));
        assert!(
            !err.to_string().to_lowercase().contains(&outsider.to_hex()),
            "the rejection must not echo the candidate's pubkey"
        );
        assert_eq!(
            admins_of(&tp.alice, &tp.mls_group_id),
            vec![tp.alice_keys.public_key().to_bytes()],
            "a rejected promotion must not change the admin set"
        );
    }

    #[tokio::test]
    async fn complete_leave_nonexistent_group_succeeds() {
        let (manager, _keys, _dir) = create_test_manager();
        let left = manager
            .leave_circle_driven(&GroupId::from_slice(&[0u8; 32]), now_secs() * 1_000)
            .await
            .expect("a leave should not fail when the row is missing");
        assert!(matches!(
            left.status,
            LeaveStatus::Completed | LeaveStatus::NotLeaving
        ));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn complete_leave_removes_circle_row() {
        let tp = setup_two_party_circle().await;
        let row = || tp.bob.storage.get_circle(&tp.mls_group_id).unwrap();
        assert!(row().is_some());
        left_for_good(&tp.bob, &tp.mls_group_id).await;
        assert!(row().is_none());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn complete_leave_purges_per_circle_sync_cursor() {
        let tp = setup_two_party_circle().await;
        let key = crate::relay::live_sync::processor::group_cursor_stream(&hex::encode(
            tp.nostr_group_id,
        ));
        tp.bob
            .advance_sync_cursor(&key, 1_700_000_000_000)
            .expect("advance cursor");
        assert!(tp.bob.read_sync_cursor(&key).unwrap().is_some());
        left_for_good(&tp.bob, &tp.mls_group_id).await;
        assert!(
            tp.bob.read_sync_cursor(&key).unwrap().is_none(),
            "the per-circle group cursor must be purged on leave (wipe-on-leave)"
        );
    }

    #[tokio::test]
    async fn propose_leave_by_non_admin_returns_proposal_event() {
        let tp = setup_two_party_circle().await;
        let ev = tp
            .bob
            .propose_leave(&tp.mls_group_id)
            .await
            .expect("non-admin bob can propose SelfRemove")
            .expect("a first leave in this epoch proposes");
        assert_eq!(ev.kind.as_u16(), 445);
    }

    #[tokio::test]
    async fn the_session_never_enrolls_a_group_in_periodic_rotation() {
        // MDK enrols every new group in periodic self-update by default
        // (`PeriodicMaintenancePolicy::EnabledForNewGroups`). Haven changes
        // keys on membership changes and explicit repair only, so neither the
        // founder's create nor the joiner's Welcome may put the circle on a
        // timer.
        let tp = setup_two_party_circle().await;
        for (who, manager) in [("the founder", &tp.alice), ("the joiner", &tp.bob)] {
            let record = manager
                .host()
                .store()
                .group_maintenance(&tp.mls_group_id)
                .expect("read the maintenance record")
                .expect("a record");
            assert!(
                !record.periodic_enrolled && record.next_periodic_rotation_at.is_none(),
                "{who}'s copy must not be enrolled in periodic rotation"
            );
        }
    }

    /// A background burst's location releases nothing the user queued: the
    /// change stays queued until a call that may make it. In the foreground
    /// it is made.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_bursts_deferred_send_repair_releases_no_queued_change() {
        for burst in [true, false] {
            let tp = setup_two_party_circle().await;
            queue_a_handoff(&tp).await;
            let mode = if burst {
                DriveMode::FinishOnly
            } else {
                DriveMode::Full
            };

            let _answered = tp
                .alice
                .seal_location_driven(&tp.mls_group_id, &LocationMessage::new(1.0, 2.0), mode, 0)
                .await
                .expect("answered");

            let bob_is_admin = admins_of(&tp.alice, &tp.mls_group_id)
                .contains(&tp.bob_keys.public_key().to_bytes());
            if burst {
                assert!(
                    queued_handoffs(&tp) == 1 && !bob_is_admin,
                    "a burst's location released a queued change",
                );
            } else {
                assert!(
                    queued_handoffs(&tp) == 0 && bob_is_admin,
                    "control: in the full mode the queued change is made",
                );
            }
        }
    }

    #[tokio::test]
    async fn a_second_leave_in_the_same_epoch_is_not_an_error() {
        // MDK answers a second leave in the epoch its proposal already covers
        // with the typed `LeaveAlreadyRequested`. It must read as "already
        // leaving, proceed" — an error here makes the leaver backstop and the
        // resumed-leave path throw on every retry, for ever.
        let tp = setup_two_party_circle().await;
        tp.bob
            .propose_leave(&tp.mls_group_id)
            .await
            .expect("non-admin bob can propose SelfRemove")
            .expect("a first leave in this epoch proposes");
        let again = tp
            .bob
            .propose_leave(&tp.mls_group_id)
            .await
            .expect("a second leave in the same epoch is not an error");
        assert!(
            again.is_none(),
            "nothing new is published: the first proposal already covers this epoch"
        );
    }

    #[tokio::test]
    async fn propose_leave_by_sole_admin_is_rejected() {
        let tp = setup_two_party_circle().await;
        // The leave itself, without the hand-over `leave_circle_driven` makes
        // first for a sole admin: the circle would be left with no admin, so
        // it is refused, nothing asked of MDK. The surfaced error must (a)
        // name the self-demote remediation and (b) never embed the group id.
        let mut d = tp.alice.host().drive().await.expect("a hold");
        let err = tp
            .alice
            .publishing()
            .leave(&mut d, &tp.mls_group_id, now_secs() * 1_000)
            .await
            .err()
            .expect("sole-admin proposeLeave must be rejected");
        drop(d);
        assert!(
            messages(&tp.relay).is_empty(),
            "a refused leave proposes nothing"
        );
        // Asserted on the TYPED variant and on DISPLAY — what the FFI stringifies
        // for Dart. A payload would not do: `Mls`'s payload renders nowhere, so a
        // remediation hidden there never reaches the user (Rule 15).
        assert!(
            matches!(err, CircleError::AdminSelfDemoteRequired),
            "the admin gate must surface the typed self-demote variant, not {err:?}"
        );
        let surfaced = err.to_string().to_lowercase();
        assert!(
            surfaced.contains("self-demote"),
            "admin-gate error must name the self-demote remediation: {surfaced}"
        );
        assert!(
            !surfaced.contains(&hex::encode(tp.mls_group_id.as_slice())),
            "admin-gate error must not embed the MLS group id"
        );
    }

    // ── Member management ────────────────────────────────────────────────────

    #[tokio::test]
    async fn add_members_nonexistent_group_fails() {
        let (manager, _keys, _dir) = create_test_manager();
        let member = make_member_with_relays(vec!["wss://r.test".to_string()], vec![]).await;
        let res = manager
            .add_members_driven(&GroupId::from_slice(&[0u8; 32]), &[member])
            .await;
        assert!(res.is_err());
    }

    #[tokio::test]
    async fn remove_members_nonexistent_group_fails() {
        let (manager, _keys, _dir) = create_test_manager();
        let res = manager
            .remove_members_driven(
                &GroupId::from_slice(&[0u8; 32]),
                &[Keys::generate().public_key().to_hex()],
            )
            .await;
        assert!(res.is_err());
    }

    /// A `MessageReceived` carrying a Haven location rumor, as the engine emits
    /// it — the one shape a receive plane persists.
    fn location_event(group_id: &GroupId, sender_hex: &str, lat: f64, lon: f64) -> GroupEvent {
        let content = LocationMessage::new(lat, lon)
            .to_string()
            .expect("serialize");
        let rumor = serde_json::json!({
            "kind": crate::nostr::KIND_LOCATION_UPDATE,
            "content": content,
        });
        GroupEvent::MessageReceived {
            group_id: group_id.clone(),
            message_id: crate::nostr::mls::types::MessageId::new(vec![0x5A; 32]),
            sender: crate::nostr::mls::types::MemberId::new(
                hex::decode(sender_hex).expect("sender hex"),
            ),
            epoch: crate::nostr::mls::types::EpochId(1),
            payload: serde_json::to_vec(&rumor).expect("rumor bytes"),
            retention: None,
            encrypted_media_secret: None,
            sender_leaf_index: None,
            authority: None,
        }
    }

    #[tokio::test]
    async fn a_replayed_location_is_filtered_against_the_circles_current_roster() {
        // Haven's own second line behind the engine's sender attribution. A pin
        // for somebody the circle no longer holds is a location the user is
        // shown for a person who cannot see theirs — the asymmetry `remove` is
        // supposed to close (Rule 10).
        let tp = setup_two_party_circle().await;
        let bob_hex = tp.bob_keys.public_key().to_hex();
        let stranger_hex = "11".repeat(32);

        let mut rx = tp
            .alice
            .host()
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        let results = tp.alice.persist(
            &mut rx,
            &[
                location_event(&tp.mls_group_id, &bob_hex, 51.5, -0.12),
                location_event(&tp.mls_group_id, &stranger_hex, 48.85, 2.35),
            ],
        );
        drop(rx);

        // The SAME decision governs both halves. Filtering only the store would
        // hand the stranger's fix to a caller across the FFI, which writes it to
        // its own — the filter undone one layer up.
        let returned = |hex: &str| {
            results.iter().any(|r| {
                matches!(r, LocationMessageResult::Location { sender_pubkey, .. }
                    if sender_pubkey == hex)
            })
        };
        assert!(
            returned(&bob_hex),
            "precondition: a member of the circle IS returned"
        );
        assert!(
            !returned(&stranger_hex),
            "a sender the roster does not name is not handed to the caller either"
        );

        let rows = tp
            .alice
            .snapshot_last_known_for_circle(&tp.nostr_group_id, crate::util::unix_now_secs())
            .expect("snapshot");
        assert!(
            rows.iter().any(|r| r.sender_pubkey == bob_hex),
            "precondition: a member of the circle IS persisted, so the absence \
             below is the filter and not a dead helper"
        );
        assert!(
            !rows.iter().any(|r| r.sender_pubkey == stranger_hex),
            "a sender the circle's roster does not name gets no pin"
        );
    }

    #[tokio::test]
    async fn a_roster_read_failure_still_persists_the_replayed_location() {
        // Rule 12 outranks a transient read error: a roster this device cannot
        // read is not evidence that the sender left, and dropping a legitimate
        // offline backlog over it loses the fix permanently — the engine
        // delivers it exactly once. The display layer still gates.
        let tp = setup_two_party_circle().await;
        // A circle row whose MLS group the engine does not hold, so the roster
        // read genuinely FAILS rather than returning an empty roster.
        let unreadable = GroupId::from_slice(&[0xB1; 32]);
        let ngid = [0xB2u8; 32];
        tp.alice
            .storage
            .save_circle(&Circle {
                mls_group_id: unreadable.clone(),
                nostr_group_id: ngid,
                display_name: "Unreadable".to_string(),
                circle_type: CircleType::LocationSharing,
                relays: vec!["wss://relay.test.com".to_string()],
                created_at: 0,
                updated_at: 0,
            })
            .expect("save the circle row");
        assert!(
            tp.alice.get_members(&unreadable).is_err(),
            "precondition: the roster read really does fail for this group"
        );

        let bob_hex = tp.bob_keys.public_key().to_hex();
        let mut rx = tp
            .alice
            .host()
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        let results = tp.alice.persist(
            &mut rx,
            &[location_event(&unreadable, &bob_hex, 35.68, 139.69)],
        );
        drop(rx);

        let rows = tp
            .alice
            .snapshot_last_known_for_circle(&ngid, crate::util::unix_now_secs())
            .expect("snapshot");
        assert!(
            rows.iter().any(|r| r.sender_pubkey == bob_hex),
            "a failed roster read must fail OPEN"
        );
        assert!(
            results.iter().any(|r| {
                matches!(r, LocationMessageResult::Location { sender_pubkey, .. }
                    if *sender_pubkey == bob_hex)
            }),
            "and fail open on BOTH halves: a read error must not silently stop \
             the fix reaching the caller either"
        );
    }

    #[tokio::test]
    async fn get_members_nonexistent_group_fails() {
        let (manager, _keys, _dir) = create_test_manager();
        assert!(manager
            .get_members(&GroupId::from_slice(&[0u8; 32]))
            .is_err());
    }

    #[tokio::test]
    async fn get_members_returns_roster_with_admin_flag() {
        let tp = setup_two_party_circle().await;
        let members = tp.alice.get_members(&tp.mls_group_id).unwrap();
        assert_eq!(members.len(), 2, "alice + bob");
        let alice_hex = tp.alice_keys.public_key().to_hex();
        let bob_hex = tp.bob_keys.public_key().to_hex();
        let alice = members.iter().find(|m| m.pubkey == alice_hex).unwrap();
        let bob = members.iter().find(|m| m.pubkey == bob_hex).unwrap();
        assert!(alice.is_admin, "creator is admin");
        assert!(!bob.is_admin, "invitee is not admin");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn remove_members_flow_evicts_the_member() {
        let tp = setup_two_party_circle().await;
        let commit = tp.bob_removed().await;
        assert_eq!(commit.kind.as_u16(), 445);
        let members = tp.alice.get_members(&tp.mls_group_id).unwrap();
        assert!(
            members
                .iter()
                .all(|m| m.pubkey != tp.bob_keys.public_key().to_hex()),
            "bob must be gone from alice's roster after confirm"
        );
    }

    #[tokio::test]
    async fn add_members_with_welcomes_produces_one_welcome_per_member() {
        let tp = setup_two_party_circle().await;
        let carol = make_member_with_relays(vec!["wss://carol.test".to_string()], vec![]).await;
        let (commit, welcomes) = tp
            .alice
            .add_members_for_test(&tp.mls_group_id, &[carol])
            .await
            .expect("admin adds carol");
        assert_eq!(welcomes.len(), 1);
        assert_eq!(commit.kind.as_u16(), 445);
    }

    #[tokio::test]
    async fn add_members_with_welcomes_non_admin_rejected() {
        let tp = setup_two_party_circle().await;
        let carol = make_member_with_relays(vec!["wss://carol.test".to_string()], vec![]).await;
        let res = tp.bob.add_members_driven(&tp.mls_group_id, &[carol]).await;
        assert!(matches!(res, Err(CircleError::Mls(_))));
        assert!(messages(&tp.relay).is_empty(), "nothing was sent");
    }

    // ── Invitations (hold-before-ingest) ─────────────────────────────────────

    #[tokio::test]
    async fn accept_invitation_nonexistent_fails() {
        let (manager, _keys, _dir) = create_test_manager();
        let res = manager
            .accept_invitation(&EventId::from_byte_array([0; 32]))
            .await;
        assert!(matches!(res, Err(CircleError::NotFound(_))));
    }

    #[tokio::test]
    async fn decline_invitation_nonexistent_is_idempotent() {
        // Decline is a local drop + resolution sentinel; it never touches the
        // wire (Rule 10) and is idempotent even with nothing held.
        let (manager, _keys, _dir) = create_test_manager();
        manager
            .decline_invitation(&EventId::from_byte_array([0; 32]))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn accept_invitation_materializes_circle_and_membership() {
        // The setup already accepts Bob's welcome; assert the resulting state.
        let tp = setup_two_party_circle().await;
        let circle = tp
            .bob
            .get_circle(&tp.mls_group_id)
            .unwrap()
            .expect("bob has the circle after accepting");
        assert!(circle.membership.status.is_visible());
        assert_eq!(
            circle.membership.inviter_pubkey,
            Some(tp.alice_keys.public_key().to_hex())
        );
        assert!(tp.bob.get_pending_invitations().unwrap().is_empty());
    }

    #[tokio::test]
    async fn reprocess_accepted_invitation_returns_already_processed() {
        let dir = TempDir::new().unwrap();
        let alice_keys = Keys::generate();
        let alice = CircleManager::new_unencrypted(dir.path(), &alice_keys).unwrap();

        let bob_dir = TempDir::new().unwrap();
        let bob_keys = Keys::generate();
        let bob = CircleManager::new_unencrypted(bob_dir.path(), &bob_keys).unwrap();

        let relays = vec!["wss://relay.test.com".to_string()];
        let bob_kp = make_kp_event(&bob, &bob_keys, &relays).await;
        let member = MemberKeyPackage {
            key_package_event: bob_kp,
            inbox_relays: relays.clone(),
            nip65_relays: vec![],
            nip65_write_relays: vec![],
        };
        let config = CircleConfig::new("Dedup Circle").with_relays(relays.clone());
        let creation = alice
            .create_circle(&alice_keys, vec![member], &config)
            .await
            .unwrap();
        let welcome = &creation.welcome_events[0];

        bob.process_gift_wrapped_invitation(&bob_keys, &welcome.event)
            .await
            .unwrap();
        bob.accept_invitation(&welcome.event.id).await.unwrap();

        // A second hold attempt after acceptance is rejected by the dedup row.
        let re = bob
            .process_gift_wrapped_invitation(&bob_keys, &welcome.event)
            .await;
        assert!(matches!(re, Err(CircleError::AlreadyProcessed)));
    }

    // ── Location sharing ─────────────────────────────────────────────────────

    #[tokio::test]
    async fn seal_location_nonexistent_circle_fails() {
        let (manager, _keys, _dir) = create_test_manager();
        let loc = crate::location::LocationMessage::new(1.0, 2.0);
        let res = manager
            .seal_location_for_test(&GroupId::from_slice(&[0u8; 32]), &loc)
            .await;
        assert!(matches!(res, Err(CircleError::NotFound(_))));
    }

    #[tokio::test]
    async fn seal_location_returns_correct_metadata() {
        let tp = setup_two_party_circle().await;
        let loc = crate::location::LocationMessage::new(37.7, -122.4);
        let (event, nostr_group_id, relays) = tp
            .alice
            .seal_location_for_test(&tp.mls_group_id, &loc)
            .await
            .expect("encrypt");
        assert_eq!(event.kind.as_u16(), 445);
        assert_eq!(nostr_group_id, tp.nostr_group_id);
        assert_eq!(relays, tp.relays);
    }

    #[tokio::test]
    async fn seal_location_and_decrypt_roundtrip() {
        let tp = setup_two_party_circle().await;
        let loc = crate::location::LocationMessage::new(51.5, -0.12);
        let (event, _ngid, _relays) = tp
            .alice
            .seal_location_for_test(&tp.mls_group_id, &loc)
            .await
            .expect("alice encrypts");

        let results = tp.bob.ingest_for_test(&event).await.expect("bob decrypts");
        let (sender, content) = expect_location(&results);
        assert_eq!(sender, tp.alice_keys.public_key().to_hex());
        let decoded = crate::location::LocationMessage::from_string(content).expect("parse");
        assert!((decoded.latitude - 51.5).abs() < 1e-9);
        assert!((decoded.longitude - -0.12).abs() < 1e-9);
    }

    #[tokio::test]
    async fn decrypt_location_bidirectional() {
        let tp = setup_two_party_circle().await;
        let loc = crate::location::LocationMessage::new(10.0, 20.0);
        let (event, _n, _r) = tp
            .bob
            .seal_location_for_test(&tp.mls_group_id, &loc)
            .await
            .expect("bob encrypts");
        let results = tp
            .alice
            .ingest_for_test(&event)
            .await
            .expect("alice decrypts");
        let (sender, _content) = expect_location(&results);
        assert_eq!(sender, tp.bob_keys.public_key().to_hex());
    }

    #[tokio::test]
    async fn seal_location_inner_event_carries_no_group_identifier() {
        // Rule 4: a published kind:445 must carry the pseudonymous
        // nostr_group_id, never the real MLS GroupId.
        let tp = setup_two_party_circle().await;
        let loc = crate::location::LocationMessage::new(1.0, 2.0);
        let (event, nostr_group_id, _relays) = tp
            .alice
            .seal_location_for_test(&tp.mls_group_id, &loc)
            .await
            .expect("encrypt");

        let raw_mls_hex = hex::encode(tp.mls_group_id.as_slice());
        let nostr_hex = hex::encode(nostr_group_id);
        assert_ne!(raw_mls_hex, nostr_hex);
        let json = event.as_json();
        assert!(
            !json.contains(&raw_mls_hex),
            "the real MLS group id must never appear in a published 445"
        );
        assert!(
            json.contains(&nostr_hex),
            "the pseudonymous nostr_group_id should appear (in the h tag)"
        );
    }

    #[tokio::test]
    async fn seal_location_attaches_group_retention_expiration() {
        // Kind-445 APPLICATION messages carry a
        // NIP-40 `expiration` derived from the group's `message-retention.v1`
        // component — `inner_created_at + LOCATION_MESSAGE_RETENTION_SECS`,
        // and the outer created_at is bound to the inner one — so location
        // ciphertext cannot linger on relays indefinitely.
        let tp = setup_two_party_circle().await;
        let loc = crate::location::LocationMessage::new(10.0, 20.0);
        let (event, _n, _r) = tp
            .alice
            .seal_location_for_test(&tp.mls_group_id, &loc)
            .await
            .expect("encrypt");
        let expiration = expiration_of(&event)
            .expect("kind-445 location event must carry a NIP-40 expiration tag");
        assert_eq!(
            expiration,
            event.created_at.as_secs() + crate::location::ttl::LOCATION_MESSAGE_RETENTION_SECS,
            "expiration must equal created_at + the group retention window"
        );
    }

    #[tokio::test]
    async fn seal_location_publishes_neither_coordinate_nor_geohash() {
        // The WHOLE serialized 445 is searched — content and every tag — because
        // the falsification this guards is a coordinate, or the geohash derived
        // from one, reaching event content OR a tag. The geohash is the half a
        // content-only check misses: it is a lossy coordinate, not a coordinate.
        let tp = setup_two_party_circle().await;
        let loc = crate::location::LocationMessage::new(37.7749, -122.4194);
        let (event, _n, _r) = tp
            .alice
            .seal_location_for_test(&tp.mls_group_id, &loc)
            .await
            .expect("encrypt");

        // Anti-vacuity: the needles are the ones the sealed plaintext really
        // carries, so this cannot pass by searching for something absent.
        let plaintext = loc.to_string().expect("serialize");
        for needle in ["37.7749", "-122.4194", loc.geohash.as_str()] {
            assert!(
                plaintext.contains(needle),
                "the plaintext this path seals must contain '{needle}'"
            );
        }

        let json = event.as_json();
        for needle in ["37.7749", "-122.4194", loc.geohash.as_str()] {
            assert!(
                !json.contains(needle),
                "'{needle}' left the device in the clear: a 445 must carry the \
                 coordinate only as MLS ciphertext, never in content or a tag"
            );
        }
    }

    #[tokio::test]
    async fn evolution_commit_carries_no_expiration_tag() {
        // Commits/proposals are group HISTORY — a NIP-40 relay would stop
        // serving an expired commit and strand late joiners, so the engine
        // must never stamp them.
        let tp = setup_two_party_circle().await;
        let update = tp
            .alice
            .update_relays_for_test(&tp.mls_group_id, &["wss://relay3.test.com".to_string()])
            .await
            .expect("relay update");
        assert!(
            expiration_of(&update).is_none(),
            "an MLS evolution commit must not carry a NIP-40 expiration tag"
        );
    }

    /// The NIP-40 `expiration` tag is not a validity signal (Marmot
    /// `transports/nostr.md:190-192`): an authentic location whose tag has
    /// passed is decrypted and returned on the poll path like any other, and
    /// presentation judges its age on the MLS-authenticated inner timestamp.
    #[tokio::test]
    async fn expired_tag_does_not_block_ingest() {
        let tp = setup_two_party_circle().await;
        let loc = crate::location::LocationMessage::new(10.0, 20.0);
        let (event, _n, _r) = tp
            .bob
            .seal_location_for_test(&tp.mls_group_id, &loc)
            .await
            .expect("bob encrypts");
        // Precondition: the rewrite below only maps an Expiration tag that is
        // already there, so without one it is a silent no-op. Two independent
        // things supply the tag — the circle's 0x8005 component and the
        // send-side bound — so this pins the rewrite's input rather than either
        // supplier.
        assert!(
            expiration_of(&event).is_some(),
            "the source location 445 must carry an expiration for the rewrite to bite"
        );
        // The same ciphertext with its expiration an hour in the past,
        // re-signed by a throwaway key — the shape a replaying relay, or a
        // member stamping a past expiration, produces.
        let past = nostr::prelude::Timestamp::now().as_secs() - 3600;
        let tags: Vec<nostr::prelude::Tag> = event
            .tags
            .iter()
            .map(|t| {
                if t.as_slice()
                    .first()
                    .is_some_and(|name| name == "expiration")
                {
                    nostr::prelude::Tag::expiration(nostr::prelude::Timestamp::from(past))
                } else {
                    t.clone()
                }
            })
            .collect();
        let replayed = nostr::prelude::EventBuilder::new(event.kind, event.content.clone())
            .tags(tags)
            .finalize(&Keys::generate())
            .expect("re-sign the event");
        let results = tp
            .alice
            .ingest_for_test(&replayed)
            .await
            .expect("an expired kind-445 is ingested, not an error");
        let [LocationMessageResult::Location { sender_pubkey, .. }] = results.as_slice() else {
            panic!("the authentic location is returned, alone");
        };
        assert_eq!(*sender_pubkey, tp.bob_keys.public_key().to_hex());
    }

    // ── Joined circles whose creator declared a different retention ──────────
    //
    // The 0x8005 component is supplied at group CREATION, so a circle created by
    // a client other than a current Haven build carries whatever ITS creator
    // declared — including nothing at all, in which case the engine reports no
    // retention and stamps no NIP-40 `expiration` on this device's own
    // application 445s. Both halves of `privacyWhatOthersSeeDetailExpiry` invert
    // at once there: the four-minute claim goes false, AND an unstamped location
    // update reads as a membership change to any relay watching the circle's
    // `#h`. The send-side bound (`nostr::mls::RetentionBoundPeeler`) is what
    // keeps that off the wire; these tests drive it through the real join +
    // publish path, in both the undeclared and the shorter-than-Haven case.

    /// A circle created by a foreign party with a chosen `message-retention.v1`
    /// policy, joined by this device.
    struct JoinedForeignCircle {
        creator: CircleManager,
        _creator_dir: TempDir,
        joiner: CircleManager,
        _joiner_dir: TempDir,
        mls_group_id: GroupId,
        _relay: ScriptedRelay,
    }

    impl JoinedForeignCircle {
        /// The retention window the circle's group state declares on the
        /// joiner's device.
        fn declared(&self) -> Option<u64> {
            retention_of(&self.joiner, &self.mls_group_id)
        }
    }

    /// The retention window `group`'s state declares on this device.
    fn retention_of(manager: &CircleManager, group: &GroupId) -> Option<u64> {
        manager
            .host()
            .read_groups(|groups| groups.group_message_retention_secs(group))
            .expect("read the group's retention policy back")
    }

    async fn setup_joined_foreign_circle(retention_secs: Option<u64>) -> JoinedForeignCircle {
        let relays = vec!["wss://relay.test.com".to_string()];

        let creator_dir = TempDir::new().unwrap();
        let creator =
            CircleManager::new_unencrypted(creator_dir.path(), &Keys::generate()).unwrap();

        let joiner_dir = TempDir::new().unwrap();
        let joiner_keys = Keys::generate();
        let joiner = CircleManager::new_unencrypted(joiner_dir.path(), &joiner_keys).unwrap();
        let member = MemberKeyPackage {
            key_package_event: make_kp_event(&joiner, &joiner_keys, &relays).await,
            inbox_relays: relays.clone(),
            nip65_relays: vec![],
            nip65_write_relays: vec![],
        };

        let creation = creator
            .create_circle_declaring_retention(
                vec![member],
                &CircleConfig::new("Foreign Circle").with_relays(relays),
                retention_secs,
            )
            .await
            .expect("create a circle declaring the fixture's retention policy");
        let mls_group_id = creation.circle.mls_group_id.clone();
        let welcome_event = &creation.welcome_events.first().expect("one welcome").event;
        joiner
            .process_gift_wrapped_invitation(&joiner_keys, welcome_event)
            .await
            .expect("joiner holds welcome");
        joiner
            .accept_invitation(&welcome_event.id)
            .await
            .expect("joiner accepts welcome");
        let relay = ScriptedRelay::start();
        joiner.route_to(&mls_group_id, &relay).unwrap();

        JoinedForeignCircle {
            creator,
            _creator_dir: creator_dir,
            joiner,
            _joiner_dir: joiner_dir,
            mls_group_id,
            _relay: relay,
        }
    }

    /// Every tag name on an event, sorted — for asserting a tag set exactly.
    fn tag_names(event: &Event) -> Vec<String> {
        let mut names: Vec<String> = event
            .tags
            .iter()
            .filter_map(|t| t.as_slice().first().cloned())
            .collect();
        names.sort();
        names
    }

    fn expiration_of(event: &Event) -> Option<u64> {
        event.tags.iter().find_map(|t| match t.as_slice() {
            [name, secs, ..] if name == "expiration" => secs.parse().ok(),
            _ => None,
        })
    }

    /// The `h` routing value (the pseudonymous `nostr_group_id`, Rule 4).
    fn h_tag_of(event: &Event) -> Option<String> {
        event.tags.iter().find_map(|t| {
            let parts = t.as_slice();
            (parts.first().map(String::as_str) == Some("h"))
                .then(|| parts.get(1).cloned())
                .flatten()
        })
    }

    #[tokio::test]
    async fn a_locally_created_circle_declares_havens_retention_window_to_every_member() {
        // The other direction of the read-back, and the reason the `None` in the
        // joined-circle test below means something: a circle THIS device creates
        // really does carry the 0x8005 component, and the member who joined it
        // reads the same window back — so every member's client, not just this
        // one, stamps location 445s at Haven's window.
        let tp = setup_two_party_circle().await;
        for (who, manager) in [("creator", &tp.alice), ("joiner", &tp.bob)] {
            assert_eq!(
                retention_of(manager, &tp.mls_group_id),
                Some(crate::location::ttl::LOCATION_MESSAGE_RETENTION_SECS),
                "the {who}'s view of a Haven-created circle must declare the retention window"
            );
        }
    }

    #[tokio::test]
    async fn location_445_expires_even_in_a_circle_that_declares_no_retention() {
        let joined = setup_joined_foreign_circle(None).await;

        // Anti-vacuity, read from the very group state the send path consults:
        // this circle declares NO retention window, so upstream hands the wrap
        // boundary `None`, which means "stamp nothing". Without the send-side
        // bound the assertion below could not pass.
        assert_eq!(
            joined.declared(),
            None,
            "fixture must model a circle created without the 0x8005 component"
        );

        let loc = crate::location::LocationMessage::new(51.5, -0.12);
        let (event, _n, _r) = joined
            .joiner
            .seal_location_for_test(&joined.mls_group_id, &loc)
            .await
            .expect("encrypt");

        let expiration = expiration_of(&event).expect(
            "a location 445 published into a circle that declares no retention must STILL \
             carry a NIP-40 expiration: without one a relay may keep the ciphertext forever, \
             and the message reads as a membership change rather than a location update",
        );
        assert_eq!(
            expiration,
            event.created_at.as_secs() + crate::location::ttl::LOCATION_MESSAGE_RETENTION_SECS,
            "the expiry Haven asks for is its own window, measured from the event's created_at"
        );
    }

    #[tokio::test]
    async fn a_shorter_group_policy_reaches_the_wire_as_declared() {
        // The 0x8005 component is what governs every OTHER member's client, and
        // since the send-side bound now supplies an expiration unconditionally,
        // every tag-presence check — the wire journal's included — passes with
        // the component gone. This is the one observation that separates the
        // two: a window SHORTER than Haven's is honoured, so the number on the
        // wire can only have come from the group's declaration. Drop the
        // component from the send path and it reads 228 instead.
        //
        // Derived rather than literal so it stays shorter than Haven's window by
        // construction — a literal could quietly stop being the shorter one and
        // let the bound mask what this test exists to observe.
        let foreign_retention_secs = crate::location::ttl::LOCATION_MESSAGE_RETENTION_SECS / 2;
        let joined = setup_joined_foreign_circle(Some(foreign_retention_secs)).await;

        assert_eq!(
            joined.declared(),
            Some(foreign_retention_secs),
            "the joiner must read the foreign creator's declared window out of group state"
        );

        let loc = crate::location::LocationMessage::new(48.86, 2.35);
        let (event, _n, _r) = joined
            .joiner
            .seal_location_for_test(&joined.mls_group_id, &loc)
            .await
            .expect("encrypt");

        assert_eq!(
            expiration_of(&event),
            Some(event.created_at.as_secs() + foreign_retention_secs),
            "a circle's own narrower window must reach the wire as declared: widening it \
             would ask relays to hold this location longer than the circle asked, and \
             stamping Haven's constant instead would mean the component drives nothing"
        );
    }

    /// The whole promise of the circle-details expiry segment, in one
    /// assertion: the number the sheet shows is the number a relay reads off
    /// this device's own location 445.
    ///
    /// Run over the three states that diverge — a much shorter foreign window,
    /// no declaration at all, and a declaration longer than Haven's own — so a
    /// change that made the accessor report the DECLARATION instead of the
    /// effective value fails on two of the three.
    #[tokio::test]
    async fn the_expiry_the_sheet_shows_is_the_expiry_on_the_wire() {
        let havens_own = crate::location::ttl::LOCATION_MESSAGE_RETENTION_SECS;
        // Derived, not literal, so "much shorter" stays true by construction:
        // this is the case the segment exists for, where a creator's window has
        // relays dropping this device's location early, and long enough for a
        // send to end before it.
        let much_shorter = havens_own / 4;
        assert!(much_shorter > 0 && much_shorter < havens_own);

        for (declared, expected) in [
            (Some(much_shorter), much_shorter),
            (None, havens_own),
            (Some(86_400), havens_own),
        ] {
            let joined = setup_joined_foreign_circle(declared).await;

            let shown = joined
                .joiner
                .outgoing_location_expiry_secs(&joined.mls_group_id)
                .expect("the sheet's accessor must resolve for a joined circle");
            assert_eq!(
                shown, expected,
                "the sheet must show the window this device actually asks for, \
                 not the {declared:?} the group declares"
            );

            let loc = crate::location::LocationMessage::new(35.68, 139.69);
            let (event, _n, _r) = joined
                .joiner
                .seal_location_for_test(&joined.mls_group_id, &loc)
                .await
                .expect("encrypt");

            assert_eq!(
                expiration_of(&event),
                Some(event.created_at.as_secs() + shown),
                "the sheet would be lying about {declared:?}: a relay reads a different \
                 window off this device's own location message than the sheet displays"
            );
        }
    }

    #[tokio::test]
    async fn a_circle_with_no_live_mls_group_has_no_expiry_to_show() {
        // The degradation the subtitle depends on. `bounded_retention_secs`
        // answers "no declaration" with Haven's own window, so without the
        // group-existence check a legacy/orphaned circle would render "about
        // four minutes" for a circle that cannot send anything at all.
        let dir = TempDir::new().unwrap();
        let manager = CircleManager::new_unencrypted(dir.path(), &Keys::generate()).unwrap();

        let err = manager
            .outgoing_location_expiry_secs(&GroupId::from_slice(&[7u8; 32]))
            .expect_err("a circle with no live MLS group must not report a window");
        assert!(
            matches!(err, CircleError::NotFound(_)),
            "the missing group must surface as NotFound, not as a component read \
             failure: the caller hides the segment on either, but only one of them \
             says the circle has no group at all"
        );
    }

    #[tokio::test]
    async fn expiration_separates_location_from_control_and_no_other_tag_appears() {
        // The discriminator itself, over one circle: an application message
        // carries `h` + `expiration`, a control message carries `h` alone, and
        // neither carries anything else. Asserted in the joined circle because
        // that is where the group itself asks for no stamp on the application
        // half.
        let joined = setup_joined_foreign_circle(None).await;

        let loc = crate::location::LocationMessage::new(1.0, 2.0);
        let (app_event, _n, _r) = joined
            .joiner
            .seal_location_for_test(&joined.mls_group_id, &loc)
            .await
            .expect("encrypt");

        // The creator is the circle's admin, so its commit is a control message
        // over the SAME group state the application message was sealed under.
        let commit_event = joined
            .creator
            .update_relays_for_test(&joined.mls_group_id, &["wss://relay2.test.com".to_string()])
            .await
            .expect("relay update");

        assert_eq!(
            tag_names(&app_event),
            vec!["expiration".to_string(), "h".to_string()],
            "an application 445 carries the routing tag and the expiry request — nothing else"
        );
        assert_eq!(
            tag_names(&commit_event),
            vec!["h".to_string()],
            "a commit carries the routing tag alone: expiring group history would strand \
             every late joiner"
        );
        assert!(
            expiration_of(&commit_event).is_none(),
            "a commit must never be stamped"
        );
        let routing = h_tag_of(&app_event).expect("application 445 carries an h tag");
        assert_eq!(
            Some(&routing),
            h_tag_of(&commit_event).as_ref(),
            "both events must route to the same circle, or they are not comparable classes"
        );
    }

    /// Every kind of kind-445 a Haven circle puts on a relay, with its whole
    /// tag list: a location carries `h` and the retention-derived `expiration`
    /// (the circle's 0x8005 window, measured from the event's own
    /// `created_at`), a commit and a proposal carry `h` alone, each tag once
    /// and with one value. MDK's peeler rejects anything else.
    #[tokio::test]
    async fn emitted_445_tags_subset_of_h_expiration() {
        let tp = setup_two_party_circle().await;
        let routing = hex::encode(tp.nostr_group_id);
        let retention =
            retention_of(&tp.alice, &tp.mls_group_id).expect("a Haven circle declares 0x8005");

        let loc = crate::location::LocationMessage::new(10.0, 20.0);
        let (location, _n, _r) = tp
            .alice
            .seal_location_for_test(&tp.mls_group_id, &loc)
            .await
            .expect("encrypt");
        let commit = tp
            .alice
            .update_relays_for_test(&tp.mls_group_id, &["wss://relay3.test.com".to_string()])
            .await
            .expect("relay update");
        let proposal = tp
            .bob
            .propose_leave(&tp.mls_group_id)
            .await
            .expect("bob proposes to leave")
            .expect("a first leave in this epoch proposes");

        let h = vec!["h".to_string(), routing];
        let tags = |event: &Event| -> Vec<Vec<String>> {
            let mut tags: Vec<_> = event.tags.iter().map(|t| t.as_slice().to_vec()).collect();
            tags.sort();
            tags
        };
        assert_eq!(
            tags(&location),
            vec![
                vec![
                    "expiration".to_string(),
                    (location.created_at.as_secs() + retention).to_string()
                ],
                h.clone()
            ],
            "a location 445 carries exactly the expiry request and the routing tag"
        );
        for (what, event) in [("commit", &commit), ("proposal", &proposal)] {
            assert_eq!(event.kind, nostr::prelude::Kind::Custom(445));
            assert_eq!(
                tags(event),
                vec![h.clone()],
                "a {what} carries the routing tag alone"
            );
        }
    }

    #[tokio::test]
    async fn decrypt_relay_commit_surfaces_group_update() {
        let tp = setup_two_party_circle().await;
        let update = tp
            .alice
            .update_relays_for_test(&tp.mls_group_id, &["wss://relay3.test.com".to_string()])
            .await
            .expect("relay update");
        let results = tp.bob_applies(&update).await;
        assert!(results
            .iter()
            .any(|r| matches!(r, LocationMessageResult::GroupUpdate { .. })));
    }

    // ── Last-known location retention ────────────────────────────────────────

    #[test]
    fn upsert_last_known_location_overwrites_caller_supplied_purge_after() {
        // The privacy property behind LOCATION_RETENTION_SECS is that
        // `purge_after` is DERIVED at the receiver, never trusted from a
        // caller — a peer's location message carries no retention hint of its
        // own. Seeding the row with an already-expired caller-supplied
        // `purge_after` makes this non-vacuous: if the upsert ever started
        // passing the field through unchanged, this row would read back as
        // already purged instead of retained for a day.
        let (manager, keys, _dir) = create_test_manager();
        manager.keep_circle_row_for_test([7; 32]);
        let timestamp = 1_000_000_i64;
        let location = LastKnownLocation {
            nostr_group_id: [7; 32],
            sender_pubkey: keys.public_key().to_hex(),
            latitude: 40.7128,
            longitude: -74.0060,
            geohash: "dr5regw".to_string(),
            display_name: None,
            timestamp,
            expires_at: timestamp + 900,
            purge_after: timestamp, // caller-supplied — an already-expired sentinel
            updated_at: timestamp,
        };
        manager
            .upsert_last_known_location(&location)
            .expect("upsert succeeds");

        let rows = manager
            .snapshot_last_known_for_circle(&[7; 32], timestamp)
            .expect("snapshot succeeds");
        assert_eq!(
            rows.len(),
            1,
            "the caller-supplied purge_after must not have read as already-expired"
        );
        assert_eq!(
            rows[0].purge_after,
            timestamp + i64::try_from(crate::location::LOCATION_RETENTION_SECS).unwrap(),
            "purge_after must be derived from timestamp + LOCATION_RETENTION_SECS, \
             never the caller-supplied value"
        );
    }

    // ── Key packages ─────────────────────────────────────────────────────────

    #[tokio::test]
    async fn fresh_key_package_produces_bytes() {
        let (manager, keys, _dir) = create_test_manager();
        let event = make_kp_event(&manager, &keys, &["wss://kp.example.com".to_string()]).await;
        let package = key_package_from_event(&event).expect("fresh kp");
        assert!(!package.bytes().is_empty());
    }

    // ── Publish-before-apply (Rule 13) unknown-ref rejection ─────────────────

    // ── Rule 14 (single-session) — RE-EXPRESSED write-site guard ─────────────

    #[test]
    fn single_account_device_session_construction_site() {
        // The Rule-14 invariant is STRUCTURAL: at most one live session is ever
        // constructed per DB file across all isolates — divergent hydrated
        // epoch state would erode forward secrecy. The ONLY place MDK's runtime
        // is made is `open.rs::build_runtime`, over the one configuration made
        // beside it; every other access goes through the one `SessionHost`.
        let files = crate_sources();
        for (needle, what) in [
            ("Runtime::open", "runtime open"),
            ("SessionConfig::", "session configuration"),
        ] {
            let sites = production_sites(&files, needle);
            assert_eq!(
                sites.len(),
                1,
                "exactly one {what} site is allowed (Rule 14: one live session per \
                 DB file); found: {sites:?}"
            );
            assert!(
                sites[0].contains("/src/nostr/mls/open.rs:"),
                "the single {what} site must live in the session's open, found {}",
                sites[0]
            );
        }
        // MDK's own session type, one layer below the runtime, is never named.
        assert_eq!(
            production_sites(&files, "AccountDeviceSession"),
            Vec::<String>::new()
        );
        // A rename would hide a second open from those needles: the one alias
        // of the runtime ends in the name the first needle looks for.
        assert_eq!(
            aliases(&files, "AccountDeviceRuntime")
                .iter()
                .filter(|path| !path.ends_with("/src/nostr/mls/host.rs"))
                .collect::<Vec<_>>(),
            Vec::<&String>::new(),
            "an alias would let a second session go unnamed"
        );
        assert_eq!(
            production_sites(&files, "= AccountDeviceRuntime<").len(),
            1,
            "`host::Runtime` is the runtime's one alias"
        );
        assert_eq!(
            aliases(&files, "SessionConfig"),
            Vec::<String>::new(),
            "an alias would let a second configuration go unnamed"
        );
    }
    const TEST_UTILS_GATE: &str = "#[cfg(any(test, feature = \"test-utils\"))]";

    /// `src` with every comment, every string and char literal's contents, and
    /// every item annotated `#[cfg(test)]` or compiled for test-utils builds
    /// only blanked to spaces — newlines kept, so
    /// whatever a needle matches in the result is production code on its own
    /// line. Only the annotated item is skipped — to its closing brace, or to
    /// the `;` or `,` that ends an item, field, variant or arm with no body —
    /// and never past the brace that encloses it: crate files put
    /// `#[cfg(test)]` items mid-file (`circle/storage.rs`, `keyring_policy.rs`,
    /// `nostr/mls/mod.rs`), and on fields and arms.
    ///
    /// Every ambiguity errs loud: a bare `>` or `|` in a body-less test item (a
    /// comparison, a bitwise or) ends the skip early, so the rest of that item
    /// is scanned as production — a needle there fails the guard visibly,
    /// never hides.
    fn production_text(src: &str) -> String {
        let code: Vec<char> =
            strip_comments_and_literals(&src.replace(TEST_UTILS_GATE, "#[cfg(test)]"))
                .chars()
                .collect();
        let marker: Vec<char> = "#[cfg(test)]".chars().collect();
        let mut out = code.clone();
        let mut i = 0;
        while i < code.len() {
            if !code[i..].starts_with(&marker) {
                i += 1;
                continue;
            }
            let mut end = i + marker.len();
            let mut braces = 0usize;
            let mut nested = 0usize;
            let mut angles = 0usize;
            while end < code.len() {
                let ch = code[end];
                let enclosing = braces == 0 && nested == 0;
                match ch {
                    '{' => braces += 1,
                    // The enclosing item's brace, paren or bracket, or the
                    // `>` / `|` closing a generic or closure parameter list:
                    // the annotated thing ended without a separator (a last
                    // field, arm or parameter). Never `->` or `=>`.
                    '}' if braces == 0 => break,
                    ')' | ']' | '|' if enclosing => break,
                    '<' if enclosing => angles += 1,
                    '>' if enclosing && !matches!(code[end - 1], '-' | '=') => {
                        if angles == 0 {
                            break;
                        }
                        angles -= 1;
                    }
                    '}' => {
                        braces -= 1;
                        if braces == 0 {
                            end += 1;
                            break;
                        }
                    }
                    '(' | '[' => nested += 1,
                    ')' | ']' => nested = nested.saturating_sub(1),
                    ';' | ',' if braces == 0 && nested == 0 => {
                        end += 1;
                        break;
                    }
                    _ => {}
                }
                end += 1;
            }
            for ch in &mut out[i..end] {
                if *ch != '\n' {
                    *ch = ' ';
                }
            }
            i = end;
        }
        out.into_iter().collect()
    }

    /// `src` with comments and the contents of string and char literals blanked
    /// (one space per character, newlines kept), so braces and needles inside
    /// them neither count nor match.
    fn strip_comments_and_literals(src: &str) -> String {
        let c: Vec<char> = src.chars().collect();
        let mut out = String::with_capacity(src.len());
        let mut i = 0;
        while i < c.len() {
            let ch = c[i];
            let next = c.get(i + 1).copied();
            let ident_before = i > 0 && (c[i - 1].is_alphanumeric() || c[i - 1] == '_');
            i = if ch == '/' && next == Some('/') {
                blank_until(&c, i, &mut out, |at| c[at] == '\n', 0)
            } else if ch == '/' && next == Some('*') {
                blank_block_comment(&c, i, &mut out)
            } else if let Some(hashes) = raw_string_hashes(&c, i).filter(|_| !ident_before) {
                blank_raw_string(&c, i, hashes, &mut out)
            } else if ch == '"' {
                out.push('"');
                let mut at = i + 1;
                while at < c.len() && c[at] != '"' {
                    if c[at] == '\\' {
                        out.push(' ');
                        at += 1;
                    }
                    if at < c.len() {
                        out.push(blank(c[at]));
                        at += 1;
                    }
                }
                blank_until(&c, at, &mut out, |_| true, 1)
            } else if ch == '\'' && (next == Some('\\') || c.get(i + 2) == Some(&'\'')) {
                // A char literal; a lone `'` is a lifetime and is left alone.
                out.push('\'');
                let start = i + if next == Some('\\') { 3 } else { 2 };
                out.push(' ');
                if next == Some('\\') {
                    out.push(' ');
                }
                blank_until(&c, start, &mut out, |at| c[at] == '\'', 1)
            } else {
                out.push(ch);
                i + 1
            };
        }
        out
    }

    fn blank(ch: char) -> char {
        if ch == '\n' {
            '\n'
        } else {
            ' '
        }
    }

    /// Blanks from `at` until `stop` holds, then copies `keep` characters as
    /// they are (the closing delimiter); returns the index after them.
    fn blank_until(
        c: &[char],
        mut at: usize,
        out: &mut String,
        stop: impl Fn(usize) -> bool,
        keep: usize,
    ) -> usize {
        while at < c.len() && !stop(at) {
            out.push(blank(c[at]));
            at += 1;
        }
        for _ in 0..keep {
            if at < c.len() {
                out.push(c[at]);
                at += 1;
            }
        }
        at
    }

    fn blank_block_comment(c: &[char], mut at: usize, out: &mut String) -> usize {
        let mut depth = 0usize;
        while at < c.len() {
            if c[at] == '/' && c.get(at + 1) == Some(&'*') {
                depth += 1;
                out.push_str("  ");
                at += 2;
            } else if c[at] == '*' && c.get(at + 1) == Some(&'/') {
                depth -= 1;
                out.push_str("  ");
                at += 2;
                if depth == 0 {
                    break;
                }
            } else {
                out.push(blank(c[at]));
                at += 1;
            }
        }
        at
    }

    /// The `#` count of a raw string (`r"…"`, `r#"…"#`, `br#"…"#`) opening at
    /// `at`, if one does.
    fn raw_string_hashes(c: &[char], at: usize) -> Option<usize> {
        let mut j = match (c.get(at), c.get(at + 1)) {
            (Some('r'), _) => at + 1,
            (Some('b'), Some('r')) => at + 2,
            _ => return None,
        };
        let open = j;
        while c.get(j) == Some(&'#') {
            j += 1;
        }
        (c.get(j) == Some(&'"')).then_some(j - open)
    }

    fn blank_raw_string(c: &[char], at: usize, hashes: usize, out: &mut String) -> usize {
        let quote = c[at..]
            .iter()
            .position(|ch| *ch == '"')
            .map_or(c.len(), |p| at + p);
        out.extend(&c[at..=quote]);
        let closes = |i: usize| c[i] == '"' && (1..=hashes).all(|h| c.get(i + h) == Some(&'#'));
        blank_until(c, quote + 1, out, closes, hashes + 1)
    }

    /// Every `.rs` file of the crate under `dir`, recursively, as `(path,
    /// production text)`: a file its directory's root declares no module for
    /// is not compiled, and is left out.
    fn production_sources(dir: &std::path::Path, files: &mut Vec<(String, String)>) {
        let root = ["lib.rs", "mod.rs"]
            .iter()
            .find_map(|root| std::fs::read_to_string(dir.join(root)).ok())
            .expect("each source directory has a root module");
        for entry in std::fs::read_dir(dir).expect("read_dir") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                production_sources(&path, files);
            } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
                let stem = path.file_stem().and_then(|s| s.to_str()).expect("a stem");
                if !matches!(stem, "lib" | "mod") && !root.contains(&format!("mod {stem};")) {
                    continue;
                }
                let src = std::fs::read_to_string(&path).expect("read source");
                files.push((
                    path.display().to_string().replace('\\', "/"),
                    production_text(&src),
                ));
            }
        }
    }

    fn crate_sources() -> Vec<(String, String)> {
        let mut files = Vec::new();
        production_sources(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut files,
        );
        files
    }

    /// `path:line` for every production line of `files` containing `needle`.
    fn production_sites(files: &[(String, String)], needle: &str) -> Vec<String> {
        files
            .iter()
            .flat_map(|(path, text)| {
                text.lines()
                    .enumerate()
                    .filter(|(_, line)| line.contains(needle))
                    .map(move |(i, _)| format!("{path}:{}", i + 1))
            })
            .collect()
    }

    /// Each case: what it pins, a source, and how many production opens the
    /// scanner must find in it.
    #[allow(clippy::too_many_lines)]
    fn scanner_cases() -> Vec<(&'static str, String, usize)> {
        let open = "SqliteAccountStorage::open_encrypted(p, k);";
        vec![
            ("plain production", format!("fn a() {{ {open} }}"), 1),
            (
                "a test fn before production is skipped alone",
                format!("#[cfg(test)]\nfn x() {{}}\nfn a() {{ {open} }}"),
                1,
            ),
            (
                "a test use before production is skipped alone",
                format!("#[cfg(test)]\nuse foo::bar;\nfn a() {{ {open} }}"),
                1,
            ),
            (
                "a test module is skipped",
                format!("#[cfg(test)]\nmod tests {{\n    fn t() {{ {open} }}\n}}"),
                0,
            ),
            (
                "braces in literals do not end a test module early",
                format!(
                    "#[cfg(test)]\nmod tests {{\n    const A: &str = \"}}\";\n    const B: char = '}}';\n    \
                     const C: &str = r#\"say \"}}\" here\"#;\n    fn t() {{ {open} }}\n}}\nfn a() {{ {open} }}"
                ),
                1,
            ),
            ("a commented-out open", format!("// {open}\n/* {open} */"), 0),
            ("an open inside a string", format!("const S: &str = \"{open}\";"), 0),
            (
                "a lifetime is not a char literal",
                format!("fn a<'x>(v: &'x str) {{ {open} }}"),
                1,
            ),
            (
                "a last test parameter ends at the enclosing paren",
                format!("fn a(x: u8, #[cfg(test)] y: u8) {{ {open} }}"),
                1,
            ),
            (
                "a last test closure parameter ends at the closing bar",
                format!("fn a() {{ let f = |x: u8, #[cfg(test)] y: u8| {{ {open} }}; }}"),
                1,
            ),
            (
                "a last test generic parameter ends at the closing angle",
                format!("fn a<T, #[cfg(test)] U>() {{ {open} }}"),
                1,
            ),
            (
                "a generic test fn is skipped whole",
                format!("#[cfg(test)]\nfn x<T: Into<u8>>(t: T) -> u8 {{ {open} }}"),
                0,
            ),
            (
                "a test fn's return arrow does not end it",
                format!("#[cfg(test)]\nfn x() -> u8 {{ {open} }}"),
                0,
            ),
            (
                "a test fn's parameter commas do not end it",
                format!("#[cfg(test)]\nfn x(a: u8, b: u8) {{ {open} }}"),
                0,
            ),
            (
                "a test field ends at its comma",
                format!("struct S {{\n    #[cfg(test)]\n    t: u8,\n    p: u8,\n}}\nfn a() {{ {open} }}"),
                1,
            ),
            (
                "a last test field ends at the enclosing brace",
                format!("struct S {{\n    #[cfg(test)]\n    t: u8\n}}\nfn a() {{ {open} }}"),
                1,
            ),
            (
                "a test match arm ends at its comma, its call's commas aside",
                format!("fn a() {{ match x {{ #[cfg(test)] 1 => b(c, d), _ => {{ {open} }} }} }}"),
                1,
            ),
            (
                "an escaped quote does not end a string",
                format!("#[cfg(test)]\nmod t {{ const A: &str = \"\\\"}}\"; fn t() {{ {open} }} }}\nfn a() {{ {open} }}"),
                1,
            ),
            (
                "escaped char literals",
                format!("#[cfg(test)]\nmod t {{ const Q: [char; 3] = ['\\'','\\n','}}']; fn t() {{ {open} }} }}\nfn a() {{ {open} }}"),
                1,
            ),
            (
                "escaped byte literals",
                format!("#[cfg(test)]\nmod t {{ const Q: [u8; 3] = [b'\\'',b'\\n',b'}}']; fn t() {{ {open} }} }}\nfn a() {{ {open} }}"),
                1,
            ),
            (
                "nested block comments",
                format!("#[cfg(test)]\nmod t {{ /* /* */ }} */ fn t() {{ {open} }} }}\nfn a() {{ {open} }}"),
                1,
            ),
            (
                "an item of a test-utils build is skipped alone",
                format!("{TEST_UTILS_GATE}\nfn x() {{ {open} }}\nfn a() {{ {open} }}"),
                1,
            ),
            (
                "an item another cfg gates is production",
                format!("#[cfg(not(test))]\nfn x() {{ {open} }}"),
                1,
            ),
        ]
    }

    #[test]
    fn the_production_scanner_skips_test_items_and_nothing_else() {
        for (name, src, expected) in scanner_cases() {
            let files = vec![("case.rs".to_string(), production_text(&src))];
            assert_eq!(
                production_sites(&files, "SqliteAccountStorage::open_encrypted").len(),
                expected,
                "{name}"
            );
        }
        assert_eq!(
            production_text("#[cfg(test)]\nfn x() {}\nfn y() {}")
                .lines()
                .count(),
            3,
            "line numbers survive the blanking"
        );
    }

    #[test]
    fn every_mls_database_open_site_is_sanctioned() {
        // The Rule-14 companion to the test above. That one pins the number of
        // live SESSIONS; this one pins the call sites of MDK's storage
        // constructors on the same encrypted database: the session's own open
        // is the only one a shipped build compiles, and the runtime, the sweep
        // and every read share the handle it returns.
        let files = crate_sources();
        let opens = [
            "open_encrypted",
            "SqliteAccountStorage::in_memory",
            "SqliteAccountStorage::open",
            "SqliteStorage::in_memory",
            "SqliteStorage::open",
        ]
        .iter()
        .flat_map(|needle| production_sites(&files, needle))
        .collect::<std::collections::BTreeSet<_>>();
        assert!(
            opens.len() == 2
                && opens
                    .iter()
                    .all(|site| site.contains("/src/nostr/mls/open.rs:")),
            "the sanctioned MLS-database opens are the two arms of the session's \
             open, nothing else; found {opens:?}"
        );
        let named = production_sites(&files, "SqliteSharedStorage");
        assert_eq!(named, Vec::<String>::new());
        assert_eq!(
            aliases(&files, "SqliteAccountStorage"),
            Vec::<String>::new(),
            "an alias would let an open go unnamed"
        );
    }

    /// Files of `files` that rename `ty` — `use … ty as X` or `type X = …ty` —
    /// read across line breaks.
    fn aliases(files: &[(String, String)], ty: &str) -> Vec<String> {
        files
            .iter()
            .filter(|(_, text)| {
                let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
                flat.contains(&format!("{ty} as "))
                    || flat
                        .split("type ")
                        .skip(1)
                        .any(|rest| rest.split(';').next().is_some_and(|decl| decl.contains(ty)))
            })
            .map(|(path, _)| path.clone())
            .collect()
    }

    /// "Remove again" is offered for exactly the members a DROPPED removal
    /// named that the circle still lists: never while no dropped removal
    /// stands, and never for a member it no longer lists — one kept from an
    /// earlier copy of the circle.
    #[tokio::test]
    async fn unmade_removal_members_are_the_listed_targets_of_a_dropped_removal() {
        use crate::nostr::mls::unmade_removal_members;
        let fx = setup_two_party_circle().await;
        let group = &fx.mls_group_id;
        let bob = MemberId::new(fx.bob_keys.public_key().to_bytes().to_vec());
        let gone = MemberId::new(vec![0x5a; 32]);
        let host = fx.alice.host();
        let notes = host.notes();
        let rx = host.receive(DriveMode::FinishOnly).await.expect("a hold");
        assert!(notes.keep_removal_targets(group, &[bob.clone(), gone], 3, 0));
        assert!(
            unmade_removal_members(&rx, host, group) == Some(Vec::new()),
            "a removal kept with no dropped one standing was offered again",
        );
        assert!(notes.note(group, ChangeNote::QueuedRemovalDropped));
        assert!(
            unmade_removal_members(&rx, host, group) == Some(vec![bob]),
            "not exactly the listed member a dropped removal named was offered",
        );
    }

    #[test]
    fn aliases_are_found_across_lines() {
        let files = |src: &str| vec![("case.rs".to_string(), production_text(src))];
        for (name, src, found) in [
            ("a use alias", "use x::{Store as S};", true),
            ("a type alias", "type S =\n    x::Store;", true),
            ("a plain use", "use x::Store;", false),
            ("a test alias", "#[cfg(test)]\nuse x::Store as S;", false),
        ] {
            assert_eq!(!aliases(&files(src), "Store").is_empty(), found, "{name}");
        }
    }
}
