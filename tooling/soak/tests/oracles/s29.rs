use super::*;

use haven_soak::scenarios::s29_large_circle::ungrown_control;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s29_large_roster_holds() {
    happy_path(Scenario::LargeCircle, "large-roster").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s29_a_circle_grown_by_nobody_proves_nothing() {
    // The mis-configuration: grown to the world's own roster, so no Add is
    // made and no epoch is crossed.
    let mut world = build_shaped_world(&shape_for("large-roster")).await;

    let report = ungrown_control(&mut world, pr_tick())
        .await
        .expect("the scenario runs");
    floor_is_unusable(&report);
    assert!(
        report.floor == Verdict::Failed(Finding::FloorUnmet(FloorTerm::EpochsCrossed)),
        "no Add was made, and that is the first term to go unmet"
    );

    world.teardown().await.expect("teardown");
}
