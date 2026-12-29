import 'package:flutter/services.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:haven/src/providers/service_providers.dart';
import 'package:haven/src/services/background_sends_permission.dart';

import '../helpers/log_capture.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  final messenger =
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;

  for (final (platform, permission, name) in const [
    (
      'Android',
      MethodChannelBackgroundSendsPermission.android(),
      'haven.app/background_sends',
    ),
    (
      'iOS',
      MethodChannelBackgroundSendsPermission.ios(),
      'haven.app/ios_background_session',
    ),
  ]) {
    group('background sends on $platform', () {
      final channel = MethodChannel(name);
      final calls = <MethodCall>[];

      void answer(Object? Function() handler) =>
          messenger.setMockMethodCallHandler(channel, (call) async {
            calls.add(call);
            return handler();
          });

      setUp(calls.clear);
      tearDown(() => messenger.setMockMethodCallHandler(channel, null));

      test('are permitted by a plain yes, asked with no payload', () async {
        answer(() => true);
        expect(await permission.permitted(), isTrue);
        expect(calls.single.method, 'backgroundSendsPermitted');
        expect(calls.single.arguments, isNull);
      });

      test('are asked about afresh at every read', () async {
        var allowed = true;
        answer(() => allowed);
        expect(await permission.permitted(), isTrue);
        allowed = false;
        expect(await permission.permitted(), isFalse);
      });

      test('are refused by anything but a plain yes', () async {
        for (final reply in <Object?>[
          false,
          null,
          1,
          'true',
          [true],
          {'permitted': true},
        ]) {
          answer(() => reply);
          expect(await permission.permitted(), isFalse, reason: '$reply');
        }
      });

      test('are refused by a native error, whose text is not logged', () async {
        answer(
          () => throw PlatformException(code: 'planted', message: 'planted'),
        );
        final log = LogCapture.install();
        expect(await permission.permitted(), isFalse);
        log
          ..assertContains('PlatformException')
          ..assertNoNeedles(['planted']);
      });

      test('are refused where nothing answers the channel', () async {
        expect(await permission.permitted(), isFalse);
      });
    });
  }

  test('are never permitted where nothing sends in the background', () async {
    final container = ProviderContainer();
    addTearDown(container.dispose);
    // The test host is neither Android nor iOS.
    final permission = container.read(backgroundSendsPermissionProvider);
    expect(permission, isA<NeverBackgroundSendsPermission>());
    expect(await permission.permitted(), isFalse);
  });
}
