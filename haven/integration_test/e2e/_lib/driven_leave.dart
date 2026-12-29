/// A leave through the driver entries production uses, for integration tests
/// whose leaver has no UI.
library;

import 'package:flutter_test/flutter_test.dart';
import 'package:haven/src/rust/api.dart';

/// How long [proposeLeaveForTest] carries a pending leave on: a relay silent
/// past that fails the test.
const _pendingLeaveDeadline = Duration(seconds: 60);

/// The wait before a pending leave is carried on when the core names none.
const _unnamedLeaveWait = Duration(seconds: 2);

/// Leaves [mlsGroupId] as a press of Leave does and carries the leave on, as
/// production's follow-up does, until a relay holds its proposal. Fails the
/// test on any other end.
///
/// The leaver keeps its copy of the circle until a remaining member commits
/// the proposal and the leaver takes that commit in.
Future<void> proposeLeaveForTest({
  required RelayManagerFfi relay,
  required CircleManagerFfi circle,
  required List<int> mlsGroupId,
}) async {
  // Monotonic: the clock-skew lane moves the device's wall clock.
  final elapsed = Stopwatch()..start();
  var leave = await relay.leaveDriven(
    circle: circle,
    mlsGroupId: mlsGroupId,
    foreground: true,
  );
  while (leave.status == LeaveStatusFfi.pending ||
      leave.status == LeaveStatusFfi.engineHeld) {
    final named = leave.retryAfterMs;
    final wait = named == null
        ? _unnamedLeaveWait
        : Duration(milliseconds: named.toInt());
    if (elapsed.elapsed + wait > _pendingLeaveDeadline) {
      fail(
        'the leave was still not proposed at the deadline: '
        // harness-log-ok: a closed LeaveStatusFfi variant name
        'status=${leave.status.name}',
      );
    }
    await Future<void>.delayed(wait);
    leave = await relay.resumeLeaveDriven(
      circle: circle,
      mlsGroupId: mlsGroupId,
      foreground: true,
    );
  }
  expect(
    leave.status,
    LeaveStatusFfi.proposed,
    reason: 'a leave with members remaining ends in a proposal a relay holds',
  );
}
