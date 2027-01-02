use super::*;

use haven_soak::scenarios::s08_live_plane_burial::below_the_cap_control;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s08_unpacked_control_holds() {
    happy_path(Scenario::LivePlaneBurial, "unpacked-control").await;
}

/// S08 `buried-past-the-cap` was `EXPECTED_RED` for C8 until R4: the victim's
/// foreground entry now runs a NIP-77 pass that recovers the buried commit, and
/// the arm grades rc 0 with its `reconciled_on_the_wire` canary met — so a
/// recovery by any other mechanism would leave the floor unmet, not green.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s08_buried_past_the_cap_holds() {
    happy_path(Scenario::LivePlaneBurial, "buried-past-the-cap").await;
}

/// The residual on a relay that does not speak NIP-77, recorded: the burial
/// persists there, every canary met — the day it stops, the arm is rc 3.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s08_buried_on_a_relay_without_negentropy_holds() {
    happy_path(
        Scenario::LivePlaneBurial,
        "buried-on-a-relay-without-negentropy",
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s08_a_seed_the_relay_serves_whole_buries_nothing() {
    // The mis-configuration: the burial arm over a seed below the relay's
    // replay cap. The page the victim is served holds the commit, the victim
    // applies it and every oracle holds — but the capped page the arm grades
    // never formed: rc 3, never a clean burial that did not happen.
    let mut world = build_shaped_world(&shape_for("buried-past-the-cap")).await;

    let report = below_the_cap_control(&mut world, pr_tick())
        .await
        .expect("the scenario runs");
    floor_is_unusable(&report);
    assert!(
        report.floor == Verdict::Failed(Finding::FloorUnmet(FloorTerm::CanariesCaught)),
        "the capped-page canary is what goes unmet, and nothing before it"
    );

    world.teardown().await.expect("teardown");
}
