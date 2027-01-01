/// Tests for the key package provider.
///
/// Dark Matter DM-4b note: `keyPackagePublisherProvider` used to sign +
/// publish the kind 30443/443 KeyPackage pair and the kind 10050/10051
/// relay lists itself (see the deleted `_MockRelayService` /
/// `_SelectiveRelayService` / `_FailingCircleService` fixtures this file
/// used to carry). That whole sign/publish/record/delete sequence now lives
/// entirely behind `RelayManagerFfi.maintainKeyPackage` (wrapped by
/// `MaintenanceService`, already covered in depth by
/// `test/services/maintenance_service_test.dart`), so this provider is now
/// a thin orchestrator: gate on identity, forward to
/// `MaintenanceService.maintainKeyPackage` +
/// `MaintenanceService.maintainRelayList`, and map the result to a bool.
/// These tests cover exactly that thin layer.
///
/// Verifies that:
/// - keyPackagePublisherProvider returns false when no identity exists
/// - keyPackagePublisherProvider calls both maintenance tasks when an
///   identity exists
/// - keyPackagePublisherProvider's bool result reflects the KeyPackage
///   maintenance outcome
/// - keyPackagePublisherProvider re-runs when
///   keyPackagePublisherInvalidatorProvider invalidates
library;

import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:haven/src/providers/key_package_provider.dart';
import 'package:haven/src/providers/own_reachability_provider.dart';
import 'package:haven/src/providers/relay_preferences_provider.dart';
import 'package:haven/src/providers/service_providers.dart';
import 'package:haven/src/rust/api.dart';
import 'package:haven/src/services/background_sends_gate.dart';
import 'package:haven/src/services/identity_service.dart';
import 'package:haven/src/services/maintenance_service.dart';
import 'package:haven/src/services/relay_service.dart';

import '../helpers/log_capture.dart';
import '../mocks/mock_relay_service.dart';

/// A fake circle-manager FFI handle (never invoked by [_RecordingRelay]).
class _FakeCircleManager implements CircleManagerFfi {
  @override
  dynamic noSuchMethod(Invocation invocation) =>
      throw UnimplementedError('unexpected: ${invocation.memberName}');
}

/// A relay service that records `maintainKeyPackage` / `maintainRelayList`
/// call counts and returns configurable results.
class _RecordingRelay extends MockRelayService {
  int kpCalls = 0;
  int relayListCalls = 0;

  /// Both tasks, in call order.
  final List<String> calls = [];

  /// The foreground claim each relay-list tick carried, in call order.
  final List<bool> relayListClaims = [];

  /// What each relay-list tick was told the background may send.
  final List<BackgroundSendsFfi?> relayListSends = [];

  /// When set, the relay-list task parks on it.
  Completer<void>? relayListGate;

  KeyPackageMaintenanceOutcome kpResult = const KeyPackageMaintenancePublished(
    relaysAcked: 2,
    respondersProbed: 2,
  );

  @override
  Future<KeyPackageMaintenanceOutcome> maintainKeyPackage({
    required CircleManagerFfi circle,
    required bool foreground,
  }) async {
    kpCalls++;
    calls.add('kp');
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
    calls.add('relayList');
    relayListClaims.add(inFront());
    relayListSends.add(inFront() ? null : await background());
    await relayListGate?.future;
    return relayListsCurrent;
  }
}

/// Mock identity service for testing.
class _MockIdentityService implements IdentityService {
  _MockIdentityService({required this.identityExists});

  final bool identityExists;

  static final _testIdentity = Identity(
    pubkeyHex:
        'abc123def456abc123def456abc123def456abc123def456abc123def456abcd',
    npub: 'npub1test',
    createdAt: DateTime(2024),
  );

  static final _testSecretBytes = List<int>.generate(32, (i) => i);

  @override
  Future<Identity?> getIdentity() async =>
      identityExists ? _testIdentity : null;

  @override
  Future<List<int>> getSecretBytes() async => _testSecretBytes;

  @override
  Future<bool> hasIdentity() async => identityExists;

  @override
  Future<Identity> createIdentity() async => _testIdentity;

  @override
  Future<Identity> importFromNsec(String nsec) async => _testIdentity;

  @override
  Future<String> exportNsec() async => 'nsec1test';

  @override
  Future<String> sign(Uint8List messageHash) async => 'signature';

  @override
  Future<String> getPubkeyHex() async => _testIdentity.pubkeyHex;

  @override
  Future<void> deleteIdentity() async {}

  @override
  Future<String?> getDisplayName() async => null;

  @override
  Future<void> setDisplayName(String? name) async {}

  @override
  Future<void> clearCache() async {}
}

