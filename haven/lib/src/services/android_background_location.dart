/// Android's "Allow all the time" location permission, over Haven's own
/// `haven.app/background_location` channel (`BackgroundLocation.kt`).
///
/// Android 11+ lets a foreground service started at boot, after an update or
/// by a system restart use location only with `ACCESS_BACKGROUND_LOCATION`;
/// without it Haven can share only while it was started from the visible app.
/// The channel requests that permission alone — the documented shape — and
/// reports the OS's own localized label for the option, which the disclosure
/// quotes verbatim.
///
/// The same channel reports the system's restrictions on Haven's background
/// work and how its process last ended ([readAndroidSystemRestrictions]),
/// for the Diagnostic report and the location settings advisory.
library;

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:haven/src/providers/background_location_provider.dart';

/// What the platform reports about the background location permission.
@immutable
class BackgroundLocationStatus {
  /// Creates a status reading.
  const BackgroundLocationStatus({
    required this.required,
    required this.granted,
    this.optionLabel,
    this.foregroundGranted = true,
    this.resumesAfterUpdate = true,
  });

  /// Off Android, and on Android 10 and below: nothing to ask for.
  static const BackgroundLocationStatus notRequired = BackgroundLocationStatus(
    required: false,
    granted: true,
  );

  /// An unreadable channel. Over-warns rather than telling a user who cannot
  /// be restarted after a reboot that they can.
  static const BackgroundLocationStatus failClosed = BackgroundLocationStatus(
    required: true,
    granted: false,
    foregroundGranted: false,
  );

  /// Whether this Android version needs the permission (API 30+).
  final bool required;

  /// Whether it is held; `true` whenever it is not [required].
  final bool granted;

  /// The OS's own localized "Allow all the time" label, when it has one.
  final String? optionLabel;

  /// Whether a foreground location grant is held. Android shows its
  /// background page only on top of one; without it a request falls through
  /// to the App info page.
  final bool foregroundGranted;

  /// Whether an update of Haven can start sharing again by itself: not on
  /// Android 11-13, which record an update's kill as they record the user's
  /// Stop. Only the platform's own `false` says otherwise: copy that wrongly
  /// says sharing stays stopped is the dangerous error, while the opposite
  /// one is followed by the resume notice.
  final bool resumesAfterUpdate;

  /// Whether Haven still has to ask.
  bool get missing => required && !granted;
}

/// The background location permission, as Haven asks for it.
abstract class AndroidBackgroundLocation {
  /// Reads the permission state.
  Future<BackgroundLocationStatus> status();

  /// Requests the permission and completes when the OS answers. Returns
  /// whether the OS showed anything: after repeated denials Android answers at
  /// once without its page, and only app settings can then grant it.
  Future<bool> request();

  /// Opens Haven's app-details page in system settings.
  Future<void> openAppSettings();
}

/// The channel-backed implementation (Android).
class MethodChannelAndroidBackgroundLocation
    implements AndroidBackgroundLocation {
  /// Creates the channel client. [channel] is a test seam.
  const MethodChannelAndroidBackgroundLocation({
    MethodChannel channel = const MethodChannel(channelName),
  }) : _channel = channel;

  /// The channel name the Kotlin side registers.
  static const String channelName = 'haven.app/background_location';

  final MethodChannel _channel;

  @override
  Future<BackgroundLocationStatus> status() async {
    try {
      final raw = await _channel.invokeMapMethod<String, Object?>('status');
      if (raw == null) return BackgroundLocationStatus.failClosed;
      final required = raw['required'];
      final granted = raw['granted'];
      final label = raw['optionLabel'];
      if (required is! bool || granted is! bool) {
        return BackgroundLocationStatus.failClosed;
      }
      return BackgroundLocationStatus(
        required: required,
        granted: granted || !required,
        optionLabel: label is String && label.isNotEmpty ? label : null,
        foregroundGranted: raw['foregroundGranted'] == true,
        resumesAfterUpdate: raw['resumesAfterUpdate'] != false,
      );
    } on PlatformException catch (e) {
      debugPrint('[BackgroundLocation] status failed: ${e.code}');
    } on MissingPluginException {
      debugPrint('[BackgroundLocation] status: no native handler');
    }
    return BackgroundLocationStatus.failClosed;
  }

  @override
  Future<bool> request() async {
    try {
      return await _channel.invokeMethod<bool>('request') ?? false;
    } on PlatformException catch (e) {
      debugPrint('[BackgroundLocation] request failed: ${e.code}');
    } on MissingPluginException {
      debugPrint('[BackgroundLocation] request: no native handler');
    }
    return false;
  }

  @override
  Future<void> openAppSettings() async {
    try {
      await _channel.invokeMethod<void>('openAppSettings');
    } on PlatformException catch (e) {
      debugPrint('[BackgroundLocation] openAppSettings failed: ${e.code}');
    } on MissingPluginException {
      debugPrint('[BackgroundLocation] openAppSettings: no native handler');
    }
  }
}

