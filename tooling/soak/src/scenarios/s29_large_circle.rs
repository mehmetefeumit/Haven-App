//! **S29** — a circle grown to a large roster.
//!
//! Every world is five members at most, so no other arm meets a ratchet tree
//! wider than that. This scenario founds a circle over the world's devices and
//! has its admin invite one member at a time through the product's driver
//! (`Publishing::add_members`) until the roster is [`LARGE_ROSTER`], one
//! device paused across every Add:
//!
//! * each Add is confirmed, its Welcome is held by the invitee's inbox relay,
//!   the invitee joins through it, and every online device takes the Add in
//!   before the next is made — the Welcome carries the whole tree, so the last
//!   one is the largest a circle of this size sends;
//! * every Welcome and every commit fits under [`RELAY_EVENT_CAP`], the
//!   hermetic strfry's `maxEventSize` (`tooling/e2e/strfry.conf`), the cap a
//!   real relay refuses an oversized event at (S22 grades that refusal). The
//!   NIP-44 plaintext ceiling (`haven-core/tests/nip44_plaintext_ceiling.rs`)
//!   is crossed by no Welcome that reaches a relay at all: a wrap past it is
//!   refused on the client and the Add's Welcome is never published;
//! * the paused device resumes from its cursor over the whole backlog of Adds
//!   and holds the admin's epoch and roster;
//! * the circle is adopted, so the closing round grades it with O1, O2 and O6
//!   over the world's devices, the resumed one sending first.
//!
//! # The members beyond the world
//!
//! [`SimWorld::open_passive_members`](crate::rig::SimWorld::open_passive_members):
//! keys and a store each, no engine. Each takes its Welcome as the app does —
//! processed and accepted — from the plane's own store, and then does nothing
//! more, as an invitee who never opens the app again does: it makes no
//! post-join self-update and takes no later commit in, which costs the circle
//! nothing and leaves every tree the admin sends as wide as a busy one.

use std::time::Duration;

use haven_core::circle::MemberKeyPackage;
use haven_core::nostr::mls::types::{ConvergedRoster, GroupId};
use nostr::{Event, Filter, JsonUtil as _, Kind};

use crate::oracle::vacuity::{Canaries, ExpectationFloor, Observed};
use crate::oracle::{bounds, Invariant, Reach, Recovery};
use crate::rig::{
    Change, DeviceTag, LogDrain, PublishVerdict, RigError, SimCircle, Step, TimelineSink,
};
use crate::scenarios::{
    await_condition, closing_pairs, grade_round, round, Absence, Arm, ArmOutcome, Scenario,
    ScenarioReport, ScenarioWorld, WithheldAcks, NO_GATING_ROWS,
};

/// The roster the circle is grown to.
pub const LARGE_ROSTER: usize = ROSTER as usize;

/// [`LARGE_ROSTER`] in the width an arm's round count is kept in.
const ROSTER: u32 = 50;

/// The product's cap on a Welcome, which the hermetic strfry's
/// `maxEventSize` (`tooling/e2e/strfry.conf`) follows, in bytes of JSON.
pub use haven_core::relay::RELAY_EVENT_CAP;

/// The arm this scenario offers.
pub const ARMS: [Arm; 1] = [Arm {
    label: "large-roster",
    recovery: Recovery::Undisturbed,
    // Per Add, its Welcome reaching the inbox and every online device taking
    // it in, in the narrowest world, which makes the most Adds; then the
    // paused device's catch-up and the closing round: one round trip each.
    probe_rounds: 2 * MOST_ADDS + 2,
    // The paused device reopens its REQs when it resumes.
    resubscribes: true,
    absence: Absence::None,
    withheld_acks: WithheldAcks::None,
    floor: ExpectationFloor {
        // The absence is the fault; nothing is done to a relay.
        faults_applied: 0,
        // One commit per Add, in the widest world a profile builds.
        epochs_crossed: (LARGE_ROSTER - FLOOR_WORLD) as u64,
        deliveries_observed: 1,
        canaries_caught: 4,
    },
}];

