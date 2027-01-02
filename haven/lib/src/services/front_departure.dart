/// The moment the app leaves its user.
library;

import 'package:flutter/widgets.dart';

/// Tells the session and the background sends that the app has left its user,
/// in the synchronous run of the lifecycle dispatch that said so: no later
/// run of a pause is early enough, since a call already waiting may go on
/// before it. The user is left when no view of the app is visible; one that
/// only lost the focus (`inactive`) is still in use, and nothing ends there.
class FrontDeparture {
  /// Creates a departure over its collaborators. Each may throw: the others
  /// still run. [startedInFront] is whether the app is in front as this is made.
  FrontDeparture({
    required bool startedInFront,
    required void Function() leaveFront,
    required bool Function() backgroundSharing,
    required void Function() endBackgroundSends,
  }) : _returnOwesEnd = !startedInFront,
       _leaveFront = leaveFront,
       _backgroundSharing = backgroundSharing,
       _endBackgroundSends = endBackgroundSends;

  final void Function() _leaveFront;
  final bool Function() _backgroundSharing;
  final void Function() _endBackgroundSends;

  /// Whether the last state dispatched had the app on screen.
  bool _visible = true;

  /// Whether the app has been away since [comeBack], so that a background
  /// call may still wait.
  bool _returnOwesEnd;

  /// Hears every dispatched [state]. A `hidden` reached from a visible state
  /// is a departure; one on the way back from a pause is not, and would end
  /// the sends of a burst still running. A `paused` or a `detached` calls
  /// [leave] from its own handler, once it is admitted.
  void onState(AppLifecycleState state) {
    final wasVisible = _visible;
    _visible =
        state == AppLifecycleState.resumed ||
        state == AppLifecycleState.inactive;
    if (_visible) return;
    _returnOwesEnd = true;
    if (wasVisible && state == AppLifecycleState.hidden) leave();
  }

  /// Tells the session at once and, unless the user shares in the background,
  /// ends every send still waiting. Answers whether the user does; a choice
  /// that cannot be read is a no. Changes no setting. Never throws.
  bool leave() {
    _guarded(_leaveFront);
    var sharing = false;
    _guarded(() => sharing = _backgroundSharing());
    if (!sharing) _guarded(_endBackgroundSends);
    return sharing;
  }

  /// At every `resumed`: ends the sends a background call still waits to
  /// make, whatever the user shares. Nothing when the app only lost the focus
  /// since the last time: what waits then was asked for in front of the user.
  /// Never throws.
  void comeBack() {
    if (!_returnOwesEnd) return;
    _returnOwesEnd = false;
    _guarded(_endBackgroundSends);
  }

  static void _guarded(void Function() step) {
    try {
      step();
    } on Object catch (e) {
      debugPrint('[Departure] step failed: ${e.runtimeType}');
    }
  }
}
