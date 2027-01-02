/// What each call that may act for the user away from them tells the core: the
/// lifecycle and the background word as they are when the call is made, never
/// as they were when it was asked for. Driven over the real services, with
/// only the generated handles faked.
library;

import 'dart:async';

import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:haven/src/rust/api.dart';
import 'package:haven/src/services/background_sends_gate.dart';
import 'package:haven/src/services/live_sync_resubscriber.dart'
    show kLiveSyncRestartBudget;
import 'package:haven/src/services/mls_session_handover.dart' show appIsResumed;
import 'package:haven/src/services/nostr_relay_service.dart';
import 'package:haven/src/services/nostr_subscription_service.dart';
import 'package:haven/src/services/subscription_service.dart';

import '../helpers/fake_background_sends.dart';
import '../helpers/fake_live_sync_engine.dart';
import '../helpers/log_capture.dart';
import '../mocks/mock_circle_service.dart';

typedef _Word = ({bool foreground, BackgroundSendsFfi? background});

/// A pool that records the word of every bound call and then fails it: the
/// answer is not the subject.
class _Pool implements RelayManagerFfi {
  final List<_Word> words = [];
  final List<({bool foreground, BigInt epoch})> seals = [];
  BigInt epoch = BigInt.from(40);

  Future<T> _told<T>(bool foreground, BackgroundSendsFfi? background) async {
    words.add((foreground: foreground, background: background));
    throw StateError('recorded');
  }

  @override
  BigInt backgroundSendsEpoch() => epoch;

  @override
  Future<IngestOutcomeFfi> ingestDriven({
    required CircleManagerFfi circle,
    required String eventJson,
    required bool foreground,
    BackgroundSendsFfi? background,
  }) => _told(foreground, background);

  @override
  Future<ResumeOutcomeFfi> resumeDriven({
    required CircleManagerFfi circle,
    required bool foreground,
    BackgroundSendsFfi? background,
  }) => _told(foreground, background);

  @override
  Future<LeaveOutcomeFfi> resumeLeaveDriven({
    required CircleManagerFfi circle,
    required List<int> mlsGroupId,
    required bool foreground,
    BackgroundSendsFfi? background,
  }) => _told(foreground, background);

  @override
  Future<CatchupResultFfi> runRefusedRefetch({
    required CircleManagerFfi circle,
    required BigInt maxDurationSecs,
    required bool foreground,
    BackgroundSendsFfi? background,
  }) => _told(foreground, background);

  @override
  Future<RelayListMaintenanceOutcomeFfi> maintainRelayList({
    required CircleManagerFfi circle,
    required List<int> identitySecretBytes,
    required bool foreground,
    BackgroundSendsFfi? background,
  }) => _told(foreground, background);

  @override
  Future<SealOutcomeFfi> sealLocationDriven({
    required CircleManagerFfi circle,
    required List<int> mlsGroupId,
    required LocationMessage location,
    required bool foreground,
    required BigInt sendsEpoch,
  }) async {
    seals.add((foreground: foreground, epoch: sendsEpoch));
    throw StateError('recorded');
  }

  @override
  void dispose() {}

  @override
  bool get isDisposed => false;

  @override
  dynamic noSuchMethod(Invocation invocation) =>
      throw UnimplementedError('unexpected call: ${invocation.memberName}');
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

/// A latch and a permission the test moves, with a gate the real one.
class _Choice {
  final latch = FakeLatch();
  final permission = FakeSendsPermission();
  late final gate = BackgroundSendsGate(latch: latch, permission: permission);

  /// What a word read now says.
  Matcher get now => isA<BackgroundSendsFfi>()
      .having((s) => s.epoch, 'epoch', latch.sendsEpochNow)
      .having((s) => s.permitted, 'permitted', permission.answer);
}

LiveEventRouter _router() => LiveEventRouter(
  circleService: MockCircleService.new,
  circlesSnapshot: () async => const [],
  secretBytes: () async => const [],
  parseLocation: (_, _) async => null,
  ingestLocation: (_, _) async {},
  reconcileRoster: (_) async {},
  onLocationsChanged: () {},
  onGroupUpdated: (_) {},
  onInvitationReceived: () {},
  onStatus: (_) {},
);

void main() {
  final binding = TestWidgetsFlutterBinding.ensureInitialized();
  void away() =>
      binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
  void back() =>
      binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);

