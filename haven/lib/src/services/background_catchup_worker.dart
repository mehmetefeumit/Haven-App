/// Android WorkManager periodic-task registration and the top-level
/// `callbackDispatcher` entry-point for the M7 background catch-up floor.
///
/// ## Architecture (read before editing)
///
/// WorkManager schedules a PeriodicTask that fires at most every ~15 min
/// (the Android minimum). Each wake spins up a **new** FlutterEngine /
/// Dart runtime. The safeguards that keep a wake privacy-safe and
/// fork-safe, in gate order (docs/M7_BACKGROUND_SHARING.md D2 + A1):
///
///   - **The user's Stop (native, owner-directed 2026-12-12):** ahead of
///      every gate below, WorkManager's worker factory (`CatchupStopGate.kt`)
///      declines the wake before any engine starts once the user stopped
///      Haven, or wherever Haven cannot tell, and a latched verdict cancels
///      the task; [armBackgroundCatchup] registers it again at the next
///      start of the sharing task.
///   0. **Compile-time flag (rollback gate, A1):** `backgroundCatchupEnabled`
///      is re-checked FIRST on every wake, so flipping the const back to
///      `false` re-inerts even devices that already hold a live JobScheduler
///      registration + stored callback handle from a flag-ON build.
///   1. **Durable-intent re-check (C2):** reads `kBackgroundSharingKey`.
///      If false → clean no-op; zero FFI / relay activity. Fail-CLOSED.
///   2. **Pending-MLS-wipe marker (M10.1):** reads `kPendingMlsWipeKey`
///      directly (never constructs `PendingMlsWipeService`, never attempts
///      the wipe itself — declining is the whole job). Marker set OR read
///      error → clean no-op, BEFORE any code path that could SQLite-create
///      a fresh decryptable DB. Fail-CLOSED.
///   3. **FGS fast-path bail (battery only):** if the foreground service is
///      running we skip the sweep to avoid a boot-cost Rust runtime for
///      work the FGS already covers. This is a BATTERY optimization — it
///      is NOT the fork-safety mechanism. That is the Rust
///      `LiveSessionGuard` (Rule 14), which fails CLOSED: if another isolate
///      holds the MLS session, this worker's `CircleManagerFfi.newInstance`
///      throws and the wake is a no-op. Fail-OPEN here is therefore safe —
///      but for a different reason than this comment used to give (see the
///      gate bodies).
///   4. **Foreground-active fast-path (battery only, D4):** FGS dead but
///      the UI isolate is active → the map-shell pollers already receive,
///      so skip the boot cost. Fail-OPEN.
///   5. **`CatchupService` chokepoint (C3):** `runCatchup(isBackground
///      Wake:true)` re-checks the sharing flag again inside Dart before
///      any FFI call, then runs the receive-only Rust sweep
///      (`run_catchup_all_circles`, which authors no MLS state; a wake that
///      races a live session fails closed at the Rule-14 guard), and then,
///      under the same consent read, carries on each leave this device asked
///      for, claiming no foreground: that may send the leave's proposal and
///      end the leave on this device, and it makes no commit.
///
/// ## LIVE since M7-E
///
/// `backgroundCatchupEnabled == true` (compile-time const in
/// `live_sync_provider.dart`, flipped at M7-E — see
/// `docs/M7_BACKGROUND_SHARING.md`). [registerBackgroundCatchup] registers the
/// ~15-min WorkManager periodic task from the FGS enable path, and
/// [armBackgroundCatchup] again at every start of the sharing task the
/// system-start gate lets run; each wake runs [_runCatchupViaWorkerBootstrap]
/// when every gate passes.
///
/// **Rollback = flip the const back to `false`** (plan §7): registration
/// stops, and gate 0 above makes every already-queued wake a clean no-op.
/// [cancelBackgroundCatchup] stays deliberately flag-INDEPENDENT so stale
/// tasks remain cancellable after a rollback.
///
/// ## Logging (Security Rule 5/6)
///
/// Every exit path emits a presence-only marker (public consts below, pinned
/// by unit test AND grepped verbatim by the `background-catchup` CI lane).
/// Markers carry fixed strings + `CatchupResult` COUNTERS only — never
/// coordinates, pubkeys, group ids, event ids, or raw errors. Failures are
/// logged as `runtimeType` only. `callbackDispatcher` replicates `main()`'s
/// `kReleaseMode` debugPrint silencer (A7) because this isolate never runs
/// `main()`.
///
/// ## Runtime proof (cannot be asserted in flutter test)
///
/// The bootstrap path (RustLib.init + keyring + SQLCipher open in a
/// WorkManager isolate) is proven by the `background-catchup` emulator lane
/// (Phases A/B/C1/C2) and the local pixel8a runbook — see
/// `docs/M7_BACKGROUND_SHARING.md` §5/§6/D6.
library;

