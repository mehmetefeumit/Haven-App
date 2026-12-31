/// A start of the Android service the resume rule refuses ends what another
/// isolate of the process may still send in the background, though this one
/// has built nothing yet — and before it asks for the stop, which has the
/// plugin destroy this isolate's engine.
///
/// A separate file because `RustLib.initMock` replaces the bridge for the
/// whole isolate.
library;

import 'dart:async';

import 'package:fake_async/fake_async.dart';
import 'package:flutter/services.dart';
import 'package:flutter_foreground_task/flutter_foreground_task.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:haven/src/rust/api.dart';
import 'package:haven/src/rust/frb_generated.dart';
import 'package:haven/src/services/background_location_task.dart';
import 'package:haven/src/services/background_resume_gate.dart';
import 'package:shared_preferences/shared_preferences.dart';

class _Bridge extends Fake implements RustLibApi {
  final manager = _Manager();

  /// When set, the open answers only once it completes.
  Completer<void>? opening;

  @override
  Future<RelayManagerFfi> crateApiRelayManagerFfiNewInstance() async {
    // The bridge answers on a later turn of the event loop, never this one.
    await Future<void>.delayed(Duration.zero);
    await opening?.future;
    return manager;
  }
}

class _Manager extends Fake implements RelayManagerFfi {
  /// Every end and stop, in order.
  final List<String> log = [];

  @override
  void endBackgroundSends() => log.add('end');
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  late _Bridge bridge;
  late List<String> log;
  setUpAll(() => RustLib.initMock(api: bridge = _Bridge()));
  setUp(() {
    // Answered inside the test's own zone, so a fake clock governs the wait.
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(
          const MethodChannel('haven.app/background_location'),
          (_) async => null,
        );
    SharedPreferences.setMockInitialValues({});
    bridge.opening = null;
    log = bridge.manager.log..clear();
  });

  BackgroundLocationTaskHandler refused() => BackgroundLocationTaskHandler()
    ..overrideSystemStartGate = SystemStartGate(
      identityStored: () async => true,
      stopService: () async => log.add('stop'),
    );

  test("a refused start moves the process's latch, then stops", () async {
    final handler = refused();

    await handler.onStart(DateTime(2026), TaskStarter.system);

    expect(log, ['end', 'stop']);
  });

  test('a bridge that never opens keeps a refused start from stopping no '
      'longer than its bound, and a late open still ends the sends', () {
    fakeAsync((async) {
      bridge.opening = Completer<void>();
      final handler = refused()
        ..refusedStartEndWait = const Duration(seconds: 2);
      var started = false;
      unawaited(
        handler
            .onStart(DateTime(2026), TaskStarter.system)
            .then((_) => started = true),
      );

      async.elapse(const Duration(milliseconds: 1999));
      expect(log, isEmpty, reason: 'the open is still waited for');
      expect(started, isFalse);

      async.elapse(const Duration(milliseconds: 1));
      expect(log, ['stop']);
      expect(started, isTrue);

      bridge.opening!.complete();
      async.flushMicrotasks();
      expect(log, ['stop', 'end']);
    });
  });

  test('a refused start waits a few seconds, no more', () {
    expect(
      BackgroundLocationTaskHandler().refusedStartEndWait,
      lessThanOrEqualTo(const Duration(seconds: 5)),
    );
  });
}
