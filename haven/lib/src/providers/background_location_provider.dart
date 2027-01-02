/// Provider for the background location sharing toggle and the
/// foreground-service lifecycle that backs it.
///
/// The setting is persisted in [SharedPreferences] (not secure storage)
/// because it is not secret and must be accessible from the background
/// Dart isolate without async initialization overhead.
library;

import 'dart:async';
import 'dart:io' show Platform;

import 'package:flutter/widgets.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:haven/src/constants/location.dart';
import 'package:haven/src/providers/identity_provider.dart';
import 'package:haven/src/providers/locale_provider.dart';
import 'package:haven/src/providers/service_providers.dart';
import 'package:haven/src/services/background_catchup_worker.dart';
import 'package:haven/src/services/background_location_manager.dart';
import 'package:haven/src/services/background_location_task.dart';
import 'package:haven/src/services/ios_background_session_service.dart';
import 'package:haven/src/services/ios_location_auth_service.dart';
import 'package:shared_preferences/shared_preferences.dart';

/// Callback type for requesting the necessary foreground-service permissions.
///
/// Defined as a typedef so tests can inject a fake without starting the
/// real platform plugin (Phase 5 test seam).
typedef EnsurePermissionsFn = Future<EnsurePermissionsResult> Function();

/// Function type for starting the background foreground service.
///
/// Defined as a typedef so tests can inject a fake in place of
/// [BackgroundLocationManager.startService] without hitting the real
/// Android foreground-service plugin.
typedef StartServiceFn =
    Future<void> Function({
      required Function callback,
      required String notificationText,
    });

/// Function type for stopping the background foreground service.
///
/// Defined as a typedef so tests can inject a fake in place of
/// [BackgroundLocationManager.stopService].
typedef StopServiceFn = Future<void> Function();

/// How long [BackgroundSharingNotifier.loaded] waits on the iOS background
/// session's arm before it completes with the consent still reading `false`.
const Duration kConsentArmBound = Duration(seconds: 5);

/// Notifier for the background sharing preference.
///
/// Loads the persisted value on construction (reading `false` until then,
/// unless it was started at the stored consent — the constructor's `seed`)
/// and exposes a setter that writes through to [SharedPreferences].
class BackgroundSharingNotifier extends StateNotifier<bool> {
  /// Creates a [BackgroundSharingNotifier].
  ///
  /// The optional [ensurePermissions] parameter is a test seam: tests can
  /// supply a fake implementation without starting the real platform plugin.
  /// Production callers omit it and receive
  /// [BackgroundLocationManager.ensurePermissions].
  ///
  /// The optional [isAndroid] parameter is a test seam that overrides the
  /// [Platform.isAndroid] check inside [setEnabled]. Tests on non-Android
  /// runners pass `true` to exercise the Android permission-gating branch.
  /// Production callers omit it and receive the real platform value.
  ///
  /// The optional [iosLocationAuth], [iosBackgroundSession] and [isIOS]
  /// parameters are test seams for the iOS "Always" escalation and the
  /// CoreLocation background-session arming: tests pass fakes and
  /// `isIOS: true` to exercise the iOS branches on a non-iOS runner.
  /// Production callers omit them and receive the platform-appropriate
  /// services from the `create*` factories and the real [Platform.isIOS]
  /// value.
  ///
  /// [endBackgroundSends] is told of every end of the user's choice to share in
  /// the background, once it is stored.
  ///
  /// [seed] is the state until the load settles it: the stored consent
  /// ([storedBackgroundConsent]) on Android, where [backgroundSharingProvider]
  /// has the preferences `main()` loaded, and `false` everywhere else. Never
  /// `true` on iOS: there the state may read on only once the load has armed
  /// the native session.
  BackgroundSharingNotifier({
    required void Function() endBackgroundSends,
    EnsurePermissionsFn? ensurePermissions,
    bool? isAndroid,
    IosLocationAuthService? iosLocationAuth,
    IosBackgroundSessionService? iosBackgroundSession,
    bool? isIOS,
    bool seed = false,
  }) : _ensurePermissions =
           ensurePermissions ?? BackgroundLocationManager.ensurePermissions,
       _isAndroid = isAndroid ?? Platform.isAndroid,
       _iosLocationAuth = iosLocationAuth ?? createIosLocationAuthService(),
       _iosBackgroundSession =
           iosBackgroundSession ?? createIosBackgroundSessionService(),
       _isIOS = isIOS ?? Platform.isIOS,
       _endBackgroundSends = endBackgroundSends,
       super(seed) {
    unawaited(_load().whenComplete(_markLoaded));
    loaded = _loaded.future;
  }

