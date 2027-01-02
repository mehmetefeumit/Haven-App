//! Which on-relay `KeyPackage` the maintenance tick may treat as this
//! account's own pre-reset package (`kp_event_is_pre_migration`): one carrying
//! the pre-migration (Legacy) account-identity proof, as every package a v0.9.x
//! Haven published does — and never a current one, which another live client
//! may own.

mod helpers;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use haven_core::relay::maintenance::kp_event_is_pre_migration;
use helpers::twin_key_packages::pre_migration;
use helpers::{create_key_package_event, CircleMember};
use nostr::prelude::{Event, EventBuilder, FinalizeEvent as _, Keys, Kind, Tag};

/// A kind-30443 carrying a package whose leaf binds the account with the
/// pre-migration proof extension (0xF2F1), as a v0.9.x engine built it.
fn pre_migration_key_package_event(keys: &Keys) -> Event {
    EventBuilder::new(Kind::Custom(30443), BASE64.encode(pre_migration(keys)))
        .tags([Tag::identifier("a".repeat(64))])
        .finalize(keys)
        .expect("sign")
}

#[tokio::test]
async fn only_a_package_with_the_pre_migration_proof_is_read_as_pre_reset() {
    let device = CircleMember::new();
    assert!(
        kp_event_is_pre_migration(&pre_migration_key_package_event(&device.keys)),
        "a v0.9.x package is this account's pre-reset self"
    );

    let current = create_key_package_event(
        device.host(),
        &device.keys,
        &["wss://relay.test.com".to_string()],
    )
    .await;
    assert!(
        !kp_event_is_pre_migration(&current),
        "a current package may be another live client's, and is never taken over"
    );

    let mut garbled = current;
    garbled.content = "not a key package".to_string();
    assert!(!kp_event_is_pre_migration(&garbled));
}