/// Off Android: there is no such permission, so nothing is ever missing.
class NotRequiredBackgroundLocation implements AndroidBackgroundLocation {
  /// Creates the no-op implementation.
  const NotRequiredBackgroundLocation();

  @override
  Future<BackgroundLocationStatus> status() async =>
      BackgroundLocationStatus.notRequired;

  @override
  Future<bool> request() async => false;

  @override
  Future<void> openAppSettings() async {}
}

/// Requests the permission and returns what holds afterwards, re-read rather
/// than trusted from the request. When the OS showed nothing and the
/// permission is still missing, its page will not appear again, so Haven's
/// app-details page is opened instead (the only remaining way to grant it).
Future<BackgroundLocationStatus> requestBackgroundLocation(
  AndroidBackgroundLocation api,
) async {
  final shown = await api.request();
  final after = await api.status();
  if (after.missing && !shown) await api.openAppSettings();
  return after;
}

/// The platform's background-location permission client.
final androidBackgroundLocationProvider = Provider<AndroidBackgroundLocation>(
  (ref) => ref.watch(platformIsAndroidProvider)
      ? const MethodChannelAndroidBackgroundLocation()
      : const NotRequiredBackgroundLocation(),
);

/// The current background-location permission reading. Invalidated on every
/// return to the foreground by the screens that show it: a grant made in
/// system settings does not restart the process.
final backgroundLocationStatusProvider =
    FutureProvider<BackgroundLocationStatus>(
      (ref) => ref.watch(androidBackgroundLocationProvider).status(),
    );

/// A yes/no the platform reports only on some Android versions.
enum AndroidSystemFlag {
  /// It holds.
  yes,

  /// It does not hold.
  no,

  /// This Android version does not report it.
  notApplicable,

  /// The channel did not answer, or answered outside the contract.
  unknown,
}

/// Why Android last ended Haven's process (`ApplicationExitInfo`, API 30+),
/// as the closed token set the Kotlin side maps it to.
enum AndroidExitReason {
  /// Killed to reclaim memory.
  lowMemory,

  /// The device user the app ran under was stopped (`REASON_USER_STOPPED`).
  userStopped,

  /// Stopped at the user's request: Force stop in system settings, or Stop
  /// in the Task Manager (Android 13+), which Android does not tell apart.
  userRequested,

  /// A crash, Java or native.
  crash,

  /// The app stopped responding.
  anr,

  /// Killed by a signal.
  signaled,

  /// Killed for using too many resources.
  excessiveResourceUsage,

  /// Killed because a permission changed.
  permissionChange,

  /// Killed because the package was updated or its state changed.
  packageUpdated,

  /// Killed while frozen.
  freezer,

  /// The process exited by itself.
  exitSelf,

  /// Any other reason Android reports.
  other,

  /// Android has recorded no exit, or this version does not report one.
  none,

  /// The channel did not answer, or answered outside the contract.
  unknown,
}

/// What Android reports about restrictions on Haven's background work and
/// how its process last ended.
@immutable
class AndroidSystemRestrictions {
  /// Creates a reading.
  const AndroidSystemRestrictions({
    required this.backgroundRestricted,
    required this.lastExitReason,
    required this.lastExitAge,
    required this.forceStopped,
  });

  /// What an unreadable channel reports.
  static const AndroidSystemRestrictions unknown = AndroidSystemRestrictions(
    backgroundRestricted: AndroidSystemFlag.unknown,
    lastExitReason: AndroidExitReason.unknown,
    lastExitAge: null,
    forceStopped: AndroidSystemFlag.unknown,
  );

