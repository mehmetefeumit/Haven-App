use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_display_name_an_arm_publishes_is_declared_before_it_is_published() {
    // S26 has every device publish a profile under a name the rig minted: a
    // name is just a word, so only its declaration lets the scan find it.
    let mut shape = shape();
    shape.account_relays = 2;
    shape.profile_relays = haven_core::profile::PROFILE_POOL_MIN;
    let sink = Arc::new(Sink::new());
    let mut world: ScenarioWorld<Timeline, EmptyDrain> = SimWorld::build(
        &shape,
        Schedule::new(Vec::new()),
        planes_for(&shape).await.expect("the relay planes start"),
        Timeline::in_memory(),
        EmptyDrain,
    )
    .await
    .expect("the world builds");
    world
        .declare_to(Arc::clone(&sink) as Arc<dyn DeclareSink>)
        .expect("the world declares what it minted");
    assert!(
        declared(&sink.seal(), "petname") == 0,
        "the world names no profile"
    );

    let scenario = Scenario::IdentityPlanes;
    let spec = ProfileSpec::embedded(ProfileName::Pr).expect("the pr profile parses");
    let arm = scenario
        .arm("identity-planes-under-faults")
        .expect("the scenario offers its arm");
    scenario
        .run(&mut world, arm, Duration::from_millis(spec.tick_ms))
        .await
        .expect("the arm runs");

    assert!(
        declared(&sink.seal(), "petname") == shape.members,
        "one display name per device, each declared through the world's seam"
    );
    world.teardown().await.expect("teardown");
}
