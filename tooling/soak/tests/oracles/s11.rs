use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s11_quiet_circle_resume_holds() {
    happy_path(Scenario::QuietCircle, "quiet-circle-resume").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s11_a_prune_that_starts_past_the_rows_horizon_proves_no_retention() {
    // The same mis-configuration on the other clock-sensitive arm: with the
    // quiet device already past the row's own `purge_after`, the prune the arm
    // calls "below the horizon" retires the row, and the straddle it grades
    // never happens.
    let mut world = build_shaped_world(&shape_for("quiet-circle-resume")).await;
    let quiet = world.devices()[1].tag;
    let past = i64::try_from(bounds::unresolvable_input_max_age().as_secs()).expect("a horizon");
    world
        .device_mut(quiet)
        .expect("the quiet device")
        .step_policy_offset(past + 1);

    let report = run_arm(Scenario::QuietCircle, "quiet-circle-resume", &mut world)
        .await
        .expect("the scenario runs");
    floor_is_unusable(&report);

    world.teardown().await.expect("teardown");
}
