/// The diagnostic report a user creates on the Diagnostic report page and
/// chooses to share (owner-directed 2026-11-28).
///
/// Users paste it into public issue trackers, so it is held to the log
/// anonymity rule (Security Rules 8 and 15) by construction rather than by
/// filtering: every field is a closed enum, a flag or a bucket, the renderer
/// writes only fixed English tokens, and the one string it prints — the
/// compile-time version — passes only if it has a release tag's shape. No name,
/// key, id, relay address, coordinate, exact count or instant can reach the
/// text, because no field can hold one. Deliberately not localized: it is read
/// by maintainers.
///
/// Assembled only from typed reads the app already makes — no relay is asked,
/// nothing is sent or logged here, and the one write is the battery probe
/// caching the answer it read — and Haven sends the text nowhere: the user
/// reads it and copies it themselves.
library;

import 'package:flutter/foundation.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:haven/src/constants/app_version.dart';
import 'package:haven/src/models/own_relay_board.dart';
import 'package:haven/src/providers/background_location_provider.dart';
import 'package:haven/src/providers/clock_skew_provider.dart';
import 'package:haven/src/providers/live_sync_provider.dart';
import 'package:haven/src/providers/location_access_provider.dart';
import 'package:haven/src/providers/location_disclosure_provider.dart';
import 'package:haven/src/providers/location_provider.dart';
import 'package:haven/src/providers/own_reachability_provider.dart';
import 'package:haven/src/providers/relay_preferences_provider.dart';
import 'package:haven/src/providers/relay_status_provider.dart';
import 'package:haven/src/providers/service_providers.dart';
import 'package:haven/src/services/android_background_location.dart';
import 'package:haven/src/services/circle_service.dart';
import 'package:haven/src/services/clock_skew_detector.dart';
import 'package:haven/src/services/ios_background_session_service.dart';
import 'package:haven/src/services/ios_location_auth_service.dart';
import 'package:haven/src/services/relay_service.dart' show InboxRead;
import 'package:haven/src/utils/log_alias.dart' show magnitudeBucket;

/// A count, coarsened so the report never states an exact one.
enum CountBucket {
  /// Zero.
  none,

  /// One.
  one,

  /// Two to four.
  aFew,

  /// Five or more.
  many,
}

/// The [CountBucket] holding [count]: the log buckets ([magnitudeBucket],
/// which mirrors the core's), so a report and a log line agree.
CountBucket countBucketOf(int count) => switch (magnitudeBucket(count)) {
  '0' => CountBucket.none,
  '1' => CountBucket.one,
  '2-4' => CountBucket.aFew,
  _ => CountBucket.many,
};

/// How long ago something last happened, never the instant itself.
enum AgeBucket {
  /// It has not happened on this device.
  never,

  /// It is dated after the device clock's now.
  aheadOfClock,

  /// Less than five minutes ago.
  underFiveMinutes,

  /// Less than an hour ago.
  underAnHour,

  /// Less than a day ago.
  underADay,

  /// A day ago or longer.
  longer,
}

/// The [AgeBucket] of [at] read at [now].
AgeBucket ageBucketOf(DateTime? at, DateTime now) =>
    at == null ? AgeBucket.never : elapsedBucketOf(now.difference(at));

/// The [AgeBucket] of something that happened [age] ago.
AgeBucket elapsedBucketOf(Duration age) {
  if (age.isNegative) return AgeBucket.aheadOfClock;
  if (age < const Duration(minutes: 5)) return AgeBucket.underFiveMinutes;
  if (age < const Duration(hours: 1)) return AgeBucket.underAnHour;
  if (age < const Duration(days: 1)) return AgeBucket.underADay;
  return AgeBucket.longer;
}

/// The operating system family.
enum DiagnosticPlatform {
  /// Android.
  android,

  /// iOS.
  ios,

  /// Anything else (a test or desktop build).
  other,
}

/// Which location grant Haven holds.
enum LocationPermissionTier {
  /// Location at any time, background included.
  always,

  /// Location only while Haven is in use.
  whileUsing,

  /// No location grant.
  notGranted,

  /// Restricted by the device's owner (iOS parental controls or management).
  restricted,

