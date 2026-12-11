/// Start-up work that must not run beside the work that draws the first
/// frame, and must still run in a process that never draws one.
library;

import 'dart:async';

import 'package:flutter/scheduler.dart';

/// How long [runAfterFirstFrame] waits for a frame before it runs its action
/// without one.
const Duration kFirstFrameFallback = Duration(seconds: 5);

/// Runs [action] once: after the next frame drawn, or when [fallback] passes
/// with none drawn.
///
/// `runApp` draws its warm-up frame from timers of its own, not from a vsync,
/// so that frame comes in a process nobody is looking at too (an iOS location
/// relaunch, which no scene connects to). The bound is for a start-up that
/// never reaches `runApp`.
void runAfterFirstFrame(
  void Function() action, {
  Duration fallback = kFirstFrameFallback,
}) {
  final bound = Timer(fallback, action);
  SchedulerBinding.instance.addPostFrameCallback((_) {
    // Fired already: the bound ran the action.
    if (!bound.isActive) return;
    bound.cancel();
    action();
  });
}
