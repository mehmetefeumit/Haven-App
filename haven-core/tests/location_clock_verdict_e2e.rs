//! The device-clock verdict and the location path (tracker `T-CLOCK-SKEW`).
//!
//! A relay that refuses an event for its timestamp says so in words, and
//! MDK's outcome has no place for them. Haven's transport, which every commit
//! and location is sent through, reads the verdict from them: a change's
//! outcome names the clock, and so does the location's.
//!
//! Real engines, Haven's real publish pool and transport, and a loopback
//! relay scripted to refuse every event for its timestamp.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod helpers;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use haven_core::location::LocationMessage;
use haven_core::nostr::mls::types::GroupId;
use haven_core::relay::fanout::{
    EvolutionStatus, LocationPublish, LocationSeal, SealOutcome, SendHeld,
};
use haven_core::relay::retick::MAX_CONVERGENCE_RETICKS;
use haven_core::relay::runtime_transport::{DriveMode, SendsLatch};
use haven_core::relay::scripted_relay::{ScriptedRelay, Verdict};
use haven_core::relay::DeviceClockComplaint;
use helpers::drive::{
    eviction_due_in, leave_of, make_a_departure_due, records_of, roster, staged, MINUTE_MS,
};
use helpers::stranded::split;
use helpers::{setup_circle, CircleMember};

/// What a relay answers an event dated too far from its own clock.
const RELAY_TEXT: &str = "invalid: event creation date is too far off from the current time";

/// A relay that refuses every event as one whose timestamp is wrong, and how
/// many locations it was offered: of a circle's events only they expire.
fn a_relay_that_blames_the_clock() -> (ScriptedRelay, Arc<AtomicUsize>) {
    assert!(
        haven_core::relay::classify_relay_rejection(RELAY_TEXT).is_some(),
        "premise: the relay's text is one Haven's clock classifier knows",
    );
    let relay = ScriptedRelay::start();
    let locations = Arc::new(AtomicUsize::new(0));
    let offered = Arc::clone(&locations);
    relay.on_publish(move |event| {
        if event.tags.expiration().is_some() {
            offered.fetch_add(1, Ordering::SeqCst);
        }
        Verdict::Refuse(RELAY_TEXT.to_string())
    });
    (relay, locations)
}

/// One location of `member`'s, as the app in front sends it. Nothing here
/// ends its sends, so its latch still gives its first token.
async fn locate(member: &CircleMember, group: &GroupId) -> SealOutcome {
    member
        .circle
        .seal_location_driven(
            group,
            &LocationMessage::new(51.5, -0.12),
            DriveMode::Full,
            SendsLatch::default().epoch(),
        )
        .await
        .expect("the send is answered")
}

/// With the device's clock wrong, a change of the circle is refused by its
/// relay and undone, and the next location, sealed and sent to the same
/// relay, is answered with the device-clock verdict. The change removes
/// nobody: a removal the user asked for is not undone on such a refusal.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_skewed_clock_still_raises_the_device_clock_verdict_through_the_location_send_when_commits_are_rejected(
) {
    let (relay, locations) = a_relay_that_blames_the_clock();
    let fx = setup_circle(3, &[relay.url()]).await;
    let (admin, others, group) = split(fx);
    let admins = || {
        admin
            .host()
            .read_groups(|groups| groups.admin_pubkeys(&group))
            .expect("the admins are read")
    };
    let before = admins();

    let change = admin
        .circle
        .admin_handoff_driven(&group, &others[1].keys.public_key())
        .await
        .expect("the change is accepted");
    assert!(
        change.status == EvolutionStatus::RolledBack
            && staged(&admin, &group).await.is_none()
            && admins() == before,
        "premise: the relay refused the commit for its timestamp, and it was undone",
    );
    assert_eq!(
        change.clock_rejected,
        Some(DeviceClockComplaint::Unspecified),
        "the refused change does not name the clock",
    );
    let refused = relay.offers();
    assert!(refused > 0, "premise: the commit reached the relay");

    let sent = locate(&admin, &group).await;
    let LocationSeal::Sealed { publish, .. } = sent.seal else {
        panic!("premise: with the commit undone the circle's next location is sealed");
    };
    assert!(
        relay.offers() == refused + 1 && locations.load(Ordering::SeqCst) == 1,
        "premise: the location was offered to the relay once",
    );
    assert_eq!(
        publish,
        LocationPublish::Clock(DeviceClockComplaint::Unspecified),
        "the location's send did not come back with the device-clock verdict: the user is \
         told sharing failed and never that the clock is why",
    );
}

