use super::*;

use haven_soak::scenarios::s26_identity_planes::no_pool_control;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s26_identity_planes_under_faults_holds() {
    happy_path(Scenario::IdentityPlanes, "identity-planes-under-faults").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s26_identity_planes_with_no_pool_prove_nothing() {
    // The mis-configuration: no Profile row, so the pool underflows and the
    // product publishes and reads nothing — fail-closed, the curated pool
    // still excluded, so nothing leaves the machine.
    let mut world = build_shaped_world(&shape_for("identity-planes-under-faults")).await;

    let report = no_pool_control(&mut world, pr_tick())
        .await
        .expect("the scenario runs");
    floor_is_unusable(&report);

    world.teardown().await.expect("teardown");
}
