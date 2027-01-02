import 'dart:async';

import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:haven/src/models/own_relay_board.dart';
import 'package:haven/src/rust/api.dart';
import 'package:haven/src/services/background_sends_gate.dart';
import 'package:haven/src/services/circle_service.dart' show ReinviteDelivery;
import 'package:haven/src/services/maintenance_service.dart';
import 'package:haven/src/services/relay_service.dart';

import '../helpers/fake_background_sends.dart';
import '../helpers/fake_change_driver.dart';
import '../helpers/log_capture.dart';
import '../mocks/mock_relay_service.dart';

/// A relay service that records the maintenance calls + the secret it received.
class _RecordingRelay extends MockRelayService {
  int kpCalls = 0;
  int relayListCalls = 0;
  int healthCalls = 0;
  bool throwOnHealth = false;
  bool throwOnKp = false;

  /// The exact `identitySecretBytes` reference passed to the last relay-list
  /// call, so the test can assert the orchestrator scrubbed it afterwards.
  List<int>? capturedRelayListSecret;

  /// The foreground claim each KeyPackage tick carried, in call order.
  final List<bool> kpClaims = [];

  /// The foreground claim each relay-list tick carried, in call order.
  final List<bool> relayListClaims = [];

  /// What each relay-list tick was told the background may send.
  final List<BackgroundSendsFfi?> relayListSends = [];

  KeyPackageMaintenanceOutcome kpResult = const KeyPackageMaintenancePublished(
    relaysAcked: 2,
    respondersProbed: 2,
    relayErrors: 1,
  );

  /// Optional gate: when set, the KP call blocks on it (for overlap tests).
  Completer<void>? kpGate;

  @override
  Future<KeyPackageMaintenanceOutcome> maintainKeyPackage({
    required CircleManagerFfi circle,
    required bool foreground,
  }) async {
    kpCalls++;
    kpClaims.add(foreground);
    if (kpGate != null) await kpGate!.future;
    if (throwOnKp) throw StateError('kp boom');
    return kpResult;
  }

  @override
  Future<RelayListMaintenanceResult> maintainRelayList({
    required CircleManagerFfi circle,
    required List<int> identitySecretBytes,
    required bool Function() inFront,
    required BackgroundSendsRead background,
  }) async {
    relayListCalls++;
    capturedRelayListSecret = identitySecretBytes;
    relayListClaims.add(inFront());
    relayListSends.add(await background());
    return const RelayListMaintenanceResult(
      inbox: RelayListCategoryResult(
        action: RelayListMaintenanceAction.republished,
        ownConfirmed: true,
      ),
      keyPackage: RelayListCategoryResult(
        action: RelayListMaintenanceAction.alreadyCurrent,
        ownConfirmed: true,
      ),
    );
  }

  /// The foreground claim each health tick carried, in call order.
  final List<bool> healthClaims = [];

  @override
  Future<SubscriptionHealthResult> maintainSubscriptionHealth({
    required bool foreground,
  }) async {
    healthCalls++;
    healthClaims.add(foreground);
    if (throwOnHealth) throw StateError('health boom');
    return const SubscriptionHealthResult(
      action: SubscriptionHealthAction.resubscribed,
      relaysTotal: 4,
      relaysDisconnected: 1,
    );
  }
}

/// A fake circle-manager FFI handle (never invoked by the fake relay).
class _FakeCircleManager implements CircleManagerFfi {
  /// How many times the roster was read.
  int visibleReads = 0;

  /// What [ownRelayBoard] answers; `null` makes it throw.
  OwnRelayBoardFfi? board;

  @override
  OwnRelayBoardFfi ownRelayBoard() =>
      board ?? (throw StateError('board unreadable wss://planted.example'));

