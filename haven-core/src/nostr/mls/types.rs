//! Shared types for the Marmot "Dark Matter" MLS integration.
//!
//! This module re-exports the value types Haven's MLS surface needs from the
//! Dark Matter crate set (`cgka-traits` / `marmot-session`) and defines the
//! Haven-local location wrappers.
//!
//! # `GroupId` compatibility shim
//!
//! The Dark Matter [`GroupId`] (`cgka_traits::types::GroupId`) constructs from
//! bytes via `GroupId::new(bytes)` and reads via `as_slice()` / `into_bytes()`
//! — it does **not** expose the old MDK `from_slice` / `to_vec` pair. Haven has
//! many `GroupId::from_slice(&bytes)` call sites (circle storage, tests), so
//! [`GroupIdExt`] restores `from_slice` as an extension over the new type. The
//! byte contract is identical; bring [`GroupIdExt`] into scope to use it.

// ── Dark Matter re-exports (the DM-3 consumer surface) ───────────────────────
pub use cgka_engine::openmls_projection::OpenMlsContentKind;
pub use cgka_traits::app_components::{AppComponentData, ACCOUNT_IDENTITY_PROOF_COMPONENT_ID};
pub use cgka_traits::engine::{GroupEvent, GroupStateChange, KeyPackage, SendIntent};
pub use cgka_traits::engine_state::{EpochState, PendingStateRef};
pub use cgka_traits::group::{Group as MlsGroup, Member as MlsMember, ProtocolProfile};
pub use cgka_traits::ingest::{
    DeferralLineage, InboundResourceLimit, IngestOutcome, InputRejectionCategory, LocalIngestState,
    ProposalRejectionCategory, StaleReason,
};
pub use cgka_traits::message::{MessageRecord, MessageState};
pub use cgka_traits::transport::TransportMessage;
pub use cgka_traits::types::{EpochId, GroupId, MemberId, MessageId};
pub use marmot_session::{AccountDeviceEffects, AccountIngestEffects};
pub use nostr::prelude::Event;

// ── Typed engine errors — MATCHED, NEVER FORMATTED ───────────────────────────
//
// Gated because these two are the one pair of Dark Matter types whose own
// renderings are Rule-15 identifiers: `EngineError::ForkedEpoch`'s derived
// `Debug` prints a real MLS group id, and its `#[error(…)]` Display prints two
// ABSOLUTE epochs. Production never sees them — every shipped path flattens
// through `map_mls_err`, which is and stays the redaction boundary. They exist
// here for exactly one consumer, the receive path's typed test seam,
// whose caller classifies an undecryptable event by MATCHING the variant.
//
// The consuming rule, which is not negotiable: match, never format. No `{:?}`,
// no `{e:?}`, no `.unwrap()`/`.expect()` on a `Result<_, SessionError>`, no
// `assert!(…, "{e}")` — a classification may carry only a value-free verdict.
#[cfg(any(test, feature = "test-utils"))]
pub use cgka_traits::error::EngineError;
#[cfg(any(test, feature = "test-utils"))]
pub use marmot_session::SessionError;

use crate::nostr::NostrError;

// ── MDK errors: a fixed code, never their own text ───────────────────────────

/// A fixed, Haven-renderable code for an MDK error value.
///
/// MDK's `Display` prints group-id and member hex and absolute epochs, so no
/// MDK error's text crosses this boundary: only the code does (Security Rules
/// 8 and 15; tracker T-DISPLAY).
pub(crate) trait MdkErrorKind {
    fn kind(&self) -> &'static str;
}

impl MdkErrorKind for cgka_traits::error::EngineError {
    /// MDK's own `privacy_safe_kind`, unwrapped one layer further for
    /// storage so a busy database stays distinguishable from a durable fault.
    fn kind(&self) -> &'static str {
        match self {
            Self::Storage(e) => e.kind(),
            other => other.privacy_safe_kind(),
        }
    }
}

impl MdkErrorKind for cgka_traits::storage::StorageError {
    /// `StorageError` has no `privacy_safe_kind` upstream (tracker
    /// T-STORAGE-KIND), so Haven names its variants itself.
    fn kind(&self) -> &'static str {
        match self {
            Self::NotFound => "storage_not_found",
            Self::AlreadyExists => "storage_already_exists",
            Self::SnapshotMissing(_) => "storage_snapshot_missing",
            Self::TimelineCursorExpired => "storage_timeline_cursor_expired",
            Self::InvalidAttachmentBody(_) => "storage_invalid_attachment_body",
            Self::Busy(_) => "storage_busy",
            Self::Corruption(_) => "storage_corruption",
            Self::Capacity(_) => "storage_capacity",
            Self::Closed(_) => "storage_closed",
            Self::UnsupportedSchemaVersion { .. } => "storage_unsupported_schema_version",
            Self::Backend(_) => "storage_backend",
            Self::Serialization(_) => "storage_serialization",
        }
    }
}

impl MdkErrorKind for marmot_session::SessionError {
    fn kind(&self) -> &'static str {
        match self {
            Self::Engine(e) => e.kind(),
        }
    }
}

impl MdkErrorKind for marmot_session::AccountError {
    /// The transport, routing and `KeyPackage` arms carry relay URLs and
    /// relay-authored text, so each is its arm's name and nothing else.
    fn kind(&self) -> &'static str {
        match self {
            Self::Session(e) => e.kind(),
            Self::Engine(e) => e.kind(),
            Self::Transport(_) => "transport",
            Self::TransportRouting(_) => "transport_routing",
            Self::KeyPackage(_) => "key_package_publish",
            Self::ClockSkewBlocked => "clock_skew_blocked",
            Self::KeyPackageRotationInProgress => "key_package_rotation_in_progress",
            Self::KeyPackageAnnouncementPending => "key_package_announcement_pending",
            Self::InvalidDeviceRosterEdit => "invalid_device_roster_edit",
            Self::WrongAccountDelivery => "wrong_account_delivery",
            _ => "account",
        }
    }
}

