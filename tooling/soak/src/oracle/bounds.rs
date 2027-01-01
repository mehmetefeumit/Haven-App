//! Liveness bounds: one named function per term, each deriving its value from
//! the product constant its doc quotes.
//!
//! # Why no assertion may spell a number
//!
//! A soak run's whole claim is "this took longer than it may". If a test spelled
//! `94` the day the product's own constant moved, the test would keep passing
//! against a bound the product no longer has — it would be asserting the
//! harness's memory of a value rather than the value. So every bound is computed
//! here from the constant it derives from, and no assertion in this crate
//! spells a bound the PRODUCT owns; the harness's own bounds (a witness read, a
//! socket release, a poll interval) are named constants beside their use. The
//! table in the brief prints today's values for a reader, and that is the one
//! place they appear.
//!
//! # Upper bounds, and the two lower bounds
//!
//! Every function here is an UPPER bound — "if it has not happened by now, it is
//! not going to" — except [`throttled_backoff_floor`] and
//! [`resubscribe_lookback`]. The first exists because the two `ClosedKind` arms
//! cannot be told apart by upper bounds alone: a dropped subscription is
//! re-issued at once and a throttled one waits, so the only observable
//! difference is an ABSENCE before the floor. The second is the span S08 must
//! let pass before the product's own lookback stops reaching an event. Neither
//! is ever scaled by `HAVEN_TEST_WAIT_SCALE` —
//! scaling one would widen the window in which the product is allowed to do
//! nothing, which is the opposite of what the scale knob is for.

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use haven_core::nostr::mls::types::UNRESOLVABLE_INPUT_MAX_AGE_SECS;
use haven_core::profile::{PROFILE_BATCH_DEADLINE, PROFILE_MAX_RELAY_RANK, PROFILE_OWN_READ_BOUND};
use haven_core::relay::live_sync::config::{
    delivery_silence_window_secs, BACKOFF_JITTER_FRACTION_BP, BACKOFF_MAX_SECS,
    BURST_BACKLOG_WAIT_SECS, COMMIT_SETTLE_WINDOW_SECS, REDIAL_INTERVAL_SECS, REDIAL_JITTER_SECS,
    REDIAL_MAX_INTERVAL_SECS, SUBSCRIBE_CONNECT_WAIT_SECS, SUBSCRIBE_MAX_ATTEMPTS,
    SUBSCRIBE_RETRY_WAIT_SECS,
};
use haven_core::relay::GROUP_RESUBSCRIBE_BUFFER_SECS;
use haven_core::test_seams::{
    CHANGE_ANSWER, CHANGE_DIAL, LOCATION_ANSWER, LOCATION_DIAL, RESEND_MAX, SILENT_RESEND_BASE,
};

/// Basis-point denominator, as `BACKOFF_JITTER_FRACTION_BP`'s own doc uses it.
const BASIS_POINTS: u64 = 10_000;

/// Milliseconds per second: the jitter terms are fractional seconds, and a
/// bound rounded to whole seconds would be a different bound.
const MILLIS_PER_SEC: u64 = 1_000;

/// How long one whole subscribe ladder may take before every REQ is registered.
///
/// `SUBSCRIBE_CONNECT_WAIT_SECS + (SUBSCRIBE_MAX_ATTEMPTS − 1) ×
/// SUBSCRIBE_RETRY_WAIT_SECS` — the initial connect wait plus the retries that
/// follow it, each of which early-returns on connect, so the worst case adds
/// only `(N − 1)` of them (`haven-core/src/relay/live_sync/config.rs:169`,
/// `:193`, `:180`, whose own doc spells that sum out).
#[must_use]
pub fn subscribe_ladder() -> Duration {
    Duration::from_secs(
        SUBSCRIBE_CONNECT_WAIT_SECS
            + u64::from(SUBSCRIBE_MAX_ATTEMPTS.saturating_sub(1)) * SUBSCRIBE_RETRY_WAIT_SECS,
    )
}

/// The timeout of one dial of a relay, in seconds.
///
/// nostr-sdk 0.45's `DEFAULT_CONNECTION_TIMEOUT` (`src/relay/constants.rs`),
/// the `connect_timeout` a relay's options carry unless they are given another
/// (`src/relay/options.rs`); `live_relay_options()` gives none.
///
/// # Why this one is a literal and the grep step is its control
///
/// The constant is `pub(super)`, so no expression in this crate can name it:
/// the value is written out here with the citation above it. A test that
/// restated `15` would be asserting this file against itself, which is why the
/// `soak-tooling` job's grep of the vendored source — not a unit test — is what
/// holds it, and that grep also pins that the dial still passes this timeout.
pub const POOL_DIAL_TIMEOUT_SECS: u64 = 15;

