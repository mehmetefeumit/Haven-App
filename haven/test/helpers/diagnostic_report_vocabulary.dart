/// The diagnostic report's closed vocabulary, written out by hand.
///
/// Not derived from the renderer: a token the renderer starts printing, or an
/// enum value it gains, has to be added here on purpose, where review sees it.
library;

import 'package:flutter_test/flutter_test.dart';
import 'package:haven/src/models/own_relay_board.dart';
import 'package:haven/src/providers/diagnostic_report_provider.dart';
import 'package:haven/src/providers/live_sync_provider.dart';
import 'package:haven/src/providers/location_access_provider.dart';
import 'package:haven/src/providers/own_reachability_provider.dart';
import 'package:haven/src/providers/relay_status_provider.dart';
import 'package:haven/src/services/android_background_location.dart';
import 'package:haven/src/services/circle_service.dart';
import 'package:haven/src/services/clock_skew_detector.dart';
import 'package:haven/src/services/ios_background_session_service.dart';
import 'package:haven/src/services/relay_service.dart' show InboxRead;

/// Per enum, the token each value renders as.
const Map<CountBucket, String> diagCounts = {
  CountBucket.none: 'none',
  CountBucket.one: 'one',
  CountBucket.aFew: 'a-few',
  CountBucket.many: 'many',
};
const Map<AgeBucket, String> diagAges = {
  AgeBucket.never: 'never',
  AgeBucket.aheadOfClock: 'ahead-of-clock',
  AgeBucket.underFiveMinutes: 'under-five-minutes',
  AgeBucket.underAnHour: 'under-an-hour',
  AgeBucket.underADay: 'under-a-day',
  AgeBucket.longer: 'a-day-or-longer',
};
const Map<DiagnosticPlatform, String> diagPlatforms = {
  DiagnosticPlatform.android: 'android',
  DiagnosticPlatform.ios: 'ios',
  DiagnosticPlatform.other: 'other',
};
const Map<SyncConnectionPhase, String> diagConnections = {
  SyncConnectionPhase.idle: 'idle',
  SyncConnectionPhase.connecting: 'connecting',
  SyncConnectionPhase.connected: 'connected',
  SyncConnectionPhase.disconnected: 'disconnected',
  SyncConnectionPhase.paused: 'paused',
};
const Map<ClockSkewSignal, String> diagClocks = {
  ClockSkewSignal.none: 'ok',
  ClockSkewSignal.relayRejectedTimestamp: 'relay-rejected-timestamp',
  ClockSkewSignal.peersAheadOfDevice: 'peers-ahead',
};
const Map<LocationAccessStatus, String> diagAccess = {
  LocationAccessStatus.available: 'available',
  LocationAccessStatus.serviceDisabled: 'service-off',
  LocationAccessStatus.permissionDenied: 'permission-denied',
  LocationAccessStatus.permissionPermanentlyDenied:
      'permission-permanently-denied',
  LocationAccessStatus.serviceDisabledAndPermissionDenied:
      'service-off-and-permission-denied',
  LocationAccessStatus.unknown: 'unknown',
};
const Map<LocationPermissionTier, String> diagTiers = {
  LocationPermissionTier.always: 'always',
  LocationPermissionTier.whileUsing: 'while-using',
  LocationPermissionTier.notGranted: 'not-granted',
  LocationPermissionTier.restricted: 'restricted',
  LocationPermissionTier.notAsked: 'not-asked',
  LocationPermissionTier.unknown: 'unknown',
};
const Map<DisclosureState, String> diagDisclosures = {
  DisclosureState.current: 'current',
  DisclosureState.notCurrent: 'not-current',
  DisclosureState.unknown: 'unknown',
};
const Map<BatteryOptimization, String> diagBatteries = {
  BatteryOptimization.applied: 'applied',
  BatteryOptimization.notApplied: 'not-applied',
  BatteryOptimization.notApplicable: 'not-applicable',
};
const Map<IosBackgroundRefresh, String> diagBackgroundRefresh = {
  IosBackgroundRefresh.available: 'available',
  IosBackgroundRefresh.denied: 'denied',
  IosBackgroundRefresh.restricted: 'restricted',
  IosBackgroundRefresh.unknown: 'unknown',
};
const Map<AndroidSystemFlag, String> diagAndroidFlags = {
  AndroidSystemFlag.yes: 'yes',
  AndroidSystemFlag.no: 'no',
  AndroidSystemFlag.notApplicable: 'n-a',
  AndroidSystemFlag.unknown: 'unknown',
};
const Map<AndroidExitReason, String> diagExitReasons = {
  AndroidExitReason.lowMemory: 'low-memory',
  AndroidExitReason.userStopped: 'user-stopped',
  AndroidExitReason.userRequested: 'user-requested',
  AndroidExitReason.crash: 'crash',
  AndroidExitReason.anr: 'anr',
  AndroidExitReason.signaled: 'signaled',
  AndroidExitReason.excessiveResourceUsage: 'excessive-resource-usage',
  AndroidExitReason.permissionChange: 'permission-change',
  AndroidExitReason.packageUpdated: 'package-updated',
  AndroidExitReason.freezer: 'freezer',
  AndroidExitReason.exitSelf: 'exit-self',
  AndroidExitReason.other: 'other',
  AndroidExitReason.none: 'none',
  AndroidExitReason.unknown: 'unknown',
};
const Map<OwnReachability, String> diagReachabilities = {
  OwnReachability.checking: 'checking',
  OwnReachability.ready: 'ready',
  OwnReachability.cantCheck: 'cant-check',
  OwnReachability.notReady: 'not-ready',
  OwnReachability.noRelaysConfigured: 'no-relays',
  OwnReachability.awaitingReset: 'awaiting-reset',
};
const Map<CircleRecoveryCause, String> diagCauses = {
  CircleRecoveryCause.disbanded: 'disbanded',
  CircleRecoveryCause.removed: 'removed',
  CircleRecoveryCause.unrecoverable: 'unrecoverable',
  CircleRecoveryCause.quarantined: 'quarantined',
  CircleRecoveryCause.routingCollision: 'routing-collision',
  CircleRecoveryCause.leaving: 'leaving',
  CircleRecoveryCause.stalled: 'stalled',
  CircleRecoveryCause.relaysRequireAuth: 'relays-require-auth',
  CircleRecoveryCause.removalUnmade: 'removal-unmade',
  CircleRecoveryCause.departureDue: 'departure-due',
  CircleRecoveryCause.awaitsForeground: 'awaits-foreground',
  CircleRecoveryCause.awaitingRelays: 'awaiting-relays',
  CircleRecoveryCause.acknowledged: 'acknowledged',
  CircleRecoveryCause.stagedWithoutRecord: 'staged-without-record',
  CircleRecoveryCause.storedInput: 'stored-input',
};
const Map<RelayKind, String> diagKinds = {
  RelayKind.keyPackage: 'key-package',
  RelayKind.relayList: 'relay-list',
  RelayKind.inboxRelayList: 'inbox-list',
};
const Map<KindPresence, String> diagPresences = {
  KindPresence.notChecked: 'not-checked',
  KindPresence.checking: 'checking',
  KindPresence.publishing: 'publishing',
  KindPresence.current: 'current',
  KindPresence.missing: 'missing',
  KindPresence.outdated: 'outdated',
  KindPresence.refused: 'refused',
  KindPresence.unconfirmed: 'unconfirmed',
  KindPresence.noAnswer: 'no-answer',
  KindPresence.held: 'held',
};
const Map<OwnPublishHold, String> diagHolds = {
  OwnPublishHold.awaitingResetAcknowledgement: 'awaiting-reset',
  OwnPublishHold.noRelaysConfigured: 'no-relays',
  OwnPublishHold.publishingSuppressed: 'suppressed',
};
const Map<InboxRead, String> diagInboxReads = {
  InboxRead.served: 'served',
  InboxRead.refused: 'refused',
  InboxRead.incomplete: 'incomplete',
  InboxRead.unreached: 'unreached',
};

