//! How wide a circle can grow before its next Welcome is too large for a relay.
//!
//! A Welcome carries the circle's whole ratchet tree, and its NIP-59 gift wrap
//! grows in NIP-44 padding steps as the roster does. strfry refuses an event
//! larger than its `maxEventSize`, 65 536 bytes by default and in the hermetic
//! `tooling/e2e/strfry.conf`, and nothing in the product shrinks or splits a
//! Welcome: past that size the Add confirms and applies, its Welcome's delivery
//! record retries and goes inert, and the invitee stays on the roster without
//! ever joining (`docs/MDK_UPSTREAM_TRACKER.md`, row T-WELCOME-SIZE-CAP).
//!
//! This pins where that boundary is today, through the product's own path —
//! `CircleManager::create_circle`, then one `Publishing::add_members` per
//! invitee as an admin inviting people makes them, every relay accepting — so
//! a protocol, MDK or padding change that moves it fails here. S29 grows a
//! circle to 50 over real relays; this needs no relay, so it reaches the
//! boundary itself.
//!
//! Rule 15: no size, key or identifier is rendered by any assertion.

use haven_core::circle::{CircleConfig, CircleManager, MemberKeyPackage};
use haven_core::relay::maintenance::build_kp_maintenance_events;
use haven_soak::scenarios::s29_large_circle::RELAY_EVENT_CAP;
use nostr::{JsonUtil as _, Keys};
use tempfile::TempDir;

/// The widest roster whose Welcome still fits under [`RELAY_EVENT_CAP`].
const WIDEST_THAT_FITS: usize = 59;

/// A relay address a circle may name; nothing here dials it.
const GROUP_RELAY: &str = "wss://group.example.com";

/// The key package of an invitee with a store of its own.
async fn invitee() -> MemberKeyPackage {
    let dir = TempDir::new().expect("a store directory");
    let keys = Keys::generate();
    let manager = CircleManager::new_unencrypted(dir.path(), &keys).expect("a store");
    let key_package_event = build_kp_maintenance_events(
        manager.session(),
        &keys,
        &["wss://kp.example.com".to_owned()],
        None,
        None,
    )
    .await
    .expect("a key package")
    .event;
    MemberKeyPackage {
        key_package_event,
        inbox_relays: vec!["wss://inbox.example.com".to_owned()],
        nip65_relays: Vec::new(),
        nip65_write_relays: Vec::new(),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_welcome_fits_a_relay_cap_up_to_59_members_and_not_from_60() {
    let admin_dir = TempDir::new().expect("a store directory");
    let admin_keys = Keys::generate();
    let admin = CircleManager::new_unencrypted(admin_dir.path(), &admin_keys).expect("a store");
    let created = admin
        .create_circle(
            &admin_keys,
            vec![invitee().await],
            &CircleConfig::new("Welcome size").with_relays(vec![GROUP_RELAY.to_owned()]),
        )
        .await
        .expect("the circle is created");
    let group = created.circle.mls_group_id.clone();
    // The founding Welcome is delivered from its record, so each Add below
    // hands out its own Welcome alone.
    admin.land_staged_for_test().await;
    // `sizes[n]` is the wrap of the Welcome that brought the roster to n + 2.
    let mut sizes = vec![created
        .welcome_events
        .first()
        .expect("a founding Welcome")
        .event
        .as_json()
        .len()];
    // Up to the first roster past the boundary, WIDEST_THAT_FITS + 1.
    while sizes.len() < WIDEST_THAT_FITS {
        let (_, welcomes) = admin
            .add_members_for_test(&group, &[invitee().await])
            .await
            .expect("the Add lands");
        let [welcome] = welcomes.as_slice() else {
            panic!("one Add of one member sends one Welcome");
        };
        sizes.push(welcome.as_json().len());
    }

    assert!(
        sizes.windows(2).all(|pair| pair[0] <= pair[1]),
        "a Welcome must never shrink as the roster grows, or the boundary below \
         is not a boundary"
    );
    let welcome_for = |roster: usize| sizes[roster - 2];
    assert!(
        welcome_for(WIDEST_THAT_FITS) <= RELAY_EVENT_CAP
            && welcome_for(WIDEST_THAT_FITS + 1) > RELAY_EVENT_CAP,
        "the widest roster whose Welcome fits a 65 536-byte relay cap is no longer \
         {WIDEST_THAT_FITS}: measure the new boundary, then move WIDEST_THAT_FITS, \
         the T-WELCOME-SIZE-CAP row in docs/MDK_UPSTREAM_TRACKER.md and \
         docs/SOAK_LANE.md's S29 section together"
    );
}
