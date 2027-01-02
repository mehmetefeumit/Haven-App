//! The scenarios this crate runs.
//!
//! A scenario is a script with a grade attached: it puts the world into a
//! specific, deliberately broken state, watches the product come out of it, and
//! answers with the oracles' verdicts plus its own expectation floor. The floor
//! is what makes the verdicts worth reading — an arm that applied no fault and
//! delivered nothing passes every oracle in the registry, because there was
//! nothing for any of them to catch.
//!
//! # An enum, not a registry of trait objects
//!
//! The set is closed and the compiler checks it. A scenario that is not in
//! [`Scenario::REGISTRY`] cannot be listed, run or budgeted, and one that is
//! cannot be listed without an implementation — which is what `--list-scenarios`
//! reads, rather than the profile TOMLs it is supposed to be checked against.
//!
//! # Who applies which fault
//!
//! The nemesis schedule is the run's BACKGROUND: the world applies it, tick by
//! tick, whatever a scenario is doing. An arm that needs one exact fault on one
//! exact plane at one exact moment applies it itself, because an expectation
//! floor may never depend on a random draw having chosen the right relay. Both
//! go through the same `RelayPlane::apply`, so there is one mechanism and two
//! callers.
//!
//! # Every deadline is derived, never typed
//!
//! [`Arm::deadline`] is a composition of `oracle::bounds` terms — the recovery
//! the arm's world is coming out of, the re-subscribe ladder when a device
//! restarts, and one round-trip budget per probe round. `tests/budget.rs` sums
//! them per profile against that profile's own run budget, so a scenario that
//! grows past the PR lane cannot be added without the sum saying so.

pub mod s01_relay_outage;
pub mod s06_stuck_row;
pub mod s11_quiet_circle;
pub mod s13_quarantine;

use std::fmt;
use std::time::Duration;

use haven_core::circle::MemberKeyPackage;
use haven_core::nostr::mls::types::GroupId;
use haven_core::relay::fanout::LocationPublish;
use haven_core::relay::RelayStatus;
use nostr::prelude::{Event, EventId};

use crate::nemesis::types::Fault;

use crate::oracle::bounds;
use crate::oracle::undecryptable;
use crate::oracle::vacuity::{grade, ExpectationFloor, Observed};
use crate::oracle::{Invariant, Reach, Recovery, Round, Verdict};
use crate::profiles::WorldShape;
use crate::rc::Rc;
use crate::relay::{EndpointId, Ledger, SimRelay};
use crate::rig::circle::WITNESS_BOUND;
use crate::rig::{
    poll_until, sim_magnitude, Change, Changed, CircleTag, DeviceTag, LogDrain, PublishVerdict,
    RelayPlane, RelayTag, RigError, SimCircle, SimDevice, SimWorld, Step, TimelineSink,
};

/// The world every scenario runs against.
///
/// Concrete in its relay plane, generic in its timeline and its log drain. A
/// scenario needs a relay it can BREAK and then read the frames back off — the
/// `CLOSED` text a prefix arm compares byte for byte, the client-facing
/// acknowledgement Rule 13 turns on, the second `EVENT` frame a duplicate arm
/// counts — and none of that is expressible through a trait whose whole purpose
/// is to let the rig compile without a relay. The other two planes stay generic
/// because a scenario neither reads nor breaks them.
pub type ScenarioWorld<T, L> = SimWorld<SimRelay, T, L>;

/// The smallest world any scenario can be run in: two devices, one circle, one
/// location relay and one account relay.
///
/// A circle of one cannot be built, and a peer is what every liveness oracle
/// needs — so this is the floor rather than a choice.
pub const MINIMAL_SHAPE: WorldShape = WorldShape {
    members: 2,
    circles: 1,
    relays: 1,
    account_relays: 1,
    profile_relays: 0,
};

/// How often a scenario re-reads a condition it is waiting for.
///
/// A harness poll interval and nothing else: no expectation is derived from it,
/// and shortening it only makes a satisfied wait return sooner.
const CONDITION_POLL: Duration = Duration::from_millis(20);

/// The most gating rows O1 tolerates per device per circle in an arm that has
/// not deliberately staged one.
const NO_GATING_ROWS: usize = 0;

/// One arm of one scenario.
///
/// The label is the contract with `profiles/*.toml`: a profile declares arms by
/// name, and `tests/budget.rs` fails on a label no scenario offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Arm {
    /// The arm's label, as the profile TOMLs spell it.
    pub label: &'static str,
    /// The most disruptive thing this arm's world recovers from. Every bound
    /// the oracles use during the arm is derived from it.
    pub recovery: Recovery,
    /// How many O1 probe rounds the arm runs.
    pub probe_rounds: u32,
    /// Whether a device re-opens its own subscriptions during the arm (a
    /// restart), which puts the subscribe ladder in the path on top of the
    /// recovery.
    pub resubscribes: bool,
    /// An absence window the arm asserts over, on top of everything else.
    ///
    /// Carried separately because an absence window is the one span that may
    /// never be scaled: `HAVEN_TEST_WAIT_SCALE` stretches a delivery budget,
    /// and stretching "nothing happened for N seconds" would weaken the claim
    /// rather than the schedule.
    pub absence: Absence,
    /// Acknowledgements the arm deliberately never receives.
    ///
    /// An arm that withholds an ack pays the product's whole wait for an answer
    /// for every event it sends into the silence, and then the rig's own witness
    /// bound once per call it polls after. That is not an oracle bound and it is not
    /// slack: it is the cost of the fault the arm exists to apply, and an arm
    /// that did not price it would time out on the very behaviour it tests.
    pub withheld_acks: WithheldAcks,
    /// What the arm must have done for its verdicts to mean anything.
    pub floor: ExpectationFloor,
}

impl Arm {
    /// The arm's derived deadline at `tick`, in a world of this `shape`.
    ///
    /// Composed from named terms and nothing else: the quiescence bound for the
    /// recovery this arm's world comes out of, the subscribe ladder when a
    /// device re-opens its REQs, one round-trip budget per probe round, any
    /// absence window the arm waits out, and the wait every deliberately
    /// unacknowledged publish burns.
    ///
    /// The shape is an argument because one of those terms is a property of the
    /// WORLD rather than of the arm: a create sends one Welcome per invited
    /// member, so a swallowed-ack create costs strictly more in a wider world.
    #[must_use]
    pub fn deadline(&self, tick: Duration, shape: &WorldShape) -> Duration {
        bounds::quiescence(self.recovery, tick)
            + if self.resubscribes {
                bounds::subscribe_ladder()
            } else {
                Duration::ZERO
            }
            + bounds::round_trip(Recovery::Undisturbed) * self.probe_rounds
            + self.absence.window()
            + self.withheld_acks.cost(shape)
    }
}

/// How many acknowledgements an arm deliberately never receives.
///
/// Named rather than counted here, because for one of them the count is the
/// world's: a create sends one Welcome per member the admin invites.
///
/// The variants also say WHAT waits, because the product sends two ways. What
/// a circle sends — a commit, a Welcome, a location — leaves the session in one
/// attempt per relay, and the call returns when that attempt's answer window
/// closes; sending it again is a later drive's, which the clock is stepped to.
/// What has no send record — a relay list, a profile — is published with
/// retries inside the call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WithheldAcks {
    /// Every publish this arm makes is acknowledged.
    None,
    /// This many plain publishes — an event with no send record — go
    /// unacknowledged, whatever the world's size.
    Fixed(u32),
    /// One per invited member: a create sends each of them its own Welcome,
    /// and waits out each one's answer.
    PerInvitedMember,
    /// This many locations go unacknowledged: one attempt each.
    Locations(u32),
    /// This many calls that send a commit or a Welcome go unacknowledged: each
    /// waits out one answer window and leaves the event to a later drive, with
    /// no witness poll behind it — the arm reads the relay's own store when
    /// the call returns.
    FanoutDrives(u32),
    /// This many sends are cut by a process death between the send and its
    /// relay's answer. The next process sends the recorded event at its first
    /// drive that may, so the arm waits for nothing.
    FanoutResends(u32),
    /// S26's identity-plane turns, every member's profile published into a pool
    /// with one relay down: priced at the product's own profile read, publish
    /// and per-peer retry-ladder ceilings and a key package's publish and
    /// lookup per member ([`bounds::identity_planes`]).
    IdentityTurns,
}

impl WithheldAcks {
    /// How many publishes go unacknowledged in a world of this `shape`.
    #[must_use]
    pub fn count(self, shape: &WorldShape) -> u32 {
        match self {
            Self::None => 0,
            Self::Fixed(count)
            | Self::Locations(count)
            | Self::FanoutDrives(count)
            | Self::FanoutResends(count) => count,
            // The admin welcomes everybody but itself; a circle of one cannot
            // be built, so this is never zero in a world the rig can construct.
            Self::PerInvitedMember => u32::try_from(shape.members)
                .unwrap_or(u32::MAX)
                .saturating_sub(1),
            Self::IdentityTurns => u32::try_from(shape.members).unwrap_or(u32::MAX),
        }
    }

    /// What those unacknowledged publishes cost: each burns the product's own
    /// wait for its kind, and a call whose witness the rig then polls for pays
    /// that poll once on top.
    #[must_use]
    pub fn cost(self, shape: &WorldShape) -> Duration {
        let count = self.count(shape);
        if count == 0 {
            return Duration::ZERO;
        }
        let each = match self {
            Self::FanoutDrives(_) => return bounds::fanout_call_ceiling() * count,
            Self::FanoutResends(_) => return bounds::resend_after_kill() * count,
            Self::IdentityTurns => {
                let relays = u32::try_from(shape.account_relays).unwrap_or(u32::MAX);
                return bounds::identity_planes(count, relays);
            }
            Self::Locations(_) => bounds::location_publish_window(),
            Self::PerInvitedMember => bounds::fanout_call_ceiling(),
            Self::None | Self::Fixed(_) => bounds::withheld_publish_ladder(),
        };
        each * count + WITNESS_BOUND
    }
}

