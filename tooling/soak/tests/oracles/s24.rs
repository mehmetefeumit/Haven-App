use super::*;

use haven_soak::scenarios::s24_routing_collision::uncollided_control;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s24_collided_circles_leave_apart_holds() {
    happy_path(Scenario::RoutingCollision, "collided-circles-leave-apart").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s24_two_circles_that_never_collided_prove_nothing_about_a_collision() {
    // The mis-configuration: no routing update, so nothing is held and the
    // arm has no collision to grade.
    let mut world = build_shaped_world(&shape_for("collided-circles-leave-apart")).await;

    let report = uncollided_control(&mut world, pr_tick())
        .await
        .expect("the scenario runs");
    floor_is_unusable(&report);

    world.teardown().await.expect("teardown");
}
