//! The world: every device, every circle, every relay plane, and the schedule
//! that breaks them.
//!
//! The world is generic over its three environment planes so it compiles and is
//! testable on its own. Everything else about it is real: building one creates
//! genuine MLS groups over a genuine relay, and a tick applies genuine faults.

use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use haven_core::circle::DriveHold;
use haven_core::circle::{CircleConfig, MemberKeyPackage};
use haven_core::location::LocationMessage;
use haven_core::nostr::mls::storage::is_session_live;
use haven_core::nostr::mls::types::{GroupId, LocationMessageResult};
use haven_core::relay::fanout::{
    DriveMode, LeaveOutcome, LeaveStatus, LocationSeal, ResumeOutcome, SealOutcome, SendHeld,
};
use haven_core::relay::live_sync::processor::group_cursor_stream;
use haven_core::relay::live_sync::StopOutcome;
use haven_core::test_seams::FanoutStanding;
use nostr::prelude::{Event, EventId};
use sha2::{Digest, Sha256};

use crate::clock::WallNow;
use crate::nemesis::types::DropClass;
use crate::nemesis::types::{DeviceOp, Fault, Op, Schedule, ScheduledOp};
use crate::profiles::WorldShape;
use crate::rc::Rc;
use crate::relay::{plane_instant, EndpointId};
use crate::rig::circle::{build_circle, publish_witnessed, step_clocks, PublishVerdict};
use crate::rig::declare::DeclareSink;
use crate::rig::plane::{CapturedLine, LogDrain, RelayPlane, TimelineRecord, TimelineSink};
use crate::rig::{
    kill_and_reopen, poll_until, sim_magnitude, CircleTag, DeviceTag, RelayTag, RigError, Roster,
    SimCircle, SimDevice, Step, WorldId,
};

/// How long teardown waits for each device's session to be released.
const TEARDOWN_RELEASE_BOUND: Duration = Duration::from_secs(30);

/// How often teardown re-reads that condition.
const TEARDOWN_POLL: Duration = Duration::from_millis(20);

/// How many addresses no plane serves one device may name in a world, each
/// then a listener of its own on the first plane. Above the most any arm
/// names (S16's growth walk keeps seven in one list); a world that names more
/// fails its teardown rather than folding two into one relay.
const ALIAS_ENDPOINTS: usize = 16;

/// The most bytes one device's session store may reach in a world before the
/// run stops trusting itself.
///
/// A DECLARED rig budget, not a derived bound, and the only one in this crate:
/// nothing in Haven or MDK caps the convergence buffer or the raw `Retryable`
/// store (upstream #757 is open), so there is no product constant to name it
/// from. Re-pinned from measurement — the banner's `peak_session_store` over
/// the first nights — and only ever raised from one, never hand-edited.
/// Exceeding it is rc 3, the sim hitting its own guard, rather than a flood
/// arm filling the runner's disk and dying as an anonymous timeout.
///
/// Initial pin (2026-09-24): 256 MiB, forty times the largest store a local
/// `pr` run measured at any world's end (6.5 MB, at three members / two
/// circles / one relay; a two-member world opens at under 1 MB).
pub const SESSION_STORE_CEILING_BYTES: u64 = 256 * 1024 * 1024;

/// Where a run's peak session store sat against [`SESSION_STORE_CEILING_BYTES`].
///
/// The banner's rendering of OD-10's number. A byte count is a magnitude of
/// the world's behaviour and the crate's bucket policy has no resolution at
/// this scale — a store renders `5+` before its first row — so the peak is
/// rendered RELATIVE to the declared ceiling, in quarters, and never as bytes
/// (decision 0.31).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionStoreUse {
    /// Under a quarter of the ceiling.
    UnderQuarter,
    /// Under half.
    UnderHalf,
    /// Under the ceiling.
    UnderCeiling,
    /// Over it: the guard fired.
    OverCeiling,
}

impl SessionStoreUse {
    /// The quarter `peak_bytes` falls in.
    #[must_use]
    pub const fn of(peak_bytes: u64) -> Self {
        if peak_bytes > SESSION_STORE_CEILING_BYTES {
            Self::OverCeiling
        } else if peak_bytes > SESSION_STORE_CEILING_BYTES / 2 {
            Self::UnderCeiling
        } else if peak_bytes > SESSION_STORE_CEILING_BYTES / 4 {
            Self::UnderHalf
        } else {
            Self::UnderQuarter
        }
    }

    /// The literal the banner prints.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::UnderQuarter => "under-quarter",
            Self::UnderHalf => "under-half",
            Self::UnderCeiling => "under-ceiling",
            Self::OverCeiling => "over-ceiling",
        }
    }

    /// The verdict this folds into: a store over the ceiling is a world that
    /// proves nothing, because the run stopped grading it to save the runner.
    #[must_use]
    pub const fn rc(self) -> Rc {
        match self {
            Self::OverCeiling => Rc::Unusable,
            _ => Rc::Clean,
        }
    }
}

/// Installs the process-wide opt-ins the rig needs, exactly once: the
/// loopback opt-in and a dead discovery plane.
///
/// Both are install-once by design and return an error on a second call, so
/// the verdict of the FIRST call is what every later caller is told. An
/// opt-in that never installed is rc 2: without the first no device can dial
/// the world's own relay, and every liveness result would be a fiction;
/// without the second a world is not hermetic.
///
/// # Errors
///
/// [`RigError::LoopbackOptInRefused`] if the first install failed.
pub fn install_process_globals() -> Result<(), RigError> {
    static INSTALLED: OnceLock<bool> = OnceLock::new();
    if *INSTALLED.get_or_init(|| {
        haven_core::relay::allow_ws_loopback_for_test().is_ok() && discovery_held_dead()
    }) {
        Ok(())
    } else {
        Err(RigError::LoopbackOptInRefused)
    }
}

/// Points the discovery plane at a loopback port that refuses every dial.
///
/// Without it `discovery_relays()` resolves to the production indexers, so a
/// product path that falls back to discovery from inside a world would dial
/// public hosts from CI. The port is bound and never listened on, and the
/// socket is HELD for the life of the process: released, a later relay plane
/// could bind the same port and discovery traffic would land on it.
fn discovery_held_dead() -> bool {
    static DEAD: OnceLock<Option<tokio::net::TcpSocket>> = OnceLock::new();
    let held = DEAD.get_or_init(|| {
        let socket = tokio::net::TcpSocket::new_v4().ok()?;
        socket.set_reuseaddr(false).ok()?;
        socket
            .bind((std::net::Ipv4Addr::LOCALHOST, 0).into())
            .ok()?;
        Some(socket)
    });
    held.as_ref()
        .and_then(|socket| socket.local_addr().ok())
        .is_some_and(|addr| {
            haven_core::relay::set_discovery_relays_for_test(vec![format!("ws://{addr}")]).is_ok()
        })
}

/// A change a scenario asks a device to make: the app's own entries, one for
/// one.
#[derive(Clone, Copy)]
pub enum Change<'a> {
    /// Replace the circle's relay list.
    Relays {
        /// The circle.
        group: &'a GroupId,
        /// Its new relays.
        relays: &'a [String],
    },
    /// Remove members, by public key hex.
    Remove {
        /// The circle.
        group: &'a GroupId,
        /// Who goes.
        members: &'a [String],
    },
    /// Invite members.
    Add {
        /// The circle.
        group: &'a GroupId,
        /// Their key packages and inboxes.
        members: &'a [MemberKeyPackage],
    },
    /// Make `successor` an admin beside the caller.
    AdminHandoff {
        /// The circle.
        group: &'a GroupId,
        /// The new admin.
        successor: &'a nostr::prelude::PublicKey,
    },
    /// The caller stops being an admin.
    SelfDemote {
        /// The circle.
        group: &'a GroupId,
    },
}

impl Change<'_> {
    const fn group(&self) -> &GroupId {
        match self {
            Self::Relays { group, .. }
            | Self::Remove { group, .. }
            | Self::Add { group, .. }
            | Self::AdminHandoff { group, .. }
            | Self::SelfDemote { group } => group,
        }
    }
}

/// What a change came to when the device's call returned.
///
/// No `Debug`: the events are signed, and an event id is an identifier.
pub struct Changed {
    /// Where it stands.
    pub verdict: PublishVerdict,
    /// The commit made for it: the one its send record holds, or the one the
    /// planes carried when the record is already settled and gone; `None` when
    /// none was staged (queued, already so, refused).
    pub commit: Option<Event>,
    /// The Welcomes the device's endpoints carried to an inbox plane during
    /// the call.
    pub welcomes: Vec<Event>,
}

/// The events `device`'s send records hold for its changes of `group`, still
/// pending or settled: what a change's own commit is told apart from, and
/// where it is read.
async fn recorded_changes(device: &SimDevice, group: &GroupId) -> Result<Vec<Event>, RigError> {
    if !device.answers_for(group)? {
        return Ok(Vec::new());
    }
    Ok(device
        .stored_reads(group, &[])
        .await?
        .fanouts
        .into_iter()
        .filter(|sent| sent.standing != FanoutStanding::NoChange)
        .map(|sent| sent.event)
        .collect())
}

/// Whether `event` names routing id `h` in its `#h`.
fn routed_to(event: &Event, h: &str) -> bool {
    event.tags.iter().any(|tag| match tag.as_slice() {
        [name, value, ..] => name == "h" && value == h,
        _ => false,
    })
}

/// Whether `device` holds no commit still pending, in any circle its engine
/// answers for: the obligation a staged commit leaves, in the one store the
/// product records it in.
///
/// # Errors
///
/// [`RigError::Core`] if a circle or a record cannot be read.
pub async fn no_pending_fanout(device: &SimDevice) -> Result<bool, RigError> {
    let circles = device
        .manager()?
        .get_circles()
        .map_err(|_| RigError::Core(Step::ReadConvergenceState))?;
    for held in circles {
        let group = &held.circle.mls_group_id;
        if device.answers_for(group)?
            && device
                .stored_reads(group, &[])
                .await?
                .fanouts
                .iter()
                .any(|sent| sent.standing == FanoutStanding::Pending)
        {
            return Ok(false);
        }
    }
    Ok(true)
}

/// One call of the rig's that may stage a commit, counted while it runs.
///
/// A quiescence predicate that ignored it would call a world settled while a
/// change was being staged and sent.
#[derive(Debug)]
pub struct PendingGuard {
    outstanding: Arc<AtomicUsize>,
}

impl PendingGuard {
    fn staged(outstanding: &Arc<AtomicUsize>) -> Self {
        outstanding.fetch_add(1, Ordering::AcqRel);
        Self {
            outstanding: Arc::clone(outstanding),
        }
    }
}

impl Drop for PendingGuard {
    fn drop(&mut self) {
        self.outstanding.fetch_sub(1, Ordering::Release);
    }
}

/// What one tick did.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct TickReport {
    /// The tick, counted from the world's origin.
    pub tick: u64,
    /// Ops applied.
    pub applied: usize,
    /// Faults healed.
    pub healed: usize,
    /// Bus events folded into device ledgers.
    pub delivered: usize,
    /// Whether the schedule asked for a probe round. The world surfaces the
    /// request; the scenario runs the probe, because only it knows which
    /// oracle it is satisfying.
    pub probe_requested: bool,
    /// The location send the schedule asked for on this tick, after the
    /// fault it is to meet: who sends, and for which circle.
    pub send_requested: Option<(DeviceTag, CircleTag)>,
    /// The read the schedule asked for on this tick, after the fault it is to
    /// meet: who reads, and which circle.
    pub read_requested: Option<(DeviceTag, CircleTag)>,
}

