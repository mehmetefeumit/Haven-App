// W3.3: the circle names shown while the circle list is still opening.
//
// What is held here: the names are read once per identity scope, and only
// until the list answers — then they are dropped and never read again; they
// are read only for a loaded identity and never while a logout wipe is still
// owed, when the store on disk may be the previous identity's; every failure
// is "unknown", never "no circles"; and nothing of one identity's names
// reaches the next.
import 'dart:async';

import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:haven/src/providers/circles_provider.dart';
import 'package:haven/src/providers/identity_scope.dart';
import 'package:haven/src/providers/service_providers.dart';
import 'package:haven/src/services/circle_service.dart';
import 'package:haven/src/services/identity_service.dart';
import 'package:haven/src/services/pending_mls_wipe_service.dart';
import 'package:shared_preferences/shared_preferences.dart';

import '../helpers/log_capture.dart';
import '../mocks/mock_circle_service.dart';

final _identity = Identity(
  pubkeyHex: kTestPubkeyHex,
  npub: kTestNpub,
  createdAt: DateTime.utc(2026),
);

class _Identities extends Fake implements IdentityService {
  /// The identity in memory; `null` is none loaded.
  Identity? loaded = _identity;

  /// When non-null, [getIdentity] waits on this before answering.
  Future<void>? gate;

  /// When set, [getIdentity] throws it.
  Exception? boom;

  int reads = 0;

  @override
  Future<Identity?> getIdentity() async {
    reads++;
    if (gate != null) await gate;
    if (boom != null) throw boom!;
    return loaded;
  }

  @override
  Future<bool> hasIdentity() async => loaded != null;
}

/// A circle service that breaks the interface's "never throws".
class _ThrowingPreview extends MockCircleService {
  @override
  Future<CircleNamesPreview> circleNamesPreview() async {
    namesPreviewReads++;
    throw Exception('could not read circle Hiking');
  }
}

/// A circle service that answers each read of the names with the next of
/// [answers].
class _NamesInTurn extends MockCircleService {
  _NamesInTurn(this.answers);

  final List<Future<CircleNamesPreview>> answers;

  @override
  Future<CircleNamesPreview> circleNamesPreview() =>
      answers[namesPreviewReads++];
}

/// Runs [invalidateIdentityScope], which only a provider's `Ref` can.
final _endIdentity = Provider<void Function()>(
  (ref) =>
      () => invalidateIdentityScope(ref),
);

