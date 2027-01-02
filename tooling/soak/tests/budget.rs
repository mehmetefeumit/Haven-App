//! What a profile promises to fit into, checked against what its arms actually
//! cost.
//!
//! Every arm's deadline is DERIVED — a composition of `oracle::bounds` terms —
//! so this test does not check a number somebody typed. It checks that the sum
//! of the bounds the product's own constants imply, plus the headroom the
//! profile keeps, still fits inside the run budget that profile declares. When a
//! constant in haven-core moves, this is what says whether the PR lane still
//! fits, rather than a lane timing out at 3 a.m.
//!
//! # The run budget, not the deadline above it
//!
//! `run_budget_secs` is the work; `deadline_secs` is the timeout the lane arms
//! ABOVE it, so a hung run is killed with time left to write its banner, its
//! timeline and its verdict. Summing against the deadline would spend the
//! finalisation window on scenarios. The tie between the profile's declared
//! deadline and the workflow's own literal belongs to
//! `check_soak_lane_reachable.sh`: a crate test that parsed a workflow would
//! duplicate a guard and split its ownership.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use haven_soak::nemesis::generator::{Generator, READ_FAULTS};
use haven_soak::nemesis::read;
use haven_soak::nemesis::types::{Op, Schedule};
use haven_soak::oracle::{bounds, Recovery};
use haven_soak::profiles::{ProfileName, ProfileSpec};
use haven_soak::scenarios::{registry, Scenario};

/// A seed for pricing the schedule. Any seed prices the same, because the
/// generator places exactly one probe per slot and the slot count is a property
/// of the WORLD's shape, not of the draw — which is what makes a budget
/// derivable from a profile at all.
const PRICING_SEED: u64 = 0x5eed;

/// Every profile, from the narrowest that runs an arm up.
const PR: &[ProfileName] = &[ProfileName::Pr, ProfileName::Nightly, ProfileName::Weekly];
const NIGHTLY: &[ProfileName] = &[ProfileName::Nightly, ProfileName::Weekly];
const WEEKLY: &[ProfileName] = &[ProfileName::Weekly];

/// An arm as it was: its scenario, its label, the profiles that ran it, its
/// floor (faults, epochs, deliveries, canaries) and its recovery.
type OriginalArm = (
    &'static str,
    &'static str,
    &'static [ProfileName],
    [u64; 4],
    &'static str,
);

