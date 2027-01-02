//! MLS integration for Nostr event encryption on the Marmot MLS stack
//! (`cgka-engine` / `marmot-session` / `cgka-traits` / `storage-sqlite` /
//! `transport-nostr-peeler`).
//!
//! - [`SessionHost`]: the one live session over an account's MLS store.
//!   MDK's `AccountDeviceRuntime` behind one lock, reached only through the
//!   guards [`Reading`], [`Receive`] and [`Drive`]; what the UI reads comes
//!   from a snapshot ([`GroupReads`], [`CircleView`]) and never waits for the
//!   lock.
//! - [`RetentionBoundPeeler`]: the installed transport peeler, which bounds the
//!   NIP-40 expiration of every outbound kind-445 application message so a
//!   circle created without the retention component cannot publish an unstamped
//!   one.
//! - [`HavenIdentityProofSigner`]: the account-identity-proof signer binding
//!   the MLS leaf to the Nostr identity.
//! - [`PendingWelcomeStore`]: the hold-before-ingest pending-welcome store.
//! - [`MlsGroupContext`]: a circle's ids beside the session they are read from.
//! - Storage configuration for the encrypted `session.sqlite`.
//!
//! # Architecture
//!
//! ```text
//! Flutter App
//!     ↓
//! SessionHost (one lock; a read snapshot beside it)
//!     ↓
//! AccountDeviceRuntime → CgkaEngine (MLS protocol) + TransportPeeler (445/1059)
//!     ↓                         ↓
//! SqliteAccountStorage     Haven's relay transport (`relay::runtime_transport`)
//! ```

mod changes;
mod commit_notes;
mod context;
pub(crate) mod epoch_stall;
mod host;
mod key_packages;
#[cfg(test)]
pub(crate) mod ledger_test_support;
mod maintenance;
mod open;
mod open_timings;
mod reads;
mod receive;
mod retention;
mod signer;
pub mod storage;
pub mod types;
mod welcome;

#[cfg(test)]
pub(crate) use crate::relay::fanout::{
    admin_policy_payload_for_test, queue_admin_policy_intent_for_test,
    queued_admin_policy_payloads_for_test,
};
pub use crate::util::redact_hex_sequences;
pub(crate) use changes::settle_asked;
#[cfg(test)]
pub(crate) use changes::tests::Unnoted;
pub use changes::{
    acknowledge_change_notice, change, change_notice, fold_effects, removal_unmade, send_location,
    send_location_read, unmade_removal_members, ChangeError, Folded, LocationHeld, Made,
};
#[cfg(test)]
pub(crate) use commit_notes::InMemoryCommitNotes;
#[cfg(test)]
pub(crate) use commit_notes::{
    a_notice_drops_only_what_it_read, asked_changes_and_oversized_welcomes_are_kept_per_circle,
};
pub use commit_notes::{
    AskedChange, BroughtBack, ChangeNote, ChangeNotice, CommitNotes, KeptTarget,
};
pub use context::MlsGroupContext;
pub(crate) use epoch_stall::{EpochStallEvidence, StallEvidence};
#[cfg(test)]
pub(crate) use host::tests as host_tests;
pub use host::{
    owns_event, CircleView, Drive, Held, HoldGate, Locked, NotMade, Reading, Receive, Runtime,
    RuntimeReads, SealHeld, SessionHost, Standing, UnsentRemoval,
};
#[cfg(test)]
pub(crate) use key_packages::ready_to_publish;
pub use key_packages::{
    is_conformant_slot_id, mint_slot_id, HavenKeyPackagePublisher, KeyPackageState, SlotRead,
};
pub use maintenance::Replacement;
#[cfg(any(test, feature = "test-utils"))]
pub use maintenance::{build_kp_maintenance_events, MintedKeyPackage};
#[cfg(any(test, feature = "test-utils"))]
pub(crate) use maintenance::{SELF_UPDATE_GAP_MAX_MS, SELF_UPDATE_GAP_MIN_MS};
pub use open::{
    app_message_past_epoch_limit, max_rewind_commits, OpenError, OpenProgress, UpgradeMarker,
    DEFAULT_EXPORTER_LABEL, DEFAULT_MAX_PAST_EPOCHS,
};
#[cfg(any(test, feature = "test-utils"))]
pub use open::{TestOpenOptions, TestOpening};
pub use open_timings::{
    MigrationBuckets, MigrationCountBucket, OpenDurationBucket, SessionOpenBuckets,
    SessionOpenPhase,
};
pub use reads::{CommitStanding, EngineRecovery, GroupReads, SessionHeld};
pub(crate) use receive::awaits_own_change;
#[cfg(any(test, feature = "test-utils"))]
pub use receive::ORDER_PANIC_FOR_TEST;
pub use receive::{
    accept_welcome, acknowledge_outputs, confirm_rejoin, event_group_id,
    event_to_transport_message, groups_owing_advance, groups_owing_service, ingest,
    inner_location_content, location_result_from_event, order_for_ingest, owed_joins,
    preview_welcome, receive_retick_after, reconciliation_inventory, refetch_spacing_secs,
    screen_before_auth, still_owes_advance, IngestClass, NotAnInvitation, OwedJoin, OwedRange,
    RangePass, ReceiveState, RefusedRedeliveryLedger, DEFERRED_PEEL_DRAIN_ADVANCES,
    DEFERRED_PEEL_DRAIN_BUDGET, MAX_REFUSED_IDS_PER_GROUP, MAX_REQUEUE_ATTEMPTS,
    REFETCH_SPACING_BASE_SECS, REFETCH_SPACING_CAP_SECS,
};
pub(crate) use receive::{ingest_kept, KeptAnswer};
pub use retention::{bounded_retention_secs, RetentionBoundPeeler};
pub use signer::HavenIdentityProofSigner;
pub use storage::StorageConfig;
pub use types::{
    GroupIdExt, LocationGroupConfig, LocationMessageResult, PreAuthRejection, ScreenedIngest,
};
pub use welcome::{PendingWelcome, PendingWelcomeStore, WelcomePreview};
