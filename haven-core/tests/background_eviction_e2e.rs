//! A member who left is removed by a background wake or burst that may send,
//! and by none that may not, when nobody opens the app. Every wake is a
//! product entry (`run_catchup_in_background`,
//! `LiveSyncCore::open_background_burst_within`,
//! `CircleManager::seal_location_driven`).
//!
//! MDK makes a removal once a delay of its own has passed on its convergence
//! clock. That clock runs by itself where a wake must wait the delay out, and
//! there no assertion depends on how long the wake takes; elsewhere it stands
//! still but for what the test steps it by.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod catchup_world;
mod helpers;

use std::sync::Arc;
use std::time::Duration;

use catchup_world::{
    circle_of, only_loopback_was_dialled, Admits, SeededRelay, AMPLE_SECS, MAY_NOT_SEND,
};
use haven_core::location::LocationMessage;
use haven_core::relay::catchup::run_catchup_in_background;
use haven_core::relay::fanout::{DriveMode, LocationSeal, SendHeld};
use haven_core::relay::live_sync::{BacklogOutcome, CircleSpec, LiveSyncCore};
use haven_core::relay::runtime_transport::BackgroundSends;
use haven_core::relay::RelayManager;
use helpers::drive::{
    eviction_due_in, leave_of, make_a_departure_due, ngid, records_of, roster, staged,
};
use helpers::signals::within;
use helpers::{CircleFixture, CircleMember};

const LEAVER: usize = 1;

/// The wake that may send: background sharing is on and nothing ended it.
const MAY_SEND: BackgroundSends = BackgroundSends {
    permitted: true,
    window: None,
    epoch: 0,
};

/// One background catch-up of `member`, as the app's wakes run it.
async fn wakes(member: &CircleMember, sends: BackgroundSends) {
    let _ =
        run_catchup_in_background(&member.circle, &RelayManager::new(), AMPLE_SECS, sends).await;
}

/// A circle of three on `relay`; its admin, `asleep`, is the device that
/// sleeps.
async fn circle_on(relay: &SeededRelay, asleep: CircleMember) -> CircleFixture {
    circle_of(
        vec![asleep, CircleMember::new(), CircleMember::new()],
        &[relay.url.as_str()],
    )
    .await
}

fn lists_the_leaver(fx: &CircleFixture) -> bool {
    roster(fx.admin(), &fx.group).contains(&fx.members[LEAVER].pubkey_hex())
}

/// MDK's wait before the removal passes, whatever is left of it.
async fn the_wait_passes(fx: &CircleFixture) {
    let wait = eviction_due_in(fx.admin(), &fx.group)
        .await
        .expect("premise: the departure is still owed");
    fx.admin()
        .clocks
        .step_the_window(Duration::from_millis(wait));
}

/// One location of the background's: the bridge seals it in a hold that
/// begins no change (`drive_mode(false)`, `rust_builder/src/api.rs`).
async fn shares(fx: &CircleFixture) -> LocationSeal {
    fx.admin()
        .circle
        .seal_location_driven(
            &fx.group,
            &LocationMessage::new(48.2, 16.3),
            DriveMode::FinishOnly,
            MAY_SEND.epoch,
        )
        .await
        .unwrap_or_else(|_| panic!("the seal is asked"))
        .seal
}

/// A wake that may send makes the removal that was due when it began,
/// although its own receiving, which makes none, puts the removal off first.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wake_that_may_send_makes_the_removal_that_was_due_when_it_began() {
    let relay = SeededRelay::run().await;
    let fx = circle_on(&relay, CircleMember::running()).await;
    let leave = leave_of(&fx, LEAVER).await;
    make_a_departure_due(fx.admin(), &fx.group, &leave).await;

    wakes(fx.admin(), MAY_SEND).await;

    assert!(
        !lists_the_leaver(&fx),
        "a wake that may send left the member who left in the circle",
    );
    assert!(
        !relay.group_messages().await.is_empty(),
        "the removal reached no relay",
    );
    only_loopback_was_dialled();
}

