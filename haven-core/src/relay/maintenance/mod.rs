//! Scheduled resilience maintenance (M8).
//!
//! Periodic, idempotent, fail-soft republish-if-missing safety nets that keep a
//! user reachable on their own relays even when a trigger-based publish was
//! missed (the "damus never sees my `KeyPackage`" reachability class, relay
//! audit #4). Maintenance NEVER authors group commits and never touches MLS
//! epochs — `KeyPackages` are pre-group init material.
//!
//! # Module layout
//!
//! * [`key_package`] — what the user's own relays serve of their kind-30443
//!   `KeyPackage`, classified for MDK's runtime, which owns the package's
//!   lifecycle ([`classify_own_slot`]); the tick's presence-only outcome; and
//!   the validation and ranking of another account's fetched `KeyPackage`s.
//!   Pure; the network read and the runtime's pass are composed at the FFI
//!   boundary.
//! * [`relay_list`] — B1 `RelayListMaintenance` (M8-1): republish-if-missing /
//!   -drifted for the user's kind 10050 (inbox) + 10002 (`KeyPackage`-discovery)
//!   relay lists, on the user's own relays and the lookup relays. Pure decision
//!   only; the network probe + signed publish are composed at the FFI boundary.
//! * [`own_board`] — the own-relay board: per relay and per kind, what each
//!   own relay and lookup relay serves of the user's `KeyPackage` and relay
//!   lists as the two maintenance passes judged it, and what became of what
//!   they sent it, and how each own inbox relay answered a read of the
//!   account's gift wraps, read by the relay settings page as a
//!   network-free snapshot.

pub mod key_package;
pub mod own_board;
pub mod relay_list;

pub use key_package::{
    classify_own_slot, find_adoptable_kp_slot, key_package_from_event, kp_event_d_tag,
    kp_event_is_pre_migration, KpMaintenanceAction, KpMaintenanceOutcome, KIND_MARMOT_KEY_PACKAGE,
};
pub use own_board::{
    names_configured_list, probe_verdict, serves_tracked_package, Coalesced, OfferMode, Offered,
    OwnBoardSnapshot, OwnCell, OwnHold, OwnInboxReadCell, OwnKind, OwnKindSnapshot, OwnPass,
    OwnRelayBoard, OwnRelayCell, Probed,
};
pub use relay_list::{
    decide_relay_list, list_relay_healthy, own_list_confirmed, RelayListAction,
    RelayListCategoryOutcome, RelayListDecision, RelayListMaintenanceOutcome, RelayListPerRelay,
    RelayListSnapshot,
};

pub use crate::nostr::mls::is_conformant_slot_id;
#[cfg(any(test, feature = "test-utils"))]
pub use crate::nostr::mls::{build_kp_maintenance_events, MintedKeyPackage};

/// The device clock, in Unix seconds; `0` before the epoch.
#[must_use]
pub fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    #[test]
    fn now_secs_is_after_the_2020s_epoch() {
        // Unix seconds, not millis or a monotonic counter.
        assert!(super::now_secs() > 1_700_000_000);
    }
}
