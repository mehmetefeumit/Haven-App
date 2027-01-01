/// Abstract interface for relay services.
///
/// Provides a platform-agnostic API for Nostr relay operations.
///
/// Implementations:
/// - [NostrRelayService] - Production implementation using Rust core
library;

import 'package:flutter/foundation.dart';

import 'package:haven/src/rust/api.dart';
import 'package:haven/src/services/background_sends_gate.dart';
import 'package:haven/src/services/circle_service.dart';
import 'package:haven/src/utils/log_alias.dart';
import 'package:meta/meta.dart' show useResult;

/// How long a catch-up sweep fetches when its caller names no length: inside
/// the 25 to 30 seconds iOS leaves a background-refresh wake.
const int kSweepSecs = 20;

/// Presence-only result of an M7 catch-up sweep (plain counters,
/// no coordinates/group-ids/secrets — mirrors the Rust `CatchupResultFfi`).
class CatchupResult {
  /// Creates a catch-up result.
  const CatchupResult({
    this.circlesSwept = 0,
    this.eventsApplied = 0,
    this.eventsDeferred = 0,
    this.cursorsAdvanced = 0,
    this.deadlineHit = false,
    this.relayErrors = 0,
  });

  /// An empty result (e.g. a best-effort sweep that failed / no-op'd).
  const CatchupResult.empty() : this();

  /// Circles whose relays were swept.
  final int circlesSwept;

  /// Events the engine applied / terminally handled (Dark Matter taxonomy:
  /// locations, commits, and state changes are all engine-internal now, so
  /// this single counter replaces the pre-migration
  /// locations/commits/auto-commits-staged split).
  final int eventsApplied;

  /// Events the engine durably buffered for a FUTURE epoch (the cursor
  /// stopped so they are re-fetched + re-surfaced once the gap fills).
  final int eventsDeferred;

  /// Per-circle group cursors advanced.
  final int cursorsAdvanced;

  /// The deadline was reached before every circle was swept.
  final bool deadlineHit;

  /// Relay fetches that returned no response / errored.
  final int relayErrors;
}

/// Why a `KeyPackage` maintenance tick left the account without confirmed
/// reachable init-key material.
///
/// Presence-only (a closed token, never relay text) — Security Rule 8.
enum KeyPackageFailureKind {
  /// Relays WERE configured and none of them answered the probe, so the tick
  /// neither confirmed a canonical nor published one.
  ///
  /// Transient by construction — the account's own `KeyPackage` relays exist,
  /// they were simply unreachable this tick — so it retries on the prompt
  /// ladder. Told apart from [noRelaysConfigured] purely by the FFI's
  /// `relaysTargeted` count; every other field of the tick is identical in the
  /// two cases (see [RelayService.maintainKeyPackage]).
  noRelayResponded,

  /// A relay of the account's own finished answering and none served the
  /// current package: nobody can fetch it there. Transient — the next ticks
  /// offer it again — so it retries on the prompt ladder.
  missingOnRelays,

  /// The account has **no own `KeyPackage` relays configured at all**, so the
  /// tick returned before contacting anything.
  ///
  /// Not a network condition and not retryable: the Rust tick's early return
  /// is deterministic until the user adds a relay, so escalating the retry
  /// ladder against it only adds wakeups that cannot succeed — a wake COUNT
  /// this code decides, whose energy is ESTIMATED and never measured (model E
  /// E-A2, `docs/POWER_EFFICIENCY_PLAN.md` §6.5a). Distinct from
  /// [noRelayResponded] because the remedies are opposite — wait for the
  /// network vs. change a setting — and both were one value until the FFI
  /// started reporting `relaysTargeted`.
  noRelaysConfigured,

  /// A `KeyPackage` was built and sent, and **no relay acknowledged it**. The
  /// account is not invitable until a later tick lands one. This is the case
  /// the pre-fix result type reported as a successful republish.
  publishNotAcked,

  /// The last package a relay took has ended, its private `init_key` is
  /// deleted, and no relay has taken a replacement: every tick says so while
  /// that lasts.
  ///
  /// The strongest form of "not invitable": whatever is still on the relays,
  /// the engine no longer holds the private half of it, so a peer that fetches
  /// it cannot produce a Welcome this device can process. Distinct from
  /// [publishNotAcked] because the account is *known* to be unreachable rather
  /// than merely unconfirmed.
  initKeyPurgedUnreplaced,

  /// The identity secret could not be resolved (logged out, secure storage
  /// unavailable), so the tick could not sign anything.
  identityUnavailable,

  /// The tick itself errored — FFI, MLS storage, or the circle-manager handle.
  tickErrored,

  /// The one-time storage reset has run and the user has not yet dismissed its
  /// notice, so no KeyPackage (or relay list) is published: the relay settings
  /// it reset to defaults are the user's to review first.
  awaitingResetAcknowledgement,
}

