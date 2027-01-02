use super::*;

/// Waits, bounded, for every device to see no connected relay at all.
///
/// The product's own health probe, so the control knows the endpoint really is
/// gone before it runs the arm that depends on it being gone.
async fn wait_until_disconnected(world: &World, bound: Duration) -> bool {
    let started = Instant::now();
    let mut ticker = tokio::time::interval(POLL);
    ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        let mut all = true;
        for device in world.devices() {
            let health = device.engine().expect("an engine").relay_health().await;
            all &= health.connected == 0;
        }
        if all {
            return true;
        }
        if started.elapsed() >= bound {
            return false;
        }
        ticker.tick().await;
    }
}

/// Takes every plane a device's engine holds down — the circles' and its
/// inbox — and waits for the devices to notice: the world fully offline.
pub(super) async fn down_and_noticed(world: &mut World) {
    for tag in world.engine_plane_tags() {
        world
            .plane_mut(tag)
            .expect("an engine plane is the world's")
            .apply(Fault::Down)
            .await
            .expect("the plane takes the fault");
    }
    assert!(
        wait_until_disconnected(world, bounds::round_trip(Recovery::Undisturbed)).await,
        "the control's premise: the endpoint really is gone before the arm runs"
    );
}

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
