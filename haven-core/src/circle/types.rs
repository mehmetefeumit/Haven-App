//! Core types for circle management.
//!
//! This module defines the data structures for circles (groups of people
//! who share locations), contacts (locally-stored member profiles), and
//! related types.
//!
//! # Privacy Model
//!
//! Haven uses a privacy-first approach where user profiles are stored
//! locally on each device, never published to Nostr relays. This prevents
//! relay-level correlation of usernames with invitation patterns.

use std::sync::OnceLock;

use crate::log_alias::{self, EventIdHex, NostrGroupId, PeerPubkey};
use crate::nostr::mls::types::GroupId;

/// Production **account-creation seed** relay URLs.
///
/// These are well-maintained public relays that support the required NIPs
/// (NIP-01, NIP-40, NIP-44, NIP-59) for Marmot Protocol operation. A new
/// account is seeded with this set so it is discoverable out of the box; the
/// user may freely edit or remove them afterwards.
///
/// This is a **one-time seed only** — NOT a runtime publish or fetch
/// fallback. The user's own relay-list events are published to the user's
/// configured relays (see
/// [`dedup_relay_targets`][crate::relay::publishers::dedup_relay_targets]) and
/// copied to the discovery plane
/// ([`discovery_relays`][crate::relay::discovery::discovery_relays]), where
/// *other* users' metadata is resolved too.
/// Force-unioning this set into publishes would leak any private relay the
/// user configured.
///
/// Never a circle's relays: these carry the account's identity traffic, and a
/// create the caller names no relays for draws from
/// [`crate::circle::PRODUCTION_LOCATION_RELAYS`] less them.
///
/// Runtime callers should use [`default_relays`], which honors any debug-only
/// test override installed via [`set_default_relays_for_test`].
pub const PRODUCTION_DEFAULT_RELAYS: &[&str] = &[
    "wss://relay.damus.io",
    "wss://relay.primal.net",
    "wss://nos.lol",
];

/// Production **inbox-seed** relay URLs: the account seed less every relay
/// that withholds kind-1059 reads from a client that does not authenticate
/// (NIP-42).
///
/// A new account's kind-10050 list is seeded from this set, never from
/// [`PRODUCTION_DEFAULT_RELAYS`]: an inviter delivers a Welcome to the
/// invitee's inbox relays, and the seed prefers relays that serve it back with
/// no proof of identity: Haven's own inbox reads answer the challenge
/// (Security Rule 16), but an inbox that needs it depends on authentication
/// succeeding, and a client that does not answer — another app, an older
/// Haven build — reads nothing there. `relay.damus.io` gates kinds 4 and 1059
/// that way (probed 2026-11-16,
/// `tests/fixtures/relay_read_gating_2026-11-16.json`) and serves every other
/// kind, so it stays in the account seed and on the discovery plane.
/// `relay.ditto.pub` runs other software than the strfry relays beside it
/// (owner-directed 2026-11-16), so one relay implementation's default config
/// cannot gate every seeded inbox at once.
///
/// Runtime callers should use [`default_inbox_relays`], which honors the same
/// debug-only test override as [`default_relays`].
pub const PRODUCTION_INBOX_RELAYS: &[&str] = &[
    "wss://relay.primal.net",
    "wss://nos.lol",
    "wss://relay.ditto.pub",
];

/// Returns the inbox-seed relay list for the current process: the
/// [`default_relays`] test override when one is installed, else
/// [`PRODUCTION_INBOX_RELAYS`].
#[must_use]
pub fn default_inbox_relays() -> Vec<String> {
    if let Some(over) = DEFAULT_RELAYS_OVERRIDE.get() {
        return over.clone();
    }
    PRODUCTION_INBOX_RELAYS
        .iter()
        .map(|s| (*s).to_string())
        .collect()
}

/// Process-static override of the default relay list. Set once via
/// [`set_default_relays_for_test`] in debug builds, never observable in
/// release.
static DEFAULT_RELAYS_OVERRIDE: OnceLock<Vec<String>> = OnceLock::new();

/// Returns the account-creation seed relay list for the current process.
///
/// This is the set a brand-new account is seeded with — NOT a runtime
/// publish/fetch fallback (see [`PRODUCTION_DEFAULT_RELAYS`]). In production
/// it is always a fresh `Vec<String>` materialized from
/// [`PRODUCTION_DEFAULT_RELAYS`]. In debug builds, if
/// [`set_default_relays_for_test`] has been called, the override list is
/// returned instead. The function always returns at least one entry — an
/// empty override is rejected at install time.
///
/// Never a circle's relays (see [`PRODUCTION_DEFAULT_RELAYS`]).
#[must_use]
pub fn default_relays() -> Vec<String> {
    if let Some(over) = DEFAULT_RELAYS_OVERRIDE.get() {
        return over.clone();
    }
    PRODUCTION_DEFAULT_RELAYS
        .iter()
        .map(|s| (*s).to_string())
        .collect()
}

/// Override the default relay list for E2E tests.
///
/// Intended exclusively for hermetic test harnesses that need every Rust
/// call site that touches the hard-coded relay list to redirect to a local
/// strfry on `ws://10.0.2.2:7777` (Android emulator host loopback) or
/// equivalent.
///
/// # Errors
///
/// * Returns `Err` if called more than once in the same process — the
///   override is install-once via [`OnceLock`].
/// * Returns `Err` when `relays` is empty (a zero-length override would
///   break every cascade).
///
/// In release builds the override mechanism is unreachable; the sibling
/// stub returns an error so callers fail loudly.
#[cfg(debug_assertions)]
pub fn set_default_relays_for_test(relays: Vec<String>) -> Result<(), String> {
    if relays.is_empty() {
        return Err("set_default_relays_for_test requires a non-empty list".to_string());
    }
    DEFAULT_RELAYS_OVERRIDE
        .set(relays)
        .map_err(|_existing| "set_default_relays_for_test already installed".to_string())
}

