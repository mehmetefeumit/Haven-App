/// iOS-only bridge for the CoreLocation background session objects.
///
/// The legacy `CLLocationManager.allowsBackgroundLocationUpdates` contract
/// that the unified position stream relies on is no longer sufficient on its
/// own for reliable background delivery on modern iOS. Since iOS 17 Apple's
/// supported way for a When-In-Use app to keep receiving location updates in
/// the background is to hold a `CLBackgroundActivitySession`, and since
/// iOS 18 "Always" authorization is only effective while the app holds a
/// `CLServiceSession`. The `geolocator` plugin has adopted neither, so Haven
/// talks to a small native handler (`HavenBackgroundSessionHandler`) over a
/// [MethodChannel] that holds both session objects while background sharing
/// is enabled.
///
/// The native `arm` re-reads the persisted background-sharing consent at call
/// time and no-ops when it is off, so a racing disable can never leave a
/// session held against the user's intent. On every non-iOS platform the
/// implementation is a no-op (Android background uses a foreground service,
/// not CoreLocation sessions).
///
/// Over the same channel iOS tells Dart that a background window is over, or
/// that Always is gone ([registerIosBackgroundSendsEndHandler]).
///
/// The same channel also reports the settings that decide whether iOS starts
/// Haven in the background, and when it last did ([IosBackgroundLaunchReader]),
/// for the Diagnostic report and the location settings advisories.
library;

import 'dart:io' show Platform;

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:haven/src/services/background_sends_gate.dart';

/// Which CoreLocation session objects the native handler currently holds.
///
/// Surfaced for integration tests: asserting [backgroundActivitySessionHeld]
/// after enabling background sharing is the runtime proof that the native
/// keep-alive contract is armed.
@immutable
class IosBackgroundSessionStatus {
  /// Creates an [IosBackgroundSessionStatus].
  const IosBackgroundSessionStatus({
    required this.supported,
    required this.backgroundActivitySessionHeld,
    required this.serviceSessionHeld,
    required this.alwaysConfirmed,
    required this.armed,
    required this.indicatorRequested,
  });

  /// Whether the OS supports `CLBackgroundActivitySession` (iOS 17+).
  final bool supported;

  /// Whether a `CLBackgroundActivitySession` is currently held.
  final bool backgroundActivitySessionHeld;

  /// Whether a `CLServiceSession` (iOS 18+, Always-authorized only) is held.
  final bool serviceSessionHeld;

  /// Whether "Always" has been POSITIVELY confirmed by a service-session
  /// diagnostic (iOS 18+).
  ///
  /// False until a diagnostic says so, and permanently false on iOS 17, which
  /// has no diagnostics API. A **provisional** Always — the OS reports
  /// `.authorizedAlways` while the second prompt is still unanswered, and
  /// treats the app as When-In-Use meanwhile — therefore reads false here,
  /// which is what keeps that cohort on the When-In-Use posture (activity
  /// session held, indicator shown) instead of the un-evidenced shape.
  ///
  /// Only a reading while [armed]: `disarm()` clears the predicate, so a
  /// disarmed handler reports `false` whatever the tier is.
  final bool alwaysConfirmed;

  /// Whether the native handler's consent and authorization gates last passed,
  /// i.e. whether a session is running at all.
  ///
  /// The qualifier on [alwaysConfirmed]. While this is false the handler has
  /// measured nothing — background sharing is off, the background disclosure
  /// was never accepted, location authorization is not granted, or no answer
  /// arrived from the channel — and `alwaysConfirmed: false` is the residue of
  /// the last `disarm()` rather than a verdict about this device.
  final bool armed;

  /// Whether the stream handler asks the OS for the background location
  /// indicator: the native `indicatorRequested`, the ONE predicate both the
  /// flag and the settings copy read.
  ///
  /// False only under a confirmed Always with Precise Location on. With
  /// Precise Location off the indicator stays asked for, because accuracy
  /// writes then have no effect and the indicator is Apple's other documented
  /// way to keep the session running. Absent, it reads true, as the stream
  /// handler itself defaults when it has no session handler to ask. Only a
  /// reading while [armed].
  final bool indicatorRequested;
}

/// Bridge for the iOS CoreLocation background session objects.
abstract class IosBackgroundSessionService {
  /// Asks the native handler to hold the background session objects.
  ///
  /// Best-effort and idempotent. The native side re-checks the persisted
  /// background-sharing consent and no-ops when it is off, so callers only
  /// need to sequence this AFTER the consent write.
  Future<void> arm();

  /// Asks the native handler to invalidate and release every held session.
  ///
  /// Idempotent. Must be called on every background-sharing disable so
  /// withdrawal of consent deterministically removes the OS keep-alive.
  Future<void> disarm();

