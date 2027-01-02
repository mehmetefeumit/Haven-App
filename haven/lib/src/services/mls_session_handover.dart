/// Recovery for the UI isolate when the Android foreground service holds the
/// MLS database's single-session guard (Security Rule 14).
///
/// # The failure this exists for
///
/// The service opens its own `CircleManagerFfi` at `onStart` unless the
/// foreground's ownership stamp is fresh or was never written. Normally the UI
/// isolate is already up and holds the guard, but on an Android auto-restart of
/// the service — before any Activity exists — the service can take the guard
/// first. Nothing then makes it let go: the UI's own initialisation retries on
/// every call, and every retry hits the same held guard. The user opens the app
/// to no circles, no map, no publishing and no receiving, and it stays that way
/// until they toggle background sharing off or the process dies.
///
/// The service this restarts finds the stamp fresh, so it leaves the guard to
/// the UI's retry rather than racing it.
///
/// The service's `onDestroy` DOES release the guard properly (it disposes its
/// manager rather than leaving it to a GC in a dying isolate), so stopping the
/// service is a real fix rather than a hope.
///
/// # Asked before it is stopped
///
/// On Android the service is first asked to give the session back
/// ([SessionYield]): it finishes what is in flight, disposes its manager and
/// lives on, so the common open costs no stop and no restart. The stop is the
/// fallback for a service that has not let go within [sessionYieldTimeout].
///
/// # Why this direction is not the reclaim in reverse
///
/// The background service's reclaim has to infer that the UI isolate is gone,
/// and is destructive when that inference is wrong — hence its liveness probe
/// and its gates. This direction needs none of that. The UI isolate is by
/// definition present (it is running this code), and stopping the service is
/// something the user's own settings already do routinely. The only judgement
/// is "is the guard actually held", which is read from the process-local
/// registry, never inferred from an error message.
///
/// # Privacy
///
/// Stopping the service pauses background location sharing, so the service is
/// restarted afterwards whenever the user's background-sharing setting is on.
/// Leaving it stopped would silently reduce what the user asked for; the
/// restart keeps the observable behaviour equal to their setting, and the gap
/// is bounded by [handoverTimeout].
library;

import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';
import 'package:haven/src/constants/location.dart'
    show kBackgroundRepeatInterval;
import 'package:haven/src/services/background_idle_waiter.dart'
    show kBackgroundIdleMaxWait;


/// Ceiling on how long the foreground service's `onDestroy` WAITS for the
/// cycle that was in flight when the stop arrived — a location's seal and
/// send included, which it never waits out past this bound.
///
/// Lives here, beside [handoverTimeout], because the two are one number seen
/// from both ends: `background_location_task.dart` enforces it on the drain,
/// and this file must not give up before it could even have elapsed. Split
/// across two files they drift. `scripts/ci/check_teardown_drain_budget.sh`
/// pins the arithmetic below against the Rust constants it is derived from.
///
/// Sized to ONE relay publish attempt — `CONNECTION_TIMEOUT` (5 s) +
/// `DEFAULT_TIMEOUT` (10 s) in `haven-core/src/relay/manager.rs` — not that
/// module's full three-attempt ~49 s ladder. The retries exist to buy back a
/// location sample, and a service that is stopping will not publish another.
/// Rule 13 is not at stake for the step this bounds: a location drive cut at
/// it costs a sample, and any commit it was carrying stays recorded for the
/// next wake — the core confirms nothing without a relay's ack. (The other
/// driver entries in flight are drained after it, UNBOUNDED —
/// `NostrRelayService.inFlightNonLocationDrives`; one that runs long holds
/// the handover past this number, and a resume then takes the force-release
/// path.)
///
/// # What it does NOT bound
///
/// It bounds the WAIT, not the release. An abandoned location drive keeps
/// running in Rust, and its future still owns an `Arc<CoreCircleManager>`
/// until the drive ends — so the Rule-14 guard can legitimately stay held for
/// tens of seconds after `onDestroy` returns. Nothing here can shorten that;
/// only the drive finishing does.
const Duration kBackgroundTeardownDrainBudget = Duration(
  seconds: _teardownDrainBudgetSecs,
);

const int _teardownDrainBudgetSecs = 15;

