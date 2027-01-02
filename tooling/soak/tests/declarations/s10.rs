use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_whole_roster_an_arm_grows_to_is_declared_once_per_circle() {
    // S10's shape in full: the arm grows the world to the roster bound, adopting
    // every circle it builds. Each one is declared exactly once — when it is
    // built, never again when adopted — and the arm mints no device and no
    // relay, so those classes stay where the world left them.
    let sink = Arc::new(Sink::new());
    let mut world: ScenarioWorld<Timeline, EmptyDrain> = SimWorld::build(
        &shape(),
        Schedule::new(Vec::new()),
        planes_for(&shape()).await.expect("the relay planes start"),
        Timeline::in_memory(),
        EmptyDrain,
    )
    .await
    .expect("the world builds");
    world
        .declare_to(Arc::clone(&sink) as Arc<dyn DeclareSink>)
        .expect("the world declares what it minted");

    let scenario = Scenario::TenCircleRoster;
    let spec = ProfileSpec::embedded(ProfileName::Pr).expect("the pr profile parses");
    let tick = Duration::from_millis(spec.tick_ms);
    let arm = scenario
        .arm("ten-circle-roster")
        .expect("the scenario offers its arm");
    scenario
        .run(&mut world, arm, tick)
        .await
        .expect("the arm runs");

    let after = sink.seal();
    assert!(
        world.circles().len() == 10,
        "the arm grows the world to the whole roster and adopts every circle it built"
    );
    assert!(
        declared(&after, "nostr_group_id") == 10
            && declared(&after, "mls_group_id") == 10
            && declared(&after, "circle_name") == 10,
        "every circle's two ids and its name are declared exactly once"
    );
    assert!(
        declared(&after, "pubkey") == 2
            && declared(&after, "nsec") == 2
            && declared(&after, "relay_url") == 6,
        "the arm minted no device and no relay, so nothing of those classes is declared twice"
    );

    world.teardown().await.expect("teardown");
}
