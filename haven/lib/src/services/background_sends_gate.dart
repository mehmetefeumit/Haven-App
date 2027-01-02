/// What a background call may send, read for that one call.
///
/// Two facts go with every background drive: the process's latch on
/// background sends, and the platform's word on whether Haven may restart
/// sharing on its own. The latch is read FIRST, so a choice the user makes
/// while the platform is still answering is seen by every send the call makes
/// (`haven-core/SECURITY.md`; `docs/MDK_UPSTREAM_TRACKER.md` T-SENDS-LATCH).
library;

import 'package:flutter/foundation.dart';
import 'package:haven/src/rust/api.dart';
import 'package:haven/src/services/background_sends_permission.dart';

/// Reads what one background call may send: made anew for each call.
typedef BackgroundSendsRead = Future<BackgroundSendsFfi?> Function();

/// The lifecycle read of a caller that is never the app in front of its user:
/// a burst's fold and the background isolates.
bool neverInFront() => false;

/// The read of a caller nothing gave one: nothing may be sent.
Future<BackgroundSendsFfi?> unreadBackgroundSends() async => null;

/// What a sweep of [window] may send when nothing says it may send anything:
/// it receives and begins no send. A change sent before may be sent again.
BackgroundSendsFfi receiveOnlySends(Duration window) => BackgroundSendsFfi(
  epoch: BigInt.zero,
  permitted: false,
  windowMs: BigInt.from(window.inMilliseconds),
);

/// The process's latch on background sends, shared by every isolate in it.
abstract interface class BackgroundSendsLatch {
  /// The latch's token: a call given one read before an [endBackgroundSends]
  /// sends nothing after it. Never logged.
  Future<BigInt> backgroundSendsEpoch();

  /// Ends every background send of the process: the user's choice, or the end
  /// of an operating system's window. Waits for nothing and never throws.
  void endBackgroundSends();
}

/// Reads the latch and the permission for one background call.
class BackgroundSendsGate {
  /// Creates a gate over its two sources.
  const BackgroundSendsGate({
    required this.latch,
    required BackgroundSendsPermission permission,
  }) : _permission = permission;

  /// The process's latch.
  final BackgroundSendsLatch latch;
  final BackgroundSendsPermission _permission;

  /// The latch's token alone, for a location: the permission is about changes,
  /// so it never stops one. Read before the caller asks whether it may share.
  /// `null` when it cannot be read; a background send naming none is refused.
  /// Never throws.
  Future<BigInt?> readEpoch() async {
    try {
      return await latch.backgroundSendsEpoch();
    } on Object catch (e) {
      debugPrint('[BackgroundSends] latch unreadable: ${e.runtimeType}');
      return null;
    }
  }

  /// What one background call may send, read now and good for that call only.
  /// [window] is how long the operating system leaves the caller, from the
  /// call. `null` when the latch cannot be read: nothing may then be sent.
  /// Never throws.
  Future<BackgroundSendsFfi?> read({Duration? window}) async {
    try {
      final epoch = await latch.backgroundSendsEpoch();
      return BackgroundSendsFfi(
        epoch: epoch,
        permitted: await _permission.permitted(),
        windowMs: window == null ? null : BigInt.from(window.inMilliseconds),
      );
    } on Object catch (e) {
      debugPrint('[BackgroundSends] gate unreadable: ${e.runtimeType}');
      return null;
    }
  }
}

/// What a sweep made in front of the user may send. [inFront] is the app's
/// lifecycle read, made after the token's, so a sweep the user has left behind
/// by then sends nothing new; [window] is the sweep's own length, after which
/// the session is free for the user's next action. `null` when the latch
/// cannot be read. Never throws.
Future<BackgroundSendsFfi?> sweepSendsInFront(
  BackgroundSendsLatch latch, {
  required bool Function() inFront,
  required Duration window,
}) async {
  try {
    final epoch = await latch.backgroundSendsEpoch();
    return BackgroundSendsFfi(
      epoch: epoch,
      permitted: inFront(),
      windowMs: BigInt.from(window.inMilliseconds),
    );
  } on Object catch (e) {
    debugPrint('[BackgroundSends] latch unreadable: ${e.runtimeType}');
    return null;
  }
}
