//! Waits that end on a signal of the live plane, and events dated by the
//! test. No helper here sleeps or polls.
//!
//! For the signals the product already gives, bound them with [`within`]:
//! `LiveSyncCore::settles_until_for_test` (a REQ answered to its end),
//! `follows_ended_for_test` (a routing follow), `ScriptedRelay::until_answered`
//! (a REQ served), `RecordingFront::{wait_for, wait_closed}` (a frame, a
//! socket's end).

use std::future::Future;
use std::time::Duration;

use haven_core::relay::live_sync::LiveSyncEvent;
use nostr::prelude::{Event, EventBuilder, EventId, FinalizeEvent as _, Keys, Timestamp};
use tokio::sync::broadcast::{error::RecvError, Receiver};

use super::drive::is_at;
use super::CircleMember;

/// How long a signal may take on a loaded machine before the test fails.
const BUDGET: Duration = Duration::from_mins(1);

/// `signal`, or a failure that says `what` never came.
///
/// Replaces a bounded poll of a condition that has a signal. Not for a
/// paused runtime with a real socket: an idle one jumps to the budget's end.
///
/// # Panics
///
/// When the signal does not come within a budget no passing run nears.
pub async fn within<T>(what: &str, signal: impl Future<Output = T>) -> T {
    tokio::time::timeout(BUDGET, signal)
        .await
        .unwrap_or_else(|_| panic!("{what} never came"))
}

/// Everything `bus` says up to and including the location `sender` sealed at
/// `latitude`.
///
/// Replaces a window of wall clock in a "nothing happened" proof: send the
/// event under test, then a genuine location over the same subscription; the
/// ingest worker is serial, so once the location is handed on, the event
/// before it has been taken in and what the worker writes for it (row,
/// cursor, bus) is written. Send both once the REQ is answered to its end:
/// what a relay sends before its `EOSE` is taken in as one batch, in an order
/// of the engine's.
///
/// What the worker handed on is not waited for: a drive of the session's
/// drive task, a routing follow, and an advance the engine still owes may
/// come later. So this alone does not prove that nothing was *sent*. Wait for
/// the drives with `processor().for_test().drives_ended(count, bound)` and
/// for a follow with `follows_ended_for_test`, or make a drive of the
/// member's own, and look at the relay then. Assert what `drives_ended`
/// answers: `count` is the total since the session began, and it says `false`
/// when `bound` passes first, so a proof that ignores it can end too early.
///
/// # Panics
///
/// When the bus closes, or dropped something: what it dropped cannot be
/// asserted absent.
pub async fn until_location(
    bus: &mut Receiver<LiveSyncEvent>,
    sender: &CircleMember,
    latitude: f64,
) -> Vec<LiveSyncEvent> {
    let sender = sender.pubkey_hex();
    until(bus, "the sentinel location", |event| {
        matches!(
            event,
            LiveSyncEvent::Location { sender_pubkey, content, .. }
                if *sender_pubkey == sender && is_at(content, latitude)
        )
    })
    .await
}

/// Everything `bus` says up to and including the gift wrap `wrap`: the inbox
/// plane's [`until_location`].
///
/// # Panics
///
/// As [`until_location`].
pub async fn until_welcome(
    bus: &mut Receiver<LiveSyncEvent>,
    wrap: &EventId,
) -> Vec<LiveSyncEvent> {
    until(bus, "the sentinel gift wrap", |event| {
        matches!(
            event,
            LiveSyncEvent::Welcome { gift_wrap_json }
                if Event::from_json(gift_wrap_json).is_ok_and(|event| event.id == *wrap)
        )
    })
    .await
}

async fn until(
    bus: &mut Receiver<LiveSyncEvent>,
    what: &str,
    is_last: impl Fn(&LiveSyncEvent) -> bool + Send + Sync,
) -> Vec<LiveSyncEvent> {
    within(what, async {
        let mut said = Vec::new();
        loop {
            match bus.recv().await {
                Ok(event) => {
                    let last = is_last(&event);
                    said.push(event);
                    if last {
                        return said;
                    }
                }
                Err(RecvError::Lagged(_)) => panic!("the bus dropped events before {what}"),
                Err(RecvError::Closed) => panic!("the bus closed before {what}"),
            }
        }
    })
    .await
}

/// `builder`'s event signed by `keys` and dated `at`.
///
/// Replaces a sleep up to the next second, made so that a second event is
/// dated after the first.
pub fn signed_at(builder: EventBuilder, keys: &Keys, at: Timestamp) -> Event {
    builder.custom_created_at(at).finalize(keys).expect("sign")
}
