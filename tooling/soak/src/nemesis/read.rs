//! A read made into a standing fault, and what it is graded on.
//!
//! A REQ fault ([`REQ_FAULTS`](super::generator::REQ_FAULTS)) acts on a `REQ`
//! or on the page served to one, and the walk ticks through a slot in
//! microseconds with nothing subscribing: left alone, the fault is applied and
//! healed and nothing meets it. So the schedule places an [`Op::Read`] on its
//! tick, and the driver makes it before the next tick can heal anything — S19's
//! and S25's move, through the product's own receive plane and foreground
//! entry: the reader pauses, a peer's fixes are stored on the faulted relay
//! ALONE, and the reader resumes. No other relay holds them, so whatever brings
//! them in — the re-opened `REQ`'s page or the entry pass's fetch by id — went
//! through the fault.
//!
//! # Met, read off the reader's own endpoint
//!
//! The plane's ledger records each frame under the endpoint it was written to,
//! and every device dials its own: a `CLOSED` with the fault's prefix, both
//! fixes written twice, or a page holding both released backwards, each
//! towards the reader. The driver's floor counts a read only when its fault was
//! met, so a read that went around the fault is rc 3, not a pass. Once met, the
//! read heals the fault itself ([`heal`]), so the product's re-issue of what
//! the fault refused finds the relay healed.
//!
//! # Graded at the slot's probe
//!
//! Every fix reaches the reader's application exactly once, within the bound
//! of the recovery the fault forces, from the moment the reader resumed:
//! [`Recovery::Throttled`] for a refusal, which the product re-issues after its
//! backoff and Security Rule 12 makes the refused relay owe what it held;
//! S19's reordering bound for a doubled or reversed page. A fix that never
//! arrives is [`Finding::HeldEventLost`], one that arrives twice
//! [`Finding::HeldEventRepeated`]. The arrivals are collected while the probe
//! round runs, so that wait ends inside the round the budget prices; what
//! comes before it — the pause, the resume, the met check and the entry pass — is
//! priced on its own at [`cost`] (`tests/budget.rs`), and the peer's seal
//! waits out a hold unpriced, as a send's does.

use std::time::Duration;

use haven_core::location::LocationMessage;
use haven_core::nostr::mls::types::GroupId;
use haven_core::relay::fanout::{LocationSeal, SealOutcome};
use haven_core::relay::live_sync::LiveSyncEvent;
use nostr::prelude::{Event, EventId};
use tokio::sync::broadcast::error::TryRecvError;
use tokio::sync::broadcast::Receiver;
use tokio::time::{Instant, MissedTickBehavior};

use crate::nemesis::types::{ByteCap, Fault, Op};
use crate::oracle::{bounds, Finding, ProbeToken, Recovery, Verdict};
use crate::relay::Ledger;
use crate::rig::{
    poll_until, CircleTag, DeviceTag, LogDrain, RelayPlane, RelayTag, RigError, Step, TimelineSink,
};
use crate::scenarios::ScenarioWorld;

/// The round a read's fixes are minted under: no probe round's ordinal, so a
/// fix arriving late can never satisfy a probe.
const READ_ROUND: u32 = 200;

/// Fixes per read: two, the fewest a reversed page can carry out of order.
const FIXES_PER_READ: u32 = 2;

/// How often a read re-checks the ledger or the reader's bus.
const READ_POLL: Duration = Duration::from_millis(10);

/// One read made into a standing fault, waiting to be graded.
pub struct ForcedRead {
    reader: DeviceTag,
    circle: CircleTag,
    fixes: Vec<ProbeToken>,
    sender: String,
    routing: [u8; 32],
    bus: Receiver<LiveSyncEvent>,
    deadline: Instant,
    met: bool,
}

