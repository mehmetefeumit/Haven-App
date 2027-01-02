/// The diagnostic report as the app assembles it: every input that can carry
/// an identifier is planted with one, and none reaches the text.
///
/// Users paste this report into public issue trackers, so it is held to the
/// log anonymity rule (Security Rule 15) exactly as a log line is: no name,
/// key, id, relay address, coordinate, exact count, instant or error text.
library;

import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:haven/src/constants/location.dart';
import 'package:haven/src/models/own_relay_board.dart';
import 'package:haven/src/providers/background_location_provider.dart';
import 'package:haven/src/providers/circles_provider.dart';
import 'package:haven/src/providers/clock_skew_provider.dart';
import 'package:haven/src/providers/diagnostic_report_provider.dart';
import 'package:haven/src/providers/live_sync_provider.dart';
import 'package:haven/src/providers/location_access_provider.dart';
import 'package:haven/src/providers/location_disclosure_provider.dart';
import 'package:haven/src/providers/location_provider.dart';
import 'package:haven/src/providers/own_reachability_provider.dart';
import 'package:haven/src/providers/relay_preferences_provider.dart';
import 'package:haven/src/providers/service_providers.dart';
import 'package:haven/src/rust/api.dart'
    show DeviceClockComplaintFfi, FfiSyncStatusReason;
import 'package:haven/src/services/android_background_location.dart';
import 'package:haven/src/services/circle_health_service.dart';
import 'package:haven/src/services/circle_service.dart';
import 'package:haven/src/services/clock_skew_detector.dart';
import 'package:haven/src/services/ios_background_session_service.dart';
import 'package:haven/src/services/ios_location_auth_service.dart';
import 'package:haven/src/services/relay_preferences_service.dart';
import 'package:haven/src/services/relay_service.dart'
    show InboxRead, KeyPackageMaintenanceHealthy;
import 'package:shared_preferences/shared_preferences.dart';

import '../helpers/diagnostic_report_vocabulary.dart';
import '../helpers/fake_board_source.dart';
import '../helpers/log_capture.dart';
import '../mocks/mock_circle_service.dart';
import '../mocks/mock_relay_preferences_service.dart';
import '../mocks/mock_relay_service.dart';

const _circleName = 'CANARY-CIRCLE Grandma House 52.5200,13.4050 u33dc0';
const _petname = 'CANARY-PETNAME Auntie Zed';
const _pubkey =
    'ab12cd34ef56ab12cd34ef56ab12cd34ef56ab12cd34ef56ab12cd34ef56ab12';
const _npub = 'npub1canaryqqzzyyxxwwvvuuttssrrqqppoonnmmllkkjjhhggffeeddcc';
const _optionLabel = 'CANARY-OPTION Allow all the time';
const _errorText =
    'CANARY-ERROR wss://canary-error.example.org group deadbeefcafef00d';

/// 13 relays: five inbox, five KeyPackage, three lookup.
final List<String> _inbox = [
  for (var i = 0; i < 5; i++) 'wss://canary-inbox-$i.example.net',
];
final List<String> _keyPackage = [
  for (var i = 0; i < 5; i++) 'wss://canary-kp-$i.example.net',
];
final List<String> _lookup = [
  for (var i = 0; i < 3; i++) 'wss://canary-look-$i.example.net',
];

final _now = DateTime.utc(2031, 7, 13, 9, 26, 53);

/// A group id whose hex is a recognisable canary.
List<int> _id(int n) => [0xde, 0xad, 0xbe, 0xef, 0xca, 0xfe, n, n, n, n];

String _hex(List<int> bytes) =>
    bytes.map((b) => b.toRadixString(16).padLeft(2, '0')).join();

Circle _circle(int n, MembershipStatus status) => Circle(
  mlsGroupId: _id(n),
  nostrGroupId: _id(0x80 + n),
  displayName: '$_circleName $n',
  circleType: CircleType.locationSharing,
  relays: [..._inbox, 'wss://canary-circle-relay-$n.example.net'],
  membershipStatus: status,
  members: const [
    CircleMember(
      pubkey: _pubkey,
      npub: _npub,
      isAdmin: true,
      displayName: _petname,
    ),
  ],
  createdAt: DateTime.utc(2030, 1, 2, 3, 4, 5),
  updatedAt: DateTime.utc(2030, 1, 2, 3, 4, 5),
);