/// Every arm this rig offered when its port to the current engine began.
/// Frozen: an arm leaves this list never, and `arms.tsv` names the decision
/// behind every row that differs from it.
const ORIGINAL: [OriginalArm; 72] = [
    (
        "S01",
        "all-relay-outage",
        NIGHTLY,
        [2, 0, 2, 2],
        "reconnect",
    ),
    ("S01", "rolling-outage", NIGHTLY, [3, 0, 2, 6], "reconnect"),
    ("S01", "single-relay-outage", PR, [1, 0, 2, 2], "reconnect"),
    (
        "S02",
        "commit-class-only",
        NIGHTLY,
        [1, 1, 2, 3],
        "undisturbed",
    ),
    (
        "S02",
        "partitioned-receiver",
        NIGHTLY,
        [2, 1, 2, 4],
        "undisturbed",
    ),
    (
        "S03",
        "lost-commit-strands",
        NIGHTLY,
        [3, 1, 1, 6],
        "undisturbed",
    ),
    (
        "S03",
        "lost-commit-unnamed",
        WEEKLY,
        [3, 1, 1, 7],
        "undisturbed",
    ),
    (
        "S04",
        "offline-across-commits",
        NIGHTLY,
        [0, 3, 2, 3],
        "undisturbed",
    ),
    (
        "S04",
        "offline-across-removal",
        NIGHTLY,
        [0, 1, 2, 3],
        "undisturbed",
    ),
    (
        "S04",
        "offline-past-retention",
        NIGHTLY,
        [0, 6, 2, 5],
        "undisturbed",
    ),
    ("S04", "offline-quiet", NIGHTLY, [0, 0, 2, 3], "undisturbed"),
    (
        "S05",
        "confirm-err-is-not-a-failure",
        NIGHTLY,
        [0, 0, 1, 5],
        "undisturbed",
    ),
    (
        "S05",
        "kill-receive-auto-commit",
        WEEKLY,
        [1, 1, 1, 4],
        "undisturbed",
    ),
    (
        "S05",
        "kill-send-plane",
        NIGHTLY,
        [1, 0, 1, 4],
        "undisturbed",
    ),
    (
        "S05",
        "kill-sweep-eviction",
        NIGHTLY,
        [1, 0, 1, 3],
        "undisturbed",
    ),
    (
        "S05",
        "negative-gates-silent",
        NIGHTLY,
        [1, 1, 1, 5],
        "undisturbed",
    ),
    ("S06", "stuck-row-sweep", PR, [0, 1, 1, 4], "undisturbed"),
    (
        "S08",
        "buried-on-a-relay-without-negentropy",
        NIGHTLY,
        [1, 0, 2, 7],
        "undisturbed",
    ),
    (
        "S08",
        "buried-past-the-cap",
        NIGHTLY,
        [0, 1, 2, 6],
        "undisturbed",
    ),
    (
        "S08",
        "unpacked-control",
        NIGHTLY,
        [0, 1, 2, 5],
        "undisturbed",
    ),
    (
        "S09",
        "member-commit-past-expiration-applied",
        NIGHTLY,
        [0, 1, 2, 2],
        "undisturbed",
    ),
    (
        "S09",
        "past-expiration-dropped-by-the-relay-pool",
        NIGHTLY,
        [2, 0, 2, 3],
        "undisturbed",
    ),
    (
        "S09",
        "rewrap-created-at-binding",
        NIGHTLY,
        [1, 0, 2, 2],
        "undisturbed",
    ),
    (
        "S09",
        "standing-adversary",
        NIGHTLY,
        [3, 0, 2, 6],
        "undisturbed",
    ),
    (
        "S10",
        "ten-circle-roster",
        NIGHTLY,
        [1, 0, 10, 4],
        "reconnect",
    ),
    (
        "S11",
        "quiet-circle-resume",
        PR,
        [0, 0, 1, 4],
        "undisturbed",
    ),
    (
        "S12",
        "kp-expired-rejected",
        NIGHTLY,
        [0, 0, 1, 3],
        "undisturbed",
    ),
    (
        "S12",
        "kp-rotation-slot",
        NIGHTLY,
        [0, 0, 1, 8],
        "undisturbed",
    ),
    (
        "S13",
        "hydration-quarantine",
        PR,
        [0, 0, 1, 3],
        "undisturbed",
    ),
    (
        "S14",
        "race-anchor-exhausted",
        NIGHTLY,
        [0, 0, 1, 5],
        "undisturbed",
    ),
    (
        "S14",
        "race-no-restart",
        NIGHTLY,
        [0, 0, 2, 3],
        "undisturbed",
    ),
    (
        "S14",
        "race-restart-after-confirm",
        NIGHTLY,
        [0, 0, 1, 4],
        "undisturbed",
    ),
    (
        "S14",
        "race-restart-before-confirm",
        NIGHTLY,
        [0, 0, 1, 4],
        "undisturbed",
    ),
    (
        "S16",
        "member-future-header-flood",
        NIGHTLY,
        [1, 1, 1, 4],
        "undisturbed",
    ),
    (
        "S16",
        "outsider-flood",
        NIGHTLY,
        [1, 0, 1, 4],
        "undisturbed",
    ),
    (
        "S16",
        "pending-window-flood",
        NIGHTLY,
        [2, 0, 1, 4],
        "undisturbed",
    ),
    (
        "S16",
        "processed-ids-growth",
        NIGHTLY,
        [0, 7, 1, 4],
        "undisturbed",
    ),
    (
        "S17",
        "closed-prefixes",
        NIGHTLY,
        [11, 0, 1, 11],
        "throttled",
    ),
    ("S17", "full-intake", WEEKLY, [1, 0, 1, 2], "undisturbed"),
    ("S17", "notice", NIGHTLY, [1, 0, 1, 1], "undisturbed"),
    (
        "S18",
        "location-resumes-after-the-ack",
        NIGHTLY,
        [1, 1, 1, 3],
        "undisturbed",
    ),
    (
        "S18",
        "swallowed-ok-founding-welcome",
        NIGHTLY,
        [1, 0, 1, 3],
        "undisturbed",
    ),
    (
        "S18",
        "swallowed-ok-location-send",
        NIGHTLY,
        [1, 0, 1, 5],
        "undisturbed",
    ),
    (
        "S18",
        "swallowed-ok-peers-online-converge",
        NIGHTLY,
        [1, 1, 1, 5],
        "undisturbed",
    ),
    (
        "S18",
        "swallowed-ok-relay-update",
        NIGHTLY,
        [1, 1, 1, 7],
        "undisturbed",
    ),
    ("S19", "commit-gap", NIGHTLY, [0, 1, 1, 5], "undisturbed"),
    (
        "S19",
        "cross-sub-eose",
        NIGHTLY,
        [1, 0, 1, 2],
        "undisturbed",
    ),
    (
        "S19",
        "duplicate-replay",
        NIGHTLY,
        [1, 0, 1, 2],
        "undisturbed",
    ),
    (
        "S19",
        "reordered-pages",
        NIGHTLY,
        [1, 0, 2, 2],
        "undisturbed",
    ),
    ("S20", "clamped-limit", NIGHTLY, [1, 0, 1, 3], "undisturbed"),
    (
        "S20",
        "cold-first-connect",
        NIGHTLY,
        [1, 0, 1, 2],
        "undisturbed",
    ),
    (
        "S20",
        "future-dated-page",
        NIGHTLY,
        [0, 0, 1, 3],
        "undisturbed",
    ),
    ("S20", "healthy-drain", NIGHTLY, [0, 0, 1, 2], "undisturbed"),
    ("S20", "refused-page", NIGHTLY, [1, 0, 1, 3], "undisturbed"),
    (
        "S20",
        "same-second-pile-up",
        NIGHTLY,
        [0, 0, 1, 3],
        "undisturbed",
    ),
    (
        "S20",
        "same-second-pile-up-without-negentropy",
        NIGHTLY,
        [1, 0, 1, 5],
        "undisturbed",
    ),
    (
        "S21",
        "removal-delivered-commit",
        NIGHTLY,
        [1, 1, 1, 5],
        "undisturbed",
    ),
    ("S21", "removal-lag", NIGHTLY, [1, 1, 2, 3], "undisturbed"),
    (
        "S21",
        "removal-withheld-commit",
        NIGHTLY,
        [1, 1, 2, 6],
        "undisturbed",
    ),
    (
        "S22",
        "oversized-commit",
        NIGHTLY,
        [1, 1, 1, 4],
        "undisturbed",
    ),
    (
        "S22",
        "oversized-removal-wedges-the-circle",
        NIGHTLY,
        [1, 0, 1, 6],
        "undisturbed",
    ),
    (
        "S22",
        "oversized-welcome",
        NIGHTLY,
        [1, 0, 1, 3],
        "undisturbed",
    ),
    (
        "S22",
        "refusal-is-relay-count-invariant",
        NIGHTLY,
        [2, 1, 1, 2],
        "undisturbed",
    ),
    (
        "S23",
        "chained-commit-backlog",
        NIGHTLY,
        [0, 2, 2, 5],
        "undisturbed",
    ),
    (
        "S24",
        "collided-circles-leave-apart",
        NIGHTLY,
        [0, 0, 1, 3],
        "undisturbed",
    ),
    (
        "S25",
        "dead-and-silent-relays",
        WEEKLY,
        [3, 0, 3, 6],
        "reconnect",
    ),
    (
        "S26",
        "identity-planes-under-faults",
        NIGHTLY,
        [1, 0, 1, 4],
        "undisturbed",
    ),
    (
        "S27",
        "gated-inbox-welcome",
        WEEKLY,
        [2, 0, 1, 5],
        "undisturbed",
    ),
    (
        "S28",
        "invite-across-an-offline-member",
        WEEKLY,
        [0, 1, 1, 3],
        "undisturbed",
    ),
    (
        "S28",
        "invite-commit-unacknowledged",
        WEEKLY,
        [1, 1, 1, 5],
        "undisturbed",
    ),
    (
        "S28",
        "invite-welcome-refused",
        WEEKLY,
        [1, 1, 1, 4],
        "undisturbed",
    ),
    ("S29", "large-roster", WEEKLY, [0, 45, 1, 4], "undisturbed"),
];