impl MdkErrorKind for cgka_traits::error::PeelerError {
    fn kind(&self) -> &'static str {
        "peeler"
    }
}

/// Maps any engine, session, runtime or peeler error into Haven's MLS-error
/// bucket, keeping the fixed code and nothing else.
#[allow(clippy::needless_pass_by_value)] // by value so it can be a `map_err` argument
pub(crate) fn map_mls_err<E: MdkErrorKind>(e: E) -> NostrError {
    NostrError::MdkError(e.kind())
}

/// Maps a `storage-sqlite` failure into Haven's redacted storage-error bucket.
#[must_use]
#[allow(clippy::needless_pass_by_value)] // by value so it can be a `map_err` argument
pub fn map_storage_err(e: cgka_traits::storage::StorageError) -> NostrError {
    NostrError::StorageError(e.kind().to_string())
}

// ── Haven-local ingest screening ─────────────────────────────────────────────

/// Why Haven's own receiver-side screen rejected an inbound event BEFORE the
/// MLS engine ever saw it.
///
/// Fieldless (`Copy`) — carries no timestamp, event id, group id, or ciphertext,
/// so its derived `Debug` is leak-free by construction (Security Rules 4/6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum PreAuthRejection {
    /// The PURE, pre-engine screen refused the event: it is not group traffic
    /// (any kind but 445 — a Welcome enters only through `accept_welcome`), or
    /// it could not be converted into a transport message
    /// (the session's `event_to_transport_message`):
    /// a missing, duplicated, valueless or wrong-width `h`/`p` routing tag, an
    /// unsupported kind, or a self-reported id that does not match the event's
    /// own hash.
    ///
    /// That screen reads only already-materialized envelope fields. It never
    /// touches key material, never looks at the base64 `content`, and never
    /// reaches the engine — so a failure here says how the event was *signed*,
    /// decided before anything authenticated anything.
    ///
    /// **Only that screen may produce this.** An engine-side or
    /// decryption-side failure MUST stay an `Err`: reclassifying it here would
    /// convert a hold into a skip for input that has already touched secrets,
    /// which is precisely the primitive the cursor design exists to deny (see
    /// [`ScreenedIngest::RejectedBeforeAuth`]).
    Malformed,
}

/// The disposition of one inbound Nostr event handed to
/// the session's `process_event`.
///
/// # Why this type exists
///
/// [`IngestOutcome`] and [`StaleReason`] are re-exported straight from the
/// upstream `cgka-traits` crate, so Haven cannot add a variant to either to
/// signal "my own local policy dropped this before the engine ran". Folding a
/// local drop into one of the engine's own outcomes is exactly the bug this type
/// removes: `Stale` means *the engine looked at the message and terminally
/// handled it*, which every receive plane reads as "safe to advance my sync
/// cursor past this event". A locally screened event has been AUTHENTICATED BY
/// NOTHING — not its signature, not its ephemeral author, not its ciphertext —
/// so its `created_at` is entirely attacker-chosen and must never become a
/// persisted cursor value.
///
/// Splitting the two dispositions into distinct variants makes the compiler,
/// not a code reviewer, responsible for every call site: there is no field to
/// forget to read and no default that means "advance".
pub enum ScreenedIngest {
    /// The event reached the engine. The carried [`AccountIngestEffects`] holds the
    /// engine's own [`IngestOutcome`] (`Processed` / `Stale` / `Buffered`) and
    /// any drained events or publish work; the caller's normal cursor rules
    /// apply.
    Ingested(Box<AccountIngestEffects>),
    /// Haven's local receiver-side screen rejected the event before any MLS
    /// authentication ran.
    ///
    /// Terminal — do not retry, do not surface, do not drain convergence — but
    /// **not evidence about the event**, in EITHER direction. Callers MUST NOT
    /// advance a sync cursor to (or past) this event's `created_at`: one forged
    /// event would otherwise push the persisted REQ floor forward and strand
    /// every legitimate event below it, permanently and across restarts. Nor may
    /// they hold a cursor back at it: there is no un-applied message to come
    /// back for, and a hold-back is the same denial bought from the other end —
    /// one forged event, minted for free by any observer of the circle's public
    /// `#h`, pinning the window open indefinitely.
    RejectedBeforeAuth(PreAuthRejection),
}

impl ScreenedIngest {
    /// The engine's [`AccountIngestEffects`], or `None` when the local pre-auth screen
    /// rejected the event.
    ///
    /// Deliberately an [`Option`] and not a defaulting accessor: a caller that
    /// ignores the `None` arm loses the effects (fails safe) instead of
    /// inheriting a synthetic "engine said stale" (fails open).
    #[must_use]
    pub fn ingested(self) -> Option<AccountIngestEffects> {
        match self {
            Self::Ingested(effects) => Some(*effects),
            Self::RejectedBeforeAuth(_) => None,
        }
    }
}

/// Whether a fetched `KeyPackage` event can be invited
/// (the session's `key_package_admission`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyPackageAdmission {
    /// It passes MDK's admission check for the target (a new circle, or the
    /// named existing one).
    Admissible,
    /// It is a pre-migration package — a kind-443, or a Legacy-profile 30443:
    /// the person needs to update Haven before they can be invited.
    NeedsUpdate,
    /// It fails admission for any other reason (expired, missing a required
    /// capability, malformed).
    Unusable,
}

