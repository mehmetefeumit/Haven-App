use super::*;

use haven_soak::scenarios::s02_receiver_partition::unwitnessed_control;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s02_partitioned_receiver_holds() {
    happy_path(Scenario::ReceiverPartition, "partitioned-receiver").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s02_commit_class_only_holds() {
    happy_path(Scenario::ReceiverPartition, "commit-class-only").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s02_a_publisher_standing_as_its_own_witness_proves_no_partition() {
    // The mis-configuration: the witness role is filled by the publisher. An
    // engine folds no fix of its own, so nobody on the other side can be seen
    // to keep receiving — and a partition is only a partition if somebody did.
    // The victim's partition and recovery still run and hold, and both graded
    // rounds are whole, so the floor goes unmet over green oracles: rc 3,
    // never a partition the arm could not witness. (A drop armed on the
    // witness's endpoint instead would redden the control round's O1 before
    // any partition — rc 1, a defect staged rather than a world that proves
    // nothing.)
    let mut world = build_shaped_world(&shape_for("partitioned-receiver")).await;

    let report = unwitnessed_control(&mut world, pr_tick())
        .await
        .expect("the scenario runs");
    floor_is_unusable(&report);
    assert!(
        report.floor == Verdict::Failed(Finding::FloorUnmet(FloorTerm::CanariesCaught)),
        "the two unpartitioned-peer canaries are what go unmet, and nothing before them"
    );

    world.teardown().await.expect("teardown");
}
