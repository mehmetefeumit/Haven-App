/// Tests for [runAfterFirstFrame]: start-up work that waits for the first
/// frame, and runs without one once its bound passes.
///
/// `main()` hands it the start-up tile eviction, which enforces the tile
/// cache's seven-day retention — so "never runs" is the failure that matters
/// here, and each test also proves the work runs exactly once.
///
/// Frames and time are the test binding's: a frame is drawn by a `pump` once
/// one has been requested, and `binding.delayed` moves the fake clock without
/// drawing one.
library;

import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:haven/src/utils/after_first_frame.dart';

void main() {
  testWidgets('runs once the first frame is drawn, and not before', (
    tester,
  ) async {
    var runs = 0;
    runAfterFirstFrame(() => runs++);

    // Time alone, short of the bound, runs nothing.
    await tester.binding.delayed(
      kFirstFrameFallback - const Duration(milliseconds: 1),
    );
    expect(runs, 0, reason: 'no frame has been drawn yet');

    tester.binding.scheduleFrame();
    await tester.pump();
    expect(runs, 1);

    // Neither a later frame nor the bound runs it a second time.
    tester.binding.scheduleFrame();
    await tester.pump();
    await tester.binding.delayed(kFirstFrameFallback * 2);
    expect(runs, 1);
  });

  testWidgets('with no frame at all, runs when the bound passes', (
    tester,
  ) async {
    var runs = 0;
    runAfterFirstFrame(() => runs++);

    await tester.binding.delayed(
      kFirstFrameFallback - const Duration(milliseconds: 1),
    );
    expect(runs, 0);

    await tester.binding.delayed(const Duration(milliseconds: 1));
    expect(runs, 1, reason: 'a process that never draws still runs it');

    // A frame that comes late finds it done.
    tester.binding.scheduleFrame();
    await tester.pump();
    expect(runs, 1);
  });

  testWidgets('the warm-up frame of a process nobody is looking at counts', (
    tester,
  ) async {
    // An iOS location relaunch: no scene, the lifecycle reads the engine's
    // `detached` seed, and the scheduler refuses every frame request. What
    // `runApp` still does there is its warm-up frame, which no vsync drives.
    // (The test binding runs that frame inline where the engine queues it on
    // two zero-delay timers; that it draws with frames disabled is what is
    // proved here.)
    addTearDown(
      () => tester.binding.handleAppLifecycleStateChanged(
        AppLifecycleState.resumed,
      ),
    );
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.detached);
    expect(tester.binding.framesEnabled, isFalse, reason: 'premise');

    var runs = 0;
    runAfterFirstFrame(() => runs++);
    tester.binding.scheduleFrame();
    await tester.pump();
    expect(runs, 0, reason: 'premise: a requested frame is not drawn');

    tester.binding.scheduleWarmUpFrame();
    expect(runs, 1);

    await tester.binding.delayed(kFirstFrameFallback * 2);
    expect(runs, 1);
  });
}