  /// Off Android: nothing applies.
  static const AndroidSystemRestrictions notApplicable =
      AndroidSystemRestrictions(
        backgroundRestricted: AndroidSystemFlag.notApplicable,
        lastExitReason: AndroidExitReason.none,
        lastExitAge: null,
        forceStopped: AndroidSystemFlag.notApplicable,
      );

  /// Whether the user or the system restricts Haven's background work
  /// (`ActivityManager.isBackgroundRestricted`, API 28+).
  final AndroidSystemFlag backgroundRestricted;

  /// Why Haven's process last ended.
  final AndroidExitReason lastExitReason;

  /// How long ago it ended; `null` when no exit, or no valid age, was read.
  final Duration? lastExitAge;

  /// Whether Haven was force-stopped before its last start (API 35+).
  final AndroidSystemFlag forceStopped;
}

/// Reads [AndroidSystemRestrictions]. Never throws: a failure reads as
/// unknown.
typedef AndroidSystemRestrictionsReadFn =
    Future<AndroidSystemRestrictions> Function();

/// Reads [AndroidSystemRestrictions] from the `haven.app/background_location`
/// channel (Android). Each field falls to unknown on its own when its value
/// is outside the contract. [channel] is a test seam.
Future<AndroidSystemRestrictions> readAndroidSystemRestrictions({
  MethodChannel channel = const MethodChannel(
    MethodChannelAndroidBackgroundLocation.channelName,
  ),
}) async {
  final Object? raw;
  try {
    raw = await channel.invokeMethod<Object?>('systemRestrictions');
  } on PlatformException catch (e) {
    debugPrint('[BackgroundLocation] systemRestrictions failed: ${e.code}');
    return AndroidSystemRestrictions.unknown;
  } on MissingPluginException {
    debugPrint('[BackgroundLocation] systemRestrictions: no native handler');
    return AndroidSystemRestrictions.unknown;
  }
  if (raw is! Map) return AndroidSystemRestrictions.unknown;
  final reason = _exitReason(raw['lastExitReason']);
  final age = raw['lastExitAgeSecs'];
  return AndroidSystemRestrictions(
    backgroundRestricted: _flag(raw['backgroundRestricted']),
    lastExitReason: reason,
    lastExitAge:
        age is int &&
            age >= 0 &&
            reason != AndroidExitReason.none &&
            reason != AndroidExitReason.unknown
        ? Duration(seconds: age)
        : null,
    forceStopped: _flag(raw['forceStopped']),
  );
}

AndroidSystemFlag _flag(Object? value) => switch (value) {
  true => AndroidSystemFlag.yes,
  false => AndroidSystemFlag.no,
  null => AndroidSystemFlag.notApplicable,
  _ => AndroidSystemFlag.unknown,
};

AndroidExitReason _exitReason(Object? token) => switch (token) {
  null => AndroidExitReason.none,
  'low-memory' => AndroidExitReason.lowMemory,
  'user-stopped' => AndroidExitReason.userStopped,
  'user-requested' => AndroidExitReason.userRequested,
  'crash' => AndroidExitReason.crash,
  'anr' => AndroidExitReason.anr,
  'signaled' => AndroidExitReason.signaled,
  'excessive-resource-usage' => AndroidExitReason.excessiveResourceUsage,
  'permission-change' => AndroidExitReason.permissionChange,
  'package-updated' => AndroidExitReason.packageUpdated,
  'freezer' => AndroidExitReason.freezer,
  'exit-self' => AndroidExitReason.exitSelf,
  'other' => AndroidExitReason.other,
  _ => AndroidExitReason.unknown,
};

/// The platform's system-restrictions read; off Android, nothing applies.
final androidSystemRestrictionsReadProvider =
    Provider<AndroidSystemRestrictionsReadFn>(
      (ref) => ref.watch(platformIsAndroidProvider)
          ? readAndroidSystemRestrictions
          : () async => AndroidSystemRestrictions.notApplicable,
    );

/// The current system-restrictions reading. Invalidated on every return to
/// the foreground by the screens that show it: a restriction changed in
/// system settings does not restart the process.
final androidSystemRestrictionsProvider =
    FutureProvider<AndroidSystemRestrictions>(
      (ref) => ref.watch(androidSystemRestrictionsReadProvider)(),
    );
