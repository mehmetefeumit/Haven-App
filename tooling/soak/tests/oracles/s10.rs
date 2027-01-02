use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s10_ten_circle_roster_holds() {
    happy_path(Scenario::TenCircleRoster, "ten-circle-roster").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s10_a_world_already_at_the_whole_roster_measures_nothing_about_scale() {
    // The mis-configuration: the world is built at the roster bound, so the
    // arm builds and adopts nothing and no engine is subscribed to a circle
    // mid-session. Every circle still delivers and every oracle holds, but the
    // arm's whole content — the roster GROWN to ten under running engines and
    // then carried across an outage — never happened, and the arm says so.
    let mut world = build_shaped_world(&WorldShape {
        members: pr_spec().world.members,
        circles: 10,
        relays: 1,
        account_relays: 1,
        profile_relays: 0,
    })
    .await;

    let report = run_arm(Scenario::TenCircleRoster, "ten-circle-roster", &mut world)
        .await
        .expect("the scenario runs");
    floor_is_unusable(&report);

    world.teardown().await.expect("teardown");
}
