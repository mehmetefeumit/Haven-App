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
mod kept_input;
mod key_packages;
#[cfg(test)]
pub(crate) mod ledger_test_support;
mod open;
mod open_timings;
mod reads;
mod retention;
mod signer;
pub mod storage;
pub mod types;
mod welcome;

pub use crate::util::redact_hex_sequences;
#[cfg(test)]
pub(crate) use commit_notes::a_notice_drops_only_what_it_read;
pub use commit_notes::{
    ChangeNote, ChangeNotice, CommitNotes, KeptTarget, KeptWelcomeRoute, RestageWait, RouteUnread,
};
pub use context::MlsGroupContext;
pub(crate) use epoch_stall::{EpochStallEvidence, StallEvidence};
pub use host::{
    owns_event, CircleView, Drive, Held, NotMade, Reading, Receive, Runtime, RuntimeReads,
    SealHeld, SessionHost, Standing, UnsentRemoval,
};
pub use kept_input::{KeptEvent, KeptInput, KEPT_BYTES_PER_CIRCLE, KEPT_EVENTS_PER_CIRCLE};
pub use key_packages::HavenKeyPackagePublisher;
#[cfg(any(test, feature = "test-utils"))]
pub use open::TestOpening;
pub use open::{
    app_message_past_epoch_limit, max_rewind_commits, OpenError, OpenProgress, UpgradeMarker,
    DEFAULT_EXPORTER_LABEL, DEFAULT_MAX_PAST_EPOCHS,
};
pub use open_timings::{
    MigrationBuckets, MigrationCountBucket, OpenDurationBucket, SessionOpenBuckets,
    SessionOpenPhase,
};
pub use reads::{CommitStanding, EngineRecovery, GroupReads, SessionHeld};
pub use retention::{bounded_retention_secs, RetentionBoundPeeler};
pub use signer::HavenIdentityProofSigner;
pub use storage::StorageConfig;
pub use types::{
    GroupIdExt, LocationGroupConfig, LocationGroupInfo, LocationMessageResult, PreAuthRejection,
    ScreenedIngest,
};
pub use welcome::{PendingWelcome, PendingWelcomeStore, WelcomePreview};