// dart: imports come before package: imports (directives_ordering).
// DartPluginRegistrant lives in dart:ui — it registers all method-channel
// plugin implementations in the headless isolate so SharedPreferences,
// flutter_secure_storage, flutter_foreground_task, etc. are accessible.
import 'dart:convert' show base64Decode;
import 'dart:io' show Directory, File, FileSystemException, Platform;
import 'dart:ui' show DartPluginRegistrant, PlatformDispatcher;

import 'package:flutter/foundation.dart' show kReleaseMode;
import 'package:flutter/widgets.dart';
import 'package:flutter_foreground_task/flutter_foreground_task.dart';
import 'package:haven/src/constants/location.dart';
import 'package:haven/src/providers/live_sync_provider.dart';
import 'package:haven/src/rust/api.dart';
import 'package:haven/src/rust/frb_generated.dart';
import 'package:haven/src/services/circle_service.dart' show openFailureKind;
import 'package:haven/src/services/fresh_secret.dart';
import 'package:haven/src/services/background_location_manager.dart';
import 'package:haven/src/services/background_sends_gate.dart';
import 'package:haven/src/services/background_sends_permission.dart';
import 'package:haven/src/services/catchup_service.dart';
import 'package:haven/src/services/change_taken_mark.dart';
import 'package:haven/src/services/identity_secure_storage.dart';
import 'package:haven/src/services/leaver_backstop.dart';
import 'package:haven/src/services/nostr_relay_service.dart';
import 'package:haven/src/services/pending_mls_wipe_service.dart';
import 'package:haven/src/utils/log_alias.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:workmanager/workmanager.dart';

// ---------------------------------------------------------------------------
// Public task constants
// ---------------------------------------------------------------------------

/// Unique name / task-name for the periodic catch-up WorkManager task.
///
/// A single constant serves as both the `uniqueName` (de-duplication key)
/// and the `taskName` (value passed to the [BackgroundTaskHandler] callback).
const String kBackgroundCatchupTaskName = 'haven.background_catchup';

// ---------------------------------------------------------------------------
// Logcat markers (public consts — A10)
//
// The background-catchup CI lane greps adb logcat for these EXACT strings
// (docs/M7_BACKGROUND_SHARING.md D6, Phases A/C1/C2), and the unit tests pin the
// literals. Change a marker, the lane script, and the test TOGETHER — a lone
// edit here silently breaks the runtime-proof lane. All markers are
// presence-only: fixed strings + counters, zero secret/identifying material.
// ---------------------------------------------------------------------------

/// Gate-0 exit: the compile-time flag is off (rolled-back build servicing a
/// stale registered task).
const String kCatchupWorkerFlagDisabledMarker =
    '[CatchupWorker] wake: backgroundCatchupEnabled=false — no-op';

/// Gate-1 exit: the user's durable background-sharing intent is off.
const String kCatchupWorkerConsentDisabledMarker =
    '[CatchupWorker] wake: consent disabled — no-op';

/// Gate-2 exit: the M10.1 pending-MLS-wipe marker is set.
const String kCatchupWorkerPendingWipeMarker =
    '[CatchupWorker] wake: pending-wipe marker set — no-op';

/// Gate-3 exit: the foreground service already covers receive.
const String kCatchupWorkerFgsAliveMarker =
    '[CatchupWorker] wake: FGS alive — skip';

/// Gate-4 exit: the foreground UI isolate is active (map-shell pollers
/// already receive).
const String kCatchupWorkerForegroundActiveMarker =
    '[CatchupWorker] wake: foreground active — skip';

/// Bootstrap re-check exit (D1 step 3b): the pending-wipe marker was set
/// while the bootstrap ran — abort before any DB open.
const String kCatchupWorkerPendingWipePostBootstrapMarker =
    '[CatchupWorker] wake: pending-wipe marker set post-bootstrap — no-op';

/// Bootstrap re-check exit (A11): consent was revoked while the bootstrap
/// ran — abort before any DB open.
const String kCatchupWorkerConsentDisabledPostBootstrapMarker =
    '[CatchupWorker] wake: consent disabled post-bootstrap — no-op';

/// Bootstrap exit (A2): no identity in secure storage (e.g. post-logout) —
/// abort BEFORE `CircleManagerFfi.newInstance` so the wake cannot
/// SQLite-create a fresh empty DB + keyring key as post-logout residue.
const String kCatchupWorkerNoIdentityMarker =
    '[CatchupWorker] wake: no identity — no-op';

/// Bootstrap success: FFI + keyring + identity + DB + relays are up; the
/// sweep is about to run (grepped by Phase A of the CI lane).
const String kCatchupWorkerBootstrapOkMarker = '[CatchupWorker] bootstrap ok';

/// Prefix of the sweep-completion line; the full line appends the
/// `CatchupResult` counters (`circles= locations= deferred= cursors=
/// deadline= relayErrors=`) — bucketed counters only, never content.
const String kCatchupWorkerSweepCompletePrefix =
    '[CatchupWorker] sweep complete:';