/// Release-build stub for [`set_default_relays_for_test`].
///
/// Always returns an error so release callers fail closed — the override
/// path is physically unreachable here.
///
/// # Errors
///
/// Always returns an error.
#[cfg(not(debug_assertions))]
pub fn set_default_relays_for_test(_relays: Vec<String>) -> Result<(), String> {
    Err("set_default_relays_for_test is disabled in release builds".to_string())
}

/// Returns the installed default-relay test override, if any.
///
/// Debug-only crate-internal helper so the discovery plane
/// ([`discovery_relays`][crate::relay::discovery::discovery_relays]) can stay
/// hermetic in harnesses that install only the default-relay override.
#[cfg(debug_assertions)]
#[must_use]
pub(crate) fn default_relays_test_override() -> Option<Vec<String>> {
    DEFAULT_RELAYS_OVERRIDE.get().cloned()
}

/// Type of circle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CircleType {
    /// Multi-member location sharing circle (e.g., family).
    #[default]
    LocationSharing,
    /// Direct 1:1 location sharing.
    DirectShare,
}

impl CircleType {
    /// Converts to string representation for storage.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::LocationSharing => "location_sharing",
            Self::DirectShare => "direct_share",
        }
    }

    /// Parses from string representation.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "location_sharing" => Some(Self::LocationSharing),
            "direct_share" => Some(Self::DirectShare),
            _ => None,
        }
    }
}

/// Membership status in a circle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MembershipStatus {
    /// Invitation received, not yet responded.
    Pending,
    /// User accepted and joined the circle.
    Accepted,
    /// User declined the invitation.
    Declined,
}

impl MembershipStatus {
    /// Converts to string representation for storage.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Accepted => "accepted",
            Self::Declined => "declined",
        }
    }

    /// Parses from string representation.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "pending" => Some(Self::Pending),
            "accepted" => Some(Self::Accepted),
            "declined" => Some(Self::Declined),
            _ => None,
        }
    }

    /// Returns whether the circle should be visible in the UI.
    ///
    /// Pending invitations are shown separately (via the invitations
    /// provider), so only accepted circles appear in the circle list.
    #[must_use]
    pub const fn is_visible(&self) -> bool {
        matches!(self, Self::Accepted)
    }
}

/// Normalizes a circle's display name for rendering.
///
/// A joined circle's name is verbatim the MLS group-profile name — chosen by
/// whoever created the group and changeable by any admin — and the member
/// picker renders it to break a display-name collision between two co-members
/// (`docs/MEMBER_PICKER_PLAN.md` §7.2). That makes it remote-supplied text on a
/// rendered line, so it goes through the same
/// [`sanitize_display_name`][crate::directory::sanitize_display_name] every
/// other rendered name does: the invisible-character strip and whitespace
/// collapse FIRST, then the 48-cluster / 32-`char`-per-cluster cap. The order is
/// the point — a cap applied to unsanitized input lets zero-width padding decide
/// where the name ends.
///
/// A name with nothing renderable left becomes the EMPTY string rather than the
/// invisible characters it was built from: Dart's `trim()` does not remove LRM,
/// so a caller could not otherwise tell "blank" from "blank-looking" and would
/// render an empty row an impersonator controls.
#[must_use]
pub fn sanitize_circle_name(name: String) -> String {
    crate::directory::sanitize_display_name(Some(name)).unwrap_or_default()
}

/// A circle (group of people who share locations).
///
/// This is the application-level representation of a group, containing
/// metadata stored locally on the device.
#[derive(Clone)]
pub struct Circle {
    /// MLS group ID (links to MDK storage).
    pub mls_group_id: GroupId,
    /// Nostr group ID (32 bytes, used in h-tags for routing).
    pub nostr_group_id: [u8; 32],
    /// User-facing display name. Locally stored, but NOT locally authored on a
    /// joined circle: it is the MLS group-profile name the creator chose and
    /// any admin may change. Normalized by [`sanitize_circle_name`] at the
    /// storage boundary, which is what makes it safe to render.
    pub display_name: String,
    /// Type of circle.
    pub circle_type: CircleType,
    /// Relay URLs for publishing and receiving group messages.
    pub relays: Vec<String>,
    /// When the circle was created (Unix timestamp).
    pub created_at: i64,
    /// When the circle was last updated (Unix timestamp).
    pub updated_at: i64,
}

impl std::fmt::Debug for Circle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The handle keeps cross-line correlation; the name, the relay set and
        // the timestamps are all per-circle fingerprints (Security Rule 15).
        f.debug_struct("Circle")
            .field("mls_group_id", &"<redacted>")
            .field(
                "nostr_group_id",
                &log_alias::circle(NostrGroupId(&self.nostr_group_id)),
            )
            .field("display_name", &"<redacted>")
            .field("circle_type", &self.circle_type)
            .field("relays", &log_alias::bucket(self.relays.len()))
            .finish_non_exhaustive()
    }
}

/// Membership state in a circle.
///
/// Tracks the user's relationship with a circle, including invitation
/// state and who invited them.
#[derive(Clone)]
pub struct CircleMembership {
    /// MLS group ID this membership belongs to.
    pub mls_group_id: GroupId,
    /// Current membership status.
    pub status: MembershipStatus,
    /// Public key (hex) of who invited us, if known.
    pub inviter_pubkey: Option<String>,
    /// When we were invited (Unix timestamp).
    pub invited_at: i64,
    /// When we responded to the invitation (Unix timestamp).
    pub responded_at: Option<i64>,
}

impl std::fmt::Debug for CircleMembership {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CircleMembership")
            .field("mls_group_id", &"<redacted>")
            .field("status", &self.status)
            .field(
                "inviter_pubkey",
                &self
                    .inviter_pubkey
                    .as_deref()
                    .map(|pubkey| log_alias::peer(PeerPubkey(pubkey))),
            )
            // Whether we answered, never when: an invite instant is a timeline.
            .field("responded", &self.responded_at.is_some())
            .finish_non_exhaustive()
    }
}

