//! Public-profile cache storage methods for [`CircleStorage`].
//!
//! These methods extend `CircleStorage` (sharing its single
//! `Mutex<Connection>` via the `pub(crate) conn()` accessor) with the kind-0
//! metadata cache (`profiles`), the re-encoded picture store
//! (`profile_pictures`), and the retraction no-op gate. They live here — as a
//! sibling `impl` block mirroring [`super::storage_relay_prefs`] — rather than
//! inside `crate::profile`, because a `ProfileStore` in `profile/` would import
//! `CircleStorage` and violate that module's hard import boundary. `profile/`
//! defines the row *types* ([`CachedProfile`], [`ProfileState`]); this module
//! does the `SQLite` I/O.
//!
//! # Privacy / security
//!
//! * Every row is keyed by **pubkey hex only** — there is deliberately no
//!   circle / group column (a `PRAGMA table_info` test pins this). Profile data
//!   is never partitioned by circle, so the cache cannot leak co-membership.
//! * Picture bytes are encrypted at rest by `SQLCipher`; the plaintext buffers
//!   returned to callers are `Zeroizing`.
//! * Publishing a public profile is unconditional (public-by-default); there is
//!   no persisted consent flag. The only publish-side invariant kept here is the
//!   retraction no-op gate ([`CircleStorage::has_published_profile`]).
//! * The per-install profile-relay salt lives in `user_settings` and is wiped
//!   together with the cache — see
//!   [`CircleStorage::get_or_create_profile_relay_salt`].

// Mirror `storage.rs`: each method acquires the connection lock once at the top
// and holds it for the whole (single-statement or transactional) operation.
#![allow(clippy::significant_drop_tightening)]

use nostr::prelude::{Event, Metadata, PublicKey};
use rusqlite::{params, Connection, OptionalExtension};
use zeroize::Zeroizing;

use super::error::{CircleError, Result};
use super::manager::CircleManager;
use super::storage::CircleStorage;
use crate::avatar::{rederive_thumbnail, thumbnail_is_current};
use crate::profile::types::{CachedProfile, ProfileMetadata, ProfileState};
use crate::profile::ProfileRelaySalt;
use crate::profile::{merge_edits, picture_is_current, uncovered, PICTURE_CACHE_MAX_PEOPLE};

/// `user_settings` key holding the per-install profile-relay salt as 64
/// lowercase hex characters.
const PROFILE_RELAY_SALT_KEY: &str = "profile_relay_salt_v1";

/// Retry ladder (seconds) for an author whose relay answered WITHOUT a kind-0:
/// `30s → 2min → 8min → 30min`, then 30min forever.
///
/// Indexed by the author's `miss_count` **before** the miss being recorded is
/// counted (equivalently `new_miss_count - 1`), saturating at the last rung, so
/// the first miss schedules the first entry.
///
/// # Why the first rung is only 30 seconds
///
/// A miss means "*that* relay did not have it", not "nobody has it" — the
/// member very likely exists and is simply not mirrored there. The retry asks
/// the author's other relay (`assigned_relay_for_attempt`), so a short first
/// rung is what turns a transient `Unknown` into a resolved name inside one UI
/// session instead of pinning the member as `Unknown` for a staleness tier.
///
/// # Why the last rung is only 30 minutes
///
/// The authors asked for are the people in the user's circles, and one of them
/// who had not published yet — a new install, a publish still on its own
/// ladder — is exactly who a longer rung would hide for hours after their
/// profile appeared. A resolved member is re-asked on a 15 to 30 minute
/// staleness tier already, so this rung asks no more often than that, of the
/// same two relays (`PROFILE_MAX_RELAY_RANK`), and only while the app is in
/// the foreground.
pub const PROFILE_MISS_BACKOFF_SECS: &[i64] = &[30, 120, 480, 1_800];

/// Everything a renderer needs about one pubkey's cached profile: the row plus
/// the two picture facts that live in a different table.
///
/// Produced only by [`CircleStorage::cached_profile_views`], whose whole reason
/// to exist is to resolve all three under a single connection lock.
#[derive(Clone, Debug)]
pub struct CachedProfileView {
    /// The cached kind-0 row, or an `Unknown` placeholder when none is stored.
    pub profile: CachedProfile,
    /// Whether cached picture bytes exist AND are still the current ones — see
    /// [`CircleStorage::has_current_picture`] for what "current" means.
    pub has_picture: bool,
    /// Hex SHA-256 of those bytes, and `None` whenever [`Self::has_picture`] is
    /// false so it can never key a decode of stale bytes.
    pub picture_sha256_hex: Option<String>,
}

impl CachedProfileView {
    /// The view of a pubkey with no cached kind-0.
    ///
    /// Deliberately identical to the view of a stored `Unknown` row: a recorded
    /// miss and a pubkey never looked up both mean "no kind-0 resolved", and a
    /// reader that treated them differently would be claiming knowledge the
    /// cache does not have.
    fn unresolved(pubkey_hex: String) -> Self {
        Self {
            profile: CachedProfile {
                pubkey_hex,
                metadata: ProfileMetadata::default(),
                state: ProfileState::Unknown,
                event_created_at: 0,
                fetched_at: 0,
            },
            has_picture: false,
            picture_sha256_hex: None,
        }
    }
}

/// Whether cached picture bytes are the CURRENT ones, or `None` when the answer
/// depends on the staging flag.
///
/// The one place the currency rule lives, shared by the single-pubkey read and
/// the batch so the two cannot disagree about whether an avatar is stale. A
/// cached row with an EMPTY url is a locally STAGED own picture — bytes the user
/// just chose, with no Blossom URL yet — and comparing that (nonexistent) URL
/// against the still-old kind-0 `picture` would report it stale and blank the
/// avatar the save was supposed to show.
fn picture_currency(current_url: Option<&str>, cached_url: Option<&str>) -> Option<bool> {
    if cached_url == Some("") {
        return None;
    }
    Some(picture_is_current(current_url, cached_url))
}

/// Lowercase hex of a stored content hash.
fn sha256_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut acc, b| {
        let _ = write!(acc, "{b:02x}");
        acc
    })
}

/// The backoff to apply after a miss, given the author's `miss_count` *before*
/// the increment. Saturates on the last rung of [`PROFILE_MISS_BACKOFF_SECS`].
fn miss_backoff_secs(prior_miss_count: i64) -> i64 {
    // The ladder is a non-empty compile-time constant, so `len() - 1` and the
    // subsequent index are both in range.
    let last = PROFILE_MISS_BACKOFF_SECS.len().saturating_sub(1);
    let index = usize::try_from(prior_miss_count.max(0))
        .unwrap_or(last)
        .min(last);
    PROFILE_MISS_BACKOFF_SECS.get(index).copied().unwrap_or(0)
}

impl CircleStorage {
    // ==================== kind-0 metadata cache ====================

    /// Inserts or replaces a cached profile row (keyed by pubkey hex), and
    /// returns the row as it was actually STORED.
    ///
    /// Returning the stored row is not a convenience: the optimistic publish
    /// path renders what this hands back, so a caller building an FFI view from
    /// the row it assembled would render exactly the text
    /// [`Self::write_profile_row`] had just sanitized away.
    ///
    /// This write is unconditional; callers gate freshness with
    /// [`Self::newer_than_cached`] before invoking it. A miss (no kind-0 for a
    /// pubkey) is recorded via [`Self::record_profile_misses`], not here, so a
    /// transient empty fetch cannot downgrade a `Known` row.
    ///
    /// # Errors
    ///
    /// Returns [`CircleError::Storage`] on lock poisoning and
    /// [`CircleError::Database`] on `SQLite` failure.
    pub fn upsert_profile(&self, cached: &CachedProfile) -> Result<CachedProfile> {
        let conn = self
            .conn()
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        Ok(Self::write_profile_row(&conn, cached)?)
    }

