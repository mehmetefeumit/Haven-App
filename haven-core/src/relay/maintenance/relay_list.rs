//! B1 `RelayListMaintenance` (M8-1): the pure decision core.
//!
//! This module answers one question idempotently, per relay-list category
//! (kind 10050 inbox / kind 10002 `KeyPackage`-discovery): **does the user's
//! relay list need republishing right now, and if so, to WHICH relays?** It never touches the network and never signs — the network probe
//! and the signed publish are composed at the FFI boundary (which owns the
//! identity secret and the [`RelayManager`]). Everything here is fully pure
//! ([`decide_relay_list`], [`RelayListSnapshot`], [`RelayListMaintenanceOutcome`]).
//!
//! # Why a per-relay network probe, not a merged one (nostr must-fix)
//!
//! A relay-list event is a *replaceable* Nostr event: a relay can silently
//! drop it (retention/GC, storage reset, operator wipe) while the local
//! `published_events` row still says "we published one at T". A
//! local-timestamp-only check would then wrongly conclude "already published"
//! and leave the user undiscoverable. Worse, a MERGED probe (union across all
//! own relays) hides a PARTIAL drop: present on relay A, dropped from B — the
//! user is undiscoverable to any peer that queries B, yet the merge reports
//! "present". A peer discovering the list queries a *subset* of the advertised
//! relays, never the union. The FFI therefore probes each target relay
//! INDEPENDENTLY ([`RelayManager::fetch_events_per_relay`]) and this
//! decision runs on the per-relay verdicts — see [`RelayListSnapshot::responders`].
//!
//! # Drift detection
//!
//! Beyond mere presence, an on-relay list can be *stale*: it can enumerate a
//! different relay set than the user currently has configured (they added or
//! removed a relay via a path that never republished). Each responder's list is
//! compared to the locally-configured set (order-insensitive,
//! scheme/host-canonicalized via [`dedup_key`]) by [`list_relay_healthy`]; a
//! mismatch marks that relay unhealthy so the on-relay list converges to what
//! the user configured. A relay that returns no list at all is unhealthy too.
//!
//! # Targeted republish
//!
//! Every RESPONDING relay not proven to serve the current list is a republish
//! target: missing, drifted, or one that took the `REQ` and never ended its
//! answer, so nothing it said proves what it holds. Non-responders (no
//! handshake) are NEVER targeted (you cannot write to an unreachable relay,
//! and a blind full-fan-out on a flapping relay is a per-tick write storm).
//! Healthy responders are skipped (a NIP-33 same-`d`
//! re-assert to a healthy relay would be harmless but wasteful). This is
//! strictly more precise than a full re-fan-out, gives an honest
//! `relays_healed` count, and reduces write/correlation surface (PSI-8).
//!
//! # Reset notice first
//!
//! After the MDK v0.10.4 storage reset returned the relay-list publishing
//! choices to their defaults, no relay list (or `KeyPackage`) is published until
//! the user has seen the reset notice ([`RelayListSnapshot::reset_acknowledged`], read from
//! [`crate::storage_reset`]), so an opt-out they chose before the reset can be
//! restored before any list leaves the device.
//!
//! # Privacy toggle
//!
//! When the user has opted OUT of publishing a category
//! ([`RelayListSnapshot::publish_enabled`] is `false`), maintenance is a no-op
//! — it NEVER publishes a suppressed list. Un-publishing an already-published
//! list is a separate, user-initiated flow (`build_unpublish_relay_list`);
//! maintenance only ever *re-asserts* a list the user chose to publish.
//!
//! # Own relays and the lookup relays (owner-directed 2026-11-12)
//!
//! The probe (read) and the republish (write) target the user's OWN configured
//! relays for the category AND the discovery (lookup) relays
//! ([`crate::relay::discovery::discovery_relays`]), as White Noise and MDK do:
//! an inviter that knows only a bare pubkey looks the lists up there
//! (`transports/nostr.md`: relay lists go "through metadata lookup paths where
//! intended inviters can retrieve it"). The CONTENT is always the configured
//! list, so a lookup relay learns exactly what an own relay does — any private
//! relay the user configured included, the cost the owner accepted. A
//! `KeyPackage` (kind 30443) never goes to a lookup relay this way, and no
//! default relay is ever unioned in. Only an own relay can confirm the account
//! reachable ([`own_list_confirmed`]): a lookup relay keeps a copy, it is not
//! where the user said their lists live.
//!
//! [`RelayManager`]: crate::relay::RelayManager
//! [`RelayManager::fetch_events_per_relay`]: crate::relay::RelayManager::fetch_events_per_relay
//! [`dedup_key`]: crate::relay::publishers::dedup_key

