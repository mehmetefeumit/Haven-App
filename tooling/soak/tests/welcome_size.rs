//! How wide a circle can grow before its next Welcome is too large for a relay,
//! and that Haven refuses the invite or the create that would cross it.
//!
//! A Welcome carries the circle's whole ratchet tree, and its NIP-59 gift wrap
//! grows in NIP-44 padding steps as the roster does. strfry refuses an event
//! larger than its `maxEventSize`, 65 536 bytes by default and in the hermetic
//! `tooling/e2e/strfry.conf`, and nothing shrinks or splits a Welcome. So the
//! product refuses, before anything leaves the device, an invite or a create
//! whose Welcome is larger than `haven_core::relay::RELAY_EVENT_CAP`
//! (`CircleError::CircleFull`): the circle has no room for everyone it would
//! add (`docs/MDK_UPSTREAM_TRACKER.md`, row T-WELCOME-SIZE-CAP).
//!
//! This pins where that boundary is today, through the product's own path —
//! the create, then one `Publishing::add_members` per invitee as an admin
//! inviting people makes them, every relay accepting — so a protocol, MDK or
//! padding change that moves it fails here; and it proves the refusal leaves
//! nothing behind. S29 grows a circle to 50 over real relays; this needs no
//! relay, so it reaches the boundary itself.
//!
//! Rule 15: no size, count, key or identifier is rendered by any assertion.

use haven_core::circle::{CircleConfig, CircleError, CircleManager, MemberKeyPackage};
use haven_core::location::LocationMessage;
use haven_core::nostr::mls::types::{EpochState, FanoutId, GroupId, MessageId};
use haven_core::nostr::mls::ChangeNote;
use haven_core::relay::fanout::scripted::Accepting;
use haven_core::relay::fanout::{DriveMode, LocationSeal, Publishing, WallClock};
use haven_core::relay::maintenance::build_kp_maintenance_events;
use haven_core::relay::RELAY_EVENT_CAP;
use nostr::{JsonUtil as _, Keys};
use tempfile::TempDir;

/// The widest roster whose Welcome still fits under [`RELAY_EVENT_CAP`],
/// grown one invitee at a time.
const WIDEST_THAT_FITS: usize = 59;

/// The most invitees a create's founding Welcomes fit under
/// [`RELAY_EVENT_CAP`] with: each carries a group secret per invitee, so a
/// circle founded with everyone at once reaches the cap sooner than one grown.
const MOST_FOUNDING_INVITEES_THAT_FIT: usize = 40;

/// A relay address a circle may name; nothing here dials it.
const GROUP_RELAY: &str = "wss://group.example.com";

/// The key package of an invitee with a store of its own.
async fn invitee() -> MemberKeyPackage {
    let dir = TempDir::new().expect("a store directory");
    let keys = Keys::generate();
    let manager = CircleManager::new_unencrypted(dir.path(), &keys).expect("a store");
    let key_package_event = build_kp_maintenance_events(
        manager.session(),
        &keys,
        &["wss://kp.example.com".to_owned()],
        None,
        None,
    )
    .await
    .expect("a key package")
    .event;
    MemberKeyPackage {
        key_package_event,
        inbox_relays: vec!["wss://inbox.example.com".to_owned()],
        nip65_relays: Vec::new(),
        nip65_write_relays: Vec::new(),
    }
}

async fn invitees(n: usize) -> Vec<MemberKeyPackage> {
    let mut all = Vec::with_capacity(n);
    for _ in 0..n {
        all.push(invitee().await);
    }
    all
}

/// The product's driver over `transport`, every relay accepting.
const fn driver(transport: &Accepting) -> Publishing<'_, Accepting> {
    Publishing {
        fanout: transport,
        publisher: transport,
        clock: &WallClock,
        deadline_ms: None,
        mode: &DriveMode::Full,
    }
}

/// Everything a refused invite could have left behind in its circle.
#[derive(PartialEq, Eq)]
struct Standing {
    roster: Vec<String>,
    epoch: u64,
    stable: bool,
    staged_without_record: bool,
    records: Vec<FanoutId>,
    welcome_records: Vec<MessageId>,
    outstanding_welcomes: Vec<MessageId>,
    queued: usize,
    notes: Vec<ChangeNote>,
}

async fn standing(admin: &CircleManager, group: &GroupId) -> Standing {
    let session = admin.session();
    let mut roster = session.member_pubkeys(group).await.expect("the roster");
    roster.sort();
    Standing {
        roster,
        epoch: admin.group_epoch(group).await.expect("the epoch"),
        stable: matches!(
            session.epoch_state(group).await,
            Some(EpochState::Stable { .. })
        ),
        staged_without_record: session.staged_without_fanout_for_test(group).await,
        records: session.fanout_ids_for_test(group).await.expect("records"),
        welcome_records: session
            .welcome_record_ids_for_test(group)
            .await
            .expect("Welcome records"),
        outstanding_welcomes: session
            .outstanding_welcome_ids_for_test()
            .await
            .expect("outstanding Welcomes"),
        queued: session
            .queued_intent_count_for_test(group)
            .await
            .expect("the queue"),
        notes: session.peek_change_notes(group),
    }
}

