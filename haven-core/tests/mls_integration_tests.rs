//! Integration tests for the MLS module's surface:
//!
//! - what a session answers for a group it does not hold;
//! - `MlsGroupContext` over an `Arc<SessionHost>`;
//! - `StorageConfig` path derivation;
//! - `LocationGroupConfig` / `LocationMessageResult` shapes;
//! - the eviction of a member who proposed its own removal.

mod helpers;

use std::env;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use haven_core::nostr::mls::storage::StorageConfig;
use haven_core::nostr::mls::types::{
    GroupId, LocationGroupConfig, LocationMessageResult, SendIntent,
};
use haven_core::nostr::mls::{GroupIdExt as _, MlsGroupContext, SessionHost};
use nostr_sdk::prelude::Client;

// Atomic counter for unique test directories
static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

fn unique_temp_dir(prefix: &str) -> PathBuf {
    let id = TEST_COUNTER.fetch_add(1, Ordering::SeqCst);
    env::temp_dir().join(format!(
        "haven_mls_integ_{}_{}_{}",
        prefix,
        std::process::id(),
        id
    ))
}

fn cleanup_dir(dir: &PathBuf) {
    let _ = std::fs::remove_dir_all(dir);
}

/// A session that holds no group. Its client has no relay: it sends nothing.
fn new_session(prefix: &str) -> (SessionHost, PathBuf) {
    let dir = unique_temp_dir(prefix);
    let keys = nostr::prelude::Keys::generate();
    let session = SessionHost::open_unencrypted(&dir, &keys, Client::default())
        .unwrap_or_else(|_| panic!("the session opens"));
    (session, dir)
}

// ============================================================================
// A group the session does not hold
// ============================================================================

mod session_manager_tests {
    use super::*;

    #[test]
    fn manager_find_group_returns_none_for_nonexistent() {
        let (session, dir) = new_session("find_group_none");
        let fake = GroupId::from_slice(&[1, 2, 3, 4, 5]);
        assert!(
            session
                .read_groups(|groups| groups.find_group(&fake))
                .is_none(),
            "unknown group must map to None"
        );
        cleanup_dir(&dir);
    }

    #[test]
    fn manager_members_fails_for_nonexistent_group() {
        let (session, dir) = new_session("members_fail");
        let fake = GroupId::from_slice(&[1, 2, 3, 4, 5]);
        assert!(session
            .read_groups(|groups| groups.member_pubkeys(&fake))
            .is_err());
        cleanup_dir(&dir);
    }

    #[tokio::test]
    async fn manager_leave_group_fails_for_nonexistent_group() {
        let (session, dir) = new_session("leave_fail");
        let fake = GroupId::from_slice(&[1, 2, 3, 4, 5]);
        let mut drive = session.drive().await.expect("a hold");
        let left = drive
            .send_host_change(SendIntent::Leave { group_id: fake })
            .await;
        drop(drive);
        assert!(
            matches!(left, Ok(Err(_))),
            "the engine must refuse the leave of a group it does not hold"
        );
        cleanup_dir(&dir);
    }

    #[test]
    fn manager_epoch_fails_for_nonexistent_group() {
        let (session, dir) = new_session("epoch_fail");
        let fake = GroupId::from_slice(&[9, 9, 9]);
        assert!(session.read_groups(|groups| groups.epoch(&fake)).is_err());
        cleanup_dir(&dir);
    }
}

// ============================================================================
// MlsGroupContext Tests
// ============================================================================

mod mls_group_context_tests {
    use super::*;

    fn ctx(prefix: &str, nostr_hex: &str, gid: &[u8]) -> (MlsGroupContext, PathBuf) {
        let (manager, dir) = new_session(prefix);
        let group_id = GroupId::from_slice(gid);
        (
            MlsGroupContext::new(Arc::new(manager), group_id, nostr_hex),
            dir,
        )
    }

    #[test]
    fn context_creation() {
        let (c, dir) = ctx("ctx_creation", "nostr-group-hex", &[1, 2, 3, 4]);
        assert_eq!(c.nostr_group_id(), "nostr-group-hex");
        cleanup_dir(&dir);
    }

