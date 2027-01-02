//! Building a real circle, and the publish path of what no circle sends.
//!
//! # Rule 13 is the product's here
//!
//! Every commit, Welcome and location the rig makes is staged, recorded and
//! sent by MDK's runtime through `CircleManager`'s own entries, the ones the
//! app calls: the record is written before a byte leaves the device, a commit
//! is confirmed on a relay's `OK`, rolled back only when every relay proved it
//! refused, and kept pending — and sent again, byte for byte, on its relays'
//! schedule — when nothing is proven. The rig resolves no pending state and
//! sends none of those events itself. What a device sent is read off the
//! planes' ledgers and its own send records, never re-derived.

use std::fmt;
use std::time::Duration;

use haven_core::circle::{CircleConfig, MemberKeyPackage};
use haven_core::nostr::mls::types::GroupId;
use haven_core::relay::fanout::EvolutionStatus;
use haven_core::relay::live_sync::CircleSpec;
use nostr::prelude::{Event, EventId, Filter, Kind, SingleLetterTag};

use crate::rig::plane::RelayPlane;
use crate::rig::{poll_until, sim_magnitude, CircleTag, DeviceTag, RigError, SimDevice, Step};

/// How long a publish waits for a relay plane to witness its `OK`.
///
/// The publish call has already awaited the relay's acknowledgement itself, so
/// this bounds only the plane ledger's own observation lag. It is a harness
/// bound, not a product one: no scenario EXPECTATION is derived from it — but
/// a scenario that deliberately withholds an ack pays it in full per publish,
/// so an arm's DEADLINE must price it, which is why it is public.
pub const WITNESS_BOUND: Duration = Duration::from_secs(10);

/// How often the witness condition is re-read.
const WITNESS_POLL: Duration = Duration::from_millis(20);

/// How often an invitee's inbox is read for the Welcome a change sent it.
const INBOX_POLL: Duration = Duration::from_millis(200);

/// How far every device's clocks go past MDK's convergence window, which one
/// advance of a taken-in commit otherwise leaves collecting.
pub const PAST_THE_WINDOW: Duration = Duration::from_secs(2);

/// How many drives a post-join self-update, or the taking in of one, is given.
/// Each waits for what the session itself says is next, on stepped clocks; a
/// session that is not there by then never will be.
const POST_JOIN_DRIVES: usize = 16;

/// Where a driven change stands when its call returns: the product's own
/// answer ([`EvolutionStatus`]), one for one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PublishVerdict {
    /// A relay acknowledged the commit and the engine applied it.
    Confirmed,
    /// The circle already was as the change asks: nothing was staged.
    AlreadySo,
    /// Recorded, and no relay acknowledged it yet: it stays pending and is
    /// sent again on its relays' schedule.
    Unresolved,
    /// Every relay proved it refused the commit and none may hold it: the
    /// engine discarded it. The epoch MUST NOT have advanced.
    RolledBack,
    /// The engine queued the change behind what the circle is resolving.
    Queued,
}

impl PublishVerdict {
    /// The literal the timeline records.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Confirmed => "confirmed",
            Self::AlreadySo => "already-so",
            Self::Unresolved => "unresolved",
            Self::RolledBack => "rolled-back",
            Self::Queued => "queued",
        }
    }

    /// Every verdict, for the tests that hold the timeline's vocabulary.
    pub const ALL: [Self; 5] = [
        Self::Confirmed,
        Self::AlreadySo,
        Self::Unresolved,
        Self::RolledBack,
        Self::Queued,
    ];
}

impl From<EvolutionStatus> for PublishVerdict {
    fn from(status: EvolutionStatus) -> Self {
        match status {
            EvolutionStatus::Confirmed => Self::Confirmed,
            EvolutionStatus::AlreadySo => Self::AlreadySo,
            EvolutionStatus::Unresolved => Self::Unresolved,
            EvolutionStatus::RolledBack => Self::RolledBack,
            EvolutionStatus::Queued => Self::Queued,
        }
    }
}

