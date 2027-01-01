//! A REQ the live plane closes hands in what it held.
//!
//! The live plane holds what a relay sends ahead of its `EOSE`, and while it
//! does the circle seals no location (Security Rule 10). When the plane closes
//! that REQ itself no answer of the relay's ends the hold, so the close does:
//! what the REQ held is taken in, in order, and the circle seals again.

mod helpers;

use std::sync::Arc;

use haven_core::location::LocationMessage;
use haven_core::relay::fanout::{DriveMode, LocationSeal, SendHeld};
use haven_core::relay::live_sync::{CircleSpec, LiveSyncCore, LiveSyncEvent};
use haven_core::relay::scripted_relay::{Frame, ScriptedRelay};
use helpers::drive::{is_at, ngid, sealed_by, takes_in};
use helpers::{setup_circle, CircleMember};
use nostr::prelude::{Filter, Kind, RelayUrl};

use haven_core::nostr::mls::types::GroupId;

fn group_req(filter: &Filter) -> bool {
    filter
        .kinds
        .as_ref()
        .is_some_and(|kinds| kinds.contains(&Kind::MlsGroupMessage))
}

/// Holds tokio's clock still until dropped, so that no wait of the session's
/// ends however slow the machine is: a paused clock does not advance while a
/// blocking task is outstanding. What the test waits for is signalled, never
/// timed.
struct StillClock {
    _running: std::sync::mpsc::Sender<()>,
}

impl StillClock {
    fn hold() -> Self {
        let (running, ended) = std::sync::mpsc::channel();
        tokio::task::spawn_blocking(move || ended.recv());
        tokio::time::pause();
        Self { _running: running }
    }
}

/// What holds the location `member` asks to send now, or `None` when it was
/// sealed.
async fn seal_held(member: &CircleMember, group: &GroupId) -> Option<SendHeld> {
    let sealed = member
        .circle
        .seal_location_driven(
            group,
            &LocationMessage::new(51.5, -0.12),
            DriveMode::Full,
            0,
        )
        .await
        .expect("the send runs");
    match sealed.seal {
        LocationSeal::Sealed { .. } => None,
        LocationSeal::Deferred(held) => Some(held),
        LocationSeal::Stopped => panic!("nothing stopped the send"),
    }
}

/// The day of the relay a circle left ends while that relay is mid-replay:
/// the follow closes the REQ it is asked on and gives the circle one on its
/// own relay alone. What the closed REQ held is taken in, oldest first, and
/// the circle seals at once. Nothing else could have taken it in: the relay
/// sent no `EOSE`, nothing paused, two events are no cap, and the wait that
/// releases a silent relay does not run on a clock held still.
#[tokio::test]
async fn a_req_the_plane_closes_hands_in_the_stored_replay_it_held() {
    const LATITUDES: [f64; 2] = [11.0, 12.0];
    let (own, left) = (ScriptedRelay::start(), ScriptedRelay::start());
    let fx = setup_circle(2, &[left.url()]).await;
    let (alice, bob) = (&fx.members[0], &fx.members[1]);
    let moved = alice
        .circle
        .update_relays_for_test(&fx.group, &[own.url().to_owned()])
        .await
        .expect("the admin moves the circle");
    takes_in(bob, &fx.group, &[moved]).await;
    let mut stored = Vec::new();
    for latitude in LATITUDES {
        stored.push((sealed_by(bob, &fx.group, latitude).await, latitude));
    }
    stored.sort_by_key(|(event, _)| (event.created_at, event.id));
    let (serve, serves) = tokio::sync::watch::channel(false);
    let (_never, stalls) = tokio::sync::watch::channel(false);
    left.answer(
        group_req,
        vec![
            Frame::Hold(serves),
            Frame::Event(stored[1].0.clone()),
            Frame::Event(stored[0].0.clone()),
            Frame::Hold(stalls),
        ],
    );

    let _still = StillClock::hold();
    let core = LiveSyncCore::new_local(Arc::clone(&alice.circle));
    core.start(
        &[CircleSpec {
            group_id_hex: hex::encode(ngid(alice, &fx.group)),
            relays: vec![own.url().to_owned(), left.url().to_owned()],
        }],
        &[],
    )
    .await
    .expect("the engine starts");
    let own_url = RelayUrl::parse(own.url()).expect("a relay url");
    core.settles_until_for_test(|| core.endpoint_settled_for_test(&own_url))
        .await;
    serve.send_replace(true);
    while core.group_events_taken_in_for_test().len() < 2 {
        tokio::task::yield_now().await;
    }
    assert_eq!(
        seal_held(alice, &fx.group).await,
        Some(SendHeld::StoredInput),
        "premise: the REQ holds what the slow relay stored"
    );

    alice
        .circle
        .date_prior_routing_for_test(&fx.group, haven_core::util::unix_now_secs() - 86_401);
    let mut bus = core.bus().subscribe();
    assert_eq!(
        core.follow_routing().await.expect("followed"),
        1,
        "premise: the follow moved the circle's REQ"
    );

    assert!(
        !alice
            .circle
            .receive_state()
            .holds_unread_input(alice.host(), &fx.group),
        "the circle's sends wait on a REQ the plane closed"
    );
    let mut taken_in = Vec::new();
    while let Ok(event) = bus.try_recv() {
        if let LiveSyncEvent::Location { content, .. } = event {
            taken_in.extend(LATITUDES.into_iter().filter(|at| is_at(&content, *at)));
        }
    }
    assert_eq!(
        taken_in,
        [stored[0].1, stored[1].1],
        "the closed REQ's stored replay was not taken in, in order"
    );
    assert_eq!(
        seal_held(alice, &fx.group).await,
        None,
        "a location was held after the REQ that held the circle was closed"
    );
    let _ = core.stop().await;
}