    #[test]
    fn context_epoch_fails_for_nonexistent_group_without_leaking_mls_id() {
        let gid = [99u8; 32];
        let mls_hex = hex::encode(gid);
        let (manager, dir) = new_session("ctx_epoch_fail");
        let context = MlsGroupContext::new(Arc::new(manager), GroupId::from_slice(&gid), "test");

        let err = context.epoch().expect_err("missing group must error");
        assert!(
            !err.to_string().contains(&mls_hex),
            "the real MLS group id must never appear in the surfaced error"
        );
        cleanup_dir(&dir);
    }

    #[test]
    fn context_validate_epoch_fails_for_nonexistent_group() {
        let (c, dir) = ctx("ctx_validate_epoch", "test", &[99, 99]);
        assert!(c.validate_epoch(1).is_err());
        cleanup_dir(&dir);
    }

    #[test]
    fn context_debug_output_redacts_both_group_ids() {
        let group_hex = "a".repeat(64);
        let (c, dir) = ctx("ctx_debug", &group_hex, &[1, 2, 3]);
        let debug_output = format!("{c:?}");
        assert!(debug_output.contains("MlsGroupContext"));
        assert!(debug_output.contains("<redacted>"));
        assert!(
            !debug_output.contains("010203"),
            "MLS group id must not appear"
        );
        // Security Rule 15: the `nostr_group_id` is the `#h` every relay serving
        // this circle sees, so it renders as a per-process alias handle.
        assert!(
            debug_output.contains("circle#") && !debug_output.contains(&group_hex),
            "the nostr_group_id must render as an alias handle: {debug_output}"
        );
        cleanup_dir(&dir);
    }

    #[test]
    fn context_with_empty_and_unicode_nostr_group_id() {
        let (c1, d1) = ctx("ctx_empty", "", &[1, 2, 3]);
        assert_eq!(c1.nostr_group_id(), "");
        cleanup_dir(&d1);

        let (c2, d2) = ctx("ctx_unicode", "groupe-familial-français", &[1, 2, 3]);
        assert_eq!(c2.nostr_group_id(), "groupe-familial-français");
        cleanup_dir(&d2);
    }
}

// ============================================================================
// StorageConfig Tests (path derivation → session-v2.sqlite)
// ============================================================================

mod storage_config_tests {
    use super::*;

    #[test]
    fn storage_config_database_path_is_session_v2_sqlite() {
        let config = StorageConfig::new("/some/path");
        assert_eq!(
            config.database_path(),
            PathBuf::from("/some/path/session-v2.sqlite")
        );
    }

    #[test]
    fn storage_config_relative_path() {
        let config = StorageConfig::new("relative/path");
        assert_eq!(config.data_dir, PathBuf::from("relative/path"));
        assert_eq!(
            config.database_path(),
            PathBuf::from("relative/path/session-v2.sqlite")
        );
    }

    #[test]
    fn storage_config_empty_path() {
        let config = StorageConfig::new("");
        assert_eq!(config.data_dir, PathBuf::from(""));
        assert_eq!(config.database_path(), PathBuf::from("session-v2.sqlite"));
    }

    #[test]
    fn storage_config_debug_impl_and_clone() {
        let config = StorageConfig::new("/test/path");
        let debug_str = format!("{config:?}");
        assert!(debug_str.contains("StorageConfig"));
        assert!(debug_str.contains("/test/path"));
        let cloned = config.clone();
        assert_eq!(config.data_dir, cloned.data_dir);
    }

    #[test]
    fn in_memory_storage_opens() {
        StorageConfig::in_memory_storage().expect("in-memory storage should open");
    }
}

// ============================================================================
// LocationGroupConfig Tests
// ============================================================================

mod location_group_config_tests {
    use super::*;

    #[test]
    fn config_empty_name() {
        let config = LocationGroupConfig::new("");
        assert_eq!(config.name, "");
        assert!(config.description.is_empty());
        assert!(config.relays.is_empty());
        assert!(config.admins.is_empty());
    }

    #[test]
    fn config_unicode_name() {
        let config =
            LocationGroupConfig::new("Familie Schmidt").with_description("Deutsche Familie");
        assert_eq!(config.name, "Familie Schmidt");
        assert_eq!(config.description, "Deutsche Familie");
    }

