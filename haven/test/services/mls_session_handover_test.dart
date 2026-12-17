/// Behavioural coverage for the UI isolate's recovery from a
/// foreground-service-held MLS guard.
///
/// The failure being recovered from is total and permanent: the service takes
/// the Rule-14 guard at a cold `onStart`, the UI's own initialisation retries
/// forever against it, and the user gets no circles, no map, no publishing and
/// no receiving until they toggle background sharing off or the process dies.
///
/// Every dependency is injected, so all of this runs without the plugin, the
/// Rust bridge, or a real service.
library;

import 'dart:io';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:haven/src/constants/location.dart';
import 'package:haven/src/services/background_location_manager.dart';
import 'package:haven/src/services/mls_session_handover.dart';
import 'package:shared_preferences/shared_preferences.dart';

import '../helpers/log_capture.dart';

void main() {
  final binding = TestWidgetsFlutterBinding.ensureInitialized();

  group('appIsForegrounded (the real predicate)', () {
    // Every other test here injects this seam, so without a direct test the
    // shared implementation is never exercised — and it now also backs the
    // maintenance scheduler's own foreground gate, so drift would silently
    // disable both.

    tearDown(
      () => binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed),
    );

    testWidgets('a paused app is not foregrounded', (tester) async {
      // Deliberately no pump: `paused` disables frame scheduling, so pumping
      // here would deadlock. Only the predicate is under test.
      binding.handleAppLifecycleStateChanged(AppLifecycleState.paused);
      expect(
        appIsForegrounded(),
        isFalse,
        reason: 'this is what stops a background maintenance tick from '
            'stopping the user\'s foreground service',
      );
    });

    testWidgets('a resumed app is foregrounded', (tester) async {
      binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
      expect(appIsForegrounded(), isTrue);
    });

    testWidgets('detached is not foregrounded', (tester) async {
      binding.handleAppLifecycleStateChanged(AppLifecycleState.detached);
      expect(appIsForegrounded(), isFalse);
    });
  });

  /// Drives the handover with recorded calls, a scripted guard and a
  /// scripted release wait.
  ///
  /// [held] answers the one registry read. [releases] is consumed one entry
  /// per `waitForRelease` call, in order: `true` released, `false` the bound
  /// passed, `null` the wait threw. No clock is involved: a wait ends when
  /// its script says so.
  Future<
    ({
      HandoverOutcome outcome,
      List<String> calls,
      int stops,
      int restarts,
      List<Duration> waits,
    })
  >
  run({
    bool held = true,
    List<bool?> releases = const [true],
    bool backgroundSharingEnabled = true,
    bool Function()? foregrounded,
    bool stopThrows = false,
    bool restartThrows = false,
    SessionYield? Function(List<String> calls)? yieldRequest,
    void Function(String call)? onCall,
    Duration timeout = handoverTimeout,
  }) async {
    final calls = <String>[];
    void note(String call) {
      calls.add(call);
      onCall?.call(call);
    }

    final waits = <Duration>[];
    var stops = 0;
    var restarts = 0;

    final outcome = await requestSessionHandover(
      dataDir: '/data/haven',
      isSessionLive: (_) async {
        note('held?');
        return held;
      },
      waitForRelease: (_, bound) async {
        note('wait');
        final answer = releases[waits.length];
        waits.add(bound);
        if (answer == null) throw Exception('the wait cannot answer');
        return answer;
      },
      stopService: () async {
        note('stop');
        stops++;
        if (stopThrows) throw Exception('stop failed');
      },
      restartService: () async {
        note('restart');
        restarts++;
        if (restartThrows) throw Exception('restart failed');
      },
      backgroundSharingEnabled: backgroundSharingEnabled,
      yieldRequest: yieldRequest?.call(calls),
      isForegrounded: foregrounded ?? () => true,
      timeout: timeout,
    );

    return (
      outcome: outcome,
      calls: calls,
      stops: stops,
      restarts: restarts,
      waits: waits,
    );
  }

  /// A yield request whose two halves are recorded in the run's call list.
  SessionYield Function(List<String>) recordedYield({
    bool stampThrows = false,
    bool signalThrows = false,
    void Function()? duringStamp,
  }) =>
      (calls) => SessionYield(
        stampForeground: () async {
          calls.add('stamp');
          duringStamp?.call();
          if (stampThrows) throw Exception('preferences unavailable');
        },
        signal: () {
          calls.add('signal');
          if (signalThrows) throw Exception('no task');
        },
      );

  group('background maintenance must not stop the service', () {
    // The defect this closes. `initialize()` is reached from the KeyPackage and
    // relay-list maintenance ticks, which — unlike every MapShell timer — keep
    // running while the app is paused. Ungated, a tick roughly 30 minutes into
    // any backgrounded session would take the session back from the foreground
    // service and silently end background location publishing.

    test('a backgrounded open never touches the service', () async {
      final r = await run(
        foregrounded: () => false,
        yieldRequest: recordedYield(),
      );
      expect(r.outcome, HandoverOutcome.backgrounded);
      expect(
        r.calls,
        isEmpty,
        reason:
            'the foreground check must come FIRST — cheapest, and it '
            'decides whether any of this applies. A routine background task '
            'can wait for the next foreground; the user\'s location sharing '
            'cannot be spent on it, by a stop or by a request to give the '
            'session back',
      );
    });

    test('an app that went away during the guard check never touches the '
        'service', () async {
      // The check reads the registry over FFI: the user can leave meanwhile,
      // and what is left of the open is then background maintenance.
      var foregrounded = true;
      final r = await run(
        foregrounded: () => foregrounded,
        yieldRequest: recordedYield(),
        onCall: (call) {
          if (call == 'held?') foregrounded = false;
        },
      );
      expect(r.outcome, HandoverOutcome.backgrounded);
      expect(
        r.calls,
        ['held?'],
        reason:
            'background sharing stopped, or its session asked back, for an '
            'app that is no longer in front',
      );
    });

    test('the same conditions DO recover in the foreground', () async {
      // The counterpart: without this the gate could be satisfied by never
      // recovering at all.
      final r = await run();
      expect(r.outcome, HandoverOutcome.released);
      expect(r.stops, 1);
    });
  });

  group('the guard is not held', () {
    test('nothing is stopped or restarted', () async {
      // A failure with a free guard is something a handover cannot fix — a
      // locked keyring, a full disk. Stopping the service would cost the user
      // background sharing for nothing.
      final r = await run(held: false);
      expect(r.outcome, HandoverOutcome.notHeld);
      expect(r.calls, ['held?'], reason: 'the service must not be touched');
    });

    test('where the service can be asked, a free guard is worth the one '
        'retry and nothing else', () async {
      // The resume asks the service before any open, so the guard that failed
      // this open may have been given back by the time it is read. Reported
      // as not held, that open would fail beside a session nobody holds.
      final r = await run(held: false, yieldRequest: recordedYield());
      expect(r.outcome, HandoverOutcome.released);
      expect(r.calls, [
        'held?',
      ], reason: 'nothing is stamped, asked, waited for or stopped for it');
    });
  });

  group('the guard is held', () {
    test('the service is stopped and the release is waited for', () async {
      // The guard is freed by the service's onDestroy well after the stop
      // call returns, so the stop returning is not evidence the guard is
      // free: the registry's release is.
      final r = await run();
      expect(r.outcome, HandoverOutcome.released);
      expect(
        r.calls,
        ['held?', 'stop', 'wait', 'restart'],
        reason:
            'the stop call returning is not evidence the guard is free — '
            'onDestroy drains an in-flight publish first',
      );
    });

    test('a guard that is never released times out rather than hanging, at '
        'the bound it was given', () async {
      final r = await run(
        releases: [false],
        timeout: const Duration(seconds: 2),
      );
      expect(r.outcome, HandoverOutcome.timedOut);
      expect(
        r.waits,
        [const Duration(seconds: 2)],
        reason:
            'the wait must be bounded — this runs while the user is '
            'looking at a blank map',
      );
    });

    test('the stop is waited out for the whole teardown bound', () async {
      // Giving up sooner abandons a service that was going to comply.
      final r = await run();
      expect(r.waits, [handoverTimeout]);
    });

    test('a failed stop is reported and not waited on', () async {
      final r = await run(stopThrows: true);
      expect(r.outcome, HandoverOutcome.stopFailed);
      expect(
        r.waits,
        isEmpty,
        reason: 'nothing was asked to release, so there is nothing to wait for',
      );
      expect(r.restarts, 0);
    });

    test('a wait that cannot answer is not read as a released guard', () async {
      // The dangerous direction: treating "cannot tell" as "free" would make
      // the caller retry the open against a guard that is still held, burning
      // its one attempt.
      final r = await run(releases: [null]);
      expect(r.outcome, HandoverOutcome.timedOut);
    });
  });

  group('the user setting is not changed by the recovery', () {
    test('the service is restarted when background sharing is on', () async {
      // Leaving it stopped would silently give the user less than they asked
      // for. The pause is bounded by the handover, not permanent.
      final r = await run();
      expect(r.restarts, 1);
    });

    test('it is restarted even when the guard never cleared', () async {
      // The recovery failing is no reason to leave background sharing off.
      final r = await run(releases: [false]);
      expect(r.outcome, HandoverOutcome.timedOut);
      expect(r.restarts, 1);
    });

    test('it is restarted even when the wait could not answer', () async {
      final r = await run(releases: [null]);
      expect(r.restarts, 1);
    });

    test('it is NOT restarted when background sharing is off', () async {
      // Starting a location service the user has disabled would be a privacy
      // regression, not a recovery.
      final r = await run(backgroundSharingEnabled: false);
      expect(r.restarts, 0);
      expect(
        r.outcome,
        HandoverOutcome.released,
        reason: 'the handover itself still succeeds',
      );
    });

    test('a failed restart does not mask a successful handover', () async {
      final r = await run(restartThrows: true);
      expect(
        r.outcome,
        HandoverOutcome.released,
        reason: 'the UI can open its session now, which is the point',
      );
    });
  });

  group('the service is asked to stop exactly once', () {
    test('waiting does not re-issue the stop', () async {
      // A second stop would fight the restart and thrash the notification.
      final r = await run(
        releases: [false, true],
        yieldRequest: recordedYield(),
      );
      expect(r.stops, 1);
      expect(r.restarts, 1);
    });
  });

  group('the service is asked to give the session back before it is '
      'stopped', () {
    test('a service that gives it back is neither stopped nor '
        'restarted', () async {
      final r = await run(yieldRequest: recordedYield());
      expect(r.outcome, HandoverOutcome.released);
      expect(
        r.calls,
        ['held?', 'stamp', 'signal', 'wait'],
        reason:
            'the request follows the stamp it depends on, and the release '
            'is waited for rather than assumed',
      );
      expect(r.waits, [sessionYieldTimeout]);
    });

    test('the stop is the fallback once the yield bound has passed, and is '
        'waited out for its own whole bound', () async {
      final r = await run(
        releases: [false, true],
        yieldRequest: recordedYield(),
      );
      expect(r.outcome, HandoverOutcome.released);
      expect(r.calls, [
        'held?',
        'stamp',
        'signal',
        'wait',
        'stop',
        'wait',
        'restart',
      ]);
      expect(r.waits, [
        sessionYieldTimeout,
        handoverTimeout,
      ], reason: "the worst case is the yield bound plus the stop's own");
    });

    test('a yield wait that cannot answer falls back to the stop', () async {
      final r = await run(
        releases: [null, true],
        yieldRequest: recordedYield(),
      );
      expect(r.outcome, HandoverOutcome.released);
      expect(r.stops, 1);
    });

    test('a stamp that cannot be written sends no request and goes '
        'straight to the stop', () async {
      // The service gives nothing back without a fresh stamp, so waiting for
      // it would spend the yield bound on a request it will refuse.
      final r = await run(yieldRequest: recordedYield(stampThrows: true));
      expect(r.calls, ['held?', 'stamp', 'stop', 'wait', 'restart']);
      expect(r.waits, [handoverTimeout]);
    });

    test('a request that cannot be sent goes straight to the stop', () async {
      final r = await run(yieldRequest: recordedYield(signalThrows: true));
      expect(r.calls, ['held?', 'stamp', 'signal', 'stop', 'wait', 'restart']);
    });

    test('an app that left while the stamp was written sends no request '
        'and stops nothing', () async {
      // The pause that followed has cleared the stamp and handed publishing
      // to the service: a request now would ask for the session of a service
      // that owns it.
      var foregrounded = true;
      final r = await run(
        foregrounded: () => foregrounded,
        yieldRequest: recordedYield(duringStamp: () => foregrounded = false),
      );
      expect(r.outcome, HandoverOutcome.backgrounded);
      expect(r.calls, ['held?', 'stamp']);
    });

    test('an app that left during the yield wait is not followed by a '
        'stop', () async {
      var foregrounded = true;
      final r = await run(
        releases: [false],
        foregrounded: () => foregrounded,
        yieldRequest: recordedYield(),
        onCall: (call) {
          if (call == 'wait') foregrounded = false;
        },
      );
      expect(r.outcome, HandoverOutcome.backgrounded);
      expect(
        r.calls,
        ['held?', 'stamp', 'signal', 'wait'],
        reason:
            'the stop is for a user looking at a blank map, and nobody is '
            'looking',
      );
    });
  });

  group('what a failed request or wait logs', () {
    test('is its type, never what it said', () async {
      // An FFI or plugin failure can carry a group id or a relay address in
      // its text (Rule 15).
      const planted = 'wss://planted.relay.example/group-0badc0ffee';
      final log = LogCapture.install();

      await requestSessionHandover(
        dataDir: '/data/planted-data-dir',
        isSessionLive: (_) async => true,
        waitForRelease: (_, _) async => throw StateError(planted),
        stopService: () async {},
        restartService: () async {},
        backgroundSharingEnabled: false,
        yieldRequest: SessionYield(
          stampForeground: () async => throw StateError(planted),
          signal: () {},
        ),
        isForegrounded: () => true,
      );

      log
        ..assertContains('[Handover] yield request failed')
        ..assertContains('[Handover] release wait failed')
        ..assertNoNeedles([planted, '/data/planted-data-dir']);
    });
  });

  group('the yield bound', () {
    test('is what a teardown is allowed after its drain, and no more', () {
      // The drain itself is left to the stop, which can cut a cycle's waits
      // short; a service that lives on cannot.
      expect(
        sessionYieldTimeout,
        handoverTimeout - kBackgroundTeardownDrainBudget,
      );
      expect(sessionYieldTimeout, lessThan(kBackgroundTeardownDrainBudget));
    });
  });

  group('off Android there is no service to ask', () {
    setUp(() => SharedPreferences.setMockInitialValues({}));

    test('no request exists for iOS', () {
      expect(BackgroundLocationManager.sessionYield(isAndroid: false), isNull);
    });

    test('without one the handover stamps nothing, signals nothing and '
        'waits once: the stop and its wait, as before', () async {
      final r = await run(releases: [false]);
      expect(r.calls, ['held?', 'stop', 'wait', 'restart']);
      expect(r.waits, [handoverTimeout]);
      expect(r.outcome, HandoverOutcome.timedOut);
    });

    test('the Android request writes a stamp the service reads as a '
        'foreground in front', () async {
      final request = BackgroundLocationManager.sessionYield(isAndroid: true)!;
      expect(await BackgroundLocationManager.isForegroundActive(), isFalse);
      await request.stampForeground();
      expect(await BackgroundLocationManager.isForegroundActive(), isTrue);
    });

    test('and its signal is the resumed one, alone', () async {
      const channel = MethodChannel('flutter_foreground_task/methods');
      final messenger =
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
      final sent = <Object?>[];
      messenger.setMockMethodCallHandler(channel, (call) async {
        sent.add(call.arguments);
        return null;
      });
      addTearDown(() => messenger.setMockMethodCallHandler(channel, null));

      BackgroundLocationManager.sessionYield(isAndroid: true)!.signal();
      await pumpEventQueue();

      expect(
        sent,
        [kForegroundResumedSignal],
        reason:
            'the service gives the session back on the signal the resume '
            'already sends: one request, one meaning',
      );
    });

    test('the circle service is given the request for the platform it '
        'runs on', () {
      // The provider cannot be driven to its handover on the host: the open
      // that precedes it needs the bridge.
      final provider = File(
        'lib/src/providers/service_providers.dart',
      ).readAsStringSync().replaceAll(RegExp(r'\s+'), ' ');
      expect(
        provider,
        contains(
          'yieldRequest: BackgroundLocationManager.sessionYield( '
          'isAndroid: defaultTargetPlatform == TargetPlatform.android, )',
        ),
      );
      expect(
        provider,
        contains(
          'Future<bool> waitForRelease(String dataDir, Duration bound) => '
          'waitForSessionRelease(dataDir: dataDir, timeoutMs: '
          'bound.inMilliseconds);',
        ),
        reason: "the wait is the registry's own, at the bound it is given",
      );
      expect(
        provider,
        contains(
          'isSessionLive: (dir) => isSessionLive(dataDir: dir), '
          'waitForRelease: waitForRelease,',
        ),
      );
    });
  });
}
