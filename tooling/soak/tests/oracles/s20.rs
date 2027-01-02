use super::*;

use haven_soak::scenarios::s20_catchup_sweep::empty_store_control;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s20_healthy_drain_holds() {
    happy_path(Scenario::CatchupSweep, "healthy-drain").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s20_clamped_limit_holds() {
    happy_path(Scenario::CatchupSweep, "clamped-limit").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s20_refused_page_holds() {
    happy_path(Scenario::CatchupSweep, "refused-page").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s20_cold_first_connect_holds() {
    happy_path(Scenario::CatchupSweep, "cold-first-connect").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s20_future_dated_page_holds() {
    happy_path(Scenario::CatchupSweep, "future-dated-page").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s20_same_second_pile_up_holds() {
    happy_path(Scenario::CatchupSweep, "same-second-pile-up").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s20_same_second_pile_up_without_negentropy_holds() {
    happy_path(
        Scenario::CatchupSweep,
        "same-second-pile-up-without-negentropy",
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s20_a_sweep_over_an_empty_store_drains_nothing() {
    // The mis-configuration: no backlog is seeded, so every circle's window is
    // empty and the sweep "drains" it in one pass having fetched nothing. The
    // advance still lands on the sweep's own open time — that canary holds —
    // but the drain it would be the evidence of never had anything to drain:
    // rc 3, never a clean catch-up over a backlog that was not there.
    let mut world = build_shaped_world(&shape_for("healthy-drain")).await;

    let report = empty_store_control(&mut world, pr_tick())
        .await
        .expect("the scenario runs");
    floor_is_unusable(&report);
    assert!(
        report.floor == Verdict::Failed(Finding::FloorUnmet(FloorTerm::CanariesCaught)),
        "the drain canary is what goes unmet, and nothing before it"
    );

    world.teardown().await.expect("teardown");
}
