/// The word one isolate leaves another that a relay took a change.
///
/// The core says so once (`changeNewlyAccepted`), to the isolate whose session
/// sent the change. On Android that can be the sharing service's or the
/// catch-up worker's, which have no clock check to tell: without this the
/// app would go on saying that the phone's clock is wrong after the user set
/// it right.
library;

import 'dart:async';

import 'package:haven/src/rust/api.dart' show RelayManagerFfi;
import 'package:haven/src/services/clock_skew_detector.dart';
import 'package:haven/src/services/nostr_relay_service.dart';
import 'package:shared_preferences/shared_preferences.dart';

/// SharedPreferences key of the mark: present and `true`, or absent. It holds
/// no circle, time or count.
const String kChangeTakenKey = 'haven.change_taken';

/// Leaves, drops and answers the mark.
///
/// It can only end a complaint, and only one older than itself: a refusal
/// drops it, and until that drop is known to have landed [settle] ends
/// nothing. A failed read or write changes nothing else and is told to
/// nobody, a log included.
class ChangeTakenMark {
  /// Creates the mark's one user in this isolate; [prefs] is a test seam.
  ChangeTakenMark({Future<SharedPreferences> Function()? prefs})
    : _prefs = prefs ?? SharedPreferences.getInstance;

  final Future<SharedPreferences> Function() _prefs;

  /// Refusals heard, and how many of them the mark was dropped after.
  int _refusals = 0;
  int _dropped = 0;

  Future<void> _last = Future<void>.value();

  /// Runs [step] after every one asked before it. Never throws.
  Future<void> _then(Future<void> Function(SharedPreferences prefs) step) =>
      _last = _last.then((_) async {
        try {
          await step(await _prefs());
        } on Object catch (_) {
          // The complaint then stands until a relay next takes a change.
        }
      });

  /// A relay took a change.
  void taken() =>
      unawaited(_then((prefs) => prefs.setBool(kChangeTakenKey, true)));

  /// A relay refused a change over the clock: whatever was taken before is no
  /// answer to that.
  void refused() {
    _refusals++;
    unawaited(_then(_drop));
  }

  Future<void> _drop(SharedPreferences prefs) async {
    final upTo = _refusals;
    if (await prefs.remove(kChangeTakenKey)) _dropped = upTo;
  }

  /// Ends [detector]'s complaint about a change if another isolate marked one
  /// taken since it was raised, and drops the mark. Without such a complaint
  /// it reads nothing. Never throws.
  Future<void> settle(ClockSkewDetector detector) {
    if (detector.complaintAbout(ClockedSend.change) == null) {
      return Future<void>.value();
    }
    return _then((prefs) async {
      final refusals = _refusals;
      if (_dropped != refusals) return _drop(prefs);
      await prefs.reload();
      if (prefs.getBool(kChangeTakenKey) != true) return;
      // One refused while this read is not answered by what it found.
      if (_refusals != refusals) return;
      detector.recordRelayAccepted(ClockedSend.change);
      await prefs.remove(kChangeTakenKey);
    });
  }
}

/// The relay service of an isolate that has no clock check of its own: what
/// its relays say of a change reaches the app's through the mark. [openPool]
/// is a test seam.
NostrRelayService markingRelayService({
  ChangeTakenMark? mark,
  Future<RelayManagerFfi> Function()? openPool,
}) {
  final word = mark ?? ChangeTakenMark();
  return NostrRelayService(
    openPool: openPool,
    onClockRejected: (send, _) {
      if (send == ClockedSend.change) word.refused();
    },
    onRelayAccepted: (send) {
      if (send == ClockedSend.change) word.taken();
    },
  );
}