  /// Never asked yet.
  notAsked,

  /// The platform did not answer.
  unknown,
}

/// Whether the current background-sharing disclosure is accepted.
enum DisclosureState {
  /// The current version is accepted.
  current,

  /// Not accepted, or an older version was.
  notCurrent,

  /// The stored answer could not be read.
  unknown,
}

/// Whether Android battery optimization applies to Haven, as Android last
/// answered: a probe that fails reads the answer it last recorded
/// (`BackgroundLocationManager.refreshBatteryOptimizationDenied`), and
/// not-applied when none was, so a failure is never told apart here.
enum BatteryOptimization {
  /// It applies.
  applied,

  /// Haven is exempt.
  notApplied,

  /// Not an Android device.
  notApplicable,
}

/// What decides, and what last caused, Haven's background starts on iOS.
///
/// Each age is `null` when unknown and [AgeBucket.never] when no start of
/// that kind is recorded, which renders `none`: the record is cleared when
/// background sharing is turned off, so it cannot say "never".
@immutable
class IosBackgroundLaunches {
  /// Creates the iOS section.
  const IosBackgroundLaunches({
    required this.backgroundRefresh,
    required this.lowPowerMode,
    required this.lastLocationStart,
    required this.lastRefreshStart,
    required this.lastProcessingStart,
  });

  /// The Background App Refresh setting.
  final IosBackgroundRefresh backgroundRefresh;

  /// Whether Low Power Mode is on; `null` when unknown.
  final bool? lowPowerMode;

  /// The last location launch.
  final AgeBucket? lastLocationStart;

  /// The last background app refresh task.
  final AgeBucket? lastRefreshStart;

  /// The last background processing task.
  final AgeBucket? lastProcessingStart;
}

/// Android's restrictions on Haven's background work and how its process
/// last ended.
@immutable
class AndroidSystemState {
  /// Creates the Android section.
  const AndroidSystemState({
    required this.backgroundRestricted,
    required this.lastExit,
    required this.lastExitAge,
    required this.forceStopped,
  });

  /// Whether Android restricts Haven's background work.
  final AndroidSystemFlag backgroundRestricted;

  /// Why Haven's process last ended.
  final AndroidExitReason lastExit;

  /// How long ago, `null` when unknown and [AgeBucket.never] when no exit is
  /// recorded.
  final AgeBucket? lastExitAge;

  /// Whether Haven was force-stopped before its last start.
  final AndroidSystemFlag forceStopped;
}

/// What the report says, all of it coarse and typed.
@immutable
class DiagnosticReport {
  /// Creates a report.
  const DiagnosticReport({
    required this.platform,
    required this.liveSync,
    required this.connection,
    required this.clock,
    required this.locationAccess,
    required this.locationPermission,
    required this.backgroundSharing,
    required this.backgroundDisclosure,
    required this.batteryOptimization,
    required this.reachability,
    required this.iosBackground,
    required this.androidSystem,
    required this.circles,
    required this.invitations,
    required this.circleCauses,
    required this.circlesWithoutCause,
    required this.circlesUnread,
    required this.lastSendAcknowledged,
    required this.lastPeerLocation,
    required this.relayHolds,
    required this.relayCells,
    required this.inboxReads,
  });

  /// The operating system family.
  final DiagnosticPlatform platform;

  /// Whether this build runs the live-sync engine.
  final bool liveSync;

  /// The live-sync engine's connection phase.
  final SyncConnectionPhase connection;

  /// Whether, and why, the device clock is under suspicion.
  final ClockSkewSignal clock;

  /// Whether Haven can read this device's location.
  final LocationAccessStatus locationAccess;

  /// Which location grant Haven holds.
  final LocationPermissionTier locationPermission;

  /// The background-sharing setting.
  final bool backgroundSharing;

  /// Whether the current background disclosure is accepted.
  final DisclosureState backgroundDisclosure;

  /// Whether Android battery optimization applies to Haven.
  final BatteryOptimization batteryOptimization;

  /// Whether others can invite this account.
  final OwnReachability reachability;

  /// iOS only: what decides, and what last caused, background starts.
  final IosBackgroundLaunches? iosBackground;

