//! `KeyPackage` rotation, end to end over loopback relays.
//!
//! A `KeyPackage` carries an MLS lifetime, and an inviter refuses one that
//! has run out, so a package is replaced in its own slot long before then.
//! What these tests hold is that the replacement is new material under the
//! slot inviters already know, that it wins that slot on every relay, that
//! healing a relay moves no schedule, and that the key a package leaves
//! behind opens nothing once it is deleted.
//!
//! Every tick is [`CircleManager::maintain_key_package`], the one the app
//! runs; the device's clock is stepped where a user would have waited.

mod helpers;

use std::time::Duration;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use cgka_engine::key_package::{key_package_metadata, KeyPackageMetadata};
use cgka_traits::maintenance::KeyPackageLifecycleState;
use haven_core::circle::{CircleConfig, CircleError, MemberKeyPackage, RelayType};
use haven_core::nostr::mls::types::KeyPackageAdmission;
use haven_core::relay::maintenance::{
    is_conformant_slot_id, key_package_from_event, kp_event_d_tag, kp_event_is_pre_migration,
    KpMaintenanceAction, KpMaintenanceOutcome,
};
use haven_core::relay::scripted_relay::{Frame, ScriptedRelay};
use haven_core::relay::{RelayManager, VerifiedEvent};
use nostr::prelude::{Event, EventBuilder, FinalizeEvent as _, Kind, Tag, Timestamp};
use openmls::prelude::tls_codec::Deserialize as _;
use openmls::prelude::{MlsMessageBodyIn, MlsMessageIn, ProtocolVersion};
use openmls_rust_crypto::RustCrypto;

use helpers::{create_key_package_event, CircleMember, ClosedMember};

const KEY_PACKAGE: Kind = Kind::Custom(30443);
const DAY_SECS: u64 = 86_400;
/// Past the spacing of two passes, and far short of anything else due.
const A_MINUTE: Duration = Duration::from_secs(60);
/// Past MDK's longest wait before it sends an unacknowledged package again.
const AN_HOUR: Duration = Duration::from_secs(3_600);
/// Before the earliest instant MDK schedules a package's refresh for.
const FIVE_DAYS: Duration = Duration::from_secs(5 * DAY_SECS);
/// Past the latest instant MDK schedules a package's refresh for.
const EIGHT_DAYS: Duration = Duration::from_secs(8 * DAY_SECS);
/// Past a minted package's `not_after`, whatever second it was minted in.
const THIRTY_ONE_DAYS: Duration = Duration::from_secs(31 * DAY_SECS);

/// A relay that serves what it keeps, on `device`'s own `KeyPackage` list.
fn own_relay(device: &CircleMember) -> ScriptedRelay {
    let own = ScriptedRelay::start();
    own.serve_kept();
    device
        .circle
        .add_user_relay(own.url(), RelayType::KeyPackage)
        .expect("an own relay");
    own
}

async fn tick(device: &CircleMember) -> KpMaintenanceOutcome {
    device
        .circle
        .maintain_key_package()
        .await
        .expect("the tick runs")
}

async fn tick_after(device: &CircleMember, wait: Duration) -> KpMaintenanceOutcome {
    device.clocks.advance(wait);
    tick(device).await
}

fn key_packages_on(relay: &ScriptedRelay) -> Vec<Event> {
    relay
        .published()
        .into_iter()
        .filter(|event| event.kind == KEY_PACKAGE)
        .collect()
}

/// MDK's record of `device`'s `KeyPackage`. It holds private material:
/// compared, never printed.
async fn record(device: &CircleMember) -> KeyPackageLifecycleState {
    device
        .host()
        .reading()
        .await
        .expect("the session reads")
        .key_package_maintenance_status()
        .unwrap_or_else(|_| panic!("the record is read"))
        .expect("a package is tracked")
}

fn metadata_of(event: &Event) -> KeyPackageMetadata {
    key_package_metadata(&key_package_from_event(event).expect("a package"))
        .unwrap_or_else(|_| panic!("the package is read"))
}

