//! Storage methods for user-configurable relay preferences.
//!
//! Extends [`CircleStorage`] with CRUD operations for the `user_relays`,
//! `user_settings`, and `published_events` tables defined in
//! [`CircleStorage::initialize_schema`]. These methods power Haven's
//! customizable relay list feature; see also [`crate::circle::relay_prefs`].
//!
//! # Privacy and security notes
//!
//! * URLs are normalized through [`nostr::prelude::RelayUrl::parse`] before insertion,
//!   so duplicate-with-trailing-slash inserts collide on the `UNIQUE
//!   (url, relay_type)` constraint instead of producing two rows.
//! * `ws://` is rejected at the storage boundary as defense-in-depth — the
//!   relay manager also rejects it, but storing one would surface in the UI.
//!   The sole exception is the debug-only hermetic-test path: a `ws://`
//!   loopback / emulator-host relay is accepted IFF the install-once
//!   [`crate::relay::allow_ws_loopback_for_test`] opt-in is armed (the same
//!   flag + host allowlist the relay manager consults). In release builds
//!   the opt-in is unreachable and every `ws://` is rejected unconditionally.
//! * URLs containing `user:pass@` are rejected to prevent credential leakage
//!   into logs, error messages, or relay-side observability.
//! * The seeding sentinels ([`SEEDED_KEY`], [`PROFILE_SEEDED_KEY`]) are
//!   checked by *presence*, not by the row count of `user_relays` — a user who
//!   legitimately removes a default relay must not have it re-added by the
//!   next defensive seed.
//! * Each category seeds from its OWN default pool
//!   ([`default_relays_for`]). The profile category must never be seeded from
//!   the account seed: those relays already carry the user's encrypted
//!   location traffic, and pointing profile lookups at them would collapse the
//!   two planes into one observer's view.

// Single-shot SQLite ops naturally hold the lock to completion; the parent
// module already disables this lint at the file level for storage.rs.
#![allow(clippy::significant_drop_tightening)]

use std::collections::BTreeSet;

use chrono::Utc;
use nostr::prelude::{EventId, PublicKey, RelayUrl};
use rusqlite::{params, Connection, OptionalExtension};

use super::contamination::ContaminationSource;
use super::error::{CircleError, RelayInputRejection, Result};
use super::location_pool::relay_authority;
use super::relay_prefs::RelayType;
use super::storage::CircleStorage;
use super::storage_contamination::record_relay_category_on;
use super::types::{default_inbox_relays, default_relays};

/// Sentinel key in `user_settings` that records whether seeding of the
/// **account-seed categories** ([`RelayType::Inbox`], [`RelayType::KeyPackage`])
/// has run.
///
/// The `_v1` suffix leaves room for a future "rotate the default set" pass
/// (`_v2` would be set after a one-shot upgrade-time re-seed if we ever
/// change the relay defaults returned by [`default_relays`]).
pub const SEEDED_KEY: &str = "relay_prefs_seeded_v1";

/// Sentinel key in `user_settings` that records whether the
/// [`RelayType::Profile`] category has been seeded.
///
/// # Why a second sentinel instead of bumping [`SEEDED_KEY`] to `_v2`
///
/// [`SEEDED_KEY`] is checked by presence, so every install that predates the
/// profile category already has it set — a single sentinel would skip profile
/// seeding forever for exactly the users who have never had profile relays.
///
/// The alternative, bumping to `_v2` with a one-shot upgrade, is strictly more
/// dangerous. The `_v2` path re-enters the seeding routine for an install whose
/// account-seed rows are already *user-edited*, so its correctness depends
/// entirely on the routine remembering to insert profile rows ONLY. Any later
/// maintainer who "simplifies" it back into one loop over every category
/// silently re-adds a default the user deliberately removed, and the
/// `seed_does_not_reapply_after_user_remove_and_restart` invariant dies quietly
/// — no compile error, no failing assertion on a fresh install.
///
/// Two independent, monotonic, presence-checked sentinels make each category
/// group's seed self-contained: a group is seeded at most once, ever, and an
/// upgrade cannot touch rows belonging to a group whose sentinel is already
/// set. That property holds structurally rather than by careful coding.
pub const PROFILE_SEEDED_KEY: &str = "relay_prefs_profile_seeded_v1";

/// Sentinel key in `user_settings` recording that
/// [`CircleStorage::retire_gated_inbox_seed`] has run: once, whatever it found,
/// so a user who adds the retired relay back keeps it.
pub const INBOX_SEED_GATE_RETIRED_KEY: &str = "inbox_seed_gate_retired_v1";

/// The inbox list every install was seeded with before the inbox seed left out
/// relays that gate kind-1059 reads ([`crate::circle::PRODUCTION_INBOX_RELAYS`]).
const RETIRED_INBOX_SEED: [&str; 3] = [
    "wss://relay.damus.io",
    "wss://relay.primal.net",
    "wss://nos.lol",
];

/// The relay of [`RETIRED_INBOX_SEED`] that withholds kind-1059 reads from a
/// client that does not authenticate.
const READ_GATED_INBOX_SEED_RELAY: &str = "wss://relay.damus.io";

/// `user_settings` key that toggles publishing of the NIP-65 relay list
/// (kind 10002), built from the `KeyPackage` relay slot. The key's name
/// predates the retirement of kind 10051.
pub const PUBLISH_KP_RELAY_LIST_KEY: &str = "publish_keypackage_relay_list";

/// `user_settings` key that toggles publishing of kind 10050.
pub const PUBLISH_INBOX_RELAY_LIST_KEY: &str = "publish_inbox_relay_list";

/// One row of the `user_relays` table.
#[derive(Clone, PartialEq, Eq)]
pub struct UserRelayRow {
    /// Normalized relay URL (always `wss://` in production; a `ws://`
    /// loopback host may be stored only in debug builds with the
    /// [`crate::relay::allow_ws_loopback_for_test`] opt-in armed).
    pub url: String,
    /// Category this relay belongs to.
    pub relay_type: RelayType,
    /// Insertion timestamp (Unix seconds).
    pub created_at: i64,
}

/// One row of the `published_events` table.
#[derive(Clone, PartialEq, Eq)]
pub struct PublishedEventRecord {
    /// Nostr event kind.
    pub kind: u16,
    /// `d` tag (empty for non-addressable replaceable events).
    pub d_tag: String,
    /// Event id (32 bytes).
    pub event_id: EventId,
    /// Author pubkey (32 bytes, x-only).
    pub pubkey: PublicKey,
    /// When the event was published (Unix seconds).
    pub published_at: i64,
}

/// Normalizes a user-supplied relay URL.
///
/// Performs the following steps:
///
/// 1. Trims surrounding whitespace.
/// 2. Rejects empty input with [`CircleError::InvalidRelayInput`].
/// 3. Rejects URLs containing `user:pass@` to avoid credential leakage.
/// 4. Delegates to [`nostr::prelude::RelayUrl::parse`] for canonical handling of IDN,
///    case, ports, and trailing slashes on the root.
/// 5. Rejects a URL whose PARSED scheme is plaintext `ws`, however the input
///    spelled it ([`crate::relay::url_norm::may_dial`], the policy every
///    connect path uses). The debug-only
///    [`crate::relay::allow_ws_loopback_for_test`] opt-in relaxes this for
///    loopback / emulator hosts only; release builds always reject.
///
/// The returned string is the canonical form returned by `RelayUrl::parse`.
///
/// # Errors
///
/// Returns [`CircleError::InvalidRelayInput`] for any rejected input, carrying
/// the fieldless [`RelayInputRejection`] whose sentence the FFI surfaces
/// verbatim — Dart routes the user-facing message off it.
pub fn normalize_url(input: &str) -> Result<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(RelayInputRejection::Empty.into());
    }
    if trimmed.contains('@') {
        // RelayUrl::parse accepts `user:pass@host` — reject up front so
        // credentials never reach storage, logs, or error messages.
        return Err(RelayInputRejection::Credentials.into());
    }
    let parsed = RelayUrl::parse(trimmed)
        .map_err(|_| CircleError::from(RelayInputRejection::Unparseable))?;
    // Plaintext is refused on the PARSED scheme, by the one policy the relay
    // manager and the live-sync engine dial by, so the storage add path and
    // the connect paths relax `ws` together (debug-only loopback opt-in) and
    // never independently: no plaintext relay can be stored, and so none can
    // be advertised in a relay list or a circle's routing. `RelayUrl::parse`
    // accepts both schemes and several spellings of each.
    if !crate::relay::url_norm::may_dial(&parsed) {
        return Err(RelayInputRejection::PlaintextWs.into());
    }
    // Defense in depth — lowercase the scheme + authority ourselves so
    // case-only differing URLs deduplicate on the UNIQUE (url, relay_type)
    // index. `nostr::RelayUrl::parse` does some canonicalization but does
    // not always lowercase the host on every nostr-sdk version, and may
    // preserve a trailing slash on the root path which would also defeat
    // the UNIQUE constraint.
    let canonical = parsed.to_string();
    // Delegate the final form to the SINGLE shared implementation. Relay URLs
    // are compared as set members both here (the `UNIQUE (url, relay_type)`
    // index) and in the profile plane's contamination exclusion; a second
    // normalizer that drifted from this one would let a contaminated relay
    // survive exclusion and start receiving profile traffic.
    Ok(crate::relay::url_norm::canonicalize(&canonical))
}

