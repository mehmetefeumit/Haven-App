use super::*;

use haven_soak::scenarios::s27_gated_inbox_welcome::ungated_control;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s27_gated_inbox_welcome_holds() {
    happy_path(Scenario::GatedInboxWelcome, "gated-inbox-welcome").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s27_an_inbox_nothing_gates_proves_nothing() {
    // The mis-configuration: no relay is gated, so the gate never fires and
    // the second Welcome is delivered like the first.
    let mut world = build_shaped_world(&shape_for("gated-inbox-welcome")).await;

    let report = ungated_control(&mut world, pr_tick())
        .await
        .expect("the scenario runs");
    floor_is_unusable(&report);

    world.teardown().await.expect("teardown");
}