/// The public key a Welcome for the package in `event` is sealed to.
fn init_key(event: &Event) -> Vec<u8> {
    let bytes = BASE64.decode(&event.content).expect("base64");
    let MlsMessageBodyIn::KeyPackage(package) = MlsMessageIn::tls_deserialize_exact(&bytes)
        .expect("a framed MLS message")
        .extract()
    else {
        panic!("the content is a KeyPackage");
    };
    package
        .validate(&RustCrypto::default(), ProtocolVersion::Mls10)
        .expect("the package validates")
        .hpke_init_key()
        .as_slice()
        .to_vec()
}

/// The event in `device`'s own slot as another writer of the account would
/// sign it, dated `created_at`.
fn foreign_in_slot(device: &CircleMember, like: &Event, created_at: u64) -> Event {
    EventBuilder::new(KEY_PACKAGE, like.content.clone())
        .tags(like.tags.iter().cloned())
        .custom_created_at(Timestamp::from_secs(created_at))
        .finalize(&device.keys)
        .expect("signed")
}

async fn puts(relay: &ScriptedRelay, event: &Event) {
    let sent = RelayManager::new()
        .publish_event(event, &[relay.url().to_owned()])
        .await
        .expect("the event is sent");
    assert_eq!(sent.accepted_by.len(), 1, "premise: the relay serves it");
}

// ── Replaced in its slot, at its refresh ─────────────────────────────────────

/// A package whose refresh is due is replaced by new material in the slot it
/// was published in, so an inviter that knows the slot finds the new one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn past_threshold_package_is_reminted_into_the_same_slot() {
    let device = CircleMember::new();
    let own = own_relay(&device);
    tick(&device).await;

    let outcome = tick_after(&device, EIGHT_DAYS).await;

    assert_eq!(outcome.action, KpMaintenanceAction::RotatedExpiringMaterial);
    let published = key_packages_on(&own);
    let [first, second] = published.as_slice() else {
        panic!("one package, and one replacement");
    };
    assert!(
        kp_event_d_tag(first).is_some() && kp_event_d_tag(first) == kp_event_d_tag(second),
        "the replacement is in another slot than the package it replaces"
    );
    assert!(first.content != second.content, "the same bytes again");
    assert!(second.created_at > first.created_at);
    assert!(
        init_key(first) != init_key(second),
        "the replacement is opened by the key of the package it replaces"
    );
}

/// A relay that fell back to an older publication is sent the tracked event
/// again, and the package's own schedule and lifetime stay where they were.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_heal_republishes_the_tracked_event_and_the_rotation_clock_does_not_move() {
    let device = CircleMember::new();
    let own = own_relay(&device);
    tick(&device).await;
    tick_after(&device, EIGHT_DAYS).await;
    let published = key_packages_on(&own);
    let [first, second] = published.as_slice() else {
        panic!("premise: a package and its replacement");
    };
    let before = record(&device).await;
    assert!(
        before.refresh_at.is_some(),
        "premise: a refresh is scheduled"
    );
    own.answer(|_| true, vec![Frame::Event(first.clone()), Frame::Eose]);

    let healed = tick_after(&device, AN_HOUR).await;

    assert_eq!(healed.action, KpMaintenanceAction::RepublishedStableD);
    assert!(
        key_packages_on(&own)[2..] == [second.clone()],
        "a heal is the tracked event, once"
    );
    let after = record(&device).await;
    assert!(
        after.refresh_at == before.refresh_at
            && after.current_not_after == before.current_not_after
            && after.current_key_package_ref == before.current_key_package_ref,
        "a heal moved the package's schedule"
    );
}