// ---------------------------------------------------------------------------
// Testable inner logic
// ---------------------------------------------------------------------------

/// Inner logic of the WorkManager task, factored out so it can be unit-tested
/// without a real WorkManager runtime.
///
/// Parameters are injectable fakes for tests:
///
/// - `isBackgroundSharingEnabled`: reads `kBackgroundSharingKey` from
///   SharedPreferences. Tests inject a synchronous stub.
/// - `isPendingMlsWipe`: reads `kPendingMlsWipeKey` from SharedPreferences
///   (M10.1). The production impl reads the pref DIRECTLY — it must NOT
///   construct `PendingMlsWipeService` (that requires a `CircleService`,
///   whose construction path is exactly what this gate exists to avoid).
/// - `isRunningService`: reads `FlutterForegroundTask.isRunningService`.
///   Tests inject a stub that avoids the platform channel.
/// - `isForegroundActive`: reads the staleness-checked
///   [BackgroundLocationManager.isForegroundActive] flag (D4).
/// - `runCatchup`: the actual sweep. Tests inject a recording stub.
/// - `catchupEnabled`: gate 0. Defaults to the compile-time
///   `backgroundCatchupEnabled` const so production call sites bind to the
///   flag; tests pass an explicit value to exercise both branches (the
///   same pattern as the iOS handler's `catchupEnabled` test seam).
///
/// Returns `true` on success (WorkManager will not reschedule on success),
/// `false` if the catch-up threw (WorkManager retries based on back-off
/// policy — for a periodic task this effectively means "wait for the next
/// scheduled window").
///
/// The exit paths, in gate order (see the library doc for rationale):
///
/// 0. **Flag off** → return `true` (rollback gate, A1; a stale registered
///    task on a rolled-back build must no-op cleanly, not retry-loop).
/// 1. **Sharing disabled** → return `true` (clean no-op; do NOT return false
///    — that signals "retry", which is wrong when the user has opted out).
///    Read error → same (fail-CLOSED).
/// 2. **Pending MLS wipe** → return `true` (M10.1: never open/create MLS
///    state mid-wipe; the worker NEVER attempts the wipe itself). Read
///    error → treated as set (fail-CLOSED).
/// 3. **FGS alive** → return `true` (battery fast-path; the FGS covers
///    receive). Read error → proceed (fail-OPEN).
/// 4. **Foreground active** → return `true` (battery fast-path; the UI
///    pollers cover receive). Read error → proceed (fail-OPEN).
/// 5. **Run catch-up** → return `true` on success, `false` on throw.
Future<bool> runBackgroundCatchupTask({
  required Future<bool> Function() isBackgroundSharingEnabled,
  required Future<bool> Function() isPendingMlsWipe,
  required Future<bool> Function() isRunningService,
  required Future<bool> Function() isForegroundActive,
  required Future<void> Function() runCatchup,
  bool catchupEnabled = backgroundCatchupEnabled,
}) async {
  // Gate 0 (A1): compile-time flag re-check — FIRST, before any prefs read.
  // This is what makes the one-commit rollback complete: devices updated in
  // place keep their persisted JobScheduler job + stored callback handle,
  // so the flag must be re-checked at every wake, not only at registration.
  if (!catchupEnabled) {
    debugPrint(kCatchupWorkerFlagDisabledMarker);
    return true; // clean no-op; nothing else may run
  }

  // Gate 1 (C2): durable-intent re-check.
  // Read kBackgroundSharingKey from SharedPreferences. If false → hard
  // no-op. This is executed AFTER the binding / plugin registrant are
  // initialized (see callbackDispatcher), so SharedPreferences is accessible.
  try {
    final enabled = await isBackgroundSharingEnabled();
    if (!enabled) {
      debugPrint(kCatchupWorkerConsentDisabledMarker);
      return true; // clean no-op; no relay or FFI activity
    }
  } on Object catch (e) {
    // Fail-safe: treat unknown as disabled so a corrupt SharedPreferences
    // cannot accidentally enable background relay activity after opt-out.
    debugPrint(
      '[CatchupWorker] wake: consent check failed — treating as disabled: '
      '${e.runtimeType}',
    );
    return true;
  }

  // Gate 2 (M10.1, D2): pending-MLS-wipe marker. Security gate, fail-CLOSED:
  // marker set OR unreadable → decline the wake so it cannot touch (or
  // SQLite-create) MLS state that a logout is trying to destroy. The worker
  // NEVER attempts the wipe itself — that needs a CircleService, would race
  // the main-isolate M10.1 launch retry, and has no user-visible recovery
  // path from a headless isolate. Declining is the whole job.
  try {
    final wipePending = await isPendingMlsWipe();
    if (wipePending) {
      debugPrint(kCatchupWorkerPendingWipeMarker);
      return true; // clean no-op
    }
  } on Object catch (e) {
    debugPrint(
      '[CatchupWorker] wake: pending-wipe check failed — treating as set: '
      '${e.runtimeType}',
    );
    return true;
  }

  // Gate 3: FGS alive → skip (battery fast-path, NOT the fork-safety mech).
  //
  // The actual exclusion mechanism is the Rust `LiveSessionGuard` (Rule 14,
  // haven-core/src/nostr/mls/storage.rs). NOT a `WRITER_LOCK` — that symbol
  // does not exist in haven-core or rust_builder and was superseded at Dark
  // Matter; the comments here claimed it for months.
  //
  // The correction matters because the two behave OPPOSITELY. A `WRITER_LOCK`
  // would serialize a concurrent sweep; `LiveSessionGuard` fails CLOSED, so a
  // concurrent sweep does not queue — `newInstance` below simply throws and
  // this wake accomplishes nothing. That is still safe (no fork, no double
  // write), which is why fail-open on the gate reads below is acceptable, but
  // "proceed and it will be serialized" was never true.
  try {
    final fgsRunning = await isRunningService();
    if (fgsRunning) {
      debugPrint(kCatchupWorkerFgsAliveMarker);
      return true; // FGS covers receive; no work needed here
    }
  } on Object {
    // Cannot read FGS state — proceed and let the sweep try. If an FGS is
    // in fact alive and holding the session, `newInstance` fails closed on the
    // Rule-14 guard and the wake no-ops; it is not serialized behind it.
  }

  // Gate 4 (D4): foreground UI active → skip. Catches FGS-dead-but-UI-active
  // (OEM killed the service; user reopened the app): the map-shell pollers
  // are already receiving, so the marginal sweep would pay a full per-wake
  // Rust engine + SQLCipher boot for nothing. Battery gate ONLY — a read
  // error PROCEEDS (fail-open) so a persistent error cannot silently starve
  // the catch-up floor (correctness never depends on this gate: the sweep is
  // cursor-idempotent, and a concurrent session holder makes the open fail
  // closed on the Rule-14 guard rather than racing).
  try {
    final foregroundActive = await isForegroundActive();
    if (foregroundActive) {
      debugPrint(kCatchupWorkerForegroundActiveMarker);
      return true; // UI pollers cover receive
    }
  } on Object {
    // Cannot read foreground state — proceed (fail-open, see above).
  }

  // Step 5: Run the catch-up sweep.
  try {
    await runCatchup();
    return true;
  } on Object catch (e) {
    // Signal WorkManager to apply back-off / retry at next window.
    // The kind or runtimeType only — never the error itself.
    // `redact_hex_sequences` only collapses long hex runs; an npub, a relay URL
    // or a display name in the error text would pass through untouched
    // (Security Rule 8/15), so no debug-only detail line prints `e` either —
    // this isolate's own release silencer would not save a debug build or an
    // E2E capture.
    final kind = openFailureKind(e);
    debugPrint('[CatchupWorker] sweep failed: $kind');
    return false;
  }
}