/// The arms of [`ORIGINAL`] the crate does not run yet. An arm leaves this
/// list in the change that registers it, and the list goes with its last arm.
const UNPORTED: [(&str, &str); 66] = [
    ("S02", "commit-class-only"),
    ("S02", "partitioned-receiver"),
    ("S03", "lost-commit-strands"),
    ("S03", "lost-commit-unnamed"),
    ("S04", "offline-across-commits"),
    ("S04", "offline-across-removal"),
    ("S04", "offline-past-retention"),
    ("S04", "offline-quiet"),
    ("S05", "confirm-err-is-not-a-failure"),
    ("S05", "kill-receive-auto-commit"),
    ("S05", "kill-send-plane"),
    ("S05", "kill-sweep-eviction"),
    ("S05", "negative-gates-silent"),
    ("S08", "buried-on-a-relay-without-negentropy"),
    ("S08", "buried-past-the-cap"),
    ("S08", "unpacked-control"),
    ("S09", "member-commit-past-expiration-applied"),
    ("S09", "past-expiration-dropped-by-the-relay-pool"),
    ("S09", "rewrap-created-at-binding"),
    ("S09", "standing-adversary"),
    ("S10", "ten-circle-roster"),
    ("S12", "kp-expired-rejected"),
    ("S12", "kp-rotation-slot"),
    ("S14", "race-anchor-exhausted"),
    ("S14", "race-no-restart"),
    ("S14", "race-restart-after-confirm"),
    ("S14", "race-restart-before-confirm"),
    ("S16", "member-future-header-flood"),
    ("S16", "outsider-flood"),
    ("S16", "pending-window-flood"),
    ("S16", "processed-ids-growth"),
    ("S17", "closed-prefixes"),
    ("S17", "full-intake"),
    ("S17", "notice"),
    ("S18", "location-resumes-after-the-ack"),
    ("S18", "swallowed-ok-founding-welcome"),
    ("S18", "swallowed-ok-location-send"),
    ("S18", "swallowed-ok-peers-online-converge"),
    ("S18", "swallowed-ok-relay-update"),
    ("S19", "commit-gap"),
    ("S19", "cross-sub-eose"),
    ("S19", "duplicate-replay"),
    ("S19", "reordered-pages"),
    ("S20", "clamped-limit"),
    ("S20", "cold-first-connect"),
    ("S20", "future-dated-page"),
    ("S20", "healthy-drain"),
    ("S20", "refused-page"),
    ("S20", "same-second-pile-up"),
    ("S20", "same-second-pile-up-without-negentropy"),
    ("S21", "removal-delivered-commit"),
    ("S21", "removal-lag"),
    ("S21", "removal-withheld-commit"),
    ("S22", "oversized-commit"),
    ("S22", "oversized-removal-wedges-the-circle"),
    ("S22", "oversized-welcome"),
    ("S22", "refusal-is-relay-count-invariant"),
    ("S23", "chained-commit-backlog"),
    ("S24", "collided-circles-leave-apart"),
    ("S25", "dead-and-silent-relays"),
    ("S26", "identity-planes-under-faults"),
    ("S27", "gated-inbox-welcome"),
    ("S28", "invite-across-an-offline-member"),
    ("S28", "invite-commit-unacknowledged"),
    ("S28", "invite-welcome-refused"),
    ("S29", "large-roster"),
];

