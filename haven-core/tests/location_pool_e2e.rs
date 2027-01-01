//! A create the caller names no relays for draws three of them from the
//! curated location pool: never a relay that carries the account's own identity
//! traffic, and avoiding the invitees' relays while enough others remain.
//!
//! The production pool is live here: this binary never installs the override
//! (`tests/location_pool_override.rs` does, in a process of its own), and a
//! create sends only its Welcomes, which the test seam takes to a loopback relay.
//! Every test ends on [`only_loopback_was_dialled`]: these circles name
//! production relays, and no test may reach one.

mod helpers;

use std::collections::BTreeSet;
use std::sync::OnceLock;

use haven_core::circle::{
    production_location_relays, Circle, CircleConfig, CircleError, MemberKeyPackage, RelayType,
    RELAYS_PER_NEW_CIRCLE,
};
use haven_core::nostr::mls::types::GroupId;
use haven_core::relay::dial_witness::DialWatch;
use helpers::{create_key_package_event, CircleMember};
use nostr::prelude::RelayUrl;

/// An invitee inbox outside the pool, on a host that never resolves.
const INVITEE_INBOX: &str = "wss://invitee-inbox.invalid";

/// How many creates a randomised assertion is held over. With one relay an
/// invitee lists wrongly preferred, each create would pick it with
/// probability 3/4, so a broken exclusion passes all of them with 4^-16.
const CREATES: usize = 16;

fn owned(relays: &[&str]) -> Vec<String> {
    relays.iter().map(ToString::to_string).collect()
}

/// Every relay dial of this binary, from the first device a test makes.
fn watch() -> &'static DialWatch {
    static WATCH: OnceLock<DialWatch> = OnceLock::new();
    WATCH.get_or_init(|| DialWatch::arm().unwrap_or_else(|_| panic!("this binary's only watch")))
}

/// Ends a test that created a circle with an invitee: its Welcome was sent,
/// and nothing of this binary was sent to any host but loopback. A dial is
/// named by its ordinal, never by its relay (Security Rule 15).
fn only_loopback_was_dialled() {
    let dials = watch().dials();
    assert!(!dials.is_empty(), "premise: a Welcome was sent");
    let off_loopback = dials.iter().position(|dial| {
        !RelayUrl::parse(dial).is_ok_and(|url| {
            url.host()
                .is_some_and(|host| host.to_string() == "127.0.0.1")
        })
    });
    assert_eq!(off_loopback, None, "a dial left the loopback");
}

/// Asserts `got` is `want`, in its order, naming what differs by position: a
/// relay's URL never reaches a test's output (Security Rule 15).
#[track_caller]
fn assert_relays(got: &[String], want: &[String], what: &str) {
    let differ: Vec<usize> = (0..got.len().max(want.len()))
        .filter(|&i| got.get(i) != want.get(i))
        .collect();
    assert!(differ.is_empty(), "{what}: positions {differ:?} differ");
}

/// An invitee whose relay lists are `inbox`, `read` and `write` (NIP-65).
async fn invitee(inbox: &[&str], read: &[&str], write: &[&str]) -> MemberKeyPackage {
    let member = CircleMember::new();
    MemberKeyPackage {
        key_package_event: create_key_package_event(
            member.host(),
            &member.keys,
            &owned(&[INVITEE_INBOX]),
        )
        .await,
        inbox_relays: owned(inbox),
        nip65_relays: owned(read),
        nip65_write_relays: owned(write),
    }
}

/// A create that names no relays.
async fn create(
    device: &CircleMember,
    members: Vec<MemberKeyPackage>,
) -> Result<Circle, CircleError> {
    device
        .circle
        .create_circle(&device.keys, members, &CircleConfig::new("Pool"))
        .await
        .map(|created| created.circle)
}

fn add(device: &CircleMember, relay: &str, category: RelayType) {
    device
        .circle
        .add_user_relay(relay, category)
        .expect("the relay is stored");
}

/// How many MLS groups `device` holds, whether or not a circle names them.
fn group_count(device: &CircleMember) -> usize {
    device
        .host()
        .read_groups(|groups| groups.live_group_ids().len())
}

/// A device seeded as a new install is: inbox relays from the inbox seed,
/// key-package relays from the account seed, profile relays from the profile pool.
fn seeded() -> CircleMember {
    watch();
    let device = CircleMember::new();
    device
        .circle
        .seed_relay_defaults_if_unseeded()
        .expect("the relay lists are seeded");
    device
}

fn sorted(relays: &[&String]) -> Vec<String> {
    let mut relays: Vec<String> = relays.iter().map(|relay| (*relay).clone()).collect();
    relays.sort();
    relays
}