// ---------------------------------------------------------------------------
// callbackDispatcher — WorkManager entry-point
// ---------------------------------------------------------------------------

/// Top-level WorkManager entry-point. Must be annotated with
/// `@pragma('vm:entry-point')` so the Dart VM retains it after tree-shaking.
///
/// **Order is critical**:
///
///   0. `kReleaseMode` debugPrint silencer (A7) — this isolate never runs
///      `main()`, so main()'s release silencer does not apply here.
///      Replicated first so no later line can leak to logcat in release.
///   1. `WidgetsFlutterBinding.ensureInitialized()` — must precede the
///      registrant; without it `DartPluginRegistrant.ensureInitialized()`
///      panics on some engines. Also backs `PlatformDispatcher.instance` and
///      may install its own binding-owned `FlutterError.onError`, so it must
///      precede step 1.5 too, or the binding could clobber ours.
///   1.5. `FlutterError.onError` / `PlatformDispatcher.instance.onError` —
///      also per-isolate, also replicated (Security Rule 8/15): Flutter's
///      defaults print an uncaught exception's raw `toString()` + stack.
///   2. `DartPluginRegistrant.ensureInitialized()` — registers all plugins
///      (including `shared_preferences`) so platform channels are reachable.
///      This MUST precede any platform-channel call. Doing it inside
///      `executeTask` (which the workmanager plugin itself calls) is too late
///      — some channel calls fire during `MethodChannel.setMethodCallHandler`
///      setup before the task body runs.
///   3. Run the gate chain via [runBackgroundCatchupTask] (flag → consent →
///      pending-wipe → FGS-alive → foreground-active → sweep).
///   4. [executeWakeTask] — `Workmanager().executeTask(...)`, which bridges
///      the Dart task body back to WorkManager's native side to signal
///      completion, then deletes the plugin's wake-time file.
///
/// Steps 1–2 happen BEFORE `executeTask` so the SharedPreferences channel
/// and flutter_foreground_task channel are ready by the time the task body
/// runs.
@pragma('vm:entry-point')
void callbackDispatcher() {
  // (0) A7: silence debugPrint in release builds (replicates main.dart's
  // defense-in-depth pattern — the markers below are presence-only counters
  // anyway, but a future log regression must not leak to logcat either).
  if (kReleaseMode) {
    debugPrint = (String? message, {int? wrapWidth}) {};
  }
  // (1) Binding first — always. Must precede the handler assignments below
  // too: it backs `PlatformDispatcher.instance` and may install its own
  // binding-owned `FlutterError.onError` on the way up, which would clobber
  // ours if we assigned first.
  WidgetsFlutterBinding.ensureInitialized();
  // This isolate never runs `main()`, so its `FlutterError.onError` /
  // `PlatformDispatcher.instance.onError` redaction is replicated here too —
  // Flutter's defaults print an exception's raw `toString()` + stack.
  FlutterError.onError = (details) => debugPrint(
    '[FlutterError] ${details.exception.runtimeType} in ${details.library}',
  );
  PlatformDispatcher.instance.onError = (error, stack) {
    debugPrint('[UncaughtAsync] ${error.runtimeType}');
    return true;
  };
  // (2) Plugin registrant second — before ANY platform-channel call.
  DartPluginRegistrant.ensureInitialized();

  // (3+4) Execute the task body.
  executeWakeTask((taskName, inputData) => runBackgroundCatchupWake());
}