/// What a caller should do about a [KeyPackageMaintenanceFailed].
///
/// Derived from [KeyPackageFailureKind] so the retry policy has exactly one
/// definition and a caller never re-derives it from the kind by hand.
enum KeyPackageRetryDisposition {
  /// A transient relay/network condition. Retry sooner than the nominal
  /// cadence — until this lands, nobody can invite the user.
  retryPromptly,

  /// Something local is broken. Retrying helps eventually, but hammering does
  /// not; back off.
  retryLater,

  /// Nothing to retry until the user acts (log back in, configure a relay).
  /// Keep the ordinary cadence; do not escalate.
  awaitUserAction,
}

/// Presence-only outcome of an M8 `KeyPackage` maintenance tick.
///
/// **Sealed on purpose.** The type this replaced
/// (`KeyPackageMaintenanceResult`) had an `.empty()` constructor whose `action`
/// defaulted to `alreadyHealthy`, so every best-effort failure path — a
/// throwing FFI call, an unresolvable identity, and (via the dropped
/// `relaysHealed` counter) a publish no relay ever acknowledged — produced a
/// value byte-identical to "nothing needed doing". A failure was spellable as
/// health by *omission*, and that is how a `KeyPackage` that was never
/// re-minted stayed invisible.
///
/// Four states, and no way to land in one by defaulting into it:
///
/// - [KeyPackageMaintenanceHealthy] — a canonical was confirmed reachable.
/// - [KeyPackageMaintenancePublished] — material was written and **at least one
///   relay acked it** (the constructor asserts it).
/// - [KeyPackageMaintenanceFailed] — work was needed and did not land.
/// - [KeyPackageMaintenanceAwaitingForeground] — nothing was done or found:
///   the app was not in front of its user.
///
/// There is no default constructor, no `empty()`, and no field on the base
/// class that answers "was this fine?" — a caller that wants to know must
/// `switch`, and a `switch` that omits a variant does not compile. The methods
/// returning it are `@useResult`, so discarding it entirely is an analyzer
/// warning (a CI failure under `flutter analyze`), not a silent read of failure
/// as health.
///
/// Counters + closed tokens only — never a relay url, `d`, hex, or group id —
/// so it stays leak-free (Security Rule 4/6/8).
@immutable
sealed class KeyPackageMaintenanceOutcome {
  /// Creates an outcome carrying the tick's relay-error tally.
  const KeyPackageMaintenanceOutcome({
    required this.relayErrors,
    required this.expiredInitKeyPurged,
    this.publishedCurrent = false,
    this.clockRejected,
  });

  /// Relay probes/publishes/record-writes that errored (tallied, never fatal).
  ///
  /// Non-zero on a healthy or published tick too: a partial failure is not the
  /// same thing as an overall one.
  final int relayErrors;

  /// Whether the last package a relay took has ended, its private `init_key`
  /// deleted, and no relay has taken a replacement: `true` on every tick while
  /// that lasts, and this device cannot be invited meanwhile.
  ///
  /// Carried on the base class so no variant can drop it: dropping a counter
  /// on the way out of the FFI is the original defect; this is the same
  /// counter class as `relaysHealed`.
  final bool expiredInitKeyPurged;

  /// Whether, after this tick, a responding own `KeyPackage` relay serves this
  /// device's current package (one it holds the key to) or acknowledged this
  /// tick's publish of it — the FFI's `publishedCurrent`.
  ///
  /// A healthy tick can be `false`: one that only adopted a slot
  /// ([KeyPackageMaintenanceHealthy.isStableSlotSeeded]) found a package a
  /// reinstall's old self minted, which an inviter can fetch and this device
  /// cannot open. Never `true` on a [KeyPackageMaintenanceFailed].
  final bool publishedCurrent;

  /// What the relays that refused the package this tick blamed on this
  /// device's clock, where none has ever taken it. `null` is no word that the
  /// clock is right.
  final DeviceClockComplaintFfi? clockRejected;
}

/// The app was not in front of its user, so the tick read, sent and changed
/// nothing. No verdict: the tick is due as it was.
final class KeyPackageMaintenanceAwaitingForeground
    extends KeyPackageMaintenanceOutcome {
  /// Creates the outcome of a tick that did nothing.
  const KeyPackageMaintenanceAwaitingForeground()
    : super(relayErrors: 0, expiredInitKeyPurged: false);

  @override
  String toString() => 'KeyPackageMaintenanceAwaitingForeground()';
}

/// Nothing needed doing: the probe reached at least one of the user's own
/// relays and found the tracked canonical `KeyPackage` slot served there.
final class KeyPackageMaintenanceHealthy extends KeyPackageMaintenanceOutcome {
  /// Creates a healthy outcome.
  ///
  /// [respondersProbed] must be non-zero: "no relay answered" is *not* health,
  /// it is [KeyPackageFailureKind.noRelayResponded].
  const KeyPackageMaintenanceHealthy({
    required this.canonicalOnRelays,
    required this.respondersProbed,
    this.isStableSlotSeeded = false,
    super.relayErrors = 0,
    super.publishedCurrent = false,
    super.clockRejected,
  }) : assert(
         respondersProbed > 0,
         'health requires a relay to have answered — an unprobed tick is a '
         'KeyPackageMaintenanceFailed(noRelayResponded)',
       ),
       assert(
         canonicalOnRelays > 0,
         'health requires an observed canonical — zero is not "nothing to do"',
       ),
       super(expiredInitKeyPurged: false);