  /// Completes once the persisted consent has been read into [state] (or the
  /// read has failed, leaving it `false` whatever it was started at) — or
  /// [kConsentArmBound] after the
  /// iOS session arm began, if the platform has not answered it by then: the
  /// state still reads `false`, so a pause waiting on this takes the branch
  /// that stops everything rather than wait on a call that may never answer.
  /// Never completes with an error.
  late final Future<void> loaded;

  final Completer<void> _loaded = Completer<void>();

  void _markLoaded() {
    if (!_loaded.isCompleted) _loaded.complete();
  }

  final EnsurePermissionsFn _ensurePermissions;

  /// Whether the current platform is Android.
  ///
  /// Overridable in tests via the constructor parameter.
  final bool _isAndroid;

  /// Bridge for the iOS CoreLocation "Always" authorization.
  ///
  /// Overridable in tests via the constructor parameter.
  final IosLocationAuthService _iosLocationAuth;

  /// Bridge for the iOS CoreLocation background session objects
  /// (`CLBackgroundActivitySession` / `CLServiceSession`).
  ///
  /// Overridable in tests via the constructor parameter.
  final IosBackgroundSessionService _iosBackgroundSession;

  /// Whether the current platform is iOS.
  ///
  /// Overridable in tests via the constructor parameter.
  final bool _isIOS;

  /// Ends what a background call already under way may still send.
  final void Function() _endBackgroundSends;

  /// Stores the consent; false when the store did not take it. The plugin
  /// caches a value before it writes it, so a refused write is read back:
  /// a wake that reads the cache must find what the store holds.
  Future<bool> _persist({required bool enabled}) async {
    try {
      final prefs = await SharedPreferences.getInstance();
      try {
        if (await prefs.setBool(kBackgroundSharingKey, enabled)) return true;
      } on Object catch (e) {
        debugPrint('[BackgroundSharing] write failed: ${e.runtimeType}');
      }
      await prefs.reload();
    } on Object catch (e) {
      debugPrint('[BackgroundSharing] store unreadable: ${e.runtimeType}');
    }
    return false;
  }

  Future<void> _load() async {
    try {
      final prefs = await SharedPreferences.getInstance();
      final enabled = prefs.getBool(kBackgroundSharingKey) ?? false;

      // Fail-closed reconcile: background sharing ON without the accepted
      // BACKGROUND disclosure is an impossible state to reach on this build —
      // both enable paths call `ensureDisclosed(includeBackground: true)`
      // first — but it is reachable by HISTORY. The toggle key shipped
      // 2026-04-18 and the background disclosure flag only on 2026-06-07, so
      // anyone who enabled sharing in that window persisted `true` with no
      // background flag.
      //
      // The background publisher now refuses to publish without both
      // disclosures (`backgroundPublishDisclosureAccepted`). Left alone, those
      // users would keep a running foreground service and a notification
      // reading "Haven is sending and receiving location and circle updates"
      // while nothing was ever sent — with no UI signal and no way to recover
      // short of guessing to toggle off and on again.
      //
      // Dropping the toggle to false makes the state visible and fixable: the
      // switch reflects reality, and re-enabling re-shows the disclosure and
      // re-writes both flags. It also keeps the runtime gate in `_publishCycle`
      // what its comment claims — a backstop, not the primary enforcement.
      if (enabled &&
          !(prefs.getBool(kLocationDisclosureBackgroundAcceptedKey) ?? false)) {
        debugPrint(
          '[BackgroundSharing] disabling: background sharing was persisted '
          'without an accepted background disclosure (pre-2026-06-07 state). '
          'Re-enable to see the disclosure.',
        );
        await _persist(enabled: false);
        _endBackgroundSends();
        state = false;
        // The native launch-time arm ran BEFORE this isolate existed and read
        // the stale `true` this reconcile just repudiated, so writing the
        // pref alone would leave a live OS keep-alive (and armed SLC/BGTask
        // schedulers) for a user whose background disclosure was never
        // accepted. Actively release both — idempotent when nothing is held.
        if (_isIOS) {
          await _iosBackgroundSession.disarm();
        }
        unawaited(BackgroundLocationManager.disableBackgroundScheduling());
        return;
      }

      // The AppDelegate arms the CoreLocation background sessions at launch
      // from the persisted UserDefaults mirror, but that read can race the
      // first launch of a build (A3 lag). Re-arm here once the persisted
      // consent is confirmed — idempotent with the native launch-time arm,
      // and BEFORE the state flip so the session is held when the flip
      // rebuilds the position stream (session-before-updates rule).
      if (enabled && _isIOS) {
        final bound = Timer(kConsentArmBound, _markLoaded);
        try {
          await _iosBackgroundSession.arm();
        } finally {
          bound.cancel();
        }
      }

      state = enabled;
    } on Object catch (e) {
      debugPrint('[BackgroundSharing] load failed: ${e.runtimeType}');
      // Fail closed: a consent this load could not confirm does not stand.
      // (A notifier disposed mid-load lands here too, with no state to set.)
      if (mounted) state = false;
    }
  }