/// The widest world a profile builds (`weekly`'s): a narrower one makes more
/// Adds, so the floor written for this one holds every profile to it.
const FLOOR_WORLD: usize = 5;

/// The Adds the narrowest world the arm runs in makes — an admin, one device
/// to pause and one to keep online — so the price paid for this many holds
/// every wider world too.
const MOST_ADDS: u32 = ROSTER - 3;

/// Runs the arm.
///
/// # Errors
///
/// [`RigError::UnknownTarget`] if the label is not this scenario's,
/// [`RigError::ShapeMismatch`] in a world of fewer than three devices (an
/// admin, one to pause, one to keep online) or wider than [`LARGE_ROSTER`],
/// otherwise [`RigError`] naming the step that failed.
pub(crate) async fn run<T: TimelineSink, L: LogDrain>(
    world: &mut ScenarioWorld<T, L>,
    arm: &Arm,
    tick: Duration,
) -> Result<ArmOutcome, RigError> {
    if arm.label != ARMS[0].label {
        return Err(RigError::UnknownTarget);
    }
    large_roster(world, tick, LARGE_ROSTER).await
}

/// The arm grown to nothing past the world's own roster: no Add is made, no
/// epoch is crossed and the floor is unmet. `tests/oracles.rs` requires rc 3.
///
/// # Errors
///
/// As [`run`].
pub async fn ungrown_control<T: TimelineSink, L: LogDrain>(
    world: &mut ScenarioWorld<T, L>,
    tick: Duration,
) -> Result<ScenarioReport, RigError> {
    let started = tokio::time::Instant::now();
    let roster = world.devices().len();
    let mut outcome = large_roster(world, tick, roster).await?;
    outcome.graded.push((
        Invariant::RelayPlaneContainment,
        crate::oracle::planes::plane_containment(world)?,
    ));
    Ok(Scenario::LargeCircle.report(world, &ARMS[0], outcome, started))
}

async fn large_roster<T: TimelineSink, L: LogDrain>(
    world: &mut ScenarioWorld<T, L>,
    tick: Duration,
    roster: usize,
) -> Result<ArmOutcome, RigError> {
    let tags: Vec<DeviceTag> = world.devices().iter().map(|device| device.tag).collect();
    let (&[admin, away, _, ..], true) = (tags.as_slice(), tags.len() <= roster) else {
        return Err(RigError::ShapeMismatch);
    };
    let circle = world.build_extra_circle().await?;
    for &member in circle.members() {
        let spec = circle.spec_for(member, world.relays());
        world.device_mut(member)?.subscribe_circle(spec).await?;
    }
    let group = circle.mls_group_id().clone();
    let invitees = world.open_passive_members(roster - tags.len())?;
    let mut canaries = Canaries::new();

    world.device_mut(away)?.go_offline().await?;
    let online: Vec<DeviceTag> = tags.iter().copied().filter(|tag| *tag != away).collect();
    let mut sizes = Sizes::default();
    let mut joined = 0_usize;
    let mut kept_level = true;
    for &invitee in &invitees {
        let changed = invite(world, admin, &group, invitee).await?;
        let Some(commit) = changed.commit else {
            break;
        };
        if changed.verdict != PublishVerdict::Confirmed {
            break;
        }
        // The hand-over: the full drive that settles the confirmed Add sends
        // its Welcome, unless the admin's live plane already has.
        let _ = world.resume(admin).await?;
        let Some(welcome) = welcome_for(world, invitee).await? else {
            break;
        };
        sizes.note(&commit, &welcome);
        if !join(world, invitee, &group, &welcome).await? {
            break;
        }
        joined += 1;
        // One Add at a time, as an admin inviting people does: a live device
        // handed a burst of chained commits trails it by about a second a
        // commit (measured), which is a property of the burst, not of the
        // roster this arm measures.
        if !level_with(
            world,
            admin,
            &online,
            &group,
            bounds::round_trip(Recovery::Undisturbed),
        )
        .await?
        {
            kept_level = false;
            break;
        }
    }
    // 1. Every Add confirmed, every invitee in through its Welcome, and the
    //    admin's roster as wide as the circle was grown to.
    canaries
        .check(joined == invitees.len() && roster_of(world, admin, &group).await?.len() == roster);
    // 2. Nothing it sent is past the cap a relay would refuse it at.
    canaries.check(sizes.within(RELAY_EVENT_CAP));
    // 3. Every online device took every Add in before the next was made.
    canaries.check(kept_level && joined > 0);

    // 4. The paused device resumes from its cursor onto the grown roster.
    world.device_mut(away)?.come_online().await?;
    world.device(away)?.take_in_replay().await?;
    let caught_up = level_with(
        world,
        admin,
        &[away],
        &group,
        bounds::round_trip(Recovery::Undisturbed) + bounds::subscribe_ladder(),
    )
    .await?;
    canaries.check(
        caught_up
            && roster_of(world, away, &group).await? == roster_of(world, admin, &group).await?,
    );

    close(world, circle, away, tick, canaries).await
}

