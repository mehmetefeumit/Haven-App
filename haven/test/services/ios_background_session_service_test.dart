import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:haven/src/services/ios_background_session_service.dart';

import '../helpers/fake_background_sends.dart';
import '../helpers/log_capture.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  group('MethodChannelIosBackgroundSessionService channel', () {
    const service = MethodChannelIosBackgroundSessionService();
    final messenger =
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
    final log = <String>[];

    tearDown(() {
      messenger.setMockMethodCallHandler(
        MethodChannelIosBackgroundSessionService.channel,
        null,
      );
      log.clear();
    });

    void mock(Future<Object?>? Function(MethodCall) handler) {
      messenger.setMockMethodCallHandler(
        MethodChannelIosBackgroundSessionService.channel,
        (call) async {
          log.add(call.method);
          return handler(call);
        },
      );
    }

    test('arm and disarm invoke their native methods', () async {
      mock((_) async => null);
      await service.arm();
      await service.disarm();
      expect(log, ['arm', 'disarm']);
    });

    test('arm survives a PlatformException without throwing', () async {
      mock((_) => throw PlatformException(code: 'boom'));
      await expectLater(service.arm(), completes);
    });

    test('disarm survives a missing native handler without throwing — '
        'an opt-out must never crash on a platform channel', () async {
      // No mock handler installed → MissingPluginException path.
      await expectLater(service.disarm(), completes);
    });

    test('status parses the native map', () async {
      mock(
        (_) async => <String, bool>{
          'supported': true,
          'backgroundActivitySessionHeld': true,
          'serviceSessionHeld': false,
          'alwaysConfirmed': true,
          'armed': true,
          'indicatorRequested': false,
        },
      );
      final status = await service.status();
      expect(status.supported, isTrue);
      expect(status.backgroundActivitySessionHeld, isTrue);
      expect(status.serviceSessionHeld, isFalse);
      expect(status.alwaysConfirmed, isTrue);
      expect(status.armed, isTrue);
      expect(status.indicatorRequested, isFalse);
    });

    test('status reads indicatorRequested as sent, independently of '
        'alwaysConfirmed', () async {
      // A confirmed Always with Precise Location off: the handler still asks
      // for the indicator, and the copy must name the bar it shows.
      mock(
        (_) async => <String, bool>{
          'alwaysConfirmed': true,
          'armed': true,
          'indicatorRequested': true,
        },
      );
      final status = await service.status();
      expect(status.alwaysConfirmed, isTrue);
      expect(status.indicatorRequested, isTrue);
    });

    test('status treats missing keys as not held (fail-closed)', () async {
      mock((_) async => <String, bool>{});
      final status = await service.status();
      expect(status.supported, isFalse);
      expect(status.backgroundActivitySessionHeld, isFalse);
      expect(status.serviceSessionHeld, isFalse);
      expect(
        status.alwaysConfirmed,
        isFalse,
        reason:
            'an unconfirmed Always keeps the When-In-Use posture — the '
            'direction that cannot silently lose background publishing',
      );
      expect(
        status.armed,
        isFalse,
        reason:
            'a handler that reported no arming has measured no tier, and '
            'the settings copy names no indicator without one',
      );
      expect(
        status.indicatorRequested,
        isTrue,
        reason:
            'the stream handler asks for the indicator when it has no '
            'predicate to read, so an absent reading means asked for',
      );
    });

    test('status reports nothing held on a PlatformException', () async {
      mock((_) => throw PlatformException(code: 'boom'));
      final status = await service.status();
      expect(status.supported, isFalse);
      expect(status.backgroundActivitySessionHeld, isFalse);
      expect(status.serviceSessionHeld, isFalse);
      expect(status.alwaysConfirmed, isFalse);
      expect(
        status.armed,
        isFalse,
        reason: 'a failed round trip is not evidence about the tier',
      );
    });

    test('status reports nothing held when no native handler exists', () async {
      final status = await service.status();
      expect(status.supported, isFalse);
      expect(status.backgroundActivitySessionHeld, isFalse);
      expect(status.serviceSessionHeld, isFalse);
      expect(status.armed, isFalse);
    });
  });

  group("iOS's end calls", () {
    for (final method in ['backgroundWindowEnded', 'alwaysLost']) {
      test('$method moves the latch', () async {
        final latch = FakeLatch();
        await handleIosBackgroundSendsEnd(MethodCall(method), latch);
        expect(latch.latchCalls, ['end']);
      });
    }

    test('any other call moves nothing, and reads as unanswered', () async {
      final latch = FakeLatch();
      await expectLater(
        handleIosBackgroundSendsEnd(const MethodCall('other'), latch),
        throwsA(isA<MissingPluginException>()),
      );
      expect(latch.latchCalls, isEmpty);
    });
  });

  group('MethodChannelIosBackgroundLaunchReader', () {
    const reader = MethodChannelIosBackgroundLaunchReader();
    final messenger =
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
    final log = <String>[];

    tearDown(() {
      messenger.setMockMethodCallHandler(
        MethodChannelIosBackgroundSessionService.channel,
        null,
      );
      log.clear();
    });

    void mock(Object? Function(MethodCall) handler) {
      messenger.setMockMethodCallHandler(
        MethodChannelIosBackgroundSessionService.channel,
        (call) async {
          log.add(call.method);
          return handler(call);
        },
      );
    }

    test('devicePolicy reads each Background App Refresh status and Low '
        'Power Mode', () async {
      for (final (token, refresh) in [
        ('available', IosBackgroundRefresh.available),
        ('denied', IosBackgroundRefresh.denied),
        ('restricted', IosBackgroundRefresh.restricted),
      ]) {
        for (final lowPower in [true, false]) {
          mock(
            (_) => <String, Object?>{
              'backgroundRefresh': token,
              'lowPowerMode': lowPower,
            },
          );
          final policy = await reader.devicePolicy();
          expect(policy.backgroundRefresh, refresh);
          expect(policy.lowPowerMode, lowPower);
        }
      }
      expect(log.toSet(), {'devicePolicy'});
    });

    test('devicePolicy reads a value outside the contract as unknown, '
        'field by field', () async {
      mock(
        (_) => <String, Object?>{
          'backgroundRefresh': 'Available',
          'lowPowerMode': 1,
        },
      );
      var policy = await reader.devicePolicy();
      expect(policy.backgroundRefresh, IosBackgroundRefresh.unknown);
      expect(policy.lowPowerMode, isNull);

      mock((_) => <String, Object?>{'backgroundRefresh': 'denied'});
      policy = await reader.devicePolicy();
      expect(policy.backgroundRefresh, IosBackgroundRefresh.denied);
      expect(policy.lowPowerMode, isNull);
    });

    test(
      'backgroundStarts reads whole seconds per kind, absent as none',
      () async {
        mock(
          (_) => <String, Object?>{
            'location': 0,
            'refresh': 5400,
            'processing': null,
          },
        );
        final starts = await reader.backgroundStarts();
        expect(starts, isNotNull);
        expect(starts!.location, Duration.zero);
        expect(starts.refresh, const Duration(seconds: 5400));
        expect(starts.processing, isNull);
        expect(log, ['backgroundStarts']);
      },
    );

    test('backgroundStarts reads any value outside the contract as '
        'unknown', () async {
      for (final bad in <Object?>[-1, 1.5, '60', true]) {
        mock((_) => <String, Object?>{'location': 1, 'refresh': bad});
        expect(await reader.backgroundStarts(), isNull, reason: '$bad');
      }
    });

    test('a failed, missing or malformed answer reads unknown', () async {
      Future<void> expectUnknown() async {
        final policy = await reader.devicePolicy();
        expect(policy.backgroundRefresh, IosBackgroundRefresh.unknown);
        expect(policy.lowPowerMode, isNull);
        expect(await reader.backgroundStarts(), isNull);
      }

      mock((_) => throw PlatformException(code: 'boom'));
      await expectUnknown();
      mock((_) => 'not a map');
      await expectUnknown();
      mock((_) => null);
      await expectUnknown();
      messenger.setMockMethodCallHandler(
        MethodChannelIosBackgroundSessionService.channel,
        null,
      );
      await expectUnknown();
    });

    // Rule 15: a failure is logged by its code alone.
    test('a failed read logs its code and nothing the platform said', () async {
      final logs = LogCapture.install();
      mock(
        (_) => throw PlatformException(
          code: 'boom',
          message: 'npub1plantedmessage0000000000000000000000000000000',
          details: 'wss://planted.relay.example',
        ),
      );
      await reader.devicePolicy();
      await reader.backgroundStarts();
      logs
        ..assertContains('[IosBackgroundSession] devicePolicy failed: boom')
        ..assertContains('[IosBackgroundSession] backgroundStarts failed: boom')
        ..assertNoNeedles([
          'npub1plantedmessage0000000000000000000000000000000',
          'wss://planted.relay.example',
        ]);
    });
  });

  group('NoopIosBackgroundLaunchReader', () {
    test('reads unknown without platform access', () async {
      const reader = NoopIosBackgroundLaunchReader();
      final policy = await reader.devicePolicy();
      expect(policy.backgroundRefresh, IosBackgroundRefresh.unknown);
      expect(policy.lowPowerMode, isNull);
      expect(await reader.backgroundStarts(), isNull);
    });
  });

  group('NoopIosBackgroundSessionService', () {
    const service = NoopIosBackgroundSessionService();

    test('arm and disarm complete without platform access', () async {
      await expectLater(service.arm(), completes);
      await expectLater(service.disarm(), completes);
    });

    test('status reports nothing supported or held', () async {
      final status = await service.status();
      expect(status.supported, isFalse);
      expect(status.backgroundActivitySessionHeld, isFalse);
      expect(status.serviceSessionHeld, isFalse);
      expect(status.alwaysConfirmed, isFalse);
      expect(
        status.armed,
        isFalse,
        reason:
            'no CoreLocation session exists off iOS, so nothing about an '
            'iOS indicator is ever knowable here',
      );
    });
  });
}
