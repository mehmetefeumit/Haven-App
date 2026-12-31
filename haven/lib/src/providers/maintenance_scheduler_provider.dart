/// M8 scheduled-resilience maintenance driver (M8-0 / M8-4 / M8-5).
///
/// Owns four self-rescheduling timers that periodically ask the Rust core to
/// keep the user reachable:
///
/// - **`KeyPackage`** (kinds 30443 + 443) — republish-if-missing so a peer can
///   always fetch fresh init-key material to invite the user. Nominal 10 min.
/// - **Relay list** (kind 10002 NIP-65 `KeyPackage`, then kind 10050 inbox) —
///   republish-if-drifted so the user's own relays, and the lookup relays
///   inviters search, keep advertising where to reach them. Nominal 30 min;
///   a list no own relay confirms retries on the same prompt ladder as the
///   `KeyPackage`, in the foreground only.
/// - **Subscription health** (M8-4) — heal dropped live-sync relay connections
///   by re-anchoring subscriptions at their cursors. Nominal 15 min. Engine-
///   coupled: its FFI self-gates on the engine `SESSION`, so it is an inert
///   no-op while `liveSyncEnabled` is off (the engine is never started).
/// - **Public-profile anti-entropy** — bound how stale a co-member's kind-0
///   name/photo can get in a long session where no resume or circle-select
///   ever fires. Nominal 45 min. Unlike the other three, this one *dispatches*
///   work rather than awaiting it: overlap protection lives in
///   `MemberProfileRefreshNotifier`, so `_profileAntiEntropyInFlight` does not
///   bound the fetch's duration the way the other in-flight flags do.
///
/// Every task is foreground-only, on every platform, since every one of them
/// contacts relays with no UI to render the result. The first three are gated
/// at ARMING time (`suspendForBackground` on the way out, `rearmForForeground`
/// on the way in, both called by `MapShell`) and health again when its tick
/// fires; the profile sweep keeps its armed timer and gates inside the tick
/// (`_appIsForegrounded`).
///
/// Subscription health used to carve itself out of that rule on the iOS
/// keep-alive branch, where the paused process kept a standing subscription and
/// this tick was its only Dart-side repair. P4 removed the thing that was being
/// repaired: on that branch the background receive path is now ONE BOUNDED
/// BURST PER PUBLISH TICK, and every burst re-anchors every REQ at its
/// persisted cursor — every 72-168 s, an order of magnitude more often than a
/// 15-minute tick, and at the only instants Haven is permitted to hold a socket
/// at all. A health timer surviving there could only take that back: between
/// bursts the engine answers `paused`, so the tick is a wake that inspects
/// nothing; one landing DURING a burst passes the engine's `paused` gate (a
/// burst clears the flag for its whole duration), reads the mid-`connect()`
/// pool as dropped, and repairs it through the FOREGROUND re-anchor — standing
/// REQs, an inbox REQ replaying 96 h of gift wraps keyed on this npub, and a
/// socket left open until the next burst's pause, at an instant that is not a
/// publish. So the burst is the repair, and health is gated exactly like
/// `KeyPackage` and relay-list.
///
/// ## Why Dart-timer-driven (not a Rust cron)
///
/// The relay-list task signs with the identity secret (10050/10002), which
/// lives only in Dart (Flutter secure storage): threading it into a long-lived
/// Rust task would violate Security Rule 9. So Dart owns the *cadence + that
/// secret*; Rust owns the *logic*. The relay-list tick re-fetches the secret
/// and scrubs it — see `MaintenanceService`. (The open session signs a
/// `KeyPackage`, and the health tick needs no secret.)
///
/// ## Engine-independence
///
/// The `KeyPackage` + relay-list tasks fix reachability on today's short-poll
/// receive path, so they run whenever an identity is present, regardless of
/// `liveSyncEnabled`. The subscription-health task is engine-COUPLED but ships
/// **inert**: its FFI reads the engine `SESSION` and no-ops (`engineOff`) while
/// the engine is off, so the timer runs but does nothing until
/// `liveSyncEnabled` flips (M11) and the engine is started.
///
/// ## Fire-on-start + a causal handoff off the login publish
///
/// The first tick of each task fires after a short *initial settle* delay
/// rather than waiting a full interval — prompt enough to be a real startup
/// safety net, but not racing the app's first frames. In addition, the first
/// `KeyPackage` tick (and the first relay-list tick, which would otherwise
/// probe the lists the login publish is still writing) performs a **causal
/// handoff**: it `await`s the login-time
/// publish (`keyPackagePublisherProvider`, read in `MapShell.initState`) to
/// *settle* (timeout-capped, best-effort) before probing. This closes a
/// NIP-33 fragmentation edge: if maintenance probed before the login publish
/// landed, it would find no canonical and mint a *fresh* `d` slot competing
/// with the login publish's slot. Waiting for the publish to settle lets
/// maintenance instead **seed** its stable `d` from the just-published
/// canonical (or, if the login publish genuinely failed, publish the first
/// KeyPackage with no rival). The initial delay is a best-effort settle, NOT
/// a protocol guarantee — the `await` is what makes the ordering causal.
///
/// ## Jitter (privacy)
///
/// Each recurring interval is sampled uniformly in `[interval*0.75,
/// interval*1.25]` via `Random.secure`, so the per-tick relay probe is not on
/// a fixed cadence (a weak but free anti-fingerprinting measure). This is an
/// intentional improvement over the plan's literal `Timer.periodic`.
///
/// ## Lifetime + teardown
///
/// Anchored once in `MapShell` via `ref.read(maintenanceSchedulerProvider
/// .notifier)`. All timers are cancelled on dispose ([Ref.onDispose]) and the
/// provider is explicitly invalidated in `IdentityNotifier.deleteIdentity`, so
/// no *new* secret-bearing republish tick is armed after logout. A tick that is
/// already mid-FFI when logout fires completes with its already-scrubbed secret
/// buffer (bounded, publishes only the user's own public 30443/10050/10002 to
/// their own relays — no secret survives).
///
/// Riverpod reuses the *same* notifier instance across an `invalidate`+re-read
/// (verified), so a delete→re-login re-runs [build] on this instance while a
/// prior tick may still be settling. A monotonic generation counter fences each
/// lifecycle: a stale tick from a superseded generation never reschedules or
/// arms a timer, so it cannot orphan or double the new generation's timers.
library;

