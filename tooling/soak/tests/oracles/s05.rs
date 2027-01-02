use super::*;

use haven_soak::scenarios::s05_publish_confirm::acked_kill_control;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s05_confirm_err_is_not_a_failure_holds() {
    happy_path(
        Scenario::PublishConfirmWindow,
        "confirm-err-is-not-a-failure",
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s05_kill_send_plane_holds() {
    happy_path(Scenario::PublishConfirmWindow, "kill-send-plane").await;
}

/// The receive-plane kill: the device killed while owing a peer's eviction
/// takes its peer's commit of it. `EXPECTED_RED` with C9's wedge until MDK
/// v0.10.4; promoted to `SWEPT` when it graded rc 0.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s05_kill_receive_auto_commit_holds() {
    happy_path(Scenario::PublishConfirmWindow, "kill-receive-auto-commit").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s05_negative_gates_silent_holds() {
    happy_path(Scenario::PublishConfirmWindow, "negative-gates-silent").await;
}

/// Runs S05's `kill-sweep-eviction` and requires it green on the path that
/// replaced the wake sweep's own staging: its floor met — the sweep made
/// nothing of the departure, the process died, and the foreground's drive made
/// the eviction under a record and a relay acknowledged it — and every oracle
/// holding (decision 27's window closed in W9q).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s05_kill_sweep_eviction_is_green_on_the_driven_path() {
    let (scenario, label) = (Scenario::PublishConfirmWindow, "kill-sweep-eviction");
    assert!(
        !EXPECTED_RED.contains(&(scenario, label)),
        "the arm this test requires green is not on the expected-red list"
    );
    let arm = arm_of(scenario, label);
    let mut world = build_shaped_world(&shape_for(label)).await;

    let report = scenario
        .run(&mut world, arm, pr_tick())
        .await
        .expect("the scenario runs");

    assert!(
        report.floor == Verdict::Holds,
        "the arm did not reach its own conditions: the sweep made something of the \
         departure, or the foreground's drive did not make the eviction"
    );
    assert!(
        report.rc() == Rc::Clean && report.holds(),
        "a wake sweep killed after taking a departure in left a circle that does not \
         converge, or a send it refuses"
    );

    world.teardown().await.expect("teardown");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s05_a_sweep_under_no_silence_proves_nothing() {
    // The mis-configuration: no plane swallows an acknowledgement while the
    // sweep runs, so the silence the arm's floor counts never falls and the
    // run proves nothing about a sweep that could have sent into one.
    let mut world = build_shaped_world(&shape_for("kill-sweep-eviction")).await;

    let report = acked_kill_control(&mut world, "kill-sweep-eviction", pr_tick())
        .await
        .expect("the scenario runs");
    floor_is_unusable(&report);

    world.teardown().await.expect("teardown");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s05_a_commit_nobody_acked_has_no_confirm_that_could_fail() {
    // The mis-configuration: every acknowledgement is swallowed, so Rule 13
    // never licenses a confirm anywhere in the arm — the victim circle cannot
    // even be created. A confirm that fails after the engine already delivered
    // is the arm's whole subject, and there is no confirm at all.
    let mut world = build_shaped_world(&shape_for("confirm-err-is-not-a-failure")).await;
    for plane in world.all_planes_mut() {
        plane
            .apply(Fault::SwallowOk)
            .await
            .expect("the plane takes the fault");
    }

    let refused = run_arm(
        Scenario::PublishConfirmWindow,
        "confirm-err-is-not-a-failure",
        &mut world,
    )
    .await
    .expect_err("nothing was acked, so nothing could be confirmed");
    assert!(
        refused.rc() == Rc::Unusable,
        "an arm with no publish→confirm window to die inside is rc 3, never clean"
    );

    world.teardown().await.expect("teardown");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s05_a_kill_after_the_ack_has_no_window_to_die_inside() {
    // The kill arms' mis-configuration: no acknowledgement is swallowed, so the
    // publish is acked and Rule 13 confirms it before the kill. The process
    // dies with nothing between SEND and confirm, and the arm says so rather
    // than grading a restart as a kill inside the window.
    let mut world = build_shaped_world(&shape_for("kill-send-plane")).await;

    let report = acked_kill_control(&mut world, "kill-send-plane", pr_tick())
        .await
        .expect("the scenario runs");
    floor_is_unusable(&report);

    world.teardown().await.expect("teardown");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s05_an_eviction_acked_before_the_kill_leaves_nothing_owed_to_orphan() {
    // The receive-plane kill's mis-configuration: nothing swallows the
    // committer's acknowledgement, so the foreground's drive sends the
    // eviction, Rule 13 confirms it, and the process dies with no record
    // awaiting a relay.
    let mut world = build_shaped_world(&shape_for("kill-receive-auto-commit")).await;

    let report = acked_kill_control(&mut world, "kill-receive-auto-commit", pr_tick())
        .await
        .expect("the scenario runs");
    floor_is_unusable(&report);

    world.teardown().await.expect("teardown");
}