/// The absence an arm asserts over, named rather than measured.
///
/// A named term because `Arm`s are `const` and two of the product's own windows
/// are computed rather than constant — and because an absence that could be
/// spelled as a number here is an absence somebody can quietly shorten.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Absence {
    /// The arm asserts no absence.
    None,
    /// Haven's per-endpoint backoff floor: the earliest a THROTTLED `CLOSED`
    /// may be re-issued after.
    ThrottledBackoffFloor,
    /// The delivery-silence window: how long a group REQ may deliver neither an
    /// event nor an `EOSE` before it counts as silent.
    DeliverySilenceWindow,
    /// The tail after a removal is confirmed, during which a remaining member's
    /// NEXT fix must already carry the post-removal epoch.
    ///
    /// `location_publish_window()` — one bounded location attempt, no retry
    /// behind it (`haven-core/src/relay/manager.rs`'s `LOCATION_SEND_MS`). NOT
    /// the 168-second
    /// `kLocationPublishMaxInterval`: that is a Dart constant with no
    /// haven-core equivalent, and in Tier 1 the rig is its own publish
    /// scheduler, so the tail it owes is one publish attempt per remaining
    /// member rather than a scheduler's own period.
    RemovalPublishTail,
    /// Haven's resubscribe lookback plus one wall second: the least time after
    /// an event's own second at which a re-anchor, and the catch-up sweep
    /// behind it, no longer ask for that event.
    ///
    /// Not an absence the arm asserts but a span it lets pass, carried here
    /// for the same two reasons: it is priced, and it may never be scaled — a
    /// scaled lookback would wait past the product's window rather than to its
    /// edge, and a shortened one would let the sweep recover what the arm set
    /// out to bury.
    ResubscribeLookback,
    /// Haven's spacing between the starts of two NIP-77 passes: let pass so
    /// the sweep an arm drives begins a pass of its own. A span the arm lets
    /// pass, not an absence it asserts, priced and never scaled for the
    /// lookback's reasons.
    NegentropySpacing,
}

impl Absence {
    /// The window this absence spans.
    ///
    /// A pure function of the variant, which is all it can structurally be: an
    /// arm's absence is priced from `Arm::deadline` with nothing but `self` in
    /// hand, so an absence whose length depended on the arm's world could not
    /// be expressed here at all — and an unpriced wait is a budget hole and a
    /// flake generator at once.
    #[must_use]
    pub fn window(self) -> Duration {
        match self {
            Self::None => Duration::ZERO,
            Self::ThrottledBackoffFloor => bounds::throttled_backoff_floor(),
            Self::DeliverySilenceWindow => bounds::silence_window(),
            Self::RemovalPublishTail => bounds::location_publish_window(),
            Self::ResubscribeLookback => bounds::resubscribe_lookback(),
            Self::NegentropySpacing => bounds::negentropy_spacing(),
        }
    }
}

/// One scenario.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Scenario {
    /// **S01** — a relay goes away and comes back.
    RelayOutage,
    /// **S06** — a stored input the engine can never resolve wedges nothing
    /// and is retired by the sweep.
    StuckRow,
    /// **S11** — a circle stays quiet across a long policy span and resumes.
    QuietCircle,
    /// **S13** — a device loses one group's `OpenMLS` state and reopens.
    HydrationQuarantine,
}

impl Scenario {
    /// Every scenario this crate runs.
    pub const REGISTRY: [Self; 4] = [
        Self::RelayOutage,
        Self::StuckRow,
        Self::QuietCircle,
        Self::HydrationQuarantine,
    ];

    /// The id the profiles, the timeline and `--list-scenarios` spell.
    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::RelayOutage => "S01",
            Self::StuckRow => "S06",
            Self::QuietCircle => "S11",
            Self::HydrationQuarantine => "S13",
        }
    }

    /// What the scenario breaks, in words.
    #[must_use]
    pub const fn title(self) -> &'static str {
        match self {
            Self::RelayOutage => "RELAY OUTAGE",
            Self::StuckRow => "STUCK CONVERGENCE ROW",
            Self::QuietCircle => "QUIET CIRCLE RESUME",
            Self::HydrationQuarantine => "HYDRATION QUARANTINE",
        }
    }

    /// Every arm this scenario offers.
    #[must_use]
    pub const fn arms(self) -> &'static [Arm] {
        match self {
            Self::RelayOutage => &s01_relay_outage::ARMS,
            Self::StuckRow => &s06_stuck_row::ARMS,
            Self::QuietCircle => &s11_quiet_circle::ARMS,
            Self::HydrationQuarantine => &s13_quarantine::ARMS,
        }
    }

    /// The arm `label` names, if this scenario offers it.
    #[must_use]
    pub fn arm(self, label: &str) -> Option<&'static Arm> {
        self.arms().iter().find(|arm| arm.label == label)
    }

    /// The expectation floor of the arm `label` names.
    ///
    /// The floor lives on the arm, because two arms of one scenario demand
    /// different things of a world; this is the spelling a caller that holds
    /// only a label uses.
    #[must_use]
    pub fn floor(self, label: &str) -> Option<ExpectationFloor> {
        self.arm(label).map(|arm| arm.floor)
    }

    /// The scenario whose id is `id`.
    #[must_use]
    pub fn with_id(id: &str) -> Option<Self> {
        Self::REGISTRY.into_iter().find(|s| s.id() == id)
    }

    /// Runs one arm against `world`, at the profile's own tick period.
    ///
    /// `tick` is the settle loop's re-read period and the term the quiescence
    /// bound pays for its stability window. It is an argument rather than a
    /// constant here because it belongs to the PROFILE (`tick_ms`), and a
    /// scenario that carried its own copy would derive bounds at a period the
    /// run was not executing at.
    ///
    /// # Errors
    ///
    /// [`RigError`] when the RIG could not do its job — a read that failed, a
    /// world of the wrong shape, a leaked handle. A failure of the SUBJECT is a
    /// [`Verdict`] inside the report, never an error here.
    pub async fn run<T: TimelineSink, L: LogDrain>(
        self,
        world: &mut ScenarioWorld<T, L>,
        arm: &Arm,
        tick: Duration,
    ) -> Result<ScenarioReport, RigError> {
        let started = tokio::time::Instant::now();
        // Each arm's future boxed: their sum on one frame is past what a
        // worker's stack should hold.
        let mut outcome = match self {
            Self::RelayOutage => Box::pin(s01_relay_outage::run(world, arm, tick)).await?,
            Self::StuckRow => Box::pin(s06_stuck_row::run(world, arm, tick)).await?,
            Self::QuietCircle => Box::pin(s11_quiet_circle::run(world, arm, tick)).await?,
            Self::HydrationQuarantine => Box::pin(s13_quarantine::run(world, arm, tick)).await?,
        };
        // Every arm, once, over everything its world sent: O7's subject is
        // the whole wire, so no arm grades it and none is exempt from it.
        outcome.graded.push((
            Invariant::RelayPlaneContainment,
            crate::oracle::planes::plane_containment(world)?,
        ));
        Ok(self.report(world, arm, outcome, started))
    }

    /// Grades what an arm's body produced against its floor.
    pub(crate) fn report<T: TimelineSink, L: LogDrain>(
        self,
        world: &ScenarioWorld<T, L>,
        arm: &Arm,
        outcome: ArmOutcome,
        started: tokio::time::Instant,
    ) -> ScenarioReport {
        ScenarioReport {
            scenario: self,
            arm: arm.label,
            graded: outcome.graded,
            floor: grade(&arm.floor, &outcome.observed),
            observed: outcome.observed,
            elapsed: started.elapsed(),
            deadline: arm.deadline(outcome.tick, &shape_of(world)),
        }
    }
}

impl fmt::Display for Scenario {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.id(), self.title())
    }
}

/// Every scenario, for `--list-scenarios` and for the budget test.
///
/// The registry, not the profile TOMLs: a list read from the files it is meant
/// to be checked against cannot catch a scenario that was declared and never
/// implemented.
#[must_use]
pub const fn registry() -> &'static [Scenario] {
    &Scenario::REGISTRY
}

/// What an arm's body produced, before it is graded.
pub(crate) struct ArmOutcome {
    /// The oracles the arm graded, in the order it graded them.
    pub(crate) graded: Vec<(Invariant, Verdict)>,
    /// What the arm actually did.
    pub(crate) observed: Observed,
    /// The world's tick, carried out so the deadline is derived at the same
    /// period the arm ran at.
    pub(crate) tick: Duration,
}

/// One scenario arm's whole answer.
#[derive(Clone, PartialEq, Eq)]
pub struct ScenarioReport {
    /// Which scenario.
    pub scenario: Scenario,
    /// Which arm.
    pub arm: &'static str,
    /// What each oracle the arm graded answered.
    pub graded: Vec<(Invariant, Verdict)>,
    /// Whether the arm did enough for those answers to mean anything.
    pub floor: Verdict,
    /// What it actually did.
    pub observed: Observed,
    /// How long it took. A measurement.
    pub elapsed: Duration,
    /// The bound it was entitled to take. A duration derived from the product's
    /// own constants, printed beside the measurement so a red run reads
    /// "expected within X, observed Y".
    pub deadline: Duration,
}

impl ScenarioReport {
    /// The verdict this arm folds into: the worst of its floor and its oracles.
    #[must_use]
    pub fn rc(&self) -> Rc {
        let mut rc = self.floor.rc();
        for (_, verdict) in &self.graded {
            rc = rc.folded(verdict.rc());
        }
        rc
    }

    /// Whether every oracle held and the floor was met.
    #[must_use]
    pub fn holds(&self) -> bool {
        self.rc() == Rc::Clean
    }

