/// The stored circle selection (owner decision D1), at the service boundary.
///
/// The bridge's types become the service's own here, and every failure
/// becomes a typed answer: a store that cannot be read is "unknown", never a
/// state the restore would act on, and no error text is inspected or passed
/// on (Security Rule 8). A wiped service never reaches Rust.
library;

import 'package:flutter/foundation.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:haven/src/rust/api.dart';
import 'package:haven/src/services/circle_service.dart';
import 'package:haven/src/services/nostr_circle_service.dart';

import '../mocks/mock_relay_service.dart';

class _FakeManager implements CircleManagerFfi {
  /// What `circleSelection` answers; `null` makes it throw.
  CircleSelectionFfi? stored = const CircleSelectionFfi(
    state: CircleSelectionStateFfi.neverChosen,
  );

  /// What `setCircleSelection` answers; `null` makes it throw.
  CircleSelectionOutcomeFfi? writeOutcome = CircleSelectionOutcomeFfi.stored;

  int reads = 0;
  final List<Uint8List?> writes = [];

  @override
  Future<CircleSelectionFfi> circleSelection() async {
    reads++;
    // An id in the text, as a store error could carry: nothing may echo it.
    return stored ?? (throw Exception('store busy for group 0a0b0c'));
  }

  @override
  Future<CircleSelectionOutcomeFfi> setCircleSelection({
    Uint8List? mlsGroupId,
  }) async {
    writes.add(mlsGroupId);
    return writeOutcome ?? (throw Exception('store busy for group 0a0b0c'));
  }

  @override
  void dispose() {}

  @override
  bool get isDisposed => false;

  @override
  dynamic noSuchMethod(Invocation invocation) =>
      throw UnimplementedError('unexpected call: ${invocation.memberName}');
}

NostrCircleService _service(_FakeManager manager) =>
    NostrCircleService.withInjectedManager(
      relayService: MockRelayService(),
      injectedManager: manager,
    );

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  /// Every line [body] prints through `debugPrint`.
  Future<List<String>> logged(Future<void> Function() body) async {
    final lines = <String>[];
    final original = debugPrint;
    debugPrint = (message, {wrapWidth}) => lines.add(message ?? '');
    try {
      await body();
    } finally {
      debugPrint = original;
    }
    return lines;
  }

  group('circleSelection', () {
    test('each stored state becomes its own typed answer', () async {
      final manager = _FakeManager();
      final service = _service(manager);

      expect(await service.circleSelection(), isA<CircleNeverChosen>());

      manager.stored = const CircleSelectionFfi(
        state: CircleSelectionStateFfi.noCircle,
      );
      expect(await service.circleSelection(), isA<NoCircleChosen>());

      manager.stored = CircleSelectionFfi(
        state: CircleSelectionStateFfi.circle,
        mlsGroupId: Uint8List.fromList([7, 8, 9]),
      );
      final chosen = await service.circleSelection();
      expect(chosen, isA<CircleChosen>());
      expect((chosen as CircleChosen).mlsGroupId, [7, 8, 9]);
    });

    test('a circle state with no id is unknown, not a selection', () async {
      final manager = _FakeManager()
        ..stored = const CircleSelectionFfi(
          state: CircleSelectionStateFfi.circle,
        );

      expect(
        await _service(manager).circleSelection(),
        isA<CircleSelectionUnknown>(),
      );
    });

    test('a read that throws is unknown, and logs its type only', () async {
      final manager = _FakeManager()..stored = null;
      final service = _service(manager);

      late StoredCircleSelection answer;
      final lines = await logged(
        () async => answer = await service.circleSelection(),
      );

      expect(answer, isA<CircleSelectionUnknown>());
      expect(lines.join('\n'), isNot(contains('0a0b0c')));
      expect(lines.join('\n'), isNot(contains('store busy')));
    });

    test('a wiped service answers unknown without reaching Rust', () async {
      final manager = _FakeManager()
        ..stored = CircleSelectionFfi(
          state: CircleSelectionStateFfi.circle,
          mlsGroupId: Uint8List.fromList([7, 8, 9]),
        );
      final service = _service(manager);
      await service.closeAndInvalidate();

      expect(await service.circleSelection(), isA<CircleSelectionUnknown>());
      expect(manager.reads, 0);
    });
  });

  group('setCircleSelection', () {
    test('a circle is written by its id, and no circle as null', () async {
      final manager = _FakeManager();
      final service = _service(manager);

      expect(
        await service.setCircleSelection([7, 8, 9]),
        CircleSelectionWrite.stored,
      );
      expect(
        await service.setCircleSelection(null),
        CircleSelectionWrite.stored,
      );

      expect(manager.writes, hasLength(2));
      expect(listEquals(manager.writes[0], [7, 8, 9]), isTrue);
      expect(manager.writes[1], isNull);
    });

    test('an id that names no circle is its own typed answer', () async {
      final manager = _FakeManager()
        ..writeOutcome = CircleSelectionOutcomeFfi.unknownCircle;

      expect(
        await _service(manager).setCircleSelection([7, 8, 9]),
        CircleSelectionWrite.unknownCircle,
      );
    });

    test('a write that throws is not stored, and logs its type only', () async {
      final manager = _FakeManager()..writeOutcome = null;
      final service = _service(manager);

      late CircleSelectionWrite answer;
      final lines = await logged(
        () async => answer = await service.setCircleSelection([7, 8, 9]),
      );

      expect(answer, CircleSelectionWrite.notStored);
      expect(lines.join('\n'), isNot(contains('0a0b0c')));
      expect(lines.join('\n'), isNot(contains('store busy')));
    });

    test('a wiped service stores nothing and never reaches Rust', () async {
      final manager = _FakeManager();
      final service = _service(manager);
      await service.closeAndInvalidate();

      expect(
        await service.setCircleSelection([7, 8, 9]),
        CircleSelectionWrite.notStored,
      );
      expect(manager.writes, isEmpty);
    });
  });
}