/// The profile's tick period, which the quiescence bound pays for its stability
/// window.
const fn tick(spec: &ProfileSpec) -> Duration {
    Duration::from_millis(spec.tick_ms)
}

/// Every (scenario, arm) a profile declares.
fn declared(spec: &ProfileSpec) -> Vec<(Scenario, &'static haven_soak::scenarios::Arm)> {
    let mut out = Vec::new();
    for selection in &spec.scenarios {
        let scenario = Scenario::with_id(&selection.id).expect("a profile names a known scenario");
        for label in &selection.arms {
            out.push((
                scenario,
                scenario.arm(label).expect("a profile names a known arm"),
            ));
        }
    }
    out
}

/// The summed deadlines of everything a profile runs.
fn summed(spec: &ProfileSpec) -> Duration {
    declared(spec)
        .iter()
        .map(|(_, arm)| arm.deadline(tick(spec), &spec.world))
        .sum()
}

/// How many probe rounds the background schedule asks for in this world.
///
/// Read off the materialised schedule rather than recomputed here: the driver
/// grades one round per `Op::Probe`, so the op list IS the price list.
fn scheduled_probes(spec: &ProfileSpec) -> u32 {
    let schedule = Generator::new(spec.clone(), PRICING_SEED).schedule(&spec.world);
    u32::try_from(
        schedule
            .ops()
            .iter()
            .filter(|scheduled| scheduled.op == Op::Probe)
            .count(),
    )
    .unwrap_or(u32::MAX)
}

/// How many location sends the background schedule makes into a fault.
fn scheduled_sends(spec: &ProfileSpec) -> u32 {
    let schedule = Generator::new(spec.clone(), PRICING_SEED).schedule(&spec.world);
    u32::try_from(
        schedule
            .ops()
            .iter()
            .filter(|scheduled| matches!(scheduled.op, Op::Send { .. }))
            .count(),
    )
    .unwrap_or(u32::MAX)
}

/// How many slots of the schedule draw their fault from `READ_FAULTS`, each of
/// which places a read when its draw is a `REQ` fault.
///
/// The slots, not the reads: which slot draws a `REQ` fault is the seed's, and
/// a budget priced off one draw would not hold for another.
fn read_slots_of(schedule: &Schedule) -> u32 {
    u32::try_from(
        schedule
            .ops()
            .iter()
            .filter(|scheduled| {
                matches!(scheduled.op, Op::Fault { fault, .. } if READ_FAULTS.contains(&fault))
            })
            .count(),
    )
    .unwrap_or(u32::MAX)
}

