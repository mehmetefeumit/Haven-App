//! Per-relay maintenance of the account's own publications over loopback
//! relays: each of the account's relays is judged by its own answer, and a
//! heal reaches exactly the relays that need it.
//!
//! The `KeyPackage` half drives [`CircleManager::maintain_key_package`], the
//! tick the app runs. The relay-list half drives the pure decision
//! ([`decide_relay_list`]) over a real per-relay read and the targeted
//! publish that follows it.

mod helpers;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use haven_core::circle::{CircleManager, RelayType};
use haven_core::relay::maintenance::{
    classify_own_slot, decide_relay_list, kp_event_d_tag, list_relay_healthy, KpMaintenanceAction,
    KpMaintenanceOutcome, RelayListDecision, RelayListPerRelay, RelayListSnapshot,
};
use haven_core::relay::scripted_relay::{Frame, ScriptedRelay, Verdict};
use haven_core::relay::{build_relay_list_event, RelayFetchOutcome, RelayManager};
use nostr::prelude::{Event, Filter, Keys, Kind, PublicKey};

use helpers::{create_key_package_event, CircleMember, ClosedMember};

const KEY_PACKAGE: Kind = Kind::Custom(30443);
/// Past MDK's retry wait for a relay that did not take a `KeyPackage`.
const AN_HOUR: Duration = Duration::from_secs(3_600);
/// Past the latest instant MDK schedules a `KeyPackage`'s refresh for.
const A_WEEK_AND_A_DAY: Duration = Duration::from_hours(8 * 24);

/// A relay that serves what it keeps, on `device`'s own `KeyPackage` list.
fn own_relay(device: &CircleMember) -> ScriptedRelay {
    let own = ScriptedRelay::start();
    own.serve_kept();
    listed(&device.circle, own.url());
    own
}

fn listed(circle: &CircleManager, url: &str) {
    circle
        .add_user_relay(url, RelayType::KeyPackage)
        .expect("an own relay");
}

async fn tick(device: &CircleMember) -> KpMaintenanceOutcome {
    device
        .circle
        .maintain_key_package()
        .await
        .expect("the tick runs")
}

fn key_packages_on(relay: &ScriptedRelay) -> Vec<Event> {
    relay
        .published()
        .into_iter()
        .filter(|event| event.kind == KEY_PACKAGE)
        .collect()
}

/// One read of each of `relays` for `author`'s `KeyPackage` events.
async fn read_slot(author: PublicKey, relays: &[String]) -> Vec<RelayFetchOutcome> {
    let filter = Filter::new().kind(KEY_PACKAGE).author(author).limit(64);
    RelayManager::new()
        .fetch_events_per_relay(filter, relays)
        .await
        .expect("the read runs")
}

// ── The KeyPackage, relay by relay ───────────────────────────────────────────

/// B fell back to serving the package the current one replaced while A serves
/// the current one: the tick sends B the current event, byte for byte, in the
/// same slot, and sends A nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_partial_drop_heals_the_relay_behind_and_leaves_the_other_untouched() {
    let device = CircleMember::new();
    let (a, b) = (own_relay(&device), own_relay(&device));
    tick(&device).await;
    let first = key_packages_on(&b).pop().expect("premise: published");
    device.clocks.advance(A_WEEK_AND_A_DAY);
    tick(&device).await;
    let current = key_packages_on(&a).pop().expect("premise: published");
    assert!(
        current.id != first.id && key_packages_on(&b).last() == Some(&current),
        "premise: both relays took the replacement"
    );

    let behind = Arc::new(AtomicBool::new(true));
    let serving_old = Arc::clone(&behind);
    b.answer(
        move |_| serving_old.load(Ordering::SeqCst),
        vec![Frame::Event(first), Frame::Eose],
    );
    let offers = (a.offers(), b.offers());
    device.clocks.advance(AN_HOUR);
    let healed = tick(&device).await;

    assert_eq!(
        (a.offers(), b.offers()),
        (offers.0, offers.1 + 1),
        "the heal goes to B, once, and A is sent nothing"
    );
    let sent = key_packages_on(&b).pop().expect("the heal");
    assert!(
        sent.as_json() == current.as_json(),
        "a heal is the signed event A serves, byte for byte"
    );
    assert_eq!(healed.action, KpMaintenanceAction::RepublishedStableD);
    assert_eq!(healed.relays_healed, 1);

    behind.store(false, Ordering::SeqCst);
    device.clocks.advance(AN_HOUR);
    let after = tick(&device).await;
    assert_eq!(after.action, KpMaintenanceAction::AlreadyHealthy);
    assert_eq!(after.canonical_on_relays, 2, "both serve the current one");
    assert_eq!((a.offers(), b.offers()), (offers.0, offers.1 + 1));
}

