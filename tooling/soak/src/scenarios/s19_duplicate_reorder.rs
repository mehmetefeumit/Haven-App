//! **S19** — the same event twice, the same page backwards, and an `EOSE`
//! addressed to somebody else.
//!
//! The promise: a relay may repeat itself, page in any order and answer the
//! wrong subscription, and the application still sees each location exactly
//! once, in a state that still converges.
//!
//! # Which dedup layer each arm asserts, and why it matters
//!
//! There are two, and only one of them is Haven's. `nostr-relay-pool` keeps a
//! 35 000-id LRU in its POOL-wide shared state, so a second copy of an event on
//! the same client is absorbed before Haven ever sees it — and a second RELAY
//! does not change that, because every relay of one client shares that tracker.
//! The layer this scenario is about is Haven's own: the engine's message store,
//! which answers a second ingest of the same MLS content with a stale-already-
//! seen outcome. The duplicate arm therefore reaches it through a RESTART, which
//! is what resets the in-memory tracker. Its floor demands two things: the two
//! `EVENT` frames the plane wrote towards the restarted receiver's own
//! endpoint, which show the doubling fault fired on the replayed page; and that
//! the restarted engine took in the one copy its new pool handed on (the pool
//! absorbs the twin), which is what exercises Haven's dedup — without it the
//! arm would be asserting a dedup nothing reached. The application's count is
//! read only after that.
//!
//! # The commit-gap arm
//!
//! Rule 12's shape is an application message the engine may not apply yet: it
//! must be HELD rather than dropped, and released once the transition that
//! blocked it ends. Which transition that can be at this pin — and which one it
//! deliberately is not — is written on the arm itself.

use std::time::Duration;

use haven_core::relay::fanout::{FanoutClock as _, WallClock};
use haven_core::relay::live_sync::LiveSyncEvent;
use nostr::prelude::{Event, EventId};
use tokio::sync::broadcast::error::TryRecvError;
use tokio::sync::broadcast::Receiver;
use tokio::time::{Instant, MissedTickBehavior};

use crate::clock::WallNow;
use crate::nemesis::types::Fault;
use crate::oracle::undecryptable::{self, StoredRow};
use crate::oracle::vacuity::{ExpectationFloor, Observed};
use crate::oracle::{bounds, Invariant, ProbeToken, Reach, Recovery};
use crate::rig::{
    kill_and_reopen, CircleTag, DeviceTag, KillKind, LogDrain, RelayPlane, RelayTag, RigError,
    Step, TimelineSink,
};
use crate::scenarios::{
    await_condition, closing_pairs, deliveries_for, grade_round, round, Absence, Arm, ArmOutcome,
    ScenarioWorld, WithheldAcks, NO_GATING_ROWS,
};

/// How often an arrival-order read re-checks a bus.
const ARRIVAL_POLL: Duration = Duration::from_millis(10);

/// The arms this scenario offers.
pub const ARMS: [Arm; 4] = [
    Arm {
        label: "duplicate-replay",
        recovery: Recovery::Undisturbed,
        probe_rounds: 1,
        resubscribes: true,
        absence: Absence::None,
        withheld_acks: WithheldAcks::None,
        floor: ExpectationFloor {
            faults_applied: 1,
            epochs_crossed: 0,
            deliveries_observed: 1,
            canaries_caught: 2,
        },
    },
    Arm {
        label: "reordered-pages",
        recovery: Recovery::Undisturbed,
        probe_rounds: 1,
        resubscribes: true,
        absence: Absence::None,
        withheld_acks: WithheldAcks::None,
        floor: ExpectationFloor {
            faults_applied: 1,
            epochs_crossed: 0,
            deliveries_observed: 2,
            canaries_caught: 2,
        },
    },
    Arm {
        label: "cross-sub-eose",
        recovery: Recovery::Undisturbed,
        probe_rounds: 1,
        resubscribes: true,
        absence: Absence::None,
        withheld_acks: WithheldAcks::None,
        floor: ExpectationFloor {
            faults_applied: 1,
            epochs_crossed: 0,
            deliveries_observed: 1,
            canaries_caught: 2,
        },
    },
    Arm {
        label: "commit-gap",
        recovery: Recovery::Undisturbed,
        probe_rounds: 1,
        // Nothing here re-opens a subscription: the gap is a local transition.
        resubscribes: false,
        absence: Absence::None,
        withheld_acks: WithheldAcks::None,
        floor: ExpectationFloor {
            // The only arm here that breaks no delivery: the gap is a state of
            // the INGESTER (its own commit is staged and unresolved), not
            // something a relay can do to a page.
            faults_applied: 0,
            // The commit itself. An arm that crossed no epoch has no gap.
            epochs_crossed: 1,
            deliveries_observed: 1,
            canaries_caught: 5,
        },
    },
];