/// [`read_slots_of`] the profile's priced schedule.
fn read_slots(spec: &ProfileSpec) -> u32 {
    read_slots_of(&Generator::new(spec.clone(), PRICING_SEED).schedule(&spec.world))
}

/// What the NEMESIS phase costs, priced the way an arm is priced.
///
/// The driver walks the schedule before it runs a single arm, and that walk is
/// graded: one `LocationRoundTrip` round per scheduled probe, and a final
/// O1/O2/O6/O7 round over the settled world (O7 waits for nothing, so it adds
/// no term). Every one of those rounds is graded
/// at `Recovery::Reconnect`, because a slot may have healed a dropped endpoint
/// and the pool's own ladder is then in the path. Each location send the
/// schedule makes into a fault waits at most one connect and one
/// acknowledgement window before the walk goes on. A seal held behind input
/// not yet taken in waits for the hold to end first, unpriced as a probe's
/// own pre-seal waits are: on a loopback relay it ends when a replay does, and
/// one that outlives its bound fails the run's floor anyway.
///
/// A read into a `REQ` fault waits for its fixes inside the slot's probe
/// round, and pays its pause, resume, met check and entry before it
/// (`nemesis::read::cost`) — once for every slot that may draw one, its
/// peer's seal unpriced as a send's is.
///
/// One round-trip budget per ROUND, which is exactly the model
/// `Arm::deadline` uses — the two halves of a run have to be priced in the same
/// units or the sum means nothing.
fn nemesis_cost(spec: &ProfileSpec) -> Duration {
    bounds::round_trip(Recovery::Reconnect) * scheduled_probes(spec)
        + bounds::faulted_location_send() * scheduled_sends(spec)
        + read::cost() * read_slots(spec)
        + bounds::quiescence(Recovery::Reconnect, tick(spec))
        + bounds::round_trip(Recovery::Reconnect)
}

#[test]
fn every_profile_fits_inside_its_own_run_budget() {
    for name in ProfileName::ALL {
        let spec = ProfileSpec::embedded(name).expect("an embedded profile");
        let margin = Duration::from_secs(spec.margin_secs);
        let budget = Duration::from_secs(spec.run_budget_secs);
        assert!(
            summed(&spec) + nemesis_cost(&spec) + margin <= budget,
            "the summed deadlines of the WHOLE run — the arms and the background \
             schedule the driver walks before them — plus the margin no longer \
             fit the run budget; run fewer arms or raise the budget, never \
             loosen a bound"
        );
    }
}

#[test]
fn the_nemesis_phase_is_priced_from_the_schedule_the_run_walks() {
    // A phase nobody priced is a phase whose cost cannot move when a product
    // constant does. Re-derived here from the same two things the driver uses:
    // the op list, and the bound each round is graded against.
    for name in ProfileName::ALL {
        let spec = ProfileSpec::embedded(name).expect("an embedded profile");
        let probes = scheduled_probes(&spec);
        assert!(
            probes > 0,
            "a schedule with no probe round grades nothing at all, and the \
             background phase would then be a walk nobody looked at"
        );
        let sends = scheduled_sends(&spec);
        assert!(
            sends > 0,
            "a schedule that sends nothing into a fault faults an idle world"
        );
        let read_slots = read_slots(&spec);
        assert!(
            read_slots > 0,
            "a schedule with no slot that may read leaves every REQ fault unmet"
        );
        assert!(
            nemesis_cost(&spec)
                == bounds::round_trip(Recovery::Reconnect) * probes
                    + bounds::faulted_location_send() * sends
                    + read::cost() * read_slots
                    + bounds::quiescence(Recovery::Reconnect, tick(&spec))
                    + bounds::round_trip(Recovery::Reconnect),
            "the phase's price is its probe rounds, its sends into a fault, its \
             reads and its teardown round, and nothing else"
        );
        // The reads a draw makes are the seed's; the slots that may make one
        // are the world's, and pay for every draw.
        for seed in 0..256 {
            let schedule = Generator::new(spec.clone(), seed).schedule(&spec.world);
            let reads = schedule
                .ops()
                .iter()
                .filter(|scheduled| matches!(scheduled.op, Op::Read { .. }))
                .count();
            assert!(
                read_slots_of(&schedule) == read_slots
                    && reads <= usize::try_from(read_slots).unwrap_or(usize::MAX),
                "a seed draws more reads than the slots the budget prices"
            );
        }
    }
    // Seed-independent: the slot count is a property of the world's shape, so a
    // budget derived from one seed prices every run of that profile.
    let spec = ProfileSpec::embedded(ProfileName::Pr).expect("the pr profile");
    let one = Generator::new(spec.clone(), 1).schedule(&spec.world);
    let other = Generator::new(spec.clone(), 2).schedule(&spec.world);
    let probes_of = |schedule: &haven_soak::nemesis::types::Schedule| {
        schedule
            .ops()
            .iter()
            .filter(|scheduled| scheduled.op == Op::Probe)
            .count()
    };
    assert!(
        probes_of(&one) == probes_of(&other),
        "two seeds must price the same, or a budget is a property of a draw"
    );
}