impl ForcedRead {
    /// Makes `reader` read `circle` through `relay` while `fault` stands on
    /// it; `ordinal` keeps this read's fixes apart from every other read's.
    ///
    /// `None` when the peer's seals stayed held past `seal_bound`, with the
    /// reader untouched: the read was not made, so its fault counts as unmet
    /// and the walk's floor answers rc 3 — the run proved too little about
    /// it. A hold that never ends is the send path's own subject, graded by
    /// O2 at the teardown round over every device, not by this read.
    ///
    /// # Errors
    ///
    /// [`RigError::ShapeMismatch`] for a world with no peer to seal the fixes,
    /// otherwise [`RigError`] naming the step that failed.
    pub async fn make<T: TimelineSink, L: LogDrain>(
        world: &mut ScenarioWorld<T, L>,
        (relay, fault): (RelayTag, Fault),
        (reader, circle): (DeviceTag, CircleTag),
        ordinal: u32,
        seal_bound: Duration,
    ) -> Result<Option<Self>, RigError> {
        let tags: Vec<DeviceTag> = world.devices().iter().map(|device| device.tag).collect();
        let at = tags
            .iter()
            .position(|tag| *tag == reader)
            .ok_or(RigError::UnknownTarget)?;
        let peer = tags[(at + 1) % tags.len()];
        if peer == reader {
            return Err(RigError::ShapeMismatch);
        }
        let group = world.circle(circle)?.mls_group_id().clone();
        let routing = *world.circle(circle)?.nostr_group_id();

        let fixes: Vec<ProbeToken> = (0..FIXES_PER_READ)
            .map(|index| ProbeToken::mint(READ_ROUND, ordinal * FIXES_PER_READ + index))
            .collect();
        // Sealed before the reader pauses, so a read not made leaves it as it
        // was. Sealing IS sending, so every relay refuses the peer meanwhile:
        // no store holds a fix until the one below.
        refusing(world, peer, true).await?;
        let deadline = Instant::now() + seal_bound;
        let mut sealed: Vec<Event> = Vec::with_capacity(fixes.len());
        for fix in &fixes {
            let left = deadline.saturating_duration_since(Instant::now());
            match sealed_unheld(world, peer, &group, &fix.as_location(), left).await? {
                Some(event) => sealed.push(event),
                None => break,
            }
        }
        refusing(world, peer, false).await?;
        if sealed.len() != fixes.len() {
            return Ok(None);
        }
        world.device_mut(reader)?.go_offline().await?;
        let plane = world
            .relays()
            .iter()
            .find(|plane| plane.tag() == relay)
            .ok_or(RigError::UnknownTarget)?;
        // On the faulted relay alone, and stored rather than sent there: a
        // send would be a live event, which a reversing plane holds until some
        // later `EOSE` and a doubling one repeats to every subscriber.
        if plane.store(&sealed).await? != sealed.len() {
            return Err(RigError::Core(Step::ApplyFault));
        }
        let ledger = plane.ledger().clone();
        let ids: Vec<EventId> = sealed.iter().map(|event| event.id).collect();
        let closed_before = refusals(&ledger.closed_to(reader), fault);
        let met_now = || met_on(&ledger, reader, fault, &ids, closed_before);

        let bus = world.device(reader)?.engine()?.bus().subscribe();
        let arrivals_due = Instant::now() + bound(fault);
        world.device_mut(reader)?.come_online().await?;
        // Bounded, and in a run whose resume meets the fault it ends at once.
        let met_at_resume = poll_until(bounds::subscribe_ladder(), READ_POLL, || async {
            Ok(met_now())
        })
        .await?
        .is_some();
        if met_at_resume {
            heal(world, relay).await?;
        }
        world.device(reader)?.take_in_replay().await?;
        let met = met_at_resume || met_now();
        if met && !met_at_resume {
            heal(world, relay).await?;
        }

        Ok(Some(Self {
            reader,
            circle,
            fixes,
            sender: world.device(peer)?.pubkey_hex(),
            routing,
            bus,
            deadline: arrivals_due,
            met,
        }))
    }

    /// Whether the read met its fault on the wire.
    #[must_use]
    pub const fn met(&self) -> bool {
        self.met
    }

    /// Reads the reader's bus until every fix has arrived or the deadline
    /// passes, and grades what arrived.
    ///
    /// Ends on the last arrival, not on the deadline: a doubled or reversed
    /// page was taken in whole before the read returned, so a second copy from
    /// it is already on the bus by then, and a refusal's page is a fresh one.
    pub async fn graded(mut self) -> Verdict {
        let mut arrived = vec![0_usize; self.fixes.len()];
        let mut ticker = tokio::time::interval(READ_POLL);
        ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            loop {
                match self.bus.try_recv() {
                    Ok(LiveSyncEvent::Location {
                        ref nostr_group_id,
                        ref sender_pubkey,
                        ref content,
                        ..
                    }) if nostr_group_id.as_slice() == self.routing.as_slice()
                        && *sender_pubkey == self.sender =>
                    {
                        if let Some(index) =
                            self.fixes.iter().position(|fix| fix.carried_by(content))
                        {
                            arrived[index] += 1;
                        }
                    }
                    Ok(_) => {}
                    Err(TryRecvError::Lagged(_)) => {
                        return Verdict::Failed(Finding::DeliveryEvidenceLost { to: self.reader });
                    }
                    Err(TryRecvError::Empty | TryRecvError::Closed) => break,
                }
            }
            if arrived.iter().all(|count| *count > 0) || Instant::now() >= self.deadline {
                break;
            }
            ticker.tick().await;
        }
        let (device, circle) = (self.reader, self.circle);
        if arrived.contains(&0) {
            Verdict::Failed(Finding::HeldEventLost { device, circle })
        } else if arrived.iter().any(|count| *count > 1) {
            Verdict::Failed(Finding::HeldEventRepeated { device, circle })
        } else {
            Verdict::Holds
        }
    }
}

