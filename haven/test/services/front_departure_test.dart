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
import 'package:haven/src/services/mls_session_handover.dart'
    show appIsResumed, appIsVisible;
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
/// leaving again from its own handler, and a resume coming back.
class _Shell {
  _Shell({this.sharing = _off, bool failing = false, bool inFront = true}) {
    departure = FrontDeparture(
      startedInFront: inFront,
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
    if (state == _resumed) departure.comeBack();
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

  for (final first in const [_hidden, _paused, _detached]) {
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
    expect(_Shell(failing: true).dispatch(_hidden), ['leaveFront', 'end']);
    logs.assertNoNeedles(['deadbeefcafe', 'wss://x.test']);
  });

  test('a pause acts on the choice read as it leaves', () {
    for (final sharing in [true, false]) {
      final shell = _Shell(sharing: () => sharing)..dispatch(_paused);
      expect(shell.answered, sharing);
    }
  });

  test('losing the focus alone is no departure, whatever the user shares, '
      'and the return from it ends nothing', () {
    for (final sharing in <bool Function()>[
      () => false,
      () => true,
      () => throw StateError('unread'),
    ]) {
      final shell = _Shell(sharing: sharing);
      for (var glance = 0; glance < 3; glance++) {
        expect(shell.dispatch(_inactive), isEmpty);
        expect(shell.dispatch(_resumed), isEmpty);
      }
      expect(shell.dispatch(_inactive), isEmpty);
      expect(shell.dispatch(_hidden).first, 'leaveFront', reason: 'control');
    }
  });

  test('the way back from a pause is no departure: a burst still running '
      'keeps its sends until the user is in front', () {
    final shell = _Shell()
      ..dispatch(_inactive)
      ..dispatch(_hidden)
      ..dispatch(_paused);
    expect(shell.dispatch(_hidden), isEmpty);
    expect(shell.dispatch(_inactive), isEmpty);
    expect(shell.dispatch(_resumed), ['end']);
    expect(shell.dispatch(_inactive), isEmpty);
    expect(shell.dispatch(_hidden), [
      'leaveFront',
      'end',
    ], reason: 'the next time the user leaves is one');
  });

  test('a return ends the sends a background call waits to make, with '
      'sharing on too, once for each time away', () {
    for (final away in const [_hidden, _paused, _detached]) {
      final shell = _Shell(sharing: () => true)..dispatch(away);
      expect(shell.dispatch(_resumed), ['end'], reason: away.name);
      expect(shell.dispatch(_resumed), isEmpty);
    }
    expect(_Shell(inFront: false).dispatch(_resumed), [
      'end',
    ], reason: 'made while the app was away: a background call may wait');
    expect(_Shell().dispatch(_resumed), isEmpty);
  });

  test('on the way out, the departure is made once at `hidden`; the pause '
      'behind it repeats it, and no token, word or setting tells', () async {
    final latch = FakeLatch();
    var told = 0;
    final departure = FrontDeparture(
      startedInFront: true,
      leaveFront: () => told++,
      backgroundSharing: () => false,
      endBackgroundSends: latch.endBackgroundSends,
    );
    final underWay = latch.sendsEpochNow;

    departure.onState(_inactive);
    expect(told, 0);
    expect(latch.mayBeginLocation(underWay), isTrue);

    departure.onState(_hidden);
    expect((told, latch.sendsEnded), (1, 1));
    expect(latch.mayBeginLocation(underWay), isFalse);

    departure.onState(_paused);
    expect((told, latch.sendsEnded), (1, 1), reason: 'the dispatch itself');
    expect(departure.leave(), isFalse, reason: 'the handler of the pause');
    expect(latch.mayBeginLocation(underWay), isFalse);
    final next = await fakeSendsGate(latch: latch).read();
    expect(latch.mayBegin(next!), isTrue, reason: 'nothing stays latched');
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
      startedInFront: true,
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
      final shell = departure(service);

      binding.handleAppLifecycleStateChanged(_inactive);
      shell.onState(_inactive);
      await pumpEventQueue();
      expect(
        pool.seals.single.epoch,
        pool.backgroundSendsEpoch(),
        reason: 'the focus alone is gone: the send goes on',
      );

      binding.handleAppLifecycleStateChanged(_hidden);
      shell.onState(_hidden);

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
      departure(service).onState(_hidden);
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

      binding.handleAppLifecycleStateChanged(_hidden);
      departure(service).onState(_hidden);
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
      binding.handleAppLifecycleStateChanged(_hidden);
      departure(service).onState(_hidden);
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
        startedInFront: true,
        leaveFront: () {},
        backgroundSharing: () => choice,
        endBackgroundSends: latch.endBackgroundSends,
      );
      for (var away = 1; away <= 3; away++) {
        departure
          ..onState(_hidden)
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
      departure.onState(_hidden);
      expect(latch.sendsEnded, 3);
      expect(latch.mayBegin(sends!), isTrue);
    });

    test('a permission the user takes back is obeyed from then on, and '
        'nothing here gives it again', () async {
      final latch = FakeLatch();
      final permission = FakeSendsPermission();
      final gate = BackgroundSendsGate(latch: latch, permission: permission);
      var sharing = true;
      final departure = FrontDeparture(
        startedInFront: true,
        leaveFront: () {},
        backgroundSharing: () => sharing,
        endBackgroundSends: latch.endBackgroundSends,
      );
      Future<bool> mayBegin() async => latch.mayBegin((await gate.read())!);

      departure.onState(_hidden);
      expect(latch.sendsEnded, 0);
      expect(await mayBegin(), isTrue, reason: 'granted: sharing goes on');

      final waiting = await gate.read();
      permission.answer = false;
      sharing = false;
      departure
        ..onState(_resumed)
        ..onState(_hidden);
      expect(latch.sendsEnded, 1);
      expect(
        latch.mayBegin(waiting!),
        isFalse,
        reason: 'asked under the grant',
      );

      for (var visit = 0; visit < 3; visit++) {
        for (final state in const [_resumed, _inactive, _hidden, _paused]) {
          departure.onState(state);
          if (state == _resumed) departure.comeBack();
          if (state == _paused) departure.leave();
          expect(await mayBegin(), isFalse, reason: state.name);
        }
      }
      expect(writes, isEmpty);

      permission.answer = true;
      expect(await mayBegin(), isTrue, reason: 'only the user gives it back');
    });
  });

  test('what is on screen: resumed or inactive, and nothing else', () {
    for (final (state, visible) in const [
      (_inactive, true),
      (_hidden, false),
      (_paused, false),
      (_detached, false),
      (_resumed, true),
    ]) {
      binding.handleAppLifecycleStateChanged(state);
      expect(appIsVisible(), visible, reason: state.name);
      expect(appIsResumed(), state == _resumed, reason: state.name);
    }
  });
}