    /// Whether the arm finished inside its derived bound.
    #[must_use]
    pub const fn within_deadline(&self) -> bool {
        self.elapsed.as_secs() <= self.deadline.as_secs()
    }
}

// Handles, classifications, buckets and durations. The two spans are exact
// because they are durations, which is what a measurement is.
impl fmt::Debug for ScenarioReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScenarioReport")
            .field("scenario", &self.scenario.id())
            .field("arm", &self.arm)
            .field("graded", &sim_magnitude(self.graded.len()))
            .field("floor", &self.floor)
            .field("observed", &self.observed)
            .field("elapsed_secs", &self.elapsed.as_secs())
            .field("deadline_secs", &self.deadline.as_secs())
            .finish()
    }
}

impl fmt::Display for ScenarioReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} arm={} rc={} elapsed={}s bound={}s",
            self.scenario,
            self.arm,
            self.rc().name(),
            self.elapsed.as_secs(),
            self.deadline.as_secs()
        )?;
        // Named only when something is missing: the ordinals are what tell a
        // red run's reader WHICH instantaneous check the arm lost.
        if self.observed.canaries_missed != 0 {
            write!(
                f,
                " missed={}",
                crate::oracle::vacuity::render_missed(self.observed.canaries_missed)
            )?;
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Shared arm machinery
// ---------------------------------------------------------------------------

/// The shape of the world an arm is actually running in.
///
/// Read from the world rather than from the profile: two scenarios build a
/// further circle inside their own bodies, and a deadline derived from the
/// profile alone would be pricing a world the run no longer has.
pub(crate) fn shape_of<T: TimelineSink, L: LogDrain>(world: &ScenarioWorld<T, L>) -> WorldShape {
    WorldShape {
        members: world.devices().len(),
        circles: world.circles().len(),
        relays: world.relays().len(),
        account_relays: world.account_relays().len(),
        profile_relays: world.profile_relays().len(),
    }
}

/// The ordered pairs an intermediate round probes: a chain over the world's
/// devices, which spans every device without paying for every pair.
pub(crate) fn chain_pairs<T: TimelineSink, L: LogDrain>(
    world: &ScenarioWorld<T, L>,
) -> Vec<(DeviceTag, DeviceTag)> {
    let tags: Vec<DeviceTag> = world.devices().iter().map(|device| device.tag).collect();
    tags.windows(2).map(|pair| (pair[0], pair[1])).collect()
}

/// The ordered pairs a scenario's CLOSING round probes: every chain pair in
/// both directions, with `lead` sending before it receives.
///
/// Both directions because O1's promise is per ORDERED pair: two devices can
/// sit on branches that decrypt one way and not the other, and a round that
/// only ever probed `a -> b` would call that world converged.
///
/// `lead` first because the device a scenario just restarted, reopened or
/// resumed is the one whose epoch and exporter state was rebuilt from disk. A
/// reuse there is invisible to the device itself and shows up only as a PEER
/// failing to decrypt what it produced, so the closing round makes it send
/// before anything sends to it.
pub(crate) fn closing_pairs<T: TimelineSink, L: LogDrain>(
    world: &ScenarioWorld<T, L>,
    lead: DeviceTag,
) -> Vec<(DeviceTag, DeviceTag)> {
    closing_over(&chain_pairs(world), lead)
}

/// The ordering rule behind [`closing_pairs`], over the chain alone so a test
/// can pin it without a world.
fn closing_over(chain: &[(DeviceTag, DeviceTag)], lead: DeviceTag) -> Vec<(DeviceTag, DeviceTag)> {
    let mut pairs = Vec::with_capacity(chain.len() * 2);
    for &(from, to) in chain {
        if to == lead {
            pairs.push((to, from));
            pairs.push((from, to));
        } else {
            pairs.push((from, to));
            pairs.push((to, from));
        }
    }
    pairs
}

/// Builds one round's declaration.
///
/// The retention edges are the one term this does not take: O4's subject is fed
/// by exactly one arm, and an eighth parameter on every call site would price
/// it on all of them. An arm that has edges attaches them with
/// [`Round::with_retention`]; the empty slice here is the declaration that this
/// round tested no window edge.
pub(crate) const fn round<'a>(
    ordinal: u32,
    reach: Reach<'a>,
    recovery: Recovery,
    tick: Duration,
    row_envelope: usize,
    burst_opened: &'a [DeviceTag],
    classified: &'a [undecryptable::Verdict],
) -> Round<'a> {
    Round {
        ordinal,
        reach,
        recovery,
        tick,
        row_envelope,
        burst_opened,
        classified,
        retention: &[],
        forward_secrecy: &[],
    }
}

/// Grades `invariants` over one round and collects what each answered.
///
/// Every invariant is asked even after one fails: a run that stopped at the
/// first red would report one finding where there are three, and the snapshot a
/// reader gets is the whole point of the run.
pub(crate) async fn grade_round<T: TimelineSink, L: LogDrain>(
    world: &mut ScenarioWorld<T, L>,
    round: &Round<'_>,
    invariants: &[Invariant],
) -> Result<Vec<(Invariant, Verdict)>, RigError> {
    let mut graded = Vec::with_capacity(invariants.len());
    for invariant in invariants {
        graded.push((*invariant, invariant.check(world, round).await?));
    }
    Ok(graded)
}

/// Waits, bounded, for every online device to see `connected` relays or more.
///
/// The observation an outage arm needs: a fault that was REQUESTED proves
/// nothing, and the product's own health probe is what says it landed.
///
/// A world with nobody online answers `false` rather than vacuously true: the
/// predicate over an empty set holds for any bound, so an outage nobody was
/// running to notice would otherwise read as an outage that was observed.
pub(crate) async fn await_connected<R: RelayPlane, T: TimelineSink, L: LogDrain>(
    world: &SimWorld<R, T, L>,
    at_least: usize,
    at_most: usize,
    bound: Duration,
) -> Result<bool, RigError> {
    let tags: Vec<DeviceTag> = world
        .devices()
        .iter()
        .filter(|device| !device.offline)
        .map(|device| device.tag)
        .collect();
    if tags.is_empty() {
        return Ok(false);
    }
    let held = poll_until(bound, CONDITION_POLL, || async {
        for tag in &tags {
            let health = world.device(*tag)?.engine()?.relay_health().await;
            if health.connected < at_least || health.connected > at_most {
                return Ok(false);
            }
        }
        Ok(true)
    })
    .await?;
    Ok(held.is_some())
}

/// Waits, bounded, for `condition` to hold, and answers whether it did.
///
/// # Errors
///
/// As `condition`.
pub async fn await_condition<F, Fut>(bound: Duration, condition: F) -> Result<bool, RigError>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<bool, RigError>>,
{
    Ok(poll_until(bound, CONDITION_POLL, condition)
        .await?
        .is_some())
}

/// Waits out `window` and answers whether `condition` stayed false for all of
/// it.
///
/// The absence half of an expectation, and the reason it is written as a
/// bounded wait for the NEGATION rather than as a sleep: a run that satisfies
/// the condition early stops immediately and reports the violation, while one
/// that does not pays exactly the declared window. `HAVEN_TEST_WAIT_SCALE`
/// never reaches here — stretching "nothing happened for N seconds" would
/// weaken the claim rather than the schedule.
///
/// # Errors
///
/// As `condition`.
pub async fn stayed_absent<F, Fut>(window: Duration, condition: F) -> Result<bool, RigError>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<bool, RigError>>,
{
    Ok(poll_until(window, CONDITION_POLL, condition)
        .await?
        .is_none())
}

/// Changes `circle`'s relay list from `device`, through the app's own entry.
///
/// Returns the commit the session sent and where it stands when the call
/// returns: confirmed on a relay's `OK`, rolled back only when every relay
/// proved it refused, otherwise pending and sent again on its relays'
/// schedule (Rule 13, the product's own).
///
/// # Errors
///
/// [`RigError::Core`] with [`Step::StageCommit`] if the product refused the
/// change or sent no commit for it.
pub async fn relay_update<T: TimelineSink, L: LogDrain>(
    world: &ScenarioWorld<T, L>,
    device: DeviceTag,
    circle: &SimCircle,
    relays: &[String],
) -> Result<(Event, PublishVerdict), RigError> {
    committed(
        world
            .change(
                device,
                Change::Relays {
                    group: circle.mls_group_id(),
                    relays,
                },
            )
            .await?,
    )
}

/// The commit a change sent, with its verdict; an error when it sent none.
fn committed(changed: Changed) -> Result<(Event, PublishVerdict), RigError> {
    let verdict = changed.verdict;
    changed
        .commit
        .map(|commit| (commit, verdict))
        .ok_or(RigError::Core(Step::StageCommit))
}

/// Removes `victim` from `circle` under `admin`, through the app's own entry.
///
/// Public, like [`relay_update`], because the rig's membership ops are a
/// capability of this crate rather than of one scenario: the arms that need
/// them are not all written yet, and the crate's own tests drive them
/// meanwhile.
///
/// The world's own roster table is NOT updated, deliberately: no oracle reads
/// [`SimCircle::members`] — every roster verdict is read from the product's own
/// converged roster — so a second, harness-side copy of the membership could
/// only ever disagree with the subject.
///
/// # Errors
///
/// [`RigError::Core`] with [`Step::StageCommit`] if the product refused the
/// removal (e.g. the caller is not an admin) or sent no commit for it.
pub async fn remove_member<T: TimelineSink, L: LogDrain>(
    world: &ScenarioWorld<T, L>,
    admin: DeviceTag,
    circle: &SimCircle,
    victim: DeviceTag,
) -> Result<(Event, PublishVerdict), RigError> {
    let victim_pubkey = world.device(victim)?.pubkey_hex();
    committed(
        world
            .change(
                admin,
                Change::Remove {
                    group: circle.mls_group_id(),
                    members: std::slice::from_ref(&victim_pubkey),
                },
            )
            .await?,
    )
}

