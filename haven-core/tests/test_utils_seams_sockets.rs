//! Seam 9 of `test_utils_seams.rs` — the address map of a live session
//! (`LiveSyncCore::new_local_with_relay_map_for_test` for what its pools dial,
//! `TestOpenOptions::relay_map` for what its session host sends) — and seam
//! 11, the dial witness (`relay::dial_witness`), each proved over a real
//! loopback relay.
//!
//! A binary of its own because these tests open sockets: `test_utils_seams.rs`
//! holds a process-wide log capture that pins the exact set of third-party
//! loggers to `openmls`, and a websocket crate logging from a test running
//! beside it would redden that pin by chance. The seams' structural gate
//! tests stay in `test_utils_seams.rs` with the others.
//!
//! # Rule 15 over this file
//!
//! No `{:?}` of any `haven_core` / `cgka_*` / `nostr` / `openmls` value, and no
//! assertion message that interpolates an identifier, a URL or an instant.

mod helpers;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use cgka_traits::transport_adapter::FanoutMlsState;
use haven_core::circle::CircleManager;
use haven_core::relay::dial_witness::{AlreadyArmed, DialWatch};
use haven_core::relay::live_sync::{CircleSpec, Claim, LiveSyncCore};
use haven_core::relay::scripted_relay::{Frame, ScriptedRelay};
use haven_core::relay::{normalize_relay_url, RelayManager};
use haven_core::test_seams::RelayMap;
use helpers::drive::{
    epoch, eviction_due_in, group_messages, leave_of, ngid, records_of, roster, MemberClocks,
};
use helpers::signals::within;
use helpers::{setup_circle_of, CircleMember};
use nostr::prelude::{EventBuilder, FinalizeEvent as _, Keys, Kind, RelayUrl};

/// A member whose session host sends to the address `map` returns for the one
/// a circle names.
fn member_sending_through(map: RelayMap) -> CircleMember {
    let (keys, clocks) = (Keys::generate(), MemberClocks::held());
    let dir = tempfile::TempDir::new().expect("temp dir");
    let mut options = clocks.options();
    options.relay_map = Some(map);
    let circle = CircleManager::new_on_clocks_for_test(
        dir.path(),
        &keys,
        Arc::new(RelayManager::new()),
        Arc::default(),
        options,
    )
    .expect("the member's stores open");
    CircleMember {
        circle: Arc::new(circle),
        keys,
        dir,
        clocks,
    }
}