import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/widgets.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import 'package:haven/src/services/background_burst_coordinator.dart';
import 'package:haven/src/services/mls_session_handover.dart';
import 'package:haven/src/constants/profile_refresh_tiers.dart';
import 'package:haven/src/providers/circle_left_provider.dart';
import 'package:haven/src/providers/circles_provider.dart';
import 'package:haven/src/providers/key_package_provider.dart';
import 'package:haven/src/providers/member_profile_refresh_provider.dart';
import 'package:haven/src/providers/own_reachability_provider.dart';
import 'package:haven/src/providers/service_providers.dart';
import 'package:haven/src/providers/sharing_health_provider.dart';
import 'package:haven/src/services/background_sends_gate.dart';
import 'package:haven/src/services/clock_skew_detector.dart' show ClockedSend;
import 'package:haven/src/services/leaver_backstop.dart' show LeaveCarryOn;
import 'package:haven/src/services/pending_leave_service.dart';
import 'package:haven/src/services/relay_service.dart';
import 'package:haven/src/utils/log_alias.dart';
import 'package:shared_preferences/shared_preferences.dart';

// ---------------------------------------------------------------------------
// Interval constants
// ---------------------------------------------------------------------------

/// Nominal `KeyPackage` maintenance interval (jittered ±25 % per tick).
const Duration keyPackageMaintenanceInterval = Duration(minutes: 10);

/// First retry delay after a `KeyPackage` tick reported a *transient* failure
/// ([KeyPackageRetryDisposition.retryPromptly]) — a relay that did not answer,
/// or a publish no relay acknowledged — or a relay-list tick left a list
/// unconfirmed ([RelayListMaintenanceResult.needsPromptRetry]).
///
/// Doubles per consecutive failure up to [reachabilityRetryMaxDelay]. The whole
/// ladder sits strictly inside both nominal intervals' jitter floors (see that
/// constant), so a failing tick always comes back sooner than a healthy one —
/// which is the entire point: between the failed publish and the next
/// successful one, nobody can invite this account.
const Duration reachabilityRetryPromptDelay = Duration(seconds: 60);

/// Flat retry delay after a `KeyPackage` tick reported a *local* failure
/// ([KeyPackageRetryDisposition.retryLater]) — a broken FFI call or MLS store.
///
/// Not laddered: repeating a broken local call faster buys nothing, and the
/// condition does not heal on a relay's timescale.
const Duration keyPackageRetryLaterDelay = Duration(minutes: 5);

/// Cap on the `KeyPackage` and relay-list retry ladder.
///
/// Chosen so the jittered retry (max `5 min × 1.25` = 6 min 15 s) stays below
/// the lower jittered nominal floor (`KeyPackage`: `10 min × 0.75` = 7 min
/// 30 s). A retry that can land later than the ordinary cadence is not a retry.
const Duration reachabilityRetryMaxDelay = Duration(minutes: 5);

/// Nominal relay-list maintenance interval (jittered ±25 % per tick).
const Duration relayListMaintenanceInterval = Duration(minutes: 30);

/// The soonest a drive's answer may bring the next one: MDK answers zero when
/// work came due while the drive ran.
const Duration maintenanceWakeFloor = Duration(seconds: 60);

/// Nominal subscription-health interval (jittered ±25 % per tick). Engine-
/// coupled; a cheap `SESSION`-read no-op while the live-sync engine is off.
const Duration subscriptionHealthInterval = Duration(minutes: 15);

/// Initial settle delay before the first `KeyPackage` tick. Best-effort only —
/// the causal `await` on the login publish (see [_awaitLoginPublishSettled]) is
/// what actually orders maintenance after the login-time publish.
const Duration _keyPackageInitialDelay = Duration(minutes: 2);

/// Initial settle delay before the first relay-list tick.
const Duration _relayListInitialDelay = Duration(minutes: 1);

/// Initial settle delay before the first subscription-health tick.
const Duration _healthInitialDelay = Duration(seconds: 90);

/// Initial settle delay before the first public-profile anti-entropy tick.
///
/// Deliberately later than the other tasks: `MapShell` already fires a
/// cold-start profile refresh ~5 s in, so an early tick here would be a
/// guaranteed no-op. This is the *idle-session* safety net.
const Duration _profileAntiEntropyInitialDelay = Duration(minutes: 10);

/// Cap on how long the first `KeyPackage` and relay-list ticks wait for the
/// login publish to settle before proceeding regardless (a wedged publish must
/// not stall maintenance forever).
const Duration _loginPublishSettleTimeout = Duration(seconds: 60);

/// Clock behind the deadlines a background burst's fold and the return to the
/// foreground read.
///
/// Injectable so a fold can be driven at an exact instant in tests instead of
/// against the wall clock. `FakeAsync` fakes timers, not [DateTime.now], so
/// without this the due-time arithmetic could only be exercised by waiting.
final maintenanceClockProvider = Provider<DateTime Function()>(
  (_) => DateTime.now,
);

// ---------------------------------------------------------------------------
// Notifier
// ---------------------------------------------------------------------------