/// What a `KeyPackage` must be to be invited into one target: a new Haven
/// circle, or one existing circle.
///
/// MDK's own admission snapshot (`KeyPackageRequirements`, v0.10.4
/// `cgka-engine/src/key_package.rs:192-221`, "used to filter discovery
/// candidates before ranking"), read once by
/// the session's `key_package_admission_rule`.
///
/// `Debug` is hand-written: no MDK value is formatted (Security Rule 15).
#[derive(Clone)]
pub struct KeyPackageAdmissionRule(pub(crate) cgka_engine::key_package::KeyPackageRequirements);

impl KeyPackageAdmissionRule {
    /// Whether `package` passes MDK's admission check for the target:
    /// identity, lifetime, profile, ciphersuite and every capability the
    /// target requires. MDK's refusal carries a capability list and free
    /// text, so only the verdict leaves here.
    #[must_use]
    pub fn admits(&self, package: &KeyPackage) -> bool {
        self.0.validate(package).is_ok()
    }
}

impl std::fmt::Debug for KeyPackageAdmissionRule {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeyPackageAdmissionRule")
            .finish_non_exhaustive()
    }
}

/// What accepting a held Welcome did
/// (the session's `accept_welcome`).
pub enum WelcomeAcceptance {
    /// The engine ingested it; the effects carry `GroupJoined` when it joined.
    Ingested(Box<AccountIngestEffects>),
    /// The Welcome can never be processed on this device — its `KeyPackage`'s
    /// private bundle is gone, it is invalid, misaddressed or already
    /// processed: every `IngestOutcome::Ignored` MDK answers a Welcome with.
    /// Only a new invitation can add this device.
    NeedsNewInvite,
    /// The Welcome would replace a group this device still holds — a removal
    /// it never saw, or a fork — which MDK applies only on the user's explicit
    /// confirmation (`LocalIngestState::RejoinConfirmationRequired`).
    RejoinConfirmationRequired,
    /// This device already processed this Welcome and still holds the group it
    /// joined live: an earlier accept whose circle rows never committed. The
    /// effects carry whatever the engine handed back with the answer.
    AlreadyJoined {
        /// The group the earlier accept joined.
        group_id: GroupId,
        /// The batch the answer came with.
        effects: Box<AccountDeviceEffects>,
    },
}

/// The effects carry the joined group's id and its first events, so they never
/// render (Rule 15).
impl std::fmt::Debug for WelcomeAcceptance {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Ingested(_) => f.debug_tuple("Ingested").field(&"<redacted>").finish(),
            Self::NeedsNewInvite => f.write_str("NeedsNewInvite"),
            Self::RejoinConfirmationRequired => f.write_str("RejoinConfirmationRequired"),
            Self::AlreadyJoined { .. } => f.write_str("AlreadyJoined { .. }"),
        }
    }
}

// Presence-only: never prints the drained `GroupEvent`s (decrypted inner
// locations) or the publish work (whose `h` tag carries the `nostr_group_id`).
impl std::fmt::Debug for ScreenedIngest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Ingested(_) => f.debug_tuple("Ingested").field(&"<redacted>").finish(),
            Self::RejectedBeforeAuth(reason) => {
                f.debug_tuple("RejectedBeforeAuth").field(reason).finish()
            }
        }
    }
}

/// A group's roster plus the verdict on whether it may be persisted.
///
/// Produced by
/// the session's `converged_member_pubkeys`.
///
/// Deliberately three variants rather than `Option<Vec<String>>`, because the
/// two non-roster cases are opposite caller obligations: a group whose commit is
/// still in flight invalidates the WHOLE read (its roster is the engine's
/// optimistic projection, and a union built from it would record people who may
/// never become members), while a group the engine simply does not hold is
/// nothing to read and must be skipped. Collapsing them costs either a silently
/// wrong union or a reconcile that never runs.
#[derive(Clone, PartialEq, Eq)]
pub enum ConvergedRoster {
    /// The group is settled — the stored and projected epochs agree and no
    /// resolvable convergence input is outstanding — and this is its roster.
    Converged {
        /// `Member.id` (the Nostr identity key) hex-encoded, lowercase. Never
        /// `Member.credential`, which is the MLS leaf SIGNATURE key: upstream's
        /// own field doc calls `id` the "signature public key", but
        /// `marmot_members` fills `id` from `basic.identity()` and `credential`
        /// from `m.signature_key` (`cgka-engine/src/group_lifecycle.rs:946-951`).
        member_pubkeys_hex: Vec<String>,
        /// Whether THIS device has been removed from the group and the removal
        /// is still canonical. The listed people are then former co-members, not
        /// current ones — the flag clears on an authenticated re-join, or when
        /// branch selection supersedes the removal that set it.
        removed: bool,
    },
    /// A commit is staged, in flight, or buffered: any roster read now is the
    /// engine's optimistic post-merge projection, not applied state.
    NotConverged,
    /// The engine holds no live group under this id — never seen, deleted, or
    /// quarantined at session-open hydration (which is deliberately
    /// indistinguishable from unknown on every accessor).
    Absent,
}

/// The roster is the circle's member keys, and its length a member count: only
/// the count's bucket renders (Rule 15).
impl std::fmt::Debug for ConvergedRoster {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Converged {
                member_pubkeys_hex,
                removed,
            } => f
                .debug_struct("Converged")
                .field("members", &log_alias::bucket(member_pubkeys_hex.len()))
                .field("removed", removed)
                .finish(),
            Self::NotConverged => f.write_str("NotConverged"),
            Self::Absent => f.write_str("Absent"),
        }
    }
}

/// Extension trait restoring the old MDK `GroupId::from_slice` constructor over
/// the Dark Matter [`GroupId`].
///
/// The new engine names the constructor `GroupId::new`; Haven's persistence and
/// test code call `GroupId::from_slice`. This trait maps one to the other with
/// no change in the byte contract. `GroupId::as_slice()` and `into_bytes()`
/// already exist natively, so only the constructor needs a shim.
pub trait GroupIdExt {
    /// Builds a [`GroupId`] from a byte slice (alias for `GroupId::new`).
    #[must_use]
    fn from_slice(bytes: &[u8]) -> Self;
}