/// The package going to a relay added later is the same package: its refresh
/// stays when it was, and it is then replaced on both.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn publishing_to_an_added_relay_does_not_reset_the_rotation_clock() {
    let device = CircleMember::new();
    let own = own_relay(&device);
    tick(&device).await;
    let before = record(&device).await;
    let refresh = before
        .refresh_at
        .expect("premise: a refresh is scheduled")
        .0;

    let added = own_relay(&device);
    tick_after(&device, FIVE_DAYS).await;
    assert!(
        key_packages_on(&added) == key_packages_on(&own)[..1],
        "premise: the added relay took the same package, once"
    );
    let after = record(&device).await;
    assert!(
        after.refresh_at == before.refresh_at
            && after.current_not_after == before.current_not_after,
        "a later publication moved the package's schedule"
    );

    let now = cgka_traits::maintenance::WallClock::now(&*device.clocks).0;
    let due = Duration::from_secs(refresh - now + 1);
    let outcome = tick_after(&device, due).await;
    assert_eq!(outcome.action, KpMaintenanceAction::RotatedExpiringMaterial);
    assert!(
        key_packages_on(&own).last() == key_packages_on(&added).last(),
        "both relays take the replacement at the original refresh"
    );
}

/// After the storage reset the account's own pre-reset package is still on
/// its relays, in its old slot. The slot is adopted, recognised as this
/// account's own by the pre-migration proof, and refilled in place: one slot,
/// now serving a current package.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reset_account_replaces_its_old_slot_in_place() {
    let device = CircleMember::new();
    let own = own_relay(&device);
    let old_slot = "c".repeat(64);
    let pre_reset = EventBuilder::new(
        KEY_PACKAGE,
        BASE64.encode(helpers::twin_key_packages::pre_migration(&device.keys)),
    )
    .tags([Tag::identifier(old_slot.clone())])
    .custom_created_at(Timestamp::from_secs(1_700_000_000))
    .finalize(&device.keys)
    .expect("signed");
    assert!(kp_event_is_pre_migration(&pre_reset), "premise");
    puts(&own, &pre_reset).await;

    tick(&device).await;
    tick_after(&device, AN_HOUR).await;

    let published = key_packages_on(&own);
    assert_eq!(published.len(), 2, "one replacement, in one slot");
    let replacement = &published[1];
    assert!(
        kp_event_d_tag(replacement).as_deref() == Some(old_slot.as_str()),
        "the replacement left the old slot's package standing"
    );
    assert!(!kp_event_is_pre_migration(replacement));
    assert!(replacement.created_at > pre_reset.created_at);
}

// ── A replacement wins its slot ──────────────────────────────────────────────

/// A relay keeps the newest event of a slot, and relays disagree over two of
/// one second. So a replacement is stamped after everything seen in its slot
/// — one a fast clock dated ahead of this device's included — and no relay is
/// left a tie to settle.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_replacement_is_stamped_after_every_publication_found_in_its_slot() {
    let device = CircleMember::new();
    let own = own_relay(&device);
    tick(&device).await;
    let first = key_packages_on(&own).pop().expect("premise: published");
    let now = cgka_traits::maintenance::WallClock::now(&*device.clocks).0;
    let ahead = foreign_in_slot(&device, &first, now + 240);
    puts(&own, &ahead).await;
    own.answer(|_| true, vec![Frame::Event(ahead.clone()), Frame::Eose]);

    tick_after(&device, A_MINUTE).await;

    let replacement = key_packages_on(&own).pop().expect("published");
    assert!(
        replacement.id != first.id && replacement.id != ahead.id,
        "the slot kept a publication this device did not make"
    );
    assert!(
        kp_event_d_tag(&replacement) == kp_event_d_tag(&ahead),
        "the replacement is in another slot"
    );
    assert!(
        replacement.created_at > ahead.created_at,
        "the one already in the slot would win it, or tie"
    );
}

/// The replacement is made in the very second the publication it replaces is
/// dated: it is still dated after it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_replacement_within_the_same_second_is_stamped_after_what_it_replaces() {
    let device = CircleMember::new();
    let own = own_relay(&device);
    tick(&device).await;
    let first = key_packages_on(&own).pop().expect("premise: published");
    device.clocks.advance(A_MINUTE);
    let at = cgka_traits::maintenance::WallClock::now(&*device.clocks).0;
    let foreign = foreign_in_slot(&device, &first, at);
    own.answer(|_| true, vec![Frame::Event(foreign), Frame::Eose]);

    tick(&device).await;

    let replacement = key_packages_on(&own).pop().expect("published");
    assert!(replacement.id != first.id, "premise: replaced");
    assert!(
        replacement.created_at.as_secs() > at,
        "a tie leaves the slot's winner to each relay"
    );
}

