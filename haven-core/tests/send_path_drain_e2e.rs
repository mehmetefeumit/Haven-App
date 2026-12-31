//! A SEND settles the circle first, and stores what that hands on.
//!
//! Before it seals, a send applies what the circle's convergence window has
//! let through, and a peer's location that arrived ahead of its epoch opens
//! there. The engine hands an opened location on once, so the send that opened
//! it must store it: nothing later would.

mod helpers;

use haven_core::location::LocationMessage;
use haven_core::relay::fanout::LocationSeal;
use haven_core::relay::runtime_transport::DriveMode;
use haven_core::relay::scripted_relay::ScriptedRelay;
use helpers::drive::{
    epoch, group_messages, has_fix, leave_of, make_a_departure_due, reads, sealed_by, stored_fix,
};
use helpers::setup_circle;

const BOBS_PLACE: f64 = 37.77;

/// Bob is an epoch ahead of Alice: he commits Carol's leave, then sends a fix
/// sealed at the new epoch, which Alice cannot open when it arrives. She then
/// takes his commit in, its window ends, and nothing serves it but her own
/// next send.
#[tokio::test(flavor = "multi_thread")]
async fn a_peer_location_replayed_during_a_sends_convergence_settling_is_persisted() {
    let relay = ScriptedRelay::start();
    let fx = setup_circle(3, &[relay.url()]).await;
    let (alice, bob) = (fx.admin(), &fx.members[1]);
    let from = epoch(alice, &fx.group);

    let leave = leave_of(&fx, 2).await;
    make_a_departure_due(bob, &fx.group, &leave).await;
    let _ = bob.circle.drive_foreground(0).await.expect("a drive");
    assert_eq!(epoch(bob, &fx.group), from + 1, "premise: Bob is ahead");
    let commit = group_messages(&relay).pop().expect("Bob's commit");

    let ahead = sealed_by(bob, &fx.group, BOBS_PLACE).await;
    assert!(!reads(alice, &ahead).await, "premise: not opened yet");
    for event in [&leave, &commit] {
        let _ = alice
            .circle
            .ingest_for_test(event)
            .await
            .expect("Alice takes it in");
    }
    alice.clocks.pass_the_window();
    assert_eq!(epoch(alice, &fx.group), from, "premise: nothing applied it");
    assert!(
        !stored_fix(alice, &fx.group, bob, BOBS_PLACE),
        "premise: nothing stored the fix"
    );

    let sent = alice
        .circle
        .seal_location_driven(
            &fx.group,
            &LocationMessage::new(1.0, 2.0),
            DriveMode::Full,
            0,
        )
        .await
        .expect("the seal is asked");

    assert!(matches!(sent.seal, LocationSeal::Sealed { .. }), "not sent");
    assert_eq!(epoch(alice, &fx.group), from + 1, "sealed at the old epoch");
    assert!(
        has_fix(&sent.replayed, bob, BOBS_PLACE),
        "premise: the send opened Bob's fix"
    );
    assert!(
        stored_fix(alice, &fx.group, bob, BOBS_PLACE),
        "the fix the send opened is handed on once, so the send must store it"
    );
}