impl GroupIdExt for GroupId {
    fn from_slice(bytes: &[u8]) -> Self {
        Self::new(bytes.to_vec())
    }
}

/// Configuration for creating a location sharing group.
///
/// This is a simplified configuration focused on location sharing use cases.
/// The name/description become the group's `marmot.group.profile.v1` component,
/// the relays become the `marmot.transport.nostr.routing.v1` component, and the
/// admins bootstrap the group's initial admin set (the creator is always an
/// admin implicitly).
#[derive(Clone)]
pub struct LocationGroupConfig {
    /// Name of the family/group (e.g., "Smith Family")
    pub name: String,
    /// Optional description
    pub description: String,
    /// Relay URLs for the group
    pub relays: Vec<String>,
    /// Admin public keys (hex-encoded)
    pub admins: Vec<String>,
}

impl LocationGroupConfig {
    /// Creates a new location group configuration.
    ///
    /// # Example
    ///
    /// ```
    /// use haven_core::nostr::mls::types::LocationGroupConfig;
    ///
    /// let config = LocationGroupConfig::new("Smith Family")
    ///     .with_description("Our family location sharing group")
    ///     .with_relay("wss://relay.example.com");
    /// ```
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            description: String::new(),
            relays: Vec::new(),
            admins: Vec::new(),
        }
    }

    /// Sets the group description.
    #[must_use]
    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = description.into();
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

    /// Adds an admin public key (hex-encoded).
    #[must_use]
    pub fn with_admin(mut self, admin_pubkey: impl Into<String>) -> Self {
        self.admins.push(admin_pubkey.into());
        self
    }
}

/// Result of interpreting an ordered engine [`GroupEvent`] for the location
/// sharing use case.
///
/// The Dark Matter engine emits a rich `GroupEvent` stream from `ingest` /
/// `advance_convergence`; Haven folds the location-relevant subset into this
/// enum. Unlike the old `MessageProcessingResult`-derived taxonomy, stale /
/// duplicate / out-of-order handling is entirely engine-internal (surfaced as
/// [`IngestOutcome::Stale`] / [`IngestOutcome::Buffered`] on the ingest call),
/// so this type carries only application-visible outcomes.
pub enum LocationMessageResult {
    /// A decrypted inner application message (a location update).
    Location {
        /// The sender's public key (hex-encoded, from the MLS-authenticated
        /// member id).
        sender_pubkey: String,
        /// The decrypted inner content (the location JSON payload).
        content: String,
        /// The MLS group ID this message belongs to.
        group_id: GroupId,
        /// The MLS epoch the message was authenticated at.
        epoch: u64,
    },
    /// The local client joined a group via an accepted welcome.
    Joined {
        /// The MLS group ID that was joined.
        group_id: GroupId,
    },
    /// A durable, MLS-authenticated change to group state (membership, admin,
    /// rename, retention) or an epoch advance the receiver should react to.
    GroupUpdate {
        /// The MLS group ID that was updated.
        group_id: GroupId,
    },
    /// A previously-surfaced application message or state change was withdrawn
    /// because branch selection superseded the commit that produced it. The
    /// caller must treat the earlier change as if it never happened.
    Invalidated {
        /// The MLS group ID whose prior output was withdrawn.
        group_id: GroupId,
    },
    /// The group entered the unrecoverable state; the UI must block send/mutate.
    Unrecoverable {
        /// The MLS group ID that is now unrecoverable.
        group_id: GroupId,
    },
}

impl LocationMessageResult {
    /// The circle this result is about.
    ///
    /// Exhaustive on purpose: a folded batch is not single-group (the engine's
    /// effect buffers are global), so every consumer that has to name a circle
    /// reads it from the RESULT, and a new variant without one breaks
    /// compilation here instead of silently inheriting an ambient id.
    #[must_use]
    pub const fn group_id(&self) -> &GroupId {
        match self {
            Self::Location { group_id, .. }
            | Self::Joined { group_id }
            | Self::GroupUpdate { group_id }
            | Self::Invalidated { group_id }
            | Self::Unrecoverable { group_id } => group_id,
        }
    }
}

impl std::fmt::Debug for LocationMessageResult {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            // The epoch goes with the rest: an absolute epoch number tells one
            // circle's history apart from another's (Rule 15).
            Self::Location { .. } => f
                .debug_struct("Location")
                .field("sender_pubkey", &"<redacted>")
                .field("content", &"<redacted>")
                .field("group_id", &"<redacted>")
                .field("epoch", &"<redacted>")
                .finish(),
            Self::Joined { .. } => f
                .debug_struct("Joined")
                .field("group_id", &"<redacted>")
                .finish(),
            Self::GroupUpdate { .. } => f
                .debug_struct("GroupUpdate")
                .field("group_id", &"<redacted>")
                .finish(),
            Self::Invalidated { .. } => f
                .debug_struct("Invalidated")
                .field("group_id", &"<redacted>")
                .finish(),
            Self::Unrecoverable { .. } => f
                .debug_struct("Unrecoverable")
                .field("group_id", &"<redacted>")
                .finish(),
        }
    }
}

// ── Stuck convergence inputs (the outbound send gate) ────────────────────────