  /// Own-relay canonical (kind 30443) events the probe observed.
  final int canonicalOnRelays;

  /// Responding own relays the probe reached (non-responders excluded).
  final int respondersProbed;

  /// Whether this tick adopted an on-relay `d` into the local stable slot.
  ///
  /// Local bookkeeping only — no relay write happens, and the canonical it
  /// adopted was observed on a relay *this tick*, so the account is reachable
  /// either way. Surfaced because it is the one healthy tick that changed
  /// local state.
  /// [expiredInitKeyPurged] is fixed at `false` here rather than being a
  /// parameter: a tick that deleted the tracked package's private `init_key`
  /// without replacing it is not health, and is classified as
  /// [KeyPackageFailureKind.initKeyPurgedUnreplaced] instead of arriving here.
  final bool isStableSlotSeeded;

  @override
  String toString() =>
      'KeyPackageMaintenanceHealthy('
      'canonical: ${magnitudeBucket(canonicalOnRelays)}, '
      'responders: ${magnitudeBucket(respondersProbed)}, '
      'seeded: $isStableSlotSeeded, '
      'current: $publishedCurrent, '
      'relayErrors: ${magnitudeBucket(relayErrors)}, '
      'clock: ${clockRejected ?? "-"})';
}

/// Work was done: a `KeyPackage` was (re)published and **acknowledged** by at
/// least one relay.
final class KeyPackageMaintenancePublished
    extends KeyPackageMaintenanceOutcome {
  /// Creates a published outcome.
  ///
  /// [relaysAcked] must be non-zero — a publish nobody acked is a
  /// [KeyPackageFailureKind.publishNotAcked], never this. Enforced here rather
  /// than left to the mapping layer so the invariant cannot be lost by a
  /// future edit to the mapper (Security Rule 13's "acked means acked, never
  /// merely sent", applied to the reachability plane).
  const KeyPackageMaintenancePublished({
    required this.relaysAcked,
    this.respondersProbed = 0,
    super.relayErrors = 0,
    super.expiredInitKeyPurged = false,
    super.publishedCurrent = true,
    super.clockRejected,
  }) : assert(
         relaysAcked > 0,
         'a publish no relay acked is a failure, not a publish',
       );

  /// Relays that acknowledged the write (always >= 1).
  final int relaysAcked;

  /// Responding own relays the probe reached this tick.
  final int respondersProbed;

  @override
  String toString() =>
      'KeyPackageMaintenancePublished('
      'acked: ${magnitudeBucket(relaysAcked)}, '
      'responders: ${magnitudeBucket(respondersProbed)}, '
      'current: $publishedCurrent, '
      'relayErrors: ${magnitudeBucket(relayErrors)}, '
      'initKeyPurged: $expiredInitKeyPurged, '
      'clock: ${clockRejected ?? "-"})';
}

/// Work was needed and did not land: after this tick the account may not be
/// invitable, and nothing about the tick says otherwise.
final class KeyPackageMaintenanceFailed extends KeyPackageMaintenanceOutcome {
  /// Creates a failed outcome.
  const KeyPackageMaintenanceFailed(
    this.kind, {
    super.relayErrors = 0,
    super.expiredInitKeyPurged = false,
    super.clockRejected,
  });

  /// Why the tick failed (a closed token — never relay-supplied text).
  final KeyPackageFailureKind kind;

  /// What a caller should do about it. One definition, so two callers cannot
  /// disagree about whether a given kind is worth retrying.
  KeyPackageRetryDisposition get disposition => switch (kind) {
    // The relays are the problem and the user is uninvitable meanwhile —
    // the cases worth escalating above the nominal cadence.
    KeyPackageFailureKind.noRelayResponded ||
    KeyPackageFailureKind.missingOnRelays ||
    KeyPackageFailureKind.publishNotAcked ||
    KeyPackageFailureKind.initKeyPurgedUnreplaced =>
      KeyPackageRetryDisposition.retryPromptly,
    // Local breakage: retry, but a tight loop over a broken FFI/store buys
    // nothing but wakeups.
    KeyPackageFailureKind.tickErrored => KeyPackageRetryDisposition.retryLater,
    // Nothing a timer can fix. No secret to sign with (re-login re-arms
    // maintenance anyway), or no relay to publish to — the Rust tick returns
    // before any network work until the user adds one, so every "retry" would
    // be the same early return at a faster cadence.
    KeyPackageFailureKind.identityUnavailable ||
    KeyPackageFailureKind.noRelaysConfigured ||
    KeyPackageFailureKind.awaitingResetAcknowledgement =>
      KeyPackageRetryDisposition.awaitUserAction,
  };

