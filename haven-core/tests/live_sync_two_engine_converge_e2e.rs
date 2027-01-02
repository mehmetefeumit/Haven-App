//! Two live sessions over one relay, converging through the engine loop.
//!
//! An admin's commit published to the circle's relay is taken in and converged
//! by the peer's live session with nothing in Haven choreographing it: MDK owns
//! convergence. Both members then stand on the same epoch and read each other
//! both ways — an equal epoch number alone does not tell a twin fork from one
//! branch, a shared exporter secret does.

mod helpers;

use std::sync::Arc;

use haven_core::location::LocationMessage;
use haven_core::nostr::mls::types::GroupId;
use haven_core::relay::fanout::{LocationSeal, SendHeld};
use haven_core::relay::live_sync::{CircleSpec, LiveSyncCore, LiveSyncEvent};
use haven_core::relay::runtime_transport::DriveMode;
use helpers::drive::{epoch, ngid};
use helpers::signals::{until_location, within};
use helpers::{setup_circle_of, CircleMember};
use nostr::prelude::{Event, RelayUrl};
use nostr_sdk::local_relay::MockRelay;
use nostr_sdk::prelude::Client;
use tokio::sync::broadcast::Receiver;

/// How often a seal is asked for again behind a replay that began in between.
const SEALS: usize = 8;

/// Whether `reader`'s session hands on a location `sender` seals now: what
/// tells a twin fork, whose members stand on one epoch number and hold
/// different secrets. The seal is sent to the circle's own relay, and is made
/// once `core`, the sender's session, holds no replay of the circle's unread: a
/// REQ may be issued again at any time, and what it replays defers a seal.
async fn reads_live(
    sender: &CircleMember,
    core: &LiveSyncCore,
    reader: &mut Receiver<LiveSyncEvent>,
    group: &GroupId,
    latitude: f64,
) {
    let location = LocationMessage::new(latitude, 2.0);
    let mut sealed = false;
    for _ in 0..SEALS {
        within(
            "the end of the circle's replay",
            core.settles_until_for_test(|| {
                !sender
                    .circle
                    .receive_state()
                    .holds_unread_input(sender.host(), group)
            }),
        )
        .await;
        let made = sender
            .circle
            .seal_location_driven(group, &location, DriveMode::Full, 0)
            .await
            .expect("the seal is asked for")
            .seal;
        match made {
            LocationSeal::Sealed { .. } => {
                sealed = true;
                break;
            }
            LocationSeal::Deferred(SendHeld::StoredInput) => {}
            _ => panic!("the circle's sends are held by more than its replay"),
        }
    }
    assert!(sealed, "the circle's replay never let a location go");
    let _ = until_location(reader, sender, latitude).await;
}

/// Publishes `event` to `url` as its author's own client would.
async fn publish(url: &str, event: &Event) {
    let publisher = Client::builder().build();
    publisher.add_relay(url).await.expect("a relay url");
    publisher.connect().await;
    let sent = publisher.send_event(event).await.expect("the send runs");
    assert!(!sent.success.is_empty(), "the relay did not take the event");
}

/// Waits until `core`'s REQ on each of `relays` is answered to its end.
async fn settled(core: &LiveSyncCore, relays: &[&RelayUrl]) {
    within(
        "the end of each relay's stored events",
        core.settles_until_for_test(|| {
            relays.iter().all(|url| core.endpoint_settled_for_test(url))
        }),
    )
    .await;
}

/// Alice's admin commit, published to the shared relay, is received and
/// converged by Bob's live session alone: both land on epoch N+1, and a
/// location each seals there is read by the other.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_engines_converge_over_one_relay_via_the_engine_loop() {
    let (shared, next) = (
        MockRelay::run().await.expect("an in-process relay"),
        MockRelay::run().await.expect("an in-process relay"),
    );
    let (shared_url, next_url) = (shared.url().await, next.url().await);
    let url = shared_url.to_string();
    // Nothing but Bob's own plane passes his convergence window.
    let fx = setup_circle_of(vec![CircleMember::new(), CircleMember::running()], &[&url]).await;
    let (alice, bob) = (&fx.members[0], &fx.members[1]);

    let (alice_core, bob_core) = (
        LiveSyncCore::new_local(Arc::clone(&alice.circle)),
        LiveSyncCore::new_local(Arc::clone(&bob.circle)),
    );
    let spec = CircleSpec {
        group_id_hex: hex::encode(ngid(alice, &fx.group)),
        relays: vec![url.clone()],
    };
    for core in [&alice_core, &bob_core] {
        core.start(std::slice::from_ref(&spec), &[])
            .await
            .expect("the engine starts");
        settled(core, &[&shared_url]).await;
    }
    let (mut alice_bus, mut bob_bus) = (alice_core.bus().subscribe(), bob_core.bus().subscribe());

    let n = epoch(alice, &fx.group);
    assert!(
        n == epoch(bob, &fx.group),
        "premise: one epoch to begin with"
    );

    let followed = (alice_core.follows_for_test(), bob_core.follows_for_test());
    let commit = alice
        .circle
        .update_relays_for_test(&fx.group, &[next_url.to_string()])
        .await
        .expect("the admin moves the circle");
    assert!(
        epoch(alice, &fx.group) == n + 1,
        "Alice does not stand on her own confirmed commit"
    );
    assert!(
        epoch(bob, &fx.group) == n,
        "premise: Bob has not seen the commit before it is published"
    );

    publish(&url, &commit).await;
    within("Bob's move to the commit's epoch", async {
        while epoch(bob, &fx.group) == n {
            while !matches!(
                bob_bus.recv().await.expect("the bus stays open"),
                LiveSyncEvent::GroupUpdate { .. }
            ) {}
        }
    })
    .await;
    assert!(
        epoch(bob, &fx.group) == epoch(alice, &fx.group),
        "the two sessions did not converge on one epoch"
    );

    // Each session follows the circle onto its new relay. What a REQ holds of
    // its stored replay defers a seal, so each is waited out first.
    for (core, seen) in [(&alice_core, followed.0), (&bob_core, followed.1)] {
        within("the follow", core.follows_ended_for_test(seen)).await;
        settled(core, &[&shared_url, &next_url]).await;
    }
    reads_live(alice, &alice_core, &mut bob_bus, &fx.group, 40.12).await;
    reads_live(bob, &bob_core, &mut alice_bus, &fx.group, 41.34).await;

    let _ = alice_core.stop().await;
    let _ = bob_core.stop().await;
}
