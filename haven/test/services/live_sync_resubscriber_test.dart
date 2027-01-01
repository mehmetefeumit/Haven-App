import 'dart:async';
import 'dart:typed_data';

import 'package:fake_async/fake_async.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:haven/src/rust/api.dart';
import 'package:haven/src/services/background_sends_gate.dart';
import 'package:haven/src/services/circle_service.dart';
import 'package:haven/src/services/live_sync_resubscriber.dart';
import 'package:haven/src/services/subscription_service.dart';

import '../helpers/log_capture.dart';

// ---------------------------------------------------------------------------
// Test doubles + helpers
// ---------------------------------------------------------------------------

/// One recorded [SubscriptionService.start] call.
class _StartCall {
  _StartCall(this.groups, this.inboxRelays);
  final List<FfiGroupSpec> groups;
  final List<String> inboxRelays;
}

/// A [SubscriptionService] that records start/stop calls + their group args.
///
/// Constructed "already started", which is the steady state a delta applies
/// against; the tests that exercise a restart stop it first. Only the 4
/// abstract members are implemented — the engine internals are never exercised
/// here.
class _RecordingEngine implements SubscriptionService {
  @override
  void leaveFront() {}

  @override
  bool get needsForegroundOpen => isPaused;

  @override
  Future<void>? get endsInFlight => null;

  _RecordingEngine({
    this.stopGate,
    this.startGate,
    this.subscribeGate,
    this.unsubscribeGate,
    this.throwOnStop = false,
    this.throwOnStart = false,
    this.throwOnSubscribe = false,
    this.throwOnUnsubscribe = false,
    this.throwOnIsRunning = false,
  });

  @override
  LiveLifecycleFfi lifecycle() =>
      isRunning ? LiveLifecycleFfi.launched : LiveLifecycleFfi.noSession;

  /// When set, [stop] awaits this before completing, so a test can hold a
  /// full restart in-flight (suspended on `stop()`) while it drives
  /// `dispose()`.
  final Future<void>? stopGate;

  /// When set, [start] awaits this AFTER recording the call, so a test can hold
  /// a full restart suspended inside `start()` while a test drives `dispose()`.
  final Future<void>? startGate;

  /// When set, [subscribeCircle] awaits this AFTER recording the call, so a
  /// test can hold a delta apply suspended mid-loop while it drives
  /// `dispose()`.
  final Future<void>? subscribeGate;

  /// When set, [unsubscribeCircle] awaits this AFTER recording the call — the
  /// `unsubscribeCircle` counterpart to [subscribeGate].
  final Future<void>? unsubscribeGate;

  /// When true, [stop] throws an exception whose message embeds a fake group
  /// id (to prove the full-restart error path never leaks it).
  final bool throwOnStop;

  /// When true, [start] throws as a start does that a stop ended.
  bool endStartByStop = false;

  /// Whether that stop was the engine's own death rather than a caller's.
  bool endedByEngine = false;

  /// When true, [start] throws — models `engineFactory` REFUSING to open the
  /// circle manager (e.g. after a logout wipe, when there is no identity). The
  /// message embeds a fake group id to prove it is never logged.
  final bool throwOnStart;

  /// When true, [subscribeCircle] throws — models a delta op failing against a
  /// possibly-gone session, forcing the full-restart fallback. The message
  /// embeds a fake group id to prove it is never logged. Mutable so a test can
  /// heal the engine between two applies, which is what the next burst does.
  bool throwOnSubscribe;

  /// When true, [unsubscribeCircle] throws — the `unsubscribeCircle`
  /// counterpart to [throwOnSubscribe].
  final bool throwOnUnsubscribe;

  /// When true, [isRunning] throws. Models the FFI read itself failing, which
  /// is the one step of the restart path that sits OUTSIDE `_fullRestart`'s
  /// own try/catch — i.e. the only way a throw reaches the serialized chain.
  /// Mutable so a test can heal the engine after the throw and prove the chain
  /// still works. The message embeds a fake group id to prove it is never
  /// logged.
  bool throwOnIsRunning;

  /// Whether the engine is between background bursts: alive and [isRunning],
  /// but holding no REQ and no socket. Mutable so a test can pause and un-pause
  /// it around an apply, which is exactly what a burst does.
  bool paused = false;

  final List<_StartCall> startCalls = [];

  /// Every [subscribeCircle] call, in call order.
  final List<FfiGroupSpec> subscribeCalls = [];

  /// Every [unsubscribeCircle] call's `nostr_group_id`, in call order.
  final List<Uint8List> unsubscribeCalls = [];
  int stopCalls = 0;
  bool _running = true;

  @override
  Future<void> start({
    required List<FfiGroupSpec> groups,
    required List<String> inboxRelays,
  }) async {
    startCalls.add(_StartCall(groups, inboxRelays));
    if (startGate != null) await startGate;
    if (endStartByStop) {
      throw SubscriptionStartEnded(endedByEngine: endedByEngine);
    }
    if (throwOnStart) {
      throw Exception('boom for nostr group ${'ab' * 16}');
    }
    _running = true;
  }

  @override
  Future<LiveSyncStopOutcome> stop({Future<void>? givenUp}) async {
    stopCalls++;
    _running = false;
    if (throwOnStop) {
      throw Exception('boom for nostr group ${'ab' * 16}');
    }
    if (stopGate != null) await stopGate;
    return LiveSyncStopOutcome.stopped;
  }

  @override
  Future<void> resumeAfterBackground() async {}

  @override
  Future<bool> reconnectAfterNetworkChange() async => false;

  /// Whether the engine was running when each foreground claim was made, in
  /// call order. A claim made ahead of the start it was queued behind would
  /// find no session to claim for.
  final List<bool> claimsWhileRunning = [];

  /// When set, a foreground claim does not return until it completes: the
  /// engine's lifecycle lock held by a pause that is draining its publishes.
  Future<void>? claimGate;

  /// When true, a foreground claim throws, which the real service's never
  /// does. The message embeds a fake group id.
  bool throwOnClaim = false;

  @override
  Future<void> settleForegroundClaim() async {}

  @override
  Future<void> claimForeground() async {
    claimsWhileRunning.add(_running);
    if (claimGate != null) await claimGate;
    if (throwOnClaim) {
      throw Exception('boom for nostr group ${'ab' * 16}');
    }
  }

  @override
  Future<void> subscribeCircle(FfiGroupSpec spec) async {
    subscribeCalls.add(spec);
    if (subscribeGate != null) await subscribeGate;
    if (throwOnSubscribe) {
      throw Exception('boom for nostr group ${'ab' * 16}');
    }
  }

  @override
  Future<void> unsubscribeCircle(Uint8List nostrGroupId) async {
    unsubscribeCalls.add(nostrGroupId);
    if (unsubscribeGate != null) await unsubscribeGate;
    if (throwOnUnsubscribe) {
      throw Exception('boom for nostr group ${'ab' * 16}');
    }
  }

  @override
  bool get isRunning {
    if (throwOnIsRunning) {
      throw Exception('boom for nostr group ${'ab' * 16}');
    }
    return _running;
  }

  @override
  bool get isPaused => paused;

  // The resubscriber owns delta subscribes and full restarts only; it must
  // never drive a burst. Throwing keeps that true — a future change that
  // reaches for the burst API from here fails loudly instead of no-op'ing.
  //
  // [isPaused] is the exception, and hardcoding it `false` was a hole rather
  // than a simplification: it is a READ, so a caller that ignored it no-op'd
  // silently instead of failing loudly, and every "does this path respect a
  // paused engine" question answered itself in the negative.
  @override
  Future<BurstOpenFfi> openBackgroundBurstWithin(
    Duration budget, {
    required BackgroundSendsFfi? sends,
  }) => throw UnimplementedError();