/// One RESPONDING relay's verdict for a relay-list category (FFI-built).
///
/// `relay_url` is an own or a lookup relay URL — callers MUST NOT log this
/// struct, and it MUST NEVER enter a maintenance OUTCOME (only integer counts
/// cross the FFI). Non-responders are NOT represented here: they are neither a
/// heal target nor "unhealthy" (you cannot write to an unreachable relay), so
/// excluding them at snapshot-build time makes "never target a non-responder" a
/// STRUCTURAL invariant rather than a defensive check.
#[derive(Clone, PartialEq, Eq)]
pub struct RelayListPerRelay {
    /// The relay URL this verdict is for. MUST NOT be logged / put in an
    /// outcome.
    pub relay_url: String,
    /// Whether this is one of the user's own relays for the category, rather
    /// than a lookup relay only.
    pub own: bool,
    /// Whether this relay serves a current (newest), non-drifted list that
    /// matches the configured relay set. `false` when the list is absent,
    /// stale, enumerates a different set, or the relay never ended its answer.
    pub healthy: bool,
}

/// What the FFI's per-relay network probe found on the user's own and the
/// lookup relays for one relay-list category, plus the local configuration
/// inputs.
///
/// `responders` carries RESPONDING relays only. `publish_enabled` +
/// `configured_relays` carry no secret material, MLS group ids, or hex, but
/// `responders`/`configured_relays` DO carry relay URLs — so it has no `Debug`;
/// only the OUTCOME (integer counts) crosses the FFI.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct RelayListSnapshot {
    /// Whether the storage-reset notice has been acknowledged
    /// ([`crate::storage_reset::storage_reset_acknowledged`]). While it has
    /// not, maintenance never publishes.
    pub reset_acknowledged: bool,
    /// Whether the user has opted IN to publishing this category (the privacy
    /// toggle). When `false`, maintenance is always a no-op.
    pub publish_enabled: bool,
    /// Per-relay verdicts for RESPONDING relays only. Empty means every target
    /// was unreachable this tick (or none configured).
    pub responders: Vec<RelayListPerRelay>,
    /// The user's currently-configured relays for this category (the republish
    /// content + drift baseline, already dedup'd by the caller).
    pub configured_relays: Vec<String>,
}

/// The maintenance decision for one relay-list category tick.
///
/// Every variant but [`Republish`](Self::Republish) is payload-free; that one
/// carries relay URLs, so a
/// `RelayListDecision` MUST NOT be logged (only the presence-only OUTCOME
/// crosses the FFI).
#[derive(Clone, PartialEq, Eq)]
pub enum RelayListDecision {
    /// The storage-reset notice has not been acknowledged yet.
    AwaitingResetAcknowledgement,
    /// Publishing is suppressed by the privacy toggle.
    Suppressed,
    /// The category has no relay configured, so there is no list to publish.
    NothingConfigured,
    /// Every responding relay already serves a current, non-drifted list (or no
    /// relay responded this tick) — do nothing.
    NoOp,
    /// Republish the (full configured) list to exactly these responding +
    /// unhealthy relays. Always non-empty.
    Republish {
        /// The responding, unhealthy relay URLs to (re)publish to.
        targets: Vec<String>,
    },
}

/// The relays render only as a bucketed count (Rule 15).
impl std::fmt::Debug for RelayListDecision {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AwaitingResetAcknowledgement => f.write_str("AwaitingResetAcknowledgement"),
            Self::Suppressed => f.write_str("Suppressed"),
            Self::NothingConfigured => f.write_str("NothingConfigured"),
            Self::NoOp => f.write_str("NoOp"),
            Self::Republish { targets } => f
                .debug_struct("Republish")
                .field("targets", &crate::log_alias::bucket(targets.len()))
                .finish(),
        }
    }
}