    #[test]
    fn config_multiple_admins() {
        let config = LocationGroupConfig::new("Test")
            .with_admin("pubkey1")
            .with_admin("pubkey2")
            .with_admin("pubkey3");
        assert_eq!(config.admins.len(), 3);
        assert_eq!(config.admins[0], "pubkey1");
        assert_eq!(config.admins[2], "pubkey3");
    }

    #[test]
    fn config_with_relays_from_iter_and_empty() {
        let relays = ["wss://r1.com", "wss://r2.com", "wss://r3.com"];
        assert_eq!(
            LocationGroupConfig::new("Test")
                .with_relays(relays)
                .relays
                .len(),
            3
        );
        let empty: Vec<String> = vec![];
        assert!(LocationGroupConfig::new("Test")
            .with_relays(empty)
            .relays
            .is_empty());
    }

    #[test]
    fn config_clone_keeps_every_field() {
        let config = LocationGroupConfig::new("Test Group")
            .with_description("A test")
            .with_relay("wss://relay.example.com")
            .with_admin("admin123");
        let cloned = config.clone();
        assert_eq!(config.name, cloned.name);
        assert_eq!(config.description, cloned.description);
        assert_eq!(config.relays, cloned.relays);
        assert_eq!(config.admins, cloned.admins);
    }
}

// ============================================================================
// LocationMessageResult Tests
// ============================================================================

mod location_message_result_tests {
    use super::*;

    #[test]
    fn location_result_debug_location_variant_redacts() {
        let result = LocationMessageResult::Location {
            sender_pubkey: "abc123".to_string(),
            content: r#"{"latitude":37.7}"#.to_string(),
            group_id: GroupId::from_slice(&[1, 2, 3]),
            epoch: 4,
        };
        let debug_str = format!("{result:?}");
        assert!(debug_str.contains("Location"));
        assert!(
            !debug_str.contains("abc123"),
            "sender_pubkey must be redacted"
        );
        assert!(!debug_str.contains("latitude"), "content must be redacted");
        assert!(debug_str.contains("<redacted>"));
        // Security Rule 15: an absolute epoch tells one circle's history apart
        // from another's, so it is redacted with the rest.
        assert!(
            !debug_str.contains('4'),
            "the epoch must not render: {debug_str}"
        );
    }

    #[test]
    fn location_result_debug_group_update_and_joined_and_invalidated_and_unrecoverable() {
        let g = GroupId::from_slice(&[4, 5, 6]);
        for (r, label) in [
            (
                LocationMessageResult::GroupUpdate {
                    group_id: g.clone(),
                },
                "GroupUpdate",
            ),
            (
                LocationMessageResult::Joined {
                    group_id: g.clone(),
                },
                "Joined",
            ),
            (
                LocationMessageResult::Invalidated {
                    group_id: g.clone(),
                },
                "Invalidated",
            ),
            (
                LocationMessageResult::Unrecoverable { group_id: g },
                "Unrecoverable",
            ),
        ] {
            let debug_str = format!("{r:?}");
            assert!(
                debug_str.contains(label),
                "Debug must name the {label} variant"
            );
            assert!(
                debug_str.contains("<redacted>"),
                "group_id must be redacted"
            );
        }
    }
}

// ============================================================================
// Production Storage Tests (require system keyring)
// ============================================================================

mod production_storage_tests {
    use super::*;
    use haven_core::circle::CircleManager;

    #[test]
    #[ignore = "requires system keyring - run with --ignored flag"]
    fn storage_encrypted_opens_successfully() {
        let dir = unique_temp_dir("prod_storage_encrypted");
        std::fs::create_dir_all(&dir).unwrap();
        let config = StorageConfig::new(&dir);
        assert!(
            config.open_encrypted_storage().is_ok(),
            "encrypted storage should open with a keyring"
        );
        cleanup_dir(&dir);
    }

    #[test]
    #[ignore = "requires system keyring - run with --ignored flag"]
    fn session_manager_encrypted_creates_successfully() {
        let dir = unique_temp_dir("prod_manager_encrypted");
        let keys = nostr::prelude::Keys::generate();
        assert!(
            SessionHost::open_keyed_for_test(&dir, &keys, Client::default()).is_ok(),
            "the session should open with a keyring"
        );
        cleanup_dir(&dir);
    }

