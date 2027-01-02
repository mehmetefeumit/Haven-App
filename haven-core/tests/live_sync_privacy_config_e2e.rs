//! The privacy configuration of the live-sync session's relay clients, seen
//! from the relays' side.
//!
//! - **No answer to a NIP-42 challenge on the group plane.** An answer is an
//!   event under the identity key; on a socket that carries a circle's `#h`
//!   REQ it would tell that relay who is in the circle. Against a relay that
//!   serves only an authenticated reader the engine reads nothing and its
//!   sockets never carry an `AUTH`, while a client that does authenticate
//!   reads the very same stored event there.
//! - **Own relays only.** The session connects to exactly the relays it was
//!   given, circles' and inbox, and to none an event advertises.

mod helpers;

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt as _;
use haven_core::relay::live_sync::{CircleSpec, LiveSyncCore, LiveSyncEvent, SyncStatusReason};
use haven_core::relay::recording_front::RecordingFront;
use haven_core::relay::scripted_relay::ScriptedRelay;
use helpers::signals::within;
use helpers::CircleMember;
use nostr::prelude::{Event, EventBuilder, Filter, FinalizeEvent as _, Keys, Kind, RelayUrl, Tag};
use nostr_sdk::authenticator::SignerAuthenticator;
use nostr_sdk::local_relay::{LocalRelay, LocalRelayBuilderNip42, MockRelay};
use nostr_sdk::prelude::{Client, ClientNotification, RelayNotification};

/// An opaque `kind:445` for the routing id `group_hex`.
fn group_event(group_hex: &str) -> Event {
    EventBuilder::new(Kind::MlsGroupMessage, "opaque-ciphertext")
        .tags([Tag::parse(["h", group_hex]).expect("a tag")])
        .finalize(&Keys::generate())
        .expect("sign")
}

/// A member whose manager holds the circle `id` names: a session lists the
/// ids of those alone.
fn member_of(id: [u8; 32]) -> CircleMember {
    let member = CircleMember::new();
    member.circle.keep_circle_row_for_test(id);
    member
}

/// Stores `event` on `relay`, which sends it to whoever it serves.
async fn store(relay: &LocalRelay, event: &Event) {
    assert!(
        relay
            .add_event(event.clone())
            .await
            .expect("the relay runs")
            .is_success(),
        "the relay did not take the event"
    );
}

/// Waits until `core`'s REQ on `relay` is answered to its end.
async fn settled(core: &LiveSyncCore, relay: &RelayUrl) {
    within(
        "the end of the REQ",
        core.settles_until_for_test(|| core.endpoint_settled_for_test(relay)),
    )
    .await;
}

/// Reads one stored `kind:445` from `url` with a client that answers a NIP-42
/// challenge.
///
/// The two steps are driven in order. The relay challenges only in answer to a
/// REQ, so the first REQ provokes the challenge; the read is a second REQ made
/// on the authenticated socket, so it rests on no re-send by the pool.
async fn authenticates_then_reads(url: &str) -> Event {
    let client = Client::builder()
        .authenticator(SignerAuthenticator::new(Keys::generate()))
        .build();
    client.add_relay(url).await.expect("a relay url");
    let relay = client
        .relay(url)
        .await
        .expect("a relay url")
        .expect("the relay was added");
    // Both streams open before the first REQ: what comes before a stream does
    // is not in it.
    let (mut status, mut events) = (relay.notifications(), client.notifications());
    client.connect().await;
    let all = Filter::new().kind(Kind::MlsGroupMessage);
    client.subscribe(all.clone()).await.expect("the first REQ");
    within("the control's authentication", async {
        loop {
            match status.next().await.expect("the relay's stream stays open") {
                RelayNotification::Authenticated => break,
                RelayNotification::AuthenticationFailed => {
                    panic!("the relay refused the control's authentication")
                }
                _ => {}
            }
        }
    })
    .await;
    client.subscribe(all).await.expect("the second REQ");
    let event = within("the stored event at the control", async {
        loop {
            let said = events.next().await.expect("the client's stream stays open");
            if let ClientNotification::Event { event, .. } = said {
                break *event;
            }
        }
    })
    .await;
    client.shutdown().await;
    event
}