  @override
  Future<void> runBurstMaintenance({required BackgroundSendsFfi? sends}) =>
      throw UnimplementedError();

  @override
  Future<void> startIntoBurst({
    required List<FfiGroupSpec> groups,
    required List<String> inboxRelays,
    required Duration budget,
    required BackgroundSendsFfi? sends,
  }) => throw UnimplementedError();

  @override
  Future<BacklogOutcomeFfi> waitBacklogSettled() => throw UnimplementedError();

  @override
  Future<void> settleBeforePause({BackgroundSendsRead? burst}) =>
      throw UnimplementedError();

  @override
  Future<void> pauseSubscriptions({BackgroundSendsRead? burst}) =>
      throw UnimplementedError();
}

CircleMember _member(String pubkey) => CircleMember(
  pubkey: pubkey,
  npub: 'npub1qqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqq',
  isAdmin: false,
);

/// Builds a circle with a deterministic [tag]-derived `nostrGroupId`
/// (`List.filled(32, tag)`) so `groups.first.nostrGroupId.first == tag`;
/// [routedAs] gives the same circle (same `mlsGroupId`) another routing id.
Circle _circle({
  required int tag,
  int? routedAs,
  MembershipStatus status = MembershipStatus.accepted,
  List<String> relays = const ['wss://relay.test'],
  List<CircleMember> members = const [],
  CircleEngineState engineState = CircleEngineState.live,
}) => Circle(
  engineState: engineState,
  mlsGroupId: [tag, tag, tag],
  nostrGroupId: List<int>.filled(32, routedAs ?? tag),
  displayName: 'Circle $tag',
  circleType: CircleType.locationSharing,
  relays: relays,
  membershipStatus: status,
  members: members,
  createdAt: DateTime(2026),
  updatedAt: DateTime(2026),
);

/// The sorted per-group tags of a started group set (each group's tag is its
/// `nostrGroupId.first`), for order-independent assertions.
List<int> _tagsOf(List<FfiGroupSpec> groups) =>
    groups.map((g) => g.nostrGroupId.first).toList()..sort();

/// The running signature the engine would have been started with for [circles].
String _sigOf(List<Circle> circles) => LiveSyncResubscriber.signatureForGroups(
  LiveSyncResubscriber.groupsForCircles(circles),
);

/// The hex `nostr_group_id` of [bytes] — a test-local duplicate of the
/// resubscriber's private `_hex`, so `computeDelta` tests can build a
/// `running` map keyed the same way without reaching into resubscriber
/// internals.
String _hexOf(Uint8List bytes) =>
    bytes.map((b) => b.toRadixString(16).padLeft(2, '0')).join();

/// The hex `nostr_group_id`s a start for [circles] subscribes.
Set<String> _idsOf(List<Circle> circles) => {
  for (final g in LiveSyncResubscriber.groupsForCircles(circles))
    _hexOf(g.nostrGroupId),
};

/// The `computeDelta` map for [circles], keyed by hex `mls_group_id` — what
/// the resubscriber's constructor seeds `_running` with.
Map<String, FfiGroupSpec> _runningMap(List<Circle> circles) =>
    LiveSyncResubscriber.specsByCircle(circles);

bool _wanted() => true;

LiveSyncResubscriber _resub(
  _RecordingEngine engine,
  List<Circle> initial, {
  Duration debounce = const Duration(milliseconds: 500),
  bool Function() sessionWanted = _wanted,
  Future<List<String>> Function()? inboxRelays,
}) => LiveSyncResubscriber(
  engine: engine,
  inboxRelays: inboxRelays ?? () async => const ['wss://inbox'],
  initialCircles: initial,
  sessionWanted: sessionWanted,
  debounce: debounce,
);