  @override
  String toString() =>
      'KeyPackageMaintenanceFailed(${kind.name}, ${disposition.name}, '
      'relayErrors: ${magnitudeBucket(relayErrors)}, '
      'initKeyPurged: $expiredInitKeyPurged, '
      'clock: ${clockRejected ?? "-"})';
}

/// What an M8 relay-list maintenance tick did for one category (mirrors the
/// Rust `RelayListActionFfi`, plus [failed]).
enum RelayListMaintenanceAction {
  /// Publishing is suppressed by the stored per-category toggle.
  suppressed,

  /// A current list was already reachable — no change.
  alreadyCurrent,

  /// The list was (re)published and at least one relay acknowledged it.
  republished,

  /// Nothing published: the storage-reset notice has not been dismissed yet.
  awaitingResetAcknowledgement,

  /// The category has no relay configured even after the seed.
  nothingConfigured,

  /// A republish was needed and no relay acknowledged it.
  unacknowledged,

  /// The tick reached no verdict: it threw, or its local read failed.
  failed,

  /// Nothing published: the tick was away from the user with nothing the
  /// background may send. Not a failure, and no verdict either.
  awaitingForeground,
}

/// Presence-only per-category tally of an M8 relay-list maintenance tick.
///
/// No defaults: a result that defaulted to "current" is how a thrown tick
/// used to read as a healthy one.
@immutable
class RelayListCategoryResult {
  /// Creates a per-category relay-list result.
  const RelayListCategoryResult({
    required this.action,
    required this.ownConfirmed,
    this.respondersProbed = 0,
    this.relayErrors = 0,
    this.clockRejected,
  }) : assert(
         !ownConfirmed ||
             action == RelayListMaintenanceAction.alreadyCurrent ||
             action == RelayListMaintenanceAction.republished ||
             action == RelayListMaintenanceAction.unacknowledged,
         'only a tick that reached a relay can confirm an own relay',
       );

  /// A category whose tick reached no verdict.
  static const failed = RelayListCategoryResult(
    action: RelayListMaintenanceAction.failed,
    ownConfirmed: false,
  );

  /// What the tick did for this category.
  final RelayListMaintenanceAction action;

  /// Whether one of the user's OWN relays for this category serves a current
  /// list after this tick. A lookup relay's copy never sets it.
  final bool ownConfirmed;

  /// Responding relays the probe reached, own and lookup.
  final int respondersProbed;

  /// Relay probes/publishes that errored (tallied, never fatal).
  final int relayErrors;

  /// When no relay took the list this tick: what the refusals blamed on this
  /// device's clock.
  final DeviceClockComplaintFfi? clockRejected;

  /// Whether the next tick should come sooner than the nominal cadence: no
  /// own relay is known to serve the list, and a relay coming back can fix
  /// that. A write only a lookup relay refused leaves an own-confirmed list
  /// findable, so it waits for the nominal tick. The other actions wait on the
  /// user (or on their deliberate setting), which no retry substitutes for.
  bool get needsPromptRetry => switch (action) {
    RelayListMaintenanceAction.failed => true,
    RelayListMaintenanceAction.alreadyCurrent ||
    RelayListMaintenanceAction.republished ||
    RelayListMaintenanceAction.unacknowledged => !ownConfirmed,
    // The return to the foreground runs it, not a timer.
    RelayListMaintenanceAction.awaitingForeground => false,
    RelayListMaintenanceAction.suppressed ||
    RelayListMaintenanceAction.awaitingResetAcknowledgement ||
    RelayListMaintenanceAction.nothingConfigured => false,
  };

  @override
  String toString() =>
      'RelayListCategoryResult(${action.name}, ownConfirmed: $ownConfirmed, '
      'responders: ${magnitudeBucket(respondersProbed)}, '
      'relayErrors: ${magnitudeBucket(relayErrors)}, '
      'clock: ${clockRejected ?? "-"})';
}

/// Presence-only result of an M8 relay-list maintenance tick (both categories).
///
/// Counters + action enums only — leak-free (Security Rule 4/6). Mirrors the
/// Rust `RelayListMaintenanceOutcomeFfi`.
@immutable
class RelayListMaintenanceResult {
  /// Creates a relay-list maintenance result.
  const RelayListMaintenanceResult({
    required this.inbox,
    required this.keyPackage,
  });

  /// A tick that reached no verdict for either category.
  const RelayListMaintenanceResult.failed()
    : inbox = RelayListCategoryResult.failed,
      keyPackage = RelayListCategoryResult.failed;

  /// The inbox (kind 10050) category outcome.
  final RelayListCategoryResult inbox;

  /// The `KeyPackage`-discovery (kind 10002 NIP-65) category outcome.
  final RelayListCategoryResult keyPackage;

