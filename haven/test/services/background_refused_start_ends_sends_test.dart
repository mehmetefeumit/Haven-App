/// A start of the Android service the resume rule refuses ends what another
/// isolate of the process may still send in the background, though this one
/// has built nothing yet — and before it asks for the stop, which has the
/// plugin destroy this isolate's engine.
///
/// A separate file because `RustLib.initMock` replaces the bridge for the
/// whole isolate.
library;

import 'package:flutter_foreground_task/flutter_foreground_task.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:haven/src/rust/api.dart';
import 'package:haven/src/rust/frb_generated.dart';
import 'package:haven/src/services/background_location_task.dart';
import 'package:haven/src/services/background_resume_gate.dart';
import 'package:shared_preferences/shared_preferences.dart';

class _Bridge extends Fake implements RustLibApi {
  final manager = _Manager();

  @override
  Future<RelayManagerFfi> crateApiRelayManagerFfiNewInstance() async {
    // The bridge answers on a later turn of the event loop, never this one.
    await Future<void>.delayed(Duration.zero);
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
  setUpAll(() => RustLib.initMock(api: bridge = _Bridge()));

  test("a refused start moves the process's latch, then stops", () async {
    SharedPreferences.setMockInitialValues({});
    final log = bridge.manager.log;
    final handler = BackgroundLocationTaskHandler()
      ..overrideSystemStartGate = SystemStartGate(
        identityStored: () async => true,
        stopService: () async => log.add('stop'),
      );

    await handler.onStart(DateTime(2026), TaskStarter.system);

    expect(log, ['end', 'stop']);
  });
}