/// Runs one arm.
///
/// # Errors
///
/// [`RigError::UnknownTarget`] if the label is not one this scenario offers,
/// otherwise [`RigError`] naming the step that failed.
pub(crate) async fn run<T: TimelineSink, L: LogDrain>(
    world: &mut ScenarioWorld<T, L>,
    arm: &Arm,
    tick: Duration,
) -> Result<ArmOutcome, RigError> {
    let tags: Vec<DeviceTag> = world.devices().iter().map(|device| device.tag).collect();
    let [sender, receiver, ..] = *tags.as_slice() else {
        return Err(RigError::ShapeMismatch);
    };
    let plane = world
        .relays()
        .first()
        .map(RelayPlane::tag)
        .ok_or(RigError::ShapeMismatch)?;

    let mut classified = Vec::new();
    // No arm counts its own faults: the PLANE records what it took, and the
    // floor is graded against that.
    let canaries = match arm.label {
        "duplicate-replay" => duplicate(world, sender, receiver, plane).await?,
        "reordered-pages" => reordered(world, sender, receiver).await?,
        "cross-sub-eose" => cross_eose(world, sender, receiver, plane).await?,
        "commit-gap" => commit_gap(world, sender, receiver, &mut classified).await?,
        _ => return Err(RigError::UnknownTarget),
    };

    // Every plane: the reordering arm faults them all.
    for relay in world.relays_mut() {
        relay.apply(Fault::Heal).await?;
    }
    // The device whose delivery was broken SENDS first, and the chain is probed
    // both ways: a duplicate, a reorder or a buffered commit gap that left the
    // two devices on different branches shows up as a peer that cannot decrypt
    // what this one produces.
    let pairs = closing_pairs(world, receiver);
    let opened = [receiver];
    let invariants: &[Invariant] = if classified.is_empty() {
        &[Invariant::Quiescence, Invariant::LocationRoundTrip]
    } else {
        &[
            Invariant::Quiescence,
            Invariant::Undecryptable,
            Invariant::LocationRoundTrip,
        ]
    };
    let healed = round(
        1,
        Reach::These(&pairs),
        Recovery::Undisturbed,
        tick,
        NO_GATING_ROWS,
        &opened,
        &classified,
    );
    let graded = grade_round(world, &healed, invariants).await?;

    world.drain_buses();
    let observed = Observed::measure(world, canaries).await?;
    Ok(ArmOutcome {
        graded,
        observed,
        tick,
    })
}

