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
//! met, so a read that went around the fault is rc 3, not a pass.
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
//! round runs, so the wait ends inside the round the budget already prices.

use std::time::Duration;

use haven_core::relay::live_sync::LiveSyncEvent;
use nostr::{Event, EventId};
use tokio::sync::broadcast::error::TryRecvError;
use tokio::sync::broadcast::Receiver;
use tokio::time::{Instant, MissedTickBehavior};

use crate::nemesis::types::{Fault, Op};
use crate::oracle::{bounds, Finding, ProbeToken, Recovery, Verdict};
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
    /// # Errors
    ///
    /// [`RigError::ShapeMismatch`] for a world with no peer to seal the fixes,
    /// otherwise [`RigError`] naming the step that failed.
    pub async fn make<T: TimelineSink, L: LogDrain>(
        world: &mut ScenarioWorld<T, L>,
        (relay, fault): (RelayTag, Fault),
        (reader, circle): (DeviceTag, CircleTag),
        ordinal: u32,
    ) -> Result<Self, RigError> {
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

        world.device_mut(reader)?.go_offline().await?;
        let fixes: Vec<ProbeToken> = (0..FIXES_PER_READ)
            .map(|index| ProbeToken::mint(READ_ROUND, ordinal * FIXES_PER_READ + index))
            .collect();
        let mut sealed: Vec<Event> = Vec::with_capacity(fixes.len());
        for fix in &fixes {
            let (event, _, _) = world
                .device(peer)?
                .manager()?
                .seal_location_for_test(&group, &fix.as_location())
                .await
                .map_err(|_| RigError::Core(Step::Publish))?;
            sealed.push(event);
        }
        let plane = world
            .relays()
            .iter()
            .find(|plane| plane.tag() == relay)
            .ok_or(RigError::UnknownTarget)?;
        // On the faulted relay alone, and stored rather than published: a
        // publish would be a live event, which a reversing plane holds until
        // some later `EOSE` and a doubling one repeats to every subscriber.
        if plane.store(&sealed).await? != sealed.len() {
            return Err(RigError::Core(Step::ApplyFault));
        }
        let closed_before = refusals(&plane.ledger().closed_to(reader), fault);

        let bus = world.device(reader)?.engine()?.bus().subscribe();
        let deadline = Instant::now() + bound(fault);
        world.device_mut(reader)?.come_online().await?;
        world.device(reader)?.take_in_replay().await?;

        let ids: Vec<EventId> = sealed.iter().map(|event| event.id).collect();
        let ledger = world
            .relays()
            .iter()
            .find(|plane| plane.tag() == relay)
            .ok_or(RigError::UnknownTarget)?
            .ledger();
        // Bounded, and in a run that meets the fault it ends at once: the
        // frame was written before the product took in what it carried.
        let met = poll_until(bounds::subscribe_ladder(), READ_POLL, || async {
            Ok(match fault {
                Fault::Closed(_) => refusals(&ledger.closed_to(reader), fault) > closed_before,
                Fault::DoubleEveryEvent => {
                    ids.iter().all(|id| ledger.deliveries_to(reader, id) >= 2)
                }
                Fault::ReversePages => ledger.reversed_to(reader, &ids),
                _ => false,
            })
        })
        .await?
        .is_some();

        Ok(Self {
            reader,
            circle,
            fixes,
            sender: world.device(peer)?.pubkey_hex(),
            routing,
            bus,
            deadline,
            met,
        })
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
    use super::{bound, fault_due, refusals};
    use crate::nemesis::generator::REQ_FAULTS;
    use crate::nemesis::types::{ClosedPrefix, Fault, Op};
    use crate::oracle::{bounds, Recovery};
    use crate::rig::{DeviceTag, RelayTag};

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
