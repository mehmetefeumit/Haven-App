use super::*;

use haven_soak::scenarios::s28_invite_into_live_circle::acked_control;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s28_invite_commit_unacknowledged_holds() {
    happy_path(
        Scenario::InviteIntoLiveCircle,
        "invite-commit-unacknowledged",
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s28_invite_across_an_offline_member_holds() {
    happy_path(
        Scenario::InviteIntoLiveCircle,
        "invite-across-an-offline-member",
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s28_invite_welcome_refused_holds() {
    happy_path(Scenario::InviteIntoLiveCircle, "invite-welcome-refused").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s28_an_invite_every_relay_acknowledges_proves_nothing() {
    // The mis-configuration: no plane swallows the Add's `OK`, so it is
    // confirmed in its own call, its Welcome goes at once, and the pending
    // commit the arm exists to hold never arises.
    let mut world = build_shaped_world(&shape_for("invite-commit-unacknowledged")).await;

    let report = acked_control(&mut world, pr_tick())
        .await
        .expect("the scenario runs");
    floor_is_unusable(&report);
    assert!(
        report.floor == Verdict::Failed(Finding::FloorUnmet(FloorTerm::FaultsApplied)),
        "no fault was applied, and that is the first term to go unmet"
    );

    world.teardown().await.expect("teardown");
}