// Bucketed: how much a world did is a magnitude of its behaviour.
impl fmt::Debug for TickReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TickReport")
            .field("tick", &self.tick)
            .field("applied", &sim_magnitude(self.applied))
            .field("healed", &sim_magnitude(self.healed))
            .field("delivered", &sim_magnitude(self.delivered))
            .field("probe_requested", &self.probe_requested)
            .field("send_requested", &self.send_requested)
            .field("read_requested", &self.read_requested)
            .finish()
    }
}

/// A circle's roster, reduced to something comparable but unreadable.
///
/// A roster is a list of pubkeys. The fingerprint needs to know whether it
/// changed, and nothing else — so it keeps a digest and renders none of it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct RosterDigest([u8; 32]);

impl RosterDigest {
    /// Digests a roster verdict. The two non-roster verdicts get distinct
    /// constants: "the session has no such group" and "a commit is in flight"
    /// are different states, and a fingerprint that folded them together would
    /// call a world stable across the transition.
    fn of(roster: &Roster) -> Self {
        let mut hasher = Sha256::new();
        match roster {
            Roster::Converged { members, removed } => {
                hasher.update([0_u8]);
                hasher.update([u8::from(*removed)]);
                let mut sorted: Vec<&String> = members.iter().collect();
                sorted.sort();
                for pubkey in sorted {
                    hasher.update(pubkey.as_bytes());
                    hasher.update([0_u8]);
                }
            }
            Roster::InFlight => hasher.update([1_u8]),
            Roster::Absent => hasher.update([2_u8]),
        }
        Self(hasher.finalize().into())
    }
}

// Presence-only: the digest is a stable join key for one exact roster.
impl fmt::Debug for RosterDigest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RosterDigest(..)")
    }
}

/// One device's catch-up position in one circle, reduced.
///
/// The cursor and the backfill floor are the two terms a STORED-PAGE replay
/// moves and nothing else does: a page served out of a relay's store advances
/// the cursor without touching an epoch, a roster or a gating row, so a
/// fingerprint without them calls the world stable in the middle of one. They
/// are digested rather than kept, for the same reason a roster is — both are
/// absolute instants in milliseconds, and an instant is an identifier.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ProgressDigest([u8; 32]);

impl ProgressDigest {
    /// Digests a circle's cursor and backfill floor. `None` and a value are
    /// distinct states: an unseeded cursor is not a cursor at zero.
    fn of(cursor_ms: Option<i64>, backfill_floor_secs: Option<i64>) -> Self {
        let mut hasher = Sha256::new();
        for term in [cursor_ms, backfill_floor_secs] {
            match term {
                Some(value) => {
                    hasher.update([1_u8]);
                    hasher.update(value.to_be_bytes());
                }
                None => hasher.update([0_u8]),
            }
        }
        Self(hasher.finalize().into())
    }
}

// Presence-only: the digest is a stable join key for one exact position.
impl fmt::Debug for ProgressDigest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ProgressDigest(..)")
    }
}

/// One device's view of one circle.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct CircleFingerprint {
    /// Which circle.
    pub circle: CircleTag,
    /// Epochs advanced since the world's origin. A delta, never the epoch.
    pub epoch_delta: u64,
    /// Whether input the session has not taken in gates the circle's sends.
    pub gated: bool,
    /// The roster, reduced.
    pub roster: RosterDigest,
    /// The catch-up position — cursor and backfill floor — reduced.
    pub progress: ProgressDigest,
}

// Bucketed: the fields are compared exactly and RENDERED as magnitudes. An
// epoch delta is exact because a delta names no epoch.
impl fmt::Debug for CircleFingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CircleFingerprint")
            .field("circle", &self.circle)
            .field("epoch_delta", &self.epoch_delta)
            .field("gated", &self.gated)
            .field("roster", &self.roster)
            .field("progress", &self.progress)
            .finish()
    }
}

/// One device's whole state.
#[derive(Clone, PartialEq, Eq)]
pub struct DeviceFingerprint {
    /// Which device.
    pub device: DeviceTag,
    /// Whether its engine is paused.
    pub offline: bool,
    /// Live subscriptions, as the engine's own health probe sees them.
    pub subscriptions_live: usize,
    /// Publishes the engine has not finished.
    pub in_flight_publishes: usize,
    /// Everything its bus has delivered, of every kind. A replay that lands
    /// events changes nothing else the fingerprint holds until the engine has
    /// applied them, so without this a world mid-replay reads as stable.
    pub deliveries: u64,
    /// Its view of every circle, in circle order.
    pub circles: Vec<CircleFingerprint>,
}

// Bucketed for the same reason as `CircleFingerprint`.
impl fmt::Debug for DeviceFingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DeviceFingerprint")
            .field("device", &self.device)
            .field("offline", &self.offline)
            .field(
                "subscriptions_live",
                &sim_magnitude(self.subscriptions_live),
            )
            .field(
                "in_flight_publishes",
                &sim_magnitude(self.in_flight_publishes),
            )
            .field(
                "deliveries",
                &sim_magnitude(usize::try_from(self.deliveries).unwrap_or(usize::MAX)),
            )
            .field("circles", &self.circles)
            .finish()
    }
}

/// The whole world, reduced to something a stability check can compare.
///
/// Deliberately NOT the full §3.6 term list: the engine-processor terms
/// (`commit_activity_count`, `all_advances_consumed`) need an accessor that
/// does not exist at this pin, so they are read by the quiescence predicate
/// directly rather than being half-represented here. Everything a stored-page
/// replay moves IS here — the cursor and the backfill floor through
/// [`ProgressDigest`], the bus through [`DeviceFingerprint::deliveries`] —
/// because a replay changes no epoch, no roster and no row, and a fingerprint
/// blind to it would call the world stable in the middle of one.
#[derive(Clone, PartialEq, Eq)]
pub struct WorldFingerprint {
    /// Every device, in device order.
    pub devices: Vec<DeviceFingerprint>,
    /// Calls of the rig's that may stage a commit and have not returned.
    pub outstanding_pending_refs: usize,
}

// Bucketed for the same reason as `CircleFingerprint`.
impl fmt::Debug for WorldFingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WorldFingerprint")
            .field("devices", &self.devices)
            .field(
                "outstanding_pending_refs",
                &sim_magnitude(self.outstanding_pending_refs),
            )
            .finish()
    }
}

/// A world's relay planes, by the role each plays.
///
/// Three sets, never one relabelled: an arm's "the relays" is the location
/// set, and the account and profile planes are where a device's own lists
/// live, so no device's inbox ever shares a relay with its circles.
pub struct Planes<R> {
    /// The circles' routing: what [`SimWorld::relays`] answers.
    pub location: Vec<R>,
    /// The devices' own lists: every inbox on the first, every key package on
    /// the second when there are two, else on the first.
    pub account: Vec<R>,
    /// The profile pool.
    pub profile: Vec<R>,
}

impl<R: RelayPlane> Planes<R> {
    /// Gives `tag` an endpoint of its own on every plane and alias endpoints
    /// on the first location plane, and opens the device behind them.
    ///
    /// Before the device dials anything: an endpoint provisioned after the
    /// engine started would be one nothing dials. Every stored address of the
    /// location and account planes dials the device's own endpoint on that
    /// plane; its engine's pool holds the circles' planes and the inbox plane
    /// and nothing else, so `relay_health().connected` counts
    /// [`SimWorld::engine_planes`].
    async fn provision(&mut self, tag: DeviceTag) -> Result<SimDevice, RigError> {
        for relay in self
            .location
            .iter_mut()
            .chain(&mut self.account)
            .chain(&mut self.profile)
        {
            relay.provision(tag).await?;
        }
        let first = self.location.first_mut().ok_or(RigError::ShapeMismatch)?;
        first.provision_aliases(tag, ALIAS_ENDPOINTS).await?;
        let aliases = first.alias_urls_for(tag);
        let routes: Vec<(String, String)> = self
            .location
            .iter()
            .chain(&self.account)
            .map(|relay| (relay.url().to_owned(), relay.url_for(tag).to_owned()))
            .collect();
        let inbox = self.account.first().ok_or(RigError::ShapeMismatch)?;
        let key_package = self.account.get(1).unwrap_or(inbox);
        SimDevice::open_behind(
            tag,
            routes,
            vec![inbox.url_for(tag).to_owned()],
            (
                vec![inbox.url().to_owned()],
                vec![key_package.url().to_owned()],
            ),
            aliases,
        )
    }
}

/// One relay of one circle's routing, from the instant the rig staged it to
/// the instant a change it staged left it. No `Debug`: it holds a routing id
/// and an address.
#[derive(Clone)]
pub struct RoutingSpan {
    /// The routing id, as `#h` spells it.
    pub h: String,
    /// The address the routing names: a plane's canonical URL, or an address
    /// no plane serves.
    pub relay: String,
    /// When it was staged, in the plane record's order.
    pub added: u64,
    /// When a staged change left it.
    pub removed: Option<u64>,
}

/// A whole simulated world.
pub struct SimWorld<R: RelayPlane, T: TimelineSink, L: LogDrain> {
    id: WorldId,
    devices: Vec<SimDevice>,
    /// Members an arm opened beyond the world's shape
    /// ([`Self::open_passive_members`]): a store and keys each, no engine, no
    /// endpoint, and none of the world's circles, so no world-wide oracle
    /// reads them.
    passive: Vec<SimDevice>,
    circles: Vec<SimCircle>,
    relays: Vec<R>,
    account: Vec<R>,
    profile: Vec<R>,
    /// Every routing the rig decided, recorded where it decided it: what O7
    /// judges a `#h` against.
    routing: Mutex<Vec<RoutingSpan>>,
    /// Each circle's routing id by its MLS group, the extra circles an arm
    /// builds included: a relay change names the group, the routing the id.
    routing_ids: Mutex<Vec<(GroupId, String)>>,
    /// Whether an arm drove the profile plane, which is what O7's vacuity
    /// demands of it.
    profile_exercised: AtomicBool,
    schedule: Schedule,
    timeline: T,
    logs: L,
    origin: WallNow,
    outstanding: Arc<AtomicUsize>,
    declarations: Option<Arc<dyn DeclareSink>>,
    next_extra_circle: AtomicU32,
    /// The last tick the world reached. The world's own clock, so a record
    /// written by something that is not a tick — an arm publishing between
    /// ticks — still says WHEN in the schedule it happened.
    tick: AtomicU64,
}

