/// Leaving the app ends, in the dispatch itself, the foreground's hold of the
/// session and — unless the user shares in the background — every send still
/// waiting. That the shell makes this the first statement of each handler is
/// held by `lifecycle_handler_reread_test.dart`.
library;

import 'dart:async';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:haven/src/constants/location.dart';
import 'package:haven/src/providers/background_location_provider.dart';
import 'package:haven/src/rust/api.dart';
import 'package:haven/src/services/background_sends_gate.dart';
import 'package:haven/src/services/front_departure.dart';
import 'package:haven/src/services/mls_session_handover.dart' show appIsResumed;
import 'package:haven/src/services/nostr_relay_service.dart';
import 'package:shared_preferences/shared_preferences.dart';

import '../helpers/fake_background_sends.dart';
import '../helpers/log_capture.dart';

const _resumed = AppLifecycleState.resumed;
const _inactive = AppLifecycleState.inactive;
const _hidden = AppLifecycleState.hidden;
const _paused = AppLifecycleState.paused;
const _detached = AppLifecycleState.detached;

/// The shell's use of a departure: every state heard, and a pause or a detach
/// leaving again from its own handler.
class _Shell {
  _Shell({this.sharing = _off, bool failing = false}) {
    departure = FrontDeparture(
      leaveFront: () {
        log.add('leaveFront');
        if (failing) throw StateError('group 0xdeadbeefcafe at wss://x.test');
      },
      backgroundSharing: () => sharing(),
      endBackgroundSends: () => log.add('end'),
    );
  }

  static bool _off() => false;

  bool Function() sharing;
  final List<String> log = [];
  late final FrontDeparture departure;

  /// What the last pause or detach was answered.
  bool? answered;

  /// Dispatches [state] and gives back what it did before returning.
  List<String> dispatch(AppLifecycleState state) {
    log.clear();
    departure.onState(state);
    if (state == _paused || state == _detached) answered = departure.leave();
    return List.of(log);
  }
}

/// A pool that seals when the test says so, over the process's latch.
class _Pool with _Latch implements RelayManagerFfi {
  final List<({bool foreground, BigInt epoch})> seals = [];
  Completer<SealOutcomeFfi>? sealing;

  @override
  Future<SealOutcomeFfi> sealLocationDriven({
    required CircleManagerFfi circle,
    required List<int> mlsGroupId,
    required LocationMessage location,
    required bool foreground,
    required BigInt sendsEpoch,
  }) {
    seals.add((foreground: foreground, epoch: sendsEpoch));
    return (sealing = Completer()).future;
  }

  @override
  void dispose() {}

  @override
  bool get isDisposed => false;

  @override
  dynamic noSuchMethod(Invocation invocation) =>
      throw UnimplementedError('unexpected call: ${invocation.memberName}');
}

/// The bridge's latch: every read and end is synchronous.
mixin _Latch {
  int ends = 0;
  BigInt backgroundSendsEpoch() => BigInt.from(ends);
  void endBackgroundSends() => ends++;
}

class _Opaque implements CircleManagerFfi, LocationMessage {
  @override
  void dispose() {}

  @override
  bool get isDisposed => false;

  @override
  dynamic noSuchMethod(Invocation invocation) =>
      throw UnimplementedError('unexpected call: ${invocation.memberName}');
}

const _sealed = SealOutcomeFfi(
  replayed: [],
  errored: false,
  changeNewlyAccepted: false,
);

