// Owner decision D1: the circle the user last selected is restored at launch,
// from the encrypted circle store and nowhere else; with nothing ever chosen
// and exactly one circle, that circle is selected.
//
// What is held here: each stored state restores as it should; the restore
// runs once per identity and never over a choice the user already made; a
// store that cannot be read restores nothing and writes nothing; a user's
// choice takes effect at once whatever becomes of its write; nothing of one
// identity's selection reaches the next; and no preference is ever written.
import 'dart:async';

import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:haven/src/providers/circles_provider.dart';
import 'package:haven/src/providers/identity_scope.dart';
import 'package:haven/src/providers/service_providers.dart';
import 'package:haven/src/services/circle_service.dart';
import 'package:shared_preferences/shared_preferences.dart';

import '../mocks/mock_circle_service.dart';

const _a = [1, 1, 1];
const _b = [2, 2, 2];
const _c = [3, 3, 3];

Circle _circle(List<int> id, String name) => TestCircleFactory.createCircle(
  mlsGroupId: id,
  nostrGroupId: [...id, 9],
  displayName: name,
);

/// A store whose writes each land when the test lets them: every write is a
/// bridge call of its own, and two in flight at once can answer in either
/// order.
class _GatedWrites extends MockCircleService {
  _GatedWrites({super.circles});

  /// One per write that reached the store, in the order they reached it.
  final List<Completer<void>> gates = [];

  @override
  Future<CircleSelectionWrite> setCircleSelection(List<int>? mlsGroupId) async {
    final gate = Completer<void>();
    gates.add(gate);
    await gate.future;
    return super.setCircleSelection(mlsGroupId);
  }

  /// Lets every write that is waiting land, the newest first, until none is.
  Future<void> landNewestFirst() async {
    await pumpEventQueue();
    while (gates.any((gate) => !gate.isCompleted)) {
      gates.lastWhere((gate) => !gate.isCompleted).complete();
      await pumpEventQueue();
    }
  }
}