void main() {
  // -------------------------------------------------------------------------
  // Pure decision seam — provable WITHOUT the compile-time flag.
  // -------------------------------------------------------------------------
  group('LiveSyncResubscriber.decide (pure)', () {
    test('a null running signature is treated as changed', () {
      final d = LiveSyncResubscriber.decide(
        circles: [_circle(tag: 1)],
        runningSignature: null,
      );
      expect(d.changed, isTrue);
      expect(_tagsOf(d.groups), [1]);
    });

    test('the same set in any order is NOT a change (order-independent)', () {
      final running = _sigOf([_circle(tag: 1), _circle(tag: 2)]);
      final d = LiveSyncResubscriber.decide(
        circles: [_circle(tag: 2), _circle(tag: 1)],
        runningSignature: running,
      );
      expect(d.changed, isFalse);
    });

    test('adding an accepted circle is a change with the superset groups', () {
      final d = LiveSyncResubscriber.decide(
        circles: [_circle(tag: 1), _circle(tag: 2)],
        runningSignature: _sigOf([_circle(tag: 1)]),
      );
      expect(d.changed, isTrue);
      expect(_tagsOf(d.groups), [1, 2]);
    });

    test('a pending→accepted transition (accept invitation) is a change', () {
      // Circle 2 was pending (not subscribed); accepting it enters the set.
      final running = _sigOf([
        _circle(tag: 1),
        _circle(tag: 2, status: MembershipStatus.pending),
      ]);
      final d = LiveSyncResubscriber.decide(
        circles: [_circle(tag: 1), _circle(tag: 2)],
        runningSignature: running,
      );
      expect(d.changed, isTrue);
      expect(_tagsOf(d.groups), [1, 2]);
    });

    test('pending / declined circles are excluded from the group set', () {
      final groups = LiveSyncResubscriber.groupsForCircles([
        _circle(tag: 1),
        _circle(tag: 2, status: MembershipStatus.pending),
        _circle(tag: 3, status: MembershipStatus.declined),
      ]);
      expect(_tagsOf(groups), [1]);
    });

    test('a disbanded circle is excluded from the group set: its routing id '
        'is listened to no more', () {
      final groups = LiveSyncResubscriber.groupsForCircles([
        _circle(tag: 1),
        _circle(tag: 2, engineState: CircleEngineState.disbanded),
      ]);
      expect(_tagsOf(groups), [1]);
    });

    test('a relay rotation on an existing circle is a change', () {
      final running = _sigOf([
        _circle(tag: 1, relays: const ['wss://old']),
      ]);
      final d = LiveSyncResubscriber.decide(
        circles: [
          _circle(tag: 1, relays: const ['wss://new']),
        ],
        runningSignature: running,
      );
      expect(d.changed, isTrue);
    });

    test('a roster/member change to an existing circle is NOT a change', () {
      final running = _sigOf([_circle(tag: 1)]);
      final d = LiveSyncResubscriber.decide(
        // Same nostrGroupId + relays, only the member roster differs.
        circles: [
          _circle(tag: 1, members: [_member('peer')]),
        ],
        runningSignature: running,
      );
      expect(d.changed, isFalse);
    });

    test('leaving the last circle (→ empty set) is a change', () {
      final d = LiveSyncResubscriber.decide(
        circles: const [],
        runningSignature: _sigOf([_circle(tag: 1)]),
      );
      expect(d.changed, isTrue);
      expect(d.groups, isEmpty);
    });
  });

  // -------------------------------------------------------------------------
  // computeDelta — pure diff of the running set against a fresh snapshot.
  // -------------------------------------------------------------------------
  group('LiveSyncResubscriber.computeDelta (pure)', () {
    test('an added circle appears only in added', () {
      final delta = LiveSyncResubscriber.computeDelta(
        _runningMap([_circle(tag: 1)]),
        _runningMap([_circle(tag: 1), _circle(tag: 2)]),
      );
      expect(_tagsOf(delta.added), [2]);
      expect(delta.removed, isEmpty);
      expect(delta.isEmpty, isFalse);
    });

    test('a removed circle appears only in removed', () {
      final delta = LiveSyncResubscriber.computeDelta(
        _runningMap([_circle(tag: 1), _circle(tag: 2)]),
        _runningMap([_circle(tag: 1)]),
      );
      expect(delta.added, isEmpty);
      expect(delta.removed, hasLength(1));
      expect(delta.removed.single.first, 2);
      expect(delta.isEmpty, isFalse);
    });

    // The session follows a circle onto its new relays or routing id by
    // itself and keeps the prior routing listed for a day; that is Rust's
    // (haven-core `relay/live_sync`:
    // `the_receiver_of_a_peers_relay_change_listens_where_the_circle_now_lives`
    // and the receiver-of-a-routing-rotation test SECURITY.md names beside it).
    test('a circle on new relays or a new routing id is no op, and the next '
        'running set carries its new spec', () {
      final delta = LiveSyncResubscriber.computeDelta(
        _runningMap([
          _circle(tag: 1, relays: const ['wss://old']),
        ]),
        _runningMap([
          _circle(tag: 1, routedAs: 9, relays: const ['wss://new']),
        ]),
      );
      expect(delta.isEmpty, isTrue);
      expect(delta.removed, isEmpty, reason: 'the prior id was dropped');
      final next = delta.nextRunning.values.single;
      expect(next.nostrGroupId.first, 9);
      expect(next.relays, const ['wss://new']);
    });

    test(
      'a removed circle is unsubscribed under the id it was last known by',
      () {
        final running = _runningMap([_circle(tag: 1, routedAs: 9)]);
        final delta = LiveSyncResubscriber.computeDelta(running, const {});
        expect(delta.removed.single.first, 9);
      },
    );

    test('a roster/member change to an existing circle is NOT a delta op', () {
      // Same nostrGroupId + relays, only the member roster differs — matches
      // `decide`'s no-op semantics; computeDelta must agree.
      final delta = LiveSyncResubscriber.computeDelta(
        _runningMap([_circle(tag: 1)]),
        _runningMap([
          _circle(tag: 1, members: [_member('peer')]),
        ]),
      );
      expect(delta.isEmpty, isTrue);
    });

    test('an identical running and next set is empty (no ops)', () {
      final circles = [_circle(tag: 1), _circle(tag: 2)];
      final delta = LiveSyncResubscriber.computeDelta(
        _runningMap(circles),
        _runningMap(circles),
      );
      expect(delta.isEmpty, isTrue);
      expect(delta.added, isEmpty);
      expect(delta.removed, isEmpty);
    });

    test('nextRunning always reflects the full next set', () {
      final delta = LiveSyncResubscriber.computeDelta(
        _runningMap([_circle(tag: 1)]),
        _runningMap([_circle(tag: 1), _circle(tag: 2)]),
      );
      expect(delta.nextRunning.keys, hasLength(2));
    });
  });

  // -------------------------------------------------------------------------
  // Orchestration — debounce + delta apply / full-restart fallback +
  // lifecycle, via a mock engine.
  // -------------------------------------------------------------------------
  group('LiveSyncResubscriber orchestration', () {
    test('the delta line names no circle, id or relay', () {
      FakeAsync().run((async) {
        final logs = LogCapture.install();
        final engine = _RecordingEngine();
        final planted = _circle(
          tag: 0xab,
          relays: const ['wss://planted.example'],
        );
        final resub = _resub(engine, [_circle(tag: 1)])
          ..onCirclesChanged([_circle(tag: 1), planted]);
        async
          ..elapse(const Duration(milliseconds: 500))
          ..flushMicrotasks();

        logs
          ..assertContains('[LiveSyncResubscriber] delta')
          ..assertNoNeedles(['ab' * 32, 'ababab', 'wss://planted.example']);
        resub.dispose();
        logs.restore();
      });
    });

    test('adding an accepted circle subscribes only the new circle', () {
      FakeAsync().run((async) {
        final engine = _RecordingEngine();
        final resub = _resub(engine, [_circle(tag: 1)])
          ..onCirclesChanged([_circle(tag: 1), _circle(tag: 2)]);
        async
          ..elapse(const Duration(milliseconds: 500))
          ..flushMicrotasks();

        expect(
          engine.stopCalls,
          0,
          reason:
              'an added circle is an incremental subscribeCircle, no '
              'stop/start',
        );
        expect(engine.startCalls, isEmpty);
        expect(engine.unsubscribeCalls, isEmpty);
        expect(engine.subscribeCalls, hasLength(1));
        expect(engine.subscribeCalls.single.nostrGroupId.first, 2);
        resub.dispose();
      });
    });

    test('leaving a circle unsubscribes only that circle', () {
      FakeAsync().run((async) {
        final engine = _RecordingEngine();
        // circle 2 left → only circle 1 remains.
        final resub = _resub(engine, [_circle(tag: 1), _circle(tag: 2)])
          ..onCirclesChanged([_circle(tag: 1)]);
        async
          ..elapse(const Duration(milliseconds: 500))
          ..flushMicrotasks();

        expect(engine.stopCalls, 0, reason: 'no stop/start for a plain leave');
        expect(engine.startCalls, isEmpty);
        expect(engine.subscribeCalls, isEmpty);
        expect(engine.unsubscribeCalls, hasLength(1));
        expect(engine.unsubscribeCalls.single.first, 2);
        resub.dispose();
      });
    });

    // Before: a relay rotation dropped the circle's REQ and re-subscribed it
    // under the new relays. After: a circle whose relays or routing id moved
    // is followed by the session itself (see computeDelta above), so the
    // engine is asked nothing; a later start, and a later leave, use the new
    // spec.
    test('a circle whose routing moved is asked nothing of the engine, and '
        'later starts and leaves use where it moved to', () {
      FakeAsync().run((async) {
        final engine = _RecordingEngine();
        final resub =
            _resub(engine, [
              _circle(tag: 1, relays: const ['wss://old']),
            ])..onCirclesChanged([
              _circle(tag: 1, routedAs: 9, relays: const ['wss://new']),
            ]);
        async
          ..elapse(const Duration(milliseconds: 500))
          ..flushMicrotasks();

        expect(engine.stopCalls, 0);
        expect(engine.startCalls, isEmpty);
        expect(
          engine.unsubscribeCalls,
          isEmpty,
          reason: 'the prior routing id the session still lists was dropped',
        );
        expect(engine.subscribeCalls, isEmpty);

        unawaited(engine.stop());
        unawaited(resub.ensureRunning());
        async.flushMicrotasks();
        final started = engine.startCalls.single.groups.single;
        expect(started.nostrGroupId.first, 9);
        expect(started.relays, const ['wss://new']);

        resub.onCirclesChanged(const []);
        async
          ..elapse(const Duration(milliseconds: 500))
          ..flushMicrotasks();
        expect(engine.unsubscribeCalls.single.first, 9);
        resub.dispose();
      });
    });

    test('an unsubscribeCircle failure also falls back to a full restart', () {
      FakeAsync().run((async) {
        final engine = _RecordingEngine(throwOnUnsubscribe: true);
        // circle 2 left → only circle 1 remains.
        final resub = _resub(engine, [_circle(tag: 1), _circle(tag: 2)])
          ..onCirclesChanged([_circle(tag: 1)]);
        async
          ..elapse(const Duration(milliseconds: 500))
          ..flushMicrotasks();

        expect(
          engine.unsubscribeCalls,
          hasLength(1),
          reason: 'the delta attempted unsubscribeCircle for the left circle',
        );
        expect(
          engine.stopCalls,
          1,
          reason: 'the delta failure fell back to a full restart',
        );
        expect(engine.startCalls, hasLength(1));
        expect(_tagsOf(engine.startCalls.single.groups), [
          1,
        ], reason: 'the full restart targets the full desired set');
        resub.dispose();
      });
    });

    test('a delta failure while PAUSED opens no session', () {
      // The reachable trigger is the WSS gate: `subscribe_circle` rejects a
      // newly-added circle's plaintext relay ABOVE its own paused early-return,
      // so a paused engine really can answer a delta op with a hard error. The
      // old fallback then ran stop+start, and `start_session` connects the pool
      // and issues every standing REQ with no notion of a pause — restoring, in
      // the background, the always-on socket the burst design exists to remove,
      // with nothing to close it until some later burst's `finally`.
      FakeAsync().run((async) {
        final engine = _RecordingEngine(throwOnSubscribe: true)..paused = true;
        final resub = _resub(engine, [_circle(tag: 1)])
          ..onCirclesChanged([_circle(tag: 1), _circle(tag: 2)]);
        async
          ..elapse(const Duration(milliseconds: 500))
          ..flushMicrotasks();

        expect(
          engine.subscribeCalls,
          hasLength(1),
          reason: 'anti-vacuity: the delta was attempted and it failed',
        );
        expect(
          engine.startCalls,
          isEmpty,
          reason: 'a paused engine must still hold no REQ and no socket',
        );
        expect(engine.stopCalls, 0);
        resub.dispose();
      });
    });

    test(
      'the same delta failure DOES restart once the engine is not paused',
      () {
        // Anti-vacuity for the test above: the deferral is about the pause, not
        // about this delta being unrecoverable.
        FakeAsync().run((async) {
          final engine = _RecordingEngine(throwOnSubscribe: true);
          final resub = _resub(engine, [_circle(tag: 1)])
            ..onCirclesChanged([_circle(tag: 1), _circle(tag: 2)]);
          async
            ..elapse(const Duration(milliseconds: 500))
            ..flushMicrotasks();

          expect(engine.startCalls, hasLength(1));
          expect(engine.stopCalls, 1);
          resub.dispose();
        });
      },
    );

    test('a deferred delta is retried on the next snapshot, not lost', () {
      // The running set is deliberately NOT adopted when the restart is
      // deferred, so the identical snapshot still reads as changed. Without
      // that, a circle added while paused would be dropped silently and never
      // re-attempted.
      FakeAsync().run((async) {
        final engine = _RecordingEngine(throwOnSubscribe: true)..paused = true;
        final resub = _resub(engine, [_circle(tag: 1)])
          ..onCirclesChanged([_circle(tag: 1), _circle(tag: 2)]);
        async
          ..elapse(const Duration(milliseconds: 500))
          ..flushMicrotasks();
        expect(engine.startCalls, isEmpty);

        // The next burst opens and the app re-feeds the SAME circle set.
        engine
          ..paused = false
          ..throwOnSubscribe = false;
        resub.onCirclesChanged([_circle(tag: 1), _circle(tag: 2)]);
        async
          ..elapse(const Duration(milliseconds: 500))
          ..flushMicrotasks();

        expect(engine.subscribeCalls.map((g) => g.nostrGroupId.first), [
          2,
          2,
        ], reason: 'the added circle is re-attempted, incrementally');
        expect(engine.startCalls, isEmpty, reason: 'and it succeeded');
        resub.dispose();
      });
    });

    test('an unrelated rebuild with the same group set does NOT restart', () {
      FakeAsync().run((async) {
        final engine = _RecordingEngine();
        // Same nostrGroupId + relays — only a roster change. No restart.
        final resub = _resub(engine, [_circle(tag: 1)])
          ..onCirclesChanged([
            _circle(tag: 1, members: [_member('peer')]),
          ]);
        async
          ..elapse(const Duration(seconds: 5))
          ..flushMicrotasks();

        expect(engine.stopCalls, 0);
        expect(engine.startCalls, isEmpty);
        expect(engine.subscribeCalls, isEmpty);
        expect(engine.unsubscribeCalls, isEmpty);
        resub.dispose();
      });
    });

    test('rapid successive changes coalesce into a single delta apply', () {
      FakeAsync().run((async) {
        final engine = _RecordingEngine();
        // Two changes inside the debounce window (e.g. accepting two invites
        // in quick succession, or circlesProvider emitting twice).
        final resub = _resub(engine, [_circle(tag: 1)])
          ..onCirclesChanged([_circle(tag: 1), _circle(tag: 2)]);
        async.elapse(const Duration(milliseconds: 100));
        resub.onCirclesChanged([
          _circle(tag: 1),
          _circle(tag: 2),
          _circle(tag: 3),
        ]);
        async
          ..elapse(const Duration(milliseconds: 500))
          ..flushMicrotasks();

        expect(
          engine.subscribeCalls,
          hasLength(2),
          reason: 'the burst coalesced to ONE delta apply (no storm)',
        );
        expect(_tagsOf(engine.subscribeCalls), [
          2,
          3,
        ], reason: 'the single delta subscribes the final superset only');
        expect(engine.stopCalls, 0);
        expect(engine.startCalls, isEmpty);
        resub.dispose();
      });
    });

    test('_chain serializes two separately-debounced applies without '
        'interleaving', () {
      FakeAsync().run((async) {
        final gate = Completer<void>();
        final engine = _RecordingEngine(subscribeGate: gate.future);
        final resub = _resub(engine, [_circle(tag: 1)])
          ..onCirclesChanged([_circle(tag: 1), _circle(tag: 2)]);
        // The first delta's timer fires, reaches subscribeCircle(2), and
        // suspends on the gate — its `_applyDelta` has not resolved yet.
        async
          ..elapse(const Duration(milliseconds: 500))
          ..flushMicrotasks();
        expect(engine.subscribeCalls, hasLength(1));

        // A second, LATER change (its own debounce window — not a coalesced
        // burst) arrives while the first apply is still in flight.
        resub.onCirclesChanged([
          _circle(tag: 1),
          _circle(tag: 2),
          _circle(tag: 3),
        ]);
        async
          ..elapse(const Duration(milliseconds: 500))
          ..flushMicrotasks();
        expect(
          engine.subscribeCalls,
          hasLength(1),
          reason:
              'the second apply is chained behind the still-gated first '
              'one — no interleaved engine call yet',
        );

        gate.complete();
        async.flushMicrotasks();

        // Both applies have now run, strictly in order: the first
        // completes (subscribing circle 2), then the second (computed
        // before the first resolved, so it re-applies circle 2 too — a
        // harmless, idempotent redundancy — before subscribing circle 3).
        expect(
          engine.subscribeCalls.map((s) => s.nostrGroupId.first).toList(),
          [2, 2, 3],
        );
        resub.dispose();
      });
    });

    test('dispose mid-delta does not subscribe further circles after '
        'dispose', () {
      FakeAsync().run((async) {
        final gate = Completer<void>();
        final engine = _RecordingEngine(subscribeGate: gate.future);
        final resub = _resub(engine, [_circle(tag: 1)])
          ..onCirclesChanged([
            _circle(tag: 1),
            _circle(tag: 2),
            _circle(tag: 3),
          ]);
        // Fire the debounce → the delta reaches subscribeCircle for the first
        // added circle and suspends on the gate before the second.
        async
          ..elapse(const Duration(milliseconds: 500))
          ..flushMicrotasks();
        expect(engine.subscribeCalls, hasLength(1));

        // Widget disposes mid-delta, THEN the gated call resolves.
        resub.dispose();
        gate.complete();
        async.flushMicrotasks();

        expect(
          engine.subscribeCalls,
          hasLength(1),
          reason:
              'no subscribe-after-dispose: the second added circle is '
              'skipped',
        );
        expect(engine.stopCalls, 0);
        expect(engine.startCalls, isEmpty);
      });
    });

    test('dispose mid-delta does not unsubscribe further circles after '
        'dispose', () {
      FakeAsync().run((async) {
        final gate = Completer<void>();
        final engine = _RecordingEngine(unsubscribeGate: gate.future);
        // circles 2 and 3 both left → only circle 1 remains.
        final resub = _resub(engine, [
          _circle(tag: 1),
          _circle(tag: 2),
          _circle(tag: 3),
        ])..onCirclesChanged([_circle(tag: 1)]);
        // Fire the debounce → the delta reaches unsubscribeCircle for the
        // first removed circle and suspends on the gate before the second.
        async
          ..elapse(const Duration(milliseconds: 500))
          ..flushMicrotasks();
        expect(engine.unsubscribeCalls, hasLength(1));

        // Widget disposes mid-delta, THEN the gated call resolves.
        resub.dispose();
        gate.complete();
        async.flushMicrotasks();

        expect(
          engine.unsubscribeCalls,
          hasLength(1),
          reason:
              'no unsubscribe-after-dispose: the second removed circle '
              'is skipped',
        );
        expect(engine.stopCalls, 0);
        expect(engine.startCalls, isEmpty);
      });
    });

    test('dispose cancels a pending apply that has not fired yet', () {
      FakeAsync().run((async) {
        final engine = _RecordingEngine();
        // Dispose BEFORE the debounce elapses — the timer must be cancelled.
        _resub(engine, [_circle(tag: 1)])
          ..onCirclesChanged([_circle(tag: 1), _circle(tag: 2)])
          ..dispose();
        async
          ..elapse(const Duration(seconds: 5))
          ..flushMicrotasks();

        expect(engine.stopCalls, 0);
        expect(engine.startCalls, isEmpty);
        expect(engine.subscribeCalls, isEmpty);
        expect(engine.unsubscribeCalls, isEmpty);
      });
    });

    test('a reverted change (back to the running set) cancels the apply', () {
      FakeAsync().run((async) {
        final engine = _RecordingEngine();
        final resub = _resub(engine, [_circle(tag: 1)])
          ..onCirclesChanged([_circle(tag: 1), _circle(tag: 2)]); // arm
        async.elapse(const Duration(milliseconds: 100));
        resub.onCirclesChanged([_circle(tag: 1)]); // revert before it fires
        async
          ..elapse(const Duration(seconds: 5))
          ..flushMicrotasks();

        expect(engine.stopCalls, 0, reason: 'net set never changed');
        expect(engine.startCalls, isEmpty);
        expect(engine.subscribeCalls, isEmpty);
        expect(engine.unsubscribeCalls, isEmpty);
        resub.dispose();
      });
    });

    test('a delta-op failure falls back to a full restart', () {
      FakeAsync().run((async) {
        final engine = _RecordingEngine(throwOnSubscribe: true);
        final resub = _resub(engine, [_circle(tag: 1)])
          ..onCirclesChanged([_circle(tag: 1), _circle(tag: 2)]);
        async
          ..elapse(const Duration(milliseconds: 500))
          ..flushMicrotasks();

        expect(
          engine.subscribeCalls,
          hasLength(1),
          reason:
              'the delta attempted subscribeCircle for the new circle '
              'first',
        );
        expect(
          engine.stopCalls,
          1,
          reason: 'the delta failure fell back to a full restart',
        );
        expect(engine.startCalls, hasLength(1));
        expect(_tagsOf(engine.startCalls.single.groups), [
          1,
          2,
        ], reason: 'the full restart targets the full desired set');
        expect(engine.startCalls.single.inboxRelays, const ['wss://inbox']);

        // A later snapshot identical to the just-applied set is a no-op —
        // proves the running set adopted the full-restarted target.
        resub.onCirclesChanged([_circle(tag: 1), _circle(tag: 2)]);
        async
          ..elapse(const Duration(seconds: 5))
          ..flushMicrotasks();
        expect(
          engine.stopCalls,
          1,
          reason: 'no further restart — already at the adopted target',
        );
        expect(engine.startCalls, hasLength(1));
        resub.dispose();
      });
    });

    test(
      'engine already stopped → skips the delta attempt and full-restarts',
      () {
        FakeAsync().run((async) {
          final engine = _RecordingEngine();
          final resub = _resub(engine, [_circle(tag: 1)]);
          // Stop the engine BEFORE the circle change — mirrors the engine
          // being stopped by something else (e.g. between test scenarios)
          // while this resubscriber's own `_running` snapshot still reflects
          // the OLD (now stale) group set.
          engine._running = false;
          resub.onCirclesChanged([_circle(tag: 1), _circle(tag: 2)]);
          async
            ..elapse(const Duration(milliseconds: 500))
            ..flushMicrotasks();

          expect(
            engine.subscribeCalls,
            isEmpty,
            reason:
                'isRunning==false must skip the doomed subscribeCircle '
                'attempt entirely',
          );
          expect(engine.unsubscribeCalls, isEmpty);
          expect(
            engine.startCalls,
            hasLength(1),
            reason: 'falls straight through to a full restart',
          );
          expect(_tagsOf(engine.startCalls.single.groups), [
            1,
            2,
          ], reason: 'the full restart targets the full desired set');
          resub.dispose();
        });
      },
    );

    test(
      'a delta then full-restart failure never leaks the raw error to logs',
      () {
        final logs = LogCapture.install();

        FakeAsync().run((async) {
          final engine = _RecordingEngine(
            throwOnSubscribe: true,
            throwOnStop: true,
          );
          final resub = _resub(engine, [_circle(tag: 1)])
            ..onCirclesChanged([_circle(tag: 1), _circle(tag: 2)]);
          // Fire the apply so subscribeCircle throws (→ full restart), whose
          // own stop() then also throws.
          async
            ..elapse(const Duration(milliseconds: 500))
            ..flushMicrotasks();
          resub.dispose();
        });

        logs.assertContains('delta failed');
        logs.assertContains('full restart failed');
        // Both thrown errors embed a fake group hex; only the runtimeType is
        // ever logged (Security Rule 8).
        logs.assertNoNeedles(['abababab']);
      },
    );

    test('dispose mid-full-restart does not start after dispose', () {
      FakeAsync().run((async) {
        final stopGate = Completer<void>();
        final engine = _RecordingEngine(
          throwOnSubscribe: true,
          stopGate: stopGate.future,
        );
        final resub = _resub(engine, [_circle(tag: 1)])
          ..onCirclesChanged([_circle(tag: 1), _circle(tag: 2)]);
        // Fire the debounced delta: subscribeCircle throws, the full
        // restart begins and suspends on stop()'s gate.
        async
          ..elapse(const Duration(milliseconds: 500))
          ..flushMicrotasks();
        expect(
          engine.stopCalls,
          1,
          reason: 'the delta failure reached the full-restart stop()',
        );
        expect(
          engine.startCalls,
          isEmpty,
          reason: 'still awaiting the stop gate',
        );

        // Widget disposes mid-full-restart, THEN the stop resolves.
        resub.dispose();
        stopGate.complete();
        async.flushMicrotasks();

        expect(
          engine.startCalls,
          isEmpty,
          reason: 'no start-after-dispose: the post-stop guard short-circuits',
        );
      });
    });

    test('dispose during a full-restart start() tears down the freshly started '
        'session', () {
      // A dispose that lands while the full restart's own start() is in
      // flight must stop that session so it is not orphaned past teardown.
      FakeAsync().run((async) {
        final startGate = Completer<void>();
        final engine = _RecordingEngine(
          throwOnSubscribe: true,
          startGate: startGate.future,
        );
        final resub = _resub(engine, [_circle(tag: 1)])
          ..onCirclesChanged([_circle(tag: 1), _circle(tag: 2)]);
        // The delta fails, the full restart stops, then suspends inside
        // start().
        async
          ..elapse(const Duration(milliseconds: 500))
          ..flushMicrotasks();
        expect(
          engine.startCalls.length,
          1,
          reason: 'the full restart reached start()',
        );
        expect(
          engine.stopCalls,
          1,
          reason: 'stop() ran before the new start()',
        );

        // Dispose while start() is still suspended, then let it finish.
        resub.dispose();
        startGate.complete();
        async.flushMicrotasks();

        expect(
          engine.stopCalls,
          2,
          reason: 'the session started after dispose is stopped, not orphaned',
        );
      });
    });

    test('a throwing full-restart start() is caught and never leaks the '
        'group id', () {
      // Models `engineFactory` REFUSING (start throws) — e.g. a restart
      // racing a logout after the M10 wipe. The resubscriber must swallow it
      // (the next change retries) and log only the runtimeType.
      final logs = LogCapture.install();

      FakeAsync().run((async) {
        final engine = _RecordingEngine(
          throwOnSubscribe: true,
          throwOnStart: true,
        );
        final resub = _resub(engine, [_circle(tag: 1)])
          ..onCirclesChanged([_circle(tag: 1), _circle(tag: 2)]);
        async
          ..elapse(const Duration(milliseconds: 500))
          ..flushMicrotasks();
        resub.dispose();
      });

      logs.assertContains('full restart failed');
      logs.assertNoNeedles(['abababab']);
    });
  });

  // -------------------------------------------------------------------------
  // Self-heal: nothing else notices a stopped engine when the circle set is
  // stable. `_applyDelta` is the only other route to a restart and it runs on
  // circle-set changes, while the health FFI reads an empty session and returns
  // an inert `EngineOff` — disarmed by the very condition it should heal.
  // -------------------------------------------------------------------------
  group('ensureRunning', () {
    test('restarts a stopped engine with the last known group set', () async {
      final circles = [_circle(tag: 1), _circle(tag: 2)];
      final engine = _RecordingEngine();
      final resub = _resub(engine, circles);
      await engine.stop();
      engine.startCalls.clear();

      final healthy = await resub.ensureRunning();

      expect(healthy, LiveSyncHealOutcome.running);
      expect(
        engine.startCalls,
        hasLength(1),
        reason: 'a stopped engine with a wanted session must be restarted',
      );
      expect(
        engine.startCalls.single.groups
            .map((g) => _hexOf(g.nostrGroupId))
            .toSet(),
        _idsOf(circles),
        reason:
            'it must come back with the SAME groups, or the heal silently '
            'drops circles from receive',
      );
      resub.dispose();
    });

    test('a running engine is left alone', () async {
      final engine = _RecordingEngine();
      final resub = _resub(engine, [_circle(tag: 1)]);
      engine.startCalls.clear();

      expect(await resub.ensureRunning(), LiveSyncHealOutcome.running);
      expect(
        engine.startCalls,
        isEmpty,
        reason:
            'this runs on a timer; restarting a healthy engine would tear '
            'down a working session on every tick',
      );
      resub.dispose();
    });

    test('a heal tells a running engine the app may be resumed', () async {
      // The heal is the one hook every app resume runs, and the one that
      // queues behind a start still in flight. So it is what carries the
      // foreground claim to a session whose own start was made before the
      // app was resumed — a cold launch behind a system dialog, a return
      // through the app switcher. Whether the claim is TRUE is the engine
      // service's strict read (`appIsResumed`), not this class's: what is
      // pinned here is that the heal asks.
      final engine = _RecordingEngine();
      final resub = _resub(engine, [_circle(tag: 1)]);

      expect(await resub.ensureRunning(), LiveSyncHealOutcome.running);
      await pumpEventQueue();

      expect(
        engine.claimsWhileRunning,
        [true],
        reason:
            'a session started before the app was resumed would wait for '
            'the next subscription-health tick — 11 to 19 minutes out, and '
            're-armed by every resume — to stage and drive its commits',
      );
      resub.dispose();
    });

    test(
      'the claim is made behind the start the heal itself had to make',
      () async {
        final startGate = Completer<void>();
        final engine = _RecordingEngine(startGate: startGate.future);
        final resub = _resub(engine, [_circle(tag: 1)]);
        await engine.stop();

        final healing = resub.ensureRunning();
        await pumpEventQueue();
        expect(
          engine.claimsWhileRunning,
          isEmpty,
          reason:
              'a claim made while the start is still in flight finds no '
              'session, and is lost',
        );

        startGate.complete();
        expect(await healing, LiveSyncHealOutcome.running);
        await pumpEventQueue();
        expect(engine.claimsWhileRunning, [true]);
        resub.dispose();
      },
    );

    test('a claim the engine is slow to take holds up no later heal', () async {
      // The engine takes its lifecycle lock for a claim, and a pause holds
      // that lock for as long as its publishes take to drain. A heal that
      // waited for its claim on the chain would hold every heal and every
      // delta behind it; they would time out as "not running" over an engine
      // that is, and the caller would back off.
      final claimGate = Completer<void>();
      final engine = _RecordingEngine()..claimGate = claimGate.future;
      final resub = _resub(engine, [_circle(tag: 1)]);

      expect(await resub.ensureRunning(), LiveSyncHealOutcome.running);
      await pumpEventQueue();
      expect(engine.claimsWhileRunning, [true], reason: 'premise: parked');

      var answered = false;
      final second = resub.ensureRunning().then((running) {
        answered = true;
        return running;
      });
      await pumpEventQueue();
      expect(
        answered,
        isTrue,
        reason:
            'a heal queued behind a claim the engine has not taken yet '
            'got no answer',
      );
      expect(await second, LiveSyncHealOutcome.running);

      claimGate.complete();
      await pumpEventQueue();
      resub.dispose();
    });

    test(
      'a claim that throws is absorbed, and the next heal claims again',
      () async {
        // The real service's claim never throws; a double's must not become
        // the unhandled error of a future nobody awaits.
        final engine = _RecordingEngine()..throwOnClaim = true;
        final resub = _resub(engine, [_circle(tag: 1)]);

        expect(await resub.ensureRunning(), LiveSyncHealOutcome.running);
        await pumpEventQueue();
        expect(await resub.ensureRunning(), LiveSyncHealOutcome.running);
        await pumpEventQueue();

        expect(engine.claimsWhileRunning, [true, true]);
        resub.dispose();
      },
    );

    test('an engine that would not start is claimed nothing for', () async {
      final engine = _RecordingEngine(throwOnStart: true);
      final resub = _resub(engine, [_circle(tag: 1)]);
      await engine.stop();

      expect(await resub.ensureRunning(), LiveSyncHealOutcome.failed);
      await pumpEventQueue();

      expect(engine.claimsWhileRunning, isEmpty);
      resub.dispose();
    });

    test('a PAUSED engine is left paused, not re-anchored', () async {
      // A pause is alive-but-silent: `isRunning` stays true across it, which
      // is what makes the healthy-engine early return cover this today. The
      // assertion is on the OUTCOME rather than on that mechanism, so it still
      // holds if the early return is ever reworked — re-anchoring here would
      // re-open every standing REQ in the background and undo the burst.
      final engine = _RecordingEngine()..paused = true;
      final resub = _resub(engine, [_circle(tag: 1)]);
      engine.startCalls.clear();

      await resub.ensureRunning();

      expect(engine.startCalls, isEmpty);
      expect(engine.stopCalls, 0);
      resub.dispose();
    });

    test(
      'a circle-less account is still started — the inbox REQ lives there',
      () async {
        // This used to assert the opposite ("an empty running set means nothing
        // was subscribed"), and that reading was wrong: the engine's inbox REQ
        // (kind 1059 gift wraps) is how INVITATIONS arrive and exists
        // independently of any circle. Refusing to start an empty set therefore
        // left the one account guaranteed to have no circles — a brand-new one
        // — with no live invitation delivery and no way back from a failed
        // start. It is also what made this the entry point for `MapShell`'s
        // FIRST start, so that every start in the app goes through one
        // serialized chain.
        final engine = _RecordingEngine();
        final resub = _resub(engine, const []);
        await engine.stop();
        engine.startCalls.clear();

        expect(await resub.ensureRunning(), LiveSyncHealOutcome.running);
        expect(
          engine.startCalls,
          hasLength(1),
          reason: 'a session with no circles is still a session',
        );
        expect(engine.startCalls.single.groups, isEmpty);
        expect(
          engine.startCalls.single.inboxRelays,
          isNotEmpty,
          reason:
              'the inbox relays are the whole point of starting this session',
        );
        resub.dispose();
      },
    );

    test('does nothing after dispose', () async {
      // No start-after-dispose: a heal racing logout must not resurrect a
      // session past teardown. Enforced in depth — `_fullRestart` guards this
      // too, so `ensureRunning`s own early return is consistency with the
      // class idiom rather than the sole protection. This pins the BEHAVIOUR,
      // which is what must not regress if either guard moves.
      final engine = _RecordingEngine();
      final resub = _resub(engine, [_circle(tag: 1)])..dispose();
      await engine.stop();
      engine.startCalls.clear();

      expect(await resub.ensureRunning(), LiveSyncHealOutcome.stoodDown);
      expect(engine.startCalls, isEmpty);
    });

    test(
      'is serialized against an in-flight apply, not run alongside it',
      () async {
        // THE race this must not lose. `_fullRestart` overwrites `_running` and
        // `_signature` unconditionally when it finishes, so if a heal holding a
        // STALE snapshot ran concurrently with a delta that adds a circle, the
        // last writer would win — and if that is the heal, the bookkeeping ends
        // up describing a smaller set than the engine is actually running.
        // Every later identical snapshot then looks "changed", re-issuing
        // subscribes forever.
        final startGate = Completer<void>();
        final engine = _RecordingEngine(startGate: startGate.future);
        final before = [_circle(tag: 1)];
        final after = [_circle(tag: 1), _circle(tag: 2)];
        final resub = _resub(engine, before, debounce: Duration.zero);

        // Kill the engine, then start an apply that will restart with the
        // LARGER set. It suspends inside `start()` on the gate.
        await engine.stop();
        engine.startCalls.clear();
        resub.onCirclesChanged(after);
        await pumpEventQueue();

        // The heal fires while that apply is still suspended.
        final healing = resub.ensureRunning();
        await pumpEventQueue();

        expect(
          engine.startCalls,
          hasLength(1),
          reason:
              'the heal must QUEUE behind the in-flight restart, not launch '
              'a second concurrent stop/start against the shared engine',
        );

        startGate.complete();
        await healing;
        await pumpEventQueue();

        // The engine is running the larger set, and the bookkeeping agrees. A
        // stale-snapshot overwrite shows up here as the smaller set.
        expect(
          engine.startCalls.first.groups
              .map((g) => _hexOf(g.nostrGroupId))
              .toSet(),
          _idsOf(after),
        );
        expect(
          LiveSyncResubscriber.signatureForGroups(
            engine.startCalls.first.groups,
          ),
          _sigOf(after),
          reason:
              'the heal must not stamp a stale group set over the newer one',
        );
        resub.dispose();
      },
    );

    test('two concurrent heals restart the engine once', () async {
      // The periodic timer and the resume-triggered heal share no debounce, so
      // this pair is as reachable as the apply race above.
      final engine = _RecordingEngine();
      final resub = _resub(engine, [_circle(tag: 1)]);
      await engine.stop();
      engine.startCalls.clear();

      final results = await Future.wait<LiveSyncHealOutcome>([
        resub.ensureRunning(),
        resub.ensureRunning(),
      ]);

      expect(results, everyElement(LiveSyncHealOutcome.running));
      expect(
        engine.startCalls,
        hasLength(1),
        reason:
            'the second heal must observe the first one already restarted '
            'the engine and short-circuit',
      );
      resub.dispose();
    });

    test('a failed restart reports unhealthy rather than throwing', () async {
      // It is driven from a periodic timer; throwing would kill the timer and
      // remove the only recovery path there is.
      final engine = _RecordingEngine(throwOnStart: true);
      final resub = _resub(engine, [_circle(tag: 1)]);
      await engine.stop();

      expect(await resub.ensureRunning(), LiveSyncHealOutcome.failed);
      resub.dispose();
    });
  });

  // -------------------------------------------------------------------------
  // No session behind a pause.
  //
  // The app's pause stops the engine directly, off this class's chain. A leg
  // already queued here — a heal, a delta that falls back to a full restart,
  // a restart between its own stop and its start — used to find no engine
  // and start one: a session nobody claimed, in a backgrounded process, with
  // standing REQs and the MLS database's single-session guard. Such a
  // session publishes what it receives through the legacy ladder and drives
  // its stored commits once; on Android it holds the guard the foreground
  // service was just handed.
  // -------------------------------------------------------------------------
  group('no session is brought up while none is wanted', () {
    test('a heal that runs after the app left starts nothing', () async {
      final logs = LogCapture.install();
      final engine = _RecordingEngine();
      final resub = _resub(engine, [
        _circle(tag: 1),
      ], sessionWanted: () => false);
      await engine.stop();
      engine
        ..stopCalls = 0
        ..startCalls.clear();

      expect(await resub.ensureRunning(), LiveSyncHealOutcome.stoodDown);

      expect(engine.startCalls, isEmpty);
      expect(engine.stopCalls, 0, reason: 'a declined restart touches nothing');
      logs
        ..assertContains('no session is wanted')
        ..assertNoNeedles(['01' * 32, 'wss://relay.test', 'wss://inbox']);
      resub.dispose();
    });

    test(
      'a restart between its own stop and its start starts nothing',
      () async {
        final stopGate = Completer<void>();
        var wanted = true;
        var relayReads = 0;
        final engine = _RecordingEngine(stopGate: stopGate.future);
        final resub = _resub(
          engine,
          [_circle(tag: 1)],
          sessionWanted: () => wanted,
          inboxRelays: () async {
            relayReads++;
            return const ['wss://inbox'];
          },
        );
        engine._running = false;

        final healing = resub.ensureRunning();
        await pumpEventQueue();
        expect(engine.stopCalls, 1, reason: 'premise: parked on its own stop');

        // The app leaves here. Its own stop finds nothing to stop.
        wanted = false;
        stopGate.complete();

        expect(await healing, LiveSyncHealOutcome.stoodDown);
        expect(
          engine.startCalls,
          isEmpty,
          reason:
              'a session was started behind the pause that had just ended '
              'the one before it',
        );
        expect(
          relayReads,
          0,
          reason:
              "it went on to read the user's relay list, through the "
              'circle store, in a process that had already left',
        );
        resub.dispose();
      },
    );

    test('a restart that has read its relays starts nothing', () async {
      final inboxGate = Completer<List<String>>();
      var wanted = true;
      final engine = _RecordingEngine();
      final resub = _resub(
        engine,
        [_circle(tag: 1)],
        sessionWanted: () => wanted,
        inboxRelays: () => inboxGate.future,
      );
      engine._running = false;

      final healing = resub.ensureRunning();
      await pumpEventQueue();
      wanted = false;
      inboxGate.complete(const ['wss://inbox']);

      expect(await healing, LiveSyncHealOutcome.stoodDown);
      expect(engine.startCalls, isEmpty);
      resub.dispose();
    });

    test('a session that came up after the app left is stopped, and its '
        'groups are not adopted', () async {
      final startGate = Completer<void>();
      var wanted = true;
      final engine = _RecordingEngine(startGate: startGate.future);
      final before = [_circle(tag: 1)];
      final after = [_circle(tag: 1), _circle(tag: 2)];
      final resub = _resub(
        engine,
        before,
        debounce: Duration.zero,
        sessionWanted: () => wanted,
      );
      engine._running = false;

      resub.onCirclesChanged(after);
      await pumpEventQueue();
      expect(engine.startCalls, hasLength(1), reason: 'premise: start parked');
      final stopsBefore = engine.stopCalls;

      wanted = false;
      startGate.complete();
      await pumpEventQueue();

      expect(
        engine.stopCalls,
        stopsBefore + 1,
        reason: 'the session is up in a process whose pause has already run',
      );
      expect(engine.isRunning, isFalse);

      // Back in front: the change is still owed, so it is applied now.
      wanted = true;
      engine.startCalls.clear();
      resub.onCirclesChanged(after);
      await pumpEventQueue();
      expect(
        engine.startCalls.single.groups
            .map((g) => _hexOf(g.nostrGroupId))
            .toSet(),
        _idsOf(after),
        reason:
            'the set it never ran was adopted as running, so the change '
            'read as already applied',
      );
      resub.dispose();
    });

    test('a delta for a stopped engine starts nothing', () async {
      final engine = _RecordingEngine();
      final resub = _resub(
        engine,
        [_circle(tag: 1)],
        debounce: Duration.zero,
        sessionWanted: () => false,
      );
      await engine.stop();
      engine.startCalls.clear();

      resub.onCirclesChanged([_circle(tag: 1), _circle(tag: 2)]);
      await pumpEventQueue();

      expect(engine.startCalls, isEmpty);
      resub.dispose();
    });

    test('a delta whose op fails starts nothing', () async {
      final engine = _RecordingEngine(throwOnSubscribe: true);
      final resub = _resub(
        engine,
        [_circle(tag: 1)],
        debounce: Duration.zero,
        sessionWanted: () => false,
      );
      engine.startCalls.clear();

      resub.onCirclesChanged([_circle(tag: 1), _circle(tag: 2)]);
      await pumpEventQueue();

      expect(engine.subscribeCalls, hasLength(1), reason: 'premise: it failed');
      expect(engine.startCalls, isEmpty);
      expect(engine.stopCalls, 0);
      resub.dispose();
    });

    test('a restart a stop ended is not a failed one', () async {
      // The user's own pause ends the start. Counted as a failure it widens
      // the heal backstop; three quick visits put it twenty minutes out.
      final logs = LogCapture.install();
      final engine = _RecordingEngine()..endStartByStop = true;
      final resub = _resub(engine, [_circle(tag: 1)]);
      await engine.stop();

      expect(await resub.ensureRunning(), LiveSyncHealOutcome.stoodDown);

      logs
        ..assertContains('full restart ended by a stop')
        ..assertNoNeedles(['01' * 32, 'wss://relay.test', 'wss://inbox']);
      expect(logs.joined, isNot(contains('full restart failed')));
      resub.dispose();
    });

    test("a start the engine's own death ended is a failed one, so the heal "
        'backs off from an engine that dies in its own claim', () async {
      // Nobody asked for no session: the engine's stream closed under the
      // start, and a restart at the base cadence every time would hammer the
      // relays (decision 241). `failed` is what the backstop backs off from,
      // and a healthy start resets it.
      final logs = LogCapture.install();
      final engine = _RecordingEngine()
        ..endStartByStop = true
        ..endedByEngine = true;
      final resub = _resub(engine, [_circle(tag: 1)]);
      await engine.stop();

      expect(await resub.ensureRunning(), LiveSyncHealOutcome.failed);

      logs
        ..assertContains('full restart ended by a stop')
        ..assertNoNeedles(['01' * 32, 'wss://relay.test', 'wss://inbox']);
      resub.dispose();
    });

    test('the next heal after the app is back starts it', () async {
      var wanted = false;
      final engine = _RecordingEngine();
      final resub = _resub(engine, [
        _circle(tag: 1),
      ], sessionWanted: () => wanted);
      await engine.stop();
      engine.startCalls.clear();
      expect(await resub.ensureRunning(), LiveSyncHealOutcome.stoodDown);

      wanted = true;
      expect(await resub.ensureRunning(), LiveSyncHealOutcome.running);
      expect(engine.startCalls, hasLength(1));
      resub.dispose();
    });
  });

  // -------------------------------------------------------------------------
  // The caller ALWAYS gets an answer.
  //
  // `MapShell` arms its next self-heal from this future's completion, so a
  // restart that neither completes nor throws visibly removes the only
  // periodic recovery the live-sync build has — permanently, for the rest of
  // the process. Both halves are covered: an escaped throw and a hang.
  // -------------------------------------------------------------------------
  group('ensureRunning is unstrandable', () {
    test('an escaped throw answers immediately, not by timing out', () {
      fakeAsync((async) {
        final engine = _RecordingEngine(throwOnIsRunning: true);
        final resub = _resub(engine, [_circle(tag: 1)]);

        LiveSyncHealOutcome? answer;
        unawaited(resub.ensureRunning().then((v) => answer = v));
        async.flushMicrotasks();

        expect(
          answer,
          LiveSyncHealOutcome.failed,
          reason:
              'no time has elapsed, so this can only have come from the '
              'error path — waiting out kLiveSyncRestartBudget instead would '
              'leave the heal timer un-armed for over a minute, and before '
              'that bound existed, forever',
        );
        resub.dispose();
      });
    });

    test('an escaped throw does not poison the chain for later applies', () {
      // `.then` on an ERRORED future skips its callback and re-propagates, so
      // one escaped throw would leave `_chain` permanently errored — silently
      // disabling every later delta apply too, with nothing observable but a
      // map that stops updating.
      fakeAsync((async) {
        final engine = _RecordingEngine(throwOnIsRunning: true);
        final resub = _resub(engine, [
          _circle(tag: 1),
        ], debounce: Duration.zero);

        unawaited(resub.ensureRunning());
        async.flushMicrotasks();

        engine.throwOnIsRunning = false;
        resub.onCirclesChanged([_circle(tag: 1), _circle(tag: 2)]);
        async.elapse(const Duration(seconds: 1));

        expect(engine.subscribeCalls.map((g) => g.nostrGroupId.first), [
          2,
        ], reason: 'the chain must still carry work after an escaped throw');
        resub.dispose();
      });
    });

    test('a hung restart answers within the engine-derived budget', () {
      // Every await inside a full restart is an FFI round-trip with no
      // Dart-side bound of its own.
      fakeAsync((async) {
        final engine = _RecordingEngine(startGate: Completer<void>().future);
        final resub = _resub(engine, [_circle(tag: 1)]);
        unawaited(engine.stop());
        async.flushMicrotasks();
        engine.startCalls.clear();

        LiveSyncHealOutcome? answer;
        unawaited(resub.ensureRunning().then((v) => answer = v));

        async.elapse(kLiveSyncRestartBudget - const Duration(seconds: 1));
        expect(
          answer,
          isNull,
          reason:
              'giving up before the engine has spent its own bound would '
              'abandon restarts that were still going to succeed',
        );

        async.elapse(const Duration(seconds: 2));
        expect(answer, LiveSyncHealOutcome.failed);
        expect(
          engine.startCalls,
          hasLength(1),
          reason:
              'only the CALLER stops waiting: the hung start still holds '
              'the chain, so nothing may launch a second engine behind its '
              'back (Security Rule 14)',
        );
        resub.dispose();
      });
    });
  });
}
