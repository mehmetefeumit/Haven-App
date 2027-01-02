//! Haven's own NIP-77 pass: a by-id recovery of what a relay holds of a
//! circle's window and this device lacks, inside wakes the app already has.
//!
//! # What a relay learns
//!
//! Each session advertises an EMPTY set — its opening message is always
//! `6100000200` and it never sends a fingerprint — as a dry run in the
//! download direction, which sends no REQ and no EVENT
//! ([`RelayManager::neg_remote_ids`]). A local set would tell the relay which
//! ids the device holds, ids the relay never stored included: negentropy
//! sends a range of fewer than 32 items as raw ids. The device diffs the
//! relay's ids against MDK's inventory locally and asks THAT relay alone, by
//! id, for what it lacks: the relay learns which of its own events in the
//! window the device does not hold, and by complement which it does — nothing
//! about any other circle, and nothing it does not itself store. No relay's
//! answer is merged with another's, and the two rotations move here, outside
//! the network call (`docs/MDK_UPSTREAM_TRACKER.md` T-NIP77-DRIVER).
//!
//! # When it runs
//!
//! At most [`NEG_ROUTES_PER_PASS`] routings per pass, and a pass only
//! [`NEG_PASS_SPACING_MS`] after the last one began: inside a background
//! burst before its seal, once at a live foreground entry, and inside a
//! catch-up sweep. Never on a timer of its own.
//!
//! # What a pass waits on
//!
//! Nothing wraps a pass in a deadline, because the sink's ingests are runtime
//! calls that are never cut. Each wait a pass makes itself ends without one:
//! the dial at the pool's connection timeout, every session and by-id answer
//! at the route's [`NEG_ROUTE_WAIT`], and the hold its events are ordered in
//! when the holds ahead of it end.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use nostr::prelude::{Event, EventId, RelayUrl};
use rand::RngCore;
use tokio::time::Instant;

use super::runtime_transport::DriveMode;
use super::RelayManager;
use crate::nostr::mls::types::GroupId;
use crate::nostr::mls::{
    order_for_ingest, reconciliation_inventory, screen_before_auth, IngestClass, ReceiveState,
    SessionHost,
};

/// How long one routing's session and its by-id fetch may take.
pub const NEG_ROUTE_WAIT: Duration = Duration::from_secs(2);
/// How long a relay has to answer the opening message before the session is
/// given up.
pub const NEG_NEGOTIATION_WAIT: Duration = Duration::from_millis(500);
/// The session filter's `limit`, and the size of an answer read as capped.
///
/// MDK's inventory ceiling per route (`storage-sqlite`
/// `TRANSPORT_RECONCILIATION_MAX_ITEMS_PER_ROUTE`).
pub const NEG_SET_LIMIT: usize = 16_384;
/// Ids asked for by id per relay per pass.
pub const NEG_REPLAY_BATCH: usize = 128;
/// Routings one pass reconciles.
pub const NEG_ROUTES_PER_PASS: usize = 4;
/// Haven's own spacing between the starts of two passes.
///
/// MDK's ten-second quantum is a budget for one whole pass (`marmot-app`
/// `TRANSPORT_RECONCILIATION_QUANTUM`); a burst's budget is shorter, so Haven
/// runs the routes of a pass at once and spaces the passes.
pub const NEG_PASS_SPACING_MS: u64 = 10_000;
/// How far back a session asks: MDK's retention window, read off the local
/// clock alone.
pub const NEG_WINDOW_SECS: u64 = storage_sqlite::TRANSPORT_RECONCILIATION_RETENTION_SECS;

/// How many records of one routing pass between two forgettings of what is
/// due ([`NegMemo::resolve`]).
const NEG_MEMO_SWEEP: usize = 1_024;

/// What one routing's judged ids are cut to once past [`NEG_SET_LIMIT`].
const NEG_MEMO_LOW_WATER: usize = NEG_SET_LIMIT / 4 * 3;

/// The texts the SDK gives an explicit refusal of NIP-77 (nostr-sdk's
/// "negentropy not supported" error; negentropy's
/// `Error::UnsupportedProtocolVersion`). Compared, never kept or logged
/// (Security Rule 15).
const NEG_REFUSALS: [&str; 2] = [
    "negentropy not supported",
    "server does not support our negentropy protocol version",
];

/// One relay's answer to a session. No formatter: it holds event ids.
pub(crate) enum NegAnswer {
    /// The relay's ids for the window, fewer than [`NEG_SET_LIMIT`].
    Complete(HashSet<EventId>),
    /// As many ids as the limit, or more: a relay that applied the limit
    /// returned the newest of a larger set, and says nothing of the rest.
    /// Kept to the [`NEG_SET_LIMIT`] lowest ids.
    Saturated(HashSet<EventId>),
    /// The relay refused NIP-77 outright.
    Unsupported,
    /// Anything else: no answer in time, a socket that went away, a refusal
    /// of this one session.
    Failed,
}

impl NegAnswer {
    /// The answer a session that ended with `remote` gives.
    pub(crate) fn from_remote(remote: HashSet<EventId>) -> Self {
        if remote.len() < NEG_SET_LIMIT {
            return Self::Complete(remote);
        }
        let mut lowest: Vec<EventId> = remote.into_iter().collect();
        lowest.sort_unstable();
        lowest.truncate(NEG_SET_LIMIT);
        Self::Saturated(lowest.into_iter().collect())
    }

    /// The answer a session the SDK failed with `text` gives.
    pub(crate) fn from_failure(text: &str) -> Self {
        if NEG_REFUSALS.contains(&text) {
            Self::Unsupported
        } else {
            Self::Failed
        }
    }
}

/// One routing of one circle that a pass reconciles: a routing id and the
/// relays it is listed at. No formatter: relay URLs and a group id.
#[derive(Clone)]
pub(crate) struct NegRoute {
    pub group_id: GroupId,
    pub routing_id: [u8; 32],
    pub relays: Vec<String>,
}

/// What a pass keeps for the life of the process. Nothing here is ever sent.
/// No formatter: relay URLs and event ids.
#[derive(Default)]
pub(crate) struct NegMemo {
    /// Relays that refused NIP-77 outright; skipped from then on. A relay
    /// that only failed to answer is never here.
    unsupported: HashSet<String>,
    /// When the last pass began, in wall-clock milliseconds: a process the
    /// operating system suspended is not held to a spacing it slept through.
    pass_began_ms: Option<u64>,
    /// The routing the last pass ended on: the next begins after it. `None`
    /// until a process's first pass. Kept here, for the life of the process:
    /// MDK's store has no cursor a host running its own pass can read or
    /// move ([`Self::take_routes`]).
    route_after: Option<[u8; 32]>,
    /// Per routing id: the last id of the by-id batch last asked for, which
    /// the next batch begins after; absent until the routing's first batch
    /// in a process ([`Self::take_batches`]).
    replay_after: HashMap<[u8; 32], EventId>,
    /// The pass clock a test set, in place of the wall clock.
    #[cfg(any(test, feature = "test-utils"))]
    pass_clock_ms: Option<u64>,
    /// Per routing id: ids this device has judged, each with the second at
    /// which it may be forgotten — taken in by the engine, or refused by
    /// Haven's screen before authentication.
    resolved: HashMap<[u8; 32], HashMap<EventId, u64>>,
    /// Per routing id and relay: ids that relay reported and did not serve
    /// when asked by id, in a finished answer that served none of the ids it
    /// was asked for.
    unserved: HashMap<([u8; 32], String), HashSet<EventId>>,
}

impl NegMemo {
    /// Whether a pass may begin at `now_ms`, which it then does.
    pub(crate) fn begin_pass(&mut self, now_ms: u64) -> bool {
        if self
            .pass_began_ms
            .is_some_and(|began| now_ms >= began && now_ms - began < NEG_PASS_SPACING_MS)
        {
            return false;
        }
        self.pass_began_ms = Some(now_ms);
        true
    }

    /// The clock a pass's spacing is read on.
    // `self` is read under a test's clock; the lint sees the other build.
    #[cfg_attr(not(any(test, feature = "test-utils")), allow(clippy::unused_self))]
    fn pass_now_ms(&self) -> u64 {
        #[cfg(any(test, feature = "test-utils"))]
        if let Some(set) = self.pass_clock_ms {
            return set;
        }
        u64::try_from(crate::util::unix_now_millis()).unwrap_or(0)
    }

