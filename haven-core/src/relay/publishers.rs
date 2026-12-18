//! Pure event-building helpers for user relay list publishing.
//!
//! This module provides protocol-correct construction of replaceable relay
//! list events (kind 10050 inbox, kind 10051 `KeyPackage`) and their
//! "empty replacement" + NIP-09 deletion counterparts used when the user
//! opts out of publishing.
//!
//! All functions are pure and synchronous — they take input data and return
//! either the built event or a typed error. The actual storage gating
//! (toggle reads, target unioning, event id recording) and the relay
//! publishing live at the FFI boundary so the toggle integrity check, the
//! signing operation, and the choice of publish targets are atomic from
//! Dart's perspective: Dart cannot publish without first calling Rust, and
//! Rust will not produce an event when the toggle is off.
//!
//! # Where a relay list goes
//!
//! A relay-list event enumerates every relay the user uses in its tags. The
//! user-edit publish sends 10050 / 10002 to the user's own configured relays
//! (see [`dedup_relay_targets`]), never a default union. The relay-list heal
//! and the opt-out also send them to the discovery relays
//! ([`discovery_relays`][crate::relay::discovery::discovery_relays]),
//! owner-directed 2026-11-12, so an inviter holding a bare pubkey finds them
//! there — which makes any private relay in the list public; the owner
//! accepted that cost. A key package is never sent to a discovery relay.
//!
//! # `created_at` monotonicity
//!
//! Replaceable events are superseded by `created_at`. To defeat clock skew
//! when the user toggles publishing rapidly OFF→ON→OFF, the unpublish
//! helpers compute `created_at = max(now, last_published_at + 1)`.

use nostr::nips::nip01::Coordinate;
use nostr::nips::nip09::EventDeletionRequest;
use nostr::prelude::{EventBuilder, EventId, Keys, Kind, Tag, Timestamp};

use crate::circle::relay_prefs::RelayType;

/// Errors raised by event-building helpers.
///
/// Kept separate from the relay manager's error type because these errors
/// occur before any network traffic — they wrap signing or tag-construction
/// failures only.
#[derive(Debug, thiserror::Error)]
pub enum PublisherError {
    /// Failed to construct or sign the event. The inner string is suitable
    /// for `debug!` logging but excluded from `Display` so the FFI boundary
    /// does not leak internal details.
    // Generic: this variant covers both relay-list AND KeyPackage build/sign
    // failures, so the message must not name a specific event kind.
    #[error("failed to build event")]
    Build(String),
}

/// Result type alias.
pub type PublisherResult<T> = std::result::Result<T, PublisherError>;

/// Returns the deduplicated list of the user's own configured relay targets.
///
/// This is the own-relay half of a relay-list event's targets (kind 10050 /
/// 10002); the heal adds the discovery relays to it. Order is preserved by
/// first occurrence.
///
/// The hardcoded default set is a one-time account-creation seed only (see
/// [`default_relays`][crate::circle::default_relays]) and is deliberately NOT
/// unioned in here. Force-unioning it would publish the user's relay list —
/// which enumerates every relay, including any private one — to the public
/// defaults, leaking it. Cold-start discovery of *other* users happens on the
/// discovery plane
/// ([`discovery_relays`][crate::relay::discovery::discovery_relays]), never
/// via a publish union. An empty input yields an empty output (no implicit
/// fallback).
///
/// Defense in depth: dedup keys are computed via [`dedup_key`] which
/// lowercases the scheme + host so a future caller bypassing `normalize_url`
/// cannot produce duplicates. The original URL string is preserved in the
/// output so the publish targets remain bit-for-bit what the user configured.
#[must_use]
pub fn dedup_relay_targets(user_relays: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(user_relays.len());
    let mut seen = std::collections::HashSet::new();
    for url in user_relays {
        if seen.insert(dedup_key(url)) {
            out.push(url.clone());
        }
    }
    out
}

