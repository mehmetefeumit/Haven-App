use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s09_standing_adversary_holds() {
    happy_path(Scenario::CursorPoisoning, "standing-adversary").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s09_rewrap_created_at_binding_holds() {
    happy_path(Scenario::CursorPoisoning, "rewrap-created-at-binding").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s09_member_commit_past_expiration_applied_holds() {
    happy_path(
        Scenario::CursorPoisoning,
        "member-commit-past-expiration-applied",
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s09_past_expiration_dropped_by_the_relay_pool_holds() {
    happy_path(
        Scenario::CursorPoisoning,
        "past-expiration-dropped-by-the-relay-pool",
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s09_a_forgery_no_client_can_receive_poisons_nothing() {
    // The mis-configuration: the endpoint is closed before the adversary
    // forges, so no subscription is open on it and the forged frame reaches
    // nobody. An injection nobody received did not happen, and every "the
    // anchor did not move" below it would be a statement about an event that
    // was never delivered.
    let mut world = build_shaped_world(&shape_for("standing-adversary")).await;
    down_and_noticed(&mut world).await;

    let report = run_arm(Scenario::CursorPoisoning, "standing-adversary", &mut world).await;
    match report {
        Ok(report) => floor_is_unusable(&report),
        Err(refused) => assert!(
            refused.rc() == Rc::Unusable,
            "a forgery with nobody to write it towards is rc 3, never clean"
        ),
    }

    world.teardown().await.expect("teardown");
}