void main() {
  final binding = TestWidgetsFlutterBinding.ensureInitialized();

  for (final first in const [_inactive, _hidden, _paused, _detached]) {
    group('leaving through ${first.name}', () {
      test('with sharing off: the session is told, then the sends end, both '
          'in the dispatch', () {
        final shell = _Shell();
        expect(shell.dispatch(_resumed), isEmpty);
        expect(shell.dispatch(first).take(2), ['leaveFront', 'end']);
      });

      test('with a sharing choice that cannot be read: the same', () {
        final logs = LogCapture.install();
        final shell = _Shell(sharing: () => throw StateError('0xdeadbeefcafe'));
        expect(shell.dispatch(first).take(2), ['leaveFront', 'end']);
        expect(shell.answered, anyOf(isNull, isFalse));
        logs
          ..assertContains('step failed: StateError')
          ..assertNoNeedles(['deadbeefcafe']);
      });

      test('with sharing on: the session is told and no send ends', () {
        final shell = _Shell(sharing: () => true);
        final did = shell.dispatch(first);
        expect(did, isNotEmpty);
        expect(did, everyElement('leaveFront'));
      });
    });
  }

  test('a session that cannot be told still has its sends ended', () {
    final logs = LogCapture.install();
    expect(_Shell(failing: true).dispatch(_inactive), ['leaveFront', 'end']);
    logs.assertNoNeedles(['deadbeefcafe', 'wss://x.test']);
  });

  test('a pause acts on the choice read as it leaves', () {
    for (final sharing in [true, false]) {
      final shell = _Shell(sharing: () => sharing)..dispatch(_paused);
      expect(shell.answered, sharing);
    }
  });

  test('the way back from a pause is no departure: a burst still running '
      'keeps its sends', () {
    final shell = _Shell()
      ..dispatch(_inactive)
      ..dispatch(_hidden)
      ..dispatch(_paused);
    expect(shell.dispatch(_hidden), isEmpty);
    expect(shell.dispatch(_inactive), isEmpty);
    expect(shell.dispatch(_resumed), isEmpty);
    expect(shell.dispatch(_inactive), [
      'leaveFront',
      'end',
    ], reason: 'the next time the user leaves is one');
  });

  test('a second state on the way out tells nothing twice, and the pause at '
      'its end tells again: what ran between may have claimed', () {
    final shell = _Shell()..dispatch(_inactive);
    expect(shell.dispatch(_hidden), isEmpty);
    expect(shell.dispatch(_paused), ['leaveFront', 'end']);
  });

  group('a location asked for in front, still waiting as the user leaves', () {
    setUp(() => binding.handleAppLifecycleStateChanged(_resumed));
    tearDown(() => binding.handleAppLifecycleStateChanged(_resumed));

    late _Pool pool;
    late bool sharing;
    setUp(() {
      pool = _Pool();
      sharing = false;
    });

    FrontDeparture departure(NostrRelayService service) => FrontDeparture(
      leaveFront: () {},
      backgroundSharing: () => sharing,
      endBackgroundSends: service.endBackgroundSends,
    );

    Future<SealOutcomeFfi> seal(
      NostrRelayService service, {
      required BigInt? sendsEpoch,
    }) => service.sealLocation(
      circle: _Opaque(),
      mlsGroupId: const [1],
      latitude: 1,
      longitude: 2,
      inFront: appIsResumed,
      sendsEpoch: sendsEpoch,
    );

    test('past the bridge call: its token is ended before the pause first '
        'waits', () async {
      final service = NostrRelayService(
        openPool: () async => pool,
        fixOf: (_, _) async => _Opaque(),
      );
      final sealing = seal(service, sendsEpoch: null);
      await pumpEventQueue();
      expect(pool.seals.single.epoch, pool.backgroundSendsEpoch());

      binding.handleAppLifecycleStateChanged(_inactive);
      departure(service).onState(_inactive);

      // No await since the dispatch.
      expect(pool.seals.single.epoch, isNot(pool.backgroundSendsEpoch()));
      pool.sealing!.complete(_sealed);
      await sealing;
    });

    test('with sharing on its token stands', () async {
      sharing = true;
      final service = NostrRelayService(
        openPool: () async => pool,
        fixOf: (_, _) async => _Opaque(),
      );
      final sealing = seal(service, sendsEpoch: null);
      await pumpEventQueue();
      departure(service).onState(_inactive);
      expect(pool.seals.single.epoch, pool.backgroundSendsEpoch());
      pool.sealing!.complete(_sealed);
      await sealing;
    });

    // Before the pool is open there is no handle to end a send on, and none
    // is needed: no token can have been read, and the seal reads the
    // lifecycle again once it has one.
    test('before the pool is open: nothing is sealed, and the end reaches '
        'the latch once it is', () async {
      final opening = Completer<RelayManagerFfi>();
      final service = NostrRelayService(
        openPool: () => opening.future,
        fixOf: (_, _) async => _Opaque(),
      );
      final sealing = seal(service, sendsEpoch: null);
      final refused = expectLater(sealing, throwsA(isA<Exception>()));
      await pumpEventQueue();

      binding.handleAppLifecycleStateChanged(_inactive);
      departure(service).onState(_inactive);
      opening.complete(pool);
      await refused;
      await pumpEventQueue();

      expect(pool.seals, isEmpty);
      expect(pool.ends, 1);
    });

    test('before the pool is open, back in front before it opens: the seal '
        'goes on under a token of its own', () async {
      final opening = Completer<RelayManagerFfi>();
      final service = NostrRelayService(
        openPool: () => opening.future,
        fixOf: (_, _) async => _Opaque(),
      );
      final sealing = seal(service, sendsEpoch: null);
      await pumpEventQueue();
      binding.handleAppLifecycleStateChanged(_inactive);
      departure(service).onState(_inactive);
      binding.handleAppLifecycleStateChanged(_resumed);
      opening.complete(pool);
      await pumpEventQueue();

      expect(pool.seals.single.foreground, isTrue);
      pool.sealing!.complete(_sealed);
      await sealing;
    });
  });

  group("the user's own choice", () {
    const channel = MethodChannel('plugins.flutter.io/shared_preferences');
    final store = <String, Object>{};
    final writes = <String>[];

    setUp(() {
      SharedPreferences.resetStatic();
      writes.clear();
      store
        ..clear()
        ..['flutter.$kBackgroundSharingKey'] = false
        ..['flutter.$kLocationDisclosureBackgroundAcceptedKey'] = true;
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
          .setMockMethodCallHandler(channel, (call) async {
            if (call.method == 'getAll') return Map<String, Object>.of(store);
            writes.add(call.method);
            return true;
          });
    });
    tearDown(() {
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
          .setMockMethodCallHandler(channel, null);
      SharedPreferences.resetStatic();
    });

    test('leaving changes no setting and keeps nothing: each departure reads '
        'the choice again, and a call read after one may send if the user '
        'then allows it', () async {
      final container = ProviderContainer();
      addTearDown(container.dispose);
      await container.read(backgroundSharingLoadedProvider.future);
      final latch = FakeLatch();
      var choice = container.read(backgroundSharingProvider);
      expect(choice, isFalse, reason: 'premise');
      final departure = FrontDeparture(
        leaveFront: () {},
        backgroundSharing: () => choice,
        endBackgroundSends: latch.endBackgroundSends,
      );
      for (var away = 1; away <= 3; away++) {
        departure
          ..onState(_inactive)
          ..onState(_resumed);
        expect(latch.sendsEnded, away);
      }
      await pumpEventQueue();
      expect(writes, isEmpty);
      expect(container.read(backgroundSharingProvider), isFalse);
      expect(store['flutter.$kBackgroundSharingKey'], isFalse);

      choice = true;
      final gate = fakeSendsGate(latch: latch);
      final sends = await gate.read();
      departure.onState(_inactive);
      expect(latch.sendsEnded, 3);
      expect(latch.mayBegin(sends!), isTrue);
    });

    test('a permission denied stays denied through every departure and '
        'return', () async {
      final latch = FakeLatch();
      final BackgroundSendsRead read = fakeSendsGate(
        latch: latch,
        permitted: false,
      ).read;
      final departure = FrontDeparture(
        leaveFront: () {},
        backgroundSharing: () => true,
        endBackgroundSends: latch.endBackgroundSends,
      );
      for (final state in [_inactive, _paused, _hidden, _resumed, _inactive]) {
        departure.onState(state);
        expect(latch.mayBegin((await read())!), isFalse, reason: state.name);
      }
    });
  });
}