impl<R: RelayPlane, T: TimelineSink, L: LogDrain> SimWorld<R, T, L> {
    /// Builds a world: devices, then circles, then engines.
    ///
    /// The relay planes, timeline and log drain are supplied rather than
    /// constructed — they are the environment, and the world is generic over
    /// them.
    ///
    /// # Errors
    ///
    /// [`RigError::ShapeMismatch`] if the planes do not match `shape`,
    /// [`RigError::WelcomeNeverAcked`] if a create's welcomes were never
    /// acknowledged, or [`RigError::Core`] naming the step that failed.
    pub async fn build(
        shape: &WorldShape,
        schedule: Schedule,
        mut planes: Planes<R>,
        timeline: T,
        logs: L,
    ) -> Result<Self, RigError> {
        install_process_globals()?;
        if planes.location.len() != shape.relays
            || planes.account.len() != shape.account_relays
            || planes.profile.len() != shape.profile_relays
            || planes.account.is_empty()
            || shape.members < 2
            || shape.circles == 0
        {
            return Err(RigError::ShapeMismatch);
        }
        let mut devices = Vec::with_capacity(shape.members);
        for ordinal in 0..shape.members {
            let tag = DeviceTag::new(u32::try_from(ordinal).map_err(|_| RigError::ShapeMismatch)?);
            devices.push(planes.provision(tag).await?);
        }
        let Planes {
            location: relays,
            account,
            profile,
        } = planes;
        let urls: Vec<String> = relays.iter().map(|relay| relay.url().to_string()).collect();

        let outstanding = Arc::new(AtomicUsize::new(0));
        let mut circles = Vec::with_capacity(shape.circles);
        let mut routing = Vec::new();
        let mut routing_ids = Vec::new();
        for ordinal in 0..shape.circles {
            let tag = CircleTag::new(u32::try_from(ordinal).map_err(|_| RigError::ShapeMismatch)?);
            let at = plane_instant();
            let circle = build_circle(tag, &devices, &urls).await?;
            routing.extend(spans(circle.group_id_hex(), &urls, at));
            routing_ids.push((
                circle.mls_group_id().clone(),
                circle.group_id_hex().to_owned(),
            ));
            circles.push(circle);
        }

        for device in &mut devices {
            let specs: Vec<_> = circles
                .iter()
                .map(|circle| circle.spec_for(device.tag, &relays))
                .collect();
            device.start_engine(specs).await?;
        }

        // The schedule is the timeline's first records, so a run that dies in
        // its first tick still says what it was going to do.
        for scheduled in schedule.ops() {
            timeline.record(TimelineRecord::Scheduled {
                tick: scheduled.tick,
                op: scheduled.op,
                heal_at_tick: scheduled.heal_at,
            });
        }

        Ok(Self {
            id: WorldId::new(next_world_ordinal()),
            devices,
            passive: Vec::new(),
            circles,
            relays,
            account,
            profile,
            routing: Mutex::new(routing),
            routing_ids: Mutex::new(routing_ids),
            profile_exercised: AtomicBool::new(false),
            schedule,
            timeline,
            logs,
            origin: WallNow::now(),
            outstanding,
            declarations: None,
            next_extra_circle: AtomicU32::new(
                u32::try_from(shape.circles).map_err(|_| RigError::ShapeMismatch)?,
            ),
            tick: AtomicU64::new(0),
        })
    }

    /// Attaches `sink` and declares everything this world already holds.
    ///
    /// One call rather than a free function over the world's tables, because
    /// the sink has to outlive it: a circle an ARM builds later
    /// ([`Self::build_extra_circle`]) is declared through the same seam, and a
    /// world whose extras went undeclared would hand the scan a manifest that
    /// cannot search for half of what the run minted.
    ///
    /// # Errors
    ///
    /// [`RigError::DeclarationRefused`] if a class will not take its value.
    pub fn declare_to(&mut self, sink: Arc<dyn DeclareSink>) -> Result<(), RigError> {
        for device in &self.devices {
            sink.declare_device(&device.secret_hex_for_declaration(), &device.pubkey_hex())?;
        }
        for circle in &self.circles {
            declare_one(sink.as_ref(), circle)?;
        }
        for relay in self.all_planes() {
            sink.declare_relay(relay.url())?;
            // Every endpoint the world dials, not only the canonical one: a
            // device's own is an address the rig minted like any other.
            for device in &self.devices {
                let own = relay.url_for(device.tag);
                if own != relay.url() {
                    sink.declare_relay(own)?;
                }
            }
        }
        self.declarations = Some(sink);
        Ok(())
    }

    /// Declares a display name an arm has a device publish, through the sink
    /// the run attached; nothing without one.
    ///
    /// # Errors
    ///
    /// [`RigError::DeclarationRefused`] if the class will not take it.
    pub fn declare_name(&self, name: &str) -> Result<(), RigError> {
        self.declarations
            .as_ref()
            .map_or(Ok(()), |sink| sink.declare_name(name))
    }

    /// Builds one more circle over this world's devices and relays, declares
    /// it, and hands it back.
    ///
    /// Deliberately NOT added to [`Self::circles`]. An arm that builds a
    /// further circle builds it to break it — S13 quarantines the one it
    /// creates — and a world-wide oracle grading a group the arm froze on
    /// purpose would report a violation the arm induced. The circle is still
    /// real, still joined by the same devices, and still declared.
    ///
    /// # Errors
    ///
    /// [`RigError::WelcomeNeverAcked`] if no welcome was acked (what S18's
    /// create arm asserts), or
    /// [`RigError`] naming the step that failed.
    pub async fn build_extra_circle(&self) -> Result<SimCircle, RigError> {
        self.build_extra_circle_on(&self.relay_urls()).await
    }

    /// [`Self::build_extra_circle`], the circle naming `urls` as its relays.
    ///
    /// # Errors
    ///
    /// As [`Self::build_extra_circle`].
    pub async fn build_extra_circle_on(&self, urls: &[String]) -> Result<SimCircle, RigError> {
        self.build_extra(&self.devices, urls).await
    }

    /// [`Self::build_extra_circle`] over this world's first `members` devices
    /// only: the one shape in which a device can be invited into a circle that
    /// already exists, since every other circle holds every device.
    ///
    /// # Errors
    ///
    /// [`RigError::ShapeMismatch`] unless `members` leaves a device out and
    /// still founds a circle of two; otherwise as [`Self::build_extra_circle`].
    pub async fn build_extra_circle_among(&self, members: usize) -> Result<SimCircle, RigError> {
        if members < 2 || members >= self.devices.len() {
            return Err(RigError::ShapeMismatch);
        }
        self.build_extra(&self.devices[..members], &self.relay_urls())
            .await
    }

    async fn build_extra(
        &self,
        devices: &[SimDevice],
        urls: &[String],
    ) -> Result<SimCircle, RigError> {
        let ordinal = self.next_extra_circle.fetch_add(1, Ordering::AcqRel);
        // Before the create: a running engine follows the circle the moment it
        // exists, so its first REQ can come before the create returns.
        let at = plane_instant();
        let circle = build_circle(CircleTag::new(ordinal), devices, urls).await?;
        self.routing_log()
            .extend(spans(circle.group_id_hex(), urls, at));
        self.routing_ids
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((
                circle.mls_group_id().clone(),
                circle.group_id_hex().to_owned(),
            ));
        if let Some(sink) = &self.declarations {
            declare_one(sink.as_ref(), &circle)?;
        }
        Ok(circle)
    }

    /// An arm's own invitation: `admin` founds a circle on this world's relays
    /// inviting `members`, each as the admin's lookup found it — inbox list
    /// included — through the app's own create, and the circle is declared and
    /// its routing recorded as [`Self::build_extra_circle`]'s is. Nobody joins
    /// it here: an invitee takes its Welcome the way the app does, or does not.
    ///
    /// Returns the circle's MLS group and how many Welcomes a relay
    /// acknowledged.
    ///
    /// # Errors
    ///
    /// [`RigError::Core`] with [`Step::CreateCircle`] if the create fails, or
    /// [`RigError::DeclarationRefused`] if the circle cannot be declared.
    pub async fn invite_to_new_circle(
        &self,
        admin: DeviceTag,
        members: &[MemberKeyPackage],
    ) -> Result<(GroupId, usize), RigError> {
        let ordinal = self.next_extra_circle.fetch_add(1, Ordering::AcqRel);
        let urls = self.relay_urls();
        let at = plane_instant();
        let admin = self.device(admin)?;
        // Not a rig handle, for `build_circle`'s reason.
        let name = format!("soak-circle-{ordinal}");
        let config = CircleConfig::new(&name).with_relays(urls.clone());
        let created = admin
            .manager()?
            .create_circle_driven(members, &config)
            .await
            .map_err(|_| RigError::Core(Step::CreateCircle))?;
        let h = hex::encode(created.circle.nostr_group_id);
        self.routing_log().extend(spans(&h, &urls, at));
        self.routing_ids
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((created.circle.mls_group_id.clone(), h.clone()));
        if let Some(sink) = &self.declarations {
            sink.declare_circle(
                &hex::encode(created.circle.mls_group_id.as_slice()),
                &h,
                &name,
            )?;
        }
        Ok((created.circle.mls_group_id, created.outcome.welcomes_sent))
    }

    /// Opens `count` members beyond the world's shape and declares them:
    /// their inbox and key-package lists are the world's own, so an invite
    /// routes their Welcomes as it routes a world device's, and they dial
    /// nothing — an arm reads a Welcome off the plane's store and hands it to
    /// the member itself.
    ///
    /// # Errors
    ///
    /// [`RigError::ShapeMismatch`] in a world with no account plane;
    /// otherwise as [`SimDevice::open`], or
    /// [`RigError::DeclarationRefused`].
    pub fn open_passive_members(&mut self, count: usize) -> Result<Vec<DeviceTag>, RigError> {
        let inbox = self.account.first().ok_or(RigError::ShapeMismatch)?;
        let key_package = self.account.get(1).unwrap_or(inbox);
        let lists = (
            vec![inbox.url().to_owned()],
            vec![key_package.url().to_owned()],
        );
        let mut tags = Vec::with_capacity(count);
        for _ in 0..count {
            let ordinal = self.devices.len() + self.passive.len();
            let tag = DeviceTag::new(u32::try_from(ordinal).map_err(|_| RigError::ShapeMismatch)?);
            let member =
                SimDevice::open_behind(tag, Vec::new(), Vec::new(), lists.clone(), Vec::new())?;
            if let Some(sink) = &self.declarations {
                sink.declare_device(&member.secret_hex_for_declaration(), &member.pubkey_hex())?;
            }
            self.passive.push(member);
            tags.push(tag);
        }
        Ok(tags)
    }

    /// Every member [`Self::open_passive_members`] opened.
    #[must_use]
    pub fn passive_members(&self) -> &[SimDevice] {
        &self.passive
    }

    /// The passive member `tag` names.
    ///
    /// # Errors
    ///
    /// [`RigError::UnknownTarget`] if no passive member carries it.
    pub fn passive(&self, tag: DeviceTag) -> Result<&SimDevice, RigError> {
        self.passive
            .iter()
            .find(|member| member.tag == tag)
            .ok_or(RigError::UnknownTarget)
    }

    /// Pushes `circle` into the world's own table so every world-wide oracle
    /// grades it.
    ///
    /// The inverse of [`Self::build_extra_circle`]'s default, for a circle
    /// every device of the world holds and that is meant to keep working: S10's
    /// roster and the circle S28 invited its last device into. A scenario that
    /// builds a circle in order to break it (S13) must never adopt it, or a
    /// world-wide oracle would report a violation the arm induced. The circle
    /// was declared when it was built, so nothing is declared twice.
    pub fn adopt_circle(&mut self, circle: SimCircle) {
        self.circles.push(circle);
    }

    /// The largest session store any device of this world holds on disk right
    /// now. A raw count for the driver's ceiling, compared in process and
    /// never rendered.
    ///
    /// # Errors
    ///
    /// [`RigError::Core`] with [`Step::ReadSessionStoreSize`] if a store
    /// cannot be measured.
    pub fn session_store_bytes(&self) -> Result<u64, RigError> {
        self.devices
            .iter()
            .map(SimDevice::session_db_bytes)
            .try_fold(0, |largest, bytes| bytes.map(|bytes| largest.max(bytes)))
    }