/// The file workmanager (0.9.0+4 and later) writes, with the local time, under
/// the isolate's temp directory (`code_cache/` on Android) at every
/// `executeTask`. Nothing reads it, and when each wake ran is not Haven's to
/// keep on disk, so [executeWakeTask] deletes it.
const String _kWorkmanagerWakeFile = 'wm_execute_task_marker';

/// `Workmanager().executeTask(handler)` for every WorkManager dispatcher,
/// production and CI alike, followed by deleting [_kWorkmanagerWakeFile].
///
/// The plugin writes the file synchronously before its first `await`, so it
/// exists once `executeTask` returns and the delete cannot race it. Nothing is
/// logged: a missing file is the outcome wanted.
void executeWakeTask(BackgroundTaskHandler handler) {
  Workmanager().executeTask(handler);
  try {
    File('${Directory.systemTemp.path}/$_kWorkmanagerWakeFile').deleteSync();
  } on FileSystemException {
    // Already absent: the plugin swallows a failed write.
  }
}

/// The production wake body: the gate chain of [runBackgroundCatchupTask]
/// wired to its **production** readers (SharedPreferences, the foreground-task
/// plugin, the D4 foreground flag) and terminating in the receive-only Rust
/// sweep and the leave carry-on that follows it.
///
/// [callbackDispatcher] is nothing more than "prepare the isolate, then run
/// this". The two are split so a caller that must prepare the isolate
/// DIFFERENTLY can still run the identical wake instead of a hand-copied
/// lookalike — the `background-catchup` lane's CI-only dispatcher
/// (`haven/integration_test/e2e/_lib/m7_worker_ci_oneoff.dart`) installs the
/// debug `ws://` loopback opt-in in the cold worker process, which has no
/// persistent form and therefore cannot be inherited from the drive process,
/// and then delegates here.
///
/// That split is deliberate about which side owns what: **no test-only
/// behaviour lives in this file.** This function reads exactly the production
/// prefs, calls exactly the production sweep, and is byte-identical for a
/// production wake and a CI wake. Everything the lane needs that production
/// does not is confined to the harness dispatcher, and
/// `scripts/ci/check_m7_background_delivery_assertion.sh` fails the build if a
/// test hook ever migrates into this library.
///
/// Returns `true` when the wake completed (including every clean gate no-op),
/// `false` when the sweep threw — the value WorkManager reads to decide
/// whether to apply its back-off policy.
Future<bool> runBackgroundCatchupWake() {
  return runBackgroundCatchupTask(
    isBackgroundSharingEnabled: () async {
      final prefs = await SharedPreferences.getInstance();
      // L1: reload so a cross-isolate opt-out written after this isolate's
      // first getInstance() is seen (cheap; this gate runs once per wake).
      await prefs.reload();
      return prefs.getBool(kBackgroundSharingKey) ?? false;
    },
    // Direct pref read (D2) — deliberately NOT PendingMlsWipeService,
    // whose construction requires the very CircleService path this gate
    // exists to keep closed. Reuses the instance gate 1 just loaded
    // (fresh in this brand-new isolate; the bootstrap re-check below
    // reload()s again before any DB open).
    isPendingMlsWipe: () async {
      final prefs = await SharedPreferences.getInstance();
      return prefs.getBool(kPendingMlsWipeKey) ?? false;
    },
    isRunningService: () => FlutterForegroundTask.isRunningService,
    // D4: staleness-checked foreground flag (auto-expires after
    // 2 × kBackgroundRepeatInterval, so a stale value cannot permanently
    // starve the floor). Its own read error already returns false.
    isForegroundActive: BackgroundLocationManager.isForegroundActive,
    runCatchup: _runCatchupViaWorkerBootstrap,
  );
}