/// One circle in the world.
pub struct SimCircle {
    /// This circle's handle.
    pub tag: CircleTag,
    name: String,
    mls_group_id: GroupId,
    nostr_group_id: [u8; 32],
    group_id_hex: String,
    admin: DeviceTag,
    members: Vec<DeviceTag>,
    origin_epoch: u64,
}

impl SimCircle {
    /// The circle's name, as the MLS group data carries it.
    ///
    /// Kept so the run can DECLARE it to the needle manifest: a circle name is
    /// an identifier, and a value the rig minted but never declared is one the
    /// scanner cannot search for.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The real MLS group id. Never published, never rendered (Rule 4).
    #[must_use]
    pub const fn mls_group_id(&self) -> &GroupId {
        &self.mls_group_id
    }

    /// The pseudonymous routing id.
    #[must_use]
    pub const fn nostr_group_id(&self) -> &[u8; 32] {
        &self.nostr_group_id
    }

    /// The routing id as the `#h` tag spells it.
    #[must_use]
    pub fn group_id_hex(&self) -> &str {
        &self.group_id_hex
    }

    /// The device that created the circle.
    #[must_use]
    pub const fn admin(&self) -> DeviceTag {
        self.admin
    }

    /// Every member, admin included.
    #[must_use]
    pub fn members(&self) -> &[DeviceTag] {
        &self.members
    }

    /// The epoch the circle started at. Every epoch the rig renders is a delta
    /// from this, because an absolute epoch is an identifier.
    #[must_use]
    pub const fn origin_epoch(&self) -> u64 {
        self.origin_epoch
    }

    /// The subscription spec for this circle over `relays`.
    #[must_use]
    pub fn spec(&self, relays: &[String]) -> CircleSpec {
        CircleSpec {
            group_id_hex: self.group_id_hex.clone(),
            relays: relays.to_vec(),
        }
    }

    /// The subscription spec `device`'s ENGINE takes for this circle: the same
    /// routing id over the device's own endpoint on every plane.
    ///
    /// Per (device, circle), and the only place the engine's endpoint is
    /// chosen — nothing here reaches storage, which keeps the canonical
    /// endpoint (see [`build_circle`]).
    #[must_use]
    pub fn spec_for<R: RelayPlane>(&self, device: DeviceTag, relays: &[R]) -> CircleSpec {
        let urls: Vec<String> = relays
            .iter()
            .map(|relay| relay.url_for(device).to_owned())
            .collect();
        self.spec(&urls)
    }
}

// Presence-only: both group ids and the roster are identifiers.
impl fmt::Debug for SimCircle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SimCircle")
            .field("tag", &self.tag)
            .field("admin", &self.admin)
            .field("members", &sim_magnitude(self.members.len()))
            .finish_non_exhaustive()
    }
}

/// Publishes each of `events` from `device`'s own endpoint on the planes
/// `targets` names for it, and waits, bounded, for an `OK` for one of them.
///
/// The events are what no circle sends: a relay list, a key package, a profile.
///
/// A publish that errors is NOT an error here: an unreachable relay is the
/// commonest thing a schedule asks for, and the caller's question is only ever
/// "was it acked", which the witness answers.
///
/// # Errors
///
/// What `targets` answers for an event, or [`RigError`] if the witness
/// condition itself could not be read.
pub async fn publish_witnessed<'r, R: RelayPlane + 'r>(
    device: &SimDevice,
    events: &[Event],
    targets: impl Fn(&Event) -> Result<Vec<&'r R>, RigError>,
) -> Result<Option<Duration>, RigError> {
    let mut witnesses: Vec<&R> = Vec::new();
    for event in events {
        let planes = targets(event)?;
        let urls: Vec<String> = planes
            .iter()
            .map(|relay| relay.url_for(device.tag).to_owned())
            .collect();
        let _ = device.relays.publish_event(event, &urls).await;
        witnesses.extend(planes);
    }
    poll_until(WITNESS_BOUND, WITNESS_POLL, || async {
        Ok(events
            .iter()
            .any(|event| witnesses.iter().any(|relay| relay.witnessed_ok(&event.id))))
    })
    .await
}

