use super::*;

/// Promoted from `EXPECTED_RED` once the pre-send drain landed
/// (`docs/MDK_UPSTREAM_TRACKER.md` T-FOREGROUND-PEEL).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s16_outsider_flood_holds() {
    happy_path(Scenario::StorageGrowth, "outsider-flood").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s16_member_future_header_flood_holds() {
    happy_path(Scenario::StorageGrowth, "member-future-header-flood").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s16_pending_window_flood_holds() {
    happy_path(Scenario::StorageGrowth, "pending-window-flood").await;
}

/// A recorded expectation (`docs/MDK_UPSTREAM_TRACKER.md` T-DEDUPE-GROWTH): the
/// day the engine prunes its processed-transport-id table this goes rc 3, and
/// the arm is replaced by a graded bound in the same change.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s16_processed_ids_growth_holds() {
    happy_path(Scenario::StorageGrowth, "processed-ids-growth").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s16_a_seal_no_plane_ever_carried_floods_no_buffer() {
    // The mis-configuration: the endpoint is gone, so the co-member's first
    // future-header seal is never acknowledged and the plane never holds it.
    // Nothing reaches the victim, the counter it reads before the flood is the
    // counter it would read after, and the arm refuses at that first seal
    // rather than reporting a store that grew.
    let mut world = build_shaped_world(&shape_for("member-future-header-flood")).await;
    down_and_noticed(&mut world).await;

    let report = run_arm(
        Scenario::StorageGrowth,
        "member-future-header-flood",
        &mut world,
    )
    .await;
    match report {
        Ok(report) => floor_is_unusable(&report),
        Err(refused) => assert!(
            refused.rc() == Rc::Unusable,
            "a flood with no plane to carry it is rc 3, never clean"
        ),
    }

    world.teardown().await.expect("teardown");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s16_fixes_no_plane_ever_carried_grow_no_processed_ids() {
    // The mis-configuration: the endpoint is gone, so the circle's only sends
    // are dropped at the plane. No wrapper reaches the victim, nothing is
    // peeled, and the arm refuses at its first fix rather than reporting a
    // table that grew.
    let mut world = build_shaped_world(&shape_for("processed-ids-growth")).await;
    down_and_noticed(&mut world).await;

    let report = run_arm(Scenario::StorageGrowth, "processed-ids-growth", &mut world).await;
    match report {
        Ok(report) => floor_is_unusable(&report),
        Err(refused) => assert!(
            refused.rc() == Rc::Unusable,
            "growth with no plane to carry the traffic is rc 3, never clean"
        ),
    }

    world.teardown().await.expect("teardown");
}