/// Against a relay that serves only an authenticated reader, the engine sends
/// no `AUTH` on any socket in its whole life and reads nothing, while a client
/// that authenticates is served the same stored event (Security Rules 10, 16).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn engine_never_authenticates_to_an_auth_required_relay() {
    let _ = haven_core::relay::allow_ws_loopback_for_test();
    let relay = LocalRelay::builder()
        .nip42(LocalRelayBuilderNip42::read())
        .build();
    relay.run().await.expect("an in-process relay");
    let upstream = relay.url().await.to_string();
    // The engine's own way in: whatever it carries, the engine sent.
    let front = RecordingFront::start(&upstream);
    let front_url = RelayUrl::parse(front.url()).expect("a relay url");

    let id = [0x42; 32];
    let group_hex = hex::encode(id);
    let stored = group_event(&group_hex);
    store(&relay, &stored).await;

    let member = member_of(id);
    let engine = LiveSyncCore::new_local(Arc::clone(&member.circle));
    let mut bus = engine.bus().subscribe();
    engine
        .start(
            &[CircleSpec {
                group_id_hex: group_hex.clone(),
                relays: vec![front.url().to_owned()],
            }],
            &[],
        )
        .await
        .expect("the engine starts");
    settled(&engine, &front_url).await;

    // The control runs its whole exchange while the engine holds its
    // challenge, and the relay then sends a live event to whoever it serves.
    assert!(
        authenticates_then_reads(&upstream).await.id == stored.id,
        "the control did not read the stored event"
    );
    store(&relay, &group_event(&group_hex)).await;

    let _ = engine.stop().await;
    within(
        "the end of the engine's sockets",
        front.wait_closed(front.connections()),
    )
    .await;
    let frames = front.frames();
    assert!(
        frames
            .iter()
            .any(|frame| frame.text.starts_with("[\"REQ\"") && frame.text.contains(&group_hex)),
        "premise: the engine asked for the circle"
    );
    assert!(
        !frames
            .iter()
            .any(|frame| frame.text.starts_with("[\"AUTH\"")),
        "the engine answered a relay's challenge on the group plane"
    );
    assert!(
        engine.group_events_taken_in_for_test().is_empty(),
        "the engine was served by a relay it did not authenticate to"
    );
    while let Ok(event) = bus.try_recv() {
        assert!(
            !matches!(
                event,
                LiveSyncEvent::Location { .. }
                    | LiveSyncEvent::Status {
                        reason: SyncStatusReason::Unprocessable
                    }
            ),
            "the engine handed on content it cannot have read"
        );
    }
}

/// The session's pools hold exactly the relays it was given, before and after
/// those relays carry a relay list of the user's own that advertises another,
/// and that other relay is never dialled.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn engine_connects_only_to_configured_relays_never_gossip_discovered() {
    let _ = haven_core::relay::allow_ws_loopback_for_test();
    let (group_a, group_b, inbox) = (
        MockRelay::run().await.expect("an in-process relay"),
        MockRelay::run().await.expect("an in-process relay"),
        MockRelay::run().await.expect("an in-process relay"),
    );
    let (a, b, inbox_url) = (group_a.url().await, group_b.url().await, inbox.url().await);
    let advertised = ScriptedRelay::start();

    let id = [0x33; 32];
    let group_hex = hex::encode(id);
    let member = member_of(id);
    let list = EventBuilder::new(Kind::RelayList, "")
        .tags([Tag::parse(["r", advertised.url()]).expect("a tag")])
        .finalize(&member.keys)
        .expect("sign");
    // Two relays hold the list before the session asks them anything; the
    // third is sent it under the session's open REQ.
    store(&group_a, &list).await;
    store(&inbox, &list).await;

    let engine = LiveSyncCore::new_local(Arc::clone(&member.circle));
    engine
        .start(
            &[CircleSpec {
                group_id_hex: group_hex.clone(),
                relays: vec![a.to_string(), b.to_string()],
            }],
            &[inbox_url.to_string()],
        )
        .await
        .expect("the engine starts");
    for relay in [&a, &b] {
        settled(&engine, relay).await;
    }
    let exactly_the_configured = async || {
        let health = engine.relay_health().await;
        let held: BTreeSet<RelayUrl> = engine.relays_in_pool_for_test().await.into_iter().collect();
        (health.total, health.connected) == (3, 3) && held == [a.clone(), b.clone()].into()
    };
    within("a connection to each configured relay", async {
        while !exactly_the_configured().await {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;

    store(&group_b, &list).await;
    // Sent after the list on each circle relay, so once both are read each
    // relay has sent the session whatever it sends of the list.
    for relay in [&group_a, &group_b] {
        let after = group_event(&group_hex);
        store(relay, &after).await;
        within("the event sent after the list", async {
            while !engine.group_events_taken_in_for_test().contains(&after.id) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await;
    }
    assert!(
        exactly_the_configured().await,
        "the session's pools hold a relay it was not given"
    );
    let _ = engine.stop().await;
    assert_eq!(
        advertised.connections(),
        0,
        "the session dialled a relay an event advertised"
    );
}
