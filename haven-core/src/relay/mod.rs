//! Relay management for Nostr event publishing and fetching.
//!
//! This module provides relay connectivity for Haven, handling all
//! communication with Nostr relays via direct WSS connections.
//!
//! # Security Model
//!
//! - **WSS only**: Plaintext ws:// connections are rejected
//! - **Direct connections**: Uses nostr-sdk Client for relay communication
//! - **Verified events**: every relay event's id and signature are checked
//!   before anything acts on it (`verified`), the one file that builds clients
//! - **Anonymous unless the owner said otherwise**: only `verified`'s
//!   `identity_client` answers a NIP-42 challenge — for the account's own inbox
//!   reads and `auth-required:` retries — with a signer that signs that answer
//!   and nothing else (`nip42`)
//!
//! # Architecture
//!
//! ```text
//! Haven App
//!     |
//!     v
//! RelayManager
//!     |
//!     v
//! nostr-sdk Client
//!     |
//!     v
//! Nostr Relays (WSS)
//! ```

pub mod catchup;
pub mod clock_skew;
pub mod cursor;
#[cfg(any(test, feature = "test-utils"))]
pub mod dial_witness;
pub mod discovery;
mod error;
pub mod fanout;
pub mod identity;
pub mod live_sync;
pub mod maintenance;
mod manager;
pub mod negentropy;
pub mod nip42;
pub mod publishers;
#[cfg(any(test, feature = "test-utils"))]
pub mod recording_front;
pub mod retick;
pub mod runtime_transport;
#[cfg(any(test, feature = "test-utils"))]
pub mod scripted_relay;
pub(crate) mod send_pool;
mod types;
pub mod url_norm;
mod verified;

pub use catchup::{CatchupOutcome, ReceiveOnlyOutcome};
pub use clock_skew::{
    classify_publish_outcome, classify_relay_rejection, publish_retry_is_hopeless,
    DeviceClockComplaint, CLOCK_SKEW_ALERT_THRESHOLD_SECS, DEVICE_CLOCK_REJECTED_TOKEN,
    TOTAL_LOSS_SKEW_SECS,
};
pub use cursor::{
    cap_timestamp_to_now, cursor_ms_for_event, since_for_stream, SubscribePhase,
    GROUP_INITIAL_BUFFER_SECS, GROUP_RESUBSCRIBE_BUFFER_SECS, INBOX_GIFTWRAP_LOOKBACK_SECS,
    INBOX_RESUBSCRIBE_LOOKBACK_SECS, STREAM_GROUP_445, STREAM_INBOX_1059,
};
pub use discovery::{discovery_relays, set_discovery_relays_for_test, PRODUCTION_DISCOVERY_RELAYS};
pub use error::{InvalidUrlReason, RelayError, RelayResult};
#[cfg(feature = "test-utils")]
pub use manager::NegProbe;
pub use manager::{
    allow_ws_loopback_for_test, ws_loopback_allowed_for_test, MemberLookup, Nip65Relays,
    RelayManager, SendAck, OFFER_ACK_TIMEOUT, OWN_INBOX_READ_CAP,
};
pub(crate) use manager::{foreign_relay_dialable, retain_dialable_foreign_relays};
#[cfg(any(test, feature = "test-utils"))]
pub use publishers::at_relay_list_clock_for_test;
pub use publishers::{
    build_nip09_deletion, build_nip09_deletion_of, build_nip65_relay_list_event,
    build_relay_list_event, build_unpublish_event, dedup_relay_targets, superseding_created_at,
    PublisherError, PublisherResult,
};
pub use send_pool::{close_session_pools, drop_relay_from_session_pools, session_pool_statuses};
pub use types::{InboxRead, PublishResult, RelayConnectionStatus, RelayFetchOutcome, RelayStatus};
pub use url_norm::{canonicalize, normalize_relay_url};
pub use verified::{VerifiedEvent, VerifiedOptions};

use crate::log_alias::{self, LogAliasClass, LogHandle};

/// The largest Welcome, in bytes of its gift wrap's JSON, Haven sends.
///
/// It is strfry's default `maxEventSize`, past which it refuses an event. An
/// invite or a create whose Welcome is larger is undone before anything leaves
/// the device (`CircleError::CircleFull`). Measured on the exact event the
/// driver sends; strfry re-serialises it before measuring, and a wrap's base64
/// content and hex tags serialise to the same length. No headroom: a Welcome
/// grows in NIP-44 padding steps thousands of bytes apart here, so where in a
/// step the comparison falls moves no circle's limit, and a relay with a
/// smaller cap is one no constant here could name.
pub const RELAY_EVENT_CAP: usize = 65_536;

/// The log handle for a circle whose id is in hand as `hex(nostr_group_id)`.
///
/// The subscribe and receive planes carry the id as hex, while
/// [`log_alias::circle`] takes the 32 bytes; `log_alias` normalises both to the
/// same canonical form, so a line here and a line elsewhere name one circle by
/// one handle (Security Rule 15).
pub(crate) fn circle_handle(group_id_hex: &str) -> LogHandle {
    log_alias::alias(LogAliasClass::Circle, group_id_hex.as_bytes())
}