#[test]
fn every_registered_scenario_runs_in_at_least_one_profile() {
    for scenario in registry() {
        let declared = ProfileName::ALL.into_iter().any(|name| {
            ProfileSpec::embedded(name)
                .expect("an embedded profile")
                .arms(scenario.id())
                .is_some()
        });
        assert!(
            declared,
            "a registered scenario no profile runs is a scenario nothing executes"
        );
    }
}

#[test]
fn every_arm_of_every_registered_scenario_runs_in_at_least_one_profile() {
    for scenario in registry() {
        for arm in scenario.arms() {
            let declared = ProfileName::ALL.into_iter().any(|name| {
                ProfileSpec::embedded(name)
                    .expect("an embedded profile")
                    .arms(scenario.id())
                    .is_some_and(|labels| labels.iter().any(|label| label == arm.label))
            });
            assert!(
                declared,
                "an arm no profile declares is an arm nothing ever runs"
            );
        }
    }
}

/// No arm is lost on the way to the current engine: each of the original ones
/// is either registered or named as not ported yet, never both, and a
/// registered one runs in exactly the profiles it ran in.
#[test]
fn every_original_arm_is_registered_or_named_unported_and_keeps_its_profiles() {
    let registered: BTreeSet<(&str, &str)> = registry()
        .iter()
        .flat_map(|scenario| scenario.arms().iter().map(|arm| (scenario.id(), arm.label)))
        .collect();
    let unported: BTreeSet<(&str, &str)> = UNPORTED.into_iter().collect();
    let original: BTreeSet<(&str, &str)> = ORIGINAL
        .iter()
        .map(|&(scenario, arm, ..)| (scenario, arm))
        .collect();
    assert!(
        original.len() == ORIGINAL.len() && unported.len() == UNPORTED.len(),
        "a list names one arm twice"
    );
    assert!(
        registered.is_disjoint(&unported),
        "an arm the crate runs is still listed as unported"
    );
    assert!(
        unported.is_subset(&original),
        "an arm listed as unported was never an original one"
    );
    assert!(
        original
            .iter()
            .all(|arm| registered.contains(arm) || unported.contains(arm)),
        "an original arm is neither registered nor listed as unported"
    );
    for (scenario, arm, profiles, ..) in ORIGINAL {
        for name in ProfileName::ALL {
            let runs = ProfileSpec::embedded(name)
                .expect("an embedded profile")
                .arms(scenario)
                .is_some_and(|labels| labels.iter().any(|label| label == arm));
            assert!(
                runs == (registered.contains(&(scenario, arm)) && profiles.contains(&name)),
                "{scenario}/{arm} runs in a profile it did not, or not in one it did"
            );
        }
    }
}

/// The arms table: one row per arm the rig has or is to have.
const TABLE: &str = include_str!("../arms.tsv");

/// The table's columns, in order.
const COLUMNS: [&str; 10] = [
    "scenario",
    "arm",
    "profiles",
    "faults_applied",
    "epochs_crossed",
    "deliveries_observed",
    "canaries_caught",
    "recovery",
    "status",
    "reason",
];

/// A cell the change that ports the arm sets.
const UNSET: &str = "?";

/// No reason: the row is what the original arm was.
const NO_REASON: &str = "-";