/// How long a live relay may take to get a dropped socket back.
///
/// `REDIAL_MAX_INTERVAL_SECS + REDIAL_JITTER_SECS +` [`POOL_DIAL_TIMEOUT_SECS`]
/// = `60 + 3 + 15` seconds. The engine and inbox pools run no retry of their
/// own (`reconnect(false)`); the session re-dials a relay whose connection
/// ended after at most the capped wait moved by its jitter
/// (`haven-core/src/relay/live_sync/repair.rs` `redial_delay`), and that dial
/// takes at most the pool's dial timeout. The first two terms are haven-core's
/// public constants and move with it; the third is the one literal.
#[must_use]
pub const fn pool_reconnect() -> Duration {
    Duration::from_secs(REDIAL_MAX_INTERVAL_SECS + REDIAL_JITTER_SECS + POOL_DIAL_TIMEOUT_SECS)
}

/// What ONE `RelayManager::publish_event` costs when the relay is reachable and
/// its `OK` never arrives: a relay list or the self-test's profile.
///
/// No commit, Welcome, location or key package is sent this way, so none is priced here.
///
/// `MAX_PUBLISH_ATTEMPTS × DEFAULT_TIMEOUT + (MAX_PUBLISH_ATTEMPTS − 1) ×
/// PUBLISH_RETRY_BACKOFF` = 3 × 10 s + 2 × 2 s = **34 s**
/// (`haven-core/src/relay/manager.rs:60`, `:165`, `:172`; the ladder's shape is
/// pinned by that crate's own
/// `publish_with_retry_pays_the_backoff_between_attempts_and_never_after_the_last`).
///
/// A literal with its citation for exactly [`POOL_DIAL_TIMEOUT_SECS`]'s reason: all
/// three constants are private to their module, so no expression in this crate
/// can name them and a test that recomputed `3 × 10 + 2 × 2` would be asserting
/// this file against itself. The `soak-tooling` grep step against that source is
/// the control. The connection timeout is deliberately NOT in the sum — under a
/// swallowed acknowledgement the socket connects and it is only the `OK` that
/// never comes, which is what makes this 34 s rather than the 49 s an
/// unreachable relay costs.
#[must_use]
pub const fn withheld_publish_ladder() -> Duration {
    Duration::from_secs(34)
}

/// What ONE send of a commit, a proposal or a Welcome costs when the relay is
/// reachable and its `OK` never arrives.
///
/// One attempt, and the product's own wait for its answer: a drive calls its
/// relays at once, so it pays this once however many planes withhold. Named,
/// not a literal: the constant is haven-core's.
#[must_use]
pub const fn fanout_call_ceiling() -> Duration {
    CHANGE_ANSWER
}

/// How long after the `calls`-th send in a row that got no answer a relay is
/// asked again, on the device's session clocks.
///
/// Haven's own pace in front of MDK's runtime, doubling from
/// `SILENT_RESEND_BASE` to `RESEND_MAX`. An arm steps its world's clocks past
/// this; it never waits it out.
#[must_use]
pub fn resend_after_silence(calls: u32) -> Duration {
    SILENT_RESEND_BASE
        .saturating_mul(2_u32.saturating_pow(calls.saturating_sub(1)))
        .min(RESEND_MAX)
}

/// How long after its process died with a send out a device waits before it
/// asks that relay again: not at all.
///
/// The pace lives in memory, and MDK's record of a send it made and heard
/// nothing of is sent again by the first hold that may send.
#[must_use]
pub const fn resend_after_kill() -> Duration {
    Duration::ZERO
}

/// How long after the `calls`-th unanswered send of a Welcome its next one is
/// due: [`resend_after_silence`], and one second for the whole second MDK
/// dates a Welcome's own retry in.
#[must_use]
pub fn welcome_resend(calls: u32) -> Duration {
    resend_after_silence(calls) + Duration::from_secs(ONE_WALL_SECOND)
}