/// The same event, delivered twice, applied once.
async fn duplicate<T: TimelineSink, L: LogDrain>(
    world: &mut ScenarioWorld<T, L>,
    sender: DeviceTag,
    receiver: DeviceTag,
    plane: RelayTag,
) -> Result<usize, RigError> {
    let circle_tag = world.circles().first().ok_or(RigError::ShapeMismatch)?.tag;
    let probe = ProbeToken::mint(19, 1);

    // The application sees it once, the ordinary way.
    let (event, arrived) = arrivals_while(
        world,
        (sender, receiver, circle_tag),
        &[probe],
        bounds::round_trip(Recovery::Undisturbed),
        async |world| publish_probe(world, sender, circle_tag, probe).await,
    )
    .await?;
    let id = event.id;
    world.drain_buses();
    let applied_once = deliveries_for(world.device(receiver)?, circle_tag);
    // The premise of canary 2 below. Without it, a world where the first copy
    // never arrived at all would satisfy "applied exactly once" with a count of
    // zero — a delivery failure reading as a dedup success.
    let first_arrived = arrived.len() == 1 && applied_once > 0;

    // The restart is the mechanism: it resets the pool's in-memory id tracker,
    // which is the only Phase-1 way a repeat reaches Haven's own dedup at all.
    // The doubling fault makes the replayed page carry each event twice, so the
    // receiver's own endpoint can show the two frames the floor demands.
    let before = delivered_to(world, plane, receiver, &id)?;
    apply(world, plane, Fault::DoubleEveryEvent).await?;
    kill_and_reopen(world.device_mut(receiver)?, KillKind::Hard).await?;

    let mut canaries = 0_usize;
    // 1. Two `EVENT` frames of the replayed page really crossed towards the
    //    restarted receiver's own endpoint. Counted per device, because the
    //    plane-wide sum already holds the other members' live copies.
    if await_condition(bounds::round_trip(Recovery::Undisturbed), || async {
        Ok(delivered_to(world, plane, receiver, &id)? >= before + 2)
    })
    .await?
    {
        canaries += 1;
    }
    // 2. …and the application still applied it once. Haven's own dedup — the
    //    engine's message store — is the layer this asserts; the pool's LRU was
    //    reset by the restart, and absorbs every later copy on the new client.
    //    Read only once the restarted engine has taken in the copy the pool
    //    handed on: its worker received it, the REQs its start opened settled
    //    (the serial worker ingests what a relay sent ahead of its `EOSE`
    //    before it records the endpoint settled), the entry pass ended, and the
    //    circle holds no stored replay unread.
    let taken_in = await_condition(bounds::round_trip(Recovery::Undisturbed), || async {
        Ok(world
            .device(receiver)?
            .engine()?
            .group_events_taken_in_for_test()
            .contains(&id))
    })
    .await?
        && world.device(receiver)?.take_in_replay().await?
        && world
            .device(receiver)?
            .unread_input_taken_in(
                world.circle(circle_tag)?.mls_group_id(),
                bounds::round_trip(Recovery::Undisturbed),
            )
            .await?;
    world.drain_buses();
    if taken_in
        && first_arrived
        && deliveries_for(world.device(receiver)?, circle_tag) == applied_once
    {
        canaries += 1;
    }
    Ok(canaries)
}

/// A stored page delivered newest-first is still applied.
///
/// # "Backwards" is read off the plane, never assumed from the publish order
///
/// Both locations are published inside one second, so both carry the same
/// `created_at` and the relay's own tie-break — the event id, minted from a
/// per-message ephemeral key — decides which it serves first. That is a fresh
/// coin toss every run. So the arm asks the plane's store what order it WOULD
/// serve the page in, and then requires the device to have been delivered
/// exactly its reverse: a property of the fault rather than of the draw.
///
/// The delivery is read where the device takes it in, never off the bus:
/// the live plane orders each stored batch itself before the engine sees
/// it (`docs/MDK_UPSTREAM_TRACKER.md` T-COMMIT-BEFORE-PROPOSAL), so the bus
/// shows the device's order, not the relay's.
///
/// The plane holds a page per SUBSCRIPTION and releases it at that
/// subscription's own `EOSE`, which is what makes "the page" a well-defined
/// thing here: a device runs several subscriptions over one socket, and a hold
/// shared across them would be released by whichever ended first.
///
/// # Every plane reverses, because every plane serves the page
///
/// The circle routes through every plane, the device takes in every copy from
/// each, and the arm reads each id's first arrival. With one plane reversed,
/// another plane's page — forwarded as it is served, while the reversed one
/// waits for its `EOSE` — raced it, and the arm graded which socket answered
/// first (red in about half the two-relay nightly slots, every night from
/// 2026-09-29). When every plane serves one page backwards, each id's first
/// copy can arrive in one order only.
async fn reordered<T: TimelineSink, L: LogDrain>(
    world: &mut ScenarioWorld<T, L>,
    sender: DeviceTag,
    receiver: DeviceTag,
) -> Result<usize, RigError> {
    let circle_tag = world.circles().first().ok_or(RigError::ShapeMismatch)?.tag;
    // Paused first, so both locations are STORED rather than live-delivered:
    // the reordering is a property of the stored page, not of the socket.
    world.device_mut(receiver)?.go_offline().await?;

    let first = ProbeToken::mint(19, 2);
    let second = ProbeToken::mint(19, 3);
    let published = [
        publish_probe(world, sender, circle_tag, first).await?.id,
        publish_probe(world, sender, circle_tag, second).await?.id,
    ];

    for relay in world.relays_mut() {
        relay.apply(Fault::ReversePages).await?;
    }
    // The order the relays THEMSELVES would serve the two in, which is not the
    // order they were published: the whole arm runs inside one second, so both
    // events carry the same `created_at` and the store's tie-break decides —
    // and that is the event id, minted from a per-message ephemeral key and so
    // different every run. Reading it here is what makes "backwards" a
    // property of the fault rather than of a coin toss.
    let served = served_order(world, &published).await?;
    let ((), order) = arrivals_while(
        world,
        (sender, receiver, circle_tag),
        &[first, second],
        bounds::round_trip(Recovery::Undisturbed) + bounds::subscribe_ladder(),
        async |world| world.device_mut(receiver)?.come_online().await,
    )
    .await?;

    let mut arrived: Vec<usize> = Vec::new();
    for id in world
        .device(receiver)?
        .engine()?
        .group_events_taken_in_for_test()
    {
        if let Some(index) = published.iter().position(|sent| *sent == id) {
            if !arrived.contains(&index) {
                arrived.push(index);
            }
        }
    }

    let mut canaries = 0_usize;
    // 1. The page really arrived backwards — the reverse of the order the
    //    planes' own stores would have served. Without this the arm would be a
    //    plain catch-up test wearing a reordering label.
    if let Some(mut backwards) = served {
        backwards.reverse();
        if arrived == backwards {
            canaries += 1;
        }
    }
    // 2. …and both locations were applied all the same.
    if order.len() == published.len() {
        canaries += 1;
    }
    Ok(canaries)
}