  @override
  Future<List<CircleWithMembersFfi>> getVisibleCircles() async {
    visibleReads++;
    return [
      CircleWithMembersFfi(
        circle: CircleFfi(
          mlsGroupId: Uint8List.fromList(const [1, 1]),
          nostrGroupId: Uint8List.fromList(const [2, 2]),
          displayName: 'Fixture',
          circleType: 'location_sharing',
          relays: const ['wss://circle.example'],
          createdAt: 0,
          updatedAt: 0,
        ),
        membershipStatus: 'accepted',
        members: const [],
        engineState: CircleEngineStateFfi.live,
      ),
    ];
  }

  @override
  dynamic noSuchMethod(Invocation invocation) =>
      throw UnimplementedError('unexpected: ${invocation.memberName}');
}

void main() {
  group('MaintenanceService.ownRelayBoard', () {
    test('never opens a session: with no open handle it answers nothing and '
        'asks the opener nothing', () {
      var opens = 0;
      final service = MaintenanceService(
        relayService: _RecordingRelay(),
        circleManagerFactory: () async {
          opens++;
          return _FakeCircleManager();
        },
        identitySecretBytes: () async => const [],
        currentCircleManager: () => null,
      );

      for (var i = 0; i < 5; i++) {
        expect(service.ownRelayBoard(), isNull);
      }
      expect(opens, 0);
    });

    test('a service built without the accessor reads nothing', () {
      final service = MaintenanceService(
        relayService: _RecordingRelay(),
        circleManagerFactory: () async => _FakeCircleManager(),
        identitySecretBytes: () async => const [],
      );

      expect(service.ownRelayBoard(), isNull);
    });

    test("reads the open handle's board: every state, hold and age", () {
      OwnKindBoardFfi kind({OwnPublishHoldFfi? hold, int? secs}) =>
          OwnKindBoardFfi(hold: hold, checkedSecsAgo: secs, cells: const []);
      final circle = _FakeCircleManager()
        ..board = OwnRelayBoardFfi(
          running: true,
          lookupRelays: const ['wss://look.example'],
          keyPackage: OwnKindBoardFfi(
            checkedSecsAgo: 42,
            cells: [
              for (final s in OwnRelayStatusFfi.values)
                OwnRelayCellFfi(relayUrl: 'wss://${s.name}.example', status: s),
            ],
          ),
          relayList: kind(hold: OwnPublishHoldFfi.awaitingResetAcknowledgement),
          inboxRelayList: kind(hold: OwnPublishHoldFfi.noRelaysConfigured),
          inboxReads: [
            for (final r in InboxReadFfi.values)
              OwnInboxReadFfi(relayUrl: 'wss://${r.name}.example', read: r),
          ],
        );
      final service = MaintenanceService(
        relayService: _RecordingRelay(),
        circleManagerFactory: () async => throw StateError('never opened'),
        identitySecretBytes: () async => const [],
        currentCircleManager: () => circle,
      );

      final board = service.ownRelayBoard()!;

      expect(board.running, isTrue);
      expect(board.lookupRelays, ['wss://look.example']);
      expect(board.keyPackage.checkedSecsAgo, 42);
      expect(board.keyPackage.hold, isNull);
      expect(board.keyPackage.cells.map((c) => (c.relayUrl, c.status.name)), [
        for (final s in OwnRelayStatusFfi.values)
          ('wss://${s.name}.example', s.name),
      ], reason: 'each state keeps its name and its relay');
      expect(board.relayList.hold, OwnPublishHold.awaitingResetAcknowledgement);
      expect(board.inboxRelayList.hold, OwnPublishHold.noRelaysConfigured);
      expect(board.inboxRelayList.checkedSecsAgo, isNull);
      expect(board.inboxReads.map((r) => (r.relayUrl, r.read.name)), [
        for (final r in InboxReadFfi.values)
          ('wss://${r.name}.example', r.name),
      ], reason: 'each inbox read keeps its verdict and its relay');
      expect(
        ownRelayBoardOf(
          OwnRelayBoardFfi(
            running: false,
            lookupRelays: const [],
            keyPackage: kind(hold: OwnPublishHoldFfi.publishingSuppressed),
            relayList: kind(),
            inboxRelayList: kind(),
            inboxReads: const [],
          ),
        ).keyPackage.hold,
        OwnPublishHold.publishingSuppressed,
      );
    });

    test('a read that throws answers nothing and logs only its type', () {
      final logs = LogCapture.install();
      final service = MaintenanceService(
        relayService: _RecordingRelay(),
        circleManagerFactory: () async => _FakeCircleManager(),
        identitySecretBytes: () async => const [],
        currentCircleManager: _FakeCircleManager.new,
      );

      expect(service.ownRelayBoard(), isNull);
      logs
        ..assertContains('[Maintenance] board read failed')
        ..assertNoNeedles(['wss://planted.example', 'planted.example']);
    });
  });

  group('MaintenanceService.maintainKeyPackage', () {
    test("away from the user it asks no relay and opens no session, so one "
        'that cannot open is no failure', () async {
      final relay = _RecordingRelay();
      var opens = 0;
      final service = MaintenanceService(
        relayService: relay,
        circleManagerFactory: () async {
          opens++;
          throw StateError('the session is held');
        },
        identitySecretBytes: () async => const [],
      );

      expect(
        await service.maintainKeyPackage(foreground: false),
        isA<KeyPackageMaintenanceAwaitingForeground>(),
      );
      expect(opens, 0);
      expect(relay.kpClaims, isEmpty);
      expect(
        await service.maintainKeyPackage(foreground: true),
        isA<KeyPackageMaintenanceFailed>(),
      );
    });

    test("forwards the caller's claim of the foreground, and asks for no "
        'secret', () async {
      final relay = _RecordingRelay();
      final service = MaintenanceService(
        relayService: relay,
        circleManagerFactory: () async => _FakeCircleManager(),
        identitySecretBytes: () async =>
            fail('a KeyPackage tick signs in Rust'),
      );

      expect(
        await service.maintainKeyPackage(foreground: true),
        same(relay.kpResult),
      );
      expect(relay.kpClaims, [true]);
    });

    test('forwards to relay with the resolved handle', () async {
      final relay = _RecordingRelay();
      final service = MaintenanceService(
        relayService: relay,
        circleManagerFactory: () async => _FakeCircleManager(),
        identitySecretBytes: () async => [1, 2, 3, 4],
      );

      final result = await service.maintainKeyPackage(foreground: true);

      expect(relay.kpCalls, 1);
      expect(result, isA<KeyPackageMaintenancePublished>());
      final published = result as KeyPackageMaintenancePublished;
      expect(published.relaysAcked, 2);
      expect(published.relayErrors, 1);
    });

    test('reports a failure (never throws, never health) when the handle '
        'factory throws', () async {
      final relay = _RecordingRelay();
      final service = MaintenanceService(
        relayService: relay,
        circleManagerFactory: () async => throw StateError('no manager'),
        identitySecretBytes: () async => [1, 2, 3],
      );

      final result = await service.maintainKeyPackage(foreground: true);

      expect(relay.kpCalls, 0);
      expect(result, isA<KeyPackageMaintenanceFailed>());
      expect(
        (result as KeyPackageMaintenanceFailed).kind,
        KeyPackageFailureKind.tickErrored,
      );
      expect(
        result.disposition,
        KeyPackageRetryDisposition.retryLater,
        reason: 'a broken local handle is worth retrying, but not in a loop',
      );
    });

    test(
      'reports tickErrored (never health) when the relay call throws',
      () async {
        final relay = _RecordingRelay()..throwOnKp = true;
        final service = MaintenanceService(
          relayService: relay,
          circleManagerFactory: () async => _FakeCircleManager(),
          identitySecretBytes: () async => [1, 2, 3],
        );

        final result = await service.maintainKeyPackage(foreground: true);

        expect(result, isA<KeyPackageMaintenanceFailed>());
        expect(
          (result as KeyPackageMaintenanceFailed).kind,
          KeyPackageFailureKind.tickErrored,
        );
      },
    );

    test('passes a relay-reported failure straight through', () async {
      // The relay layer classifies the FFI counters; the orchestrator must not
      // launder that verdict into anything softer on its way out.
      final relay = _RecordingRelay()
        ..kpResult = const KeyPackageMaintenanceFailed(
          KeyPackageFailureKind.publishNotAcked,
          relayErrors: 1,
        );
      final service = MaintenanceService(
        relayService: relay,
        circleManagerFactory: () async => _FakeCircleManager(),
        identitySecretBytes: () async => [1, 2, 3],
      );

      final result = await service.maintainKeyPackage(foreground: true);

      expect(result, isA<KeyPackageMaintenanceFailed>());
      expect(
        (result as KeyPackageMaintenanceFailed).kind,
        KeyPackageFailureKind.publishNotAcked,
      );
    });
  });

  group('MaintenanceService.maintainRelayList', () {
    test('forwards to relay + returns the mapped outcome', () async {
      final relay = _RecordingRelay();
      final service = MaintenanceService(
        relayService: relay,
        circleManagerFactory: () async => _FakeCircleManager(),
        identitySecretBytes: () async => [1, 2, 3],
      );

      final result = await service.maintainRelayList(inFront: () => true);

      expect(relay.relayListCalls, 1);
      expect(result.inbox.action, RelayListMaintenanceAction.republished);
    });

    test('hands the foreground claim on untouched', () async {
      final relay = _RecordingRelay();
      final service = MaintenanceService(
        relayService: relay,
        circleManagerFactory: () async => _FakeCircleManager(),
        identitySecretBytes: () async => [1, 2, 3],
      );

      await service.maintainRelayList(inFront: () => true);
      await service.maintainRelayList(inFront: () => false);

      expect(relay.relayListClaims, [true, false]);
    });

    test(
      'a background read is asked at the call, after everything the call '
      'waits for, and its answer handed on; without one nothing is',
      () async {
        final relay = _RecordingRelay();
        final order = <String>[];
        final service = MaintenanceService(
          relayService: relay,
          circleManagerFactory: () async {
            order.add('session');
            return _FakeCircleManager();
          },
          identitySecretBytes: () async {
            order.add('secret');
            return [1, 2, 3];
          },
        );
        final sends = BackgroundSendsFfi(
          permitted: true,
          epoch: BigInt.from(7),
          windowMs: BigInt.from(900),
        );
        for (final answer in [sends, null]) {
          await service.maintainRelayList(
            inFront: () => false,
            background: () async {
              order.add('read');
              return answer;
            },
          );
        }
        await service.maintainRelayList(inFront: () => true);

        expect(relay.relayListSends, [sends, null, null]);
        expect(order.take(3), ['session', 'secret', 'read']);
        expect(relay.relayListCalls, 3, reason: 'the core decides, not this');
      },
    );

    test('scrubs the secret buffer after the call', () async {
      final relay = _RecordingRelay();
      final service = MaintenanceService(
        relayService: relay,
        circleManagerFactory: () async => _FakeCircleManager(),
        identitySecretBytes: () async => [4, 5, 6],
      );

      await service.maintainRelayList(inFront: () => false);

      final captured = relay.capturedRelayListSecret;
      expect(captured, isNotNull);
      expect(captured!.every((b) => b == 0), isTrue);
    });

    test(
      'a dependency that throws reads as failed, never as current',
      () async {
        // The `.empty()` this replaced answered `alreadyCurrent` here, so a
        // tick that never ran was indistinguishable from a healthy one and the
        // scheduler slept a full 30 minutes on it.
        final relay = _RecordingRelay();
        final service = MaintenanceService(
          relayService: relay,
          circleManagerFactory: () async => throw StateError('boom'),
          identitySecretBytes: () async => [1],
        );

        final result = await service.maintainRelayList(inFront: () => false);

        expect(relay.relayListCalls, 0);
        for (final category in [result.inbox, result.keyPackage]) {
          expect(category.action, RelayListMaintenanceAction.failed);
          expect(category.ownConfirmed, isFalse);
        }
        expect(result.needsPromptRetry, isTrue);
      },
    );
  });

  group('MaintenanceService.maintainSubscriptionHealth', () {
    test('forwards to relay (no secret / no circle handle resolved)', () async {
      final relay = _RecordingRelay();
      final service = MaintenanceService(
        relayService: relay,
        // These MUST NOT be resolved for the health task — it needs neither.
        circleManagerFactory: () async => throw StateError('must not resolve'),
        identitySecretBytes: () async => throw StateError('must not resolve'),
      );

      final result = await service.maintainSubscriptionHealth(foreground: true);

      expect(relay.healthCalls, 1);
      expect(result.action, SubscriptionHealthAction.resubscribed);
      expect(result.relaysTotal, 4);
      expect(result.relaysDisconnected, 1);
    });

    test('hands the foreground claim on exactly as it was given', () async {
      // The claim is the caller's strict lifecycle read. A service that
      // defaulted it, or passed a constant, would be a second place the
      // foreground is decided.
      final relay = _RecordingRelay();
      final service = MaintenanceService(
        relayService: relay,
        circleManagerFactory: () async => throw StateError('must not resolve'),
        identitySecretBytes: () async => throw StateError('must not resolve'),
      );

      await service.maintainSubscriptionHealth(foreground: false);
      await service.maintainSubscriptionHealth(foreground: true);
      await service.maintainSubscriptionHealth(foreground: false);

      expect(relay.healthClaims, [false, true, false]);
    });

    test('returns empty (never throws) when the relay throws', () async {
      final relay = _RecordingRelay()..throwOnHealth = true;
      final service = MaintenanceService(
        relayService: relay,
        circleManagerFactory: () async => _FakeCircleManager(),
        identitySecretBytes: () async => const [],
      );

      final result = await service.maintainSubscriptionHealth(foreground: true);

      expect(result.action, SubscriptionHealthAction.engineOff);
    });
  });

  group('MaintenanceService.carryOnLeaves', () {
    test(
      "hands the driver the caller's lifecycle read, and none for a burst",
      () async {
        final driver = FakeChangeDriver();
        final manager = _FakeCircleManager();
        final service = MaintenanceService(
          relayService: MockRelayService(),
          circleManagerFactory: () async => manager,
          identitySecretBytes: () async => const [],
          changeDriver: driver,
        );

        await service.carryOnLeaves(inFront: () => true);
        await service.carryOnLeaves();

        expect(manager.visibleReads, 2);
        expect(driver.foregrounds, [true, false]);
      },
    );

    test(
      'a manager that cannot be built asks nothing and logs a type alone',
      () async {
        final logs = LogCapture.install();
        addTearDown(logs.restore);
        final driver = FakeChangeDriver();
        final service = MaintenanceService(
          relayService: MockRelayService(),
          circleManagerFactory: () async =>
              throw StateError('store at wss://planted.example'),
          identitySecretBytes: () async => const [],
          changeDriver: driver,
        );

        expect(
          (await service.carryOnLeaves(inFront: () => true)).left,
          isEmpty,
        );
        expect(driver.calls, isEmpty);
        logs
          ..assertContains('[Maintenance] leave carry-on failed')
          ..assertNoNeedles(['wss://planted.example']);
      },
    );
  });

  group('MaintenanceService.forget', () {
    test("drops every wait an identity's leaves named", () async {
      final now = DateTime.utc(2026, 10, 17, 12);
      final driver = FakeChangeDriver()
        ..resumeLeaveOutcomes = {
          '1,1': LeaveOutcomeFfi(
            status: LeaveStatusFfi.proposed,
            retryAfterMs: BigInt.from(60000),
            changeNewlyAccepted: false,
          ),
        };
      final service = MaintenanceService(
        relayService: MockRelayService(),
        circleManagerFactory: () async => _FakeCircleManager(),
        identitySecretBytes: () async => const [],
        changeDriver: driver,
        clock: () => now,
      );
      Future<void> wake() async {
        await service.carryOnLeaves(inFront: () => true);
      }

      await wake();
      await wake();
      expect(driver.calls, ['resumeLeave'], reason: 'premise: the wait holds');

      service.forget();
      await wake();
      expect(driver.calls, ['resumeLeave', 'resumeLeave']);
    });
  });

  group('MaintenanceService.forget, racing work in flight', () {
    test(
      'a leave carry-on that answers after the forget writes no wait back',
      () async {
        final now = DateTime.utc(2026, 10, 17, 12);
        final release = Completer<void>();
        final driver = FakeChangeDriver()
          ..hold = release.future
          ..resumeLeaveOutcomes = {
            '1,1': LeaveOutcomeFfi(
              status: LeaveStatusFfi.proposed,
              retryAfterMs: BigInt.from(60000),
              changeNewlyAccepted: false,
            ),
          };
        final service = MaintenanceService(
          relayService: MockRelayService(),
          circleManagerFactory: () async => _FakeCircleManager(),
          identitySecretBytes: () async => const [],
          changeDriver: driver,
          clock: () => now,
        );

        final carry = service.carryOnLeaves(inFront: () => true);
        await pumpEventQueue();
        expect(driver.calls, [
          'resumeLeave',
        ], reason: 'premise: it is in flight');
        service.forget();
        release.complete();
        await carry;

        driver.hold = null;
        await service.carryOnLeaves(inFront: () => true);
        expect(
          driver.calls.skip(1),
          ['resumeLeave'],
          reason:
              "the previous identity's wait landed after its forget and "
              "held back the next identity's first wake",
        );
      },
    );
  });

  group('MaintenanceService.driveOwed', () {
    MaintenanceService service(
      FakeChangeDriver driver, {
      DateTime Function()? clock,
      void Function(List<LocationMessageResultFfi>)? onReplayed,
    }) => MaintenanceService(
      relayService: MockRelayService(),
      circleManagerFactory: () async => _FakeCircleManager(),
      identitySecretBytes: () async => const [],
      changeDriver: driver,
      clock: clock ?? DateTime.now,
      onReplayed: onReplayed,
    );

    test("the drive's wait does not hold MDK's own schedule back", () async {
      // Before: the next tick inside the drive's named wait asked nothing,
      // pushing MDK's own pacing (5 s, 30 s, 2 min…) out to that wait. The
      // lookups and the records keep their own schedules in Rust, so a tick
      // re-asks nothing that is not due.
      var now = DateTime.utc(2026, 10, 16, 12);
      final driver = FakeChangeDriver()
        ..resumeOutcome = driveOutcome(retryAfterMs: BigInt.from(3600000));
      final maintenance = service(driver, clock: () => now);

      await maintenance.driveOwed(inFront: () => true);
      now = now.add(const Duration(minutes: 15));
      await maintenance.driveOwed(inFront: () => true);

      expect(driver.calls, ['resume', 'resume']);
      expect(driver.foregrounds, [true, true]);
      expect(driver.backgrounds, [null, null]);
    });

    test('a user who leaves before the drive is made: it carries the word '
        'read then, as a tick of the lists does', () async {
      final driver = FakeChangeDriver();
      final relay = _RecordingRelay();
      final sends = BackgroundSendsFfi(
        permitted: true,
        epoch: BigInt.from(7),
        windowMs: BigInt.from(900),
      );
      var inFront = true;
      final maintenance = MaintenanceService(
        relayService: relay,
        circleManagerFactory: () async {
          inFront = false;
          return _FakeCircleManager();
        },
        identitySecretBytes: () async => [1, 2, 3],
        changeDriver: driver,
        background: () async => sends,
      );

      await maintenance.driveOwed(inFront: () => inFront);
      inFront = true;
      await maintenance.maintainRelayList(inFront: () => inFront);

      expect(driver.foregrounds, [false]);
      expect(driver.backgrounds, [sends]);
      expect(relay.relayListClaims, [false]);
      expect(relay.relayListSends, [sends]);
    });

    test("the drive's replay is handed on for conversion, and an errored "
        'drive is logged with no identifier', () async {
      final logs = LogCapture.install();
      addTearDown(logs.restore);
      final replay = [
        LocationMessageResultFfi(
          kind: LocationMessageResultKindFfi.unrecoverable,
          mlsGroupId: Uint8List.fromList(const [0xde, 0xad, 0xbe, 0xef]),
          epoch: BigInt.zero,
        ),
      ];
      final seen = <List<LocationMessageResultFfi>>[];
      final driver = FakeChangeDriver()
        ..resumeOutcome = driveOutcome(errored: true, replayed: replay);

      await service(
        driver,
        onReplayed: seen.add,
      ).driveOwed(inFront: () => true);

      expect(seen, [replay]);
      logs
        ..assertContains('[Maintenance] drive ended on an error')
        ..assertNoNeedles(['deadbeef']);
    });

    test('away from the foreground, the driver is not asked at all', () async {
      final driver = FakeChangeDriver();

      expect(await service(driver).driveOwed(inFront: () => false), isNull);
      expect(driver.calls, isEmpty, reason: 'a relay asked for nothing due');
    });

    test('hands on every leave it ended and when it is next worth driving, '
        'zero kept apart from nothing scheduled', () async {
      final driver = FakeChangeDriver()
        ..resumeOutcome = driveOutcome(
          left: [
            LeftCircleFfi(
              mlsGroupId: Uint8List.fromList(const [1]),
              nostrGroupId: Uint8List.fromList(const [10]),
            ),
            LeftCircleFfi(
              mlsGroupId: Uint8List.fromList(const [2]),
              nostrGroupId: Uint8List.fromList(const [20]),
            ),
          ],
          maintenanceAfterMs: BigInt.from(300000),
        );

      final owed = (await service(driver).driveOwed(inFront: () => true))!;
      expect(owed.left.map((l) => l.mlsGroupId), [
        [1],
        [2],
      ]);
      expect(owed.left.map((l) => l.nostrGroupId), [
        [10],
        [20],
      ]);
      expect(owed.maintenanceAfter, const Duration(minutes: 5));

      driver.resumeOutcome = driveOutcome(maintenanceAfterMs: BigInt.zero);
      final due = (await service(driver).driveOwed(inFront: () => true))!;
      expect(due.maintenanceAfter, Duration.zero);

      driver.resumeOutcome = driveOutcome();
      final nothing = (await service(driver).driveOwed(inFront: () => true))!;
      expect(nothing.maintenanceAfter, isNull);
    });

    test('says which kinds of re-invite it made and never how many', () async {
      final logs = LogCapture.install();
      addTearDown(logs.restore);
      final driver = FakeChangeDriver()
        ..resumeOutcome = driveOutcome(
          reinvites: [
            for (final result in [
              ReinviteResultFfi.gaveUp,
              ReinviteResultFfi.notDue,
              ReinviteResultFfi.noInbox,
            ])
              ReinviteFfi(
                mlsGroupId: Uint8List.fromList(const [0xde, 0xad]),
                result: result,
              ),
          ],
        );

      await service(driver).driveOwed(inFront: () => true);

      expect(
        logs.lines.where((l) => l!.contains('re-invite')),
        unorderedEquals([
          for (final d in [
            ReinviteDelivery.needsReinvite,
            ReinviteDelivery.stillOwed,
          ])
            contains('[Maintenance] re-invite: $d'),
        ]),
        reason: 'two still owed are one kind, so one line',
      );
      logs.assertNoNeedles(['dead']);
    });

    test('a failing driver answers nothing and logs no identifier', () async {
      final logs = LogCapture.install();
      addTearDown(logs.restore);
      final driver = FakeChangeDriver()
        ..throws = StateError('circle 0xdeadbeefcafe relay wss://private.x');

      expect(await service(driver).driveOwed(inFront: () => true), isNull);
      logs
        ..assertContains('[Maintenance] drive failed')
        ..assertNoNeedles(['deadbeefcafe', 'wss://private.x']);
    });
  });
}