    /// Applies everything the schedule has for `tick`, then folds what the
    /// devices received.
    ///
    /// # Errors
    ///
    /// [`RigError`] naming the op that could not be applied. A fault that
    /// silently did not fire would make every bound derived from it a fiction,
    /// so nothing here is best-effort.
    pub async fn tick(&mut self, tick: u64) -> Result<TickReport, RigError> {
        self.tick.store(tick, Ordering::Release);
        let firing: Vec<ScheduledOp> = self.schedule.firing_at(tick).copied().collect();
        let healing: Vec<ScheduledOp> = self.schedule.healing_at(tick).copied().collect();

        let mut report = TickReport {
            tick,
            applied: 0,
            healed: 0,
            delivered: 0,
            probe_requested: false,
            send_requested: None,
            read_requested: None,
        };

        for scheduled in firing {
            match scheduled.op {
                Op::Fault { relay, fault } => {
                    self.apply_fault(relay, None, fault).await?;
                    if matches!(fault, Fault::Up | Fault::Heal) {
                        self.record_rebind(tick, relay);
                    }
                }
                Op::DeviceFault {
                    relay,
                    device,
                    fault,
                } => {
                    self.apply_fault(relay, Some(device), fault).await?;
                    if matches!(fault, Fault::Up | Fault::Heal) {
                        self.record_rebind(tick, relay);
                    }
                }
                Op::Device { device, op } => self.apply_device_op(tick, device, op).await?,
                Op::Probe => report.probe_requested = true,
                Op::Send { device, circle } => report.send_requested = Some((device, circle)),
                Op::Read { device, circle } => report.read_requested = Some((device, circle)),
            }
            self.timeline.record(TimelineRecord::Applied {
                tick,
                op: scheduled.op,
            });
            report.applied += 1;
        }

        for scheduled in healing {
            let (relay, device) = match scheduled.op {
                Op::Fault { relay, .. } => (relay, None),
                Op::DeviceFault { relay, device, .. } => (relay, Some(device)),
                // Only a fault can be healed; a schedule that asked to heal a
                // restart is a generator bug, and silently ignoring it would
                // leave a bound derived from a heal that never happened.
                Op::Device { .. } | Op::Probe | Op::Send { .. } | Op::Read { .. } => {
                    return Err(RigError::Unhealable)
                }
            };
            self.apply_fault(relay, device, Fault::Heal).await?;
            self.record_rebind(tick, relay);
            self.timeline.record(TimelineRecord::Healed {
                tick,
                op: scheduled.op,
            });
            report.healed += 1;
        }

        report.delivered = self.drain_buses();
        Ok(report)
    }

    /// Folds every device's waiting bus events into its ledger and returns how
    /// many were folded.
    ///
    /// A tick does this itself. It is public because a bounded wait for a
    /// delivery has to drain before it can see one.
    pub fn drain_buses(&mut self) -> usize {
        // Two disjoint fields, borrowed separately: a device's drain needs the
        // circle table to attribute a delivery.
        let circles = &self.circles;
        self.devices
            .iter_mut()
            .map(|device| device.drain_bus(circles))
            .sum()
    }

    /// Applies `fault` to `relay`'s canonical endpoint, or to `device`'s own
    /// endpoint on it.
    async fn apply_fault(
        &mut self,
        relay: RelayTag,
        device: Option<DeviceTag>,
        fault: Fault,
    ) -> Result<(), RigError> {
        let plane = self.plane_mut(relay)?;
        match device {
            None => plane.apply(fault).await,
            Some(device) => plane.apply_for(device, fault).await,
        }
    }

    /// Records the rebind cost of a plane that just came back, when the plane
    /// measures one. Listens are bucketed (a count of the rig's own calls,
    /// bucketed anyway so the timeline carries one magnitude vocabulary).
    fn record_rebind(&self, tick: u64, relay: RelayTag) {
        let Some((attempts, wait)) = self
            .all_planes()
            .find(|plane| plane.tag() == relay)
            .and_then(RelayPlane::last_rebind)
        else {
            return;
        };
        let wait_ms = u64::try_from(wait.as_millis()).unwrap_or(u64::MAX);
        self.timeline.record(TimelineRecord::Rebound {
            tick,
            relay,
            attempts: sim_magnitude(attempts as usize),
            wait_ms,
        });
    }

    async fn apply_device_op(
        &mut self,
        tick: u64,
        device: DeviceTag,
        op: DeviceOp,
    ) -> Result<(), RigError> {
        let index = self
            .devices
            .iter()
            .position(|candidate| candidate.tag == device)
            .ok_or(RigError::UnknownTarget)?;
        match op {
            DeviceOp::Restart(kind) => {
                let report = kill_and_reopen(&mut self.devices[index], kind).await?;
                self.timeline.record(TimelineRecord::Restarted {
                    tick,
                    device,
                    kind,
                    release_ms: millis(report.release),
                    reopen_ms: millis(report.reopen),
                });
                if report.engine_restarted {
                    self.devices[index].take_in_replay().await?;
                }
            }
            DeviceOp::GoOffline => self.devices[index].go_offline().await?,
            DeviceOp::ComeOnline => {
                self.devices[index].come_online().await?;
                self.devices[index].take_in_replay().await?;
            }
            DeviceOp::StepPolicyOffset { secs } => self.devices[index].step_policy_offset(secs),
        }
        Ok(())
    }

    /// Publishes `events` from `device` and waits, bounded, for a relay plane
    /// to witness an `OK`.
    ///
    /// Each event goes to the planes its row admits, as production sends it:
    /// a key package and the key-package list to the device's key-package
    /// plane, the inbox list to its inbox plane. The rig's own traffic is then
    /// plane-legal by construction, and O7 grades it like the product's.
    /// Nothing a circle sends comes here: it leaves through the device's
    /// session alone (Security Rule 13).
    ///
    /// # Errors
    ///
    /// [`RigError::UnknownTarget`] for an event no row sends anywhere;
    /// [`RigError`] if the witness condition could not be read.
    pub async fn publish_witnessed(
        &self,
        device: DeviceTag,
        events: &[Event],
    ) -> Result<Option<Duration>, RigError> {
        publish_witnessed(self.device(device)?, events, |event| self.targets_of(event)).await
    }

    /// The planes `event`'s row sends it to.
    fn targets_of(&self, event: &Event) -> Result<Vec<&R>, RigError> {
        let account = |index: usize| {
            self.account
                .get(index)
                .or_else(|| self.account.first())
                .into_iter()
                .collect::<Vec<_>>()
        };
        let targets = match event.kind.as_u16() {
            30443 | 10002 => account(1),
            10050 => account(0),
            _ => Vec::new(),
        };
        if targets.is_empty() {
            return Err(RigError::UnknownTarget);
        }
        Ok(targets)
    }

    /// Moves every device's session clocks `by` forward, together: how an arm
    /// passes a wait of MDK's or of Haven's instead of sleeping through it. An
    /// arm that has stepped grades no location through a catch-up sweep, whose
    /// upper edge is the real clock.
    pub fn step_clocks(&self, by: Duration) {
        step_clocks(&self.devices, by);
        step_clocks(&self.passive, by);
    }

    /// Makes `change` on `device` through the app's own entry and records how
    /// it stands when the call returns.
    ///
    /// # Errors
    ///
    /// [`RigError::Core`] with [`Step::StageCommit`] when the product refused
    /// the change (nothing was staged).
    pub async fn change(&self, device: DeviceTag, change: Change<'_>) -> Result<Changed, RigError> {
        let sender = self.device(device)?;
        let manager = sender.manager()?;
        let group = change.group();
        let before: Vec<EventId> = recorded_changes(sender, group)
            .await?
            .iter()
            .chain(&self.carried_from(device))
            .map(|event| event.id)
            .collect();
        let guard = self.note_pending_staged();
        let started = tokio::time::Instant::now();
        let outcome = match change {
            Change::Relays { group, relays } => {
                // Before a byte is sent: the routing the rig asked for is the
                // ground truth from here, whatever the commit comes to (an
                // unresolved one is still sent there).
                self.note_routing_of(group, relays);
                manager.update_circle_relays_driven(group, relays).await
            }
            Change::Remove { group, members } => {
                manager.remove_members_driven(group, members).await
            }
            Change::Add { group, members } => manager.add_members_driven(group, members).await,
            Change::AdminHandoff { group, successor } => {
                manager.admin_handoff_driven(group, successor).await
            }
            Change::SelfDemote { group } => manager.self_demote_driven(group).await,
        }
        .map_err(|_| RigError::Core(Step::StageCommit))?;
        let elapsed = started.elapsed();
        drop(guard);
        let verdict = PublishVerdict::from(outcome.status);
        let staged = matches!(
            verdict,
            PublishVerdict::Confirmed | PublishVerdict::Unresolved | PublishVerdict::RolledBack
        );
        let (mut commit, mut welcomes) = (None, Vec::new());
        if staged {
            let fresh = |event: &Event| !before.contains(&event.id);
            let carried: Vec<Event> = self
                .carried_from(device)
                .into_iter()
                .filter(fresh)
                .collect();
            let routing = self.routing_id_of(group);
            commit = recorded_changes(sender, group)
                .await?
                .into_iter()
                .find(fresh)
                .or_else(|| {
                    carried
                        .iter()
                        .find(|event| {
                            DropClass::of(event) == Some(DropClass::Handshake)
                                && routing.as_deref().is_some_and(|h| routed_to(event, h))
                        })
                        .cloned()
                });
            welcomes = carried;
            welcomes.retain(|event| DropClass::of(event) == Some(DropClass::GiftWrap));
        }
        self.timeline.record(TimelineRecord::Published {
            tick: self.current_tick(),
            device,
            outcome: verdict.label(),
            witness_ms: (verdict == PublishVerdict::Confirmed).then(|| millis(elapsed)),
            events: sim_magnitude(usize::from(commit.is_some()) + welcomes.len()),
        });
        Ok(Changed {
            verdict,
            commit,
            welcomes,
        })
    }

    /// The drive the app in front makes on `device`: everything MDK owes —
    /// sends, advances, Welcomes, maintenance — that is due.
    ///
    /// # Errors
    ///
    /// [`RigError::Core`] with [`Step::ServeConvergence`] if the session
    /// hands out no hold.
    pub async fn resume(&self, device: DeviceTag) -> Result<ResumeOutcome, RigError> {
        let sender = self.device(device)?;
        let _guard = self.note_pending_staged();
        sender
            .manager()?
            .drive_foreground(sender.now_ms())
            .await
            .map(|drive| drive.resumed)
            .map_err(|_| RigError::Core(Step::ServeConvergence))
    }

    /// `device` leaves `group` as the user's press does. Returns where the
    /// leave stands and every handshake the device's endpoints carried during
    /// the call.
    ///
    /// # Errors
    ///
    /// [`RigError::Core`] with [`Step::StageCommit`] if the product refused
    /// the leave.
    pub async fn leave(
        &self,
        device: DeviceTag,
        group: &GroupId,
    ) -> Result<(LeaveStatus, Vec<Event>), RigError> {
        let leaver = self.device(device)?;
        self.leaving(
            device,
            leaver
                .manager()?
                .leave_circle_driven(group, leaver.now_ms()),
        )
        .await
    }

    /// Carries `device`'s leave of `group` on, as the app in front does.
    /// Returns what [`Self::leave`] does.
    ///
    /// # Errors
    ///
    /// [`RigError::Core`] with [`Step::StageCommit`] if the product refused
    /// it.
    pub async fn resume_leave(
        &self,
        device: DeviceTag,
        group: &GroupId,
    ) -> Result<(LeaveStatus, Vec<Event>), RigError> {
        let leaver = self.device(device)?;
        self.leaving(
            device,
            leaver
                .manager()?
                .resume_leave_driven(group, leaver.now_ms(), DriveHold::Foreground),
        )
        .await
    }

    async fn leaving(
        &self,
        device: DeviceTag,
        step: impl std::future::Future<Output = haven_core::circle::Result<LeaveOutcome>> + Send,
    ) -> Result<(LeaveStatus, Vec<Event>), RigError> {
        let before: Vec<EventId> = self
            .carried_from(device)
            .iter()
            .map(|event| event.id)
            .collect();
        let guard = self.note_pending_staged();
        let outcome = step.await.map_err(|_| RigError::Core(Step::StageCommit))?;
        drop(guard);
        let sent = self
            .carried_from(device)
            .into_iter()
            .filter(|event| {
                !before.contains(&event.id) && DropClass::of(event) == Some(DropClass::Handshake)
            })
            .collect();
        Ok((outcome.status, sent))
    }

