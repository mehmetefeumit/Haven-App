/// Every start of the sharing task re-arms the WorkManager catch-up, and only
/// a start the system-start gate lets run.
///
/// A catch-up run that reads the user's Stop cancels the catch-up (owner
/// decision 2026-12-12), and the UI isolate's registration may not run again
/// after a re-open, so a start that ends the Stop must arm it again. A start
/// the gate refuses is not one: the user's choice still holds, and arming
/// there would undo the cancel.
library;

import 'package:flutter/services.dart';
import 'package:flutter_foreground_task/flutter_foreground_task.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:haven/src/constants/location.dart';
import 'package:haven/src/services/background_catchup_worker.dart';
import 'package:haven/src/services/background_location_task.dart';
import 'package:haven/src/services/background_resume_gate.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:workmanager/workmanager.dart';

import '../helpers/log_capture.dart';

const _channel = MethodChannel('haven.app/background_location');

/// An npub-shaped identifier planted where a careless log line would print it.
const _planted =
    'npub1qe3e5wrvnsgpggtkytxteaqfprz0rgxr8c3l34kk3a9t7e2l3acslezefe';

/// Records what reaches the WorkManager plugin.
class _RecordingWorkmanager extends WorkmanagerPlatform {
  final List<String> calls = [];
  final List<(String, ExistingPeriodicWorkPolicy?, ForegroundServiceConfig?)>
  periodic = [];

  @override
  Future<void> initialize(
    Function callbackDispatcher, {
    bool isInDebugMode = false,
  }) async => calls.add('initialize');

  @override
  Future<void> registerPeriodicTask(
    String uniqueName,
    String taskName, {
    Duration? frequency,
    Duration? flexInterval,
    Map<String, dynamic>? inputData,
    Duration? initialDelay,
    Constraints? constraints,
    ExistingPeriodicWorkPolicy? existingWorkPolicy,
    BackoffPolicy? backoffPolicy,
    Duration? backoffPolicyDelay,
    String? tag,
    ForegroundServiceConfig? foregroundServiceConfig,
  }) async {
    calls.add('registerPeriodicTask');
    periodic.add((uniqueName, existingWorkPolicy, foregroundServiceConfig));
  }
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  group('BackgroundLocationTaskHandler.onStart', () {
    late int arms;
    late bool identity;
    late bool allTime;

    setUp(() {
      arms = 0;
      identity = true;
      allTime = true;
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
          .setMockMethodCallHandler(
            _channel,
            (call) async => call.method == 'status'
                ? {
                    'required': true,
                    'granted': allTime,
                    'foregroundGranted': true,
                  }
                : null,
          );
      addTearDown(
        () => TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
            .setMockMethodCallHandler(_channel, null),
      );
    });

    BackgroundLocationTaskHandler handler({Future<void> Function()? arm}) =>
        BackgroundLocationTaskHandler()
          ..overrideSystemStartGate = SystemStartGate(
            identityStored: () async => identity,
            stopService: () async {},
          )
          ..overrideArmBackgroundCatchup = arm ?? () async => arms++;

    Map<String, Object> consented({bool sharingOn = true, int? version}) => {
      kBackgroundSharingKey: sharingOn,
      kLocationDisclosureAcceptedKey: true,
      kLocationDisclosureBackgroundAcceptedKey: true,
      kLocationDisclosureBackgroundVersionKey:
          version ?? kAndroidBackgroundDisclosureVersion,
    };

    for (final starter in TaskStarter.values) {
      test('a start the gate lets run ($starter) arms the catch-up once, '
          'even when the bring-up then fails', () async {
        SharedPreferences.setMockInitialValues(consented());
        final logs = LogCapture.install();

        await handler().onStart(DateTime(2026), starter);

        expect(arms, 1);
        // No Rust library on a test host: the bring-up fails at the bridge,
        // after the arm.
        logs.assertContains('[BackgroundTask] onStart FAILED');
      });
    }

    for (final (label, setup) in <(String, void Function())>[
      (
        'sharing off',
        () =>
            SharedPreferences.setMockInitialValues(consented(sharingOn: false)),
      ),
      (
        'an older disclosure',
        () => SharedPreferences.setMockInitialValues(consented(version: 1)),
      ),
      ('no "Allow all the time"', () => allTime = false),
      ('no identity', () => identity = false),
    ]) {
      test('a system start the gate refuses ($label) never arms it', () async {
        SharedPreferences.setMockInitialValues(consented());
        setup();

        await handler().onStart(DateTime(2026), TaskStarter.system);

        expect(arms, 0);
        final prefs = await SharedPreferences.getInstance();
        expect(
          prefs.getBool(kBackgroundIdleKey),
          isNull,
          reason: 'the gate refused the start, so nothing after it ran',
        );
      });
    }

    for (final (label, arm) in <(String, Future<void> Function())>[
      (
        'an arm that fails',
        () async =>
            throw PlatformException(code: 'init-required', message: _planted),
      ),
      ('an arm that throws at once', () => throw StateError(_planted)),
    ]) {
      test('$label does not fail the start, and logs its type only', () async {
        SharedPreferences.setMockInitialValues(consented());
        final logs = LogCapture.install();

        await handler(arm: arm).onStart(DateTime(2026), TaskStarter.system);
        await pumpEventQueue();

        final prefs = await SharedPreferences.getInstance();
        expect(
          prefs.getBool(kBackgroundIdleKey),
          isFalse,
          reason: 'the start went on to its bring-up',
        );
        logs
          ..assertContains('[BackgroundTask] catch-up arm failed:')
          ..assertNoNeedles([_planted]);
      });
    }
  });

  group('armBackgroundCatchup', () {
    late WorkmanagerPlatform original;
    late _RecordingWorkmanager plugin;

    setUp(() {
      // The facade picks the host's platform once, at its first
      // construction; built first, it can no longer replace the recorder.
      Workmanager();
      original = WorkmanagerPlatform.instance;
      plugin = _RecordingWorkmanager();
      WorkmanagerPlatform.instance = plugin;
      addTearDown(() => WorkmanagerPlatform.instance = original);
    });

    test('on Android registers the catch-up, UPDATE, and never initializes: '
        "the UI isolate's stored dispatcher stays the one that runs", () async {
      await armBackgroundCatchup(isAndroid: true);

      expect(plugin.calls, ['registerPeriodicTask']);
      expect(plugin.periodic, [
        // No foreground-service config: Haven runs no long-running worker.
        // Never keep, which leaves a job a kill lost unregistered, nor
        // replace, which pushes the next run back; ResumeWatchdogArmTest.kt
        // holds UPDATE to both on a real WorkManager.
        (kBackgroundCatchupTaskName, ExistingPeriodicWorkPolicy.update, null),
      ]);
    });

    test('off Android does nothing', () async {
      await armBackgroundCatchup(isAndroid: false);
      // The host is not Android, so the default reads the same.
      await armBackgroundCatchup();

      expect(plugin.calls, isEmpty);
    });

    test('with the catch-up rolled back does nothing', () async {
      await armBackgroundCatchup(catchupEnabled: false, isAndroid: true);

      expect(plugin.calls, isEmpty);
    });
  });
}
