//! Pins `haven_local_relay::relay`: each limit its builder lifts from
//! nostr-sdk's in-process relay, exercised just past nostr-sdk's default so
//! the test fails when the builder's line is dropped, and the differences its
//! module says no option reaches, so that list stays true across a bump.
//!
//! Not pinned here, because each needs the wall clock or a stalled peer: an
//! event leaving a `REQ`'s answer once its expiration passes, the refill of
//! the publish allowance, the `CLOSED` of a subscription that fell behind,
//! and the handshake bounds.
//!
//! An assertion over a frame that carries an event id is an `assert!` with a
//! fixed message, never an `assert_eq!` that would print it (Security Rule 15).

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use haven_local_relay::loopback::start_local_relay;
use haven_local_relay::relay::FILTER_LIMIT;
use nostr_sdk::local_relay::LocalRelay;
use nostr_sdk::prelude::{Event, EventBuilder, FinalizeEvent as _, Keys, Kind, Tag, Timestamp};
use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::Message;

type Client =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// Bounds every read: an answer that never comes fails the test by name
/// instead of hanging it.
const ANSWER_BOUND: Duration = Duration::from_secs(30);

/// The NIP-77 opening message of a client that holds nothing.
const EMPTY_SET: &str = "6100000200";

async fn start() -> (LocalRelay, Client) {
    let (relay, url) = start_local_relay().await.expect("start the local relay");
    let client = tokio_tungstenite::connect_async(url)
        .await
        .expect("connect to the local relay")
        .0;
    (relay, client)
}

async fn send(client: &mut Client, frame: &Value) {
    client
        .send(Message::Text(frame.to_string().into()))
        .await
        .expect("send");
}

async fn next_frame(client: &mut Client) -> Value {
    loop {
        let message = tokio::time::timeout(ANSWER_BOUND, client.next())
            .await
            .expect("the relay answered within the bound")
            .expect("the relay kept the connection open")
            .expect("a readable message");
        if let Message::Text(text) = message {
            return serde_json::from_str(text.as_str()).expect("a JSON frame");
        }
    }
}

fn event(keys: &Keys, kind: u16, content: &str, tags: Vec<Tag>) -> Event {
    EventBuilder::new(Kind::from(kind), content)
        .tags(tags)
        .finalize(keys)
        .expect("sign")
}

fn tag(name: &str, value: &str) -> Tag {
    Tag::parse([name, value]).expect("tag")
}

/// Whether the relay took `event`, and the reason it gave.
async fn publish(client: &mut Client, event: &Event) -> (bool, String) {
    send(client, &json!(["EVENT", event])).await;
    let ok = next_frame(client).await;
    assert!(ok[0] == "OK", "an EVENT is answered with OK");
    (
        ok[2].as_bool().expect("a status"),
        ok[3].as_str().expect("a reason").to_owned(),
    )
}

/// How many events the relay serves `filter` before its `EOSE`.
async fn served(client: &mut Client, filter: &Value) -> usize {
    send(client, &json!(["REQ", "s", filter])).await;
    let mut events = 0;
    loop {
        let frame = next_frame(client).await;
        match frame[0].as_str() {
            Some("EVENT") => events += 1,
            Some("EOSE") => return events,
            _ => panic!("the REQ got neither an event nor its EOSE"),
        }
    }
}

/// Stores `count` notes by one author, past the per-connection publish rate.
async fn seed(relay: &LocalRelay, count: usize) -> Vec<Event> {
    let keys = Keys::generate();
    let mut events = Vec::with_capacity(count);
    for i in 0..count {
        let note = event(&keys, 1, &i.to_string(), Vec::new());
        let status = relay.add_event(note.clone()).await.expect("store");
        assert!(status.is_success(), "the relay stored every seeded event");
        events.push(note);
    }
    events
}

// nostr-sdk's default: 64 KiB.
#[tokio::test]
async fn an_event_over_nostr_sdks_event_ceiling_is_stored() {
    let (_relay, mut client) = start().await;
    let large = event(&Keys::generate(), 1, &"a".repeat(65 << 10), Vec::new());
    assert!(publish(&mut client, &large).await.0);
}