/// The corner `D-Q17` asked about, measured: a member has left and the
/// device owes the circle their removal, with its clock wrong.
///
/// The removal is made, refused by the relay and undone, and from that
/// refusal until the removal lands nothing is sealed for the circle: the
/// member who left is still in it, and a location sealed now is one they
/// could read. So no location is offered to a relay — inside the wait the
/// refusal earned, and after it, when the removal is made again and refused
/// again. While every relay refuses the removal, the circle sends nothing
/// (tracker T-OQA, T-CLOCK-SKEW); only the send that had the removal refused
/// names the clock.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_circle_that_owes_a_removal_under_a_skewed_clock_seals_nothing_while_every_relay_refuses_it(
) {
    let (relay, locations) = a_relay_that_blames_the_clock();
    let fx = setup_circle(3, &[relay.url()]).await;
    let leave = leave_of(&fx, 1).await;
    let (admin, others, group) = split(fx);
    make_a_departure_due(&admin, &group, &leave).await;

    let held = |outcome: &SealOutcome| {
        matches!(outcome.seal, LocationSeal::Deferred(SendHeld::DepartureDue))
    };
    let still_owed = || async {
        staged(&admin, &group).await.is_none()
            && records_of(&admin, &group).await.is_empty()
            && locations.load(Ordering::SeqCst) == 0
            && roster(&admin, &group).contains(&others[0].pubkey_hex())
    };
    // Sends until one makes the removal: MDK may cut an advance by the real
    // time it took, and the next one then makes it.
    let removal_refused = || async {
        let asked = relay.offers();
        for _ in 0..MAX_CONVERGENCE_RETICKS {
            let outcome = locate(&admin, &group).await;
            assert!(
                held(&outcome),
                "a location was not held for the departed member's removal",
            );
            if relay.offers() > asked {
                return outcome.clock_rejected;
            }
        }
        panic!("the removal was never offered to the relay");
    };

    // The first send makes the removal; the relay refuses it; it is undone.
    let named = removal_refused().await;
    assert_eq!(named, Some(DeviceClockComplaint::Unspecified));
    assert!(
        still_owed().await,
        "after the refusal the removal is not undone and owed, or a location left the device",
    );

    // Inside the wait: the same answer, nothing sealed, no relay asked,
    // though MDK's own wait for the removal has passed.
    let offered = relay.offers();
    admin.clocks.advance(Duration::from_millis(MINUTE_MS / 2));
    let inside = locate(&admin, &group).await;
    assert!(
        held(&inside) && relay.offers() == offered && still_owed().await,
        "inside the wait a refused removal earned, a location was sealed, or a relay asked",
    );

    // After it, the removal is made again; the relay refuses it for the
    // clock, it is undone, and still nothing is sealed.
    admin.clocks.advance(Duration::from_millis(2 * MINUTE_MS));
    assert_eq!(
        eviction_due_in(&admin, &group).await,
        Some(0),
        "premise: the removal is due again",
    );
    // Whether this one names the clock is not asked: MDK dates it by the
    // system's clock, behind the one the test stepped.
    let _ = removal_refused().await;
    assert!(
        still_owed().await,
        "a location left the device beside a removal every relay refuses",
    );
}