/// The live session's own eviction, in the claimed foreground: Bob's leave
/// arrives from the relay at the mapped address, and the session's drive makes
/// the eviction and sends it through the map, asked for the address the circle
/// stored. The relay there confirms it; the stored address is never dialled.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_claimed_foregrounds_eviction_goes_to_the_address_the_map_returns() {
    let (named, mapped) = (ScriptedRelay::start(), ScriptedRelay::start());
    let asked: Arc<Mutex<Vec<String>>> = Arc::default();
    let map: RelayMap = {
        let (asked, from, to) = (
            Arc::clone(&asked),
            named.url().to_owned(),
            mapped.url().to_owned(),
        );
        Arc::new(move |relay| {
            asked.lock().expect("the record").push(relay.to_owned());
            if relay == from {
                to.clone()
            } else {
                relay.to_owned()
            }
        })
    };
    let fx = setup_circle_of(
        vec![
            member_sending_through(Arc::clone(&map)),
            CircleMember::new(),
        ],
        &[named.url()],
    )
    .await;
    let (alice, bob) = (&fx.members[0], &fx.members[1]);
    let leave = leave_of(&fx, 1).await;
    mapped.answer(
        |filter| {
            filter
                .kinds
                .as_ref()
                .is_some_and(|kinds| kinds.contains(&Kind::MlsGroupMessage))
        },
        vec![Frame::Event(leave), Frame::Eose],
    );

    let core = LiveSyncCore::new_local_with_relay_map_for_test(Arc::clone(&alice.circle), {
        let map = Arc::clone(&map);
        move |relay| map(relay)
    });
    core.start(
        &[CircleSpec {
            group_id_hex: hex::encode(ngid(alice, &fx.group)),
            relays: vec![named.url().to_owned()],
        }],
        &[],
    )
    .await
    .expect("the engine starts");
    let dialled = RelayUrl::parse(mapped.url()).expect("a relay url");
    within(
        "the leave's replay",
        core.settles_until_for_test(|| core.endpoint_settled_for_test(&dialled)),
    )
    .await;
    let wait = eviction_due_in(alice, &fx.group)
        .await
        .expect("premise: the leave schedules an eviction");
    alice.clocks.step_the_window(Duration::from_millis(wait));
    let before = epoch(alice, &fx.group);
    assert!(
        mapped.offers() == 0 && roster(alice, &fx.group).contains(&bob.pubkey_hex()),
        "premise: nothing is evicted before the foreground is claimed"
    );
    // The pools' dials read the map too: only what comes after is the drive's.
    let dials = asked.lock().expect("the record").len();

    core.claim_foreground(Claim::Foreground).await;

    within("the eviction's confirmation", async {
        while epoch(alice, &fx.group) == before {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(
        asked.lock().expect("the record")[dials..]
            .iter()
            .any(|relay| relay == named.url()),
        "the drive did not ask the map for the address the circle stored"
    );
    assert_eq!(
        group_messages(&mapped).len(),
        1,
        "the relay at the mapped address does not hold the one eviction"
    );
    assert!(
        !roster(alice, &fx.group).contains(&bob.pubkey_hex()),
        "the member who left is still on the roster"
    );
    assert!(
        !records_of(alice, &fx.group)
            .await
            .iter()
            .any(|record| matches!(record.mls_state(), FanoutMlsState::Pending(_))),
        "the eviction is still owed"
    );
    let _ = core.stop().await;
    assert_eq!(
        (named.connections(), named.offers()),
        (0, 0),
        "the address the circle stored was dialled"
    );
}

/// Seam 11: a relay client's dial is recorded while a watch is armed, a second
/// watch is refused while one lives, and the watch keeps nothing once dropped:
/// the next one starts empty though a dial was made in between. The sibling
/// test of this binary dials relays of its own, so dials are read by URL.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_dial_witness_records_each_dial_while_armed_and_nothing_after() {
    let _ = haven_core::relay::allow_ws_loopback_for_test();
    let watched_relay = nostr_sdk::local_relay::MockRelay::run()
        .await
        .expect("a mock relay starts");
    let unwatched_relay = nostr_sdk::local_relay::MockRelay::run()
        .await
        .expect("a mock relay starts");
    let watched = normalize_relay_url(&watched_relay.url().await.to_string()).expect("a relay url");
    let unwatched =
        normalize_relay_url(&unwatched_relay.url().await.to_string()).expect("a relay url");
    let dials_of = |dials: &[String], url: &str| {
        dials
            .iter()
            .filter(|dial| normalize_relay_url(dial).as_deref() == Some(url))
            .count()
    };
    let note = EventBuilder::new(Kind::TextNote, "dialled")
        .finalize(&Keys::generate())
        .expect("a locally built event signs");

    let Ok(watch) = DialWatch::arm() else {
        panic!("no watch is armed yet");
    };
    assert!(
        matches!(DialWatch::arm(), Err(AlreadyArmed)),
        "a second watch was armed beside the first",
    );
    let first = RelayManager::new();
    first
        .publish_event(&note, std::slice::from_ref(&watched))
        .await
        .expect("the relay takes the event");
    first.shutdown().await;
    assert!(
        dials_of(&watch.dials(), &watched) >= 1,
        "the dial made while the watch was armed was not recorded",
    );
    drop(watch);

    let second = RelayManager::new();
    second
        .publish_event(&note, std::slice::from_ref(&unwatched))
        .await
        .expect("the relay takes the event");
    second.shutdown().await;
    let Ok(next) = DialWatch::arm() else {
        panic!("the dropped watch is still armed");
    };
    let kept = next.dials();
    assert!(
        dials_of(&kept, &watched) == 0 && dials_of(&kept, &unwatched) == 0,
        "a dial from before this watch was armed is in its record",
    );
}
