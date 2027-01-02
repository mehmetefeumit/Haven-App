use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s03_lost_commit_strands_holds() {
    happy_path(Scenario::LostCommit, "lost-commit-strands").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s03_a_commit_no_relay_ever_stored_cannot_be_lost() {
    // The mis-configuration: the endpoint is gone, so the commit the arm means
    // to lose is never acknowledged and Rule 13 rolls it back before any store
    // could hold it. A commit that was never stored cannot be forgotten, and a
    // device cannot be stranded behind one — the arm refuses at the first
    // unacknowledged commit rather than reporting a strand it never staged.
    let mut world = build_shaped_world(&shape_for("lost-commit-strands")).await;
    down_and_noticed(&mut world).await;

    let report = run_arm(Scenario::LostCommit, "lost-commit-strands", &mut world).await;
    match report {
        Ok(report) => floor_is_unusable(&report),
        Err(refused) => assert!(
            refused.rc() == Rc::Unusable,
            "an arm with no stored commit to lose is rc 3, never clean"
        ),
    }

    world.teardown().await.expect("teardown");
}