/// Creates one circle, which every member then joins.
///
/// The admin device invites every other device through the app's own create,
/// which writes each founding Welcome's record before it
/// returns, and each member joins from the Welcome its inbox relays hold.
///
/// A founding create is canonical the moment it returns: it stages no commit,
/// so there is nothing to confirm or roll back.
///
/// `urls` are the location planes' CANONICAL endpoints, and everything here
/// that reaches storage keeps canonical addresses: `CircleConfig::with_relays`
/// names `urls`, a member's stored `inbox_relays` its account inbox plane's
/// ([`SimDevice::stored_inbox`]). haven-core rewrites the stored relay row from
/// the engine's routing component after any group update, and
/// `run_catchup_all_circles` reads its list out of storage — so a catch-up
/// sweep dials the canonical endpoint for every circle, a catch-up-plane fault
/// stays relay-global, and a scenario that partitions a device's ENGINE
/// endpoint must not run a sweep during the partition or the withheld commit
/// arrives by the other path. Only the engine's REQs ([`SimCircle::spec_for`],
/// `SimDevice::inbox_relays`), the session's sends, mapped from the stored
/// address (`rig/address_map.rs`), and the publish plane
/// ([`publish_witnessed`]) dial a device's own endpoint.
///
/// # Errors
///
/// [`RigError::WelcomeNeverAcked`] if no Welcome was acknowledged, or an
/// invitee's inbox relays hold none for it, or [`RigError::Core`] naming the
/// step that failed.
pub async fn build_circle(
    tag: CircleTag,
    devices: &[SimDevice],
    urls: &[String],
) -> Result<SimCircle, RigError> {
    let (admin, invited) = devices.split_first().ok_or(RigError::ShapeMismatch)?;

    let mut members = Vec::with_capacity(invited.len());
    let mut held_before = Vec::with_capacity(invited.len());
    for device in invited {
        members.push(MemberKeyPackage {
            key_package_event: device.mint_key_package().await?,
            // Explicit, always: an invitee with no inbox relay has no Welcome
            // route, so the create would be refused.
            inbox_relays: device.stored_inbox().to_vec(),
            nip65_relays: Vec::new(),
            nip65_write_relays: Vec::new(),
        });
        held_before.push(inbox_wraps(device).await?);
    }

    // Deliberately not a rig handle: if a circle name ever reached a log, a
    // name that looked like `simcircle#0` would be indistinguishable from the
    // sanctioned handle and the leak would be invisible.
    let name = format!("soak-circle-{}", tag.ordinal());
    let config = CircleConfig::new(&name).with_relays(urls.to_vec());
    let created = admin
        .manager()?
        .create_circle_driven(&members, &config)
        .await
        .map_err(|_| RigError::Core(Step::CreateCircle))?;
    if created.outcome.welcomes_sent == 0 && !invited.is_empty() {
        return Err(RigError::WelcomeNeverAcked);
    }
    let mls_group_id = created.circle.mls_group_id.clone();
    let nostr_group_id = created.circle.nostr_group_id;
    for (device, before) in invited.iter().zip(&held_before) {
        join_from_inbox(device, &mls_group_id, before).await?;
    }

    // Each joiner makes the one post-join self-update MDK owes it, and every
    // device takes it in, before any scenario measures anything: a joiner's
    // first caught-up foreground drive would otherwise make it in the middle
    // of one.
    for joiner in invited {
        settle_post_join(joiner, devices, &mls_group_id, &nostr_group_id, urls).await?;
    }

    let origin_epoch = admin.epoch(&mls_group_id)?;

    Ok(SimCircle {
        tag,
        name,
        group_id_hex: hex::encode(nostr_group_id),
        mls_group_id,
        nostr_group_id,
        admin: admin.tag,
        members: devices.iter().map(|device| device.tag).collect(),
        origin_epoch,
    })
}