/// One row of the table, its cells as the file spells them.
struct Row {
    key: (&'static str, &'static str),
    /// Profiles, the four floor terms, recovery.
    declared: [&'static str; 6],
    ported: bool,
    reason: &'static str,
}

fn table() -> Vec<Row> {
    let mut lines = TABLE.lines().filter(|line| !line.starts_with('#'));
    assert!(
        lines
            .next()
            .is_some_and(|header| header.split('\t').eq(COLUMNS)),
        "the table's first line does not name its columns"
    );
    lines
        .enumerate()
        .map(|(row, line)| {
            let cells: Vec<&str> = line.split('\t').collect();
            let [scenario, arm, profiles, faults, epochs, deliveries, canaries, recovery, status, reason] =
                cells[..]
            else {
                panic!("a row has more or fewer cells than the table has columns: row {row}");
            };
            assert!(
                cells.iter().all(|cell| !cell.trim().is_empty()),
                "a row has an empty cell: row {row}"
            );
            assert!(
                ["ported", "unported"].contains(&status),
                "a row has a status of its own: row {row}"
            );
            Row {
                key: (scenario, arm),
                declared: [profiles, faults, epochs, deliveries, canaries, recovery],
                ported: status == "ported",
                reason,
            }
        })
        .collect()
}

/// How the table spells a list of profiles.
fn spelled(profiles: impl IntoIterator<Item = ProfileName>) -> String {
    let names: Vec<&str> = profiles.into_iter().map(ProfileName::as_str).collect();
    names.join(",")
}

/// How the table spells a recovery.
const fn recovery_name(recovery: Recovery) -> &'static str {
    match recovery {
        Recovery::Undisturbed => "undisturbed",
        Recovery::Reconnect => "reconnect",
        Recovery::Throttled => "throttled",
    }
}

/// The table and the crate say the same of every arm that runs: its profiles,
/// its floor and its recovery. An arm in one of them alone is red, so neither a
/// registered arm with no row nor an `unported` row that runs can stand.
#[test]
fn the_registry_is_exactly_the_ported_rows_of_the_table() {
    let specs =
        ProfileName::ALL.map(|name| (name, ProfileSpec::embedded(name).expect("a profile")));
    let registered: BTreeSet<((&str, &str), [String; 6])> = registry()
        .iter()
        .flat_map(|scenario| scenario.arms().iter().map(move |arm| (scenario.id(), arm)))
        .map(|(scenario, arm)| {
            let runs = specs.iter().filter(|(_, spec)| {
                spec.arms(scenario)
                    .is_some_and(|labels| labels.iter().any(|label| label == arm.label))
            });
            (
                (scenario, arm.label),
                [
                    spelled(runs.map(|(name, _)| *name)),
                    arm.floor.faults_applied.to_string(),
                    arm.floor.epochs_crossed.to_string(),
                    arm.floor.deliveries_observed.to_string(),
                    arm.floor.canaries_caught.to_string(),
                    recovery_name(arm.recovery).to_owned(),
                ],
            )
        })
        .collect();
    let ported: BTreeSet<((&str, &str), [String; 6])> = table()
        .iter()
        .filter(|row| row.ported)
        .map(|row| (row.key, row.declared.map(str::to_owned)))
        .collect();
    let differ = registered
        .symmetric_difference(&ported)
        .map(|((scenario, arm), _)| format!("{scenario} {arm}"))
        .collect::<Vec<_>>()
        .join(", ");
    assert!(
        differ.is_empty(),
        "the crate and arms.tsv differ on {differ}"
    );
}

/// The frozen arms stay provable: each has its row, and a row that differs from
/// what the arm was, or that was added, names the decision behind it. Only an
/// added row no change has ported yet may leave a cell unset.
#[test]
fn every_original_arm_keeps_its_row_and_every_change_to_one_names_its_reason() {
    let rows = table();
    let keys: BTreeSet<_> = rows.iter().map(|row| row.key).collect();
    assert!(keys.len() == rows.len(), "the table names one arm twice");

    let originals: BTreeMap<(&str, &str), [String; 6]> = ORIGINAL
        .iter()
        .map(|&(scenario, arm, profiles, floor, recovery)| {
            let [faults, epochs, deliveries, canaries] = floor.map(|term| term.to_string());
            (
                (scenario, arm),
                [
                    spelled(profiles.iter().copied()),
                    faults,
                    epochs,
                    deliveries,
                    canaries,
                    recovery.to_owned(),
                ],
            )
        })
        .collect();
    assert!(
        originals.keys().all(|key| keys.contains(key)),
        "an original arm has no row"
    );
    for row in &rows {
        let original = originals.get(&row.key);
        let (scenario, arm) = row.key;
        assert!(
            original.is_some_and(|was| *was == row.declared) || row.reason != NO_REASON,
            "{scenario} {arm} is not what the original arm was, and its row says no reason"
        );
        assert!(
            (original.is_none() && !row.ported) || !row.declared.contains(&UNSET),
            "{scenario} {arm} leaves a cell unset"
        );
    }
    let unported: BTreeSet<_> = rows
        .iter()
        .filter(|row| !row.ported && originals.contains_key(&row.key))
        .map(|row| row.key)
        .collect();
    assert!(
        unported == UNPORTED.into_iter().collect(),
        "the table and the list of unported arms differ"
    );
}