/// Returns the dedup key for a relay URL — scheme + host lowercased,
/// path/query/fragment preserved as-is. Pure-Dart-equivalent lives in
/// `relay_url_validator.dart`; both must agree on what counts as "the
/// same relay" or storage-vs-publish dedup will diverge.
///
/// Exposed `pub(crate)` so the relay-list maintenance decision
/// ([`crate::relay::maintenance::relay_list`]) canonicalizes relay sets by
/// exactly the same rule when detecting drift.
pub(crate) fn dedup_key(url: &str) -> String {
    url.find("://").map_or_else(
        || url.to_ascii_lowercase(),
        |scheme_end| {
            let scheme = &url[..scheme_end];
            let after = &url[scheme_end + 3..];
            let host_end = after.find(['/', '?', '#']).unwrap_or(after.len());
            let host = &after[..host_end];
            let rest = &after[host_end..];
            format!(
                "{}://{}{}",
                scheme.to_ascii_lowercase(),
                host.to_ascii_lowercase(),
                rest
            )
        },
    )
}

/// Refuses a relay list that names something Haven itself would not dial.
///
/// A relay list is an advertisement: other clients connect to what it names,
/// and most dial plaintext `ws` without asking. The stored list is normalised
/// on the way in; this is the write that makes it public.
fn refuse_undialable(urls: &[String]) -> PublisherResult<()> {
    let dialable = |url: &String| {
        nostr::prelude::RelayUrl::parse(url).is_ok_and(|url| crate::relay::url_norm::may_dial(&url))
    };
    if urls.iter().all(dialable) {
        Ok(())
    } else {
        Err(PublisherError::Build(
            "a relay list may name encrypted relays only".to_string(),
        ))
    }
}

/// Builds a signed replaceable relay list event.
///
/// Per MIP-00 (kind 10051) and NIP-17 (kind 10050), each entry is a tag of
/// the form `["relay", "<wss_url>"]` (singular `relay`, NOT `r` like
/// NIP-65's kind 10002). The `content` is empty.
///
/// # Errors
///
/// Returns [`PublisherError::Build`] if signing fails. Tag parsing for
/// well-formed URLs cannot fail; we still propagate any error from
/// `Tag::parse` defensively.
pub fn build_relay_list_event(
    keys: &Keys,
    relay_type: RelayType,
    urls: &[String],
    created_at: Option<i64>,
) -> PublisherResult<nostr::prelude::Event> {
    refuse_undialable(urls)?;
    let tags: Vec<Tag> = urls
        .iter()
        .map(|url| {
            Tag::parse(["relay", url.as_str()])
                .map_err(|e| PublisherError::Build(format!("relay tag: {e}")))
        })
        .collect::<PublisherResult<Vec<Tag>>>()?;

    // Fail closed for a category with no wire kind. `RelayType::Profile` is
    // local-only policy: publishing a relay list that names the profile-plane
    // relays would hand any observer a signed pointer joining this identity to
    // its profile plane, re-creating the cross-plane link the pool exists to
    // break. `to_kind()` returns `Option` precisely so this is a compile-time
    // obligation rather than a convention.
    let kind = relay_type.to_kind().ok_or_else(|| {
        PublisherError::Build(format!(
            "{} relays are local-only and must never be published as a relay list",
            relay_type.as_str()
        ))
    })?;
    let mut builder = EventBuilder::new(kind, "").tags(tags);
    if let Some(ts) = created_at {
        let ts = u64::try_from(ts).unwrap_or(0);
        builder = builder.custom_created_at(Timestamp::from_secs(ts));
    }
    builder
        .sign_with_keys(keys)
        .map_err(|e| PublisherError::Build(format!("sign: {e}")))
}

/// Builds a signed NIP-65 relay-list event (kind 10002).
///
/// Under Dark Matter (W2), the abolished kind-10051 `KeyPackage`-relay list is
/// replaced by the account's NIP-65 kind-10002 relays for `KeyPackage` discovery
/// (the kind-10050 inbox list stays for NIP-17 welcome delivery). NIP-65 tags
/// each relay as `["r", "<url>"]` (NOT the `["relay", "<url>"]` form the
/// MIP-00/NIP-17 lists use), with empty content. `created_at`, when supplied,
/// floors the timestamp so a republish strictly supersedes the previous list
/// (see [`superseding_created_at`]).
///
/// Kept as a standalone builder (rather than a new [`RelayType`] variant) so the
/// persisted `relay_type` slug set is untouched; the FFI wires the 10002 publish
/// target set (own relays only, [`dedup_relay_targets`]) at DM-4.
///
/// # Errors
///
/// Returns [`PublisherError::Build`] if a relay tag or signing fails.
pub fn build_nip65_relay_list_event(
    keys: &Keys,
    urls: &[String],
    created_at: Option<i64>,
) -> PublisherResult<nostr::prelude::Event> {
    refuse_undialable(urls)?;
    let tags: Vec<Tag> = urls
        .iter()
        .map(|url| {
            Tag::parse(["r", url.as_str()])
                .map_err(|e| PublisherError::Build(format!("r tag: {e}")))
        })
        .collect::<PublisherResult<Vec<Tag>>>()?;

    let mut builder = EventBuilder::new(Kind::RelayList, "").tags(tags);
    if let Some(ts) = created_at {
        let ts = u64::try_from(ts).unwrap_or(0);
        builder = builder.custom_created_at(Timestamp::from_secs(ts));
    }
    builder
        .sign_with_keys(keys)
        .map_err(|e| PublisherError::Build(format!("sign: {e}")))
}