  setUp(back);
  tearDown(back);

  final o = _Opaque();
  final bound =
      <
        String,
        Future<Object?> Function(NostrRelayService, BackgroundSendsRead)
      >{
        'ingestDriven': (s, read) => s.ingest(
          circle: o,
          eventJson: '{}',
          inFront: appIsResumed,
          background: read,
        ),
        'resumeDriven': (s, read) =>
            s.resume(circle: o, inFront: appIsResumed, background: read),
        'resumeLeaveDriven': (s, read) => s.resumeLeave(
          circle: o,
          mlsGroupId: const [1],
          inFront: appIsResumed,
          background: read,
        ),
        'runRefusedRefetch': (s, read) => s.runRefusedRefetch(
          circle: o,
          inFront: appIsResumed,
          background: read,
        ),
        'maintainRelayList': (s, read) => s.maintainRelayList(
          circle: o,
          identitySecretBytes: const [1],
          inFront: appIsResumed,
          background: read,
        ),
      };

  for (final MapEntry(key: name, value: call) in bound.entries) {
    group(name, () {
      late _Pool pool;
      late Completer<RelayManagerFfi> opening;
      late NostrRelayService service;
      late _Choice choice;

      setUp(() {
        pool = _Pool();
        opening = Completer();
        service = NostrRelayService(openPool: () => opening.future);
        choice = _Choice();
      });

      /// Asks for the call, runs [meanwhile] while the pool opens, and gives
      /// back what the core was told.
      Future<_Word> told(void Function() meanwhile) async {
        final asked = call(
          service,
          choice.gate.read,
        ).then<void>((_) {}, onError: (Object _) {});
        await pumpEventQueue();
        expect(pool.words, isEmpty, reason: 'premise: still waiting');
        meanwhile();
        opening.complete(pool);
        await asked;
        return pool.words.single;
      }

      test('asked in front and left behind while it waited: away, with the '
          'token and the permission as they are by then', () async {
        final word = await told(() {
          away();
          choice.latch.endBackgroundSends();
          choice.permission.answer = false;
        });
        expect(word.foreground, isFalse);
        expect(word.background, choice.now);
      });

      test('asked away, the user back before it is made: in front', () async {
        away();
        final word = await told(back);
        expect(word, (foreground: true, background: null));
        expect(choice.latch.latchCalls, isEmpty);
      });

      test('the user back while the permission is read: in front', () async {
        away();
        choice.permission.onRead = () async => back();
        final word = await told(() {});
        expect(word.foreground, isTrue);
      });

      test('away, the token is read before the permission, so an end made '
          'while the permission is read is seen', () async {
        away();
        choice.permission.onRead = () async =>
            choice.latch.endBackgroundSends();
        final word = await told(() {});
        expect(choice.latch.latchCalls, ['epoch', 'end']);
        expect(choice.latch.mayBegin(word.background!), isFalse);
      });

      test('away with a token that cannot be read: no word', () async {
        final logs = LogCapture.install();
        away();
        choice.latch.latchThrows = StateError('0xdeadbeefcafe');
        final word = await told(() {});
        expect(word, (foreground: false, background: null));
        logs.assertNoNeedles(['deadbeefcafe']);
      });
    });
  }

  group('sealLocationDriven', () {
    late _Pool pool;
    late Completer<LocationMessage> fixing;
    late NostrRelayService service;

    setUp(() {
      pool = _Pool();
      fixing = Completer();
      service = NostrRelayService(
        openPool: () async => pool,
        fixOf: (_, _) => fixing.future,
      );
    });

    Future<Object?> sealed(
      BigInt? sendsEpoch,
      void Function() meanwhile,
    ) async {
      final asked = service
          .sealLocation(
            circle: o,
            mlsGroupId: const [1],
            latitude: 1,
            longitude: 2,
            inFront: appIsResumed,
            sendsEpoch: sendsEpoch,
          )
          .then<Object?>((_) => null, onError: (Object e) => e);
      await pumpEventQueue();
      meanwhile();
      fixing.complete(o);
      return asked;
    }

    test('in front: the token as it is at the call, whatever was named and '
        'whatever ended while it waited', () async {
      await sealed(BigInt.one, () => pool.epoch = BigInt.from(41));
      expect(pool.seals, [(foreground: true, epoch: BigInt.from(41))]);
    });

    test('left behind while it waited: only the token its caller read, '
        'never a new one', () async {
      await sealed(BigInt.from(40), () {
        away();
        pool.epoch = BigInt.from(41);
      });
      expect(pool.seals, [(foreground: false, epoch: BigInt.from(40))]);
    });

    test('left behind, its caller having read no token: no seal', () async {
      expect(await sealed(null, away), isA<Exception>());
      expect(pool.seals, isEmpty);
    });
  });