/// What ONE LOCATION publish costs when the relay is reachable and its `OK`
/// never arrives.
///
/// `LOCATION_PUBLISH_ATTEMPTS × LOCATION_ACK_WINDOW` = 1 × 5 s = **5 s**
/// (`haven-core/src/relay/manager.rs:216`, `:218`). A location is not a commit:
/// it takes ONE bounded attempt with no retry and no backoff, because the next
/// tick publishes a fresher position rather than re-sending this one.
///
/// A literal with its citation for [`POOL_DIAL_TIMEOUT_SECS`]'s reason: both constants
/// are private to their module, so no expression in this crate can name them
/// and a test that recomputed `1 × 5` would be asserting this file against
/// itself. Two things hold it honest instead — haven-core carries its own
/// `const _: () = assert!(LOCATION_PUBLISH_ATTEMPTS == 1, …)` beside the
/// constant, which is a COMPILE error the day the single attempt grows, and the
/// `soak-tooling` grep step against that source. As with
/// [`withheld_publish_ladder`], the connection timeout is deliberately not in
/// the sum: under a swallowed acknowledgement the socket connects and it is
/// only the `OK` that never comes.
#[must_use]
pub const fn location_publish_window() -> Duration {
    Duration::from_secs(5)
}

/// What one location send into a background fault costs at most: the connect
/// and the acknowledgement window, once.
///
/// haven-core's own `LOCATION_SEND_MS`, so this moves when it does.
#[must_use]
pub const fn faulted_location_send() -> Duration {
    Duration::from_millis(haven_core::relay::fanout::LOCATION_SEND_MS)
}

/// How often a location that reached no relay after an outage is sealed again.
///
/// A harness poll interval: the product passes over a relay whose dial failed
/// without saying until when.
pub const RESEAL_INTERVAL: Duration = Duration::from_secs(1);

/// How long after an outage is healed a device's location may take to be
/// accepted by a relay.
///
/// `REDIAL_INTERVAL_SECS + LOCATION_DIAL + LOCATION_ANSWER` = 10 + 5 + 5 s:
/// the session passes over a relay whose dial failed for the first re-dial
/// wait, unmoved by any jitter (`haven-core/src/relay/runtime_transport.rs`
/// `too_soon`), and the send after it makes one attempt. The live plane's own
/// re-dial, up to its cap, is no part of a send.
///
/// Over that, [`RESEAL_INTERVAL`], for a wait that ends just after a seal, and
/// one [`burst_backlog_wait`], for the stored replay the live plane's own
/// reconnect may open meanwhile, which holds the seal until it is taken in:
/// **26 s**, scaled as [`round_trip`] is.
#[must_use]
pub fn send_after_outage() -> Duration {
    (Duration::from_secs(REDIAL_INTERVAL_SECS)
        + LOCATION_DIAL
        + LOCATION_ANSWER
        + RESEAL_INTERVAL
        + burst_backlog_wait())
        * wait_scale().factor()
}

/// What ONE profile offer costs when one relay of the pool is down and the
/// rest acknowledge, at the most: one attempt, each relay sent the event once
/// its own connect succeeds.
///
/// `CONNECTION_TIMEOUT + PROFILE_PUBLISH_ACK_TIMEOUT` = 5 + 6 = **11 s**
/// (`haven-core/src/relay/manager.rs:131`, `:202`). A literal with its
/// citation for [`POOL_DIAL_TIMEOUT_SECS`]'s reason: the relay manager's module is
/// private, so no expression here can name them; the `soak-tooling` grep step
/// is the control.
#[must_use]
pub const fn profile_offer() -> Duration {
    Duration::from_secs(11)
}

/// What ONE key-package publish to an account's `relays` key-package relays and
/// ONE lookup of it cost at the most.
///
/// The publish asks the relays in turn, each one attempt of a change
/// (`CHANGE_DIAL + CHANGE_ANSWER` = 5 + 10 = 15 s); the lookup's connect and
/// default wait (`CONNECTION_TIMEOUT + DEFAULT_TIMEOUT` = 15 s,
/// `haven-core/src/relay/manager.rs:131`, `:60`) is a literal and grep-guarded
/// for [`profile_offer`]'s reason.
#[must_use]
pub fn key_package_round_trip(relays: u32) -> Duration {
    (CHANGE_DIAL + CHANGE_ANSWER) * relays + Duration::from_secs(15)
}