/// How old a stored convergence input must be before re-delivery can no longer
/// resolve it.
///
/// A kind-445 application message published by a current Haven build carries a
/// NIP-40 `expiration` of `created_at + LOCATION_MESSAGE_RETENTION_SECS`, so a
/// conformant relay has deleted the event by then, and `nostr-relay-pool` drops
/// a copy that is still served before any subscriber sees it; both judge by
/// their own clock, and [`RECEIVER_EXPIRATION_GRACE_SECS`] is the slack Haven
/// adds on top for a relay whose clock runs behind (the pool itself allows
/// none).
///
/// # This is a heuristic about the relay, not a proof about the event
///
/// A relay reads each event's OWN `expiration` tag; this constant reasons from
/// a message's `created_at` and Haven's own retention policy. Another
/// Marmot client in the same circle may declare a LONGER
/// `message-retention.v1` (0x8005), so its 445s can outlive
/// `created_at + 228 s` on a relay and still be redeliverable when this rule
/// calls them unresolvable. The cost of that mismatch is bounded and is not a
/// correctness risk: at worst one peer location update is dropped that could
/// have been re-fetched — the same outcome as any missed publish cycle, healed
/// by the sender's next one. It is emphatically NOT a fork risk, because the
/// rule is only ever applied to application messages, which change no group
/// state (see the session's `sweep_unresolvable_inputs`).
///
/// [`RECEIVER_EXPIRATION_GRACE_SECS`]: crate::location::ttl::RECEIVER_EXPIRATION_GRACE_SECS
pub const UNRESOLVABLE_INPUT_MAX_AGE_SECS: u64 =
    crate::location::ttl::LOCATION_MESSAGE_RETENTION_SECS
        + crate::location::ttl::RECEIVER_EXPIRATION_GRACE_SECS;

/// Whether an event stamped `created_at_secs` is past the point where a relay
/// still holds it, as judged at `now_secs`.
///
/// STRICTLY greater: at precisely [`UNRESOLVABLE_INPUT_MAX_AGE_SECS`] the row is
/// still inside the slack, so the sweep must not have disposed of it yet.
/// Saturating, so a `created_at` in the future is simply never old.
#[must_use]
pub const fn beyond_relay_retention(created_at_secs: u64, now_secs: u64) -> bool {
    now_secs.saturating_sub(created_at_secs) > UNRESOLVABLE_INPUT_MAX_AGE_SECS
}

/// What one pass of
/// the session's `sweep_unresolvable_inputs`
/// found and did.
///
/// Counts only — no group ids, message ids, epochs or payloads — so the derived
/// `Debug` is leak-free by construction (Security Rules 4/6/8) and the whole
/// struct can be surfaced to the UI and to logs unredacted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ConvergenceSweep {
    /// Stored APPLICATION-message rows given the terminal
    /// [`MessageState::Failed`](cgka_traits::message::MessageState) disposition
    /// because the relay can no longer redeliver them.
    pub disposed_messages: usize,
    /// Durably queued outbound location intents deleted. A queued fix is
    /// always stale by the time anything reads it — it is queued only because
    /// the circle could not send — so the next cadence tick's position is
    /// strictly better. Membership intents are never counted here.
    pub discarded_intents: usize,
    /// Rows still gating outbound sends after the pass — the engine's own
    /// `Created`/`Retryable` commit-or-application predicate, mirrored.
    pub gating_rows: usize,
}

impl ConvergenceSweep {
    /// Whether no stored input still gates outbound sends.
    ///
    /// EXACTLY the engine's own `has_unresolved_convergence_inputs` predicate,
    /// negated — same states, same content kinds, same future horizon, and the
    /// same per-group rewind window the engine resolves (stored policy if one
    /// is persisted, else the session's). So `true` here means the next send
    /// will encrypt rather than queue, and it is safe for a UI to say so.
    #[must_use]
    pub const fn is_settled(&self) -> bool {
        self.gating_rows == 0
    }

    /// Accumulates another group's pass into this one.
    pub const fn absorb(&mut self, other: Self) {
        self.disposed_messages += other.disposed_messages;
        self.discarded_intents += other.discarded_intents;
        self.gating_rows += other.gating_rows;
    }
}

/// A replacement Welcome MDK holds for the user's consent: it would discard
/// this device's still-active copy of its group.
///
/// **No `Debug`, deliberately**: it names a group, a Welcome and its author,
/// and carries the token.
#[derive(Clone)]
pub struct RejoinOffer {
    /// The Welcome's transport id, which MDK keys the offer by: the first
    /// gift wrap it arrived in.
    pub welcome_id: MessageId,
    /// The group it would join again.
    pub group_id: GroupId,
    /// Its MLS-authenticated author.
    pub welcomer: MemberId,
    /// The token of the local branch a consent discards.
    pub local_state_token: Vec<u8>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converged_roster_debug_redacts_the_members_and_buckets_their_count() {
        const ALICE: &str = "7e7e9c42a91bfef19fa929e5fda1b72e0ebc1a4c1141673e2794234d86addf4e";
        const BOB: &str = "c4b5e2f0a1d3968774b2f1e0d9c8b7a6f5e4d3c2b1a09f8e7d6c5b4a39281706";
        let roster = ConvergedRoster::Converged {
            member_pubkeys_hex: vec![ALICE.to_owned(), BOB.to_owned()],
            removed: false,
        };
        assert!(format!("{roster:?}").contains("members: \"2-4\""));
        crate::assert_debug_redacted!(
            roster,
            "ConvergedRoster",
            marker = "Converged",
            &[ALICE, BOB]
        );
    }

    /// The rule wraps an MDK value whose derived `Debug` prints the profile,
    /// the ciphersuite and every required capability id.
    #[tokio::test]
    async fn key_package_admission_rule_debug_redacts_the_requirements() {
        use crate::nostr::mls::host::tests::{circle_request, Party};
        let party = Party::open();
        let rule = KeyPackageAdmissionRule(
            party
                .host
                .reading()
                .await
                .expect("a runtime")
                .create_key_package_requirements(&circle_request(
                    &[cgka_traits::TransportEndpoint(
                        "wss://relay.example".to_owned(),
                    )],
                    vec![],
                ))
                .unwrap_or_else(|_| panic!("the rule for a new circle")),
        );
        crate::assert_debug_redacted!(
            &rule,
            "KeyPackageAdmissionRule",
            &["GroupCapabilities", "ciphersuite", "required", "Current"]
        );
    }