/// The fault a read on this tick is to meet: the scheduled fault `due` holds.
#[must_use]
pub fn fault_due(due: &[Op]) -> Option<(RelayTag, Fault)> {
    due.iter().find_map(|op| match *op {
        Op::Fault { relay, fault } => Some((relay, fault)),
        _ => None,
    })
}

/// Makes every location relay refuse what `peer` sends, or ends that.
///
/// A refused location is over: one attempt per relay and no second one, so
/// nothing of it is left to arrive later. The end puts the peer's own endpoints
/// right, the faulted relay's included: the fault is the reader's to meet.
async fn refusing<T: TimelineSink, L: LogDrain>(
    world: &mut ScenarioWorld<T, L>,
    peer: DeviceTag,
    refuse: bool,
) -> Result<(), RigError> {
    let fault = if refuse {
        Fault::RefuseOversize {
            max_bytes: ByteCap::new(0),
        }
    } else {
        Fault::Heal
    };
    for plane in world.relays_mut() {
        plane.apply_for(peer, fault).await?;
    }
    Ok(())
}

/// `location` sealed by `device` for `group`, and offered to its relays, once
/// nothing holds the circle's seals; or `None` if something still does at
/// `bound`.
///
/// Ticks are counted, not slept through, so a read can land just as a pool
/// reconnect re-issues the peer's REQ, whose stored replay holds every seal
/// for the circle until it is taken in (Security Rule 10,
/// `SendHeld::StoredInput`); the product's answer is to seal once the hold has
/// ended, and the driver's send waits it out the same way. A deferral the waits
/// do not end, and a refusal, are tried again at the poll's pace until `bound`.
///
/// # Errors
///
/// [`RigError`] if `device` has no session or engine.
pub async fn sealed_unheld<T: TimelineSink, L: LogDrain>(
    world: &ScenarioWorld<T, L>,
    device: DeviceTag,
    group: &GroupId,
    location: &LocationMessage,
    bound: Duration,
) -> Result<Option<Event>, RigError> {
    let sender = world.device(device)?;
    let deadline = Instant::now() + bound;
    let left = || deadline.saturating_duration_since(Instant::now());
    let mut ticker = tokio::time::interval(READ_POLL);
    ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        if sender.entry_pass_ended(left()).await?
            && sender.unread_input_taken_in(group, left()).await?
        {
            let before: Vec<EventId> = refused(world, device)
                .iter()
                .map(|event| event.id)
                .collect();
            if let Ok(SealOutcome {
                seal: LocationSeal::Sealed { event, .. },
                ..
            }) = world.offer_fix(device, group, location).await?
            {
                return event
                    .map(|event| *event)
                    .or_else(|| {
                        refused(world, device)
                            .into_iter()
                            .find(|event| !before.contains(&event.id))
                    })
                    .map(Some)
                    .ok_or(RigError::Core(Step::Publish));
            }
        }
        if left().is_zero() {
            return Ok(None);
        }
        ticker.tick().await;
    }
}

/// What the location relays refused of `device`: MDK drops the record of a
/// location every relay refused, and the event with it.
fn refused<T: TimelineSink, L: LogDrain>(
    world: &ScenarioWorld<T, L>,
    device: DeviceTag,
) -> Vec<Event> {
    world
        .relays()
        .iter()
        .flat_map(|plane| plane.ledger().oversized_from(device))
        .collect()
}

/// Whether `ledger` shows `fault` met on `reader`'s own endpoint: a `CLOSED`
/// with its prefix since `closed_before`, every fix written twice, or a page
/// holding them released backwards.
fn met_on(
    ledger: &Ledger,
    reader: DeviceTag,
    fault: Fault,
    ids: &[EventId],
    closed_before: usize,
) -> bool {
    match fault {
        Fault::Closed(_) => refusals(&ledger.closed_to(reader), fault) > closed_before,
        Fault::DoubleEveryEvent => ids.iter().all(|id| ledger.deliveries_to(reader, id) >= 2),
        Fault::ReversePages => ledger.reversed_to(reader, ids),
        _ => false,
    }
}

