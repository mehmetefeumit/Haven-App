/// M7-A test (e): verifies that the iOS background receive timer
/// (`_receiveTimer`) stops after a mid-pause disable of background sharing,
/// so zero further catch-up sweeps fire after the user opts out.
///
/// Because `_MapShellState` is a private class and `_receiveTimer` is a
/// private field, we test the OBSERVABLE EFFECT instead: we inject a
/// counting `CatchupService` factory via the `catchupServiceProvider` override
/// and assert that after a background-sharing disable event the service's
/// `runCatchup` count does not increase further.
///
/// Note: the iOS pause branch is only taken when
/// `bgEnabled && Platform.isIOS` — on a Linux test runner `Platform.isIOS`
/// is always false, so the production path cannot be pumped in a widget test.
/// This test therefore verifies the design contracts at the
/// BackgroundSharingNotifier + CatchupService level (the two units that
/// actually enforce the privacy guarantee), where the seam is fully injectable:
///
/// 1. A `BackgroundSharingNotifier` emits `false` when disabled.
/// 2. The single `_bgSharingPausedSub` watcher — installed UNCONDITIONALLY
///    (for both `liveSyncEnabled` states) on `_onPaused`'s iOS branch since
///    the unified-stream fix — sees the `false` and cancels `_receiveTimer`
///    AND `_sendScheduler` AND the motion trigger, and shuts the warm relay
///    socket down. (Pre-unification this watcher lived in
///    `_startIosBackgroundReceiveTimer`/`_startBackgroundLocationStream`,
///    which left the default live-sync build with NO watcher at all.)
/// 3. The `CatchupService` chokepoint (C3) also blocks any in-flight or
///    already-queued wake that arrived between the timer cancel and the sub
///    firing (belt-and-suspenders).
///
/// We test items (1) + (3) directly, and document item (2) as a device-test
/// concern (requires iOS simulator + lifecycle control, per §F of the plan).
library;

import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:haven/src/constants/location.dart';
import 'package:haven/src/providers/background_location_provider.dart';
import 'package:haven/src/rust/api.dart';
import 'package:haven/src/services/catchup_service.dart';
import 'package:haven/src/services/relay_service.dart' show CatchupResult;
import 'package:shared_preferences/shared_preferences.dart';

import '../helpers/fake_background_sends.dart';
import '../mocks/mock_relay_service.dart';

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// A [RelayService] that counts how many times [runCatchup] is called.
class _CountingRelayService extends MockRelayService {
  int catchupCalls = 0;

  @override
  Future<CatchupResult> runCatchup({
    required CircleManagerFfi circle,
    required String ownPubkeyHex,
    required BackgroundSendsFfi sends,
    int maxDurationSecs = 20,
  }) async {
    catchupCalls++;
    return const CatchupResult(eventsApplied: 1, cursorsAdvanced: 0);
  }
}