/// Answers a different recovery read per circle; an [Exception] is thrown.
class _PerCircleRecovery extends MockCircleService {
  _PerCircleRecovery(
    this.answers, {
    super.circles,
    super.shouldThrowOnGetCircles,
  });

  final Map<Circle, Object?> answers;

  @override
  Future<CircleRecoveryCause?> circleRecovery(Circle circle) async {
    methodCalls.add('circleRecovery');
    final answer = answers[circle];
    if (answer is Exception) throw answer;
    return answer as CircleRecoveryCause?;
  }
}

class _Health implements CircleHealthService {
  _Health(this.stamps);

  /// Per nostr group id hex; a missing id throws.
  final Map<String, CircleHealthTimestamps> stamps;
  int writes = 0;

  @override
  Future<CircleHealthTimestamps> read({required List<int> nostrGroupId}) async {
    final found = stamps[_hex(nostrGroupId)];
    if (found == null) throw Exception(_errorText);
    return found;
  }

  @override
  Future<void> notePublishAcked({
    required List<int> nostrGroupId,
    required DateTime at,
  }) async => writes++;

  @override
  Future<void> notePeerEvent({
    required List<int> nostrGroupId,
    required DateTime at,
  }) async => writes++;
}

/// The Android background-location channel; any request fails the test,
/// because a report must never ask.
class _AllTime implements AndroidBackgroundLocation {
  _AllTime(this.current);

  BackgroundLocationStatus current;
  int asks = 0;

  @override
  Future<BackgroundLocationStatus> status() async => current;

  @override
  Future<bool> request() async {
    asks++;
    return false;
  }

  @override
  Future<void> openAppSettings() async => asks++;
}

/// The iOS authorization channel; a request would raise a prompt.
class _IosAuth implements IosLocationAuthService {
  _IosAuth(this.current);

  IosAuthStatus current;
  int asks = 0;

  @override
  Future<IosAuthStatus> checkStatus() async => current;

  @override
  Future<IosAuthStatus> requestAlways() async {
    asks++;
    return current;
  }
}

/// The iOS background-launch reads; each report must read them afresh.
class _IosLaunch implements IosBackgroundLaunchReader {
  IosDevicePolicy policy = const IosDevicePolicy(
    backgroundRefresh: IosBackgroundRefresh.denied,
    lowPowerMode: true,
  );
  IosBackgroundStarts? starts = const IosBackgroundStarts(
    location: Duration(minutes: 7),
    processing: Duration(days: 13),
  );
  int reads = 0;

  @override
  Future<IosDevicePolicy> devicePolicy() async {
    reads++;
    return policy;
  }

  @override
  Future<IosBackgroundStarts?> backgroundStarts() async {
    reads++;
    return starts;
  }
}

class _FixedAccess extends LocationAccessNotifier {
  @override
  LocationAccessStatus build() => LocationAccessStatus.permissionDenied;
}

