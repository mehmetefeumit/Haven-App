import 'dart:async';

import 'package:haven/src/rust/api.dart';
import 'package:haven/src/services/change_notices.dart';

/// A change notice holding [notes].
class FakeNotice implements ChangeNoticeFfi {
  FakeNotice(this._notes);

  final List<ChangeNoteFfi> _notes;

  @override
  List<ChangeNoteFfi> notes() => _notes;

  @override
  void dispose() {}

  @override
  bool get isDisposed => false;
}

/// A circle manager whose notice for any circle holds [notes] (or [error] is
/// thrown), and whose acknowledgements answer [acks] in turn, recording the
/// notices acknowledged.
class FakeNoticeManager implements CircleManagerFfi {
  FakeNoticeManager({this.notes = const [], this.acks = const [true]});

  /// What the next read hands over; a test changes it to write a note.
  List<ChangeNoteFfi> notes;

  /// When set, what the next read of a circle hands over, by its group id;
  /// [notes] otherwise.
  List<ChangeNoteFfi> Function(List<int> mlsGroupId)? notesFor;

  /// When set, a read answers only once it completes.
  Completer<void>? readGate;

  /// When set, every acknowledgement throws it.
  Object? ackError;

  /// When set, every read throws it.
  Object? error;

  final List<bool> acks;
  final List<ChangeNoticeFfi> acknowledged = [];

  /// The notes each acknowledged notice held, in order.
  final List<List<ChangeNoteFfi>> acknowledgedNotes = [];
  int reads = 0;

  @override
  Future<ChangeNoticeFfi> changeNotice({required List<int> mlsGroupId}) async {
    reads++;
    // What the circle carried when the read was asked for: a read that waits
    // answers what it read, not what was written since.
    final read = List.of(notesFor?.call(mlsGroupId) ?? notes);
    await readGate?.future;
    final failure = error;
    if (failure != null) Error.throwWithStackTrace(failure, StackTrace.current);
    return FakeNotice(read);
  }

  @override
  Future<bool> acknowledgeShownNotice({required ChangeNoticeFfi notice}) async {
    acknowledged.add(notice);
    acknowledgedNotes.add(notice.notes());
    final failure = ackError;
    if (failure != null) return Future<bool>.error(failure);
    return acks[(acknowledged.length - 1).clamp(0, acks.length - 1)];
  }

  @override
  void dispose() {}

  @override
  bool get isDisposed => false;

  @override
  dynamic noSuchMethod(Invocation invocation) =>
      throw UnimplementedError('unexpected call: ${invocation.memberName}');
}

/// The reader over [manager], for `changeNoticesProvider.overrideWithValue`.
ChangeNotices fakeChangeNotices(FakeNoticeManager manager) =>
    ChangeNotices(manager: () async => manager);