/// So does a wake of a new process, over a departure an earlier one left due:
/// MDK counts its delay again from every open.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wake_of_a_new_process_makes_the_removal_an_earlier_one_left_due() {
    let relay = SeededRelay::run().await;
    let mut fx = circle_on(&relay, CircleMember::running()).await;
    let leave = leave_of(&fx, LEAVER).await;
    make_a_departure_due(fx.admin(), &fx.group, &leave).await;
    let admin = fx.members.remove(0).reopen();
    fx.members.insert(0, admin);
    assert!(lists_the_leaver(&fx), "premise: the open makes no removal");

    wakes(fx.admin(), MAY_SEND).await;

    assert!(
        !lists_the_leaver(&fx),
        "the first wake of a new process left the member who left in the circle",
    );
}

/// A leave that arrives in a wake that may send is made into the removal by
/// that wake.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wake_that_may_send_makes_the_removal_of_a_leave_it_takes_in() {
    let relay = SeededRelay::run().await;
    let fx = circle_on(&relay, CircleMember::running()).await;
    relay.seed(&[leave_of(&fx, LEAVER).await]).await;

    wakes(fx.admin(), MAY_SEND).await;

    assert!(
        !lists_the_leaver(&fx),
        "the wake that took the leave in did not make the removal",
    );
}

/// A wake that may not send puts a due removal off by MDK's delay and no
/// more: the next wake that may send makes it, however soon it comes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_wake_after_one_that_may_not_send_makes_the_removal_it_put_off() {
    let relay = SeededRelay::run().await;
    let fx = circle_on(&relay, CircleMember::running()).await;
    let leave = leave_of(&fx, LEAVER).await;
    make_a_departure_due(fx.admin(), &fx.group, &leave).await;

    wakes(fx.admin(), MAY_NOT_SEND).await;
    assert!(
        lists_the_leaver(&fx) && relay.group_messages().await.is_empty(),
        "a wake that may not send made the removal",
    );
    wakes(fx.admin(), MAY_SEND).await;

    assert!(
        !lists_the_leaver(&fx),
        "the wake that may send left the removal put off",
    );
}

/// A wake whose relay answers so late that the delay passes while it receives
/// makes the removal in the same way.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wake_whose_sweep_outlasts_the_wait_makes_the_removal() {
    let asleep = CircleMember::new();
    let clocks = Arc::clone(&asleep.clocks);
    let relay = SeededRelay::judging(move |_| {
        clocks.step_the_window(Duration::from_secs(2));
        Admits::Serve
    })
    .await;
    let fx = circle_on(&relay, asleep).await;
    let leave = leave_of(&fx, LEAVER).await;
    make_a_departure_due(fx.admin(), &fx.group, &leave).await;

    wakes(fx.admin(), MAY_SEND).await;

    assert!(!lists_the_leaver(&fx), "the removal was not made");
}

/// A circle shares nothing while a member who left is still to be removed,
/// and shares again after one wake that may send.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_circle_shares_again_after_a_wake_that_may_send() {
    let relay = SeededRelay::run().await;
    let fx = circle_on(&relay, CircleMember::running()).await;
    let leave = leave_of(&fx, LEAVER).await;
    make_a_departure_due(fx.admin(), &fx.group, &leave).await;
    assert!(
        matches!(
            shares(&fx).await,
            LocationSeal::Deferred(SendHeld::DepartureDue)
        ),
        "premise: a departure owed holds the circle's sends",
    );

    wakes(fx.admin(), MAY_SEND).await;

    assert!(
        matches!(shares(&fx).await, LocationSeal::Sealed { .. }),
        "the circle still shares nothing after a wake that may send",
    );
}

