use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s18_swallowed_ok_founding_welcome_holds() {
    happy_path(Scenario::SwallowedOk, "swallowed-ok-founding-welcome").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s18_swallowed_ok_relay_update_holds() {
    happy_path(Scenario::SwallowedOk, "swallowed-ok-relay-update").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s18_swallowed_ok_peers_online_converge_holds() {
    happy_path(Scenario::SwallowedOk, "swallowed-ok-peers-online-converge").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s18_swallowed_ok_location_send_holds() {
    happy_path(Scenario::SwallowedOk, "swallowed-ok-location-send").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s18_location_resumes_after_the_ack_holds() {
    happy_path(Scenario::SwallowedOk, "location-resumes-after-the-ack").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s18_a_relay_that_never_received_the_event_proves_no_swallowed_ack() {
    // The mis-configuration: the endpoint is closed, so the location never
    // reaches the relay's store. "Nothing acknowledged it" is then true for the
    // ordinary reason — an outage — and the gap this arm grades, stored HERE and
    // unacknowledged THERE, does not exist.
    let mut world = build_shaped_world(&shape_for("swallowed-ok-location-send")).await;
    down_and_noticed(&mut world).await;

    let report = run_arm(
        Scenario::SwallowedOk,
        "swallowed-ok-location-send",
        &mut world,
    )
    .await
    .expect("the scenario runs");
    floor_is_unusable(&report);

    world.teardown().await.expect("teardown");
}