void main() {
  final binding = TestWidgetsFlutterBinding.ensureInitialized();

  // A KeyPackage is maintained only in front of the user.
  setUp(
    () => binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed),
  );

  group('keyPackagePublisherProvider', () {
    test('reports identityUnavailable when no identity', () async {
      final relay = _RecordingRelay();
      final container = ProviderContainer(
        overrides: [
          identityServiceProvider.overrideWithValue(
            _MockIdentityService(identityExists: false),
          ),
          maintenanceServiceProvider.overrideWithValue(
            MaintenanceService(
              relayService: relay,
              circleManagerFactory: () async => _FakeCircleManager(),
              identitySecretBytes: () async => List.generate(32, (i) => i),
            ),
          ),
        ],
      );
      addTearDown(container.dispose);

      final result = await container.read(keyPackagePublisherProvider.future);

      expect(result, isA<KeyPackageMaintenanceFailed>());
      expect(
        (result as KeyPackageMaintenanceFailed).kind,
        KeyPackageFailureKind.identityUnavailable,
      );
      expect(
        relay.kpCalls,
        0,
        reason: 'maintenance must not run without an identity',
      );
      expect(relay.relayListCalls, 0);
    });

    test(
      'calls maintainKeyPackage and maintainRelayList when identity exists',
      () async {
        final relay = _RecordingRelay();
        final container = ProviderContainer(
          overrides: [
            identityServiceProvider.overrideWithValue(
              _MockIdentityService(identityExists: true),
            ),
            maintenanceServiceProvider.overrideWithValue(
              MaintenanceService(
                relayService: relay,
                circleManagerFactory: () async => _FakeCircleManager(),
                identitySecretBytes: () async => List.generate(32, (i) => i),
              ),
            ),
          ],
        );
        addTearDown(container.dispose);

        await container.read(keyPackagePublisherProvider.future);

        expect(relay.kpCalls, 1);
        expect(relay.relayListCalls, 1);
        expect(relay.relayListSends, [null]);
      },
    );

    ProviderContainer containerFor(_RecordingRelay relay) {
      final container = ProviderContainer(
        overrides: [
          identityServiceProvider.overrideWithValue(
            _MockIdentityService(identityExists: true),
          ),
          maintenanceServiceProvider.overrideWithValue(
            MaintenanceService(
              relayService: relay,
              circleManagerFactory: () async => _FakeCircleManager(),
              identitySecretBytes: () async => List.generate(32, (i) => i),
            ),
          ),
        ],
      );
      addTearDown(container.dispose);
      return container;
    }

    // Only a run in front of the user asks the inbox relays for gift wraps;
    // the claim is the strict lifecycle read, taken at the call.
    group('the foreground claim it hands the relay-list pass', () {
      tearDown(
        () => binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed),
      );

      Future<List<bool>> runIn(AppLifecycleState? state) async {
        binding.resetInternalState();
        if (state != null) binding.handleAppLifecycleStateChanged(state);
        final relay = _RecordingRelay();
        await containerFor(relay).read(keyPackagePublisherProvider.future);
        return relay.relayListClaims;
      }

      test('a resumed app claims the foreground', () async {
        expect(await runIn(AppLifecycleState.resumed), [true]);
      });

      test('a paused app, or an unset lifecycle, claims none', () async {
        expect(await runIn(AppLifecycleState.paused), [false]);
        expect(await runIn(null), [false]);
      });
    });

    test('publishes the relay lists before the KeyPackage', () async {
      // `transports/nostr.md`: the kind 10002 says where the KeyPackage goes,
      // and the 10050 is up before anyone can send a Welcome.
      final relay = _RecordingRelay();
      final container = containerFor(relay);

      await container.read(keyPackagePublisherProvider.future);

      expect(relay.calls, ['relayList', 'kp']);
    });

    test('reports both outcomes to the readiness fold', () async {
      final relay = _RecordingRelay();
      final container = containerFor(relay);

      final kp = await container.read(keyPackagePublisherProvider.future);

      final reach = container.read(ownReachabilityProvider);
      expect(reach.keyPackage, same(kp));
      expect(reach.relayLists, same(relayListsCurrent));
      expect(reach.status, OwnReachability.ready);
    });

    test('a run superseded meanwhile reports nothing', () async {
      // A logout (or a newer run) disposes the run in flight; what it learns
      // afterwards is no longer this identity's to report.
      final gate = Completer<void>();
      final relay = _RecordingRelay()..relayListGate = gate;
      final container = containerFor(relay);
      container.read(ownReachabilityProvider);

      unawaited(container.read(keyPackagePublisherProvider.future));
      await pumpEventQueue();
      expect(relay.calls, ['relayList'], reason: 'anti-vacuity: in flight');
      container.invalidate(keyPackagePublisherProvider);
      gate.complete();
      await pumpEventQueue();

      expect(relay.calls, ['relayList', 'kp'], reason: 'the run finished');
      final reach = container.read(ownReachabilityProvider);
      expect(reach.relayLists, isNull);
      expect(reach.keyPackage, isNull);
      expect(reach.status, OwnReachability.checking);
    });

    test('surfaces a published tick as published', () async {
      final relay = _RecordingRelay()
        ..kpResult = const KeyPackageMaintenancePublished(relaysAcked: 1);
      final container = ProviderContainer(
        overrides: [
          identityServiceProvider.overrideWithValue(
            _MockIdentityService(identityExists: true),
          ),
          maintenanceServiceProvider.overrideWithValue(
            MaintenanceService(
              relayService: relay,
              circleManagerFactory: () async => _FakeCircleManager(),
              identitySecretBytes: () async => List.generate(32, (i) => i),
            ),
          ),
        ],
      );
      addTearDown(container.dispose);

      final result = await container.read(keyPackagePublisherProvider.future);

      expect(result, isA<KeyPackageMaintenancePublished>());
      expect((result as KeyPackageMaintenancePublished).relaysAcked, 1);
    });

    test('surfaces a confirmed-healthy tick as healthy', () async {
      final relay = _RecordingRelay()
        ..kpResult = const KeyPackageMaintenanceHealthy(
          canonicalOnRelays: 3,
          respondersProbed: 2,
        );
      final container = ProviderContainer(
        overrides: [
          identityServiceProvider.overrideWithValue(
            _MockIdentityService(identityExists: true),
          ),
          maintenanceServiceProvider.overrideWithValue(
            MaintenanceService(
              relayService: relay,
              circleManagerFactory: () async => _FakeCircleManager(),
              identitySecretBytes: () async => List.generate(32, (i) => i),
            ),
          ),
        ],
      );
      addTearDown(container.dispose);

      final result = await container.read(keyPackagePublisherProvider.future);

      expect(result, isA<KeyPackageMaintenanceHealthy>());
      expect((result as KeyPackageMaintenanceHealthy).canonicalOnRelays, 3);
    });

    test('a hard orchestration failure is NOT reported as healthy', () async {
      // The regression this whole change exists for. A circle-manager
      // factory that throws used to collapse into
      // `KeyPackageMaintenanceResult.empty()` — action `alreadyHealthy`,
      // zero counters — which is exactly the value a genuinely-nothing-to-do
      // tick produced. The provider then reported it as a non-failure.
      final relay = _RecordingRelay();
      final container = ProviderContainer(
        overrides: [
          identityServiceProvider.overrideWithValue(
            _MockIdentityService(identityExists: true),
          ),
          maintenanceServiceProvider.overrideWithValue(
            MaintenanceService(
              relayService: relay,
              circleManagerFactory: () async =>
                  throw StateError('circle manager unavailable'),
              identitySecretBytes: () async => List.generate(32, (i) => i),
            ),
          ),
        ],
      );
      addTearDown(container.dispose);

      final result = await container.read(keyPackagePublisherProvider.future);

      expect(
        result,
        isNot(isA<KeyPackageMaintenanceHealthy>()),
        reason: 'a tick that never ran cannot report the account healthy',
      );
      expect(result, isA<KeyPackageMaintenanceFailed>());
      expect(
        (result as KeyPackageMaintenanceFailed).kind,
        KeyPackageFailureKind.tickErrored,
      );
    });

    test(
      're-runs when keyPackagePublisherInvalidatorProvider invalidates',
      () async {
        final relay = _RecordingRelay();
        final container = ProviderContainer(
          overrides: [
            identityServiceProvider.overrideWithValue(
              _MockIdentityService(identityExists: true),
            ),
            maintenanceServiceProvider.overrideWithValue(
              MaintenanceService(
                relayService: relay,
                circleManagerFactory: () async => _FakeCircleManager(),
                identitySecretBytes: () async => List.generate(32, (i) => i),
              ),
            ),
          ],
        );
        addTearDown(container.dispose);

        await container.read(keyPackagePublisherProvider.future);
        expect(relay.kpCalls, 1);

        container.read(keyPackagePublisherInvalidatorProvider.notifier).state++;
        container.invalidate(keyPackagePublisherProvider);
        await container.read(keyPackagePublisherProvider.future);

        expect(relay.kpCalls, 2);
      },
    );

    test(
      'the tick line states magnitudes, never an exact relay tally',
      () async {
        // This `debugPrint` is the ONLY report the provider makes of a tick,
        // and it interpolates the outcome whole — so the outcome's own
        // `toString()` is a log line, and Rule 15 forbids an exact count of
        // the account's relays reaching it.
        final logs = LogCapture.install();
        final relay = _RecordingRelay()
          ..kpResult = const KeyPackageMaintenancePublished(
            relaysAcked: 7,
            respondersProbed: 7,
            relayErrors: 7,
          );
        final container = ProviderContainer(
          overrides: [
            identityServiceProvider.overrideWithValue(
              _MockIdentityService(identityExists: true),
            ),
            maintenanceServiceProvider.overrideWithValue(
              MaintenanceService(
                relayService: relay,
                circleManagerFactory: () async => _FakeCircleManager(),
                identitySecretBytes: () async => List.generate(32, (i) => i),
              ),
            ),
          ],
        );
        addTearDown(container.dispose);

        await container.read(keyPackagePublisherProvider.future);

        logs
          ..assertContains('[KeyPackage] maintain tick: ')
          ..assertContains('acked: 5+')
          ..assertContains('responders: 5+')
          ..assertContains('relayErrors: 5+');
        expect(
          logs.joined,
          isNot(contains('7')),
          reason: 'seven acking relays must reach the log as a magnitude only',
        );
      },
    );
  });
}
