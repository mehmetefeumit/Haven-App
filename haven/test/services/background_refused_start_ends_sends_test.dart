/// A start of the Android service the resume rule refuses ends what another
/// isolate of the process may still send in the background, though this one
/// has built nothing yet.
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
  Future<RelayManagerFfi> crateApiRelayManagerFfiNewInstance() async => manager;
}

class _Manager extends Fake implements RelayManagerFfi {
  int ended = 0;

  @override
  void endBackgroundSends() => ended++;
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  late _Bridge bridge;
  setUpAll(() => RustLib.initMock(api: bridge = _Bridge()));

  test("a refused start moves the process's latch, and stops", () async {
    SharedPreferences.setMockInitialValues({});
    var stops = 0;
    final handler = BackgroundLocationTaskHandler()
      ..overrideSystemStartGate = SystemStartGate(
        identityStored: () async => true,
        stopService: () async => stops++,
      );

    await handler.onStart(DateTime(2026), TaskStarter.system);
    await pumpEventQueue();

    expect(stops, 1, reason: 'premise: refused');
    expect(bridge.manager.ended, 1);
  });
}