/// A test the build leaves out belongs to an arm still to port: a scenario's
/// test file is named by a `mod` line exactly when the scenario is registered,
/// and `tests/unported` is empty once no arm is unported.
#[test]
fn a_test_file_out_of_the_build_belongs_to_an_arm_still_to_port() {
    let tests = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let files = |dir: &str| -> Vec<String> {
        std::fs::read_dir(tests.join(dir)).map_or_else(
            |_| Vec::new(),
            |entries| {
                entries
                    .map(|entry| entry.expect("an entry").file_name())
                    .map(|name| name.into_string().expect("a file name"))
                    .collect()
            },
        )
    };
    for dir in ["declarations", "oracles"] {
        let main = std::fs::read_to_string(tests.join(dir).join("main.rs")).expect("a main.rs");
        let scenarios: Vec<String> = files(dir)
            .into_iter()
            .filter(|name| name != "main.rs")
            .map(|name| name.trim_end_matches(".rs").to_owned())
            .collect();
        assert!(!scenarios.is_empty(), "no scenario's tests were read");
        for module in scenarios {
            let named = main.lines().any(|line| line == format!("mod {module};"));
            assert!(
                named == Scenario::with_id(&module.to_uppercase()).is_some(),
                "tests/{dir}/{module}.rs is built and its scenario is not registered, or the reverse"
            );
        }
    }
    assert!(
        files("unported").is_empty() || table().iter().any(|row| !row.ported),
        "every arm is ported and tests/unported still holds a file nothing builds"
    );
}

#[test]
fn the_profiles_escalate_rather_than_diverge() {
    // pr ⊆ nightly ⊆ weekly: a nightly red must never be something the PR lane
    // silently stopped covering.
    let pr = ProfileSpec::embedded(ProfileName::Pr).expect("pr");
    let nightly = ProfileSpec::embedded(ProfileName::Nightly).expect("nightly");
    let weekly = ProfileSpec::embedded(ProfileName::Weekly).expect("weekly");
    for (smaller, larger) in [(&pr, &nightly), (&nightly, &weekly)] {
        for selection in &smaller.scenarios {
            let wider = larger
                .arms(&selection.id)
                .expect("a wider profile runs every scenario a narrower one does");
            for label in &selection.arms {
                assert!(
                    wider.contains(label),
                    "a wider profile drops an arm a narrower one runs"
                );
            }
        }
    }
}

#[test]
fn every_profile_names_an_arm_that_exists_and_no_scenario_twice() {
    for name in ProfileName::ALL {
        let spec = ProfileSpec::embedded(name).expect("an embedded profile");
        let mut seen: Vec<&str> = Vec::new();
        for selection in &spec.scenarios {
            assert!(
                !seen.contains(&selection.id.as_str()),
                "a profile declares one scenario twice, so one declaration is ignored"
            );
            seen.push(&selection.id);
            let scenario =
                Scenario::with_id(&selection.id).expect("a profile names a known scenario");
            for label in &selection.arms {
                assert!(
                    scenario.arm(label).is_some(),
                    "a profile names an arm its scenario does not offer"
                );
            }
        }
    }
}

#[test]
fn a_bigger_profile_costs_more_than_a_smaller_one() {
    // The sums are only meaningful if they move with what is run: three
    // profiles with the same total would mean the price is not derived from the
    // arms and the world at all. The whole run, because the nightly and the
    // weekly can hold the same arms and then differ in their world alone.
    let pr = ProfileSpec::embedded(ProfileName::Pr).expect("pr");
    let nightly = ProfileSpec::embedded(ProfileName::Nightly).expect("nightly");
    let weekly = ProfileSpec::embedded(ProfileName::Weekly).expect("weekly");
    let price = |spec: &ProfileSpec| summed(spec) + nemesis_cost(spec);
    assert!(price(&nightly) > price(&pr), "nightly runs strictly more");
    assert!(
        price(&weekly) > price(&nightly),
        "weekly runs strictly more"
    );
}

#[test]
fn the_pr_budget_has_room_for_the_run_it_makes_and_not_much_more() {
    // The honest lever if this ever fails is fewer arms or a longer budget —
    // never a loosened bound and never a retry. Asserted in both directions, so
    // a budget that grew past what it buys, or an arm that quietly halved its
    // own deadline, shows up here rather than as slack nobody re-reads.
    let spec = ProfileSpec::embedded(ProfileName::Pr).expect("pr");
    let priced = summed(&spec) + nemesis_cost(&spec);
    let budget = Duration::from_secs(spec.run_budget_secs);
    assert!(priced + Duration::from_secs(spec.margin_secs) <= budget);
    assert!(
        priced * 2 > budget,
        "the PR run no longer uses half the budget it reserves; either a bound \
         stopped being waited for, or the budget is stale"
    );
}
