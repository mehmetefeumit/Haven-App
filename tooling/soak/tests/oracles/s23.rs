use super::*;

use haven_soak::scenarios::s23_chained_backlog::one_commit_control;

/// S23 was `EXPECTED_RED` until C7's fix; promoted to `SWEPT` with it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s23_chained_commit_backlog_holds() {
    happy_path(Scenario::ChainedBacklog, "chained-commit-backlog").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s23_one_commit_while_away_is_not_a_chained_backlog() {
    // The mis-configuration: ONE commit lands while the victim is away. A
    // single commit is redelivered and applied on its own (S04), so the victim
    // converges, every oracle holds, and what the floor demands — a chain of
    // two — never formed: rc 3, never a green that proves nothing about C7.
    let mut world = build_shaped_world(&shape_for("chained-commit-backlog")).await;

    let report = one_commit_control(&mut world, pr_tick())
        .await
        .expect("the scenario runs");
    floor_is_unusable(&report);
    assert!(
        report.floor == Verdict::Failed(Finding::FloorUnmet(FloorTerm::EpochsCrossed)),
        "the term that goes unmet is the chain's length, and nothing before it"
    );

    world.teardown().await.expect("teardown");
}