/// Seven joined circles and two invitations, with every recovery outcome the
/// assembler distinguishes, and 13 relays in every board state that matters.
///
/// With `allStalled`, instead exactly that many joined circles, every one
/// stalled, and nothing else.
class _World {
  _World({int? allStalled, this.circlesUnreadable = false, this.ios = false}) {
    joined = [
      for (var i = 0; i < (allStalled ?? 7); i++)
        _circle(i, MembershipStatus.accepted),
    ];
    final invited = [
      for (var i = 7; i < 9; i++) _circle(i, MembershipStatus.pending),
    ];
    circles = allStalled != null
        ? joined
        : [...joined, ...invited, _circle(9, MembershipStatus.declined)];
    recovery = _PerCircleRecovery(
      circles: circles,
      shouldThrowOnGetCircles: circlesUnreadable,
      allStalled != null
          ? {for (final c in joined) c: CircleRecoveryCause.stalled}
          : {
              joined[0]: CircleRecoveryCause.stalled,
              joined[1]: CircleRecoveryCause.stalled,
              joined[2]: CircleRecoveryCause.stalled,
              joined[3]: CircleRecoveryCause.awaitingRelays,
              joined[4]: null,
              joined[5]: null,
              joined[6]: Exception(_errorText),
            },
    );
    health = _Health({
      _hex(joined[0].nostrGroupId): CircleHealthTimestamps(
        lastPublishAckedAt: _now.subtract(const Duration(minutes: 3)),
        lastPeerEventAt: _now.subtract(const Duration(hours: 5)),
      ),
      _hex(joined[1].nostrGroupId): CircleHealthTimestamps(
        lastPublishAckedAt: _now.subtract(const Duration(days: 9)),
        lastPeerEventAt: _now.subtract(const Duration(hours: 2)),
      ),
      for (final c in joined.skip(2).take(4))
        _hex(c.nostrGroupId): CircleHealthTimestamps.none,
    });
    board = FakeBoardSource(
      board: OwnRelayBoard(
        lookupRelays: _lookup,
        keyPackage: OwnKindBoard(
          cells: [
            for (final url in _keyPackage.take(4))
              OwnRelayCell(relayUrl: url, status: OwnRelayStatus.current),
            OwnRelayCell(
              relayUrl: _keyPackage.last,
              status: OwnRelayStatus.refused,
            ),
          ],
        ),
        relayList: OwnKindBoard(
          cells: [
            for (final url in [..._keyPackage, ..._lookup])
              OwnRelayCell(relayUrl: url, status: OwnRelayStatus.current),
          ],
        ),
        inboxRelayList: const OwnKindBoard(
          hold: OwnPublishHold.awaitingResetAcknowledgement,
        ),
        inboxReads: [
          for (final url in _inbox.take(4))
            OwnInboxRead(relayUrl: url, read: InboxRead.served),
          OwnInboxRead(relayUrl: _inbox.last, read: InboxRead.refused),
        ],
      ),
    );
  }

  final bool circlesUnreadable;
  final bool ios;
  final allTime = _AllTime(
    const BackgroundLocationStatus(
      required: true,
      granted: false,
      optionLabel: _optionLabel,
    ),
  );
  final iosAuth = _IosAuth(IosAuthStatus.always);
  final iosLaunch = _IosLaunch();
  AndroidSystemRestrictions androidRestrictions =
      const AndroidSystemRestrictions(
        backgroundRestricted: AndroidSystemFlag.yes,
        lastExitReason: AndroidExitReason.userStopped,
        lastExitAge: Duration(hours: 7, seconds: 13),
        forceStopped: AndroidSystemFlag.notApplicable,
      );
  int androidRestrictionReads = 0;
  bool batteryOptimized = true;
  bool disclosureCurrent = false;
  late final List<Circle> joined;
  late final List<Circle> circles;
  late final _PerCircleRecovery recovery;
  late final _Health health;
  late final FakeBoardSource board;
  final relay = MockRelayService();

  ProviderContainer container() {
    final container = ProviderContainer(
      overrides: [
        platformIsAndroidProvider.overrideWithValue(!ios),
        isIOSProvider.overrideWithValue(ios),
        diagnosticReportClockProvider.overrideWithValue(() => _now),
        clockSkewProvider.overrideWithValue(
          const ClockSkewStatus(
            signal: ClockSkewSignal.peersAheadOfDevice,
            offsetSecs: 98765,
            corroboratingSources: 3,
          ),
        ),
        locationAccessProvider.overrideWith(_FixedAccess.new),
        // The platform seams, not the cached providers above them, so a
        // test can change what the platform answers.
        androidBackgroundLocationProvider.overrideWithValue(allTime),
        iosLocationAuthServiceProvider.overrideWithValue(iosAuth),
        iosBackgroundLaunchReaderProvider.overrideWithValue(iosLaunch),
        androidSystemRestrictionsReadProvider.overrideWithValue(() async {
          androidRestrictionReads++;
          return androidRestrictions;
        }),
        batteryOptimizationProbeProvider.overrideWithValue(
          () async => batteryOptimized,
        ),
        backgroundDisclosureCurrentProvider.overrideWith(
          (ref) async => disclosureCurrent,
        ),
        // What the rest of the app reads: a failed read is an empty list.
        // The report must not take it from here.
        circlesProvider.overrideWith((ref) async => const []),
        circleServiceProvider.overrideWithValue(recovery),
        circleHealthServiceProvider.overrideWithValue(health),
        maintenanceServiceProvider.overrideWithValue(board),
        relayServiceProvider.overrideWithValue(relay),
        appForegroundProvider.overrideWith((_) => true),
        relayPreferencesServiceProvider.overrideWith(
          (ref) async => MockRelayPreferencesService(
            initialRelays: {
              RelayCategory.inbox: _inbox,
              RelayCategory.keyPackage: _keyPackage,
            },
          ),
        ),
      ],
    );
    addTearDown(container.dispose);
    container
        .read(syncStatusProvider.notifier)
        .onStatus(FfiSyncStatusReason.disconnected);
    return container;
  }
}