/// Local contact information.
///
/// **Privacy Note**: This is stored only on the user's device, never
/// synced to Nostr relays. Each user assigns their own display names
/// to contacts, similar to phone contacts.
///
/// Avatars are no longer carried on this struct: after the public-profile
/// migration a member's picture is resolved from their public kind-0 profile
/// (see [`crate::profile`]) and cached in `circle/storage_profile.rs`.
#[derive(Clone)]
pub struct Contact {
    /// Nostr public key (hex) - the ONLY identifier visible on relays.
    pub pubkey: String,
    /// Locally assigned display name.
    pub display_name: Option<String>,
    /// Optional notes about this contact.
    pub notes: Option<String>,
    /// When this contact was created (Unix timestamp).
    pub created_at: i64,
    /// When this contact was last updated (Unix timestamp).
    pub updated_at: i64,
}

impl std::fmt::Debug for Contact {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Contact")
            .field("pubkey", &log_alias::peer(PeerPubkey(&self.pubkey)))
            .field("display_name", &"<redacted>")
            .field("notes", &"<redacted>")
            .finish_non_exhaustive()
    }
}

/// A circle member with resolved local contact info.
///
/// When displaying circle members, this type combines the member's
/// pubkey with any locally-stored contact information. Pictures are resolved
/// separately from the member's public profile (see [`crate::profile`]), not
/// carried on this struct.
#[derive(Clone)]
pub struct CircleMember {
    /// Nostr public key (hex) - always available.
    pub pubkey: String,
    /// Display name from local Contact, if set.
    pub display_name: Option<String>,
    /// Whether this member is a group admin.
    pub is_admin: bool,
}

impl std::fmt::Debug for CircleMember {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CircleMember")
            .field("pubkey", &log_alias::peer(PeerPubkey(&self.pubkey)))
            .field("display_name", &"<redacted>")
            .field("is_admin", &self.is_admin)
            .finish()
    }
}

/// UI state for a circle.
#[derive(Clone)]
pub struct CircleUiState {
    /// MLS group ID.
    pub mls_group_id: GroupId,
    /// ID of last read message.
    pub last_read_message_id: Option<String>,
    /// Pin order (lower = higher priority).
    pub pin_order: Option<i32>,
    /// Whether notifications are muted.
    pub is_muted: bool,
}

impl std::fmt::Debug for CircleUiState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CircleUiState")
            .field("mls_group_id", &"<redacted>")
            .field(
                "last_read_message_id",
                &self
                    .last_read_message_id
                    .as_deref()
                    .map(|id| log_alias::event(EventIdHex(id))),
            )
            .field("pin_order", &self.pin_order)
            .field("is_muted", &self.is_muted)
            .finish()
    }
}

/// A cached last-known location for a circle member.
///
/// Persisted in `CircleStorage` so the app can display each member's most
/// recent known position even when the relay has nothing fresh (e.g., member
/// is offline, or the kind:445 event has aged out of the relay). Access is
/// keyed by `(nostr_group_id, sender_pubkey)`.
///
/// # Privacy / retention
///
/// Receivers persistently cache last-known locations for a fixed
/// 1-day window (see `LOCATION_RETENTION_SECS`). The window is hard-coded
/// — senders cannot influence how long their stale location is retained
/// by other circle members. `purge_after` records the absolute moment
/// the row must be deleted; the receiver computes it on insert.
#[derive(Clone, PartialEq)]
pub struct LastKnownLocation {
    /// Nostr group ID of the circle this location belongs to.
    pub nostr_group_id: [u8; 32],
    /// Sender's Nostr public key (hex encoded).
    pub sender_pubkey: String,
    /// Latitude (exact GPS reading).
    pub latitude: f64,
    /// Longitude (exact GPS reading).
    pub longitude: f64,
    /// Geohash of the location.
    pub geohash: String,
    /// Display name carried in the encrypted location message, if any.
    pub display_name: Option<String>,
    /// When the location was captured (Unix seconds, from the sender's clock).
    pub timestamp: i64,
    /// When the inner freshness window expires (Unix seconds).
    pub expires_at: i64,
    /// Row must be deleted after this Unix-seconds moment.
    pub purge_after: i64,
    /// When this row was last written (Unix seconds, receiver's clock).
    pub updated_at: i64,
}

impl std::fmt::Debug for LastKnownLocation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The four instants are omitted, not redacted: a capture/receive moment
        // is a position in a timeline even without the position itself.
        f.debug_struct("LastKnownLocation")
            .field(
                "nostr_group_id",
                &log_alias::circle(NostrGroupId(&self.nostr_group_id)),
            )
            .field("sender_pubkey", &"<redacted>")
            .field("latitude", &"<redacted>")
            .field("longitude", &"<redacted>")
            .field("geohash", &"<redacted>")
            .field("display_name", &"<redacted>")
            .finish_non_exhaustive()
    }
}

/// Configuration for creating a new circle.
#[derive(Clone)]
pub struct CircleConfig {
    /// Circle name.
    pub name: String,
    /// Optional description.
    pub description: Option<String>,
    /// Type of circle.
    pub circle_type: CircleType,
    /// Relay URLs for the circle, used verbatim; empty means the create draws
    /// them from the location pool (`circle::location_pool`).
    pub relays: Vec<String>,
}

impl CircleConfig {
    /// Creates a new circle configuration.
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            description: None,
            circle_type: CircleType::default(),
            relays: Vec::new(),
        }
    }

    /// Sets the description.
    #[must_use]
    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    /// Sets the circle type.
    #[must_use]
    pub const fn with_type(mut self, circle_type: CircleType) -> Self {
        self.circle_type = circle_type;
        self
    }

    /// Adds a relay URL.
    #[must_use]
    pub fn with_relay(mut self, relay: impl Into<String>) -> Self {
        self.relays.push(relay.into());
        self
    }

    /// Adds multiple relay URLs.
    #[must_use]
    pub fn with_relays(mut self, relays: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.relays.extend(relays.into_iter().map(Into::into));
        self
    }
}