/// Where `published` sit in the order every plane's store would serve them,
/// as indices into `published` itself — `None` unless every plane holds all
/// of them in one order, the premise of a single arrival order.
///
/// Read from the stores rather than assumed: a page is served newest first and
/// ties are broken by event id, so the order events were published in is not
/// the order they come back in.
async fn served_order<T: TimelineSink, L: LogDrain>(
    world: &ScenarioWorld<T, L>,
    published: &[EventId],
) -> Result<Option<Vec<usize>>, RigError> {
    let mut agreed: Option<Vec<usize>> = None;
    for relay in world.relays() {
        let order: Vec<usize> = relay
            .stored_page(nostr::prelude::Filter::new().ids(published.iter().copied()))
            .await?
            .iter()
            .filter_map(|event| published.iter().position(|id| *id == event.id))
            .collect();
        if order.len() != published.len() || agreed.as_ref().is_some_and(|seen| *seen != order) {
            return Ok(None);
        }
        agreed = Some(order);
    }
    Ok(agreed)
}

/// An `EOSE` addressed to a subscription nobody opened changes nothing.
async fn cross_eose<T: TimelineSink, L: LogDrain>(
    world: &mut ScenarioWorld<T, L>,
    sender: DeviceTag,
    receiver: DeviceTag,
    plane: RelayTag,
) -> Result<usize, RigError> {
    let circle_tag = world.circles().first().ok_or(RigError::ShapeMismatch)?.tag;
    let before = eose(world, plane)?;
    apply(world, plane, Fault::EoseForAnotherSubscription).await?;
    world.device_mut(receiver)?.go_offline().await?;
    world.device_mut(receiver)?.come_online().await?;

    let mut canaries = 0_usize;
    // 1. The frame really crossed.
    if await_condition(bounds::subscribe_ladder(), || async {
        Ok(eose(world, plane)? > before)
    })
    .await?
    {
        canaries += 1;
    }

    // 2. …and a freshly minted location still arrives, decrypted, at the peer
    //    whose subscription was never told its page ended.
    let probe = ProbeToken::mint(19, 4);
    let (_, order) = arrivals_while(
        world,
        (sender, receiver, circle_tag),
        &[probe],
        bounds::round_trip(Recovery::Undisturbed),
        async |world| publish_probe(world, sender, circle_tag, probe).await,
    )
    .await?;
    if order.len() == 1 {
        canaries += 1;
    }
    Ok(canaries)
}