/// What the service spends after the drain: the bounded relay shutdown and the
/// `dispose()` that actually frees this isolate's own handle, plus the stop
/// request's own trip across the platform channel.
const int _teardownAfterDrainSecs = 5;

/// How long to wait for the service to release the guard before giving up.
///
/// Derived, not chosen: give up sooner than the service's own teardown bound
/// and this abandons a service that was going to comply, wastes the caller's
/// one retry, and leaves the user on a blank map anyway. Summed in seconds
/// rather than as `Duration`s because a default parameter value has to be
/// `const`, and `Duration.+` is not.
///
/// # This is a floor on patience, not a promise
///
/// Waiting it out does NOT mean the guard must be free afterwards. A publish
/// the service abandoned at [kBackgroundTeardownDrainBudget] keeps its
/// `Arc<CoreCircleManager>` until its relay ladder ends (~49 s worst case), so
/// a `timedOut` here can perfectly well mean "still shutting down" rather than
/// "wedged". That is why `timedOut` is not treated as a dead end:
/// `NostrCircleService._recoverHeldSession` follows it with a registry re-read,
/// a force-release and ONE retry, which absorbs both readings without this
/// number having to be big enough to cover the worst one.
///
/// The common case does not pay for any of it — an idle service destroys in
/// milliseconds and the wait ends the moment the guard clears.
const Duration handoverTimeout = Duration(
  seconds: _teardownDrainBudgetSecs + _teardownAfterDrainSecs,
);

/// How long the UI waits for a service it asked to give the session back
/// ([SessionYield]) before it stops that service instead.
///
/// [_teardownAfterDrainSecs] and no more: what a service with nothing in
/// flight spends between the request and the release — the signal's trip, one
/// read of the ownership stamp and the `dispose()`. The drain is deliberately
/// left out. A service asked mid-cycle cannot cut its waits short the way a
/// stopping one does (the shutdown signal is one-way, and it lives on), so
/// past this bound the stop ends the cycle sooner than waiting it out would,
/// and [handoverTimeout] already covers that drain. The worst case of an
/// open is therefore this plus [handoverTimeout].
const Duration sessionYieldTimeout = Duration(seconds: _teardownAfterDrainSecs);

/// How long a save the user just made waits for the resume to end the
/// pause-time handoff: twice the resume's idle wait for the service
/// ([kBackgroundIdleMaxWait]), the one long step the resume takes before it
/// ends the handoff.
const Duration kHandoffEndWait = Duration(seconds: 10);

/// How long a pause waits for the session it released to be free before it
/// prompts the foreground service's first cycle: a call already sent on the
/// released handle keeps the guard until it returns, and a cycle prompted
/// before then finds it held and declines. One watchdog period, because past
/// it the service's own tick looks anyway, and a pause that waited longer
/// would prompt nothing the tick had not.
const Duration kHandoffReleaseWait = kBackgroundRepeatInterval;

/// Whether the app is currently foregrounded.
///
/// The main isolate stays alive while background location sharing runs, and
/// `MapShell` is not disposed when the app is backgrounded, so neither widget
/// lifetime nor "this code is running" is a foreground proxy.
///
/// A null `lifecycleState` counts as foregrounded. Only a host test binding
/// has one: on a device the binding reads the embedder's `detached` seed when
/// it is initialised — or the platform message that replaced it before then —
/// so until the platform's first message this answers NO.
///
/// Never a claim to the live-sync engine: see [appIsResumed].
bool appIsForegrounded() {
  try {
    final state = WidgetsBinding.instance.lifecycleState;
    return state == null || state == AppLifecycleState.resumed;
  } on Object {
    // No binding (pure-Dart test context) — nothing to defer to.
    return true;
  }
}