/// What S26's identity-plane turns cost at the most in a world of `members`
/// devices, each with `relays` key-package relays.
///
/// Each device syncs its profile twice: once reading its own profile
/// (`PROFILE_OWN_READ_BOUND`) and offering it to the pool ([`profile_offer`]),
/// and once the down relay is back, offering the owed event to that relay and
/// reading it back — the same two terms. Each then reads its `members − 1`
/// peers' profiles walking the whole retry ladder — one batch of
/// `PROFILE_BATCH_DEADLINE` per rung, `PROFILE_MAX_RELAY_RANK + 1` rungs; each
/// of the `members − 1` members then publishes a key package and the admin
/// looks it up ([`key_package_round_trip`]), the publish's witness poll
/// (`WITNESS_BOUND`) on top. With the product's values: `m × 2 × (9 + 11) + m
/// × (m − 1) × 3 × 20 + (m − 1) × (15 × r + 15 + 10)` seconds — 1 045 s for
/// four devices and 1 620 s for five, each with two relays.
#[must_use]
pub fn identity_planes(members: u32, relays: u32) -> Duration {
    let peers = members.saturating_sub(1);
    (PROFILE_OWN_READ_BOUND + profile_offer()) * 2 * members
        + PROFILE_BATCH_DEADLINE * profile_rungs() * members * peers
        + (key_package_round_trip(relays) + crate::rig::circle::WITNESS_BOUND) * peers
}

/// The rungs of the profile retry ladder: the assigned relay and every rank
/// behind it.
fn profile_rungs() -> u32 {
    u32::try_from(PROFILE_MAX_RELAY_RANK + 1).unwrap_or(u32::MAX)
}

/// The longest a throttled REQ may wait before Haven re-issues it.
///
/// `BACKOFF_MAX_SECS × (10000 + BACKOFF_JITTER_FRACTION_BP) / 10000`
/// (`haven-core/src/relay/live_sync/config.rs:233`, `:246`): the schedule caps
/// the doubling at `BACKOFF_MAX_SECS` and then samples uniformly `±` the jitter
/// fraction around it (`repair.rs:229-237`), so the top of that sample is the
/// upper bound.
#[must_use]
pub fn throttled_backoff() -> Duration {
    Duration::from_millis(
        BACKOFF_MAX_SECS * MILLIS_PER_SEC * (BASIS_POINTS + u64::from(BACKOFF_JITTER_FRACTION_BP))
            / BASIS_POINTS,
    )
}

/// The soonest a throttled REQ may be re-issued — the one LOWER bound.
///
/// `BACKOFF_MAX_SECS × (10000 − BACKOFF_JITTER_FRACTION_BP) / 10000`
/// (`haven-core/src/relay/live_sync/config.rs:233`, `:246`). `jittered` samples
/// `base_ms − spread ..= base_ms + spread` with `spread = base × fraction`
/// (`repair.rs:229-237`), and the queue hands a key to `take_due` only once its
/// sampled delay has elapsed (`repair.rs:73-94`, `:148-177`), so no re-issue of
/// a Throttled key can happen before this. It is what makes the `Dropped` and
/// `Throttled` arms distinguishable at all: `Dropped` re-issues immediately,
/// `Throttled` cannot, and an absence before this instant is the only evidence
/// of the difference.
#[must_use]
pub fn throttled_backoff_floor() -> Duration {
    Duration::from_millis(
        BACKOFF_MAX_SECS * MILLIS_PER_SEC * (BASIS_POINTS - u64::from(BACKOFF_JITTER_FRACTION_BP))
            / BASIS_POINTS,
    )
}

/// How long the engine holds its sockets open after commit traffic stops.
///
/// `COMMIT_SETTLE_WINDOW_SECS` (`haven-core/src/relay/live_sync/config.rs:135`),
/// measured from the last commit-shaped observation — so a world that has just
/// committed is not quiescent until at least this has passed.
#[must_use]
pub const fn settle() -> Duration {
    Duration::from_secs(COMMIT_SETTLE_WINDOW_SECS)
}

/// How long one group REQ may deliver nothing before the health tick re-anchors
/// it.
///
/// `delivery_silence_window_secs()` = `DELIVERY_SILENCE_RETENTION_MULTIPLE ×
/// LOCATION_MESSAGE_RETENTION_SECS` (`haven-core/src/relay/live_sync/config.rs:287`),
/// i.e. three whole kind-445 retention windows. `unsigned_abs` rather than a
/// fallible cast because the product's own expression is a positive multiple of
/// a positive retention and a bound that silently collapsed to zero would assert
/// nothing.
#[must_use]
pub const fn silence_window() -> Duration {
    Duration::from_secs(delivery_silence_window_secs().unsigned_abs())
}

