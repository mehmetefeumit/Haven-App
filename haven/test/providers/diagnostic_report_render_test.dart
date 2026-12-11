/// The diagnostic report's text is built from a closed vocabulary
/// (`diagnostic_report_vocabulary.dart`, written out by hand).
///
/// Users paste this text into public issue trackers, so it is held to the log
/// anonymity rule (Security Rule 15): only those tokens, no numeral outside
/// the header and version lines, every value with its own fixed token.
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

import '../helpers/diagnostic_report_vocabulary.dart';

DiagnosticReport report({
  DiagnosticPlatform platform = DiagnosticPlatform.android,
  bool liveSync = true,
  SyncConnectionPhase connection = SyncConnectionPhase.connected,
  ClockSkewSignal clock = ClockSkewSignal.none,
  LocationAccessStatus locationAccess = LocationAccessStatus.available,
  LocationPermissionTier locationPermission = LocationPermissionTier.always,
  bool backgroundSharing = true,
  DisclosureState backgroundDisclosure = DisclosureState.current,
  BatteryOptimization batteryOptimization = BatteryOptimization.notApplied,
  OwnReachability reachability = OwnReachability.ready,
  IosBackgroundLaunches? iosBackground,
  AndroidSystemState? androidSystem,
  CountBucket? circles = CountBucket.aFew,
  CountBucket? invitations = CountBucket.none,
  Map<CircleRecoveryCause, CountBucket> circleCauses = const {},
  CountBucket circlesWithoutCause = CountBucket.aFew,
  CountBucket circlesUnread = CountBucket.none,
  AgeBucket lastSendAcknowledged = AgeBucket.underFiveMinutes,
  AgeBucket lastPeerLocation = AgeBucket.underFiveMinutes,
  Map<RelayKind, OwnPublishHold> relayHolds = const {},
  Map<RelayKind, Map<KindPresence, CountBucket>> relayCells = const {},
  Map<InboxRead, CountBucket> inboxReads = const {},
}) => DiagnosticReport(
  platform: platform,
  liveSync: liveSync,
  connection: connection,
  clock: clock,
  locationAccess: locationAccess,
  locationPermission: locationPermission,
  backgroundSharing: backgroundSharing,
  backgroundDisclosure: backgroundDisclosure,
  batteryOptimization: batteryOptimization,
  reachability: reachability,
  iosBackground: iosBackground,
  androidSystem: androidSystem,
  circles: circles,
  invitations: invitations,
  circleCauses: circleCauses,
  circlesWithoutCause: circlesWithoutCause,
  circlesUnread: circlesUnread,
  lastSendAcknowledged: lastSendAcknowledged,
  lastPeerLocation: lastPeerLocation,
  relayHolds: relayHolds,
  relayCells: relayCells,
  inboxReads: inboxReads,
);

IosBackgroundLaunches ios({
  IosBackgroundRefresh backgroundRefresh = IosBackgroundRefresh.available,
  bool? lowPowerMode = false,
  AgeBucket? lastLocationStart = AgeBucket.underAnHour,
  AgeBucket? lastRefreshStart = AgeBucket.underADay,
  AgeBucket? lastProcessingStart = AgeBucket.never,
}) => IosBackgroundLaunches(
  backgroundRefresh: backgroundRefresh,
  lowPowerMode: lowPowerMode,
  lastLocationStart: lastLocationStart,
  lastRefreshStart: lastRefreshStart,
  lastProcessingStart: lastProcessingStart,
);

AndroidSystemState androidSystem({
  AndroidSystemFlag backgroundRestricted = AndroidSystemFlag.no,
  AndroidExitReason lastExit = AndroidExitReason.userStopped,
  AgeBucket? lastExitAge = AgeBucket.underAnHour,
  AndroidSystemFlag forceStopped = AndroidSystemFlag.no,
}) => AndroidSystemState(
  backgroundRestricted: backgroundRestricted,
  lastExit: lastExit,
  lastExitAge: lastExitAge,
  forceStopped: forceStopped,
);

/// The one line of [text] whose key is [key].
String valueOf(String text, String key) {
  final line = text.split('\n').singleWhere((l) => l.startsWith('$key: '));
  return line.substring(key.length + 2);
}