/// The words that make up keys, besides the value tokens.
const Set<String> diagKeyWords = {
  'app-version',
  'platform',
  'live-sync',
  'on',
  'off',
  'connection',
  'clock',
  'location-access',
  'location-permission',
  'background-sharing',
  'background-disclosure',
  'battery-optimization',
  'background-refresh',
  'low-power-mode',
  'background-start',
  'location',
  'refresh',
  'processing',
  'background-restricted',
  'last-exit',
  'last-exit-age',
  'force-stopped',
  'reachability',
  'circles',
  'invitations',
  'cause',
  'unread',
  'last-send-acknowledged',
  'last-peer-location',
  'relays',
  'hold',
  'inbox-read',
};

/// The report's first line.
const diagHeader = 'haven-diagnostic-report: format-1';

/// Every token the report may contain outside its header and version lines.
final Set<String> diagnosticVocabulary = {
  ...diagKeyWords,
  for (final tokens in <Map<Object, String>>[
    diagCounts,
    diagAges,
    diagPlatforms,
    diagConnections,
    diagClocks,
    diagAccess,
    diagTiers,
    diagDisclosures,
    diagBatteries,
    diagBackgroundRefresh,
    diagAndroidFlags,
    diagExitReasons,
    diagReachabilities,
    diagCauses,
    diagKinds,
    diagPresences,
    diagHolds,
    diagInboxReads,
  ])
    ...tokens.values,
};

const _here = 'test/helpers/diagnostic_report_vocabulary.dart';

/// Fails with the value's name when the vocabulary has no token for
/// it: a value added to an enum must be given one here.
String tokenFor<E extends Enum>(Map<E, String> tokens, E value) {
  final token = tokens[value];
  if (token == null) {
    fail(
      'no token declared for $E.${value.name}: add '
      "`$E.${value.name}: '<token>'` to its map in $_here, the token being "
      'the fixed English word the renderer prints for it',
    );
  }
  return token;
}

/// Asserts [text] is the header, a version line, and lines made only of
/// [diagnosticVocabulary] tokens, with no digit anywhere else.
void expectClosedVocabulary(String text, {String version = 'dev'}) {
  final lines = text.split('\n');
  expect(lines.first, diagHeader);
  expect(lines[1], 'app-version: $version');
  for (final line in lines.skip(2)) {
    expect(
      line,
      isNot(matches(RegExp(r'\d'))),
      reason: 'the report prints no number outside its header and version',
    );
    expect(
      line,
      matches(RegExp(r'^[a-z.-]+: [a-z-]+$')),
      reason: 'every line is `key: value` in lower-case hyphenated words',
    );
    for (final token in line.split(RegExp('[.: ]+'))) {
      expect(
        diagnosticVocabulary.contains(token),
        isTrue,
        reason:
            '"$token" in "$line" is not in the closed vocabulary. If the '
            'renderer prints it on purpose, declare it in $_here: a value '
            "in its enum's token map, a key word in diagKeyWords",
      );
    }
  }
}
