//! **S28** — a member is invited into a circle that already exists.
//!
//! Every circle a world builds is FOUNDED with its whole roster, so every other
//! Welcome the rig delivers is a founding one. This scenario founds a circle
//! over every device but the last and has its admin invite the last one through
//! the product's driver (`Publishing::add_members`, the app's invite since
//! W9n), under three faults:
//!
//! * `invite-commit-unacknowledged` — every location plane stores the Add and
//!   swallows its `OK`. Nothing is applied on the admin, and no Welcome is sent
//!   while the commit is pending: an invite keeps its Welcome in its commit's
//!   record until the drive that settles the CONFIRMED commit hands it over
//!   (`haven-core/SECURITY.md`, **Welcomes**). Healed, the same bytes are
//!   confirmed and the joiner then gets in.
//! * `invite-across-an-offline-member` — an existing member is paused across
//!   the Add and the join, then resumes from its cursor onto the new roster.
//! * `invite-welcome-refused` — the commit lands, and the joiner's inbox relay
//!   refuses the Welcome from the admin's endpoint (`OK false invalid:`, a cap
//!   one byte under the smallest gift wrap the plane already holds). The
//!   Welcome stays owed and asks for the drive its relay is next due at; healed,
//!   that drive delivers it — the driver's pacing clock stepped over the wait
//!   the drive itself names, never waited out.
//!
//! In each the joiner takes its Welcome the app's way — its own live inbox
//! plane hands the gift wrap up and it is accepted — and the circle is then
//! adopted into the world's table, so the closing round grades it with every
//! world-wide oracle, the joiner exchanging locations with every member both
//! ways.
//!
//! # The joiner's post-join self-update
//!
//! Made at once, as the build makes every founding joiner's
//! (`rig::circle::settle_post_join`), so the closing round never meets it.

use std::time::Duration;

use haven_core::circle::MemberKeyPackage;
use haven_core::nostr::mls::types::{ConvergedRoster, GroupId};
use nostr::{EventId, Filter, JsonUtil as _, Kind};

use crate::nemesis::types::{ByteCap, Fault};
use crate::oracle::vacuity::{ExpectationFloor, Observed};
use crate::oracle::{bounds, Invariant, Reach, Recovery};
use crate::relay::OVERSIZE_PREFIX;
use crate::rig::{
    Change, Changed, DeviceTag, LogDrain, PacingClock, PublishVerdict, RelayPlane, RelayTag,
    RigError, SimCircle, Step, TimelineSink,
};
use crate::scenarios::s27_gated_inbox_welcome::joined_live;
use crate::scenarios::{
    await_condition, closing_pairs, drive_until_settled, grade_round, pending_record, round,
    Absence, Arm, ArmOutcome, Scenario, ScenarioReport, ScenarioWorld, WithheldAcks,
    NO_GATING_ROWS,
};

/// The arms this scenario offers.
pub const ARMS: [Arm; 3] = [
    Arm {
        label: "invite-commit-unacknowledged",
        recovery: Recovery::Undisturbed,
        // The joiner's Welcome, every member reaching its epoch, and the
        // closing round: one round trip each.
        probe_rounds: 3,
        resubscribes: false,
        absence: Absence::None,
        // The one drive whose acknowledgement is swallowed.
        withheld_acks: WithheldAcks::FanoutDrives(1),
        floor: ExpectationFloor {
            faults_applied: 1,
            epochs_crossed: 1,
            deliveries_observed: 1,
            canaries_caught: 5,
        },
    },
    Arm {
        label: "invite-across-an-offline-member",
        recovery: Recovery::Undisturbed,
        // As the first arm's three, and the absent member's catch-up.
        probe_rounds: 4,
        // The paused member re-opens its REQs when it resumes.
        resubscribes: true,
        absence: Absence::None,
        withheld_acks: WithheldAcks::None,
        floor: ExpectationFloor {
            // The absence is the fault; nothing is done to a relay.
            faults_applied: 0,
            epochs_crossed: 1,
            deliveries_observed: 1,
            canaries_caught: 3,
        },
    },
    Arm {
        label: "invite-welcome-refused",
        recovery: Recovery::Undisturbed,
        probe_rounds: 3,
        resubscribes: false,
        absence: Absence::None,
        // The refused Welcome, priced on the commit ladder as S22's are.
        withheld_acks: WithheldAcks::Fixed(1),
        floor: ExpectationFloor {
            faults_applied: 1,
            epochs_crossed: 1,
            deliveries_observed: 1,
            canaries_caught: 4,
        },
    },
];