    /// Every rendering a log line or an FFI error string makes of a mapped MDK
    /// error: `NostrError`'s own, and `CircleError`'s, which is what the FFI
    /// hands Dart. Panics naming the rendering that carries any `planted` text,
    /// or a hex run of eight or more.
    fn assert_no_mdk_error_sink_carries(mapped: NostrError, planted: &[String]) {
        let mut renders = vec![
            mapped.to_string(),
            format!("{mapped:?}"),
            mapped.code().to_owned(),
        ];
        let surfaced = crate::circle::CircleError::from(mapped);
        renders.extend([surfaced.to_string(), format!("{surfaced:?}")]);
        for rendered in renders {
            for needle in planted {
                assert!(
                    !rendered.contains(needle.as_str()),
                    "{rendered:?} carries {needle:?}"
                );
            }
            let longest_hex_run = rendered
                .split(|c: char| !c.is_ascii_hexdigit())
                .map(str::len)
                .max()
                .unwrap_or(0);
            assert!(longest_hex_run < 8, "{rendered:?} carries a hex run");
        }
    }

    /// Absolute epochs are Rule-15 identifiers, and MDK prints them in
    /// `Display`: `ForkedEpoch` and `PeelerError::StaleEpoch` do, and
    /// `Backend`/`Other`/`Serialize` and storage failures carry free text that
    /// can quote an epoch beside a group id. None of it may reach a sink.
    #[test]
    fn mdk_errors_reach_no_sink_with_an_epoch() {
        use cgka_traits::error::EngineError;
        use cgka_traits::storage::StorageError;
        use marmot_session::{AccountError, SessionError};
        const LAST: u64 = 918_273;
        const CONFLICTING: u64 = 918_274;
        let group = GroupId::new(vec![0xA7; 32]);
        let group_hex = hex::encode(group.as_slice());
        let quoted = format!("group {group_hex} at epoch {LAST}");
        let planted = [
            LAST.to_string(),
            CONFLICTING.to_string(),
            group_hex[..8].to_owned(),
            "167, 167".to_owned(),
        ];
        let stale = || cgka_traits::error::PeelerError::StaleEpoch {
            message_epoch: EpochId(LAST),
            context_epoch: EpochId(CONFLICTING),
        };
        let engine = |e: EngineError| map_mls_err(SessionError::Engine(e));
        for mapped in [
            engine(EngineError::ForkedEpoch {
                group_id: group,
                last_stable: EpochId(LAST),
                conflicting_epoch: EpochId(CONFLICTING),
            }),
            engine(EngineError::Peeler(stale())),
            map_mls_err(stale()),
            engine(EngineError::AppMessageEpochMismatch {
                expected: EpochId(LAST),
                current: EpochId(CONFLICTING),
            }),
            engine(EngineError::AppMessageEpochUnsettled {
                expected: EpochId(LAST),
            }),
            engine(EngineError::Backend(quoted.clone())),
            engine(EngineError::Other(quoted.clone())),
            engine(EngineError::Serialize(quoted.clone())),
            map_mls_err(SessionError::from(StorageError::SnapshotMissing(
                quoted.clone(),
            ))),
            map_mls_err(AccountError::Engine(EngineError::Backend(quoted.clone()))),
            map_mls_err(AccountError::Session(SessionError::Engine(
                EngineError::Other(quoted.clone()),
            ))),
            map_storage_err(StorageError::Backend(quoted)),
        ] {
            assert_no_mdk_error_sink_carries(mapped, &planted);
        }
    }

    /// `StorageError` has no upstream `privacy_safe_kind` (tracker
    /// T-STORAGE-KIND): every variant must cross as its own fixed code, so a
    /// busy database stays distinguishable from a durable fault, and none may
    /// carry the free text MDK's storage layer puts beside it.
    #[test]
    fn every_storage_error_crosses_as_its_own_fixed_code() {
        use cgka_traits::error::EngineError;
        use cgka_traits::storage::StorageError;
        use marmot_session::{AccountError, SessionError};
        let quoted = "group a7a7a7a7a7a7 at epoch 918273".to_owned();
        let variants = || {
            [
                StorageError::NotFound,
                StorageError::AlreadyExists,
                StorageError::SnapshotMissing(quoted.clone()),
                StorageError::TimelineCursorExpired,
                StorageError::InvalidAttachmentBody("a body"),
                StorageError::Busy(quoted.clone()),
                StorageError::Corruption(quoted.clone()),
                StorageError::Capacity(quoted.clone()),
                StorageError::Closed(quoted.clone()),
                StorageError::UnsupportedSchemaVersion {
                    found: 918_273,
                    latest_supported: 918_272,
                },
                StorageError::Backend(quoted.clone()),
                StorageError::Serialization(quoted.clone()),
            ]
        };
        let count = variants().len();
        let mut codes = std::collections::BTreeSet::new();
        for (variant, again) in variants().into_iter().zip(variants()) {
            let code = variant.kind();
            assert!(code.starts_with("storage_"), "{code}");
            assert!(!code.chars().any(|c| c.is_ascii_digit()), "{code}");
            codes.insert(code);
            assert!(matches!(
                map_mls_err(SessionError::Engine(EngineError::Storage(variant))),
                NostrError::MdkError(engine_code) if engine_code == code
            ));
            assert!(matches!(
                map_mls_err(AccountError::Engine(EngineError::Storage(again))),
                NostrError::MdkError(account_code) if account_code == code
            ));
        }
        assert_eq!(codes.len(), count, "two variants share a code");
    }