    /// Upserts a **fetched** profile only when it should supersede the cached
    /// row — the newer-wins gate for the fetch path. Returns whether a write
    /// occurred.
    ///
    /// Writes when any of the following holds (read + conditional write under a
    /// single lock, so the decision cannot race a concurrent writer):
    ///
    /// * there is no cached row; or
    /// * the cached row is `Unknown` (any resolved kind-0 supersedes a recorded
    ///   miss — always allow the `Unknown → Known` transition); or
    /// * the fetched `event_created_at` is **strictly newer** than the cached
    ///   one.
    ///
    /// Unlike [`Self::upsert_profile`] (used by the optimistic publish path,
    /// which is authoritative and always writes), this prevents a lagging relay
    /// from downgrading a newer cached profile, and a forced refetch from
    /// reverting a just-published optimistic edit (bug MEDIUM-3).
    ///
    /// # Pending own-profile edits survive the write
    ///
    /// When the pubkey has unpublished local edits (only ever the local user's
    /// own — a member has no outbox row), they are re-applied on top of the
    /// fetched object before it is stored. Without this, any refresh that pulled
    /// a genuinely newer kind-0 while an edit was still queued would erase the
    /// edit from the UI while leaving it pending, so the user would watch their
    /// new name revert and then reappear when the sync eventually landed.
    ///
    /// # Errors
    ///
    /// As [`Self::upsert_profile`].
    pub fn upsert_profile_if_newer(&self, cached: &CachedProfile) -> Result<bool> {
        let conn = self
            .conn()
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        let existing: Option<(i64, i64)> = conn
            .query_row(
                "SELECT event_created_at, state FROM profiles WHERE pubkey = ?1",
                params![cached.pubkey_hex],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let should_write = match existing {
            None => true,
            Some((stored_created_at, stored_state)) => {
                stored_state != ProfileState::Known.as_db_value()
                    || cached.event_created_at > stored_created_at
            }
        };
        if should_write {
            // Read under the SAME lock (the connection mutex is not reentrant,
            // so the public reader would deadlock here).
            match Self::read_pending_edits(&conn, &cached.pubkey_hex)? {
                None => {
                    Self::write_profile_row(&conn, cached)?;
                }
                Some(pending) => {
                    let merged = merge_edits(&cached.metadata, &pending.to_edits(None));
                    Self::write_profile_row(
                        &conn,
                        &CachedProfile {
                            metadata: merged,
                            ..cached.clone()
                        },
                    )?;
                }
            }
        }
        Ok(should_write)
    }

    /// Returns the cached profile for a pubkey hex, or `None`.
    ///
    /// # Errors
    ///
    /// As [`Self::upsert_profile`].
    pub fn get_profile(&self, pubkey_hex: &str) -> Result<Option<CachedProfile>> {
        let conn = self
            .conn()
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        conn.query_row(
            "SELECT pubkey, metadata_json, state, event_created_at, fetched_at
             FROM profiles WHERE pubkey = ?1",
            params![pubkey_hex],
            Self::map_profile_row,
        )
        .optional()
        .map_err(Into::into)
    }

    /// Returns the whole cached view — row plus picture facts — for a batch of
    /// pubkey hexes, under ONE connection lock.
    ///
    /// Per-pubkey semantics are [`Self::get_profile`] paired with
    /// [`Self::has_current_picture`] and
    /// [`Self::get_profile_picture_sha256_hex`], which is what the single-pubkey
    /// FFI read composes from three separate lock acquisitions. A caller that
    /// wants N of them concurrently gets N blocking threads that all queue on
    /// this connection anyway, so the batch takes the lock once and issues the
    /// reads under it.
    ///
    /// One row is returned per input pubkey, in input order: a pubkey with no
    /// cached kind-0 yields a synthesized `Unknown` row rather than being
    /// omitted, so it is indistinguishable from the negative-cache row a
    /// recorded miss leaves behind — which is the honest answer, since both mean
    /// "no kind-0 resolved".
    ///
    /// # Errors
    ///
    /// As [`Self::upsert_profile`].
    pub fn cached_profile_views(&self, pubkeys_hex: &[String]) -> Result<Vec<CachedProfileView>> {
        if pubkeys_hex.is_empty() {
            return Ok(Vec::new());
        }
        let conn = self
            .conn()
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        let mut stmt = conn.prepare(
            "SELECT p.pubkey, p.metadata_json, p.state, p.event_created_at, p.fetched_at,
                    pic.url, pic.sha256, sync.picture_staged
             FROM profiles p
             LEFT JOIN profile_pictures pic ON pic.pubkey = p.pubkey
             LEFT JOIN profile_sync_state sync ON sync.pubkey = p.pubkey
             WHERE p.pubkey = ?1",
        )?;
        let mut out = Vec::with_capacity(pubkeys_hex.len());
        for pubkey_hex in pubkeys_hex {
            let view = stmt
                .query_row(params![pubkey_hex], |row| {
                    let profile = Self::map_profile_row(row)?;
                    let cached_url: Option<String> = row.get(5)?;
                    let sha256: Option<Vec<u8>> = row.get(6)?;
                    let staged: Option<i64> = row.get(7)?;
                    let has_picture =
                        picture_currency(profile.metadata.picture(), cached_url.as_deref())
                            .unwrap_or_else(|| staged.is_some_and(|flag| flag != 0));
                    Ok(CachedProfileView {
                        profile,
                        has_picture,
                        // Paired with `has_picture` here rather than by the
                        // caller, so no reader can key a decode of stale bytes
                        // on a hash the currency check just rejected.
                        picture_sha256_hex: has_picture
                            .then(|| sha256.as_deref().map(sha256_hex))
                            .flatten(),
                    })
                })
                .optional()?;
            out.push(view.unwrap_or_else(|| CachedProfileView::unresolved(pubkey_hex.clone())));
        }
        Ok(out)
    }

    /// Returns cached profiles for a batch of pubkey hexes (present rows only).
    ///
    /// Missing pubkeys are simply absent from the result — the caller decides
    /// whether to refetch.
    ///
    /// # Errors
    ///
    /// As [`Self::upsert_profile`].
    pub fn get_profiles(&self, pubkeys_hex: &[String]) -> Result<Vec<CachedProfile>> {
        if pubkeys_hex.is_empty() {
            return Ok(Vec::new());
        }
        let conn = self
            .conn()
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        let mut stmt = conn.prepare(
            "SELECT pubkey, metadata_json, state, event_created_at, fetched_at
             FROM profiles WHERE pubkey = ?1",
        )?;
        let mut out = Vec::with_capacity(pubkeys_hex.len());
        for pubkey_hex in pubkeys_hex {
            let row = stmt
                .query_row(params![pubkey_hex], Self::map_profile_row)
                .optional()?;
            if let Some(cached) = row {
                out.push(cached);
            }
        }
        Ok(out)
    }

    // NOTE: there is deliberately no blanket "stamp every ATTEMPTED author"
    // method. `touch_profiles_fetched_at` was exactly that, and it was DELETED
    // rather than deprecated: it stamped hits and misses alike, which was
    // correct only while one filter fanned out to the whole read set (a miss
    // then really did mean "nobody has it"). Under one-relay-per-member
    // assignment a miss means "*that* relay lacked it", and stamping it resets
    // the staleness clock and pins the member `Unknown` for a whole tier. Use
    // the split below — `touch_profiles_hit` for authors the relay answered
    // for, `record_profile_misses` for the rest — and stamp an author the cycle
    // never reached in NEITHER (see `profile_stamp_lists` in the FFI crate).

    /// Records a profile fetch **HIT** for each pubkey at `now_unix_secs`:
    /// advances the staleness clock and clears the miss state.
    ///
    /// Call this for every author whose kind-0 the assigned relay actually
    /// returned — including one whose content did not change. kind-0 is
    /// replaceable, so an unchanged profile comes back with the same
    /// `created_at`, [`Self::upsert_profile_if_newer`] correctly declines to
    /// rewrite the row, and `fetched_at` would otherwise stay pinned to the
    /// first-ever fetch, permanently defeating every staleness tier.
    ///
    /// Authors the relay did NOT answer for go to [`Self::record_profile_misses`]
    /// instead. Splitting the two is the whole point: stamping a miss as if it
    /// were a hit is what pins a member `Unknown` for a full staleness tier.
    ///
    /// The `ON CONFLICT` clause updates only `fetched_at`, `miss_count` and
    /// `next_retry_at` — never `state` or `metadata_json` — so recording a hit
    /// can never downgrade cached content.
    ///
    /// # Errors
    ///
    /// As [`Self::upsert_profile`].
    pub fn touch_profiles_hit(&self, pubkeys_hex: &[String], now_unix_secs: i64) -> Result<()> {
        if pubkeys_hex.is_empty() {
            return Ok(());
        }
        let mut conn = self
            .conn()
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        let tx = conn.transaction()?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO profiles
                     (pubkey, metadata_json, state, event_created_at, fetched_at,
                      miss_count, next_retry_at)
                 VALUES (?1, '{}', 0, 0, ?2, 0, 0)
                 ON CONFLICT(pubkey) DO UPDATE SET
                     fetched_at    = excluded.fetched_at,
                     miss_count    = 0,
                     next_retry_at = 0",
            )?;
            for pubkey_hex in pubkeys_hex {
                stmt.execute(params![pubkey_hex, now_unix_secs])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Records a **MISS** on the assigned relay for each pubkey: bumps
    /// `miss_count` and schedules the next retry from
    /// [`PROFILE_MISS_BACKOFF_SECS`].
    ///
    /// This deliberately does **not** touch `fetched_at`, `state` or
    /// `metadata_json`. Under one-relay-per-member assignment a miss carries far
    /// less information than it did when the filter fanned out to the whole
    /// read set: it means "the relay this author hashes to did not have it", not
    /// "no relay has it". Stamping it like a hit would (a) reset the staleness
    /// clock of an already-`Known` row, suppressing the retry that would have
    /// resolved it, and (b) leave a never-resolved author displayed as
    /// `Unknown` until a full staleness tier elapsed. The retry schedule lives
    /// in `next_retry_at` precisely so the miss does not have to lie about
    /// `fetched_at` to be remembered.
    ///
    /// A pubkey with no row yet gets an `Unknown` row seeded with
    /// `miss_count = 1`; its `fetched_at` is set to `now_unix_secs` because a
    /// brand-new row has no prior value to preserve (and seeding `0` would make
    /// any staleness-based caller treat it as infinitely stale, defeating the
    /// backoff it is being given).
    ///
    /// Duplicate entries in `pubkeys_hex` are counted once per occurrence;
    /// callers pass the normalized, de-duplicated list they queried.
    ///
    /// # Errors
    ///
    /// As [`Self::upsert_profile`].
    pub fn record_profile_misses(&self, pubkeys_hex: &[String], now_unix_secs: i64) -> Result<()> {
        if pubkeys_hex.is_empty() {
            return Ok(());
        }
        let mut conn = self
            .conn()
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        let tx = conn.transaction()?;
        {
            // Read-then-write (rather than computing the schedule in SQL) keeps
            // the backoff ladder in Rust as the single source of truth instead
            // of duplicating it as a CASE expression. It is atomic: one lock,
            // one transaction. The write is a single UPSERT whose `fetched_at`
            // therefore applies to the INSERT path ONLY — the `DO UPDATE` arm
            // deliberately leaves an existing row's `fetched_at` / `state` /
            // `metadata_json` untouched.
            let mut read = tx.prepare("SELECT miss_count FROM profiles WHERE pubkey = ?1")?;
            let mut write = tx.prepare(
                "INSERT INTO profiles
                     (pubkey, metadata_json, state, event_created_at, fetched_at,
                      miss_count, next_retry_at)
                 VALUES (?1, '{}', 0, 0, ?2, ?3, ?4)
                 ON CONFLICT(pubkey) DO UPDATE SET
                     miss_count    = excluded.miss_count,
                     next_retry_at = excluded.next_retry_at",
            )?;
            for pubkey_hex in pubkeys_hex {
                // Absent row → prior count 0, so both paths schedule the first
                // ladder rung and land on `miss_count = 1`.
                let prior_miss_count: i64 = read
                    .query_row(params![pubkey_hex], |r| r.get(0))
                    .optional()?
                    .unwrap_or(0)
                    .max(0);
                let retry_at = now_unix_secs.saturating_add(miss_backoff_secs(prior_miss_count));
                write.execute(params![
                    pubkey_hex,
                    now_unix_secs,
                    prior_miss_count.saturating_add(1),
                    retry_at
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// The subset of `pubkeys_hex` that is due a kind-0 fetch, paired with the
    /// **attempt index** to fetch it at.
    ///
    /// The attempt index feeds
    /// [`assigned_relay_for_attempt`](crate::profile::assigned_relay_for_attempt),
    /// which walks the author's rendezvous ranking so a repeated miss retries on
    /// the next-ranked relay instead of hammering the one that already answered
    /// "no" (capped at
    /// [`PROFILE_MAX_RELAY_RANK`](crate::profile::PROFILE_MAX_RELAY_RANK), so
    /// per-author disclosure stays bounded).
    ///
    /// The predicate, in order:
    ///
    /// | row state | condition | attempt |
    /// |---|---|---|
    /// | any (`max_age_secs == 0`, forced) | always due | `miss_count` |
    /// | no row | always due | `0` |
    /// | `Known` | `now - fetched_at >= max_age_secs` and `now >= next_retry_at` | `miss_count` |
    /// | `Unknown` | `now >= next_retry_at` | `miss_count` |
    /// | otherwise | not due | — |
    ///
    /// A hit clears `miss_count` and `next_retry_at`, so a `Known` row no relay
    /// has since answered without is held to its staleness alone, at attempt
    /// `0`. Output preserves input order, one entry per due input element;
    /// callers pass the normalized, de-duplicated list.
    ///
    /// # Errors
    ///
    /// As [`Self::upsert_profile`].
    pub fn profiles_due(
        &self,
        pubkeys_hex: &[String],
        now_unix_secs: i64,
        max_age_secs: i64,
    ) -> Result<Vec<(String, u8)>> {
        if pubkeys_hex.is_empty() {
            return Ok(Vec::new());
        }
        let conn = self
            .conn()
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        let mut stmt = conn.prepare(
            "SELECT state, fetched_at, miss_count, next_retry_at
             FROM profiles WHERE pubkey = ?1",
        )?;
        let mut due = Vec::new();
        for pubkey_hex in pubkeys_hex {
            let row = stmt
                .query_row(params![pubkey_hex], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                })
                .optional()?;
            if let Some(attempt) = Self::due_attempt(row, now_unix_secs, max_age_secs) {
                due.push((pubkey_hex.clone(), attempt));
            }
        }
        Ok(due)
    }

    /// Whether the miss backoff lets `pubkey_hex` be asked for now: true unless
    /// a recorded miss put its retry later — whatever the row's state.
    ///
    /// [`Self::profiles_due`] reads that schedule for an `Unknown` row only and
    /// holds a `Known` one to its staleness tier. That suits a refresh; a
    /// caller owed the relays' own answer ONCE (the storage-reset name reseed)
    /// would be put off by every refresh that stamps the row first.
    ///
    /// # Errors
    ///
    /// As [`Self::upsert_profile`].
    pub fn profile_retry_due(&self, pubkey_hex: &str, now_unix_secs: i64) -> Result<bool> {
        let conn = self
            .conn()
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        let next_retry_at: Option<i64> = conn
            .query_row(
                "SELECT next_retry_at FROM profiles WHERE pubkey = ?1",
                params![pubkey_hex],
                |r| r.get(0),
            )
            .optional()?;
        Ok(next_retry_at.is_none_or(|at| now_unix_secs >= at))
    }

    // ==================== profile-relay salt ====================

    /// Reads the per-install profile-relay salt, minting one on first use.
    ///
    /// The salt keys the rendezvous hash that assigns each author's kind-0 to
    /// exactly one pool relay (`crate::profile::assignment`). It must be
    /// **stable for the life of the install**: every change re-assigns authors
    /// and therefore discloses them to an ADDITIONAL relay, so repeated
    /// rotation converges on "every pool relay has seen every contact". This
    /// method is consequently the only mint site, and it never rotates an
    /// existing, well-formed salt.
    ///
    /// The read and the conditional insert happen under a single acquisition of
    /// the connection lock, and the insert is `INSERT OR IGNORE` followed by a
    /// re-read, so two concurrent first-uses converge on ONE salt (the loser
    /// adopts the winner's) rather than each minting their own and silently
    /// re-assigning half the contact set.
    ///
    /// An unparseable stored value (only reachable through corruption or
    /// tampering — nothing else writes this key) is replaced with a fresh salt
    /// and logged without echoing the value: the previous mapping is
    /// unrecoverable either way, and failing closed here would permanently
    /// disable profile resolution.
    ///
    /// # Errors
    ///
    /// Returns [`CircleError::Storage`] on lock poisoning or if the just-written
    /// row cannot be read back, [`CircleError::Database`] on `SQLite` failure,
    /// and [`CircleError::InvalidData`] if the re-read value is malformed. No
    /// error ever carries the salt or any part of it.
    pub fn get_or_create_profile_relay_salt(&self) -> Result<ProfileRelaySalt> {
        let conn = self
            .conn()
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;

        // Fast path: a well-formed salt is already stored — never rotate it.
        let stored = Self::read_salt_hex(&conn)?;
        if let Some(salt) = stored
            .as_ref()
            .and_then(|hex| ProfileRelaySalt::from_hex(hex).ok())
        {
            return Ok(salt);
        }

        let fresh = ProfileRelaySalt::generate();
        let fresh_hex = fresh.to_hex();

        if stored.is_some() {
            // A row exists but is unusable: overwrite it. The message never
            // includes the stored value (it is an install fingerprint).
            conn.execute(
                "INSERT INTO user_settings (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![PROFILE_RELAY_SALT_KEY, fresh_hex.as_str()],
            )?;
            log::warn!("profile relay salt was unreadable; minted a replacement");
            return Ok(fresh);
        }

        // First use. `OR IGNORE` + re-read makes a concurrent first-use
        // converge on a single salt instead of clobbering one another.
        conn.execute(
            "INSERT OR IGNORE INTO user_settings (key, value) VALUES (?1, ?2)",
            params![PROFILE_RELAY_SALT_KEY, fresh_hex.as_str()],
        )?;
        let winner = Self::read_salt_hex(&conn)?.ok_or_else(|| {
            CircleError::Storage("profile relay salt missing immediately after insert".to_string())
        })?;
        ProfileRelaySalt::from_hex(&winner)
            .map_err(|_| CircleError::InvalidData("profile relay salt is malformed".to_string()))
    }

    // NOTE: there is deliberately no standalone `clear_profile_relay_salt`.
    // Only two things ever destroy the salt, and neither needs one:
    //
    // * profile DELETE — [`Self::wipe_all_profiles`], which drops the row inside
    //   its own transaction;
    // * LOGOUT — the `circles.db` file (and its sidecars) are deleted wholesale
    //   by the FFI wipe, which takes the salt with them because `user_settings`
    //   is the salt's ONLY persistence (no keyring entry, no sidecar file).
    //   Pinned by `profile_relay_salt_does_not_outlive_the_circles_db_file`.
    //
    // A public "clear the salt" method with no caller previously documented
    // itself as the logout path, which was wrong in a way that mattered:
    // it made the logout guarantee look tested when nothing tested it.

    /// Whether an incoming kind-0 with `event_created_at` is newer than the
    /// cached row — the newer-wins gate.
    ///
    /// Returns `true` when there is no cached row (first fetch always writes) or
    /// when the incoming `created_at` is strictly greater than the stored one.
    ///
    /// # Errors
    ///
    /// As [`Self::upsert_profile`].
    pub fn newer_than_cached(&self, pubkey_hex: &str, event_created_at: i64) -> Result<bool> {
        let conn = self
            .conn()
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        let existing: Option<i64> = conn
            .query_row(
                "SELECT event_created_at FROM profiles WHERE pubkey = ?1",
                params![pubkey_hex],
                |r| r.get(0),
            )
            .optional()?;
        Ok(existing.is_none_or(|cached| event_created_at > cached))
    }

    // ==================== picture cache ====================

    /// Inserts or replaces the cached, re-encoded picture for a pubkey hex.
    ///
    /// `sha256` is the raw-download content hash (Blossom commitment);
    /// `canonical` / `thumbnail` are the re-encoded render tiers.
    ///
    /// # Errors
    ///
    /// As [`Self::upsert_profile`].
    pub fn upsert_profile_picture(
        &self,
        pubkey_hex: &str,
        url: &str,
        sha256: &[u8],
        canonical: &[u8],
        thumbnail: &[u8],
        updated_at: i64,
    ) -> Result<()> {
        let conn = self
            .conn()
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        Self::write_profile_picture_row(
            &conn, pubkey_hex, url, sha256, canonical, thumbnail, updated_at,
        )?;
        Ok(())
    }

    /// Returns the cached thumbnail bytes for a pubkey hex, or `None`.
    ///
    /// A thumbnail an earlier build cached below
    /// [`AVATAR_THUMB_EDGE_PX`](crate::avatar::AVATAR_THUMB_EDGE_PX) is
    /// re-derived from the row's canonical bytes on this first read and stored,
    /// so an upgrade neither re-downloads a picture nor stalls the open. The
    /// re-encode runs off the database lock, and is stored only while the row
    /// still holds the picture it was derived from; if it fails, the stored
    /// thumbnail is returned as it is.
    ///
    /// # Errors
    ///
    /// As [`Self::upsert_profile`].
    pub fn get_profile_thumbnail(&self, pubkey_hex: &str) -> Result<Option<Zeroizing<Vec<u8>>>> {
        let Some(thumbnail) = self.get_picture_column(pubkey_hex, "thumbnail")? else {
            return Ok(None);
        };
        if thumbnail_is_current(&thumbnail) {
            return Ok(Some(thumbnail));
        }
        let row: Option<(Zeroizing<Vec<u8>>, Vec<u8>, i64)> = {
            let conn = self.conn().lock().map_err(|e| {
                CircleError::Storage(format!("Failed to acquire database lock: {e}"))
            })?;
            conn.query_row(
                "SELECT canonical, sha256, updated_at FROM profile_pictures WHERE pubkey = ?1",
                params![pubkey_hex],
                |r| Ok((Zeroizing::new(r.get(0)?), r.get(1)?, r.get(2)?)),
            )
            .optional()?
        };
        let Some((canonical, sha256, updated_at)) = row else {
            return Ok(Some(thumbnail));
        };
        let Ok(fresh) = rederive_thumbnail(&canonical) else {
            return Ok(Some(thumbnail));
        };
        // Storing only refreshes the cache: a failed write must not cost this
        // read the bytes it already holds. The next read derives them again.
        let _ = self.store_rederived_thumbnail(pubkey_hex, &fresh, &sha256, updated_at);
        Ok(Some(fresh))
    }

    /// Stores a re-derived thumbnail only if the row still holds the picture
    /// (`sha256`, `updated_at`) it was derived from: a picture written while it
    /// was being re-encoded keeps its own thumbnail.
    fn store_rederived_thumbnail(
        &self,
        pubkey_hex: &str,
        thumbnail: &[u8],
        sha256: &[u8],
        updated_at: i64,
    ) -> Result<()> {
        let conn = self
            .conn()
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        conn.execute(
            "UPDATE profile_pictures SET thumbnail = ?1
             WHERE pubkey = ?2 AND sha256 = ?3 AND updated_at = ?4",
            params![thumbnail, pubkey_hex, sha256, updated_at],
        )?;
        Ok(())
    }

    /// Returns the cached canonical (full-res) bytes for a pubkey hex, or
    /// `None`.
    ///
    /// # Errors
    ///
    /// As [`Self::upsert_profile`].
    pub fn get_profile_picture(&self, pubkey_hex: &str) -> Result<Option<Zeroizing<Vec<u8>>>> {
        self.get_picture_column(pubkey_hex, "canonical")
    }

    /// Returns the URL the cached picture bytes were downloaded from, or `None`
    /// when no bytes are cached for this pubkey.
    ///
    /// Used to detect a stale byte cache: when a member changes or removes their
    /// kind-0 `picture`, the current URL diverges from the one recorded here, so
    /// the bytes must be re-downloaded or cleared (bug HIGH-2).
    ///
    /// # Errors
    ///
    /// As [`Self::upsert_profile`].
    pub fn get_profile_picture_url(&self, pubkey_hex: &str) -> Result<Option<String>> {
        let conn = self
            .conn()
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        conn.query_row(
            "SELECT url FROM profile_pictures WHERE pubkey = ?1",
            params![pubkey_hex],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .map_err(Into::into)
    }

    /// Returns the hex SHA-256 content hash of the cached picture bytes, or
    /// `None` when no bytes are cached for this pubkey.
    ///
    /// This is the decode-cache key Flutter's marker avatar layer keys off
    /// (`Profile.pictureHash`). Blossom URLs are content-addressed, so the hash
    /// changes exactly when the picture does — making it a correct cache key
    /// AND a correct invalidation signal.
    ///
    /// # Errors
    ///
    /// As [`Self::upsert_profile`].
    pub fn get_profile_picture_sha256_hex(&self, pubkey_hex: &str) -> Result<Option<String>> {
        let conn = self
            .conn()
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        let sha256 = conn
            .query_row(
                "SELECT sha256 FROM profile_pictures WHERE pubkey = ?1",
                params![pubkey_hex],
                |r| r.get::<_, Vec<u8>>(0),
            )
            .optional()?;
        Ok(sha256.as_deref().map(sha256_hex))
    }

    /// Whether cached picture bytes exist AND their recorded URL still equals the
    /// member's current kind-0 `picture` URL (`current_url`).
    ///
    /// This is the source of truth for the FFI `has_picture` flag: a changed or
    /// cleared `picture` URL (or absent bytes) makes cached bytes stale, so this
    /// returns `false` and the Dart gate re-downloads/clears (bug HIGH-2).
    ///
    /// A STAGED own picture — sanitized bytes cached with an empty `url` because
    /// the Blossom upload has not landed yet — is reported as CURRENT. It is the
    /// picture the user just chose, and comparing its (nonexistent) URL against
    /// the still-old kind-0 `picture` would report it stale and blank the avatar
    /// the save was supposed to show.
    ///
    /// # Errors
    ///
    /// As [`Self::upsert_profile`].
    pub fn has_current_picture(&self, pubkey_hex: &str, current_url: Option<&str>) -> Result<bool> {
        let cached_url = self.get_profile_picture_url(pubkey_hex)?;
        // Only the staged case needs the third query, so it stays lazy.
        picture_currency(current_url, cached_url.as_deref())
            .map_or_else(|| self.profile_picture_is_staged(pubkey_hex), Ok)
    }

    /// Deletes the cached picture row for a single pubkey hex (per-pubkey, unlike
    /// the wholesale [`Self::wipe_all_profiles`]).
    ///
    /// Called when a member removes their `picture`, so the stale bytes stop
    /// rendering — without this the removed avatar reappears from the byte
    /// cache and persists across restart (bugs HIGH-1 / HIGH-2). Deleting an
    /// absent row is a harmless no-op. The local user's own removal does not
    /// come here: [`Self::stage_own_picture_removal`] deletes every own picture
    /// row in its own transaction.
    ///
    /// A STAGED row (empty `url`) is left: it is not a cached copy of a
    /// published picture but bytes the user saved and has not uploaded yet.
    ///
    /// # Errors
    ///
    /// As [`Self::upsert_profile`].
    pub fn delete_profile_picture(&self, pubkey_hex: &str) -> Result<()> {
        let conn = self
            .conn()
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        conn.execute(
            "DELETE FROM profile_pictures WHERE pubkey = ?1 AND url <> ''",
            params![pubkey_hex],
        )?;
        Ok(())
    }

    // ==================== retraction gate ====================

    /// Whether this pubkey has an existing public footprint worth retracting —
    /// the no-op gate for the ungated "delete/remove" actions.
    ///
    /// `true` iff any of the following holds: a kind-0 row exists in
    /// `published_events` for this pubkey; a picture with a REAL (non-empty)
    /// URL is cached; or a resolved kind-0 (`state = Known` with a non-zero
    /// `event_created_at`) is cached. Retraction callers become a no-op when
    /// this is `false`, so they can never mint a first public event for a
    /// pubkey that never published (Security review F2).
    ///
    /// # Why the picture arm excludes an empty URL, and why the third arm exists
    ///
    /// A locally STAGED picture is bytes cached with an empty `url` — nothing
    /// public exists for it yet — so it must not arm the gate. But requiring a
    /// non-empty URL on its own would also DISARM an imported-nsec account whose
    /// real cached picture row is overwritten by the staging marker. The third
    /// arm covers that (and the pre-existing hole of an imported account with a
    /// published kind-0 but no picture): a kind-0 this device actually saw or
    /// published always carries `event_created_at > 0`, while staging
    /// deliberately leaves it at 0.
    ///
    /// # Errors
    ///
    /// As [`Self::upsert_profile`].
    pub fn has_published_profile(&self, pubkey: &PublicKey) -> Result<bool> {
        // kind-0 is a plain replaceable event: empty `d` tag.
        let published_kind0 = self.last_published_event(0, "", pubkey)?.is_some();
        let (has_known_picture, seen_kind0) = {
            let pubkey_hex = pubkey.to_hex();
            let conn = self.conn().lock().map_err(|e| {
                CircleError::Storage(format!("Failed to acquire database lock: {e}"))
            })?;
            let has_known_picture = conn
                .query_row(
                    "SELECT 1 FROM profile_pictures WHERE pubkey = ?1 AND url <> ''",
                    params![pubkey_hex],
                    |_| Ok(()),
                )
                .optional()?
                .is_some();
            let seen_kind0 = conn
                .query_row(
                    "SELECT 1 FROM profiles
                     WHERE pubkey = ?1 AND state = ?2 AND event_created_at > 0",
                    params![pubkey_hex, ProfileState::Known.as_db_value()],
                    |_| Ok(()),
                )
                .optional()?
                .is_some();
            (has_known_picture, seen_kind0)
        };
        // Delegates to the pure gate in `crate::profile::consent` so the module
        // that owns the invariant defines it.
        Ok(crate::profile::consent::has_published_profile(
            published_kind0,
            has_known_picture,
            seen_kind0,
        ))
    }

    /// Wipes all cached profiles and pictures **and the profile-relay salt**,
    /// and leaves ONE row: the record of the blank profile that replaced the
    /// user's own.
    ///
    /// # Why the blank is recorded
    ///
    /// The deleted profile is still on every relay that did not take the
    /// blank. With no dated own row, the next edit would be merged onto
    /// whichever copy answered — the deleted one, signed back newer than the
    /// blank — and the next fetch would cache it again. The record is the
    /// blank as published: empty, `Known`, dated `blank_created_at`, so
    /// [`merge_base`](crate::profile::merge_base) and
    /// [`Self::upsert_profile_if_newer`] both hold an older copy to be
    /// superseded. The caller reaches this only after a relay acknowledged
    /// the blank; a blank nobody took is no profile to record.
    ///
    /// The blank's publication is recorded in the same transaction
    /// (`published_events`, what a later NIP-09 deletion names and what keeps
    /// the retraction gate armed), so the device never holds "a blank was
    /// published" beside the profile the blank replaced, or the reverse.
    ///
    /// # Which path reaches this — and which does not
    ///
    /// This is the PROFILE-DELETE path (the FFI `delete_my_public_profile`
    /// retraction), not the logout path. Logout deletes the whole `circles.db`
    /// file instead, so it destroys the same rows without calling anything here.
    /// Do not describe this method as "the account wipe": a reader who believes
    /// that will also believe logout's salt destruction is covered by
    /// `profile_relay_salt_is_cleared_by_wipe_all_profiles`, and it is not — see
    /// `profile_relay_salt_does_not_outlive_the_circles_db_file` for the test
    /// that actually pins logout.
    ///
    /// # Why the salt goes too
    ///
    /// Dropping the salt is not housekeeping, it is a linkability fix: a
    /// surviving salt gives the next identity on this device the previous
    /// identity's per-author relay assignment, so a pool relay that served both
    /// would see one install's stable assignment fingerprint span two pubkeys
    /// and could link them.
    ///
    /// The delete is issued inside this method's transaction, via the shared
    /// [`Self::delete_salt_row`] statement, so it cannot drift from the salt
    /// key the reader/minter uses.
    ///
    /// # Why the outbox is reset, never deleted
    ///
    /// `profile_sync_state` is the one table here whose rows survive: they are
    /// RESET in place (nothing pending, coverage counters level with
    /// `local_version`). Deleting them would restart `local_version` at 0, so a
    /// save made after the wipe would look older than a publish recorded before
    /// it and the sync commit's compare-and-set would clear a pending edit it
    /// never published.
    ///
    /// # A blank some relay did not take is owed
    ///
    /// Unless `covered` (the relays that took the blank) covers `pool`, a
    /// relay that did not still serves the deleted profile. After the reset,
    /// in this transaction, the blank becomes the version the own row owes
    /// ([`Self::write_unqueued_publish_owed`]) and the owed event, so the sync
    /// re-sends that same blank to the rest of the pool on its ladder.
    ///
    /// # Errors
    ///
    /// As [`Self::upsert_profile`].
    pub fn wipe_all_profiles(
        &self,
        own_pubkey: &PublicKey,
        blank: &Event,
        covered: &[String],
        pool: &[String],
        now: i64,
    ) -> Result<()> {
        let blank_created_at = i64::try_from(blank.created_at.as_secs())
            .map_err(|_| CircleError::Storage("kind-0 timestamp out of range".to_string()))?;
        let mut conn = self
            .conn()
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        let tx = conn.transaction()?;
        let own_hex = own_pubkey.to_hex();
        tx.execute("DELETE FROM profiles", [])?;
        tx.execute("DELETE FROM profile_pictures", [])?;
        Self::write_profile_row(
            &tx,
            &CachedProfile {
                pubkey_hex: own_hex.clone(),
                metadata: ProfileMetadata::default(),
                state: ProfileState::Known,
                event_created_at: blank_created_at,
                fetched_at: now,
            },
        )?;
        Self::write_published_event_row(&tx, 0, "", &blank.id, own_pubkey, now)?;
        Self::ensure_profile_sync_row(&tx, &own_hex)?;
        Self::reset_profile_sync_rows(&tx, None)?;
        if !uncovered(pool, covered).is_empty() {
            Self::write_unqueued_publish_owed(&tx, &own_hex, now)?;
            let owed_version: i64 = tx.query_row(
                "SELECT local_version FROM profile_sync_state WHERE pubkey = ?1",
                params![own_hex],
                |r| r.get(0),
            )?;
            Self::write_publish_debt(&tx, &own_hex, owed_version, blank, covered)?;
        }
        Self::delete_salt_row(&tx)?;
        tx.commit()?;
        Ok(())
    }

    // ---- private helpers ----

    /// Deletes the stored profile-relay salt on an already-locked connection.
    ///
    /// Takes the connection rather than re-locking so [`Self::wipe_all_profiles`]
    /// can issue it inside its own transaction (the connection mutex is not
    /// reentrant), and keeps the `DELETE` in one place so it cannot drift from
    /// the key [`Self::read_salt_hex`] reads.
    fn delete_salt_row(conn: &Connection) -> rusqlite::Result<()> {
        conn.execute(
            "DELETE FROM user_settings WHERE key = ?1",
            params![PROFILE_RELAY_SALT_KEY],
        )?;
        Ok(())
    }

    /// Reads the raw salt hex, wrapped in [`Zeroizing`] so the plaintext
    /// encoding does not linger after parsing.
    fn read_salt_hex(conn: &Connection) -> rusqlite::Result<Option<Zeroizing<String>>> {
        let raw: Option<String> = conn
            .query_row(
                "SELECT value FROM user_settings WHERE key = ?1",
                params![PROFILE_RELAY_SALT_KEY],
                |r| r.get::<_, String>(0),
            )
            .optional()?;
        Ok(raw.map(Zeroizing::new))
    }

    /// The pure due-predicate behind [`Self::profiles_due`], split out so every
    /// branch is unit-testable without a database.
    ///
    /// `row` is `(state, fetched_at, miss_count, next_retry_at)`, or `None` when
    /// the author has no cached row at all.
    fn due_attempt(row: Option<(i64, i64, i64, i64)>, now: i64, max_age_secs: i64) -> Option<u8> {
        let Some((state, fetched_at, miss_count, next_retry_at)) = row else {
            // Never attempted: due now, at the top-ranked relay.
            return Some(0);
        };
        if max_age_secs == 0 {
            // Forced refresh (user-initiated). Resume the ladder where the
            // recorded misses left off rather than re-asking the relay that
            // already answered "no".
            return Some(Self::attempt_index(miss_count));
        }
        if state == ProfileState::Known.as_db_value() {
            // Resolved content: staleness — and, once a relay has answered
            // without it, the backoff too, or a stale row would re-ask that
            // relay on every trigger and never reach the other one.
            let aged = now.saturating_sub(fetched_at) >= max_age_secs;
            return (aged && now >= next_retry_at).then(|| Self::attempt_index(miss_count));
        }
        // Unresolved: the backoff schedule is authoritative, NOT `fetched_at`.
        (now >= next_retry_at).then(|| Self::attempt_index(miss_count))
    }

    /// The ladder rung a stored `miss_count` asks at: the misses wrapped over
    /// the ranks an author may be disclosed to, so each miss moves to the other
    /// relay and none is left behind for good. A negative value (only
    /// reachable by hand-editing the database) reads as zero.
    fn attempt_index(miss_count: i64) -> u8 {
        let ranks = i64::try_from(crate::profile::PROFILE_MAX_RELAY_RANK).unwrap_or(1);
        u8::try_from(miss_count.max(0) % ranks).unwrap_or(0)
    }

    /// Writes (insert-or-replace) a picture row on an ALREADY-LOCKED connection,
    /// then evicts down to [`PICTURE_CACHE_MAX_PEOPLE`].
    ///
    /// Split out of [`Self::upsert_profile_picture`] so the own-profile sync
    /// commit can re-stamp a staged row with its real Blossom URL from inside
    /// its transaction. The connection mutex is a plain `std::sync::Mutex` and
    /// is not reentrant, so calling the public method there would deadlock
    /// rather than block — and duplicating the statement would give the picture
    /// row two writers that could drift apart.
    ///
    /// Being the single writer is also what makes it the right place for the
    /// cap: the population can only grow here, so bounding it here bounds it
    /// everywhere.
    pub(super) fn write_profile_picture_row(
        conn: &Connection,
        pubkey_hex: &str,
        url: &str,
        sha256: &[u8],
        canonical: &[u8],
        thumbnail: &[u8],
        updated_at: i64,
    ) -> rusqlite::Result<()> {
        conn.execute(
            "INSERT INTO profile_pictures (pubkey, url, sha256, canonical, thumbnail, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(pubkey) DO UPDATE SET
                url        = excluded.url,
                sha256     = excluded.sha256,
                canonical  = excluded.canonical,
                thumbnail  = excluded.thumbnail,
                updated_at = excluded.updated_at",
            params![pubkey_hex, url, sha256, canonical, thumbnail, updated_at],
        )?;
        Self::prune_picture_cache(conn, pubkey_hex)
    }

    /// Evicts least-recently-used picture rows until at most
    /// [`PICTURE_CACHE_MAX_PEOPLE`] other people's pictures remain (owner
    /// decision D5).
    ///
    /// # What "recently used" means here
    ///
    /// `MAX(updated_at, fetched_at)` — the later of the last time these bytes
    /// were written and the last time a relay answered for this person's
    /// kind-0. The second half is the load-bearing one: `touch_profiles_hit`
    /// advances `fetched_at` for exactly the authors the current refresh cycle
    /// asked about, i.e. the people the app is currently rendering, so a
    /// co-member seen daily keeps re-ranking even though their photo never
    /// changes. Ranking on `updated_at` alone would evict them ahead of a
    /// stranger whose avatar happened to be downloaded once. A person with no
    /// `profiles` row at all sorts as `updated_at` and is evicted first, which
    /// is the honest answer for bytes no cached identity refers to.
    ///
    /// # Two rows are never evicted
    ///
    /// * **The row just written.** A first-sight download can arrive with an
    ///   older `fetched_at` than everyone else's, and a cache that evicts what
    ///   it was just asked to store would re-download it forever.
    /// * **The local user's own row**, identified by its `profile_sync_state`
    ///   outbox row. It may hold a STAGED picture — sanitized bytes with an
    ///   empty `url` whose Blossom upload has not landed — which exists nowhere
    ///   else and cannot be re-downloaded; evicting it would silently discard
    ///   the photo the user just chose, and would drop the picture arm of the
    ///   retraction gate ([`Self::has_published_profile`]) with it. Staging
    ///   writes the picture row BEFORE the outbox row, so on a first-ever
    ///   staging the just-written exclusion is what protects it; both writes
    ///   share one transaction, so no other write can interleave.
    fn prune_picture_cache(conn: &Connection, just_written: &str) -> rusqlite::Result<()> {
        let cached: i64 = conn.query_row(
            "SELECT COUNT(*) FROM profile_pictures
              WHERE pubkey NOT IN (SELECT pubkey FROM profile_sync_state)",
            [],
            |r| r.get(0),
        )?;
        let excess = cached - i64::from(PICTURE_CACHE_MAX_PEOPLE);
        if excess <= 0 {
            return Ok(());
        }
        // Both statements run under the caller's already-held lock (and, where
        // there is one, its transaction), so the count cannot go stale between
        // them.
        conn.execute(
            "DELETE FROM profile_pictures WHERE pubkey IN (
                 SELECT pic.pubkey
                   FROM profile_pictures pic
                   LEFT JOIN profiles p ON p.pubkey = pic.pubkey
                  WHERE pic.pubkey <> ?1
                    AND pic.pubkey NOT IN (SELECT pubkey FROM profile_sync_state)
                  ORDER BY MAX(pic.updated_at, COALESCE(p.fetched_at, 0)) ASC,
                           pic.pubkey ASC
                  LIMIT ?2
             )",
            params![just_written, excess],
        )?;
        Ok(())
    }

    /// Writes (insert-or-replace) a profile row on an already-locked
    /// connection, returning the row as it was actually stored.
    ///
    /// Shared by [`Self::upsert_profile`] (unconditional),
    /// [`Self::upsert_profile_if_newer`] (which first reads the existing row
    /// under the same lock) and the own-profile sync's staging / commit
    /// transactions, keeping the `INSERT … ON CONFLICT` SQL in one place.
    ///
    /// # The display-name sanitizer runs HERE
    ///
    /// This is the only writer of `profiles.metadata_json`, and therefore the
    /// only point at which a name from a stranger's kind-0 becomes a row Haven
    /// will render. The sibling writers `touch_profiles_hit` and
    /// `record_profile_misses` both write the literal `'{}'` on INSERT and
    /// leave `metadata_json` alone on conflict, so "one write site for the
    /// name" is a fact about this function rather than about the table.
    ///
    /// Sanitizing here — rather than at each render site — is what makes it
    /// impossible for a consumer to forget. It returns the sanitized row for
    /// the same reason: `stage_own_profile_edits` hands its result straight to
    /// the UI, and a returned row that differed from the stored one would be a
    /// rendering path that skipped the sanitizer.
    pub(super) fn write_profile_row(
        conn: &rusqlite::Connection,
        cached: &CachedProfile,
    ) -> rusqlite::Result<CachedProfile> {
        // Field by field, not `..cached.clone()`: the struct update would clone
        // `metadata` only to drop it for the sanitized copy on the next line.
        let cached = CachedProfile {
            pubkey_hex: cached.pubkey_hex.clone(),
            metadata: cached.metadata.sanitized(),
            state: cached.state,
            event_created_at: cached.event_created_at,
            fetched_at: cached.fetched_at,
        };
        let metadata_json = cached.metadata.as_metadata().as_json();
        conn.execute(
            "INSERT INTO profiles (pubkey, metadata_json, state, event_created_at, fetched_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(pubkey) DO UPDATE SET
                metadata_json    = excluded.metadata_json,
                state            = excluded.state,
                event_created_at = excluded.event_created_at,
                fetched_at       = excluded.fetched_at",
            params![
                cached.pubkey_hex,
                metadata_json,
                cached.state.as_db_value(),
                cached.event_created_at,
                cached.fetched_at,
            ],
        )?;
        Ok(cached)
    }

    /// Maps a `profiles` row to a [`CachedProfile`].
    pub(super) fn map_profile_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<CachedProfile> {
        let pubkey_hex: String = row.get(0)?;
        let metadata_json: String = row.get(1)?;
        let state: i64 = row.get(2)?;
        let event_created_at: i64 = row.get(3)?;
        let fetched_at: i64 = row.get(4)?;
        // A stored row is always valid JSON (we write via `Metadata::as_json`);
        // fall back to the empty default rather than failing the whole read.
        let metadata = Metadata::from_json(&metadata_json).unwrap_or_default();
        Ok(CachedProfile {
            pubkey_hex,
            // Sanitized on the way OUT as well as on the way in. The write side
            // cleans everything stored from now on; this covers the rows an
            // upgraded install already holds, which `upsert_profile_if_newer`
            // would decline to rewrite until a strictly newer kind-0 arrived —
            // i.e. possibly never. The sanitizer is idempotent, so a row
            // written by the current code passes through unchanged.
            metadata: ProfileMetadata::from_metadata(metadata).sanitized(),
            state: ProfileState::from_db_value(state),
            event_created_at,
            fetched_at,
        })
    }

    /// Shared body for thumbnail / canonical picture reads.
    fn get_picture_column(
        &self,
        pubkey_hex: &str,
        column: &str,
    ) -> Result<Option<Zeroizing<Vec<u8>>>> {
        // `column` is a fixed internal literal ("thumbnail" / "canonical"),
        // never user input — no injection surface.
        let sql = format!("SELECT {column} FROM profile_pictures WHERE pubkey = ?1");
        let conn = self
            .conn()
            .lock()
            .map_err(|e| CircleError::Storage(format!("Failed to acquire database lock: {e}")))?;
        let bytes: Option<Vec<u8>> = conn
            .query_row(&sql, params![pubkey_hex], |r| r.get(0))
            .optional()?;
        Ok(bytes.map(Zeroizing::new))
    }
}

impl CircleManager {
    /// See [`CircleStorage::cached_profile_views`].
    ///
    /// Sits beside the storage method rather than with the manager's other
    /// profile passthroughs because the whole point of the call is the single
    /// lock acquisition, and a caller reading it here can see what it forwards
    /// to.
    ///
    /// # Errors
    ///
    /// Propagates database errors.
    pub fn cached_profile_views(&self, pubkeys_hex: &[String]) -> Result<Vec<CachedProfileView>> {
        self.storage.cached_profile_views(pubkeys_hex)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nostr::prelude::{EventBuilder, FinalizeEvent, Keys, Kind};

    use crate::avatar::StagedPicture;

    /// Reads the raw miss-cache columns for a pubkey (`None` when no row).
    fn miss_state(storage: &CircleStorage, pubkey_hex: &str) -> Option<(i64, i64)> {
        let conn = storage.conn().lock().unwrap();
        conn.query_row(
            "SELECT miss_count, next_retry_at FROM profiles WHERE pubkey = ?1",
            params![pubkey_hex],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .unwrap()
    }

    /// The `profiles` column names, in declaration order.
    fn profile_columns(storage: &CircleStorage) -> Vec<String> {
        let conn = storage.conn().lock().unwrap();
        let mut stmt = conn.prepare("PRAGMA table_info(profiles)").unwrap();
        let cols = stmt
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .collect::<std::result::Result<Vec<_>, _>>()
            .unwrap();
        cols
    }

    /// The raw stored salt hex, or `None`.
    fn stored_salt_hex(storage: &CircleStorage) -> Option<String> {
        let conn = storage.conn().lock().unwrap();
        conn.query_row(
            "SELECT value FROM user_settings WHERE key = ?1",
            params![PROFILE_RELAY_SALT_KEY],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .unwrap()
    }

    fn one(pubkey_hex: &str) -> Vec<String> {
        vec![pubkey_hex.to_string()]
    }

    /// The stored `metadata_json`, read WITHOUT `map_profile_row` — otherwise a
    /// write-side assertion could be satisfied by the read-side sanitizer.
    fn raw_metadata_json(storage: &CircleStorage, pubkey_hex: &str) -> Option<String> {
        let conn = storage.conn().lock().unwrap();
        conn.query_row(
            "SELECT metadata_json FROM profiles WHERE pubkey = ?1",
            params![pubkey_hex],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .unwrap()
    }

    /// A signed blank of `keys` and the pool its wipe records: one relay,
    /// which took it, unless a test says otherwise.
    fn blank_of(keys: &nostr::prelude::Keys) -> (nostr::prelude::Event, Vec<String>) {
        let blank = crate::profile::build_blank_metadata_event(keys, None).expect("blank");
        (blank, vec!["wss://a.example".to_string()])
    }

    fn ts_of(event: &nostr::prelude::Event) -> i64 {
        i64::try_from(event.created_at.as_secs()).expect("a timestamp")
    }

    fn known_profile(
        pubkey_hex: &str,
        name: &str,
        created_at: i64,
        fetched_at: i64,
    ) -> CachedProfile {
        let md = Metadata::new().name(name);
        CachedProfile {
            pubkey_hex: pubkey_hex.to_string(),
            metadata: ProfileMetadata::from_metadata(md),
            state: ProfileState::Known,
            event_created_at: created_at,
            fetched_at,
        }
    }

    /// What `profile::merge_base` relies on when it prefers this row to an
    /// older relay answer: the row is the event's whole metadata object, the
    /// fields Haven does not model included.
    #[test]
    fn the_cached_own_row_keeps_every_field_of_the_event_it_records() {
        let storage = CircleStorage::in_memory().unwrap();
        let content = r#"{"name":"me","display_name":"Me","about":"bio",
            "website":"https://w.example","picture":"https://p.example/a.jpg",
            "banner":"https://p.example/b.jpg","nip05":"me@example.com",
            "lud06":"lnurl1x","lud16":"me@wallet.example",
            "bot":true,"pronouns":"they","nested":{"a":[1,2]}}"#;
        storage
            .upsert_profile_if_newer(&CachedProfile {
                pubkey_hex: "aa".to_string(),
                metadata: ProfileMetadata::from_metadata(Metadata::from_json(content).unwrap()),
                state: ProfileState::Known,
                event_created_at: 1_000,
                fetched_at: 1_000,
            })
            .unwrap();

        let stored = storage.get_profile("aa").unwrap().expect("row present");
        assert_eq!(
            serde_json::to_value(stored.metadata.as_metadata()).unwrap(),
            serde_json::from_str::<serde_json::Value>(content).unwrap(),
        );
    }

    #[test]
    fn write_profile_row_sanitizes_every_renderable_name_it_stores() {
        let storage = CircleStorage::in_memory().unwrap();
        let md = Metadata::new()
            .display_name("Ali\u{202E}ce")
            .name("bo\u{200B}b")
            .custom_field("displayName", "ca\u{2066}rol")
            .custom_field("username", "\u{0000}");
        storage
            .upsert_profile(&CachedProfile {
                pubkey_hex: "aa".to_string(),
                metadata: ProfileMetadata::from_metadata(md),
                state: ProfileState::Known,
                event_created_at: 1_000,
                fetched_at: 1_000,
            })
            .unwrap();

        let raw = raw_metadata_json(&storage, "aa").expect("row present");
        assert!(!raw.contains('\u{202E}'), "bidi override reached the DB");
        assert!(!raw.contains('\u{200B}'), "zero-width space reached the DB");
        assert!(!raw.contains('\u{2066}'), "isolate reached the DB");
        assert!(!raw.contains('\u{0000}'), "NUL reached the DB");

        let got = storage.get_profile("aa").unwrap().expect("row present");
        assert_eq!(got.metadata.display_name(), Some("Alice"));
        assert_eq!(got.metadata.name(), Some("bob"));
        assert_eq!(got.metadata.resolve_display_name(), Some("Alice"));
    }

    #[test]
    fn a_row_written_before_the_sanitizer_existed_is_sanitized_on_read() {
        // An upgraded install keeps its cached rows, and
        // `upsert_profile_if_newer` declines to rewrite one until a strictly
        // newer kind-0 arrives — which for an abandoned pubkey is never.
        let storage = CircleStorage::in_memory().unwrap();
        {
            let conn = storage.conn().lock().unwrap();
            conn.execute(
                "INSERT INTO profiles (pubkey, metadata_json, state, event_created_at, fetched_at)
                 VALUES ('aa', ?1, 1, 1000, 1000)",
                params![r#"{"display_name":"Ali\u202Ece"}"#],
            )
            .unwrap();
        }

        let got = storage.get_profile("aa").unwrap().expect("row present");
        assert_eq!(got.metadata.display_name(), Some("Alice"));
        assert_eq!(
            storage.get_profiles(&one("aa")).unwrap()[0]
                .metadata
                .display_name(),
            Some("Alice"),
            "the batch read shares the mapper"
        );
    }

    #[test]
    fn the_other_two_profile_writers_never_write_a_name() {
        // Sanitizing in `write_profile_row` covers the whole table only because
        // the sibling writers leave `metadata_json` alone: on conflict neither
        // updates it, and on insert both seed an empty object.
        let storage = CircleStorage::in_memory().unwrap();
        storage
            .upsert_profile(&known_profile("aa", "alice", 1, 1))
            .unwrap();
        storage.touch_profiles_hit(&one("aa"), 2).unwrap();
        storage.record_profile_misses(&one("aa"), 3).unwrap();
        assert_eq!(
            raw_metadata_json(&storage, "aa").as_deref(),
            Some(r#"{"name":"alice"}"#)
        );

        storage.touch_profiles_hit(&one("bb"), 2).unwrap();
        storage.record_profile_misses(&one("cc"), 3).unwrap();
        assert_eq!(raw_metadata_json(&storage, "bb").as_deref(), Some("{}"));
        assert_eq!(raw_metadata_json(&storage, "cc").as_deref(), Some("{}"));
    }

    #[test]
    fn upsert_profile_returns_the_row_it_stored() {
        // The optimistic publish path hands this return value straight to the
        // UI. A returned row that differed from the WRITTEN one would be a
        // rendering path that skipped the sanitizer — the screen showing
        // exactly the text the sanitizer had just rejected, then silently
        // correcting itself on the next read.
        let storage = CircleStorage::in_memory().unwrap();
        let hostile = CachedProfile {
            pubkey_hex: "aa".to_string(),
            metadata: ProfileMetadata::from_metadata(
                Metadata::new().display_name("Ada\u{202E}  Lovelace"),
            ),
            state: ProfileState::Known,
            event_created_at: 1_000,
            fetched_at: 1_000,
        };

        let returned = storage.upsert_profile(&hostile).unwrap();

        assert_eq!(returned.metadata.display_name(), Some("Ada Lovelace"));
        assert_eq!(
            storage.get_profile("aa").unwrap().unwrap().metadata,
            returned.metadata,
            "returned row must equal the stored row"
        );
    }

    #[test]
    fn upsert_and_get() {
        let storage = CircleStorage::in_memory().unwrap();
        let cached = known_profile("aa", "alice", 1_000, 5_000);
        storage.upsert_profile(&cached).unwrap();

        let got = storage.get_profile("aa").unwrap().expect("row present");
        assert_eq!(got.pubkey_hex, "aa");
        assert_eq!(got.state, ProfileState::Known);
        assert_eq!(got.event_created_at, 1_000);
        assert_eq!(got.fetched_at, 5_000);
        assert_eq!(got.metadata.name(), Some("alice"));

        // Missing pubkey → None.
        assert!(storage.get_profile("bb").unwrap().is_none());
    }

    #[test]
    fn upsert_replaces_on_conflict() {
        let storage = CircleStorage::in_memory().unwrap();
        storage
            .upsert_profile(&known_profile("aa", "old", 1_000, 5_000))
            .unwrap();
        storage
            .upsert_profile(&known_profile("aa", "new", 2_000, 6_000))
            .unwrap();
        let got = storage.get_profile("aa").unwrap().unwrap();
        assert_eq!(got.metadata.name(), Some("new"));
        assert_eq!(got.event_created_at, 2_000);
    }

    #[test]
    fn get_profiles_returns_present_rows_only() {
        let storage = CircleStorage::in_memory().unwrap();
        storage
            .upsert_profile(&known_profile("aa", "alice", 1, 1))
            .unwrap();
        storage
            .upsert_profile(&known_profile("cc", "carol", 1, 1))
            .unwrap();
        let got = storage
            .get_profiles(&["aa".to_string(), "bb".to_string(), "cc".to_string()])
            .unwrap();
        assert_eq!(got.len(), 2);
        assert!(got.iter().any(|p| p.pubkey_hex == "aa"));
        assert!(got.iter().any(|p| p.pubkey_hex == "cc"));
        // Empty input short-circuits.
        assert!(storage.get_profiles(&[]).unwrap().is_empty());
    }

    #[test]
    fn the_batch_view_answers_for_every_pubkey_in_input_order() {
        // The picker keys its candidates by pubkey, so a batch that silently
        // dropped the unresolved ones would make "we looked and found nothing"
        // indistinguishable from "we never asked".
        let storage = CircleStorage::in_memory().unwrap();
        storage
            .upsert_profile(&known_profile("cc", "carol", 1, 1))
            .unwrap();
        storage
            .upsert_profile(&known_profile("aa", "alice", 1, 1))
            .unwrap();

        let views = storage
            .cached_profile_views(&["aa".to_string(), "bb".to_string(), "cc".to_string()])
            .unwrap();
        assert_eq!(
            views
                .iter()
                .map(|v| v.profile.pubkey_hex.as_str())
                .collect::<Vec<_>>(),
            vec!["aa", "bb", "cc"],
            "one answer per input pubkey, in the order asked"
        );
        assert_eq!(views[0].profile.metadata.name(), Some("alice"));
        assert_eq!(views[2].profile.metadata.name(), Some("carol"));

        assert!(storage.cached_profile_views(&[]).unwrap().is_empty());
    }

    #[test]
    fn an_unresolved_pubkey_reads_as_the_negative_cache_row_it_would_become() {
        // A recorded miss and a pubkey never looked up make the same claim
        // about the PERSON — "no kind-0 resolved" — and every renderable field
        // must say so identically, or a blank synthesized row would read as a
        // name somebody actually published.
        let storage = CircleStorage::in_memory().unwrap();
        storage.record_profile_misses(&one("bb"), 4_000).unwrap();

        let views = storage
            .cached_profile_views(&["aa".to_string(), "bb".to_string()])
            .unwrap();
        for (view, pubkey) in views.iter().zip(["aa", "bb"]) {
            assert_eq!(view.profile.pubkey_hex, pubkey);
            assert_eq!(view.profile.state, ProfileState::Unknown);
            assert_eq!(view.profile.metadata.name(), None);
            assert_eq!(view.profile.metadata.display_name(), None);
            assert_eq!(view.profile.event_created_at, 0);
            assert!(!view.has_picture);
            assert!(view.picture_sha256_hex.is_none());
        }
        // The one field the two legitimately differ in is cache bookkeeping,
        // not a claim about the person: a seeded miss carries the clock its
        // backoff is measured from, while a pubkey with no row has no fetch to
        // report and says `0` — the same "never" the FFI's own unresolved
        // placeholder ships.
        assert_eq!(views[0].profile.fetched_at, 0);
        assert_eq!(views[1].profile.fetched_at, 4_000);
    }

    #[test]
    fn the_batch_view_agrees_with_the_single_pubkey_reads_it_replaces() {
        // The batch exists to take the connection lock once, not to answer
        // differently. Every interesting picture state is compared against the
        // three single-pubkey reads the FFI composes today.
        let storage = CircleStorage::in_memory().unwrap();
        let with_picture = Metadata::new()
            .name("alice")
            .picture(url::Url::parse("https://blossom.example/abc").unwrap());
        storage
            .upsert_profile(&CachedProfile {
                pubkey_hex: "aa".to_string(),
                metadata: ProfileMetadata::from_metadata(with_picture),
                state: ProfileState::Known,
                event_created_at: 1_000,
                fetched_at: 2_000,
            })
            .unwrap();
        storage
            .upsert_profile_picture(
                "aa",
                "https://blossom.example/abc",
                &[0xAB; 32],
                b"canonical",
                b"thumb",
                2_000,
            )
            .unwrap();
        // Bytes cached against a URL the kind-0 no longer names: stale.
        storage
            .upsert_profile(&known_profile("bb", "bob", 1_000, 2_000))
            .unwrap();
        storage
            .upsert_profile_picture(
                "bb",
                "https://blossom.example/gone",
                &[0xCD; 32],
                b"canonical",
                b"thumb",
                2_000,
            )
            .unwrap();
        // A locally STAGED own picture: bytes with no URL yet.
        storage
            .upsert_profile(&known_profile("cc", "carol", 1_000, 2_000))
            .unwrap();
        storage
            .stage_own_profile_picture(
                "cc",
                &crate::avatar::StagedPicture::from_sanitized_cache(
                    b"canonical".to_vec(),
                    b"thumb".to_vec(),
                ),
                2_000,
            )
            .unwrap();
        // No picture row at all.
        storage
            .upsert_profile(&known_profile("dd", "dave", 1_000, 2_000))
            .unwrap();

        let pubkeys = vec![
            "aa".to_string(),
            "bb".to_string(),
            "cc".to_string(),
            "dd".to_string(),
            "ee".to_string(),
        ];
        for (view, pubkey) in storage
            .cached_profile_views(&pubkeys)
            .unwrap()
            .iter()
            .zip(&pubkeys)
        {
            let single = storage.get_profile(pubkey).unwrap();
            let expected_has_picture = single.as_ref().is_some_and(|cached| {
                storage
                    .has_current_picture(pubkey, cached.metadata.picture())
                    .unwrap()
            });
            assert_eq!(
                view.has_picture, expected_has_picture,
                "has_picture disagreed for {pubkey}"
            );
            assert_eq!(
                view.picture_sha256_hex,
                expected_has_picture
                    .then(|| storage.get_profile_picture_sha256_hex(pubkey).unwrap())
                    .flatten(),
                "picture hash disagreed for {pubkey}"
            );
            if let Some(cached) = single {
                assert_eq!(view.profile.metadata.name(), cached.metadata.name());
                assert_eq!(view.profile.state, cached.state);
                assert_eq!(view.profile.fetched_at, cached.fetched_at);
                assert_eq!(view.profile.event_created_at, cached.event_created_at);
            }
        }
    }

    #[test]
    fn a_stale_picture_hash_can_never_ride_along_with_stale_bytes() {
        // `has_picture` false means the cached bytes are NOT what the member's
        // kind-0 currently names, so shipping their hash would let the avatar
        // layer key its decode cache on bytes it must not draw.
        let storage = CircleStorage::in_memory().unwrap();
        storage
            .upsert_profile(&known_profile("aa", "alice", 1_000, 2_000))
            .unwrap();
        storage
            .upsert_profile_picture(
                "aa",
                "https://blossom.example/gone",
                &[0xAB; 32],
                b"canonical",
                b"thumb",
                2_000,
            )
            .unwrap();

        let view = storage
            .cached_profile_views(&one("aa"))
            .unwrap()
            .pop()
            .expect("one answer per input pubkey");
        assert!(!view.has_picture, "the cached URL is not the current one");
        assert!(
            view.picture_sha256_hex.is_none(),
            "the hash of bytes that must not be drawn may not cross the boundary"
        );
        assert!(
            storage
                .get_profile_picture_sha256_hex("aa")
                .unwrap()
                .is_some(),
            "the hash IS stored — this test is about what the view exports"
        );
    }

    #[test]
    fn newer_than_cached_gate() {
        let storage = CircleStorage::in_memory().unwrap();
        // No row yet → always newer (first fetch writes).
        assert!(storage.newer_than_cached("aa", 0).unwrap());

        storage
            .upsert_profile(&known_profile("aa", "alice", 1_000, 5_000))
            .unwrap();
        // Strictly greater → newer.
        assert!(storage.newer_than_cached("aa", 1_001).unwrap());
        // Equal → not newer (idempotent / TTL suppresses).
        assert!(!storage.newer_than_cached("aa", 1_000).unwrap());
        // Older → not newer.
        assert!(!storage.newer_than_cached("aa", 999).unwrap());
    }

    #[test]
    fn hit_does_not_downgrade_known() {
        // A hit on an unchanged profile must not clobber the cached content —
        // only its fetched_at (staleness clock) moves.
        let storage = CircleStorage::in_memory().unwrap();
        storage
            .upsert_profile(&known_profile("aa", "alice", 1_000, 5_000))
            .unwrap();
        storage
            .touch_profiles_hit(&["aa".to_string()], 9_000)
            .unwrap();
        let got = storage.get_profile("aa").unwrap().unwrap();
        assert_eq!(got.state, ProfileState::Known, "must stay Known");
        assert_eq!(got.metadata.name(), Some("alice"));
        assert_eq!(got.event_created_at, 1_000);
        assert_eq!(got.fetched_at, 9_000, "staleness clock refreshed");
    }

    /// A real sanitized picture, plus its thumbnail as an earlier build cached
    /// it at 96 px.
    fn sanitized_with_legacy_thumbnail() -> (crate::avatar::ProcessedAvatar, Vec<u8>) {
        let mut img = image::RgbImage::new(300, 200);
        for (x, y, px) in img.enumerate_pixels_mut() {
            *px = image::Rgb([
                u8::try_from(x % 256).unwrap(),
                u8::try_from(y % 256).unwrap(),
                128,
            ]);
        }
        let mut png = Vec::new();
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let processed = crate::avatar::process_own_avatar(&png).unwrap();
        let mut legacy = Vec::new();
        image::load_from_memory(&processed.canonical)
            .unwrap()
            .resize_exact(96, 96, image::imageops::FilterType::Lanczos3)
            .write_to(
                &mut std::io::Cursor::new(&mut legacy),
                image::ImageFormat::Jpeg,
            )
            .unwrap();
        (processed, legacy)
    }

    fn stored_thumbnail(storage: &CircleStorage, pubkey_hex: &str) -> Vec<u8> {
        storage
            .conn()
            .lock()
            .unwrap()
            .query_row(
                "SELECT thumbnail FROM profile_pictures WHERE pubkey = ?1",
                params![pubkey_hex],
                |r| r.get(0),
            )
            .unwrap()
    }

    fn edge(bytes: &[u8]) -> (u32, u32) {
        image::GenericImageView::dimensions(&image::load_from_memory(bytes).unwrap())
    }

    #[test]
    fn a_thumbnail_cached_below_the_current_edge_is_rederived_on_first_read_and_stored() {
        let edge_px = crate::avatar::AVATAR_THUMB_EDGE_PX;
        let (processed, legacy) = sanitized_with_legacy_thumbnail();
        let storage = CircleStorage::in_memory().unwrap();
        storage
            .upsert_profile_picture("aa", "u", &[0xAB; 32], &processed.canonical, &legacy, 4_000)
            .unwrap();

        let first = storage.get_profile_thumbnail("aa").unwrap().unwrap();
        assert_eq!(edge(&first), (edge_px, edge_px));
        assert_eq!(
            stored_thumbnail(&storage, "aa"),
            *first,
            "stored, not only returned"
        );
        assert_eq!(
            &*storage.get_profile_picture("aa").unwrap().unwrap(),
            &*processed.canonical,
            "the canonical tier is untouched"
        );
        assert_eq!(
            *storage.get_profile_thumbnail("aa").unwrap().unwrap(),
            *first,
            "a current thumbnail is served as stored"
        );
    }

    #[test]
    fn a_rederived_thumbnail_is_served_even_when_it_cannot_be_stored() {
        let edge_px = crate::avatar::AVATAR_THUMB_EDGE_PX;
        let (processed, legacy) = sanitized_with_legacy_thumbnail();
        let storage = CircleStorage::in_memory().unwrap();
        storage
            .upsert_profile_picture("aa", "u", &[0xAB; 32], &processed.canonical, &legacy, 4_000)
            .unwrap();
        storage
            .conn()
            .lock()
            .unwrap()
            .execute_batch("PRAGMA query_only = ON;")
            .unwrap();

        let served = storage.get_profile_thumbnail("aa").unwrap().unwrap();
        assert_eq!(edge(&served), (edge_px, edge_px));
        assert_eq!(
            stored_thumbnail(&storage, "aa"),
            legacy,
            "the write was refused"
        );
    }

    #[test]
    fn a_current_thumbnail_is_returned_byte_for_byte() {
        let (processed, _) = sanitized_with_legacy_thumbnail();
        let storage = CircleStorage::in_memory().unwrap();
        storage
            .upsert_profile_picture(
                "aa",
                "u",
                &[0xAB; 32],
                &processed.canonical,
                &processed.thumbnail,
                4_000,
            )
            .unwrap();
        assert_eq!(
            *storage.get_profile_thumbnail("aa").unwrap().unwrap(),
            *processed.thumbnail
        );
    }

    #[test]
    fn a_legacy_thumbnail_whose_canonical_cannot_be_decoded_is_served_as_stored() {
        let (_, legacy) = sanitized_with_legacy_thumbnail();
        let storage = CircleStorage::in_memory().unwrap();
        storage
            .upsert_profile_picture("aa", "u", &[0xAB; 32], b"not-an-image", &legacy, 4_000)
            .unwrap();
        assert_eq!(
            *storage.get_profile_thumbnail("aa").unwrap().unwrap(),
            legacy
        );
        assert_eq!(stored_thumbnail(&storage, "aa"), legacy);
    }

    #[test]
    fn a_rederived_thumbnail_never_lands_on_a_picture_written_meanwhile() {
        let storage = CircleStorage::in_memory().unwrap();
        storage
            .upsert_profile_picture("aa", "u", &[0xAB; 32], b"old", b"old-thumb", 4_000)
            .unwrap();
        // A new picture lands while the old one's thumbnail is being re-encoded.
        storage
            .upsert_profile_picture("aa", "u", &[0xCD; 32], b"new", b"new-thumb", 5_000)
            .unwrap();
        storage
            .store_rederived_thumbnail("aa", b"from-old", &[0xAB; 32], 4_000)
            .unwrap();
        assert_eq!(stored_thumbnail(&storage, "aa"), b"new-thumb");
        // A same-picture re-stamp at a later instant is a different row too.
        storage
            .store_rederived_thumbnail("aa", b"from-old", &[0xCD; 32], 4_000)
            .unwrap();
        assert_eq!(stored_thumbnail(&storage, "aa"), b"new-thumb");

        storage
            .store_rederived_thumbnail("aa", b"from-new", &[0xCD; 32], 5_000)
            .unwrap();
        assert_eq!(stored_thumbnail(&storage, "aa"), b"from-new");
    }

    #[test]
    fn picture_roundtrip() {
        let storage = CircleStorage::in_memory().unwrap();
        storage
            .upsert_profile_picture(
                "aa",
                "https://blossom.example/abc",
                &[0xAB; 32],
                b"canonical-bytes",
                b"thumb-bytes",
                4_000,
            )
            .unwrap();
        assert_eq!(
            &*storage.get_profile_picture("aa").unwrap().unwrap(),
            b"canonical-bytes"
        );
        assert_eq!(
            &*storage.get_profile_thumbnail("aa").unwrap().unwrap(),
            b"thumb-bytes"
        );
        // Replace.
        storage
            .upsert_profile_picture(
                "aa",
                "https://blossom.example/def",
                &[0xCD; 32],
                b"new-canonical",
                b"new-thumb",
                5_000,
            )
            .unwrap();
        assert_eq!(
            &*storage.get_profile_picture("aa").unwrap().unwrap(),
            b"new-canonical"
        );
        // Missing → None.
        assert!(storage.get_profile_picture("bb").unwrap().is_none());
        assert!(storage.get_profile_thumbnail("bb").unwrap().is_none());
    }

    // ==================== Picture-cache cap (owner decision D5) ====================

    /// A distinct, realistic 32-byte pubkey hex.
    fn pk(i: u32) -> String {
        format!("{i:064x}")
    }

    /// Caches a picture for `pubkey_hex` through the public writer, with
    /// per-pubkey bytes so an eviction cannot be mistaken for an overwrite.
    fn put_picture(storage: &CircleStorage, pubkey_hex: &str, updated_at: i64) {
        storage
            .upsert_profile_picture(
                pubkey_hex,
                &format!("https://blossom.example/{pubkey_hex}"),
                &[0xAB; 32],
                format!("canonical-{pubkey_hex}").as_bytes(),
                format!("thumb-{pubkey_hex}").as_bytes(),
                updated_at,
            )
            .unwrap();
    }

    /// Every pubkey with cached picture bytes, ascending.
    fn cached_picture_pubkeys(storage: &CircleStorage) -> Vec<String> {
        let conn = storage.conn().lock().unwrap();
        let mut stmt = conn
            .prepare("SELECT pubkey FROM profile_pictures ORDER BY pubkey")
            .unwrap();
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .collect::<std::result::Result<Vec<_>, _>>()
            .unwrap();
        rows
    }

    /// Fills the cache to exactly the cap, oldest first: `pk(0)` is the least
    /// recently used and `pk(CAP - 1)` the most.
    fn fill_to_cap(storage: &CircleStorage) {
        for i in 0..PICTURE_CACHE_MAX_PEOPLE {
            put_picture(storage, &pk(i), 1_000 + i64::from(i));
        }
    }

    #[test]
    fn the_capacity_plus_one_th_picture_evicts_exactly_the_least_recently_used_one() {
        let storage = CircleStorage::in_memory().unwrap();
        fill_to_cap(&storage);
        assert_eq!(
            cached_picture_pubkeys(&storage).len(),
            PICTURE_CACHE_MAX_PEOPLE as usize
        );

        put_picture(&storage, &pk(PICTURE_CACHE_MAX_PEOPLE), 9_000);

        // Exactly one row left: the oldest. Everything else — including the
        // newcomer — is still there, byte for byte.
        let mut expected: Vec<String> = (1..=PICTURE_CACHE_MAX_PEOPLE).map(pk).collect();
        expected.sort();
        assert_eq!(cached_picture_pubkeys(&storage), expected);
        for i in 1..=PICTURE_CACHE_MAX_PEOPLE {
            assert_eq!(
                &*storage.get_profile_picture(&pk(i)).unwrap().unwrap(),
                format!("canonical-{}", pk(i)).as_bytes(),
                "{} must be untouched",
                pk(i)
            );
        }
    }

    #[test]
    fn an_eviction_removes_the_bytes_rather_than_hiding_them() {
        let storage = CircleStorage::in_memory().unwrap();
        fill_to_cap(&storage);
        put_picture(&storage, &pk(PICTURE_CACHE_MAX_PEOPLE), 9_000);

        let evicted = pk(0);
        assert!(storage.get_profile_picture(&evicted).unwrap().is_none());
        assert!(storage.get_profile_thumbnail(&evicted).unwrap().is_none());
        assert!(storage.get_profile_picture_url(&evicted).unwrap().is_none());
        assert!(storage
            .get_profile_picture_sha256_hex(&evicted)
            .unwrap()
            .is_none());
        // And no row is merely blanked: SQLCipher only stops storing the
        // plaintext once the row is gone.
        let conn = storage.conn().lock().unwrap();
        let rows: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM profile_pictures WHERE pubkey = ?1",
                params![evicted],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(rows, 0);
    }

    #[test]
    fn an_eviction_keeps_the_cached_name_and_lets_the_avatar_be_re_downloaded() {
        // The kind-0 row is not part of the picture cache: evicting bytes must
        // cost an avatar re-download, never a member's resolved NAME.
        let storage = CircleStorage::in_memory().unwrap();
        let evicted = pk(0);
        let md = Metadata::new().name("Ada").picture(
            nostr::prelude::Url::parse(&format!("https://blossom.example/{evicted}")).unwrap(),
        );
        storage
            .upsert_profile(&CachedProfile {
                pubkey_hex: evicted.clone(),
                metadata: ProfileMetadata::from_metadata(md),
                state: ProfileState::Known,
                event_created_at: 10,
                fetched_at: 10,
            })
            .unwrap();
        fill_to_cap(&storage);
        // Before the eviction the avatar is genuinely current, so the
        // post-eviction assertion below cannot pass vacuously.
        assert!(storage.cached_profile_views(&one(&evicted)).unwrap()[0].has_picture);

        put_picture(&storage, &pk(PICTURE_CACHE_MAX_PEOPLE), 9_000);

        let view = storage.cached_profile_views(&one(&evicted)).unwrap();
        assert_eq!(view[0].profile.metadata.name(), Some("Ada"));
        assert!(
            !view[0].has_picture,
            "an evicted avatar must read as absent, so the Dart gate re-downloads it"
        );
        assert!(view[0].picture_sha256_hex.is_none());
    }

    #[test]
    fn the_cache_never_exceeds_the_cap_however_many_people_are_seen() {
        let storage = CircleStorage::in_memory().unwrap();
        for i in 0..(PICTURE_CACHE_MAX_PEOPLE * 4) {
            put_picture(&storage, &pk(i), 1_000 + i64::from(i));
            assert!(
                cached_picture_pubkeys(&storage).len() <= PICTURE_CACHE_MAX_PEOPLE as usize,
                "cap exceeded after {} insertions",
                i + 1
            );
        }
        assert_eq!(
            cached_picture_pubkeys(&storage).len(),
            PICTURE_CACHE_MAX_PEOPLE as usize
        );
    }

    #[test]
    fn a_cache_already_over_the_cap_is_pruned_all_the_way_down_in_one_write() {
        // The shape of an install upgraded from before the cap existed: the
        // first picture write must bring it back inside the bound, not shave
        // one row off it.
        let storage = CircleStorage::in_memory().unwrap();
        {
            // Straight to SQL, bypassing the capped writer.
            let conn = storage.conn().lock().unwrap();
            for i in 0..500 {
                conn.execute(
                    "INSERT INTO profile_pictures
                         (pubkey, url, sha256, canonical, thumbnail, updated_at)
                     VALUES (?1, 'https://blossom.example/x', ?2, ?3, ?4, ?5)",
                    params![
                        pk(i),
                        &[0xABu8; 32][..],
                        b"c".as_slice(),
                        b"t".as_slice(),
                        1_000 + i64::from(i)
                    ],
                )
                .unwrap();
            }
        }
        put_picture(&storage, &pk(9_999), 9_000);
        assert_eq!(
            cached_picture_pubkeys(&storage).len(),
            PICTURE_CACHE_MAX_PEOPLE as usize
        );
    }

    #[test]
    fn eviction_never_takes_the_row_it_was_just_asked_to_store() {
        // A first-sight download can carry an older stamp than everything
        // already cached. A cache that evicted it would re-download forever.
        let storage = CircleStorage::in_memory().unwrap();
        for i in 0..PICTURE_CACHE_MAX_PEOPLE {
            put_picture(&storage, &pk(i), 5_000 + i64::from(i));
        }
        let newcomer = pk(PICTURE_CACHE_MAX_PEOPLE);
        put_picture(&storage, &newcomer, 1);

        assert!(storage.get_profile_picture(&newcomer).unwrap().is_some());
        // The oldest of the OTHERS went instead.
        assert!(storage.get_profile_picture(&pk(0)).unwrap().is_none());
    }

    #[test]
    fn a_person_the_refresh_cycle_still_answers_for_outranks_a_stale_download() {
        // `touch_profiles_hit` is the recency signal: a co-member whose photo
        // never changes but whose kind-0 is still being resolved must outrank
        // one whose bytes are newer but who nobody asks about any more.
        let storage = CircleStorage::in_memory().unwrap();
        fill_to_cap(&storage);
        storage.touch_profiles_hit(&one(&pk(0)), 9_000).unwrap();

        put_picture(&storage, &pk(PICTURE_CACHE_MAX_PEOPLE), 5_000);

        assert!(
            storage.get_profile_picture(&pk(0)).unwrap().is_some(),
            "the oldest DOWNLOAD is not the least recently used person"
        );
        assert!(storage.get_profile_picture(&pk(1)).unwrap().is_none());
    }

    #[test]
    fn the_own_staged_picture_is_never_evicted() {
        // Staged bytes exist NOWHERE else — the Blossom upload has not landed,
        // so there is no URL to re-download them from. Evicting them would
        // silently discard the photo the user just chose.
        let storage = CircleStorage::in_memory().unwrap();
        let own = Keys::generate().public_key().to_hex();
        storage
            .stage_own_profile_picture(
                &own,
                &StagedPicture::from_sanitized_cache(
                    b"own-canonical".to_vec(),
                    b"own-thumb".to_vec(),
                ),
                100,
            )
            .unwrap();

        for i in 0..(PICTURE_CACHE_MAX_PEOPLE * 2) {
            put_picture(&storage, &pk(i), 1_000 + i64::from(i));
        }

        assert_eq!(
            &*storage.get_profile_picture(&own).unwrap().unwrap(),
            b"own-canonical"
        );
        assert!(storage.profile_picture_is_staged(&own).unwrap());
        // The own row rides ON TOP of the cap rather than consuming a slot.
        assert_eq!(
            cached_picture_pubkeys(&storage).len(),
            PICTURE_CACHE_MAX_PEOPLE as usize + 1
        );
    }

    #[test]
    fn eviction_never_disarms_the_retraction_gate() {
        // The own picture with a REAL url is one of the three arms of
        // `has_published_profile`. Evicting it would turn the retraction
        // actions into no-ops for a user who does have something to retract.
        let storage = CircleStorage::in_memory().unwrap();
        let keys = Keys::generate();
        let own = keys.public_key().to_hex();
        storage
            .stage_own_profile_picture(
                &own,
                &StagedPicture::from_sanitized_cache(
                    b"own-canonical".to_vec(),
                    b"own-thumb".to_vec(),
                ),
                100,
            )
            .unwrap();
        // What the sync commit's re-stamp does: same writer, real Blossom URL.
        put_picture(&storage, &own, 100);
        assert!(storage.has_published_profile(&keys.public_key()).unwrap());

        for i in 0..(PICTURE_CACHE_MAX_PEOPLE * 2) {
            put_picture(&storage, &pk(i), 1_000 + i64::from(i));
        }
        // Eviction really did run — otherwise the assertion below would hold
        // for a cache that never evicts anything.
        assert_eq!(
            cached_picture_pubkeys(&storage).len(),
            PICTURE_CACHE_MAX_PEOPLE as usize + 1
        );

        assert!(
            storage.has_published_profile(&keys.public_key()).unwrap(),
            "the picture arm of the retraction gate must survive eviction"
        );
    }

    #[test]
    fn keyed_by_pubkey_not_group() {
        // The SAME pubkey resolves to ONE profile / picture row regardless of
        // any circle context — there is no per-group partition.
        let storage = CircleStorage::in_memory().unwrap();
        storage
            .upsert_profile(&known_profile("aa", "alice", 1, 1))
            .unwrap();
        storage
            .upsert_profile(&known_profile("aa", "alice2", 2, 2))
            .unwrap();
        // Second upsert replaced the first (single row keyed by pubkey), it did
        // not create a second per-group row.
        let count: i64 = {
            let conn = storage.conn().lock().unwrap();
            conn.query_row(
                "SELECT COUNT(*) FROM profiles WHERE pubkey = 'aa'",
                [],
                |r| r.get(0),
            )
            .unwrap()
        };
        assert_eq!(count, 1, "one row per pubkey, never per (pubkey, group)");
    }

    #[test]
    fn profiles_table_has_no_circle_or_group_column() {
        // PRAGMA table_info structural assertion: the cache MUST NOT carry any
        // circle / group identifier (Rule 4 / Security review).
        let storage = CircleStorage::in_memory().unwrap();
        for table in [
            "profiles",
            "profile_pictures",
            "profile_sync_state",
            "profile_publish_debt",
        ] {
            let conn = storage.conn().lock().unwrap();
            let mut stmt = conn
                .prepare(&format!("PRAGMA table_info({table})"))
                .unwrap();
            let cols: Vec<String> = stmt
                .query_map([], |row| row.get::<_, String>(1))
                .unwrap()
                .collect::<std::result::Result<Vec<_>, _>>()
                .unwrap();
            for col in &cols {
                let lower = col.to_ascii_lowercase();
                assert!(
                    !lower.contains("circle") && !lower.contains("group") && !lower.contains("mls"),
                    "{table} must not carry a circle/group column, found `{col}`"
                );
            }
        }
    }

    #[test]
    fn has_published_profile_false_on_fresh_state() {
        // Retraction no-op gate: nothing published, no picture → false.
        let storage = CircleStorage::in_memory().unwrap();
        let keys = Keys::generate();
        assert!(!storage.has_published_profile(&keys.public_key()).unwrap());
    }

    #[test]
    fn has_published_profile_true_after_kind0_record() {
        let storage = CircleStorage::in_memory().unwrap();
        let keys = Keys::generate();
        // Throwaway event used ONLY as an `.id` source; its kind is irrelevant
        // (the recorded kind-0-ness comes from the `0` arg below), so a non-kind-0
        // builder keeps kind-0 construction confined to profile/ per the CI guard.
        let event = EventBuilder::new(Kind::TextNote, "x")
            .finalize(&keys)
            .unwrap();
        storage
            .record_published_event(0, "", &event.id, &keys.public_key(), 1_000)
            .unwrap();
        assert!(storage.has_published_profile(&keys.public_key()).unwrap());
    }

    #[test]
    fn has_published_profile_true_when_picture_cached() {
        let storage = CircleStorage::in_memory().unwrap();
        let keys = Keys::generate();
        storage
            .upsert_profile_picture(
                &keys.public_key().to_hex(),
                "https://blossom.example/x",
                &[0x11; 32],
                b"c",
                b"t",
                1_000,
            )
            .unwrap();
        assert!(storage.has_published_profile(&keys.public_key()).unwrap());
    }

    #[test]
    fn wipe_all_profiles_clears_both_tables() {
        let storage = CircleStorage::in_memory().unwrap();
        let keys = nostr::prelude::Keys::generate();
        let me = keys.public_key();
        let me_hex = me.to_hex();
        storage
            .upsert_profile(&known_profile("aa", "alice", 1, 1))
            .unwrap();
        storage
            .upsert_profile_picture("aa", "https://x/y", &[0x22; 32], b"c", b"t", 1)
            .unwrap();
        storage
            .upsert_profile(&known_profile(&me_hex, "old", 1, 1))
            .unwrap();
        storage
            .upsert_profile_picture(&me_hex, "https://x/me", &[0x33; 32], b"c", b"t", 1)
            .unwrap();
        let (blank, pool) = blank_of(&keys);
        storage
            .wipe_all_profiles(&me, &blank, &pool, &pool, 9)
            .unwrap();
        assert!(storage.get_profile("aa").unwrap().is_none());
        assert!(storage.get_profile_picture("aa").unwrap().is_none());
        assert!(storage.get_profile_picture(&me_hex).unwrap().is_none());
        // The one row left is the record of the blank that replaced the own
        // profile: nothing of the old one, dated as the blank is.
        let own = storage
            .get_profile(&me_hex)
            .unwrap()
            .expect("the own record");
        assert_eq!(own.metadata, ProfileMetadata::default());
        assert_eq!(own.state, ProfileState::Known);
        assert_eq!((own.event_created_at, own.fetched_at), (ts_of(&blank), 9));
        // ...and its publication is on record, for the NIP-09 deletion a
        // later retraction names.
        assert_eq!(
            storage
                .last_published_event(0, "", &me)
                .unwrap()
                .map(|record| record.event_id),
            Some(blank.id)
        );
    }

    #[test]
    fn a_wipe_that_cannot_finish_leaves_everything_as_it_was() {
        // The deletion's local half is ONE transaction: the wipe, the record
        // of the blank, the record of its publication and — for a blank some
        // relay refused — the outbox owing it land together or not at all.
        // Each of the three writes is made to fail in turn, by a trigger that
        // aborts it, and the store must hold what it held before — never "a
        // blank was published" beside the profile the blank replaced, never
        // the blank's row with no record of its publish, and never a wiped
        // profile whose refused blank nothing will send again.
        for refused_table in [
            "profiles",
            "published_events",
            "profile_sync_state",
            "profile_publish_debt",
        ] {
            let storage = CircleStorage::in_memory().unwrap();
            let keys = nostr::prelude::Keys::generate();
            let me = keys.public_key();
            let me_hex = me.to_hex();
            let held = known_profile(&me_hex, "old", 5, 5);
            storage.upsert_profile(&held).unwrap();
            storage
                .upsert_profile(&known_profile("aa", "alice", 1, 1))
                .unwrap();
            storage
                .upsert_profile_picture(&me_hex, "https://x/me", &[0x33; 32], b"c", b"t", 1)
                .unwrap();
            storage.get_or_create_profile_relay_salt().unwrap();
            let salt = stored_salt_hex(&storage);
            assert!(salt.is_some());
            storage
                .conn()
                .lock()
                .unwrap()
                .execute_batch(&format!(
                    "CREATE TRIGGER refused BEFORE INSERT ON {refused_table}
                     BEGIN SELECT RAISE(ABORT, 'refused'); END;"
                ))
                .unwrap();

            let (blank, mut pool) = blank_of(&keys);
            pool.push("wss://b.example".to_string());
            assert!(
                storage
                    .wipe_all_profiles(&me, &blank, &pool[..1], &pool, 9)
                    .is_err(),
                "anti-vacuity: the write to {refused_table} was refused"
            );

            let own = storage.get_profile(&me_hex).unwrap().expect("still held");
            assert_eq!(own.metadata, held.metadata);
            assert_eq!(own.event_created_at, 5);
            assert!(storage.get_profile("aa").unwrap().is_some());
            assert!(storage.get_profile_picture(&me_hex).unwrap().is_some());
            assert!(
                storage.last_published_event(0, "", &me).unwrap().is_none(),
                "a blank is on record as published and the profile row is not its record"
            );
            assert_eq!(stored_salt_hex(&storage), salt);
        }
    }

    #[test]
    fn a_copy_older_than_the_blank_never_replaces_its_record() {
        // A relay that did not take the blank still serves the deleted
        // profile. The fetch path must hold it to be superseded, and the
        // retraction gate must stay armed for the blank that IS published.
        let storage = CircleStorage::in_memory().unwrap();
        let keys = nostr::prelude::Keys::generate();
        let own = keys.public_key().to_hex();
        let (blank, pool) = blank_of(&keys);
        storage
            .wipe_all_profiles(&keys.public_key(), &blank, &pool, &pool, 2_000)
            .unwrap();
        let at = ts_of(&blank);

        assert!(!storage
            .upsert_profile_if_newer(&known_profile(&own, "deleted", at - 1, 3_000))
            .unwrap());
        assert_eq!(
            storage.get_profile(&own).unwrap().unwrap().metadata,
            ProfileMetadata::default()
        );
        assert!(storage.has_published_profile(&keys.public_key()).unwrap());
        assert!(
            storage
                .upsert_profile_if_newer(&known_profile(&own, "republished", at + 1, 3_000))
                .unwrap(),
            "a profile published after the blank, from another client, is adopted"
        );
    }

    #[test]
    fn a_blank_some_relay_refused_is_owed_and_one_every_relay_took_is_not() {
        // The relay that did not take the blank still serves the deleted
        // profile. Whatever was queued goes with the wipe either way; a
        // refused blank is itself what the outbox then owes, on the ladder.
        for fully_acked in [true, false] {
            let storage = CircleStorage::in_memory().unwrap();
            let keys = nostr::prelude::Keys::generate();
            let own = keys.public_key().to_hex();
            storage
                .stage_own_profile_edits(
                    &own,
                    &crate::profile::PendingEdits {
                        display_name: Some("Queued".to_string()),
                        ..crate::profile::PendingEdits::default()
                    },
                    1_000,
                )
                .unwrap();

            let (blank, mut pool) = blank_of(&keys);
            pool.push("wss://b.example".to_string());
            let covered = if fully_acked { &pool[..] } else { &pool[..1] };
            storage
                .wipe_all_profiles(&keys.public_key(), &blank, covered, &pool, 2_001)
                .unwrap();

            let state = storage.profile_pending_state(&own, 2_001).unwrap();
            assert_eq!(state.pending, !fully_acked, "fully_acked = {fully_acked}");
            let owed = storage.pending_profile_sync(&own).unwrap();
            if fully_acked {
                assert!(owed.is_none());
                continue;
            }
            let owed = owed.expect("the blank is owed");
            assert!(
                owed.edits.is_empty() && !owed.picture_staged,
                "what was queued must not come back with the blank",
            );
            let raw: (i64, i64) = storage
                .conn()
                .lock()
                .unwrap()
                .query_row(
                    "SELECT local_version, published_version FROM profile_sync_state
                     WHERE pubkey = ?1",
                    params![own],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .unwrap();
            assert_eq!(raw.0, raw.1, "the owed blank reached a relay");
            let first_rung = crate::profile::PROFILE_SYNC_BACKOFF_SECS[0];
            let due_at = |now| storage.profile_pending_state(&own, now).unwrap().retry_due;
            assert!(!due_at(2_001 + first_rung - 1));
            assert!(due_at(2_001 + first_rung));
        }
    }

    // ---- per-pubkey picture deletion (HIGH-1 / HIGH-2) ---------------------

    #[test]
    fn remove_own_picture_deletes_cached_bytes() {
        // The per-pubkey delete removes ONLY the target row's bytes; without it
        // a removed avatar reappears from the cache and survives restart.
        let storage = CircleStorage::in_memory().unwrap();
        storage
            .upsert_profile_picture("aa", "https://x/a", &[0x22; 32], b"c", b"t", 1)
            .unwrap();
        storage
            .upsert_profile_picture("bb", "https://x/b", &[0x33; 32], b"c", b"t", 1)
            .unwrap();
        storage.delete_profile_picture("aa").unwrap();
        assert!(
            storage.get_profile_picture("aa").unwrap().is_none(),
            "target bytes deleted"
        );
        assert!(storage.get_profile_thumbnail("aa").unwrap().is_none());
        assert!(storage.get_profile_picture_url("aa").unwrap().is_none());
        assert!(
            storage.get_profile_picture("bb").unwrap().is_some(),
            "other pubkeys untouched"
        );
        // Deleting an absent row is a harmless no-op.
        storage.delete_profile_picture("zz").unwrap();
    }

    // ---- has_current_picture semantics (HIGH-2) ----------------------------

    #[test]
    fn has_current_picture_true_when_url_matches() {
        let storage = CircleStorage::in_memory().unwrap();
        storage
            .upsert_profile_picture("aa", "https://x/cur", &[0x22; 32], b"c", b"t", 1)
            .unwrap();
        assert!(storage
            .has_current_picture("aa", Some("https://x/cur"))
            .unwrap());
    }

    #[test]
    fn has_picture_false_when_url_changed() {
        // Bytes cached under an OLD url; the kind-0 now points elsewhere → the
        // cached bytes are stale (has_picture must report false).
        let storage = CircleStorage::in_memory().unwrap();
        storage
            .upsert_profile_picture("aa", "https://x/old", &[0x22; 32], b"c", b"t", 1)
            .unwrap();
        assert!(!storage
            .has_current_picture("aa", Some("https://x/new"))
            .unwrap());
    }

    #[test]
    fn has_picture_false_when_picture_cleared() {
        // Bytes still cached but the kind-0 has no picture → stale.
        let storage = CircleStorage::in_memory().unwrap();
        storage
            .upsert_profile_picture("aa", "https://x/old", &[0x22; 32], b"c", b"t", 1)
            .unwrap();
        assert!(!storage.has_current_picture("aa", None).unwrap());
    }

    #[test]
    fn has_current_picture_false_when_no_bytes() {
        let storage = CircleStorage::in_memory().unwrap();
        assert!(!storage
            .has_current_picture("aa", Some("https://x/cur"))
            .unwrap());
    }

    #[test]
    fn get_profile_picture_url_returns_stored_url() {
        let storage = CircleStorage::in_memory().unwrap();
        assert!(storage.get_profile_picture_url("aa").unwrap().is_none());
        storage
            .upsert_profile_picture("aa", "https://x/cur", &[0x22; 32], b"c", b"t", 1)
            .unwrap();
        assert_eq!(
            storage.get_profile_picture_url("aa").unwrap().as_deref(),
            Some("https://x/cur")
        );
    }

    #[test]
    fn touch_advances_fetched_at_for_an_unchanged_profile() {
        // The staleness gate reads `fetched_at`, but `upsert_profile_if_newer`
        // only writes when the event is STRICTLY newer — so for the common case
        // (member has not changed their kind-0) the relay returns the same
        // event, no row is written, and `fetched_at` would freeze at the first
        // fetch forever. That silently kills every staleness tier: each trigger
        // would issue a real relay REQ no matter how recently one ran.
        let storage = CircleStorage::in_memory().unwrap();
        let hex = "ab".repeat(32);

        // First fetch at t=100.
        storage
            .upsert_profile(&known_profile(&hex, "alice", 5, 100))
            .unwrap();
        assert_eq!(storage.get_profile(&hex).unwrap().unwrap().fetched_at, 100);

        // Refetch at t=1000 returns the SAME event (created_at unchanged).
        let same_event = known_profile(&hex, "alice", 5, 1000);
        assert!(
            !storage.upsert_profile_if_newer(&same_event).unwrap(),
            "an equal-timestamp event must not rewrite the content row"
        );
        assert_eq!(
            storage.get_profile(&hex).unwrap().unwrap().fetched_at,
            100,
            "content write is correctly skipped, leaving fetched_at stale"
        );

        // Recording the HIT is what keeps the tier gate alive.
        storage
            .touch_profiles_hit(std::slice::from_ref(&hex), 1000)
            .unwrap();
        let row = storage.get_profile(&hex).unwrap().unwrap();
        assert_eq!(row.fetched_at, 1000, "the answered fetch must be recorded");
        assert_eq!(row.state, ProfileState::Known, "state must not downgrade");
        assert_eq!(
            row.metadata.name().map(ToString::to_string),
            Some("alice".to_string()),
            "content must survive a touch"
        );
        assert_eq!(row.event_created_at, 5, "newer-wins base must survive");
    }

    #[test]
    fn touch_inserts_an_unknown_row_for_a_never_seen_pubkey() {
        // A hit is normally accompanied by an `upsert_profile*` that lands the
        // content; the row this statement inserts on its own is the placeholder
        // that carries the staleness clock, so it must be `Unknown` with an
        // empty metadata blob rather than a fabricated "known-but-blank" row.
        let storage = CircleStorage::in_memory().unwrap();
        let hex = "cd".repeat(32);
        storage
            .touch_profiles_hit(std::slice::from_ref(&hex), 700)
            .unwrap();
        let row = storage.get_profile(&hex).unwrap().unwrap();
        assert_eq!(row.state, ProfileState::Unknown);
        assert_eq!(row.fetched_at, 700);
        assert_eq!(row.event_created_at, 0, "no newer-wins base is invented");
        assert_eq!(row.metadata, ProfileMetadata::default());
        assert_eq!(
            miss_state(&storage, &hex),
            Some((0, 0)),
            "a hit seeds no backoff"
        );
    }

    #[test]
    fn get_profile_picture_sha256_hex_returns_lowercase_hex() {
        let storage = CircleStorage::in_memory().unwrap();
        assert!(storage
            .get_profile_picture_sha256_hex("aa")
            .unwrap()
            .is_none());
        let mut sha = [0x00_u8; 32];
        sha[0] = 0x0a;
        sha[31] = 0xff;
        storage
            .upsert_profile_picture("aa", "https://x/cur", &sha, b"c", b"t", 1)
            .unwrap();
        let hex = storage
            .get_profile_picture_sha256_hex("aa")
            .unwrap()
            .expect("hash present once bytes are cached");
        // 32 bytes → 64 hex chars, zero-padded per byte, lowercase.
        assert_eq!(hex.len(), 64);
        assert!(hex.starts_with("0a00"));
        assert!(hex.ends_with("ff"));
        assert_eq!(hex, hex.to_lowercase());
    }

    #[test]
    fn picture_sha256_hex_changes_when_picture_changes() {
        // The whole point of surfacing this hash: it is the avatar decode-cache
        // key, so a member swapping their photo MUST produce a different value
        // or the old avatar keeps rendering from cache.
        let storage = CircleStorage::in_memory().unwrap();
        storage
            .upsert_profile_picture("aa", "https://x/one", &[0x11; 32], b"c", b"t", 1)
            .unwrap();
        let first = storage.get_profile_picture_sha256_hex("aa").unwrap();
        storage
            .upsert_profile_picture("aa", "https://x/two", &[0x22; 32], b"c2", b"t2", 2)
            .unwrap();
        let second = storage.get_profile_picture_sha256_hex("aa").unwrap();
        assert_ne!(first, second);
    }

    #[test]
    fn picture_sha256_hex_is_none_after_delete() {
        let storage = CircleStorage::in_memory().unwrap();
        storage
            .upsert_profile_picture("aa", "https://x/cur", &[0x33; 32], b"c", b"t", 1)
            .unwrap();
        storage.delete_profile_picture("aa").unwrap();
        assert!(storage
            .get_profile_picture_sha256_hex("aa")
            .unwrap()
            .is_none());
    }

    #[test]
    fn profile_rows_are_keyed_by_lowercase_hex() {
        // LOW-6 contract: rows are keyed by canonical lowercase `to_hex()`, so a
        // raw uppercase query MISSES its row — hence the FFI must normalize the
        // caller's hex before dedup/query.
        let storage = CircleStorage::in_memory().unwrap();
        let hex_lower = "ab".repeat(32);
        storage
            .upsert_profile(&known_profile(&hex_lower, "alice", 1, 1))
            .unwrap();
        let hex_upper = hex_lower.to_ascii_uppercase();
        assert!(
            storage.get_profiles(&[hex_upper]).unwrap().is_empty(),
            "uppercase key must miss the lowercase-keyed row (why the FFI normalizes)"
        );
        assert_eq!(
            storage.get_profiles(&[hex_lower]).unwrap().len(),
            1,
            "the normalized lowercase key hits"
        );
    }

    // ---- upsert_profile_if_newer: newer-wins fetch gate (MEDIUM-3) ----------

    #[test]
    fn stale_relay_refetch_does_not_downgrade_newer_cached_profile() {
        // A newer profile is cached; a lagging relay returns an OLDER revision on
        // a forced refetch. The gate must reject the older write.
        let storage = CircleStorage::in_memory().unwrap();
        storage
            .upsert_profile(&known_profile("aa", "new-name", 2_000, 5_000))
            .unwrap();
        let wrote = storage
            .upsert_profile_if_newer(&known_profile("aa", "old-name", 1_000, 9_000))
            .unwrap();
        assert!(!wrote, "older revision must be skipped");
        let got = storage.get_profile("aa").unwrap().unwrap();
        assert_eq!(got.metadata.name(), Some("new-name"), "no downgrade");
        assert_eq!(got.event_created_at, 2_000);
    }

    #[test]
    fn forced_refresh_after_publish_keeps_optimistic_edit() {
        // A committed own-profile sync caches the just-published edit at
        // created_at = now. A forced refresh that pulls a PRE-edit external copy
        // (older created_at) must not revert the saved edit.
        let storage = CircleStorage::in_memory().unwrap();
        let now = 10_000;
        storage
            .upsert_profile(&known_profile("aa", "edited", now, now))
            .unwrap();
        // Pre-edit copy fetched from a relay that hasn't seen the new revision.
        let wrote = storage
            .upsert_profile_if_newer(&known_profile("aa", "pre-edit", now - 500, now + 1))
            .unwrap();
        assert!(!wrote, "pre-edit external copy must not overwrite the edit");
        assert_eq!(
            storage.get_profile("aa").unwrap().unwrap().metadata.name(),
            Some("edited")
        );
    }

    #[test]
    fn upsert_if_newer_writes_first_row_and_strictly_newer() {
        let storage = CircleStorage::in_memory().unwrap();
        // No row yet → first write always lands.
        assert!(storage
            .upsert_profile_if_newer(&known_profile("aa", "v1", 1_000, 1_000))
            .unwrap());
        // Strictly newer → writes.
        assert!(storage
            .upsert_profile_if_newer(&known_profile("aa", "v2", 2_000, 2_000))
            .unwrap());
        assert_eq!(
            storage.get_profile("aa").unwrap().unwrap().metadata.name(),
            Some("v2")
        );
        // Equal created_at → not newer → skipped.
        assert!(!storage
            .upsert_profile_if_newer(&known_profile("aa", "v2-dup", 2_000, 3_000))
            .unwrap());
    }

    // ---- miss-aware negative cache -----------------------------------------

    #[test]
    fn miss_schedules_second_relay_retry() {
        // A miss on the assigned relay must (a) be counted and (b) schedule the
        // retry on the NEXT-ranked relay after the first ladder rung — not
        // re-ask the relay that already answered "no", and not wait a full
        // staleness tier.
        let storage = CircleStorage::in_memory().unwrap();
        let now = 1_000;

        storage.record_profile_misses(&one("aa"), now).unwrap();

        let (miss_count, next_retry_at) = miss_state(&storage, "aa").expect("miss row inserted");
        assert_eq!(miss_count, 1, "the miss must be counted");
        assert_eq!(
            next_retry_at,
            now + PROFILE_MISS_BACKOFF_SECS[0],
            "first miss schedules the 30s rung"
        );
        assert_eq!(
            next_retry_at,
            now + 30,
            "the 30s rung is what keeps UX sane"
        );

        // One second early: still backed off.
        assert!(
            storage
                .profiles_due(&one("aa"), now + 29, 900)
                .unwrap()
                .is_empty(),
            "must not be due before next_retry_at"
        );

        // At the scheduled instant: due, and at attempt 1 → the SECOND-ranked
        // relay in the author's rendezvous ranking.
        assert_eq!(
            storage.profiles_due(&one("aa"), now + 30, 900).unwrap(),
            vec![("aa".to_string(), 1)],
        );
    }

    #[test]
    fn miss_does_not_stamp_fetched_at_like_a_hit() {
        // THE bug this split fixes. The old `touch_profiles_fetched_at` stamped
        // every attempted author, so a miss on the one assigned relay reset the
        // staleness clock of a Known row and suppressed the retry that would
        // have resolved it.
        let storage = CircleStorage::in_memory().unwrap();
        storage
            .upsert_profile(&known_profile("aa", "alice", 1_000, 5_000))
            .unwrap();

        storage.record_profile_misses(&one("aa"), 9_000).unwrap();

        let got = storage.get_profile("aa").unwrap().unwrap();
        assert_eq!(got.fetched_at, 5_000, "a miss must NOT advance fetched_at");
        assert_eq!(got.state, ProfileState::Known, "a miss must not downgrade");
        assert_eq!(
            got.metadata.name(),
            Some("alice"),
            "a miss must not clobber cached metadata"
        );
        assert_eq!(got.event_created_at, 1_000, "newer-wins base must survive");

        // The miss WAS recorded — just in the backoff columns, not by lying
        // about `fetched_at`.
        assert_eq!(miss_state(&storage, "aa"), Some((1, 9_030)));
    }

    #[test]
    fn hit_clears_miss_backoff() {
        let storage = CircleStorage::in_memory().unwrap();
        storage
            .upsert_profile(&known_profile("aa", "alice", 1_000, 5_000))
            .unwrap();

        // Two misses put the author deep in the ladder.
        storage.record_profile_misses(&one("aa"), 6_000).unwrap();
        storage.record_profile_misses(&one("aa"), 6_030).unwrap();
        assert_eq!(miss_state(&storage, "aa"), Some((2, 6_030 + 120)));

        // A hit resets both the counter and the schedule, and advances the
        // staleness clock.
        storage.touch_profiles_hit(&one("aa"), 7_000).unwrap();
        assert_eq!(miss_state(&storage, "aa"), Some((0, 0)));
        let got = storage.get_profile("aa").unwrap().unwrap();
        assert_eq!(got.fetched_at, 7_000, "a hit advances the staleness clock");
        assert_eq!(got.state, ProfileState::Known, "a hit never downgrades");
        assert_eq!(got.metadata.name(), Some("alice"));

        // Back to plain staleness: not due again until the tier elapses, and
        // then at attempt 0 (its assigned relay demonstrably serves it).
        assert!(storage
            .profiles_due(&one("aa"), 7_899, 900)
            .unwrap()
            .is_empty());
        assert_eq!(
            storage.profiles_due(&one("aa"), 7_900, 900).unwrap(),
            vec![("aa".to_string(), 0)],
        );
    }

    #[test]
    fn repeated_misses_walk_the_backoff_ladder_then_saturate() {
        let storage = CircleStorage::in_memory().unwrap();
        let mut now = 0;
        for (i, rung) in PROFILE_MISS_BACKOFF_SECS.iter().enumerate() {
            storage.record_profile_misses(&one("aa"), now).unwrap();
            let (miss_count, next_retry_at) = miss_state(&storage, "aa").unwrap();
            assert_eq!(miss_count, i64::try_from(i).unwrap() + 1);
            assert_eq!(next_retry_at, now + rung, "rung {i} mismatch");
            now = next_retry_at;
        }
        // Past the end of the ladder it saturates on the last rung forever.
        let last = *PROFILE_MISS_BACKOFF_SECS.last().unwrap();
        for _ in 0..3 {
            storage.record_profile_misses(&one("aa"), now).unwrap();
            let (_, next_retry_at) = miss_state(&storage, "aa").unwrap();
            assert_eq!(next_retry_at, now + last, "ladder must saturate, not panic");
            now = next_retry_at;
        }
    }

    #[test]
    fn an_unresolved_member_is_never_parked_for_longer_than_half_an_hour() {
        // The authors asked for are the people in the user's circles. A longer
        // last rung hides one of them for hours after their profile appears.
        assert_eq!(PROFILE_MISS_BACKOFF_SECS.last(), Some(&1_800));
    }
    #[test]
    fn miss_on_an_unseen_pubkey_seeds_an_unknown_row() {
        let storage = CircleStorage::in_memory().unwrap();
        storage.record_profile_misses(&one("zz"), 700).unwrap();
        let got = storage.get_profile("zz").unwrap().expect("row seeded");
        assert_eq!(got.state, ProfileState::Unknown);
        assert_eq!(got.event_created_at, 0);
        assert_eq!(got.metadata, ProfileMetadata::default());
        assert_eq!(miss_state(&storage, "zz"), Some((1, 730)));
    }

    #[test]
    fn empty_batches_are_no_ops() {
        let storage = CircleStorage::in_memory().unwrap();
        storage.touch_profiles_hit(&[], 1).unwrap();
        storage.record_profile_misses(&[], 1).unwrap();
        assert!(storage.profiles_due(&[], 1, 900).unwrap().is_empty());
    }

    #[test]
    fn hit_on_an_unseen_pubkey_inserts_a_clean_row() {
        let storage = CircleStorage::in_memory().unwrap();
        storage.touch_profiles_hit(&one("aa"), 700).unwrap();
        let got = storage.get_profile("aa").unwrap().expect("row inserted");
        assert_eq!(got.fetched_at, 700);
        assert_eq!(miss_state(&storage, "aa"), Some((0, 0)));
    }

    // ---- profiles_due: every branch of the predicate ------------------------

    #[test]
    fn profiles_due_returns_attempt_zero_for_an_unseen_pubkey() {
        let storage = CircleStorage::in_memory().unwrap();
        assert_eq!(
            storage.profiles_due(&one("aa"), 1_000, 900).unwrap(),
            vec![("aa".to_string(), 0)],
            "never attempted → due now at the top-ranked relay"
        );
    }

    #[test]
    fn profiles_due_uses_staleness_for_known_rows() {
        let storage = CircleStorage::in_memory().unwrap();
        storage
            .upsert_profile(&known_profile("aa", "alice", 1, 1_000))
            .unwrap();
        // Inside the tier → not due.
        assert!(storage
            .profiles_due(&one("aa"), 1_899, 900)
            .unwrap()
            .is_empty());
        // Exactly at the tier boundary → due (the predicate is `>=`).
        assert_eq!(
            storage.profiles_due(&one("aa"), 1_900, 900).unwrap(),
            vec![("aa".to_string(), 0)],
        );
    }

    #[test]
    fn a_resolved_row_a_relay_answered_without_waits_out_the_backoff_then_asks_the_other() {
        // Staleness alone would re-ask the relay that just said no on every
        // trigger, with no pause, and never reach the one that still holds a
        // rename.
        let storage = CircleStorage::in_memory().unwrap();
        storage
            .upsert_profile(&known_profile("aa", "alice", 1, 1_000))
            .unwrap();
        storage.record_profile_misses(&one("aa"), 2_000).unwrap();

        assert!(
            storage
                .profiles_due(&one("aa"), 2_029, 900)
                .unwrap()
                .is_empty(),
            "stale, but the relay that answered without it is not asked again yet"
        );
        assert_eq!(
            storage.profiles_due(&one("aa"), 2_030, 900).unwrap(),
            vec![("aa".to_string(), 1)],
            "past the backoff: the other relay"
        );

        // A hit puts the row back on staleness alone.
        storage.touch_profiles_hit(&one("aa"), 2_030).unwrap();
        assert!(storage
            .profiles_due(&one("aa"), 2_929, 900)
            .unwrap()
            .is_empty());
        assert_eq!(
            storage.profiles_due(&one("aa"), 2_930, 900).unwrap(),
            vec![("aa".to_string(), 0)],
        );
    }

    #[test]
    fn profiles_due_uses_the_retry_schedule_for_unknown_rows() {
        let storage = CircleStorage::in_memory().unwrap();
        // Unknown row with a pending backoff.
        storage.record_profile_misses(&one("aa"), 1_000).unwrap();
        // `fetched_at` is irrelevant here — only next_retry_at gates it.
        assert!(storage
            .profiles_due(&one("aa"), 1_029, 900)
            .unwrap()
            .is_empty());
        assert_eq!(
            storage.profiles_due(&one("aa"), 1_030, 900).unwrap(),
            vec![("aa".to_string(), 1)],
        );
    }

    #[test]
    fn profile_retry_due_follows_the_miss_backoff_whatever_the_row_state() {
        let storage = CircleStorage::in_memory().unwrap();
        assert!(
            storage.profile_retry_due("aa", 1_000).unwrap(),
            "never attempted → nothing to wait out"
        );

        // A Known row fresh from a refresh: `profiles_due` holds it to the
        // staleness tier, the miss backoff does not.
        storage
            .upsert_profile(&known_profile("aa", "alice", 1, 1_000))
            .unwrap();
        assert!(storage
            .profiles_due(&one("aa"), 1_001, 900)
            .unwrap()
            .is_empty());
        assert!(storage.profile_retry_due("aa", 1_001).unwrap());

        // A miss holds the retry to the ladder — on the Known row too.
        let rung = PROFILE_MISS_BACKOFF_SECS[0];
        storage.record_profile_misses(&one("aa"), 1_001).unwrap();
        assert!(!storage.profile_retry_due("aa", 1_001 + rung - 1).unwrap());
        assert!(storage.profile_retry_due("aa", 1_001 + rung).unwrap());

        // And a hit clears it.
        storage.record_profile_misses(&one("aa"), 1_001).unwrap();
        storage.touch_profiles_hit(&one("aa"), 1_002).unwrap();
        assert!(storage.profile_retry_due("aa", 1_002).unwrap());
    }

    #[test]
    fn profiles_due_forced_refresh_bypasses_every_gate() {
        let storage = CircleStorage::in_memory().unwrap();
        // A brand-new Known row that no staleness tier would refetch...
        storage
            .upsert_profile(&known_profile("aa", "alice", 1, 1_000))
            .unwrap();
        // ...and an Unknown row deep in backoff.
        storage.record_profile_misses(&one("bb"), 1_000).unwrap();
        storage.record_profile_misses(&one("bb"), 1_000).unwrap();

        let due = storage
            .profiles_due(&[String::from("aa"), String::from("bb")], 1_001, 0)
            .unwrap();
        assert_eq!(
            due,
            vec![("aa".to_string(), 0), ("bb".to_string(), 0)],
            "forced: both due; two misses asked each rank once, so the ladder is back on the first"
        );
    }

    #[test]
    fn profiles_due_preserves_input_order_and_filters() {
        let storage = CircleStorage::in_memory().unwrap();
        // `aa` fresh (not due), `bb` never seen (due), `cc` stale (due).
        storage
            .upsert_profile(&known_profile("aa", "alice", 1, 1_000))
            .unwrap();
        storage
            .upsert_profile(&known_profile("cc", "carol", 1, 10))
            .unwrap();
        let due = storage
            .profiles_due(
                &[String::from("aa"), String::from("bb"), String::from("cc")],
                1_500,
                900,
            )
            .unwrap();
        assert_eq!(
            due,
            vec![("bb".to_string(), 0), ("cc".to_string(), 0)],
            "due subset, in input order"
        );
    }

    #[test]
    fn due_attempt_clamps_a_corrupt_miss_count() {
        // Hand-edited/corrupt values must not panic or overflow the u8 attempt.
        assert_eq!(
            CircleStorage::due_attempt(Some((0, 0, -5, 0)), 10, 900),
            Some(0)
        );
        assert_eq!(
            CircleStorage::due_attempt(Some((0, 0, i64::MAX, 0)), 10, 900),
            Some(1)
        );
    }

    #[test]
    fn each_miss_moves_an_unresolved_author_to_its_other_relay() {
        // A rung that saturated would ask the second relay alone after the
        // first miss, however many misses followed.
        let storage = CircleStorage::in_memory().unwrap();
        let mut now = 1_000;
        for miss in 1..=6_u8 {
            storage.record_profile_misses(&one("aa"), now).unwrap();
            let (_, next_retry_at) = miss_state(&storage, "aa").unwrap();
            now = next_retry_at;
            assert_eq!(
                storage.profiles_due(&one("aa"), now, 900).unwrap(),
                vec![("aa".to_string(), miss % 2)],
                "after {miss} miss(es)"
            );
        }
    }

    // ---- profile-relay salt -------------------------------------------------

    #[test]
    fn profile_relay_salt_is_stable_across_reads() {
        // Rotation is not privacy-preserving: every change re-assigns authors
        // and discloses them to an ADDITIONAL relay. So a minted salt must come
        // back byte-identical forever.
        let storage = CircleStorage::in_memory().unwrap();
        let first = storage
            .get_or_create_profile_relay_salt()
            .unwrap()
            .to_hex()
            .as_str()
            .to_owned();
        assert_eq!(first.len(), 64, "64 lowercase hex characters");
        assert!(first.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_eq!(first, first.to_lowercase());

        for _ in 0..3 {
            let again = storage
                .get_or_create_profile_relay_salt()
                .unwrap()
                .to_hex()
                .as_str()
                .to_owned();
            assert_eq!(again, first, "the salt must never rotate on read");
        }
        assert_eq!(
            stored_salt_hex(&storage).as_deref(),
            Some(first.as_str()),
            "and it is persisted under the documented key"
        );
    }

    #[test]
    // `needless_collect` is WRONG here, and following it would hang the suite:
    // collecting the `JoinHandle`s is what starts all 8 threads before the first
    // `join`. Fusing the spawn into the join iterator makes the spawns lazy —
    // thread N+1 would not exist until thread N had been joined — so the
    // `Barrier::new(8)` every thread waits on could never be released. The
    // collect IS the concurrency this test is named for.
    #[allow(clippy::needless_collect)]
    fn concurrent_first_use_mints_exactly_one_salt() {
        // The read-then-conditional-insert happens under ONE acquisition of the
        // connection lock (and the insert is OR IGNORE + re-read), so racing
        // first-uses converge instead of each minting a salt and silently
        // re-assigning half the contact set.
        use std::sync::{Arc, Barrier};

        let storage = Arc::new(CircleStorage::in_memory().unwrap());
        let threads = 8;
        let barrier = Arc::new(Barrier::new(threads));
        let handles: Vec<_> = (0..threads)
            .map(|_| {
                let storage = Arc::clone(&storage);
                let barrier = Arc::clone(&barrier);
                std::thread::spawn(move || {
                    barrier.wait();
                    storage
                        .get_or_create_profile_relay_salt()
                        .unwrap()
                        .to_hex()
                        .as_str()
                        .to_owned()
                })
            })
            .collect();
        let minted: Vec<String> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        let first = minted.first().expect("threads ran").clone();
        assert!(
            minted.iter().all(|hex| *hex == first),
            "every concurrent first-use must observe the SAME salt"
        );
        assert_eq!(stored_salt_hex(&storage).as_deref(), Some(first.as_str()));
    }

    #[test]
    fn profile_relay_salt_is_cleared_by_wipe_all_profiles() {
        // Scope: this is the PROFILE-DELETE path (`delete_my_public_profile`),
        // the only caller of `wipe_all_profiles`. Logout does NOT come through
        // here — it deletes circles.db wholesale — so this test does not, and
        // must not be read to, prove anything about logout. That guarantee is
        // pinned separately by
        // `profile_relay_salt_does_not_outlive_the_circles_db_file`.
        //
        // Either way the stake is the same: a surviving salt would hand the
        // NEXT identity on this device the previous identity's relay
        // assignment, letting any pool relay that served both link them to one
        // install.
        let storage = CircleStorage::in_memory().unwrap();

        // Wiping with no salt stored leaves none (the retraction path can run
        // on an install that never fetched a member's profile).
        let keys = nostr::prelude::Keys::generate();
        let me = keys.public_key();
        let (blank, pool) = blank_of(&keys);
        let wipe = || storage.wipe_all_profiles(&me, &blank, &pool, &pool, 1);
        wipe().unwrap();
        assert_eq!(stored_salt_hex(&storage), None);

        let before = storage
            .get_or_create_profile_relay_salt()
            .unwrap()
            .to_hex()
            .as_str()
            .to_owned();

        wipe().unwrap();

        assert_eq!(
            stored_salt_hex(&storage),
            None,
            "wipe_all_profiles must drop the salt row"
        );
        let after = storage
            .get_or_create_profile_relay_salt()
            .unwrap()
            .to_hex()
            .as_str()
            .to_owned();
        assert_ne!(
            after, before,
            "the next identity must get a freshly minted salt"
        );
    }

    #[test]
    fn profile_relay_salt_does_not_outlive_the_circles_db_file() {
        // Logout's salt destruction rests ENTIRELY on "the circles.db file is
        // deleted" (the FFI wipe removes the base file plus every WAL/SHM/
        // journal sidecar). Nothing calls `wipe_all_profiles` on that path, so
        // the only thing that can betray the guarantee is the salt acquiring a
        // second home — a keyring entry, a sidecar, a settings file. Pin it by
        // reproducing the real mechanism against a file-backed database: mint,
        // delete the files, reopen, and require a DIFFERENT salt.
        let dir = tempfile::TempDir::new().expect("temp dir");
        let db_path = dir.path().join("circles.db");

        let before = {
            let storage = CircleStorage::new(&db_path, None).expect("open");
            storage
                .get_or_create_profile_relay_salt()
                .unwrap()
                .to_hex()
                .as_str()
                .to_owned()
        }; // dropped: the connection closes and any WAL is checkpointed.

        assert!(
            db_path.exists(),
            "the salt must have been persisted on disk"
        );
        // Exactly what `delete_circles_db_files` removes on logout.
        for suffix in ["", "-wal", "-shm", "-journal"] {
            let path = if suffix.is_empty() {
                db_path.clone()
            } else {
                std::path::PathBuf::from(format!("{}{suffix}", db_path.display()))
            };
            let _ = std::fs::remove_file(path);
        }
        assert!(!db_path.exists());

        let storage = CircleStorage::new(&db_path, None).expect("reopen a fresh database");
        assert_eq!(
            stored_salt_hex(&storage),
            None,
            "the salt must not survive deletion of circles.db — if this fails, it \
             is being persisted somewhere the logout wipe does not reach, and the \
             next identity on this device inherits the previous one's relay \
             assignment"
        );
        let after = storage
            .get_or_create_profile_relay_salt()
            .unwrap()
            .to_hex()
            .as_str()
            .to_owned();
        assert_ne!(
            after, before,
            "a post-logout install must mint an independent salt"
        );
    }

    #[test]
    fn a_corrupt_salt_row_is_replaced_rather_than_bricking_the_plane() {
        let storage = CircleStorage::in_memory().unwrap();
        {
            let conn = storage.conn().lock().unwrap();
            conn.execute(
                "INSERT INTO user_settings (key, value) VALUES (?1, 'not-hex')",
                params![PROFILE_RELAY_SALT_KEY],
            )
            .unwrap();
        }
        let salt = storage
            .get_or_create_profile_relay_salt()
            .unwrap()
            .to_hex()
            .as_str()
            .to_owned();
        assert_eq!(salt.len(), 64);
        assert_eq!(
            stored_salt_hex(&storage).as_deref(),
            Some(salt.as_str()),
            "the unusable row is replaced in place"
        );
        // And it is stable from then on.
        assert_eq!(
            storage
                .get_or_create_profile_relay_salt()
                .unwrap()
                .to_hex()
                .as_str(),
            salt
        );
    }

    // ---- schema shape / migration ------------------------------------------

    #[test]
    fn contaminated_relays_table_has_no_circle_or_group_column() {
        // The contamination ledger is a FLAT URL SET on purpose: a per-circle
        // ledger would record which relays carry which group, i.e. exactly the
        // co-membership routing metadata the profile plane exists to avoid —
        // even locally.
        let storage = CircleStorage::in_memory().unwrap();
        let conn = storage.conn().lock().unwrap();
        let mut stmt = conn
            .prepare("PRAGMA table_info(contaminated_relays)")
            .unwrap();
        let cols: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .collect::<std::result::Result<Vec<_>, _>>()
            .unwrap();

        assert_eq!(
            cols,
            vec![
                "url".to_string(),
                "source".to_string(),
                "first_seen".to_string()
            ],
            "the ledger must stay exactly (url, source, first_seen)"
        );
        for col in &cols {
            let lower = col.to_ascii_lowercase();
            assert!(
                !lower.contains("circle") && !lower.contains("group") && !lower.contains("mls"),
                "contaminated_relays must not carry a circle/group column, found `{col}`"
            );
        }
    }

    #[test]
    fn profile_miss_columns_migration_preserves_existing_rows() {
        // `CREATE TABLE IF NOT EXISTS` does not alter an existing table, so the
        // columns arrive by ALTER. Dropping and recreating `profiles` instead
        // would blank every cached display name on upgrade and trigger a
        // refetch storm on first launch.
        let storage = CircleStorage::in_memory().unwrap();
        storage
            .upsert_profile(&known_profile("aa", "alice", 1_000, 5_000))
            .unwrap();

        // Rewind to a database written by a build that predates the columns.
        storage
            .downgrade_profiles_to_pre_miss_columns_for_test()
            .unwrap();
        let before = profile_columns(&storage);
        assert!(!before.contains(&"miss_count".to_string()));
        assert!(!before.contains(&"next_retry_at".to_string()));

        // Upgrade.
        storage.reinitialize_for_test().unwrap();

        let after = profile_columns(&storage);
        assert!(after.contains(&"miss_count".to_string()));
        assert!(after.contains(&"next_retry_at".to_string()));

        // Every pre-existing row survived, content intact...
        let got = storage.get_profile("aa").unwrap().expect("row survived");
        assert_eq!(got.metadata.name(), Some("alice"), "no cache blanking");
        assert_eq!(got.state, ProfileState::Known);
        assert_eq!(got.event_created_at, 1_000);
        assert_eq!(got.fetched_at, 5_000);

        // ...with the defaults that make it behave exactly as before: no
        // recorded miss, no pending backoff, so it is due purely on staleness.
        assert_eq!(miss_state(&storage, "aa"), Some((0, 0)));
        assert!(storage
            .profiles_due(&one("aa"), 5_899, 900)
            .unwrap()
            .is_empty());
        assert_eq!(
            storage.profiles_due(&one("aa"), 5_900, 900).unwrap(),
            vec![("aa".to_string(), 0)],
        );

        // Re-running schema init is a no-op (sentinel), not a duplicate-column
        // error.
        storage.reinitialize_for_test().unwrap();
        assert_eq!(miss_state(&storage, "aa"), Some((0, 0)));
    }

    #[test]
    fn upsert_if_newer_always_allows_unknown_to_known() {
        // An Unknown row (a recorded miss, event_created_at = 0) must be
        // superseded by any resolved Known — even one whose created_at is 0.
        let storage = CircleStorage::in_memory().unwrap();
        storage
            .record_profile_misses(&["aa".to_string()], 5_000)
            .unwrap();
        let mut resolved = known_profile("aa", "resolved", 0, 6_000);
        resolved.state = ProfileState::Known;
        assert!(
            storage.upsert_profile_if_newer(&resolved).unwrap(),
            "Unknown → Known transition is always allowed"
        );
        let got = storage.get_profile("aa").unwrap().unwrap();
        assert_eq!(got.state, ProfileState::Known);
        assert_eq!(got.metadata.name(), Some("resolved"));
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn a_wipe_discards_the_owed_event_and_owes_the_blank_to_the_relays_that_did_not_take_it() {
        // The deleted profile is still on every relay that did not take the
        // blank, and the event owed before the wipe must never go out again
        // over it: the ledger holds the blank, byte for byte, and the relays
        // that took it.
        let pool = vec!["wss://a.example".to_string(), "wss://b.example".to_string()];
        let build = |previous: u64| -> (nostr::prelude::Keys, nostr::prelude::Event) {
            let keys = nostr::prelude::Keys::generate();
            let blank =
                crate::profile::build_blank_metadata_event(&keys, Some(previous)).expect("blank");
            (keys, blank)
        };
        let owed_before_the_wipe = |storage: &CircleStorage, keys: &nostr::prelude::Keys| {
            let own = keys.public_key().to_hex();
            storage
                .stage_own_profile_edits(
                    &own,
                    &crate::profile::PendingEdits {
                        display_name: Some("Queued".to_string()),
                        ..crate::profile::PendingEdits::default()
                    },
                    1_000,
                )
                .unwrap();
            let metadata = ProfileMetadata::from_metadata(Metadata::new().display_name("Queued"));
            let event = crate::profile::build_metadata_event(keys, &metadata, Some(3_999_999_999))
                .expect("event");
            storage
                .commit_profile_sync(&crate::circle::ProfileSyncCommit {
                    pubkey: &keys.public_key(),
                    version: 1,
                    merged: &metadata,
                    event: &event,
                    uploaded_picture: None,
                    covered: &pool[..1],
                    pool: &pool,
                    complete: true,
                    now: 1_001,
                })
                .unwrap();
            assert!(
                storage
                    .profile_publish_debt(&keys.public_key(), 1)
                    .unwrap()
                    .is_some(),
                "anti-vacuity: an event is owed before the wipe"
            );
        };

        // One relay took the blank: the other is owed that blank.
        let storage = CircleStorage::in_memory().unwrap();
        let (keys, blank) = build(4_000_000_000);
        let own = keys.public_key().to_hex();
        owed_before_the_wipe(&storage, &keys);

        storage
            .wipe_all_profiles(&keys.public_key(), &blank, &pool[..1], &pool, 2_001)
            .unwrap();

        assert!(
            storage
                .profile_publish_debt(&keys.public_key(), 1)
                .unwrap()
                .is_none(),
            "the pre-wipe event would sign the deleted profile back"
        );
        let owed = storage
            .pending_profile_sync(&own)
            .unwrap()
            .expect("the blank is owed");
        assert!(owed.edits.is_empty() && !owed.picture_staged);
        let debt = storage
            .profile_publish_debt(&keys.public_key(), owed.local_version)
            .unwrap()
            .expect("the blank is in the ledger");
        assert_eq!(debt.event, blank, "the retry re-sends the identical blank");
        assert_eq!(debt.covered, pool[..1].to_vec());
        let record = storage
            .get_profile(&own)
            .unwrap()
            .expect("the blank's record");
        assert_eq!(record.metadata, ProfileMetadata::default());
        assert_eq!(
            record.event_created_at,
            i64::try_from(blank.created_at.as_secs()).unwrap()
        );
        assert_eq!(
            storage
                .last_published_event(0, "", &keys.public_key())
                .unwrap()
                .map(|r| r.event_id),
            Some(blank.id)
        );
        let first_rung = crate::profile::PROFILE_SYNC_BACKOFF_SECS[0];
        assert!(
            !storage
                .profile_pending_state(&own, 2_001)
                .unwrap()
                .retry_due
        );
        assert!(
            storage
                .profile_pending_state(&own, 2_001 + first_rung)
                .unwrap()
                .retry_due
        );

        // Every relay took the blank: nothing is owed, nothing is in the ledger.
        let storage = CircleStorage::in_memory().unwrap();
        let (keys, blank) = build(4_000_000_000);
        owed_before_the_wipe(&storage, &keys);
        storage
            .wipe_all_profiles(&keys.public_key(), &blank, &pool, &pool, 2_001)
            .unwrap();
        let own = keys.public_key().to_hex();
        assert!(storage.pending_profile_sync(&own).unwrap().is_none());
        let rows: i64 = storage
            .conn()
            .lock()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM profile_publish_debt", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(rows, 0);
    }
}