  /// Android only: background restrictions and the last process exit.
  final AndroidSystemState? androidSystem;

  /// The circles this device has joined; `null` when the list could not be
  /// read.
  final CountBucket? circles;

  /// The invitations waiting for an answer; `null` when the list could not
  /// be read.
  final CountBucket? invitations;

  /// How many joined circles the core holds for each cause.
  final Map<CircleRecoveryCause, CountBucket> circleCauses;

  /// How many joined circles nothing holds.
  final CountBucket circlesWithoutCause;

  /// How many joined circles' recovery read failed.
  final CountBucket circlesUnread;

  /// When a relay last acknowledged one of this device's locations, in any
  /// circle.
  final AgeBucket lastSendAcknowledged;

  /// When a peer's location last arrived, in any circle.
  final AgeBucket lastPeerLocation;

  /// Why Haven holds back each held kind.
  final Map<RelayKind, OwnPublishHold> relayHolds;

  /// Per expected kind, how many of the user's own and lookup relays report
  /// each presence.
  final Map<RelayKind, Map<KindPresence, CountBucket>> relayCells;

  /// How many inbox relays answered the last read of this account's
  /// invitations each way.
  final Map<InboxRead, CountBucket> inboxReads;

  /// The report's text: one `key: value` line per field, fixed English
  /// tokens only, and [version] only if it has a release tag's shape.
  String render({String version = havenVersion}) {
    final lines = <String>[
      'haven-diagnostic-report: format-1',
      'app-version: ${diagnosticVersionToken(version)}',
      'platform: ${_platform(platform)}',
      'live-sync: ${_onOff(liveSync)}',
      'connection: ${_connection(connection)}',
      'clock: ${_clock(clock)}',
      'location-access: ${_access(locationAccess)}',
      'location-permission: ${_tier(locationPermission)}',
      'background-sharing: ${_onOff(backgroundSharing)}',
      'background-disclosure: ${_disclosure(backgroundDisclosure)}',
      'battery-optimization: ${_battery(batteryOptimization)}',
      if (iosBackground case final ios?) ...[
        'background-refresh: ${_refresh(ios.backgroundRefresh)}',
        'low-power-mode: ${_onOffOrUnknown(ios.lowPowerMode)}',
        'background-start.location: ${_recorded(ios.lastLocationStart)}',
        'background-start.refresh: ${_recorded(ios.lastRefreshStart)}',
        'background-start.processing: ${_recorded(ios.lastProcessingStart)}',
      ],
      if (androidSystem case final android?) ...[
        'background-restricted: ${_flag(android.backgroundRestricted)}',
        'last-exit: ${_exit(android.lastExit)}',
        'last-exit-age: ${_recorded(android.lastExitAge)}',
        'force-stopped: ${_flag(android.forceStopped)}',
      ],
      'reachability: ${_reachability(reachability)}',
      'circles: ${_countOrUnknown(circles)}',
      'invitations: ${_countOrUnknown(invitations)}',
      // Enum order, never circle order: a per-circle list would reveal how
      // many there are and in what order they were read.
      for (final cause in CircleRecoveryCause.values)
        ?_counted('circles.cause.${_cause(cause)}', circleCauses[cause]),
      ?_counted('circles.cause.none', circlesWithoutCause),
      ?_counted('circles.cause.unread', circlesUnread),
      'last-send-acknowledged: ${_age(lastSendAcknowledged)}',
      'last-peer-location: ${_age(lastPeerLocation)}',
      for (final kind in RelayKind.values)
        if (relayHolds[kind] case final hold?)
          'relays.${_kind(kind)}.hold: ${_hold(hold)}',
      for (final kind in RelayKind.values)
        for (final presence in KindPresence.values)
          ?_counted(
            'relays.${_kind(kind)}.${_presence(presence)}',
            relayCells[kind]?[presence],
          ),
      for (final read in InboxRead.values)
        ?_counted('relays.inbox-read.${_inboxRead(read)}', inboxReads[read]),
    ];
    return lines.join('\n');
  }
}

/// [raw] if it has the shape of a release tag's version or is `dev`, else
/// `unrecognized`: the version is compiled in, but it is the one string the
/// report prints, so it is held to a shape that cannot carry anything else.
String diagnosticVersionToken(String raw) =>
    _versionShape.hasMatch(raw) ? raw : 'unrecognized';