    /// The runtime's own refusals cross as their arm's name.
    #[test]
    fn a_runtime_refusal_crosses_as_its_arms_fixed_name() {
        use marmot_session::AccountError;
        for (refusal, code) in [
            (AccountError::ClockSkewBlocked, "clock_skew_blocked"),
            (
                AccountError::KeyPackageRotationInProgress,
                "key_package_rotation_in_progress",
            ),
            (
                AccountError::KeyPackageAnnouncementPending,
                "key_package_announcement_pending",
            ),
            (
                AccountError::InvalidDeviceRosterEdit,
                "invalid_device_roster_edit",
            ),
            (AccountError::WrongAccountDelivery, "wrong_account_delivery"),
        ] {
            assert!(matches!(
                map_mls_err(refusal),
                NostrError::MdkError(crossed) if crossed == code
            ));
        }
    }

    /// A member is a pubkey, and MDK's `InvalidCredentialIdentity` quotes
    /// free text that can carry one; it may not reach a sink.
    /// `UnknownMember` also holds a member, but `map_mls_err` keeps only the
    /// fixed code, so it has no rendering here that could carry one.
    #[test]
    fn an_mdk_error_naming_a_member_never_formats_the_member() {
        use cgka_traits::error::EngineError;
        let keys = nostr::prelude::Keys::generate();
        let member_hex = keys.public_key().to_hex();
        let planted = [member_hex[..8].to_owned()];
        assert_no_mdk_error_sink_carries(
            map_mls_err(marmot_session::SessionError::Engine(
                EngineError::InvalidCredentialIdentity(format!("identity {member_hex}")),
            )),
            &planted,
        );
    }

    /// MDK rejects an invitee whose `KeyPackage` advertises RFC 9420's
    /// forbidden default capabilities, carrying the invitee's member id.
    #[test]
    fn invalid_key_package_capabilities_never_formats_the_member() {
        use cgka_traits::error::EngineError;
        let keys = nostr::prelude::Keys::generate();
        let member_hex = keys.public_key().to_hex();
        let planted = [member_hex[..8].to_owned()];
        let mapped = map_mls_err(marmot_session::SessionError::Engine(
            EngineError::InvalidKeyPackageCapabilities {
                member: MemberId::new(keys.public_key().to_bytes().to_vec()),
            },
        ));
        assert!(
            matches!(
                mapped,
                NostrError::MdkError("invalid_key_package_capabilities")
            ),
            "the typed kind survives the boundary, so a caller can still route on it"
        );
        assert_no_mdk_error_sink_carries(mapped, &planted);
    }

    #[test]
    fn welcome_acceptance_debug_redacts_the_joined_group() {
        let group = GroupId::new(vec![0xAB; 32]);
        let accepted = WelcomeAcceptance::Ingested(Box::new(AccountIngestEffects {
            outcome: IngestOutcome::Processed,
            effects: AccountDeviceEffects {
                events: vec![GroupEvent::GroupCreated {
                    group_id: group.clone(),
                }],
                pending_convergence: vec![group.clone()],
                ..AccountDeviceEffects::default()
            },
            left_object_unpersisted: false,
            deferred_ratchet_tree_welcome: None,
        }));
        crate::assert_debug_redacted!(
            accepted,
            "WelcomeAcceptance",
            marker = "Ingested",
            &[hex::encode(group.as_slice()).as_str()]
        );
        crate::assert_debug_redacted!(
            WelcomeAcceptance::NeedsNewInvite,
            "WelcomeAcceptance",
            marker = "NeedsNewInvite",
            &[hex::encode(group.as_slice()).as_str()]
        );
        crate::assert_debug_redacted!(
            WelcomeAcceptance::AlreadyJoined {
                group_id: group.clone(),
                effects: Box::new(AccountDeviceEffects {
                    pending_convergence: vec![group.clone()],
                    ..AccountDeviceEffects::default()
                }),
            },
            "WelcomeAcceptance",
            marker = "AlreadyJoined",
            &[hex::encode(group.as_slice()).as_str()]
        );
    }

    #[test]
    fn a_pre_auth_rejection_carries_no_engine_effects() {
        // The fail-safe accessor: a rejection cannot hand back a synthetic
        // engine result, which is what a defaulting accessor would do and what
        // the cursor planes would then read as "advance past this".
        let screened = ScreenedIngest::RejectedBeforeAuth(PreAuthRejection::Malformed);
        let rendered = format!("{screened:?}");
        assert!(
            screened.ingested().is_none(),
            "a pre-auth rejection must carry no engine effects"
        );
        assert!(rendered.contains("RejectedBeforeAuth"));
    }

    /// The `Ingested` arm carries the engine's drained `GroupEvent`s (decrypted
    /// inner locations) and the publish work whose `h` tag is the
    /// `nostr_group_id`; neither may render (Rule 15). The rejection arm carries
    /// a fieldless reason, which may.
    #[test]
    fn screened_ingest_debug_redacts_the_ingest_effects() {
        let screened = ScreenedIngest::RejectedBeforeAuth(PreAuthRejection::Malformed);
        let rendered = format!("{screened:?}");
        assert!(rendered.contains("RejectedBeforeAuth"));
        assert!(rendered.contains("Malformed"));

        // A POPULATED `Ingested`: a drained location payload and the group id
        // and sender it arrived under. None of the three may render.
        let ingested = ScreenedIngest::Ingested(Box::new(AccountIngestEffects {
            outcome: IngestOutcome::Processed,
            left_object_unpersisted: false,
            effects: AccountDeviceEffects {
                events: vec![GroupEvent::MessageReceived {
                    group_id: GroupId::from_slice(&[0xAB; 32]),
                    message_id: MessageId::new(vec![0xEF; 32]),
                    sender: MemberId::new(vec![0xCD; 32]),
                    sender_leaf_index: None,
                    epoch: EpochId(1_234_567),
                    payload: b"SECRET_COORDS_12.3456789".to_vec(),
                    retention: None,
                    authority: None,
                    encrypted_media_secret: None,
                }],
                pending_convergence: vec![GroupId::from_slice(&[0xAB; 32])],
                ..AccountDeviceEffects::default()
            },
            deferred_ratchet_tree_welcome: None,
        }));
        crate::assert_debug_redacted!(
            ingested,
            "ScreenedIngest",
            marker = "Ingested",
            &[
                "SECRET_COORDS_12.3456789",
                &"ab".repeat(32),
                &"cd".repeat(32),
                &"ef".repeat(32),
                "1234567"
            ]
        );
        // Premise, asserted AFTER the rendering (the accessor consumes the
        // value): the arm really carried effects, so the absences above are
        // attributable to the impl and not to an empty value.
        assert!(ingested.ingested().is_some());
    }