/// Circle with its membership and member list.
#[derive(Debug, Clone)]
pub struct CircleWithMembers {
    /// The circle.
    pub circle: Circle,
    /// User's membership in this circle.
    pub membership: CircleMembership,
    /// Members with resolved contact info. Empty for a circle that is not
    /// followed ([`CircleEngineState::follows`]).
    pub members: Vec<CircleMember>,
    /// Whether the engine holds this circle's MLS state live.
    pub engine_state: CircleEngineState,
}

/// Whether the engine holds a circle's MLS state live.
///
/// `Quarantined`: the stored group failed validation when the session opened
/// (MDK `AccountDeviceRuntime::quarantined_groups`), so the circle can neither
/// send nor receive until a retry re-hydrates it. Nothing about the circle is
/// lost — which is why it is never offered a destructive remedy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CircleEngineState {
    /// The engine holds the group live.
    Live,
    /// The group failed session-open hydration and awaits a retry.
    Quarantined,
    /// An admin disbanded the circle: nothing is sent to it or received for
    /// it any more, and it can only be left (MDK's tombstone, read every
    /// time).
    Disbanded,
    /// Replaced by a successor circle this device does not follow (MDK's
    /// tombstone, read every time): as a disbanded one, nothing is sent to it
    /// or received for it, and it can only be left (tracker `T-REINIT-STATE`).
    Reinitialized,
    /// MDK's record marks this device's copy removed: nothing is sealed for
    /// it, but it is still received for: MDK keeps what arrives for it and
    /// replays it when an accepted invitation re-joins this device.
    Removed,
    /// MDK halted the circle at its last stable epoch and applies nothing it
    /// receives (its persisted `unrecoverable`, read every time): it is
    /// repaired in place when an admin adds this device again, or left.
    Unrecoverable,
}

impl CircleEngineState {
    /// Whether a receive plane follows the circle and its roster is read:
    /// live, or removed, whose traffic MDK keeps for a re-join to replay.
    #[must_use]
    pub const fn follows(self) -> bool {
        matches!(self, Self::Live | Self::Removed)
    }
}

/// Pending invitation to join a circle.
#[derive(Clone)]
pub struct Invitation {
    /// MLS group ID.
    pub mls_group_id: GroupId,
    /// Circle name.
    pub circle_name: String,
    /// Public key (hex) of who invited us.
    pub inviter_pubkey: String,
    /// When we were invited (Unix timestamp).
    pub invited_at: i64,
}

impl std::fmt::Debug for Invitation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Invitation")
            .field("mls_group_id", &"<redacted>")
            .field("circle_name", &"<redacted>")
            // Aliased, never truncated: a prefix is still an identifier, and
            // slicing a String nothing guarantees is hex panicked on a char
            // boundary — inside a `Debug`, i.e. inside whatever was logging.
            .field(
                "inviter_pubkey",
                &log_alias::peer(PeerPubkey(&self.inviter_pubkey)),
            )
            .finish_non_exhaustive()
    }
}

/// A member's key package with relay lists for Welcome delivery.
///
/// Used when adding members to a circle. The Welcome goes to the member's
/// inbox relays alone (`CircleManager`'s `welcome_route`).
#[derive(Clone)]
pub struct MemberKeyPackage {
    /// The key package event (kind 30443 or legacy kind 443).
    pub key_package_event: nostr::prelude::Event,
    /// Relay URLs from the member's inbox relay list (kind 10050): where
    /// their Welcome goes.
    pub inbox_relays: Vec<String>,
    /// Relay URLs from the member's NIP-65 relay list (kind 10002), its
    /// read-capable set. Not a Welcome route: a Haven invitee does not read
    /// gift wraps there.
    pub nip65_relays: Vec<String>,
    /// The write-capable set of the same NIP-65 list: with the inbox and read
    /// sets, the relays a new circle avoids, since each sees this member's
    /// pubkey.
    pub nip65_write_relays: Vec<String>,
}

impl std::fmt::Debug for MemberKeyPackage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MemberKeyPackage")
            .field("key_package_event", &"<redacted>")
            .field("inbox_relays", &log_alias::bucket(self.inbox_relays.len()))
            .field("nip65_relays", &log_alias::bucket(self.nip65_relays.len()))
            .field(
                "nip65_write_relays",
                &log_alias::bucket(self.nip65_write_relays.len()),
            )
            .finish()
    }
}

/// A gift-wrapped Welcome ready for publishing.
///
/// Contains the kind 1059 gift-wrapped event along with recipient
/// information needed for relay publishing.
#[derive(Clone)]
pub struct GiftWrappedWelcome {
    /// The recipient's Nostr public key (hex).
    pub recipient_pubkey: String,
    /// Relay URLs to publish this Welcome to (recipient's inbox relays).
    pub recipient_relays: Vec<String>,
    /// The gift-wrapped event (kind 1059), ready to publish.
    pub event: nostr::prelude::Event,
}

