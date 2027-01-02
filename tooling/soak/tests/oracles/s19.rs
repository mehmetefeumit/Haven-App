use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s19_duplicate_replay_holds() {
    happy_path(Scenario::DuplicateReorder, "duplicate-replay").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s19_reordered_pages_holds() {
    // The floor sums faults over every plane, so one plane reversed meets it.
    happy_path_after(Scenario::DuplicateReorder, "reordered-pages", |world| {
        let planes = world.relays();
        assert!(
            planes.len() >= 2 && planes.iter().all(|plane| plane.faults_applied() >= 1),
            "every location relay serves the page, so every one must reverse it"
        );
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s19_cross_sub_eose_holds() {
    happy_path(Scenario::DuplicateReorder, "cross-sub-eose").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s19_commit_gap_holds() {
    happy_path(Scenario::DuplicateReorder, "commit-gap").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s19_a_probe_that_never_crossed_cannot_be_duplicated() {
    // The mis-configuration: the endpoint is closed, so the probe the arm
    // intends to have delivered twice is never acknowledged even once. There is
    // nothing stored to replay, and the arm refuses rather than reporting a
    // dedup nothing exercised.
    let mut world = build_shaped_world(&shape_for("duplicate-replay")).await;
    down_and_noticed(&mut world).await;

    let refused = run_arm(Scenario::DuplicateReorder, "duplicate-replay", &mut world)
        .await
        .expect_err("nothing was acked, so nothing can be duplicated");
    assert!(
        refused.rc() == Rc::Unusable,
        "an arm with nothing on the wire to duplicate is rc 3, never clean"
    );

    world.teardown().await.expect("teardown");
}
