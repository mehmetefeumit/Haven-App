use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s06_stuck_row_sweep_holds() {
    happy_path(Scenario::StuckRow, "stuck-row-sweep").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s06_a_row_already_past_the_horizon_proves_no_age_rule() {
    // The mis-configuration: the gated device's POLICY clock starts past the
    // unresolvable horizon, so the sweep the arm calls "early" is already late.
    // The row is retired before the arm can show that a sweep under the horizon
    // declines it — which is the half that stops the age rule being deleted.
    let mut world = build_shaped_world(&shape_for("stuck-row-sweep")).await;
    let stuck = world.devices()[1].tag;
    let past = i64::try_from(bounds::unresolvable_input_max_age().as_secs()).expect("a horizon");
    world
        .device_mut(stuck)
        .expect("the gated device")
        .step_policy_offset(past + 1);

    let report = run_arm(Scenario::StuckRow, "stuck-row-sweep", &mut world)
        .await
        .expect("the scenario runs");
    floor_is_unusable(&report);

    world.teardown().await.expect("teardown");
}