  /// Whether either category wants a prompt retry
  /// ([RelayListCategoryResult.needsPromptRetry]).
  bool get needsPromptRetry =>
      inbox.needsPromptRetry || keyPackage.needsPromptRetry;

  /// Whether either category waits for the app to be back in front.
  bool get awaitsForeground =>
      inbox.action == RelayListMaintenanceAction.awaitingForeground ||
      keyPackage.action == RelayListMaintenanceAction.awaitingForeground;

  /// What the relays that refused a list this tick blamed on this device's
  /// clock, whichever list it was.
  DeviceClockComplaintFfi? get clockRejected =>
      keyPackage.clockRejected ?? inbox.clockRejected;
}

/// What an M8 subscription-health tick did (presence-only, mirrors the Rust
/// `SubscriptionHealthActionFfi`).
enum SubscriptionHealthAction {
  /// No live engine session — the inert no-op that ships while the live-sync
  /// engine is off.
  engineOff,

  /// The engine is running and every relay is connected — nothing to do.
  healthy,

  /// A relay had dropped, or a REQ the session expects was missing from the
  /// pool, so the WHOLE session was re-anchored (pool reconnected, every
  /// subscription re-issued at its cursor).
  resubscribed,

  /// Delivery silence alone: every socket was up and every REQ registered, so
  /// only the `(relay, sub)` endpoints that had gone quiet were re-issued.
  ///
  /// Distinct from [resubscribed] because the two differ by orders of magnitude
  /// in cost, and because this one is EXPECTED on a device whose circles are
  /// simply idle — folding it into [resubscribed] would show a normal quiet
  /// device as repeatedly losing its relays. For "did the receive plane get
  /// repaired?" purposes a caller should treat it like [resubscribed].
  targetedReanchor,

  /// The engine is PAUSED between background bursts: it holds no standing REQ
  /// and no socket, so there was nothing for this tick to heal.
  ///
  /// Proof of nothing, like [engineOff] — the next burst re-issues every REQ at
  /// its persisted cursor, which is what a healer would have done. A caller
  /// that read it as "the receive plane is whole" would clear a real fault
  /// latch on the strength of a session it never inspected.
  paused,

  /// A relay had dropped, or a REQ the session expects was missing, and the
  /// tick carried no foreground claim: nothing was re-anchored. The
  /// whole-session repair is the foreground's, and waits for a tick or a
  /// resume that finds the app's lifecycle `resumed`.
  ///
  /// The opposite of proof: the tick saw a receive plane that is not whole
  /// and left it so. It must never clear a fault latch.
  awaitingForeground,
}

/// Presence-only result of an M8 subscription-health maintenance tick.
///
/// Counters + an action enum only — never a relay url, group id, or pubkey — so
/// it is leak-free (Security Rule 4/6). Mirrors the Rust
/// `SubscriptionHealthOutcomeFfi`.
@immutable
class SubscriptionHealthResult {
  /// Creates a subscription-health result.
  const SubscriptionHealthResult({
    this.action = SubscriptionHealthAction.engineOff,
    this.relaysTotal = 0,
    this.relaysStillConnecting = 0,
    this.relaysDisconnected = 0,
    this.subscriptionsExpected = 0,
    this.subscriptionsLive = 0,
    this.subscriptionsSilent = 0,
  });

  /// An empty (engine-off) result — the best-effort failure fallback.
  const SubscriptionHealthResult.empty() : this();

  /// What the tick did.
  final SubscriptionHealthAction action;

  /// Relays in the engine pool at check time (0 when engine off).
  final int relaysTotal;

  /// Relays still coming up at check time — `Initialized`/`Pending`/
  /// `Connecting` (0 when engine off). A transient state that never triggers a
  /// resubscribe; surfaced so a caller can tell "all healthy" from "some still
  /// connecting".
  final int relaysStillConnecting;

  /// Relays found dropped at check time (0 when engine off).
  final int relaysDisconnected;

  /// `(relay, subscription)` REQ pairs the active session expected to be live
  /// (0 when engine off or no session has started).
  final int subscriptionsExpected;

  /// How many of those the relay pool still held.
  ///
  /// A shortfall against [subscriptionsExpected] is a REQ a relay ended with
  /// `CLOSED` that nothing upstream will re-issue. It is the only counter that
  /// can show a receive blackout behind a live socket — the relay stays
  /// connected, so [relaysDisconnected] reads 0 throughout.
  final int subscriptionsLive;

  /// Group REQs, still present in the pool, that had delivered neither an event
  /// nor an `EOSE` within the delivery-silence window.
  ///
  /// The inbox is never counted (a quiet inbox is the normal state). This is
  /// what a [SubscriptionHealthAction.targetedReanchor] acted on. Not a failure
  /// signal on its own: a circle whose members are not sharing is legitimately
  /// silent forever.
  final int subscriptionsSilent;
}

/// Exception thrown when relay operations fail.
class RelayServiceException implements Exception {
  /// Creates a [RelayServiceException] with the given message.
  const RelayServiceException(this.message);