final RegExp _versionShape = RegExp(
  r'^(dev|\d{1,4}\.\d{1,4}\.\d{1,4}(-(alpha|beta|rc)\.\d{1,4})?)$',
);

String? _counted(String key, CountBucket? bucket) =>
    bucket == null || bucket == CountBucket.none
    ? null
    : '$key: ${_count(bucket)}';

String _countOrUnknown(CountBucket? bucket) =>
    bucket == null ? 'unknown' : _count(bucket);

String _onOff(bool value) => value ? 'on' : 'off';

String _onOffOrUnknown(bool? value) =>
    value == null ? 'unknown' : _onOff(value);

/// An age whose record native clears, so its absence is `none`, not `never`.
String _recorded(AgeBucket? age) => switch (age) {
  null => 'unknown',
  AgeBucket.never => 'none',
  final age => _age(age),
};

String _refresh(IosBackgroundRefresh refresh) => switch (refresh) {
  IosBackgroundRefresh.available => 'available',
  IosBackgroundRefresh.denied => 'denied',
  IosBackgroundRefresh.restricted => 'restricted',
  IosBackgroundRefresh.unknown => 'unknown',
};

String _flag(AndroidSystemFlag flag) => switch (flag) {
  AndroidSystemFlag.yes => 'yes',
  AndroidSystemFlag.no => 'no',
  AndroidSystemFlag.notApplicable => 'n-a',
  AndroidSystemFlag.unknown => 'unknown',
};

String _exit(AndroidExitReason reason) => switch (reason) {
  AndroidExitReason.lowMemory => 'low-memory',
  AndroidExitReason.userStopped => 'user-stopped',
  AndroidExitReason.userRequested => 'user-requested',
  AndroidExitReason.crash => 'crash',
  AndroidExitReason.anr => 'anr',
  AndroidExitReason.signaled => 'signaled',
  AndroidExitReason.excessiveResourceUsage => 'excessive-resource-usage',
  AndroidExitReason.permissionChange => 'permission-change',
  AndroidExitReason.packageUpdated => 'package-updated',
  AndroidExitReason.freezer => 'freezer',
  AndroidExitReason.exitSelf => 'exit-self',
  AndroidExitReason.other => 'other',
  AndroidExitReason.none => 'none',
  AndroidExitReason.unknown => 'unknown',
};

String _count(CountBucket bucket) => switch (bucket) {
  CountBucket.none => 'none',
  CountBucket.one => 'one',
  CountBucket.aFew => 'a-few',
  CountBucket.many => 'many',
};

String _age(AgeBucket age) => switch (age) {
  AgeBucket.never => 'never',
  AgeBucket.aheadOfClock => 'ahead-of-clock',
  AgeBucket.underFiveMinutes => 'under-five-minutes',
  AgeBucket.underAnHour => 'under-an-hour',
  AgeBucket.underADay => 'under-a-day',
  AgeBucket.longer => 'a-day-or-longer',
};

String _platform(DiagnosticPlatform platform) => switch (platform) {
  DiagnosticPlatform.android => 'android',
  DiagnosticPlatform.ios => 'ios',
  DiagnosticPlatform.other => 'other',
};

String _connection(SyncConnectionPhase phase) => switch (phase) {
  SyncConnectionPhase.idle => 'idle',
  SyncConnectionPhase.connecting => 'connecting',
  SyncConnectionPhase.connected => 'connected',
  SyncConnectionPhase.disconnected => 'disconnected',
  SyncConnectionPhase.paused => 'paused',
};

String _clock(ClockSkewSignal signal) => switch (signal) {
  ClockSkewSignal.none => 'ok',
  ClockSkewSignal.relayRejectedTimestamp => 'relay-rejected-timestamp',
  ClockSkewSignal.peersAheadOfDevice => 'peers-ahead',
};