/// A location that arrives while the ingesting device's OWN commit is staged is
/// named as a GAP and not applied, and the same shape applies once the
/// transition ends.
///
/// Rule 12's shape, and the one shape that produces it at this pin. A message
/// sealed at an epoch the ingester has not reached cannot be buffered at all:
/// the kind-445 outer layer is keyed by the sender's epoch exporter, which a
/// device an epoch behind cannot derive, so such an event peel-fails instead
/// (measured; `tests/classifier.rs` carries that case beside this one). The
/// engine's buffering outcome is the publish-before-apply transition — this
/// device has a commit staged and unresolved, so it may not apply anything
/// until Rule 13 says what happened to it.
///
/// # The second location is the control, and it is what makes the first mean
/// something
///
/// Without it, "the engine did not apply this" would be satisfied by a message
/// the engine could never apply — a corrupt payload, a foreign group, a screen
/// that rejected it. The same sender mints the same shape again once the commit
/// is confirmed, and that one MUST apply.
///
/// # Where the held message goes
///
/// It is RELEASED by the resolution itself. The driver's confirm ends in the
/// engine's replay, which re-ingests everything the window buffered — and the
/// engine delivers that at most once, writing the content row terminal in the
/// same breath, so a resolution that folded the batch without persisting would
/// lose the fix for good. Canary 4 reads the device's own last-known store
/// immediately afterwards, which is the surface a caller reads a peer's
/// position from.
///
/// What it still does not claim is a re-delivery through the SUBSCRIPTION
/// plane: nothing re-requests the event, and the gap leaves no gating row for a
/// cursor to be read against (which is why the S6 row is structural-only).
///
/// Canary 5 is the other half of the same resolution. A confirm discharges any
/// removal obligation it applies, and a session that ends still owing one
/// reports the circle as unrecoverable — so an arm that left one behind would
/// be manufacturing the very wedge the obligation exists to make loud.
async fn commit_gap<T: TimelineSink, L: LogDrain>(
    world: &mut ScenarioWorld<T, L>,
    stager: DeviceTag,
    speaker: DeviceTag,
    classified: &mut Vec<undecryptable::Verdict>,
) -> Result<usize, RigError> {
    let circle_tag = world.circles().first().ok_or(RigError::ShapeMismatch)?.tag;
    let group = world.circle(circle_tag)?.mls_group_id().clone();
    let mut urls = world.relay_urls();
    urls.push("wss://s19-commit-gap.example.com".to_owned());
    let mut canaries = 0_usize;

    // The gap: the ADMIN stages a commit under its record and sends nothing
    // yet — the admin because a relay-list commit is an admin operation, so
    // the device that can be put into a publish-before-apply transition is the
    // one that can commit. Staged by the product's staging call rather than
    // through `relay_update`, because that drives the commit in the same call
    // and the whole point here is the window in which it is not yet resolved.
    world.note_routing_of(&group, &urls);
    let change = world
        .device(stager)?
        .manager()?
        .update_circle_relays_staging(&group, &urls, WallClock.now_ms())
        .await
        .map_err(|_| RigError::Core(Step::StageCommit))?;
    if change.commit.is_none() {
        return Err(RigError::Core(Step::StageCommit));
    }

    // Never published: an event the engine has already ingested cannot be
    // classified afterwards, because the store answers a second look with a
    // stale-already-seen outcome and the gap would read as a duplicate. One
    // event, one ingest, one call.
    let during = mint_probe(world, speaker, circle_tag, ProbeToken::mint(19, 5)).await?;
    let before = deliveries_for(world.device(stager)?, circle_tag);

    // 1. The gap has a NAME. `CommitGap` is the engine's own buffering outcome,
    //    which is what tells a caller to wait rather than to treat the message
    //    as junk.
    let gap = undecryptable::classify(world.device(stager)?, &during, StoredRow::Unknown).await?;
    classified.push(gap);
    if gap == undecryptable::Verdict::CommitGap {
        canaries += 1;
    }

    // 2. …and nothing was handed to the application: a message the engine may
    //    not apply yet must not reach a caller that would draw it on a map.
    world.drain_buses();
    if deliveries_for(world.device(stager)?, circle_tag) == before {
        canaries += 1;
    }

    // The transition ends the only way Rule 13 allows: the product's driver
    // sends the recorded commit and confirms it on an acknowledgement that
    // reached us.
    let epoch_staged = epoch_of(world, stager, &group).await?;
    let _ = world.resume(stager).await?;
    if epoch_of(world, stager, &group).await? <= epoch_staged
        || !crate::rig::no_pending_fanout(world.device(stager)?).await?
    {
        // Nothing was acked, so the transition never ended — the arm would be
        // grading a world it did not reach.
        return Err(RigError::PublishNeverAcked);
    }

    // 4. The held message is RELEASED by the resolution, and it is released to
    //    the surface a caller reads a peer's position from. The engine hands a
    //    replayed message back exactly once, so "later" is not an option: if it
    //    is not in the store the instant the confirm returns, it is gone.
    let ngid = *world.circle(circle_tag)?.nostr_group_id();
    let speaker_hex = world.device(speaker)?.keys.public_key().to_hex();
    let released = world
        .device(stager)?
        .manager()?
        .snapshot_last_known_for_circle(&ngid, WallNow::now().secs())
        .map_err(|_| RigError::Core(Step::OpenStore))?
        .iter()
        .any(|row| row.sender_pubkey == speaker_hex);
    if released {
        canaries += 1;
    }

    // 5. …and the resolution left no device with a commit still pending on its
    //    relays: a record a duplicate or a reorder left standing would hold
    //    that circle's sends for as long as it stood.
    let mut settled = true;
    for device in world.devices() {
        settled &= crate::rig::no_pending_fanout(device).await?;
    }
    if settled {
        canaries += 1;
    }

    // 3. The control: the same sender, the same shape, once the transition is
    //    over. This one must APPLY, or the gap above said nothing about the
    //    transition and everything about the message. The speaker first follows
    //    the commit off its own live plane — MDK v0.10.4 holds a peer commit for
    //    its quiescence window, and a send inside it is deferred.
    let target = epoch_of(world, stager, &group).await?;
    if !await_condition(bounds::round_trip(Recovery::Undisturbed), || async {
        Ok(epoch_of(world, speaker, &group).await? == target)
    })
    .await?
    {
        return Err(RigError::Unhealable);
    }
    let after = mint_probe(world, speaker, circle_tag, ProbeToken::mint(19, 6)).await?;
    let applied =
        undecryptable::classify(world.device(stager)?, &after, StoredRow::Unknown).await?;
    classified.push(applied);
    if applied == undecryptable::Verdict::Applied {
        canaries += 1;
    }
    Ok(canaries)
}

