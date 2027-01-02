use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s17_closed_prefixes_holds() {
    happy_path(Scenario::ClosedPrefixes, "closed-prefixes").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s17_notice_holds() {
    happy_path(Scenario::ClosedPrefixes, "notice").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s17_a_notice_no_client_can_receive_proves_nothing() {
    // The mis-configuration: the endpoint is closed before the arm injects its
    // NOTICE, so the text reaches no client-facing stream. The arm's one canary
    // is that the text was READ BACK off the wire, and there is no wire.
    let mut world = build_shaped_world(&shape_for("notice")).await;
    down_and_noticed(&mut world).await;

    let report = run_arm(Scenario::ClosedPrefixes, "notice", &mut world).await;
    match report {
        Ok(report) => floor_is_unusable(&report),
        // The injection itself can refuse once the last connection is gone,
        // which is the same finding one step earlier.
        Err(refused) => assert!(
            refused.rc() == Rc::Unusable,
            "a NOTICE with nobody to write it towards is rc 3, never clean"
        ),
    }

    world.teardown().await.expect("teardown");
}
