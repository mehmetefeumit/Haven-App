// A relay taking a change is said once, to the isolate that sent it. On
// Android that can be the sharing service or the catch-up worker, which have
// no clock check: the mark is how the app hears of it, and it may only ever
// end a complaint older than itself.
import 'dart:async';
import 'dart:io';

import 'package:flutter/services.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:haven/src/constants/location.dart';
import 'package:haven/src/providers/service_providers.dart';
import 'package:haven/src/rust/api.dart';
import 'package:haven/src/services/background_sends_gate.dart';
import 'package:haven/src/services/change_taken_mark.dart';
import 'package:haven/src/services/clock_skew_detector.dart';
import 'package:shared_preferences/shared_preferences.dart';

import '../helpers/fake_background_sends.dart';
import '../helpers/log_capture.dart';

/// A pool whose drives answer what the test says.
class _Pool implements RelayManagerFfi {
  bool taken = false;
  DeviceClockComplaintFfi? clock;

  @override
  Future<ResumeOutcomeFfi> resumeDriven({
    required CircleManagerFfi circle,
    required bool foreground,
    BackgroundSendsFfi? background,
  }) async => driveOutcome(clockRejected: clock, changeNewlyAccepted: taken);

  @override
  Future<LeaveOutcomeFfi> resumeLeaveDriven({
    required CircleManagerFfi circle,
    required List<int> mlsGroupId,
    required bool foreground,
    BackgroundSendsFfi? background,
  }) async => LeaveOutcomeFfi(
    status: LeaveStatusFfi.notLeaving,
    clockRejected: clock,
    changeNewlyAccepted: taken,
  );

  @override
  dynamic noSuchMethod(Invocation invocation) =>
      throw UnimplementedError('unexpected call: ${invocation.memberName}');
}

class _Manager implements CircleManagerFfi {
  @override
  dynamic noSuchMethod(Invocation invocation) =>
      throw UnimplementedError('unexpected call: ${invocation.memberName}');
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  const channel = MethodChannel('plugins.flutter.io/shared_preferences');
  const stored = 'flutter.$kChangeTakenKey';

  /// The one platform store every isolate shares.
  final store = <String, Object>{};
  final calls = <String>[];
  final failing = <String>{};

  /// When set, a read of the store answers only once it completes.
  Completer<void>? readGate;

  setUp(() {
    // The plugin caches one instance per isolate; a fresh one per test.
    SharedPreferences.resetStatic();
    store.clear();
    calls.clear();
    failing.clear();
    readGate = null;
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(channel, (call) async {
          calls.add(call.method);
          if (failing.contains(call.method)) {
            throw PlatformException(code: 'store-unavailable');
          }
          final args = call.arguments is Map
              ? (call.arguments as Map).cast<String, Object?>()
              : const <String, Object?>{};
          switch (call.method) {
            case 'getAll':
              final read = Map<String, Object>.from(store);
              await readGate?.future;
              return read;
            case 'setBool':
              store[args['key']! as String] = args['value']!;
              return true;
            case 'remove':
              store.remove(args['key']);
              return true;
          }
          throw MissingPluginException(call.method);
        });
  });

  tearDown(
    () => TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(channel, null),
  );

  group("a background isolate's relay service", () {
    late _Pool pool;
    setUp(() => pool = _Pool());

    Future<void> drive() =>
        markingRelayService(openPool: () async => pool).resume(
          circle: _Manager(),
          inFront: neverInFront,
          background: unreadBackgroundSends,
        );

    test('leaves the bare mark when a relay took a change, and only '
        'then', () async {
      await drive();
      expect(store, isEmpty);

      // Another send taken is no change taken.
      markingRelayService()
        ..hearRelayAcceptedForTest(ClockedSend.location)
        ..hearRelayAcceptedForTest(ClockedSend.keyPackage);
      await pumpEventQueue();
      expect(store, isEmpty);

      pool.taken = true;
      await drive();
      await pumpEventQueue();
      expect(store, {stored: true});
    });

    test("leaves it from the worker's leave carry-on too", () async {
      pool.taken = true;
      await markingRelayService(openPool: () async => pool).resumeLeave(
        circle: _Manager(),
        mlsGroupId: const [1],
        inFront: neverInFront,
        background: unreadBackgroundSends,
      );
      await pumpEventQueue();
      expect(store, {stored: true});
    });

    test('drops one when a relay then refuses a change over the clock, and '
        'not for a refused location', () async {
      store[stored] = true;
      markingRelayService().hearClockEvidenceForTest(
        ClockedSend.location,
        DeviceClockComplaintFfi.ahead,
      );
      await pumpEventQueue();
      expect(store, {stored: true});

      pool.clock = DeviceClockComplaintFfi.ahead;
      await drive();
      await pumpEventQueue();
      expect(store, isEmpty);
    });

    test('a store that fails does not reach the drive, or a log', () async {
      final logs = LogCapture.install();
      for (final method in ['getAll', 'setBool']) {
        SharedPreferences.resetStatic();
        failing
          ..clear()
          ..add(method);
        pool.taken = true;
        await drive();
        await pumpEventQueue();
        expect(calls, contains(method), reason: 'premise');
        expect(store, isEmpty);
      }
      expect(logs.lines, isEmpty);
    });
  });