/// Returns the default relay pool for one category.
///
/// This dispatch is load-bearing for the profile/location plane separation, so
/// it is a single named function rather than an inline `default_relays()` call
/// repeated at each seed/restore/reset site:
///
/// * [`RelayType::KeyPackage`] — the account seed ([`default_relays`]).
/// * [`RelayType::Inbox`] — the inbox seed ([`default_inbox_relays`]): the
///   account seed less every relay that will not serve the user's gift-wrapped
///   welcomes back to a client that does not authenticate.
/// * [`RelayType::Profile`] — the curated profile pool
///   ([`crate::profile::profile_relay_pool_default`] — the EFFECTIVE set, so a
///   hermetic test override is honoured), which is
///   disjoint from the account seed AND the discovery plane by construction
///   (pinned by `tests/profile_plane_separation.rs`).
///
/// Seeding the profile category from [`default_relays`] would be the quiet
/// failure mode of this whole feature: the UI would show an editable "Profile
/// relays" list, the plane-separation code would run, and every profile query
/// would still go to the same three relays that see the user's location
/// traffic. The `match` is exhaustive so a new category cannot default into the
/// wrong pool by omission — it fails to compile instead.
#[must_use]
pub fn default_relays_for(relay_type: RelayType) -> Vec<String> {
    match relay_type {
        RelayType::Inbox => default_inbox_relays(),
        RelayType::KeyPackage => default_relays(),
        RelayType::Profile => crate::profile::profile_relay_pool_default(),
    }
}