/// Runs [invalidateIdentityScope], which only a provider's `Ref` can.
final _endIdentity = Provider<void Function()>(
  (ref) =>
      () => invalidateIdentityScope(ref),
);

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  setUp(() => SharedPreferences.setMockInitialValues({}));

  ProviderContainer containerOver(CircleService Function() service) {
    final container = ProviderContainer(
      overrides: [circleServiceProvider.overrideWith((ref) => service())],
    );
    addTearDown(container.dispose);
    return container;
  }

  /// The list as a launch reads it, and the selection that is on screen with
  /// it: the id is restored before the list resolves.
  Future<List<int>?> launch(ProviderContainer container) async {
    await container.read(circlesProvider.future);
    return container.read(selectedCircleProvider)?.mlsGroupId;
  }

  group('each stored state restores as it should', () {
    test('a stored circle is selected when the list holds it', () async {
      final store = MockCircleService(
        circles: [_circle(_a, 'Family'), _circle(_b, 'Friends')],
      )..storedSelection = const CircleChosen(_b);

      expect(await launch(containerOver(() => store)), _b);
    });

    test(
      'a stored circle the list does not hold selects nothing, even with one '
      'circle',
      () async {
        final store = MockCircleService(circles: [_circle(_a, 'Family')])
          ..storedSelection = const CircleChosen(_c);
        final container = containerOver(() => store);

        expect(await launch(container), isNull);
        expect(container.read(selectedCircleIdProvider), isNull);
      },
    );

    test('the choice of no circle is honoured, even with one circle', () async {
      final store = MockCircleService(circles: [_circle(_a, 'Family')])
        ..storedSelection = const NoCircleChosen();

      expect(await launch(containerOver(() => store)), isNull);
    });

    test(
      'never chosen with exactly one circle selects it, and stores nothing',
      () async {
        final store = MockCircleService(circles: [_circle(_a, 'Family')]);

        expect(await launch(containerOver(() => store)), _a);
        await pumpEventQueue();
        expect(
          store.selectionWrites,
          isEmpty,
          reason:
              'a circle the user never chose was stored as their choice: a '
              'second circle would inherit it',
        );
        expect(store.storedSelection, isA<CircleNeverChosen>());
      },
    );

    test('never chosen with several circles selects nothing', () async {
      final store = MockCircleService(
        circles: [_circle(_a, 'Family'), _circle(_b, 'Friends')],
      );

      expect(await launch(containerOver(() => store)), isNull);
    });

    test('never chosen with no circle selects nothing', () async {
      final store = MockCircleService();
      final container = containerOver(() => store);

      expect(await launch(container), isNull);
      expect(container.read(selectedCircleIdProvider), isNull);
    });
  });

  group('once per identity', () {
    test('a later list read restores nothing: a deselect stays', () async {
      final store = MockCircleService(
        circles: [_circle(_a, 'Family'), _circle(_b, 'Friends')],
      )..storedSelection = const CircleChosen(_b);
      final container = containerOver(() => store);
      expect(await launch(container), _b);

      container.read(circleSelectionControllerProvider).choose(null);
      // The deselect's write fails, so only the once-per-identity rule can
      // keep the stored circle from coming back.
      store
        ..storedSelection = const CircleChosen(_b)
        ..selectionWriteOutcome = CircleSelectionWrite.notStored;
      container.invalidate(circlesProvider);

      expect(await launch(container), isNull);
      expect(
        store.selectionReads,
        1,
        reason: 'the stored selection was read again at a list refresh',
      );
    });

    test(
      'a circle that ended leaves nothing selected, though one circle is left',
      () async {
        final circles = [_circle(_a, 'Family'), _circle(_b, 'Friends')];
        final store = MockCircleService(circles: circles)
          ..storedSelection = const CircleChosen(_b);
        final container = containerOver(() => store);
        expect(await launch(container), _b);

        // The leave's own steps: the row goes, the store forgets the
        // selection with it, and the selection is cleared in memory.
        circles.removeLast();
        store.storedSelection = const CircleNeverChosen();
        container.read(selectedCircleIdProvider.notifier).state = null;
        container.invalidate(circlesProvider);

        expect(await launch(container), isNull);
        await pumpEventQueue();
        expect(
          store.selectionWrites,
          isEmpty,
          reason: '"none" was stored for a circle that ended',
        );
      },
    );
  });

  group('a choice the user made first wins', () {
    test('made before the list resolves', () async {
      final listRead = Completer<void>();
      final store =
          MockCircleService(
              circles: [_circle(_a, 'Family'), _circle(_b, 'Friends')],
            )
            ..storedSelection = const CircleChosen(_b)
            ..getVisibleCirclesGate = listRead.future;
      final container = containerOver(() => store);
      final launched = launch(container);

      container.read(circleSelectionControllerProvider).choose(_a);
      listRead.complete();

      expect(await launched, _a);
    });

    test('made while the stored selection is being read', () async {
      final selectionRead = Completer<void>();
      final store =
          MockCircleService(
              circles: [_circle(_a, 'Family'), _circle(_b, 'Friends')],
            )
            ..storedSelection = const CircleChosen(_b)
            ..circleSelectionGate = selectionRead.future
            // The deselect's write fails, so the read in flight still answers
            // the stored circle: only the choice having come first can win.
            ..selectionWriteOutcome = CircleSelectionWrite.notStored;
      final container = containerOver(() => store);
      final launched = launch(container);
      await pumpEventQueue();
      expect(store.selectionReads, 1);

      container.read(circleSelectionControllerProvider).choose(null);
      selectionRead.complete();

      expect(await launched, isNull);
      expect(container.read(selectedCircleIdProvider), isNull);
    });
  });

  test(
    'a selection already in memory is not replaced by the restore',
    () async {
      final listRead = Completer<void>();
      final store =
          MockCircleService(
              circles: [_circle(_a, 'Family'), _circle(_b, 'Friends')],
            )
            ..storedSelection = const CircleChosen(_b)
            ..getVisibleCirclesGate = listRead.future;
      final container = containerOver(() => store);
      final launched = launch(container);

      // Set directly, as a flow that is not the controller's would.
      container.read(selectedCircleIdProvider.notifier).state = _a;
      listRead.complete();

      expect(await launched, _a);
    },
  );

  group('a store that cannot be read', () {
    test('restores nothing and writes nothing', () async {
      final store = MockCircleService(circles: [_circle(_a, 'Family')])
        ..storedSelection = const CircleSelectionUnknown();
      final container = containerOver(() => store);

      expect(
        await launch(container),
        isNull,
        reason: 'the only circle was selected over an unreadable store',
      );
      await pumpEventQueue();
      expect(store.selectionWrites, isEmpty);
    });

    test('is asked again at the next list read, and then restores', () async {
      final store = MockCircleService(
        circles: [_circle(_a, 'Family'), _circle(_b, 'Friends')],
      )..storedSelection = const CircleSelectionUnknown();
      final container = containerOver(() => store);
      expect(await launch(container), isNull);

      store.storedSelection = const CircleChosen(_b);
      container.invalidate(circlesProvider);

      expect(await launch(container), _b);
      expect(store.selectionWrites, isEmpty);
    });

    test('a read that throws is contained: the list still resolves', () async {
      final store = _ThrowingSelectionStore([_circle(_a, 'Family')]);
      final container = containerOver(() => store);

      expect(await launch(container), isNull);
      expect(container.read(circlesProvider).value, hasLength(1));
    });
  });

  group("a user's choice", () {
    test('takes effect at once, and is stored', () async {
      final store = MockCircleService(
        circles: [_circle(_a, 'Family'), _circle(_b, 'Friends')],
      );
      final container = containerOver(() => store);
      expect(await launch(container), isNull);

      container.read(circleSelectionControllerProvider).choose(_b);

      // Before anything is awaited: the write has not answered.
      expect(container.read(selectedCircleProvider)?.mlsGroupId, _b);
      await pumpEventQueue();
      expect(store.selectionWrites, [_b]);
    });

    test('of no circle is stored as that, and honoured at the next launch even '
        'with one circle', () async {
      final store = MockCircleService(circles: [_circle(_a, 'Family')]);
      final first = containerOver(() => store);
      expect(await launch(first), _a);

      first.read(circleSelectionControllerProvider).choose(null);
      await pumpEventQueue();
      expect(store.selectionWrites, [null]);
      expect(store.storedSelection, isA<NoCircleChosen>());

      // The next launch: a new process over the same store.
      expect(await launch(containerOver(() => store)), isNull);
    });

    test('two made close together are stored in the order they were made, '
        'whichever write would answer first', () async {
      final store = _GatedWrites(
        circles: [_circle(_a, 'Family'), _circle(_b, 'Friends')],
      );
      final container = containerOver(() => store);
      expect(await launch(container), isNull);

      container.read(circleSelectionControllerProvider)
        ..choose(_a)
        ..choose(_b);
      expect(container.read(selectedCircleProvider)?.mlsGroupId, _b);
      await store.landNewestFirst();

      expect(store.selectionWrites, [_a, _b]);
      expect(
        store.storedSelection,
        isA<CircleChosen>().having((c) => c.mlsGroupId, 'mlsGroupId', _b),
        reason: 'the next launch would restore the older choice',
      );
    });

    test('one whose write fails does not hold back the next', () async {
      final store = _GatedWrites(
        circles: [_circle(_a, 'Family'), _circle(_b, 'Friends')],
      );
      final container = containerOver(() => store);
      expect(await launch(container), isNull);

      container.read(circleSelectionControllerProvider)
        ..choose(_a)
        ..choose(_b);
      await pumpEventQueue();
      store.gates.first.completeError(StateError('store busy'));
      await store.landNewestFirst();

      expect(store.selectionWrites, [_b]);
      expect(
        store.storedSelection,
        isA<CircleChosen>().having((c) => c.mlsGroupId, 'mlsGroupId', _b),
      );
    });

    for (final (name, fail) in <(String, void Function(MockCircleService))>[
      (
        'answers not stored',
        (s) => s.selectionWriteOutcome = CircleSelectionWrite.notStored,
      ),
      (
        'answers unknown circle',
        (s) => s.selectionWriteOutcome = CircleSelectionWrite.unknownCircle,
      ),
      ('throws', (s) => s.selectionWriteThrows = StateError('store busy')),
    ]) {
      test('stays applied when its write $name', () async {
        final store = MockCircleService(
          circles: [_circle(_a, 'Family'), _circle(_b, 'Friends')],
        );
        fail(store);
        final container = containerOver(() => store);
        expect(await launch(container), isNull);

        container.read(circleSelectionControllerProvider).choose(_b);
        await pumpEventQueue();

        expect(store.selectionWrites, [_b]);
        expect(
          container.read(selectedCircleProvider)?.mlsGroupId,
          _b,
          reason: 'a failed write undid the selection the user made',
        );
      });
    }
  });

  group('an identity change', () {
    test('leaves nothing of the old selection in memory, and the next identity '
        'restores its own', () async {
      final first = MockCircleService(
        circles: [_circle(_a, 'Family'), _circle(_b, 'Friends')],
      )..storedSelection = const CircleChosen(_b);
      final second = MockCircleService(
        circles: [_circle(_c, 'Work'), _circle(_a, 'Other')],
      )..storedSelection = const CircleChosen(_c);
      var current = first;
      final container = containerOver(() => current);
      expect(await launch(container), _b);

      // A logout and a login: the scope goes, and the service is replaced.
      current = second;
      container
        ..invalidate(circleServiceProvider)
        ..read(_endIdentity)();

      expect(
        container.read(selectedCircleIdProvider),
        isNull,
        reason: "the previous identity's selection was still in memory",
      );
      expect(await launch(container), _c);
      expect(second.selectionReads, 1);
    });

    test(
      'a restore still in flight for the old identity selects nothing in the '
      'next',
      () async {
        final selectionRead = Completer<void>();
        final first =
            MockCircleService(
                circles: [_circle(_a, 'Family'), _circle(_b, 'Friends')],
              )
              ..storedSelection = const CircleChosen(_b)
              ..circleSelectionGate = selectionRead.future;
        final second = MockCircleService(
          circles: [_circle(_b, 'Same id, other identity'), _circle(_c, 'W')],
        );
        var current = first;
        final container = containerOver(() => current);
        final launched = launch(container);
        await pumpEventQueue();
        expect(first.selectionReads, 1);

        current = second;
        container
          ..invalidate(circleServiceProvider)
          ..read(_endIdentity)();
        selectionRead.complete();
        await launched;
        await pumpEventQueue();

        expect(container.read(selectedCircleIdProvider), isNull);
        expect(await launch(container), isNull);
      },
    );
  });

  test(
    'no preference is written by a restore, a choice or a deselect',
    () async {
      final store = MockCircleService(
        circles: [_circle(_a, 'Family'), _circle(_b, 'Friends')],
      )..storedSelection = const CircleChosen(_b);
      final container = containerOver(() => store);
      expect(await launch(container), _b);

      container.read(circleSelectionControllerProvider)
        ..choose(_a)
        ..choose(null);
      await pumpEventQueue();

      final prefs = await SharedPreferences.getInstance();
      await prefs.reload();
      expect(
        prefs.getKeys(),
        isEmpty,
        reason: 'the selection belongs in the encrypted circle store alone',
      );
      expect(store.selectionWrites, [_a, null]);
    },
  );
}

/// A store whose selection read throws, breaking the interface's promise.
class _ThrowingSelectionStore extends MockCircleService {
  _ThrowingSelectionStore(List<Circle> circles) : super(circles: circles);

  @override
  Future<StoredCircleSelection> circleSelection() async =>
      throw StateError('store busy');
}