    /// The routes of one pass: `routes`, sorted by routing id, rotated to
    /// start after the routing the last pass ended on and cut to
    /// [`NEG_ROUTES_PER_PASS`]. The rotation moves before any network I/O, so
    /// a pass cut short cannot pin the routes behind it. A process's first
    /// pass starts at the position `drawn` gives among them ([`position`]):
    /// were it always the lowest routing id, a process that lives for one
    /// pass would never reach a fifth routing (tracker
    /// T-NIP77-ROTATION-MEMORY).
    fn take_routes(
        &mut self,
        mut routes: Vec<NegRoute>,
        drawn: impl FnOnce() -> u64,
    ) -> Vec<NegRoute> {
        let start = self.route_after.map_or_else(
            || position(drawn(), routes.len()),
            |after| {
                routes
                    .iter()
                    .position(|route| route.routing_id > after)
                    .unwrap_or(0)
            },
        );
        routes.rotate_left(start);
        routes.truncate(NEG_ROUTES_PER_PASS);
        if let Some(last) = routes.last() {
            self.route_after = Some(last.routing_id);
        }
        routes
    }

    /// Each relay's by-id batch of `missing` for `routing_id` ([`batches`]),
    /// begun after the batch last asked for — at what `drawn` gives for the
    /// routing's first in a process ([`BatchStart::Drawn`]) — and whether
    /// every id was asked of the relay that reported it. The rotation moves
    /// before the fetch, so a fetch cut short is not what the next pass asks
    /// first.
    fn take_batches<'a>(
        &mut self,
        routing_id: [u8; 32],
        missing: &[(&'a String, HashSet<EventId>)],
        drawn: impl FnOnce() -> u64,
    ) -> (Asks<'a>, bool) {
        let start = self.replay_after.get(&routing_id).map_or_else(
            || BatchStart::Drawn(drawn()),
            |after| BatchStart::After(*after),
        );
        let (asks, last, every_one) = batches(missing, start);
        if let Some(last) = last {
            self.replay_after.insert(routing_id, last);
        }
        (asks, every_one)
    }

    /// Records `id` of `routing_id` as judged, until `forget_at` (seconds).
    /// What is due is forgotten every [`NEG_MEMO_SWEEP`] records, and past
    /// [`NEG_SET_LIMIT`] the soonest due go first, down to
    /// [`NEG_MEMO_LOW_WATER`] at once, so the sort is paid once per quarter
    /// of the cap and not per record: a forgotten id costs one more ask,
    /// never a hold.
    pub(crate) fn resolve(
        &mut self,
        routing_id: [u8; 32],
        id: EventId,
        forget_at: u64,
        now_secs: u64,
    ) {
        let judged = self.resolved.entry(routing_id).or_default();
        judged.insert(id, forget_at);
        if judged.len().is_multiple_of(NEG_MEMO_SWEEP) {
            judged.retain(|_, at| *at > now_secs);
        }
        if judged.len() > NEG_SET_LIMIT {
            let mut by_end: Vec<(u64, EventId)> =
                judged.iter().map(|(id, at)| (*at, *id)).collect();
            by_end.sort_unstable();
            for (_, id) in by_end.iter().take(judged.len() - NEG_MEMO_LOW_WATER) {
                judged.remove(id);
            }
        }
    }

    /// What each relay of `route` reported, in `answers`, that this device
    /// lacks — not `held` (MDK's inventory, the refused ledger), not judged
    /// here, not one that relay already failed to serve — and whether every
    /// relay answered in full and under the limit. A relay that refused
    /// NIP-77 outright is written off for the process.
    fn lacked<'r>(
        &mut self,
        route: &'r NegRoute,
        answers: Vec<NegAnswer>,
        skipped: &[bool],
        now_secs: u64,
        held: &dyn Fn(&EventId) -> bool,
    ) -> (Vec<(&'r String, HashSet<EventId>)>, bool) {
        self.forget_expired(&route.routing_id, now_secs);
        let mut whole = true;
        let mut missing = Vec::new();
        for ((relay, answer), skip) in route.relays.iter().zip(answers).zip(skipped) {
            let remote = match answer {
                NegAnswer::Complete(remote) => remote,
                NegAnswer::Saturated(remote) => {
                    whole = false;
                    remote
                }
                NegAnswer::Unsupported => {
                    whole = false;
                    if !skip {
                        self.unsupported.insert(relay_key(relay));
                    }
                    continue;
                }
                NegAnswer::Failed => {
                    whole = false;
                    continue;
                }
            };
            let unserved = self
                .unserved
                .entry((route.routing_id, relay_key(relay)))
                .or_default();
            unserved.retain(|id| remote.contains(id));
            let unserved = unserved.clone();
            let lacked: HashSet<EventId> = remote
                .into_iter()
                .filter(|id| {
                    !held(id) && !unserved.contains(id) && !self.is_resolved(&route.routing_id, id)
                })
                .collect();
            missing.push((relay, lacked));
        }
        (missing, whole)
    }

    /// What the by-id answers in `fetched` bring for the engine, and whether
    /// every relay finished its answers in time. The ids [`fetch_asks`] found
    /// a relay does not serve are that relay's unserved ids; an event Haven's
    /// screen refuses is judged here and not handed on.
    fn judge(
        &mut self,
        route: &NegRoute,
        fetched: Fetched<'_>,
        now_secs: u64,
    ) -> (Vec<Event>, bool) {
        let mut events: Vec<Event> = Vec::new();
        let mut drained = true;
        for (relay, served, unserved) in fetched {
            match unserved {
                Some(unserved) => self
                    .unserved
                    .entry((route.routing_id, relay_key(relay)))
                    .or_default()
                    .extend(unserved),
                None => drained = false,
            }
            for event in served {
                if events.iter().any(|kept| kept.id == event.id) {
                    continue;
                }
                if screen_before_auth(&event).is_ok() {
                    events.push(event);
                } else {
                    self.resolve(
                        route.routing_id,
                        event.id,
                        forget_at(&event, now_secs),
                        now_secs,
                    );
                }
            }
        }
        (events, drained)
    }

    fn forget_expired(&mut self, routing_id: &[u8; 32], now_secs: u64) {
        if let Some(judged) = self.resolved.get_mut(routing_id) {
            judged.retain(|_, forget_at| *forget_at > now_secs);
        }
    }

    /// How many routings hold judged ids.
    #[cfg(test)]
    pub(crate) fn judged_routings(&self) -> usize {
        self.resolved.len()
    }

    pub(crate) fn is_resolved(&self, routing_id: &[u8; 32], id: &EventId) -> bool {
        self.resolved
            .get(routing_id)
            .is_some_and(|judged| judged.contains_key(id))
    }
}

/// The second at which a judged `event` may be forgotten: its NIP-40
/// expiration, or the end of the window, whichever is sooner.
pub(crate) fn forget_at(event: &Event, now_secs: u64) -> u64 {
    let window_end = now_secs.saturating_add(NEG_WINDOW_SECS);
    event
        .tags
        .expiration()
        .map_or(window_end, |expires| expires.as_secs().min(window_end))
}

/// The relay key the memo is read under: the parsed URL, or the string as
/// given when it does not parse.
fn relay_key(relay: &str) -> String {
    RelayUrl::parse(relay).map_or_else(|_| relay.to_string(), |url| url.to_string())
}

/// What a routing's pass established, in the only terms a catch-up window
/// may compose on. No formatter: two absolute instants.
#[derive(Clone, Copy)]
pub(crate) struct NegCoverage {
    /// The session filter's `since`, a local clock reading.
    pub since_secs: i64,
    /// The session filter's `until`, read off the local clock before the
    /// first session opened.
    pub until_secs: i64,
    /// Every relay of the routing answered in full and under the limit,
    /// every id any of them reported and this device lacked was asked of the
    /// relay that reported it until a finished answer served none of what was
    /// left, and the engine now holds, or the refused ledger owes, everything
    /// that came back.
    pub whole: bool,
}

impl NegCoverage {
    /// Whether this pass covers `[since_secs, ceiling_secs]` whole.
    pub(crate) const fn covers(&self, since_secs: i64, ceiling_secs: i64) -> bool {
        self.whole && self.since_secs <= since_secs && self.until_secs >= ceiling_secs
    }
}

/// Where a pass's recovered events are taken in. The catch-up sweep's sink
/// records what each says about its cursor; the live plane's ingests on the
/// worker's own path.
#[async_trait::async_trait]
pub(crate) trait NegSink: Sync {
    /// Takes `events` of `route`, already in ingest order, in; answers
    /// whether the engine now holds, or the refused ledger owes, every one.
    async fn take_in(&self, route: &NegRoute, events: Vec<(IngestClass, Event)>) -> bool;