/// A relay nobody listens at beside a healthy one: no error, nothing sent to
/// the healthy one, and the dead one is counted out of the responders.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_relay_that_does_not_respond_beside_a_healthy_one_is_no_error_and_no_republish() {
    let device = CircleMember::new();
    let a = own_relay(&device);
    listed(&device.circle, "ws://127.0.0.1:1");
    tick(&device).await;
    assert_eq!(key_packages_on(&a).len(), 1, "premise: A took the package");

    device.clocks.advance(AN_HOUR);
    let outcome = tick(&device).await;

    assert_eq!((outcome.relays_targeted, outcome.responders_probed), (2, 1));
    assert_eq!(outcome.relay_errors, 0);
    assert_eq!(outcome.action, KpMaintenanceAction::AlreadyHealthy);
    assert!(outcome.published_current);
    assert_eq!(a.offers(), 1, "the healthy relay is sent nothing again");
}

/// One malformed entry, read first, does not cost the live relay its answer:
/// the read still judges the live one, and the malformed one is neither found
/// empty nor behind, so no heal is ever aimed at it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_malformed_url_beside_a_live_relay_does_not_collapse_the_read() {
    let device = CircleMember::new();
    let live = own_relay(&device);
    tick(&device).await;
    let current = key_packages_on(&live).pop().expect("premise: published");
    let own = device.keys.public_key();

    let answers = read_slot(own, &["not-a-relay-url".to_owned(), live.url().to_owned()]).await;

    let responders: Vec<&RelayFetchOutcome> =
        answers.iter().filter(|answer| answer.responded).collect();
    assert_eq!(responders.len(), 1, "the live relay alone responded");
    assert!(
        responders[0].relay_url == live.url()
            && responders[0].drained
            && responders[0]
                .events
                .iter()
                .any(|event| event.id == current.id),
        "the live relay's answer was lost beside a malformed entry"
    );
    let state = device
        .host()
        .key_package_state()
        .await
        .expect("the record is read");
    let read = classify_own_slot(&answers, &own, &state);
    assert!(
        read.provision.is_none()
            && read.empty.is_empty()
            && read.stale.is_empty()
            && read.foreign.is_empty(),
        "a healthy relay beside a malformed entry asked for a heal"
    );
}

/// The first tick gives the store its slot and publishes into it; the next
/// one, finding the slot served, does nothing. A slot in which another live
/// client of the account publishes is not taken: that client's package stands.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_first_tick_takes_a_slot_of_its_own_and_the_next_does_nothing() {
    let device = CircleMember::new();
    let other = ClosedMember {
        keys: device.keys.clone(),
        dir: tempfile::TempDir::new().expect("temp dir"),
        clocks: helpers::drive::MemberClocks::held(),
    }
    .opened();
    let own = own_relay(&device);
    let others = create_key_package_event(other.host(), &other.keys, &[own.url().to_owned()]).await;
    let accepted = RelayManager::new()
        .publish_event(&others, &[own.url().to_owned()])
        .await
        .expect("the other client publishes")
        .accepted_by;
    assert_eq!(accepted.len(), 1, "premise: the relay serves it");

    let first = tick(&device).await;
    assert_eq!(first.action, KpMaintenanceAction::RepublishedStableD);
    let served = key_packages_on(&own);
    assert_eq!(served.len(), 2, "one package published beside the other's");
    assert!(
        kp_event_d_tag(&served[1]).is_some()
            && kp_event_d_tag(&served[1]) != kp_event_d_tag(&others),
        "the other client's slot was taken"
    );

    let offers = own.offers();
    device.clocks.advance(AN_HOUR);
    let second = tick(&device).await;
    assert_eq!(second.action, KpMaintenanceAction::AlreadyHealthy);
    assert_eq!(own.offers(), offers, "the served slot is left alone");
}