/// Boots the minimal service set in the WorkManager isolate and runs one
/// receive-only catch-up sweep (D1, as amended by A2/A10/A11), then carries
/// each leave this device asked for on, claiming no foreground — which may
/// send a leave's proposal and makes no commit.
///
/// The WorkManager isolate never ran `main()`, so it bootstraps the bridge
/// itself — by DIRECT construction of exactly what [CatchupService] needs
/// (no `ProviderContainer`: a run-once headless isolate has no watchers, and
/// riverpod would silently widen the background surface with every future
/// edit to the provider graph). This mirrors the ONE field-proven
/// background-isolate bootstrap (the FGS `onStart` in
/// `background_location_task.dart`) minus its authoring tail:
///
///   1. `RustLib.init()` — duplicate-init tolerant (A10).
///   2. `initKeyringStore()` — idempotent; MDK reads the SQLCipher key.
///   3. Shared data-dir resolver (M7-6 — no MLS split-brain), then the
///      M10.1/A11 re-check: `prefs.reload()` picks up cross-isolate writes;
///      a wipe marker or consent flip that landed during 1–3 aborts BEFORE
///      any DB open could SQLite-create a fresh decryptable DB.
///   4. Identity FIRST (A2): read + load the identity, zero the Dart byte
///      copy in `finally` (Security Rule 9), and bail on a missing identity
///      BEFORE `CircleManagerFfi.newInstance` — a wake racing a successful
///      logout must not create a fresh empty DB + keyring key (residue the
///      M10.1 launch retry does NOT clean — it only covers the
///      marker-still-set branch).
///   5. ONE `CircleManagerFfi` per isolate (same rule as the FGS template).
///   6. Relay service up, then the C3 chokepoint:
///      `CatchupService.runCatchup(isBackgroundWake: true)` re-checks
///      consent internally before any FFI/relay call. `maxDurationSecs: 25`
///      (D3): bounds only the Rust sweep; deliberately above the foreground
///      default (20) because a cold background wake is the only receive
///      opportunity a backgrounded device gets — total wall clock stays far
///      inside JobScheduler's execution ceiling.
///   7. `finally`: best-effort relay shutdown.
///
/// Any throw propagates to [runBackgroundCatchupTask]'s step-5 catch
/// (logged as runtimeType only → `false` → WorkManager back-off). This
/// FFI-bound path is proven by the emulator lane, not unit tests (exactly
/// like the FGS `onStart`).
Future<void> _runCatchupViaWorkerBootstrap() async {
  // 1. FFI bridge for THIS isolate. Defensive duplicate-init tolerance
  //    (A10): RustLib.init() throws if the bridge is somehow already up on
  //    this engine; suppress that and let a REAL initialization failure
  //    surface at the first FFI call below (mirrors integration_test/
  //    app_test.dart's setUpAll pattern).
  try {
    await RustLib.init();
  } on Object catch (e) {
    debugPrint('[CatchupWorker] RustLib.init note: ${e.runtimeType}');
  }

  // 2. Platform keyring (idempotent) — MDK reads the SQLCipher key from it.
  await initKeyringStore();

  // 3. Single shared data-dir resolver (M7-6; no MLS split-brain).
  final dataDir = await const PathProviderDataDirectory().getDataDirectory();

  // 3b. M10.1 re-check (D1 step 3b + A11): the pending-wipe marker — or a
  //     consent flip — may have been written by the main isolate while
  //     steps 1–3 ran. reload() picks up the cross-isolate write; marker
  //     set ⇒ abort BEFORE the DB open below can SQLite-create a fresh
  //     decryptable DB. The same reload re-reads consent at zero extra
  //     cost (A11).
  final prefs = await SharedPreferences.getInstance();
  await prefs.reload();
  if (prefs.getBool(kPendingMlsWipeKey) ?? false) {
    debugPrint(kCatchupWorkerPendingWipePostBootstrapMarker);
    return;
  }
  if (!(prefs.getBool(kBackgroundSharingKey) ?? false)) {
    debugPrint(kCatchupWorkerConsentDisabledPostBootstrapMarker);
    return;
  }

  // 4. Identity FIRST (A2) — before any CircleManagerFfi exists. Zero the
  //    Dart-side copy of the secret bytes in `finally`: the Rust FFI
  //    boundary already zeroizes its input, but Dart has no guaranteed
  //    zeroize — the best-effort overwrite reduces the window the secret
  //    sits in managed memory (Security Rule 9). Only the pubkey hex
  //    leaves this block.
  String? pubkeyHex;
  final identityManager = await NostrIdentityManager.newInstance();
  final storedBytes = await identitySecureStorage.read(key: identityStorageKey);
  if (storedBytes != null) {
    final bytes = base64Decode(storedBytes);
    try {
      await identityManager.loadFromBytes(secretBytes: bytes);
      if (identityManager.hasIdentity()) {
        pubkeyHex = identityManager.pubkeyHex();
      }
    } finally {
      bytes.fillRange(0, bytes.length, 0);
    }
  }
  if (pubkeyHex == null) {
    // No identity (e.g. the wake raced a completed logout, or the user never
    // onboarded): bail before the DB open below can create post-logout
    // residue (a fresh empty SQLCipher DB + keyring key).
    debugPrint(kCatchupWorkerNoIdentityMarker);
    return;
  }

  // 5. ONE CircleManagerFfi per isolate (same rule as the FGS template):
  //    two instances would diverge across two in-memory engine sessions.
  //    Dark Matter hard-requires the identity secret at construction time
  //    (account identity + NIP-59 welcome signer + account-identity-proof
  //    signer); re-fetched fresh here rather than reusing `bytes` above
  //    (already zeroized), and scrubbed again on the way out via
  //    `withFreshSecret`'s `finally` — Security Rule 9. Fetching into a bare
  //    local leaves the raw 32-byte nsec in this isolate's Dart heap for the GC
  //    to relocate rather than erase.
  final circleManager = await withFreshSecret(
    identityManager.getSecretBytes,
    (secret) => CircleManagerFfi.newInstance(
      dataDir: dataDir,
      identitySecretBytes: secret,
    ),
  );

  // 6. Relay service. Its initialize() is INSIDE the try so a throw there
  //    still reaches the teardown below — otherwise it would strand the
  //    just-opened circleManager, leaving the Rule-14 session slot held for the
  //    rest of the process's life (see the finally).
  final relayService = markingRelayService();
  try {
    await relayService.initialize();
    debugPrint(kCatchupWorkerBootstrapOkMarker);
    // 7. The M7 chokepoint — the sweep, NOT the FGS authoring cycle.
    //    isBackgroundWake:true re-checks consent inside (C3).
    //    maxDurationSecs: 25 per D3 (bounds the Rust sweep only).
    // L1: RELOAD the consent pref at the C3 chokepoint so an opt-out that
    // lands DURING this bootstrap (between the step-3b reload above and here
    // — the DB-open + relay-init gap) is seen, instead of the default
    // reader's cached snapshot. Closes the sub-second post-opt-out window in
    // which a sweep could still connect to a relay.
    Future<bool> consented() async {
      final p = await SharedPreferences.getInstance();
      await p.reload();
      return p.getBool(kBackgroundSharingKey) ?? false;
    }

    final gate = BackgroundSendsGate(
      latch: relayService,
      permission: createBackgroundSendsPermission(),
    );
    final sweep = await CatchupService(
      circleManagerFactory: () async => circleManager,
      ownPubkeyHex: () async => pubkeyHex,
      relayService: relayService,
      gate: gate,
      isBackgroundSharingEnabled: consented,
      unboundedByOs: true,
    ).runCatchup(isBackgroundWake: true, maxDurationSecs: 25);
    // 8. Carry every leave this device asked for on, claiming no foreground:
    //    nothing calls the core's leave on a timer, so this wake is one of
    //    its wakes — under the same consent read as the sweep.
    if (await consented()) {
      await LeaverBackstop().carryOn(
        manager: circleManager,
        driver: relayService,
        background: gate.read,
      );
    }
    // Every counter is bucketed, never dropped (Rule 15 forbids an exact
    // circle/event count in a log at any level, this line included) — the
    // exact line Phase A of the CI lane parses via
    // `tooling/e2e/ci/run-m7-background-catchup.sh`'s `parse_counter`
    // (circles / locations / relayErrors) only ever branches on zero vs
    // non-zero (`circles<1`, `locations>=1`/`<1`, `relayErrors==0`/`!=0`),
    // and `magnitudeBucket` preserves that boundary — 0→"0", 1→"1",
    // 2-4→"2-4", 5+→"5+" all parse with a non-zero leading digit when
    // non-zero, and only "0" parses as exactly zero. `cursors=`/`deferred=`
    // are informational-only output that no CI lane parses. Dark Matter
    // folds the pre-migration locations/commits/auto-commits-staged split
    // into one `eventsApplied` counter (see `CatchupResultFfi`), so
    // `locations=` now reports that combined counter — CI's `locations >=
    // 1` decryption-observed heuristic still holds (an applied Location
    // event is a subset of eventsApplied).
    debugPrint(
      '$kCatchupWorkerSweepCompletePrefix '
      'circles=${magnitudeBucket(sweep.circlesSwept)} '
      'locations=${magnitudeBucket(sweep.eventsApplied)} '
      'deferred=${magnitudeBucket(sweep.eventsDeferred)} '
      'cursors=${magnitudeBucket(sweep.cursorsAdvanced)} '
      'deadline=${sweep.deadlineHit} '
      'relayErrors=${magnitudeBucket(sweep.relayErrors)}',
    );
  } finally {
    try {
      await relayService.shutdown();
    } on Object catch (_) {
      // Best-effort teardown (FGS template's onDestroy discipline).
    }
    // Hand the MLS DB's Rule-14 single-session slot back before this isolate
    // goes away. Rust statics — including the `LIVE_SESSIONS` registry backing
    // that rule — are shared by EVERY Dart isolate in the one loaded `.so`, and
    // the guard is released only when Rust drops the manager. Letting the
    // handle fall out of scope defers that to a GC in a short-lived isolate
    // that is about to be torn down, so the slot can stay registered after this
    // task is done and lock the FOREGROUND out of its own database ("an MLS
    // session is already open on this database") until the process dies.
    // `dispose()` is idempotent and this is the last use of the handle.
    try {
      circleManager.dispose();
    } on Object catch (_) {
      // Best-effort, like the relay shutdown above.
    }
  }
}

