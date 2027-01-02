/// The Android foreground service gives the MLS session back when the UI asks
/// for it, without being stopped, and takes it again on the next cycle it
/// owns.
///
/// ## What is promised
///
/// One live session per database across both isolates (Security Rule 14), at
/// every point of every interleaving; nothing in flight cut off for a
/// hand-back (Rule 13); a session given back only to a foreground whose
/// ownership stamp is fresh at the moment of the dispose; and background
/// sharing exactly as alive afterwards as before.
///
/// ## How it is proved
///
/// The real handler runs over the fakes in `background_task_fakes.dart`, and
/// both sides open through one [_SessionRegistry] standing in for Rust's
/// `LIVE_SESSIONS`: an open against a held slot throws, as `LiveSessionGuard`
/// makes it. The UI's side is the real `requestSessionHandover` behind the
/// open-fail-recover-retry shape `NostrCircleService` gives it (the service's
/// own open needs the bridge, so it cannot run on the host), and the request
/// is the real `BackgroundLocationManager.sessionYield` over the plugin's own
/// channel. No wait is timed: a bound passes when the test says so.
library;

import 'dart:async';

import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:haven/src/constants/location.dart';
import 'package:haven/src/pages/map_shell.dart';
import 'package:haven/src/rust/api.dart';
import 'package:haven/src/services/background_location_manager.dart';
import 'package:haven/src/services/data_directory_provider.dart';
import 'package:haven/src/services/mls_session_handover.dart';
import 'package:haven/src/services/nostr_circle_service.dart';
import 'package:haven/src/services/subscription_service.dart'
    show LiveSyncStopOutcome;
import 'package:shared_preferences/shared_preferences.dart';

import '../helpers/fake_background_sends.dart';
import '../helpers/log_capture.dart';
import '../mocks/background_task_fakes.dart';

/// What an open against a held slot throws, as `LiveSessionGuard::acquire`
/// refuses a second session.
class _SessionBusy implements Exception {
  const _SessionBusy();
}

/// Stands in for Rust's live-session registry: one slot, an open against a
/// held slot refused, and whoever waits told the moment it empties.
class _SessionRegistry {
  _SessionRegistry(this.circles);

  final List<CircleWithMembersFfi> circles;

  /// Who holds the one slot, or `null`.
  String? holder;

  /// Every open that took the slot, every one refused, every release, in
  /// order.
  final List<String> opened = [];
  final List<String> refused = [];
  final List<String> released = [];

  /// Every manager handed out, in order.
  final List<FakeCircleManager> managers = [];

  /// Seals asked of a manager that had already given its slot away.
  int sealsAfterRelease = 0;

  /// Runs inside each release, while the releasing isolate is still in it.
  void Function(String who)? onRelease;

  /// Calls already sent on a handle. Each keeps the slot through a dispose
  /// until it returns, as the bridge's per-call `Arc` keeps the guard.
  int callsInFlight = 0;
  void Function()? _releaseWhenIdle;

  void endCall() {
    if (--callsInFlight > 0) return;
    final release = _releaseWhenIdle;
    _releaseWhenIdle = null;
    release?.call();
  }

  Completer<bool>? _waiter;

  bool get live => holder != null;

  FakeCircleManager open(String who) {
    if (holder != null) {
      refused.add(who);
      throw const _SessionBusy();
    }
    final manager = FakeCircleManager(circles: circles);
    var held = true;
    manager
      ..sealOutcome = (mlsGroupId) {
        if (!held) sealsAfterRelease++;
        return manager.sealedOutcomeFor(mlsGroupId);
      }
      ..onDispose = () {
        if (!held || _releaseWhenIdle != null) return;
        void release() {
          held = false;
          holder = null;
          released.add(who);
          onRelease?.call(who);
          _waiter?.complete(true);
          _waiter = null;
        }

        if (callsInFlight > 0) {
          _releaseWhenIdle = release;
        } else {
          release();
        }
      };
    holder = who;
    opened.add(who);
    managers.add(manager);
    return manager;
  }

  /// The registry's own wait: at once when the slot is empty, else when it
  /// empties — or `false` when [boundPasses] says the caller's bound did.
  Future<bool> waitForRelease() =>
      live ? (_waiter = Completer<bool>()).future : Future<bool>.value(true);

