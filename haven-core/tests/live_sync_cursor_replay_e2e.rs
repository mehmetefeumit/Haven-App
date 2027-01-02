//! What moves a circle's sync cursor, and where a REQ asks from because of it.
//!
//! A `kind:445`'s outer envelope is signed by a throwaway key, its `#h` tag is
//! public, and nothing binds its `created_at` to the inner MLS message, so a
//! delivered event is no evidence of a position in time. The live plane
//! advances a cursor on exactly one signal: a relay's end of stored events for
//! an open REQ, redeemed against the LOCAL clock reading taken when that REQ
//! was issued (`live_sync::anchor`).
//!
//! - A delivered event moves the cursor nowhere, the end of stored events
//!   does, and the cursor it set survives a fresh session.
//! - Two circles on ONE `#h` REQ are asked for from the lower of their two
//!   cursors. The proof is the quiet circle's location handed on: its cursor
//!   moves at the end of stored events whether or not anything was routed.
//!   The arithmetic is unit-tested in `session.rs`
//!   (`remove_reissue_since_is_min_remaining_*`).

mod helpers;

use std::sync::Arc;
use std::time::Duration;

use haven_core::circle::CircleManager;
use haven_core::relay::live_sync::{
    group_cursor_stream, CircleSpec, LiveSyncCore, LiveSyncEvent, StopOutcome,
};
use haven_core::relay::recording_front::RecordingFront;
use haven_core::relay::scripted_relay::ScriptedRelay;
use haven_core::relay::RelayManager;
use helpers::drive::{group_messages, ngid, sealed_by, MemberClocks};
use helpers::signals::{signed_at, until_location, within};
use helpers::{setup_circle_of, CircleMember};
use nostr::prelude::{Event, EventBuilder, EventId, Keys, Kind, RelayUrl, Tag, Timestamp};
use nostr_sdk::local_relay::MockRelay;