  /// Reports which session objects are currently held.
  Future<IosBackgroundSessionStatus> status();
}

/// Returns the platform-appropriate [IosBackgroundSessionService].
///
/// iOS receives the [MethodChannel]-backed implementation; every other
/// platform receives a no-op.
IosBackgroundSessionService createIosBackgroundSessionService() {
  return Platform.isIOS
      ? const MethodChannelIosBackgroundSessionService()
      : const NoopIosBackgroundSessionService();
}

/// Registers what iOS's two end calls do: each moves [latch], and nothing
/// else. Called from `main()`, before anything can drive in the background.
void registerIosBackgroundSendsEndHandler(BackgroundSendsLatch latch) {
  if (!Platform.isIOS) return;
  MethodChannelIosBackgroundSessionService.channel.setMethodCallHandler(
    (call) => handleIosBackgroundSendsEnd(call, latch),
  );
}

/// The handler [registerIosBackgroundSendsEndHandler] installs.
@visibleForTesting
Future<void> handleIosBackgroundSendsEnd(
  MethodCall call,
  BackgroundSendsLatch latch,
) async {
  switch (call.method) {
    case 'backgroundWindowEnded' || 'alwaysLost':
      latch.endBackgroundSends();
    default:
      throw MissingPluginException();
  }
}

/// [MethodChannel]-backed [IosBackgroundSessionService] talking to the native
/// `HavenBackgroundSessionHandler`.
class MethodChannelIosBackgroundSessionService
    implements IosBackgroundSessionService {
  /// Creates a [MethodChannelIosBackgroundSessionService].
  const MethodChannelIosBackgroundSessionService();

  /// The platform channel shared with the native handler.
  @visibleForTesting
  static const MethodChannel channel = MethodChannel(
    'haven.app/ios_background_session',
  );

  @override
  Future<void> arm() => _invoke('arm');

  @override
  Future<void> disarm() => _invoke('disarm');

  @override
  Future<IosBackgroundSessionStatus> status() async {
    try {
      final raw = await channel.invokeMapMethod<String, bool>('status');
      return IosBackgroundSessionStatus(
        supported: raw?['supported'] ?? false,
        backgroundActivitySessionHeld:
            raw?['backgroundActivitySessionHeld'] ?? false,
        serviceSessionHeld: raw?['serviceSessionHeld'] ?? false,
        alwaysConfirmed: raw?['alwaysConfirmed'] ?? false,
        armed: raw?['armed'] ?? false,
        indicatorRequested: raw?['indicatorRequested'] ?? true,
      );
    } on PlatformException catch (e) {
      // No key material involved; logging the opaque error code is safe.
      debugPrint('[IosBackgroundSession] status failed: ${e.code}');
    } on MissingPluginException {
      debugPrint('[IosBackgroundSession] status: no native handler registered');
    }
    // Fail-closed on both axes: nothing held, and nothing MEASURED — a
    // handler that did not answer has no tier reading to report, which is why
    // `armed` is false here rather than merely `alwaysConfirmed`.
    return const IosBackgroundSessionStatus(
      supported: false,
      backgroundActivitySessionHeld: false,
      serviceSessionHeld: false,
      alwaysConfirmed: false,
      armed: false,
      indicatorRequested: true,
    );
  }

  Future<void> _invoke(String method) async {
    try {
      await channel.invokeMethod<void>(method);
    } on PlatformException catch (e) {
      debugPrint('[IosBackgroundSession] $method failed: ${e.code}');
    } on MissingPluginException {
      debugPrint(
        '[IosBackgroundSession] $method: no native handler registered',
      );
    }
  }
}

/// No-op [IosBackgroundSessionService] for non-iOS platforms.
class NoopIosBackgroundSessionService implements IosBackgroundSessionService {
  /// Creates a [NoopIosBackgroundSessionService].
  const NoopIosBackgroundSessionService();

  @override
  Future<void> arm() async {}

  @override
  Future<void> disarm() async {}

  @override
  Future<IosBackgroundSessionStatus> status() async =>
      const IosBackgroundSessionStatus(
        supported: false,
        backgroundActivitySessionHeld: false,
        serviceSessionHeld: false,
        alwaysConfirmed: false,
        armed: false,
        indicatorRequested: true,
      );
}

/// iOS's Background App Refresh setting for Haven
/// (`UIApplication.backgroundRefreshStatus`).
enum IosBackgroundRefresh {
  /// On: iOS may start Haven in the background.
  available,

  /// Turned off by the user, for Haven or for every app.
  denied,

  /// Turned off by the device's owner (Screen Time or management).
  restricted,