/// One device's epoch for `group`.
async fn epoch_of<T: TimelineSink, L: LogDrain>(
    world: &ScenarioWorld<T, L>,
    device: DeviceTag,
    group: &haven_core::nostr::mls::types::GroupId,
) -> Result<u64, RigError> {
    world
        .device(device)?
        .manager()?
        .group_epoch(group)
        .await
        .map_err(|_| RigError::Core(Step::ReadEpoch))
}

/// Encrypts one probe WITHOUT publishing it.
async fn mint_probe<T: TimelineSink, L: LogDrain>(
    world: &ScenarioWorld<T, L>,
    sender: DeviceTag,
    circle: CircleTag,
    probe: ProbeToken,
) -> Result<Event, RigError> {
    let group = world.circle(circle)?.mls_group_id().clone();
    let device = world.device(sender)?;
    device
        .manager()?
        .seal_location_for_test(&group, &probe.as_location())
        .await
        .map(|(event, _, _)| event)
        .map_err(|_| RigError::Core(Step::Publish))
}

/// Encrypts one probe and publishes it, waiting for a witnessed acknowledgement.
async fn publish_probe<T: TimelineSink, L: LogDrain>(
    world: &ScenarioWorld<T, L>,
    sender: DeviceTag,
    circle: crate::rig::CircleTag,
    probe: ProbeToken,
) -> Result<Event, RigError> {
    let group = world.circle(circle)?.mls_group_id().clone();
    let device = world.device(sender)?;
    let (event, _, _) = device
        .manager()?
        .seal_location_for_test(&group, &probe.as_location())
        .await
        .map_err(|_| RigError::Core(Step::Publish))?;
    if world
        .publish_witnessed(sender, std::slice::from_ref(&event))
        .await?
        .is_none()
    {
        // Nothing was acked, so nothing is stored to be duplicated or
        // reordered, and every later observation would be about an empty page.
        return Err(RigError::WelcomeNeverAcked);
    }
    Ok(event)
}