// nostr-sdk's default: 5 MiB a message.
#[tokio::test]
async fn a_frame_over_nostr_sdks_message_ceiling_is_read() {
    let (_relay, mut client) = start().await;
    let large = event(&Keys::generate(), 1, &"a".repeat(5 << 20), Vec::new());
    assert!(publish(&mut client, &large).await.0);
}

// nostr-sdk's default: 20 filters.
#[tokio::test]
async fn a_req_of_more_filters_than_nostr_sdk_allows_is_served() {
    let (_relay, mut client) = start().await;
    let filters = vec![json!({"kinds": [1], "limit": 1}); 21];
    let mut frame = vec![json!("REQ"), json!("s")];
    frame.extend(filters);
    send(&mut client, &Value::Array(frame)).await;
    assert_eq!(next_frame(&mut client).await[0], "EOSE");
}

// nostr-sdk's defaults: 6,000 frames and 1,200 queries a minute. Past the
// first the relay drops the connection; past the second it answers `CLOSED`.
#[tokio::test]
async fn one_connection_may_ask_more_often_than_nostr_sdk_allows_a_minute() {
    let (_relay, mut client) = start().await;
    for _ in 0..=6_000 {
        send(
            &mut client,
            &json!(["REQ", "s", {"kinds": [1], "limit": 1}]),
        )
        .await;
        assert_eq!(next_frame(&mut client).await[0], "EOSE");
    }
}

// nostr-sdk's default: 1 MiB of REQ frames held by live subscriptions.
#[tokio::test]
async fn a_live_subscription_may_be_larger_than_nostr_sdk_allows() {
    let (_relay, mut client) = start().await;
    let filter = json!({"#t": ["a".repeat((1 << 20) + 1)], "limit": 1});
    assert_eq!(served(&mut client, &filter).await, 0);
}

// nostr-sdk's default: 30 a minute, the next answered `rate-limited:`.
#[tokio::test]
async fn more_auth_answers_than_nostr_sdk_allows_a_minute_are_each_judged() {
    let (_relay, mut client) = start().await;
    let answer = event(&Keys::generate(), 22242, "", Vec::new());
    for _ in 0..=30 {
        send(&mut client, &json!(["AUTH", answer])).await;
        let ok = next_frame(&mut client).await;
        assert!(
            ok[3]
                .as_str()
                .is_some_and(|m| m.starts_with("auth-required:")),
            "an answer to no challenge is judged as one, never rate-limited"
        );
    }
}

// nostr-sdk's defaults: 10 sessions and 50,000 items a connection. 101
// sessions over 501 events hold 50,601 items.
#[tokio::test]
async fn more_negentropy_sessions_and_items_than_nostr_sdk_allows_are_answered() {
    let (relay, mut client) = start().await;
    seed(&relay, 501).await;
    for session in 0..=100 {
        let id = format!("n{session}");
        send(
            &mut client,
            &json!(["NEG-OPEN", id, {"kinds": [1]}, EMPTY_SET]),
        )
        .await;
        assert_eq!(next_frame(&mut client).await[0], "NEG-MSG");
    }
}

// With NIP-62 on, the request erases its author's events and bars new ones.
#[tokio::test]
async fn a_request_to_vanish_erases_nothing() {
    let (_relay, mut client) = start().await;
    let keys = Keys::generate();
    let author = json!({"authors": [keys.public_key().to_hex()], "kinds": [1]});

    assert!(
        publish(&mut client, &event(&keys, 1, "before", Vec::new()))
            .await
            .0
    );
    let vanish = event(&keys, 62, "", vec![tag("relay", "ALL_RELAYS")]);
    assert!(publish(&mut client, &vanish).await.0);

    assert_eq!(served(&mut client, &author).await, 1);
    assert!(
        publish(&mut client, &event(&keys, 1, "after", Vec::new()))
            .await
            .0
    );
}

