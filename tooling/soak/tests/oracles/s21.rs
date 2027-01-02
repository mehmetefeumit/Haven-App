use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s21_removal_withheld_commit_holds() {
    happy_path(Scenario::RemovalEffectiveness, "removal-withheld-commit").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s21_removal_delivered_commit_holds() {
    happy_path(Scenario::RemovalEffectiveness, "removal-delivered-commit").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s21_removal_lag_holds() {
    happy_path(Scenario::RemovalEffectiveness, "removal-lag").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s21_a_member_already_removed_has_no_removal_left_to_grade() {
    // The mis-configuration: the evictee is removed and its commit delivered
    // BEFORE the arm runs, so it is already self-evicted and no longer in the
    // admin's roster. The withheld arm's own `remove_member` then has nobody to
    // remove — a fresh removal to hold back cannot arise — so it refuses at the
    // stage step rather than reporting a withheld path it never staged.
    let mut world = build_shaped_world(&shape_for("removal-withheld-commit")).await;
    let admin = world.devices()[0].tag;
    let evictee = world.devices()[3].tag;
    let circle_tag = world.circles()[0].tag;

    let commit = {
        let circle = world.circle(circle_tag).expect("a circle");
        let (commit, verdict) =
            haven_soak::scenarios::remove_member(&world, admin, circle, evictee)
                .await
                .expect("the removal stages and resolves");
        assert!(
            verdict == haven_soak::rig::PublishVerdict::Confirmed,
            "the control's own removal must confirm, or the evictee is not gone"
        );
        commit
    };
    // Deliver it to the evictee so its group is inactive, exactly as a delivered
    // removal would leave it.
    world
        .device(evictee)
        .expect("a device")
        .session()
        .expect("a session")
        .process_event_typed_for_test(&commit)
        .await
        .expect("the evictee ingests its own removal");

    let report = run_arm(
        Scenario::RemovalEffectiveness,
        "removal-withheld-commit",
        &mut world,
    )
    .await;
    match report {
        Ok(report) => floor_is_unusable(&report),
        // The arm refuses at the stage step: the evictee is no longer a member,
        // so there is no removal to withhold. Same finding, same verdict.
        Err(refused) => assert!(
            refused.rc() == Rc::Unusable,
            "an arm with no fresh removal to grade is rc 3, never clean"
        ),
    }

    world.teardown().await.expect("teardown");
}