    /// Seals `location` for `group` on `device` and sends it, as the app in
    /// front does in one call: what it sealed and what its relays answered, or
    /// what holds it.
    ///
    /// # Errors
    ///
    /// [`RigError::Core`] with [`Step::Publish`] when the send failed outright.
    pub async fn send_fix(
        &self,
        device: DeviceTag,
        group: &GroupId,
        location: &LocationMessage,
    ) -> Result<SealOutcome, RigError> {
        self.offer_fix(device, group, location)
            .await?
            .map_err(|_| RigError::Core(Step::Publish))
    }

    /// [`Self::send_fix`], with the product's refusal kept as its answer.
    ///
    /// # Errors
    ///
    /// [`RigError::SessionNotLive`] if `device` runs no session.
    pub(crate) async fn offer_fix(
        &self,
        device: DeviceTag,
        group: &GroupId,
        location: &LocationMessage,
    ) -> Result<haven_core::circle::Result<SealOutcome>, RigError> {
        let sender = self.device(device)?;
        let _guard = self.note_pending_staged();
        Ok(sender
            .manager()?
            .seal_location_driven(group, location, DriveMode::Full, sender.sends_epoch())
            .await)
    }

    /// [`Self::send_fix`], sealed again for as long as the circle is seen to
    /// hold input `device` fetched and has not taken in.
    ///
    /// A REQ's stored replay and what a foreground entry's NIP-77 pass fetched
    /// hold every seal for the circle (Security Rule 10,
    /// `SendHeld::StoredInput`), and a socket that comes back opens a new
    /// replay at any moment; the product's answer is to seal again once it is
    /// taken in. The engine gives the same deferral for reasons of its own — a
    /// convergence pass owed, an epoch not settled — and those are the
    /// device's answer, returned at once: nothing unread was seen while the
    /// call ran. A hold outliving `bound`, and every other answer, is the
    /// answer too.
    ///
    /// # Errors
    ///
    /// As [`Self::send_fix`], and [`RigError::SessionNotLive`] if `device`
    /// runs no engine.
    pub async fn send_fix_unheld(
        &self,
        device: DeviceTag,
        group: &GroupId,
        location: &LocationMessage,
        bound: Duration,
    ) -> Result<SealOutcome, RigError> {
        self.offer_fix_unheld(device, group, location, bound)
            .await?
            .map_err(|_| RigError::Core(Step::Publish))
    }

    /// [`Self::send_fix_unheld`], with the product's refusal kept as its
    /// answer: what an oracle grades, where a [`RigError`] would say the world
    /// proved nothing.
    ///
    /// # Errors
    ///
    /// [`RigError::SessionNotLive`] if `device` runs no session or engine.
    pub async fn offer_fix_unheld(
        &self,
        device: DeviceTag,
        group: &GroupId,
        location: &LocationMessage,
        bound: Duration,
    ) -> Result<haven_core::circle::Result<SealOutcome>, RigError> {
        let sender = self.device(device)?;
        let deadline = tokio::time::Instant::now() + bound;
        let left = || deadline.saturating_duration_since(tokio::time::Instant::now());
        offer_until(deadline, || async {
            sender.entry_pass_ended(left()).await?;
            let (sent, unread_seen) = sender
                .watching_unread_input(group, self.offer_fix(device, group, location))
                .await?;
            let sent = sent?;
            let held = matches!(
                sent,
                Ok(SealOutcome {
                    seal: LocationSeal::Deferred(SendHeld::StoredInput),
                    ..
                })
            );
            let again = held && unread_seen && sender.unread_input_taken_in(group, left()).await?;
            Ok((sent, again))
        })
        .await
    }

    /// Hands `event` to `device` as the app's foreground poll does: taken in,
    /// the circle advanced, and whatever that staged recorded and sent.
    ///
    /// # Errors
    ///
    /// [`RigError::Core`] with [`Step::ServeConvergence`] if the ingest erred
    /// with nothing collected.
    pub async fn ingest(
        &self,
        device: DeviceTag,
        event: &Event,
    ) -> Result<Vec<LocationMessageResult>, RigError> {
        let _guard = self.note_pending_staged();
        self.device(device)?
            .manager()?
            .ingest_staging_for_test(event)
            .await
            .map_err(|_| RigError::Core(Step::ServeConvergence))
    }

    /// Whether every commit, Welcome, location and key package the world's
    /// planes carried came through a device's own or alias endpoint.
    ///
    /// The canonical endpoint is what storage names, and every device dials
    /// its own instead: a send that reached a plane there met none of the
    /// faults an arm armed on its device, and the arm proved nothing.
    #[must_use]
    pub fn sends_met_their_devices_endpoints(&self) -> bool {
        self.all_planes()
            .filter_map(RelayPlane::plane_ledger)
            .all(|ledger| {
                ledger
                    .sent_of(EndpointId::Canonical, &[445, 1059, 30443])
                    .is_empty()
            })
    }

    /// The last tick this world reached.
    #[must_use]
    pub fn current_tick(&self) -> u64 {
        self.tick.load(Ordering::Acquire)
    }

    /// Counts one call that may stage a commit until the returned guard is
    /// dropped. Every entry of the world's own does this itself; an arm that
    /// calls a device's manager directly must hold one, or the world will call
    /// itself quiescent in the middle of it.
    #[must_use]
    pub fn note_pending_staged(&self) -> PendingGuard {
        PendingGuard::staged(&self.outstanding)
    }

    /// Calls of the rig's that may stage a commit and have not returned.
    #[must_use]
    pub fn outstanding_pending_refs(&self) -> usize {
        self.outstanding.load(Ordering::Acquire)
    }

    /// Everything comparable about the world right now.
    ///
    /// # Errors
    ///
    /// [`RigError::Core`] naming the read that failed.
    pub async fn fingerprint(&self) -> Result<WorldFingerprint, RigError> {
        let mut devices = Vec::with_capacity(self.devices.len());
        for device in &self.devices {
            let manager = device.manager()?;
            let mut circles = Vec::with_capacity(self.circles.len());
            for circle in &self.circles {
                let group = circle.mls_group_id();
                // The engine's own stream key, so the two reads are of the rows
                // the processor writes rather than of a key nothing is stored
                // under.
                let stream = group_cursor_stream(circle.group_id_hex());
                let cursor_ms = manager
                    .read_sync_cursor(&stream)
                    .map_err(|_| RigError::Core(Step::ReadCursor))?;
                let backfill_floor = manager
                    .read_backfill_floor(&stream)
                    .map_err(|_| RigError::Core(Step::ReadCursor))?;
                circles.push(CircleFingerprint {
                    circle: circle.tag,
                    epoch_delta: device.epoch(group)?.saturating_sub(circle.origin_epoch()),
                    gated: device.gated(group)?,
                    roster: RosterDigest::of(&device.roster(group)?),
                    progress: ProgressDigest::of(cursor_ms, backfill_floor),
                });
            }
            let health = device.engine()?.relay_health().await;
            devices.push(DeviceFingerprint {
                device: device.tag,
                offline: device.offline,
                subscriptions_live: health.subscriptions_live,
                in_flight_publishes: device.engine()?.in_flight_publishes(),
                deliveries: device.ledger().total(),
                circles,
            });
        }
        Ok(WorldFingerprint {
            devices,
            outstanding_pending_refs: self.outstanding_pending_refs(),
        })
    }

    /// Stops every engine, drops every handle, and waits — bounded — for every
    /// session to be released.
    ///
    /// # Errors
    ///
    /// [`RigError::StopTimedOut`] or [`RigError::SessionStillLive`]: a world
    /// that cannot be torn down has leaked a handle, and the next world over
    /// the same store would be a Rule-14 violation. [`RigError::ShapeMismatch`]
    /// once the world is down if a device named more addresses no plane serves
    /// than it held endpoints for: some of them were one relay to it.
    pub async fn teardown(mut self) -> Result<(), RigError> {
        let overflowed = self.devices.iter().any(SimDevice::aliases_overflowed);
        for device in &mut self.devices {
            if let Some(core) = device.take_engine() {
                let outcome = core.stop().await;
                drop(core);
                if outcome == StopOutcome::TimedOut {
                    return Err(RigError::StopTimedOut);
                }
            }
            drop(device.take_manager());
        }
        for member in &mut self.passive {
            drop(member.take_manager());
        }
        for device in self.devices.iter().chain(&self.passive) {
            let db = device.session_db_path();
            poll_until(TEARDOWN_RELEASE_BOUND, TEARDOWN_POLL, || async {
                is_session_live(&db)
                    .map(|live| !live)
                    .map_err(|_| RigError::Core(Step::ReadSessionLiveness))
            })
            .await?
            .ok_or(RigError::SessionStillLive)?;
        }
        // After the release, so a world that outgrew its alias endpoints is
        // still torn down whole.
        if overflowed {
            return Err(RigError::ShapeMismatch);
        }
        Ok(())
    }

    /// Captured lines from THIS world since sequence `from`.
    ///
    /// The filter is the world's, not the drain's: `cargo test` runs worlds
    /// concurrently in one process, and a scenario graded on another
    /// scenario's lines is worse than one graded on none.
    #[must_use]
    pub fn drain_logs(&self, from: u64) -> Vec<CapturedLine> {
        self.logs
            .drain_since(from)
            .into_iter()
            .filter(|line| line.world == self.id)
            .collect()
    }

    /// This world's handle.
    #[must_use]
    pub const fn id(&self) -> WorldId {
        self.id
    }

    /// When the world was built. Only ever rendered as an offset.
    #[must_use]
    pub const fn origin(&self) -> WallNow {
        self.origin
    }

    /// Every device.
    #[must_use]
    pub fn devices(&self) -> &[SimDevice] {
        &self.devices
    }

    /// Every device, mutably.
    pub fn devices_mut(&mut self) -> &mut [SimDevice] {
        &mut self.devices
    }

    /// One device.
    ///
    /// # Errors
    ///
    /// [`RigError::UnknownTarget`] if the world has no such device.
    pub fn device(&self, tag: DeviceTag) -> Result<&SimDevice, RigError> {
        self.devices
            .iter()
            .find(|device| device.tag == tag)
            .ok_or(RigError::UnknownTarget)
    }

    /// One device, mutably.
    ///
    /// # Errors
    ///
    /// [`RigError::UnknownTarget`] if the world has no such device.
    pub fn device_mut(&mut self, tag: DeviceTag) -> Result<&mut SimDevice, RigError> {
        self.devices
            .iter_mut()
            .find(|device| device.tag == tag)
            .ok_or(RigError::UnknownTarget)
    }

    /// Every circle.
    #[must_use]
    pub fn circles(&self) -> &[SimCircle] {
        &self.circles
    }

    /// One circle.
    ///
    /// # Errors
    ///
    /// [`RigError::UnknownTarget`] if the world has no such circle.
    pub fn circle(&self, tag: CircleTag) -> Result<&SimCircle, RigError> {
        self.circles
            .iter()
            .find(|circle| circle.tag == tag)
            .ok_or(RigError::UnknownTarget)
    }

    /// Every relay plane.
    #[must_use]
    pub fn relays(&self) -> &[R] {
        &self.relays
    }

    /// Every relay plane, mutably.
    pub fn relays_mut(&mut self) -> &mut [R] {
        &mut self.relays
    }

    /// The account planes: every device's inbox on the first, its key
    /// package on the second when there are two.
    #[must_use]
    pub fn account_relays(&self) -> &[R] {
        &self.account
    }

