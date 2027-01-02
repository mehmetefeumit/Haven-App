//! How long a receive pass waits for the engine's own deadlines in place,
//! what it leaves to a drive, and how a receive plane takes each of its holds.
//!
//! Under MDK's pinned convergence policy v1 a received commit is `Buffered`
//! until its convergence pass closes, `V1_SETTLEMENT_QUIESCENCE_MS` after the
//! last convergence-relevant input, and a peer's `SelfRemove` is committed
//! only once a delay MDK draws per device and proposal has passed. Neither is
//! signalled in the ingest's own effects: the runtime reports them only as
//! cutoffs. The first is waited for in place ([`receive_retick_after`]), the
//! second by the live session's drive timer ([`departure_wait_ms`]): held in
//! place, it would keep a second leave, and everything else, unread.
//!
//! # Rule 15
//!
//! NEVER add a `log_alias` circle handle to a line about a re-tick. Each is a
//! per-circle ACTIVITY signal the moment one is attached — "circle#a91f3c
//! re-ticked six times" says a leave cascade is running there — which is
//! exactly what a handle is supposed to make unsayable.

use std::time::Duration;

use cgka_traits::storage::ConvergencePassStorage as _;

use crate::nostr::mls::types::{AccountDeviceEffects, GroupId};
use crate::nostr::mls::{
    fold_effects, receive_retick_after, still_owes_advance, ChangeNote, Held, HoldGate, Receive,
    ReceiveState, SessionHost,
};
use crate::relay::runtime_transport::DriveMode;

/// How many times a receive path re-advances a group the engine still owes a
/// deadline before yielding for this pass.
///
/// The bound on how long one membership change holds a receive pass: a
/// permanent bound, not a stop-gap. It caps the in-place waits for a deadline
/// the engine announces for good and, times the pinned quiescence, is the
/// fold's budget (`relay::fanout::FOLD_BUDGET_MS`). MDK's own host spins at a
/// 10 ms clamp instead (`marmot-app` `client/sync.rs`, T-SCHEDULER).
pub const MAX_CONVERGENCE_RETICKS: usize = 6;

/// The furthest-off engine deadline a receive pass waits for in place.
///
/// One pinned quiescence window, which covers a pass's close. A later
/// deadline — a pass pushed out by a stream of inputs, a deferred-peel
/// retry — is left for the next wake.
pub const RECEIVE_RETICK_HORIZON: Duration =
    Duration::from_millis(cgka_engine::canonicalization::V1_SETTLEMENT_QUIESCENCE_MS);

/// The groups a receive pass re-ticks next and how long it waits first.
///
/// Every group the last batch left owing an advance, plus every group it just
/// advanced that the runtime still owes a deadline within
/// [`RECEIVE_RETICK_HORIZON`]. The wait is the nearest such deadline, or none.
///
/// A circle left with nothing but the removal of a member who left, not yet
/// due, is not re-ticked: MDK names it again at every advance until then, so
/// each would end as the last did. The removal is a drive's to make
/// ([`departure_wait_ms`]).
///
/// A hold that may not send re-ticks only a circle that still owes inbound
/// work: MDK has no advance that leaves its queue of changes alone, and names
/// a circle again each time one is staged and undone
/// (T-RECEIVE-ONLY-ADVANCE).
pub fn next_receive_retick(
    rx: &mut Receive<'_>,
    host: &SessionHost,
    advanced: &[GroupId],
    mut owing: Vec<GroupId>,
) -> (Vec<GroupId>, Duration) {
    let full = host.gate().mode() == Some(DriveMode::Full);
    owing.retain(|gid| still_owes_advance(rx, gid) || (full && !awaits_only_a_departure(rx, gid)));
    let mut deadlines = Vec::with_capacity(advanced.len());
    for gid in advanced {
        if let Some(after) = receive_retick_after(rx, gid) {
            deadlines.push(after);
            if !owing.contains(gid) {
                owing.push(gid.clone());
            }
        }
    }
    (owing, deadlines.into_iter().min().unwrap_or(Duration::ZERO))
}

/// Whether all an advance of `group` would come to, beside its inbound work,
/// is the removal of a member who left that is not yet due: no change is
/// queued.
fn awaits_only_a_departure(rx: &mut Receive<'_>, group: &GroupId) -> bool {
    scheduled_departure_ms(rx, group).is_some_and(|delay| delay > 0)
        && matches!(
            rx.local(Some(group), |rt| rt.has_queued_outbound_intents(group)),
            Ok(false)
        )
}