  /// Enables or disables background location sharing.
  ///
  /// On Android, when enabling, requests the required notification and
  /// battery-optimization permissions first via
  /// [BackgroundLocationManager.ensurePermissions]. Returns the permission
  /// result so the caller can show appropriate UI feedback:
  ///
  /// - [EnsurePermissionsNotificationDenied] → the toggle is kept OFF; the
  ///   caller should show an error and not start the service.
  /// - [EnsurePermissionsBatteryOptDenied] → the toggle is kept ON (soft
  ///   warning); the caller may show an advisory snackbar.
  /// - [EnsurePermissionsGranted] → silent success.
  ///
  /// When disabling, or on iOS, no permission check is performed and
  /// `null` is returned.
  ///
  /// A write the store refuses changes nothing, and the state then goes on
  /// showing what the store holds: the caller compares it with what it asked
  /// for before it tells the user the choice was made.
  ///
  /// PRECONDITION (compliance): when [enabled] is `true`, the caller MUST first
  /// show and obtain the BACKGROUND prominent disclosure via
  /// `LocationDisclosureController.ensureDisclosed(includeBackground: true)`
  /// and only call this on acceptance. Enabling here triggers the Android
  /// foreground-service permission and the iOS "Always" escalation prompt, so
  /// invoking it without the background disclosure would violate Google Play's
  /// "disclosure before collection" rule. This gate is wired in
  /// `LocationSettingsPage`
  /// (lib/src/pages/settings/location_settings_page.dart); any new caller MUST
  /// do the same.
  // NOT reentrancy-safe: concurrent calls can interleave their pref writes
  // and native arm/disarm. Today's callers are serialized by the settings
  // page's `_busy` latch (and onboarding calls it exactly once); a new caller
  // must preserve that serialization.
  Future<EnsurePermissionsResult?> setEnabled({required bool enabled}) async {
    if (enabled && _isAndroid) {
      final result = await _ensurePermissions();
      if (result is EnsurePermissionsNotificationDenied) {
        // Fatal: keep toggle OFF and persist false so a prior true from a
        // previous session doesn't survive to the next launch.
        state = false;
        await _persist(enabled: false);
        _endBackgroundSends();
        return result;
      }
      // EnsurePermissionsGranted or EnsurePermissionsBatteryOptDenied:
      // persist true in both cases but surface the result for UI feedback.
      //
      // The battery-optimization answer is persisted too. The returned result
      // only reaches a transient snackbar, and onboarding discards it
      // entirely, so a declined exemption used to leave no trace at all — the
      // user could never find out later why an OEM keeps killing the service.
      // `LocationSettingsPage` renders it as a standing advisory.
      await BackgroundLocationManager.recordBatteryOptimizationDenied(
        denied: result is EnsurePermissionsBatteryOptDenied,
      );
      final before = state;
      state = true;
      if (!await _persist(enabled: true)) state = before;
      return result;
    }

    // On iOS, when enabling, escalate to "Always" authorization so location
    // can keep being delivered while the app is backgrounded or the device is
    // locked. `geolocator` can only ever request "When In Use" on iOS, so this
    // calls the native `requestAlwaysAuthorization()` directly via
    // [IosLocationAuthService]. If When-In-Use was already granted (the
    // onboarding path requests it first) the OS shows the deferred
    // provisional-Always prompt; from a not-determined state (e.g. enabling
    // straight from Settings) the OS chains the When-In-Use prompt before
    // deferring Always, so neither entry point needs a separate foreground
    // request here. Non-blocking: a denial does not revert the toggle — the
    // user can grant Always later in iOS Settings, and `LocationSettingsPage`
    // surfaces a "limited in background" note while the app is stuck at
    // while-in-use.
    if (enabled && _isIOS) {
      try {
        await _iosLocationAuth.requestAlways();
      } on Object catch (e) {
        debugPrint(
          '[BackgroundSharing] iOS Always request failed: ${e.runtimeType}',
        );
      }
      // Ordering is load-bearing: persist consent BEFORE arming (the native
      // arm re-reads the persisted toggle and no-ops while it is off), and
      // arm BEFORE the state flip — flipping state rebuilds the position
      // stream, and the session objects must be held before updates
      // (re)start (Apple's session-before-updates rule).
      if (!await _persist(enabled: true)) return null;
      await _iosBackgroundSession.arm();
      state = true;
      return null;
    }

    // Disabling (or non-iOS enabling): unconditional.
    final before = state;
    state = enabled;
    final stored = await _persist(enabled: enabled);
    // Before the return, and whether or not the store took it: a call still
    // waiting for the session must not send under the choice just withdrawn.
    if (!enabled) _endBackgroundSends();
    if (!stored) {
      // Every later wake reads the store, so the toggle shows what it holds.
      state = before;
      return null;
    }

    // C1 (M7-A): cancel all background scheduling when disabling.
    //
    // Fire-and-forget (unawaited) because:
    //   1. The spec calls this "best-effort" — a partial teardown is better
    //      than blocking the UI or a widget test pump chain waiting for the
    //      full platform-channel round-trip inside `stopService()`.
    //   2. The kBackgroundSharingKey persist above is already committed;
    //      any concurrent wake that reads it will see `false` and no-op
    //      via the CatchupService chokepoint (C3) as a third backstop.
    //   3. The state change (state = false) is synchronous, so the UI
    //      reflects the disable immediately without waiting for the teardown.
    if (!enabled) {
      unawaited(BackgroundLocationManager.disableBackgroundScheduling());
      // Withdrawal of consent must deterministically release the CoreLocation
      // background sessions (the OS keep-alive), mirroring the C1 teardown.
      if (_isIOS) {
        unawaited(_iosBackgroundSession.disarm());
      }
    }

    return null;
  }
}