/// Builds the "empty replacement" event used to unpublish a relay list.
///
/// The event has the same `kind` as the list (10050 / 10051) but no `relay`
/// tags and empty content. Per Nostr replaceable-event semantics, relays
/// that honor NIP-01 will supersede the previous list with this empty
/// version, effectively unpublishing it.
///
/// `last_published_at` is the Unix-second timestamp of the previous
/// publication, if known. The new event uses
/// `created_at = max(now, last_published_at + 1)` to defeat clock skew.
///
/// # Errors
///
/// Returns [`PublisherError::Build`] if signing fails.
pub fn build_unpublish_event(
    keys: &Keys,
    relay_type: RelayType,
    last_published_at: Option<i64>,
) -> PublisherResult<nostr::prelude::Event> {
    let created_at_secs = superseding_created_at(last_published_at);
    let created_at_u = u64::try_from(created_at_secs).unwrap_or(0);
    // Fail closed — see the rationale in `build_relay_list_event`. An unpublish
    // for a category that was never publishable is equally a bug.
    let kind = relay_type.to_kind().ok_or_else(|| {
        PublisherError::Build(format!(
            "{} relays are local-only and have no relay list to unpublish",
            relay_type.as_str()
        ))
    })?;
    EventBuilder::new(kind, "")
        .custom_created_at(Timestamp::from_secs(created_at_u))
        .sign_with_keys(keys)
        .map_err(|e| PublisherError::Build(format!("sign: {e}")))
}

/// The `created_at` (Unix seconds) for a replaceable relay-list republish that
/// deterministically SUPERSEDES the previous publication.
///
/// Relay-list events (NIP-65 kind 10002, MIP-00 kind 10051, NIP-17 kind 10050)
/// are replaceable and ordered by `created_at` at one-second resolution; on a
/// tie NIP-01 keeps the lowest event id, so a same-second republish could lose
/// to the prior event and silently never take effect. `last_published_at` is the
/// `created_at` of the previous publication (if known). Returns
/// `max(now, last_published_at + 1)`, so the republish is strictly newer even
/// within the same second — and at most ~1s ahead, so relays never reject it as
/// future-dated. Shared by [`build_unpublish_event`] (the tombstone) and the
/// FFI publish/maintenance paths that call [`build_relay_list_event`], keeping
/// both replaceable relay-list builders monotonic (`created_at` monotonicity,
/// module docs above).
#[must_use]
pub fn superseding_created_at(last_published_at: Option<i64>) -> i64 {
    let now = now_secs();
    match last_published_at {
        Some(prev) if prev >= now => prev + 1,
        _ => now,
    }
}

/// Builds a NIP-09 (kind 5) deletion for a replaceable relay-list event.
///
/// The relay-list events this targets (kind 10050 / 10051) are
/// **replaceable**, so the deletion names BOTH:
/// - the specific superseded `event_id` (`"e"` tag — helps id-tracking
///   relays), and
/// - the replaceable-event address coordinate `"<kind>:<pubkey>:"` (`"a"`
///   tag, with an empty identifier — the NIP-09-preferred form for
///   replaceable events, honored by more relays than an id-only deletion).
///
/// Used by the unpublish / removal-scrub flows as a best-effort signal to
/// cooperative relays; relay support for NIP-09 still varies.
///
/// # Errors
///
/// Returns [`PublisherError::Build`] if signing fails.
pub fn build_nip09_deletion(
    keys: &Keys,
    event_id: EventId,
    kind: Kind,
) -> PublisherResult<nostr::prelude::Event> {
    sign_nip09_deletion(keys, event_id, kind, EventBuilder::delete)
}

