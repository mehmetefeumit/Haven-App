//! The live plane never puts a departed member's fix on the map.
//!
//! A fix sealed before its sender's removal still decrypts after the removal
//! lands (MDK keeps past epochs for in-flight traffic). The shared persist site
//! refuses to store it — the sender is off the circle's roster — and the plane
//! that routes per event must refuse to route it by the same decision, or the
//! map shows someone the user just removed.

mod helpers;

use std::sync::Arc;

use haven_core::nostr::mls::types::GroupId;
use haven_core::relay::fanout::EvolutionStatus;
use haven_core::relay::live_sync::{EngineProcessor, EventBus, LiveSyncEvent};
use haven_core::relay::scripted_relay::ScriptedRelay;
use helpers::drive::{has_fix, is_at, ngid, roster, sealed_by, stored_fix};
use helpers::{setup_circle, CircleMember};
use nostr::prelude::Event;

const MEMBER_FIX: f64 = 52.37;
const IN_FLIGHT: f64 = 52.38;
const REMAINING: f64 = 48.85;

/// Whether `rx` has carried a fix `sender` sealed at `latitude`.
fn routed(
    rx: &mut tokio::sync::broadcast::Receiver<LiveSyncEvent>,
    sender: &CircleMember,
    latitude: f64,
) -> bool {
    let mut seen = false;
    while let Ok(event) = rx.try_recv() {
        if let LiveSyncEvent::Location {
            sender_pubkey,
            content,
            ..
        } = event
        {
            seen |= sender_pubkey == sender.pubkey_hex() && is_at(&content, latitude);
        }
    }
    seen
}

/// Alice's circle with Bob and Carol in it and two fixes Bob sealed while a
/// member: one to read before Alice removes him, one still in flight when she
/// does. Carol sealed one at the same epoch, in flight beside it.
struct InFlightFromRemoved {
    alice: CircleMember,
    bob: CircleMember,
    carol: CircleMember,
    group: GroupId,
    member_fix: Event,
    in_flight: Event,
    remaining: Event,
    _relay: ScriptedRelay,
}

async fn a_fix_in_flight_from_a_removed_member() -> InFlightFromRemoved {
    let relay = ScriptedRelay::start();
    let fx = setup_circle(3, &[relay.url()]).await;
    let [alice, bob, carol]: [CircleMember; 3] =
        fx.members.try_into().unwrap_or_else(|_| panic!("three"));
    let group = fx.group;
    InFlightFromRemoved {
        member_fix: sealed_by(&bob, &group, MEMBER_FIX).await,
        in_flight: sealed_by(&bob, &group, IN_FLIGHT).await,
        remaining: sealed_by(&carol, &group, REMAINING).await,
        alice,
        bob,
        carol,
        group,
        _relay: relay,
    }
}

impl InFlightFromRemoved {
    /// Alice removes Bob, and a relay acks it.
    async fn remove_bob(&self) {
        let made = self
            .alice
            .circle
            .remove_members_driven(&self.group, &[self.bob.pubkey_hex()])
            .await
            .expect("alice removes bob");
        assert!(
            made.status == EvolutionStatus::Confirmed
                && !roster(&self.alice, &self.group).contains(&self.bob.pubkey_hex()),
            "premise: bob is removed"
        );
    }

    /// Whether Alice's store holds Bob's in-flight fix.
    fn stores_the_in_flight_fix(&self) -> bool {
        stored_fix(&self.alice, &self.group, &self.bob, IN_FLIGHT)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fix_from_a_member_removed_since_never_reaches_the_bus() {
    let fx = a_fix_in_flight_from_a_removed_member().await;
    let bus = EventBus::new();
    let mut rx = bus.subscribe();
    let processor = EngineProcessor::new(Arc::clone(&fx.alice.circle), bus);
    let routing_id = ngid(&fx.alice, &fx.group);
    let _ = processor
        .process_group_event(&fx.member_fix, &routing_id)
        .await;
    assert!(
        routed(&mut rx, &fx.bob, MEMBER_FIX),
        "anti-vacuity: a member's fix is routed"
    );

    fx.remove_bob().await;
    let _ = processor
        .process_group_event(&fx.in_flight, &routing_id)
        .await;
    assert!(
        !routed(&mut rx, &fx.bob, IN_FLIGHT),
        "a removed member's fix is not shown"
    );
    assert!(!fx.stores_the_in_flight_fix(), "nor stored");

    let _ = processor
        .process_group_event(&fx.remaining, &routing_id)
        .await;
    assert!(
        routed(&mut rx, &fx.carol, REMAINING),
        "anti-vacuity: a fix sealed at the same epoch by a remaining member opens"
    );
}

/// The poll and background planes (`CircleManager::ingest_polled`, which the
/// FGS cycle calls) hand their results across the FFI, where Dart writes them
/// to its own store: a removed member's fix must be in neither the results
/// nor the core's store.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_poll_plane_returns_and_stores_no_fix_from_a_removed_member() {
    let fx = a_fix_in_flight_from_a_removed_member().await;
    let circle = &fx.alice.circle;
    let polled =
        |event: Event| async move { circle.ingest_for_test(&event).await.expect("alice reads") };
    assert!(
        has_fix(&polled(fx.member_fix.clone()).await, &fx.bob, MEMBER_FIX),
        "anti-vacuity: a member's fix is returned"
    );

    fx.remove_bob().await;
    assert!(
        !has_fix(&polled(fx.in_flight.clone()).await, &fx.bob, IN_FLIGHT),
        "a removed member's fix is not handed to the app"
    );
    assert!(!fx.stores_the_in_flight_fix(), "nor stored");

    assert!(
        has_fix(&polled(fx.remaining.clone()).await, &fx.carol, REMAINING),
        "anti-vacuity: a fix sealed at the same epoch by a remaining member opens"
    );
}