/// The preferences `main()` loaded before `runApp`; `null` where the app is
/// built without it (a test, an integration-test target).
///
/// Held so [backgroundSharingProvider] can read the stored consent in the
/// turn it is built in, which `SharedPreferences.getInstance()` cannot give.
final launchPreferencesProvider = Provider<SharedPreferences?>((_) => null);

/// The consent [prefs] holds, as [BackgroundSharingNotifier]'s load settles
/// it: background sharing on AND the background disclosure accepted. `false`
/// when either cannot be read.
bool storedBackgroundConsent(SharedPreferences prefs) {
  try {
    return (prefs.getBool(kBackgroundSharingKey) ?? false) &&
        (prefs.getBool(kLocationDisclosureBackgroundAcceptedKey) ?? false);
  } on Object {
    return false;
  }
}

/// Provider exposing whether background location sharing is enabled.
///
/// Opt-in, and persisted across app restarts. Until the load settles it, it
/// reads `false` — except on Android under `main()`, where it starts at the
/// stored consent, so the position stream built in the same turn is not
/// started for `false` and started again a turn later. Not on iOS: the load
/// arms the native session before the state reads on.
final backgroundSharingProvider =
    StateNotifierProvider<BackgroundSharingNotifier, bool>((ref) {
      final launchPrefs = ref.read(platformIsAndroidProvider)
          ? ref.read(launchPreferencesProvider)
          : null;
      // Wire the iOS bridges through the graph so overriding their service
      // providers also affects this notifier.
      return BackgroundSharingNotifier(
        iosLocationAuth: ref.read(iosLocationAuthServiceProvider),
        iosBackgroundSession: ref.read(iosBackgroundSessionServiceProvider),
        endBackgroundSends: () =>
            ref.read(relayServiceProvider).endBackgroundSends(),
        // Read now, from the cache the load reads a turn later.
        seed: launchPrefs != null && storedBackgroundConsent(launchPrefs),
      );
    });

/// Completes once [BackgroundSharingNotifier.loaded] has: until then the
/// toggle reads its initial value — `false`, or on Android under `main()` the
/// stored consent — which the load has yet to confirm.
final backgroundSharingLoadedProvider = FutureProvider<void>(
  (ref) => ref.watch(backgroundSharingProvider.notifier).loaded,
);

/// Test seam: exposes [Platform.isAndroid] as an overridable provider so that
/// [backgroundServiceLifecycleProvider] can be exercised on non-Android
/// test runners by overriding this provider in a [ProviderScope].
final platformIsAndroidProvider = Provider<bool>((_) => Platform.isAndroid);