    #[tokio::test]
    #[ignore = "requires system keyring - run with --ignored flag"]
    async fn circle_manager_encrypted_creates_successfully() {
        let dir = unique_temp_dir("prod_circle_encrypted");
        let keys = nostr::prelude::Keys::generate();
        let manager = CircleManager::new(&dir, &keys, None, Arc::default())
            .expect("circle manager with keyring");
        assert!(manager.get_circles().unwrap().is_empty());
        assert!(manager.get_all_contacts().unwrap().is_empty());
        cleanup_dir(&dir);
    }

    /// Production encrypted storage either succeeds (keyring present) or fails
    /// with a descriptive keyring/storage error (keyring absent, e.g. CI).
    #[test]
    fn storage_encrypted_opens_or_reports_keyring_unavailable() {
        let dir = unique_temp_dir("prod_storage_error");
        std::fs::create_dir_all(&dir).unwrap();
        let config = StorageConfig::new(&dir);
        match config.open_encrypted_storage() {
            Ok(_storage) => {}
            Err(e) => {
                let msg = e.to_string().to_lowercase();
                assert!(
                    msg.contains("keyring")
                        || msg.contains("storage")
                        || msg.contains("service")
                        || msg.contains("key"),
                    "missing-keyring failure must be descriptive, got: {e}"
                );
            }
        }
        cleanup_dir(&dir);
    }
}

// ============================================================================
// The eviction of a member who left
// ============================================================================

mod selfremove_eviction_tests {
    use std::time::Duration;

    use super::helpers;
    use haven_core::relay::runtime_transport::DriveMode;
    use haven_core::relay::scripted_relay::ScriptedRelay;
    use helpers::drive::{epoch, group_messages, make_a_departure_due, roster};

    /// A member's `SelfRemove` proposal removes nobody by itself. The
    /// remaining admin commits the eviction once its wait is over and sends
    /// the commit to the circle's relay; the roster and the epoch are read
    /// once the relay has acknowledged it.
    #[tokio::test]
    async fn peer_selfremove_evicts_the_leaver_and_advances_epoch() {
        let relay = ScriptedRelay::start();
        let g = helpers::setup_two_party_group(&[relay.url()]).await;
        let (alice, group) = (&g.alice, &g.group_id);
        let bob_hex = g.bob.pubkey_hex();
        let epoch_before = epoch(alice, group);
        assert!(roster(alice, group).len() == 2, "premise: a circle of two");

        let proposal = g
            .bob
            .circle
            .propose_leave(group)
            .await
            .expect("bob leaves")
            .expect("a first leave in this epoch proposes");
        make_a_departure_due(alice, group, &proposal).await;
        assert!(
            roster(alice, group).contains(&bob_hex) && epoch(alice, group) == epoch_before,
            "the removal must not apply on the bare proposal"
        );
        let before = group_messages(&relay).len();

        // MDK may cut one advance short, so the eviction is given a few.
        for _ in 0..8 {
            let host = alice.host();
            let mut hold = host.receive(DriveMode::Full).await.expect("a hold");
            let advanced = alice
                .circle
                .receive_state()
                .advance(&mut hold, host, group, Duration::from_secs(5))
                .await;
            drop(hold);
            assert!(matches!(advanced, Ok(Ok(_))), "the circle is not advanced");
            if !roster(alice, group).contains(&bob_hex) {
                break;
            }
        }
        assert!(
            roster(alice, group) == [alice.pubkey_hex()],
            "the leaver must be evicted from the admin's roster once its eviction is confirmed"
        );
        assert!(
            epoch(alice, group) > epoch_before,
            "the admin's epoch must advance past the eviction"
        );

        // The commit that evicted bob is the one the circle's relay was sent,
        // naming the circle by its routing id alone (Security Rule 4).
        let sent = group_messages(&relay).split_off(before);
        assert!(sent.len() == 1, "the eviction is one commit on the wire");
        helpers::assert_no_raw_mls_group_id_leak(&sent[0], group.as_slice(), &g.nostr_group_id);
    }
}