final _names = CircleNamesKnown(const ['Family', 'Hiking'], selected: 1);

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  late MockCircleService store;
  late _Identities identities;
  late Completer<void> listGate;

  setUp(() {
    SharedPreferences.setMockInitialValues({});
    listGate = Completer<void>();
    store =
        MockCircleService(
            circles: [TestCircleFactory.createCircle(displayName: 'Family')],
          )
          ..namesPreview = _names
          ..getVisibleCirclesGate = listGate.future;
    identities = _Identities();
  });

  /// A container whose circle names are being watched, as the selector
  /// watches them, with every value they took.
  (ProviderContainer, List<CircleNamesPreview>) watched({
    CircleService Function()? service,
  }) {
    final container = ProviderContainer(
      overrides: [
        circleServiceProvider.overrideWith((ref) => (service ?? () => store)()),
        identityServiceProvider.overrideWithValue(identities),
      ],
    );
    addTearDown(container.dispose);
    final seen = <CircleNamesPreview>[];
    container.listen(
      circleNamesPreviewProvider,
      (_, next) => seen.add(next),
      fireImmediately: true,
    );
    return (container, seen);
  }

  group('while the list is still opening', () {
    test('the names are unknown, then what the store read', () async {
      final (container, seen) = watched();

      expect(seen, [isA<CircleNamesUnknown>()]);
      await pumpEventQueue();

      expect(seen, [isA<CircleNamesUnknown>(), _names]);
      expect(container.read(circleNamesPreviewProvider), _names);
    });

    test('they are read once, however often they are looked at', () async {
      final (container, _) = watched();
      await pumpEventQueue();

      for (var i = 0; i < 3; i++) {
        container.read(circleNamesPreviewProvider);
        await pumpEventQueue();
      }

      expect(store.namesPreviewReads, 1);
    });

    test(
      'a store that cannot say stays unknown, and is not asked again',
      () async {
        store.namesPreview = const CircleNamesUnknown();
        final (_, seen) = watched();
        await pumpEventQueue();

        expect(seen, [isA<CircleNamesUnknown>()]);
        expect(store.namesPreviewReads, 1);
      },
    );

    test('known and empty is passed on as known and empty', () async {
      // Whether to show it is the reader's call; it is never the list.
      store.namesPreview = CircleNamesKnown(const []);
      final (container, _) = watched();
      await pumpEventQueue();

      expect(
        container.read(circleNamesPreviewProvider),
        CircleNamesKnown(const []),
      );
      expect(container.read(circlesProvider).hasValue, isFalse);
    });
  });

  group('once the list answers', () {
    test('the names are dropped, and never read again', () async {
      final (container, seen) = watched();
      await pumpEventQueue();
      expect(seen.last, _names);

      listGate.complete();
      await container.read(circlesProvider.future);

      expect(seen.last, isA<CircleNamesUnknown>());
      expect(
        container.read(circleNamesPreviewProvider),
        isA<CircleNamesUnknown>(),
      );

      // A re-read of the list, as a refresh makes, asks for no names.
      container.invalidate(circlesProvider);
      await container.read(circlesProvider.future);
      await pumpEventQueue();

      expect(seen.last, isA<CircleNamesUnknown>());
      expect(store.namesPreviewReads, 1);
    });

    test(
      'a list that fails drops them too: the failure is what is shown',
      () async {
        store.shouldThrowOnGetCircles = true;
        final (container, seen) = watched();
        await pumpEventQueue();
        expect(seen.last, _names);

        listGate.complete();
        await expectLater(
          container.read(circlesProvider.future),
          throwsA(anything),
        );

        expect(seen.last, isA<CircleNamesUnknown>());
        expect(store.namesPreviewReads, 1);
      },
    );

    test('names that land after the list has answered are discarded', () async {
      final namesGate = Completer<void>();
      store.namesPreviewGate = namesGate.future;
      final (container, seen) = watched();
      await pumpEventQueue();
      expect(store.namesPreviewReads, 1);

      listGate.complete();
      await container.read(circlesProvider.future);
      namesGate.complete();
      await pumpEventQueue();

      expect(seen, everyElement(isA<CircleNamesUnknown>()));
    });

    test(
      'names first asked for after the list answered are never read',
      () async {
        store.getVisibleCirclesGate = null;
        final container = ProviderContainer(
          overrides: [
            circleServiceProvider.overrideWithValue(store),
            identityServiceProvider.overrideWithValue(identities),
          ],
        );
        addTearDown(container.dispose);
        await container.read(circlesProvider.future);

        expect(
          container.read(circleNamesPreviewProvider),
          isA<CircleNamesUnknown>(),
        );
        await pumpEventQueue();

        expect(store.namesPreviewReads, 0);
        expect(identities.reads, 0);
      },
    );

    test('the names never become the list or the selection', () async {
      final (container, _) = watched();
      await pumpEventQueue();

      expect(container.read(circlesProvider).hasValue, isFalse);
      expect(container.read(selectedCircleIdProvider), isNull);
      expect(container.read(selectedCircleProvider), isNull);
      expect(store.selectionWrites, isEmpty);
    });
  });

  group('whose circles they are', () {
    test('no identity loaded: unknown, and the store is not asked', () async {
      identities.loaded = null;
      final (_, seen) = watched();
      await pumpEventQueue();

      expect(seen, [isA<CircleNamesUnknown>()]);
      expect(store.namesPreviewReads, 0);
    });

    test(
      'an identity that cannot be read: unknown, logged by type only',
      () async {
        identities.boom = Exception('storage of npub1secret is locked');
        final logs = LogCapture.install();
        final (_, seen) = watched();
        await pumpEventQueue();

        expect(seen, [isA<CircleNamesUnknown>()]);
        expect(store.namesPreviewReads, 0);
        logs.assertNoNeedles(const ['npub1secret', 'storage of']);
      },
    );

    test('a logout wipe still owed: unknown, and neither the identity nor the '
        'store is asked', () async {
      SharedPreferences.setMockInitialValues({kPendingMlsWipeKey: true});
      final (_, seen) = watched();
      await pumpEventQueue();

      expect(seen, [isA<CircleNamesUnknown>()]);
      expect(identities.reads, 0);
      expect(store.namesPreviewReads, 0);
    });

    test('a logout that begins while the identity is being read: unknown, and '
        'the store is not asked', () async {
      final identityGate = Completer<void>();
      identities.gate = identityGate.future;
      final (_, seen) = watched();
      await pumpEventQueue();
      expect(identities.reads, 1);

      // A logout marks its wipe before it does anything else.
      final prefs = await SharedPreferences.getInstance();
      await PendingMlsWipeService(
        prefs: prefs,
        circleService: store,
      ).setPending();
      identityGate.complete();
      await pumpEventQueue();

      expect(seen, [isA<CircleNamesUnknown>()]);
      expect(store.namesPreviewReads, 0);
    });

    test(
      'a wipe marker that was cleared does not hold the names back',
      () async {
        SharedPreferences.setMockInitialValues({kPendingMlsWipeKey: false});
        final (_, seen) = watched();
        await pumpEventQueue();

        expect(seen.last, _names);
      },
    );

    test('a service that throws is unknown, logged by type only', () async {
      final logs = LogCapture.install();
      final (_, seen) = watched(service: _ThrowingPreview.new);
      await pumpEventQueue();

      expect(seen, [isA<CircleNamesUnknown>()]);
      logs.assertNoNeedles(const ['Hiking', 'could not read']);
    });
  });

  group('when the identity changes', () {
    test(
      'names still being read for the last identity are never shown',
      () async {
        final lastIdentitys = Completer<CircleNamesPreview>();
        final inTurn = _NamesInTurn([
          lastIdentitys.future,
          // The next identity's store says nothing yet.
          Future.value(const CircleNamesUnknown()),
        ])..getVisibleCirclesGate = listGate.future;
        final (container, seen) = watched(service: () => inTurn);
        await pumpEventQueue();
        expect(inTurn.namesPreviewReads, 1);

        container.read(_endIdentity)();
        await pumpEventQueue();
        expect(inTurn.namesPreviewReads, 2);
        lastIdentitys.complete(_names);
        await pumpEventQueue();

        expect(seen, everyElement(isA<CircleNamesUnknown>()));
      },
    );

    test('names on screen are scrubbed with the circle list', () async {
      final (container, seen) = watched();
      await pumpEventQueue();
      expect(seen.last, _names);

      store.namesPreview = const CircleNamesUnknown();
      container.read(_endIdentity)();
      await pumpEventQueue();

      expect(seen.last, isA<CircleNamesUnknown>());
      expect(
        container.read(circleNamesPreviewProvider),
        isA<CircleNamesUnknown>(),
      );
    });

    test('the names are part of the identity scope', () {
      expect(identityScopedProviders, contains(circleNamesPreviewProvider));
      expect(
        identityScopedProviders.indexOf(circleNamesPreviewProvider),
        greaterThan(identityScopedProviders.indexOf(circlesProvider)),
      );
    });
  });
}
