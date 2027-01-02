use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s22_oversized_commit_holds() {
    happy_path(Scenario::OversizedEvent, "oversized-commit").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s22_refusal_is_relay_count_invariant_holds() {
    happy_path(Scenario::OversizedEvent, "refusal-is-relay-count-invariant").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s22_oversized_welcome_holds() {
    happy_path(Scenario::OversizedEvent, "oversized-welcome").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s22_oversized_removal_wedges_the_circle_holds() {
    happy_path(
        Scenario::OversizedEvent,
        "oversized-removal-wedges-the-circle",
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s22_an_event_that_reached_no_relay_was_refused_by_none() {
    // The mis-configuration: the endpoint is closed, so the commit never
    // crosses to a plane at all. "Nothing acknowledged it" is then true for the
    // ordinary reason — an outage — and the machine-readable refusal this arm
    // grades, `OK false invalid:` on the client's own stream, never happens. An
    // outage is not a size cap, and the arm says so rather than reporting a
    // refusal nothing produced.
    let mut world = build_shaped_world(&shape_for("oversized-commit")).await;
    down_and_noticed(&mut world).await;

    let report = run_arm(Scenario::OversizedEvent, "oversized-commit", &mut world).await;
    match report {
        Ok(report) => floor_is_unusable(&report),
        Err(refused) => assert!(
            refused.rc() == Rc::Unusable,
            "an arm with no refusal on the wire is rc 3, never clean"
        ),
    }

    world.teardown().await.expect("teardown");
}
