use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s01_single_relay_outage_holds() {
    happy_path(Scenario::RelayOutage, "single-relay-outage").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s01_all_relay_outage_holds() {
    happy_path(Scenario::RelayOutage, "all-relay-outage").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s01_rolling_outage_holds() {
    happy_path(Scenario::RelayOutage, "rolling-outage").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s01_an_outage_whose_recovery_cannot_be_observed_is_unusable() {
    // The mis-configuration: a second plane that never comes back. The rolling
    // arm breaks and heals each plane in turn and must SEE each of them return;
    // with one endpoint held down, the first heal's observation can never hold,
    // so the arm applies every fault it declares and still cannot show what it
    // claims to.
    let mut world = build_shaped_world(&shape_for("rolling-outage")).await;
    world.relays_mut()[1]
        .apply(Fault::Down)
        .await
        .expect("the plane takes the fault");

    let report = run_arm(Scenario::RelayOutage, "rolling-outage", &mut world)
        .await
        .expect("the scenario runs");
    floor_is_unusable(&report);

    world.teardown().await.expect("teardown");
}