#[tokio::test]
async fn create_with_no_relays_named_picks_three_distinct_relays_from_the_location_pool() {
    let pool = production_location_relays();
    let device = seeded();
    // More creates than the pool holds three times over: a circle's own relays
    // are not the account's identity, so earlier circles never shrink it.
    for _ in 0..4 {
        let circle = create(&device, vec![invitee(&[INVITEE_INBOX], &[], &[]).await])
            .await
            .expect("the circle is created");
        assert_eq!(circle.relays.len(), RELAYS_PER_NEW_CIRCLE);
        let distinct: BTreeSet<&String> = circle.relays.iter().collect();
        assert_eq!(
            distinct.len(),
            circle.relays.len(),
            "a relay was picked twice"
        );
        for relay in &circle.relays {
            assert!(pool.contains(relay), "a relay outside the pool was picked");
        }
        assert_relays(
            &device
                .host()
                .read_groups(|groups| groups.group_routing(&circle.mls_group_id))
                .expect("the routing component is read")
                .1,
            &circle.relays,
            "the routing component names other relays than the circle's row",
        );
        assert_relays(
            &device
                .circle
                .get_circle(&circle.mls_group_id)
                .expect("the circle is read")
                .expect("the circle is stored")
                .circle
                .relays,
            &circle.relays,
            "the stored circle names other relays than the create returned",
        );
    }
    only_loopback_was_dialled();
}

#[tokio::test]
async fn create_never_picks_a_relay_the_account_uses_for_its_identity() {
    let pool = production_location_relays();
    let host = |i: usize| pool[i].trim_start_matches("wss://").to_string();
    let device = seeded();
    // Each server under a spelling other than the pool's.
    add(
        &device,
        &format!("WSS://{}/", host(0).to_uppercase()),
        RelayType::Inbox,
    );
    add(
        &device,
        &format!("wss://{}/inbox", host(1)),
        RelayType::Inbox,
    );
    add(
        &device,
        &format!("wss://{}:443", host(2)),
        RelayType::KeyPackage,
    );
    add(&device, &pool[3], RelayType::KeyPackage);
    add(&device, &pool[4], RelayType::Profile);
    // An inbox relay the user removed has still seen the pubkey.
    add(&device, &pool[5], RelayType::Inbox);
    assert!(device
        .circle
        .remove_user_relay(&pool[5], RelayType::Inbox)
        .expect("the relay is removed"));

    let circle = create(&device, vec![invitee(&[INVITEE_INBOX], &[], &[]).await])
        .await
        .expect("the circle is created");
    assert_relays(
        &circle.relays,
        &sorted(&[&pool[6], &pool[7]]),
        "the pick is not the two relays the account does not use",
    );

    add(
        &device,
        &format!("wss://{}/kp", host(6)),
        RelayType::KeyPackage,
    );
    let circle = create(&device, Vec::new())
        .await
        .expect("the circle is created");
    assert_relays(
        &circle.relays,
        &pool[7..],
        "the pick is not the one relay the account does not use",
    );

    add(&device, &pool[7], RelayType::Profile);
    let circles = device.circle.get_circles().expect("the circles").len();
    let groups = group_count(&device);
    let ledger = device
        .circle
        .list_contaminated_relays()
        .expect("the ledger");
    assert!(matches!(
        create(&device, vec![invitee(&[INVITEE_INBOX], &[], &[]).await]).await,
        Err(CircleError::NoLocationRelay)
    ));
    assert_eq!(
        device.circle.get_circles().expect("the circles").len(),
        circles,
        "a refused create stored a circle",
    );
    assert_eq!(
        group_count(&device),
        groups,
        "a refused create made an MLS group",
    );
    assert_relays(
        &device
            .circle
            .list_contaminated_relays()
            .expect("the ledger"),
        &ledger,
        "a refused create recorded a relay",
    );
    only_loopback_was_dialled();
}