void main() {
  group('every renderable value has a fixed token', () {
    test('counts', () {
      for (final bucket in CountBucket.values) {
        final text = report(circles: bucket).render();
        expect(valueOf(text, 'circles'), tokenFor(diagCounts, bucket));
      }
      expect(valueOf(report(circles: null).render(), 'circles'), 'unknown');
      expect(
        valueOf(report(invitations: null).render(), 'invitations'),
        'unknown',
      );
    });

    test('ages', () {
      for (final age in AgeBucket.values) {
        final text = report(
          lastSendAcknowledged: age,
          lastPeerLocation: age,
        ).render();
        expect(
          valueOf(text, 'last-send-acknowledged'),
          tokenFor(diagAges, age),
        );
        expect(valueOf(text, 'last-peer-location'), tokenFor(diagAges, age));
      }
    });

    test('device and engine state', () {
      for (final v in DiagnosticPlatform.values) {
        expect(
          valueOf(report(platform: v).render(), 'platform'),
          tokenFor(diagPlatforms, v),
        );
      }
      for (final v in SyncConnectionPhase.values) {
        expect(
          valueOf(report(connection: v).render(), 'connection'),
          tokenFor(diagConnections, v),
        );
      }
      for (final v in ClockSkewSignal.values) {
        expect(
          valueOf(report(clock: v).render(), 'clock'),
          tokenFor(diagClocks, v),
        );
      }
      for (final v in LocationAccessStatus.values) {
        expect(
          valueOf(report(locationAccess: v).render(), 'location-access'),
          tokenFor(diagAccess, v),
        );
      }
      for (final v in LocationPermissionTier.values) {
        expect(
          valueOf(
            report(locationPermission: v).render(),
            'location-permission',
          ),
          tokenFor(diagTiers, v),
        );
      }
      for (final v in DisclosureState.values) {
        expect(
          valueOf(
            report(backgroundDisclosure: v).render(),
            'background-disclosure',
          ),
          tokenFor(diagDisclosures, v),
        );
      }
      for (final v in BatteryOptimization.values) {
        expect(
          valueOf(
            report(batteryOptimization: v).render(),
            'battery-optimization',
          ),
          tokenFor(diagBatteries, v),
        );
      }
      for (final v in OwnReachability.values) {
        expect(
          valueOf(report(reachability: v).render(), 'reachability'),
          tokenFor(diagReachabilities, v),
        );
      }
      for (final on in [true, false]) {
        final text = report(liveSync: on, backgroundSharing: on).render();
        expect(valueOf(text, 'live-sync'), on ? 'on' : 'off');
        expect(valueOf(text, 'background-sharing'), on ? 'on' : 'off');
      }
    });

    test('iOS background launches', () {
      for (final v in IosBackgroundRefresh.values) {
        expect(
          valueOf(
            report(iosBackground: ios(backgroundRefresh: v)).render(),
            'background-refresh',
          ),
          tokenFor(diagBackgroundRefresh, v),
        );
      }
      for (final (v, token) in [
        (true, 'on'),
        (false, 'off'),
        (null, 'unknown'),
      ]) {
        expect(
          valueOf(
            report(iosBackground: ios(lowPowerMode: v)).render(),
            'low-power-mode',
          ),
          token,
        );
      }
      // A start record native clears at opt-out: its absence is `none`.
      final starts = <AgeBucket?, String>{
        for (final age in AgeBucket.values)
          age: age == AgeBucket.never ? 'none' : tokenFor(diagAges, age),
        null: 'unknown',
      };
      for (final MapEntry(key: age, value: token) in starts.entries) {
        final text = report(
          iosBackground: ios(
            lastLocationStart: age,
            lastRefreshStart: age,
            lastProcessingStart: age,
          ),
        ).render();
        for (final kind in ['location', 'refresh', 'processing']) {
          expect(valueOf(text, 'background-start.$kind'), token);
        }
      }
    });

    test('Android system state', () {
      for (final v in AndroidSystemFlag.values) {
        final text = report(
          androidSystem: androidSystem(
            backgroundRestricted: v,
            forceStopped: v,
          ),
        ).render();
        expect(
          valueOf(text, 'background-restricted'),
          tokenFor(diagAndroidFlags, v),
        );
        expect(valueOf(text, 'force-stopped'), tokenFor(diagAndroidFlags, v));
      }
      for (final v in AndroidExitReason.values) {
        expect(
          valueOf(
            report(androidSystem: androidSystem(lastExit: v)).render(),
            'last-exit',
          ),
          tokenFor(diagExitReasons, v),
        );
      }
      for (final age in [...AgeBucket.values, null]) {
        expect(
          valueOf(
            report(androidSystem: androidSystem(lastExitAge: age)).render(),
            'last-exit-age',
          ),
          switch (age) {
            null => 'unknown',
            AgeBucket.never => 'none',
            final age => tokenFor(diagAges, age),
          },
        );
      }
    });

    test('every circle recovery cause', () {
      for (final cause in CircleRecoveryCause.values) {
        final text = report(circleCauses: {cause: CountBucket.one}).render();
        expect(
          valueOf(text, 'circles.cause.${tokenFor(diagCauses, cause)}'),
          'one',
        );
      }
    });

    test('every relay kind, presence, hold and inbox read', () {
      for (final kind in RelayKind.values) {
        for (final presence in KindPresence.values) {
          final text = report(
            relayCells: {
              kind: {presence: CountBucket.many},
            },
          ).render();
          expect(
            valueOf(
              text,
              'relays.${tokenFor(diagKinds, kind)}.'
              '${tokenFor(diagPresences, presence)}',
            ),
            'many',
          );
        }
        for (final hold in OwnPublishHold.values) {
          final text = report(relayHolds: {kind: hold}).render();
          expect(
            valueOf(text, 'relays.${tokenFor(diagKinds, kind)}.hold'),
            tokenFor(diagHolds, hold),
          );
        }
      }
      for (final read in InboxRead.values) {
        final text = report(inboxReads: {read: CountBucket.aFew}).render();
        expect(
          valueOf(text, 'relays.inbox-read.${tokenFor(diagInboxReads, read)}'),
          'a-few',
        );
      }
    });
  });

  test('a fully populated report is closed vocabulary only', () {
    final text = report(
      // Both platforms' sections at once, which no device assembles, so
      // every line is counted.
      iosBackground: ios(),
      androidSystem: androidSystem(),
      circleCauses: {
        for (final cause in CircleRecoveryCause.values) cause: CountBucket.many,
      },
      circlesUnread: CountBucket.one,
      relayHolds: {
        for (final kind in RelayKind.values)
          kind: OwnPublishHold.awaitingResetAcknowledgement,
      },
      relayCells: {
        for (final kind in RelayKind.values)
          kind: {
            for (final presence in KindPresence.values)
              presence: CountBucket.aFew,
          },
      },
      inboxReads: {for (final read in InboxRead.values) read: CountBucket.one},
    ).render();

    expectClosedVocabulary(text);
    // The report's fixed fields: header and version, ten device and engine
    // lines, five iOS and four Android lines, the circle and invitation
    // totals, and the two ages.
    const fieldLines = 2 + 10 + 5 + 4 + 2 + 2;
    expect(
      text.split('\n'),
      hasLength(
        fieldLines +
            CircleRecoveryCause.values.length +
            2 + // circles.cause.none and circles.cause.unread
            RelayKind.values.length + // a hold per kind
            RelayKind.values.length * KindPresence.values.length +
            InboxRead.values.length,
      ),
      reason:
          'every counted value must have its line: one fewer is a value the '
          'renderer drops. A new report field needs its line counted in '
          'fieldLines here and its key in '
          'test/helpers/diagnostic_report_vocabulary.dart',
    );
  });

  test('each platform section renders only when assembled for it', () {
    const iosKeys = [
      'background-refresh',
      'low-power-mode',
      'background-start.',
    ];
    const androidKeys = ['background-restricted', 'last-exit', 'force-stopped'];
    final neither = report().render();
    final iosOnly = report(iosBackground: ios()).render();
    final androidOnly = report(androidSystem: androidSystem()).render();
    for (final key in [...iosKeys, ...androidKeys]) {
      expect(neither, isNot(contains('\n$key')), reason: key);
    }
    for (final key in iosKeys) {
      expect(iosOnly, contains('\n$key'), reason: key);
      expect(androidOnly, isNot(contains('\n$key')), reason: key);
    }
    for (final key in androidKeys) {
      expect(androidOnly, contains('\n$key'), reason: key);
      expect(iosOnly, isNot(contains('\n$key')), reason: key);
    }
  });

  test('a zero count is left out, so no line says how many are absent', () {
    final text = report(
      circleCauses: {CircleRecoveryCause.stalled: CountBucket.none},
      circlesWithoutCause: CountBucket.none,
      relayCells: {
        RelayKind.keyPackage: {KindPresence.current: CountBucket.none},
      },
      inboxReads: {InboxRead.served: CountBucket.none},
    ).render();
    expect(text, isNot(contains('circles.cause.')));
    expect(text, isNot(contains('relays.')));
  });

  test('causes render in the core order, whatever order they were added', () {
    final forward = report(
      circleCauses: {
        CircleRecoveryCause.disbanded: CountBucket.one,
        CircleRecoveryCause.storedInput: CountBucket.one,
      },
    ).render();
    final backward = report(
      circleCauses: {
        CircleRecoveryCause.storedInput: CountBucket.one,
        CircleRecoveryCause.disbanded: CountBucket.one,
      },
    ).render();
    expect(backward, forward);
    expect(
      forward.indexOf('circles.cause.disbanded'),
      lessThan(forward.indexOf('circles.cause.stored-input')),
    );
  });

  group('the version line', () {
    test('prints a release version or dev as given', () {
      for (final v in ['dev', '0.2.3', '0.2.3-beta.1', '1.0.0-rc.12']) {
        expect(valueOf(report().render(version: v), 'app-version'), v);
      }
    });

    test('prints anything else as unrecognized', () {
      for (final v in [
        '',
        'npub1qqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqq',
        '0.2.3 wss://relay.example.com',
        '0.2.3-beta.1\ncircles: many',
        '0.2.3+42',
        'Quiet Wanderer',
      ]) {
        final text = report().render(version: v);
        expect(valueOf(text, 'app-version'), 'unrecognized');
        expect(
          text.split('\n'),
          hasLength(report().render().split('\n').length),
        );
      }
    });
  });

  group('bucket boundaries', () {
    test('counts on both sides of each boundary', () {
      expect(countBucketOf(0), CountBucket.none);
      expect(countBucketOf(1), CountBucket.one);
      for (final n in [2, 3, 4]) {
        expect(countBucketOf(n), CountBucket.aFew, reason: '$n');
      }
      for (final n in [5, 6, 7, 13, 1000]) {
        expect(countBucketOf(n), CountBucket.many, reason: '$n');
      }
    });

    test('ages on both sides of each boundary', () {
      final now = DateTime.utc(2031, 7, 13, 9, 26, 53);
      AgeBucket ago(Duration d) => ageBucketOf(now.subtract(d), now);
      const ms = Duration(milliseconds: 1);

      expect(ageBucketOf(null, now), AgeBucket.never);
      expect(ago(-ms), AgeBucket.aheadOfClock);
      expect(ago(-const Duration(days: 3)), AgeBucket.aheadOfClock);
      expect(ago(Duration.zero), AgeBucket.underFiveMinutes);
      expect(ago(const Duration(minutes: 5) - ms), AgeBucket.underFiveMinutes);
      expect(ago(const Duration(minutes: 5)), AgeBucket.underAnHour);
      expect(ago(const Duration(hours: 1) - ms), AgeBucket.underAnHour);
      expect(ago(const Duration(hours: 1)), AgeBucket.underADay);
      expect(ago(const Duration(days: 1) - ms), AgeBucket.underADay);
      expect(ago(const Duration(days: 1)), AgeBucket.longer);
      expect(ago(const Duration(days: 400)), AgeBucket.longer);
    });
  });
}