  bool get waitedOn => _waiter != null;

  void boundPasses() {
    _waiter?.complete(false);
    _waiter = null;
  }
}

/// The UI isolate: its ownership stamp, its lifecycle, and its open.
class _Ui {
  _Ui(this.registry, this.harness, {this.isAndroid = true});

  final _SessionRegistry registry;
  final BackgroundTaskHarness harness;
  final bool isAndroid;

  bool inFront = true;
  FakeCircleManager? manager;

  int stops = 0;
  int restarts = 0;
  final List<Duration> waits = [];
  final List<HandoverOutcome> outcomes = [];

  /// The open as `NostrCircleService` makes it: one attempt, and after a
  /// failure one handover and — only when it reports the guard released —
  /// one retry.
  Future<bool> open() async {
    try {
      manager = registry.open('ui');
      return true;
    } on _SessionBusy {
      final outcome = await requestSessionHandover(
        dataDir: 'test-data-dir',
        isSessionLive: (_) async => registry.live,
        waitForRelease: (_, bound) {
          waits.add(bound);
          return registry.waitForRelease();
        },
        stopService: () async {
          stops++;
          await harness.handler.onDestroy(DateTime.now(), false);
        },
        restartService: () async => restarts++,
        backgroundSharingEnabled: true,
        yieldRequest: BackgroundLocationManager.sessionYield(
          isAndroid: isAndroid,
        ),
        isForegrounded: () => inFront,
      );
      outcomes.add(outcome);
      if (outcome != HandoverOutcome.released) return false;
      try {
        manager = registry.open('ui');
        return true;
      } on _SessionBusy {
        return false;
      }
    }
  }

  /// The pause in `MapShell.handOffMlsSession`'s order: the stamp cleared,
  /// then the session released, and only then the service told. (The engine
  /// stop MapShell makes between the first two has no part here.)
  Future<void> pause() async {
    inFront = false;
    await BackgroundLocationManager.markForegroundActive(active: false);
    manager?.dispose();
    manager = null;
    await harness.signal(kForegroundPausedSignal);
  }
}

/// Where the UI's circle service keeps its store; never opened here.
class _DataDir implements DataDirectoryProvider {
  const _DataDir();

  @override
  Future<String> getDataDirectory() async => 'test-data-dir';
}

/// A relay service that counts how often its drives in flight are read.
class _DriveReadCountingRelay extends FakeNostrRelayService {
  int driveReads = 0;
  Future<void>? _drives;

  @override
  Future<void>? get inFlightNonLocationDrives {
    driveReads++;
    return _drives;
  }

  @override
  set inFlightNonLocationDrives(Future<void>? drives) => _drives = drives;
}

Future<void> _stampForeground() =>
    BackgroundLocationManager.markForegroundActive(active: true);