/// The Add of `invitee`, through `admin`'s driver.
async fn invite<T: TimelineSink, L: LogDrain>(
    world: &ScenarioWorld<T, L>,
    admin: DeviceTag,
    group: &GroupId,
    invitee: DeviceTag,
) -> Result<crate::rig::Changed, RigError> {
    let member = world.passive(invitee)?;
    let members = [MemberKeyPackage {
        key_package_event: member.mint_key_package().await?,
        inbox_relays: member.stored_inbox().to_vec(),
        nip65_relays: Vec::new(),
        nip65_write_relays: Vec::new(),
    }];
    world
        .change(
            admin,
            Change::Add {
                group,
                members: &members,
            },
        )
        .await
}

/// The one gift wrap for `invitee` the inbox plane every Welcome is routed
/// to holds, within one round trip.
async fn welcome_for<T: TimelineSink, L: LogDrain>(
    world: &ScenarioWorld<T, L>,
    invitee: DeviceTag,
) -> Result<Option<Event>, RigError> {
    let inbox = world
        .account_relays()
        .first()
        .ok_or(RigError::ShapeMismatch)?;
    let filter = Filter::new()
        .kind(Kind::GiftWrap)
        .pubkey(world.passive(invitee)?.keys.public_key());
    await_condition(bounds::round_trip(Recovery::Undisturbed), || async {
        Ok(!inbox.stored_page(filter.clone()).await?.is_empty())
    })
    .await?;
    Ok(match inbox.stored_page(filter).await?.as_slice() {
        [wrap] => Some(wrap.clone()),
        _ => None,
    })
}

/// Whether `invitee` processed and accepted `welcome` into `group`.
async fn join<T: TimelineSink, L: LogDrain>(
    world: &ScenarioWorld<T, L>,
    invitee: DeviceTag,
    group: &GroupId,
    welcome: &Event,
) -> Result<bool, RigError> {
    let member = world.passive(invitee)?;
    let manager = member.manager()?;
    if manager
        .process_gift_wrapped_invitation(&member.keys, welcome)
        .await
        .is_err()
    {
        return Ok(false);
    }
    let joined = manager
        .accept_invitation(&welcome.id)
        .await
        .map_err(|_| RigError::Core(Step::AcceptInvitation))?;
    Ok(joined.circle.mls_group_id == *group)
}

/// Whether every device of `devices` holds `admin`'s epoch of `group` within
/// `bound`.
async fn level_with<T: TimelineSink, L: LogDrain>(
    world: &ScenarioWorld<T, L>,
    admin: DeviceTag,
    devices: &[DeviceTag],
    group: &GroupId,
    bound: Duration,
) -> Result<bool, RigError> {
    let target = epoch_of(world, admin, group).await?;
    await_condition(bound, || async {
        for &device in devices {
            if epoch_of(world, device, group).await? != target {
                return Ok(false);
            }
        }
        Ok(true)
    })
    .await
}

