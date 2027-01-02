use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s14_race_no_restart_holds() {
    happy_path(Scenario::RestartRace, "race-no-restart").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s14_race_restart_after_confirm_holds() {
    happy_path(Scenario::RestartRace, "race-restart-after-confirm").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s14_race_restart_before_confirm_holds() {
    happy_path(Scenario::RestartRace, "race-restart-before-confirm").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s14_race_anchor_exhausted_holds() {
    happy_path(Scenario::RestartRace, "race-anchor-exhausted").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s14_two_commits_nobody_acked_are_not_a_race() {
    // The mis-configuration: the endpoint is gone, so neither racer's commit is
    // ever acknowledged and Rule 13 rolls both back. A race is two CONFIRMED
    // siblings at one epoch; two rolled-back commits are neither, and the arm
    // refuses rather than classifying a branch loss nothing branched.
    let mut world = build_shaped_world(&shape_for("race-no-restart")).await;
    down_and_noticed(&mut world).await;

    let refused = run_arm(Scenario::RestartRace, "race-no-restart", &mut world)
        .await
        .expect_err("no ack, no confirmed sibling, no race");
    assert!(
        refused.rc() == Rc::Unusable,
        "an arm with no second branch is rc 3, never clean"
    );

    world.teardown().await.expect("teardown");
}