Future<DiagnosticReport> _assemble(ProviderContainer container) {
  // Held open: an unwatched auto-dispose provider may go before it answers.
  container.listen(diagnosticReportProvider, (_, _) {});
  return container.read(diagnosticReportProvider.future);
}

/// Every planted value, and the shapes a half-redaction would still leak.
List<String> _needles(_World world) => [
  _circleName,
  'CANARY',
  'canary',
  'Grandma',
  _petname,
  'Auntie',
  _pubkey,
  _pubkey.substring(0, 8),
  _npub,
  _npub.substring(0, 12),
  '52.5200',
  '13.4050',
  'u33dc0',
  _optionLabel,
  'Allow all',
  _errorText,
  'deadbeef',
  'example',
  'wss',
  '://',
  for (final c in world.circles) ...[_hex(c.mlsGroupId), _hex(c.nostrGroupId)],
  for (final url in [..._inbox, ..._keyPackage, ..._lookup]) ...[
    url,
    Uri.parse(url).host,
  ],
  '98765',
  '2031',
  '2030',
  '09:26',
  '${_now.millisecondsSinceEpoch ~/ 1000}',
  // Exact counts: seven joined, ten circles, two invited, thirteen relays.
  '7',
  '10',
  '13',
  'seven',
  'thirteen',
];

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  setUp(() {
    SharedPreferences.setMockInitialValues(<String, Object>{
      kBackgroundSharingKey: true,
      kLocationDisclosureBackgroundAcceptedKey: true,
    });
  });

  test('every planted identifier is absent and the text is the closed '
      'vocabulary only', () async {
    // Both platforms: each reads its own background section, whose ages are
    // planted as exact seconds.
    for (final world in [_World(), _World(ios: true)]) {
      final text = (await _assemble(world.container())).render();

      for (final needle in _needles(world)) {
        expect(text, isNot(contains(needle)), reason: 'leaked "$needle"');
        expect(
          text.toLowerCase(),
          isNot(contains(needle.toLowerCase())),
          reason: 'leaked "$needle" in another case',
        );
      }
      expectClosedVocabulary(text);
    }
  });

  test('an account a relay refuses over the clock reads as not ready, its '
      'package still being served', () async {
    final container = _World().container();
    container.read(ownReachabilityProvider.notifier)
      ..recordRelayLists(relayListsCurrent)
      ..recordKeyPackage(
        const KeyPackageMaintenanceHealthy(
          canonicalOnRelays: 1,
          respondersProbed: 1,
          publishedCurrent: true,
          clockRejected: DeviceClockComplaintFfi.ahead,
        ),
      );
    expect(
      (await _assemble(container)).render().split('\n'),
      contains('reachability: not-ready'),
    );
  });

  test('the planted world reads as coarse state, line for line', () async {
    final text = (await _assemble(_World().container())).render();

    expect(
      text,
      [
        diagHeader,
        'app-version: dev',
        'platform: android',
        'live-sync: on',
        'connection: disconnected',
        'clock: peers-ahead',
        'location-access: permission-denied',
        'location-permission: while-using',
        'background-sharing: on',
        'background-disclosure: not-current',
        'battery-optimization: applied',
        'background-restricted: yes',
        'last-exit: user-stopped',
        'last-exit-age: under-a-day',
        'force-stopped: n-a',
        'reachability: checking',
        'circles: many',
        'invitations: a-few',
        'circles.cause.stalled: a-few',
        'circles.cause.awaiting-relays: one',
        'circles.cause.none: a-few',
        'circles.cause.unread: one',
        'last-send-acknowledged: under-five-minutes',
        'last-peer-location: under-a-day',
        'relays.inbox-list.hold: awaiting-reset',
        'relays.key-package.current: a-few',
        'relays.key-package.refused: one',
        'relays.relay-list.current: many',
        'relays.inbox-list.held: many',
        'relays.inbox-read.served: a-few',
        'relays.inbox-read.refused: one',
      ].join('\n'),
    );
  });

  test('exact counts inside one bucket render the same text', () async {
    // Seven and thirteen joined circles, every one held the same way: the
    // report cannot tell them apart.
    Future<String> withJoined(int n) async =>
        (await _assemble(_World(allStalled: n).container())).render();

    expect(await withJoined(13), await withJoined(7));
    expect(await withJoined(2), await withJoined(4));
    expect(await withJoined(2), isNot(await withJoined(5)));
  });

  test('assembling reads typed state only: nothing is sent, written or '
      'logged', () async {
    final world = _World();
    final logs = LogCapture.install();

    await _assemble(world.container());

    // Not one line, though two reads failed with planted text.
    expect(logs.lines, isEmpty);
    expect(world.relay.methodCalls, isEmpty);
    expect(world.health.writes, 0);
    expect(world.recovery.methodCalls.toSet(), {
      'getVisibleCircles',
      'circleRecovery',
    });
    // One list read, and one recovery read per joined circle; invitations
    // are never read.
    expect(
      world.recovery.methodCalls.where((m) => m == 'circleRecovery'),
      hasLength(world.joined.length),
    );
    expect(
      world.recovery.methodCalls.where((m) => m == 'getVisibleCircles'),
      hasLength(1),
    );
    expect(world.board.reads, greaterThan(0));
  });

  test('a circle list that cannot be read is reported unknown, never '
      'none', () async {
    final text = (await _assemble(
      _World(circlesUnreadable: true).container(),
    )).render();

    expect(text, contains('\ncircles: unknown\n'));
    expect(text, contains('\ninvitations: unknown\n'));
    expect(text, isNot(contains('circles.cause.')));
    expectClosedVocabulary(text);
  });

  group('the platform background sections', () {
    test('iOS reports its own section only, as coarse state', () async {
      final world = _World(ios: true);
      final text = (await _assemble(world.container())).render();

      expect(text, contains('\nbattery-optimization: not-applicable\n'));
      expect(
        text,
        contains(
          [
            'background-refresh: denied',
            'low-power-mode: on',
            'background-start.location: under-an-hour',
            'background-start.refresh: none',
            'background-start.processing: a-day-or-longer',
          ].join('\n'),
        ),
      );
      expect(text, isNot(contains('background-restricted')));
      expect(text, isNot(contains('last-exit')));
      expect(text, isNot(contains('force-stopped')));
      expect(world.androidRestrictionReads, 0);
      expectClosedVocabulary(text);
    });

    test('Android reads nothing from the iOS channel', () async {
      final world = _World();
      final text = (await _assemble(world.container())).render();

      expect(world.iosLaunch.reads, 0);
      expect(text, isNot(contains('background-refresh')));
      expect(text, isNot(contains('low-power-mode')));
      expect(text, isNot(contains('background-start')));
    });

    test('a channel that did not answer reads unknown on every line', () async {
      final iosWorld = _World(ios: true);
      iosWorld.iosLaunch
        ..policy = IosDevicePolicy.unknown
        ..starts = null;
      final iosText = (await _assemble(iosWorld.container())).render();
      for (final key in [
        'background-refresh',
        'low-power-mode',
        'background-start.location',
        'background-start.refresh',
        'background-start.processing',
      ]) {
        expect(iosText, contains('\n$key: unknown\n'), reason: key);
      }

      final androidWorld = _World()
        ..androidRestrictions = AndroidSystemRestrictions.unknown;
      final androidText = (await _assemble(androidWorld.container())).render();
      for (final key in [
        'background-restricted',
        'last-exit',
        'last-exit-age',
        'force-stopped',
      ]) {
        expect(androidText, contains('\n$key: unknown\n'), reason: key);
      }
    });

    test('an exit Android never recorded is none, its age too', () async {
      final world = _World()
        // Android's own "nothing recorded": no exit, so no age either.
        ..androidRestrictions = AndroidSystemRestrictions.notApplicable;
      final text = (await _assemble(world.container())).render();

      expect(text, contains('\nlast-exit: none\nlast-exit-age: none\n'));
    });
  });

  group('every report reads the permissions afresh', () {
    /// The report the page would show if opened now: the earlier page's
    /// report is gone, as it is once that page has closed.
    Future<String> reportNow(ProviderContainer container) async {
      container.invalidate(diagnosticReportProvider);
      return (await _assemble(container)).render();
    }

    String line(String text, String key) =>
        text.split('\n').singleWhere((l) => l.startsWith('$key: '));

    test('Android background location, revoked in system settings', () async {
      final world = _World()
        ..allTime.current = const BackgroundLocationStatus(
          required: true,
          granted: true,
        );
      final container = world.container();
      // Another screen read it first; that answer is cached.
      await container.read(backgroundLocationStatusProvider.future);

      expect(
        line(await reportNow(container), 'location-permission'),
        'location-permission: always',
      );
      world.allTime.current = const BackgroundLocationStatus(
        required: true,
        granted: false,
      );
      expect(
        line(await reportNow(container), 'location-permission'),
        'location-permission: while-using',
      );
      expect(world.allTime.asks, 0, reason: 'a report never asks');
    });

    test('iOS location, downgraded in system settings', () async {
      final world = _World(ios: true);
      final container = world.container();
      await container.read(iosLocationPermissionProvider.future);

      expect(
        line(await reportNow(container), 'location-permission'),
        'location-permission: always',
      );
      world.iosAuth.current = IosAuthStatus.whenInUse;
      expect(
        line(await reportNow(container), 'location-permission'),
        'location-permission: while-using',
      );
      expect(world.iosAuth.asks, 0, reason: 'a report never prompts');
    });

    test('Android battery optimization, changed in system settings', () async {
      final world = _World()..batteryOptimized = false;
      final container = world.container();
      await container.read(batteryOptimizationDeniedProvider.future);

      expect(
        line(await reportNow(container), 'battery-optimization'),
        'battery-optimization: not-applied',
      );
      world.batteryOptimized = true;
      expect(
        line(await reportNow(container), 'battery-optimization'),
        'battery-optimization: applied',
      );
    });

    test('iOS Background App Refresh and Low Power Mode, changed in '
        'Settings', () async {
      final world = _World(ios: true);
      final container = world.container();

      expect(
        line(await reportNow(container), 'background-refresh'),
        'background-refresh: denied',
      );
      world.iosLaunch.policy = const IosDevicePolicy(
        backgroundRefresh: IosBackgroundRefresh.available,
        lowPowerMode: false,
      );
      final text = await reportNow(container);
      expect(line(text, 'background-refresh'), 'background-refresh: available');
      expect(line(text, 'low-power-mode'), 'low-power-mode: off');
    });

    test('an Android background restriction, lifted in system '
        'settings', () async {
      final world = _World();
      final container = world.container();

      expect(
        line(await reportNow(container), 'background-restricted'),
        'background-restricted: yes',
      );
      world.androidRestrictions = AndroidSystemRestrictions.notApplicable;
      expect(
        line(await reportNow(container), 'background-restricted'),
        'background-restricted: n-a',
      );
    });

    test('the background disclosure, accepted on a path that does not '
        'invalidate it', () async {
      final world = _World();
      final container = world.container();
      await container.read(backgroundDisclosureCurrentProvider.future);

      expect(
        line(await reportNow(container), 'background-disclosure'),
        'background-disclosure: not-current',
      );
      world.disclosureCurrent = true;
      expect(
        line(await reportNow(container), 'background-disclosure'),
        'background-disclosure: current',
      );
    });
  });
}