/// Sends the request the way the resume does and waits for the hand-back it
/// started, if it started one.
Future<void> _askBack(BackgroundTaskHarness harness) async {
  harness.handler.onReceiveData(kForegroundResumedSignal);
  await harness.handler.handingBackForTest;
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  const taskChannel = MethodChannel('flutter_foreground_task/methods');
  final messenger =
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;

  late FakeWakeLockChannel lock;
  late _SessionRegistry registry;

  /// Whether the plugin delivers what the UI sends: false is a service that
  /// is not running, where the plugin drops the data.
  late bool serviceReachable;

  setUp(() {
    SharedPreferences.setMockInitialValues(backgroundOwnsPublishingPrefs());
    lock = FakeWakeLockChannel();
    registry = _SessionRegistry([
      circleFixture(seed: 1),
      circleFixture(seed: 2),
    ]);
    serviceReachable = true;
  });

  tearDown(() {
    lock.detach();
    messenger.setMockMethodCallHandler(taskChannel, null);
    expect(
      registry.sealsAfterRelease,
      0,
      reason: 'a session that gave its slot away sealed again (Rule 14)',
    );
  });

  /// A service that owns publishing and holds the session, its first burst
  /// published, with the plugin's channel delivering the UI's signals to it.
  Future<BackgroundTaskHarness> holdingService({
    FakeNostrRelayService? relay,
  }) async {
    final harness = await BackgroundTaskHarness.start(
      injectManager: false,
      relay: relay,
    );
    harness.handler
      ..overrideOpenCircleManager = (() async => registry.open('service'))
      ..overrideIsSessionLive = (({required String dataDir}) async =>
          registry.live);
    harness.location.historicalFix = freshFix();
    messenger.setMockMethodCallHandler(taskChannel, (call) async {
      if (call.method == 'sendData' && serviceReachable) {
        harness.handler.onReceiveData(call.arguments as Object);
      }
      return null;
    });

    await harness.tick(DateTime.now());

    expect(registry.holder, 'service', reason: 'premise: the service holds');
    expect(
      harness.relay.publishedLocations,
      hasLength(2),
      reason: 'premise: it published',
    );
    return harness;
  }

  /// Puts every circle's next publish at now, as its interval passing would.
  void makeDue(BackgroundTaskHarness harness) =>
      harness.handler.dueTrackerForTest.markBurstPublished([
        for (final circle in registry.circles) scheduleKeyOf(circle),
      ], DateTime.now());

  group('a service asked by a foreground in front gives the session back', () {
    test('disposed, its services dropped, nothing latched — and it publishes '
        'again on the next cycle it owns', () async {
      final harness = await holdingService();
      final shutdowns = harness.relay.shutdownCalls;
      await _stampForeground();

      await _askBack(harness);

      expect(registry.released, ['service']);
      expect(harness.handler.circleManagerForTest, isNull);
      expect(harness.handler.circleServiceForTest, isNull);
      expect(
        harness.relay.latched,
        isFalse,
        reason:
            "the stop's one-way latch would keep every later cycle of a "
            'service that lives on from taking the pool',
      );
      expect(
        harness.relay.shutdownCalls,
        shutdowns,
        reason: "the pool is the cycle's to close, and no cycle is running",
      );

      // The pause: the stamp cleared, the service told.
      makeDue(harness);
      await BackgroundLocationManager.markForegroundActive(active: false);
      await harness.signal(kForegroundPausedSignal);

      expect(registry.opened, [
        'service',
        'service',
      ], reason: "the cycle's own opener took the session again, unasked");
      expect(
        harness.relay.publishedLocations,
        hasLength(4),
        reason:
            'background sharing is exactly as alive after a hand-back as '
            'before it',
      );
    });

    test("a wait the old session's stored-record drive named does not hold "
        'back the first drive of the session opened after it', () async {
      // Before the hand-back a stop ended the isolate, and the wait with it.
      // The foreground has held the session since: what its drives left
      // stored is not what that wait was named for.
      final relay = FakeNostrRelayService()
        ..nextDrive = driveOutcome(
          retryAfterMs: BigInt.from(const Duration(hours: 1).inMilliseconds),
        );
      final harness = await holdingService(relay: relay);
      expect(relay.drives, [false], reason: 'premise: it drove, and was told');
      await _stampForeground();
      await _askBack(harness);
      expect(registry.released, ['service']);

      // The pause: the stamp cleared, the service told.
      makeDue(harness);
      await BackgroundLocationManager.markForegroundActive(active: false);
      await harness.signal(kForegroundPausedSignal);

      expect(registry.opened, ['service', 'service']);
      expect(relay.drives, [false, false]);
    });

    test('the line it logs for it names nothing', () async {
      final harness = await holdingService();
      await _stampForeground();
      final log = LogCapture.install();

      await _askBack(harness);

      log
        ..assertContains('session given back')
        ..assertNoNeedles([
          for (final circle in registry.circles) ...[
            hexOf(circle.circle.mlsGroupId),
            hexOf(circle.circle.nostrGroupId),
            circle.circle.displayName,
            ...circle.circle.relays,
          ],
          kHarnessPubkeyHex,
          'test-data-dir',
        ]);
    });

    test('while the foreground stays in front none of the three openers '
        'takes it back', () async {
      final harness = await holdingService();
      await _stampForeground();
      await _askBack(harness);

      // The watchdog, the cycle a signal starts, and the bring-up a restart
      // runs.
      makeDue(harness);
      await harness.tick(DateTime.now());
      await harness.signal(kForegroundPausedSignal);
      await harness.handler.startWithoutBridgeForTest(
        identityManager: FakeIdentityManager(pubkey: kHarnessPubkeyHex),
        dataDir: 'test-data-dir',
      );

      expect(
        registry.opened,
        ['service'],
        reason:
            'an opener that ran while the stamp is fresh would take the '
            'session from under the UI that was just given it',
      );
      expect(harness.handler.circleManagerForTest, isNull);
    });
  });

  group('a request is honoured only for a foreground in front', () {
    /// The service's next due burst goes out on the session it opened first.
    Future<void> expectPublishesOn(BackgroundTaskHarness harness) async {
      makeDue(harness);
      await harness.tick(DateTime.now());
      expect(registry.opened, [
        'service',
      ], reason: 'it publishes on with the session it kept');
      expect(harness.relay.publishedLocations, hasLength(4));
    }

    test('a cleared stamp — the app is paused — keeps the session', () async {
      // A KeyPackage tick in a backgrounded UI must not take the session from
      // the service that owns publishing.
      final harness = await holdingService();

      await _askBack(harness);

      expect(registry.released, isEmpty);
      expect(registry.holder, 'service');
      await expectPublishesOn(harness);
    });

    test('a stale stamp — a foreground that died — keeps it', () async {
      final harness = await holdingService();
      final prefs = await SharedPreferences.getInstance();
      await prefs.setInt(
        kForegroundActiveAtMsKey,
        DateTime.now()
            .subtract(
              kBackgroundRepeatInterval * 2 + const Duration(seconds: 1),
            )
            .millisecondsSinceEpoch,
      );

      await _askBack(harness);

      expect(registry.released, isEmpty);
      expect(registry.holder, 'service');
      await expectPublishesOn(harness);
    });

    test('a stamp from the future — the clock stepped back — keeps '
        'it', () async {
      final harness = await holdingService();
      final prefs = await SharedPreferences.getInstance();
      await prefs.setInt(
        kForegroundActiveAtMsKey,
        DateTime.now().add(const Duration(hours: 1)).millisecondsSinceEpoch,
      );

      await _askBack(harness);

      expect(registry.released, isEmpty);
      expect(registry.holder, 'service');
      await expectPublishesOn(harness);
    });

    test('a stamp never written keeps it: the request follows an awaited '
        'stamp, so its absence is no foreground at all', () async {
      // The cycle's own gate reads a missing stamp the other way (a foreground
      // may be about to write it) and holds off. Giving the session away is
      // the destructive direction, so it takes the strict reading.
      final harness = await holdingService();
      final prefs = await SharedPreferences.getInstance();
      await prefs.remove(kForegroundActiveAtMsKey);

      await _askBack(harness);

      expect(registry.released, isEmpty);
      expect(registry.holder, 'service');
    });
  });

  group('nothing in flight is cut off for it', () {
    test('a request that lands mid-publish waits for that publish, and the '
        'burst seals nothing after it', () async {
      final harness = await holdingService();
      final publishing = Completer<void>();
      final inPublish = Completer<void>();
      harness.relay.onPublish = (_) {
        if (!inPublish.isCompleted) inPublish.complete();
        return publishing.future;
      };
      late int publishedAtRelease;
      late bool cycleRunningAtRelease;
      registry.onRelease = (_) {
        publishedAtRelease = harness.relay.publishedLocations.length;
        cycleRunningAtRelease = harness.handler.inFlightPublishForTest != null;
      };

      makeDue(harness);
      final cycle = harness.deliverFix(freshFix());
      await inPublish.future;
      await _stampForeground();
      harness.handler.onReceiveData(kForegroundResumedSignal);
      await pumpEventQueue();

      expect(
        registry.released,
        isEmpty,
        reason: 'the manager was disposed under a send in flight',
      );

      publishing.complete();
      await cycle;
      await harness.handler.handingBackForTest;

      expect(registry.released, ['service']);
      expect(
        publishedAtRelease,
        3,
        reason:
            'the publish in flight completed, and the circle after it was '
            'left to the foreground that now owns publishing',
      );
      expect(cycleRunningAtRelease, isFalse);
      expect(registry.managers.single.sealCalls, hasLength(3));
    });

    test('a request that lands during a commit or Welcome drive waits for '
        'the drive, however long it takes', () async {
      final harness = await holdingService();
      harness.relay.driveGate = Completer<void>();
      final drivesBefore = harness.relay.drives.length;
      // No bound may end this wait: Rule 13.
      harness.handler.teardownDrainBudget = const Duration(days: 1);

      makeDue(harness);
      final cycle = harness.deliverFix(freshFix());
      await pumpEventQueue();
      expect(
        harness.relay.drives,
        hasLength(drivesBefore + 1),
        reason: 'premise: the cycle is inside its stored-record drive',
      );
      await _stampForeground();
      final ended = harness.relay.sendsEnded;
      harness.handler.onReceiveData(kForegroundResumedSignal);
      expect(
        harness.relay.sendsEnded,
        ended + 1,
        reason:
            'the drive holding the session sends nothing more, and at '
            'once: the foreground makes the rest',
      );
      await pumpEventQueue();

      expect(registry.released, isEmpty);

      // What the core answers a drive the resume cut short.
      harness.relay.nextDrive = driveOutcome(cutShort: true);
      harness.relay.driveGate!.complete();
      await cycle;
      await harness.handler.handingBackForTest;

      expect(registry.released, ['service']);
      expect(
        registry.managers.single.sealCalls,
        hasLength(2),
        reason: 'the foreground owns publishing: the burst seals nothing',
      );
    });

    test('a drive still in flight with no cycle running is waited out, '
        'unbounded', () async {
      // What `onDestroy` reads after its bounded drain: an ingest or a
      // leave's carry-on that outlived the cycle it started in.
      final relay = _DriveReadCountingRelay();
      final harness = await holdingService(relay: relay);
      final drive = Completer<void>();
      relay.inFlightNonLocationDrives = drive.future;
      harness.handler.teardownDrainBudget = Duration.zero;
      await _stampForeground();
      relay.driveReads = 0;

      harness.handler.onReceiveData(kForegroundResumedSignal);
      await pumpEventQueue();

      expect(
        registry.released,
        isEmpty,
        reason: "the cycle's bound must not be what ends a commit's wait",
      );
      expect(relay.driveReads, 1, reason: 'waited on, not polled');

      // As the real registry: null once every drive has ended.
      harness.relay.inFlightNonLocationDrives = null;
      drive.complete();
      await harness.handler.handingBackForTest;

      expect(registry.released, ['service']);
    });

    test('a drive that fails still ends the wait', () async {
      final harness = await holdingService();
      final drive = Completer<void>();
      harness.relay.inFlightNonLocationDrives = drive.future;
      await _stampForeground();

      harness.handler.onReceiveData(kForegroundResumedSignal);
      await pumpEventQueue();
      harness.relay.inFlightNonLocationDrives = null;
      drive.completeError(StateError('drive failed'));
      await harness.handler.handingBackForTest;

      expect(registry.released, ['service']);
    });

    test('a cycle that outlasts the drain bound keeps the manager it is '
        'using; a later request finds it done', () async {
      final harness = await holdingService();
      final publishing = Completer<void>();
      final inPublish = Completer<void>();
      harness.relay.onPublish = (_) {
        if (!inPublish.isCompleted) inPublish.complete();
        return publishing.future;
      };
      harness.handler.teardownDrainBudget = Duration.zero;

      makeDue(harness);
      final cycle = harness.deliverFix(freshFix());
      await inPublish.future;
      await _stampForeground();
      await _askBack(harness);

      expect(
        registry.released,
        isEmpty,
        reason:
            'a hand-back that gave up on the cycle disposed the manager '
            'the cycle is still sending with',
      );
      expect(harness.handler.circleManagerForTest, isNotNull);

      publishing.complete();
      await cycle;
      expect(registry.released, isEmpty, reason: 'it had already given up');

      await _askBack(harness);
      expect(registry.released, ['service']);
    });
  });

  group('a pause that lands while it is finishing', () {
    test('keeps the session with the service that owns publishing again, '
        'and that service publishes on', () async {
      final harness = await holdingService();
      final publishing = Completer<void>();
      final inPublish = Completer<void>();
      harness.relay.onPublish = (_) {
        if (!inPublish.isCompleted) inPublish.complete();
        return publishing.future;
      };

      makeDue(harness);
      final cycle = harness.deliverFix(freshFix());
      await inPublish.future;
      await _stampForeground();
      harness.handler.onReceiveData(kForegroundResumedSignal);
      await pumpEventQueue();
      // The pause: its stamp, then its signal — which finds a cycle running.
      await BackgroundLocationManager.markForegroundActive(active: false);
      harness.handler.onReceiveData(kForegroundPausedSignal);

      publishing.complete();
      await cycle;
      await harness.handler.handingBackForTest;

      expect(
        registry.released,
        isEmpty,
        reason:
            'disposing now would leave the owning service without a '
            'session until its next watchdog tick',
      );

      expect(
        harness.relay.publishedLocations,
        hasLength(4),
        reason: 'the burst went on: the service owns publishing again',
      );

      harness.relay.onPublish = null;
      makeDue(harness);
      await harness.tick(DateTime.now());

      expect(registry.opened, ['service'], reason: 'it never let go');
      expect(harness.relay.publishedLocations, hasLength(6));
    });

    test('a cycle the pause started under the hand-back is not disposed '
        'under', () async {
      final harness = await holdingService();
      await _stampForeground();
      var cycleRunningAtRelease = false;
      registry.onRelease = (_) {
        cycleRunningAtRelease = harness.handler.inFlightPublishForTest != null;
      };

      // The request, and in the same turn a signal that starts a cycle: the
      // hand-back's read of the stamp is still in flight when it starts.
      harness.handler
        ..onReceiveData(kForegroundResumedSignal)
        ..onReceiveData(kForegroundPausedSignal);
      expect(
        harness.handler.inFlightPublishForTest,
        isNotNull,
        reason: 'premise: a cycle started behind the request',
      );
      await harness.handler.handingBackForTest;

      expect(registry.released, ['service'], reason: 'the stamp is fresh');
      expect(cycleRunningAtRelease, isFalse);
    });
  });

  group('a request is harmless when there is nothing to give', () {
    test('two requests are one hand-back', () async {
      final harness = await holdingService();
      await _stampForeground();

      harness.handler.onReceiveData(kForegroundResumedSignal);
      final first = harness.handler.handingBackForTest;
      harness.handler.onReceiveData(kForegroundResumedSignal);

      expect(first, isNotNull);
      expect(harness.handler.handingBackForTest, same(first));
      await first;
      expect(registry.released, ['service']);
    });

    test('a request to a service that holds no session does nothing', () async {
      final harness = await holdingService();
      await _stampForeground();
      await _askBack(harness);
      final log = LogCapture.install();

      await _askBack(harness);

      expect(registry.released, ['service']);
      expect(registry.opened, ['service']);
      expect(
        log.joined,
        isNot(contains('session given back')),
        reason: 'nothing was given back the second time',
      );
    });

    test('a stop during a hand-back owns the teardown: the session is '
        'released once, by it', () async {
      // The service "killed" mid-yield. Both isolates share the process, so
      // what ends a service the UI can still wait on is its stop.
      final harness = await holdingService();
      final publishing = Completer<void>();
      final inPublish = Completer<void>();
      harness.relay.onPublish = (_) {
        if (!inPublish.isCompleted) inPublish.complete();
        return publishing.future;
      };
      final log = LogCapture.install();

      makeDue(harness);
      final cycle = harness.deliverFix(freshFix());
      await inPublish.future;
      await _stampForeground();
      harness.handler.onReceiveData(kForegroundResumedSignal);
      await pumpEventQueue();
      final teardown = harness.handler.onDestroy(DateTime.now(), false);
      publishing.complete();
      await cycle;
      await teardown;
      await harness.handler.handingBackForTest;

      expect(registry.released, ['service'], reason: 'exactly one release');
      expect(
        log.joined,
        isNot(contains('session given back')),
        reason:
            'the teardown released it, behind its own latches and its own '
            'pool shutdown: a hand-back that got there first would have '
            'disposed under a stop that believes it still owns the manager',
      );
    });
  });

  group('one session at a time, across both isolates', () {
    test('the UI opens while the service holds: the service is asked, gives '
        'the session back and is never stopped; after the pause it opens '
        'again and publishes', () async {
      final harness = await holdingService();
      final ui = _Ui(registry, harness);

      expect(await ui.open(), isTrue);

      expect(ui.outcomes, [HandoverOutcome.released]);
      expect(ui.stops, 0, reason: 'the stop is the fallback, not the ask');
      expect(ui.restarts, 0);
      expect(ui.waits, [sessionYieldTimeout]);
      expect(registry.opened, ['service', 'ui']);
      expect(registry.refused, ['ui'], reason: "the one failed open, the UI's");
      expect(registry.holder, 'ui');

      // Still in front: the service's cycles leave the session alone.
      await harness.tick(DateTime.now());
      await harness.signal(kForegroundPausedSignal);
      expect(registry.holder, 'ui');
      expect(registry.refused, ['ui']);

      await ui.pause();

      expect(registry.opened, ['service', 'ui', 'service']);
      expect(registry.released, ['service', 'ui']);
      expect(registry.refused, ['ui'], reason: 'no open ever met a held slot');
      expect(
        harness.relay.publishedLocations,
        hasLength(4),
        reason: 'the service publishes again with no user action',
      );
      expect(harness.relay.latched, isFalse);
    });

    test('a service that does not give it back within the bound is stopped, '
        'as before, and the session still has one holder', () async {
      final harness = await holdingService();
      final ui = _Ui(registry, harness);
      final publishing = Completer<void>();
      final inPublish = Completer<void>();
      harness.relay.onPublish = (_) {
        if (!inPublish.isCompleted) inPublish.complete();
        return publishing.future;
      };
      makeDue(harness);
      final cycle = harness.deliverFix(freshFix());
      await inPublish.future;

      final opening = ui.open();
      await pumpEventQueue();
      expect(registry.waitedOn, isTrue, reason: 'premise: the UI is waiting');
      expect(ui.stops, 0);

      // The yield bound passes with the cycle still sending.
      registry.boundPasses();
      await pumpEventQueue();
      expect(ui.stops, 1, reason: 'the fallback');
      expect(registry.holder, 'service', reason: 'the drain is still running');

      publishing.complete();
      await cycle;

      expect(await opening, isTrue);
      expect(ui.outcomes, [HandoverOutcome.released]);
      expect(ui.waits, [sessionYieldTimeout, handoverTimeout]);
      expect(ui.restarts, 1, reason: "the user's setting is unchanged");
      expect(registry.released, ['service'], reason: 'released once');
      expect(registry.holder, 'ui');
      await harness.handler.handingBackForTest;
    });

    test('a request no service receives falls back to the stop', () async {
      final harness = await holdingService();
      final ui = _Ui(registry, harness);
      serviceReachable = false;

      final opening = ui.open();
      await pumpEventQueue();
      expect(registry.holder, 'service', reason: 'nothing heard the request');
      registry.boundPasses();

      expect(await opening, isTrue);
      expect(ui.stops, 1);
      expect(ui.waits, [sessionYieldTimeout, handoverTimeout]);
      expect(registry.holder, 'ui');
    });

    test('an open in a UI that is not in front asks for nothing', () async {
      final harness = await holdingService();
      final ui = _Ui(registry, harness)..inFront = false;

      expect(await ui.open(), isFalse);

      expect(ui.outcomes, [HandoverOutcome.backgrounded]);
      expect(registry.holder, 'service');
      expect(ui.waits, isEmpty);
      expect(
        await BackgroundLocationManager.isForegroundActive(),
        isFalse,
        reason: 'no stamp was written for it',
      );
    });

    test('on iOS nothing is stamped, signalled or waited for before the '
        'stop', () async {
      final harness = await holdingService();
      final ui = _Ui(registry, harness, isAndroid: false);
      final sent = <Object?>[];
      messenger.setMockMethodCallHandler(taskChannel, (call) async {
        sent.add(call.method);
        return null;
      });

      expect(await ui.open(), isTrue);

      expect(sent, isEmpty, reason: 'no request left the UI');
      expect(
        await BackgroundLocationManager.isForegroundActive(),
        isFalse,
        reason: 'no stamp was written',
      );
      expect(ui.waits, [handoverTimeout], reason: "the stop's wait alone");
      expect(ui.stops, 1);
    });
  });

  group('a pause prompts the service once the session it released is '
      'free', () {
    // The release drops this isolate's handle, and frees nothing while a
    // call already sent on it is running. A prompt sent at the release found
    // the guard held, declined (this isolate is alive) and left the first
    // background cycle to the watchdog.
    test('a read in flight holds the prompt back; its end prompts a cycle '
        'that opens and publishes, with no reclaim', () async {
      final harness = await BackgroundTaskHarness.start(injectManager: false);
      final ui = _Ui(registry, harness)..manager = registry.open('ui');
      await _stampForeground();
      var forceReleases = 0;
      harness.handler
        ..overrideOpenCircleManager = (() async => registry.open('service'))
        ..overrideIsSessionLive = (({required String dataDir}) async =>
            registry.live)
        ..overrideForceReleaseLiveSession = () async {
          forceReleases++;
          return ForceReleaseOutcomeFfi.drained;
        };
      harness.location.historicalFix = freshFix();
      messenger.setMockMethodCallHandler(taskChannel, (call) async {
        if (call.method == 'sendData') {
          harness.handler.onReceiveData(call.arguments as Object);
        }
        return null;
      });
      final bounds = <Duration>[];
      final circleService = NostrCircleService(
        relayService: FakeNostrRelayService(),
        dataDirectoryProvider: const _DataDir(),
        waitForRelease: (_, bound) {
          bounds.add(bound);
          return registry.waitForRelease();
        },
      );

      // The roster read the pause found running.
      registry.callsInFlight = 1;
      await MapShell.handOffMlsSession(
        engineStop: Future.value(LiveSyncStopOutcome.stopped),
        ownershipWrites: [
          () => BackgroundLocationManager.markForegroundActive(active: false),
        ],
        releaseSession: () {
          ui.manager?.dispose();
          ui.manager = null;
          return true;
        },
        announce: ({required handedOff}) {},
        untilReleased: () => MapShell.untilHandoffReleased(circleService),
        prompt: () =>
            BackgroundLocationManager.signalTask(kForegroundPausedSignal),
        superseded: () => false,
      );
      await pumpEventQueue();

      expect(registry.holder, 'ui', reason: 'premise: the read holds it');
      expect(
        harness.handler.inFlightPublishForTest,
        isNull,
        reason: 'a cycle prompted now meets a held guard',
      );
      final prefs = await SharedPreferences.getInstance();
      expect(prefs.getInt(kBackgroundSessionReclaimAtMsKey), isNull);

      registry.endCall();
      await pumpEventQueue();
      await harness.handler.inFlightPublishForTest;

      expect(registry.opened, ['ui', 'service']);
      expect(registry.refused, isEmpty, reason: 'no open met a held slot');
      expect(registry.holder, 'service');
      expect(
        harness.relay.publishedLocations,
        hasLength(2),
        reason: 'the prompted cycle published, with no watchdog tick',
      );
      expect(harness.location.streamListeners, 1);
      expect(
        prefs.getInt(kBackgroundSessionReclaimAtMsKey),
        isNull,
        reason: 'no reclaim was attempted',
      );
      expect(forceReleases, 0);
      expect(bounds, [kHandoffReleaseWait]);
    });

    // The B1 lane tells a prompt that came too early by these lines
    // (`run-b1-fgs-publish.sh` step 2b), so their text is pinned.
    test('a prompt that meets the session held ends on the lines the lane '
        'reads', () async {
      final harness = await BackgroundTaskHarness.start(injectManager: false);
      final ui = _Ui(registry, harness)..manager = registry.open('ui');
      await _stampForeground();
      harness.handler
        ..overrideOpenCircleManager = (() async => registry.open('service'))
        ..overrideIsSessionLive = (({required String dataDir}) async =>
            registry.live);
      harness.location.historicalFix = freshFix();
      registry.callsInFlight = 1;
      ui.manager?.dispose();
      ui.manager = null;
      await BackgroundLocationManager.markForegroundActive(active: false);
      final log = LogCapture.install();

      harness.handler.onReceiveData(kForegroundPausedSignal);
      await pumpEventQueue();
      await harness.handler.inFlightPublishForTest;

      final lines = log.lines.whereType<String>().toList();
      final trigger = lines.indexOf(
        '[BackgroundTask] cycle trigger=paused-signal',
      );
      expect(trigger, isNonNegative);
      expect(
        lines
            .skip(trigger)
            .where((l) => l.startsWith('[BackgroundTask] reclaim: declined')),
        hasLength(1),
      );
      expect(lines, isNot(contains('[BackgroundTask] session acquired')));
      expect(registry.holder, 'ui');
    });
  });
}