    /// The profile planes.
    #[must_use]
    pub fn profile_relays(&self) -> &[R] {
        &self.profile
    }

    /// Every plane of every role, location first, then account, then profile:
    /// the order their tags were minted in.
    pub fn all_planes(&self) -> impl Iterator<Item = &R> {
        self.relays.iter().chain(&self.account).chain(&self.profile)
    }

    /// Every plane of every role, mutably, in [`Self::all_planes`]'s order.
    pub fn all_planes_mut(&mut self) -> impl Iterator<Item = &mut R> {
        self.relays
            .iter_mut()
            .chain(&mut self.account)
            .chain(&mut self.profile)
    }

    /// The plane `tag` names, whatever its role.
    ///
    /// # Errors
    ///
    /// [`RigError::UnknownTarget`] if the world has no such plane.
    pub fn plane_mut(&mut self, tag: RelayTag) -> Result<&mut R, RigError> {
        self.all_planes_mut()
            .find(|plane| plane.tag() == tag)
            .ok_or(RigError::UnknownTarget)
    }

    /// How many planes a device's engine holds once started: the circles'
    /// location planes and its inbox plane — what `relay_health().connected`
    /// counts for a world whose routings name nothing else.
    #[must_use]
    pub const fn engine_planes(&self) -> usize {
        self.relays.len() + 1
    }

    /// The tags of the planes a device's engine holds: the location planes
    /// and the inbox plane.
    #[must_use]
    pub fn engine_plane_tags(&self) -> Vec<RelayTag> {
        self.relays
            .iter()
            .chain(self.account.first())
            .map(RelayPlane::tag)
            .collect()
    }

    /// Records that circle `h` now routes over `relays`, as the rig decided
    /// it: every relay the change adds joins at this instant, every one it
    /// drops leaves at it.
    ///
    /// Called where the rig decides a routing — a relay change at staging,
    /// and an arm that commits a routing component itself (S24).
    pub fn note_routing(&self, h: &str, relays: &[String]) {
        let at = plane_instant();
        let mut routing = self.routing_log();
        for span in routing.iter_mut() {
            if span.h == h && span.removed.is_none() && !relays.contains(&span.relay) {
                span.removed = Some(at);
            }
        }
        for relay in relays {
            if !routing
                .iter()
                .any(|span| span.h == h && span.removed.is_none() && span.relay == *relay)
            {
                routing.push(RoutingSpan {
                    h: h.to_owned(),
                    relay: relay.clone(),
                    added: at,
                    removed: None,
                });
            }
        }
    }

    /// [`Self::note_routing`] for the circle `group` names, adopted or not:
    /// what an arm that stages a relay change through the product's staging
    /// call itself calls first, before a byte of it is sent.
    pub fn note_routing_of(&self, group: &GroupId, relays: &[String]) {
        if let Some(h) = self.routing_id_of(group) {
            self.note_routing(&h, relays);
        }
    }

    /// Every routing the rig decided, in the order it decided them.
    #[must_use]
    pub fn routing_history(&self) -> Vec<RoutingSpan> {
        self.routing_log().clone()
    }

    /// The relays circle `h` routes over now, as the rig last decided.
    #[must_use]
    pub fn routing_current(&self, h: &str) -> Vec<String> {
        self.routing_log()
            .iter()
            .filter(|span| span.h == h && span.removed.is_none())
            .map(|span| span.relay.clone())
            .collect()
    }

    fn routing_log(&self) -> std::sync::MutexGuard<'_, Vec<RoutingSpan>> {
        self.routing.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Declares the profile plane driven, so O7 requires it to have carried a
    /// profile publish and a profile lookup.
    pub fn exercise_profile(&self) {
        self.profile_exercised.store(true, Ordering::Release);
    }

    /// Whether an arm declared the profile plane driven.
    #[must_use]
    pub fn profile_exercised(&self) -> bool {
        self.profile_exercised.load(Ordering::Acquire)
    }

    /// Every handshake and gift wrap `device`'s own endpoints carried to a
    /// plane of any role, plane by plane in [`Self::all_planes`]'s order, each
    /// plane's in arrival order.
    fn carried_from(&self, device: DeviceTag) -> Vec<Event> {
        self.all_planes()
            .filter_map(RelayPlane::plane_ledger)
            .flat_map(|ledger| ledger.carried_from(device))
            .collect()
    }

    /// The routing id the rig built `group` with, whether or not the world
    /// adopted the circle.
    fn routing_id_of(&self, group: &GroupId) -> Option<String> {
        self.routing_ids
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .find(|(built, _)| built == group)
            .map(|(_, h)| h.clone())
    }

    /// The relay URLs devices dial. Never rendered.
    #[must_use]
    pub fn relay_urls(&self) -> Vec<String> {
        self.relays
            .iter()
            .map(|relay| relay.url().to_string())
            .collect()
    }

    /// The schedule this world is running.
    #[must_use]
    pub const fn schedule(&self) -> &Schedule {
        &self.schedule
    }

    /// The timeline this world records to.
    #[must_use]
    pub const fn timeline(&self) -> &T {
        &self.timeline
    }
}

/// The spans of a routing the rig staged at `at` over `relays`.
fn spans<'a>(h: &'a str, relays: &'a [String], at: u64) -> impl Iterator<Item = RoutingSpan> + 'a {
    relays.iter().map(move |relay| RoutingSpan {
        h: h.to_owned(),
        relay: relay.clone(),
        added: at,
        removed: None,
    })
}

/// Declares one circle's two ids and its name.
fn declare_one(sink: &dyn DeclareSink, circle: &SimCircle) -> Result<(), RigError> {
    sink.declare_circle(
        &hex::encode(circle.mls_group_id().as_slice()),
        circle.group_id_hex(),
        circle.name(),
    )
}

/// Milliseconds, saturating: a duration is a measurement, and a measurement
/// that overflowed its rendering is better clamped than wrapped.
fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