/// How many paced drives the healed pending Add gets, S18's reason: the first
/// may find its relay not yet due again, the clock is stepped past the wait it
/// names, and the next sends it; the third is the margin for one more
/// unanswered re-send.
const SETTLE_DRIVES: usize = 3;

/// Whether the unacknowledged-invite arm's location planes swallow the Add's
/// `OK`; its control delivers it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Acks {
    Swallowed,
    Delivered,
}

/// Runs one arm.
///
/// # Errors
///
/// [`RigError::UnknownTarget`] if the label is not one this scenario offers,
/// [`RigError::ShapeMismatch`] in a world of fewer than three devices (a
/// circle of two and a joiner), otherwise [`RigError`] naming the step that
/// failed.
pub(crate) async fn run<T: TimelineSink, L: LogDrain>(
    world: &mut ScenarioWorld<T, L>,
    arm: &Arm,
    tick: Duration,
) -> Result<ArmOutcome, RigError> {
    match arm.label {
        "invite-commit-unacknowledged" => unacknowledged(world, tick, Acks::Swallowed).await,
        "invite-across-an-offline-member" => offline_member(world, tick).await,
        "invite-welcome-refused" => welcome_refused(world, tick).await,
        _ => Err(RigError::UnknownTarget),
    }
}

/// The unacknowledged-invite arm with every acknowledgement delivered.
///
/// The Add is confirmed in its own call and its Welcome handed over at once,
/// so the pending commit, the gap and the withheld Welcome never arise and
/// the floor is unmet. `tests/oracles.rs` requires rc 3.
///
/// # Errors
///
/// As [`run`].
pub async fn acked_control<T: TimelineSink, L: LogDrain>(
    world: &mut ScenarioWorld<T, L>,
    tick: Duration,
) -> Result<ScenarioReport, RigError> {
    let started = tokio::time::Instant::now();
    let mut outcome = unacknowledged(world, tick, Acks::Delivered).await?;
    outcome.graded.push((
        Invariant::RelayPlaneContainment,
        crate::oracle::planes::plane_containment(world)?,
    ));
    Ok(Scenario::InviteIntoLiveCircle.report(world, &ARMS[0], outcome, started))
}

/// The admin, the joiner, and a circle over every device but the joiner,
/// each member's running engine subscribed to it as the app subscribes a
/// circle it just created or joined.
async fn stage<T: TimelineSink, L: LogDrain>(
    world: &mut ScenarioWorld<T, L>,
) -> Result<(DeviceTag, DeviceTag, SimCircle), RigError> {
    let tags: Vec<DeviceTag> = world.devices().iter().map(|device| device.tag).collect();
    let (&[admin, _, ..], Some(&joiner)) = (tags.as_slice(), tags.last()) else {
        return Err(RigError::ShapeMismatch);
    };
    let circle = world.build_extra_circle_among(tags.len() - 1).await?;
    for &member in circle.members() {
        let spec = circle.spec_for(member, world.relays());
        world.device_mut(member)?.subscribe_circle(spec).await?;
    }
    Ok((admin, joiner, circle))
}

/// `joiner`'s key package and inbox, as an invite names them.
async fn member_of<T: TimelineSink, L: LogDrain>(
    world: &ScenarioWorld<T, L>,
    joiner: DeviceTag,
) -> Result<MemberKeyPackage, RigError> {
    let joining = world.device(joiner)?;
    Ok(MemberKeyPackage {
        key_package_event: joining.mint_key_package().await?,
        inbox_relays: joining.stored_inbox().to_vec(),
        nip65_relays: Vec::new(),
        nip65_write_relays: Vec::new(),
    })
}

/// The Add, through `admin`'s driver on `clock`.
async fn invite<T: TimelineSink, L: LogDrain>(
    world: &ScenarioWorld<T, L>,
    admin: DeviceTag,
    group: &GroupId,
    joiner: DeviceTag,
    clock: &PacingClock,
) -> Result<Changed, RigError> {
    let members = [member_of(world, joiner).await?];
    world
        .change_on(
            admin,
            Change::Add {
                group,
                members: &members,
            },
            clock,
        )
        .await
}