/// Adds `joiner` to `circle` under `admin`, through the app's own entry, and
/// joins it from its own welcome.
///
/// The session sends each Welcome only once its invite's commit is applied
/// on the admin's device, so the joiner processes one only after a CONFIRMED
/// add: a member that joined from a welcome whose commit nobody holds would be
/// a member of an epoch nobody else holds.
///
/// # Errors
///
/// [`RigError::Core`] naming the step that failed: minting the joiner's key
/// package, the change, or the join itself.
pub async fn add_member<T: TimelineSink, L: LogDrain>(
    world: &ScenarioWorld<T, L>,
    admin: DeviceTag,
    circle: &SimCircle,
    joiner: DeviceTag,
) -> Result<(Event, PublishVerdict), RigError> {
    let joining = world.device(joiner)?;
    let members = [MemberKeyPackage {
        key_package_event: joining.mint_key_package().await?,
        // Explicit, always: an invitee with no inbox relay has no Welcome
        // route, so the invite would be refused.
        inbox_relays: joining.stored_inbox().to_vec(),
        nip65_relays: Vec::new(),
        nip65_write_relays: Vec::new(),
    }];
    let changed = world
        .change(
            admin,
            Change::Add {
                group: circle.mls_group_id(),
                members: &members,
            },
        )
        .await?;
    if changed.verdict == PublishVerdict::Confirmed {
        let joiner_hex = joining.pubkey_hex();
        for welcome in &changed.welcomes {
            if !addressed_to(welcome, &joiner_hex) {
                continue;
            }
            joining
                .manager()?
                .process_gift_wrapped_invitation(&joining.keys, welcome)
                .await
                .map_err(|_| RigError::Core(Step::ProcessInvitation))?;
            joining
                .manager()?
                .accept_invitation(&welcome.id)
                .await
                .map_err(|_| RigError::Core(Step::AcceptInvitation))?;
        }
    }
    committed(changed)
}

/// Whether gift wrap `welcome` names `pubkey_hex` as its recipient.
fn addressed_to(welcome: &Event, pubkey_hex: &str) -> bool {
    welcome
        .tags
        .iter()
        .any(|tag| tag.kind() == "p" && tag.content().is_some_and(|value| value == pubkey_hex))
}

/// Makes `successor` an admin of `circle`, through the app's own entry.
///
/// An ADDITIVE policy update, which is what the product's own call is: the
/// existing admins keep the bit. A scenario that needs the handing-off device
/// to lose it demotes itself afterwards, which is a second commit.
///
/// # Errors
///
/// [`RigError::Core`] with [`Step::StageCommit`] if the product refused it
/// (the caller is not an admin, or the successor holds no leaf in the group)
/// or sent no commit for it.
pub async fn hand_off_admin<T: TimelineSink, L: LogDrain>(
    world: &ScenarioWorld<T, L>,
    admin: DeviceTag,
    circle: &SimCircle,
    successor: DeviceTag,
) -> Result<(Event, PublishVerdict), RigError> {
    let successor_pubkey = world.device(successor)?.keys.public_key();
    committed(
        world
            .change(
                admin,
                Change::AdminHandoff {
                    group: circle.mls_group_id(),
                    successor: &successor_pubkey,
                },
            )
            .await?,
    )
}

/// Whether `invitee`'s engine handed up a Welcome for `group` and the invitee
/// joined through it, within one round trip — the app's way: the bus carries
/// the gift wrap, the app processes and accepts it.
///
/// # Errors
///
/// [`RigError::Core`] with [`Step::AcceptInvitation`] if a Welcome the device
/// took in could not be accepted.
pub async fn joined_live<T: TimelineSink, L: LogDrain>(
    world: &mut ScenarioWorld<T, L>,
    invitee: DeviceTag,
    group: &GroupId,
) -> Result<bool, RigError> {
    let deadline = tokio::time::Instant::now() + bounds::round_trip(Recovery::Undisturbed);
    // `poll_until`'s ticker, inline: the condition needs the world mutably to
    // drain the bus.
    let mut ticker = tokio::time::interval(CONDITION_POLL);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        ticker.tick().await;
        world.drain_buses();
        let wraps = world.device_mut(invitee)?.take_welcome_wraps();
        let device = world.device(invitee)?;
        let manager = device.manager()?;
        for json in wraps {
            let Ok(wrap) = Event::from_json(&json) else {
                continue;
            };
            if manager
                .process_gift_wrapped_invitation(&device.keys, &wrap)
                .await
                .is_err()
            {
                continue;
            }
            let joined = manager
                .accept_invitation(&wrap.id)
                .await
                .map_err(|_| RigError::Core(Step::AcceptInvitation))?;
            if joined.circle.mls_group_id == *group {
                return Ok(true);
            }
        }
        if tokio::time::Instant::now() >= deadline {
            return Ok(false);
        }
    }
}

/// A fault standing between one device's sends and one plane, and the proof
/// that a given send met it.
///
/// A fault that was armed proves nothing about a send: the session may have
/// dialled past it. So the proof is read, after the send, off the faulted
/// device's own endpoints on that plane — and an arm records it as a canary,
/// so a send that went round its fault is rc 3, never a pass.
pub struct SendFault {
    device: DeviceTag,
    plane: RelayTag,
    fault: Fault,
    /// Dials of the device's endpoints nobody had answered when the fault
    /// stood.
    unanswered: usize,
    /// Whether the session would dial the plane at all when the fault stood:
    /// one whose dial just failed is passed over for the re-dial wait, and a
    /// send inside it meets nothing.
    dialled: bool,
}

impl SendFault {
    /// Arms `fault` on `device`'s own endpoints of `plane`, and on nobody
    /// else's.
    ///
    /// # Errors
    ///
    /// [`RigError::UnknownTarget`] if the world has no such plane or device,
    /// or `fault` is not one a send's fate can prove; otherwise as the plane's
    /// own `apply_for`.
    pub async fn arm<T: TimelineSink, L: LogDrain>(
        world: &mut ScenarioWorld<T, L>,
        device: DeviceTag,
        plane: RelayTag,
        fault: Fault,
    ) -> Result<Self, RigError> {
        let armed = Self::standing(world, device, plane, fault)?;
        world.plane_mut(plane)?.apply_for(device, fault).await?;
        Ok(armed)
    }

    /// The same proof for a fault the run already put on `plane`: what the
    /// next send of `device` is to meet.
    ///
    /// # Errors
    ///
    /// As [`Self::arm`].
    pub fn standing<T: TimelineSink, L: LogDrain>(
        world: &ScenarioWorld<T, L>,
        device: DeviceTag,
        plane: RelayTag,
        fault: Fault,
    ) -> Result<Self, RigError> {
        if !matches!(
            fault,
            Fault::SwallowOk | Fault::RefuseOversize { .. } | Fault::Down | Fault::Unanswering
        ) {
            return Err(RigError::UnknownTarget);
        }
        let mut armed = Self {
            device,
            plane,
            fault,
            unanswered: 0,
            dialled: world.device(device)?.dial_due(plane),
        };
        armed.unanswered = armed.unanswered_dials(armed.plane(world)?);
        Ok(armed)
    }

    /// Whether the send of `event` met the fault:
    ///
    /// * an unheard acknowledgement: the device carried it there, the relay
    ///   stores it, and no true `OK` reached the device;
    /// * a refusal: the device carried it there, a false `OK` reached the
    ///   device, and the relay does not store it;
    /// * a relay that is down: nobody carried it there, and the session's own
    ///   send pool holds that relay and no connection to it — the kernel
    ///   refuses such a dial before the plane could count it. The send must
    ///   have been due to dial it, and a location's answer (`publish`) must be
    ///   that no relay was reached, or that another one took it;
    /// * a relay that never answers: nobody carried it there, and the device
    ///   dialled it since the fault stood.
    ///
    /// # Errors
    ///
    /// [`RigError`] if the plane's store or the device's session cannot be
    /// read.
    pub async fn met<T: TimelineSink, L: LogDrain>(
        &self,
        world: &ScenarioWorld<T, L>,
        event: &EventId,
        publish: Option<LocationPublish>,
    ) -> Result<bool, RigError> {
        let plane = self.plane(world)?;
        let ledger = plane.ledger();
        let any = |holds: fn(&Ledger, EndpointId, &EventId) -> bool| {
            self.endpoints(plane)
                .any(|endpoint| holds(ledger, endpoint, event))
        };
        Ok(match self.fault {
            Fault::SwallowOk => {
                any(Ledger::sent_at) && !any(Ledger::acked_at) && plane.stored(event).await?
            }
            Fault::RefuseOversize { .. } => {
                any(Ledger::sent_at) && any(Ledger::refused_at) && !plane.stored(event).await?
            }
            Fault::Down => {
                let own = plane.url_for(self.device);
                let device = world.device(self.device)?;
                let met = self.dialled
                    && matches!(
                        publish,
                        None | Some(LocationPublish::Unreachable | LocationPublish::Accepted)
                    )
                    && ledger.published(event) == 0
                    && device
                        .manager()?
                        .drive_pool()
                        .get_relay_status()
                        .await
                        .iter()
                        .any(|relay| {
                            relay.url.trim_end_matches('/') == own.trim_end_matches('/')
                                && relay.status != RelayStatus::Connected
                        });
                if met {
                    device.note_unreached(self.plane);
                }
                met
            }
            _ => ledger.published(event) == 0 && self.unanswered_dials(plane) > self.unanswered,
        })
    }