/// Wakes that may not send make nothing and share nothing; the first hold
/// that may send makes the removal.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wakes_that_may_not_send_make_no_removal() {
    let relay = SeededRelay::run().await;
    let fx = circle_on(&relay, CircleMember::new()).await;
    let leave = leave_of(&fx, LEAVER).await;
    make_a_departure_due(fx.admin(), &fx.group, &leave).await;

    for _ in 0..3 {
        the_wait_passes(&fx).await;
        wakes(fx.admin(), MAY_NOT_SEND).await;
        assert!(
            lists_the_leaver(&fx)
                && staged(fx.admin(), &fx.group).await.is_none()
                && records_of(fx.admin(), &fx.group).await.is_empty()
                && relay.group_messages().await.is_empty(),
            "a wake that may not send made something of the departure",
        );
        assert!(
            matches!(
                shares(&fx).await,
                LocationSeal::Deferred(SendHeld::DepartureDue)
            ),
            "a location was shared while the member who left is still listed",
        );
    }

    the_wait_passes(&fx).await;
    let _ = fx
        .admin()
        .circle
        .drive_background(MAY_SEND)
        .await
        .expect("a hold");
    assert!(
        !lists_the_leaver(&fx),
        "control: a hold that may send makes the removal",
    );
}

/// The removal of a member whose leave one burst takes in is made by the next
/// one's opening drive, before anything in that burst can put it off.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_burst_that_may_send_makes_the_removal_the_last_one_left() {
    let relay = SeededRelay::run().await;
    let fx = circle_on(&relay, CircleMember::new()).await;
    let admin = fx.admin();
    let core = LiveSyncCore::new_local(Arc::clone(&admin.circle));
    let spec = CircleSpec {
        group_id_hex: hex::encode(ngid(admin, &fx.group)),
        relays: vec![relay.url.clone()],
    };
    core.start(&[spec], &[]).await.expect("the session starts");
    within(
        "the circle's end of stored events",
        core.settles_until_for_test(|| admin.host().is_caught_up(&fx.group)),
    )
    .await;
    core.pause_subscriptions().await.expect("paused");
    relay.seed(&[leave_of(&fx, LEAVER).await]).await;

    core.open_background_burst_within(60_000, true, MAY_SEND.epoch)
        .await
        .expect("the burst opens");
    assert!(
        matches!(core.wait_backlog_settled().await, BacklogOutcome::Settled),
        "premise: the burst took in what the relay held",
    );
    core.pause_subscriptions().await.expect("paused");
    assert!(
        lists_the_leaver(&fx),
        "premise: the wait has not passed, so the first burst leaves it",
    );

    the_wait_passes(&fx).await;
    core.open_background_burst_within(60_000, true, MAY_SEND.epoch)
        .await
        .expect("the burst opens");

    assert!(
        !lists_the_leaver(&fx),
        "a burst that may send left the member who left in the circle",
    );
    let _ = core.stop().await;
}

/// A burst that may not send makes nothing of a departure that is due.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_burst_that_may_not_send_makes_no_removal() {
    let relay = SeededRelay::run().await;
    let fx = circle_on(&relay, CircleMember::new()).await;
    let admin = fx.admin();
    let core = LiveSyncCore::new_local(Arc::clone(&admin.circle));
    let spec = CircleSpec {
        group_id_hex: hex::encode(ngid(admin, &fx.group)),
        relays: vec![relay.url.clone()],
    };
    core.start(&[spec], &[]).await.expect("the session starts");
    core.pause_subscriptions().await.expect("paused");
    let leave = leave_of(&fx, LEAVER).await;
    make_a_departure_due(admin, &fx.group, &leave).await;

    core.open_background_burst_within(60_000, false, MAY_SEND.epoch)
        .await
        .expect("the burst opens");
    assert!(
        matches!(core.wait_backlog_settled().await, BacklogOutcome::Settled),
        "premise: the burst was answered",
    );
    let held = shares(&fx).await;
    core.pause_subscriptions().await.expect("paused");

    assert!(
        matches!(held, LocationSeal::Deferred(SendHeld::DepartureDue)),
        "a location was shared while the member who left is still listed",
    );
    assert!(
        lists_the_leaver(&fx) && relay.group_messages().await.is_empty(),
        "a burst that may not send made the removal",
    );
    let _ = core.stop().await;
}