/// A swallowed acknowledgement holds the Add pending, applies nothing and
/// sends no Welcome; healed, the same bytes are confirmed and the joiner gets
/// in.
async fn unacknowledged<T: TimelineSink, L: LogDrain>(
    world: &mut ScenarioWorld<T, L>,
    tick: Duration,
    acks: Acks,
) -> Result<ArmOutcome, RigError> {
    let (admin, joiner, circle) = stage(world).await?;
    let group = circle.mls_group_id().clone();
    let before = epoch_of(world, admin, &group).await?;
    let wraps_before = wraps_for(world, joiner).await?;
    let mut canaries = 0_usize;

    if acks == Acks::Swallowed {
        on_location_planes(world, Fault::SwallowOk).await?;
    }
    let clock = PacingClock::default();
    let changed = invite(world, admin, &group, joiner, &clock).await?;
    let commit = changed.commit.ok_or(RigError::Core(Step::StageCommit))?;
    // 1. Pending under its record, and nothing applied on the admin.
    if changed.verdict == PublishVerdict::Unresolved
        && pending_record(world.device(admin)?, &group)
            .await?
            .is_some()
        && epoch_of(world, admin, &group).await? == before
    {
        canaries += 1;
    }
    // 2. The gap: a relay HOLDS the commit, and the admin was never told so.
    if stored_but_unacked(world, &commit.id).await? {
        canaries += 1;
    }
    // 3. No Welcome left the device for a commit no acknowledgement confirmed:
    //    the driver handed none over, and no plane holds a new one for the
    //    joiner.
    if changed.welcomes.is_empty() && wraps_for(world, joiner).await? == wraps_before {
        canaries += 1;
    }

    if acks == Acks::Swallowed {
        on_location_planes(world, Fault::Heal).await?;
    }
    let settled = drive_until_settled(world, admin, &group, &clock, SETTLE_DRIVES).await?;
    // 4. Healed, the same bytes are acknowledged and the Add confirmed.
    if settled
        && epoch_of(world, admin, &group).await? > before
        && world
            .relays()
            .iter()
            .any(|plane| plane.witnessed_ok(&commit.id))
    {
        canaries += 1;
    }
    // 5. …and only then is the Welcome sent: the joiner's own live inbox
    //    plane hands it up and the joiner joins.
    if joined_live(world, joiner, &group).await? {
        canaries += 1;
    }

    close(world, circle, joiner, &[], tick, canaries).await
}

/// A member paused across the Add and the join resumes onto the new roster.
async fn offline_member<T: TimelineSink, L: LogDrain>(
    world: &mut ScenarioWorld<T, L>,
    tick: Duration,
) -> Result<ArmOutcome, RigError> {
    let (admin, joiner, circle) = stage(world).await?;
    let away = circle
        .members()
        .iter()
        .copied()
        .find(|tag| *tag != admin)
        .ok_or(RigError::ShapeMismatch)?;
    let group = circle.mls_group_id().clone();
    let before = epoch_of(world, admin, &group).await?;
    let mut canaries = 0_usize;

    world.device_mut(away)?.go_offline().await?;
    let changed = invite(world, admin, &group, joiner, &PacingClock::default()).await?;
    if changed.verdict != PublishVerdict::Confirmed {
        // Nothing merged: the absent member is behind nothing.
        return Err(RigError::PublishNeverAcked);
    }
    // 1. The joiner got in while the member was away, and the member is still
    //    where the circle was before the Add.
    if joined_live(world, joiner, &group).await?
        && epoch_of(world, away, &group).await? == before
        && epoch_of(world, admin, &group).await? > before
    {
        canaries += 1;
    }

    world.device_mut(away)?.come_online().await?;
    world.device(away)?.take_in_replay().await?;
    // 2. Resumed from its cursor, it reaches the committer's epoch…
    if await_condition(
        bounds::round_trip(Recovery::Undisturbed) + bounds::subscribe_ladder(),
        || async {
            Ok(epoch_of(world, away, &group).await? == epoch_of(world, admin, &group).await?)
        },
    )
    .await?
    {
        canaries += 1;
    }
    // 3. …and holds the roster the Add made, the joiner in it.
    let joiner_hex = world.device(joiner)?.pubkey_hex();
    let roster = roster_of(world, away, &group).await?;
    if roster.contains(&joiner_hex) && roster == roster_of(world, admin, &group).await? {
        canaries += 1;
    }

    // The resumed member leads, and exchanges locations with the joiner both
    // ways, whatever the chain makes adjacent.
    close(
        world,
        circle,
        away,
        &[(away, joiner), (joiner, away)],
        tick,
        canaries,
    )
    .await
}