    fn plane<'w, T: TimelineSink, L: LogDrain>(
        &self,
        world: &'w ScenarioWorld<T, L>,
    ) -> Result<&'w SimRelay, RigError> {
        world
            .all_planes()
            .find(|plane| plane.tag() == self.plane)
            .ok_or(RigError::UnknownTarget)
    }

    fn endpoints(&self, plane: &SimRelay) -> impl Iterator<Item = EndpointId> {
        let device = self.device;
        let aliases = u16::try_from(plane.alias_urls_for(device).len()).unwrap_or(u16::MAX);
        std::iter::once(EndpointId::Own(device))
            .chain((0..aliases).map(move |slot| EndpointId::Alias(device, slot)))
    }

    fn unanswered_dials(&self, plane: &SimRelay) -> usize {
        self.endpoints(plane)
            .map(|endpoint| plane.ledger().unanswered_at(endpoint))
            .sum()
    }
}

/// How many location deliveries `device` has folded for `circle`.
pub(crate) fn deliveries_for(device: &SimDevice, circle: CircleTag) -> u64 {
    device.ledger().deliveries_for(circle)
}

#[cfg(test)]
mod tests {
    use super::{
        add_member, await_condition, grade_round, hand_off_admin, registry, remove_member, round,
        Absence, Arm, PublishVerdict, Scenario, SendFault, SimCircle, WithheldAcks, MINIMAL_SHAPE,
        NO_GATING_ROWS, WITNESS_BOUND,
    };
    use crate::nemesis::types::{ByteCap, Fault, Schedule};
    use crate::oracle::bounds;
    use crate::oracle::undecryptable;
    use crate::oracle::{send_attempt, Finding, Invariant, Reach, Recovery, Verdict};
    use crate::profiles::WorldShape;
    use crate::profiles::{ProfileName, ProfileSpec};
    use crate::rc::Rc;

    use crate::relay::{EndpointId, NegFrame, SimRelay};
    use crate::rig::circle::{take_in, PAST_THE_WINDOW};
    use crate::rig::doubles::{RecordingTimeline, StubDrain};
    use crate::rig::{DeviceTag, RelayPlane, Roster, SimWorld};
    use haven_core::location::LocationMessage;
    use haven_core::nostr::mls::types::{GroupId, MessageState, OpenMlsContentKind};
    use haven_core::relay::fanout::{LocationPublish, LocationSeal, SealOutcome, SendHeld};
    use std::time::Duration;

    /// The world the membership cases run in: three real devices on a real
    /// plane, so a removal still leaves a pair that can talk.
    type MembershipWorld = super::ScenarioWorld<RecordingTimeline, StubDrain>;

    async fn membership_world() -> MembershipWorld {
        world_after(|_| {}).await
    }

    /// A world whose location relay answers no NIP-77 session, so each stands
    /// open until the product gives it up or is cut.
    async fn world_with_sessions_left_open() -> MembershipWorld {
        world_after(|plane| plane.ledger().leave_negentropy_unanswered()).await
    }

    /// A world whose location relay met `arm` before any device dialled it.
    async fn world_after(arm: fn(&SimRelay)) -> MembershipWorld {
        let shape = WorldShape {
            members: 3,
            circles: 1,
            relays: 1,
            account_relays: 1,
            profile_relays: 0,
        };
        let planes = crate::relay::planes_for(&shape)
            .await
            .expect("the relay planes start");
        arm(&planes.location[0]);
        SimWorld::build(
            &shape,
            Schedule::new(Vec::new()),
            planes,
            RecordingTimeline::default(),
            StubDrain::default(),
        )
        .await
        .expect("the world builds")
    }

    /// A circle over the world's FIRST TWO devices only.
    ///
    /// Every circle a world builds holds every device, so this is the only
    /// shape in which "add somebody" is a thing that can happen at all.
    async fn circle_without_the_third_device(world: &MembershipWorld) -> SimCircle {
        world
            .build_extra_circle_among(2)
            .await
            .expect("a two-member circle is created")
    }

    /// `device`'s own view of who is in `circle`.
    fn roster_of(world: &MembershipWorld, device: DeviceTag, circle: &SimCircle) -> Vec<String> {
        let roster = world
            .device(device)
            .expect("a device")
            .roster(circle.mls_group_id())
            .expect("a roster reads");
        let Roster::Converged { mut members, .. } = roster else {
            panic!("a device that just committed must hold a converged roster");
        };
        members.sort();
        members
    }