/// Function type for asking Android whether it still battery-optimizes Haven.
///
/// A provider seam so widget tests can drive the advisory without the
/// foreground-task platform channel.
typedef BatteryOptimizationProbeFn = Future<bool> Function();

/// Production probe: the live OS answer, which also refreshes the persisted
/// fallback.
final batteryOptimizationProbeProvider = Provider<BatteryOptimizationProbeFn>(
  (_) => BackgroundLocationManager.refreshBatteryOptimizationDenied,
);

/// Whether Android still applies battery optimization to Haven.
///
/// `ensurePermissions` asks for the exemption exactly once, when background
/// sharing is first enabled, and a decline is common — so without a standing
/// surface a user whose OEM keeps killing the service has no way to discover
/// why. `LocationSettingsPage` renders this as that surface.
///
/// The answer is PROBED, not merely read back. The exemption can be granted or
/// revoked from Android Settings or by an OEM battery manager without ever
/// passing through Haven, so a persisted-only value would keep asserting
/// "battery optimization is still on" forever after a grant made outside the
/// app — an over-promise in the direction that matters. The persisted flag
/// survives only as the fallback for a failed probe.
///
/// Off Android the plugin channel is never touched and the answer is `false`:
/// battery optimization is an Android concept, and a flag restored from an
/// Android backup must not surface irrelevant advice on iOS.
///
/// Invalidate after anything that can change the answer (enabling sharing, a
/// return from the system settings screen).
final batteryOptimizationDeniedProvider = FutureProvider<bool>((ref) async {
  if (!ref.watch(platformIsAndroidProvider)) return false;
  return ref.watch(batteryOptimizationProbeProvider)();
});

/// Function type for opening Android's battery-optimization settings screen.
///
/// Returns the refreshed "still optimized" answer. A provider seam so widget
/// tests can exercise the advisory's action without the platform channel.
typedef OpenBatteryOptimizationSettingsFn = Future<bool> Function();

/// Production opener for Android's battery-optimization settings screen.
final openBatteryOptimizationSettingsProvider =
    Provider<OpenBatteryOptimizationSettingsFn>(
      (_) => BackgroundLocationManager.openBatteryOptimizationSettings,
    );

/// Production foreground-service function pair.
///
/// Exposed as a Riverpod provider so tests can override start/stop without
/// hitting the real Android foreground-service plugin.
///
/// Each value is a function reference matching [StartServiceFn] and
/// [StopServiceFn] respectively.
final backgroundServiceFunctionsProvider =
    Provider<({StartServiceFn start, StopServiceFn stop})>((_) {
      return (
        start: BackgroundLocationManager.startService,
        stop: BackgroundLocationManager.stopService,
      );
    });