/// Decides the relay-list maintenance action for one category this tick (PURE).
///
/// Ordering of the branches:
///
/// 0. **Reset notice not yet acknowledged** ⇒
///    [`RelayListDecision::AwaitingResetAcknowledgement`], before anything else:
///    the toggle it would read is the post-reset default, not the user's choice.
/// 1. **Toggle OFF** ⇒ [`RelayListDecision::Suppressed`]. We never publish a
///    list the user opted out of, and we never *unpublish* here (that is a
///    separate user-initiated flow).
/// 2. **Nothing configured** ⇒ [`RelayListDecision::NothingConfigured`]: an
///    empty list is no list, and a lookup relay alone is not where the user's
///    lists live. The FFI seeds an install that was never seeded before it
///    reads the list, so this is reached only when that seed failed.
/// 3. **No responders** (all transiently unreachable this tick) ⇒
///    [`RelayListDecision::NoOp`] (fail-closed; retry next tick — never a blind
///    republish we cannot even confirm is needed).
/// 4. **≥1 responding unhealthy relay** ⇒ [`RelayListDecision::Republish`] to
///    exactly those relays (missing, drifted, or not proven either way).
/// 5. **Every responder healthy** ⇒ [`RelayListDecision::NoOp`].
#[must_use]
pub fn decide_relay_list(snapshot: &RelayListSnapshot) -> RelayListDecision {
    if !snapshot.reset_acknowledged {
        return RelayListDecision::AwaitingResetAcknowledgement;
    }
    if !snapshot.publish_enabled {
        return RelayListDecision::Suppressed;
    }
    if snapshot.configured_relays.is_empty() {
        return RelayListDecision::NothingConfigured;
    }
    // Fail-closed: no responders (all transiently unreachable) ⇒ NoOp, retry
    // next tick. We never blind-republish when we could not confirm a drop.
    if snapshot.responders.is_empty() {
        return RelayListDecision::NoOp;
    }
    let targets: Vec<String> = snapshot
        .responders
        .iter()
        .filter(|r| !r.healthy)
        .map(|r| r.relay_url.clone())
        .collect();
    if targets.is_empty() {
        RelayListDecision::NoOp
    } else {
        RelayListDecision::Republish { targets }
    }
}

/// Whether, after a tick, one of the user's OWN relays serves a current list.
///
/// PURE: an own responder that was already healthy, or an own relay among
/// `acknowledged_by`, the relays that OK-acked this tick's republish. A
/// lookup relay never counts.
#[must_use]
pub fn own_list_confirmed(snapshot: &RelayListSnapshot, acknowledged_by: &[String]) -> bool {
    let acked: std::collections::BTreeSet<Option<String>> =
        acknowledged_by.iter().map(|url| relay_key(url)).collect();
    snapshot
        .responders
        .iter()
        .filter(|r| r.own)
        .any(|r| r.healthy || acked.contains(&relay_key(&r.relay_url)))
}

/// The one spelling two URLs for the same relay share: the pool names an
/// acknowledging relay by its parsed URL, not as the list spelled it.
fn relay_key(url: &str) -> Option<String> {
    nostr::prelude::RelayUrl::parse(url)
        .ok()
        .map(|parsed| crate::relay::url_norm::canonicalize(parsed.as_str()))
}

/// Returns whether one responding relay's on-relay list is CURRENT (PURE).
///
/// `healthy` ⇔ the relay's newest list `relay`-tag set equals the configured
/// set (order-insensitive, scheme/host-canonicalized via [`dedup_key`]). An
/// absent on-relay list ⇒ pass an empty `on_relay_relays` ⇒ `false`. The FFI
/// calls this once per responding relay to compute
/// [`RelayListPerRelay::healthy`].
///
/// [`dedup_key`]: crate::relay::publishers::dedup_key
#[must_use]
pub fn list_relay_healthy(on_relay_relays: &[String], configured_relays: &[String]) -> bool {
    canonical_set(on_relay_relays) == canonical_set(configured_relays)
}

/// Canonicalizes a relay-URL list into an order-insensitive set of dedup keys.
///
/// Reuses [`dedup_key`][crate::relay::publishers] semantics (lowercase scheme +
/// host, path/query/fragment preserved) so "the same relay" means the same
/// thing here as in the publish-target dedup.
fn canonical_set(urls: &[String]) -> std::collections::BTreeSet<String> {
    urls.iter()
        .map(|u| crate::relay::publishers::dedup_key(u))
        .collect()
}