// ── Not before, and everywhere at once ───────────────────────────────────────

/// A package young enough is left alone, tick after tick: nothing is sent and
/// nothing minted.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fresh_package_is_not_reminted_and_its_bytes_are_untouched() {
    let device = CircleMember::new();
    let own = own_relay(&device);
    tick(&device).await;
    let before = record(&device).await;

    for day in 1..=5 {
        let outcome = tick_after(&device, Duration::from_secs(DAY_SECS)).await;
        assert_eq!(outcome.action, KpMaintenanceAction::AlreadyHealthy, "{day}");
    }

    assert_eq!(own.offers(), 1, "a fresh package is published once");
    let after = record(&device).await;
    assert!(
        after.current_key_package == before.current_key_package
            && after.authored_signed_event == before.authored_signed_event,
        "a tick touched a package that is not due"
    );
}

/// A relay serves the older package when the refresh falls due: it is not
/// healed with the package about to be replaced. One replacement is minted,
/// and every relay takes it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn past_threshold_plus_partial_drop_remints_once_to_every_relay() {
    let device = CircleMember::new();
    let (a, b) = (own_relay(&device), own_relay(&device));
    tick(&device).await;
    let first = key_packages_on(&b).pop().expect("premise: published");
    tick_after(&device, EIGHT_DAYS).await;
    b.answer(|_| true, vec![Frame::Event(first), Frame::Eose]);
    let offers = (a.offers(), b.offers());

    let outcome = tick_after(&device, EIGHT_DAYS).await;

    assert_eq!(outcome.action, KpMaintenanceAction::RotatedExpiringMaterial);
    assert_eq!(
        (a.offers(), b.offers()),
        (offers.0 + 1, offers.1 + 1),
        "one event to each relay: the replacement, and no heal before it"
    );
    let (on_a, on_b) = (key_packages_on(&a), key_packages_on(&b));
    assert!(
        on_a.last() == on_b.last() && on_a[on_a.len() - 2].content != on_a[on_a.len() - 1].content,
        "the relays took two different replacements"
    );
}

// ── What a minted package is ─────────────────────────────────────────────────

/// A minted package is valid now, for the 30 days and the hour of clock skew
/// the specification fixes for publishing, and is not yet due to be replaced.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_real_minted_package_yields_a_spec_target_lifetime() {
    let device = CircleMember::new();
    let own = own_relay(&device);
    tick(&device).await;

    let package = metadata_of(&key_packages_on(&own).pop().expect("published"));

    assert_eq!(
        package.not_after - package.not_before,
        30 * DAY_SECS + 3_600
    );
    let now = haven_core::relay::maintenance::now_secs();
    assert!(
        package.not_before <= now && now < package.not_after,
        "a fresh package is valid when it is published"
    );
    let refresh = record(&device).await.refresh_at.expect("a refresh").0;
    assert!(now < refresh, "a fresh package is not due to be replaced");
    assert!(
        refresh + 20 * DAY_SECS < package.not_after,
        "a refresh that failed for weeks would still come before the expiry"
    );
}

/// A package whose bytes were changed is never invited with, though the event
/// around it is signed by its account: its control, untouched, is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tampered_key_package_is_never_admitted() {
    let (inviter, device) = (CircleMember::new(), CircleMember::new());
    let event = create_key_package_event(
        device.host(),
        &device.keys,
        &["wss://relay.test.com".to_owned()],
    )
    .await;
    let signed = |content: String| {
        let event = EventBuilder::new(KEY_PACKAGE, content)
            .tags(event.tags.iter().cloned())
            .finalize(&device.keys)
            .expect("signed");
        VerifiedEvent::verify(event).expect("the event itself is sound")
    };
    let untouched = signed(event.content.clone());
    assert_eq!(
        inviter.circle.key_package_admission(&untouched, None).await,
        KeyPackageAdmission::Admissible,
        "premise: untouched, the package is admitted"
    );

    let mut bytes = BASE64.decode(&event.content).expect("base64");
    let last = bytes.len() - 1;
    bytes[last] ^= 0x01;
    let tampered = signed(BASE64.encode(bytes));

    assert_eq!(
        inviter.circle.key_package_admission(&tampered, None).await,
        KeyPackageAdmission::Unusable,
        "a package whose signature does not verify was admitted"
    );
}