/// The next world ordinal for this process.
fn next_world_ordinal() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Makes `offer` for as long as its answer says to make it again, and never
/// once `deadline` has passed: the last answer stands.
async fn offer_until<O, F, Fut>(deadline: tokio::time::Instant, mut offer: F) -> Result<O, RigError>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<(O, bool), RigError>>,
{
    loop {
        let (answer, again) = offer().await?;
        if !again || tokio::time::Instant::now() >= deadline {
            return Ok(answer);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nemesis::types::{DeviceOp, ScheduledOp};
    use crate::rig::doubles::{test_planes, RecordingTimeline, StubDrain, TestRelay};
    use crate::rig::plane::CapturedLine;
    use crate::rig::KillKind;
    use haven_core::relay::fanout::LocationPublish;
    use tokio::time::{Instant, MissedTickBehavior};

    type TestWorld = SimWorld<TestRelay, RecordingTimeline, StubDrain>;

    /// Two devices, one circle, one relay: the smallest world in which a peer
    /// can receive what another peer sent, which is the smallest world that
    /// proves anything.
    const fn smallest_shape() -> WorldShape {
        WorldShape {
            members: 2,
            circles: 1,
            relays: 1,
            account_relays: 1,
            profile_relays: 0,
        }
    }

    /// A hold that flaps is found ended at every look, so each answer asks for
    /// another offer: the deadline bounds them, and no later answer stands for
    /// the one it cut off.
    #[tokio::test]
    async fn an_offer_held_again_and_again_ends_at_its_deadline() {
        let mut offers = 0_u32;
        let answer = offer_until(Instant::now(), || {
            offers += 1;
            let nth = offers;
            async move { Ok((nth, nth < 3)) }
        })
        .await;
        assert_eq!(answer.ok(), Some(1));
    }

    async fn build_world(schedule: Schedule) -> TestWorld {
        SimWorld::build(
            &smallest_shape(),
            schedule,
            test_planes(&smallest_shape()).await,
            RecordingTimeline::default(),
            StubDrain::default(),
        )
        .await
        .unwrap_or_else(|failure| panic!("world builds: {failure}"))
    }

    /// How long one location may take to reach a peer over a fresh world:
    /// the subscribe ladder plus an undisturbed round trip, from the bounds
    /// table rather than a number the test remembers.
    fn one_delivery_bound() -> Duration {
        crate::oracle::bounds::subscribe_ladder()
            + crate::oracle::bounds::round_trip(crate::oracle::Recovery::Undisturbed)
    }

    /// `device` seals one location for `group` and its relay takes it.
    async fn send_acknowledged(
        world: &TestWorld,
        device: DeviceTag,
        group: &GroupId,
        location: &LocationMessage,
    ) {
        let sent = world
            .send_fix_unheld(device, group, location, one_delivery_bound())
            .await
            .expect("the send is made");
        assert!(
            matches!(
                sent.seal,
                LocationSeal::Sealed {
                    publish: LocationPublish::Accepted,
                    ..
                }
            ),
            "the relay acknowledged the location to its publisher"
        );
    }

    /// A bounded wait that needs `&mut world`, which `poll_until` cannot
    /// express: a future returned from an `FnMut` closure cannot hold a
    /// mutable borrow of the closure's environment.
    async fn drain_until(
        world: &mut TestWorld,
        bound: Duration,
        mut satisfied: impl FnMut(&TestWorld) -> bool,
    ) -> bool {
        let started = Instant::now();
        let mut ticker = tokio::time::interval(Duration::from_millis(20));
        ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            world.drain_buses();
            if satisfied(world) {
                return true;
            }
            if started.elapsed() >= bound {
                return false;
            }
            ticker.tick().await;
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_built_world_carries_a_peers_location_over_its_own_relay() {
        let mut world = build_world(Schedule::new(Vec::new())).await;
        let alice = DeviceTag::new(0);
        let bob = DeviceTag::new(1);
        let circle_tag = world.circles()[0].tag;
        let group = world.circles()[0].mls_group_id().clone();

        // A world whose two members disagree about the epoch or the roster is
        // not a world; it is two devices that both happen to exist.
        let built = world.fingerprint().await.expect("fingerprint");
        assert_eq!(
            built.devices[0].circles[0].epoch_delta,
            built.devices[1].circles[0].epoch_delta
        );
        assert_eq!(
            built.devices[0].circles[0].roster,
            built.devices[1].circles[0].roster
        );
        assert!(!built.devices[0].circles[0].gated);
        assert_eq!(built.outstanding_pending_refs, 0);

        send_acknowledged(&world, alice, &group, &LocationMessage::new(40.12, -74.34)).await;

        assert!(
            drain_until(&mut world, one_delivery_bound(), |world| {
                world
                    .device(bob)
                    .is_ok_and(|device| device.ledger().locations() >= 1)
            })
            .await,
            "bob's engine never delivered alice's location"
        );
        let bobs = world.device(bob).expect("bob");
        assert_eq!(bobs.ledger().deliveries_for(circle_tag), 1);
        assert_eq!(
            bobs.ledger().lagged(),
            0,
            "a lagged bus means the ledger under-counts and cannot be graded on"
        );

        world
            .teardown()
            .await
            .expect("teardown releases every session");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_delivery_moves_the_fingerprint_even_though_no_epoch_or_roster_did() {
        // The stored-page shape, at its smallest: one event crosses, the
        // engines apply it, and nothing about the GROUP changes. A fingerprint
        // that only watched epochs, rosters and gating rows would call this
        // world unchanged across the whole replay and let a stability window
        // declare it settled in the middle of one.
        let mut world = build_world(Schedule::new(Vec::new())).await;
        let alice = DeviceTag::new(0);
        let bob = DeviceTag::new(1);
        let group = world.circles()[0].mls_group_id().clone();
        let before = world.fingerprint().await.expect("fingerprint");

        send_acknowledged(&world, alice, &group, &LocationMessage::new(51.5, -0.12)).await;
        assert!(
            drain_until(&mut world, one_delivery_bound(), |world| {
                world
                    .device(bob)
                    .is_ok_and(|device| device.ledger().locations() >= 1)
            })
            .await,
            "bob's engine never delivered alice's location"
        );

        let after = world.fingerprint().await.expect("fingerprint");
        assert_eq!(
            before.devices[1].circles[0].epoch_delta, after.devices[1].circles[0].epoch_delta,
            "an application message advances no epoch, which is what makes this test the case \
             it is about"
        );
        assert_eq!(
            before.devices[1].circles[0].roster, after.devices[1].circles[0].roster,
            "and it changes no roster"
        );
        assert_ne!(
            before.devices[1], after.devices[1],
            "the receiving device's fingerprint did not move for a delivery it applied"
        );
        assert_ne!(before, after, "and neither did the world's");

        world.teardown().await.expect("teardown");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_tick_applies_a_fault_heals_it_and_records_both() {
        let schedule = Schedule::new(vec![
            ScheduledOp {
                tick: 1,
                op: Op::Fault {
                    relay: RelayTag::new(0),
                    fault: Fault::SwallowOk,
                },
                heal_at: Some(2),
            },
            ScheduledOp {
                tick: 3,
                op: Op::Probe,
                heal_at: None,
            },
        ]);
        let mut world = build_world(schedule).await;

        let first = world.tick(1).await.expect("tick 1");
        assert_eq!(first.applied, 1);
        assert_eq!(first.healed, 0);
        assert!(!first.probe_requested);
        assert_eq!(world.relays()[0].applied(), vec![Fault::SwallowOk]);

        let second = world.tick(2).await.expect("tick 2");
        assert_eq!(second.applied, 0);
        assert_eq!(second.healed, 1);
        assert_eq!(
            world.relays()[0].applied(),
            vec![Fault::SwallowOk, Fault::Heal]
        );

        let third = world.tick(3).await.expect("tick 3");
        assert!(
            third.probe_requested,
            "the world surfaces the probe; the scenario runs it"
        );

        let records = world.timeline().records();
        assert!(
            records
                .iter()
                .filter(|record| matches!(record, TimelineRecord::Scheduled { .. }))
                .count()
                == 2,
            "the materialised schedule is the timeline's first records"
        );
        assert!(records
            .iter()
            .any(|record| matches!(record, TimelineRecord::Applied { .. })));
        assert!(records
            .iter()
            .any(|record| matches!(record, TimelineRecord::Healed { .. })));

        world.teardown().await.expect("teardown");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_published_record_carries_the_worlds_tick_and_only_a_witness_it_measured() {
        let mut world = build_world(Schedule::new(Vec::new())).await;
        let alice = DeviceTag::new(0);
        let group = world.circles()[0].mls_group_id().clone();

        world.tick(5).await.expect("tick 5");
        // A port nothing listens on: the double gives a device no alias
        // endpoint, so the address is dialled as written. The move itself is
        // acknowledged by the relay the circle leaves.
        let nowhere = ["ws://127.0.0.1:1".to_owned()];
        let changed = world
            .change(
                alice,
                Change::Relays {
                    group: &group,
                    relays: &nowhere,
                },
            )
            .await
            .expect("the device makes the change");
        // Its commit is read where a plane recorded it, and the double records
        // nothing: the scenario library's own tests hold that half.
        assert!(
            changed.verdict == PublishVerdict::Confirmed,
            "an acknowledged relay update is confirmed"
        );

        // The circle's one relay now answers nobody, so there is no
        // acknowledgement to measure and the record carries no witness.
        world.tick(7).await.expect("tick 7");
        let admin = world.device(alice).expect("alice").keys.public_key();
        let unheard = world
            .change(
                alice,
                Change::AdminHandoff {
                    group: &group,
                    successor: &admin,
                },
            )
            .await
            .expect("the device answers the second change");
        assert!(
            unheard.verdict == PublishVerdict::Unresolved,
            "a change no relay acknowledged is left open ({})",
            unheard.verdict.label()
        );

        let published: Vec<(u64, Option<u64>)> = world
            .timeline()
            .records()
            .into_iter()
            .filter_map(|record| match record {
                TimelineRecord::Published {
                    tick, witness_ms, ..
                } => Some((tick, witness_ms)),
                _ => None,
            })
            .collect();
        assert_eq!(
            published.iter().map(|(tick, _)| *tick).collect::<Vec<_>>(),
            vec![5, 7],
            "a publish is recorded at the tick the world was at, not at zero"
        );
        assert!(
            published[0].1.is_some(),
            "a confirmed publish measured how long the ack took to be witnessed"
        );
        assert!(
            published[1].1.is_none(),
            "a change no relay acknowledged has no witness latency"
        );
        let json = serde_json::to_string(&TimelineRecord::Published {
            tick: 7,
            device: alice,
            outcome: PublishVerdict::RolledBack.label(),
            witness_ms: None,
            events: sim_magnitude(1),
        })
        .expect("a record serialises");
        assert!(
            !json.contains("witness_ms"),
            "an absent measurement is absent, never a zero somebody reads as one: {json}"
        );

        world.teardown().await.expect("teardown");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_heal_scheduled_against_something_that_is_not_a_fault_is_refused() {
        let schedule = Schedule::new(vec![ScheduledOp {
            tick: 1,
            op: Op::Device {
                device: DeviceTag::new(1),
                op: DeviceOp::GoOffline,
            },
            heal_at: Some(1),
        }]);
        let mut world = build_world(schedule).await;
        assert_eq!(world.tick(1).await, Err(RigError::Unhealable));
        world.teardown().await.expect("teardown");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_scheduled_op_against_an_absent_target_is_refused() {
        let schedule = Schedule::new(vec![ScheduledOp {
            tick: 1,
            op: Op::Fault {
                relay: RelayTag::new(9),
                fault: Fault::SwallowOk,
            },
            heal_at: None,
        }]);
        let mut world = build_world(schedule).await;
        assert_eq!(world.tick(1).await, Err(RigError::UnknownTarget));
        world.teardown().await.expect("teardown");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_scheduled_restart_keeps_the_circle_and_records_its_latencies() {
        let bob = DeviceTag::new(1);
        let schedule = Schedule::new(vec![
            ScheduledOp {
                tick: 1,
                op: Op::Device {
                    device: bob,
                    op: DeviceOp::Restart(KillKind::Soft),
                },
                heal_at: None,
            },
            ScheduledOp {
                tick: 2,
                op: Op::Device {
                    device: bob,
                    op: DeviceOp::StepPolicyOffset { secs: 288 },
                },
                heal_at: None,
            },
        ]);
        let mut world = build_world(schedule).await;
        let before = world.fingerprint().await.expect("fingerprint");

        world.tick(1).await.expect("tick 1");

        // The store survived: same epoch, same roster, same gating, read
        // back through a manager that was dropped and reopened. The catch-up
        // POSITION is deliberately not in this comparison — a restart
        // re-anchors, so a moved cursor is the restart working rather than the
        // store failing.
        let after = world.fingerprint().await.expect("fingerprint");
        let (was, now) = (&before.devices[1].circles[0], &after.devices[1].circles[0]);
        assert_eq!(was.epoch_delta, now.epoch_delta);
        assert_eq!(was.roster, now.roster);
        assert_eq!(was.gated, now.gated);
        assert!(world.device(bob).expect("bob").engine().is_ok());

        world.tick(2).await.expect("tick 2");
        assert_eq!(world.device(bob).expect("bob").policy_offset_secs, 288);

        let restarted = world
            .timeline()
            .records()
            .into_iter()
            .find_map(|record| match record {
                TimelineRecord::Restarted {
                    device, release_ms, ..
                } if device == bob => Some(release_ms),
                _ => None,
            });
        assert!(
            restarted.is_some(),
            "a restart's release latency is the Rule-14 measurement and must be recorded"
        );

        world.teardown().await.expect("teardown");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_paused_device_reports_itself_offline_and_resumes() {
        let bob = DeviceTag::new(1);
        let schedule = Schedule::new(vec![
            ScheduledOp {
                tick: 1,
                op: Op::Device {
                    device: bob,
                    op: DeviceOp::GoOffline,
                },
                heal_at: None,
            },
            ScheduledOp {
                tick: 2,
                op: Op::Device {
                    device: bob,
                    op: DeviceOp::ComeOnline,
                },
                heal_at: None,
            },
        ]);
        let mut world = build_world(schedule).await;

        world.tick(1).await.expect("tick 1");
        assert!(world.device(bob).expect("bob").offline);
        assert!(world
            .device(bob)
            .expect("bob")
            .engine()
            .expect("engine")
            .is_paused());
        assert!(world.fingerprint().await.expect("fingerprint").devices[1].offline);

        world.tick(2).await.expect("tick 2");
        assert!(!world.device(bob).expect("bob").offline);
        assert!(!world
            .device(bob)
            .expect("bob")
            .engine()
            .expect("engine")
            .is_paused());

        world.teardown().await.expect("teardown");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_world_reads_only_its_own_captured_lines() {
        let drain = StubDrain::default();
        // The same drain, kept on this side of the move: the lines are planted
        // AFTER the world exists, so both ids are known and neither assertion
        // can pass by matching nothing.
        let planter = drain.clone();
        let world = SimWorld::build(
            &smallest_shape(),
            Schedule::new(Vec::new()),
            test_planes(&smallest_shape()).await,
            RecordingTimeline::default(),
            drain,
        )
        .await
        .unwrap_or_else(|failure| panic!("world builds: {failure}"));

        planter.push(CapturedLine {
            seq: 1,
            world: world.id(),
            level: log::Level::Info,
            target: "haven_core".to_string(),
            text: "this world's".to_string(),
        });
        planter.push(CapturedLine {
            seq: 2,
            world: WorldId::new(world.id().ordinal().wrapping_add(1_000)),
            level: log::Level::Info,
            target: "haven_core".to_string(),
            text: "another world's".to_string(),
        });

        let lines = world.drain_logs(0);
        assert_eq!(
            lines.len(),
            1,
            "a scenario graded on another world's lines is worse than one graded on none"
        );
        assert_eq!(lines[0].world, world.id());
        assert_eq!(lines[0].text, "this world's");
        assert!(
            world.drain_logs(2).is_empty(),
            "the sequence cursor is honoured"
        );

        world.teardown().await.expect("teardown");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn an_outstanding_pending_ref_is_counted_until_it_is_resolved() {
        let world = build_world(Schedule::new(Vec::new())).await;
        assert_eq!(world.outstanding_pending_refs(), 0);
        {
            let _staged = world.note_pending_staged();
            assert_eq!(
                world.outstanding_pending_refs(),
                1,
                "a staged commit the rig has not resolved is exactly what quiescence must not ignore"
            );
        }
        assert_eq!(world.outstanding_pending_refs(), 0);
        world.teardown().await.expect("teardown");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn an_extra_circle_stays_out_of_the_world_until_it_is_adopted() {
        // S13's shape: a circle built to be broken stays out of the table, so
        // no world-wide oracle grades the damage the arm did on purpose. S10's
        // shape is the inverse, and the same seam serves both.
        let mut world = build_world(Schedule::new(Vec::new())).await;
        let declared = world.circles().len();
        let extra = world
            .build_extra_circle()
            .await
            .expect("an extra circle builds");
        let tag = extra.tag;
        assert_eq!(
            world.circles().len(),
            declared,
            "a circle an arm builds is not the world's until the arm says so"
        );
        assert!(world.circle(tag).is_err());

        world.adopt_circle(extra);
        assert_eq!(world.circles().len(), declared + 1);
        assert!(
            world.circle(tag).is_ok(),
            "an adopted circle is one the world's own table answers for"
        );
        let fingerprint = world.fingerprint().await.expect("fingerprint");
        assert!(
            fingerprint
                .devices
                .iter()
                .all(|device| device.circles.iter().any(|circle| circle.circle == tag)),
            "and every world-wide read now covers it"
        );
        world.teardown().await.expect("teardown");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_scheduled_device_fault_is_applied_to_that_device_and_healed_on_it() {
        let alice = DeviceTag::new(0);
        let schedule = Schedule::new(vec![ScheduledOp {
            tick: 1,
            op: Op::DeviceFault {
                relay: RelayTag::new(0),
                device: alice,
                fault: Fault::SwallowOk,
            },
            heal_at: Some(2),
        }]);
        let mut world = build_world(schedule).await;
        let first = world.tick(1).await.expect("tick 1");
        assert_eq!(first.applied, 1);
        // The double has one endpoint, so a device-aimed fault reaches the
        // plane's own `apply`; what this pins is the world's dispatch and
        // the heal finding its way back to the same target.
        assert_eq!(world.relays()[0].applied(), vec![Fault::SwallowOk]);
        let second = world.tick(2).await.expect("tick 2");
        assert_eq!(second.healed, 1);
        assert_eq!(
            world.relays()[0].applied(),
            vec![Fault::SwallowOk, Fault::Heal]
        );
        assert!(world.timeline().records().iter().any(|record| matches!(
            record,
            TimelineRecord::Healed {
                op: Op::DeviceFault { device, .. },
                ..
            } if *device == alice
        )));
        world.teardown().await.expect("teardown");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_worlds_session_store_is_measured_as_its_largest_device() {
        let world = build_world(Schedule::new(Vec::new())).await;
        let largest = world
            .session_store_bytes()
            .expect("every store is measurable");
        let per_device: Vec<u64> = world
            .devices()
            .iter()
            .map(|device| device.session_db_bytes().expect("measurable"))
            .collect();
        assert!(largest > 0);
        assert_eq!(
            Some(largest),
            per_device.iter().copied().max(),
            "the guard reads the worst device, not the sum: the ceiling is per store"
        );
        assert_eq!(
            SessionStoreUse::of(largest),
            SessionStoreUse::UnderQuarter,
            "a fresh two-member world sits far under the ceiling, or the pin is stale"
        );
        world.teardown().await.expect("teardown");
    }

    #[test]
    fn the_session_store_ceiling_is_read_in_quarters_and_only_the_breach_is_a_verdict() {
        let ceiling = SESSION_STORE_CEILING_BYTES;
        assert_eq!(SessionStoreUse::of(0), SessionStoreUse::UnderQuarter);
        assert_eq!(
            SessionStoreUse::of(ceiling / 4),
            SessionStoreUse::UnderQuarter
        );
        assert_eq!(
            SessionStoreUse::of(ceiling / 4 + 1),
            SessionStoreUse::UnderHalf
        );
        assert_eq!(SessionStoreUse::of(ceiling / 2), SessionStoreUse::UnderHalf);
        assert_eq!(
            SessionStoreUse::of(ceiling / 2 + 1),
            SessionStoreUse::UnderCeiling
        );
        assert_eq!(SessionStoreUse::of(ceiling), SessionStoreUse::UnderCeiling);
        assert_eq!(
            SessionStoreUse::of(ceiling + 1),
            SessionStoreUse::OverCeiling,
            "one byte over the declared ceiling is the guard firing"
        );
        for within in [
            SessionStoreUse::UnderQuarter,
            SessionStoreUse::UnderHalf,
            SessionStoreUse::UnderCeiling,
        ] {
            assert_eq!(within.rc(), Rc::Clean);
        }
        assert_eq!(
            SessionStoreUse::OverCeiling.rc(),
            Rc::Unusable,
            "the sim hit its own guard: rc 3, never a finding about the subject"
        );
        // Rendered as a quarter and never as a count: the label is one of four
        // literals, and none of them is a digit.
        for usage in [
            SessionStoreUse::UnderQuarter,
            SessionStoreUse::UnderHalf,
            SessionStoreUse::UnderCeiling,
            SessionStoreUse::OverCeiling,
        ] {
            assert!(!usage.label().chars().any(|c| c.is_ascii_digit()));
            assert!(!format!("{usage:?}").chars().any(|c| c.is_ascii_digit()));
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_world_shape_the_planes_do_not_match_is_refused() {
        let built = |shape: WorldShape| async move {
            SimWorld::build(
                &shape,
                Schedule::new(Vec::new()),
                test_planes(&smallest_shape()).await,
                RecordingTimeline::default(),
                StubDrain::default(),
            )
            .await
        };
        let mut wider = smallest_shape();
        wider.relays = 2;
        assert!(matches!(built(wider).await, Err(RigError::ShapeMismatch)));
        let mut more_accounts = smallest_shape();
        more_accounts.account_relays = 2;
        assert!(matches!(
            built(more_accounts).await,
            Err(RigError::ShapeMismatch)
        ));
        let mut no_account = smallest_shape();
        no_account.account_relays = 0;
        assert!(
            matches!(built(no_account).await, Err(RigError::ShapeMismatch)),
            "a world whose inbox would ride a circle's relay is not built"
        );
    }

    #[test]
    fn the_process_opt_in_installs_once_and_reports_the_first_verdict() {
        install_process_globals().expect("the loopback opt-in installs");
        install_process_globals().expect("a second caller is told the first verdict");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_discovery_plane_is_a_loopback_port_that_refuses_every_dial() {
        install_process_globals().expect("the process globals install");
        let discovery = haven_core::relay::discovery_relays();
        let [only] = discovery.as_slice() else {
            panic!("a soak process has exactly one discovery relay");
        };
        let addr = only
            .strip_prefix("ws://127.0.0.1:")
            .expect("a loopback ws address, never a public indexer");
        let refused = tokio::net::TcpStream::connect(format!("127.0.0.1:{addr}")).await;
        assert!(
            refused.is_err(),
            "a dial to the discovery plane is refused, so nothing is ever sent there"
        );
        assert!(
            tokio::net::TcpListener::bind(format!("127.0.0.1:{addr}"))
                .await
                .is_err(),
            "and the port is held, so no relay plane can come to answer on it"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_devices_inbox_and_its_circles_never_share_a_plane() {
        let mut shape = smallest_shape();
        shape.account_relays = 2;
        let world = SimWorld::build(
            &shape,
            Schedule::new(Vec::new()),
            test_planes(&shape).await,
            RecordingTimeline::default(),
            StubDrain::default(),
        )
        .await
        .unwrap_or_else(|failure| panic!("world builds: {failure}"));
        let inbox = world.account_relays()[0].url().to_owned();
        let key_package = world.account_relays()[1].url().to_owned();
        for device in world.devices() {
            assert!(
                device.inbox_relays().iter().all(|inbox| device
                    .specs()
                    .iter()
                    .all(|spec| !spec.relays.contains(inbox))),
                "the engine's inbox REQ and its circles' REQs never ride one relay"
            );
            assert_eq!(device.stored_inbox(), std::slice::from_ref(&inbox));
            assert_eq!(
                device.stored_key_package(),
                std::slice::from_ref(&key_package),
                "with two account planes the lists are told apart"
            );
            assert!(world
                .relay_urls()
                .iter()
                .all(|url| *url != inbox && *url != key_package));
        }
        assert_eq!(world.engine_planes(), world.relays().len() + 1);
        world.teardown().await.expect("teardown");
    }

    #[test]
    fn a_roster_digest_separates_the_three_verdicts_and_renders_none_of_them() {
        let converged = RosterDigest::of(&Roster::Converged {
            members: vec!["aa".repeat(32), "bb".repeat(32)],
            removed: false,
        });
        let reordered = RosterDigest::of(&Roster::Converged {
            members: vec!["bb".repeat(32), "aa".repeat(32)],
            removed: false,
        });
        let removed = RosterDigest::of(&Roster::Converged {
            members: vec!["aa".repeat(32), "bb".repeat(32)],
            removed: true,
        });
        assert_eq!(converged, reordered, "roster order is not roster identity");
        assert_ne!(converged, removed);
        assert_ne!(
            RosterDigest::of(&Roster::InFlight),
            RosterDigest::of(&Roster::Absent),
            "an in-flight commit and an absent group are different states"
        );

        let rendered = format!("{converged:?}");
        assert!(rendered.contains("RosterDigest"), "{rendered}");
        assert!(!rendered.contains("aa"), "{rendered}");
    }

    #[test]
    fn a_fingerprint_renders_magnitudes_as_buckets_and_epochs_as_deltas() {
        let fingerprint = WorldFingerprint {
            devices: vec![DeviceFingerprint {
                device: DeviceTag::new(0),
                offline: false,
                subscriptions_live: 7,
                in_flight_publishes: 3,
                deliveries: 11,
                circles: vec![CircleFingerprint {
                    circle: CircleTag::new(0),
                    epoch_delta: 2,
                    gated: false,
                    roster: RosterDigest::of(&Roster::Absent),
                    progress: ProgressDigest::of(Some(1_764_500_000_000), Some(1_764_499_000)),
                }],
            }],
            outstanding_pending_refs: 6,
        };
        let rendered = format!("{fingerprint:?}");
        assert!(rendered.contains("simdev#0"), "{rendered}");
        assert!(
            rendered.contains("epoch_delta: 2"),
            "a delta names no epoch"
        );
        assert!(!rendered.contains(": 7"), "{rendered}");
        assert!(!rendered.contains(": 6"), "{rendered}");
        assert!(!rendered.contains(": 11"), "{rendered}");
        assert!(rendered.contains("5+"), "{rendered}");
        assert!(
            !rendered.contains("1764"),
            "a cursor is an absolute instant: {rendered}"
        );
    }

    #[test]
    fn a_progress_digest_separates_every_position_and_renders_none_of_them() {
        let seeded = ProgressDigest::of(Some(1_764_500_000_000), None);
        assert_ne!(
            seeded,
            ProgressDigest::of(Some(1_764_500_000_001), None),
            "a cursor that moved by one millisecond is a world that moved"
        );
        assert_ne!(
            seeded,
            ProgressDigest::of(Some(1_764_500_000_000), Some(0)),
            "a backfill floor the chase persisted is a world that moved"
        );
        assert_ne!(
            ProgressDigest::of(None, None),
            ProgressDigest::of(Some(0), None),
            "an unseeded cursor is not a cursor at zero"
        );
        let rendered = format!("{seeded:?}");
        assert!(rendered.contains("ProgressDigest"), "{rendered}");
        assert!(!rendered.contains("1764"), "{rendered}");
    }

    #[test]
    fn a_tick_report_buckets_what_the_world_did() {
        let rendered = format!(
            "{:?}",
            TickReport {
                tick: 7,
                applied: 3,
                healed: 1,
                delivered: 9,
                probe_requested: true,
                send_requested: Some((DeviceTag::new(1), CircleTag::new(2))),
                read_requested: Some((DeviceTag::new(3), CircleTag::new(0))),
            }
        );
        assert!(rendered.contains("2-4"), "{rendered}");
        assert!(rendered.contains("5+"), "{rendered}");
        assert!(!rendered.contains(" 9"), "{rendered}");
        assert!(
            rendered.contains("tick: 7"),
            "a tick is a delta, not an instant"
        );
        assert!(
            rendered.contains("simdev#1") && rendered.contains("simcircle#2"),
            "a send is named by the rig's own handles: {rendered}"
        );
        assert!(
            rendered.contains("simdev#3") && rendered.contains("simcircle#0"),
            "a read is named by the rig's own handles: {rendered}"
        );
    }
}