    /// Whether the wake this sink serves still stands: read before the pass
    /// dials, and before each fetch. The live plane's ends with its lifecycle.
    fn stands(&self) -> bool {
        true
    }
}

/// Holds `group_id`'s sends while what a pass fetched is not yet taken in
/// (Security Rule 10), released however the pass ends.
struct UnreadHold<'a> {
    state: &'a ReceiveState,
    group_id: GroupId,
}

impl<'a> UnreadHold<'a> {
    fn take(state: &'a ReceiveState, group_id: &GroupId) -> Self {
        state.hold_live_replay(group_id);
        Self {
            state,
            group_id: group_id.clone(),
        }
    }
}

impl Drop for UnreadHold<'_> {
    fn drop(&mut self) {
        self.state.release_live_replay(&self.group_id);
    }
}

/// A draw off the operating system's generator: where a process's first
/// rotation starts ([`position`]). Never sent.
fn drawn() -> u64 {
    rand::rngs::OsRng.next_u64()
}

/// The position `draw` gives among `len` items in their order. A position
/// and not a point among the items' ids, so every item is as likely as any
/// other to fall in the stretch that begins there, whatever the ids are.
fn position(draw: u64, len: usize) -> usize {
    u64::try_from(len)
        .ok()
        .and_then(|len| draw.checked_rem(len))
        .and_then(|at| usize::try_from(at).ok())
        .unwrap_or(0)
}

/// Sets the clock `state`'s passes read their spacing on; tests only.
#[cfg(any(test, feature = "test-utils"))]
pub fn set_pass_clock_for_test(state: &ReceiveState, now_ms: u64) {
    state.neg_memo().pass_clock_ms = Some(now_ms);
}

/// Sets the routing `state`'s next pass begins after, in place of the
/// position a process's first pass draws; tests only.
#[cfg(any(test, feature = "test-utils"))]
pub fn set_route_after_for_test(state: &ReceiveState, after: [u8; 32]) {
    state.neg_memo().route_after = Some(after);
}

/// Begins a pass over `routes` if the spacing allows: the routes,
/// deduplicated, taken in rotation ([`NegMemo::take_routes`]). Empty when no
/// pass may begin.
pub(crate) fn begin_pass(state: &ReceiveState, mut routes: Vec<NegRoute>) -> Vec<NegRoute> {
    routes.sort_by_key(|route| route.routing_id);
    routes.dedup_by_key(|route| route.routing_id);
    routes.retain(|route| !route.relays.is_empty());
    if routes.is_empty() {
        return Vec::new();
    }
    let mut memo = state.neg_memo();
    let now_ms = memo.pass_now_ms();
    if !memo.begin_pass(now_ms) {
        return Vec::new();
    }
    memo.take_routes(routes, drawn)
}

/// Runs every route of a pass at once, on `relays`, each within
/// [`NEG_ROUTE_WAIT`] of its sessions opening; what comes back goes to `sink`.
/// Every relay is dialled before any session opens.
pub(crate) async fn run_pass(
    relays: &RelayManager,
    host: &SessionHost,
    state: &ReceiveState,
    routes: &[NegRoute],
    sink: &dyn NegSink,
) {
    let mut every: Vec<String> = routes
        .iter()
        .flat_map(|route| route.relays.iter().cloned())
        .collect();
    every.sort();
    every.dedup();
    if !sink.stands() {
        return;
    }
    relays.neg_prepare(&every).await;
    futures::future::join_all(
        routes
            .iter()
            .map(|route| reconcile_route(relays, host, state, route, sink)),
    )
    .await;
}

/// Reconciles one route, its relays already dialled: one session per relay,
/// then a by-id fetch from each relay of what it reported and this device
/// lacks, taken in through `sink`.
pub(crate) async fn reconcile_route(
    relays: &RelayManager,
    host: &SessionHost,
    state: &ReceiveState,
    route: &NegRoute,
    sink: &dyn NegSink,
) -> NegCoverage {
    let until = u64::try_from(crate::util::unix_now_secs()).unwrap_or(0);
    let since = until.saturating_sub(NEG_WINDOW_SECS);
    let mut coverage = NegCoverage {
        since_secs: i64::try_from(since).unwrap_or(i64::MAX),
        until_secs: i64::try_from(until).unwrap_or(i64::MAX),
        whole: false,
    };
    let Some(inventory) = reconciliation_inventory(host, &route.routing_id, until) else {
        return coverage;
    };
    let ends = Instant::now() + NEG_ROUTE_WAIT;
    let skipped: Vec<bool> = {
        let memo = state.neg_memo();
        route
            .relays
            .iter()
            .map(|relay| memo.unsupported.contains(&relay_key(relay)))
            .collect()
    };
    let answers: Vec<NegAnswer> = futures::future::join_all(route.relays.iter().zip(&skipped).map(
        |(relay, skip)| async move {
            if *skip {
                NegAnswer::Unsupported
            } else {
                relays
                    .neg_remote_ids(&route.routing_id, relay, since, until, ends)
                    .await
            }
        },
    ))
    .await;
    let owed = state.refused_owes(&route.group_id);
    let (missing, mut whole) = state
        .neg_memo()
        .lacked(route, answers, &skipped, until, &|id| {
            inventory.contains(id) || owed.contains(id)
        });
    if missing.iter().all(|(_, lacked)| lacked.is_empty()) {
        coverage.whole = whole;
        return coverage;
    }
    let (asks, every_one) = state
        .neg_memo()
        .take_batches(route.routing_id, &missing, drawn);
    whole &= every_one;
    if !sink.stands() {
        return coverage;
    }
    let _unread = UnreadHold::take(state, &route.group_id);
    let fetched = fetch_asks(relays, route, asks, ends, sink).await;
    let now_secs = u64::try_from(crate::util::unix_now_secs()).unwrap_or(0);
    let (mut events, all_drained) = state.neg_memo().judge(route, fetched, now_secs);
    whole &= all_drained;
    events.sort_by_key(|event| (event.created_at, event.id));
    if !events.is_empty() {
        whole &= match ordered(host, state, route, events).await {
            Some(ordered) => sink.take_in(route, ordered).await,
            None => false,
        };
    }
    coverage.whole = whole;
    coverage
}

/// `events` of `route` in the order the engine is to take them in
/// ([`order_for_ingest`]), read in a hold that begins nothing
/// ([`DriveMode::FinishOnly`]) whatever the wake has come to: the sink holds
/// the commits among them unread before it reads whether its wake stands.
/// `None` while the session refuses the hold, and what is not ordered is not
/// taken in: unordered, a commit could go in before the proposal it commits.
async fn ordered(
    host: &SessionHost,
    state: &ReceiveState,
    route: &NegRoute,
    events: Vec<Event>,
) -> Option<Vec<(IngestClass, Event)>> {
    let mut rx = host.receive(DriveMode::FinishOnly).await.ok()?;
    Some(order_for_ingest(&mut rx, state, &route.group_id, events))
}

/// The ids each relay is asked for by id.
type Asks<'a> = Vec<(&'a String, Vec<EventId>)>;

/// Where a relay's by-id batch begins among the ids it lacks, in their order.
#[derive(Clone, Copy)]
enum BatchStart {
    /// After this id: the route's one rotation point.
    After(EventId),
    /// After the id at the position this draw gives among that relay's own
    /// ids ([`position`]): a routing's first batch in a process.
    Drawn(u64),
}

/// Each relay's own by-id batch, begun at `start` among its own ids — a
/// relay reporting any number of ids cannot crowd another relay's out — and
/// the point to keep: where the relay that got least far stopped, so every
/// relay's next batch begins past what it was asked this time. Last, whether
/// every id was asked of the relay that reported it.
fn batches<'a>(
    missing: &[(&'a String, HashSet<EventId>)],
    start: BatchStart,
) -> (Asks<'a>, Option<EventId>, bool) {
    let mut asks = Vec::new();
    let (mut slowest, mut furthest): (Option<EventId>, Option<EventId>) = (None, None);
    for (relay, lacked) in missing {
        let mut sorted: Vec<EventId> = lacked.iter().copied().collect();
        sorted.sort_unstable();
        let after = match start {
            BatchStart::After(id) => Some(id),
            BatchStart::Drawn(draw) => sorted.get(position(draw, sorted.len())).copied(),
        };
        let batch = after.map_or_else(Vec::new, |after| choose(&sorted, after));
        let Some(last) = batch.last().copied() else {
            continue;
        };
        furthest = furthest.max(Some(last));
        if batch.len() < sorted.len() {
            slowest = Some(slowest.map_or(last, |seen| seen.min(last)));
        }
        asks.push((*relay, batch));
    }
    (asks, slowest.or(furthest), slowest.is_none())
}

/// Each relay's by-id answers: the events it served, and the ids it does not
/// serve — `None` unless it finished every answer in time.
type Fetched<'a> = Vec<(&'a String, Vec<Event>, Option<Vec<EventId>>)>;