    fn epoch_of(world: &MembershipWorld, device: DeviceTag, circle: &SimCircle) -> u64 {
        world
            .device(device)
            .expect("a device")
            .epoch(circle.mls_group_id())
            .expect("an epoch reads")
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_removal_is_confirmed_under_rule_13_and_takes_the_victim_off_the_roster() {
        let world = membership_world().await;
        let circle = circle_without_the_third_device(&world).await;
        let (admin, victim) = (DeviceTag::new(0), DeviceTag::new(1));
        let victim_pubkey = world.device(victim).expect("a device").pubkey_hex();

        let before = epoch_of(&world, admin, &circle);
        assert!(
            roster_of(&world, admin, &circle).contains(&victim_pubkey),
            "the victim must be in the circle before it can be removed from one"
        );

        let (commit, verdict) = remove_member(&world, admin, &circle, victim)
            .await
            .expect("the removal stages and resolves");

        assert!(
            verdict == PublishVerdict::Confirmed,
            "a witnessed ack is what licenses the merge (Rule 13)"
        );
        assert!(
            epoch_of(&world, admin, &circle) > before,
            "a confirmed removal advances the epoch"
        );
        assert!(
            !roster_of(&world, admin, &circle).contains(&victim_pubkey),
            "the roster the product reports is what the removal has to change"
        );
        assert!(
            world.relays()[0].witnessed_ok(&commit.id),
            "the commit the caller gets back is the one that really crossed the wire"
        );
        assert!(
            world.outstanding_pending_refs() == 0,
            "a staged commit nobody resolved forks the group"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn an_add_is_confirmed_under_rule_13_and_the_joiner_ends_up_in_the_group() {
        let world = membership_world().await;
        let circle = circle_without_the_third_device(&world).await;
        let (admin, joiner) = (DeviceTag::new(0), DeviceTag::new(2));
        let joiner_pubkey = world.device(joiner).expect("a device").pubkey_hex();

        let before = epoch_of(&world, admin, &circle);
        assert!(
            !roster_of(&world, admin, &circle).contains(&joiner_pubkey),
            "the joiner must be outside the circle, or the add proves nothing"
        );

        let (commit, verdict) = add_member(&world, admin, &circle, joiner)
            .await
            .expect("the add stages, resolves and is joined");

        assert!(
            verdict == PublishVerdict::Confirmed,
            "a witnessed ack is what licenses the merge (Rule 13)"
        );
        assert!(
            epoch_of(&world, admin, &circle) > before,
            "a confirmed add advances the epoch"
        );
        assert!(
            roster_of(&world, admin, &circle).contains(&joiner_pubkey),
            "the admin's own roster must carry the member it just added"
        );
        assert!(
            roster_of(&world, joiner, &circle).contains(&joiner_pubkey),
            "and the joiner must hold the group it was welcomed into, not merely a welcome"
        );
        assert!(
            world.relays()[0].witnessed_ok(&commit.id),
            "the commit the caller gets back is the one that really crossed the wire"
        );
        assert!(
            world.outstanding_pending_refs() == 0,
            "a staged commit nobody resolved forks the group"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_handoff_is_confirmed_and_the_successor_can_then_commit_itself() {
        let world = membership_world().await;
        let circle = circle_without_the_third_device(&world).await;
        let (admin, successor) = (DeviceTag::new(0), DeviceTag::new(1));

        // The successor cannot commit before the handoff: the engine refuses a
        // membership change from a non-admin, which is what makes the handoff
        // the cause of the second half of this test.
        let refused = remove_member(&world, successor, &circle, admin).await;
        assert!(
            refused.is_err(),
            "a non-admin must not be able to remove anybody"
        );

        let (commit, verdict) = hand_off_admin(&world, admin, &circle, successor)
            .await
            .expect("the handoff stages and resolves");
        assert!(
            verdict == PublishVerdict::Confirmed,
            "a witnessed ack is what licenses the merge (Rule 13)"
        );
        assert!(
            world.relays()[0].witnessed_ok(&commit.id),
            "the handoff commit really crossed the wire"
        );

        // The successor's own engine has to have APPLIED the handoff before it
        // can use it, and in this world nothing delivers it: the commit goes
        // in through the same ingest a live plane would use.
        // The peer's commit is held until the convergence window of its epoch
        // closes, so the clocks are stepped past it before the advance.
        world
            .device(successor)
            .expect("a device")
            .manager()
            .expect("a manager")
            .ingest_and_settle_for_test(&commit, || world.step_clocks(PAST_THE_WINDOW))
            .await
            .unwrap_or_else(|_| panic!("the successor applies the handoff"));

        // The very change it was refused above. (Handing the bit back would be
        // no change at all: the first admin still holds it.)
        let (_, verdict) = remove_member(&world, successor, &circle, admin)
            .await
            .expect("the new admin can now commit a membership change of its own");
        assert!(
            verdict == PublishVerdict::Confirmed,
            "the successor holds the admin bit the handoff gave it"
        );
        assert!(
            world.outstanding_pending_refs() == 0,
            "a staged commit nobody resolved forks the group"
        );
    }

    /// A live plane that took a commit in waits its window out on the real
    /// clock, its advance owed to no other plane. What the rig settles
    /// does not wait for that.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_commit_another_plane_took_in_first_is_applied_on_the_stepped_clock() {
        let world = membership_world().await;
        let circle = circle_without_the_third_device(&world).await;
        let (admin, peer) = (DeviceTag::new(0), DeviceTag::new(1));
        let before = epoch_of(&world, peer, &circle);
        let (commit, _) = hand_off_admin(&world, admin, &circle, peer)
            .await
            .expect("the handoff stages and resolves");
        let after = epoch_of(&world, admin, &circle);
        assert!(after > before, "premise: a commit to apply");

        let device = world.device(peer).expect("a device");
        let manager = device.manager().expect("a manager");
        manager
            .ingest_and_settle_for_test(&commit, || ())
            .await
            .unwrap_or_else(|_| panic!("the first plane takes it in"));
        // That plane took the advance as its own.
        let _ = manager.receive_state().take_owed_advance();
        assert_eq!(
            epoch_of(&world, peer, &circle),
            before,
            "premise: its window is still open"
        );

        take_in(
            device,
            world.devices(),
            circle.mls_group_id(),
            std::slice::from_ref(&commit),
            after,
        )
        .await
        .expect("the peer comes to the epoch");
    }

    /// The `CLOSE`s `device` sent `plane` for an id it never asked that plane
    /// for.
    fn stray_closes(plane: &SimRelay, device: DeviceTag) -> usize {
        let frames: Vec<(String, String)> = plane
            .ledger()
            .plane_record()
            .frames
            .iter()
            .filter(|frame| frame.endpoint.device() == Some(device))
            .filter_map(|frame| {
                let frame: serde_json::Value = serde_json::from_str(&frame.text).ok()?;
                Some((
                    frame.get(0)?.as_str()?.to_owned(),
                    frame.get(1)?.as_str()?.to_owned(),
                ))
            })
            .collect();
        frames
            .iter()
            .filter(|(verb, id)| {
                verb == "CLOSE"
                    && !frames
                        .iter()
                        .any(|(other, asked)| other == "REQ" && asked == id)
            })
            .count()
    }

    /// Closing the app after its pass has opened a session is ordinary use: the
    /// SDK closes a session that failed or was cut with a `CLOSE` for an id no
    /// `REQ` opened, and the planes stay contained.
    ///
    /// A pause and a stop also close the pool the session ran on, which may
    /// take that `CLOSE` with it; a device left running always writes it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn an_engine_paused_or_stopped_after_a_session_opened_leaves_the_planes_contained() {
        let mut world = world_with_sessions_left_open().await;
        let [running, stopped, paused] = [0, 1, 2].map(DeviceTag::new);
        let sessions = |world: &MembershipWorld, device, frame| {
            world.relays()[0].ledger().neg(Some(device), frame)
        };
        let bound = bounds::round_trip(Recovery::Undisturbed);
        for device in [paused, stopped] {
            assert!(
                await_condition(bound, || async {
                    Ok(sessions(&world, device, NegFrame::Open) > 0)
                })
                .await
                .expect("the ledger reads"),
                "premise: the entry's pass opened a session"
            );
            let engine = world.device_mut(device).expect("a device");
            if device == paused {
                engine.pause_engine().await.expect("the engine pauses");
            } else {
                engine.stop_engine().await.expect("the engine stops");
            }
        }
        assert!(
            await_condition(bound, || async {
                Ok(sessions(&world, running, NegFrame::Close) > 0
                    && stray_closes(&world.relays()[0], running) > 0)
            })
            .await
            .expect("the ledger reads"),
            "premise: a session that failed was closed for an id no REQ opened"
        );
        assert!(
            crate::oracle::planes::plane_containment(&world).expect("the frames are judged")
                == Verdict::Holds,
            "a session's close was graded as a crossing"
        );
    }

    /// A device whose replay is taken in has run the pass its entry was owed:
    /// what the pass fetches holds every seal until it is ingested.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_replay_is_taken_in_only_once_the_entry_pass_has_ended() {
        let world = world_with_sessions_left_open().await;
        let device = world.device(DeviceTag::new(2)).expect("a device");
        assert!(device.take_in_replay().await.expect("an engine runs"));
        let engine = device.engine().expect("an engine runs");
        assert_eq!(
            engine.processor().for_test().negentropy_steps(),
            (1, 1),
            "one pass begun, and ended"
        );
    }

    /// Every fault a send can be proved to have met.
    const PROVABLE: [Fault; 4] = [
        Fault::RefuseOversize {
            max_bytes: ByteCap::new(0),
        },
        Fault::Down,
        Fault::Unanswering,
        Fault::SwallowOk,
    ];

    /// A location `device` sealed and offered to its relays: its id, and what
    /// they came to.
    async fn sent_fix(
        world: &MembershipWorld,
        device: DeviceTag,
        group: &GroupId,
    ) -> (nostr::prelude::EventId, LocationPublish) {
        let sent = world
            .send_fix_unheld(
                device,
                group,
                &LocationMessage::new(5.0, 6.0),
                bounds::round_trip(Recovery::Reconnect),
            )
            .await
            .expect("the send is made");
        let LocationSeal::Sealed { event, publish, .. } = sent.seal else {
            panic!("nothing holds the circle");
        };
        // MDK drops the record of a location every relay refused, and the
        // event with it: the relay that refused it has it.
        let event = event
            .map(|event| *event)
            .or_else(|| world.relays()[0].ledger().oversized_from(device).pop());
        (event.expect("the event is known").id, publish)
    }

    /// The seam every device-scoped arm stands on: the faulted device's own
    /// sends meet the fault, and the other device's do not.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_device_only_fault_meets_that_devices_sends() {
        let mut world = SimWorld::build(
            &MINIMAL_SHAPE,
            Schedule::new(Vec::new()),
            crate::relay::planes_for(&MINIMAL_SHAPE)
                .await
                .expect("the relay planes start"),
            RecordingTimeline::default(),
            StubDrain::default(),
        )
        .await
        .expect("the world builds");
        let (faulted, other) = (DeviceTag::new(0), DeviceTag::new(1));
        let plane = world.relays()[0].tag();
        let group = world.circles()[0].mls_group_id().clone();

        for fault in PROVABLE {
            let armed = SendFault::arm(&mut world, faulted, plane, fault)
                .await
                .expect("the fault arms");
            let lost = sent_fix(&world, faulted, &group).await;
            assert!(
                armed
                    .met(&world, &lost.0, Some(lost.1))
                    .await
                    .expect("the proof reads"),
                "a location went round {}",
                fault.label()
            );
            let heard = sent_fix(&world, other, &group).await;
            assert!(
                world.relays()[0]
                    .ledger()
                    .acked_at(EndpointId::Own(other), &heard.0),
                "{} reached a device it was not armed on",
                fault.label()
            );
            assert!(
                !armed
                    .met(&world, &heard.0, Some(heard.1))
                    .await
                    .expect("the proof reads"),
                "{} claims another device's send",
                fault.label()
            );
            if fault != Fault::SwallowOk {
                world
                    .plane_mut(plane)
                    .expect("the plane")
                    .apply_for(faulted, Fault::Heal)
                    .await
                    .expect("the plane heals");
                // A relay whose dial failed is left alone for a re-dial wait.
                world.step_clocks(bounds::pool_reconnect());
            }
        }

        // The last fault still stands, and a commit takes the same way out.
        let armed = SendFault::standing(&world, faulted, plane, Fault::SwallowOk)
            .expect("the fault stands");
        let (commit, verdict) = hand_off_admin(&world, faulted, &world.circles()[0], other)
            .await
            .expect("the handoff is sent");
        assert!(
            verdict == PublishVerdict::Unresolved,
            "a commit whose answer nobody heard is not confirmed"
        );
        assert!(
            armed
                .met(&world, &commit.id, None)
                .await
                .expect("the proof reads"),
            "a commit went round the fault"
        );
        assert!(
            world.sends_met_their_devices_endpoints(),
            "a send reached a plane at the address no device dials"
        );
        world.teardown().await.expect("teardown");
    }

    /// A device that sent into an outage reaches nobody for the product's
    /// re-dial wait, healed relay or not: a probe coming back from an outage
    /// is graded on its next send after that wait.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_probe_after_an_outage_is_the_first_send_that_reaches_the_healed_relay() {
        let mut world = membership_world().await;
        let plane = world.relays()[0].tag();
        let (sender, peer) = (DeviceTag::new(0), DeviceTag::new(1));
        let group = world.circles()[0].mls_group_id().clone();
        world
            .plane_mut(plane)
            .expect("the plane")
            .apply(Fault::Down)
            .await
            .expect("the plane goes down");
        let lost = world
            .send_fix_unheld(
                sender,
                &group,
                &LocationMessage::new(7.0, 7.0),
                bounds::round_trip(Recovery::Reconnect),
            )
            .await
            .expect("the device answers");
        assert!(
            matches!(
                lost.seal,
                LocationSeal::Sealed {
                    publish: LocationPublish::Unreachable,
                    ..
                }
            ),
            "premise: the send met the outage"
        );
        world
            .plane_mut(plane)
            .expect("the plane")
            .apply(Fault::Heal)
            .await
            .expect("the plane heals");

        let pairs = [(sender, peer)];
        let recovered = round(
            1,
            Reach::These(&pairs),
            Recovery::Reconnect,
            Duration::from_millis(50),
            NO_GATING_ROWS,
            &[],
            &[],
        );
        let graded = grade_round(&mut world, &recovered, &[Invariant::LocationRoundTrip])
            .await
            .expect("the round grades");
        assert!(
            graded == [(Invariant::LocationRoundTrip, Verdict::Holds)],
            "a healed relay was never reached again"
        );
        world.teardown().await.expect("teardown");
    }

    /// A circle the engine holds for a reason of its own, with no input left
    /// unread, is a device that cannot send: the deferral is graded as it
    /// stands, and never sealed again until the engine lets go.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_deferral_with_nothing_unread_is_a_violation_at_once() {
        let mut world = membership_world().await;
        let (admin, held) = (DeviceTag::new(0), DeviceTag::new(1));
        let group = world.circles()[0].mls_group_id().clone();
        // Away while the circle moves on, so the commit reaches it by the
        // stager alone, stored and not yet applied.
        world
            .device_mut(held)
            .expect("a device")
            .go_offline()
            .await
            .expect("it pauses");
        let (_, verdict) = hand_off_admin(&world, admin, &world.circles()[0], held)
            .await
            .expect("the circle moves on");
        assert!(verdict == PublishVerdict::Confirmed, "premise");
        let commit = world
            .device(admin)
            .expect("a device")
            .manager()
            .expect("a manager")
            .stored_input_for_test(&group, OpenMlsContentKind::Commit, 0)
            .await
            .unwrap_or_else(|_| panic!("the commit is stored"));
        let device = world.device(held).expect("a device");
        let manager = device.manager().expect("a manager");
        manager
            .stage_stored_input_for_test(&commit, MessageState::Retryable, 0)
            .await
            .unwrap_or_else(|_| panic!("it is staged"));
        assert!(
            !manager
                .receive_state()
                .holds_unread_input(manager.host(), &group),
            "premise: nothing is unread"
        );