/// How long until MDK has the removal of a member who left `group` due;
/// `None` when it has none scheduled, or cannot say.
pub fn scheduled_departure_ms(rx: &mut Receive<'_>, group: &GroupId) -> Option<u64> {
    rx.local(Some(group), |rt| {
        rt.scheduled_self_remove_auto_commit_delay_ms(group)
    })
    .ok()
    .flatten()
}

/// How long until a drive could make the removal MDK has scheduled for
/// `group` ([`unhindered_departure_ms`]); `None` too when the hold `rx` may
/// not begin a commit.
pub fn departure_wait_ms(rx: &mut Receive<'_>, host: &SessionHost, group: &GroupId) -> Option<u64> {
    if host.gate().mode() != Some(DriveMode::Full) {
        return None;
    }
    unhindered_departure_ms(rx, host, group)
}

/// How long until MDK has the removal it scheduled for `group` due
/// ([`scheduled_departure_ms`]), whatever the hold `rx` may send.
///
/// `None` when it has none, or when the circle would not make this one. It
/// would not while its routing collides with another circle's, while it waits
/// after a refusal (T-REFUSED-REMAKE), or while MDK has something to do first:
/// a convergence pass open or parked, input to resolve, a send that holds up
/// what follows it. A copy owed to a second relay holds up nothing.
///
/// The pass is read from the store: MDK's own reader of its cutoff may open
/// one.
pub fn unhindered_departure_ms(
    rx: &mut Receive<'_>,
    host: &SessionHost,
    group: &GroupId,
) -> Option<u64> {
    if routing_collided(host, group) || host.gate().commit_wait(group).is_some() {
        return None;
    }
    scheduled_departure_ms(rx, group).filter(|_| {
        matches!(rx.has_pending_convergence_inputs(group), Ok(false))
            && host
                .store()
                .convergence_pass(group)
                .is_ok_and(|pass| !pass.is_some_and(|pass| pass.is_active()))
            && matches!(
                rx.local(Some(group), |rt| {
                    rt.queued_outbound_intents_blocked_by_fanouts(group)
                }),
                Ok(false)
            )
    })
}

/// Whether `group`'s routing collides with another circle's, or the notes
/// cannot say: its sends are held, so no removal is staged for it.
fn routing_collided(host: &SessionHost, group: &GroupId) -> bool {
    host.notes().stands(group, ChangeNote::RoutingCollision) != Some(false)
}

/// Owes the next plane that drains every group a drain leaves unfinished.
///
/// That is each one `pending` still names — cut by the drain's deadline or
/// out of the deadlines it may wait out — and each one it advanced that the
/// runtime still owes work it named no deadline for ([`still_owes_advance`]):
/// an advance whose pass was not yet settled returns without naming its group
/// again. The next plane takes them ([`ReceiveState::take_owed_advance`]).
pub fn owe_unfinished(
    rx: &mut Receive<'_>,
    state: &ReceiveState,
    mut pending: Vec<GroupId>,
    advanced: &[GroupId],
) {
    for group_id in advanced {
        if !pending.contains(group_id) && still_owes_advance(rx, group_id) {
            pending.push(group_id.clone());
        }
    }
    state.owe_advance(&pending);
}

/// A receive plane's hold through `gate`, and what the hold owed before the
/// plane's own calls (see [`begin_hold`]).
///
/// # Errors
///
/// [`Held`] while the open's pass over the store is unfinished.
pub async fn plane_hold<'h>(
    host: &'h SessionHost,
    state: &ReceiveState,
    gate: impl Into<HoldGate> + Send,
) -> Result<(Receive<'h>, AccountDeviceEffects), Held> {
    let mut rx = host.receive(gate).await?;
    let owed = begin_hold(&mut rx, host, state).await;
    Ok((rx, owed))
}

/// What every hold a plane takes is owed before its own calls, folded.
///
/// That is the drain an earlier hold left unfinished when a runtime call of
/// its own was dropped, then what holds drained beyond their callers' calls
/// ([`ReceiveState::fold_asked_again`]). The events are the plane's to
/// deliver, as an advance's are.
pub async fn begin_hold(
    rx: &mut Receive<'_>,
    host: &SessionHost,
    state: &ReceiveState,
) -> AccountDeviceEffects {
    let mut owed = AccountDeviceEffects::default();
    if host.take_redrain_owed() {
        if let Ok(drained) = rx.drain_events().await {
            state.fold(rx, host, &drained);
            fold_effects(rx, host, &drained);
            owed.absorb_account_effects(drained);
        }
    }
    let asked = state.fold_asked_again(rx, host);
    fold_effects(rx, host, &asked);
    owed.absorb_account_effects(asked);
    owed
}