/// Asks each relay for its batch, by id, under the route's deadline.
///
/// A finished answer that brought some of the ids it was asked for proves
/// nothing about the rest: a relay may cut it at a cap of its own below the
/// `limit` asked (strfry's `maxFilterLimit`) and still end it with `EOSE`. What
/// it left out is asked for again, of that relay alone, until a finished
/// answer brings none of it. An answer holds only ids it was asked for
/// ([`super::catchup::fetch_ids`]), so each ask is a strict subset of the last
/// and the asks end. Each ask, a re-ask included, is made only while `sink`'s
/// wake stands: a pause that lands between two sends no more.
async fn fetch_asks<'a>(
    relays: &RelayManager,
    route: &NegRoute,
    asks: Asks<'a>,
    ends: Instant,
    sink: &dyn NegSink,
) -> Fetched<'a> {
    let routing_hex = hex::encode(route.routing_id);
    let asking = asks.into_iter().map(|(relay, mut asked)| {
        let routing_hex = routing_hex.as_str();
        async move {
            let mut served = Vec::new();
            while Instant::now() < ends && sink.stands() {
                let Some(outcome) = tokio::time::timeout_at(
                    ends,
                    super::catchup::fetch_ids(
                        relays,
                        &asked,
                        Some(routing_hex),
                        std::slice::from_ref(relay),
                    ),
                )
                .await
                .ok()
                .and_then(|outcomes| outcomes.into_iter().next())
                .filter(|outcome| outcome.drained) else {
                    break;
                };
                let before = asked.len();
                asked.retain(|id| !outcome.events.iter().any(|event| event.id == *id));
                served.extend(outcome.events);
                if asked.is_empty() || asked.len() == before {
                    return (relay, served, Some(asked));
                }
            }
            (relay, served, None)
        }
    });
    futures::future::join_all(asking).await
}