  /// The error message.
  final String message;

  @override
  String toString() => 'RelayServiceException: $message';
}

/// Thrown when no relay accepted an event and at least one blamed this
/// device's clock.
///
/// A distinct type rather than a flag on [RelayServiceException] because the
/// two demand different handling and different words: an ordinary publish
/// failure is transient and worth retrying, whereas this one persists until
/// the user fixes their clock. A user told "location sharing is failing"
/// cannot act; a user told "this phone's clock is wrong" can.
///
/// Carries no relay-controlled text: the direction is classified in Rust
/// (`haven_core::relay::clock_skew`) and crosses the FFI as a typed field of
/// the publish failure; the relay's own words are discarded there and never
/// reach a log line or a UI string (Security Rule 8).
class RelayClockRejectionException implements Exception {
  /// Creates a clock-rejection exception.
  const RelayClockRejectionException(this.complaint);

  /// The direction the relays reported.
  final DeviceClockComplaintFfi complaint;

  @override
  String toString() => 'RelayClockRejectionException($complaint)';
}

/// Result of publishing an event to relays.
@immutable
class PublishResult {
  /// Creates a new [PublishResult].
  const PublishResult({
    required this.eventId,
    required this.acceptedBy,
    required this.rejectedBy,
    required this.failed,
  });

  /// The event ID that was published.
  final String eventId;

  /// Relay URLs that accepted the event.
  final List<String> acceptedBy;

  /// Relay URLs that rejected the event with reasons.
  final List<RelayRejection> rejectedBy;

  /// Relay URLs that failed to respond.
  final List<String> failed;

  /// Whether the publish was successful (at least one relay accepted).
  bool get isSuccess => acceptedBy.isNotEmpty;

  @override
  String toString() =>
      'PublishResult(accepted: ${magnitudeBucket(acceptedBy.length)}, '
      'rejected: ${magnitudeBucket(rejectedBy.length)}, '
      'failed: ${magnitudeBucket(failed.length)})';
}

/// Represents a relay rejection with reason.
@immutable
class RelayRejection {
  /// Creates a new [RelayRejection].
  const RelayRejection({required this.relay, required this.reason});

  /// The relay URL that rejected.
  final String relay;

  /// The reason for rejection.
  final String reason;
}

/// How one relay answered a read of the user's own inbox (kind 1059).
enum InboxRead {
  /// It ended the read with `EOSE`: what it holds for this account, it sent.
  served,

  /// It refused the read: an invitation stored there is not read from it.
  refused,

  /// It was reached but did not finish its answer.
  incomplete,

  /// It could not be reached.
  unreached,
}

/// The [InboxRead] an FFI verdict names.
InboxRead inboxReadOf(InboxReadFfi read) => switch (read) {
  InboxReadFfi.served => InboxRead.served,
  InboxReadFfi.refused => InboxRead.refused,
  InboxReadFfi.incomplete => InboxRead.incomplete,
  InboxReadFfi.unreached => InboxRead.unreached,
};

/// Per-relay result of a gift-wrap fetch.
///
/// Only [InboxRead.served] says the relay sent everything it holds for this
/// account; [events] are the wraps that arrived, whatever [read] says.
@immutable
class RelayGiftWrapFetch {
  /// Creates a [RelayGiftWrapFetch].
  const RelayGiftWrapFetch({
    required this.relayUrl,
    required this.read,
    required this.events,
  });

  /// The relay URL that was queried.
  final String relayUrl;

  /// How the relay answered the read.
  final InboxRead read;

  /// Gift-wrap event JSON strings fetched from this relay.
  final List<String> events;
}

/// Abstract interface for relay services.
///
/// Handles fetching KeyPackages and publishing events via Nostr relays.
abstract class RelayService implements BackgroundSendsLatch {
  /// Fetches a user's NIP-65 general relay list (kind 10002).
  ///
  /// Returns the read-capable relay URLs from the user's general-purpose relay
  /// list.
  /// Used as a fallback when inbox relays (kind 10050) are not available.
  ///
  /// Returns an empty list if no relay list is found.
  ///
  /// Throws [RelayServiceException] if the fetch fails.
  Future<List<String>> fetchNip65Relays(String pubkey);

  /// Fetches the KeyPackage (kind 30443) to invite a user with.
  ///
  /// Fetches from the user's NIP-65 (kind 10002) write-capable relays,
  /// falling back to the discovery relays. The package is chosen for one
  /// invite target — the existing circle [mlsGroupId], or a new circle when
  /// it is `null` — so one the target cannot admit is never preferred to one
  /// it can, however recently it was published.
  ///
  /// Returns `null` only when every relay holding the person's packages that
  /// connected answered in full and none held one (they may not have Haven
  /// yet).
  ///
  /// Throws [RelayServiceException] if the fetch fails or the lookup could
  /// not finish: absence is then unproven, and worth retrying.
  Future<KeyPackageData?> fetchKeyPackage(
    String pubkey, {
    List<int>? mlsGroupId,
  });