/// Everything `relays` hold for `filter`, by the harness's own fetch.
///
/// # Errors
///
/// [`RigError::Core`] with `step` if a relay did not serve its answer to the
/// end: an answer cut short reads exactly like a relay that holds less.
async fn stored(
    device: &SimDevice,
    relays: &[String],
    filter: Filter,
    step: Step,
) -> Result<Vec<Event>, RigError> {
    let answers = device
        .relays
        .fetch_events_per_relay_within(filter, relays, WITNESS_BOUND)
        .await
        .map_err(|_| RigError::Core(step))?;
    let mut events: Vec<Event> = Vec::new();
    for answer in answers {
        if !answer.drained {
            return Err(RigError::Core(step));
        }
        for event in answer.events {
            if !events.iter().any(|held| held.id == event.id) {
                events.push(event);
            }
        }
    }
    Ok(events)
}

/// The gift wraps `device`'s inbox relays hold for it.
async fn stored_wraps(device: &SimDevice) -> Result<Vec<Event>, RigError> {
    let filter = Filter::new()
        .kind(Kind::GiftWrap)
        .pubkey(device.keys.public_key());
    stored(
        device,
        device.stored_inbox(),
        filter,
        Step::ProcessInvitation,
    )
    .await
}

/// The ids of the gift wraps `device`'s inbox relays hold for it: what a
/// Welcome sent next is told apart from.
///
/// # Errors
///
/// [`RigError::Core`] with [`Step::ProcessInvitation`] if an inbox relay did
/// not serve its answer to the end.
pub(crate) async fn inbox_wraps(device: &SimDevice) -> Result<Vec<EventId>, RigError> {
    Ok(stored_wraps(device)
        .await?
        .into_iter()
        .map(|wrap| wrap.id)
        .collect())
}

/// Joins `device` to `group` from the one gift wrap its inbox relays hold that
/// is not among `before`, waiting for it at most [`WITNESS_BOUND`].
///
/// # Errors
///
/// [`RigError::WelcomeNeverAcked`] if none arrives, [`RigError::UnknownTarget`]
/// if it founds another circle — the rig lost track of its own invitations —
/// or [`RigError::Core`] naming the step that failed.
pub(crate) async fn join_from_inbox(
    device: &SimDevice,
    group: &GroupId,
    before: &[EventId],
) -> Result<(), RigError> {
    let found = std::sync::Mutex::new(None);
    poll_until(WITNESS_BOUND, INBOX_POLL, || async {
        let wrap = stored_wraps(device)
            .await?
            .into_iter()
            .find(|wrap| !before.contains(&wrap.id));
        let arrived = wrap.is_some();
        *found
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = wrap;
        Ok(arrived)
    })
    .await?;
    let wrap = found
        .into_inner()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .ok_or(RigError::WelcomeNeverAcked)?;
    let manager = device.manager()?;
    manager
        .process_gift_wrapped_invitation(&device.keys, &wrap)
        .await
        .map_err(|_| RigError::Core(Step::ProcessInvitation))?;
    let joined = manager
        .accept_invitation(&wrap.id)
        .await
        .map_err(|_| RigError::Core(Step::AcceptInvitation))?;
    if joined.circle.mls_group_id == *group {
        Ok(())
    } else {
        Err(RigError::UnknownTarget)
    }
}

/// The group events `urls` hold for `circle`.
async fn stored_group_events(
    device: &SimDevice,
    urls: &[String],
    circle: &[u8; 32],
) -> Result<Vec<Event>, RigError> {
    let filter = Filter::new()
        .kind(Kind::MlsGroupMessage)
        .custom_tag(SingleLetterTag::LOWERCASE_H, hex::encode(circle));
    stored(device, urls, filter, Step::PostJoin).await
}

/// Moves every device's session clocks `by` forward, together: no device of a
/// world is ever dated apart from another by the rig.
pub(crate) fn step_clocks(devices: &[SimDevice], by: Duration) {
    for device in devices {
        device.clocks().step(by);
    }
}