// ---------------------------------------------------------------------------
// Registration / cancellation (foreground-side API)
// ---------------------------------------------------------------------------

/// Registers the WorkManager periodic catch-up task.
///
/// **Early-returns without registering anything when
/// `backgroundCatchupEnabled == false`** (the compile-time flag from
/// `live_sync_provider.dart` — `true` since M7-E, so registration is LIVE).
/// With a rolled-back flag this is the primary inertness gate; gate 0 inside
/// [runBackgroundCatchupTask] covers tasks that were registered before the
/// rollback.
///
/// With the flag true:
///   - Calls `Workmanager().initialize(callbackDispatcher)` to register the
///     Dart entry-point with the native side.
///   - Calls `Workmanager().registerPeriodicTask` with:
///     - `uniqueName` = [kBackgroundCatchupTaskName] (de-duplicated by WM)
///     - `frequency` = 15 min (Android OS minimum; actual cadence ≥ 15 min)
///     - `constraints` = network connected + battery not low
///     - `existingWorkPolicy` = [ExistingPeriodicWorkPolicy.update], which
///       keeps a pending or running task and its next run, and registers
///       again the JobScheduler job of one a kill left mid-schedule
///       (`keep` left that work unscheduled for good).
///
/// Safe to call multiple times (WorkManager deduplicates by `uniqueName`).
/// Must only be called on Android (guarded by `Platform.isAndroid`
/// internally).
Future<void> registerBackgroundCatchup() async {
  // Flag gate: do NOTHING while the flag is off (rollback posture).
  // Tree-shakes the entire registration path in flag-OFF release builds.
  if (!backgroundCatchupEnabled) return;

  if (!Platform.isAndroid) return;

  await Workmanager().initialize(callbackDispatcher);

  await _registerCatchupTask();
}