/// At most [`NEG_REPLAY_BATCH`] of `sorted`, starting after `after` and
/// wrapping, so a batch the engine keeps refusing cannot starve the ids
/// behind it.
fn choose(sorted: &[EventId], after: EventId) -> Vec<EventId> {
    let mut ids = sorted.to_vec();
    if !ids.is_empty() {
        let start = ids.partition_point(|id| *id <= after) % ids.len();
        ids.rotate_left(start);
    }
    ids.truncate(NEG_REPLAY_BATCH);
    ids
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex, PoisonError};

    use futures::{SinkExt, StreamExt};
    use nostr::prelude::{EventBuilder, FinalizeEvent, Keys, Kind, Tag, Timestamp};
    use tempfile::TempDir;
    use tokio::net::TcpListener;
    use tokio_tungstenite::tungstenite::Message;

    use super::*;
    use crate::circle::CircleManager;
    use crate::nostr::mls::types::GroupIdExt as _;

    const ROUTING: [u8; 32] = [0x3d; 32];

    fn id(seed: u16) -> EventId {
        let mut bytes = [0u8; 32];
        bytes[..2].copy_from_slice(&seed.to_be_bytes());
        EventId::from_byte_array(bytes)
    }

    #[test]
    fn an_answer_at_the_limit_is_saturated_and_kept_to_the_lowest_ids() {
        let under: HashSet<EventId> = (0..10).map(id).collect();
        assert!(
            matches!(NegAnswer::from_remote(under), NegAnswer::Complete(set) if set.len() == 10)
        );
        let at: HashSet<EventId> = (0..u16::try_from(NEG_SET_LIMIT + 5).unwrap())
            .map(id)
            .collect();
        let NegAnswer::Saturated(kept) = NegAnswer::from_remote(at) else {
            panic!("an answer at or past the limit is never complete");
        };
        assert_eq!(kept.len(), NEG_SET_LIMIT);
        assert!(kept.contains(&id(0)));
        assert!(!kept.contains(&id(u16::try_from(NEG_SET_LIMIT).unwrap())));
    }

    #[test]
    fn only_the_pools_two_refusal_texts_read_as_unsupported() {
        for refusal in NEG_REFUSALS {
            assert!(matches!(
                NegAnswer::from_failure(refusal),
                NegAnswer::Unsupported
            ));
        }
        for other in [
            "timeout",
            "relay not connected",
            "unsupported negentropy protocol version",
            "negentropy not supported ",
        ] {
            assert!(matches!(NegAnswer::from_failure(other), NegAnswer::Failed));
        }
    }

    #[test]
    fn a_pass_begins_only_its_spacing_after_the_last_one_began() {
        let mut memo = NegMemo::default();
        assert!(memo.begin_pass(100_000));
        assert!(!memo.begin_pass(100_000 + NEG_PASS_SPACING_MS - 1));
        assert!(memo.begin_pass(100_000 + NEG_PASS_SPACING_MS));
        // A clock stepped back is not held to a start it has not reached.
        assert!(memo.begin_pass(50_000));
    }

    #[test]
    fn the_by_id_batch_rotates_after_the_last_one_and_wraps() {
        let sorted: Vec<EventId> = (0..300).map(id).collect();
        let first = choose(&sorted, id(299));
        assert_eq!(first.len(), NEG_REPLAY_BATCH);
        assert_eq!(first[0], id(0));
        let second = choose(&sorted, first[NEG_REPLAY_BATCH - 1]);
        assert_eq!(second[0], id(128));
        let third = choose(&sorted, id(250));
        assert_eq!(third[0], id(251));
        assert_eq!(third[49], id(0), "the batch wraps to the start");
    }

    #[test]
    fn judged_ids_are_forgotten_when_due_and_held_to_the_cap() {
        let mut memo = NegMemo::default();
        let route = [7u8; 32];
        memo.resolve(route, id(1), 10, 0);
        memo.resolve(route, id(2), 30, 0);
        memo.forget_expired(&route, 20);
        assert!(!memo.is_resolved(&route, &id(1)));
        assert!(memo.is_resolved(&route, &id(2)));
        for seed in 0..u16::try_from(NEG_SET_LIMIT + 1).unwrap() {
            memo.resolve(route, id(seed), 1_000 + u64::from(seed), 0);
        }
        assert_eq!(
            memo.resolved[&route].len(),
            12_288,
            "past the cap the memo is cut to three quarters of it at once, so the \
             next quarter's records pay no sort"
        );
        assert!(
            !memo.is_resolved(&route, &id(0)),
            "the soonest due goes first"
        );
        assert!(memo.is_resolved(&route, &id(u16::try_from(NEG_SET_LIMIT).unwrap())));
    }

    /// What a [`Liar`] says.
    #[derive(Clone, Default)]
    struct Lies {
        /// The ids every `NEG-OPEN` is told the relay holds; `None` answers
        /// none.
        reports: Option<Vec<EventId>>,
        /// The events served, as raw JSON, to a REQ that asks for their id.
        serves: Vec<serde_json::Value>,
        /// No by-id answer is ended.
        never_ends: bool,
    }

    /// A loopback relay that tells a NIP-77 session and a by-id REQ what a
    /// test scripted, whatever it holds, and keeps every frame it is sent.
    struct Liar {
        url: String,
        said: Arc<Mutex<Vec<Vec<serde_json::Value>>>>,
    }

    impl Liar {
        async fn start(lies: Lies) -> Self {
            let _ = crate::relay::allow_ws_loopback_for_test();
            let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
            let url = format!("ws://127.0.0.1:{}", listener.local_addr().unwrap().port());
            let said = Arc::new(Mutex::new(Vec::new()));
            let heard = Arc::clone(&said);
            tokio::spawn(async move {
                while let Ok((tcp, _)) = listener.accept().await {
                    tokio::spawn(Self::serve(tcp, lies.clone(), Arc::clone(&heard)));
                }
            });
            Self { url, said }
        }

        async fn serve(
            tcp: tokio::net::TcpStream,
            lies: Lies,
            heard: Arc<Mutex<Vec<Vec<serde_json::Value>>>>,
        ) {
            let Ok(mut socket) = tokio_tungstenite::accept_async(tcp).await else {
                return;
            };
            while let Some(Ok(frame)) = socket.next().await {
                let Message::Text(text) = frame else { continue };
                let message: Vec<serde_json::Value> =
                    serde_json::from_str(&text).expect("a client message is a JSON array");
                heard
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(message.clone());
                let mut replies = Vec::new();
                match (message[0].as_str(), &lies.reports) {
                    (Some("NEG-OPEN"), Some(reports)) => {
                        // Protocol byte, one range to infinity, an `IdList`.
                        let ids: String = reports.iter().map(EventId::to_hex).collect();
                        replies.push(serde_json::json!([
                            "NEG-MSG",
                            message[1],
                            format!("61000002{:02x}{ids}", reports.len())
                        ]));
                    }
                    (Some("REQ"), _) => {
                        let asked = &message[2]["ids"];
                        for event in &lies.serves {
                            if asked
                                .as_array()
                                .is_some_and(|ids| ids.contains(&event["id"]))
                            {
                                replies.push(serde_json::json!(["EVENT", message[1], event]));
                            }
                        }
                        if !lies.never_ends {
                            replies.push(serde_json::json!(["EOSE", message[1]]));
                        }
                    }
                    _ => {}
                }
                for reply in replies {
                    if socket.send(Message::text(reply.to_string())).await.is_err() {
                        return;
                    }
                }
            }
        }

        /// Every frame of `verb` the relay was sent, in order.
        fn heard(&self, verb: &str) -> Vec<Vec<serde_json::Value>> {
            self.said
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .iter()
                .filter(|message| message[0] == verb)
                .cloned()
                .collect()
        }

        /// The ids each REQ the relay was sent asked for, sorted.
        fn asked(&self) -> Vec<Vec<String>> {
            self.heard("REQ")
                .iter()
                .map(|req| {
                    let mut ids: Vec<String> = req[2]["ids"]
                        .as_array()
                        .expect("a by-id REQ")
                        .iter()
                        .map(|id| id.as_str().expect("an id").to_owned())
                        .collect();
                    ids.sort();
                    ids
                })
                .collect()
        }
    }

    /// Records what a pass hands it; `refuses` answers that not every event
    /// was taken in, and its wake stands for `stands_for` reads more.
    struct Taken {
        ids: Mutex<Vec<EventId>>,
        contents: Mutex<Vec<String>>,
        refuses: bool,
        stands_for: std::sync::atomic::AtomicUsize,
    }

    impl Default for Taken {
        fn default() -> Self {
            Self {
                ids: Mutex::default(),
                contents: Mutex::default(),
                refuses: false,
                stands_for: usize::MAX.into(),
            }
        }
    }

    #[async_trait::async_trait]
    impl NegSink for Taken {
        async fn take_in(&self, _route: &NegRoute, events: Vec<(IngestClass, Event)>) -> bool {
            self.ids
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .extend(events.iter().map(|(_, event)| event.id));
            self.contents
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .extend(events.iter().map(|(_, event)| event.content.clone()));
            !self.refuses
        }

        fn stands(&self) -> bool {
            use std::sync::atomic::Ordering;
            self.stands_for
                .try_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                    left.checked_sub(1)
                })
                .is_ok()
        }
    }

    impl Taken {
        fn ids(&self) -> Vec<EventId> {
            self.ids
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
        }

        fn contents(&self) -> Vec<String> {
            self.contents
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
        }
    }

    /// A signed `kind:445` carrying each of `routings` as an `h` tag: one
    /// passes Haven's screen, two do not.
    fn group_event(content: &str, routings: &[[u8; 32]]) -> Event {
        group_event_at(content, routings, Timestamp::now())
    }

    /// [`group_event`], created at `at`.
    fn group_event_at(content: &str, routings: &[[u8; 32]], at: Timestamp) -> Event {
        let mut builder = EventBuilder::new(Kind::Custom(445), content).custom_created_at(at);
        for routing in routings {
            builder = builder.tag(Tag::parse(["h", &hex::encode(routing)]).expect("an h tag"));
        }
        builder.finalize(&Keys::generate()).expect("sign")
    }

    fn json(event: &Event) -> serde_json::Value {
        serde_json::to_value(event).expect("an event is JSON")
    }

    fn route_at(relays: &[&Liar]) -> NegRoute {
        NegRoute {
            group_id: GroupId::from_slice(&[9; 32]),
            routing_id: ROUTING,
            relays: relays.iter().map(|relay| relay.url.clone()).collect(),
        }
    }

    fn device() -> (CircleManager, TempDir) {
        let dir = TempDir::new().expect("a directory");
        let circle =
            CircleManager::new_unencrypted(dir.path(), &Keys::generate()).expect("a manager");
        (circle, dir)
    }

    /// One pass over `route` on a pool of its own.
    async fn pass(circle: &CircleManager, route: &NegRoute, sink: &dyn NegSink) -> NegCoverage {
        let pool = RelayManager::new();
        pool.neg_prepare(&route.relays).await;
        let coverage =
            reconcile_route(&pool, circle.host(), circle.receive_state(), route, sink).await;
        pool.shutdown().await;
        coverage
    }

    fn sorted(mut ids: Vec<EventId>) -> Vec<EventId> {
        ids.sort_unstable();
        ids
    }

    /// The whole of what a relay is told: an opening message that is the
    /// empty set, then one REQ for exactly the ids that relay reported and
    /// this device lacks, under the circle's `#h` — never an id another
    /// relay reported. What comes back is handed on, and the window is whole.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_relay_is_asked_by_id_under_the_circles_h_for_what_it_alone_reported() {
        let (one, two) = (
            group_event("one", &[ROUTING]),
            group_event("two", &[ROUTING]),
        );
        let first = Liar::start(Lies {
            reports: Some(vec![one.id]),
            serves: vec![json(&one)],
            ..Lies::default()
        })
        .await;
        let second = Liar::start(Lies {
            reports: Some(vec![two.id]),
            serves: vec![json(&two)],
            ..Lies::default()
        })
        .await;
        let (circle, _dir) = device();
        let sink = Taken::default();

        let coverage = pass(&circle, &route_at(&[&first, &second]), &sink).await;

        assert!(
            coverage.whole,
            "both relays answered and served what they reported"
        );
        assert_eq!(sorted(sink.ids()), sorted(vec![one.id, two.id]));
        for (relay, own) in [(&first, &one), (&second, &two)] {
            let opens = relay.heard("NEG-OPEN");
            assert_eq!(opens.len(), 1, "one session per relay");
            assert_eq!(
                opens[0][3], "6100000200",
                "the opening message is the empty set"
            );
            assert_eq!(opens[0][2]["#h"], serde_json::json!([hex::encode(ROUTING)]));
            assert_eq!(
                relay.asked(),
                vec![vec![own.id.to_hex()]],
                "a relay is asked for what it reported, and for nothing else",
            );
            let req = &relay.heard("REQ")[0][2];
            assert_eq!(req["#h"], serde_json::json!([hex::encode(ROUTING)]));
            assert_eq!(req["kinds"], serde_json::json!([445]));
            assert_eq!(req["limit"], 1);
            assert!(relay.heard("EVENT").is_empty(), "a pass publishes nothing");
        }
    }

    /// What MDK's inventory holds of the routing, and what the refused
    /// ledger owes the circle, is asked of no relay and holds no window
    /// open: only what the device lacks is fetched.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn what_the_device_holds_or_the_ledger_owes_is_never_asked_for() {
        use cgka_traits::engine::GroupEvent;
        use cgka_traits::ingest::InboundResourceLimit;
        use cgka_traits::MessageId;
        use marmot_session::AccountDeviceEffects;
        use storage_sqlite::{TransportReconciliationItem, TransportReconciliationRoute};

        let (held, owed, lacked) = (
            group_event("held", &[ROUTING]),
            group_event("owed", &[ROUTING]),
            group_event("lacked", &[ROUTING]),
        );
        let relay = Liar::start(Lies {
            reports: Some(vec![held.id, owed.id, lacked.id]),
            serves: vec![json(&held), json(&owed), json(&lacked)],
            ..Lies::default()
        })
        .await;
        let (circle, _dir) = device();
        let route = route_at(&[&relay]);
        circle
            .host()
            .store()
            .app_storage()
            .record_reconciliation_items(std::iter::once((
                &TransportReconciliationRoute::Group(ROUTING),
                &TransportReconciliationItem {
                    event_id: held.id.to_bytes(),
                    created_at: held.created_at.as_secs(),
                },
            )))
            .expect("the inventory row is written");
        {
            let mut rx = circle
                .host()
                .receive(DriveMode::FinishOnly)
                .await
                .expect("a hold");
            let refused = AccountDeviceEffects {
                events: vec![GroupEvent::TransportObjectResourceRefused {
                    group_id: route.group_id.clone(),
                    message_id: MessageId::new(owed.id.to_bytes().to_vec()),
                    resource: InboundResourceLimit::TransportDeferredRetryBudget,
                }],
                ..AccountDeviceEffects::default()
            };
            circle
                .receive_state()
                .fold(&mut rx, circle.host(), &refused);
        }
        let sink = Taken::default();

        let coverage = pass(&circle, &route, &sink).await;

        assert_eq!(relay.asked(), vec![vec![lacked.id.to_hex()]]);
        assert_eq!(sink.ids(), vec![lacked.id]);
        assert!(coverage.whole);
    }

    /// A window is whole only when every relay of the routing answered: one
    /// that answers no session leaves it open, whatever the other served.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_relay_that_answers_no_session_leaves_the_window_open() {
        let one = group_event("one", &[ROUTING]);
        let answers = Liar::start(Lies {
            reports: Some(vec![one.id]),
            serves: vec![json(&one)],
            ..Lies::default()
        })
        .await;
        let silent = Liar::start(Lies::default()).await;
        let (circle, _dir) = device();

        let alone = pass(&circle, &route_at(&[&answers]), &Taken::default()).await;
        assert!(
            alone.whole,
            "premise: the answering relay alone makes it whole"
        );

        let sink = Taken::default();
        let coverage = pass(&circle, &route_at(&[&answers, &silent]), &sink).await;
        assert!(!coverage.whole, "a relay that never answered was counted");
        assert_eq!(
            sink.ids(),
            vec![one.id],
            "what the other served is still taken in"
        );
        assert!(
            silent.asked().is_empty(),
            "a relay that reported nothing is asked nothing"
        );
    }

    /// Every answer but a complete one leaves the window open: a capped one
    /// says nothing of what it left out, a refusal and a failure nothing at
    /// all. Only the refusal writes the relay off.
    #[test]
    fn only_complete_answers_from_every_relay_make_a_window_whole() {
        let relays = [
            "wss://one.example".to_owned(),
            "wss://two.example".to_owned(),
        ];
        let route = NegRoute {
            group_id: GroupId::from_slice(&[9; 32]),
            routing_id: ROUTING,
            relays: relays.to_vec(),
        };
        let complete = || NegAnswer::Complete(HashSet::from([id(1)]));
        let held = |_: &EventId| false;
        let whole = |other: NegAnswer| {
            NegMemo::default()
                .lacked(&route, vec![complete(), other], &[false, false], 0, &held)
                .1
        };
        assert!(whole(complete()));
        assert!(!whole(NegAnswer::Saturated(HashSet::from([id(2)]))));
        assert!(!whole(NegAnswer::Unsupported));
        assert!(!whole(NegAnswer::Failed));

        let mut memo = NegMemo::default();
        let (missing, _) = memo.lacked(
            &route,
            vec![NegAnswer::Failed, NegAnswer::Unsupported],
            &[false, false],
            0,
            &held,
        );
        assert!(missing.is_empty(), "an answer that is none reports nothing");
        assert!(!memo.unsupported.contains(&relay_key(&relays[0])));
        assert!(memo.unsupported.contains(&relay_key(&relays[1])));

        // What a capped answer did report is still asked for.
        let (missing, whole) = memo.lacked(
            &route,
            vec![NegAnswer::Saturated(HashSet::from([id(2)])), complete()],
            &[false, false],
            0,
            &|held| *held == id(1),
        );
        assert!(!whole);
        assert_eq!(missing[0].1, HashSet::from([id(2)]));
        assert!(
            missing[1].1.is_empty(),
            "what the device holds is not lacked"
        );
    }

    /// An id a relay reports and does not serve is asked for again until a
    /// finished answer serves nothing; it is then final for that relay, and
    /// no later pass asks for it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_id_a_finished_answer_left_out_is_final_and_never_asked_again() {
        let (served, withheld) = (
            group_event("served", &[ROUTING]),
            group_event("withheld", &[ROUTING]),
        );
        let relay = Liar::start(Lies {
            reports: Some(vec![served.id, withheld.id]),
            serves: vec![json(&served)],
            ..Lies::default()
        })
        .await;
        let (circle, _dir) = device();
        let route = route_at(&[&relay]);
        let sink = Taken::default();

        let coverage = pass(&circle, &route, &sink).await;
        assert!(
            coverage.whole,
            "the answer that served nothing ended the ask"
        );
        assert_eq!(sink.ids(), vec![served.id]);
        let mut both = vec![served.id.to_hex(), withheld.id.to_hex()];
        both.sort();
        assert_eq!(
            relay.asked(),
            vec![both, vec![withheld.id.to_hex()]],
            "what a partial answer left out is asked for once more, alone",
        );

        // The device never held `served`: only the memo of `withheld` is read.
        let again = pass(&circle, &route, &Taken::default()).await;
        assert!(again.whole);
        assert!(
            relay.asked()[2..]
                .iter()
                .all(|ids| !ids.contains(&withheld.id.to_hex())),
            "an id judged final for the relay was asked for again",
        );
    }

    /// A by-id answer a relay never ends judges nothing final: the window
    /// stays open, and the pass ends by itself at the route's wait.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_answer_a_relay_never_ends_leaves_the_window_open_and_the_pass_bounded() {
        let withheld = group_event("withheld", &[ROUTING]);
        let relay = Liar::start(Lies {
            reports: Some(vec![withheld.id]),
            never_ends: true,
            ..Lies::default()
        })
        .await;
        let (circle, _dir) = device();
        let route = route_at(&[&relay]);
        let pool = RelayManager::new();
        let sink = Taken::default();
        let began = Instant::now();

        run_pass(
            &pool,
            circle.host(),
            circle.receive_state(),
            std::slice::from_ref(&route),
            &sink,
        )
        .await;

        assert!(
            began.elapsed() >= NEG_ROUTE_WAIT,
            "premise: the pass waited the route's wait out",
        );
        let coverage =
            reconcile_route(&pool, circle.host(), circle.receive_state(), &route, &sink).await;
        pool.shutdown().await;
        assert!(!coverage.whole, "an unfinished answer was read as final");
        assert_eq!(
            relay.asked().len(),
            2,
            "an id no finished answer left out is asked for again",
        );
        assert!(sink.ids().is_empty());
    }

    /// A pass whose pool is closed under it, during its session or during its
    /// fetch by id, judges nothing: the window stays open, and the next pass
    /// asks the relay the same again.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_pass_a_close_of_the_pool_cuts_is_asked_again() {
        use crate::relay::send_pool::{CloseUntil, SendPool};
        let withheld = group_event("withheld", &[ROUTING]);
        for (reports, cut_at) in [(None, "NEG-OPEN"), (Some(vec![withheld.id]), "REQ")] {
            let relay = Liar::start(Lies {
                reports,
                never_ends: true,
                ..Lies::default()
            })
            .await;
            let (circle, _dir) = device();
            let route = route_at(&[&relay]);
            let relays = RelayManager::new();
            let pool = SendPool::over(relays.publish_client().clone());
            let sink = Taken::default();

            for asked in 1..=2 {
                relays.neg_prepare(&route.relays).await;
                let pass = reconcile_route(
                    &relays,
                    circle.host(),
                    circle.receive_state(),
                    &route,
                    &sink,
                );
                tokio::pin!(pass);
                tokio::select! {
                    _ = &mut pass => panic!("{cut_at}: the relay was not asked again"),
                    () = async {
                        while relay.heard(cut_at).len() < asked {
                            tokio::task::yield_now().await;
                        }
                    } => {}
                }
                pool.close_when_idle(CloseUntil::Closed).await;
                assert!(!pass.await.whole, "{cut_at}: a cut pass was read as final");
            }
        }
    }

    /// An event a relay serves under an id it does not hash to never reaches
    /// the engine (Security Rule 16): it is dropped before the pass sees it,
    /// as if the relay had withheld it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_forged_event_served_by_id_is_never_handed_on() {
        let genuine = group_event("genuine", &[ROUTING]);
        let mut forged = json(&genuine);
        forged["content"] = "forged".into();
        let relay = Liar::start(Lies {
            reports: Some(vec![genuine.id]),
            serves: vec![forged],
            ..Lies::default()
        })
        .await;
        let (circle, _dir) = device();
        let sink = Taken::default();

        let _ = pass(&circle, &route_at(&[&relay]), &sink).await;

        assert_eq!(relay.asked(), vec![vec![genuine.id.to_hex()]]);
        assert!(
            sink.ids().is_empty(),
            "a forged event was handed to the engine"
        );
        assert!(
            !circle
                .receive_state()
                .neg_memo()
                .is_resolved(&ROUTING, &genuine.id),
            "a forged copy judged the id it claims",
        );
    }

    /// A forged copy under an id the pool has already taken the genuine
    /// event for is dropped all the same (Security Rule 16): an id seen
    /// vouches for no later copy.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_forged_copy_of_an_id_the_pool_has_seen_is_never_handed_on() {
        let genuine = group_event("genuine", &[ROUTING]);
        let mut forged = json(&genuine);
        forged["content"] = "forged".into();
        let honest = Liar::start(Lies {
            reports: Some(vec![genuine.id]),
            serves: vec![json(&genuine)],
            ..Lies::default()
        })
        .await;
        let dishonest = Liar::start(Lies {
            reports: Some(vec![genuine.id]),
            serves: vec![forged],
            ..Lies::default()
        })
        .await;
        let (circle, _dir) = device();
        let (host, state) = (circle.host(), circle.receive_state());
        let pool = RelayManager::new();
        let sink = Taken::default();

        for relay in [&honest, &dishonest] {
            let route = route_at(&[relay]);
            pool.neg_prepare(&route.relays).await;
            let _ = reconcile_route(&pool, host, state, &route, &sink).await;
        }
        pool.shutdown().await;

        assert_eq!(
            dishonest.asked()[0],
            vec![genuine.id.to_hex()],
            "premise: the dishonest relay was asked for the id the pool had seen",
        );
        assert_eq!(
            sink.contents(),
            vec!["genuine".to_owned()],
            "a forged copy of a seen id was handed to the engine",
        );
    }

    /// A circle seals nothing from the moment a pass asks for what it lacks
    /// until that is taken in (Security Rule 10): the hold stands while the
    /// sink takes the events in, and is released when the route ends.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_circle_is_held_unread_until_what_a_pass_fetched_is_taken_in() {
        struct Held<'a> {
            circle: &'a CircleManager,
            seen: Mutex<Vec<bool>>,
        }

        #[async_trait::async_trait]
        impl NegSink for Held<'_> {
            async fn take_in(&self, route: &NegRoute, _events: Vec<(IngestClass, Event)>) -> bool {
                let held = self
                    .circle
                    .receive_state()
                    .holds_unread_input(self.circle.host(), &route.group_id);
                self.seen
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(held);
                true
            }
        }

        let one = group_event("one", &[ROUTING]);
        let relay = Liar::start(Lies {
            reports: Some(vec![one.id]),
            serves: vec![json(&one)],
            ..Lies::default()
        })
        .await;
        let (circle, _dir) = device();
        let route = route_at(&[&relay]);
        let sink = Held {
            circle: &circle,
            seen: Mutex::default(),
        };

        let _ = pass(&circle, &route, &sink).await;

        assert_eq!(
            *sink.seen.lock().unwrap_or_else(PoisonError::into_inner),
            vec![true],
            "the circle was not held while its fetched events were taken in",
        );
        assert!(
            !circle
                .receive_state()
                .holds_unread_input(circle.host(), &route.group_id),
            "the hold outlived the route",
        );
    }

    /// An event Haven's screen refuses is judged under its routing and never
    /// handed on, and no later pass asks for it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_event_the_screen_refuses_is_judged_and_never_asked_for_again() {
        let junk = group_event("junk", &[ROUTING, [0x4e; 32]]);
        let relay = Liar::start(Lies {
            reports: Some(vec![junk.id]),
            serves: vec![json(&junk)],
            ..Lies::default()
        })
        .await;
        let (circle, _dir) = device();
        let route = route_at(&[&relay]);
        let sink = Taken::default();

        let coverage = pass(&circle, &route, &sink).await;
        assert!(coverage.whole, "an event judged final holds no window open");
        assert!(sink.ids().is_empty(), "a screened event was handed on");
        assert!(circle
            .receive_state()
            .neg_memo()
            .is_resolved(&ROUTING, &junk.id));

        let again = pass(&circle, &route, &sink).await;
        assert!(again.whole);
        assert_eq!(relay.asked().len(), 1, "a judged id was asked for again");
    }

    /// A pass whose wake has ended dials nothing; one that ends after the
    /// sessions fetches nothing, and one that ends between two asks makes no
    /// second: each leaves the window open.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_pass_whose_wake_has_ended_dials_fetches_and_asks_no_more() {
        let (served, withheld) = (
            group_event("served", &[ROUTING]),
            group_event("withheld", &[ROUTING]),
        );
        let relay = Liar::start(Lies {
            reports: Some(vec![served.id, withheld.id]),
            serves: vec![json(&served)],
            ..Lies::default()
        })
        .await;
        let (circle, _dir) = device();
        let route = route_at(&[&relay]);
        let ended_after = |reads: usize| Taken {
            stands_for: reads.into(),
            ..Taken::default()
        };

        let pool = RelayManager::new();
        run_pass(
            &pool,
            circle.host(),
            circle.receive_state(),
            std::slice::from_ref(&route),
            &ended_after(0),
        )
        .await;
        assert!(
            pool.get_relay_status().await.is_empty(),
            "a pass dialled after its wake ended",
        );
        pool.shutdown().await;

        let sink = ended_after(0);
        let coverage = pass(&circle, &route, &sink).await;
        assert!(
            !relay.heard("NEG-OPEN").is_empty(),
            "premise: the sessions ran, so there was something to fetch",
        );
        assert!(
            relay.asked().is_empty(),
            "a pass fetched after its wake ended"
        );
        assert!(!coverage.whole);

        // The read before the fetch and the first ask's stand; the second
        // ask's does not.
        let sink = ended_after(2);
        let coverage = pass(&circle, &route, &sink).await;
        assert_eq!(
            relay.asked().len(),
            1,
            "what a partial answer left out was asked for after the wake ended",
        );
        assert_eq!(sink.ids(), vec![served.id]);
        assert!(!coverage.whole, "an ask never made was read as final");
    }

    /// What a pass fetched is handed on oldest first, whatever order a relay
    /// served it in.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn what_a_pass_fetched_is_handed_on_oldest_first() {
        let (older, newer) = (
            group_event_at("older", &[ROUTING], Timestamp::from(1_700_000_000)),
            group_event_at("newer", &[ROUTING], Timestamp::from(1_700_000_100)),
        );
        let relay = Liar::start(Lies {
            reports: Some(vec![newer.id, older.id]),
            serves: vec![json(&newer), json(&older)],
            ..Lies::default()
        })
        .await;
        let (circle, _dir) = device();
        let sink = Taken::default();

        let _ = pass(&circle, &route_at(&[&relay]), &sink).await;

        assert_eq!(
            sink.contents(),
            vec!["older".to_owned(), "newer".to_owned()]
        );
    }

    /// A window is whole only when the engine holds, or the ledger owes,
    /// everything that came back: what the sink did not take in leaves it
    /// open.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn what_the_sink_did_not_take_in_leaves_the_window_open() {
        let one = group_event("one", &[ROUTING]);
        let relay = Liar::start(Lies {
            reports: Some(vec![one.id]),
            serves: vec![json(&one)],
            ..Lies::default()
        })
        .await;
        let (circle, _dir) = device();
        let sink = Taken {
            refuses: true,
            ..Taken::default()
        };

        let coverage = pass(&circle, &route_at(&[&relay]), &sink).await;

        assert_eq!(sink.ids(), vec![one.id]);
        assert!(!coverage.whole);
    }

    /// A marker no read answers: the session it opens hands out no hold.
    struct Unread;

    impl crate::nostr::mls::UpgradeMarker for Unread {
        fn upgraded(&self) -> Option<bool> {
            None
        }

        fn mark_upgraded(&self) -> bool {
            false
        }
    }

    /// What a pass fetched is ordered inside a hold of the session. A session
    /// that hands out none is handed nothing to take in, and the window
    /// stays open.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_session_that_hands_out_no_hold_takes_nothing_in_and_leaves_the_window_open() {
        use crate::nostr::mls::{StorageConfig, TestOpenOptions, TestOpening};

        let one = group_event("one", &[ROUTING]);
        let relay = Liar::start(Lies {
            reports: Some(vec![one.id]),
            serves: vec![json(&one)],
            ..Lies::default()
        })
        .await;
        let dir = TempDir::new().expect("a directory");
        let keys = Keys::generate();
        let pool = RelayManager::new();
        let notes = crate::circle::CircleStorage::new(&dir.path().join("circles.db"), None)
            .expect("a store");
        let wall: Arc<dyn marmot_session::WallClock> = Arc::new(marmot_session::SystemWallClock);
        let uptime: Arc<dyn marmot_session::MonotonicClock> =
            Arc::new(marmot_session::SystemMonotonicClock::default());
        let host = SessionHost::open_for_test(TestOpening {
            db_path: StorageConfig::new(dir.path()).database_path(),
            key: StorageConfig::test_sqlcipher_key().expect("the test key"),
            keys: &keys,
            client: pool.publish_client().clone(),
            latch: Arc::default(),
            notes: Arc::new(notes),
            marker: Arc::new(Unread),
            entropy: Arc::new(marmot_session::OsEntropy),
            options: TestOpenOptions {
                wall: Arc::clone(&wall),
                uptime: Arc::clone(&uptime),
                ..TestOpenOptions::default()
            },
        })
        .expect("the session opens");
        assert!(
            host.try_receive(DriveMode::FinishOnly).is_err(),
            "premise: the session hands out no hold",
        );
        let state = ReceiveState::new(wall, uptime);
        let route = route_at(&[&relay]);
        let sink = Taken::default();

        pool.neg_prepare(&route.relays).await;
        let coverage = reconcile_route(&pool, &host, &state, &route, &sink).await;
        pool.shutdown().await;

        assert_eq!(
            relay.asked().len(),
            1,
            "premise: the pass fetched what the relay reported",
        );
        assert!(sink.ids().is_empty());
        assert!(!coverage.whole);
    }

    /// The seams a test sets a pass's clock and its first route through are
    /// in no shipped build.
    #[test]
    fn the_seams_a_test_sets_a_pass_through_are_in_no_shipped_build() {
        let source = include_str!("negentropy.rs");
        for seam in [
            "pub fn set_pass_clock_for_test(",
            "pub fn set_route_after_for_test(",
        ] {
            let at = source.find(seam).expect("the seam");
            assert!(
                source[..at]
                    .trim_end()
                    .ends_with("#[cfg(any(test, feature = \"test-utils\"))]"),
                "{seam} is compiled into a shipped build",
            );
        }
    }

    fn routes(count: u8) -> Vec<NegRoute> {
        (1..=count)
            .map(|byte| NegRoute {
                group_id: GroupId::from_slice(&[byte; 32]),
                routing_id: [byte; 32],
                relays: vec!["wss://relay.example".to_owned()],
            })
            .collect()
    }

    fn taken(routes: &[NegRoute]) -> Vec<u8> {
        routes.iter().map(|route| route.routing_id[0]).collect()
    }

    /// At most four routings per pass, no pass inside the spacing, and the
    /// next pass takes up after the last: six routings are all reached in
    /// two.
    #[test]
    fn a_pass_takes_four_routes_and_the_next_begins_after_them_once_spaced() {
        let (circle, _dir) = device();
        let state = circle.receive_state();
        set_pass_clock_for_test(state, 1_000_000);
        set_route_after_for_test(state, [0; 32]);
        let mut listed = routes(6);
        listed.push(listed[0].clone());
        listed.push(NegRoute {
            relays: Vec::new(),
            ..routes(7).remove(6)
        });

        assert_eq!(taken(&begin_pass(state, listed.clone())), vec![1, 2, 3, 4]);
        set_pass_clock_for_test(state, 1_000_000 + NEG_PASS_SPACING_MS - 1);
        assert!(
            begin_pass(state, listed.clone()).is_empty(),
            "a pass began inside the spacing",
        );
        set_pass_clock_for_test(state, 1_000_000 + NEG_PASS_SPACING_MS);
        assert_eq!(taken(&begin_pass(state, listed)), vec![5, 6, 1, 2]);
        assert!(
            begin_pass(state, Vec::new()).is_empty(),
            "no route, no pass",
        );
    }

    /// `count` ids packed just below the id whose first byte is `top + 1`.
    fn packed_below(top: u8, count: u16) -> impl Iterator<Item = [u8; 32]> {
        (0..count).map(move |n| {
            let mut bytes = [0xff; 32];
            bytes[0] = top;
            bytes[30..].copy_from_slice(&n.to_be_bytes());
            bytes
        })
    }

    /// Each route is in a process's first pass for the same share of draws,
    /// whatever the routing ids are: four packed just below a fifth do not
    /// keep it out.
    #[test]
    fn every_route_is_in_the_first_pass_for_the_same_share_of_draws() {
        let mut listed = routes(2);
        listed.extend(
            packed_below(0x7f, 4)
                .chain([[0x80; 32]])
                .map(|routing_id| NegRoute {
                    group_id: GroupId::from_slice(&routing_id),
                    routing_id,
                    relays: vec!["wss://relay.example".to_owned()],
                }),
        );
        assert_eq!(listed.len(), 7);
        let mut passes: HashMap<[u8; 32], usize> = HashMap::new();
        for draw in 0..7 {
            for route in NegMemo::default().take_routes(listed.clone(), || draw) {
                *passes.entry(route.routing_id).or_default() += 1;
            }
        }
        for route in &listed {
            assert_eq!(
                passes.get(&route.routing_id),
                Some(&NEG_ROUTES_PER_PASS),
                "a route's share of first passes depends on the routing ids",
            );
        }
    }

    /// Each id a relay lacks is in a process's first batch for the same share
    /// of draws, whatever the ids are: a batch of them packed just below one
    /// does not keep it out, and nor does what another relay lacks.
    #[test]
    fn every_id_a_relay_lacks_is_in_the_first_batch_for_the_same_share_of_draws() {
        let ids = |bytes: &mut dyn Iterator<Item = [u8; 32]>| -> HashSet<EventId> {
            bytes.map(EventId::from_byte_array).collect()
        };
        let mut one: HashSet<EventId> = (0..200).map(id).collect();
        one.extend(ids(&mut packed_below(0x7f, 128).chain([[0x80; 32]])));
        let other = ids(&mut packed_below(0xc0, 2 * 329));
        assert_eq!((one.len(), other.len()), (329, 658));
        let (first, second) = (
            "wss://one.example".to_owned(),
            "wss://other.example".to_owned(),
        );
        let missing = vec![(&first, one), (&second, other)];
        let draws = 658;
        let mut batches: HashMap<(&String, EventId), usize> = HashMap::new();
        for draw in 0..draws {
            let (asks, every_one) = NegMemo::default().take_batches(ROUTING, &missing, || draw);
            assert!(!every_one);
            for (relay, batch) in asks {
                for id in batch {
                    *batches.entry((relay, id)).or_default() += 1;
                }
            }
        }
        for (relay, lacked, share) in [
            (&first, &missing[0].1, 2 * NEG_REPLAY_BATCH),
            (&second, &missing[1].1, NEG_REPLAY_BATCH),
        ] {
            for id in lacked {
                assert_eq!(
                    batches.get(&(relay, *id)),
                    Some(&share),
                    "an id's share of first batches depends on the ids",
                );
            }
        }
    }

    /// A process's first pass begins at the position it drew among the
    /// routes, and a routing's first batch after the id at the position it
    /// drew among a relay's ids; neither draws again: each rotation goes on
    /// from where the last one ended.
    #[test]
    fn the_first_pass_of_a_process_begins_where_it_drew_and_no_other_draws() {
        let mut memo = NegMemo::default();
        assert_eq!(
            taken(&memo.take_routes(routes(6), || 6 + 3)),
            vec![4, 5, 6, 1]
        );
        assert_eq!(
            taken(&memo.take_routes(routes(6), || panic!("a second draw"))),
            vec![2, 3, 4, 5],
        );

        let relay = "wss://relay.example".to_owned();
        let lacked: HashSet<EventId> = (0..300).map(id).collect();
        let missing = vec![(&relay, lacked)];
        let (first, every_one) = memo.take_batches(ROUTING, &missing, || 300 + 249);
        assert!(!every_one, "three hundred ids do not fit one batch");
        assert_eq!(first[0].1[0], id(250));
        assert_eq!(first[0].1.len(), NEG_REPLAY_BATCH);
        let (second, _) = memo.take_batches(ROUTING, &missing, || panic!("a second draw"));
        assert_eq!(
            second[0].1[0],
            id(78),
            "the next batch begins past the last"
        );
    }
}