/// Deleting a package's private key destroys the ability to open what was
/// encrypted to it. Two Welcomes are built on one package: the first joins
/// while the key lives; the second, already made then, opens nothing once the
/// package's `not_after` has passed and its key is deleted.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deleting_an_init_key_makes_welcomes_to_that_package_undecryptable() {
    let alice = CircleMember::new();
    let bob = CircleMember::new();
    let (own, circles) = (own_relay(&bob), ScriptedRelay::start());
    tick(&bob).await;
    let package = key_packages_on(&own).pop().expect("premise: published");
    let invitation = || async {
        let invitee = MemberKeyPackage {
            key_package_event: package.clone(),
            inbox_relays: vec![own.url().to_owned()],
            nip65_relays: Vec::new(),
            nip65_write_relays: Vec::new(),
        };
        let config = CircleConfig::new("Oracle").with_relays([circles.url().to_owned()]);
        alice
            .circle
            .create_circle(&alice.keys, vec![invitee], &config)
            .await
            .expect("the circle is created")
            .welcome_events
            .pop()
            .expect("a welcome")
            .event
    };
    let (before, after) = (invitation().await, invitation().await);
    helpers::joins(&bob, &before).await;

    bob.clocks.advance(THIRTY_ONE_DAYS);
    let _ = helpers::drive::finishes(&bob).await;

    let refused = match bob
        .circle
        .process_gift_wrapped_invitation(&bob.keys, &after)
        .await
    {
        Ok(_) => bob.circle.accept_invitation(&after.id).await.map(|_| ()),
        Err(refused) => Err(refused),
    };
    let Err(refused) = refused else {
        panic!("a Welcome was opened with a key whose package had expired");
    };
    assert!(
        matches!(refused, CircleError::NeedsNewInvite),
        "a Welcome to a deleted key is answered as one that needs a new invitation"
    );
    assert_eq!(
        bob.circle
            .get_circles()
            .expect("the circles are read")
            .len(),
        1,
        "the circle joined while the key lived stands alone"
    );
}

/// The Nostr binding fixes the slot id: exactly one `d` tag holding exactly
/// 64 lower-case hex digits, generated from 32 random bytes. An inviter
/// rejects a package in any other slot, so a mis-shaped one costs the account
/// every invitation, with nothing to see on this device.
///
/// Read off the signed event a relay was sent, which is what an inviter
/// resolves. The same account on a second device gets another slot: the id is
/// drawn, never derived from the identity.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_first_publish_mints_a_binding_shaped_random_slot_id() {
    let device = CircleMember::new();
    let second = ClosedMember {
        keys: device.keys.clone(),
        dir: tempfile::TempDir::new().expect("temp dir"),
        clocks: helpers::drive::MemberClocks::held(),
    }
    .opened();
    let mut slots = Vec::new();
    for device in [&device, &second] {
        let own = own_relay(device);
        tick(device).await;
        let event = key_packages_on(&own).pop().expect("published");
        let ids: Vec<&Tag> = event
            .tags
            .iter()
            .filter(|tag| tag.as_slice().first().is_some_and(|name| name == "d"))
            .collect();
        assert_eq!(ids.len(), 1, "one slot id");
        assert_eq!(ids[0].as_slice().len(), 2, "and nothing beside it");
        let slot = ids[0].as_slice()[1].clone();
        assert!(
            slot.len() == 64
                && slot
                    .bytes()
                    .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')),
            "a slot id is 64 lower-case hex digits"
        );
        assert!(is_conformant_slot_id(&slot));
        assert!(
            record(device).await.stable_slot_id == slot,
            "the slot on the wire is not the recorded one"
        );
        slots.push(slot);
    }
    assert!(slots[0] != slots[1], "a slot id was derived, not drawn");
}