/// Re-registers the catch-up task without `Workmanager().initialize`, from
/// every start of the sharing task: a catch-up run that reads the user's Stop
/// cancels it, and [registerBackgroundCatchup] may not run again in the UI
/// isolate, so a task start must re-arm it as it re-arms the watchdog.
///
/// Never initializes: the plugin reads the dispatcher handle the UI isolate
/// stored, and overwriting it from here would replace the
/// `background-catchup` lane's own dispatcher. [catchupEnabled] and
/// [isAndroid] are test seams.
Future<void> armBackgroundCatchup({
  bool catchupEnabled = backgroundCatchupEnabled,
  bool? isAndroid,
}) async {
  if (!catchupEnabled) return;
  if (!(isAndroid ?? Platform.isAndroid)) return;
  await _registerCatchupTask();
}

Future<void> _registerCatchupTask() => Workmanager().registerPeriodicTask(
  kBackgroundCatchupTaskName,
  kBackgroundCatchupTaskName,
  // 15 min is the Android minimum; passing the Duration explicitly is
  // equivalent to passing null (defaults to 15 min) but more explicit.
  frequency: const Duration(minutes: 15),
  // update, not keep: registers again a job WorkManager lost to a kill
  // mid-schedule, without moving the next run.
  existingWorkPolicy: ExistingPeriodicWorkPolicy.update,
  constraints: Constraints(
    networkType: NetworkType.connected,
    requiresBatteryNotLow: true,
  ),
);

/// Cancels the WorkManager periodic catch-up task.
///
/// Called unconditionally from
/// `BackgroundLocationManager.disableBackgroundScheduling()` — the cancel
/// must NOT depend on `backgroundCatchupEnabled` because a stale task
/// registered from a flag-ON build must still be cancellable after the flag
/// is flipped back to OFF (e.g. during a rollback).
///
/// Silently no-ops on non-Android platforms (guards with
/// `Platform.isAndroid`). The inner `cancelAll()` call is best-effort; any
/// thrown error is swallowed by the caller's try/catch in
/// `BackgroundLocationManager.disableBackgroundScheduling()`.
Future<void> cancelBackgroundCatchup() async {
  if (!Platform.isAndroid) return;
  await Workmanager().cancelAll();
}