  /// Publishes a signed event to relays.
  ///
  /// Takes up to three attempts before giving up, so an event whose loss
  /// cannot be repaired by a later send — a KeyPackage, a relay list, a
  /// deletion — is worth the radio time. A group message (kind 445) and a
  /// gift wrap (kind 1059) are refused: each leaves the device only from its
  /// record, through the fanout driver.
  ///
  /// Returns the publish result with success/failure per relay.
  ///
  /// Throws [RelayClockRejectionException] when no relay accepted and at
  /// least one blamed this device's clock, and [RelayServiceException] for
  /// every other failure.
  Future<PublishResult> publishEvent({
    required String eventJson,
    required List<String> relays,
  });

  /// Fetches the gift-wrapped events (kind 1059) addressed to this account.
  ///
  /// Queries relays for NIP-59 gift wrap events addressed to the identity of
  /// the circle manager, answering a relay's NIP-42 challenge as that
  /// identity, so a relay serving gift wraps only to their recipient is read
  /// too. Use [since] to restrict results to events after a timestamp.
  ///
  /// Returns a list of gift-wrap event JSON strings.
  ///
  /// Throws [RelayServiceException] if fetching fails.
  Future<List<String>> fetchGiftWraps({
    required List<String> relays,
    DateTime? since,
  });

  /// Fetches gift wraps from each relay independently, reporting how each
  /// relay answered the read.
  ///
  /// Unlike [fetchGiftWraps] (one merged list with no per-relay
  /// attribution), this queries each relay on its own and returns a
  /// per-relay outcome, so callers can show an accurate tally. A relay that
  /// served the read with zero events is [InboxRead.served] with an empty
  /// event list — distinct from one that refused it (even after this account
  /// answered its NIP-42 challenge), did not finish or could not be reached.
  ///
  /// Throws [RelayServiceException] only if the call fails entirely (e.g.
  /// URL validation). Per-relay failures are reported in
  /// [RelayGiftWrapFetch.read], never thrown.
  Future<List<RelayGiftWrapFetch>> fetchGiftWrapsPerRelay({
    required List<String> relays,
    DateTime? since,
  });

  /// Runs an M7 catch-up sweep over every visible circle: it receives, and
  /// then one hold sends what [sends] allows.
  ///
  /// Without `sends.permitted` it begins no change of a circle; what was
  /// begun is finished. `sends.windowMs` bounds that hold from the call, and
  /// only a caller the operating system leaves unbounded names none.
  /// Best-effort — returns a [CatchupResult.empty] on failure rather
  /// than throwing. `circle` is the circle-manager FFI handle (from
  /// [CircleService.getCircleManagerFfi]).
  ///
  /// `ownPubkeyHex` no longer crosses the FFI: the sweep drops self-echoes
  /// against the MLS-authenticated identity it reads off the session, which is
  /// the only value that can be trusted for that comparison. It stays on this
  /// interface as the caller's identity gate — `CatchupService` sweeps nothing
  /// when there is no identity to sweep for.
  Future<CatchupResult> runCatchup({
    required CircleManagerFfi circle,
    required String ownPubkeyHex,
    required BackgroundSendsFfi sends,
    int maxDurationSecs = kSweepSecs,
  });

  /// Runs only the redelivery of objects the engine refused for a local
  /// resource bound, for only the circles that owe one — what the live plane's
  /// `refetchOwed` status asks for. Sweeps no window. Best-effort — returns a
  /// [CatchupResult.empty] on failure rather than throwing. [inFront] and
  /// [background] are as `CircleChangeDriver.resume`'s.
  Future<CatchupResult> runRefusedRefetch({
    required CircleManagerFfi circle,
    required bool Function() inFront,
    required BackgroundSendsRead background,
    int maxDurationSecs = 20,
  });

