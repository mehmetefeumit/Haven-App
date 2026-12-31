/// The gate promises that a choice the user makes while the platform is still
/// answering is seen by the call it was read for: the latch's token comes
/// first, and an answer that never comes permits nothing.
library;

import 'package:flutter_test/flutter_test.dart';
import 'package:haven/src/services/background_sends_gate.dart';

import '../helpers/fake_background_sends.dart';
import '../helpers/log_capture.dart';

void main() {
  late FakeLatch latch;

  setUp(() => latch = FakeLatch());

  BackgroundSendsGate gate(FakeSendsPermission permission) =>
      BackgroundSendsGate(latch: latch, permission: permission);

  test('the token is read before the permission is asked', () async {
    await gate(FakeSendsPermission(log: latch.latchCalls)).read();
    expect(latch.latchCalls, ['epoch', 'permission']);
  });

  test(
    'an end that lands while the platform answers makes the read stale',
    () async {
      final sends = await gate(
        FakeSendsPermission(onRead: () async => latch.endBackgroundSends()),
      ).read();
      expect(sends!.permitted, isTrue);
      expect(
        sends.epoch,
        isNot(latch.sendsEpochNow),
        reason: 'the core refuses a token older than the latch',
      );
    },
  );

  test('every call is a read of its own', () async {
    final permission = FakeSendsPermission();
    final subject = gate(permission);
    final first = await subject.read();
    latch.endBackgroundSends();
    permission.answer = false;
    final second = await subject.read();
    expect(permission.reads, 2);
    expect((first!.epoch, first.permitted), (BigInt.zero, true));
    expect((second!.epoch, second.permitted), (BigInt.one, false));
  });

  test('a refusal keeps the token, so an end still reaches the call', () async {
    final sends = await gate(FakeSendsPermission(answer: false)).read();
    expect((sends!.epoch, sends.permitted), (BigInt.zero, false));
  });

  test(
    'the window is handed over in milliseconds, absent when unbounded',
    () async {
      final subject = gate(FakeSendsPermission());
      expect((await subject.read())!.windowMs, isNull);
      expect(
        (await subject.read(window: const Duration(seconds: 7)))!.windowMs,
        BigInt.from(7000),
      );
    },
  );

  test('a source that cannot be read permits nothing, and its text is not '
      'logged', () async {
    final logs = LogCapture.install();
    final planted = 'group ${'ab' * 32} at wss://planted.example';

    final refused = await gate(
      FakeSendsPermission(onRead: () async => throw StateError(planted)),
    ).read();
    latch.latchThrows = StateError(planted);
    final unread = await gate(FakeSendsPermission()).read();
    final epoch = await gate(FakeSendsPermission()).readEpoch();

    logs
      ..restore()
      ..assertContains('[BackgroundSends]')
      ..assertNoNeedles(['ab' * 32, 'planted']);
    expect(refused, isNull);
    expect(unread, isNull);
    expect(epoch, isNull);
  });

  group('a sweep made in front of the user', () {
    test('reads the token before the lifecycle, and is bounded by its own '
        'length', () async {
      final sends = await sweepSendsInFront(
        latch,
        inFront: () {
          latch.latchCalls.add('lifecycle');
          return true;
        },
        window: const Duration(seconds: 20),
      );
      expect(latch.latchCalls, ['epoch', 'lifecycle']);
      expect(sends!.permitted, isTrue);
      expect(sends.windowMs, BigInt.from(20000));
    });

    test('permits nothing once the user has left', () async {
      final sends = await sweepSendsInFront(
        latch,
        inFront: () => false,
        window: const Duration(seconds: 20),
      );
      expect(sends!.permitted, isFalse);
    });

    test('permits nothing when the latch cannot be read', () async {
      latch.latchThrows = StateError('down');
      expect(
        await sweepSendsInFront(
          latch,
          inFront: () => true,
          window: const Duration(seconds: 20),
        ),
        isNull,
      );
    });
  });
}