String _access(LocationAccessStatus status) => switch (status) {
  LocationAccessStatus.available => 'available',
  LocationAccessStatus.serviceDisabled => 'service-off',
  LocationAccessStatus.permissionDenied => 'permission-denied',
  LocationAccessStatus.permissionPermanentlyDenied =>
    'permission-permanently-denied',
  LocationAccessStatus.serviceDisabledAndPermissionDenied =>
    'service-off-and-permission-denied',
  LocationAccessStatus.unknown => 'unknown',
};

String _tier(LocationPermissionTier tier) => switch (tier) {
  LocationPermissionTier.always => 'always',
  LocationPermissionTier.whileUsing => 'while-using',
  LocationPermissionTier.notGranted => 'not-granted',
  LocationPermissionTier.restricted => 'restricted',
  LocationPermissionTier.notAsked => 'not-asked',
  LocationPermissionTier.unknown => 'unknown',
};

String _disclosure(DisclosureState state) => switch (state) {
  DisclosureState.current => 'current',
  DisclosureState.notCurrent => 'not-current',
  DisclosureState.unknown => 'unknown',
};

String _battery(BatteryOptimization state) => switch (state) {
  BatteryOptimization.applied => 'applied',
  BatteryOptimization.notApplied => 'not-applied',
  BatteryOptimization.notApplicable => 'not-applicable',
};

String _reachability(OwnReachability reachability) => switch (reachability) {
  OwnReachability.checking => 'checking',
  OwnReachability.ready => 'ready',
  OwnReachability.cantCheck => 'cant-check',
  OwnReachability.notReady => 'not-ready',
  OwnReachability.noRelaysConfigured => 'no-relays',
  OwnReachability.awaitingReset => 'awaiting-reset',
};

String _cause(CircleRecoveryCause cause) => switch (cause) {
  CircleRecoveryCause.disbanded => 'disbanded',
  CircleRecoveryCause.removed => 'removed',
  CircleRecoveryCause.unrecoverable => 'unrecoverable',
  CircleRecoveryCause.quarantined => 'quarantined',
  CircleRecoveryCause.routingCollision => 'routing-collision',
  CircleRecoveryCause.leaving => 'leaving',
  CircleRecoveryCause.stalled => 'stalled',
  CircleRecoveryCause.relaysRequireAuth => 'relays-require-auth',
  CircleRecoveryCause.removalUnmade => 'removal-unmade',
  CircleRecoveryCause.departureDue => 'departure-due',
  CircleRecoveryCause.awaitsForeground => 'awaits-foreground',
  CircleRecoveryCause.awaitingRelays => 'awaiting-relays',
  CircleRecoveryCause.acknowledged => 'acknowledged',
  CircleRecoveryCause.stagedWithoutRecord => 'staged-without-record',
  CircleRecoveryCause.storedInput => 'stored-input',
};

String _kind(RelayKind kind) => switch (kind) {
  RelayKind.keyPackage => 'key-package',
  RelayKind.relayList => 'relay-list',
  RelayKind.inboxRelayList => 'inbox-list',
};

String _presence(KindPresence presence) => switch (presence) {
  KindPresence.notChecked => 'not-checked',
  KindPresence.checking => 'checking',
  KindPresence.publishing => 'publishing',
  KindPresence.current => 'current',
  KindPresence.missing => 'missing',
  KindPresence.outdated => 'outdated',
  KindPresence.refused => 'refused',
  KindPresence.unconfirmed => 'unconfirmed',
  KindPresence.noAnswer => 'no-answer',
  KindPresence.held => 'held',
};

String _hold(OwnPublishHold hold) => switch (hold) {
  OwnPublishHold.awaitingResetAcknowledgement => 'awaiting-reset',
  OwnPublishHold.noRelaysConfigured => 'no-relays',
  OwnPublishHold.publishingSuppressed => 'suppressed',
};

String _inboxRead(InboxRead read) => switch (read) {
  InboxRead.served => 'served',
  InboxRead.refused => 'refused',
  InboxRead.incomplete => 'incomplete',
  InboxRead.unreached => 'unreached',
};

/// Injectable clock for the report's ages.
final diagnosticReportClockProvider = Provider<DateTime Function()>(
  (_) => DateTime.now,
);