/// A member whose every send reaches `sink` alone, whatever relays its circles
/// name.
fn sending_to(sink: &ScriptedRelay) -> CircleMember {
    let (keys, clocks) = (Keys::generate(), MemberClocks::held());
    let dir = tempfile::TempDir::new().expect("temp dir");
    let mut options = clocks.options();
    let to = sink.url().to_owned();
    options.relay_map = Some(Arc::new(move |_: &str| to.clone()));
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

/// Waits until `engine`'s worker has read the event `id`.
async fn taken_in(engine: &LiveSyncCore, id: EventId) {
    within("the event at the worker", async {
        while !engine.group_events_taken_in_for_test().contains(&id) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
}

/// Waits until `engine` has taken in the end of stored events of its REQ on
/// `relay`, and anchored it.
async fn answered_to_its_end(engine: &LiveSyncCore, relay: &RelayUrl) {
    within(
        "the end of the REQ's stored events",
        engine.settles_until_for_test(|| engine.endpoint_settled_for_test(relay)),
    )
    .await;
}

/// Stores `event` on `relay`, which sends it to whoever is subscribed.
async fn store(relay: &MockRelay, event: &Event) {
    assert!(
        relay
            .add_event(event.clone())
            .await
            .expect("the relay runs")
            .is_success(),
        "the relay did not take the event"
    );
}

/// An undecryptable `kind:445` for the routing id `h`, dated `at_secs`, stored
/// on `relay`.
async fn store_opaque(relay: &MockRelay, h: &str, at_secs: i64) -> EventId {
    let event = signed_at(
        EventBuilder::new(Kind::MlsGroupMessage, "opaque-ciphertext")
            .tags([Tag::parse(["h", h]).expect("a tag")]),
        &Keys::generate(),
        at(at_secs),
    );
    store(relay, &event).await;
    event.id
}

fn at(secs: i64) -> Timestamp {
    Timestamp::from(u64::try_from(secs).expect("after the epoch"))
}

fn now_secs() -> i64 {
    haven_core::util::unix_now_secs()
}

/// A delivered event moves the cursor nowhere, and the REQ's end of stored
/// events moves it onto the REQ's own local open time, where it stays across a
/// restart of the session.
///
/// Two events tell the anchor from any rule that follows an event: a stored
/// one dated an hour back, and a live one dated above the anchored cursor.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn delivered_445_never_sets_the_cursor_but_eose_does() {
    let _ = haven_core::relay::allow_ws_loopback_for_test();
    let relay = MockRelay::run().await.expect("an in-process relay");
    let relay_url = relay.url().await;

    let member = CircleMember::new();
    // A session lists the ids of circles its manager holds.
    member.circle.keep_circle_row_for_test([0x8A; 32]);
    let group_hex = hex::encode([0x8A_u8; 32]);
    let cursor = || {
        member
            .circle
            .read_sync_cursor(&group_cursor_stream(&group_hex))
            .expect("the cursor is read")
    };
    let spec = CircleSpec {
        group_id_hex: group_hex.clone(),
        relays: vec![relay_url.to_string()],
    };

    let stored = store_opaque(&relay, &group_hex, now_secs() - 3600).await;
    assert!(
        cursor().is_none(),
        "premise: this circle has never synced, so its cursor is unset"
    );
    let opened_at_ms = now_secs() * 1000;
    let first = LiveSyncCore::new_local(Arc::clone(&member.circle));
    first
        .start(std::slice::from_ref(&spec), &[])
        .await
        .expect("the first session starts");
    assert!(cursor().is_some(), "a start seeds the circle's cursor");
    answered_to_its_end(&first, &relay_url).await;
    assert!(
        first.group_events_taken_in_for_test() == [stored],
        "premise: the stored event was replayed"
    );
    // The cold seed is a day below the REQ's open time and the replayed event
    // an hour below it, so only the end of stored events explains this value.
    let anchored = cursor().expect("the cursor is seeded");
    assert!(
        anchored >= opened_at_ms,
        "the end of stored events did not move the cursor onto the REQ's own open time"
    );

    // The anchor reads the system clock, in whole seconds: an event dated now
    // tells the two rules apart once that clock has left the anchored second.
    within("the second after the anchored one", async {
        while now_secs() * 1000 <= anchored {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    let live = store_opaque(&relay, &group_hex, now_secs()).await;
    taken_in(&first, live).await;
    // The worker is serial: once it reads the next event, whatever the one
    // before did to the cursor is done.
    let next = store_opaque(&relay, &group_hex, now_secs()).await;
    taken_in(&first, next).await;
    assert!(
        cursor() == Some(anchored),
        "a delivered event moved the cursor: it is evidence of no position"
    );

    // The second session opens on the same store (Security Rule 14).
    assert_ne!(
        first.stop().await,
        StopOutcome::TimedOut,
        "the first session was not drained before the second opens"
    );
    assert!(
        cursor() == Some(anchored),
        "the anchored cursor did not outlive its session"
    );
    let second = LiveSyncCore::new_local(Arc::clone(&member.circle));
    second
        .start(std::slice::from_ref(&spec), &[])
        .await
        .expect("the second session starts");
    answered_to_its_end(&second, &relay_url).await;
    assert!(
        cursor().is_some_and(|after| after >= anchored),
        "a restart moved the cursor back"
    );
    let _ = second.stop().await;
}

/// Two circles multiplexed on one REQ: the busy one's cursor is at now, and the
/// quiet one's location, dated an hour before it, is still asked for, read and
/// handed on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn busy_circle_high_cursor_does_not_bury_a_quiet_co_multiplexed_circle() {
    let _ = haven_core::relay::allow_ws_loopback_for_test();
    let relay = MockRelay::run().await.expect("an in-process relay");
    let front = RecordingFront::start(&relay.url().await.to_string());

    // The location as its author sent it must not reach the circle's relay:
    // only the one dated an hour back may be there to hand on.
    let sink = ScriptedRelay::start();
    let fx = setup_circle_of(vec![CircleMember::new(), sending_to(&sink)], &[front.url()]).await;
    let (alice, bob) = (&fx.members[0], &fx.members[1]);
    let quiet = ngid(alice, &fx.group);
    // The busy circle is a row alone: all it does is hold a high cursor.
    let busy = [0xA1_u8; 32];
    alice.circle.keep_circle_row_for_test(busy);
    let (busy_hex, quiet_hex) = (hex::encode(busy), hex::encode(quiet));
    let busy_key = group_cursor_stream(&busy_hex);
    let now = now_secs();
    alice
        .circle
        .advance_sync_cursor(&busy_key, now * 1000)
        .expect("the cursor is written");

    let sealed = sealed_by(bob, &fx.group, 48.85).await;
    assert!(
        sealed.tags.expiration().is_some(),
        "premise: the location carries an expiration, which its re-wrap keeps"
    );
    // The same ciphertext under another envelope key, dated below the busy
    // circle's cursor and above the quiet one's seed.
    let earlier = signed_at(
        EventBuilder::new(sealed.kind, sealed.content.clone())
            .tags(sealed.tags.iter().cloned().collect::<Vec<Tag>>()),
        &Keys::generate(),
        at(now - 3600),
    );
    assert_eq!(
        group_messages(&sink).len(),
        1,
        "premise: the location as its author sent it reached no relay of the circle"
    );
    store(&relay, &earlier).await;

    let engine = LiveSyncCore::new_local(Arc::clone(&alice.circle));
    let mut bus = engine.bus().subscribe();
    engine
        .start(
            &[&busy_hex, &quiet_hex].map(|group_id_hex| CircleSpec {
                group_id_hex: group_id_hex.clone(),
                relays: vec![front.url().to_owned()],
            }),
            &[],
        )
        .await
        .expect("the engine starts");

    let said = until_location(&mut bus, bob, 48.85).await;
    assert!(
        matches!(
            said.last(),
            Some(LiveSyncEvent::Location { nostr_group_id, .. }) if nostr_group_id[..] == quiet
        ),
        "the location was handed on for another circle"
    );
    assert!(
        front
            .frames()
            .iter()
            .any(|frame| frame.text.contains(&busy_hex) && frame.text.contains(&quiet_hex)),
        "premise: one REQ asked for both circles"
    );
    assert!(
        alice
            .circle
            .read_sync_cursor(&busy_key)
            .expect("the cursor is read")
            .is_some_and(|cursor| cursor >= now * 1000),
        "the shared REQ moved the busy circle's cursor back"
    );
    let _ = engine.stop().await;
}