  group('the live session', () {
    late _Choice choice;
    late FakeLiveSyncEngine engine;

    setUp(() {
      choice = _Choice();
      engine = FakeLiveSyncEngine();
    });

    NostrSubscriptionService build([Future<LiveSyncFfi> Function()? factory]) {
      final service = NostrSubscriptionService(
        router: _router(),
        engineFactory: factory ?? () async => engine,
        background: choice.gate.read,
      );
      addTearDown(service.stop);
      return service;
    }

    Future<void> start(NostrSubscriptionService service) =>
        service.start(groups: const [], inboxRelays: const ['wss://i.test']);

    _Word last(String call) {
      final w = engine.words.lastWhere((w) => w.call == call);
      return (foreground: w.foreground, background: w.background);
    }

    for (final (name, before, during, foreground) in [
      ('asked in front, left while the store opened', back, away, false),
      ('asked away, back while the store opened', away, back, true),
    ]) {
      test('startSession: $name', () async {
        before();
        final opening = Completer<LiveSyncFfi>();
        final service = build(() => opening.future);
        final starting = start(service);
        await pumpEventQueue();
        during();
        choice.latch.endBackgroundSends();
        choice.permission.answer = false;
        opening.complete(engine);
        await starting;
        expect(last('start').foreground, foreground);
        expect(last('start').background, foreground ? isNull : choice.now);
      });
    }

    test('startSession: a claim of its own follows it', () async {
      await start(build());
      expect(engine.calls, ['start', 'started', 'claim:true']);
    });

    test('startSession: a user who left while it connected is told to the '
        'session it brought up, which claims nothing', () async {
      engine.startGate = Completer();
      final service = build();
      final starting = start(service);
      await pumpEventQueue();
      binding.handleAppLifecycleStateChanged(AppLifecycleState.hidden);
      service.leaveFront();
      engine.startGate!.complete();
      await starting;
      expect(engine.calls.skip(engine.calls.indexOf('started')), [
        'started',
        'leaveFront',
      ], reason: 'the departure itself found no session to tell');
      expect(last('start').foreground, isTrue, reason: 'premise');
    });

    test('startSession: a loss of the focus alone while it connected is no '
        'departure', () async {
      engine.startGate = Completer();
      final service = build();
      final starting = start(service);
      await pumpEventQueue();
      binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
      engine.startGate!.complete();
      await starting;
      expect(engine.calls, ['start', 'started']);
      expect(service.needsForegroundOpen, isFalse);
      expect(service.endsInFlight, isNull);
    });

    for (final (name, ask) in [
      (
        'settle',
        (NostrSubscriptionService s, BackgroundSendsRead? burst) =>
            s.settleBeforePause(burst: burst),
      ),
      (
        'pause',
        (NostrSubscriptionService s, BackgroundSendsRead? burst) =>
            s.pauseSubscriptions(burst: burst),
      ),
    ]) {
      group(name, () {
        test('away: the word read for the call, token first', () async {
          final service = build();
          await start(service);
          away();
          choice.latch.endBackgroundSends();
          choice.latch.latchCalls.clear();
          choice.permission.onRead = () async =>
              choice.latch.endBackgroundSends();
          await ask(service, null);
          expect(last(name).foreground, isFalse);
          expect(choice.latch.latchCalls, ['epoch', 'end']);
          expect(choice.latch.mayBegin(last(name).background!), isFalse);
        });

        test('the user back while the word is read: in front', () async {
          final service = build();
          await start(service);
          away();
          choice.permission.onRead = () async => back();
          await ask(service, null);
          expect(last(name).foreground, isTrue);
        });

        test('a word that cannot be read: none, and the call is still '
            'made', () async {
          final service = build();
          await start(service);
          away();
          choice.latch.latchThrows = StateError('0xdeadbeefcafe');
          await ask(service, null);
          expect(last(name), (foreground: false, background: null));
        });

        test("a burst's own: the word it was opened with, its `null` "
            'included, and never one read again', () async {
          final service = build();
          await start(service);
          away();
          final opened = BackgroundSendsFfi(
            permitted: true,
            epoch: BigInt.from(9),
          );
          choice.latch.latchCalls.clear();
          for (final word in [opened, null]) {
            await ask(service, () async => word);
            expect(last(name), (foreground: false, background: word));
          }
          expect(choice.latch.latchCalls, isEmpty);
        });
      });
    }

    test('a pause asked for while the session starts reads its word once the '
        'start has ended', () async {
      away();
      engine.startGate = Completer();
      final service = build();
      final starting = start(service);
      await pumpEventQueue();
      final pausing = service.pauseSubscriptions();
      await pumpEventQueue();
      choice.latch.endBackgroundSends();
      choice.permission.answer = false;
      engine.startGate!.complete();
      await starting;
      await pausing;
      expect(last('pause').background, choice.now);
    });

    test(
      'a start into a burst whose word is unread is not permitted to send',
      () async {
        away();
        await build().startIntoBurst(
          groups: const [],
          inboxRelays: const [],
          budget: kLiveSyncRestartBudget,
          sends: null,
        );
        expect(engine.burstSends.single.permitted, isFalse);
      },
    );

    test('a departure reaches the engine in the call, and its failure is a '
        'type alone', () async {
      final logs = LogCapture.install();
      final service = build()..leaveFront();
      expect(engine.departures, 0, reason: 'no session, nothing to tell');
      await start(service);
      engine.failLeaveFront = true;
      service.leaveFront();
      expect(engine.departures, 1);
      logs.assertNoNeedles(['deadbeefcafef00d']);
    });
  });