/// The circle adopted, and the closing round over every world circle, `lead`
/// sending first and every chain pair both ways.
async fn close<T: TimelineSink, L: LogDrain>(
    world: &mut ScenarioWorld<T, L>,
    circle: SimCircle,
    lead: DeviceTag,
    tick: Duration,
    canaries: Canaries,
) -> Result<ArmOutcome, RigError> {
    world.adopt_circle(circle);
    let pairs = closing_pairs(world, lead);
    let closing = round(
        1,
        Reach::These(&pairs),
        Recovery::Undisturbed,
        tick,
        NO_GATING_ROWS,
        &[],
        &[],
    );
    let graded = grade_round(
        world,
        &closing,
        &[
            Invariant::Quiescence,
            Invariant::LocationRoundTrip,
            Invariant::SendPathLiveness,
        ],
    )
    .await?;
    world.drain_buses();
    let observed = Observed::measure(world, canaries).await?;
    Ok(ArmOutcome {
        graded,
        observed,
        tick,
    })
}

/// The largest commit and Welcome an arm's Adds sent, in the bytes of their
/// JSON. Held, never rendered: an exact size is a magnitude of the run.
#[derive(Default)]
struct Sizes {
    commit: usize,
    welcome: usize,
}

impl Sizes {
    fn note(&mut self, commit: &Event, welcome: &Event) {
        self.commit = self.commit.max(commit.as_json().len());
        self.welcome = self.welcome.max(welcome.as_json().len());
    }

    /// Whether anything was noted, and all of it fits under `cap`.
    const fn within(&self, cap: usize) -> bool {
        self.welcome > 0 && self.commit <= cap && self.welcome <= cap
    }
}

async fn epoch_of<T: TimelineSink, L: LogDrain>(
    world: &ScenarioWorld<T, L>,
    device: DeviceTag,
    group: &GroupId,
) -> Result<u64, RigError> {
    world
        .device(device)?
        .manager()?
        .group_epoch(group)
        .await
        .map_err(|_| RigError::Core(Step::ReadEpoch))
}

/// `device`'s converged roster, sorted; empty when it holds none.
async fn roster_of<T: TimelineSink, L: LogDrain>(
    world: &ScenarioWorld<T, L>,
    device: DeviceTag,
    group: &GroupId,
) -> Result<Vec<String>, RigError> {
    let ConvergedRoster::Converged {
        mut member_pubkeys_hex,
        ..
    } = world
        .device(device)?
        .session()?
        .converged_member_pubkeys(group)
        .await
        .map_err(|_| RigError::Core(Step::ReadRoster))?
    else {
        return Ok(Vec::new());
    };
    member_pubkeys_hex.sort();
    Ok(member_pubkeys_hex)
}

#[cfg(test)]
mod tests {
    use super::{FLOOR_WORLD, LARGE_ROSTER, RELAY_EVENT_CAP};
    use crate::profiles::{ProfileName, ProfileSpec};

    #[test]
    fn the_cap_is_the_hermetic_strfrys_own() {
        let conf = include_str!("../../../e2e/strfry.conf");
        let declared = conf
            .lines()
            .find_map(|line| line.trim().strip_prefix("maxEventSize"))
            .and_then(|rest| rest.trim().strip_prefix('='))
            .and_then(|value| value.trim().parse::<usize>().ok());
        assert_eq!(
            declared,
            Some(RELAY_EVENT_CAP),
            "tooling/e2e/strfry.conf's maxEventSize must be the product's \
             haven_core::relay::RELAY_EVENT_CAP, the cap an invite is refused at"
        );
    }

    #[test]
    fn no_profile_builds_a_world_the_floor_does_not_hold() {
        for name in ProfileName::ALL {
            let spec = ProfileSpec::embedded(name).expect("an embedded profile");
            assert!(
                spec.world.members <= FLOOR_WORLD && FLOOR_WORLD < LARGE_ROSTER,
                "a world wider than the floor's would make fewer Adds than the floor counts"
            );
        }
    }
}
