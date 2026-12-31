//! No MDK log record reaches Haven's log sink (Security Rule 15).
//!
//! MDK logs through `tracing`, whose fields carry values Rule 15 forbids in a
//! log, exact counts among them. They reach no sink only because Haven installs
//! no subscriber and `tracing` resolves without its `log` bridge; one dependency
//! enabling `tracing/log` would forward every MDK event into the `log` facade
//! Haven's platform loggers read. This drives a session end to end — open, mint
//! a `KeyPackage`, create, invite, join, send, receive — under the in-process
//! capture and asserts no record came from an MDK crate. Adding
//! `tracing = { version = "0.1", features = ["log"] }` to the dev-dependencies
//! turns it red.
//!
//! openmls is not MDK: it logs through `log` directly
//! (`openmls/src/ciphersuite/secret.rs:81` at the pinned rev), so its records do reach this
//! raw capture, and in the app `HavenTargetFilter` drops them
//! (`haven/rust_builder/src/api.rs`). They are this test's anchor: a capture
//! that sees a dependency's debug records is one that would see MDK's.

use haven_core::circle::CircleConfig;
use haven_core::relay::scripted_relay::ScriptedRelay;

mod helpers;
use helpers::drive::{group_messages, has_fix, ngid, sealed_by};
use helpers::{
    assert_no_needles, assert_some_line_from, capture_haven_log, invitable, joins, CircleMember,
};

const MDK_TARGETS: [&str; 6] = [
    "cgka_",
    "storage_sqlite",
    "transport_nostr",
    "marmot",
    "media_store",
    "fs_private",
];
const CIRCLE_NAME: &str = "Needle Circle Quillon";
const LATITUDE: f64 = 12.345_678_9;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_mdk_log_record_reaches_the_haven_log_sink() {
    let relay = ScriptedRelay::start();
    let mut planted = Vec::new();

    let lines = Box::pin(capture_haven_log(async {
        let bob = CircleMember::new();
        let alice = CircleMember::new();
        let created = alice
            .circle
            .create_circle(
                &alice.keys,
                vec![invitable(&bob).await],
                &CircleConfig::new(CIRCLE_NAME).with_relays([relay.url().to_owned()]),
            )
            .await
            .expect("alice creates the circle");
        let group = created.circle.mls_group_id.clone();
        planted.push(hex::encode(group.as_slice()));
        planted.push(hex::encode(ngid(&alice, &group)));

        joins(&bob, &created.welcome_events[0].event).await;

        let event = sealed_by(&alice, &group, LATITUDE).await;
        assert_eq!(group_messages(&relay).len(), 1, "the send path ran");
        planted.push(event.id.to_hex());
        let received = bob
            .circle
            .ingest_for_test(&event)
            .await
            .expect("bob receives it");
        assert!(has_fix(&received, &alice, LATITUDE), "the receive path ran");
        planted.extend([alice.pubkey_hex(), bob.pubkey_hex()]);
    }))
    .await;

    let mdk: Vec<_> = lines
        .iter()
        .filter(|l| MDK_TARGETS.iter().any(|t| l.target.starts_with(t)))
        .map(|l| &l.target)
        .collect();
    assert!(
        mdk.is_empty(),
        "MDK records reached the log sink from {mdk:?}"
    );

    assert_some_line_from(&lines, "openmls");
    planted.extend([relay.url().to_owned(), CIRCLE_NAME.to_owned()]);
    // The WebSocket stack's debug records quote every frame a send writes, and
    // like openmls's they go no further than this raw capture.
    let unexempted: Vec<_> = lines
        .iter()
        .filter(|l| {
            !["openmls", "tungstenite", "tokio_tungstenite"]
                .contains(&l.target.split("::").next().unwrap_or_default())
        })
        .cloned()
        .collect();
    assert_no_needles(
        &unexempted,
        &planted.iter().map(String::as_str).collect::<Vec<_>>(),
    );
}