/// The joiner's inbox relay refuses the Welcome while the commit lands; the
/// Welcome stays owed and is delivered by the drive its relay is next due at.
async fn welcome_refused<T: TimelineSink, L: LogDrain>(
    world: &mut ScenarioWorld<T, L>,
    tick: Duration,
) -> Result<ArmOutcome, RigError> {
    let (admin, joiner, circle) = stage(world).await?;
    let group = circle.mls_group_id().clone();
    let inbox = inbox_plane(world, joiner)?;
    let before = epoch_of(world, admin, &group).await?;
    let mut canaries = 0_usize;

    // Measured off the gift wraps this world already put there: a cap one
    // byte under the smallest refuses every Welcome at or above it, and the
    // admin sends that endpoint nothing else that large.
    let cap = ByteCap::new(smallest_wrap(world, inbox).await?.saturating_sub(1));
    world
        .plane_mut(inbox)?
        .apply_for(admin, Fault::RefuseOversize { max_bytes: cap })
        .await?;
    let published_before = published_on(world, inbox)?;
    let clock = PacingClock::default();
    let changed = invite(world, admin, &group, joiner, &clock).await?;
    // 1. The commit landed: confirmed and applied on the admin.
    if changed.verdict == PublishVerdict::Confirmed
        && epoch_of(world, admin, &group).await? > before
    {
        canaries += 1;
    }
    // 2. The refusal is on the wire: the Welcome reached the inbox relay and
    //    came back `OK false invalid:`, and the relay holds nothing for the
    //    joiner.
    if refused_and_not_stored(world, inbox, &published_before).await?
        && wraps_for(world, joiner)
            .await?
            .is_empty_of(&published_before)
    {
        canaries += 1;
    }
    // 3. The Welcome is still owed: a drive now sends nothing — its relay is
    //    not due again yet — and asks to be resumed when it is.
    let published_after = published_on(world, inbox)?;
    let again = world.resume_paced(admin, &clock).await?;
    let wait = again.retry_after_ms;
    if wait.is_some() && published_on(world, inbox)? == published_after {
        canaries += 1;
    }

    world
        .plane_mut(inbox)?
        .apply_for(admin, Fault::Heal)
        .await?;
    clock.step(wait.unwrap_or(0));
    let _ = world.resume_paced(admin, &clock).await?;
    // 4. The drive its relay was due at delivers it, and the joiner joins.
    if joined_live(world, joiner, &group).await? {
        canaries += 1;
    }

    close(world, circle, joiner, &[], tick, canaries).await
}