/// How old a stored convergence input must be before re-delivery can no longer
/// resolve it.
///
/// `UNRESOLVABLE_INPUT_MAX_AGE_SECS` = `LOCATION_MESSAGE_RETENTION_SECS +
/// RECEIVER_EXPIRATION_GRACE_SECS` (`haven-core/src/nostr/mls/types.rs:465`).
/// The predicate that consumes it is strictly greater
/// (`beyond_relay_retention`, `types.rs:476`), so a row at EXACTLY this age is
/// still resolvable and a sweep under the horizon must leave it gating.
#[must_use]
pub const fn unresolvable_input_max_age() -> Duration {
    Duration::from_secs(UNRESOLVABLE_INPUT_MAX_AGE_SECS)
}

/// How long after an event's own second a re-anchor must land before neither
/// the live REQ nor the catch-up sweep asks for it again.
///
/// `GROUP_RESUBSCRIBE_BUFFER_SECS` plus one wall second (`haven-core/src/relay/cursor.rs`):
/// both the resubscribe `since` and the sweep's floor are the cursor less that
/// buffer, a cursor is floored to whole seconds and `since` is inclusive, so a
/// re-anchor anywhere inside the event's second plus the buffer still reaches
/// it. A LOWER bound, like [`throttled_backoff_floor`], and never scaled: S08
/// waits it out so that what follows is past the product's own lookback.
#[must_use]
pub const fn resubscribe_lookback() -> Duration {
    Duration::from_secs(GROUP_RESUBSCRIBE_BUFFER_SECS.unsigned_abs() + ONE_WALL_SECOND)
}

/// The grain `since` and a cursor's second are both counted in.
const ONE_WALL_SECOND: u64 = 1;

/// How long after a NIP-77 pass began the next one may begin.
///
/// The product's own spacing (`haven-core/src/relay/negentropy.rs`,
/// `NEG_PASS_SPACING_MS`). A LOWER bound, never scaled: an arm that needs the
/// pass of the sweep it drives waits it out, so a pass an earlier wake began
/// cannot stand in for it.
#[must_use]
pub const fn negentropy_spacing() -> Duration {
    Duration::from_millis(haven_core::relay::negentropy::NEG_PASS_SPACING_MS)
}

/// How long a wall second an event was stored or sealed in may take to turn
/// over.
///
/// A harness bound on a clock, not a product bound, and never scaled: a
/// turnover takes at most [`ONE_WALL_SECOND`], and one more second covers the
/// poll granularity of the wait that watches it.
#[must_use]
pub const fn wall_second_turnover() -> Duration {
    Duration::from_secs(2 * ONE_WALL_SECOND)
}

/// How long a burst waits for the endpoints it opened to finish their replay.
///
/// `BURST_BACKLOG_WAIT_SECS` (`haven-core/src/relay/live_sync/config.rs:324`).
/// The cost side of the same number: one endpoint that stays silent costs this
/// much per `wait_backlog_settled` call, which is why that term runs at the
/// settle-then-check boundary and never inside a tick predicate.
#[must_use]
pub const fn burst_backlog_wait() -> Duration {
    Duration::from_secs(BURST_BACKLOG_WAIT_SECS)
}

/// The most disruptive thing a world is recovering from when a bound is derived.
///
/// A bound is only honest about a specific recovery: waiting a reconnect ladder
/// for a world that was never disconnected would hide a real stall for two
/// minutes, and waiting only the settle window for one that was would report a
/// violation the product does not have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recovery {
    /// Nothing was broken during the span: only the engine's own settle stands
    /// between the world and quiescence.
    Undisturbed,
    /// A relay went away and came back, so the session's re-dial and the
    /// subscribe ladder behind it are in the path.
    Reconnect,
    /// A relay answered `CLOSED rate-limited:` or `auth-required:`, so Haven's
    /// jittered per-endpoint backoff is in the path.
    Throttled,
}

impl Recovery {
    /// What this recovery adds on top of the engine's own settle.
    #[must_use]
    pub fn term(self) -> Duration {
        match self {
            Self::Undisturbed => Duration::ZERO,
            Self::Reconnect => pool_reconnect() + subscribe_ladder(),
            Self::Throttled => throttled_backoff() + subscribe_ladder(),
        }
    }
}