  /// Runs an M8 `KeyPackage` maintenance tick (kinds 30443 + 443).
  ///
  /// Probes the user's OWN `KeyPackage` relays for a live-material canonical
  /// and republishes into a stable NIP-33 `d` slot only when none is
  /// reachable — the Rust core owns the whole decision (live-material gate +
  /// stable-`d` seeding). `circle` is the circle-manager FFI handle (from
  /// [CircleService.getCircleManagerFfi]), whose session signs.
  ///
  /// [foreground] is the caller's claim that the app's lifecycle reads
  /// `resumed`: pass `appIsResumed()` and nothing looser. Without it the tick
  /// does nothing ([KeyPackageMaintenanceAwaitingForeground]); a background
  /// burst's upkeep is the live session's own.
  ///
  /// Best-effort — it does not throw (a background/timer tick must never
  /// throw). It reports failure *as a value*: a
  /// [KeyPackageMaintenanceFailed], which is a distinct variant of the sealed
  /// [KeyPackageMaintenanceOutcome] and therefore cannot be mistaken for
  /// [KeyPackageMaintenanceHealthy].
  ///
  /// ## Two zero-responder cases, separated by `relaysTargeted` (gap closed)
  ///
  /// "No `KeyPackage` relays are configured" and "every configured relay was
  /// unreachable" are reported identically by every OTHER field of
  /// `KpMaintenanceOutcomeFfi` — action `alreadyHealthy`,
  /// `respondersProbed == 0`, `relayErrors == 0` — because the Rust decision
  /// fails closed in both cases. They used to collapse into a single
  /// [KeyPackageFailureKind.noRelayResponded] here, which retried a
  /// misconfigured account forever on the fast ladder and told an offline user
  /// to go change a setting.
  ///
  /// The core now reports `relaysTargeted` (the configured own-relay count,
  /// taken before any relay is contacted) and it is the ONLY field that tells
  /// them apart:
  ///
  /// * `relaysTargeted == 0` → [KeyPackageFailureKind.noRelaysConfigured] →
  ///   [KeyPackageRetryDisposition.awaitUserAction].
  /// * `relaysTargeted > 0` with `respondersProbed == 0` →
  ///   [KeyPackageFailureKind.noRelayResponded] →
  ///   [KeyPackageRetryDisposition.retryPromptly].
  ///
  /// `classifyKeyPackageMaintenance` owns that split; the reasoning is kept
  /// here because the two cases still look identical on the wire, so anything
  /// that drops the field re-collapses them silently.
  @useResult
  Future<KeyPackageMaintenanceOutcome> maintainKeyPackage({
    required CircleManagerFfi circle,
    required bool foreground,
  });

  /// Runs an M8 relay-list maintenance tick (kind 10050 inbox + kind 10002
  /// NIP-65 `KeyPackage`-discovery list).
  ///
  /// Network-probes the user's own relays for each list, and the lookup
  /// relays inviters search (owner decision OD-B, 2026-11-12), and republishes
  /// the same list to any responding relay missing it or holding a drifted
  /// one, honoring the per-category privacy toggle. The 10002 goes before the
  /// 10050. `circle` is the circle-manager FFI handle; the secret bytes are
  /// consumed by the FFI and zeroized Rust-side.
  ///
  /// [inFront] is the app's lifecycle read, made as the call to the core is:
  /// pass `appIsResumed` and nothing looser, and `neverInFront` from a
  /// background burst. Only in front does the pass also ask each own inbox
  /// relay for this account's gift wraps, on identity connections of its
  /// own, for the Relays page's refusal warning; without it the board keeps
  /// the last answers.
  ///
  /// [background] reads what a pass away from the user may send, as
  /// `CircleChangeDriver.resume` takes it; where it answers `null`, no list is
  /// published.
  ///
  /// Best-effort — returns [RelayListMaintenanceResult.failed] on failure
  /// rather than throwing.
  Future<RelayListMaintenanceResult> maintainRelayList({
    required CircleManagerFfi circle,
    required List<int> identitySecretBytes,
    required bool Function() inFront,
    required BackgroundSendsRead background,
  });

  /// Runs an M8 subscription-health maintenance tick (engine-coupled).
  ///
  /// Reads the live-sync engine's session: with no running engine it returns
  /// the inert [SubscriptionHealthAction.engineOff] no-op (so it ships inert
  /// while the engine is off). When the engine is live it snapshots relay
  /// connectivity and re-anchors every subscription at its persisted cursor if
  /// any relay has dropped. Takes no secret and no circle handle.
  ///
  /// [foreground] is the caller's claim that the app's lifecycle reads
  /// `resumed`: pass `appIsResumed()` and nothing looser. Only with it does
  /// the tick make that whole-session re-anchor, put a session that was only
  /// started in the engine's foreground lifecycle, or ask for a drive of the
  /// stored fanout records; without it the tick changes no lifecycle and
  /// answers [SubscriptionHealthAction.awaitingForeground] where the
  /// re-anchor was due.
  ///
  /// Best-effort — returns a [SubscriptionHealthResult.empty] on failure rather
  /// than throwing.
  Future<SubscriptionHealthResult> maintainSubscriptionHealth({
    required bool foreground,
  });

  /// Fetches MLS group messages (kind 445) from relays.
  ///
  /// Queries relays for encrypted group messages using h-tag routing.
  ///
  /// Returns a list of event JSON strings.
  ///
  /// Throws [RelayServiceException] if fetching fails.
  Future<List<String>> fetchGroupMessages({
    required List<int> nostrGroupId,
    required List<String> relays,
    DateTime? since,
    int? limit,
  });

  /// Removes a single relay from the persistent connection pool by URL.
  ///
  /// Used by the relay-preferences UI when the user explicitly removes
  /// a relay so the app does not continue leaking metadata via an idle
  /// WebSocket. Routed through the same `nostr_sdk::Client` used by all
  /// other relay operations so removal is symmetric with addition.
  ///
  /// Best-effort: returns successfully even when the relay was never
  /// connected. Failures are logged, never rethrown.
  Future<void> disconnectRelay(String url);
}