/// What `act` returned, and the order in which `probes` from `sender` reached
/// `receiver`'s application while it ran and afterwards, within `bound`.
///
/// The bus is subscribed BEFORE `act` starts: a broadcast receiver sees only
/// what is sent after it subscribes, and the receiver's engine can hand a
/// location up before a publish that waits on every relay returns — read the
/// other way round, a delivery reads as none (S19 `duplicate-replay`, weekly
/// run 47684299763).
async fn arrivals_while<T: TimelineSink, L: LogDrain, R>(
    world: &mut ScenarioWorld<T, L>,
    (sender, receiver, circle): (DeviceTag, DeviceTag, CircleTag),
    probes: &[ProbeToken],
    bound: Duration,
    act: impl AsyncFnOnce(&mut ScenarioWorld<T, L>) -> Result<R, RigError>,
) -> Result<(R, Vec<usize>), RigError> {
    let sender_hex = world.device(sender)?.pubkey_hex();
    let group_routing = *world.circle(circle)?.nostr_group_id();
    let mut bus = world.device(receiver)?.engine()?.bus().subscribe();
    let acted = act(world).await?;
    let order = arrival_order(&mut bus, &group_routing, &sender_hex, probes, bound).await;
    Ok((acted, order))
}

/// The order in which `probes` arrived on `bus`, as indices into `probes`.
///
/// Returns as soon as every probe has arrived, or when the bound elapses with
/// whatever did. An arrival nobody can attribute is not counted.
async fn arrival_order(
    bus: &mut Receiver<LiveSyncEvent>,
    group_routing: &[u8; 32],
    sender_pubkey_hex: &str,
    probes: &[ProbeToken],
    bound: Duration,
) -> Vec<usize> {
    let started = Instant::now();
    let mut order: Vec<usize> = Vec::with_capacity(probes.len());
    let mut ticker = tokio::time::interval(ARRIVAL_POLL);
    ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        loop {
            match bus.try_recv() {
                Ok(LiveSyncEvent::Location {
                    ref nostr_group_id,
                    ref sender_pubkey,
                    ref content,
                    ..
                }) => {
                    if nostr_group_id.as_slice() != group_routing.as_slice()
                        || sender_pubkey != sender_pubkey_hex
                    {
                        continue;
                    }
                    if let Some(index) = probes.iter().position(|probe| probe.carried_by(content)) {
                        if !order.contains(&index) {
                            order.push(index);
                        }
                    }
                }
                Ok(_) => {}
                // The events are gone; reporting the order from a truncated
                // read would be reporting an order that was never observed.
                Err(TryRecvError::Lagged(_)) => return order,
                Err(TryRecvError::Empty | TryRecvError::Closed) => break,
            }
        }
        if order.len() == probes.len() || started.elapsed() >= bound {
            return order;
        }
        ticker.tick().await;
    }
}

/// How many `EVENT` frames one plane wrote towards `device`'s own endpoint
/// for `event`.
fn delivered_to<T: TimelineSink, L: LogDrain>(
    world: &ScenarioWorld<T, L>,
    plane: RelayTag,
    device: DeviceTag,
    event: &EventId,
) -> Result<usize, RigError> {
    Ok(world
        .relays()
        .iter()
        .find(|candidate| candidate.tag() == plane)
        .ok_or(RigError::UnknownTarget)?
        .ledger()
        .delivered_to_count(device, event))
}

/// How many `EOSE` frames one plane wrote towards the client.
fn eose<T: TimelineSink, L: LogDrain>(
    world: &ScenarioWorld<T, L>,
    plane: RelayTag,
) -> Result<usize, RigError> {
    Ok(world
        .relays()
        .iter()
        .find(|candidate| candidate.tag() == plane)
        .ok_or(RigError::UnknownTarget)?
        .ledger()
        .eose())
}