impl std::fmt::Debug for GiftWrappedWelcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GiftWrappedWelcome")
            .field("recipient_pubkey", &"<redacted>")
            .field(
                "recipient_relays",
                &log_alias::bucket(self.recipient_relays.len()),
            )
            .field("event", &"<redacted>")
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nostr::mls::types::GroupIdExt;

    #[test]
    fn production_default_relays_count_is_pinned() {
        // Pinned exactly so any change to the seed list is a deliberate,
        // reviewed act. It used to be load-bearing for a sentence promising
        // "several relays, so no single one can cut you off"; that sentence
        // went with the Privacy page (2026-08-29), so this pin is now the only
        // thing standing between a one-relay seed list and a silent single
        // point of failure.
        assert_eq!(PRODUCTION_DEFAULT_RELAYS.len(), 3);
    }

    #[test]
    fn circle_type_default() {
        assert_eq!(CircleType::default(), CircleType::LocationSharing);
    }

    #[test]
    fn circle_type_as_str() {
        assert_eq!(CircleType::LocationSharing.as_str(), "location_sharing");
        assert_eq!(CircleType::DirectShare.as_str(), "direct_share");
    }

    #[test]
    fn circle_type_parse() {
        assert_eq!(
            CircleType::parse("location_sharing"),
            Some(CircleType::LocationSharing)
        );
        assert_eq!(
            CircleType::parse("direct_share"),
            Some(CircleType::DirectShare)
        );
        assert_eq!(CircleType::parse("invalid"), None);
    }

    #[test]
    fn membership_status_as_str() {
        assert_eq!(MembershipStatus::Pending.as_str(), "pending");
        assert_eq!(MembershipStatus::Accepted.as_str(), "accepted");
        assert_eq!(MembershipStatus::Declined.as_str(), "declined");
    }

    #[test]
    fn membership_status_parse() {
        assert_eq!(
            MembershipStatus::parse("pending"),
            Some(MembershipStatus::Pending)
        );
        assert_eq!(
            MembershipStatus::parse("accepted"),
            Some(MembershipStatus::Accepted)
        );
        assert_eq!(
            MembershipStatus::parse("declined"),
            Some(MembershipStatus::Declined)
        );
        assert_eq!(MembershipStatus::parse("invalid"), None);
    }

    #[test]
    fn membership_status_is_visible() {
        assert!(!MembershipStatus::Pending.is_visible());
        assert!(MembershipStatus::Accepted.is_visible());
        assert!(!MembershipStatus::Declined.is_visible());
    }

    #[test]
    fn circle_config_builder() {
        let config = CircleConfig::new("Test Circle")
            .with_description("A test circle")
            .with_type(CircleType::DirectShare)
            .with_relay("wss://relay1.example.com")
            .with_relays(["wss://relay2.example.com", "wss://relay3.example.com"]);

        assert_eq!(config.name, "Test Circle");
        assert_eq!(config.description, Some("A test circle".to_string()));
        assert_eq!(config.circle_type, CircleType::DirectShare);
        assert_eq!(config.relays.len(), 3);
    }

    #[test]
    fn contact_clone() {
        let contact = Contact {
            pubkey: "abc123".to_string(),
            display_name: Some("Alice".to_string()),
            notes: Some("Test notes".to_string()),
            created_at: 1000,
            updated_at: 2000,
        };

        let contact2 = contact.clone();
        assert_eq!(contact.pubkey, contact2.pubkey);
        assert_eq!(contact.display_name, contact2.display_name);
        assert_eq!(contact.notes, contact2.notes);
    }

    #[test]
    fn contact_debug_redacts_pubkey_notes_and_instants() {
        let contact: Contact = Contact {
            pubkey: "b7e2d1c0a9f8e7d6c5b4a3928170f6e5d4c3b2a1908f7e6d5c4b3a2918070f6e5".to_string(),
            display_name: Some("Ada Bramble".to_string()),
            notes: Some("met at the allotment".to_string()),
            created_at: 1_757_000_000,
            updated_at: 1_757_000_900,
        };

        crate::assert_debug_redacted!(
            &contact,
            "Contact",
            &[
                &contact.pubkey,
                "Ada Bramble",
                "met at the allotment",
                "1757000000",
                "1757000900",
            ]
        );
        let debug_str = format!("{contact:?}");
        assert!(debug_str.contains("peer#"), "{debug_str}");
        assert!(debug_str.contains("<redacted>"), "{debug_str}");
    }

    #[test]
    fn last_known_location_debug_redacts_position_and_instants() {
        let cached: LastKnownLocation = LastKnownLocation {
            nostr_group_id: [0x42; 32],
            sender_pubkey: "d1c0b9a8978685746352413f2e1d0c9b8a79685746352413f2e1d0c9b8a79685"
                .to_string(),
            latitude: 37.774_929_5,
            longitude: -122.419_415_5,
            geohash: "9q8yyk8y".to_string(),
            display_name: Some("Ada Bramble".to_string()),
            timestamp: 1_757_000_000,
            expires_at: 1_757_000_228,
            purge_after: 1_757_086_400,
            updated_at: 1_757_000_001,
        };

        crate::assert_debug_redacted!(
            &cached,
            "LastKnownLocation",
            &[
                &hex::encode(cached.nostr_group_id),
                &cached.sender_pubkey,
                "37.774",
                "122.419",
                "9q8yyk8y",
                "Ada Bramble",
                "1757000000",
                "1757000228",
                "1757086400",
            ]
        );
        let debug_str = format!("{cached:?}");
        assert!(debug_str.contains("circle#"), "{debug_str}");
        assert!(debug_str.contains("<redacted>"), "{debug_str}");
    }

    #[test]
    fn circle_member_debug_redacts_pubkey_and_display_name() {
        let member = CircleMember {
            pubkey: "abc123def456789012345678".to_string(),
            display_name: Some("Bob Fossil".to_string()),
            is_admin: true,
        };

        crate::assert_debug_redacted!(
            &member,
            "CircleMember",
            &["abc123def456789012345678", "Bob Fossil"]
        );
        let debug_str = format!("{member:?}");
        assert!(debug_str.contains("peer#"), "{debug_str}");
        assert!(debug_str.contains("is_admin: true"), "{debug_str}");
    }

    #[test]
    fn circle_debug_redacts_mls_group_id() {
        let circle = Circle {
            mls_group_id: GroupId::from_slice(&[0xAB, 0xCD, 0xEF, 0x01, 0x23]),
            nostr_group_id: [0x42; 32],
            display_name: "Test Circle".to_string(),
            circle_type: CircleType::LocationSharing,
            relays: vec!["wss://relay.example.com".to_string()],
            created_at: 1000,
            updated_at: 2000,
        };

        crate::assert_debug_redacted!(
            &circle,
            "Circle",
            &[
                "Test Circle",
                "wss://relay.example.com",
                &hex::encode(circle.nostr_group_id),
                "abcdef0123",
            ]
        );
        let debug_str = format!("{circle:?}");
        assert!(
            debug_str.contains("<redacted>"),
            "MLS group ID should be redacted: {debug_str}"
        );
        // The circle stays identifiable ACROSS log lines, by handle only.
        assert!(debug_str.contains("circle#"), "{debug_str}");
        assert!(
            !debug_str.contains("1000"),
            "created_at leaked: {debug_str}"
        );
        assert!(
            !debug_str.contains("2000"),
            "updated_at leaked: {debug_str}"
        );
    }

    #[test]
    fn circle_membership_debug_redacts_mls_group_id() {
        let membership = CircleMembership {
            mls_group_id: GroupId::from_slice(&[0xDE, 0xAD]),
            status: MembershipStatus::Pending,
            inviter_pubkey: Some("inviter1234567890".to_string()),
            invited_at: 5000,
            responded_at: None,
        };

        crate::assert_debug_redacted!(
            &membership,
            "CircleMembership",
            &["inviter1234567890", "5000"]
        );
        let debug_str = format!("{membership:?}");
        assert!(debug_str.contains("<redacted>"));
        assert!(debug_str.contains("Pending"));
        assert!(debug_str.contains("peer#"), "{debug_str}");
    }

    #[test]
    fn circle_ui_state_debug_redacts_mls_group_id() {
        let state = CircleUiState {
            mls_group_id: GroupId::from_slice(&[0xFF; 16]),
            last_read_message_id: Some("9f2b7c41d0e5a6b8".to_string()),
            pin_order: Some(1),
            is_muted: false,
        };

        crate::assert_debug_redacted!(&state, "CircleUiState", &["9f2b7c41d0e5a6b8"]);
        let debug_str = format!("{state:?}");
        assert!(debug_str.contains("<redacted>"));
        assert!(debug_str.contains("event#"), "{debug_str}");
        assert!(debug_str.contains("pin_order: Some(1)"));
        assert!(debug_str.contains("is_muted: false"));
    }

    #[test]
    fn invitation_debug_redacts_mls_group_id() {
        let invitation = Invitation {
            mls_group_id: GroupId::from_slice(&[0x11; 8]),
            circle_name: "Family Circle".to_string(),
            inviter_pubkey: "pubkey456789012345".to_string(),
            invited_at: 9000,
        };

        crate::assert_debug_redacted!(
            &invitation,
            "Invitation",
            &["Family Circle", "pubkey456789012345", "9000"]
        );
        let debug_str = format!("{invitation:?}");
        assert!(debug_str.contains("<redacted>"));
        assert!(debug_str.contains("peer#"), "{debug_str}");
    }

    #[test]
    fn invitation_debug_omits_a_real_inviter_pubkey_entirely() {
        // A prefix of an identifier is still an identifier (Security Rule 15),
        // so a real 64-char key must not survive at ANY truncation — which the
        // sibling test's short fixture cannot tell apart from a prefixing impl.
        let pubkey = "9c4f1a2b3d5e6f708192a3b4c5d6e7f8091a2b3c4d5e6f7081920a1b2c3d4e5f";
        let invitation = Invitation {
            mls_group_id: GroupId::from_slice(&[0x11; 8]),
            circle_name: "Family Circle".to_string(),
            inviter_pubkey: pubkey.to_string(),
            invited_at: 9000,
        };

        crate::assert_debug_redacted!(&invitation, "Invitation", &[pubkey]);
        let debug_str = format!("{invitation:?}");
        assert!(!debug_str.contains(&pubkey[..8]), "{debug_str}");
        assert!(!debug_str.contains(&pubkey[..4]), "{debug_str}");
    }

    #[test]
    fn invitation_debug_does_not_panic_on_a_non_ascii_pubkey() {
        // Nothing in the type constrains `inviter_pubkey` to hex, and the
        // truncation this impl used to do panicked when byte 16 landed
        // mid-character (it does here: the ideograph is three bytes) — inside a
        // `Debug` impl, i.e. inside whatever was logging. Aliasing removes the
        // slicing, and this test keeps it removed.
        let pubkey = "\u{7530}".repeat(64);
        let invitation = Invitation {
            mls_group_id: GroupId::from_slice(&[0x11; 8]),
            circle_name: "Family Circle".to_string(),
            inviter_pubkey: pubkey.clone(),
            invited_at: 9000,
        };
        let debug_str = format!("{invitation:?}");
        assert!(debug_str.contains("peer#"), "{debug_str}");
        assert!(!debug_str.contains(&pubkey), "{debug_str}");
    }

    #[test]
    fn circle_clone() {
        let circle = Circle {
            mls_group_id: GroupId::from_slice(&[1, 2, 3]),
            nostr_group_id: [0x99; 32],
            display_name: "Clone Test".to_string(),
            circle_type: CircleType::DirectShare,
            relays: vec!["wss://r1.com".to_string()],
            created_at: 100,
            updated_at: 200,
        };

        let cloned = circle.clone();
        assert_eq!(cloned.display_name, "Clone Test");
        assert_eq!(cloned.circle_type, CircleType::DirectShare);
        assert_eq!(cloned.nostr_group_id, [0x99; 32]);
        // The ORIGINAL must survive the clone. Without this, `let cloned =
        // circle` (a move) satisfies every assertion above, so the test would
        // still pass with the `Clone` impl removed — i.e. it would prove nothing
        // about the trait it is named for.
        assert_eq!(circle.display_name, cloned.display_name);
        assert_eq!(circle.circle_type, cloned.circle_type);
        assert_eq!(circle.nostr_group_id, cloned.nostr_group_id);
        assert_eq!(circle.mls_group_id, cloned.mls_group_id);
        assert_eq!(circle.relays, cloned.relays);
        assert_eq!(circle.created_at, cloned.created_at);
        assert_eq!(circle.updated_at, cloned.updated_at);
    }

    #[test]
    fn circle_membership_clone() {
        let membership = CircleMembership {
            mls_group_id: GroupId::from_slice(&[1]),
            status: MembershipStatus::Accepted,
            inviter_pubkey: Some("abc".to_string()),
            invited_at: 100,
            responded_at: Some(200),
        };

        let cloned = membership.clone();
        assert_eq!(cloned.status, MembershipStatus::Accepted);
        assert_eq!(cloned.inviter_pubkey, Some("abc".to_string()));
        assert_eq!(cloned.responded_at, Some(200));
        // See `circle_clone`: reading the original AFTER the clone is what makes
        // this a `Clone` test rather than a move that any type would satisfy.
        assert_eq!(membership.status, cloned.status);
        assert_eq!(membership.inviter_pubkey, cloned.inviter_pubkey);
        assert_eq!(membership.responded_at, cloned.responded_at);
        assert_eq!(membership.mls_group_id, cloned.mls_group_id);
        assert_eq!(membership.invited_at, cloned.invited_at);
    }

    #[test]
    fn circle_with_members_debug() {
        let cwm = CircleWithMembers {
            engine_state: CircleEngineState::Live,
            circle: Circle {
                mls_group_id: GroupId::from_slice(&[1]),
                nostr_group_id: [0; 32],
                display_name: "Test".to_string(),
                circle_type: CircleType::LocationSharing,
                relays: vec![],
                created_at: 0,
                updated_at: 0,
            },
            membership: CircleMembership {
                mls_group_id: GroupId::from_slice(&[1]),
                status: MembershipStatus::Accepted,
                inviter_pubkey: None,
                invited_at: 0,
                responded_at: None,
            },
            members: vec![],
        };

        let debug_str = format!("{cwm:?}");
        assert!(debug_str.contains("CircleWithMembers"));
    }

    #[test]
    fn member_key_package_debug_redacts_the_event_and_relays() {
        use nostr::prelude::FinalizeEvent;
        let keys = nostr::prelude::Keys::generate();
        let signed_event =
            nostr::prelude::EventBuilder::new(nostr::prelude::Kind::Custom(443), "test-content")
                .finalize(&keys)
                .unwrap();

        let mkp = MemberKeyPackage {
            key_package_event: signed_event,
            inbox_relays: vec!["wss://relay.example.com".to_string()],
            nip65_relays: vec!["wss://nip65.example.com".to_string()],
            nip65_write_relays: vec!["wss://nip65-write.example.com".to_string()],
        };

        crate::assert_debug_redacted!(
            &mkp,
            "MemberKeyPackage",
            &[
                "test-content",
                "wss://relay.example.com",
                "wss://nip65.example.com",
                "wss://nip65-write.example.com",
                &mkp.key_package_event.pubkey.to_hex(),
                &mkp.key_package_event.id.to_hex(),
            ]
        );
        let debug_str = format!("{mkp:?}");
        assert!(debug_str.contains("MemberKeyPackage"));
        assert!(debug_str.contains("<redacted>"));
        assert!(debug_str.contains(r#"inbox_relays: "1""#), "{debug_str}");
        assert!(debug_str.contains(r#"nip65_relays: "1""#), "{debug_str}");
        assert!(
            debug_str.contains(r#"nip65_write_relays: "1""#),
            "{debug_str}"
        );
        assert!(
            !debug_str.contains("test-content"),
            "key_package_event content should be redacted"
        );
        assert!(
            !debug_str.contains("wss://relay.example.com"),
            "inbox relay URLs should not appear in debug output"
        );
        assert!(
            !debug_str.contains("wss://nip65.example.com"),
            "NIP-65 relay URLs should not appear in debug output"
        );
    }

    const RECIPIENT_PUBKEY: &str =
        "c3f9a1b20d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8";

    #[test]
    fn gift_wrapped_welcome_debug_redacts_recipient_and_event() {
        use nostr::prelude::FinalizeEvent;
        let keys = nostr::prelude::Keys::generate();
        let signed_event = nostr::prelude::EventBuilder::new(
            nostr::prelude::Kind::Custom(1059),
            "wrapped-content",
        )
        .finalize(&keys)
        .unwrap();

        let gww = GiftWrappedWelcome {
            recipient_pubkey: RECIPIENT_PUBKEY.to_string(),
            recipient_relays: vec!["wss://relay.example.com".to_string()],
            event: signed_event,
        };

        crate::assert_debug_redacted!(
            &gww,
            "GiftWrappedWelcome",
            &[
                RECIPIENT_PUBKEY,
                "wrapped-content",
                "wss://relay.example.com",
                &gww.event.id.to_hex(),
            ]
        );
        let debug_str = format!("{gww:?}");
        assert!(debug_str.contains("GiftWrappedWelcome"));
        assert!(
            !debug_str.contains(RECIPIENT_PUBKEY),
            "recipient_pubkey should be redacted"
        );
        assert!(debug_str.contains("<redacted>"));
        assert!(
            debug_str.contains(r#"recipient_relays: "1""#),
            "{debug_str}"
        );
        assert!(
            !debug_str.contains("wrapped-content"),
            "event content should be redacted"
        );
    }

    #[test]
    fn circle_config_new_defaults() {
        let config = CircleConfig::new("My Circle");
        assert_eq!(config.name, "My Circle");
        assert!(config.description.is_none());
        assert_eq!(config.circle_type, CircleType::LocationSharing);
        assert!(config.relays.is_empty());
    }

    #[test]
    fn production_default_relays_constant() {
        assert!(!PRODUCTION_DEFAULT_RELAYS.is_empty());
        for relay in PRODUCTION_DEFAULT_RELAYS {
            assert!(relay.starts_with("wss://"));
        }
    }

    /// The inbox seed is the account seed, in its order, less the one relay
    /// that gates gift-wrap reads, then a relay of another implementation (the
    /// fixture's record is pinned by `tests/inbox_default_read_gating.rs`).
    #[test]
    fn the_inbox_seed_is_the_account_seed_less_read_gated_relays_then_ditto() {
        let less_gated: Vec<&str> = PRODUCTION_DEFAULT_RELAYS
            .iter()
            .copied()
            .filter(|relay| *relay != "wss://relay.damus.io")
            .chain(["wss://relay.ditto.pub"])
            .collect();
        assert_eq!(PRODUCTION_INBOX_RELAYS, less_gated.as_slice());
        assert!(
            PRODUCTION_DEFAULT_RELAYS.contains(&"wss://relay.damus.io"),
            "non-vacuity: the gated relay stays in the account seed"
        );
        assert_eq!(default_inbox_relays(), less_gated);
    }

    #[test]
    fn default_relays_returns_production_list_by_default() {
        // No override installed in this test process (set_default_relays_for_test
        // is install-once and may have run in a sibling test; if it has, the
        // returned list is the override and we cannot assert equality with the
        // production constant. Either way the returned list must be non-empty
        // and contain only wss:// URLs).
        let relays = default_relays();
        assert!(!relays.is_empty());
        for relay in &relays {
            assert!(
                relay.starts_with("wss://") || relay.starts_with("ws://"),
                "unexpected scheme in {relay}"
            );
        }
    }

    #[test]
    fn set_default_relays_for_test_rejects_empty_list() {
        // Empty input must be rejected without touching the OnceLock.
        let err = set_default_relays_for_test(vec![]).expect_err("empty input must error");
        assert!(err.to_lowercase().contains("non-empty"));
    }

    // ==================== Circle-name sanitization ====================

    /// Every invisible character `sanitize_display_name` deliberately KEEPS.
    ///
    /// These are the residual with which one circle name can still render
    /// identically to another and compare unequal — the reason the picker's
    /// disambiguator must compare FOLDED circle names, not sanitized ones.
    const KEPT_INVISIBLES: &[char] = &[
        '\u{200C}',  // ZWNJ — Persian/Urdu spelling
        '\u{200D}',  // ZWJ — Devanagari conjuncts, emoji glue
        '\u{200E}',  // LRM
        '\u{200F}',  // RLM
        '\u{061C}',  // ALM
        '\u{FE0F}',  // VS-16
        '\u{E0041}', // a tag character
    ];

    #[test]
    fn a_bidi_override_never_survives_into_a_rendered_circle_name() {
        // RLO makes the rendered order differ from the string; its effect IS
        // the attack, so it is stripped rather than kept.
        assert_eq!(sanitize_circle_name("Fam\u{202E}ily".to_string()), "Family");
    }

    #[test]
    fn zero_width_padding_never_survives_into_a_rendered_circle_name() {
        // The whole point of the padding is that these two render the same
        // while comparing unequal. After sanitization they ARE equal, so the
        // picker's exact-equality comparison is sound for this class.
        assert_eq!(
            sanitize_circle_name("Fam\u{200B}ily".to_string()),
            sanitize_circle_name("Family".to_string())
        );
    }

    #[test]
    fn the_strip_runs_before_the_cap() {
        // 48 letters, each preceded by a zero-width space: 96 grapheme
        // clusters unsanitized, 48 after the strip. Capping first would end
        // the name at 24 letters — i.e. padding would decide where a circle
        // name stops.
        let padded = "\u{200B}a".repeat(crate::directory::DISPLAY_NAME_MAX_GRAPHEMES);
        assert_eq!(
            sanitize_circle_name(padded),
            "a".repeat(crate::directory::DISPLAY_NAME_MAX_GRAPHEMES)
        );
    }

    #[test]
    fn a_remote_circle_name_is_capped() {
        let long = "x".repeat(crate::directory::DISPLAY_NAME_MAX_GRAPHEMES * 4);
        assert_eq!(
            sanitize_circle_name(long).chars().count(),
            crate::directory::DISPLAY_NAME_MAX_GRAPHEMES
        );
    }

    #[test]
    fn a_circle_name_with_nothing_renderable_left_is_empty_not_blank_looking() {
        // `is_empty()` must be TRUE, so a renderer can fall through to its own
        // placeholder. A kept-but-invisible name would pass `!is_empty()` and
        // Dart's `trim()` does not remove LRM either.
        let name = sanitize_circle_name("\u{200E}\u{200C}\u{FE0F}".to_string());
        assert!(name.is_empty(), "expected empty, got {name:?}");
    }

    #[test]
    fn a_legitimate_name_keeps_its_orthography_and_its_emoji() {
        // The strip must not damage the names the keep-list exists for.
        assert_eq!(
            sanitize_circle_name("می\u{200C}رود".to_string()),
            "می\u{200C}رود"
        );
        assert_eq!(
            sanitize_circle_name("Family \u{2764}\u{FE0F}".to_string()),
            "Family \u{2764}\u{FE0F}"
        );
    }

    #[test]
    fn the_search_fold_collapses_every_invisible_the_sanitizer_keeps() {
        // Defect 1(3): sanitization alone does NOT make two visually identical
        // circle names compare equal, because the keep-list characters survive
        // it by design. `fold_for_search` strips all of them, which is what
        // makes it the right normalisation for the picker's disambiguator to
        // compare on. A character added to the sanitizer's keep-list without a
        // matching entry in `is_invisible` fails here.
        let plain = crate::directory::fold_for_search(&sanitize_circle_name("Family".to_string()));
        for kept in KEPT_INVISIBLES {
            let spoofed = sanitize_circle_name(format!("Fam{kept}ily"));
            assert_ne!(
                spoofed, "Family",
                "{kept:?} is expected to SURVIVE sanitization — that is the residual"
            );
            assert_eq!(
                crate::directory::fold_for_search(&spoofed),
                plain,
                "the fold must collapse {kept:?}, or the disambiguator stays spoofable"
            );
        }
    }
}
