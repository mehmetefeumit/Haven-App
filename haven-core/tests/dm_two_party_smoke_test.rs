//! The two-party circle the shared helpers build, end to end.
//!
//! Alice founds a circle with Bob's kind-30443 `KeyPackage`, Bob joins from
//! the gift-wrapped Welcome, a location Alice sends is read by Bob, and an
//! admin's relay changes advance the epoch.

mod helpers;

use haven_core::nostr::mls::types::LocationMessageResult;
use haven_core::relay::scripted_relay::ScriptedRelay;

use helpers::drive::{epoch, has_fix, roster, sealed_by};

#[tokio::test]
async fn two_party_group_setup_joins_bob() {
    let relay = ScriptedRelay::start();
    let g = helpers::setup_two_party_group(&[relay.url()]).await;

    let mut both = vec![g.alice.pubkey_hex(), g.bob.pubkey_hex()];
    both.sort();
    for (member, who) in [(&g.alice, "the founder"), (&g.bob, "the invitee")] {
        let mut members = roster(member, &g.group_id);
        members.sort();
        assert!(members == both, "{who} does not hold the roster of two");
    }
    assert!(
        epoch(&g.alice, &g.group_id) == epoch(&g.bob, &g.group_id),
        "the two stand on different epochs"
    );
}

#[tokio::test]
async fn two_party_location_round_trips_alice_to_bob() {
    let relay = ScriptedRelay::start();
    let g = helpers::setup_two_party_group(&[relay.url()]).await;

    let event = sealed_by(&g.alice, &g.group_id, 51.5).await;
    let read = g
        .bob
        .circle
        .ingest_for_test(&event)
        .await
        .expect("bob takes the location in");

    // One ingest and no wait: a location applies at once, as Alice's alone.
    let senders: Vec<&String> = read
        .iter()
        .filter_map(|result| match result {
            LocationMessageResult::Location { sender_pubkey, .. } => Some(sender_pubkey),
            _ => None,
        })
        .collect();
    assert!(
        senders == [&g.alice.pubkey_hex()] && has_fix(&read, &g.alice, 51.5),
        "bob did not read exactly the one location alice sealed"
    );
}

#[tokio::test]
async fn admin_relay_update_advances_epoch() {
    let relay = ScriptedRelay::start();
    let g = helpers::setup_two_party_group(&[relay.url()]).await;
    let start = epoch(&g.alice, &g.group_id);
    let reached = helpers::advance_epoch_to_at_least(&g.alice, &g.group_id, start + 3, 10).await;
    assert!(
        reached >= start + 3,
        "three relay changes moved less than three epochs"
    );
}