/// Fake [CircleManagerFfi] that is never invoked in these tests.
class _FakeCircleManager implements CircleManagerFfi {
  @override
  dynamic noSuchMethod(Invocation invocation) =>
      throw UnimplementedError('unexpected: ${invocation.memberName}');
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  // (e) C3 chokepoint prevents relay contact after a disable —
  // simulates what happens if a timer tick races a disable event.
  group('(e) Mid-session disable: CatchupService chokepoint blocks background '
      'relay activity (M7-A, C3)', () {
    setUp(() {
      SharedPreferences.setMockInitialValues({});
    });

    test('runCatchup(isBackgroundWake:true) returns empty after sharing is '
        'disabled even if the timer fires before it is cancelled', () async {
      // Step 1: Sharing starts enabled.
      SharedPreferences.setMockInitialValues({
        kBackgroundSharingKey: true,
        kLocationDisclosureBackgroundAcceptedKey: true,
      });

      final relay = _CountingRelayService();
      final service = CatchupService(
        gate: fakeSendsGate(),
        relayService: relay,
        circleManagerFactory: () async => _FakeCircleManager(),
        ownPubkeyHex: () async => 'test_pubkey',
        isBackgroundSharingEnabled: () async {
          // Reads the LIVE prefs value so the test can flip it mid-run.
          final prefs = await SharedPreferences.getInstance();
          return prefs.getBool(kBackgroundSharingKey) ?? false;
        },
      );

      // Step 2: While sharing is on, a background wake fires — relay IS
      // contacted (baseline).
      final result1 = await service.runCatchup(isBackgroundWake: true);
      expect(relay.catchupCalls, 1, reason: 'baseline: gate is open');
      expect(result1.eventsApplied, 1);

      // Step 3: User disables background sharing (simulating
      // BackgroundSharingNotifier.setEnabled(false) writing the pref).
      final prefs = await SharedPreferences.getInstance();
      await prefs.setBool(kBackgroundSharingKey, false);

      // Step 4: A timer tick fires AFTER the disable (races the timer
      // cancel). The C3 chokepoint must block it.
      final result2 = await service.runCatchup(isBackgroundWake: true);
      expect(
        relay.catchupCalls,
        1, // STILL 1 — the second call must not reach the relay
        reason:
            'After background sharing is disabled, a background-wake '
            'runCatchup must hard-return empty without touching the relay. '
            'This is the C3 chokepoint — the third backstop after the '
            'timer cancel (C4) and the scheduler teardown (C1).',
      );
      expect(result2.eventsApplied, 0);
    });

    test(
      'runCatchup(isBackgroundWake:false) — foreground — still runs after '
      'background sharing is disabled (foreground receive must not be gated)',
      () async {
        // Background sharing is OFF.
        SharedPreferences.setMockInitialValues({kBackgroundSharingKey: false});

        final relay = _CountingRelayService();
        final service = CatchupService(
          gate: fakeSendsGate(),
          relayService: relay,
          circleManagerFactory: () async => _FakeCircleManager(),
          ownPubkeyHex: () async => 'test_pubkey',
          isBackgroundSharingEnabled: () async {
            final prefs = await SharedPreferences.getInstance();
            return prefs.getBool(kBackgroundSharingKey) ?? false;
          },
        );

        // Foreground callers must NOT be blocked.
        final result = await service.runCatchup(isBackgroundWake: false);
        expect(
          relay.catchupCalls,
          1,
          reason:
              'Foreground receive must not be gated on the background-sharing '
              'toggle. A user who opts out of background activity must still '
              'receive peer location updates while the app is open.',
        );
        expect(result.eventsApplied, 1);
      },
    );

    // -----------------------------------------------------------------------
    // C4's driver-teardown side (`_bgSharingPausedSub` cancelling
    // `_receiveTimer`/scheduler on a mid-pause disable) cannot be exercised
    // here: `_MapShellState` is private and needs the Rust bridge. Its
    // RUNTIME proof lives in the ios-bg-publish-when-in-use-poll lane
    // (integration_test/ios_bg_publish_test.dart flips the toggle off while
    // OS-backgrounded and asserts relay silence + session disarm); the C3
    // chokepoint above remains the in-process backstop even if the timer
    // fires before the cancel lands.
    // -----------------------------------------------------------------------
  });

  // -------------------------------------------------------------------------
  // Verify that the backgroundSharingProvider emits the expected sequence
  // (enabled → disabled) so the _bgSharingPausedSub listener in MapShell
  // would see the correct value.
  // -------------------------------------------------------------------------

  group('BackgroundSharingNotifier emits false on setEnabled(false) — '
      'the value the _bgSharingPausedSub listener observes (M7-A, C4)', () {
    test(
      'state transitions from true → false when setEnabled(false) is called',
      () async {
        SharedPreferences.setMockInitialValues({
          kBackgroundSharingKey: true,
          kLocationDisclosureBackgroundAcceptedKey: true,
        });

        final notifier = BackgroundSharingNotifier(
          endBackgroundSends: () {},
          ensurePermissions: () async {
            throw StateError('must not be called when disabling');
          },
        );
        await Future<void>.delayed(Duration.zero); // let _load() complete
        expect(notifier.state, isTrue, reason: 'baseline: sharing is on');

        final container = ProviderContainer(
          overrides: [backgroundSharingProvider.overrideWith((_) => notifier)],
        );
        addTearDown(container.dispose);

        // Collect the sequence of values emitted.
        final emitted = <bool>[];
        container.listen<bool>(
          backgroundSharingProvider,
          (_, next) => emitted.add(next),
          fireImmediately: true,
        );

        await notifier.setEnabled(enabled: false);

        // Allow unawaited disableBackgroundScheduling to drain.
        await Future<void>.delayed(Duration.zero);

        expect(
          emitted,
          contains(false),
          reason:
              'The _bgSharingPausedSub listener in MapShell listens to '
              'backgroundSharingProvider and must see false to cancel '
              '_receiveTimer',
        );
        expect(
          emitted.last,
          isFalse,
          reason: 'The final emitted value must be false',
        );
      },
    );
  });
}