/// Side-effect provider that starts/stops the Android foreground service
/// in response to the toggle and identity state.
///
/// This is the **only** place that starts the service. It must be called
/// while the activity is visible — Android 12+ rejects
/// `FOREGROUND_SERVICE_LOCATION` start requests originating from a
/// non-visible activity (which is what `AppLifecycleState.paused`
/// corresponds to). Watching this provider from the root widget's
/// `build()` ensures the start request is issued from the visible
/// foreground.
///
/// The service then stays running across pause/resume transitions
/// (publishing in the background while the UI is hidden, deferring to
/// the foreground scheduler while the UI is active — see
/// [kForegroundActiveAtMsKey]).
///
/// No-op on iOS (background sharing on iOS uses the geolocator
/// background stream from `map_shell.dart`).
///
/// **Not** `autoDispose`: a transient drop in listeners (hot reload,
/// widget tree rebuild that removes the `ref.watch` momentarily)
/// would otherwise tear down the service and require a re-start that
/// might fall foul of Android 12+ background-start checks if it
/// happens off the main thread or after a pause.
final backgroundServiceLifecycleProvider = Provider<void>((ref) {
  // Read from overridable provider so tests can exercise this on non-Android
  // runners without hitting the real Platform.isAndroid value.
  final isAndroid = ref.watch(platformIsAndroidProvider);
  if (!isAndroid) return;

  // Nothing acts on the toggle before the persisted consent is read: an
  // initial `false` would stop a service a boot, an update or a swipe-away
  // left running, and that stop is what the next boot obeys.
  if (!ref.watch(backgroundSharingLoadedProvider).hasValue) return;

  final enabled = ref.watch(backgroundSharingProvider);
  final identityAsync = ref.watch(identityProvider);

  // Resolve the injectable service functions (start/stop).
  final fns = ref.watch(backgroundServiceFunctionsProvider);

  // No stop on dispose: Riverpod disposes before EVERY rebuild, so a stop
  // here killed the service on each identity reload and, in the build where
  // sharing and identity first both hold, ran right behind this build's own
  // start. Toggle-off and no-identity stop below; app shutdown must not stop
  // the service at all.

  // Fix 5: Do not change service state during a transient identity reload.
  // ref.invalidate(identityProvider) briefly produces AsyncLoading before
  // resolving — treating loading as null would stop/restart the service on
  // every invalidation, paying a teardown and a re-acquisition per reload (an
  // ESTIMATED cost, model E E-A1/E-A2, `docs/POWER_EFFICIENCY_PLAN.md` §6.5a)
  // and risking Android 12+ background-start rejection if the restart happens
  // off the visible-activity window.
  if (identityAsync.isLoading) return;

  // Error state (identity corrupt / keyring failure) → stop the service.
  // The user must re-authenticate; publishing with a broken identity would
  // silently fail or advance MLS epochs incorrectly.
  final identity = identityAsync.valueOrNull;

  if (!enabled || identity == null) {
    // Toggle off or no identity → stop any running service.
    unawaited(fns.stop());
    return;
  }

  // Start the service from the visible activity. Idempotent if the
  // service is already running.
  //
  // The notification text is resolved here because the service isolate has no
  // widget tree and therefore no localizations of its own. Read rather than
  // watched: it is a one-shot input to this call, not a dependency of a
  // provider whose job is starting and stopping a service.
  final l10n = ref.read(appLocalizationsProvider);
  unawaited(
    fns.start(
      callback: backgroundCallback,
      notificationText: l10n.fgsNotificationSharing,
    ),
  );

  // Re-assert on every foreground return.
  //
  // This provider recomputes only when one of its INPUTS changes, so a
  // service that died while the inputs stayed identical — an OEM battery
  // manager killing it, or a restart that failed after the FGS handed the MLS
  // session back — is never restarted, and the toggle still reads ON. The
  // user's only recovery was to guess at toggling sharing off and on again.
  // `startService` returns early when the service is already running, so the
  // steady-state cost of this is one platform query per resume.
  //
  // `resumed` specifically: Android 12+ rejects a FOREGROUND_SERVICE_LOCATION
  // start that does not originate from a visible activity, and `resumed` is
  // the only lifecycle state that guarantees one (`paused` == onStop, which is
  // already too late — see [BackgroundLocationManager]).
  //
  // Known interaction, bounded elsewhere: a resume also runs the MLS session
  // handover, and this re-assert can land inside `requestSessionHandover`'s
  // stop-then-wait window — restarting the service it is waiting to see gone,
  // so the handover reports `timedOut` and the foreground open fails. The
  // recovery is the force-release-and-retry on that path (unit A), not a
  // narrower re-assert here: skipping the re-assert while a handover is in
  // flight would reintroduce the silently-dead FGS this exists to catch,
  // since a handover is exactly when a restart is most likely to have failed.
  final resumeReassert = _ResumeReassertObserver(() {
    // Re-read rather than reuse the text resolved above: this observer
    // outlives the provider body and the app's language can change under it.
    final text = ref.read(appLocalizationsProvider).fgsNotificationSharing;
    unawaited(fns.start(callback: backgroundCallback, notificationText: text));
  });
  WidgetsBinding.instance.addObserver(resumeReassert);
  ref.onDispose(() => WidgetsBinding.instance.removeObserver(resumeReassert));

  // M7: the WorkManager catch-up floor (~15 min, receive-only, runs only
  // while the FGS is dead); this call also stores its dispatcher. UPDATE makes
  // it idempotent; every task start re-arms it too
  // (BackgroundLocationTaskHandler.onStart), because a run that reads the
  // user's Stop cancels it and this body may not run again in this isolate.
  unawaited(registerBackgroundCatchup());
});

/// Calls [_onResumed] on every transition to [AppLifecycleState.resumed].
///
/// A bare observer rather than `AppLifecycleListener`: that class asserts on
/// transitions it considers illegal (`paused` → `resumed` among them), which
/// would turn an unusual platform sequence into a debug-build crash. This
/// only ever needs the one state.
class _ResumeReassertObserver with WidgetsBindingObserver {
  _ResumeReassertObserver(this._onResumed);

  final VoidCallback _onResumed;

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state != AppLifecycleState.resumed) return;
    _onResumed();
  }
}