  /// The native handler did not answer, or answered outside the contract.
  unknown,
}

/// The device settings that decide whether iOS starts Haven in the
/// background at all.
@immutable
class IosDevicePolicy {
  /// Creates a reading.
  const IosDevicePolicy({
    required this.backgroundRefresh,
    required this.lowPowerMode,
  });

  /// What a handler that did not answer reports.
  static const IosDevicePolicy unknown = IosDevicePolicy(
    backgroundRefresh: IosBackgroundRefresh.unknown,
    lowPowerMode: null,
  );

  /// The Background App Refresh setting.
  final IosBackgroundRefresh backgroundRefresh;

  /// Whether Low Power Mode is on; `null` when unknown.
  final bool? lowPowerMode;
}

/// How long ago iOS last started Haven in the background, per kind of start;
/// `null` for a kind with no start recorded since background sharing was
/// last turned on (native clears all three when monitoring stops).
@immutable
class IosBackgroundStarts {
  /// Creates a reading.
  const IosBackgroundStarts({this.location, this.refresh, this.processing});

  /// A location launch (`AppDelegate.noteLocationLaunch` started one).
  final Duration? location;

  /// The background app refresh task ran.
  final Duration? refresh;

  /// The background processing task ran.
  final Duration? processing;
}

/// Reads what decides, and what last caused, Haven's background starts on
/// iOS, over the same channel as [MethodChannelIosBackgroundSessionService].
abstract class IosBackgroundLaunchReader {
  /// The Background App Refresh and Low Power Mode settings.
  Future<IosDevicePolicy> devicePolicy();

  /// The last background start of each kind; `null` when the handler did not
  /// answer or answered outside the contract.
  Future<IosBackgroundStarts?> backgroundStarts();
}

/// Returns the platform-appropriate [IosBackgroundLaunchReader].
IosBackgroundLaunchReader createIosBackgroundLaunchReader() {
  return Platform.isIOS
      ? const MethodChannelIosBackgroundLaunchReader()
      : const NoopIosBackgroundLaunchReader();
}

/// [MethodChannel]-backed [IosBackgroundLaunchReader]. Every failure reads
/// as unknown, never as a setting.
class MethodChannelIosBackgroundLaunchReader
    implements IosBackgroundLaunchReader {
  /// Creates the reader. [channel] is a test seam.
  const MethodChannelIosBackgroundLaunchReader({
    MethodChannel channel = MethodChannelIosBackgroundSessionService.channel,
  }) : _channel = channel;

  final MethodChannel _channel;

  @override
  Future<IosDevicePolicy> devicePolicy() async {
    final raw = await _read('devicePolicy');
    if (raw == null) return IosDevicePolicy.unknown;
    final lowPower = raw['lowPowerMode'];
    return IosDevicePolicy(
      backgroundRefresh: switch (raw['backgroundRefresh']) {
        'available' => IosBackgroundRefresh.available,
        'denied' => IosBackgroundRefresh.denied,
        'restricted' => IosBackgroundRefresh.restricted,
        _ => IosBackgroundRefresh.unknown,
      },
      lowPowerMode: lowPower is bool ? lowPower : null,
    );
  }

  @override
  Future<IosBackgroundStarts?> backgroundStarts() async {
    final raw = await _read('backgroundStarts');
    if (raw == null) return null;
    final ages = <Duration?>[];
    for (final key in const ['location', 'refresh', 'processing']) {
      switch (raw[key]) {
        case null:
          ages.add(null);
        case final int secs when secs >= 0:
          ages.add(Duration(seconds: secs));
        default:
          return null;
      }
    }
    return IosBackgroundStarts(
      location: ages[0],
      refresh: ages[1],
      processing: ages[2],
    );
  }

  Future<Map<String, Object?>?> _read(String method) async {
    try {
      final raw = await _channel.invokeMethod<Object?>(method);
      return raw is Map ? raw.cast<String, Object?>() : null;
    } on PlatformException catch (e) {
      debugPrint('[IosBackgroundSession] $method failed: ${e.code}');
    } on MissingPluginException {
      debugPrint(
        '[IosBackgroundSession] $method: no native handler registered',
      );
    }
    return null;
  }
}

/// No-op [IosBackgroundLaunchReader] for non-iOS platforms.
class NoopIosBackgroundLaunchReader implements IosBackgroundLaunchReader {
  /// Creates a [NoopIosBackgroundLaunchReader].
  const NoopIosBackgroundLaunchReader();

  @override
  Future<IosDevicePolicy> devicePolicy() async => IosDevicePolicy.unknown;

  @override
  Future<IosBackgroundStarts?> backgroundStarts() async => null;
}