/// Heals `relay` the moment its read has met the fault, rather than at the
/// slot's heal tick.
///
/// The product re-issues a REQ refused `rate-limited:` or `auth-required:` no
/// sooner than [`bounds::throttled_backoff_floor`] after the refusal, and a
/// fault still standing then refuses the re-issue too, putting the fixes a
/// second backoff past their bound. Healed here, no later than the end of
/// [`take_in_replay`](crate::rig::SimDevice::take_in_replay) after any
/// refusal, every re-issue finds the relay healed. The heal tick then finds
/// nothing standing and heals nothing.
async fn heal<T: TimelineSink, L: LogDrain>(
    world: &mut ScenarioWorld<T, L>,
    relay: RelayTag,
) -> Result<(), RigError> {
    world
        .relays_mut()
        .iter_mut()
        .find(|plane| plane.tag() == relay)
        .ok_or(RigError::UnknownTarget)?
        .apply(Fault::Heal)
        .await
}

/// What one read costs outside the probe round it is graded beside, at the
/// bounds of [`ForcedRead::make`]'s waits.
///
/// The pause's settle (the window alone: the walk commits nothing, so the
/// product's cap for commits that keep arriving is never reached), the
/// resume's subscribe ladder, the met check's poll, which a fault met ends at
/// once, and [`take_in_replay`](crate::rig::SimDevice::take_in_replay)'s
/// backlog wait and entry pass.
#[must_use]
pub fn cost() -> Duration {
    bounds::settle()
        + bounds::subscribe_ladder()
        + bounds::burst_backlog_wait()
        + bounds::round_trip(Recovery::Undisturbed)
        + bounds::subscribe_ladder()
}

/// How long a read's fixes may take to arrive once the reader resumes.
fn bound(fault: Fault) -> Duration {
    match fault {
        Fault::Closed(_) => bounds::round_trip(Recovery::Throttled),
        _ => bounds::round_trip(Recovery::Undisturbed) + bounds::subscribe_ladder(),
    }
}