/// The terminal action a relay-list maintenance tick carried out, per category.
///
/// Fieldless (Copy) and payload-free — no urls, hex, or group ids — so its
/// derived `Debug` cannot leak (Security Rule 4/6).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RelayListAction {
    /// Publishing is suppressed by the privacy toggle.
    #[default]
    Suppressed,
    /// Every responding relay was already current — no change.
    AlreadyCurrent,
    /// The list was (re)published and at least one relay acknowledged it.
    Republished,
    /// Nothing was published: the storage-reset notice has not been
    /// acknowledged yet.
    AwaitingResetAcknowledgement,
    /// The category has no relay configured (its seed failed), so there is
    /// no list to publish.
    NothingConfigured,
    /// A republish was needed and no relay acknowledged one: none accepted
    /// it, or it could not be built. Either way a retry may succeed, which no
    /// other action says.
    Unacknowledged,
    /// Nothing was published: the app was not in front of its user, and the
    /// call may send nothing away from it.
    AwaitingForeground,
}

/// Presence-only tally of a relay-list maintenance tick, per category (one for
/// inbox 10050, one for `KeyPackage`-discovery 10002).
///
/// Every field is an enum or a count — no urls, hex, or group ids. No `Debug`:
/// the counts are exact relay counts (Rule 15). This is the per-category shape
/// the FFI folds into
/// [`RelayListMaintenanceOutcomeFfi`][crate::relay::maintenance].
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct RelayListCategoryOutcome {
    /// What the tick did for this category.
    pub action: RelayListAction,
    /// Responding relays probed this tick, own and lookup (non-responders
    /// excluded).
    pub responders_probed: usize,
    /// Responding + unhealthy relays this tick was (re)published to.
    pub relays_healed: usize,
    /// Relay probes/publishes that errored (tallied, never fatal).
    pub relay_errors: usize,
    /// Whether one of the user's OWN relays serves a current list after this
    /// tick ([`own_list_confirmed`]).
    pub own_confirmed: bool,
    /// When no relay took the list this tick: what the refusals said about
    /// this device's clock.
    pub clock_rejected: Option<crate::relay::clock_skew::DeviceClockComplaint>,
}

impl RelayListCategoryOutcome {
    /// Builds the outcome for a decision that resolved to no publish
    /// (suppressed, or every responder already current).
    #[must_use]
    pub const fn no_publish(action: RelayListAction) -> Self {
        Self {
            action,
            responders_probed: 0,
            relays_healed: 0,
            relay_errors: 0,
            own_confirmed: false,
            clock_rejected: None,
        }
    }
}