#[tokio::test]
async fn a_req_is_served_at_most_the_filter_limit() {
    let (relay, mut client) = start().await;
    let seeded = seed(&relay, FILTER_LIMIT + 1).await;

    assert_eq!(served(&mut client, &json!({})).await, FILTER_LIMIT);
    assert_eq!(
        served(&mut client, &json!({"limit": FILTER_LIMIT + 100})).await,
        FILTER_LIMIT
    );

    let ids: Vec<String> = seeded.iter().map(|event| event.id.to_hex()).collect();
    send(&mut client, &json!(["REQ", "ids", {"ids": ids}])).await;
    let closed = next_frame(&mut client).await;
    assert!(
        closed[0] == "CLOSED",
        "more ids than the limit are not served"
    );
    assert!(closed[2]
        .as_str()
        .is_some_and(|m| m.starts_with("blocked:")));
}

#[tokio::test]
async fn kinds_that_only_a_frame_or_a_header_carries_are_refused() {
    let (_relay, mut client) = start().await;
    for kind in [13, 9734, 22242, 24242, 27235] {
        let (stored, reason) =
            publish(&mut client, &event(&Keys::generate(), kind, "", Vec::new())).await;
        assert!(!stored && reason.starts_with("blocked:"), "kind {kind}");
    }
}

#[tokio::test]
async fn a_gift_wrap_is_stored_only_with_exactly_one_recipient() {
    let (_relay, mut client) = start().await;
    let keys = Keys::generate();
    let to = || Tag::public_key(Keys::generate().public_key());

    for recipients in [vec![], vec![to(), to()]] {
        let (stored, reason) = publish(&mut client, &event(&keys, 1059, "", recipients)).await;
        assert!(!stored && reason.starts_with("blocked:"));
    }
    assert!(
        publish(&mut client, &event(&keys, 1059, "", vec![to()]))
            .await
            .0
    );
}

#[tokio::test]
async fn an_event_already_expired_is_refused() {
    let (_relay, mut client) = start().await;
    let expired = event(&Keys::generate(), 445, "", vec![tag("expiration", "1")]);
    let (stored, reason) = publish(&mut client, &expired).await;
    assert!(!stored && reason.starts_with("blocked:"));
}

#[tokio::test]
async fn a_frame_that_is_no_client_message_is_answered_and_the_connection_stays_open() {
    let (_relay, mut client) = start().await;
    for frame in ["<<< not json >>>", r#"["HAVEN_UNKNOWN_VERB"]"#] {
        client
            .send(Message::Text(frame.into()))
            .await
            .expect("send");
        assert_eq!(
            next_frame(&mut client).await,
            json!(["NOTICE", "invalid client message"])
        );
    }
    assert_eq!(served(&mut client, &json!({"limit": 1})).await, 0);
}

#[tokio::test]
async fn of_two_replaceable_events_of_one_second_the_lower_id_is_kept() {
    let (_relay, mut client) = start().await;
    let at = Timestamp::from(1_700_000_000);
    for lower_first in [true, false] {
        let keys = Keys::generate();
        let list = |content: &str| {
            EventBuilder::new(Kind::from(10002), content)
                .custom_created_at(at)
                .finalize(&keys)
                .expect("sign")
        };
        let mut pair = [list("a"), list("b")];
        pair.sort_by_key(|event| event.id);
        let [lower, higher] = pair;

        if !lower_first {
            assert!(publish(&mut client, &higher).await.0);
        }
        assert!(publish(&mut client, &lower).await.0);
        assert!(!publish(&mut client, &higher).await.0);
    }
}

#[tokio::test]
async fn an_auth_answer_must_carry_the_relays_own_url() {
    let (relay, mut client) = start().await;
    let keys = Keys::generate();
    let url = relay.url().await.to_string();

    send(
        &mut client,
        &json!(["EVENT", event(&keys, 1, "", vec![Tag::protected()])]),
    )
    .await;
    let challenge = next_frame(&mut client).await;
    assert_eq!(challenge[0], "AUTH");
    let challenge = challenge[1].as_str().expect("a challenge");
    assert_eq!(next_frame(&mut client).await[0], "OK");

    let other_name = url.replace("127.0.0.1", "localhost");
    for (relay, accepted) in [(other_name.as_str(), false), (url.as_str(), true)] {
        let tags = vec![tag("challenge", challenge), tag("relay", relay)];
        send(&mut client, &json!(["AUTH", event(&keys, 22242, "", tags)])).await;
        assert!(next_frame(&mut client).await[2] == accepted, "{accepted}");
    }
}
