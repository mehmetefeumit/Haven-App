use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s04_offline_quiet_holds() {
    happy_path(Scenario::OfflineMember, "offline-quiet").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s04_offline_across_commits_holds() {
    happy_path(Scenario::OfflineMember, "offline-across-commits").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s04_offline_past_retention_holds() {
    happy_path(Scenario::OfflineMember, "offline-past-retention").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s04_offline_across_removal_holds() {
    happy_path(Scenario::OfflineMember, "offline-across-removal").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s04_a_world_whose_epochs_cannot_move_strands_nobody() {
    // The mis-configuration: the endpoint is gone, so Rule 13 rolls back every
    // commit the arm stages and no epoch is ever crossed above the device that
    // went away. "Away across commits it did not see" cannot arise in a world
    // where nobody commits, and the arm says so rather than reporting a
    // catch-up it never had to make.
    let mut world = build_shaped_world(&shape_for("offline-across-commits")).await;
    down_and_noticed(&mut world).await;

    let report = run_arm(
        Scenario::OfflineMember,
        "offline-across-commits",
        &mut world,
    )
    .await;
    match report {
        Ok(report) => floor_is_unusable(&report),
        // The arm refuses one step earlier, when the first commit goes
        // unacknowledged. Same finding, same verdict.
        Err(refused) => assert!(
            refused.rc() == Rc::Unusable,
            "an arm with no epoch above the absent device is rc 3, never clean"
        ),
    }

    world.teardown().await.expect("teardown");
}