/// [`build_nip09_deletion`] of an event created at `deleted_created_at`, dated
/// no earlier than it.
///
/// A relay deletes only what is not newer than the deletion (NIP-09 for the
/// coordinate, and `nostr-database` for the id too), and a relay list
/// republished within a second is dated up to a second ahead
/// ([`superseding_created_at`]), so a deletion dated `now` can miss it.
///
/// The coordinate equally covers the NEXT list of the kind unless that list
/// is dated after the deletion, so the caller records the deletion's
/// `created_at` as the kind's floor before the deletion leaves the device;
/// [`superseding_created_at`] then dates the next list strictly after it.
///
/// # Errors
///
/// Returns [`PublisherError::Build`] if signing fails.
pub fn build_nip09_deletion_of(
    keys: &Keys,
    event_id: EventId,
    kind: Kind,
    deleted_created_at: i64,
) -> PublisherResult<nostr::prelude::Event> {
    let created_at = now_secs().max(deleted_created_at);
    sign_nip09_deletion(keys, event_id, kind, |request| {
        EventBuilder::delete(request)
            .custom_created_at(Timestamp::from_secs(u64::try_from(created_at).unwrap_or(0)))
    })
}

/// [`build_nip09_deletion`] dated strictly before `successor_created_at`, the
/// event that replaces the deleted one, and never after now.
///
/// A relay that applies the deletion's coordinate deletes every version of it
/// dated up to and including the deletion, so the successor must be newer.
///
/// # Errors
///
/// Returns [`PublisherError::Build`] if signing fails.
pub(crate) fn build_nip09_deletion_before(
    keys: &Keys,
    event_id: EventId,
    kind: Kind,
    successor_created_at: u64,
) -> PublisherResult<nostr::prelude::Event> {
    let now = u64::try_from(now_secs()).unwrap_or(0);
    let created_at = now.min(successor_created_at.saturating_sub(1));
    sign_nip09_deletion(keys, event_id, kind, |request| {
        EventBuilder::delete(request).custom_created_at(Timestamp::from_secs(created_at))
    })
}

#[cfg(any(test, feature = "test-utils"))]
tokio::task_local! {
    static FROZEN_NOW_FOR_TEST: i64;
}

/// The clock relay lists, the own kind-0 and their deletions are dated by, in
/// Unix seconds.
pub(crate) fn now_secs() -> i64 {
    #[cfg(any(test, feature = "test-utils"))]
    if let Ok(now) = FROZEN_NOW_FOR_TEST.try_with(|now| *now) {
        return now;
    }
    crate::util::unix_now_secs()
}

/// Runs `f` with every relay list, own kind-0 and deletion it dates reading
/// `now`.
///
/// A test puts two of them in one second this way instead of hoping the wall
/// clock does. Test builds only, and scoped to `f`'s task: tests running
/// beside it keep the real clock.
#[cfg(any(test, feature = "test-utils"))]
pub async fn at_relay_list_clock_for_test<F: std::future::Future>(now: i64, f: F) -> F::Output {
    FROZEN_NOW_FOR_TEST.scope(now, f).await
}