/// Asks the driver to invite `members` and requires the typed refusal, with
/// nothing sent and the circle as it was.
async fn refused(admin: &CircleManager, group: &GroupId, members: &[MemberKeyPackage], what: &str) {
    let before = standing(admin, group).await;
    let transport = Accepting::default();
    let answer = driver(&transport).add_members(admin, group, members).await;
    assert!(
        matches!(answer, Err(CircleError::CircleFull)),
        "{what}: an invite whose Welcome no relay takes was not refused as the circle being \
         full — if a protocol, MDK or padding change moved the boundary, measure it and move \
         WIDEST_THAT_FITS with the T-WELCOME-SIZE-CAP row and docs/SOAK_LANE.md"
    );
    assert!(
        transport.sent().is_empty() && transport.handed().is_empty(),
        "{what}: a refused invite reached a transport"
    );
    let after = standing(admin, group).await;
    assert!(
        before.stable && after.stable,
        "{what}: the circle is not stable"
    );
    assert!(
        before == after,
        "{what}: the refused invite left a trace — a record, a Welcome, a queued change, a note, \
         or a roster or epoch change"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_invite_is_refused_whole_from_the_first_roster_whose_welcome_no_relay_takes() {
    let admin_dir = TempDir::new().expect("a store directory");
    let admin_keys = Keys::generate();
    let admin = CircleManager::new_unencrypted(admin_dir.path(), &admin_keys).expect("a store");
    let created = admin
        .create_circle(
            &admin_keys,
            vec![invitee().await],
            &CircleConfig::new("Welcome size").with_relays(vec![GROUP_RELAY.to_owned()]),
        )
        .await
        .expect("the circle is created");
    let group = created.circle.mls_group_id.clone();
    // The founding Welcome is delivered from its record, so each Add below
    // hands out its own Welcome alone.
    admin.land_staged_for_test().await;
    // `sizes[n]` is the wrap of the Welcome that brought the roster to n + 2.
    let mut sizes = vec![created
        .welcome_events
        .first()
        .expect("a founding Welcome")
        .event
        .as_json()
        .len()];
    let add_one = async |sizes: &mut Vec<usize>| {
        let member = invitee().await;
        let invited = member.key_package_event.pubkey.to_hex();
        let (_, welcomes) = admin
            .add_members_for_test(&group, &[member])
            .await
            .expect("the Add lands");
        let [welcome] = welcomes.as_slice() else {
            panic!("one Add of one member sends one Welcome");
        };
        sizes.push(welcome.as_json().len());
        invited
    };
    while sizes.len() + 2 < WIDEST_THAT_FITS {
        add_one(&mut sizes).await;
    }

    // Two at once would make the roster one past the widest: one commit adds
    // both, so neither is invited.
    refused(&admin, &group, &invitees(2).await, "two invited at once").await;
    // One fits, and is invited, after the refusal left nothing in the way.
    let last_in = add_one(&mut sizes).await;
    // One more does not.
    refused(
        &admin,
        &group,
        &[invitee().await],
        "the first that does not fit",
    )
    .await;

    assert!(
        sizes.windows(2).all(|pair| pair[0] <= pair[1]),
        "a Welcome must never shrink as the roster grows, or the boundary is not a boundary"
    );
    assert!(
        sizes[WIDEST_THAT_FITS - 2] <= RELAY_EVENT_CAP,
        "the widest roster whose Welcome fits RELAY_EVENT_CAP is no longer {WIDEST_THAT_FITS}: \
         measure the new boundary, then move WIDEST_THAT_FITS, the T-WELCOME-SIZE-CAP row in \
         docs/MDK_UPSTREAM_TRACKER.md and docs/SOAK_LANE.md's S29 section together"
    );

    // The refusals held nothing: the circle seals, removes and invites again.
    let transport = Accepting::default();
    let sealed = driver(&transport)
        .seal_location(&admin, &group, &LocationMessage::new(1.0, 2.0))
        .await
        .expect("the seal runs");
    assert!(
        matches!(sealed.seal, LocationSeal::Sealed { .. }),
        "a location is not sealed for a circle an invite was refused for"
    );
    admin
        .remove_members_for_test(&group, &[last_in])
        .await
        .expect("a removal lands after the refusal");
    add_one(&mut sizes).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_create_whose_founding_welcome_no_relay_takes_is_refused_and_makes_nothing() {
    let admin_dir = TempDir::new().expect("a store directory");
    let admin_keys = Keys::generate();
    let admin = CircleManager::new_unencrypted(admin_dir.path(), &admin_keys).expect("a store");
    let config = CircleConfig::new("Welcome size").with_relays(vec![GROUP_RELAY.to_owned()]);
    let mut members = invitees(MOST_FOUNDING_INVITEES_THAT_FIT + 1).await;

    let transport = Accepting::default();
    let answer = driver(&transport)
        .create_circle(&admin, &admin_keys, members.clone(), &config)
        .await;
    assert!(
        matches!(answer, Err(CircleError::CircleFull)),
        "a create whose founding Welcome no relay takes was not refused as the circle being \
         full — if a protocol, MDK or padding change moved the boundary, measure it and move \
         MOST_FOUNDING_INVITEES_THAT_FIT with the T-WELCOME-SIZE-CAP row and docs/SOAK_LANE.md"
    );
    assert!(
        transport.sent().is_empty() && transport.handed().is_empty(),
        "a refused create reached a transport"
    );
    assert!(
        admin.get_circles().await.expect("the circles").is_empty()
            && admin
                .session()
                .outstanding_welcome_ids_for_test()
                .await
                .expect("outstanding Welcomes")
                .is_empty(),
        "a refused create left a circle or a Welcome behind"
    );

    // One fewer fits, and is created after the refusal left nothing in the way.
    members.pop();
    let created = driver(&transport)
        .create_circle(&admin, &admin_keys, members, &config)
        .await;
    assert!(
        created.is_ok_and(|created| created.welcomes_sent == created.welcomes_total),
        "the largest create whose founding Welcomes fit was not made and delivered — if the \
         boundary moved, measure it and move MOST_FOUNDING_INVITEES_THAT_FIT with the \
         T-WELCOME-SIZE-CAP row and docs/SOAK_LANE.md"
    );
}
