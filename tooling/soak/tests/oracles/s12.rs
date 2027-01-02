use super::*;

use haven_soak::scenarios::s12_key_package_rotation::unexpired_control;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s12_kp_rotation_slot_holds() {
    happy_path(Scenario::KeyPackageRotation, "kp-rotation-slot").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s12_kp_expired_rejected_holds() {
    happy_path(Scenario::KeyPackageRotation, "kp-expired-rejected").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s12_a_slot_no_relay_serves_has_no_rotation_to_decide() {
    // The mis-configuration: the endpoint is gone, so the key package is never
    // acked and no plane serves the slot. `decide_kp_maintenance` fails closed
    // on a tick where nobody responded — it can neither confirm a drop nor
    // publish a rotation — so `Rotate` can never be the decision and the arm
    // grades a policy it never reached.
    let mut world = build_shaped_world(&shape_for("kp-rotation-slot")).await;
    down_and_noticed(&mut world).await;

    let report = run_arm(Scenario::KeyPackageRotation, "kp-rotation-slot", &mut world).await;
    match report {
        Ok(report) => floor_is_unusable(&report),
        // The arm refuses one step earlier, when the first key package goes
        // unacknowledged. Same finding, same verdict.
        Err(refused) => assert!(
            refused.rc() == Rc::Unusable,
            "an arm whose slot is on no plane is rc 3, never clean"
        ),
    }

    world.teardown().await.expect("teardown");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s12_a_package_that_never_expired_is_never_refused() {
    // The mis-configuration: the package the rejection arm expects refused is
    // minted under the production lifetime instead, so the engine accepts it
    // and the lifetime refusal the arm grades never happens. Its twin and the
    // silent planes still hold and the closing round is green, so the floor
    // goes unmet over green oracles: rc 3, never a cliff nobody reached.
    let mut world = build_shaped_world(&shape_for("kp-expired-rejected")).await;

    let report = unexpired_control(&mut world, pr_tick())
        .await
        .expect("the scenario runs");
    floor_is_unusable(&report);

    world.teardown().await.expect("teardown");
}
