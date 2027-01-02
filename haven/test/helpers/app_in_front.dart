/// The app in front of its user, for a test that is not about leaving it: an
/// unset lifecycle reads as away, and nothing is then sent unasked.
library;

import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

/// Dispatches [state] to the test binding.
void enterLifecycle(AppLifecycleState state) =>
    TestWidgetsFlutterBinding.ensureInitialized()
        .handleAppLifecycleStateChanged(state);

/// Starts and ends every test of the file with the app in front.
void keepAppInFront() {
  setUp(() => enterLifecycle(AppLifecycleState.resumed));
  tearDown(() => enterLifecycle(AppLifecycleState.resumed));
}