/// How many times over a delivery budget may be paid.
///
/// The same knob haven-core's own relay-backed tests read
/// (`HAVEN_TEST_WAIT_SCALE`, `relay/manager.rs`'s `wait_budget`), for the same
/// reason and with the same rule: each scaled budget bounds how long a
/// TRANSITION may take, never the property under test, so a larger one can only
/// remove a false negative — a transition that never happens exhausts any
/// budget. An instrumented or loaded runner is slower at the transition and no
/// different at the property.
///
/// An **absence** window is never scaled, and the scale is applied at exactly
/// two places ([`round_trip`] and [`send_after_outage`]) to keep that structural rather than remembered:
/// [`throttled_backoff_floor`] and [`silence_window`] are leaves, no composite
/// they belong to is scaled, and [`self_check`]'s own cases would fail the day
/// one of them stopped equalling its constant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct WaitScale(u32);

impl WaitScale {
    /// The unscaled budget: what every local run and every lane but the
    /// instrumented ones use.
    pub const ONE: Self = Self(1);

    /// The scale `factor` names, or `None` below 1 — a scale that SHRANK a
    /// budget would turn a bound into something a slow machine could fail and
    /// a fast one could pass, which is the opposite of what this is for.
    #[must_use]
    pub const fn new(factor: u32) -> Option<Self> {
        if factor >= 1 {
            Some(Self(factor))
        } else {
            None
        }
    }

    /// The multiplier.
    #[must_use]
    pub const fn factor(self) -> u32 {
        self.0
    }
}

/// The process-wide scale, installed once before anything derives a bound.
static WAIT_SCALE: AtomicU32 = AtomicU32::new(1);

/// Installs the delivery-budget scale for this process.
///
/// Once, before the first world is built: a scale that moved mid-run would make
/// two arms of one run answer to different bounds, and the timeline would have
/// no way to say which.
pub fn install_wait_scale(scale: WaitScale) {
    WAIT_SCALE.store(scale.factor(), Ordering::Release);
}

/// The scale every delivery budget is paid at.
#[must_use]
pub fn wait_scale() -> WaitScale {
    WaitScale::new(WAIT_SCALE.load(Ordering::Acquire)).unwrap_or(WaitScale::ONE)
}

/// How long one probe may take to cross a circle and come back decrypted.
///
/// Composed, never invented: the recovery the world is coming out of, plus the
/// settle window the engine holds after commit traffic, plus the backlog wait a
/// re-opened endpoint spends on its stored replay. Nothing is added for the
/// relay itself — a `MockRelay` and a real one both broadcast on the socket the
/// publish returned on, and the publish is separately proven by a witnessed
/// `OK` before this bound starts.
///
/// [`WaitScale`] is applied here and in [`send_after_outage`] alone: every term
/// above bounds a transition, and every composite that pays for a delivery
/// goes through here.
/// An absence window does not, and cannot be made to.
#[must_use]
pub fn round_trip(recovery: Recovery) -> Duration {
    (recovery.term() + settle() + burst_backlog_wait()) * wait_scale().factor()
}

/// How long a world may take to go quiet after its last fault was healed.
///
/// [`round_trip`] plus the stability window itself: the predicate must hold
/// across [`crate::oracle::quiescence::STABILITY_TICKS`] consecutive
/// observations, and a deadline that did not pay for those observations would
/// expire while the world was already settled.
#[must_use]
pub fn quiescence(recovery: Recovery, tick: Duration) -> Duration {
    round_trip(recovery) + tick * u32::from(crate::oracle::quiescence::STABILITY_TICKS)
}

/// Which bound failed to re-derive from its source constant.
///
/// Returned rather than panicked so `--self-test` can report it through the rc
/// contract like every other finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoundDefect {
    /// The pool reconnect no longer equals the session's capped re-dial wait,
    /// its jitter and one dial's timeout.
    PoolReconnect,
    /// The subscribe ladder no longer equals its connect-plus-retries sum.
    SubscribeLadder,
    /// The throttled backoff's floor is not below its ceiling, so the two
    /// `ClosedKind` arms would be indistinguishable.
    ThrottledBackoff,
    /// The settle window no longer equals the product's own constant.
    Settle,
    /// The delivery-silence window is no longer a whole multiple of the
    /// kind-445 retention.
    SilenceWindow,
    /// The unresolvable-input horizon no longer equals the product's constant.
    UnresolvableInputMaxAge,
    /// The burst backlog wait no longer equals the product's constant.
    BurstBacklogWait,
    /// A composite bound does not dominate the terms it is composed of.
    Composite,
    /// A location's single bounded attempt no longer costs less than a change's
    /// answer wait, so the literal has drifted from the source it cites.
    LocationPublishWindow,
    /// The pace of an unanswered send no longer doubles from its base to its
    /// cap.
    ResendPace,
    /// The resubscribe lookback no longer sits exactly one wall second past
    /// the product's resubscribe buffer.
    ResubscribeLookback,
    /// The wall-second turnover bound no longer exceeds one wall second, so a
    /// wait on it could run out before the second it watches ends.
    WallSecondTurnover,
    /// The identity-plane turns no longer pay the product's own profile read,
    /// a retry ladder per peer read and a key-package round trip per member.
    ProfileRoundTrip,
}