/// The report as of the moment the page opened: a snapshot, so the text the
/// user reads is the text Copy puts on the clipboard. A read that fails is
/// reported as unknown. The assembler logs nothing; a failed read may log its
/// error's type from inside the service it calls.
final AutoDisposeFutureProvider<DiagnosticReport> diagnosticReportProvider =
    FutureProvider.autoDispose(_assemble);

Future<DiagnosticReport> _assemble(Ref ref) async {
  final android = ref.read(platformIsAndroidProvider);
  final ios = ref.read(isIOSProvider);
  final now = ref.read(diagnosticReportClockProvider)();
  final connection = ref.read(syncStatusProvider).phase;
  final clock = ref.read(clockSkewProvider).signal;
  final access = ref.read(locationAccessProvider);
  final reachability = ref.read(ownReachabilityProvider).status;
  final circleService = ref.read(circleServiceProvider);
  final health = ref.read(circleHealthServiceProvider);

  // Refreshed, never read from cache: these providers keep their first answer
  // for the life of the process, and a grant changed in system settings does
  // not restart it. Each is a status read with no prompt and no location
  // session — Android's `status` channel call and PowerManager's exemption
  // query, iOS's `authorizationStatus` — so a report changes nothing.
  final permission = android
      ? _androidTier(
          await _orNull(ref.refresh(backgroundLocationStatusProvider.future)),
        )
      : ios
      ? _iosTier(
          await _orNull(ref.refresh(iosLocationPermissionProvider.future)),
        )
      : LocationPermissionTier.unknown;
  // Never fails: a failed probe answers from the recorded flag.
  final battery = android
      ? switch (await ref.refresh(batteryOptimizationDeniedProvider.future)) {
          true => BatteryOptimization.applied,
          false => BatteryOptimization.notApplied,
        }
      : BatteryOptimization.notApplicable;
  // Read afresh like the permissions above, and only on their own platform.
  // The readers never throw: a failure reads as unknown.
  final iosBackground = ios ? await _iosBackground(ref) : null;
  final androidSystem = android
      ? _androidSystem(await ref.read(androidSystemRestrictionsReadProvider)())
      : null;
  // Refreshed too: not every path that records an acceptance invalidates it.
  final disclosure = switch (await _orNull(
    ref.refresh(backgroundDisclosureCurrentProvider.future),
  )) {
    true => DisclosureState.current,
    false => DisclosureState.notCurrent,
    null => DisclosureState.unknown,
  };
  // Until loaded, the setting can read its initial `false`, not the user's
  // answer.
  await _orNull(ref.read(backgroundSharingLoadedProvider.future));
  final backgroundSharing = ref.read(backgroundSharingProvider);

  // Read from the service, not `circlesProvider`: that provider caches its
  // answer, a failed one included, and the report is of the store as it
  // reads now.
  final circles = await _orNull(circleService.getVisibleCircles());
  final joined = [
    ...?circles?.where((c) => c.membershipStatus == MembershipStatus.accepted),
  ];
  final causes = <CircleRecoveryCause, int>{};
  var withoutCause = 0;
  var unread = 0;
  DateTime? lastAcked;
  DateTime? lastPeer;
  DateTime? latest(DateTime? a, DateTime? b) =>
      a == null || (b != null && b.isAfter(a)) ? b : a;
  for (final circle in joined) {
    try {
      final cause = await circleService.circleRecovery(circle);
      if (cause == null) {
        withoutCause++;
      } else {
        causes[cause] = (causes[cause] ?? 0) + 1;
      }
    } on Object catch (_) {
      // The service already logged the failure's type; the report only
      // counts it.
      unread++;
    }
    try {
      final stamps = await health.read(nostrGroupId: circle.nostrGroupId);
      lastAcked = latest(lastAcked, stamps.lastPublishAckedAt);
      lastPeer = latest(lastPeer, stamps.lastPeerEventAt);
    } on Object catch (_) {
      // A health read that fails proves nothing about delivery.
    }
  }

  // The relay rows are joined to the user's lists, so those must have loaded
  // before the board is read.
  await _orNull(ref.read(inboxRelaysProvider.future));
  await _orNull(ref.read(keyPackageRelaysProvider.future));
  final relays = ref.read(relayStatusProvider);
  final cells = <RelayKind, Map<KindPresence, int>>{};
  final reads = <InboxRead, int>{};
  for (final row in relays.relays) {
    for (final kind in RelayKind.values) {
      if (row.of(kind) case final presence?) {
        final tally = cells[kind] ??= {};
        tally[presence] = (tally[presence] ?? 0) + 1;
      }
    }
    if (row.inboxRead case final read?) reads[read] = (reads[read] ?? 0) + 1;
  }

  return DiagnosticReport(
    platform: android
        ? DiagnosticPlatform.android
        : ios
        ? DiagnosticPlatform.ios
        : DiagnosticPlatform.other,
    liveSync: liveSyncEnabled,
    connection: connection,
    clock: clock,
    locationAccess: access,
    locationPermission: permission,
    backgroundSharing: backgroundSharing,
    backgroundDisclosure: disclosure,
    batteryOptimization: battery,
    reachability: reachability,
    iosBackground: iosBackground,
    androidSystem: androidSystem,
    circles: circles == null ? null : countBucketOf(joined.length),
    invitations: circles == null
        ? null
        : countBucketOf(
            circles
                .where((c) => c.membershipStatus == MembershipStatus.pending)
                .length,
          ),
    circleCauses: causes.map((k, v) => MapEntry(k, countBucketOf(v))),
    circlesWithoutCause: countBucketOf(withoutCause),
    circlesUnread: countBucketOf(unread),
    lastSendAcknowledged: ageBucketOf(lastAcked, now),
    lastPeerLocation: ageBucketOf(lastPeer, now),
    relayHolds: relays.holds,
    relayCells: cells.map(
      (kind, tally) =>
          MapEntry(kind, tally.map((k, v) => MapEntry(k, countBucketOf(v)))),
    ),
    inboxReads: reads.map((k, v) => MapEntry(k, countBucketOf(v))),
  );
}