/// Has `joiner` make the one post-join self-update MDK owes it for `group`,
/// through the product's own maintenance pass, and every other device take it
/// in. MDK's windows — a grace after the end of stored events, a quiet, a
/// jitter — are served by stepping the clocks of every device together, by
/// what the joiner's own schedule says is left. A live plane the joiner runs
/// online is paused first and resumed after: it would otherwise find the
/// self-update due on those clocks and make it beside this.
pub(crate) async fn settle_post_join(
    joiner: &SimDevice,
    devices: &[SimDevice],
    group: &GroupId,
    circle: &[u8; 32],
    urls: &[String],
) -> Result<(), RigError> {
    let live = joiner.engine().is_ok() && !joiner.offline;
    if live {
        joiner.pause_engine().await?;
    }
    let settled = make_post_join(joiner, devices, group, circle, urls).await;
    if live {
        joiner.resume_engine().await?;
    }
    settled
}

async fn make_post_join(
    joiner: &SimDevice,
    devices: &[SimDevice],
    group: &GroupId,
    circle: &[u8; 32],
    urls: &[String],
) -> Result<(), RigError> {
    let held_before: Vec<EventId> = stored_group_events(joiner, urls, circle)
        .await?
        .into_iter()
        .map(|event| event.id)
        .collect();
    let manager = joiner.manager()?;
    let joined_at = joiner.epoch(group)?;
    // After the pause, which forgets it: what a fetch answered to the end says
    // of the circle, and the joiner has just joined at its current epoch.
    manager.host().mark_caught_up(group);
    for _ in 0..POST_JOIN_DRIVES {
        maintain(joiner).await?;
        if joiner.epoch(group)? > joined_at {
            break;
        }
        let Some(wait) = manager
            .host()
            .maintenance_wait_ms(manager.receive_state())
            .await
        else {
            break;
        };
        // One second more: MDK's stored times are whole seconds.
        step_clocks(
            devices,
            Duration::from_millis(wait) + Duration::from_secs(1),
        );
    }
    let settled_at = joiner.epoch(group)?;
    if settled_at == joined_at {
        return Err(RigError::Core(Step::PostJoin));
    }

    let commits: Vec<Event> = stored_group_events(joiner, urls, circle)
        .await?
        .into_iter()
        .filter(|event| !held_before.contains(&event.id))
        .collect();
    for device in devices.iter().filter(|device| device.tag != joiner.tag) {
        // Not a member yet, or any more.
        if device.epoch(group).is_err() {
            continue;
        }
        take_in(device, devices, group, &commits, settled_at).await?;
    }
    Ok(())
}

/// Has `device` take `commits` in and come to `epoch`, on the stepped clocks
/// alone, whatever its own live plane is doing meanwhile.
pub(crate) async fn take_in(
    device: &SimDevice,
    devices: &[SimDevice],
    group: &GroupId,
    commits: &[Event],
    epoch: u64,
) -> Result<(), RigError> {
    let manager = device.manager()?;
    for commit in commits {
        manager
            .ingest_and_settle_for_test(commit, || step_clocks(devices, PAST_THE_WINDOW))
            .await
            .map_err(|_| RigError::Core(Step::PostJoin))?;
    }
    // One advance may be cut by MDK's own real-time slices. And a live plane
    // that took a commit in first waits its window out on the real clock,
    // leaving the advance named to no other plane: the drive is told it is
    // owed, and makes it on the stepped clock.
    for _ in 0..POST_JOIN_DRIVES {
        if device.epoch(group)? == epoch {
            return Ok(());
        }
        step_clocks(devices, PAST_THE_WINDOW);
        manager
            .receive_state()
            .owe_advance(std::slice::from_ref(group));
        drive(device).await?;
    }
    if device.epoch(group)? == epoch {
        Ok(())
    } else {
        Err(RigError::Core(Step::PostJoin))
    }
}