    #[test]
    fn group_id_ext_from_slice_matches_new() {
        let a = GroupId::from_slice(&[1, 2, 3, 4]);
        let b = GroupId::new(vec![1, 2, 3, 4]);
        assert_eq!(a, b);
        assert_eq!(a.as_slice(), &[1, 2, 3, 4]);
    }

    #[test]
    fn location_group_config_builder_pattern() {
        let config = LocationGroupConfig::new("Test Family")
            .with_description("Test description")
            .with_relay("wss://relay1.example.com")
            .with_relay("wss://relay2.example.com")
            .with_admin("abc123");

        assert_eq!(config.name, "Test Family");
        assert_eq!(config.description, "Test description");
        assert_eq!(config.relays.len(), 2);
        assert_eq!(config.admins.len(), 1);
    }

    #[test]
    fn location_group_config_with_relays() {
        let relays = vec!["wss://r1.com", "wss://r2.com"];
        let config = LocationGroupConfig::new("Test").with_relays(relays);
        assert_eq!(config.relays.len(), 2);
    }

    #[test]
    fn location_message_result_debug_redacts_group_id_and_epoch() {
        let result = LocationMessageResult::Location {
            sender_pubkey: "b".repeat(64),
            content: r#"{"lat":12.3456789}"#.to_string(),
            group_id: GroupId::from_slice(&[9, 9, 9]),
            epoch: 7_654_321,
        };
        crate::assert_debug_redacted!(
            result,
            "LocationMessageResult",
            marker = "Location",
            &[&"b".repeat(64), "12.3456789", "090909", "7654321"]
        );
    }

    #[test]
    fn beyond_relay_retention_is_strict_at_the_boundary() {
        let created = 1_000_000_u64;
        let boundary = created + UNRESOLVABLE_INPUT_MAX_AGE_SECS;

        // One second before the boundary and AT it, the row is still inside the
        // clock-skew slack, so the sweep must not have disposed of it.
        assert!(!beyond_relay_retention(created, boundary - 1));
        assert!(!beyond_relay_retention(created, boundary));
        // One second past it, the row can never be resolved by re-delivery.
        assert!(beyond_relay_retention(created, boundary + 1));
    }

    #[test]
    fn beyond_relay_retention_never_fires_for_a_future_timestamp() {
        // An outer `created_at` is chosen by whoever signed the event, so a
        // forged future stamp must saturate rather than wrap into "ancient".
        assert!(!beyond_relay_retention(u64::MAX, 0));
        assert!(!beyond_relay_retention(2_000, 1_000));
    }

    #[test]
    fn unresolvable_input_max_age_is_relay_retention_plus_clock_skew_slack() {
        assert_eq!(
            UNRESOLVABLE_INPUT_MAX_AGE_SECS,
            crate::location::ttl::LOCATION_MESSAGE_RETENTION_SECS
                + crate::location::ttl::RECEIVER_EXPIRATION_GRACE_SECS,
            "the sweep's horizon is how long a relay may still serve the event, \
             plus clock-skew slack; shorter disposes of rows a redelivery could \
             still resolve"
        );
    }

    #[test]
    fn convergence_sweep_absorbs_and_reports_settlement() {
        let mut total = ConvergenceSweep::default();
        assert!(total.is_settled());

        total.absorb(ConvergenceSweep {
            disposed_messages: 2,
            discarded_intents: 1,
            gating_rows: 0,
        });
        assert!(total.is_settled());

        total.absorb(ConvergenceSweep {
            disposed_messages: 1,
            discarded_intents: 0,
            gating_rows: 3,
        });
        assert_eq!(total.disposed_messages, 3);
        assert_eq!(total.discarded_intents, 1);
        assert_eq!(total.gating_rows, 3);
        assert!(!total.is_settled());
    }

    #[test]
    fn convergence_sweep_debug_carries_no_identifiers() {
        let debug = format!(
            "{:?}",
            ConvergenceSweep {
                disposed_messages: 1,
                discarded_intents: 2,
                gating_rows: 3,
            }
        );
        assert!(debug.contains("disposed_messages: 1"));
        // Structural: the type has no id-bearing field to leak. Assert the shape
        // so a later field addition has to face this test.
        assert_eq!(
            debug,
            "ConvergenceSweep { disposed_messages: 1, discarded_intents: 2, gating_rows: 3 }"
        );
    }

    #[test]
    fn location_message_result_group_update_and_invalidated_redact() {
        for result in [
            LocationMessageResult::GroupUpdate {
                group_id: GroupId::from_slice(&[1]),
            },
            LocationMessageResult::Invalidated {
                group_id: GroupId::from_slice(&[2]),
            },
            LocationMessageResult::Joined {
                group_id: GroupId::from_slice(&[3]),
            },
            LocationMessageResult::Unrecoverable {
                group_id: GroupId::from_slice(&[4]),
            },
        ] {
            let debug_str = format!("{result:?}");
            assert!(debug_str.contains("<redacted>"));
        }
    }
}
