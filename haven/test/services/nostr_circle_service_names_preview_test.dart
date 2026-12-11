/// The circle names read ahead of the circle list (W3.3), at the service
/// boundary.
///
/// The bridge's answer becomes the service's own type here, and every way the
/// read can fail is the one typed "unknown" — never an empty list, which
/// would read as "no circles". A wiped service never reaches Rust: the store
/// still on disk is being deleted and may be the previous identity's.
library;

import 'dart:async';

import 'package:flutter_test/flutter_test.dart';
import 'package:haven/src/rust/api.dart';
import 'package:haven/src/services/circle_service.dart';
import 'package:haven/src/services/data_directory_provider.dart';
import 'package:haven/src/services/nostr_circle_service.dart';

import '../helpers/log_capture.dart';
import '../mocks/mock_relay_service.dart';

/// The store read, as the bridge exposes it.
class _Store {
  /// What the store answers; `null` makes the read throw.
  CircleNamesPreviewFfi? answer = const CircleNamesPreviewFfi(
    known: true,
    names: ['Family', 'Hiking'],
    selected: 1,
  );

  /// When non-null, the read waits on this before answering.
  Future<void>? gate;

  final List<String> readDirs = [];

  Future<CircleNamesPreviewFfi> read({required String dataDir}) async {
    readDirs.add(dataDir);
    if (gate != null) await gate;
    // A name in the text, as a store error could carry: nothing may echo it.
    return answer ?? (throw Exception('could not read circle Hiking'));
  }
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  late _Store store;
  late int keyringInits;

  NostrCircleService service({Future<void> Function()? keyring}) =>
      NostrCircleService(
        relayService: MockRelayService(),
        dataDirectoryProvider: const FixedDataDirectoryProvider('/data'),
        keyringInitializer:
            keyring ??
            () async {
              keyringInits++;
            },
        circleNamesReader: store.read,
      );

  setUp(() {
    store = _Store();
    keyringInits = 0;
  });

  group('circleNamesPreview', () {
    test('a known answer becomes the names and the selected index', () async {
      final preview = await service().circleNamesPreview();

      expect(
        preview,
        CircleNamesKnown(const ['Family', 'Hiking'], selected: 1),
      );
      expect((preview as CircleNamesKnown).selectedName, 'Hiking');
      // The store's key is in the keyring, which is installed first.
      expect(keyringInits, 1);
      expect(store.readDirs, ['/data']);
    });

    test('a known answer with no circle is known and empty', () async {
      store.answer = const CircleNamesPreviewFfi(known: true, names: []);

      final preview = await service().circleNamesPreview();

      expect(preview, isA<CircleNamesKnown>());
      expect((preview as CircleNamesKnown).names, isEmpty);
      expect(preview.selected, isNull);
    });

    test(
      'an answer that is not known is unknown, never an empty list',
      () async {
        store.answer = const CircleNamesPreviewFfi(known: false, names: []);

        expect(await service().circleNamesPreview(), isA<CircleNamesUnknown>());
      },
    );

    test('a wiped service is unknown without asking the store', () async {
      final wiped = service();
      await wiped.closeAndInvalidate();

      expect(await wiped.circleNamesPreview(), isA<CircleNamesUnknown>());
      expect(store.readDirs, isEmpty);
      expect(keyringInits, 0);
    });

    test(
      'a wipe that latches while the read is out leaves it unknown',
      () async {
        final gate = Completer<void>();
        store.gate = gate.future;
        final wiped = service();

        final pending = wiped.circleNamesPreview();
        await pumpEventQueue();
        expect(store.readDirs, hasLength(1));
        await wiped.closeAndInvalidate();
        gate.complete();

        expect(await pending, isA<CircleNamesUnknown>());
      },
    );

    test(
      'a wipe that latches before the store is asked is never asked',
      () async {
        final keyring = Completer<void>();
        final wiped = service(keyring: () => keyring.future);

        final pending = wiped.circleNamesPreview();
        await wiped.closeAndInvalidate();
        keyring.complete();

        expect(await pending, isA<CircleNamesUnknown>());
        expect(store.readDirs, isEmpty);
      },
    );

    test('a read that throws is unknown, and logs its type only', () async {
      store.answer = null;
      final logs = LogCapture.install();

      expect(await service().circleNamesPreview(), isA<CircleNamesUnknown>());

      logs.assertNoNeedles(const ['Hiking', 'could not read']);
      expect(logs.joined, contains('_Exception'));
    });

    test('a keyring that cannot be installed is unknown, and the store is not '
        'asked', () async {
      final preview = await service(
        keyring: () async => throw Exception('no keyring for Hiking'),
      ).circleNamesPreview();

      expect(preview, isA<CircleNamesUnknown>());
      expect(store.readDirs, isEmpty);
    });
  });

  group('CircleNamesKnown', () {
    test('is compared by its names and selection, not by identity', () {
      expect(
        CircleNamesKnown(const ['a', 'b'], selected: 0),
        CircleNamesKnown(const ['a', 'b'], selected: 0),
      );
      expect(
        CircleNamesKnown(const ['a', 'b'], selected: 0).hashCode,
        CircleNamesKnown(const ['a', 'b'], selected: 0).hashCode,
      );
      expect(
        CircleNamesKnown(const ['a', 'b'], selected: 0),
        isNot(CircleNamesKnown(const ['a', 'c'], selected: 0)),
      );
      expect(
        CircleNamesKnown(const ['a', 'b'], selected: 0),
        isNot(CircleNamesKnown(const ['a', 'b'], selected: 1)),
      );
    });

    test('an index that names no listed circle selects nothing', () {
      expect(CircleNamesKnown(const ['a'], selected: 1).selected, isNull);
      expect(CircleNamesKnown(const ['a'], selected: -1).selected, isNull);
      expect(CircleNamesKnown(const [], selected: 0).selectedName, isNull);
    });

    test('keeps its own copy of the names', () {
      final names = ['a'];
      final known = CircleNamesKnown(names);
      names.add('b');

      expect(known.names, ['a']);
      expect(() => known.names.add('c'), throwsUnsupportedError);
    });

    test('prints no name', () {
      expect(
        CircleNamesKnown(const ['Hiking'], selected: 0).toString(),
        isNot(contains('Hiking')),
      );
    });
  });
}
