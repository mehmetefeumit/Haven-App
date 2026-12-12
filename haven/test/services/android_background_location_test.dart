// The Dart half of the `haven.app/background_location` contract: what the
// Kotlin side answers, and what Haven makes of an answer it cannot read.
import 'package:flutter/services.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:haven/src/providers/background_location_provider.dart';
import 'package:haven/src/services/android_background_location.dart';

import '../helpers/log_capture.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  const channel = MethodChannel(
    MethodChannelAndroidBackgroundLocation.channelName,
  );
  const api = MethodChannelAndroidBackgroundLocation();
  late List<String> calls;

  void answer(Object? Function(MethodCall call) reply) {
    calls = [];
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(channel, (call) async {
          calls.add(call.method);
          return reply(call);
        });
  }

  tearDown(
    () => TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(channel, null),
  );

  test('the channel name is the one the Kotlin side registers', () {
    expect(
      MethodChannelAndroidBackgroundLocation.channelName,
      'haven.app/background_location',
    );
  });

  group('status', () {
    test('reads required, granted and the OS label', () async {
      answer(
        (_) => <String, Object?>{
          'required': true,
          'granted': false,
          'optionLabel': 'Allow all the time',
        },
      );
      final status = await api.status();
      expect(status.required, isTrue);
      expect(status.granted, isFalse);
      expect(status.optionLabel, 'Allow all the time');
      expect(status.missing, isTrue);
      expect(calls, ['status']);
    });

    test('Android 10 and below: nothing is missing', () async {
      answer((_) => <String, Object?>{'required': false, 'granted': false});
      final status = await api.status();
      expect(status.missing, isFalse);
      expect(status.granted, isTrue);
    });

    // Fail closed: an over-warning, never a false "you're fine" to a user
    // whose sharing cannot start again by itself after a reboot.
    for (final (label, reply) in <(String, Object? Function(MethodCall))>[
      ('a platform error', (_) => throw PlatformException(code: 'boom')),
      ('no reply', (_) => null),
      ('a mistyped reply', (_) => <String, Object?>{'required': 'yes'}),
      ('a missing key', (_) => <String, Object?>{'required': true}),
    ]) {
      test('$label reads as missing', () async {
        answer(reply);
        final status = await api.status();
        expect(status.required, isTrue);
        expect(status.granted, isFalse);
      });
    }

    test('no native handler reads as missing', () async {
      final status = await const MethodChannelAndroidBackgroundLocation(
        channel: MethodChannel('haven.test/unregistered'),
      ).status();
      expect(status.missing, isTrue);
    });

    test(
      'reads the foreground grant; absent or mistyped is not held',
      () async {
        // Only a held foreground grant lets the disclosure promise the page
        // Android opens next; anything else must not.
        for (final (value, held) in <(Object?, bool)>[
          (true, true),
          (false, false),
          (null, false),
          ('true', false),
        ]) {
          answer(
            (_) => <String, Object?>{
              'required': true,
              'granted': false,
              'foregroundGranted': ?value,
            },
          );
          expect(
            (await api.status()).foregroundGranted,
            held,
            reason: '$value',
          );
        }
        answer((_) => throw PlatformException(code: 'boom'));
        expect((await api.status()).foregroundGranted, isFalse);
      },
    );

    test("reads whether an update resumes sharing; only the platform's "
        'own false says it does not', () async {
      // Copy saying sharing stays stopped when it restarts is the dangerous
      // error, so nothing but Android 11-13's explicit false selects it.
      for (final (value, resumes) in <(Object?, bool)>[
        (true, true),
        (false, false),
        (null, true),
        ('true', true),
      ]) {
        answer(
          (_) => <String, Object?>{
            'required': true,
            'granted': true,
            'resumesAfterUpdate': ?value,
          },
        );
        expect(
          (await api.status()).resumesAfterUpdate,
          resumes,
          reason: '$value',
        );
      }
      answer((_) => throw PlatformException(code: 'boom'));
      expect((await api.status()).resumesAfterUpdate, isTrue);
      expect(BackgroundLocationStatus.notRequired.resumesAfterUpdate, isTrue);
    });

    test('an empty label is no label', () async {
      answer(
        (_) => <String, Object?>{
          'required': true,
          'granted': false,
          'optionLabel': '',
        },
      );
      expect((await api.status()).optionLabel, isNull);
    });
  });

  group('request', () {
    test('answers whether the OS showed anything', () async {
      answer((call) => call.method == 'request' ? false : null);
      expect(await api.request(), isFalse);
      answer((call) => call.method == 'request' ? true : null);
      expect(await api.request(), isTrue);
    });

    test('a failed request showed nothing', () async {
      answer((_) => throw PlatformException(code: 'boom'));
      expect(await api.request(), isFalse);
    });
  });

  group('requestBackgroundLocation', () {
    test(
      're-reads the permission after the request rather than trusting it',
      () async {
        var granted = false;
        answer((call) {
          if (call.method == 'request') {
            granted = true;
            return true;
          }
          return <String, Object?>{'required': true, 'granted': granted};
        });
        final after = await requestBackgroundLocation(api);
        expect(after.granted, isTrue);
        expect(calls, ['request', 'status']);
      },
    );

    test('when Android showed nothing and it is still missing, opens app '
        'settings: its page will not appear again', () async {
      answer(
        (call) => call.method == 'request'
            ? false
            : <String, Object?>{'required': true, 'granted': false},
      );
      await requestBackgroundLocation(api);
      expect(calls, ['request', 'status', 'openAppSettings']);
    });

    test('a page the user declined is not followed by app settings', () async {
      answer(
        (call) => call.method == 'request'
            ? true
            : <String, Object?>{'required': true, 'granted': false},
      );
      await requestBackgroundLocation(api);
      expect(calls, ['request', 'status']);
    });
  });

  group('providers', () {
    test('off Android: nothing is required and no channel is called', () async {
      answer((_) => fail('the channel was called off Android'));
      final container = ProviderContainer(
        overrides: [platformIsAndroidProvider.overrideWithValue(false)],
      );
      addTearDown(container.dispose);
      final status = await container.read(
        backgroundLocationStatusProvider.future,
      );
      expect(status.required, isFalse);
      expect(status.missing, isFalse);
      expect(calls, isEmpty);
    });

    test('on Android the status comes from the channel', () async {
      answer((_) => <String, Object?>{'required': true, 'granted': true});
      final container = ProviderContainer(
        overrides: [platformIsAndroidProvider.overrideWithValue(true)],
      );
      addTearDown(container.dispose);
      final status = await container.read(
        backgroundLocationStatusProvider.future,
      );
      expect(status.granted, isTrue);
      expect(calls, ['status']);
    });
  });

  group('systemRestrictions', () {
    test('reads every field of the contract', () async {
      answer(
        (_) => <String, Object?>{
          'backgroundRestricted': true,
          'lastExitReason': 'user-stopped',
          'lastExitAgeSecs': 3725,
          'forceStopped': false,
        },
      );
      final read = await readAndroidSystemRestrictions();
      expect(read.backgroundRestricted, AndroidSystemFlag.yes);
      expect(read.lastExitReason, AndroidExitReason.userStopped);
      expect(read.lastExitAge, const Duration(seconds: 3725));
      expect(read.forceStopped, AndroidSystemFlag.no);
      expect(calls, ['systemRestrictions']);
    });

    test('every token of the closed exit set has its own reason', () async {
      const tokens = {
        'low-memory': AndroidExitReason.lowMemory,
        'user-stopped': AndroidExitReason.userStopped,
        'user-requested': AndroidExitReason.userRequested,
        'crash': AndroidExitReason.crash,
        'anr': AndroidExitReason.anr,
        'signaled': AndroidExitReason.signaled,
        'excessive-resource-usage': AndroidExitReason.excessiveResourceUsage,
        'permission-change': AndroidExitReason.permissionChange,
        'package-updated': AndroidExitReason.packageUpdated,
        'freezer': AndroidExitReason.freezer,
        'exit-self': AndroidExitReason.exitSelf,
        'other': AndroidExitReason.other,
      };
      for (final MapEntry(key: token, value: reason) in tokens.entries) {
        answer((_) => <String, Object?>{'lastExitReason': token});
        expect(
          (await readAndroidSystemRestrictions()).lastExitReason,
          reason,
          reason: token,
        );
      }
      expect(
        tokens.values.toSet(),
        AndroidExitReason.values.toSet()
          ..remove(AndroidExitReason.none)
          ..remove(AndroidExitReason.unknown),
        reason: 'every reason but none and unknown comes from a token',
      );
    });

    test('below the APIs that report them: n-a, and no exit', () async {
      answer(
        (_) => <String, Object?>{
          'backgroundRestricted': null,
          'lastExitReason': null,
          'lastExitAgeSecs': null,
          'forceStopped': null,
        },
      );
      final read = await readAndroidSystemRestrictions();
      expect(read.backgroundRestricted, AndroidSystemFlag.notApplicable);
      expect(read.lastExitReason, AndroidExitReason.none);
      expect(read.lastExitAge, isNull);
      expect(read.forceStopped, AndroidSystemFlag.notApplicable);
    });

    test('a value outside the contract is unknown, field by field, and '
        'never carried', () async {
      answer(
        (_) => <String, Object?>{
          'backgroundRestricted': 'yes',
          'lastExitReason': 'wss://planted.relay.example',
          'lastExitAgeSecs': 60,
          'forceStopped': true,
        },
      );
      final read = await readAndroidSystemRestrictions();
      expect(read.backgroundRestricted, AndroidSystemFlag.unknown);
      expect(read.lastExitReason, AndroidExitReason.unknown);
      expect(
        read.lastExitAge,
        isNull,
        reason: 'an age is only that of an exit Haven could read',
      );
      expect(read.forceStopped, AndroidSystemFlag.yes);

      answer(
        (_) => <String, Object?>{
          'lastExitReason': 'crash',
          'lastExitAgeSecs': -5,
        },
      );
      expect((await readAndroidSystemRestrictions()).lastExitAge, isNull);
    });

    test('a failed, missing or malformed answer reads unknown', () async {
      Future<void> expectUnknown() async {
        final read = await readAndroidSystemRestrictions();
        expect(read.backgroundRestricted, AndroidSystemFlag.unknown);
        expect(read.lastExitReason, AndroidExitReason.unknown);
        expect(read.lastExitAge, isNull);
        expect(read.forceStopped, AndroidSystemFlag.unknown);
      }

      answer((_) => throw PlatformException(code: 'boom'));
      await expectUnknown();
      answer((_) => 'not a map');
      await expectUnknown();
      answer((_) => null);
      await expectUnknown();
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
          .setMockMethodCallHandler(channel, null);
      await expectUnknown();
    });

    test('off Android: n-a, and no channel is called', () async {
      answer((_) => fail('the channel was called off Android'));
      final container = ProviderContainer(
        overrides: [platformIsAndroidProvider.overrideWithValue(false)],
      );
      addTearDown(container.dispose);
      final read = await container.read(
        androidSystemRestrictionsProvider.future,
      );
      expect(read.backgroundRestricted, AndroidSystemFlag.notApplicable);
      expect(read.forceStopped, AndroidSystemFlag.notApplicable);
      expect(read.lastExitReason, AndroidExitReason.none);
      expect(calls, isEmpty);
    });

    test('on Android the reading comes from the channel', () async {
      answer((_) => <String, Object?>{'backgroundRestricted': true});
      final container = ProviderContainer(
        overrides: [platformIsAndroidProvider.overrideWithValue(true)],
      );
      addTearDown(container.dispose);
      final read = await container.read(
        androidSystemRestrictionsProvider.future,
      );
      expect(read.backgroundRestricted, AndroidSystemFlag.yes);
      expect(calls, ['systemRestrictions']);
    });
  });

  // Rule 15: a failure is logged by its code alone, never by the platform's
  // message or details, which a native layer may fill with anything.
  test('a failed call logs its code and nothing the platform said', () async {
    final logs = LogCapture.install();
    answer(
      (_) => throw PlatformException(
        code: 'boom',
        message: 'npub1plantedmessage0000000000000000000000000000000',
        details: 'wss://planted.relay.example',
      ),
    );
    await api.status();
    await api.request();
    await api.openAppSettings();
    await readAndroidSystemRestrictions();
    logs
      ..assertContains('[BackgroundLocation] status failed: boom')
      ..assertContains('[BackgroundLocation] systemRestrictions failed: boom')
      ..assertNoNeedles([
        'npub1plantedmessage0000000000000000000000000000000',
        'wss://planted.relay.example',
      ]);
  });
}