/// The refusals among `messages` that carry `fault`'s prefix.
fn refusals(messages: &[String], fault: Fault) -> usize {
    let Fault::Closed(prefix) = fault else {
        return 0;
    };
    messages
        .iter()
        .filter(|message| message.starts_with(prefix.as_str()))
        .count()
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use haven_core::relay::live_sync::LiveSyncEvent;
    use tokio::sync::broadcast;
    use tokio::time::Instant;

    use super::{bound, fault_due, refusals, ForcedRead, READ_ROUND};
    use crate::nemesis::generator::REQ_FAULTS;
    use crate::nemesis::types::{ClosedPrefix, Fault, Op};
    use crate::oracle::{bounds, Finding, ProbeToken, Recovery, Verdict};
    use crate::rig::{CircleTag, DeviceTag, RelayTag};

    const ROUTING: [u8; 32] = [4; 32];
    const PEER: &str = "peer";

    /// A read of two fixes whose bus is `bus`, due at `deadline`.
    fn read(bus: broadcast::Receiver<LiveSyncEvent>, deadline: Instant) -> ForcedRead {
        ForcedRead {
            reader: DeviceTag::new(0),
            circle: CircleTag::new(0),
            fixes: vec![
                ProbeToken::mint(READ_ROUND, 0),
                ProbeToken::mint(READ_ROUND, 1),
            ],
            sender: PEER.to_owned(),
            routing: ROUTING,
            bus,
            deadline,
            met: true,
        }
    }

    /// Fix `index` of the read, delivered from `sender` on `routing`.
    fn arrival(index: u32, sender: &str, routing: [u8; 32]) -> LiveSyncEvent {
        LiveSyncEvent::Location {
            nostr_group_id: routing.to_vec(),
            sender_pubkey: sender.to_owned(),
            content: ProbeToken::mint(READ_ROUND, index)
                .as_location()
                .to_string()
                .expect("a location serialises"),
            event_created_at_secs: 0,
        }
    }

    /// The verdict of a read whose bus carried exactly `arrivals`, with
    /// `wait` left before its deadline.
    async fn graded(arrivals: Vec<LiveSyncEvent>, wait: Duration) -> Verdict {
        let (bus, rx) = broadcast::channel(16);
        for event in arrivals {
            bus.send(event).expect("the read is subscribed");
        }
        read(rx, Instant::now() + wait).graded().await
    }

    const HELD: Verdict = Verdict::Failed(Finding::HeldEventLost {
        device: DeviceTag::new(0),
        circle: CircleTag::new(0),
    });

    #[tokio::test]
    async fn a_read_holds_when_each_fix_arrives_once() {
        let verdict = graded(
            vec![arrival(1, PEER, ROUTING), arrival(0, PEER, ROUTING)],
            Duration::from_mins(1),
        )
        .await;
        assert!(
            verdict == Verdict::Holds,
            "out of order, once each, is a held read"
        );
    }

    #[tokio::test]
    async fn a_fix_arriving_twice_is_a_repeated_held_event() {
        let verdict = graded(
            vec![
                arrival(0, PEER, ROUTING),
                arrival(0, PEER, ROUTING),
                arrival(1, PEER, ROUTING),
            ],
            Duration::from_mins(1),
        )
        .await;
        assert!(
            verdict
                == Verdict::Failed(Finding::HeldEventRepeated {
                    device: DeviceTag::new(0),
                    circle: CircleTag::new(0),
                }),
            "a doubled page the product did not de-duplicate reaches the app twice"
        );
    }

    #[tokio::test]
    async fn a_fix_that_never_arrives_is_a_lost_held_event() {
        // Already due, so the grade reads what the bus holds and stops.
        let verdict = graded(vec![arrival(0, PEER, ROUTING)], Duration::ZERO).await;
        assert!(verdict == HELD, "one fix of two arrived");
    }

    #[tokio::test]
    async fn only_the_peers_fixes_in_the_read_circle_count() {
        let verdict = graded(
            vec![
                arrival(0, PEER, ROUTING),
                arrival(1, "another", ROUTING),
                arrival(1, PEER, [5; 32]),
            ],
            Duration::ZERO,
        )
        .await;
        assert!(
            verdict == HELD,
            "a fix carried by another sender or another circle is not the read's"
        );
    }

    #[tokio::test]
    async fn a_bus_that_lagged_cannot_say_what_arrived() {
        let (bus, rx) = broadcast::channel(1);
        for event in [arrival(0, PEER, ROUTING), arrival(1, PEER, ROUTING)] {
            bus.send(event).expect("the read is subscribed");
        }
        let verdict = read(rx, Instant::now()).graded().await;
        assert!(
            verdict
                == Verdict::Failed(Finding::DeliveryEvidenceLost {
                    to: DeviceTag::new(0)
                }),
            "an arrival the bus dropped is evidence lost, not a fix lost"
        );
    }

    #[test]
    fn every_read_waits_inside_the_probe_round_it_is_graded_beside() {
        // The arrivals are collected while the slot's probe round runs, and
        // the budget prices that round at `Reconnect`: a read bound above it
        // would be a wait nothing priced.
        for fault in REQ_FAULTS {
            assert!(bound(fault) <= bounds::round_trip(Recovery::Reconnect));
        }
        assert_eq!(
            bound(Fault::Closed(ClosedPrefix::AuthRequired)),
            bounds::round_trip(Recovery::Throttled),
            "a refusal is re-issued after the product's throttle backoff"
        );
    }

    #[test]
    fn a_met_fault_is_healed_before_the_product_can_re_issue_what_it_refused() {
        // The resume's poll heals a refusal it sees at once; one it does not
        // see came later, inside `take_in_replay`, which ends no later than
        // its backlog wait and entry pass. Both must end before the soonest
        // throttled re-issue, or that re-issue meets the fault again and the
        // fixes land a second backoff past `bound`.
        assert!(
            bounds::burst_backlog_wait() + bounds::round_trip(Recovery::Undisturbed)
                < bounds::throttled_backoff_floor()
        );
    }

    #[test]
    fn a_refusal_counts_only_under_its_own_prefix() {
        let messages = vec![
            "rate-limited: too many REQs".to_owned(),
            "auth-required: sign in".to_owned(),
            "rate-limited: too many REQs".to_owned(),
        ];
        assert_eq!(
            refusals(&messages, Fault::Closed(ClosedPrefix::RateLimited)),
            2
        );
        assert_eq!(
            refusals(&messages, Fault::Closed(ClosedPrefix::AuthRequired)),
            1
        );
        assert_eq!(refusals(&messages, Fault::DoubleEveryEvent), 0);
    }

    #[test]
    fn the_fault_a_read_meets_is_the_one_scheduled_on_its_tick() {
        let relay = RelayTag::new(1);
        let due = [
            Op::Fault {
                relay,
                fault: Fault::ReversePages,
            },
            Op::Read {
                device: DeviceTag::new(0),
                circle: crate::rig::CircleTag::new(0),
            },
        ];
        assert_eq!(fault_due(&due), Some((relay, Fault::ReversePages)));
        assert_eq!(fault_due(&due[1..]), None);
    }
}