        let graded = send_attempt(&world, device, &world.circles()[0], Recovery::Undisturbed)
            .await
            .expect("the send grades");
        assert!(
            graded
                == Verdict::Failed(Finding::SendRefused {
                    device: held,
                    circle: world.circles()[0].tag,
                    cause: undecryptable::Verdict::SendDeferred,
                }),
            "a block of the engine's own was waited out"
        );
        world.teardown().await.expect("teardown");
    }

    /// Input fetched and not yet taken in holds the seal; taken in, the same
    /// call seals.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_send_held_by_unread_input_is_sealed_once_it_is_taken_in() {
        let world = membership_world().await;
        let device = DeviceTag::new(0);
        let group = world.circles()[0].mls_group_id().clone();
        let location = LocationMessage::new(5.0, 6.0);
        let held = || async {
            matches!(
                world.send_fix(device, &group, &location).await,
                Ok(SealOutcome {
                    seal: LocationSeal::Deferred(SendHeld::StoredInput),
                    ..
                })
            )
        };
        let manager = world.device(device).expect("a device").manager();
        let unread = manager.expect("a manager").receive_state();

        unread.hold_live_replay(&group);
        let (sent, still_held) = tokio::join!(
            world.send_fix_unheld(
                device,
                &group,
                &location,
                bounds::round_trip(Recovery::Undisturbed),
            ),
            async {
                // Asked second, so answered once the send above was deferred.
                let still_held = held().await;
                unread.release_live_replay(&group);
                still_held
            },
        );
        assert!(still_held, "premise: unread input defers a seal");
        assert!(
            matches!(
                sent.expect("the send is made").seal,
                LocationSeal::Sealed {
                    publish: LocationPublish::Accepted,
                    ..
                }
            ),
            "the send was not made again once the input was taken in"
        );
        world.teardown().await.expect("teardown");
    }

    /// A send the engine refuses outright is the app failing to send, graded
    /// as one: never a world that proves nothing.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_send_the_engine_refuses_is_a_violation_and_not_an_unusable_world() {
        let world = membership_world().await;
        let circle = circle_without_the_third_device(&world).await;
        let outsider = DeviceTag::new(2);
        let graded = send_attempt(
            &world,
            world.device(outsider).expect("a device"),
            &circle,
            Recovery::Undisturbed,
        )
        .await
        .expect("a refusal is an answer, not a rig failure");
        assert!(
            graded
                == Verdict::Failed(Finding::SendRefused {
                    device: outsider,
                    circle: circle.tag,
                    cause: undecryptable::Verdict::Defect(undecryptable::Cause::OpaqueSendError),
                }),
            "a refused send was graded as something else"
        );
        assert!(
            graded.rc() == Rc::ViolationOrLeak,
            "a red oracle is a finding about the subject"
        );
        world.teardown().await.expect("teardown");
    }

    /// Back from an outage, only a relay nobody reached is waited for, no
    /// longer than the product's own re-dial wait, and the finding says so; a
    /// relay that was handed the location and never answered fails it at once.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_send_after_an_outage_waits_for_the_redial_and_for_nothing_else() {
        let mut world = membership_world().await;
        let plane = world.relays()[0].tag();
        let (device, circle) = (DeviceTag::new(0), world.circles()[0].tag);
        for (fault, recovery, finding) in [
            (
                Fault::SwallowOk,
                Recovery::Reconnect,
                Finding::ProbeNotPublished { device, circle },
            ),
            (
                Fault::Down,
                Recovery::Undisturbed,
                Finding::ProbeNotPublished { device, circle },
            ),
            (
                Fault::Down,
                Recovery::Reconnect,
                Finding::SendPastRedialWait { device, circle },
            ),
        ] {
            world
                .plane_mut(plane)
                .expect("the plane")
                .apply(fault)
                .await
                .expect("the fault stands");
            let graded = send_attempt(
                &world,
                world.device(device).expect("a device"),
                &world.circles()[0],
                recovery,
            )
            .await
            .expect("the send grades");
            assert!(
                graded == Verdict::Failed(finding),
                "{} after {recovery:?}",
                fault.label()
            );
        }
        world.teardown().await.expect("teardown");
    }

    /// The product's re-dial of a relay that takes a connection and never
    /// answers: one dial is given up and the next is made inside the bound
    /// every reconnect is priced at.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_dial_nobody_answers_is_made_again_within_the_reconnect_bound() {
        let mut world = membership_world().await;
        let (faulted, plane) = (DeviceTag::new(0), world.relays()[0].tag());
        world
            .plane_mut(plane)
            .expect("the plane")
            .apply_for(faulted, Fault::Unanswering)
            .await
            .expect("the fault arms");
        let dials = || {
            world.relays()[0]
                .ledger()
                .unanswered_at(EndpointId::Own(faulted))
        };
        for dial in 1..=2_usize {
            assert!(
                super::await_condition(bounds::pool_reconnect(), || async { Ok(dials() >= dial) })
                    .await
                    .expect("the ledger reads"),
                "the live plane stopped dialling a relay that does not answer"
            );
        }
        world.teardown().await.expect("teardown");
    }

    /// A stepped clock leaves the receive plane's own edges, which are real
    /// time, behind: only the scenarios whose subject is a wait step one, and
    /// the seeded background never does.
    #[test]
    fn only_the_scenarios_whose_subject_is_a_wait_step_a_session_clock() {
        const STEPPING: [&str; 9] = [
            "s05", "s12", "s18", "s22", "s28", "s30", "s32", "s33", "s34",
        ];
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut read = 0_usize;
        for dir in ["scenarios", "nemesis"] {
            for entry in std::fs::read_dir(src.join(dir)).expect("the directory lists") {
                let path = entry.expect("an entry").path();
                let text = std::fs::read_to_string(&path).expect("a source file reads");
                let shipped = text.split("#[cfg(test)]").next().unwrap_or_default();
                let name = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .expect("a file name");
                read += 1;
                assert!(
                    STEPPING.iter().any(|id| name.starts_with(id))
                        || !(shipped.contains("step_clocks(")
                            || shipped.contains("clocks().step(")),
                    "{name} steps a session clock"
                );
            }
        }
        assert!(read > registry().len(), "the sources were not read");
    }

    #[test]
    fn every_registered_scenario_has_a_distinct_id_and_at_least_one_arm() {
        let mut ids: Vec<&str> = registry().iter().map(|s| s.id()).collect();
        let before = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert!(ids.len() == before, "two scenarios share an id");
        for scenario in registry() {
            assert!(
                !scenario.arms().is_empty(),
                "{} offers no arm at all",
                scenario.id()
            );
        }
    }

    #[test]
    fn every_arm_label_is_unique_within_its_scenario() {
        for scenario in registry() {
            let mut labels: Vec<&str> = scenario.arms().iter().map(|arm| arm.label).collect();
            let before = labels.len();
            labels.sort_unstable();
            labels.dedup();
            assert!(
                labels.len() == before,
                "{} offers one label twice",
                scenario.id()
            );
        }
    }

    #[test]
    fn every_arm_demands_something_of_its_world() {
        // The whole point of a floor: an arm whose four terms are all zero would
        // pass every oracle on a world where nothing happened.
        for scenario in registry() {
            for arm in scenario.arms() {
                let floor = arm.floor;
                assert!(
                    floor.faults_applied > 0
                        || floor.epochs_crossed > 0
                        || floor.deliveries_observed > 0
                        || floor.canaries_caught > 0,
                    "{}/{} declares a floor that demands nothing",
                    scenario.id(),
                    arm.label
                );
            }
        }
    }

    #[test]
    fn every_arm_either_probes_or_catches_a_canary() {
        // An arm that neither round-trips a probe nor catches an induced
        // condition has no positive evidence at all.
        for scenario in registry() {
            for arm in scenario.arms() {
                assert!(
                    arm.probe_rounds > 0 || arm.floor.canaries_caught > 0,
                    "{}/{} would grade nothing",
                    scenario.id(),
                    arm.label
                );
            }
        }
    }

    /// A minimal arm, for the composition tests below.
    const fn bare(label: &'static str) -> Arm {
        Arm {
            label,
            recovery: Recovery::Undisturbed,
            probe_rounds: 1,
            resubscribes: false,
            absence: Absence::None,
            withheld_acks: WithheldAcks::None,
            floor: crate::oracle::vacuity::ExpectationFloor {
                faults_applied: 0,
                epochs_crossed: 0,
                deliveries_observed: 1,
                canaries_caught: 0,
            },
        }
    }

    #[test]
    fn a_deadline_is_derived_from_the_bounds_and_grows_with_the_recovery() {
        let tick = Duration::from_millis(250);
        let shape = MINIMAL_SHAPE;
        let quiet = bare("quiet");
        let mut reconnecting = quiet;
        reconnecting.recovery = Recovery::Reconnect;
        assert!(
            reconnecting.deadline(tick, &shape) > quiet.deadline(tick, &shape),
            "a reconnecting arm must be allowed the pool's own ladder"
        );
        assert!(
            quiet.deadline(tick, &shape)
                == bounds::quiescence(Recovery::Undisturbed, tick)
                    + bounds::round_trip(Recovery::Undisturbed),
            "a deadline is a composition of named bounds and nothing else"
        );

        let mut restarting = quiet;
        restarting.resubscribes = true;
        assert!(
            restarting
                .deadline(tick, &shape)
                .checked_sub(quiet.deadline(tick, &shape))
                == Some(bounds::subscribe_ladder()),
            "a restart pays exactly the subscribe ladder"
        );
    }

    #[test]
    fn an_arm_that_withholds_an_ack_pays_the_products_wait_for_every_one() {
        let tick = Duration::from_millis(250);
        let quiet = bare("quiet");
        let mut create = quiet;
        create.withheld_acks = WithheldAcks::PerInvitedMember;

        let wide = WorldShape {
            members: 3,
            circles: 2,
            relays: 1,
            account_relays: 1,
            profile_relays: 0,
        };
        assert!(
            create
                .deadline(tick, &wide)
                .checked_sub(quiet.deadline(tick, &wide))
                == Some(bounds::fanout_call_ceiling() * 2 + WITNESS_BOUND),
            "the term is one answer window per invited member plus one witness bound"
        );
        assert!(
            create.deadline(tick, &wide) > create.deadline(tick, &MINIMAL_SHAPE),
            "a wider world welcomes more members, so it costs strictly more"
        );

        let mut plain = quiet;
        plain.withheld_acks = WithheldAcks::Fixed(1);
        assert!(
            plain.deadline(tick, &wide)
                == quiet.deadline(tick, &wide) + bounds::withheld_publish_ladder() + WITNESS_BOUND,
            "a plain publish pays its whole ladder and one witness bound"
        );
        assert!(
            quiet.withheld_acks.cost(&wide) == Duration::ZERO,
            "an arm that withholds nothing pays nothing"
        );

        let mut located = quiet;
        located.withheld_acks = WithheldAcks::Locations(1);
        assert!(
            located.deadline(tick, &wide)
                == quiet.deadline(tick, &wide) + bounds::location_publish_window() + WITNESS_BOUND,
            "a withheld location pays one bounded attempt and one witness bound"
        );
        assert!(
            located.deadline(tick, &wide) < plain.deadline(tick, &wide),
            "and strictly less than a publish that is retried inside its call"
        );
        let mut turns = quiet;
        turns.withheld_acks = WithheldAcks::IdentityTurns;
        assert!(
            turns.deadline(tick, &wide)
                == quiet.deadline(tick, &wide) + bounds::identity_planes(3, 1),
            "an identity-plane arm pays the turns of every member of its world"
        );
        let mut driven = quiet;
        driven.withheld_acks = WithheldAcks::FanoutDrives(1);
        assert!(
            driven.deadline(tick, &wide)
                == quiet.deadline(tick, &wide) + bounds::fanout_call_ceiling(),
            "a withheld commit pays one answer window and no witness bound"
        );
        let mut killed = quiet;
        killed.withheld_acks = WithheldAcks::FanoutResends(1);
        assert!(
            killed.deadline(tick, &wide) == quiet.deadline(tick, &wide),
            "a new process sends what the dead one recorded without waiting"
        );
    }

    #[test]
    fn an_absence_window_is_added_to_the_deadline_rather_than_hidden_in_it() {
        let tick = Duration::from_millis(250);
        let mut arm = bare("absent");
        arm.absence = Absence::ThrottledBackoffFloor;
        assert!(
            arm.absence.window() >= bounds::throttled_backoff_floor(),
            "an arm asserting a throttle absence must wait the product's own floor"
        );
        assert!(
            arm.deadline(tick, &MINIMAL_SHAPE) > arm.absence.window(),
            "the deadline must pay for the absence it asserts"
        );
    }

    #[test]
    fn every_absence_is_a_named_product_window_and_every_one_of_them_is_priced() {
        // Exhaustive on purpose: an absence whose window nothing derives is a
        // wait somebody can quietly shorten, and one nothing prices is a budget
        // hole that shows up as a flake.
        for absence in [
            Absence::None,
            Absence::ThrottledBackoffFloor,
            Absence::DeliverySilenceWindow,
            Absence::RemovalPublishTail,
            Absence::ResubscribeLookback,
            Absence::NegentropySpacing,
        ] {
            let window = absence.window();
            assert!(
                (absence == Absence::None) == window.is_zero(),
                "only the absence that asserts nothing may span nothing"
            );
            let arm = Arm {
                label: "priced",
                recovery: Recovery::Undisturbed,
                probe_rounds: 0,
                resubscribes: false,
                absence,
                withheld_acks: WithheldAcks::None,
                floor: crate::oracle::vacuity::ExpectationFloor {
                    faults_applied: 1,
                    epochs_crossed: 0,
                    deliveries_observed: 0,
                    canaries_caught: 0,
                },
            };
            let without = Arm {
                absence: Absence::None,
                ..arm
            };
            assert!(
                arm.deadline(Duration::from_millis(250), &MINIMAL_SHAPE)
                    == without.deadline(Duration::from_millis(250), &MINIMAL_SHAPE) + window,
                "an arm's deadline must grow by exactly the window it waits out"
            );
        }
        assert!(
            Absence::RemovalPublishTail.window() == bounds::location_publish_window(),
            "the removal tail is the product's own location publish window: one bounded \
             attempt, with no retry behind it"
        );
        assert!(
            Absence::ResubscribeLookback.window() == bounds::resubscribe_lookback(),
            "the lookback is the product's own resubscribe buffer plus one wall second"
        );
    }

    #[test]
    fn every_arm_named_by_a_profile_is_an_arm_a_scenario_offers() {
        for name in ProfileName::ALL {
            let spec = ProfileSpec::embedded(name).expect("embedded profile");
            for selection in &spec.scenarios {
                let scenario = Scenario::with_id(&selection.id)
                    .unwrap_or_else(|| panic!("{} names an unregistered scenario", name.as_str()));
                for label in &selection.arms {
                    assert!(
                        scenario.arm(label).is_some(),
                        "{} names an arm {} does not offer",
                        name.as_str(),
                        scenario.id()
                    );
                }
            }
        }
    }

    #[test]
    fn the_closing_round_leads_with_the_named_device_and_probes_every_pair_both_ways() {
        let (a, b, c) = (DeviceTag::new(0), DeviceTag::new(1), DeviceTag::new(2));
        let chain = [(a, b), (b, c)];
        let pairs = super::closing_over(&chain, b);
        assert_eq!(pairs.len(), chain.len() * 2);
        for &(from, to) in &chain {
            assert!(pairs.contains(&(from, to)) && pairs.contains(&(to, from)));
        }
        let first_send = pairs.iter().position(|&(from, _)| from == b);
        let first_receive = pairs.iter().position(|&(_, to)| to == b);
        assert!(
            first_send < first_receive,
            "the lead sends before anything sends to it"
        );
        // The rule holds whichever end of its pair the lead sits on.
        for lead in [a, c] {
            let pairs = super::closing_over(&chain, lead);
            let send = pairs.iter().position(|&(from, _)| from == lead);
            let receive = pairs.iter().position(|&(_, to)| to == lead);
            assert!(send < receive);
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn an_outage_nobody_was_online_to_observe_is_not_observed() {
        use crate::nemesis::types::Schedule;
        use crate::rig::doubles::{test_planes, RecordingTimeline, StubDrain};

        let mut world = SimWorld::build(
            &MINIMAL_SHAPE,
            Schedule::new(Vec::new()),
            test_planes(&MINIMAL_SHAPE).await,
            RecordingTimeline::default(),
            StubDrain::default(),
        )
        .await
        .unwrap_or_else(|failure| panic!("world builds: {failure}"));
        let bound = bounds::settle();
        assert!(
            super::await_connected(&world, 1, usize::MAX, bound)
                .await
                .expect("health reads"),
            "the control: a built world is connected"
        );
        for device in world.devices_mut() {
            device.go_offline().await.expect("pause");
        }
        assert!(
            !super::await_connected(&world, 0, usize::MAX, bound)
                .await
                .expect("health reads"),
            "a predicate over nobody must not read as an outage that was observed"
        );
        world.teardown().await.expect("teardown");
    }

    #[test]
    fn a_floor_is_reachable_from_a_label_alone() {
        for scenario in registry() {
            for arm in scenario.arms() {
                assert!(
                    scenario.floor(arm.label) == Some(arm.floor),
                    "a floor read by label is the arm's own"
                );
            }
            assert!(scenario.floor("no-such-arm").is_none());
        }
    }

    #[test]
    fn a_scenario_renders_its_id_and_title_and_no_value() {
        let rendered = Scenario::RelayOutage.to_string();
        assert!(rendered.contains("S01"), "{rendered}");
        assert!(rendered.contains("RELAY OUTAGE"), "{rendered}");
        assert_eq!(Scenario::with_id("S01"), Some(Scenario::RelayOutage));
        assert!(Scenario::with_id("S99").is_none());
    }

    #[test]
    fn an_arm_that_stages_no_row_tolerates_no_gating_row() {
        const { assert!(NO_GATING_ROWS == 0) }
    }

    #[test]
    fn a_report_names_the_canaries_the_arm_missed_and_only_those() {
        use crate::oracle::vacuity::Observed;
        use crate::oracle::{Invariant, Verdict};
        let report = |canaries_missed: u32| super::ScenarioReport {
            scenario: Scenario::StuckRow,
            arm: "stuck-row-sweep",
            graded: vec![(Invariant::LocationRoundTrip, Verdict::Holds)],
            floor: Verdict::Holds,
            observed: Observed {
                faults_applied: 2,
                epochs_crossed: 1,
                deliveries_observed: 2,
                canaries_caught: 2,
                canaries_missed,
            },
            elapsed: Duration::from_secs(2),
            deadline: Duration::from_secs(48),
        };
        let red = report(0b1010).to_string();
        assert!(red.ends_with(" missed=2,4"), "{red}");
        let clean = report(0).to_string();
        assert!(!clean.contains("missed"), "{clean}");
    }
}
