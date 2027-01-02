use super::*;

use haven_soak::scenarios::s25_silent_relays::answering_control;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s25_dead_and_silent_relays_holds() {
    happy_path(Scenario::SilentRelays, "dead-and-silent-relays").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s25_relays_that_all_answered_prove_nothing_about_a_silent_one() {
    // The mis-configuration: no relay is dead or silent, so nothing held the
    // circle and nothing was owed.
    let mut world = build_shaped_world(&shape_for("dead-and-silent-relays")).await;

    let report = answering_control(&mut world, pr_tick())
        .await
        .expect("the scenario runs");
    floor_is_unusable(&report);

    world.teardown().await.expect("teardown");
}