fn sign_nip09_deletion(
    keys: &Keys,
    event_id: EventId,
    kind: Kind,
    builder: impl FnOnce(EventDeletionRequest) -> EventBuilder,
) -> PublisherResult<nostr::prelude::Event> {
    let coordinate = Coordinate::new(kind, keys.public_key());
    let request = EventDeletionRequest::new()
        .ids(vec![event_id])
        .coordinate(coordinate);
    builder(request)
        .sign_with_keys(keys)
        .map_err(|e| PublisherError::Build(format!("sign deletion: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::circle::default_relays;
    use nostr::prelude::Kind;

    fn keys() -> Keys {
        Keys::generate()
    }

    #[test]
    fn dedup_relay_targets_dedupes_and_preserves_order() {
        let user = vec![
            "wss://custom.example.com".to_string(),
            "wss://relay.damus.io".to_string(),
        ];
        let out = dedup_relay_targets(&user);
        // Output is exactly the user's list, in order — no defaults injected.
        assert_eq!(out, user);
    }

    #[test]
    fn dedup_relay_targets_empty_user_returns_empty() {
        // Two-plane invariant (I2/I4): an empty user list yields an empty
        // target set — the account-creation seed is NOT a publish fallback.
        let out = dedup_relay_targets(&[]);
        assert!(out.is_empty());
    }

    #[test]
    fn dedup_relay_targets_never_includes_defaults() {
        // Leak invariant (I1): publishing the user's list must never add a
        // relay the user did not configure — especially a public default.
        let user = vec!["wss://private.example.com".to_string()];
        let out = dedup_relay_targets(&user);
        assert_eq!(out, user);
        for default in default_relays() {
            assert!(
                !out.iter().any(|u| u == &default),
                "publish targets must never include the account-seed default {default}"
            );
        }
    }

    #[test]
    fn dedup_relay_targets_dedupes_within_user() {
        let user = vec![
            "wss://x.example.com".to_string(),
            "wss://x.example.com".to_string(),
        ];
        let out = dedup_relay_targets(&user);
        let count = out.iter().filter(|u| u == &"wss://x.example.com").count();
        assert_eq!(count, 1);
    }

    #[test]
    fn dedup_relay_targets_dedupes_case_only_differences() {
        // Defense-in-depth: two case-only variants of the same user relay
        // collapse to a single target (dedup keys lowercase scheme + host).
        let user = vec![
            "wss://relay.example.com".to_string(),
            "WSS://Relay.Example.com".to_string(),
        ];
        let out = dedup_relay_targets(&user);
        assert_eq!(out.len(), 1, "case-only differing URLs must dedup");
        // First occurrence wins, preserving the user's original casing.
        assert_eq!(out[0], "wss://relay.example.com");
    }

    #[test]
    fn dedup_relay_targets_preserves_user_url_casing_in_output() {
        // The output preserves the user's original (potentially miscased)
        // string — we dedup on a canonicalized key but emit what the user
        // actually configured.
        let user = vec!["WSS://My.Custom.Example.com".to_string()];
        let out = dedup_relay_targets(&user);
        assert_eq!(out[0], "WSS://My.Custom.Example.com");
    }

    #[test]
    fn build_inbox_event_has_relay_tags_and_empty_content() {
        let k = keys();
        let urls = vec![
            "wss://a.example.com".to_string(),
            "wss://b.example.com".to_string(),
        ];
        let event = build_relay_list_event(&k, RelayType::Inbox, &urls, None).unwrap();
        assert_eq!(event.kind, Kind::InboxRelays);
        assert_eq!(event.content, "");
        // Two `relay` tags.
        let relay_tags: Vec<&Tag> = event
            .tags
            .iter()
            .filter(|t| {
                let s = t.as_slice();
                !s.is_empty() && s[0] == "relay"
            })
            .collect();
        assert_eq!(relay_tags.len(), 2);
        // Tag form is ["relay", url] — singular, NOT "r".
        assert_eq!(relay_tags[0].as_slice()[0], "relay");
    }

    #[test]
    fn build_nip65_event_uses_kind_10002_and_r_tags() {
        let k = keys();
        let urls = vec![
            "wss://a.example.com".to_string(),
            "wss://b.example.com".to_string(),
        ];
        let event = build_nip65_relay_list_event(&k, &urls, None).unwrap();
        assert_eq!(event.kind, Kind::RelayList);
        assert_eq!(event.content, "");
        // NIP-65 uses `r` tags, NOT the `relay` form of 10050/10051.
        let r_tags: Vec<&Tag> = event
            .tags
            .iter()
            .filter(|t| {
                let s = t.as_slice();
                !s.is_empty() && s[0] == "r"
            })
            .collect();
        assert_eq!(r_tags.len(), 2);
        assert!(!event.tags.iter().any(|t| {
            let s = t.as_slice();
            !s.is_empty() && s[0] == "relay"
        }));
    }

    /// A relay list is an advertisement: other clients dial what it names. A
    /// stored string that parses to plaintext `ws` is never put in one.
    #[test]
    fn a_relay_list_never_advertises_a_plaintext_relay() {
        let k = keys();
        for plaintext in [
            "ws://relay.example",
            "WS://relay.example",
            "ws:relay.example",
        ] {
            let urls = vec!["wss://a.example.com".to_string(), plaintext.to_string()];
            assert!(
                build_relay_list_event(&k, RelayType::Inbox, &urls, None).is_err(),
                "a kind-10050 list was built naming a plaintext relay",
            );
            assert!(
                build_nip65_relay_list_event(&k, &urls, None).is_err(),
                "a kind-10002 list was built naming a plaintext relay",
            );
        }
        assert!(
            build_nip65_relay_list_event(&k, &["not a relay".to_string()], None).is_err(),
            "a kind-10002 list was built naming something that is not a relay",
        );
    }

    #[test]
    fn build_keypackage_event_uses_kind_10051() {
        let k = keys();
        let urls = vec!["wss://a.example.com".to_string()];
        let event = build_relay_list_event(&k, RelayType::KeyPackage, &urls, None).unwrap();
        assert_eq!(event.kind, Kind::MlsKeyPackageRelays);
    }

    #[test]
    fn build_unpublish_event_has_no_relay_tags() {
        let k = keys();
        let event = build_unpublish_event(&k, RelayType::KeyPackage, None).unwrap();
        assert_eq!(event.kind, Kind::MlsKeyPackageRelays);
        assert_eq!(event.content, "");
        let has_relay = event.tags.iter().any(|t| {
            let s = t.as_slice();
            !s.is_empty() && s[0] == "relay"
        });
        assert!(!has_relay, "unpublish event must have no relay tags");
    }

    #[test]
    fn build_unpublish_increments_over_clock_skew() {
        let k = keys();
        let now = crate::util::unix_now_secs();
        // Pretend the previous publish has a timestamp in the future
        // (simulating a clock that was ahead during the prior call).
        let future = now + 3600;
        let event = build_unpublish_event(&k, RelayType::Inbox, Some(future)).unwrap();
        // created_at must be strictly greater than the previous one so
        // replaceable-event semantics mean this supersedes.
        let created_at = i64::try_from(event.created_at.as_secs()).unwrap();
        assert!(created_at > future);
    }

    #[test]
    fn build_unpublish_uses_now_when_no_prior() {
        let k = keys();
        let before = crate::util::unix_now_secs();
        let event = build_unpublish_event(&k, RelayType::Inbox, None).unwrap();
        let after = crate::util::unix_now_secs();
        let created_at = i64::try_from(event.created_at.as_secs()).unwrap();
        assert!(created_at >= before && created_at <= after);
    }

    #[test]
    fn superseding_created_at_bumps_on_same_second_and_future() {
        let now = crate::util::unix_now_secs();
        // Same second (the bug scenario): prev == now must bump to prev + 1 so
        // the republish strictly supersedes rather than tying (NIP-01 tie-break
        // by lowest id could otherwise keep the old event).
        assert_eq!(superseding_created_at(Some(now)), now + 1);
        // Future prev (clock skew): still strictly greater.
        assert_eq!(superseding_created_at(Some(now + 3600)), now + 3601);
        // Past prev / None: plain now() (no artificial future-dating).
        assert!(superseding_created_at(Some(now - 100)) >= now);
        assert!(superseding_created_at(None) >= now);
    }

    #[test]
    fn relay_list_republish_strictly_supersedes_same_second_prior() {
        // The FFI publish/maintenance paths floor the relay-list republish with
        // `superseding_created_at(prev)`. A same-second re-edit must produce a
        // STRICTLY newer event so it wins the replaceable-event race.
        let k = keys();
        let urls = vec!["wss://relay.example".to_string()];
        let first = build_relay_list_event(&k, RelayType::Inbox, &urls, None).unwrap();
        let prev = i64::try_from(first.created_at.as_secs()).unwrap();
        let second = build_relay_list_event(
            &k,
            RelayType::Inbox,
            &urls,
            Some(superseding_created_at(Some(prev))),
        )
        .unwrap();
        assert!(
            second.created_at > first.created_at,
            "a floored relay-list republish must strictly supersede: prev={} second={}",
            prev,
            second.created_at.as_secs(),
        );
    }

    #[test]
    fn a_deletion_is_never_older_than_what_it_deletes() {
        let k = keys();
        let dummy = nostr::prelude::EventBuilder::new(Kind::TextNote, "")
            .sign_with_keys(&k)
            .unwrap();
        // Far enough ahead that no stall of a loaded runner reaches it.
        let ahead = crate::util::unix_now_secs() + 60;
        let deletion = build_nip09_deletion_of(&k, dummy.id, Kind::InboxRelays, ahead).unwrap();
        deletion.verify().unwrap();
        assert_eq!(deletion.created_at.as_secs(), u64::try_from(ahead).unwrap());
        assert_eq!(
            deletion.tags,
            build_nip09_deletion(&k, dummy.id, Kind::InboxRelays)
                .unwrap()
                .tags,
        );

        let before = crate::util::unix_now_secs();
        let deletion = build_nip09_deletion_of(&k, dummy.id, Kind::InboxRelays, 1).unwrap();
        let at = i64::try_from(deletion.created_at.as_secs()).unwrap();
        assert!(at >= before && at <= crate::util::unix_now_secs());
    }

    /// An instant the frozen clock reads.
    const T: i64 = 1_800_000_000;

    fn deletion_at(recorded_at: i64) -> i64 {
        let k = keys();
        let stale = nostr::prelude::EventBuilder::new(Kind::TextNote, "")
            .sign_with_keys(&k)
            .unwrap();
        let deletion =
            build_nip09_deletion_of(&k, stale.id, Kind::InboxRelays, recorded_at).unwrap();
        i64::try_from(deletion.created_at.as_secs()).unwrap()
    }

    #[test]
    fn a_list_floored_on_its_kinds_deletion_is_dated_after_it() {
        FROZEN_NOW_FOR_TEST.sync_scope(T, || {
            let deletion = deletion_at(T - 100);
            assert_eq!(deletion, T, "a list behind the clock is deleted as of now");
            assert_eq!(
                superseding_created_at(Some(T - 100)),
                deletion,
                "premise: floored on the stale list alone, the next list shares the \
                 deletion's second, and the deletion's coordinate covers it"
            );
            assert_eq!(superseding_created_at(Some(deletion)), T + 1);

            let deletion = deletion_at(T + 50);
            assert_eq!(
                deletion,
                T + 50,
                "a list ahead of the clock is deleted as of itself"
            );
            assert_eq!(superseding_created_at(Some(deletion)), T + 51);
        });
        FROZEN_NOW_FOR_TEST.sync_scope(T + 5, || {
            assert_eq!(
                superseding_created_at(Some(T)),
                T + 5,
                "once the clock has passed the floor, the next list is dated now"
            );
        });
        FROZEN_NOW_FOR_TEST.sync_scope(T - 1_000, || {
            assert_eq!(
                superseding_created_at(Some(T)),
                T + 1,
                "a clock stepped back still dates the next list after the floor"
            );
        });
    }

    #[test]
    fn removals_in_one_second_keep_each_list_after_the_deletion_before_it() {
        FROZEN_NOW_FOR_TEST.sync_scope(T, || {
            let mut floor = T - 100;
            let mut previous_deletion = i64::MIN;
            for _ in 0..5 {
                let deletion = deletion_at(floor);
                assert!(deletion >= previous_deletion && deletion >= floor);
                // The record only rises (`write_published_event_row`).
                floor = floor.max(deletion);
                let list = superseding_created_at(Some(floor));
                assert!(list > deletion, "list {list} after deletion {deletion}");
                floor = list;
                previous_deletion = deletion;
            }
            assert_eq!(floor, T + 5, "a second per removal, and no more");
        });
    }

    #[test]
    fn build_nip09_references_id_and_address_coordinate() {
        let k = keys();
        let dummy = nostr::prelude::EventBuilder::new(Kind::TextNote, "")
            .sign_with_keys(&k)
            .unwrap();
        let deletion = build_nip09_deletion(&k, dummy.id, Kind::InboxRelays).unwrap();
        assert_eq!(deletion.kind, Kind::EventDeletion);
        // 'e' tag references the specific superseded event id.
        let has_e = deletion.tags.iter().any(|t| {
            let s = t.as_slice();
            s.len() >= 2 && s[0] == "e" && s[1] == dummy.id.to_hex()
        });
        assert!(has_e, "deletion must reference the event id via an 'e' tag");
        // 'a' tag deletes the replaceable ADDRESS `10050:<pubkey>:` so relays
        // that honor coordinate deletions drop every version of the relay
        // list, not just the one superseded id. Prefix-match to stay robust to
        // trailing-identifier serialization.
        let addr_prefix = format!("{}:{}", Kind::InboxRelays.as_u16(), k.public_key().to_hex());
        let has_a = deletion.tags.iter().any(|t| {
            let s = t.as_slice();
            s.len() >= 2 && s[0] == "a" && s[1].starts_with(&addr_prefix)
        });
        assert!(
            has_a,
            "deletion must carry an 'a' coordinate tag of form 10050:<pubkey>: (tags: {:?})",
            deletion.tags
        );
    }
}