/// The relay a heal reaches is the configured entry, character for character:
/// a respelling between the stored list, the read and the record would leave
/// that relay never healed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_heal_target_is_the_configured_entry_verbatim() {
    let device = CircleMember::new();
    let (a, b) = (own_relay(&device), own_relay(&device));
    b.on_publish(|_| Verdict::Refuse("blocked: not now".to_owned()));
    tick(&device).await;
    let configured = device
        .circle
        .list_user_relays(RelayType::KeyPackage)
        .expect("the own list is read");
    let accepted = || async {
        device
            .host()
            .key_package_state()
            .await
            .expect("the record is read")
            .accepted
            .into_iter()
            .map(|relay| relay.0)
            .collect::<Vec<String>>()
    };
    assert!(
        accepted().await == [a.url()],
        "premise: A took the package and B refused it"
    );

    b.on_publish(|_| Verdict::Keep);
    device.clocks.advance(AN_HOUR);
    let healed = tick(&device).await;

    assert_eq!(healed.relays_healed, 1);
    assert_eq!((a.offers(), b.offers()), (1, 2), "B alone is asked again");
    assert!(
        accepted().await == configured,
        "a relay is recorded under another spelling than the configured one"
    );
    let answers = read_slot(device.keys.public_key(), &configured).await;
    assert!(
        answers.len() == 2
            && answers
                .iter()
                .all(|answer| configured.contains(&answer.relay_url) && answer.events.len() == 1),
        "each configured relay serves the package under its configured spelling"
    );
}

// ── The relay list ───────────────────────────────────────────────────────────

/// A relay-list event's `["relay", <url>]` URLs.
fn list_urls(event: &Event) -> Vec<String> {
    event
        .tags
        .iter()
        .filter_map(|tag| {
            let tag = tag.as_slice();
            (tag.len() >= 2 && tag[0] == "relay").then(|| tag[1].clone())
        })
        .collect()
}

/// What each of `relays` serves of `author`'s inbox relay list, judged
/// against `configured`.
async fn list_snapshot(
    manager: &RelayManager,
    author: PublicKey,
    relays: &[String],
    configured: &[String],
) -> RelayListSnapshot {
    let filter = Filter::new()
        .kind(Kind::InboxRelays)
        .author(author)
        .limit(4);
    let responders = manager
        .fetch_events_per_relay(filter, relays)
        .await
        .expect("the read runs")
        .iter()
        .filter(|answer| answer.responded)
        .map(|answer| {
            let on_relay = answer
                .events
                .iter()
                .max_by_key(|event| event.created_at.as_secs())
                .map(list_urls)
                .unwrap_or_default();
            RelayListPerRelay {
                relay_url: answer.relay_url.clone(),
                own: true,
                healthy: list_relay_healthy(&on_relay, configured),
            }
        })
        .collect();
    RelayListSnapshot {
        reset_acknowledged: true,
        publish_enabled: true,
        responders,
        configured_relays: configured.to_vec(),
    }
}

/// A serves the full list and B one that names A alone: the list is sent to
/// B only, and what it is sent is the full set.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_relay_list_that_drifted_on_one_relay_heals_that_one_with_the_full_set() {
    let (a, b) = (ScriptedRelay::start(), ScriptedRelay::start());
    for relay in [&a, &b] {
        relay.serve_kept();
    }
    let configured = vec![a.url().to_owned(), b.url().to_owned()];
    let keys = Keys::generate();
    let manager = RelayManager::new();
    let list = |relays: &[String], at: i64| {
        build_relay_list_event(&keys, RelayType::Inbox, relays, Some(at)).expect("a list")
    };
    for (relay, event) in [
        (&a, list(&configured, 1_000_000)),
        (&b, list(&configured[..1], 1_000_001)),
    ] {
        let stored = manager
            .publish_event(&event, &[relay.url().to_owned()])
            .await
            .expect("the list is sent");
        assert_eq!(stored.accepted_by.len(), 1, "premise: the relay serves it");
    }

    let drifted = list_snapshot(&manager, keys.public_key(), &configured, &configured).await;
    assert_eq!(drifted.responders.len(), 2);
    let RelayListDecision::Republish { targets } = decide_relay_list(&drifted) else {
        panic!("a drifted relay asks for a republish");
    };
    assert!(targets == configured[1..], "the heal goes to B only");

    let healed = manager
        .publish_event(&list(&configured, 2_000_000), &targets)
        .await
        .expect("the heal is sent");
    assert_eq!(healed.accepted_by.len(), 1);
    assert_eq!((a.offers(), b.offers()), (1, 2));

    let after = list_snapshot(&manager, keys.public_key(), &configured, &configured).await;
    assert!(
        after.responders.len() == 2 && after.responders.iter().all(|relay| relay.healthy),
        "B does not serve the full set"
    );
    assert!(
        decide_relay_list(&after) == RelayListDecision::NoOp,
        "the list is still behind somewhere"
    );
}
