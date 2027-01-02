use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s13_hydration_quarantine_holds() {
    happy_path(Scenario::HydrationQuarantine, "hydration-quarantine").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s13_a_victim_circle_that_was_never_created_cannot_be_quarantined() {
    // The mis-configuration: every acknowledgement is swallowed, so the circle
    // this arm exists to break is rolled back under Rule 13 and never exists.
    // The arm cannot reach its own grading point, and says so as rc 3 rather
    // than reporting a quarantine it never induced.
    let mut world = build_shaped_world(&shape_for("hydration-quarantine")).await;
    for plane in world.all_planes_mut() {
        plane
            .apply(Fault::SwallowOk)
            .await
            .expect("the plane takes the fault");
    }

    let refused = run_arm(
        Scenario::HydrationQuarantine,
        "hydration-quarantine",
        &mut world,
    )
    .await
    .expect_err("the victim circle cannot be created");
    assert!(
        refused.rc() == Rc::Unusable,
        "an arm that never reached the state it grades is rc 3, never clean"
    );

    world.teardown().await.expect("teardown");
}