/// The joiner's post-join self-update made, the circle adopted, and the
/// closing round over every world circle, `lead` sending first, every chain
/// pair both ways and `extra` besides.
async fn close<T: TimelineSink, L: LogDrain>(
    world: &mut ScenarioWorld<T, L>,
    circle: SimCircle,
    lead: DeviceTag,
    extra: &[(DeviceTag, DeviceTag)],
    tick: Duration,
    canaries: usize,
) -> Result<ArmOutcome, RigError> {
    let joiner = world
        .devices()
        .last()
        .map(|device| device.tag)
        .ok_or(RigError::ShapeMismatch)?;
    let group = circle.mls_group_id().clone();
    // Only a member can make it, and only every member holding the joiner's
    // epoch can take it in: a joiner that never got in, or a member the Add
    // never reached, is graded by the canaries and the closing round, not
    // stopped here.
    let joined_at = world
        .device(joiner)?
        .manager()?
        .group_epoch(&group)
        .await
        .ok();
    let caught_up = match joined_at {
        Some(epoch) => {
            await_condition(bounds::round_trip(Recovery::Undisturbed), || async {
                for device in world.devices() {
                    if epoch_of(world, device.tag, &group).await? != epoch {
                        return Ok(false);
                    }
                }
                Ok(true)
            })
            .await?
        }
        None => false,
    };
    if caught_up {
        crate::rig::circle::settle_post_join(world.device(joiner)?, world.devices(), &group)
            .await?;
    }
    let spec = circle.spec_for(joiner, world.relays());
    world.device_mut(joiner)?.subscribe_circle(spec).await?;
    world.adopt_circle(circle);

    let mut pairs = closing_pairs(world, lead);
    for pair in extra {
        if !pairs.contains(pair) {
            pairs.push(*pair);
        }
    }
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

/// Applies `fault` to every location plane, where a commit goes.
async fn on_location_planes<T: TimelineSink, L: LogDrain>(
    world: &mut ScenarioWorld<T, L>,
    fault: Fault,
) -> Result<(), RigError> {
    for plane in world.relays_mut() {
        plane.apply(fault).await?;
    }
    Ok(())
}

/// Whether some location plane stores `id` and none acknowledged it.
async fn stored_but_unacked<T: TimelineSink, L: LogDrain>(
    world: &ScenarioWorld<T, L>,
    id: &EventId,
) -> Result<bool, RigError> {
    let mut stored = false;
    for plane in world.relays() {
        if plane.witnessed_ok(id) {
            return Ok(false);
        }
        stored |= plane.stored(id).await?;
    }
    Ok(stored)
}

/// The plane `joiner`'s stored inbox names: where its Welcome goes.
fn inbox_plane<T: TimelineSink, L: LogDrain>(
    world: &ScenarioWorld<T, L>,
    joiner: DeviceTag,
) -> Result<RelayTag, RigError> {
    let stored = world.device(joiner)?.stored_inbox();
    world
        .account_relays()
        .iter()
        .find(|plane| stored.iter().any(|url| url == plane.url()))
        .map(RelayPlane::tag)
        .ok_or(RigError::ShapeMismatch)
}

/// The account plane `tag` names.
fn account_plane<T: TimelineSink, L: LogDrain>(
    world: &ScenarioWorld<T, L>,
    tag: RelayTag,
) -> Result<&crate::relay::SimRelay, RigError> {
    world
        .account_relays()
        .iter()
        .find(|plane| plane.tag() == tag)
        .ok_or(RigError::UnknownTarget)
}

/// Every event id the plane `tag` took a write of, refused or not.
fn published_on<T: TimelineSink, L: LogDrain>(
    world: &ScenarioWorld<T, L>,
    tag: RelayTag,
) -> Result<Vec<EventId>, RigError> {
    Ok(account_plane(world, tag)?.ledger().published_ids())
}

/// Whether the plane `tag` took a write since `before`, and refused every
/// one it took with the oversize prefix and stored none.
async fn refused_and_not_stored<T: TimelineSink, L: LogDrain>(
    world: &ScenarioWorld<T, L>,
    tag: RelayTag,
    before: &[EventId],
) -> Result<bool, RigError> {
    let plane = account_plane(world, tag)?;
    let mut seen = false;
    for id in plane.ledger().published_ids() {
        if before.contains(&id) {
            continue;
        }
        if plane.stored(&id).await?
            || !plane
                .ledger()
                .refusal(&id)
                .is_some_and(|message| message.starts_with(OVERSIZE_PREFIX.as_str()))
        {
            return Ok(false);
        }
        seen = true;
    }
    Ok(seen)
}

/// The smallest gift wrap the plane `tag` holds, in the bytes a cap measures.
async fn smallest_wrap<T: TimelineSink, L: LogDrain>(
    world: &ScenarioWorld<T, L>,
    tag: RelayTag,
) -> Result<usize, RigError> {
    account_plane(world, tag)?
        .stored_page(Filter::new().kind(Kind::GiftWrap))
        .await?
        .iter()
        .map(|wrap| wrap.as_json().len())
        .min()
        // The world's circles were founded with Welcomes to this inbox.
        .ok_or(RigError::ShapeMismatch)
}

/// The gift wraps addressed to `joiner` that any account plane holds, by id.
async fn wraps_for<T: TimelineSink, L: LogDrain>(
    world: &ScenarioWorld<T, L>,
    joiner: DeviceTag,
) -> Result<Wraps, RigError> {
    let pubkey = world.device(joiner)?.keys.public_key();
    let mut ids = Vec::new();
    for plane in world.account_relays() {
        for wrap in plane
            .stored_page(Filter::new().kind(Kind::GiftWrap).pubkey(pubkey))
            .await?
        {
            ids.push(wrap.id);
        }
    }
    ids.sort_unstable();
    ids.dedup();
    Ok(Wraps(ids))
}

/// A set of gift-wrap ids.
#[derive(PartialEq, Eq)]
struct Wraps(Vec<EventId>);

impl Wraps {
    /// Whether none of these was taken after `before` was read.
    fn is_empty_of(&self, before: &[EventId]) -> bool {
        self.0.iter().all(|id| before.contains(id))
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
    use super::ARMS;
    use crate::oracle::Recovery;

    #[test]
    fn every_arm_pays_one_round_trip_per_bounded_wait() {
        for arm in ARMS {
            assert!(
                arm.recovery == Recovery::Undisturbed,
                "{}: no socket closes, so the pool's ladder is not in the path",
                arm.label
            );
            // The Welcome, the epoch catch-up `close` waits for, the closing
            // round, and the absent member's own catch-up where there is one.
            let away = u32::from(arm.label == "invite-across-an-offline-member");
            assert!(
                arm.probe_rounds == 3 + away,
                "{}: one round trip per bounded wait the arm makes",
                arm.label
            );
            assert!(
                arm.floor.epochs_crossed == 1,
                "{}: the Add is one commit",
                arm.label
            );
        }
    }
}