/// Owns the four maintenance timers for the foreground session.
///
/// Created once and kept alive for the session; on dispose all timers are
/// cancelled. Each task self-reschedules after every fire (one-shot timers, so
/// the next tick is only armed once the current one settles — the no-overlap
/// guard additionally protects against any external/concurrent trigger).
class MaintenanceSchedulerNotifier extends Notifier<void>
    implements BurstMaintenance {
  Timer? _keyPackageTimer;
  Timer? _relayListTimer;
  Timer? _healthTimer;

  /// The one wake for the work MDK's maintenance scheduled, and when it is
  /// due: replaced by each drive's answer.
  Timer? _maintenanceWake;
  DateTime? _maintenanceWakeDueAt;
  Timer? _profileAntiEntropyTimer;

  bool _keyPackageInFlight = false;
  bool _relayListInFlight = false;
  bool _healthInFlight = false;
  bool _driveInFlight = false;
  bool _profileAntiEntropyInFlight = false;
  bool _disposed = false;

  /// Whether the first `KeyPackage` tick of the current generation still owes
  /// the login-publish causal handoff. Reset per generation in [build].
  bool _awaitedLoginPublish = false;

  /// The same handoff for the first relay-list tick: one that ran beside the
  /// login publish would probe the lists it is still writing.
  bool _relayListAwaitedLoginPublish = false;

  /// Consecutive `KeyPackage` ticks that reported a retryable failure. Drives
  /// the retry ladder; reset to 0 by any tick that did not. Reset per
  /// generation in [build].
  int _keyPackageFailureStreak = 0;

  /// Consecutive foreground relay-list ticks that left a list unconfirmed.
  /// Reset to 0 by a tick that did not; reset per generation in [build].
  int _relayListFailureStreak = 0;

  /// Monotonic lifecycle counter. Riverpod reuses this notifier instance across
  /// an `invalidate`+re-read, so a settling tick from a superseded lifecycle
  /// must not touch the current one — every tick captures its generation and
  /// bails (no reschedule, no state mutation) once it is stale.
  int _generation = 0;

  /// When the `KeyPackage` / relay-list tasks next come due.
  ///
  /// Recorded at every arm, whether or not a timer was actually armed for it —
  /// both tasks stay un-armed while the app is backgrounded. A background burst
  /// folds the relay list in at the deadline the foreground timer would have
  /// fired at, and the return to the foreground runs an overdue `KeyPackage`
  /// tick at once.
  DateTime? _keyPackageDueAt;
  DateTime? _relayListDueAt;

  // Secure CSPRNG — shared across ticks to avoid per-tick allocation.
  final math.Random _rng = math.Random.secure();

  /// Test-only tally of how many times the `KeyPackage` timer has been armed
  /// (build + every reschedule). Lets a regression test prove that a stale tick
  /// from a superseded generation does NOT re-arm.
  int _keyPackageArmCount = 0;

  @override
  void build() {
    // Start a fresh lifecycle: cancel any prior timers, reset all per-lifecycle
    // state, and bump the generation so any in-flight tick from the prior
    // lifecycle fences itself out.
    _cancelAll();
    _disposed = false;
    _keyPackageInFlight = false;
    _relayListInFlight = false;
    _healthInFlight = false;
    _driveInFlight = false;
    _maintenanceWakeDueAt = null;
    _profileAntiEntropyInFlight = false;
    _awaitedLoginPublish = false;
    _relayListAwaitedLoginPublish = false;
    _keyPackageFailureStreak = 0;
    _relayListFailureStreak = 0;
    // A carry-on of the previous lifecycle ends at its next generation check
    // and is no caller's to join.
    _carryingOn = null;
    _passAsk = null;
    _owedFront = null;
    _owedBack = null;
    _unnamedFollowUp = LeaveCarryOn.unnamedWait;
    final generation = ++_generation;

    ref.onDispose(() {
      _disposed = true;
      _cancelAll();
    });

    // A publisher's list pass that waited for the app to be back in front and
    // ended after it was: the return re-armed before that was known.
    ref.listen(
      ownReachabilityProvider.select((own) => own.listsAwaitForeground),
      (_, waits) {
        if (waits && appIsResumed()) _armRelayList(Duration.zero, generation);
      },
    );

    // Fire-on-start: arm each task's first tick at its initial settle delay.
    _armKeyPackage(_keyPackageInitialDelay, generation);
    _armRelayList(_relayListInitialDelay, generation);
    // M8-4 subscription health: engine-coupled but ships inert (its FFI
    // self-gates on the engine SESSION), so the timer is armed on the same
    // foreground rule as the other two and the tick is a cheap no-op while
    // `liveSyncEnabled` is off.
    _armHealth(_healthInitialDelay, generation);
    // Public-profile anti-entropy: the only trigger that bounds staleness in a
    // long foreground session where no resume or circle-select ever fires.
    // The tick itself checks the app lifecycle (see `_appIsForegrounded`) —
    // widget lifetime is NOT a foreground proxy, since `MapShell` survives
    // backgrounding while location sharing keeps the isolate alive.
    _armProfileAntiEntropy(_profileAntiEntropyInitialDelay, generation);
  }

  void _cancelAll() {
    _leaveFollowUp?.cancel();
    _leaveFollowUp = null;
    _keyPackageTimer?.cancel();
    _keyPackageTimer = null;
    _relayListTimer?.cancel();
    _relayListTimer = null;
    _healthTimer?.cancel();
    _healthTimer = null;
    _maintenanceWake?.cancel();
    _maintenanceWake = null;
    _profileAntiEntropyTimer?.cancel();
    _profileAntiEntropyTimer = null;
  }

  /// Whether [generation] is still the live lifecycle and we are not disposed.
  bool _isCurrent(int generation) => !_disposed && generation == _generation;

  /// Arms (or re-arms) the `KeyPackage` timer for [generation], cancelling any
  /// prior one first so the single [Timer] field is always the sole live timer
  /// — no orphan can leak even if a tick is ever driven out-of-band.
  ///
  /// Nothing is armed while the app is backgrounded — see
  /// [rearmForForeground].
  void _armKeyPackage(Duration delay, int generation) {
    _keyPackageTimer?.cancel();
    _keyPackageTimer = null;
    // Before the foreground gate: the deadline outlives the timer, so a tick
    // overdue at the return to the foreground runs at once.
    _keyPackageDueAt = ref.read(maintenanceClockProvider)().add(delay);
    if (!_appIsForegrounded()) return;
    _keyPackageArmCount++;
    _keyPackageTimer = Timer(delay, () => _runKeyPackageTick(generation));
  }

  /// Arms (or re-arms) the relay-list timer for [generation]. Foreground-only,
  /// like [_armKeyPackage].
  void _armRelayList(Duration delay, int generation) {
    _relayListTimer?.cancel();
    _relayListTimer = null;
    _relayListDueAt = ref.read(maintenanceClockProvider)().add(delay);
    if (!_appIsForegrounded()) return;
    _relayListTimer = Timer(delay, () => _runRelayListTick(generation));
  }

  /// Runs a relay-list tick if one is due at [now] — the background burst's
  /// fold, on the burst's already-warm publish pool.
  ///
  /// Direct call, never a provider invalidation: an invalidation schedules
  /// work for a rebuild, and a paused app renders no frames, so the rebuild
  /// would land at the next resume — which is exactly when the task is least
  /// needed.
  ///
  /// Reuses [_runRelayListTick] wholesale, so the generation fence, the
  /// no-overlap guard, the retry ladder and the re-arm are the same ones the
  /// timer path gets. The re-arm records the next deadline and — being
  /// backgrounded — arms no timer, which is what keeps R14 true: the fold adds
  /// no background Dart timer. A burst is never the foreground, so the fold
  /// asks no inbox relay for gift wraps.
  @override
  Future<void> runRelayListIfDue(
    DateTime now,
    BackgroundSendsRead sends,
  ) async {
    if (_disposed) return;
    final dueAt = _relayListDueAt;
    if (dueAt == null || now.isBefore(dueAt)) return;
    await _runRelayListTick(_generation, burst: sends);
  }

  /// A burst's leave carry-on: a burst is never the foreground.
  @override
  Future<void> carryOnLeaves(BackgroundSendsRead sends) =>
      _carryOn(background: sends);

  /// The carry-on in flight, which every caller landing meanwhile joins, and
  /// what its current pass was asked.
  Future<void>? _carryingOn;
  _CarryOnAsk? _passAsk;

  /// What joiners asked that the pass in flight does not cover, one ask per
  /// kind — a foreground caller's, which claims from its lifecycle read and
  /// stops at a pause, and a burst's, which claims nothing and does not — run
  /// as one more pass each when it ends. An ask past the waits is always
  /// owed: the group update behind it may end a leave the pass already read.
  _CarryOnAsk? _owedFront;
  _CarryOnAsk? _owedBack;

  /// The one follow-up a leave still standing in front of the user arms, and
  /// what the next one waits when the core named no wait: the unnamed wait,
  /// doubling to the health tick's cadence, which carries it on from there.
  Timer? _leaveFollowUp;
  Duration _unnamedFollowUp = LeaveCarryOn.unnamedWait;

  /// Carries on every leave this device asked for — at the health tick, the
  /// start-up's and the resume's relay contact (with [migrateFirst], which
  /// moves a marker an older build left onto the core first), a group update
  /// an ingest reports ([pastWaits]), a standing leave's follow-up and each
  /// background burst — and forgets each circle a leave ended for, clearing
  /// its selection. Single-flight: a caller landing while one runs joins it,
  /// and what a joiner asked beyond that pass runs once more after it, within
  /// the lifecycle the carry-on began in. [inFront] is the foreground caller's
  /// lifecycle read; a burst comes through [carryOnLeaves]. Never throws.
  Future<void> carryOnLeavesNow({
    required bool Function() inFront,
    bool pastWaits = false,
    bool migrateFirst = false,
  }) => _carryOn(
    inFront: inFront,
    pastWaits: pastWaits,
    migrateFirst: migrateFirst,
  );

  Future<void> _carryOn({
    bool Function()? inFront,
    BackgroundSendsRead? background,
    bool pastWaits = false,
    bool migrateFirst = false,
  }) {
    if (_disposed) return Future<void>.value();
    final ask = (
      inFront: inFront,
      background: background,
      pastWaits: pastWaits,
      migrate: migrateFirst,
    );
    final running = _carryingOn;
    if (running != null) {
      _owe(ask);
      return running;
    }
    final generation = _generation;
    late final Future<void> flight;
    return flight = _carryingOn =
        () async {
          var next = ask;
          while (true) {
            _passAsk = next;
            await _carryOnOnce(
              inFront: next.inFront,
              background: next.background,
              pastWaits: next.pastWaits,
              migrate: next.migrate,
            );
            if (!_isCurrent(generation)) return;
            final owed = _owedBack ?? _owedFront;
            if (owed == null) return;
            if (identical(owed, _owedBack)) {
              _owedBack = null;
            } else {
              _owedFront = null;
            }
            next = owed;
          }
        }().whenComplete(() {
          // A newer lifecycle's carry-on is its own.
          if (!identical(_carryingOn, flight)) return;
          _carryingOn = null;
          _passAsk = null;
        });
  }

  /// Records what [ask] wants beyond the pass in flight.
  void _owe(_CarryOnAsk ask) {
    final pass = _passAsk;
    final front = ask.inFront != null;
    final covered =
        pass != null &&
        front == (pass.inFront != null) &&
        !ask.pastWaits &&
        (!ask.migrate || pass.migrate);
    if (covered) return;
    final owed = front ? _owedFront : _owedBack;
    final merged = (
      inFront: ask.inFront,
      background: ask.background,
      pastWaits: ask.pastWaits || (owed?.pastWaits ?? false),
      migrate: ask.migrate || (owed?.migrate ?? false),
    );
    if (front) {
      _owedFront = merged;
    } else {
      _owedBack = merged;
    }
  }

  Future<void> _carryOnOnce({
    required bool Function()? inFront,
    required BackgroundSendsRead? background,
    required bool pastWaits,
    required bool migrate,
  }) async {
    final generation = _generation;
    final forgetLeft = ref.read(forgetLeftCirclesProvider);
    try {
      if (migrate && inFront != null) {
        final left =
            await PendingLeaveService(
              prefs: await SharedPreferences.getInstance(),
            ).migrateToCore(
              circleService: ref.read(circleServiceProvider),
              inFront: inFront,
            );
        if (!_isCurrent(generation)) return;
        await forgetLeft(left);
        if (!_isCurrent(generation)) return;
      }
      final carried = await ref
          .read(maintenanceServiceProvider)
          .carryOnLeaves(
            inFront: inFront,
            background: background,
            pastWaits: pastWaits,
          );
      if (!_isCurrent(generation)) return;
      if (!carried.standing) {
        _unnamedFollowUp = LeaveCarryOn.unnamedWait;
      } else if (inFront != null) {
        _armLeaveFollowUp(carried, generation);
      }
      await forgetLeft(carried.left);
    } on Object catch (e) {
      debugPrint('[Maintenance] leave carry-on threw: ${e.runtimeType}');
    }
  }

  /// Arms the press's follow-up: a leave answered "leaving" in front of the
  /// user is carried on again soon, not at the next health tick.
  void followUpLeave() {
    if (_disposed) return;
    _unnamedFollowUp = LeaveCarryOn.unnamedWait;
    _armLeaveFollowUp(const LeaveCarryOn(unnamedStanding: true), _generation);
  }

  /// Arms the one follow-up — at the soonest wait the core named, or sooner
  /// at the doubling unnamed wait where a leave's answer named none — unless
  /// one is armed already. Foreground only; a pause cancels it
  /// ([suspendForBackground]).
  void _armLeaveFollowUp(LeaveCarryOn carried, int generation) {
    if (_leaveFollowUp != null || !_isCurrent(generation) || !appIsResumed()) {
      return;
    }
    var delay = carried.namedWait;
    if (carried.unnamedStanding) {
      final unnamed = _unnamedFollowUp;
      if (delay == null || unnamed < delay) delay = unnamed;
      final doubled = unnamed * 2;
      _unnamedFollowUp = doubled > subscriptionHealthInterval
          ? subscriptionHealthInterval
          : doubled;
    }
    if (delay == null) return;
    _leaveFollowUp = Timer(delay, () {
      _leaveFollowUp = null;
      if (!_isCurrent(generation) || !appIsResumed()) return;
      unawaited(carryOnLeavesNow(inFront: appIsResumed));
    });
  }

  /// Arms (or re-arms) the subscription-health timer for [generation].
  ///
  /// Foreground-only, exactly like [_armKeyPackage] — the iOS keep-alive
  /// carve-out is gone because the branch it served is now burst-driven (see
  /// the library doc). The single place that decides whether this timer may
  /// exist, so every caller (the tick's own `finally`, [rearmForForeground],
  /// [rearmHealthForBackgroundReceive]) obeys the same rule.
  ///
  /// No deadline is recorded, unlike the two publishing tasks: there is nothing
  /// here for a background burst to fold in — the burst's own re-anchor IS this
  /// task's work.
  void _armHealth(Duration delay, int generation) {
    _healthTimer?.cancel();
    _healthTimer = null;
    if (!_appIsForegrounded()) return;
    _healthTimer = Timer(delay, () => _runHealthTick(generation));
  }

  /// Cancels the maintenance timers a backgrounded app must not run.
  ///
  /// Called from `MapShell._onPaused`. The arming gate alone is not enough:
  /// it only refuses to re-arm AFTER a tick settles, so a pause landing
  /// between two ticks still bought one round-trip per task from the timers
  /// already armed — relay sockets opened for a backgrounded device,
  /// unrelated to any send.
  ///
  /// All three, on every branch. Health kept its timer on the iOS keep-alive
  /// branch until P4 made that branch burst-driven; a timer left armed there
  /// is a background wake whose tick can re-open exactly the standing REQs the
  /// burst design exists to close (see the library doc).
  void suspendForBackground() {
    if (_disposed) return;
    _leaveFollowUp?.cancel();
    _leaveFollowUp = null;
    _keyPackageTimer?.cancel();
    _keyPackageTimer = null;
    _relayListTimer?.cancel();
    _relayListTimer = null;
    _healthTimer?.cancel();
    _healthTimer = null;
    _maintenanceWake?.cancel();
    _maintenanceWake = null;
  }

  /// Re-evaluates the subscription-health arming on the mid-pause consent edge
  /// R1: a pause that raced the background-sharing notifier's async load read a
  /// stale `false`, and the persisted consent then resolves `true` while the
  /// app is away. `MapShell`'s mid-pause consent watcher calls this alongside
  /// the publish drivers it re-arms on the same edge.
  ///
  /// Since P4 it deliberately arms NOTHING while the app is paused, and that is
  /// the answer the edge needs: the process that just became a background
  /// receiver receives by BURST, and a health timer is the one thing that can
  /// put a standing REQ back between bursts. It routes through [_armHealth]
  /// rather than deciding for itself — the caller cannot know the arming rule,
  /// and there is exactly one place that does.
  void rearmHealthForBackgroundReceive() {
    if (_disposed) return;
    _armHealth(_jittered(subscriptionHealthInterval), _generation);
  }

  /// Re-arms the three gated maintenance timers.
  ///
  /// Called from `MapShell._onResumed`, and the ONLY thing that brings any of
  /// the three back: each of them contacts relays, so none is armed while the
  /// app is backgrounded — a tick that settles (or fires) while away
  /// deliberately leaves its timer unarmed, and [suspendForBackground] cancels
  /// the ones already armed at the pause. Before this gate the `KeyPackage`
  /// (10 min) and relay-list (30 min) probes woke a backgrounded device to
  /// open relay sockets unrelated to any send, and health (15 min) went on
  /// re-anchoring the whole session between background bursts.
  ///
  /// Relay list and health take their NORMAL jittered delays, never the short
  /// initial settle: a resume must not become a relay-probe burst, and a fixed
  /// post-resume delay would be a Haven-shaped signature to a passive relay
  /// observer. A relay list that waited for this return runs now. The
  /// `KeyPackage` tick and the maintenance wake keep the deadline they had:
  /// nothing runs either while the app is away, so one overdue runs now.
  void rearmForForeground() {
    if (_disposed) return;
    final generation = _generation;
    _armKeyPackage(_untilDue(_keyPackageDueAt), generation);
    final wakeDueAt = _maintenanceWakeDueAt;
    if (wakeDueAt != null) {
      _startMaintenanceWake(_untilDue(wakeDueAt), generation);
    }
    _armRelayList(
      ref.read(ownReachabilityProvider).listsAwaitForeground
          ? Duration.zero
          : _jittered(relayListMaintenanceInterval),
      generation,
    );
    _armHealth(_jittered(subscriptionHealthInterval), generation);
  }

  /// How long until [dueAt], zero once it has passed.
  Duration _untilDue(DateTime? dueAt) {
    if (dueAt == null) return Duration.zero;
    final left = dueAt.difference(ref.read(maintenanceClockProvider)());
    return left.isNegative ? Duration.zero : left;
  }

  /// Arms the wake for the work MDK's maintenance scheduled [after] from now,
  /// or none for `null`, in place of the one armed before. Never sooner than
  /// [maintenanceWakeFloor], in front of the user only, and beside the ticks:
  /// it delays none of them.
  void _armMaintenanceWake(Duration? after, int generation) {
    _maintenanceWake?.cancel();
    _maintenanceWake = null;
    _maintenanceWakeDueAt = null;
    if (after == null) return;
    final delay = after < maintenanceWakeFloor ? maintenanceWakeFloor : after;
    _maintenanceWakeDueAt = ref.read(maintenanceClockProvider)().add(delay);
    if (appIsResumed()) _startMaintenanceWake(delay, generation);
  }

  /// Arms the wake for a repair the user has just scheduled: MDK makes it from
  /// a drive once the circle has been quiet, and no drive's answer names it
  /// yet. A wake armed for sooner stands, and its drive's answer names the
  /// repair.
  void wakeForRepair() {
    if (_disposed) return;
    final armedSooner =
        (_maintenanceWake?.isActive ?? false) &&
        _untilDue(_maintenanceWakeDueAt) <= maintenanceWakeFloor;
    if (!armedSooner) _armMaintenanceWake(maintenanceWakeFloor, _generation);
  }

  void _startMaintenanceWake(Duration delay, int generation) {
    _maintenanceWake?.cancel();
    _maintenanceWake = Timer(delay, () {
      // Still due: the return to the foreground arms it again.
      if (appIsResumed()) unawaited(_driveOwed(generation));
    });
  }

  /// One drive of all that is stored, in front of the user: a change no relay
  /// has taken yet is sent again, the leaves asked for are carried on, and
  /// the re-invites MDK owes are made, each on MDK's own schedule, so a drive
  /// re-asks nothing that is not due. Then what it ended is forgotten, the
  /// circles are read again, and the wake is armed from its answer. Never
  /// throws.
  Future<void> _driveOwed(int generation) async {
    if (!_isCurrent(generation) || _driveInFlight) return;
    _driveInFlight = true;
    try {
      // The strict read, at the call.
      final driven = await ref
          .read(maintenanceServiceProvider)
          .driveOwed(foreground: appIsResumed());
      // A logout during the drive: what follows would be the next identity's.
      if (!_isCurrent(generation)) return;
      if (driven != null) {
        _armMaintenanceWake(driven.maintenanceAfter, generation);
        await ref.read(forgetLeftCirclesProvider)(driven.left);
        if (!_isCurrent(generation)) return;
      }
      // A removal that drive made is learnt from the circles alone (the
      // location read filters on them), and no event re-reads them here.
      ref.invalidate(circlesProvider);
      // Every leave this device asked for, on the same foreground cadence.
      await carryOnLeavesNow(inFront: appIsResumed);
    } on Object catch (e) {
      debugPrint('[Maintenance] drive threw: ${e.runtimeType}');
    } finally {
      if (_isCurrent(generation)) _driveInFlight = false;
    }
  }

  /// Arms (or re-arms) the public-profile anti-entropy timer for [generation].
  void _armProfileAntiEntropy(Duration delay, int generation) {
    _profileAntiEntropyTimer?.cancel();
    _profileAntiEntropyTimer = Timer(
      delay,
      () => _runProfileAntiEntropyTick(generation),
    );
  }

  /// Samples a jittered delay in `[nominal*0.75, nominal*1.25]`.
  Duration _jittered(Duration nominal) {
    final minMs = (nominal.inMilliseconds * 0.75).round();
    final maxMs = (nominal.inMilliseconds * 1.25).round();
    return Duration(milliseconds: minMs + _rng.nextInt(maxMs - minMs + 1));
  }

  /// Causal handoff for the first `KeyPackage` tick: wait for the login-time
  /// publish to settle (so we seed a stable `d` from its canonical rather than
  /// racing it), timeout-capped and best-effort. A failed/timed-out publish is
  /// fine — maintenance is the safety net and republishes if none is reachable.
  Future<void> _awaitLoginPublishSettled() async {
    try {
      await ref
          .read(keyPackagePublisherProvider.future)
          .timeout(_loginPublishSettleTimeout);
    } on Object catch (e) {
      debugPrint(
        '[Maintenance] login-publish settle wait ended: '
        '${e.runtimeType}',
      );
    }
  }

  // --- KeyPackage task ------------------------------------------------------

  Future<void> _runKeyPackageTick(int generation) async {
    if (!_isCurrent(generation)) return;
    if (_keyPackageInFlight) {
      // No-overlap: a previous run is still in flight. Skip — that run will
      // reschedule, so we never arm a duplicate timer.
      return;
    }
    _keyPackageInFlight = true;
    // Null only while the tick has not produced a verdict yet. Anything that
    // leaves the try block without setting it is a failure by definition, so
    // the reschedule below reads a null as one rather than as "fine".
    KeyPackageMaintenanceOutcome? outcome;
    var begunInFront = false;
    try {
      if (!_awaitedLoginPublish) {
        _awaitedLoginPublish = true;
        await _awaitLoginPublishSettled();
        // Logout / re-login may have superseded us during the settle wait.
        if (!_isCurrent(generation)) return;
      }
      begunInFront = appIsResumed();
      outcome = await ref
          .read(maintenanceServiceProvider)
          .maintainKeyPackage(foreground: appIsResumed());
      debugPrint('[Maintenance] KeyPackage tick: $outcome');
    } on Object catch (e) {
      // Defensive: the service is already best-effort, but a throw here would
      // kill the reschedule and leave the loop dead. Never let a tick throw.
      debugPrint('[Maintenance] KeyPackage tick threw: ${e.runtimeType}');
      outcome = const KeyPackageMaintenanceFailed(
        KeyPackageFailureKind.tickErrored,
      );
    } finally {
      // Reset the in-flight flag ONLY for the current generation. A stale tick
      // (superseded by a re-login rebuild) must NOT clear the flag — doing so
      // would clobber a fresh generation's in-flight guard and could let a
      // second overlapping tick run. For a stale generation this whole block
      // is a no-op (build() already reset the flag for the new lifecycle).
      if (_isCurrent(generation)) {
        _keyPackageInFlight = false;
        // A tick away from the user did nothing: it stays due, and the return
        // to the foreground runs it ([rearmForForeground]) — unless that
        // return came while this one was in flight, whose own run was skipped.
        if (outcome is KeyPackageMaintenanceAwaitingForeground) {
          if (!begunInFront && appIsResumed()) {
            _armKeyPackage(Duration.zero, generation);
          }
        } else {
          if (outcome != null) {
            ref
                .read(ownReachabilityProvider.notifier)
                .recordKeyPackage(outcome);
          }
          _armKeyPackage(_nextKeyPackageDelay(outcome), generation);
        }
      }
    }
  }

  /// Decides when the next `KeyPackage` tick should run, given what this one
  /// reported — the point of making the outcome three-way in the first place.
  ///
  /// A failed tick means nobody can invite this account right now, so waiting
  /// out the full nominal interval is the wrong answer; the ladder brings the
  /// next attempt in sooner and widens as the failure persists. A tick that
  /// confirmed health (or landed a publish) clears the streak, so one bad relay
  /// window does not permanently accelerate the loop.
  ///
  /// [outcome] is null only when the tick returned before reaching a verdict,
  /// which is treated as a local failure rather than as success.
  Duration _nextKeyPackageDelay(KeyPackageMaintenanceOutcome? outcome) {
    final disposition = switch (outcome) {
      // An adopted slot serves a package this device cannot open, and only a
      // later tick mints into it; an inviter can pick the old one meanwhile.
      KeyPackageMaintenanceHealthy(
        isStableSlotSeeded: true,
        publishedCurrent: false,
      ) =>
        KeyPackageRetryDisposition.retryPromptly,
      KeyPackageMaintenanceHealthy() ||
      KeyPackageMaintenancePublished() ||
      KeyPackageMaintenanceAwaitingForeground() => null,
      KeyPackageMaintenanceFailed(:final disposition) => disposition,
      null => KeyPackageRetryDisposition.retryLater,
    };

    if (disposition == null ||
        disposition == KeyPackageRetryDisposition.awaitUserAction) {
      // Nothing to escalate: either the account is reachable, or no amount of
      // retrying substitutes for the user logging back in.
      _keyPackageFailureStreak = 0;
      return _jittered(keyPackageMaintenanceInterval);
    }

    _keyPackageFailureStreak++;
    if (disposition == KeyPackageRetryDisposition.retryLater) {
      return _jittered(keyPackageRetryLaterDelay);
    }
    return _promptRetryDelay(_keyPackageFailureStreak);
  }

  /// The jittered rung [streak] of the prompt retry ladder: 60 s doubling to
  /// the 5 min cap. The shift exponent is clamped so a long-lived failure
  /// streak cannot overflow it.
  Duration _promptRetryDelay(int streak) {
    final doublings = math.min(streak - 1, 16);
    final scaled = reachabilityRetryPromptDelay * (1 << doublings);
    return _jittered(
      scaled > reachabilityRetryMaxDelay ? reachabilityRetryMaxDelay : scaled,
    );
  }

  /// Decides when the next relay-list tick should run.
  ///
  /// A list no own relay confirms is one an inviter may not find, so the tick
  /// comes back on the prompt ladder — in the foreground only. A backgrounded
  /// app records the nominal deadline: a burst folds the task in when it is
  /// due, and an escalated deadline would make every burst a relay-list
  /// publish, the cost P4 exists to remove. [result] is null only when the
  /// tick threw before a verdict.
  Duration _nextRelayListDelay(RelayListMaintenanceResult? result) {
    if (result != null && !result.needsPromptRetry) {
      _relayListFailureStreak = 0;
      return _jittered(relayListMaintenanceInterval);
    }
    if (!appIsResumed()) return _jittered(relayListMaintenanceInterval);
    _relayListFailureStreak++;
    return _promptRetryDelay(_relayListFailureStreak);
  }

  // --- Relay-list task ------------------------------------------------------

  /// [burst] is a burst's read of what it may send; `null` for the timer's
  /// tick, which claims from its lifecycle read alone.
  Future<void> _runRelayListTick(
    int generation, {
    BackgroundSendsRead? burst,
  }) async {
    if (!_isCurrent(generation)) return;
    if (_relayListInFlight) {
      return;
    }
    _relayListInFlight = true;
    RelayListMaintenanceResult? result;
    var begunInFront = false;
    try {
      if (!_relayListAwaitedLoginPublish) {
        _relayListAwaitedLoginPublish = true;
        await _awaitLoginPublishSettled();
        if (!_isCurrent(generation)) return;
      }
      // The strict read, at the call: only a pass in front of the user pays
      // for the gift-wrap read's identity connections (P4); a burst's fold
      // claims nothing, whatever the lifecycle reads.
      final maintenance = ref.read(maintenanceServiceProvider);
      begunInFront = burst == null && appIsResumed();
      result = burst != null
          ? await maintenance.maintainRelayList(
              foreground: false,
              background: burst,
            )
          : await maintenance.maintainRelayList(foreground: appIsResumed());
      debugPrint(
        '[Maintenance] relay-list tick: inbox=${result.inbox.action.name}, '
        'keyPackage=${result.keyPackage.action.name}',
      );
    } on Object catch (e) {
      debugPrint('[Maintenance] relay-list tick threw: ${e.runtimeType}');
      result = const RelayListMaintenanceResult.failed();
    } finally {
      // Reset ONLY for the current generation (see the KeyPackage tick's note).
      if (_isCurrent(generation)) {
        _relayListInFlight = false;
        if (result != null) {
          ref.read(ownReachabilityProvider.notifier).recordRelayLists(result);
          _withdrawUnpublishedLists(result);
        }
        // One that waited is run by the return ([rearmForForeground]), or now
        // if that came while it was in flight. Until then a burst asks at the
        // nominal pace, since what it may send can change.
        final waited = result?.awaitsForeground ?? false;
        _armRelayList(
          !waited
              ? _nextRelayListDelay(result)
              : !begunInFront && appIsResumed()
              ? Duration.zero
              : _jittered(relayListMaintenanceInterval),
          generation,
        );
      }
    }
  }

  /// Drops the clock complaint about a list this account no longer publishes:
  /// no relay will be sent one that could end it.
  void _withdrawUnpublishedLists(RelayListMaintenanceResult result) {
    final detector = ref.read(clockSkewDetectorProvider);
    for (final (send, list) in [
      (ClockedSend.inboxRelayList, result.inbox),
      (ClockedSend.keyPackageRelayList, result.keyPackage),
    ]) {
      if (list.action == RelayListMaintenanceAction.suppressed ||
          list.action == RelayListMaintenanceAction.nothingConfigured) {
        detector.withdrawComplaint(send);
      }
    }
  }

  // --- Subscription-health task (M8-4, engine-coupled/inert) ----------------

  Future<void> _runHealthTick(int generation) async {
    if (!_isCurrent(generation)) return;
    if (_healthInFlight) {
      return;
    }
    if (!_appIsForegrounded()) {
      // The arming gate is not the only way a tick reaches here: a timer armed
      // in the foreground fires whenever it fires, and on the branch that keeps
      // this isolate executable that can be after the pause and before
      // `MapShell` has called [suspendForBackground]. Refuse without touching
      // the engine — while backgrounded this call is either a wake that
      // inspects nothing (`paused`) or, inside a burst, a foreground re-anchor
      // that re-opens standing REQs. No re-arm and no reschedule:
      // [rearmForForeground] owns the way back in, so nothing survives the
      // window.
      debugPrint('[Maintenance] health tick skipped (background)');
      return;
    }
    _healthInFlight = true;
    try {
      // No secret + no circle handle: the FFI reads the engine SESSION and
      // self-gates to `engineOff` when the engine is off (the inert path while
      // `liveSyncEnabled` is false).
      //
      // The claim is the STRICT read, not the gate above. The gate fails open
      // on an unset lifecycle so that a tick is never lost at startup; the
      // claim decides whether the engine may treat its session as the
      // foreground's — record and drive commits, re-anchor the whole session
      // — and it is "the lifecycle reads `resumed`", nothing looser: never
      // yes for a process nobody is looking at, and no for a window that is
      // visible but unfocused. Read here, at the call, so it is about this
      // instant.
      final result = await ref
          .read(maintenanceServiceProvider)
          .maintainSubscriptionHealth(foreground: appIsResumed());
      // A logout or re-login superseded this tick during the probe: nothing
      // after it is this generation's.
      if (!_isCurrent(generation)) return;
      debugPrint(
        '[Maintenance] health tick: ${result.action.name} '
        '(relays=${magnitudeBucket(result.relaysTotal)}, '
        'stillConnecting=${magnitudeBucket(result.relaysStillConnecting)}, '
        'disconnected=${magnitudeBucket(result.relaysDisconnected)})',
      );
      // Clear the sharing-health model's lost-subscription latch when this
      // tick proves the receive plane is whole again.
      //
      // No PASSIVE signal clears it. The engine raises `RelayError` on every
      // relay `CLOSED`, emits nothing when its own jittered repair task
      // successfully re-issues the REQ, and `Connected` fires only on a SOCKET
      // transition — which a `CLOSED` does not cause. So
      // `paused(receiveSubscriptionLost)` was a latch with no reset: one
      // throttled subscription on one relay left a permanent "sharing has
      // stopped" banner up while locations kept arriving on the other relays,
      // which is a worse failure than the silence it replaced.
      //
      // The one OTHER reset is a re-anchor's `BackgroundResumed`, which the
      // engine's status listener maps to `recordRelaySubscriptionRestored`
      // (`service_providers.dart`) — and since P4 every background burst open
      // emits it. So while the app is away the burst resets this latch, every
      // 72-168 s, which is why nothing is lost by this tick being foreground-
      // only.
      //
      // `healthy`, `resubscribed` and `targetedReanchor` are all proof: this
      // tick probes the pool AND the live subscription model, so each verdict
      // means every REQ the session expects is present (`targetedReanchor`
      // differs from `resubscribed` only in repair COST — see its doc on
      // `SubscriptionHealthAction`). `engineOff` proves nothing — there is no
      // session to inspect — and neither does `paused`: a paused engine holds
      // no REQ at all, so the tick inspected nothing and short-circuited before
      // the probe. `awaitingForeground` is the opposite of proof: the tick
      // found the receive plane NOT whole and, carrying no foreground claim,
      // left it so. None of the three may clear anything.
      switch (result.action) {
        case SubscriptionHealthAction.healthy:
        case SubscriptionHealthAction.resubscribed:
        case SubscriptionHealthAction.targetedReanchor:
          ref
              .read(sharingHealthProvider.notifier)
              .recordRelaySubscriptionRestored();
        case SubscriptionHealthAction.engineOff:
        case SubscriptionHealthAction.paused:
        case SubscriptionHealthAction.awaitingForeground:
          break;
      }
      await _driveOwed(generation);
    } on Object catch (e) {
      debugPrint('[Maintenance] health tick threw: ${e.runtimeType}');
    } finally {
      // Reset ONLY for the current generation (see the KeyPackage tick's note).
      if (_isCurrent(generation)) {
        _healthInFlight = false;
        _armHealth(_jittered(subscriptionHealthInterval), generation);
      }
    }
  }

  // --- Public-profile anti-entropy task -------------------------------------

  /// Whether the app is currently foregrounded.
  ///
  /// `MapShell` (which anchors this scheduler) is NOT disposed when the app is
  /// backgrounded — only on logout/route teardown — and the main isolate stays
  /// alive while background location sharing holds its session. So widget
  /// lifetime is not a foreground proxy: without this check the profile sweep
  /// would fire while backgrounded, contacting the profile relay pool with no
  /// UI to render the result.
  ///
  /// A null `lifecycleState` counts as foregrounded; only a host test binding
  /// has one (see [appIsForegrounded]).
  static bool _appIsForegrounded() => appIsForegrounded();

  Future<void> _runProfileAntiEntropyTick(int generation) async {
    if (!_isCurrent(generation)) return;
    if (_profileAntiEntropyInFlight) {
      return;
    }
    if (!_appIsForegrounded()) {
      // Backgrounded: re-arm without contacting any relay. Profile freshness is
      // a foreground concern — app resume already refreshes on the way back in.
      debugPrint(
        '[Maintenance] profile anti-entropy tick skipped (background)',
      );
      _armProfileAntiEntropy(_jittered(profileAntiEntropyInterval), generation);
      return;
    }
    _profileAntiEntropyInFlight = true;
    try {
      // Staleness-gated on the periodic tier, so a tick landing shortly after
      // an interactive refresh costs nothing. The refresh notifier owns the
      // all-circles union, own-pubkey inclusion, and concurrency coalescing.
      await ref
          .read(memberProfileRefreshProvider.notifier)
          .refreshAll(maxAge: profilePeriodicMaxAge);
      debugPrint('[Maintenance] profile anti-entropy tick dispatched');
    } on Object catch (e) {
      debugPrint(
        '[Maintenance] profile anti-entropy tick threw: ${e.runtimeType}',
      );
    } finally {
      // Reset ONLY for the current generation (see the KeyPackage tick's note).
      if (_isCurrent(generation)) {
        _profileAntiEntropyInFlight = false;
        _armProfileAntiEntropy(
          _jittered(profileAntiEntropyInterval),
          generation,
        );
      }
    }
  }

  // --- Test seams -----------------------------------------------------------

  /// [visibleForTesting] — runs a public-profile anti-entropy tick immediately.
  @visibleForTesting
  Future<void> triggerProfileAntiEntropyTickForTest() =>
      _runProfileAntiEntropyTick(_generation);

  /// [visibleForTesting] — whether the anti-entropy timer is currently armed.
  @visibleForTesting
  bool get profileAntiEntropyArmedForTest =>
      _profileAntiEntropyTimer?.isActive ?? false;

  /// [visibleForTesting] — runs a `KeyPackage` tick immediately (incl. the
  /// no-overlap guard + reschedule), without waiting for the real timer.
  @visibleForTesting
  Future<void> triggerKeyPackageTickForTest() =>
      _runKeyPackageTick(_generation);

  /// [visibleForTesting] — runs a relay-list tick immediately.
  @visibleForTesting
  Future<void> triggerRelayListTickForTest() => _runRelayListTick(_generation);

  /// [visibleForTesting] — runs a subscription-health tick immediately.
  @visibleForTesting
  Future<void> triggerHealthTickForTest() => _runHealthTick(_generation);

  /// [visibleForTesting] — whether a `KeyPackage` tick is currently in flight.
  @visibleForTesting
  bool get keyPackageInFlightForTest => _keyPackageInFlight;

  /// [visibleForTesting] — total `KeyPackage` timer arms (build + reschedules).
  @visibleForTesting
  int get keyPackageArmCountForTest => _keyPackageArmCount;

  /// [visibleForTesting] — whether the subscription-health timer is armed.
  ///
  /// Named apart from [foregroundGatedTimersArmedForTest] because the promise
  /// it pins is about THIS timer: health is the one that used to survive a
  /// pause, and a timer left armed while the app is away is a background wake
  /// whose tick can re-open a standing REQ — an OR over three timers cannot
  /// say which one came back.
  @visibleForTesting
  bool get healthArmedForTest => _healthTimer?.isActive ?? false;

  /// [visibleForTesting] — whether a leave's foreground follow-up is armed:
  /// what a press answered `leaving` in front of the user leaves behind.
  @visibleForTesting
  bool get leaveFollowUpArmedForTest => _leaveFollowUp != null;

  /// [visibleForTesting] — whether any of the three relay-contacting timers
  /// (`KeyPackage`, relay list, subscription health) is armed. These are the
  /// ones [suspendForBackground] cancels and [rearmForForeground] brings back;
  /// the profile sweep's timer stays armed and self-gates inside its tick.
  ///
  /// False whenever the app is backgrounded, on every platform and branch.
  @visibleForTesting
  bool get foregroundGatedTimersArmedForTest =>
      (_keyPackageTimer?.isActive ?? false) ||
      (_relayListTimer?.isActive ?? false) ||
      (_healthTimer?.isActive ?? false);

  /// [visibleForTesting] — whether any maintenance timer is currently armed
  /// (only an *active* timer counts — a fired-but-not-yet-rescheduled one-shot
  /// is excluded).
  @visibleForTesting
  bool get hasArmedTimersForTest =>
      (_keyPackageTimer?.isActive ?? false) ||
      (_relayListTimer?.isActive ?? false) ||
      (_healthTimer?.isActive ?? false) ||
      (_profileAntiEntropyTimer?.isActive ?? false);
}

/// Provider owning the M8 maintenance timers.
///
/// Anchor this in `MapShell` by reading it once:
/// ```dart
/// ref.read(maintenanceSchedulerProvider.notifier);
/// ```
/// The notifier's lifetime is bounded by the provider container; all timers
/// are cancelled on dispose and on the explicit invalidate in
/// `IdentityNotifier.deleteIdentity`.
final maintenanceSchedulerProvider =
    NotifierProvider<MaintenanceSchedulerNotifier, void>(
      MaintenanceSchedulerNotifier.new,
    );

/// What a leave carry-on was asked: a foreground caller's lifecycle read, or a
/// burst's read of what it may send; whether past the waits; whether to migrate
/// first.
typedef _CarryOnAsk = ({
  bool Function()? inFront,
  BackgroundSendsRead? background,
  bool pastWaits,
  bool migrate,
});