/// Whether the app's lifecycle state is `resumed` right now, and nothing
/// else: the STRICT read.
///
/// On Android `resumed` is "the activity is resumed AND its window has
/// focus": a Haven window that is visible but unfocused (split-screen,
/// freeform), or under the notification shade or a system dialog, reads
/// `inactive` for as long as that lasts, and so answers no.
///
/// This is the claim the live-sync engine is handed with every call that can
/// put a session in its foreground lifecycle — where it records commits as
/// durable fanouts, drives the stored ones and redeems a parked eviction. The
/// engine cannot see the screen, so it acts on this word alone, and a wrong
/// "yes" from a process nobody is looking at is the one answer that must
/// never be given. So it fails CLOSED where [appIsForegrounded] fails open:
/// an unset state (a host test binding's), `inactive`, `hidden`, `paused`,
/// `detached` — the embedder's seed, before the platform's first message —
/// and a missing binding all answer `false`.
///
/// Not a replacement for [appIsForegrounded], whose callers gate work that
/// must not be lost at startup. This one is the claim passed across the FFI,
/// and the gate on re-anchoring a paused engine from a heal (`MapShell`).
bool appIsResumed() {
  try {
    return WidgetsBinding.instance.lifecycleState == AppLifecycleState.resumed;
  } on Object {
    // No binding: nothing says anybody is looking.
    return false;
  }
}

/// Whether a view of the app is on screen right now, focused or not:
/// `resumed`, or the `inactive` of a split-screen neighbour, the notification
/// shade or Control Center.
///
/// What the two foreground publishers ask before sealing a location without
/// the background's permission: both platforms count such an app as in use,
/// and the user is told that an open Haven does not pause. Never the claim
/// handed across the FFI ([appIsResumed]), and it fails closed like that one:
/// an unset state, `hidden`, `paused`, `detached` and a missing binding all
/// answer `false`. One `inactive` is not on screen: an iOS process started in
/// the background that a scene has connected to reads it until the user opens
/// the app, and nothing in Dart tells the two apart.
bool appIsVisible() {
  try {
    final state = WidgetsBinding.instance.lifecycleState;
    return state == AppLifecycleState.resumed ||
        state == AppLifecycleState.inactive;
  } on Object {
    return false;
  }
}

/// How the UI asks the Android foreground service to give the MLS session
/// back without being stopped.
///
/// Both halves are needed, in this order: the service gives nothing back
/// unless the foreground-ownership stamp it reads is fresh, and the stamp a
/// mount writes is not awaited.
@immutable
class SessionYield {
  /// Creates the request from its two platform calls.
  const SessionYield({required this.stampForeground, required this.signal});

  /// Writes the foreground-ownership stamp; completes once it is stored.
  final Future<void> Function() stampForeground;

  /// Sends the request itself. Presence-only, and dropped when no service is
  /// running.
  final void Function() signal;
}

/// Why a handover did or did not happen. Returned rather than a bare `bool` so
/// callers and tests can tell "nothing to do" from "tried and failed".
enum HandoverOutcome {
  /// The guard was not held and no service could have given it back; the
  /// open failed for some other reason and stopping the service would have
  /// achieved nothing.
  notHeld,

  /// The service released the guard within the timeout: it gave the session
  /// back when asked, or it was stopped. Also a guard found free where the
  /// service can be asked, which may have given it back a moment earlier.
  released,

  /// The service was stopped but the guard was still held when the timeout
  /// elapsed.
  timedOut,

  /// Stopping the service failed outright.
  stopFailed,

  /// The app is backgrounded, so this open was not the user waiting on a blank
  /// screen — it was routine background maintenance. Stopping the service for
  /// it would kill background location sharing to satisfy a task that can
  /// simply wait.
  backgrounded,
}