impl CircleStorage {
    /// Seeds default relays on first launch, per category group.
    ///
    /// Two independent sentinel keys gate two independent groups:
    ///
    /// * [`SEEDED_KEY`] gates [`RelayType::Inbox`] + [`RelayType::KeyPackage`],
    ///   seeded from the inbox seed and the account seed.
    /// * [`PROFILE_SEEDED_KEY`] gates [`RelayType::Profile`], seeded from the
    ///   curated profile pool.
    ///
    /// Splitting them is what lets an install that predates the profile
    /// category still receive profile relays on upgrade: its [`SEEDED_KEY`] is
    /// already set, but [`PROFILE_SEEDED_KEY`] is not. See that constant's docs
    /// for why this is preferred over a `_v2` sentinel bump.
    ///
    /// Idempotent per group: subsequent calls observe the sentinels and
    /// short-circuit. Crucially, the sentinels are the signal — never row
    /// presence in `user_relays`. A user who removes a default relay must not
    /// have it re-added by the next defensive seed, in ANY category.
    ///
    /// All inserts and both sentinel writes happen in a single transaction so
    /// a partial failure cannot leave the user "half seeded."
    ///
    /// # Returns
    ///
    /// `true` if seeding wrote rows for at least one group on this call;
    /// `false` if both sentinels were already set.
    ///
    /// # Errors
    ///
    /// Returns [`CircleError::Storage`] if the lock cannot be acquired and
    /// [`CircleError::Database`] for `SQLite` errors.
    pub fn seed_defaults_if_unseeded(&self) -> Result<bool> {
        let mut conn = self
            .conn()
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;

        let account_seeded = conn
            .query_row(
                "SELECT value FROM user_settings WHERE key = ?1",
                params![SEEDED_KEY],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .is_some();
        let profile_seeded = conn
            .query_row(
                "SELECT value FROM user_settings WHERE key = ?1",
                params![PROFILE_SEEDED_KEY],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .is_some();
        if account_seeded && profile_seeded {
            return Ok(false);
        }

        let now = crate::util::unix_now_secs();
        let tx = conn.transaction()?;
        // Use INSERT OR IGNORE throughout so a partially-completed prior
        // attempt (where a sentinel never made it but rows did) doesn't error.
        if !account_seeded {
            let inbox = default_relays_for(RelayType::Inbox);
            for relay in &inbox {
                tx.execute(
                    "INSERT OR IGNORE INTO user_relays (url, relay_type, created_at) VALUES (?1, ?2, ?3)",
                    params![relay, RelayType::Inbox.as_str(), now],
                )?;
            }
            let key_package = default_relays_for(RelayType::KeyPackage);
            for relay in &key_package {
                tx.execute(
                    "INSERT OR IGNORE INTO user_relays (url, relay_type, created_at) VALUES (?1, ?2, ?3)",
                    params![relay, RelayType::KeyPackage.as_str(), now],
                )?;
            }
            // Contamination ledger (append-only): seeding an account-seed
            // category IS the moment those relays are committed to carrying this
            // account's gift wraps and KeyPackages, so they are permanently
            // excluded from the profile pool from here on. Recorded inside the
            // SAME transaction as the rows themselves, so the ledger can never
            // lag the configuration it describes.
            record_relay_category_on(&tx, &inbox, RelayType::Inbox, now)?;
            record_relay_category_on(&tx, &key_package, RelayType::KeyPackage, now)?;
            tx.execute(
                "INSERT OR IGNORE INTO user_settings (key, value) VALUES (?1, '1')",
                params![SEEDED_KEY],
            )?;
        }
        if !profile_seeded {
            // Profile rows ONLY. This branch runs on upgrade for installs whose
            // account-seed rows are already user-edited; touching them here
            // would resurrect relays the user deliberately removed.
            //
            // And deliberately NO contamination record: this category IS the
            // profile pool. `ContaminationSource::for_relay_type` gives a caller
            // no source value for it, so the omission is structural rather than
            // a rule someone has to remember here.
            for relay in default_relays_for(RelayType::Profile) {
                tx.execute(
                    "INSERT OR IGNORE INTO user_relays (url, relay_type, created_at) VALUES (?1, ?2, ?3)",
                    params![relay, RelayType::Profile.as_str(), now],
                )?;
            }
            tx.execute(
                "INSERT OR IGNORE INTO user_settings (key, value) VALUES (?1, '1')",
                params![PROFILE_SEEDED_KEY],
            )?;
        }
        tx.commit()?;
        Ok(true)
    }

    /// Removes retired curated relays from the Profile category (startup
    /// migration; see [`crate::profile::RETIRED_PROFILE_RELAYS`]).
    ///
    /// The seeded Profile rows OUTLIVE the curated constant:
    /// [`Self::usable_profile_relays`] unions the stored rows with the current
    /// pool on every call, so on an upgraded install a relay retired from
    /// `PRODUCTION_PROFILE_RELAYS` would keep its rendezvous-hash slot and
    /// every author assigned to it would stay unresolvable — the exact field
    /// failure the retirement was made to fix. Deleting the rows moves ONLY
    /// the authors that were assigned to them (the HRW no-churn property).
    ///
    /// Scoped to [`RelayType::Profile`]: the same URL in another category is a
    /// different plane's concern and is left alone. Runs on every launch and is
    /// naturally idempotent (each row exists at most once). The deliberate
    /// consequence is that a retired relay cannot be re-added even by hand —
    /// an entry leaves the retired list only by re-passing vetting, the same
    /// bar the pool itself is held to.
    ///
    /// When rows were actually pruned, the unknown-profile retry backoff is
    /// reset in the same transaction: those authors earned their backoff
    /// against relays that just left the ranking, so holding them to it would
    /// delay their re-resolution for no reason.
    ///
    /// # Errors
    ///
    /// Returns [`CircleError::Storage`] if the lock cannot be acquired and
    /// [`CircleError::Database`] for `SQLite` errors.
    pub fn prune_retired_profile_relays(&self) -> Result<usize> {
        let retired = crate::profile::retired_profile_relays();
        if retired.is_empty() {
            return Ok(0);
        }
        let mut conn = self
            .conn()
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        let tx = conn.transaction()?;
        let mut removed = 0usize;
        for url in &retired {
            removed += tx.execute(
                "DELETE FROM user_relays WHERE url = ?1 AND relay_type = ?2",
                params![url, RelayType::Profile.as_str()],
            )?;
        }
        if removed > 0 {
            tx.execute(
                "UPDATE profiles SET miss_count = 0, next_retry_at = 0 WHERE state = ?1",
                params![crate::profile::ProfileState::Unknown.as_db_value()],
            )?;
        }
        tx.commit()?;
        Ok(removed)
    }

    /// Turns an inbox list that is still exactly the seed every install got
    /// before the inbox seed left the read-gated relay out into the current
    /// inbox seed: that relay's row goes and any seed relay missing is added
    /// (startup migration, once per install).
    ///
    /// That relay serves a Welcome back only to a reader that answers its
    /// NIP-42 challenge, and the inbox seed prefers relays that need no such
    /// proof ([`crate::circle::PRODUCTION_INBOX_RELAYS`]). The stored rows are
    /// compared, canonicalised, as a SET with
    /// [`RETIRED_INBOX_SEED`]: an inbox list the user changed in any way — a
    /// relay added or removed — is theirs and is left alone. The sentinel is
    /// written either way, in the same transaction, so the check never runs
    /// again and a user who adds the relay back keeps it. The next relay-list
    /// heal republishes the new kind 10050.
    ///
    /// # Returns
    ///
    /// The number of inbox rows removed.
    ///
    /// # Errors
    ///
    /// Returns [`CircleError::Storage`] if the lock cannot be acquired and
    /// [`CircleError::Database`] for `SQLite` errors.
    pub fn retire_gated_inbox_seed(&self) -> Result<usize> {
        let mut conn = self
            .conn()
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        let tx = conn.transaction()?;
        let retired = tx
            .query_row(
                "SELECT value FROM user_settings WHERE key = ?1",
                params![INBOX_SEED_GATE_RETIRED_KEY],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .is_some();
        if retired {
            return Ok(0);
        }
        let rows = tx
            .prepare("SELECT url FROM user_relays WHERE relay_type = ?1")?
            .query_map(params![RelayType::Inbox.as_str()], |row| {
                row.get::<_, String>(0)
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let stored: BTreeSet<String> = rows
            .iter()
            .map(|url| crate::relay::url_norm::canonicalize(url))
            .collect();
        let old_seed: BTreeSet<String> = RETIRED_INBOX_SEED
            .iter()
            .map(|url| crate::relay::url_norm::canonicalize(url))
            .collect();
        let gated = crate::relay::url_norm::canonicalize(READ_GATED_INBOX_SEED_RELAY);
        let mut removed = 0usize;
        if stored == old_seed {
            for url in rows
                .iter()
                .filter(|url| crate::relay::url_norm::canonicalize(url) == gated)
            {
                removed += tx.execute(
                    "DELETE FROM user_relays WHERE url = ?1 AND relay_type = ?2",
                    params![url, RelayType::Inbox.as_str()],
                )?;
            }
            // An untouched seed becomes the current one: a relay it lacks is
            // added, compared canonically so a stored spelling is never doubled.
            let now = crate::util::unix_now_secs();
            for relay in default_relays_for(RelayType::Inbox) {
                if !stored.contains(&crate::relay::url_norm::canonicalize(&relay)) {
                    tx.execute(
                        "INSERT OR IGNORE INTO user_relays (url, relay_type, created_at) VALUES (?1, ?2, ?3)",
                        params![relay, RelayType::Inbox.as_str(), now],
                    )?;
                }
            }
        }
        tx.execute(
            "INSERT OR IGNORE INTO user_settings (key, value) VALUES (?1, '1')",
            params![INBOX_SEED_GATE_RETIRED_KEY],
        )?;
        tx.commit()?;
        Ok(removed)
    }

    /// Returns the user's relays for one category, ordered by insertion time.
    ///
    /// # Errors
    ///
    /// Returns a database error if the lookup fails.
    pub fn list_user_relays(&self, relay_type: RelayType) -> Result<Vec<String>> {
        let conn = self
            .conn()
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        let mut stmt = conn.prepare(
            "SELECT url FROM user_relays WHERE relay_type = ?1 ORDER BY created_at ASC, id ASC",
        )?;
        let rows = stmt
            .query_map(params![relay_type.as_str()], |row| row.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// The servers ([`relay_authority`]s) that carry, or carried, this
    /// account's identity traffic: its Inbox, `KeyPackage` and Profile rows, the
    /// curated profile pool and the relays retired from it (their seeded rows
    /// are pruned, but they served this account's kind 0), the discovery plane,
    /// and every contamination ledger row recorded as an inbox, key-package or
    /// discovery relay — so one the user has since removed still counts. A Welcome row is not: that
    /// relay took an ephemeral-key gift wrap `p`-tagged to an invitee and never
    /// saw this account's pubkey. A new circle never takes one of these.
    ///
    /// # Errors
    ///
    /// Any read failure: an exclusion set read as empty would fail open.
    pub(crate) fn identity_relay_authorities(&self) -> Result<BTreeSet<String>> {
        let mut relays = Vec::new();
        for relay_type in [RelayType::Inbox, RelayType::KeyPackage, RelayType::Profile] {
            relays.extend(self.list_user_relays(relay_type)?);
        }
        relays.extend(crate::profile::profile_relay_pool_default());
        relays.extend(crate::profile::retired_profile_relays());
        relays.extend(crate::relay::discovery_relays());
        {
            let conn = self.conn().lock().map_err(|e| {
                CircleError::Storage(format!("Failed to acquire database lock: {e}"))
            })?;
            let mut stmt =
                conn.prepare("SELECT url FROM contaminated_relays WHERE source IN (?1, ?2, ?3)")?;
            let rows = stmt
                .query_map(
                    params![
                        ContaminationSource::Inbox.as_str(),
                        ContaminationSource::KeyPackage.as_str(),
                        ContaminationSource::Discovery.as_str(),
                    ],
                    |row| row.get::<_, String>(0),
                )?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            relays.extend(rows);
        }
        Ok(relays
            .iter()
            .filter_map(|url| relay_authority(url))
            .collect())
    }

    /// Adds a relay to one category.
    ///
    /// Normalizes the URL via [`normalize_url`] and uses `INSERT OR IGNORE`
    /// so a duplicate add is a silent no-op. URLs that fail normalization
    /// surface as [`CircleError::InvalidRelayInput`].
    ///
    /// # Contamination
    ///
    /// Adding an [`RelayType::Inbox`] or [`RelayType::KeyPackage`] relay hands
    /// it this account's location-plane traffic, so the same transaction appends
    /// it to the contamination ledger and it is excluded from the profile pool
    /// forever after. [`RelayType::Profile`] adds are NOT recorded — that
    /// category is the pool itself.
    ///
    /// # Errors
    ///
    /// Returns [`CircleError::InvalidRelayInput`] for invalid URLs and database
    /// errors otherwise.
    pub fn add_user_relay(&self, url: &str, relay_type: RelayType) -> Result<()> {
        let normalized = normalize_url(url)?;
        let mut conn = self
            .conn()
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        let now = crate::util::unix_now_secs();
        // One transaction: the relay row and its ledger entry land together, so
        // no crash window can leave a configured location-plane relay that the
        // profile pool still considers clean.
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT OR IGNORE INTO user_relays (url, relay_type, created_at) VALUES (?1, ?2, ?3)",
            params![normalized, relay_type.as_str(), now],
        )?;
        record_relay_category_on(&tx, std::slice::from_ref(&normalized), relay_type, now)?;
        tx.commit()?;
        Ok(())
    }

    /// Removes a relay from one category.
    ///
    /// Refuses to delete the last remaining relay for a category, returning
    /// [`RelayInputRejection::LastInCategory`] in that case, whose sentence
    /// crosses the FFI intact so Dart can route its own user-facing message on
    /// it. The check and delete happen inside a single transaction so a
    /// concurrent insert cannot create a TOCTOU window.
    ///
    /// # Returns
    ///
    /// `true` when a row was removed; `false` if no row matched.
    ///
    /// # Errors
    ///
    /// Returns [`CircleError::InvalidRelayInput`] when the URL is invalid or the
    /// removal would leave the category empty. Returns a database error
    /// otherwise.
    pub fn remove_user_relay(&self, url: &str, relay_type: RelayType) -> Result<bool> {
        let normalized = normalize_url(url)?;
        let mut conn = self
            .conn()
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        let tx = conn.transaction()?;
        let count: i64 = tx.query_row(
            "SELECT COUNT(*) FROM user_relays WHERE relay_type = ?1",
            params![relay_type.as_str()],
            |r| r.get(0),
        )?;
        if count <= 1 {
            // Tx auto-rolls back on drop.
            return Err(RelayInputRejection::LastInCategory.into());
        }
        let removed = tx.execute(
            "DELETE FROM user_relays WHERE url = ?1 AND relay_type = ?2",
            params![normalized, relay_type.as_str()],
        )?;
        tx.commit()?;
        Ok(removed > 0)
    }

    /// Restores defaults for a category **non-destructively**.
    ///
    /// Adds any missing default relays — from THIS category's pool, per
    /// [`default_relays_for`] — via `INSERT OR IGNORE`. Existing user-added
    /// custom relays are preserved. Use [`Self::wipe_and_reset_defaults_for`]
    /// for the destructive variant (always behind a UI confirmation dialog).
    ///
    /// # Errors
    ///
    /// Returns a database error on failure.
    pub fn restore_defaults_for(&self, relay_type: RelayType) -> Result<()> {
        let mut conn = self
            .conn()
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        let now = crate::util::unix_now_secs();
        let tx = conn.transaction()?;
        let defaults = default_relays_for(relay_type);
        for relay in &defaults {
            tx.execute(
                "INSERT OR IGNORE INTO user_relays (url, relay_type, created_at) VALUES (?1, ?2, ?3)",
                params![relay, relay_type.as_str(), now],
            )?;
        }
        // Same transaction, same reasoning as `add_user_relay`; a structural
        // no-op for `RelayType::Profile`.
        record_relay_category_on(&tx, &defaults, relay_type, now)?;
        tx.commit()?;
        Ok(())
    }

    /// Destructively resets a category to exactly its own default relay list,
    /// as returned by [`default_relays_for`].
    ///
    /// Wipes all rows for the category and re-inserts that category's defaults
    /// in one transaction. The caller MUST gate this behind a confirmation
    /// dialog; the function name is deliberately verbose to prevent accidental
    /// use.
    ///
    /// # Errors
    ///
    /// Returns a database error on failure.
    pub fn wipe_and_reset_defaults_for(&self, relay_type: RelayType) -> Result<()> {
        let mut conn = self
            .conn()
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        let now = crate::util::unix_now_secs();
        let tx = conn.transaction()?;
        tx.execute(
            "DELETE FROM user_relays WHERE relay_type = ?1",
            params![relay_type.as_str()],
        )?;
        // `OR IGNORE` (rather than a bare INSERT) so a pool that ever contains
        // two spellings collapsing to one canonical URL cannot abort the reset
        // and leave the category empty — the DELETE has already run.
        let defaults = default_relays_for(relay_type);
        for relay in &defaults {
            tx.execute(
                "INSERT OR IGNORE INTO user_relays (url, relay_type, created_at) VALUES (?1, ?2, ?3)",
                params![relay, relay_type.as_str(), now],
            )?;
        }
        // The DELETE above removes CONFIGURATION, never contamination: the
        // relays it drops have already carried this account's traffic, and the
        // ledger keeps their rows (append-only). The re-inserted defaults are
        // recorded here for the same reason as every other write site.
        record_relay_category_on(&tx, &defaults, relay_type, now)?;
        tx.commit()?;
        Ok(())
    }

    /// Returns whether this user wants to publish their NIP-65 relay list
    /// (kind 10002).
    ///
    /// Defaults to `true` (publish) when the setting has never been written.
    ///
    /// # Errors
    ///
    /// Returns a database error on failure.
    pub fn get_publish_kp_relay_list(&self) -> Result<bool> {
        self.get_bool_setting(PUBLISH_KP_RELAY_LIST_KEY)
    }

    /// Sets whether this user wants to publish their NIP-65 relay list
    /// (kind 10002).
    ///
    /// # Errors
    ///
    /// Returns a database error on failure.
    pub fn set_publish_kp_relay_list(&self, value: bool) -> Result<()> {
        self.set_bool_setting(PUBLISH_KP_RELAY_LIST_KEY, value)
    }

    /// Returns whether this user wants to publish kind 10050.
    ///
    /// Defaults to `true` (publish) when the setting has never been written.
    ///
    /// # Errors
    ///
    /// Returns a database error on failure.
    pub fn get_publish_inbox_relay_list(&self) -> Result<bool> {
        self.get_bool_setting(PUBLISH_INBOX_RELAY_LIST_KEY)
    }

    /// Sets whether this user wants to publish kind 10050.
    ///
    /// # Errors
    ///
    /// Returns a database error on failure.
    pub fn set_publish_inbox_relay_list(&self, value: bool) -> Result<()> {
        self.set_bool_setting(PUBLISH_INBOX_RELAY_LIST_KEY, value)
    }

    /// Records a published replaceable event for later NIP-09 deletion.
    ///
    /// Overwrites any prior record for the same `(kind, d_tag, pubkey)`
    /// triple — only the most recent publication is tracked.
    ///
    /// # Errors
    ///
    /// Returns a database error on failure.
    pub fn record_published_event(
        &self,
        kind: u16,
        d_tag: &str,
        event_id: &EventId,
        pubkey: &PublicKey,
        published_at: i64,
    ) -> Result<()> {
        let conn = self
            .conn()
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        Self::write_published_event_row(&conn, kind, d_tag, event_id, pubkey, published_at)?;
        Ok(())
    }

    /// Records a published replaceable event on an ALREADY-LOCKED connection.
    ///
    /// Split out of [`Self::record_published_event`] so a caller that is already
    /// inside a transaction (the own-profile sync commit) can record the
    /// publication without re-entering the connection mutex — which is a plain
    /// `std::sync::Mutex` and would deadlock, not block. The out-of-order guard
    /// therefore stays in exactly ONE place.
    pub(super) fn write_published_event_row(
        conn: &Connection,
        kind: u16,
        d_tag: &str,
        event_id: &EventId,
        pubkey: &PublicKey,
        published_at: i64,
    ) -> rusqlite::Result<()> {
        // Bind bytes explicitly so they live for the params! lifetime.
        let event_id_bytes: &[u8] = event_id.as_bytes();
        let pubkey_bytes = pubkey.to_bytes();
        let pubkey_slice: &[u8] = &pubkey_bytes;
        // The `WHERE excluded.published_at >= published_events.published_at`
        // guard prevents an out-of-order publish callback from clobbering
        // a newer record. Without it, a delayed acknowledgement for an
        // older publish would overwrite the more-recent event_id and
        // cause a future NIP-09 deletion to reference the older event,
        // leaving the newer one unretracted on cooperative relays.
        conn.execute(
            "INSERT INTO published_events (kind, d_tag, event_id, pubkey, published_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(kind, d_tag, pubkey) DO UPDATE SET
                event_id = excluded.event_id,
                published_at = excluded.published_at
             WHERE excluded.published_at >= published_events.published_at",
            params![
                i64::from(kind),
                d_tag,
                event_id_bytes,
                pubkey_slice,
                published_at,
            ],
        )?;
        Ok(())
    }

    /// Looks up the last published event id for a `(kind, d_tag, pubkey)` triple.
    ///
    /// # Errors
    ///
    /// Returns a database error on failure. A missing row is `Ok(None)`.
    pub fn last_published_event(
        &self,
        kind: u16,
        d_tag: &str,
        pubkey: &PublicKey,
    ) -> Result<Option<PublishedEventRecord>> {
        let conn = self
            .conn()
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        let pubkey_bytes = pubkey.to_bytes();
        let pubkey_slice: &[u8] = &pubkey_bytes;
        let row = conn
            .query_row(
                "SELECT event_id, published_at FROM published_events
                 WHERE kind = ?1 AND d_tag = ?2 AND pubkey = ?3",
                params![i64::from(kind), d_tag, pubkey_slice],
                |r| {
                    let event_id: Vec<u8> = r.get(0)?;
                    let published_at: i64 = r.get(1)?;
                    Ok((event_id, published_at))
                },
            )
            .optional()?;
        match row {
            None => Ok(None),
            Some((event_id_bytes, published_at)) => {
                let event_id = EventId::from_slice(&event_id_bytes).map_err(|_| {
                    CircleError::InvalidData("stored event_id has wrong length".to_string())
                })?;
                Ok(Some(PublishedEventRecord {
                    kind,
                    d_tag: d_tag.to_string(),
                    event_id,
                    pubkey: *pubkey,
                    published_at,
                }))
            }
        }
    }

    /// Reads a boolean setting; defaults to `true` when missing.
    fn get_bool_setting(&self, key: &str) -> Result<bool> {
        let conn = self
            .conn()
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        let raw: Option<String> = conn
            .query_row(
                "SELECT value FROM user_settings WHERE key = ?1",
                params![key],
                |r| r.get::<_, String>(0),
            )
            .optional()?;
        Ok(raw.as_deref().is_none_or(|v| v == "true"))
    }

    /// Writes a boolean setting.
    fn set_bool_setting(&self, key: &str, value: bool) -> Result<()> {
        let conn = self
            .conn()
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        let v = if value { "true" } else { "false" };
        conn.execute(
            "INSERT INTO user_settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, v],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_storage() -> CircleStorage {
        CircleStorage::in_memory().expect("in-memory storage must initialize")
    }

    /// The curated profile pool, as the seeder would insert it.
    ///
    /// Deliberately the shipped CONSTANT, even though the seeder itself calls
    /// the effective accessor ([`crate::profile::profile_relay_pool_default`]).
    /// The two agree unconditionally in this binary because NO lib unit test
    /// installs the debug pool override — that install lives only in the
    /// `tests/profile_relay_override_*.rs` integration binaries, each of which
    /// gets its own process (see the NOTE in `profile::relay_pool`'s test
    /// module; CI-enforced by `check_profile_privacy_boundaries.sh` Check 12).
    ///
    /// Do NOT "fix" a failure here by switching to the effective accessor: that
    /// would make `profile_category_seeds_from_the_profile_pool_not_the_account_seed`
    /// compare the seeded rows against whatever was seeded from, i.e. assert
    /// nothing at all — while still passing, and while the profile plane could
    /// be seeding from the account-seed relays. A red assertion here means
    /// something installed an override in the lib binary; remove that instead.
    fn profile_pool() -> Vec<String> {
        crate::profile::relay_pool::production_profile_relays()
    }

    /// Asserts no entry of `rows` is an account-seed relay.
    ///
    /// Checks both the runtime seed ([`default_relays`], which a debug E2E
    /// override can redirect) and the compiled-in production list, so the
    /// assertion is meaningful whichever one a given process is using.
    fn assert_no_account_seed_relay(rows: &[String]) {
        for seed in default_relays() {
            assert!(
                !rows.contains(&seed),
                "account-seed relay {seed} leaked into the profile plane: {rows:?}"
            );
        }
        for seed in crate::circle::PRODUCTION_DEFAULT_RELAYS {
            assert!(
                !rows.iter().any(|u| u == seed),
                "production account-seed relay {seed} leaked into the profile plane: {rows:?}"
            );
        }
    }

    #[test]
    fn normalize_strips_trailing_slash_on_root() {
        let out = normalize_url("wss://relay.example.com/").expect("must parse");
        // RelayUrl::parse canonicalizes the trailing slash.
        assert!(out.starts_with("wss://relay.example.com"));
        assert!(!out.ends_with("//"));
    }

    #[test]
    fn normalize_lowercases_scheme_and_host() {
        let out = normalize_url("WSS://Relay.Example.com").expect("must parse");
        assert!(out.starts_with("wss://relay.example.com"));
    }

    #[test]
    fn normalize_rejects_ws_scheme() {
        let err = normalize_url("ws://relay.example.com").unwrap_err();
        assert!(
            matches!(
                err,
                CircleError::InvalidRelayInput(RelayInputRejection::PlaintextWs)
            ),
            "expected the plaintext-ws rejection, got {err:?}"
        );
    }

    #[test]
    fn normalize_ws_loopback_accepts_when_optin_armed() {
        // Proves the seam wiring: `normalize_url` consults the SAME
        // install-once opt-in + host allowlist as the relay manager's
        // publish-time validator (`crate::relay::ws_loopback_allowed_for_test`).
        //
        // We arm the opt-in here (idempotent `let _ =`; the same global flag
        // a sibling manager test already arms unconditionally, so the rest of
        // the lib-test binary is robust to it). Arming first makes this test
        // race-free: the flag is monotonic (unset -> set, never set -> unset),
        // so once armed, `normalize_url` of a loopback host is deterministically
        // accepted. The flag-unset rejection posture is covered robustly by
        // `normalize_rejects_ws_nonloopback_even_with_optin` (a non-loopback
        // host is rejected regardless of flag state).
        let _ = crate::relay::allow_ws_loopback_for_test();
        let url = "ws://10.0.2.2:7778";
        assert!(
            crate::relay::ws_loopback_allowed_for_test(url),
            "opt-in must be armed for this assertion"
        );
        let out = normalize_url(url).expect("armed opt-in must accept ws:// loopback");
        assert_eq!(
            out, url,
            "loopback ws:// must round-trip verbatim (no trailing slash)"
        );
    }

    #[test]
    fn normalize_rejects_ws_nonloopback_even_with_optin() {
        // A non-loopback ws:// host is rejected regardless of the opt-in: the
        // host allowlist is AND-ed with the flag, so the seam never relaxes
        // ws:// for arbitrary hosts. Robust to flag state.
        for url in ["ws://relay.example.com", "ws://192.168.1.10:7777"] {
            let err = normalize_url(url).expect_err("non-loopback ws:// must be rejected");
            assert!(
                matches!(
                    err,
                    CircleError::InvalidRelayInput(RelayInputRejection::PlaintextWs)
                ),
                "non-loopback ws:// {url} must always be rejected, got {err:?}"
            );
        }
    }

    #[test]
    fn normalize_rejects_credentials() {
        let err = normalize_url("wss://user:pass@relay.example.com").unwrap_err();
        assert!(
            matches!(
                err,
                CircleError::InvalidRelayInput(RelayInputRejection::Credentials)
            ),
            "expected the credentials rejection, got {err:?}"
        );
    }

    #[test]
    fn normalize_rejects_empty() {
        for input in ["", "   "] {
            let err = normalize_url(input).expect_err("empty input must be rejected");
            assert!(
                matches!(
                    err,
                    CircleError::InvalidRelayInput(RelayInputRejection::Empty)
                ),
                "expected the empty rejection, got {err:?}"
            );
        }
    }

    #[test]
    fn normalize_rejects_malformed() {
        let err = normalize_url("not-a-url").expect_err("a malformed URL must be rejected");
        assert!(
            matches!(
                err,
                CircleError::InvalidRelayInput(RelayInputRejection::Unparseable)
            ),
            "expected the unparseable rejection, got {err:?}"
        );
    }

    #[test]
    fn normalize_accepts_port_and_path() {
        let out = normalize_url("wss://relay.example.com:7777/v1").expect("must parse");
        assert!(out.contains("relay.example.com"));
        assert!(out.contains("7777"));
    }

    #[test]
    fn seed_defaults_runs_once() {
        let storage = make_storage();
        assert!(storage.seed_defaults_if_unseeded().unwrap());
        // Second call — sentinels set, no-op.
        assert!(!storage.seed_defaults_if_unseeded().unwrap());
        // Both account categories populated with the production defaults.
        let inbox = storage.list_user_relays(RelayType::Inbox).unwrap();
        let kp = storage.list_user_relays(RelayType::KeyPackage).unwrap();
        assert_eq!(inbox, crate::circle::PRODUCTION_INBOX_RELAYS);
        assert_eq!(kp, crate::circle::PRODUCTION_DEFAULT_RELAYS);
        // ...and the profile category from its own, separate pool.
        let profile = storage.list_user_relays(RelayType::Profile).unwrap();
        assert_eq!(profile, profile_pool());
    }

    /// Inserts a Profile-category row directly, bypassing `add_user_relay`,
    /// the way an OLD seeder's rows already sit in an upgraded install's
    /// database (the retired URLs are no longer in the pool, so the current
    /// seeder can never produce them).
    fn insert_profile_row(storage: &CircleStorage, url: &str) {
        let conn = storage.conn().lock().unwrap();
        conn.execute(
            "INSERT OR IGNORE INTO user_relays (url, relay_type, created_at) VALUES (?1, ?2, 1)",
            params![url, RelayType::Profile.as_str()],
        )
        .unwrap();
    }

    /// Reads `(miss_count, next_retry_at)` for one profile row.
    fn miss_state(storage: &CircleStorage, pubkey_hex: &str) -> (i64, i64) {
        let conn = storage.conn().lock().unwrap();
        conn.query_row(
            "SELECT miss_count, next_retry_at FROM profiles WHERE pubkey = ?1",
            params![pubkey_hex],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
    }

    #[test]
    fn prune_removes_retired_profile_rows_but_not_other_categories() {
        // THE upgrade bug this method exists for: an install seeded before the
        // retirement still holds the retired relays as Profile rows, and
        // `usable_profile_relays` unions stored rows back in — so without the
        // prune, a dead relay keeps its rendezvous slot and every author
        // assigned to it stays unresolvable forever.
        let storage = make_storage();
        storage.seed_defaults_if_unseeded().unwrap();
        let retired = crate::profile::retired_profile_relays();
        assert!(!retired.is_empty(), "non-vacuity: something is retired");
        for url in &retired {
            insert_profile_row(&storage, url);
        }

        // Non-vacuity for the fix itself: before the prune, the resolver
        // really would dial the retired relays.
        let before = storage.usable_profile_relays().unwrap();
        for url in &retired {
            assert!(
                before.contains(url),
                "precondition: stale row {url} reaches the dialled set"
            );
        }

        // The same URL in a location-plane category is a different plane's
        // concern; the prune must be scoped to Profile. (Added AFTER the
        // precondition read: an Inbox add also contaminates the URL, which
        // would exclude it from the dialled set on its own.)
        storage
            .add_user_relay(&retired[0], RelayType::Inbox)
            .unwrap();

        assert_eq!(
            storage.prune_retired_profile_relays().unwrap(),
            retired.len()
        );

        let profile_rows = storage.list_user_relays(RelayType::Profile).unwrap();
        let usable = storage.usable_profile_relays().unwrap();
        for url in &retired {
            assert!(!profile_rows.contains(url), "row survived the prune: {url}");
            assert!(!usable.contains(url), "resolver still dials {url}");
        }
        assert!(usable.len() >= crate::profile::PROFILE_POOL_MIN);
        assert!(
            storage
                .list_user_relays(RelayType::Inbox)
                .unwrap()
                .contains(&retired[0]),
            "the prune must not reach into other categories"
        );
    }

    #[test]
    fn prune_spares_current_pool_and_user_added_rows_and_is_idempotent() {
        let storage = make_storage();
        storage.seed_defaults_if_unseeded().unwrap();
        storage
            .add_user_relay("wss://my-own.example", RelayType::Profile)
            .unwrap();

        // A current install has nothing to prune.
        assert_eq!(storage.prune_retired_profile_relays().unwrap(), 0);
        let rows = storage.list_user_relays(RelayType::Profile).unwrap();
        for entry in profile_pool() {
            assert!(rows.contains(&entry), "curated entry {entry} was pruned");
        }
        assert!(rows.contains(&"wss://my-own.example".to_string()));

        // An upgraded install has exactly one round of rows to prune.
        let retired = crate::profile::retired_profile_relays();
        insert_profile_row(&storage, &retired[0]);
        assert_eq!(storage.prune_retired_profile_relays().unwrap(), 1);
        assert_eq!(storage.prune_retired_profile_relays().unwrap(), 0);
    }

    #[test]
    fn prune_resets_unknown_backoff_only_when_rows_were_pruned() {
        use crate::profile::{CachedProfile, ProfileMetadata, ProfileState};

        let storage = make_storage();
        storage.seed_defaults_if_unseeded().unwrap();

        // An author stuck Unknown behind a miss backoff, and a Known author
        // whose (stale-refetch) miss state must survive: the reset exists for
        // authors whose ASSIGNMENT just moved, and only Unknown rows gate
        // their next fetch on `next_retry_at`.
        storage
            .record_profile_misses(&["aa".into()], 1_000)
            .unwrap();
        storage
            .record_profile_misses(&["aa".into()], 2_000)
            .unwrap();
        storage
            .upsert_profile(&CachedProfile {
                pubkey_hex: "bb".into(),
                metadata: ProfileMetadata::default(),
                state: ProfileState::Known,
                event_created_at: 500,
                fetched_at: 500,
            })
            .unwrap();
        storage
            .record_profile_misses(&["bb".into()], 2_000)
            .unwrap();
        let unknown_before = miss_state(&storage, "aa");
        let known_before = miss_state(&storage, "bb");
        assert!(unknown_before.0 > 0, "non-vacuity: a backoff exists");

        // Nothing pruned ⇒ nothing reset: the backoff was earned against the
        // live pool and must hold.
        assert_eq!(storage.prune_retired_profile_relays().unwrap(), 0);
        assert_eq!(miss_state(&storage, "aa"), unknown_before);

        // Rows pruned ⇒ the Unknown author's backoff is void (its relay may
        // just have left the ranking), the Known author's untouched.
        insert_profile_row(&storage, &crate::profile::retired_profile_relays()[0]);
        assert_eq!(storage.prune_retired_profile_relays().unwrap(), 1);
        assert_eq!(miss_state(&storage, "aa"), (0, 0));
        assert_eq!(miss_state(&storage, "bb"), known_before);
    }

    #[test]
    fn default_relays_for_dispatches_per_category() {
        // The dispatch itself, independent of storage: the KeyPackage
        // category takes the account seed, the inbox its own seed (no relay
        // that gates gift-wrap reads), and the profile category does not draw
        // from the account seed at all. `default_relays_for(Profile)` resolves
        // through the EFFECTIVE accessor, so comparing it to the shipped
        // constant is sound only because no lib test installs the pool
        // override — see `profile_pool`.
        assert_eq!(
            default_relays_for(RelayType::Inbox),
            crate::circle::PRODUCTION_INBOX_RELAYS
        );
        assert_eq!(
            default_relays_for(RelayType::KeyPackage),
            crate::circle::PRODUCTION_DEFAULT_RELAYS
        );
        assert!(
            !default_relays_for(RelayType::Inbox).contains(&READ_GATED_INBOX_SEED_RELAY.to_owned()),
            "the inbox seed must not list a relay that gates gift-wrap reads"
        );

        let profile = default_relays_for(RelayType::Profile);
        assert_eq!(profile, profile_pool());
        assert!(!profile.is_empty(), "profile pool must not be empty");
        assert_no_account_seed_relay(&profile);
    }

    #[test]
    fn profile_category_seeds_from_the_profile_pool_not_the_account_seed() {
        // THE trap this feature can ship with: seeding the profile category
        // from `default_relays()` produces an editable "Profile relays" list
        // pre-filled with the exact relays already carrying this user's
        // encrypted kind-445 traffic. Everything would look correct and the
        // plane separation would be worth nothing.
        let storage = make_storage();
        assert!(storage.seed_defaults_if_unseeded().unwrap());

        let profile = storage.list_user_relays(RelayType::Profile).unwrap();
        assert_eq!(
            profile,
            profile_pool(),
            "profile category must seed from the curated profile pool"
        );
        assert_no_account_seed_relay(&profile);

        // Symmetrically: no profile-pool relay may end up on the location
        // plane through seeding.
        for account_category in [RelayType::Inbox, RelayType::KeyPackage] {
            let rows = storage.list_user_relays(account_category).unwrap();
            for pool_relay in profile_pool() {
                assert!(
                    !rows.contains(&pool_relay),
                    "profile-pool relay {pool_relay} was seeded onto {}",
                    account_category.as_str()
                );
            }
        }
    }

    #[test]
    fn restore_defaults_for_profile_uses_the_profile_pool() {
        let storage = make_storage();
        storage.seed_defaults_if_unseeded().unwrap();
        // Remove one pool entry, then restore.
        let removed = profile_pool()[0].clone();
        assert!(storage
            .remove_user_relay(&removed, RelayType::Profile)
            .unwrap());
        assert!(!storage
            .list_user_relays(RelayType::Profile)
            .unwrap()
            .contains(&removed));

        storage.restore_defaults_for(RelayType::Profile).unwrap();
        let profile = storage.list_user_relays(RelayType::Profile).unwrap();
        for entry in profile_pool() {
            assert!(
                profile.contains(&entry),
                "restore must re-add missing profile default {entry}"
            );
        }
        // `restore_defaults_for` ignored its parameter before this change and
        // always used the account seed — that would show up right here.
        assert_no_account_seed_relay(&profile);
    }

    #[test]
    fn wipe_and_reset_defaults_for_profile_uses_the_profile_pool() {
        let storage = make_storage();
        storage
            .add_user_relay("wss://custom-profile.example.com", RelayType::Profile)
            .unwrap();
        storage
            .wipe_and_reset_defaults_for(RelayType::Profile)
            .unwrap();
        let profile = storage.list_user_relays(RelayType::Profile).unwrap();
        assert_eq!(profile, profile_pool());
        assert_no_account_seed_relay(&profile);
    }

    #[test]
    fn existing_install_still_seeds_profile_relays_on_upgrade() {
        // An install predating the profile category already has SEEDED_KEY set
        // by presence. With a single sentinel it would never receive profile
        // relays — the category would ship empty for every existing user.
        let storage = make_storage();
        storage.set_bool_setting(SEEDED_KEY, true).unwrap();
        // Simulate the account rows that install already has, including a
        // user-added custom relay and WITHOUT one default the user removed.
        storage
            .add_user_relay(
                crate::circle::PRODUCTION_DEFAULT_RELAYS[1],
                RelayType::Inbox,
            )
            .unwrap();
        storage
            .add_user_relay("wss://user-added.example.com", RelayType::Inbox)
            .unwrap();
        assert!(storage
            .list_user_relays(RelayType::Profile)
            .unwrap()
            .is_empty());

        // Upgrade-time seed: profile rows appear...
        assert!(
            storage.seed_defaults_if_unseeded().unwrap(),
            "upgrade must report that it wrote rows"
        );
        let profile = storage.list_user_relays(RelayType::Profile).unwrap();
        assert_eq!(profile, profile_pool());

        // ...and the already-seeded account category is left exactly as the
        // user left it. Re-adding PRODUCTION_DEFAULT_RELAYS[0] here would be
        // the `_v2`-bump failure mode.
        let inbox = storage.list_user_relays(RelayType::Inbox).unwrap();
        assert_eq!(
            inbox,
            vec![
                crate::circle::PRODUCTION_DEFAULT_RELAYS[1].to_string(),
                "wss://user-added.example.com".to_string(),
            ],
            "upgrade seeding must not touch the account categories"
        );

        // And the upgrade is itself once-only.
        assert!(!storage.seed_defaults_if_unseeded().unwrap());
    }

    #[test]
    fn seeding_is_idempotent_across_all_three_categories() {
        let storage = make_storage();
        assert!(storage.seed_defaults_if_unseeded().unwrap());
        let snapshot: Vec<Vec<String>> =
            [RelayType::Inbox, RelayType::KeyPackage, RelayType::Profile]
                .iter()
                .map(|t| storage.list_user_relays(*t).unwrap())
                .collect();

        for _ in 0..3 {
            assert!(
                !storage.seed_defaults_if_unseeded().unwrap(),
                "repeat seeding must be a no-op once both sentinels are set"
            );
        }

        let after: Vec<Vec<String>> = [RelayType::Inbox, RelayType::KeyPackage, RelayType::Profile]
            .iter()
            .map(|t| storage.list_user_relays(*t).unwrap())
            .collect();
        assert_eq!(snapshot, after, "repeat seeding changed stored rows");
        // Each category is non-empty and holds no duplicates.
        for rows in &after {
            assert!(!rows.is_empty());
            let unique: std::collections::HashSet<&String> = rows.iter().collect();
            assert_eq!(unique.len(), rows.len(), "duplicate row after re-seeding");
        }
    }

    #[test]
    fn seed_does_not_reapply_after_user_removes_a_profile_default() {
        // The sentinel invariant, extended to the new category: a profile relay
        // the user deliberately removed must stay removed. This matters more
        // here than for the account categories — a resurrected profile relay is
        // one the user may have dropped precisely because they learned it also
        // sees their location traffic.
        let storage = make_storage();
        storage.seed_defaults_if_unseeded().unwrap();
        let removed = profile_pool()[0].clone();
        assert!(storage
            .remove_user_relay(&removed, RelayType::Profile)
            .unwrap());

        // Assert the ROWS before the return value: the stored state is the
        // invariant that matters, and asserting the bool first would let a
        // resurrection regression be reported only as a wrong return code.
        let reseeded = storage.seed_defaults_if_unseeded().unwrap();
        let profile = storage.list_user_relays(RelayType::Profile).unwrap();
        assert!(
            !profile.contains(&removed),
            "defensive seed resurrected a user-removed profile relay"
        );
        assert_eq!(profile.len(), profile_pool().len() - 1);
        assert!(!reseeded, "a fully-seeded install must report no work done");
    }

    #[test]
    fn profile_rows_are_stored_under_their_own_slug() {
        // Categories share one table; a slug collision would merge the profile
        // plane into an account category.
        let storage = make_storage();
        storage
            .add_user_relay("wss://profile-only.example.com", RelayType::Profile)
            .unwrap();
        for other in [RelayType::Inbox, RelayType::KeyPackage] {
            assert!(
                !storage
                    .list_user_relays(other)
                    .unwrap()
                    .iter()
                    .any(|u| u.contains("profile-only.example.com")),
                "profile row surfaced under {}",
                other.as_str()
            );
        }
        assert_eq!(
            storage.list_user_relays(RelayType::Profile).unwrap(),
            vec!["wss://profile-only.example.com".to_string()]
        );
    }

    #[test]
    fn seed_does_not_reapply_after_user_remove_and_restart() {
        // Regression: the sentinel is the signal, not row presence — in both
        // account categories, each seeded from its own list.
        let storage = make_storage();
        storage.seed_defaults_if_unseeded().unwrap();
        // remove_user_relay refuses to leave a category empty; each keeps at
        // least one seeded relay here.
        let inbox_removed = crate::circle::PRODUCTION_INBOX_RELAYS[0];
        let kp_removed = crate::circle::PRODUCTION_DEFAULT_RELAYS[0];
        assert!(
            storage
                .remove_user_relay(inbox_removed, RelayType::Inbox)
                .unwrap(),
            "non-vacuity: the removed relay was a seeded inbox row"
        );
        assert!(
            storage
                .remove_user_relay(kp_removed, RelayType::KeyPackage)
                .unwrap(),
            "non-vacuity: the removed relay was a seeded KeyPackage row"
        );
        let inbox_after_remove = storage.list_user_relays(RelayType::Inbox).unwrap();
        let kp_after_remove = storage.list_user_relays(RelayType::KeyPackage).unwrap();
        assert_eq!(
            inbox_after_remove,
            crate::circle::PRODUCTION_INBOX_RELAYS[1..]
        );
        assert_eq!(
            kp_after_remove,
            crate::circle::PRODUCTION_DEFAULT_RELAYS[1..]
        );
        // Defensive seed call must NOT re-add either removed default.
        assert!(!storage.seed_defaults_if_unseeded().unwrap());
        assert_eq!(
            storage.list_user_relays(RelayType::Inbox).unwrap(),
            inbox_after_remove
        );
        assert_eq!(
            storage.list_user_relays(RelayType::KeyPackage).unwrap(),
            kp_after_remove
        );
    }

    /// Inserts an Inbox-category row as an old seeder did: the URL verbatim.
    fn insert_inbox_row(storage: &CircleStorage, url: &str) {
        let conn = storage.conn().lock().unwrap();
        conn.execute(
            "INSERT OR IGNORE INTO user_relays (url, relay_type, created_at) VALUES (?1, ?2, 1)",
            params![url, RelayType::Inbox.as_str()],
        )
        .unwrap();
    }

    /// Whether the inbox-seed retirement's sentinel is written, by presence.
    fn inbox_retirement_recorded(storage: &CircleStorage) -> bool {
        let conn = storage.conn().lock().unwrap();
        conn.query_row(
            "SELECT value FROM user_settings WHERE key = ?1",
            params![INBOX_SEED_GATE_RETIRED_KEY],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .unwrap()
        .is_some()
    }

    /// An install seeded before the inbox seed left the read-gated relay out:
    /// its sentinel set and every account row the old seed.
    fn old_seed_install() -> CircleStorage {
        let storage = make_storage();
        storage.set_bool_setting(SEEDED_KEY, true).unwrap();
        for relay in RETIRED_INBOX_SEED {
            insert_inbox_row(&storage, relay);
            storage
                .add_user_relay(relay, RelayType::KeyPackage)
                .unwrap();
        }
        storage
    }

    #[test]
    fn a_new_install_seeds_its_inbox_without_a_relay_that_gates_gift_wrap_reads() {
        let storage = make_storage();
        assert_eq!(storage.retire_gated_inbox_seed().unwrap(), 0);
        assert!(storage.seed_defaults_if_unseeded().unwrap());
        let inbox = storage.list_user_relays(RelayType::Inbox).unwrap();
        assert!(!inbox.iter().any(|u| u == READ_GATED_INBOX_SEED_RELAY));
        assert_eq!(inbox, crate::circle::PRODUCTION_INBOX_RELAYS);
        assert!(
            storage
                .list_user_relays(RelayType::KeyPackage)
                .unwrap()
                .iter()
                .any(|u| u == READ_GATED_INBOX_SEED_RELAY),
            "the relay serves KeyPackages and keeps the KeyPackage list"
        );
    }

    #[test]
    fn an_inbox_list_still_the_old_seed_drops_the_gated_relay_once() {
        let storage = old_seed_install();
        assert_eq!(storage.retire_gated_inbox_seed().unwrap(), 1);
        assert_eq!(
            storage.list_user_relays(RelayType::Inbox).unwrap(),
            crate::circle::PRODUCTION_INBOX_RELAYS
        );
        assert_eq!(
            storage.list_user_relays(RelayType::KeyPackage).unwrap(),
            RETIRED_INBOX_SEED,
            "the KeyPackage list is untouched"
        );

        // Once: a user who adds the relay back keeps it.
        storage
            .add_user_relay(READ_GATED_INBOX_SEED_RELAY, RelayType::Inbox)
            .unwrap();
        assert_eq!(storage.retire_gated_inbox_seed().unwrap(), 0);
        let inbox = storage.list_user_relays(RelayType::Inbox).unwrap();
        assert!(inbox.iter().any(|u| u == READ_GATED_INBOX_SEED_RELAY));
        assert_eq!(
            inbox.len(),
            crate::circle::PRODUCTION_INBOX_RELAYS.len() + 1
        );
    }

    #[test]
    fn the_old_seed_is_matched_as_a_canonical_set_in_any_order() {
        let storage = make_storage();
        for relay in [
            "wss://nos.lol/",
            "WSS://Relay.Damus.io",
            "wss://relay.primal.net",
        ] {
            insert_inbox_row(&storage, relay);
        }
        assert_eq!(storage.retire_gated_inbox_seed().unwrap(), 1);
        assert_eq!(
            storage.list_user_relays(RelayType::Inbox).unwrap(),
            vec![
                "wss://nos.lol/".to_owned(),
                "wss://relay.primal.net".to_owned(),
                "wss://relay.ditto.pub".to_owned(),
            ],
            "the gated relay's row went whatever its spelling, no seed relay is \
             doubled under another spelling, and the missing one was added"
        );
    }

    #[test]
    fn a_customised_inbox_list_is_left_untouched() {
        let extra = old_seed_install();
        extra
            .add_user_relay("wss://custom.example.com", RelayType::Inbox)
            .unwrap();
        let minus_one = old_seed_install();
        assert!(minus_one
            .remove_user_relay(RETIRED_INBOX_SEED[2], RelayType::Inbox)
            .unwrap());
        let only_gated = make_storage();
        insert_inbox_row(&only_gated, READ_GATED_INBOX_SEED_RELAY);

        for (storage, case) in [
            (extra, "the old seed plus a relay"),
            (minus_one, "the old seed less a relay"),
            (only_gated, "the gated relay alone"),
        ] {
            let before = storage.list_user_relays(RelayType::Inbox).unwrap();
            assert!(
                before.iter().any(|u| u == READ_GATED_INBOX_SEED_RELAY),
                "non-vacuity ({case}): the gated relay is listed"
            );
            assert_eq!(storage.retire_gated_inbox_seed().unwrap(), 0, "{case}");
            assert_eq!(
                storage.list_user_relays(RelayType::Inbox).unwrap(),
                before,
                "{case} is the user's list"
            );
            // The sentinel is written either way: the list becoming the old
            // seed later is the user's choice too.
            assert!(inbox_retirement_recorded(&storage), "{case}");
        }
    }

    #[test]
    fn the_inbox_seed_retirement_is_idempotent() {
        let storage = old_seed_install();
        assert_eq!(storage.retire_gated_inbox_seed().unwrap(), 1);
        let after = storage.list_user_relays(RelayType::Inbox).unwrap();
        for _ in 0..3 {
            assert_eq!(storage.retire_gated_inbox_seed().unwrap(), 0);
        }
        assert_eq!(storage.list_user_relays(RelayType::Inbox).unwrap(), after);
    }

    #[test]
    fn identity_relay_authorities_cover_every_identity_category_and_both_curated_planes() {
        let storage = make_storage();
        storage
            .add_user_relay("wss://Inbox-Only.Example/", RelayType::Inbox)
            .unwrap();
        storage
            .add_user_relay("wss://kp-only.example/path", RelayType::KeyPackage)
            .unwrap();
        storage
            .add_user_relay("wss://profile-only.example", RelayType::Profile)
            .unwrap();
        // Removed from the inbox, still in the ledger: it has seen the pubkey.
        storage
            .add_user_relay("wss://removed-inbox.example", RelayType::Inbox)
            .unwrap();
        assert!(storage
            .remove_user_relay("wss://removed-inbox.example", RelayType::Inbox)
            .unwrap());
        storage
            .add_user_relay("wss://removed-kp.example", RelayType::KeyPackage)
            .unwrap();
        assert!(storage
            .remove_user_relay("wss://removed-kp.example", RelayType::KeyPackage)
            .unwrap());
        for (url, source) in [
            ("wss://welcome-ledger.example", ContaminationSource::Welcome),
            (
                "wss://discovery-ledger.example",
                ContaminationSource::Discovery,
            ),
            (
                "wss://circle-routing.example",
                ContaminationSource::CircleRouting,
            ),
        ] {
            storage
                .record_contaminated_relays(&[url.to_string()], source, 1)
                .unwrap();
        }

        let identity = storage.identity_relay_authorities().unwrap();

        for authority in [
            "inbox-only.example:443",
            "kp-only.example:443",
            "profile-only.example:443",
            "removed-inbox.example:443",
            "removed-kp.example:443",
            "discovery-ledger.example:443",
        ] {
            assert!(identity.contains(authority), "{authority} is not excluded");
        }
        for relay in profile_pool()
            .into_iter()
            .chain(crate::profile::retired_profile_relays())
            .chain(crate::relay::discovery_relays())
        {
            let authority = relay_authority(&relay).unwrap();
            assert!(identity.contains(&authority), "{authority} is not excluded");
        }
        // Neither a circle's own relays nor an invitee's Welcome relay saw
        // this account's pubkey: excluding them would shrink the pool with
        // every circle created.
        assert!(!identity.contains("circle-routing.example:443"));
        assert!(!identity.contains("welcome-ledger.example:443"));
    }

    #[test]
    fn add_user_relay_is_idempotent() {
        let storage = make_storage();
        storage
            .add_user_relay("wss://custom.example.com", RelayType::Inbox)
            .unwrap();
        storage
            .add_user_relay("wss://custom.example.com", RelayType::Inbox)
            .unwrap();
        let list = storage.list_user_relays(RelayType::Inbox).unwrap();
        assert_eq!(
            list.iter()
                .filter(|u| u.contains("custom.example.com"))
                .count(),
            1,
            "duplicate add must not create duplicate row"
        );
    }

    #[test]
    fn add_user_relay_normalizes_before_insert() {
        let storage = make_storage();
        storage
            .add_user_relay("WSS://Custom.Example.com/", RelayType::Inbox)
            .unwrap();
        // Adding the lowercase canonical form must collide on UNIQUE.
        storage
            .add_user_relay("wss://custom.example.com", RelayType::Inbox)
            .unwrap();
        let list = storage.list_user_relays(RelayType::Inbox).unwrap();
        let matches = list
            .iter()
            .filter(|u| u.contains("custom.example.com"))
            .count();
        assert_eq!(matches, 1, "case-only differing URLs must collide");
    }

    #[test]
    fn add_user_relay_rejects_invalid() {
        let storage = make_storage();
        let err = storage
            .add_user_relay("ws://insecure.example.com", RelayType::Inbox)
            .unwrap_err();
        assert!(
            matches!(
                err,
                CircleError::InvalidRelayInput(RelayInputRejection::PlaintextWs)
            ),
            "expected the plaintext-ws rejection, got {err:?}"
        );
    }

    #[test]
    fn remove_user_relay_returns_false_on_missing() {
        let storage = make_storage();
        storage
            .add_user_relay("wss://a.example.com", RelayType::Inbox)
            .unwrap();
        storage
            .add_user_relay("wss://b.example.com", RelayType::Inbox)
            .unwrap();
        let removed = storage
            .remove_user_relay("wss://nonexistent.example.com", RelayType::Inbox)
            .unwrap();
        assert!(!removed);
    }

    #[test]
    fn remove_user_relay_blocks_last_in_category() {
        let storage = make_storage();
        storage
            .add_user_relay("wss://only.example.com", RelayType::Inbox)
            .unwrap();
        let err = storage
            .remove_user_relay("wss://only.example.com", RelayType::Inbox)
            .unwrap_err();
        assert!(
            matches!(
                err,
                CircleError::InvalidRelayInput(RelayInputRejection::LastInCategory)
            ),
            "expected the last-in-category rejection, got {err:?}"
        );
        // Row must still exist.
        let list = storage.list_user_relays(RelayType::Inbox).unwrap();
        assert_eq!(list.len(), 1);
    }

    #[test]
    fn restore_defaults_for_is_non_destructive() {
        let storage = make_storage();
        storage.seed_defaults_if_unseeded().unwrap();
        // Add a custom relay.
        storage
            .add_user_relay("wss://custom.example.com", RelayType::Inbox)
            .unwrap();
        // Remove one default to verify restore re-adds it.
        let removed = crate::circle::PRODUCTION_INBOX_RELAYS[0];
        assert!(
            storage
                .remove_user_relay(removed, RelayType::Inbox)
                .unwrap(),
            "non-vacuity: the removed relay was a seeded inbox row"
        );
        assert!(!storage
            .list_user_relays(RelayType::Inbox)
            .unwrap()
            .iter()
            .any(|u| u == removed));
        // Restore.
        storage.restore_defaults_for(RelayType::Inbox).unwrap();
        let list = storage.list_user_relays(RelayType::Inbox).unwrap();
        // Every inbox default AND the custom must be present, and nothing the
        // inbox seed leaves out.
        assert!(list.iter().any(|u| u.contains("custom.example.com")));
        for default in crate::circle::PRODUCTION_INBOX_RELAYS {
            assert!(
                list.iter().any(|u| u == default),
                "restore must re-add missing default {default}"
            );
        }
        assert_eq!(list.len(), crate::circle::PRODUCTION_INBOX_RELAYS.len() + 1);
        assert!(!list.iter().any(|u| u == READ_GATED_INBOX_SEED_RELAY));
    }

    #[test]
    fn restore_defaults_for_does_not_touch_other_category() {
        let storage = make_storage();
        storage
            .add_user_relay("wss://kp-only.example.com", RelayType::KeyPackage)
            .unwrap();
        storage.restore_defaults_for(RelayType::Inbox).unwrap();
        let kp = storage.list_user_relays(RelayType::KeyPackage).unwrap();
        assert!(
            kp.iter().any(|u| u.contains("kp-only.example.com")),
            "restore on Inbox must not touch KeyPackage rows"
        );
    }

    #[test]
    fn wipe_and_reset_is_destructive() {
        let storage = make_storage();
        storage
            .add_user_relay("wss://custom.example.com", RelayType::Inbox)
            .unwrap();
        storage
            .add_user_relay("wss://custom2.example.com", RelayType::Inbox)
            .unwrap();
        storage
            .wipe_and_reset_defaults_for(RelayType::Inbox)
            .unwrap();
        let list = storage.list_user_relays(RelayType::Inbox).unwrap();
        // Custom must be gone; exactly the inbox defaults present.
        assert!(!list.iter().any(|u| u.contains("custom.example.com")));
        assert_eq!(list, crate::circle::PRODUCTION_INBOX_RELAYS);

        storage
            .add_user_relay("wss://custom.example.com", RelayType::KeyPackage)
            .unwrap();
        storage
            .wipe_and_reset_defaults_for(RelayType::KeyPackage)
            .unwrap();
        assert_eq!(
            storage.list_user_relays(RelayType::KeyPackage).unwrap(),
            crate::circle::PRODUCTION_DEFAULT_RELAYS
        );
    }

    #[test]
    fn publish_toggles_default_true() {
        let storage = make_storage();
        assert!(storage.get_publish_kp_relay_list().unwrap());
        assert!(storage.get_publish_inbox_relay_list().unwrap());
    }

    #[test]
    fn publish_toggles_round_trip_both_values() {
        let storage = make_storage();
        storage.set_publish_kp_relay_list(false).unwrap();
        assert!(!storage.get_publish_kp_relay_list().unwrap());
        storage.set_publish_kp_relay_list(true).unwrap();
        assert!(storage.get_publish_kp_relay_list().unwrap());

        storage.set_publish_inbox_relay_list(false).unwrap();
        assert!(!storage.get_publish_inbox_relay_list().unwrap());
        storage.set_publish_inbox_relay_list(true).unwrap();
        assert!(storage.get_publish_inbox_relay_list().unwrap());
    }

    #[test]
    fn published_event_round_trip() {
        use nostr::prelude::{FinalizeEvent, Keys};
        let storage = make_storage();
        let keys = Keys::generate();
        let event = nostr::prelude::EventBuilder::new(nostr::prelude::Kind::InboxRelays, "")
            .finalize(&keys)
            .unwrap();
        storage
            .record_published_event(10050, "", &event.id, &keys.public_key(), 1_000)
            .unwrap();
        let got = storage
            .last_published_event(10050, "", &keys.public_key())
            .unwrap()
            .expect("row must exist");
        assert_eq!(got.event_id, event.id);
        assert_eq!(got.published_at, 1_000);

        // Re-record with newer timestamp must overwrite, not duplicate.
        let event2 = nostr::prelude::EventBuilder::new(nostr::prelude::Kind::InboxRelays, "")
            .finalize(&keys)
            .unwrap();
        storage
            .record_published_event(10050, "", &event2.id, &keys.public_key(), 2_000)
            .unwrap();
        let got2 = storage
            .last_published_event(10050, "", &keys.public_key())
            .unwrap()
            .expect("row must exist after overwrite");
        assert_eq!(got2.event_id, event2.id);
        assert_eq!(got2.published_at, 2_000);
    }

    #[test]
    fn last_published_event_returns_none_when_missing() {
        use nostr::prelude::Keys;
        let storage = make_storage();
        let keys = Keys::generate();
        let res = storage
            .last_published_event(10050, "", &keys.public_key())
            .unwrap();
        assert!(res.is_none());
    }

    #[test]
    fn record_published_event_does_not_clobber_newer_with_older() {
        // Regression: out-of-order publish callbacks (e.g., a delayed
        // ack for an older publish landing after a newer one has been
        // recorded) must not regress the stored event_id. Otherwise a
        // future NIP-09 deletion would reference the older event_id and
        // fail to retract the newer one from cooperative relays.
        use nostr::prelude::{FinalizeEvent, Keys};
        let storage = make_storage();
        let keys = Keys::generate();

        // First record: newer publication.
        let newer = nostr::prelude::EventBuilder::new(nostr::prelude::Kind::InboxRelays, "")
            .finalize(&keys)
            .unwrap();
        storage
            .record_published_event(10050, "", &newer.id, &keys.public_key(), 2_000)
            .unwrap();

        // Late callback for an older publication tries to overwrite.
        let older = nostr::prelude::EventBuilder::new(nostr::prelude::Kind::InboxRelays, "")
            .finalize(&keys)
            .unwrap();
        storage
            .record_published_event(10050, "", &older.id, &keys.public_key(), 500)
            .unwrap();

        // Stored row must still reflect the newer publication.
        let got = storage
            .last_published_event(10050, "", &keys.public_key())
            .unwrap()
            .expect("row must exist");
        assert_eq!(got.event_id, newer.id, "newer event_id must be preserved");
        assert_eq!(
            got.published_at, 2_000,
            "newer published_at must be preserved"
        );
    }
}