  test('both background isolates that can finish a change build that '
      'service, and every other place that builds one is named', () {
    // Any construction or tear-off: one handed `onClockRejected: null` leaves
    // no mark either.
    final built = RegExp(r'(?<!\w)NostrRelayService(\(|\.)');
    final marking = RegExp(r'(?<!\w)markingRelayService\(\)');
    final found = <String, (int, int)>{};
    for (final file in Directory(
      'lib',
    ).listSync(recursive: true).whereType<File>()) {
      if (!file.path.endsWith('.dart')) continue;
      if (file.path == 'lib/src/services/nostr_relay_service.dart') continue;
      final code = file.readAsLinesSync().where(
        (line) => !line.trimLeft().startsWith('//'),
      );
      final source = code.join('\n');
      final counts = (
        built.allMatches(source).length,
        marking.allMatches(source).length,
      );
      if (counts != (0, 0)) found[file.path] = counts;
    }
    expect(found, {
      // The app's own, whose clock detector hears it directly.
      'lib/src/providers/service_providers.dart': (1, 0),
      // The marking one itself: what it does is proved above.
      'lib/src/services/change_taken_mark.dart': (1, 0),
      // Only wipes a store at launch.
      'lib/main.dart': (1, 0),
      'lib/src/services/background_catchup_worker.dart': (0, 1),
      // The plain one only ends the sends of a start that was refused.
      'lib/src/services/background_location_task.dart': (1, 1),
    });
  });

  group("the app's clock check", () {
    late ProviderContainer app;
    late ClockSkewDetector detector;
    setUp(() {
      app = ProviderContainer();
      addTearDown(app.dispose);
      detector = app.read(clockSkewDetectorProvider);
    });

    void refuse([ClockedSend send = ClockedSend.change]) =>
        detector.recordRelayRejection(send, DeviceClockComplaintFfi.ahead);
    Future<void> settle() => app.read(changeTakenMarkProvider).settle(detector);
    bool complains([ClockedSend send = ClockedSend.change]) =>
        detector.complaintAbout(send) != null;

    test('ends its complaint about a change, and no other, on a mark left '
        'since; once', () async {
      ClockedSend.values.forEach(refuse);
      await pumpEventQueue();
      // Written past this isolate's cached preferences, as another's is.
      store[stored] = true;

      await settle();
      expect(
        {
          for (final send in ClockedSend.values)
            if (!complains(send)) send,
        },
        {ClockedSend.change},
      );
      expect(store, isEmpty);

      refuse();
      await settle();
      expect(complains(), isTrue, reason: 'one mark ends one complaint');
    });

    test(
      'is not told a clock is right by a mark older than the refusal',
      () async {
        store[stored] = true;
        refuse();
        await settle();
        expect(complains(), isTrue);
        expect(store, isEmpty);
        await settle();
        expect(complains(), isTrue);
      },
    );

    test('nor while the older mark could not be dropped', () async {
      store[stored] = true;
      failing.add('remove');
      refuse();
      await settle();
      expect(complains(), isTrue);

      failing.clear();
      await settle();
      expect(complains(), isTrue, reason: 'dropped now, not read');
      expect(store, isEmpty);
      store[stored] = true;
      await settle();
      expect(complains(), isFalse);
    });

    test('nor for a refusal that came while the mark was read', () async {
      refuse();
      await pumpEventQueue();
      store[stored] = true;
      readGate = Completer<void>();
      final settling = settle();
      await pumpEventQueue();
      refuse();
      readGate!.complete();
      await settling;
      expect(complains(), isTrue);
    });

    test('without a complaint reads nothing and raises none', () async {
      store[stored] = true;
      await settle();
      expect(calls, isEmpty);
      expect(detector.status.isSkewed, isFalse);
    });

    test(
      'keeps its complaint through a failed read, and logs nothing',
      () async {
        final logs = LogCapture.install();
        refuse();
        await pumpEventQueue();
        store[stored] = true;
        failing.add('getAll');
        await settle();
        expect(complains(), isTrue);
        failing.clear();
        await settle();
        expect(complains(), isFalse);
        expect(
          logs.lines.where((line) => !line!.startsWith('[ClockSkew] verdict:')),
          isEmpty,
        );
      },
    );
  });
}