  group('needsForegroundOpen', () {
    late FakeLiveSyncEngine engine;
    late NostrSubscriptionService service;

    setUp(() async {
      engine = FakeLiveSyncEngine();
      service = NostrSubscriptionService(
        router: _router(),
        engineFactory: () async => engine,
      );
      addTearDown(service.stop);
    });

    Future<void> start() =>
        service.start(groups: const [], inboxRelays: const ['wss://i.test']);

    test('no session: the start claims', () {
      expect(service.needsForegroundOpen, isFalse);
      expect(service.endsInFlight, isNull);
    });

    test('follows the session: only one that stands needs no open', () async {
      await start();
      for (final (state, open) in const [
        (LiveLifecycleFfi.launched, false),
        (LiveLifecycleFfi.foreground, false),
        (LiveLifecycleFfi.burst, true),
        (LiveLifecycleFfi.paused, true),
        (LiveLifecycleFfi.stopped, true),
        (LiveLifecycleFfi.noSession, true),
      ]) {
        engine.lifecycleAnswer = state;
        expect(service.needsForegroundOpen, open, reason: state.name);
      }
    });

    test('a settle or a pause that has not returned needs one, whatever the '
        'session reads, until it returns or fails', () async {
      for (final fails in [false, true]) {
        engine = FakeLiveSyncEngine(failSettle: fails, failPause: fails)
          ..lifecycleAnswer = LiveLifecycleFfi.launched;
        service = NostrSubscriptionService(
          router: _router(),
          engineFactory: () async => engine,
        );
        addTearDown(service.stop);
        await start();
        for (final (ask, hold) in [
          (
            service.settleBeforePause,
            (Completer<void> gate) => engine.settleGate = gate,
          ),
          (
            service.pauseSubscriptions,
            (Completer<void> gate) => engine.pauseGate = gate,
          ),
        ]) {
          final gate = Completer<void>();
          hold(gate);
          final asked = ask();
          expect(
            service.needsForegroundOpen,
            isTrue,
            reason: 'from the call itself',
          );
          await pumpEventQueue();
          expect(service.needsForegroundOpen, isTrue);
          final ends = service.endsInFlight!;
          gate.complete();
          await asked;
          await ends;
          expect(service.endsInFlight, isNull);
          expect(service.needsForegroundOpen, isFalse);
        }
      }
    });
  });
}