/// Re-derives every bound from its source constant — the `--self-test` case.
///
/// [`POOL_DIAL_TIMEOUT_SECS`], [`withheld_publish_ladder`],
/// [`location_publish_window`], [`profile_offer`] and the lookup half of
/// [`key_package_round_trip`] have no re-derivation here, because their
/// source constants are private to their own modules (`pub(super)` in the
/// pinned pool crate, plain `const` in `haven-core`'s relay manager), so a case
/// would compare this file to itself; [`pool_reconnect`] is checked as their
/// composition with haven-core's re-dial constants. The `soak-tooling` grep step against
/// those sources is their control, as their docs say; what IS checked here is
/// the relation between the publish waits, which needs none of those constants
/// to be nameable.
///
/// The cases below are also what keeps [`WaitScale`] honest: the scale is
/// applied at [`round_trip`] and [`send_after_outage`] alone, so a scale that had leaked into a leaf
/// would show up here as a leaf that no longer equals its constant.
///
/// # Errors
///
/// [`BoundDefect`] naming the first bound that no longer matches its source.
pub fn self_check() -> Result<(), BoundDefect> {
    if pool_reconnect()
        != Duration::from_secs(REDIAL_MAX_INTERVAL_SECS)
            + Duration::from_secs(REDIAL_JITTER_SECS)
            + Duration::from_secs(POOL_DIAL_TIMEOUT_SECS)
    {
        return Err(BoundDefect::PoolReconnect);
    }
    if subscribe_ladder()
        != Duration::from_secs(
            SUBSCRIBE_CONNECT_WAIT_SECS
                + u64::from(SUBSCRIBE_MAX_ATTEMPTS - 1) * SUBSCRIBE_RETRY_WAIT_SECS,
        )
    {
        return Err(BoundDefect::SubscribeLadder);
    }
    if throttled_backoff_floor() >= throttled_backoff()
        || throttled_backoff_floor() + throttled_backoff()
            != Duration::from_secs(2 * BACKOFF_MAX_SECS)
    {
        return Err(BoundDefect::ThrottledBackoff);
    }
    if settle() != Duration::from_secs(COMMIT_SETTLE_WINDOW_SECS) {
        return Err(BoundDefect::Settle);
    }
    if silence_window() != Duration::from_secs(delivery_silence_window_secs().unsigned_abs()) {
        return Err(BoundDefect::SilenceWindow);
    }
    if unresolvable_input_max_age() != Duration::from_secs(UNRESOLVABLE_INPUT_MAX_AGE_SECS) {
        return Err(BoundDefect::UnresolvableInputMaxAge);
    }
    if burst_backlog_wait() != Duration::from_secs(BURST_BACKLOG_WAIT_SECS) {
        return Err(BoundDefect::BurstBacklogWait);
    }
    // A location is superseded in seconds and a change is not, so a location's
    // wait meeting a change's means the literal drifted.
    if location_publish_window() == Duration::ZERO
        || location_publish_window() >= fanout_call_ceiling()
        || fanout_call_ceiling() >= withheld_publish_ladder()
    {
        return Err(BoundDefect::LocationPublishWindow);
    }
    if resend_after_silence(1) != SILENT_RESEND_BASE
        || resend_after_silence(2) != SILENT_RESEND_BASE * 2
        || resend_after_silence(u32::MAX) != RESEND_MAX
        || welcome_resend(1) <= resend_after_silence(1)
    {
        return Err(BoundDefect::ResendPace);
    }
    if resubscribe_lookback()
        != Duration::from_secs(GROUP_RESUBSCRIBE_BUFFER_SECS.unsigned_abs())
            + Duration::from_secs(ONE_WALL_SECOND)
    {
        return Err(BoundDefect::ResubscribeLookback);
    }
    if wall_second_turnover() <= Duration::from_secs(ONE_WALL_SECOND) {
        return Err(BoundDefect::WallSecondTurnover);
    }
    // The public terms, named here once more over the smallest world that has
    // a peer; the two private waits only by their relation to each other.
    if identity_planes(2, 1)
        != (PROFILE_OWN_READ_BOUND + profile_offer()) * 2 * 2
            + PROFILE_BATCH_DEADLINE * profile_rungs() * 2
            + key_package_round_trip(1)
            + crate::rig::circle::WITNESS_BOUND
        || profile_offer() >= key_package_round_trip(1)
    {
        return Err(BoundDefect::ProfileRoundTrip);
    }
    if round_trip(Recovery::Undisturbed) >= round_trip(Recovery::Reconnect)
        || round_trip(Recovery::Undisturbed) >= round_trip(Recovery::Throttled)
        || quiescence(Recovery::Undisturbed, Duration::from_millis(1))
            <= round_trip(Recovery::Undisturbed)
    {
        return Err(BoundDefect::Composite);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_bound_re_derives_from_the_constant_its_doc_quotes() {
        self_check().expect("a bound drifted from its source constant");
        assert_eq!(
            (identity_planes(4, 2), identity_planes(5, 2)),
            (Duration::from_secs(1_045), Duration::from_secs(1_620)),
            "the identity-plane figures the doc quotes for the nightly and weekly worlds"
        );
    }

    #[test]
    fn the_jitter_floor_is_the_only_bound_below_its_base() {
        // The two `ClosedKind` arms are told apart by this and nothing else: a
        // Throttled key may not be re-issued before the floor, while a Dropped
        // one is re-issued at once.
        let base = Duration::from_secs(BACKOFF_MAX_SECS);
        assert!(throttled_backoff_floor() < base);
        assert!(throttled_backoff() > base);
        // Symmetric around the base, which is what `jittered`'s
        // `base − spread ..= base + spread` sample means.
        assert!(
            base.checked_sub(throttled_backoff_floor()) == throttled_backoff().checked_sub(base),
            "the jitter is symmetric around its base, so the two arms are equidistant"
        );
    }

    #[test]
    fn a_location_waits_less_than_a_change_and_a_silent_relay_is_asked_ever_less_often() {
        // The product's own trade: a location is superseded by the next tick,
        // so it is never re-sent; a commit is neither superseded nor dropped,
        // so the same bytes go again (Security Rule 13).
        assert!(location_publish_window() < fanout_call_ceiling());
        assert!(resend_after_silence(1) < resend_after_silence(2));
        assert_eq!(resend_after_silence(8), RESEND_MAX);
        assert_eq!(resend_after_kill(), Duration::ZERO);
    }

    /// The send after an outage is held to the first re-dial wait: a send path
    /// put on the live plane's capped one would outlast this bound.
    #[test]
    fn a_send_after_an_outage_is_not_given_the_live_planes_redial() {
        assert!(send_after_outage() < Duration::from_secs(REDIAL_MAX_INTERVAL_SECS));
        assert!(send_after_outage() < round_trip(Recovery::Reconnect));
        assert!(
            send_after_outage()
                > Duration::from_secs(REDIAL_INTERVAL_SECS) + faulted_location_send()
        );
    }

    #[test]
    fn a_recovery_never_shortens_the_bound_it_is_added_to() {
        assert_eq!(Recovery::Undisturbed.term(), Duration::ZERO);
        assert!(Recovery::Reconnect.term() > Recovery::Undisturbed.term());
        assert!(Recovery::Throttled.term() > Recovery::Undisturbed.term());
        // A pool reconnect is the slowest thing in the path, so a world that
        // lost a socket may not be graded on the throttle's shorter bound.
        assert!(Recovery::Reconnect.term() > Recovery::Throttled.term());
    }

    #[test]
    fn a_quiescence_deadline_pays_for_the_observations_it_requires() {
        let tick = Duration::from_millis(250);
        let paid =
            quiescence(Recovery::Undisturbed, tick).checked_sub(round_trip(Recovery::Undisturbed));
        assert!(
            paid == Some(tick * u32::from(crate::oracle::quiescence::STABILITY_TICKS)),
            "a deadline that did not pay for its own stability window would expire \
             while the world was already settled"
        );
    }

    #[test]
    fn a_bound_defect_renders_a_name_and_no_value() {
        let rendered = format!("{:?}", BoundDefect::SubscribeLadder);
        assert_eq!(rendered, "SubscribeLadder");
    }
}