#[tokio::test]
async fn create_prefers_relays_no_invitee_lists_including_nip65_write_relays() {
    let pool = production_location_relays();
    let device = seeded();
    add(&device, &pool[0], RelayType::Inbox);
    add(&device, &pool[4], RelayType::KeyPackage);
    // Three unlisted relays remain beside one each from the invitee's inbox,
    // NIP-65 read and NIP-65 write lists: the create takes those three.
    let member = invitee(&[&pool[1]], &[&pool[2]], &[&pool[3]]).await;
    for _ in 0..CREATES {
        let circle = create(&device, vec![member.clone()])
            .await
            .expect("the circle is created");
        assert_relays(
            &circle.relays,
            &sorted(&[&pool[5], &pool[6], &pool[7]]),
            "a relay an invitee lists was picked while unlisted ones remained",
        );
    }

    // One unlisted relay remains: it, and two the invitee lists, never the
    // creator's own.
    let device = seeded();
    add(&device, &pool[0], RelayType::Inbox);
    let member = invitee(
        &[&pool[1], &pool[2]],
        &[&pool[3], &pool[4]],
        &[&pool[5], &pool[6]],
    )
    .await;
    for _ in 0..4 {
        let circle = create(&device, vec![member.clone()])
            .await
            .expect("the circle is created");
        assert_eq!(circle.relays.len(), RELAYS_PER_NEW_CIRCLE);
        assert!(
            circle.relays.contains(&pool[7]),
            "the unlisted relay was left out"
        );
        assert!(
            !circle.relays.contains(&pool[0]),
            "the creator's identity relay filled the circle",
        );
    }

    // An invite whose invitee's inbox lists the whole pool enters every pool
    // relay in the ledger as one a Welcome was routed to. A Welcome never names
    // this account's pubkey, so a later create still draws from the whole pool.
    // The invite is to a circle this device does not hold: the ledger is
    // written first, and nothing is made or sent.
    let device = seeded();
    let everywhere: Vec<&str> = pool.iter().map(String::as_str).collect();
    device
        .circle
        .add_members_driven(
            &GroupId::new(vec![7; 32]),
            &[invitee(&everywhere, &[], &[]).await],
        )
        .await
        .map(|_| ())
        .expect_err("premise: an invite to a circle this device does not hold is refused");
    let ledger = device
        .circle
        .list_contaminated_relays()
        .expect("the ledger");
    assert!(
        pool.iter().all(|relay| ledger.contains(relay)),
        "premise: the ledger holds every pool relay",
    );
    let circle = create(&device, Vec::new())
        .await
        .expect("a create after that invite still finds relays");
    assert_eq!(circle.relays.len(), RELAYS_PER_NEW_CIRCLE);
    only_loopback_was_dialled();
}

#[tokio::test]
async fn create_is_refused_when_the_accounts_own_lists_cover_the_whole_pool() {
    let pool = production_location_relays();
    let device = seeded();
    for (i, relay) in pool.iter().enumerate() {
        let category = match i % 3 {
            0 => RelayType::Inbox,
            1 => RelayType::KeyPackage,
            _ => RelayType::Profile,
        };
        add(&device, relay, category);
    }
    let ledger = device
        .circle
        .list_contaminated_relays()
        .expect("the ledger");
    let refused = create(&device, vec![invitee(&[INVITEE_INBOX], &[], &[]).await])
        .await
        .expect_err("no pool relay is left");
    assert!(matches!(refused, CircleError::NoLocationRelay));
    assert!(device.circle.get_circles().expect("the circles").is_empty());
    assert_eq!(group_count(&device), 0);
    assert_relays(
        &device
            .circle
            .list_contaminated_relays()
            .expect("the ledger"),
        &ledger,
        "a refused create recorded a relay",
    );
    // Never answered with the whole pool or the account seed: relays the
    // caller names are still the circle's.
    let named = device
        .circle
        .create_circle(
            &device.keys,
            vec![invitee(&[INVITEE_INBOX], &[], &[]).await],
            &CircleConfig::new("Named").with_relays(owned(&[INVITEE_INBOX])),
        )
        .await
        .expect("a create naming its relays")
        .circle;
    assert_relays(
        &named.relays,
        &owned(&[INVITEE_INBOX]),
        "the circle does not live where its creator said",
    );
    only_loopback_was_dialled();
}

#[tokio::test]
async fn a_picked_circle_relay_never_reaches_a_log_line() {
    let pool = production_location_relays();
    let lines = helpers::capture_haven_log_here(async {
        let device = seeded();
        for _ in 0..3 {
            create(&device, vec![invitee(&[INVITEE_INBOX], &[], &[]).await])
                .await
                .expect("the circle is created");
        }
        let covered = seeded();
        for relay in &pool {
            add(&covered, relay, RelayType::Inbox);
        }
        assert!(matches!(
            create(&covered, Vec::new()).await,
            Err(CircleError::NoLocationRelay)
        ));
    })
    .await;
    helpers::assert_some_line_from(&lines, "haven_core");
    let hosts: Vec<&str> = pool
        .iter()
        .map(|relay| relay.trim_start_matches("wss://"))
        .collect();
    let needles: Vec<&str> = pool.iter().map(String::as_str).chain(hosts).collect();
    helpers::assert_no_needles(&lines, &needles);
    only_loopback_was_dialled();
}
