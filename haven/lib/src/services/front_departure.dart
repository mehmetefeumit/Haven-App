/// The moment the app leaves its user.
library;

import 'package:flutter/widgets.dart';

/// Tells the session and the background sends that the app has left its user,
/// in the synchronous run of the lifecycle dispatch that said so: no later
/// run of a pause is early enough, since a call already waiting may go on
/// before it.
class FrontDeparture {
  /// Creates a departure over its collaborators. Each may throw: the others
  /// still run.
  FrontDeparture({
    required void Function() leaveFront,
    required bool Function() backgroundSharing,
    required void Function() endBackgroundSends,
  }) : _leaveFront = leaveFront,
       _backgroundSharing = backgroundSharing,
       _endBackgroundSends = endBackgroundSends;

  final void Function() _leaveFront;
  final bool Function() _backgroundSharing;
  final void Function() _endBackgroundSends;

  /// Whether the last state dispatched was another than `resumed`.
  bool _away = false;

  /// Hears every dispatched [state]. The first `inactive` or `hidden` after
  /// `resumed` is a departure. Later ones are not: on the way back from a
  /// pause they would end the sends of a burst still running. A `paused` or a
  /// `detached` calls [leave] from its own handler, once it is admitted.
  void onState(AppLifecycleState state) {
    final wasAway = _away;
    _away = state != AppLifecycleState.resumed;
    if (wasAway) return;
    if (state == AppLifecycleState.inactive ||
        state == AppLifecycleState.hidden) {
      leave();
    }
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

  static void _guarded(void Function() step) {
    try {
      step();
    } on Object catch (e) {
      debugPrint('[Departure] step failed: ${e.runtimeType}');
    }
  }
}