/// One maintenance pass as the live plane and the catch-up sweep make it in
/// front of the user: the pass that starts a caught-up joiner's grace, and
/// makes the self-update once its waits are over.
///
/// Both first ask whether an invitation this account holds unread names the
/// circle, and make no pass while one may. That screen is haven-core's own and
/// is skipped here: the joiner has just accepted the only invitation it was
/// sent.
async fn maintain(device: &SimDevice) -> Result<(), RigError> {
    let manager = device.manager()?;
    let mut drive = manager
        .host()
        .drive()
        .await
        .map_err(|_| RigError::Core(Step::PostJoin))?;
    let ran = drive.run_maintenance(manager.receive_state()).await;
    drop(drive);
    ran.map(|_| ()).map_err(|_| RigError::Core(Step::PostJoin))
}

/// One drive as the app in front makes it, for a step that only asks what the
/// circle then reads.
async fn drive(device: &SimDevice) -> Result<(), RigError> {
    device
        .manager()?
        .drive_foreground(device.now_ms())
        .await
        .map(|_| ())
        .map_err(|_| RigError::Core(Step::PostJoin))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rig::doubles::TestRelay;
    use crate::rig::RelayTag;
    use haven_core::nostr::mls::types::GroupId;

    fn needle_circle() -> SimCircle {
        let nostr_group_id = [0xCD_u8; 32];
        SimCircle {
            tag: CircleTag::new(2),
            name: "soak-circle-2".to_owned(),
            mls_group_id: GroupId::new(vec![0xAB; 32]),
            nostr_group_id,
            group_id_hex: hex::encode(nostr_group_id),
            admin: DeviceTag::new(0),
            members: vec![DeviceTag::new(0), DeviceTag::new(1)],
            origin_epoch: 41,
        }
    }

    #[test]
    fn a_circles_debug_renders_handles_and_neither_group_id() {
        let circle = needle_circle();
        let rendered = format!("{circle:?}");
        assert!(rendered.contains("simcircle#2"), "{rendered}");
        assert!(rendered.contains("simdev#0"), "{rendered}");
        assert!(!rendered.contains("abab"), "{rendered}");
        assert!(!rendered.contains("cdcd"), "{rendered}");
        assert!(!rendered.contains("epoch"), "{rendered}");
        assert!(!rendered.contains("41"), "{rendered}");
        assert!(
            !rendered.contains(circle.name()),
            "a circle name is an identifier: {rendered}"
        );
    }

    #[test]
    fn a_spec_carries_the_routing_id_and_never_the_mls_one() {
        let circle = needle_circle();
        let spec = circle.spec(&["ws://127.0.0.1:1".to_string()]);
        assert_eq!(spec.group_id_hex, hex::encode([0xCD_u8; 32]));
        assert_ne!(spec.group_id_hex, hex::encode([0xAB_u8; 32]));
        assert_eq!(spec.relays.len(), 1);
        assert_eq!(circle.origin_epoch(), 41);
        assert_eq!(circle.admin(), DeviceTag::new(0));
        assert_eq!(circle.members().len(), 2);
        assert_eq!(circle.nostr_group_id(), &[0xCD_u8; 32]);
        assert_eq!(circle.mls_group_id().as_slice(), &[0xAB_u8; 32]);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_devices_spec_dials_its_own_endpoint_where_it_has_one() {
        let relay = TestRelay::start(RelayTag::new(0)).await;
        let spec = needle_circle().spec_for(DeviceTag::new(1), std::slice::from_ref(&relay));
        assert_eq!(spec.group_id_hex, hex::encode([0xCD_u8; 32]));
        assert_eq!(
            spec.relays,
            vec![relay.url_for(DeviceTag::new(1)).to_owned()],
            "a one-endpoint plane answers every device with its canonical address"
        );
        assert_eq!(spec.relays, vec![relay.url().to_owned()]);
    }

    #[test]
    fn a_publish_verdict_is_a_distinct_literal() {
        let labels: std::collections::HashSet<&str> = PublishVerdict::ALL
            .iter()
            .map(|verdict| verdict.label())
            .collect();
        assert_eq!(labels.len(), PublishVerdict::ALL.len());
        assert_eq!(PublishVerdict::Confirmed.label(), "confirmed");
        assert_eq!(PublishVerdict::RolledBack.label(), "rolled-back");
    }
}
