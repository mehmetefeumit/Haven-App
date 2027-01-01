//! `KeyPackage` discovery reads the invitee's NIP-65 WRITE-capable relays and
//! nothing retired (Marmot `transports/nostr.md:293-302`).
//!
//! Every relay here records the REQ filters it is sent, so the assertions are
//! about what Haven ASKED, not merely what came back: the invitee's
//! `KeyPackage` is stored on the read-only relay too, and a fetch that went
//! there would still find it.

mod helpers;

use std::sync::{Arc, Mutex, OnceLock};

use haven_core::relay::scripted_relay::ScriptedRelay;
use haven_core::relay::{set_discovery_relays_for_test, RelayManager};
use nostr::prelude::{Event, EventBuilder, Filter, FinalizeEvent as _, Keys, Kind, PublicKey, Tag};

use helpers::{create_key_package_event, CircleMember};

/// A relay that serves what it is sent and records every filter it is asked.
struct Relay {
    relay: ScriptedRelay,
    asked: Arc<Mutex<Vec<Filter>>>,
}

impl Relay {
    fn start() -> Self {
        let relay = ScriptedRelay::start();
        relay.serve_kept();
        let asked: Arc<Mutex<Vec<Filter>>> = Arc::default();
        let seen = Arc::clone(&asked);
        // Matches nothing, so the relay still answers from what it kept.
        relay.answer(
            move |filter| {
                seen.lock().expect("the filters").push(filter.clone());
                false
            },
            Vec::new(),
        );
        Self { relay, asked }
    }

    fn asked(&self) -> Vec<Filter> {
        self.asked.lock().expect("the filters").clone()
    }

    async fn store(&self, event: &Event) {
        let accepted = RelayManager::new()
            .publish_event(event, &[self.relay.url().to_owned()])
            .await
            .expect("the relay is sent it")
            .accepted_by;
        assert_eq!(accepted.len(), 1, "premise: the relay took the event");
    }
}

/// The discovery plane is process-wide (`set_discovery_relays_for_test` is
/// one-shot), so its one relay serves every test.
fn discovery() -> &'static Relay {
    static DISCOVERY: OnceLock<Relay> = OnceLock::new();
    DISCOVERY.get_or_init(|| {
        let discovery = Relay::start();
        set_discovery_relays_for_test(vec![discovery.relay.url().to_owned()])
            .expect("install discovery");
        discovery
    })
}

/// An invitee whose `KeyPackage` sits on both relays, and whose NIP-65 list
/// marks one read-only and the other write-only.
async fn invitee(read: &Relay, write: &Relay) -> (Keys, Event) {
    let device = CircleMember::new();
    let key_package =
        create_key_package_event(device.host(), &device.keys, &[write.relay.url().to_owned()])
            .await;
    read.store(&key_package).await;
    write.store(&key_package).await;
    let relay_list = EventBuilder::new(Kind::RelayList, "")
        .tags([
            Tag::parse(["r", read.relay.url(), "read"]).expect("a tag"),
            Tag::parse(["r", write.relay.url(), "write"]).expect("a tag"),
        ])
        .finalize(&device.keys)
        .expect("sign the relay list");
    discovery().store(&relay_list).await;
    (device.keys, key_package)
}

fn by(filter: &Filter, author: &PublicKey) -> bool {
    filter
        .authors
        .as_ref()
        .is_some_and(|authors| authors.contains(author))
}

fn asks_for(filter: &Filter, kind: u16) -> bool {
    filter
        .kinds
        .as_ref()
        .is_some_and(|kinds| kinds.contains(&Kind::from(kind)))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn kp_fetch_uses_write_capable_set_only() {
    discovery();
    let (read, write) = (Relay::start(), Relay::start());
    let (keys, key_package) = invitee(&read, &write).await;

    let fetched = RelayManager::new()
        .fetch_keypackage(&keys.public_key().to_hex())
        .await
        .expect("the fetch runs")
        .expect("the key package is found");

    assert!(fetched.id == key_package.id, "another package was found");
    assert!(
        write
            .asked()
            .iter()
            .any(|filter| by(filter, &keys.public_key()) && asks_for(filter, 30443)),
        "the key package is asked for on the write-capable relay"
    );
    assert!(
        read.asked().is_empty(),
        "a read-only relay is never asked for the invitee's key package"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_10051_or_443_req_issued() {
    discovery();
    let (read, write) = (Relay::start(), Relay::start());
    let (keys, _key_package) = invitee(&read, &write).await;

    RelayManager::new()
        .fetch_keypackage(&keys.public_key().to_hex())
        .await
        .expect("the fetch runs")
        .expect("the key package is found");

    let asked: Vec<Filter> = [discovery(), &read, &write]
        .iter()
        .flat_map(|relay| relay.asked())
        .filter(|filter| by(filter, &keys.public_key()))
        .collect();
    assert!(
        asked.iter().any(|filter| asks_for(filter, 10002))
            && asked.iter().any(|filter| asks_for(filter, 30443)),
        "the relay list and the key package were really asked for"
    );
    for retired in [10051, 443] {
        assert!(
            !asked.iter().any(|filter| asks_for(filter, retired)),
            "kind {retired} is retired and must never be requested"
        );
    }
}