/// [future]'s value, or `null` when it fails.
Future<T?> _orNull<T>(Future<T> future) async {
  try {
    return await future;
  } on Object catch (_) {
    return null;
  }
}

Future<IosBackgroundLaunches> _iosBackground(Ref ref) async {
  final reader = ref.read(iosBackgroundLaunchReaderProvider);
  final policy = await reader.devicePolicy();
  final starts = await reader.backgroundStarts();
  AgeBucket? started(Duration? age) => starts == null
      ? null
      : age == null
      ? AgeBucket.never
      : elapsedBucketOf(age);
  return IosBackgroundLaunches(
    backgroundRefresh: policy.backgroundRefresh,
    lowPowerMode: policy.lowPowerMode,
    lastLocationStart: started(starts?.location),
    lastRefreshStart: started(starts?.refresh),
    lastProcessingStart: started(starts?.processing),
  );
}

AndroidSystemState _androidSystem(AndroidSystemRestrictions read) =>
    AndroidSystemState(
      backgroundRestricted: read.backgroundRestricted,
      lastExit: read.lastExitReason,
      lastExitAge: switch (read.lastExitReason) {
        AndroidExitReason.unknown => null,
        AndroidExitReason.none => AgeBucket.never,
        _ => switch (read.lastExitAge) {
          final age? => elapsedBucketOf(age),
          null => null,
        },
      },
      forceStopped: read.forceStopped,
    );

LocationPermissionTier _androidTier(BackgroundLocationStatus? status) {
  if (status == null ||
      identical(status, BackgroundLocationStatus.failClosed)) {
    return LocationPermissionTier.unknown;
  }
  if (!status.foregroundGranted) return LocationPermissionTier.notGranted;
  return status.missing
      ? LocationPermissionTier.whileUsing
      : LocationPermissionTier.always;
}

LocationPermissionTier _iosTier(IosAuthStatus? status) => switch (status) {
  IosAuthStatus.always => LocationPermissionTier.always,
  IosAuthStatus.whenInUse => LocationPermissionTier.whileUsing,
  IosAuthStatus.denied => LocationPermissionTier.notGranted,
  IosAuthStatus.restricted => LocationPermissionTier.restricted,
  IosAuthStatus.notDetermined => LocationPermissionTier.notAsked,
  IosAuthStatus.unknown || null => LocationPermissionTier.unknown,
};