/// Presence-only tally of a full relay-list maintenance tick (both categories).
///
/// Only nested enums and counts; no `Debug`, as for
/// [`RelayListCategoryOutcome`].
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct RelayListMaintenanceOutcome {
    /// The inbox (kind 10050) category outcome.
    pub inbox: RelayListCategoryOutcome,
    /// The `KeyPackage`-discovery (kind 10002) category outcome.
    pub key_package: RelayListCategoryOutcome,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relay_list_decision_debug_redacts_the_relays() {
        let relay = "wss://canary-7f3a.example/x";
        let decision = RelayListDecision::Republish {
            targets: vec![relay.to_owned()],
        };
        assert!(format!("{decision:?}").contains("targets: \"1\""));
        crate::assert_debug_redacted!(
            decision,
            "RelayListDecision",
            marker = "Republish",
            &[relay, "canary-7f3a.example"]
        );
    }

    fn per(url: &str, healthy: bool) -> RelayListPerRelay {
        RelayListPerRelay {
            relay_url: url.to_owned(),
            own: true,
            healthy,
        }
    }

    fn lookup(url: &str, healthy: bool) -> RelayListPerRelay {
        RelayListPerRelay {
            own: false,
            ..per(url, healthy)
        }
    }

    fn snap(
        publish_enabled: bool,
        responders: Vec<RelayListPerRelay>,
        configured: &[&str],
    ) -> RelayListSnapshot {
        RelayListSnapshot {
            reset_acknowledged: true,
            publish_enabled,
            responders,
            configured_relays: configured.iter().map(|s| (*s).to_owned()).collect(),
        }
    }

    #[test]
    fn nothing_is_published_before_the_reset_notice_is_acknowledged() {
        // Every other input says "republish": a missing list on a responding
        // relay, publishing enabled. Only the unacknowledged reset stands in
        // the way, and it must win — the toggle is the post-reset default, not
        // a choice the user has had the chance to make.
        let mut s = snap(
            true,
            vec![per("wss://a.example", false)],
            &["wss://a.example"],
        );
        assert!(matches!(
            decide_relay_list(&s),
            RelayListDecision::Republish { .. }
        ));
        s.reset_acknowledged = false;
        assert_eq!(
            decide_relay_list(&s),
            RelayListDecision::AwaitingResetAcknowledgement
        );
    }

    // ---- Test 1: all responders healthy ⇒ NoOp ----------------------------

    #[test]
    fn all_responders_healthy_is_noop() {
        let s = snap(
            true,
            vec![
                per("wss://a.example.com", true),
                per("wss://b.example.com", true),
            ],
            &["wss://a.example.com", "wss://b.example.com"],
        );
        assert_eq!(decide_relay_list(&s), RelayListDecision::NoOp);
    }

    // ---- Test 2: headline partial-drop ⇒ Republish{[unhealthy]} ------------

    #[test]
    fn one_healthy_one_unhealthy_republishes_to_unhealthy_only() {
        let s = snap(
            true,
            vec![
                per("wss://healthy.example.com", true),
                per("wss://dropped.example.com", false),
            ],
            &["wss://healthy.example.com", "wss://dropped.example.com"],
        );
        assert_eq!(
            decide_relay_list(&s),
            RelayListDecision::Republish {
                targets: vec!["wss://dropped.example.com".to_owned()],
            }
        );
    }

    // ---- Test 3: one current + one absent ⇒ Republish to absent only ------

    #[test]
    fn one_current_one_absent_republishes_to_absent_only() {
        // "Absent" is modeled by the FFI as an unhealthy responder (empty
        // on-relay list ⇒ list_relay_healthy == false).
        let s = snap(
            true,
            vec![
                per("wss://has-list.example.com", true),
                per("wss://absent.example.com", false),
            ],
            &["wss://has-list.example.com", "wss://absent.example.com"],
        );
        assert_eq!(
            decide_relay_list(&s),
            RelayListDecision::Republish {
                targets: vec!["wss://absent.example.com".to_owned()],
            }
        );
    }

    // ---- Test 4: all unhealthy ⇒ targets = all responders -----------------

    #[test]
    fn all_unhealthy_targets_all_responders() {
        let s = snap(
            true,
            vec![
                per("wss://a.example.com", false),
                per("wss://b.example.com", false),
            ],
            &["wss://a.example.com", "wss://b.example.com"],
        );
        assert_eq!(
            decide_relay_list(&s),
            RelayListDecision::Republish {
                targets: vec![
                    "wss://a.example.com".to_owned(),
                    "wss://b.example.com".to_owned(),
                ],
            }
        );
    }

    // ---- Test 5: empty responders ⇒ NoOp (fail-closed) --------------------

    #[test]
    fn empty_responders_is_noop_fail_closed() {
        // All relays transiently unreachable this tick: we cannot confirm any
        // drop, so we NoOp and retry next tick rather than blind-republish.
        let s = snap(true, vec![], &["wss://own.example.com"]);
        assert_eq!(decide_relay_list(&s), RelayListDecision::NoOp);
    }

    // ---- Test 6: suppression gates (retain existing) ----------------------

    #[test]
    fn toggle_off_is_suppressed_even_when_unhealthy() {
        let s = snap(
            false,
            vec![per("wss://own.example.com", false)],
            &["wss://own.example.com"],
        );
        assert_eq!(decide_relay_list(&s), RelayListDecision::Suppressed);
    }

    #[test]
    fn no_configured_relays_is_nothing_configured_not_suppressed() {
        // An empty list is no list — and a lookup relay that answered is not
        // where the user's lists live. Told apart from the opt-out, whose
        // remedy is the user's choice, not a relay to add.
        let s = snap(true, vec![lookup("wss://index.example.com", false)], &[]);
        assert_eq!(decide_relay_list(&s), RelayListDecision::NothingConfigured);
        assert_eq!(
            decide_relay_list(&snap(false, vec![], &[])),
            RelayListDecision::Suppressed
        );
    }

    #[test]
    fn a_lookup_relay_missing_the_list_is_healed_like_an_own_one() {
        let s = snap(
            true,
            vec![
                per("wss://own.example.com", true),
                lookup("wss://index.example.com", false),
            ],
            &["wss://own.example.com"],
        );
        assert_eq!(
            decide_relay_list(&s),
            RelayListDecision::Republish {
                targets: vec!["wss://index.example.com".to_owned()],
            }
        );
    }

    #[test]
    fn only_an_own_relay_confirms_the_list() {
        let configured = ["wss://own.example.com"];
        let healthy = snap(true, vec![per("wss://own.example.com", true)], &configured);
        assert!(own_list_confirmed(&healthy, &[]));
        // A healthy lookup relay never confirms, nor does its acknowledgement.
        let lookup_only = snap(
            true,
            vec![
                per("wss://own.example.com", false),
                lookup("wss://index.example.com", true),
            ],
            &configured,
        );
        assert!(!own_list_confirmed(&lookup_only, &[]));
        assert!(!own_list_confirmed(
            &lookup_only,
            &["wss://index.example.com".to_owned()]
        ));
        // An own relay's acknowledgement does, however the pool spells it.
        assert!(own_list_confirmed(
            &lookup_only,
            &["wss://OWN.example.com/".to_owned()]
        ));
        assert!(!own_list_confirmed(&snap(true, vec![], &configured), &[]));
    }

    // ---- Test 7: targets contain ONLY unhealthy responders, in order ------

    #[test]
    fn targets_are_exactly_the_unhealthy_responders_in_order() {
        let s = snap(
            true,
            vec![
                per("wss://a.example.com", false),
                per("wss://b.example.com", true),
                per("wss://c.example.com", false),
            ],
            &[
                "wss://a.example.com",
                "wss://b.example.com",
                "wss://c.example.com",
            ],
        );
        let RelayListDecision::Republish { targets } = decide_relay_list(&s) else {
            panic!("expected Republish");
        };
        // Exactly the unhealthy URLs, healthy excluded, iteration order kept.
        assert_eq!(
            targets,
            vec![
                "wss://a.example.com".to_owned(),
                "wss://c.example.com".to_owned()
            ]
        );
        // No healthy relay leaked in.
        assert!(!targets.iter().any(|t| t == "wss://b.example.com"));
    }

    // ---- Test 8: list_relay_healthy semantics -----------------------------

    #[test]
    fn list_relay_healthy_is_order_and_scheme_host_canonical() {
        // Same set, different order + case ⇒ healthy.
        assert!(list_relay_healthy(
            &[
                "WSS://B.Example.com".to_owned(),
                "wss://a.example.com".to_owned()
            ],
            &[
                "wss://a.example.com".to_owned(),
                "wss://b.example.com".to_owned()
            ],
        ));
    }

    #[test]
    fn list_relay_healthy_added_relay_is_unhealthy() {
        assert!(!list_relay_healthy(
            &["wss://a.example.com".to_owned()],
            &[
                "wss://a.example.com".to_owned(),
                "wss://b.example.com".to_owned()
            ],
        ));
    }

    #[test]
    fn list_relay_healthy_removed_relay_is_unhealthy() {
        assert!(!list_relay_healthy(
            &[
                "wss://a.example.com".to_owned(),
                "wss://b.example.com".to_owned()
            ],
            &["wss://a.example.com".to_owned()],
        ));
    }

    #[test]
    fn list_relay_healthy_empty_on_relay_is_unhealthy() {
        // Absent list ⇒ empty on-relay set ⇒ never matches a non-empty config.
        assert!(!list_relay_healthy(
            &[],
            &["wss://a.example.com".to_owned()]
        ));
    }

    // ---- Test 9: relays_healed count + leak-free outcome ------------------

    #[test]
    fn relays_healed_equals_targets_len_semantics() {
        // The FFI sets relays_healed = targets.len() on a successful republish;
        // assert the decision produces the target count the FFI will use.
        let s = snap(
            true,
            vec![
                per("wss://a.example.com", false),
                per("wss://b.example.com", false),
                per("wss://c.example.com", true),
            ],
            &[
                "wss://a.example.com",
                "wss://b.example.com",
                "wss://c.example.com",
            ],
        );
        let RelayListDecision::Republish { targets } = decide_relay_list(&s) else {
            panic!("expected Republish");
        };
        assert_eq!(targets.len(), 2);
    }

    #[test]
    fn category_outcome_no_publish_zeroes_new_counts() {
        let o = RelayListCategoryOutcome::no_publish(RelayListAction::AlreadyCurrent);
        assert_eq!(o.action, RelayListAction::AlreadyCurrent);
        assert_eq!(o.responders_probed, 0);
        assert_eq!(o.relays_healed, 0);
        assert_eq!(o.relay_errors, 0);
        assert!(!o.own_confirmed);
    }
}