/// Applies one fault to one plane.
async fn apply<T: TimelineSink, L: LogDrain>(
    world: &mut ScenarioWorld<T, L>,
    tag: RelayTag,
    fault: Fault,
) -> Result<(), RigError> {
    world
        .relays_mut()
        .iter_mut()
        .find(|plane| plane.tag() == tag)
        .ok_or(RigError::UnknownTarget)?
        .apply(fault)
        .await
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::time::{Instant, MissedTickBehavior};

    use super::{arrivals_while, publish_probe, ScenarioWorld, ARMS, ARRIVAL_POLL};
    use crate::nemesis::types::Schedule;
    use crate::oracle::{bounds, ProbeToken, Recovery};
    use crate::profiles::WorldShape;
    use crate::rig::doubles::{RecordingTimeline, StubDrain};
    use crate::rig::{CircleTag, DeviceTag, RigError, SimWorld};
    use crate::scenarios::deliveries_for;

    type World = ScenarioWorld<RecordingTimeline, StubDrain>;

    /// Whether `device` folds a delivery for `circle` above `above` within
    /// `bound`, read off the world's own bus subscription — the one taken at
    /// engine start, so it cannot miss what the engine has handed up.
    async fn handed_up(
        world: &mut World,
        device: DeviceTag,
        circle: CircleTag,
        above: u64,
        bound: Duration,
    ) -> Result<bool, RigError> {
        let started = Instant::now();
        let mut ticker = tokio::time::interval(ARRIVAL_POLL);
        ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            world.drain_buses();
            if deliveries_for(world.device(device)?, circle) > above {
                return Ok(true);
            }
            if started.elapsed() >= bound {
                return Ok(false);
            }
            ticker.tick().await;
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_location_handed_up_before_the_publish_returns_still_counts_as_arrived() {
        // The weekly world's order, forced by state rather than drawn by
        // timing: the act does not return until the receiver's engine has
        // already handed the probe to its application.
        let shape = WorldShape {
            members: 2,
            circles: 1,
            relays: 1,
            account_relays: 1,
            profile_relays: 0,
        };
        let mut world: World = SimWorld::build(
            &shape,
            Schedule::new(Vec::new()),
            crate::relay::planes_for(&shape)
                .await
                .expect("the relay planes start"),
            RecordingTimeline::default(),
            StubDrain::default(),
        )
        .await
        .expect("the world builds");
        let (sender, receiver) = (DeviceTag::new(0), DeviceTag::new(1));
        let circle = world.circles().first().expect("a circle").tag;
        let probe = ProbeToken::mint(19, 7);
        let bound = bounds::round_trip(Recovery::Undisturbed);

        let (already, order) = arrivals_while(
            &mut world,
            (sender, receiver, circle),
            &[probe],
            bound,
            async |world| {
                world.drain_buses();
                let before = deliveries_for(world.device(receiver)?, circle);
                publish_probe(world, sender, circle, probe).await?;
                handed_up(world, receiver, circle, before, bound).await
            },
        )
        .await
        .expect("the act runs");

        assert!(
            already,
            "the premise: the receiver handed the probe up before the arrival read began"
        );
        assert!(
            order == [0],
            "a location handed up while the publish was still waiting on its relays \
             must read as arrived, not as never delivered"
        );
        world.teardown().await.expect("teardown");
    }

    #[test]
    fn every_delivery_arm_breaks_one_plane_behaviour_and_demands_both_halves() {
        // The commit-gap arm is not one of these: its gap is a state of the
        // INGESTER, so it breaks no delivery, re-opens no subscription, and
        // is held to the terms in the test below instead.
        for arm in ARMS.iter().filter(|arm| arm.label != "commit-gap") {
            assert!(
                arm.floor.faults_applied == 1,
                "{} applies exactly one delivery fault",
                arm.label
            );
            assert!(
                arm.floor.canaries_caught >= 2,
                "{} must observe the fault on the wire AND the application's answer",
                arm.label
            );
            assert!(
                arm.resubscribes,
                "{} re-opens a subscription, so the ladder is in its bound",
                arm.label
            );
        }
    }

    #[test]
    fn the_reordering_arm_needs_two_stored_locations() {
        // One location cannot be delivered out of order, so the arm's delivery
        // floor is what stops it being satisfied by a single page.
        assert!(ARMS[1].floor.deliveries_observed >= 2);
    }

    #[test]
    fn only_the_commit_gap_arm_commits_and_it_breaks_no_delivery() {
        // The gap arm is the only one that commits: its gap IS a commit staged
        // and unresolved, and the epoch moves when that commit is confirmed.
        // The other three are pure delivery faults, which advance nothing and
        // stage nothing.
        assert_eq!(ARMS[0].floor.epochs_crossed, 0);
        assert_eq!(ARMS[1].floor.epochs_crossed, 0);
        assert_eq!(ARMS[2].floor.epochs_crossed, 0);
        assert_eq!(ARMS[3].floor.epochs_crossed, 1);
        assert!(
            ARMS[3].floor.faults_applied == 0,
            "a transition of this device's own is not something a relay does"
        );
        assert!(
            ARMS[3].floor.canaries_caught == 5,
            "the named gap, nothing handed to the application while it stands, \
             the held message RELEASED into the last-known store the instant \
             the transition ends, nobody left owing a removal publish, and the \
             same shape applying afterwards"
        );
    }
}