/// Takes the MLS guard back from the foreground service: asks it to give the
/// session back where [yieldRequest] can, stops it otherwise, and waits for
/// the guard to clear.
///
/// Every dependency is injected so this is exercisable without the plugin, the
/// Rust bridge, or a real service.
///
/// [isSessionLive] must read the process-local registry. Do NOT pass something
/// that classifies an error string: Haven's FFI errors interpolate
/// remote-authored text (a circle admin controls the group's routing relays),
/// so a remote party could otherwise make this stop the user's background
/// service at will.
///
/// [waitForRelease] answers whether the registry held no session for
/// [dataDir] within the bound it is given — at once when it holds none. It is
/// the registry's own notification, not a poll, and one that throws has not
/// said the guard is free.
///
/// [yieldRequest] is null where no other isolate can hold the session (iOS):
/// nothing is stamped, signalled or waited for there before the stop.
///
/// [restartService] is invoked after a stop when [backgroundSharingEnabled] is
/// true, regardless of whether the guard was released — the user's setting is
/// not this function's to change. A service that gave the session back was
/// never stopped, so it is not restarted.
Future<HandoverOutcome> requestSessionHandover({
  required String dataDir,
  required Future<bool> Function(String dataDir) isSessionLive,
  required Future<bool> Function(String dataDir, Duration bound) waitForRelease,
  required Future<void> Function() stopService,
  required Future<void> Function() restartService,
  required bool backgroundSharingEnabled,
  SessionYield? yieldRequest,
  bool Function() isForegrounded = appIsForegrounded,
  Duration timeout = handoverTimeout,
  Duration yieldTimeout = sessionYieldTimeout,
}) async {
  // Only recover for the FOREGROUND. This exists because a user opening the
  // app finds no circles, no map and no location — a total, visible failure
  // worth stopping the service over. But `initialize()` is ALSO reached from
  // background maintenance (the KeyPackage and relay-list ticks keep running
  // while paused, unlike every MapShell timer), and there the trade inverts:
  // stopping the service would kill background location sharing to satisfy a
  // routine task that can wait for the next foreground. Ungated, a KeyPackage
  // tick ~30 minutes into any backgrounded session would take the session back
  // from the service and silently end background publishing.
  if (!isForegrounded()) return HandoverOutcome.backgrounded;

  // Only act on a guard that is genuinely held. A failure with a free guard is
  // something else — a locked keyring, a full disk — that stopping the service
  // cannot fix, and stopping it would cost the user background sharing for
  // nothing.
  if (!await isSessionLive(dataDir)) {
    // Unless the service can be asked: the resume asks it before any open, so
    // a guard that is free now may be one it gave back since this open
    // failed. That is worth the caller's one retry, and nothing else.
    return yieldRequest == null
        ? HandoverOutcome.notHeld
        : HandoverOutcome.released;
  }
  // Again after that await: an app that went away meanwhile is the same
  // background maintenance the first check refuses.
  if (!isForegrounded()) return HandoverOutcome.backgrounded;

  if (yieldRequest != null) {
    if (await _askedBack(yieldRequest, isForegrounded: isForegrounded) &&
        await _released(waitForRelease, dataDir, yieldTimeout)) {
      return HandoverOutcome.released;
    }
    // The stamp's write and the wait both take time, and the stop below is
    // the foreground's alone.
    if (!isForegrounded()) return HandoverOutcome.backgrounded;
  }

  try {
    await stopService();
  } on Object catch (e) {
    debugPrint('[Handover] stop request failed: ${e.runtimeType}');
    return HandoverOutcome.stopFailed;
  }

  // Wait rather than trust the stop call's completion: the guard is released
  // by the service's `onDestroy` disposing its manager, which runs after the
  // stop request returns and after it drains an in-flight publish.
  final outcome = await _released(waitForRelease, dataDir, timeout)
      ? HandoverOutcome.released
      : HandoverOutcome.timedOut;

  if (backgroundSharingEnabled) {
    try {
      await restartService();
    } on Object catch (e) {
      // The handover result stands: the UI can now open its session, which is
      // the point. A service that failed to restart is retried by the ordinary
      // background-sharing lifecycle.
      debugPrint('[Handover] restart failed: ${e.runtimeType}');
    }
  }

  return outcome;
}

/// Sends [request] behind its awaited stamp, and answers whether it was sent.
///
/// Not sent for an app that left during the stamp's write: the service acts on
/// the stamp it reads, and a pause that followed this write has already
/// cleared it. A stamp that could not be written sends nothing either — the
/// service would refuse — and the caller goes on to the stop.
Future<bool> _askedBack(
  SessionYield request, {
  required bool Function() isForegrounded,
}) async {
  try {
    await request.stampForeground();
    if (!isForegrounded()) return false;
    request.signal();
    return true;
  } on Object catch (e) {
    debugPrint('[Handover] yield request failed: ${e.runtimeType}');
    return false;
  }
}

/// Whether the guard cleared within [bound]. A wait that cannot answer is not
/// evidence the guard is free.
Future<bool> _released(
  Future<bool> Function(String dataDir, Duration bound) waitForRelease,
  String dataDir,
  Duration bound,
) async {
  try {
    return await waitForRelease(dataDir, bound);
  } on Object catch (e) {
    debugPrint('[Handover] release wait failed: ${e.runtimeType}');
    return false;
  }
}
