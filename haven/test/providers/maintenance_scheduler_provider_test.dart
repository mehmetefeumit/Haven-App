import 'dart:async';
import 'dart:typed_data';

import 'package:fake_async/fake_async.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:haven/src/constants/profile_refresh_tiers.dart';
import 'package:haven/src/providers/background_location_provider.dart';
import 'package:haven/src/providers/circles_provider.dart';
import 'package:haven/src/providers/identity_provider.dart';
import 'package:haven/src/providers/key_package_provider.dart';
import 'package:haven/src/providers/location_provider.dart';
import 'package:haven/src/providers/maintenance_scheduler_provider.dart';
import 'package:haven/src/providers/own_reachability_provider.dart';
import 'package:haven/src/providers/service_providers.dart';
import 'package:haven/src/providers/sharing_health_provider.dart'
    show repairSelectedCircleEpoch;
import 'package:haven/src/rust/api.dart';
import 'package:haven/src/services/background_location_manager.dart';
import 'package:haven/src/services/background_sends_gate.dart';
import 'package:haven/src/services/circle_service.dart'
    show
        EpochRepairResult,
        EpochRepairScheduled,
        EpochRepairSkipped,
        LocationEventKind,
        LocationEventResult;
import 'package:haven/src/services/clock_skew_detector.dart' show ClockedSend;
import 'package:haven/src/services/identity_service.dart';
import 'package:haven/src/services/leaver_backstop.dart';
import 'package:haven/src/services/maintenance_service.dart';
import 'package:haven/src/services/nostr_relay_service.dart'
    show classifyKeyPackageMaintenance;
import 'package:haven/src/services/pending_leave_service.dart'
    show kPendingLeaveKey;
import 'package:haven/src/services/relay_service.dart';
import 'package:shared_preferences/shared_preferences.dart';

import '../helpers/log_capture.dart';
import '../mocks/background_task_fakes.dart' show FakeLocationSharingService;
import '../mocks/mock_circle_service.dart';
import '../mocks/mock_profile_service.dart';
import '../mocks/mock_relay_service.dart';

final _permitted = BackgroundSendsFfi(permitted: true, epoch: BigInt.from(5));

/// A burst's read of what it may send.
Future<BackgroundSendsFfi?> _burstSends() async => _permitted;

/// A fake circle-manager FFI handle (never actually invoked).
class _FakeCircleManager implements CircleManagerFfi {
  @override
  dynamic noSuchMethod(Invocation invocation) =>
      throw UnimplementedError('unexpected: ${invocation.memberName}');
}

/// A [MaintenanceService] whose task methods are recorded + controllable, so
/// the scheduler can be driven deterministically without the FFI bridge.
///
/// NOTE: this override bypasses the relay-list task's secret entirely, so the
/// scrub logic is NOT exercised here — that is covered by
/// `maintenance_service_test.dart`. These tests prove scheduling behavior only.
class _FakeMaintenanceService extends MaintenanceService {
  _FakeMaintenanceService()
    : super(
        relayService: MockRelayService(),
        circleManagerFactory: () async => _FakeCircleManager(),
        identitySecretBytes: () async => const <int>[],
      );

  int kpCalls = 0;

  /// The foreground claim each KeyPackage tick carried, in call order.
  final List<bool> kpClaims = [];
  int relayListCalls = 0;
  int healthCalls = 0;

  /// True while a GATED task call is blocked mid-flight. In the burst-fold
  /// tests that window is precisely the window a burst is open — the fold runs
  /// inside the burst, between its engine re-anchor and its pause — so it is
  /// what lets a test assert on the INTERLEAVING rather than on a total that
  /// could be zero for some unrelated reason.
  bool foldInFlight = false;

  /// Health calls that landed while [foldInFlight] was true.
  int healthCallsDuringFold = 0;

  /// When set, the KP task blocks on this until completed (overlap tests).
  Completer<void>? kpGate;

  /// When set, the Nth KeyPackage call blocks on the completer this returns
  /// (per-call gating for the cross-generation overlap test). Takes precedence
  /// over [kpGate]. The index is 0-based over KeyPackage calls.
  Completer<void>? Function(int callIndex)? kpGateFor;

  /// When set, the relay-list task blocks on this until completed.
  Completer<void>? relayListGate;

  /// When true, the KP task throws (fail-soft tests).
  bool throwOnKp = false;

  /// What the KP task reports. Defaults to a confirmed-healthy tick; set it to
  /// a [KeyPackageMaintenanceFailed] to drive the retry ladder.
  KeyPackageMaintenanceOutcome kpOutcome = const KeyPackageMaintenanceHealthy(
    canonicalOnRelays: 1,
    respondersProbed: 1,
  );

  /// What the Nth KeyPackage call reports in place of [kpOutcome], if any.
  KeyPackageMaintenanceOutcome? Function(int callIndex)? kpAnswerFor;

  @override
  Future<KeyPackageMaintenanceOutcome> maintainKeyPackage({
    required bool foreground,
  }) async {
    kpClaims.add(foreground);
    final callIndex = kpCalls;
    kpCalls++;
    if (throwOnKp) throw StateError('kp boom');
    final gate = kpGateFor?.call(callIndex) ?? kpGate;
    if (gate != null) await _gated(gate);
    return kpAnswerFor?.call(callIndex) ?? kpOutcome;
  }

  /// What the relay-list task reports. Defaults to both lists confirmed on
  /// an own relay; set it to drive the relay-list retry ladder.
  RelayListMaintenanceResult relayListOutcome = relayListsCurrent;

  /// The foreground claim each relay-list tick carried, in call order.
  final List<bool> relayListClaims = [];

  /// What the background read each relay-list tick was handed answered;
  /// `null` for one handed none (the timer's) and for a refused read.
  final List<BackgroundSendsFfi?> relayListSends = [];

  @override
  Future<RelayListMaintenanceResult> maintainRelayList({
    required bool Function() inFront,
    BackgroundSendsRead? background,
  }) async {
    relayListCalls++;
    relayListClaims.add(inFront());
    relayListSends.add(await background?.call());
    if (relayListGate != null) await _gated(relayListGate!);
    return relayListOutcome;
  }

  /// The foreground claim each health tick carried, in call order.
  final List<bool> healthClaims = [];

  /// When set, the health probe answers only once it completes.
  Completer<void>? healthGate;

  @override
  Future<SubscriptionHealthResult> maintainSubscriptionHealth({
    required bool foreground,
  }) async {
    healthCalls++;
    healthClaims.add(foreground);
    if (foldInFlight) healthCallsDuringFold++;
    await healthGate?.future;
    return const SubscriptionHealthResult.empty();
  }

  /// The foreground word each drive of the stored records carried.
  final List<bool> driveClaims = [];

  /// When set, a drive answers only once it completes.
  Completer<void>? driveGate;

  /// What a drive made in front answers.
  OwedDrive drive = const OwedDrive();

  @override
  Future<OwedDrive?> driveOwed({required bool Function() inFront}) async {
    final foreground = inFront();
    driveClaims.add(foreground);
    await driveGate?.future;
    return foreground ? drive : null;
  }

  /// What each leave carry-on's lifecycle read said as it began, in call
  /// order; `null` for a carry-on handed none (a burst's).
  final List<bool?> leaveReads = [];

  /// What the background read each burst's carry-on was handed answered.
  final List<BackgroundSendsFfi?> leaveSends = [];

  /// The `nostr_group_id`s each leave carry-on answers as left.
  List<LeftCircle> leftByCarryOn = const [];

  /// What each leave carry-on answers about a leave still standing.
  LeaveCarryOn standingByCarryOn = LeaveCarryOn.none;

  /// Whether each leave carry-on asked past the waits, in call order.
  final List<bool> pastWaitsAsks = [];

  /// When set, each leave carry-on parks on it.
  Completer<void>? carryOnGate;

  /// When set, each leave carry-on throws it.
  Error? carryOnThrows;

  @override
  Future<LeaveCarryOn> carryOnLeaves({
    bool Function()? inFront,
    BackgroundSendsRead? background,
    bool pastWaits = false,
  }) async {
    leaveReads.add(inFront?.call());
    if (background != null) leaveSends.add(await background());
    pastWaitsAsks.add(pastWaits);
    await carryOnGate?.future;
    final boom = carryOnThrows;
    if (boom != null) throw boom;
    return LeaveCarryOn(
      left: leftByCarryOn,
      namedWait: standingByCarryOn.namedWait,
      unnamedStanding: standingByCarryOn.unnamedStanding,
    );
  }

  /// Awaits [gate] with [foldInFlight] raised for exactly that window.
  Future<void> _gated(Completer<void> gate) async {
    foldInFlight = true;
    try {
      await gate.future;
    } finally {
      foldInFlight = false;
    }
  }
}

/// A [BackgroundSharingNotifier] pinned to a value, with no platform reads.
///
/// The real one loads from `SharedPreferences` on construction and holds the
/// iOS session bridges; none of that has anything to say about scheduling.
class _FixedBackgroundSharingNotifier extends BackgroundSharingNotifier {
  _FixedBackgroundSharingNotifier({required bool enabled})
    : super(
        endBackgroundSends: () {},
        ensurePermissions: () async => const EnsurePermissionsGranted(),
        isAndroid: false,
        isIOS: false,
      ) {
    state = enabled;
  }

  /// The persisted consent, settable the way the notifier's async load sets
  /// it when it resolves after a pause already read the constructor's `false`
  /// (the R1 race).
  bool get persistedConsent => state;
  set persistedConsent(bool value) => state = value;
}

/// A maintenance service whose health task throws (fail-soft health test).
class _ThrowingHealthService extends _FakeMaintenanceService {
  @override
  Future<SubscriptionHealthResult> maintainSubscriptionHealth({
    required bool foreground,
  }) async {
    healthCalls++;
    throw StateError('health boom');
  }
}

/// Identity used by the profile anti-entropy tick's roster union.
final _testIdentity = Identity(
  pubkeyHex: 'dddd1234dddd1234dddd1234dddd1234dddd1234dddd1234dddd1234dddd1234',
  npub: 'npub1test',
  createdAt: DateTime(2024),
);

/// Builds a container overriding the maintenance service (with [fake]) AND the
/// login-publish provider (so the first KeyPackage tick's causal handoff does
/// not try to build the real publisher). [loginPublish] defaults to an
/// immediately-resolved success.
///
/// [isIOS] and [backgroundSharing] are the pair the scheduler consults to
/// decide whether a backgrounded process is still RECEIVING (both true = the
/// iOS keep-alive branch of `MapShell._onPaused`). Both are overridden on
/// every container so no test reaches the real `SharedPreferences`-backed
/// notifier or the host runner's platform.
ProviderContainer _containerWith(
  _FakeMaintenanceService fake, {
  Future<KeyPackageMaintenanceOutcome>? loginPublish,
  MockProfileService? profileService,
  bool isIOS = false,
  bool backgroundSharing = false,
  DateTime Function()? clock,
  FakeLocationSharingService? sharing,
  MockCircleService? circleService,
  List<Override> extra = const [],
}) {
  return ProviderContainer(
    overrides: [
      ...extra,
      maintenanceServiceProvider.overrideWithValue(fake),
      if (sharing != null)
        locationSharingServiceProvider.overrideWithValue(sharing),
      if (clock != null) maintenanceClockProvider.overrideWithValue(clock),
      isIOSProvider.overrideWithValue(isIOS),
      backgroundSharingProvider.overrideWith(
        (_) => _FixedBackgroundSharingNotifier(enabled: backgroundSharing),
      ),
      keyPackagePublisherProvider.overrideWith(
        (ref) =>
            loginPublish ??
            Future.value(
              const KeyPackageMaintenanceHealthy(
                canonicalOnRelays: 1,
                respondersProbed: 1,
              ),
            ),
      ),
      // The profile anti-entropy tick resolves the roster union through the
      // circle + identity providers. Without these the tick would reach the
      // real keyring/FFI, so an unrelated scheduling assertion could fail on
      // a secure-storage error that has nothing to do with scheduling.
      profileServiceProvider.overrideWithValue(
        profileService ?? MockProfileService(),
      ),
      circleServiceProvider.overrideWithValue(
        circleService ??
            MockCircleService(circles: [TestCircleFactory.createCircle()]),
      ),
      identityProvider.overrideWith((_) async => _testIdentity),
    ],
  );
}

/// Granularity of [_timeToNextKpTick]'s sampling — every measured gap is
/// accurate to within one of these.
const _tickSamplingStep = Duration(seconds: 1);

/// Steps [async] forward until [fake] records another `KeyPackage` tick, and
/// returns how long that took.
///
/// Measures WHEN the loop actually came back, which is the only externally
/// visible consequence of the scheduler having understood the outcome. Fails
/// the test if no tick arrives inside [deadline].
Duration _timeToNextKpTick(
  FakeAsync async,
  _FakeMaintenanceService fake, {
  Duration deadline = const Duration(minutes: 25),
}) {
  final before = fake.kpCalls;
  var waited = Duration.zero;
  while (waited < deadline) {
    async
      ..elapse(_tickSamplingStep)
      ..flushMicrotasks();
    waited += _tickSamplingStep;
    if (fake.kpCalls > before) return waited;
  }
  fail('no KeyPackage tick arrived within $deadline');
}

/// Steps [async] forward until [fake] records another relay-list tick, and
/// returns how long that took — [_timeToNextKpTick] for the relay-list task.
Duration _timeToNextRelayListTick(
  FakeAsync async,
  _FakeMaintenanceService fake, {
  Duration deadline = const Duration(minutes: 45),
}) {
  final before = fake.relayListCalls;
  var waited = Duration.zero;
  while (waited < deadline) {
    async
      ..elapse(_tickSamplingStep)
      ..flushMicrotasks();
    waited += _tickSamplingStep;
    if (fake.relayListCalls > before) return waited;
  }
  fail('no relay-list tick arrived within $deadline');
}

RelayListMaintenanceResult _bothLists(RelayListCategoryResult c) =>
    RelayListMaintenanceResult(inbox: c, keyPackage: c);

/// Matches a duration inside the scheduler's documented ±25 % jitter envelope
/// around [nominal], allowing one sampling step of slack on each side.
Matcher _withinJitterOf(Duration nominal) => allOf(
  greaterThanOrEqualTo(nominal * 0.75 - _tickSamplingStep),
  lessThanOrEqualTo(nominal * 1.25 + _tickSamplingStep),
);

void main() {
  group('MaintenanceScheduler — fire-on-start', () {
    test('fires each task exactly once after its initial delay', () {
      fakeAsync((async) {
        final fake = _FakeMaintenanceService();
        final container = _containerWith(fake)
          ..read(maintenanceSchedulerProvider.notifier);

        // Nothing fires immediately (all three have an initial settle delay).
        async.flushMicrotasks();
        expect(fake.relayListCalls, 0);
        expect(fake.healthCalls, 0);
        expect(fake.kpCalls, 0);

        // Initial delays: relay-list 1 min, health 90 s, KeyPackage 2 min.
        async.elapse(const Duration(seconds: 90));
        expect(fake.relayListCalls, 1, reason: 'relay-list fires at ~1 min');
        expect(fake.healthCalls, 1, reason: 'health fires at ~90 s');
        expect(fake.kpCalls, 0, reason: 'KeyPackage waits for its 2 min delay');

        // Past all initial delays but before any recurs (10/30/15 min). The
        // KeyPackage tick also awaits the (immediately-resolved) login publish.
        async.elapse(const Duration(minutes: 2));
        expect(fake.relayListCalls, 1);
        expect(fake.healthCalls, 1);
        expect(fake.kpCalls, 1);

        container.dispose();
      });
    });

    test('the tick line states magnitudes, never an exact relay tally', () {
      // The scheduler's only report of a tick interpolates the outcome
      // whole, so the outcome's `toString()` is a log line — Rule 15 forbids
      // an exact count of the account's own relays reaching it.
      final logs = LogCapture.install();
      fakeAsync((async) {
        final fake = _FakeMaintenanceService()
          ..kpOutcome = const KeyPackageMaintenanceHealthy(
            canonicalOnRelays: 7,
            respondersProbed: 7,
            relayErrors: 7,
          );
        final container = _containerWith(fake)
          ..read(maintenanceSchedulerProvider.notifier);

        async.elapse(const Duration(minutes: 4));
        expect(fake.kpCalls, 1);

        container.dispose();
      });

      logs
        ..assertContains('[Maintenance] KeyPackage tick: ')
        ..assertContains('canonical: 5+')
        ..assertContains('responders: 5+')
        ..assertContains('relayErrors: 5+');
      expect(
        logs.joined,
        isNot(contains('7')),
        reason: 'seven responding relays must reach the log as a magnitude',
      );
    });
  });

  group('MaintenanceScheduler — foreground gate', () {
    // The three relay-contacting tasks (KeyPackage 10 min, relay list 30 min,
    // subscription health 15 min) used to keep firing while the app was away,
    // opening relay sockets unrelated to any send — on Android they rode the
    // publish pool, so the periodic connect happened whether or not anything
    // needed publishing. `MapShell` is NOT disposed when the app backgrounds
    // (the main isolate stays alive for background sharing), so widget
    // lifetime is not a foreground proxy.
    //
    // The gate is platform-neutral by construction: it reads the app
    // lifecycle. The tests below that DO name a platform name the iOS
    // background-sharing pair on purpose — that branch used to be the one
    // exception to the gate, and P4 (where the paused process receives by
    // bounded burst) is what removed the job the exception existed for.

    test('a pause costs no relay work at all, not even one armed tick', () {
      fakeAsync((async) {
        final binding = TestWidgetsFlutterBinding.ensureInitialized();
        // Restored even if an expectation below fails: the binding's lifecycle
        // state is process-wide, so a leaked `paused` would silently disarm
        // every later test in this file.
        addTearDown(
          () =>
              binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed),
        );
        final fake = _FakeMaintenanceService();
        final container = _containerWith(fake);
        final notifier = container.read(maintenanceSchedulerProvider.notifier);
        expect(
          notifier.foregroundGatedTimersArmedForTest,
          isTrue,
          reason: 'anti-vacuity: a foreground launch must arm them',
        );

        // Exactly what `MapShell._onPaused` does.
        binding.handleAppLifecycleStateChanged(AppLifecycleState.paused);
        notifier.suspendForBackground();

        // BEFORE any elapse. The arming gate alone only refuses to RE-arm
        // after a tick settles, so without the explicit cancel a pause landing
        // between two ticks still bought one KeyPackage + one relay-list +
        // one health round-trip from the timers already armed — relay sockets
        // opened for a backgrounded device, unrelated to any send.
        expect(
          notifier.foregroundGatedTimersArmedForTest,
          isFalse,
          reason:
              'the pause must cancel the armed timers, not merely decline '
              'to re-arm them after they fire',
        );

        async
          ..elapse(const Duration(hours: 2))
          ..flushMicrotasks();
        expect(
          fake.kpCalls + fake.relayListCalls + fake.healthCalls,
          0,
          reason: 'two hours of being away must cost no relay work at all',
        );

        container.dispose();
      });
    });

    test('a settled tick leaves its timer unarmed while backgrounded', () {
      // The other half of the gate: the pause cancel above covers the timers
      // that were already armed, this covers a tick that was mid-flight when
      // the pause landed and comes back to reschedule itself.
      fakeAsync((async) {
        final binding = TestWidgetsFlutterBinding.ensureInitialized();
        addTearDown(
          () =>
              binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed),
        );
        final fake = _FakeMaintenanceService();
        final container = _containerWith(fake);
        final notifier = container.read(maintenanceSchedulerProvider.notifier);

        binding.handleAppLifecycleStateChanged(AppLifecycleState.paused);
        async
          ..elapse(const Duration(minutes: 3))
          ..flushMicrotasks();
        expect(
          notifier.foregroundGatedTimersArmedForTest,
          isFalse,
          reason:
              'a tick that settles while backgrounded must leave its timer '
              'unarmed — nothing else stops the 10/15/30 min relay probes',
        );

        final callsWhileAway =
            fake.kpCalls + fake.relayListCalls + fake.healthCalls;
        async
          ..elapse(const Duration(hours: 2))
          ..flushMicrotasks();
        expect(
          fake.kpCalls + fake.relayListCalls + fake.healthCalls,
          callsWhileAway,
          reason: 'and nothing may come back on its own afterwards',
        );

        container.dispose();
      });
    });

    test('the health tick is never armed while the engine is paused', () {
      // THE RECEIVE HALF, on the branch that used to be the exception to the
      // whole gate. On iOS with background sharing on, the paused process is a
      // BURST receiver: between publish ticks the engine holds no REQ and no
      // socket, and each burst re-anchors every REQ at its persisted cursor on
      // the way in — every 72-168 s, far more often than a 15 min tick.
      //
      // A health timer surviving here can only take that back. The engine's
      // health tick short-circuits only while `paused` is ALREADY true when it
      // enters, and a burst clears that flag for its whole duration: a tick
      // landing inside one passes the gate, reads the mid-`connect()` pool as
      // dropped, and repairs it through the FOREGROUND re-anchor — standing
      // REQs, an inbox REQ replaying 96 h of gift wraps keyed on this device's
      // own pubkey, and a socket held open until the next burst's pause, at an
      // instant that is not a publish. Between bursts it is a background wake
      // that inspects nothing.
      fakeAsync((async) {
        final binding = TestWidgetsFlutterBinding.ensureInitialized();
        addTearDown(
          () =>
              binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed),
        );
        final fake = _FakeMaintenanceService();
        final container = _containerWith(
          fake,
          isIOS: true,
          backgroundSharing: true,
        );
        final notifier = container.read(maintenanceSchedulerProvider.notifier);
        expect(
          notifier.healthArmedForTest,
          isTrue,
          reason: 'anti-vacuity: a foreground launch must arm health',
        );

        binding.handleAppLifecycleStateChanged(AppLifecycleState.paused);
        notifier.suspendForBackground();
        expect(
          notifier.healthArmedForTest,
          isFalse,
          reason:
              'the pause must cancel the health timer on THIS branch too — '
              'it is the one timer that used to survive it',
        );

        // 15 min nominal, jittered ±25 %, so a surviving loop would show at
        // least 2h / (15min * 1.25) = 6 ticks, and a single armed timer 1.
        async
          ..elapse(const Duration(hours: 2))
          ..flushMicrotasks();
        expect(
          fake.healthCalls,
          0,
          reason:
              'two hours of being away must cost no health tick at all: '
              'the burst is the repair, and it runs every 72-168 s',
        );
        expect(fake.kpCalls, 0);
        expect(fake.relayListCalls, 0);

        container.dispose();
      });
    });

    test('the receive repair comes back on the way in, not while away', () {
      // What the old carve-out was really afraid of: a loop that fires once
      // and then stays dead, because the tick's own `finally` re-arms through
      // the same gate that refused. Foreground-only must not mean gone —
      // `rearmForForeground` brings it back, and nothing else has to.
      fakeAsync((async) {
        final binding = TestWidgetsFlutterBinding.ensureInitialized();
        addTearDown(
          () =>
              binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed),
        );
        final fake = _FakeMaintenanceService();
        final container = _containerWith(
          fake,
          isIOS: true,
          backgroundSharing: true,
        );
        final notifier = container.read(maintenanceSchedulerProvider.notifier);

        binding.handleAppLifecycleStateChanged(AppLifecycleState.paused);
        notifier.suspendForBackground();
        async
          ..elapse(const Duration(hours: 2))
          ..flushMicrotasks();
        expect(fake.healthCalls, 0, reason: 'nothing while away');

        // Exactly what `MapShell._onResumed` does.
        binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
        notifier.rearmForForeground();
        expect(notifier.healthArmedForTest, isTrue);

        // Its NORMAL jittered interval, so at most 18 min 45 s.
        async
          ..elapse(const Duration(minutes: 20))
          ..flushMicrotasks();
        expect(
          fake.healthCalls,
          greaterThanOrEqualTo(1),
          reason:
              'the repair must be running again once there is something '
              'to repair — a foreground session holds standing REQs',
        );

        container.dispose();
      });
    });

    test('a health timer that outlives the pause handler contacts nothing', () {
      // The gate cannot rest on `suspendForBackground` alone: that is a call
      // `MapShell` makes, and a timer armed in the foreground fires whenever
      // it fires — including after the OS pause and before the pause handler
      // has run, on the one branch that keeps this isolate executable. So the
      // tick re-reads the lifecycle before it touches the engine, and a tick
      // that finds itself backgrounded contacts nothing and arms nothing.
      fakeAsync((async) {
        final binding = TestWidgetsFlutterBinding.ensureInitialized();
        addTearDown(
          () =>
              binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed),
        );
        final fake = _FakeMaintenanceService();
        final container = _containerWith(
          fake,
          isIOS: true,
          backgroundSharing: true,
        );
        final notifier = container.read(maintenanceSchedulerProvider.notifier);
        expect(
          notifier.healthArmedForTest,
          isTrue,
          reason: 'anti-vacuity: the timer under test must really be armed',
        );

        // The pause WITHOUT the pause handler: the armed timer is still live.
        binding.handleAppLifecycleStateChanged(AppLifecycleState.paused);

        async
          ..elapse(const Duration(hours: 2))
          ..flushMicrotasks();
        expect(
          fake.healthCalls,
          0,
          reason:
              'a tick that fires while the app is away must not reach the '
              'engine, whatever armed it',
        );
        expect(
          notifier.healthArmedForTest,
          isFalse,
          reason: 'and it must not put itself back — the resume owns that',
        );

        container.dispose();
      });
    });

    test('a mid-pause consent flip to on arms nothing at all', () {
      // R1: a pause that raced the background-sharing notifier's async load
      // read a stale `false`; when the persisted consent resolves `true`, the
      // paused process becomes a background sharer and `MapShell`'s mid-pause
      // consent watcher calls the scheduler on that edge.
      //
      // The right answer there is now NOTHING. The receive path that edge
      // switches on is the burst — which re-anchors on its own way in — so an
      // armed health timer would only reintroduce a background wake that can
      // re-open standing REQs between bursts, on exactly the branch the hole
      // was found on. The publishing tasks stay away for their own reason:
      // neither has a background consumer.
      fakeAsync((async) {
        final binding = TestWidgetsFlutterBinding.ensureInitialized();
        addTearDown(
          () =>
              binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed),
        );
        final fake = _FakeMaintenanceService();
        final container = _containerWith(fake, isIOS: true);
        final notifier = container.read(maintenanceSchedulerProvider.notifier);

        binding.handleAppLifecycleStateChanged(AppLifecycleState.paused);
        notifier.suspendForBackground();
        async
          ..elapse(const Duration(hours: 1))
          ..flushMicrotasks();
        expect(
          fake.healthCalls,
          0,
          reason:
              'anti-vacuity: the stale-false pause must really have left '
              'nothing armed',
        );

        // The persisted consent resolves true, and the watcher calls in.
        (container.read(backgroundSharingProvider.notifier)
                    as _FixedBackgroundSharingNotifier)
                .persistedConsent =
            true;
        notifier.rearmHealthForBackgroundReceive();
        expect(
          notifier.healthArmedForTest,
          isFalse,
          reason:
              'the consent edge must not arm a background health timer: '
              'the burst it switches on is the repair',
        );

        async
          ..elapse(const Duration(hours: 1))
          ..flushMicrotasks();
        expect(fake.healthCalls, 0);
        expect(fake.kpCalls, 0);
        expect(fake.relayListCalls, 0);

        container.dispose();
      });
    });
  });

  group('MaintenanceScheduler — causal handoff', () {
    test('first KeyPackage tick waits for the login publish to settle', () {
      fakeAsync((async) {
        final loginPublish = Completer<KeyPackageMaintenanceOutcome>();
        final fake = _FakeMaintenanceService();
        final container = _containerWith(
          fake,
          loginPublish: loginPublish.future,
        )..read(maintenanceSchedulerProvider.notifier);

        // Past the 2 min KP initial delay but before the 60 s settle timeout
        // (fires at ~3 min): the tick has started but is blocked awaiting the
        // still-pending login publish.
        async.elapse(const Duration(minutes: 2, seconds: 30));
        expect(
          fake.kpCalls,
          0,
          reason: 'KP probe must not run until the login publish settles',
        );

        // Settle the login publish → the tick proceeds to the FFI probe.
        loginPublish.complete(
          const KeyPackageMaintenanceHealthy(
            canonicalOnRelays: 1,
            respondersProbed: 1,
          ),
        );
        async.flushMicrotasks();
        expect(fake.kpCalls, 1);

        container.dispose();
      });
    });

    test('proceeds anyway if the login publish times out', () {
      fakeAsync((async) {
        // A login publish that never completes → the 60 s timeout fires and
        // the tick proceeds regardless (maintenance is the safety net).
        final fake = _FakeMaintenanceService();
        final container = _containerWith(
          fake,
          loginPublish: Completer<KeyPackageMaintenanceOutcome>().future,
        )..read(maintenanceSchedulerProvider.notifier);

        // 2 min initial delay + 60 s timeout cap = ~3 min before the probe.
        async.elapse(const Duration(minutes: 3, seconds: 5));
        expect(fake.kpCalls, 1, reason: 'timeout must not stall maintenance');

        container.dispose();
      });
    });
  });

  group('MaintenanceScheduler — no-overlap', () {
    test('skips a concurrent KeyPackage tick while one is in flight', () async {
      final fake = _FakeMaintenanceService()..kpGate = Completer<void>();
      final container = _containerWith(fake);
      addTearDown(container.dispose);
      final notifier = container.read(maintenanceSchedulerProvider.notifier);

      // Start tick #1. Drain all pending microtasks (the causal-handoff await
      // + the maintainKeyPackage call) so it reaches the gate block.
      final first = notifier.triggerKeyPackageTickForTest();
      await Future<void>.delayed(Duration.zero);
      expect(notifier.keyPackageInFlightForTest, isTrue);
      expect(fake.kpCalls, 1);

      // Tick #2 while #1 is still in flight → skipped by the guard.
      await notifier.triggerKeyPackageTickForTest();
      expect(fake.kpCalls, 1, reason: 'overlapping tick must be skipped');

      // Release #1 and let it settle.
      fake.kpGate!.complete();
      await first;
      expect(notifier.keyPackageInFlightForTest, isFalse);
    });

    test('skips a concurrent relay-list tick while one is in flight', () async {
      final fake = _FakeMaintenanceService()..relayListGate = Completer<void>();
      final container = _containerWith(fake);
      addTearDown(container.dispose);
      final notifier = container.read(maintenanceSchedulerProvider.notifier);

      final first = notifier.triggerRelayListTickForTest();
      await Future<void>.delayed(Duration.zero);
      expect(fake.relayListCalls, 1);

      await notifier.triggerRelayListTickForTest();
      expect(
        fake.relayListCalls,
        1,
        reason: 'overlapping relay-list tick must be skipped',
      );

      fake.relayListGate!.complete();
      await first;
    });
  });

  group('MaintenanceScheduler — subscription health (M8-4)', () {
    test('fires at ~90 s then recurs on its 15 min cadence', () {
      fakeAsync((async) {
        final fake = _FakeMaintenanceService();
        final container = _containerWith(fake)
          ..read(maintenanceSchedulerProvider.notifier);

        async.elapse(const Duration(seconds: 60));
        expect(fake.healthCalls, 0, reason: 'health waits its 90 s delay');

        async.elapse(const Duration(seconds: 45)); // total 105 s
        expect(fake.healthCalls, 1, reason: 'health fires at ~90 s');

        // Next tick after ~15 min (jittered ±25 % → within [11.25, 18.75] min).
        async.elapse(const Duration(minutes: 20));
        expect(
          fake.healthCalls,
          greaterThanOrEqualTo(2),
          reason: 'health self-reschedules on its cadence',
        );

        container.dispose();
      });
    });

    // The tick's GATE and the tick's CLAIM are two reads on purpose. The gate
    // fails open on an unset lifecycle so that a tick is never lost at
    // startup; the claim is what lets the engine treat its session as in
    // front of the user, and that fails closed.
    group('the foreground claim it hands the engine', () {
      final binding = TestWidgetsFlutterBinding.ensureInitialized();

      tearDown(
        () => binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed),
      );

      Future<_FakeMaintenanceService> tickIn(AppLifecycleState? state) async {
        binding.resetInternalState();
        if (state != null) binding.handleAppLifecycleStateChanged(state);
        final fake = _FakeMaintenanceService();
        final container = _containerWith(fake);
        addTearDown(container.dispose);
        await container
            .read(maintenanceSchedulerProvider.notifier)
            .triggerHealthTickForTest();
        return fake;
      }

      test('a resumed app claims the foreground', () async {
        final fake = await tickIn(AppLifecycleState.resumed);
        expect(fake.healthClaims, [true]);
      });

      // Only a relay-list pass that claims the foreground asks the inbox
      // relays for gift wraps (P4), so the claim is the strict read too.
      Future<List<bool>> relayListTickIn(AppLifecycleState? state) async {
        binding.resetInternalState();
        if (state != null) binding.handleAppLifecycleStateChanged(state);
        final fake = _FakeMaintenanceService();
        final container = _containerWith(fake);
        addTearDown(container.dispose);
        await container
            .read(maintenanceSchedulerProvider.notifier)
            .triggerRelayListTickForTest();
        return fake.relayListClaims;
      }

      test('a relay-list tick claims the foreground only when '
          'resumed', () async {
        expect(await relayListTickIn(AppLifecycleState.resumed), [true]);
        expect(await relayListTickIn(AppLifecycleState.paused), [
          false,
        ], reason: 'a timer that fires after the pause is no foreground');
        expect(await relayListTickIn(null), [
          false,
        ], reason: 'an unset lifecycle is no claim');
      });

      test('the owed re-invites are asked for on the tick, with the strict '
          'claim', () async {
        expect((await tickIn(AppLifecycleState.resumed)).driveClaims, [true]);
        expect((await tickIn(null)).driveClaims, [
          false,
        ], reason: 'an unset lifecycle is no claim: the driver asks nothing');
        expect(
          (await tickIn(AppLifecycleState.paused)).driveClaims,
          isEmpty,
          reason: 'a backgrounded app asked for re-invites',
        );
      });

      test('a tick a logout superseded during its probe asks for no '
          're-invite', () async {
        binding
          ..resetInternalState()
          ..handleAppLifecycleStateChanged(AppLifecycleState.resumed);
        final fake = _FakeMaintenanceService()..healthGate = Completer<void>();
        final container = _containerWith(fake);
        addTearDown(container.dispose);
        final tick = container
            .read(maintenanceSchedulerProvider.notifier)
            .triggerHealthTickForTest();
        await pumpEventQueue();
        expect(fake.healthCalls, 1, reason: 'premise: inside the probe');

        // What a logout does to the scheduler: a fresh generation.
        container
          ..invalidate(maintenanceSchedulerProvider)
          ..read(maintenanceSchedulerProvider.notifier);
        fake.healthGate!.complete();
        await tick;

        expect(fake.driveClaims, isEmpty);
      });

      test('a tick a logout superseded during its re-invites drives no '
          'stored record and carries no leave on', () async {
        binding
          ..resetInternalState()
          ..handleAppLifecycleStateChanged(AppLifecycleState.resumed);
        final fake = _FakeMaintenanceService()..driveGate = Completer<void>();
        final container = _containerWith(fake);
        addTearDown(container.dispose);
        final tick = container
            .read(maintenanceSchedulerProvider.notifier)
            .triggerHealthTickForTest();
        await pumpEventQueue();
        expect(fake.driveClaims, [true], reason: 'premise: inside them');

        container
          ..invalidate(maintenanceSchedulerProvider)
          ..read(maintenanceSchedulerProvider.notifier);
        fake.driveGate!.complete();
        await tick;

        expect(
          fake.leaveReads,
          isEmpty,
          reason:
              "the deleted identity's tick carried the next one's leaves "
              'on',
        );
      });

      test('the tick drives the stored records once, in the drive that makes '
          'the re-invites, with the strict claim', () async {
        final fake = await tickIn(AppLifecycleState.resumed);
        expect(fake.driveClaims, [true]);
      });

      test('the circles are read again after the drive, so a removal it made '
          'or a leave it ended reaches the location read', () async {
        binding
          ..resetInternalState()
          ..handleAppLifecycleStateChanged(AppLifecycleState.resumed);
        final circles = MockCircleService(
          circles: [TestCircleFactory.createCircle()],
        );
        final fake = _FakeMaintenanceService();
        final container = _containerWith(fake, circleService: circles);
        addTearDown(container.dispose);
        await container.read(circlesProvider.future);
        final reads = circles.methodCalls
            .where((c) => c == 'getVisibleCircles')
            .length;

        await container
            .read(maintenanceSchedulerProvider.notifier)
            .triggerHealthTickForTest();
        await container.read(circlesProvider.future);

        expect(
          circles.methodCalls.where((c) => c == 'getVisibleCircles').length,
          reads + 1,
        );
      });

      test('every leave is carried on at the tick, the lifecycle read per '
          'circle', () async {
        expect((await tickIn(AppLifecycleState.resumed)).leaveReads, [true]);
        expect((await tickIn(null)).leaveReads, [
          false,
        ], reason: 'an unset lifecycle is no claim');
      });

      test('a circle a leave ended for is forgotten, and its selection '
          'cleared', () async {
        binding
          ..resetInternalState()
          ..handleAppLifecycleStateChanged(AppLifecycleState.resumed);
        final sharing = FakeLocationSharingService();
        final fake = _FakeMaintenanceService()
          ..leftByCarryOn = const [
            (mlsGroupId: [7, 7, 7], nostrGroupId: [8, 8, 8]),
          ];
        final container = _containerWith(fake, sharing: sharing);
        addTearDown(container.dispose);
        container.read(selectedCircleIdProvider.notifier).state = const [
          7,
          7,
          7,
        ];

        await container
            .read(maintenanceSchedulerProvider.notifier)
            .triggerHealthTickForTest();

        expect(sharing.removed, const [
          [7, 7, 7],
        ]);
        expect(container.read(selectedCircleIdProvider), isNull);
      });

      test('a circle the drive ended the leave of is forgotten too', () async {
        binding
          ..resetInternalState()
          ..handleAppLifecycleStateChanged(AppLifecycleState.resumed);
        final sharing = FakeLocationSharingService();
        final fake = _FakeMaintenanceService()
          ..drive = const OwedDrive(
            left: [
              (mlsGroupId: [7, 7, 7], nostrGroupId: [8, 8, 8]),
            ],
          );
        final container = _containerWith(fake, sharing: sharing);
        addTearDown(container.dispose);
        container.read(selectedCircleIdProvider.notifier).state = const [
          7,
          7,
          7,
        ];

        await container
            .read(maintenanceSchedulerProvider.notifier)
            .triggerHealthTickForTest();

        expect(sharing.removed, const [
          [7, 7, 7],
        ]);
        expect(container.read(selectedCircleIdProvider), isNull);
      });

      test('the selection a carry-on clears is not stored as the choice of '
          'no circle: the store forgets it with the circle', () async {
        binding
          ..resetInternalState()
          ..handleAppLifecycleStateChanged(AppLifecycleState.resumed);
        final fake = _FakeMaintenanceService()
          ..leftByCarryOn = const [
            (mlsGroupId: [7, 7, 7], nostrGroupId: [8, 8, 8]),
          ];
        final circles = MockCircleService();
        final container = _containerWith(
          fake,
          sharing: FakeLocationSharingService(),
          circleService: circles,
        );
        addTearDown(container.dispose);
        container.read(selectedCircleIdProvider.notifier).state = const [
          7,
          7,
          7,
        ];

        await container
            .read(maintenanceSchedulerProvider.notifier)
            .triggerHealthTickForTest();
        await pumpEventQueue();

        expect(container.read(selectedCircleIdProvider), isNull);
        expect(circles.selectionWrites, isEmpty);
      });

      test("another circle's selection is kept", () async {
        binding
          ..resetInternalState()
          ..handleAppLifecycleStateChanged(AppLifecycleState.resumed);
        final fake = _FakeMaintenanceService()
          ..leftByCarryOn = const [
            (mlsGroupId: [7, 7, 7], nostrGroupId: [8, 8, 8]),
          ];
        final container = _containerWith(
          fake,
          sharing: FakeLocationSharingService(),
        );
        addTearDown(container.dispose);
        container.read(selectedCircleIdProvider.notifier).state = const [1];

        await container
            .read(maintenanceSchedulerProvider.notifier)
            .triggerHealthTickForTest();

        expect(container.read(selectedCircleIdProvider), const [1]);
      });

      test('an unset lifecycle still ticks, and claims nothing', () async {
        // Before the first lifecycle event — startup, or a process the OS
        // launched in the background that never was in front of anyone. The
        // tick runs (the gate is open), so subscription health is still
        // looked at; what it must not do is tell the engine the app is in
        // the foreground.
        final fake = await tickIn(null);
        expect(
          fake.healthClaims,
          [false],
          reason:
              'an unset lifecycle handed to the engine as a foreground '
              'claim is how a background-launched process would be allowed '
              'to record and drive commits',
        );
      });

      for (final state in [
        AppLifecycleState.inactive,
        AppLifecycleState.hidden,
        AppLifecycleState.paused,
        AppLifecycleState.detached,
      ]) {
        test('${state.name} makes no claim: the tick never reaches the '
            'engine', () async {
          final fake = await tickIn(state);
          expect(fake.healthClaims, isEmpty);
        });
      }
    });

    test('a throwing health tick does not kill its loop', () async {
      // The health task swallows throws in its own try/catch (engine may not
      // be up); the loop must survive.
      final fake = _ThrowingHealthService();
      final container = _containerWith(fake);
      addTearDown(container.dispose);
      final notifier = container.read(maintenanceSchedulerProvider.notifier);

      await notifier.triggerHealthTickForTest();
      expect(fake.healthCalls, 1);
      expect(
        notifier.hasArmedTimersForTest,
        isTrue,
        reason: 'a throwing health tick still reschedules',
      );
    });
  });

  group('MaintenanceScheduler — profile anti-entropy', () {
    /// Counts batched profile refreshes reaching the service.
    int refreshes(MockProfileService svc) => svc.methodCalls
        .where((c) => c.method == 'refreshMemberProfiles')
        .length;

    test('does not fire before its initial settle delay', () {
      fakeAsync((async) {
        final svc = MockProfileService();
        final container = _containerWith(
          _FakeMaintenanceService(),
          profileService: svc,
        )..read(maintenanceSchedulerProvider.notifier);

        // MapShell already fires a cold-start refresh ~5 s in, so an early
        // tick here would be a guaranteed duplicate.
        async
          ..flushMicrotasks()
          ..elapse(const Duration(minutes: 9));
        expect(refreshes(svc), 0);

        container.dispose();
      });
    });

    test('fires after the initial delay and self-reschedules', () {
      fakeAsync((async) {
        final svc = MockProfileService();
        final container = _containerWith(
          _FakeMaintenanceService(),
          profileService: svc,
        )..read(maintenanceSchedulerProvider.notifier);

        async
          ..elapse(const Duration(minutes: 11))
          ..flushMicrotasks();
        expect(refreshes(svc), 1, reason: 'first tick at the 10 min settle');

        // Nominal 45 min ±25 % → the next tick lands by 56.25 min at worst.
        async
          ..elapse(const Duration(minutes: 57))
          ..flushMicrotasks();
        expect(
          refreshes(svc),
          greaterThanOrEqualTo(2),
          reason: 'the sweep must re-arm itself, not fire once',
        );

        container.dispose();
      });
    });

    test('uses the periodic staleness tier, not a forced fetch', () {
      fakeAsync((async) {
        final svc = MockProfileService();
        final container = _containerWith(
          _FakeMaintenanceService(),
          profileService: svc,
        )..read(maintenanceSchedulerProvider.notifier);

        async
          ..elapse(const Duration(minutes: 11))
          ..flushMicrotasks();

        final call = svc.methodCalls.firstWhere(
          (c) => c.method == 'refreshMemberProfiles',
        );
        expect(
          call.args['maxAge'],
          equals(profilePeriodicMaxAge),
          reason: 'an automatic sweep must never force a refetch',
        );

        container.dispose();
      });
    });

    test('jitters within ±25 % of the nominal interval', () {
      // Pin the documented jitter envelope: successive ticks must never land
      // on a fixed cadence (relay-correlation hardening), but must still stay
      // inside the advertised window.
      const step = Duration(seconds: 5);
      final gaps = <Duration>[];
      for (var run = 0; run < 12; run++) {
        fakeAsync((async) {
          final svc = MockProfileService();
          final container = _containerWith(
            _FakeMaintenanceService(),
            profileService: svc,
          )..read(maintenanceSchedulerProvider.notifier);

          // Step from t=0 and record when each tick actually lands. Measuring
          // between the two observed firings (rather than from an arbitrary
          // elapse point) keeps the gap free of any initial-delay offset.
          var elapsed = Duration.zero;
          Duration? firstAt;
          Duration? secondAt;
          const deadline = Duration(minutes: 90);
          while (secondAt == null && elapsed < deadline) {
            async
              ..elapse(step)
              ..flushMicrotasks();
            elapsed += step;
            if (firstAt == null && refreshes(svc) >= 1) {
              firstAt = elapsed;
            } else if (firstAt != null && refreshes(svc) >= 2) {
              secondAt = elapsed;
            }
          }
          expect(secondAt, isNotNull, reason: 'a second tick must arrive');
          gaps.add(secondAt! - firstAt!);
          container.dispose();
        });
      }

      const nominal = profileAntiEntropyInterval;
      // ±1 sampling step of granularity on each bound.
      final minAllowed = nominal * 0.75 - step;
      final maxAllowed = nominal * 1.25 + step;
      for (final gap in gaps) {
        expect(gap, greaterThanOrEqualTo(minAllowed));
        expect(gap, lessThanOrEqualTo(maxAllowed));
      }
      expect(
        gaps.toSet().length,
        greaterThan(1),
        reason: 'a fixed cadence would be a relay-correlation regression',
      );
    });

    test('skips the fetch while backgrounded but keeps re-arming', () async {
      // MapShell is NOT disposed when the app backgrounds (the main isolate
      // stays alive for background location sharing), so widget lifetime is not
      // a foreground proxy. Without an explicit lifecycle check this sweep
      // would
      // contact discovery relays with no UI to render the result.
      final binding = TestWidgetsFlutterBinding.ensureInitialized();
      final svc = MockProfileService();
      final container = _containerWith(
        _FakeMaintenanceService(),
        profileService: svc,
      );
      addTearDown(container.dispose);
      final notifier = container.read(maintenanceSchedulerProvider.notifier);

      binding.handleAppLifecycleStateChanged(AppLifecycleState.paused);
      addTearDown(
        () => binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed),
      );

      await notifier.triggerProfileAntiEntropyTickForTest();
      expect(
        svc.methodCalls.where((c) => c.method == 'refreshMemberProfiles'),
        isEmpty,
        reason: 'a backgrounded tick must not contact any relay',
      );
      expect(
        notifier.profileAntiEntropyArmedForTest,
        isTrue,
        reason: 'a skipped sweep must still re-arm for the next window',
      );

      // Foreground again → the very next tick does fetch.
      binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
      await notifier.triggerProfileAntiEntropyTickForTest();
      // `refreshAll` dispatches a fire-and-forget batch; drain it.
      for (var i = 0; i < 8; i++) {
        await Future<void>.delayed(Duration.zero);
      }
      expect(
        svc.methodCalls.where((c) => c.method == 'refreshMemberProfiles'),
        hasLength(1),
      );
    });

    test('a throwing tick does not kill its loop', () async {
      final svc = MockProfileService()
        ..shouldThrowOnRefreshMemberProfiles = true;
      final container = _containerWith(
        _FakeMaintenanceService(),
        profileService: svc,
      );
      addTearDown(container.dispose);
      final notifier = container.read(maintenanceSchedulerProvider.notifier);

      await notifier.triggerProfileAntiEntropyTickForTest();
      expect(
        notifier.profileAntiEntropyArmedForTest,
        isTrue,
        reason: 'a failed sweep still reschedules',
      );
    });

    test('is cancelled on dispose (no background profile fetches)', () {
      fakeAsync((async) {
        final svc = MockProfileService();
        final container = _containerWith(
          _FakeMaintenanceService(),
          profileService: svc,
        )..read(maintenanceSchedulerProvider.notifier);

        async
          ..elapse(const Duration(minutes: 11))
          ..flushMicrotasks();
        expect(refreshes(svc), 1);

        // Tearing down the scheduler (logout / MapShell unmount) must stop
        // the sweep — profile fetches are foreground-only by construction.
        container.invalidate(maintenanceSchedulerProvider);
        async
          ..flushMicrotasks()
          ..elapse(const Duration(hours: 2));
        expect(refreshes(svc), 1, reason: 'no sweep after teardown');

        container.dispose();
      });
    });
  });

  group('MaintenanceScheduler — cancel', () {
    test('invalidate cancels the timers and stops rescheduling', () {
      fakeAsync((async) {
        final fake = _FakeMaintenanceService();
        final container = _containerWith(fake)
          ..read(maintenanceSchedulerProvider.notifier);

        async.elapse(const Duration(minutes: 3));
        expect(fake.kpCalls, 1);
        expect(fake.relayListCalls, 1);

        container.invalidate(maintenanceSchedulerProvider);

        // No reader holds the provider after invalidate, so the notifier tears
        // down and is NOT rebuilt (non-autoDispose + no watcher stays dead).
        async
          ..flushMicrotasks()
          ..elapse(const Duration(minutes: 60));
        expect(fake.kpCalls, 1, reason: 'no reschedule after invalidate');
        expect(fake.relayListCalls, 1);

        container.dispose();
      });
    });
  });

  // -------------------------------------------------------------------------
  // The scheduler is the consumer that ACTS on the three-way KeyPackage
  // outcome. Before it could tell a failure from health, a `KeyPackage` that
  // reached no relay left the account uninvitable and the loop went back to
  // sleep for a full jittered 10 minutes, exactly as if everything were fine.
  //
  // These assert the effect — when the next tick actually fires — not that
  // some method was called on a double.
  // -------------------------------------------------------------------------
  group('MaintenanceScheduler — a KeyPackage tick away from the user', () {
    final binding = TestWidgetsFlutterBinding.ensureInitialized();

    setUp(
      () => binding
        ..resetInternalState()
        ..handleAppLifecycleStateChanged(AppLifecycleState.resumed),
    );
    tearDown(
      () => binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed),
    );

    test('stays due, and the return to the foreground runs it at once', () {
      fakeAsync((async) {
        final start = DateTime.utc(2026);
        final fake = _FakeMaintenanceService();
        final container = _containerWith(
          fake,
          clock: () => start.add(async.elapsed),
        );
        final notifier = container.read(maintenanceSchedulerProvider.notifier);
        _timeToNextKpTick(async, fake);

        binding.handleAppLifecycleStateChanged(AppLifecycleState.paused);
        notifier.suspendForBackground();
        async.elapse(const Duration(hours: 1));
        expect(fake.kpCalls, 1, reason: 'premise: none ran away from the user');

        binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
        notifier.rearmForForeground();
        async
          ..elapse(Duration.zero)
          ..flushMicrotasks();
        expect(fake.kpCalls, 2);
        expect(fake.kpClaims.last, isTrue);
        container.dispose();
      });
    });

    test('one not yet due keeps its time across a pause', () {
      fakeAsync((async) {
        final start = DateTime.utc(2026);
        final fake = _FakeMaintenanceService();
        final container = _containerWith(
          fake,
          clock: () => start.add(async.elapsed),
        );
        final notifier = container.read(maintenanceSchedulerProvider.notifier);
        _timeToNextKpTick(async, fake);
        notifier
          ..suspendForBackground()
          ..rearmForForeground();
        async.elapse(Duration.zero);
        expect(fake.kpCalls, 1, reason: 'a glance away is no probe');
        expect(
          _timeToNextKpTick(async, fake),
          _withinJitterOf(keyPackageMaintenanceInterval),
        );
        container.dispose();
      });
    });

    test('is no verdict: reachability, the failure streak and the due time '
        'are as they were', () {
      fakeAsync((async) {
        final start = DateTime.utc(2026);
        final fake = _FakeMaintenanceService()
          ..kpOutcome = const KeyPackageMaintenanceFailed(
            KeyPackageFailureKind.publishNotAcked,
          );
        final container = _containerWith(
          fake,
          clock: () => start.add(async.elapsed),
        );
        final notifier = container.read(maintenanceSchedulerProvider.notifier);
        _timeToNextKpTick(async, fake);
        final before = container.read(ownReachabilityProvider).keyPackage;
        expect(before, isA<KeyPackageMaintenanceFailed>(), reason: 'premise');

        fake.kpOutcome = const KeyPackageMaintenanceAwaitingForeground();
        _timeToNextKpTick(async, fake);
        expect(
          container.read(ownReachabilityProvider).keyPackage,
          same(before),
        );

        // Still due: the return runs it now, and the ladder goes on from the
        // second rung, neither reset nor climbed.
        fake.kpOutcome = const KeyPackageMaintenanceFailed(
          KeyPackageFailureKind.publishNotAcked,
        );
        final calls = fake.kpCalls;
        notifier.rearmForForeground();
        async
          ..elapse(Duration.zero)
          ..flushMicrotasks();
        expect(fake.kpCalls, calls + 1);
        expect(
          _timeToNextKpTick(async, fake),
          _withinJitterOf(reachabilityRetryPromptDelay * 2),
        );
        container.dispose();
      });
    });
  });

  test(
    'a KeyPackage tick begun away from the user that answers after their '
    'return is made again at once, and one that answers before it is not',
    () {
      final binding = TestWidgetsFlutterBinding.ensureInitialized();
      void lifecycle(AppLifecycleState state) =>
          binding.handleAppLifecycleStateChanged(state);
      addTearDown(() => lifecycle(AppLifecycleState.resumed));

      for (final returned in [true, false]) {
        fakeAsync((async) {
          final start = DateTime.utc(2026);
          final gate = Completer<void>();
          final fake = _FakeMaintenanceService()
            ..kpGateFor = ((call) => call == 1 ? gate : null);
          final container = _containerWith(
            fake,
            clock: () => start.add(async.elapsed),
          );
          final notifier = container.read(
            maintenanceSchedulerProvider.notifier,
          );
          lifecycle(AppLifecycleState.resumed);
          _timeToNextKpTick(async, fake);

          lifecycle(AppLifecycleState.inactive);
          fake.kpAnswerFor = (call) => call == 1
              ? const KeyPackageMaintenanceAwaitingForeground()
              : null;
          _timeToNextKpTick(async, fake);
          expect(fake.kpClaims.last, isFalse, reason: 'premise');
          if (returned) {
            lifecycle(AppLifecycleState.resumed);
            // Skipped: the one begun away is still in flight.
            notifier.rearmForForeground();
            async.elapse(Duration.zero);
            expect(fake.kpCalls, 2, reason: 'premise');
          }

          gate.complete();
          async
            ..flushMicrotasks()
            ..elapse(Duration.zero);
          expect(fake.kpClaims.skip(2), [if (returned) true]);
          container.dispose();
        });
      }
    },
  );

  group("MaintenanceScheduler — the wake for MDK's scheduled work", () {
    final binding = TestWidgetsFlutterBinding.ensureInitialized();

    setUp(
      () => binding
        ..resetInternalState()
        ..handleAppLifecycleStateChanged(AppLifecycleState.resumed),
    );
    tearDown(
      () => binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed),
    );

    /// Runs one health tick whose drive answered [after], then [body].
    void driven(
      Duration? after,
      void Function(
        FakeAsync async,
        _FakeMaintenanceService fake,
        MaintenanceSchedulerNotifier notifier,
      )
      body,
    ) {
      fakeAsync((async) {
        final start = DateTime.utc(2026);
        final fake = _FakeMaintenanceService()
          ..drive = OwedDrive(maintenanceAfter: after);
        final container = _containerWith(
          fake,
          clock: () => start.add(async.elapsed),
        );
        final notifier = container.read(maintenanceSchedulerProvider.notifier);
        unawaited(notifier.triggerHealthTickForTest());
        async.flushMicrotasks();
        expect(fake.driveClaims, [true], reason: 'premise: one drive');
        // The next answer schedules nothing, so one wake is one drive.
        fake.drive = const OwedDrive();
        body(async, fake, notifier);
        container.dispose();
      });
    }

    test('drives again when the work is due', () {
      driven(const Duration(minutes: 5), (async, fake, _) {
        async.elapse(const Duration(minutes: 5) - _tickSamplingStep);
        expect(fake.driveClaims, hasLength(1));
        async.elapse(_tickSamplingStep);
        expect(fake.driveClaims, [true, true]);
      });
    });

    test('work due already waits out the 60 s floor, and is made', () {
      driven(Duration.zero, (async, fake, _) {
        async.elapse(maintenanceWakeFloor - _tickSamplingStep);
        expect(fake.driveClaims, hasLength(1));
        async.elapse(_tickSamplingStep);
        expect(fake.driveClaims, hasLength(2));
        expect(maintenanceWakeFloor, const Duration(seconds: 60));
      });
    });

    test('nothing scheduled arms nothing', () {
      driven(null, (async, fake, _) {
        // Shorter than the soonest health tick, which drives by itself.
        async.elapse(const Duration(minutes: 11));
        expect(fake.driveClaims, hasLength(1));
      });
    });

    test('a pause takes it away; the return makes what came due meanwhile, '
        'at once', () {
      driven(const Duration(minutes: 5), (async, fake, notifier) {
        binding.handleAppLifecycleStateChanged(AppLifecycleState.paused);
        notifier.suspendForBackground();
        async.elapse(const Duration(hours: 1));
        expect(
          fake.driveClaims,
          hasLength(1),
          reason: 'none away from the user',
        );

        binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
        notifier.rearmForForeground();
        async
          ..elapse(Duration.zero)
          ..flushMicrotasks();
        expect(fake.driveClaims, [true, true]);
      });
    });

    /// Schedules a repair as the banner's press does, then runs [body].
    void repaired(
      void Function(
        FakeAsync async,
        _FakeMaintenanceService fake,
        MaintenanceSchedulerNotifier notifier,
      )
      body, {
      EpochRepairResult result = const EpochRepairScheduled(),
      Duration? armedFor,
    }) {
      fakeAsync((async) {
        final start = DateTime.utc(2026);
        final circle = TestCircleFactory.createCircle();
        final fake = _FakeMaintenanceService()
          ..drive = OwedDrive(maintenanceAfter: armedFor);
        final container = _containerWith(
          fake,
          clock: () => start.add(async.elapsed),
          circleService: MockCircleService(circles: [circle])
            ..repairCircleEpochResult = result,
          extra: [selectedCircleProvider.overrideWithValue(circle)],
        )..listen(identityProvider, (_, _) {});
        final notifier = container.read(maintenanceSchedulerProvider.notifier);
        async.flushMicrotasks();
        if (armedFor != null) {
          unawaited(notifier.triggerHealthTickForTest());
          async.flushMicrotasks();
          expect(fake.driveClaims, [true], reason: 'premise');
          fake
            ..drive = const OwedDrive()
            ..driveClaims.clear();
          // Leaves the armed wake less than the floor away.
          async.elapse(armedFor - const Duration(seconds: 30));
        }
        unawaited(
          repairSelectedCircleEpoch(container.read(Provider((ref) => ref))),
        );
        async.flushMicrotasks();
        body(async, fake, notifier);
        container.dispose();
      });
    }

    test('a repair just scheduled is driven after 60 s, and not before', () {
      repaired((async, fake, _) {
        async.elapse(maintenanceWakeFloor - _tickSamplingStep);
        expect(fake.driveClaims, isEmpty);
        async.elapse(_tickSamplingStep);
        expect(fake.driveClaims, [true]);
      });
    });

    test('a repair that was not scheduled arms nothing', () {
      repaired(
        result: const EpochRepairSkipped(SkipReasonFfi.rotatedRecently),
        (async, fake, _) {
          // Short of the first health tick, whose own drive this is not.
          async.elapse(maintenanceWakeFloor + _tickSamplingStep);
          expect(fake.driveClaims, isEmpty);
        },
      );
    });

    test('a scheduled repair does not put off a wake due sooner', () {
      repaired(armedFor: const Duration(minutes: 2), (async, fake, _) {
        async.elapse(const Duration(seconds: 30));
        expect(fake.driveClaims, [true]);
      });
    });

    test('a scheduled repair waits for the user: none is driven away from '
        'them, and the overdue one runs at the return', () {
      repaired((async, fake, notifier) {
        binding.handleAppLifecycleStateChanged(AppLifecycleState.paused);
        notifier.suspendForBackground();
        async.elapse(const Duration(hours: 1));
        expect(fake.driveClaims, isEmpty);

        binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
        notifier.rearmForForeground();
        async
          ..elapse(Duration.zero)
          ..flushMicrotasks();
        expect(fake.driveClaims, [true]);
      });
    });

    test('never delays a tick due sooner', () {
      driven(const Duration(hours: 6), (async, fake, _) {
        async.elapse(subscriptionHealthInterval * 1.25 + _tickSamplingStep);
        expect(fake.driveClaims.length, greaterThan(1));
        expect(fake.kpCalls, greaterThan(0));
      });
    });
  });

  group('MaintenanceScheduler — KeyPackage retry on failure', () {
    /// The nominal cadence's earliest possible firing (jitter floor). Every
    /// retry must land strictly inside this, or it is not a retry.
    const nominalFloor = Duration(minutes: 7, seconds: 30);

    test('a failed tick retries long before the nominal cadence could', () {
      fakeAsync((async) {
        final fake = _FakeMaintenanceService()
          ..kpOutcome = const KeyPackageMaintenanceFailed(
            KeyPackageFailureKind.publishNotAcked,
          );
        final container = _containerWith(fake)
          ..read(maintenanceSchedulerProvider.notifier);

        // The first tick is the scheduled one at its 2 min initial delay.
        _timeToNextKpTick(async, fake);

        final retry = _timeToNextKpTick(async, fake);
        expect(
          retry,
          lessThan(nominalFloor),
          reason:
              'the nominal cadence cannot fire this early — so this tick '
              'exists only because the failure was visible to the scheduler',
        );
        expect(
          retry,
          _withinJitterOf(reachabilityRetryPromptDelay),
          reason: 'a relay-side failure retries on the prompt ladder',
        );

        container.dispose();
      });
    });

    test('the retry ladder widens while the failure persists', () {
      fakeAsync((async) {
        final fake = _FakeMaintenanceService()
          ..kpOutcome = const KeyPackageMaintenanceFailed(
            KeyPackageFailureKind.noRelayResponded,
          );
        final container = _containerWith(fake)
          ..read(maintenanceSchedulerProvider.notifier);

        _timeToNextKpTick(async, fake); // the scheduled first tick

        // 60 s, 2 min, 4 min, then capped at 5 min — each jittered ±25 %.
        final expected = <Duration>[
          reachabilityRetryPromptDelay,
          reachabilityRetryPromptDelay * 2,
          reachabilityRetryPromptDelay * 4,
          reachabilityRetryMaxDelay,
        ];
        for (var i = 0; i < expected.length; i++) {
          final gap = _timeToNextKpTick(async, fake);
          expect(
            gap,
            _withinJitterOf(expected[i]),
            reason: 'retry ${i + 1} should sit on the ladder at ${expected[i]}',
          );
          expect(
            gap,
            lessThan(nominalFloor),
            reason: 'no rung of the ladder may be slower than doing nothing',
          );
        }

        container.dispose();
      });
    });

    test(
      'a healthy tick clears the ladder and restores the nominal cadence',
      () {
        fakeAsync((async) {
          final fake = _FakeMaintenanceService()
            ..kpOutcome = const KeyPackageMaintenanceFailed(
              KeyPackageFailureKind.publishNotAcked,
            );
          final container = _containerWith(fake)
            ..read(maintenanceSchedulerProvider.notifier);

          _timeToNextKpTick(async, fake); // scheduled first tick
          _timeToNextKpTick(async, fake); // retry 1 (ladder now at 2 min)
          _timeToNextKpTick(async, fake); // retry 2 (ladder now at 4 min)

          // The relays come back.
          fake.kpOutcome = const KeyPackageMaintenanceHealthy(
            canonicalOnRelays: 1,
            respondersProbed: 1,
          );
          _timeToNextKpTick(async, fake); // the tick that observes health

          final afterRecovery = _timeToNextKpTick(async, fake);
          expect(
            afterRecovery,
            greaterThanOrEqualTo(nominalFloor),
            reason:
                'one bad relay window must not permanently accelerate the '
                'loop — a confirmed-healthy tick resets the streak',
          );
          expect(afterRecovery, _withinJitterOf(keyPackageMaintenanceInterval));

          container.dispose();
        });
      },
    );

    test('a published tick also clears the ladder', () {
      fakeAsync((async) {
        final fake = _FakeMaintenanceService()
          ..kpOutcome = const KeyPackageMaintenanceFailed(
            KeyPackageFailureKind.publishNotAcked,
          );
        final container = _containerWith(fake)
          ..read(maintenanceSchedulerProvider.notifier);

        _timeToNextKpTick(async, fake); // scheduled first tick
        _timeToNextKpTick(async, fake); // retry 1

        fake.kpOutcome = const KeyPackageMaintenancePublished(relaysAcked: 1);
        _timeToNextKpTick(async, fake); // the tick that lands the publish

        expect(
          _timeToNextKpTick(async, fake),
          greaterThanOrEqualTo(nominalFloor),
          reason: 'an acked publish is a success, same as health',
        );

        container.dispose();
      });
    });

    test('a missing identity does NOT accelerate the loop', () {
      fakeAsync((async) {
        // Nothing to retry: no secret means nothing can be signed, and
        // re-login rebuilds the scheduler anyway. Escalating here would just
        // spin the timer against a logged-out app.
        final fake = _FakeMaintenanceService()
          ..kpOutcome = const KeyPackageMaintenanceFailed(
            KeyPackageFailureKind.identityUnavailable,
          );
        final container = _containerWith(fake)
          ..read(maintenanceSchedulerProvider.notifier);

        _timeToNextKpTick(async, fake); // scheduled first tick

        expect(
          _timeToNextKpTick(async, fake),
          greaterThanOrEqualTo(nominalFloor),
          reason: 'awaitUserAction keeps the ordinary cadence',
        );

        container.dispose();
      });
    });

    for (final (name, action) in const [
      (
        'a package sent and never acknowledged',
        KpMaintenanceActionFfi.republishedStableD,
      ),
      (
        'a first package held back because the relays refused the lists over '
            'the clock',
        KpMaintenanceActionFfi.alreadyHealthy,
      ),
    ]) {
      test('$name is tried again promptly', () {
        fakeAsync((async) {
          final fake = _FakeMaintenanceService()
            ..kpOutcome = classifyKeyPackageMaintenance(
              // Neither says a word about the clock: nothing was refused.
              KpMaintenanceOutcomeFfi(
                action: action,
                canonicalOnRelays: 0,
                relaysTargeted: 2,
                respondersProbed: 2,
                relaysHealed: 0,
                relayErrors: 0,
                expiredInitKeyPurged: false,
                publishedCurrent: false,
                newlyAccepted: false,
              ),
            );
          final container = _containerWith(fake)
            ..read(maintenanceSchedulerProvider.notifier);
          _timeToNextKpTick(async, fake); // scheduled first tick
          expect(
            _timeToNextKpTick(async, fake),
            _withinJitterOf(reachabilityRetryPromptDelay),
          );
          container.dispose();
        });
      });
    }

    test('relays that answered the handshake and never the read prove nothing: '
        'a ready account stays ready, and is asked again promptly', () {
      fakeAsync((async) {
        final fake = _FakeMaintenanceService()
          ..kpOutcome = classifyKeyPackageMaintenance(
            const KpMaintenanceOutcomeFfi(
              action: KpMaintenanceActionFfi.alreadyHealthy,
              canonicalOnRelays: 0,
              relaysTargeted: 3,
              respondersProbed: 3,
              relaysHealed: 0,
              relayErrors: 3,
              expiredInitKeyPurged: false,
              publishedCurrent: false,
              newlyAccepted: false,
            ),
          );
        final container = _containerWith(fake)
          ..read(maintenanceSchedulerProvider.notifier);
        container.read(ownReachabilityProvider.notifier)
          ..recordRelayLists(relayListsCurrent)
          ..recordKeyPackage(
            const KeyPackageMaintenancePublished(relaysAcked: 1),
          );
        expect(
          container.read(ownReachabilityProvider).status,
          OwnReachability.ready,
          reason: 'premise',
        );

        _timeToNextKpTick(async, fake); // scheduled first tick
        async.flushMicrotasks();
        expect(
          container.read(ownReachabilityProvider).keyPackage,
          same(fake.kpOutcome),
          reason: 'premise: the tick was heard',
        );
        expect(
          container.read(ownReachabilityProvider).status,
          OwnReachability.ready,
        );
        for (final rung in [1, 2]) {
          expect(
            _timeToNextKpTick(async, fake),
            _withinJitterOf(reachabilityRetryPromptDelay * rung),
          );
        }

        container.dispose();
      });
    });

    test('a throwing tick backs off rather than looping fast', () {
      fakeAsync((async) {
        // A throw from the service is a local breakage, not a relay one: it
        // gets the slower `retryLater` delay, still inside the nominal floor.
        final fake = _FakeMaintenanceService()..throwOnKp = true;
        final container = _containerWith(fake)
          ..read(maintenanceSchedulerProvider.notifier);

        _timeToNextKpTick(async, fake); // scheduled first tick

        final gap = _timeToNextKpTick(async, fake);
        expect(gap, _withinJitterOf(keyPackageRetryLaterDelay));
        expect(
          gap,
          greaterThan(reachabilityRetryPromptDelay * 1.25),
          reason:
              'a broken local call must not be hammered on the prompt '
              'ladder',
        );
        expect(gap, lessThan(nominalFloor));

        container.dispose();
      });
    });
  });

  // -------------------------------------------------------------------------
  // The relay-list task used to re-arm at 30 min whatever the tick found, so a
  // list no relay took left the account unfindable for half an hour. It now
  // retries on the KeyPackage's prompt ladder — in the foreground only, so
  // the P4 background-burst budget is unchanged.
  // -------------------------------------------------------------------------
  group('MaintenanceScheduler — relay-list retry ladder', () {
    /// The relay-list nominal cadence's earliest firing (jitter floor).
    const nominalFloor = Duration(minutes: 22, seconds: 30);

    void foreground() {
      TestWidgetsFlutterBinding.ensureInitialized()
          .handleAppLifecycleStateChanged(AppLifecycleState.resumed);
    }

    test('an unconfirmed list retries on the ladder while it stays so', () {
      fakeAsync((async) {
        foreground();
        final fake = _FakeMaintenanceService()
          ..relayListOutcome = const RelayListMaintenanceResult.failed();
        final container = _containerWith(fake)
          ..read(maintenanceSchedulerProvider.notifier);

        _timeToNextRelayListTick(async, fake); // the scheduled first tick

        final expected = <Duration>[
          reachabilityRetryPromptDelay,
          reachabilityRetryPromptDelay * 2,
          reachabilityRetryPromptDelay * 4,
          reachabilityRetryMaxDelay,
        ];
        for (var i = 0; i < expected.length; i++) {
          final gap = _timeToNextRelayListTick(async, fake);
          expect(
            gap,
            _withinJitterOf(expected[i]),
            reason: 'retry ${i + 1} should sit on the ladder at ${expected[i]}',
          );
          expect(gap, lessThan(nominalFloor));
        }

        container.dispose();
      });
    });

    test('every way a list can be left unconfirmed retries promptly', () {
      for (final outcome in [
        // No relay acknowledged the republish.
        const RelayListCategoryResult(
          action: RelayListMaintenanceAction.unacknowledged,
          ownConfirmed: false,
          respondersProbed: 2,
        ),
        // Nothing answered at all.
        const RelayListCategoryResult(
          action: RelayListMaintenanceAction.alreadyCurrent,
          ownConfirmed: false,
        ),
        // Only a lookup relay took it; no own relay serves it.
        const RelayListCategoryResult(
          action: RelayListMaintenanceAction.republished,
          ownConfirmed: false,
          respondersProbed: 1,
        ),
      ]) {
        fakeAsync((async) {
          foreground();
          final fake = _FakeMaintenanceService()
            ..relayListOutcome = _bothLists(outcome);
          final container = _containerWith(fake)
            ..read(maintenanceSchedulerProvider.notifier);

          _timeToNextRelayListTick(async, fake);
          expect(
            _timeToNextRelayListTick(async, fake),
            _withinJitterOf(reachabilityRetryPromptDelay),
            reason: '$outcome',
          );

          container.dispose();
        });
      }
    });

    test('a list no longer published takes its clock complaint with it, and '
        'no other', () {
      for (final action in RelayListMaintenanceAction.values) {
        fakeAsync((async) {
          foreground();
          final fake = _FakeMaintenanceService()
            ..relayListOutcome = RelayListMaintenanceResult(
              inbox: RelayListCategoryResult(
                action: action,
                ownConfirmed: false,
              ),
              keyPackage: const RelayListCategoryResult(
                action: RelayListMaintenanceAction.alreadyCurrent,
                ownConfirmed: true,
              ),
            );
          final container = _containerWith(fake)
            ..read(maintenanceSchedulerProvider.notifier);
          final detector = container.read(clockSkewDetectorProvider);
          for (final send in ClockedSend.values) {
            detector.recordRelayRejection(send, DeviceClockComplaintFfi.ahead);
          }

          _timeToNextRelayListTick(async, fake);

          final gone =
              action == RelayListMaintenanceAction.suppressed ||
              action == RelayListMaintenanceAction.nothingConfigured;
          expect(
            {
              for (final send in ClockedSend.values)
                if (detector.complaintAbout(send) == null) send,
            },
            {if (gone) ClockedSend.inboxRelayList},
            reason: action.name,
          );
          container.dispose();
        });
      }
    });

    test('what only the user can change keeps the nominal cadence', () {
      for (final action in [
        RelayListMaintenanceAction.suppressed,
        RelayListMaintenanceAction.nothingConfigured,
        RelayListMaintenanceAction.awaitingResetAcknowledgement,
      ]) {
        fakeAsync((async) {
          foreground();
          final fake = _FakeMaintenanceService()
            ..relayListOutcome = _bothLists(
              RelayListCategoryResult(action: action, ownConfirmed: false),
            );
          final container = _containerWith(fake)
            ..read(maintenanceSchedulerProvider.notifier);

          _timeToNextRelayListTick(async, fake);
          expect(
            _timeToNextRelayListTick(async, fake),
            _withinJitterOf(relayListMaintenanceInterval),
            reason:
                '${action.name}: a timer cannot add a relay or answer the '
                'reset notice',
          );

          container.dispose();
        });
      }
    });

    test('a write only a lookup relay refused keeps the nominal cadence', () {
      // Rust reports Unacknowledged with ownConfirmed when an own relay
      // already serves the list and only a lookup relay refused the heal:
      // the account is invitable, and any of the lookup relays can refuse.
      fakeAsync((async) {
        foreground();
        final fake = _FakeMaintenanceService()
          ..relayListOutcome = _bothLists(
            const RelayListCategoryResult(
              action: RelayListMaintenanceAction.unacknowledged,
              ownConfirmed: true,
              respondersProbed: 2,
            ),
          );
        final container = _containerWith(fake)
          ..read(maintenanceSchedulerProvider.notifier);

        _timeToNextRelayListTick(async, fake);
        expect(
          _timeToNextRelayListTick(async, fake),
          _withinJitterOf(relayListMaintenanceInterval),
        );

        container.dispose();
      });
    });

    test('a confirmed tick clears the ladder', () {
      fakeAsync((async) {
        foreground();
        final fake = _FakeMaintenanceService()
          ..relayListOutcome = const RelayListMaintenanceResult.failed();
        final container = _containerWith(fake)
          ..read(maintenanceSchedulerProvider.notifier);

        _timeToNextRelayListTick(async, fake); // scheduled first tick
        _timeToNextRelayListTick(async, fake); // retry 1
        _timeToNextRelayListTick(async, fake); // retry 2

        fake.relayListOutcome = relayListsCurrent;
        _timeToNextRelayListTick(async, fake); // the tick that confirms

        expect(
          _timeToNextRelayListTick(async, fake),
          _withinJitterOf(relayListMaintenanceInterval),
        );

        container.dispose();
      });
    });

    group('a relay-list pass that waited for the foreground', () {
      final binding = TestWidgetsFlutterBinding.ensureInitialized();
      tearDown(
        () => binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed),
      );
      const waited = RelayListCategoryResult(
        action: RelayListMaintenanceAction.awaitingForeground,
        ownConfirmed: false,
      );
      const waitedPass = RelayListMaintenanceResult(
        inbox: waited,
        keyPackage: waited,
      );

      test("a burst's is made again on the return, at once, and no burst "
          'asks for it meanwhile', () {
        fakeAsync((async) {
          final start = DateTime.utc(2026);
          DateTime now() => start.add(async.elapsed);
          final fake = _FakeMaintenanceService();
          final container = _containerWith(fake, clock: now);
          final notifier = container.read(
            maintenanceSchedulerProvider.notifier,
          );
          _timeToNextRelayListTick(async, fake);
          final before = container.read(ownReachabilityProvider);

          binding.handleAppLifecycleStateChanged(AppLifecycleState.paused);
          notifier.suspendForBackground();
          fake.relayListOutcome = waitedPass;
          async.elapse(const Duration(minutes: 40));
          for (var i = 0; i < 10; i++) {
            unawaited(notifier.runRelayListIfDue(now(), _burstSends));
            async.elapse(const Duration(minutes: 2));
          }
          expect(fake.relayListClaims.skip(1), [
            false,
          ], reason: 'one burst asked; the wait is no timer loop');
          final after = container.read(ownReachabilityProvider);
          expect(after.status, before.status);
          expect(after.relayLists!.inbox, same(before.relayLists!.inbox));

          fake.relayListOutcome = relayListsCurrent;
          binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
          notifier.rearmForForeground();
          async
            ..elapse(Duration.zero)
            ..flushMicrotasks();
          expect(fake.relayListClaims.skip(1), [false, true]);

          // Answered: the next return is an ordinary one again.
          notifier
            ..suspendForBackground()
            ..rearmForForeground();
          expect(
            _timeToNextRelayListTick(async, fake),
            _withinJitterOf(relayListMaintenanceInterval),
          );
          container.dispose();
        });
      });

      test("the publisher's, answered after the return, is made here at once; "
          'one answered while away is not', () {
        for (final returned in [true, false]) {
          fakeAsync((async) {
            final start = DateTime.utc(2026);
            DateTime now() => start.add(async.elapsed);
            final fake = _FakeMaintenanceService();
            final container = _containerWith(fake, clock: now);
            final notifier = container.read(
              maintenanceSchedulerProvider.notifier,
            );
            _timeToNextRelayListTick(async, fake);
            binding.handleAppLifecycleStateChanged(
              returned ? AppLifecycleState.resumed : AppLifecycleState.paused,
            );
            container
                .read(ownReachabilityProvider.notifier)
                .recordRelayLists(waitedPass);
            // Away, the next burst does not ask it again either.
            if (!returned) {
              unawaited(notifier.runRelayListIfDue(now(), _burstSends));
            }
            async
              ..elapse(Duration.zero)
              ..flushMicrotasks();
            expect(fake.relayListClaims.skip(1), [if (returned) true]);
            container.dispose();
          });
        }
      });

      test('one that answers after the return is made again at once', () {
        fakeAsync((async) {
          final start = DateTime.utc(2026);
          DateTime now() => start.add(async.elapsed);
          final fake = _FakeMaintenanceService();
          final container = _containerWith(fake, clock: now);
          final notifier = container.read(
            maintenanceSchedulerProvider.notifier,
          );
          _timeToNextRelayListTick(async, fake);

          binding.handleAppLifecycleStateChanged(AppLifecycleState.paused);
          notifier.suspendForBackground();
          async.elapse(const Duration(minutes: 40));
          final gate = Completer<void>();
          fake
            ..relayListOutcome = waitedPass
            ..relayListGate = gate;
          unawaited(notifier.runRelayListIfDue(now(), _burstSends));
          async.flushMicrotasks();

          binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
          notifier.rearmForForeground();
          async.elapse(Duration.zero);
          expect(fake.relayListCalls, 2, reason: 'premise: still in flight');

          gate.complete();
          async.flushMicrotasks();
          fake
            ..relayListGate = null
            ..relayListOutcome = relayListsCurrent;
          async
            ..elapse(Duration.zero)
            ..flushMicrotasks();
          expect(fake.relayListClaims.skip(1), [false, true]);
          container.dispose();
        });
      });
    });

    test(
      'in the background a failed fold keeps the nominal deadline',
      () async {
        // A burst folds the task in only when it is due. An escalated deadline
        // here would make every 72-168 s burst a relay-list publish.
        final binding = TestWidgetsFlutterBinding.ensureInitialized();
        addTearDown(
          () =>
              binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed),
        );
        binding.handleAppLifecycleStateChanged(AppLifecycleState.paused);
        final t0 = DateTime(2026, 11, 12, 12);
        var now = t0;
        final fake = _FakeMaintenanceService()
          ..relayListOutcome = const RelayListMaintenanceResult.failed();
        final container = _containerWith(fake, clock: () => now);
        addTearDown(container.dispose);
        final notifier = container.read(maintenanceSchedulerProvider.notifier);

        now = t0.add(const Duration(minutes: 1));
        await notifier.runRelayListIfDue(now, _burstSends);
        expect(fake.relayListCalls, 1);

        // Bursts at the ladder's every rung, and a little past its cap.
        for (final later in [
          reachabilityRetryPromptDelay * 1.25,
          reachabilityRetryMaxDelay * 1.25,
          const Duration(minutes: 22),
        ]) {
          await notifier.runRelayListIfDue(now.add(later), _burstSends);
        }
        expect(
          fake.relayListCalls,
          1,
          reason: 'no background fold before the nominal deadline',
        );

        await notifier.runRelayListIfDue(
          now.add(const Duration(minutes: 38)),
          _burstSends,
        );
        expect(fake.relayListCalls, 2, reason: 'and one once it is due');
      },
    );

    test('the first relay-list tick waits for the login publish to settle', () {
      fakeAsync((async) {
        foreground();
        final login = Completer<KeyPackageMaintenanceOutcome>();
        final fake = _FakeMaintenanceService();
        final container = _containerWith(fake, loginPublish: login.future)
          ..read(maintenanceSchedulerProvider.notifier);

        async
          ..elapse(const Duration(seconds: 90))
          ..flushMicrotasks();
        expect(
          fake.relayListCalls,
          0,
          reason:
              'a probe beside the login publish reads the lists it is '
              'still writing',
        );

        login.complete(const KeyPackageMaintenancePublished(relaysAcked: 1));
        async.flushMicrotasks();
        expect(fake.relayListCalls, 1);

        container.dispose();
      });
    });
  });

  group('MaintenanceScheduler — readiness writes', () {
    test('each tick reports its outcome to the readiness fold', () async {
      final fake = _FakeMaintenanceService()
        ..kpOutcome = const KeyPackageMaintenancePublished(relaysAcked: 1);
      final container = _containerWith(fake);
      addTearDown(container.dispose);
      final scheduler = container.read(maintenanceSchedulerProvider.notifier);

      await scheduler.triggerRelayListTickForTest();
      await scheduler.triggerKeyPackageTickForTest();

      final reach = container.read(ownReachabilityProvider);
      expect(reach.relayLists, same(relayListsCurrent));
      expect(reach.keyPackage, same(fake.kpOutcome));
      expect(reach.status, OwnReachability.ready);
    });

    test('a tick of a logged-out generation writes nothing', () async {
      final gate = Completer<void>();
      final fake = _FakeMaintenanceService()..relayListGate = gate;
      final container = _containerWith(fake);
      addTearDown(container.dispose);
      final scheduler = container.read(maintenanceSchedulerProvider.notifier);
      container.read(ownReachabilityProvider);

      final tick = scheduler.triggerRelayListTickForTest();
      await pumpEventQueue();
      expect(fake.foldInFlight, isTrue, reason: 'anti-vacuity: in flight');
      // A logout invalidates the identity scope, the scheduler included.
      container.invalidate(maintenanceSchedulerProvider);
      gate.complete();
      await tick;

      expect(container.read(ownReachabilityProvider).relayLists, isNull);
    });

    test('an adopted-only KeyPackage tick retries promptly', () {
      fakeAsync((async) {
        // The package an inviter would fetch is one a reinstall's old self
        // minted and this device cannot open.
        final fake = _FakeMaintenanceService()
          ..kpOutcome = const KeyPackageMaintenanceHealthy(
            canonicalOnRelays: 1,
            respondersProbed: 1,
            isStableSlotSeeded: true,
          );
        final container = _containerWith(fake)
          ..read(maintenanceSchedulerProvider.notifier);

        _timeToNextKpTick(async, fake);
        expect(
          _timeToNextKpTick(async, fake),
          _withinJitterOf(reachabilityRetryPromptDelay),
        );

        container.dispose();
      });
    });
  });

  group('MaintenanceScheduler — fail-soft', () {
    test('a throwing tick does not kill the loop; it reschedules', () {
      fakeAsync((async) {
        final fake = _FakeMaintenanceService()..throwOnKp = true;
        final container = _containerWith(fake);
        final notifier = container.read(maintenanceSchedulerProvider.notifier);

        // First KP tick fires at ~2 min and throws (swallowed).
        async.elapse(const Duration(minutes: 3));
        expect(fake.kpCalls, 1);
        expect(
          notifier.hasArmedTimersForTest,
          isTrue,
          reason: 'a throwing tick still reschedules the next one',
        );

        // The loop is alive: a later tick fires again once it stops throwing.
        fake.throwOnKp = false;
        async.elapse(const Duration(minutes: 15));
        expect(fake.kpCalls, greaterThanOrEqualTo(2));

        container.dispose();
      });
    });
  });

  group('MaintenanceScheduler — generation fence (re-login safety)', () {
    test('invalidate + re-read reuses the instance but fences old ticks', () {
      fakeAsync((async) {
        final fake = _FakeMaintenanceService();
        final container = _containerWith(fake);
        final a = container.read(maintenanceSchedulerProvider.notifier);

        // Complete a first-generation cycle.
        async.elapse(const Duration(minutes: 3));
        final kpAfterGen1 = fake.kpCalls;
        expect(kpAfterGen1, 1);

        // Re-login: invalidate then re-read. Riverpod reuses the instance and
        // re-runs build() on it (a new generation).
        container.invalidate(maintenanceSchedulerProvider);
        final b = container.read(maintenanceSchedulerProvider.notifier);
        expect(identical(a, b), isTrue, reason: 'same instance is reused');

        // The new generation runs its own fresh cycle (no double-timer / no
        // stuck in-flight flag from the old generation).
        async.elapse(const Duration(minutes: 3));
        expect(
          fake.kpCalls,
          kpAfterGen1 + 1,
          reason: 'exactly one KP tick per generation cycle — no double-arm',
        );

        container.dispose();
      });
    });

    test('a stale in-flight tick does not re-arm after a new '
        'generation', () async {
      final fake = _FakeMaintenanceService()..kpGate = Completer<void>();
      final container = _containerWith(fake);
      addTearDown(container.dispose);
      final notifier = container.read(maintenanceSchedulerProvider.notifier);

      // gen-1 build armed the KP timer once.
      expect(notifier.keyPackageArmCountForTest, 1);

      // Start a gen-1 KP tick; block it mid-FFI (past its login-publish await).
      final staleTick = notifier.triggerKeyPackageTickForTest();
      await Future<void>.delayed(Duration.zero);
      expect(fake.kpCalls, 1);

      // New generation supersedes it (re-login): gen-2 build re-arms (count 2).
      container
        ..invalidate(maintenanceSchedulerProvider)
        ..read(maintenanceSchedulerProvider.notifier);
      expect(notifier.keyPackageArmCountForTest, 2);

      // Release the stale gen-1 tick. Its `finally` sees its generation is
      // superseded and must NOT arm a timer. Without the fence, it would
      // re-arm here (count → 3), orphaning gen-2's timer and spawning a second
      // loop. The fence keeps the count at 2.
      fake.kpGate!.complete();
      await staleTick;
      expect(
        notifier.keyPackageArmCountForTest,
        2,
        reason: 'superseded tick must not re-arm (no orphan / double loop)',
      );
      expect(notifier.keyPackageInFlightForTest, isFalse);
    });

    test(
      'a stale tick does not clobber the new generation in-flight guard',
      () async {
        // Per-call gates: call 0 (gen-1 tick A) → gateA, call 1 (gen-2 tick B)
        // → gateB, so the stale and current ticks can be released
        // independently.
        final gateA = Completer<void>();
        final gateB = Completer<void>();
        final fake = _FakeMaintenanceService()
          ..kpGateFor = ((i) => i == 0 ? gateA : gateB);
        final container = _containerWith(fake);
        addTearDown(container.dispose);
        final notifier = container.read(maintenanceSchedulerProvider.notifier);

        // gen-1 tick A: runs, blocks in the FFI (in flight).
        final tickA = notifier.triggerKeyPackageTickForTest();
        await Future<void>.delayed(Duration.zero);
        expect(fake.kpCalls, 1);
        expect(notifier.keyPackageInFlightForTest, isTrue);

        // Re-login: same instance rebuilds → gen-2 (build resets the in-flight
        // flag). Tick A is now stale but still awaiting gateA.
        container
          ..invalidate(maintenanceSchedulerProvider)
          ..read(maintenanceSchedulerProvider.notifier);

        // gen-2 tick B: runs, blocks in the FFI (in flight, guard = true).
        final tickB = notifier.triggerKeyPackageTickForTest();
        await Future<void>.delayed(Duration.zero);
        expect(fake.kpCalls, 2);
        expect(notifier.keyPackageInFlightForTest, isTrue);

        // Release the STALE gen-1 tick. Its finally must NOT clear the flag —
        // otherwise it would clobber gen-2's in-flight guard (Expected true).
        gateA.complete();
        await tickA;
        expect(
          notifier.keyPackageInFlightForTest,
          isTrue,
          reason:
              'stale tick must not reset the current generation in-flight '
              'guard',
        );

        // Cleanup: release B.
        gateB.complete();
        await tickB;
      },
    );
  });

  group('MaintenanceScheduler — leave carry-on', () {
    final binding = TestWidgetsFlutterBinding.ensureInitialized();

    setUp(
      () => binding
        ..resetInternalState()
        ..handleAppLifecycleStateChanged(AppLifecycleState.resumed),
    );
    tearDown(
      () => binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed),
    );

    test('two carry-ons at once are one, and a group update among them runs '
        'once more, past the waits', () async {
      final fake = _FakeMaintenanceService()..carryOnGate = Completer<void>();
      final container = _containerWith(fake);
      addTearDown(container.dispose);
      final scheduler = container.read(maintenanceSchedulerProvider.notifier);

      final first = scheduler.carryOnLeavesNow(inFront: () => true);
      final second = scheduler.carryOnLeavesNow(inFront: () => true);
      final update = scheduler.carryOnLeavesNow(
        inFront: () => true,
        pastWaits: true,
      );
      await pumpEventQueue();
      expect(fake.pastWaitsAsks, [false], reason: 'a second ran beside it');

      fake.carryOnGate!.complete();
      await Future.wait([first, second, update]);

      expect(fake.pastWaitsAsks, [false, true]);
    });

    test('a carry-on a logout superseded runs no owed pass, and the next '
        "lifecycle's caller is not joined to it", () {
      fakeAsync((async) {
        final fake = _FakeMaintenanceService()..carryOnGate = Completer<void>();
        final container = _containerWith(fake);
        final scheduler = container.read(maintenanceSchedulerProvider.notifier)
          ..carryOnLeavesNow(inFront: () => true)
          // A burst's ask, owed after the foreground pass.
          ..carryOnLeaves(_burstSends);
        async.flushMicrotasks();
        expect(fake.leaveReads, hasLength(1), reason: 'premise: parked');

        container
          ..invalidate(maintenanceSchedulerProvider)
          ..read(maintenanceSchedulerProvider.notifier);
        final stale = fake.carryOnGate!;
        fake.carryOnGate = Completer<void>();
        scheduler.carryOnLeavesNow(inFront: () => true);
        async.flushMicrotasks();
        expect(
          fake.leaveReads,
          hasLength(2),
          reason: "the new lifecycle's carry-on waited on the old one",
        );

        // A group update in the new lifecycle: owed to ITS carry-on.
        scheduler.carryOnLeavesNow(inFront: () => true, pastWaits: true);

        stale.complete();
        async.flushMicrotasks();
        expect(
          fake.leaveReads,
          hasLength(2),
          reason: 'the superseded carry-on ran a pass into the next lifecycle',
        );
        scheduler.carryOnLeavesNow(inFront: () => true);
        async.flushMicrotasks();
        expect(
          fake.leaveReads,
          hasLength(2),
          reason: "the old carry-on's end let a second run beside the new one",
        );

        fake.carryOnGate!.complete();
        async.flushMicrotasks();
        expect(
          fake.leaveReads,
          [true, true, true],
          reason:
              'the new carry-on ran its own owed pass, and the old '
              "lifecycle's burst ask not at all",
        );
        container.dispose();
      });
    });

    test("a new lifecycle's first follow-up waits the base unnamed wait, not "
        "the last one's doubled wait", () {
      fakeAsync((async) {
        final fake = _FakeMaintenanceService()
          ..standingByCarryOn = const LeaveCarryOn(unnamedStanding: true);
        final container = _containerWith(fake);
        container
            .read(maintenanceSchedulerProvider.notifier)
            .carryOnLeavesNow(inFront: () => true);
        async.elapse(const Duration(seconds: 15));
        expect(fake.leaveReads, hasLength(2), reason: 'premise: doubling');

        container
          ..invalidate(maintenanceSchedulerProvider)
          ..read(
            maintenanceSchedulerProvider.notifier,
          ).carryOnLeavesNow(inFront: () => true);
        async.flushMicrotasks();
        final before = fake.leaveReads.length;
        async.elapse(const Duration(seconds: 15));
        expect(fake.leaveReads.length, greaterThan(before));
        container.dispose();
      });
    });

    test('a burst landing beside a foreground pass that stopped at the pause '
        'gets a pass of its own; a foreground caller beside a burst gets its '
        'claim', () async {
      final fake = _FakeMaintenanceService()..carryOnGate = Completer<void>();
      final container = _containerWith(fake);
      addTearDown(container.dispose);
      final scheduler = container.read(maintenanceSchedulerProvider.notifier);

      final front = scheduler.carryOnLeavesNow(inFront: () => false);
      final burst = scheduler.carryOnLeaves(_burstSends);
      final again = scheduler.carryOnLeavesNow(inFront: () => false);
      await pumpEventQueue();
      fake.carryOnGate!.complete();
      await Future.wait([front, burst, again]);
      expect(
        fake.leaveReads,
        [false, null],
        reason:
            'the burst was swallowed by a pass that claims nothing past '
            'the pause, or a covered caller ran again',
      );

      fake.leaveReads.clear();
      final backFirst = scheduler.carryOnLeaves(_burstSends);
      final claim = scheduler.carryOnLeavesNow(inFront: () => true);
      await Future.wait([backFirst, claim]);
      expect(fake.leaveReads, [null, true]);
    });

    // Every carry-on path that can learn a circle was left. The health tick is
    // not here: it re-reads the circle list on its own account as well.
    for (final (path, inFront, migrated) in <(String, bool Function()?, bool)>[
      ('a carry-on in front of the user', () => true, false),
      ("a burst's carry-on", null, false),
      ("the migration of an older build's marker", () => true, true),
    ]) {
      test('$path forgets a circle left once: its positions, its selection, '
          'its row', () async {
        SharedPreferences.setMockInitialValues({
          if (migrated) kPendingLeaveKey: ['080808'],
        });
        final sharing = FakeLocationSharingService();
        final fake = _FakeMaintenanceService();
        if (!migrated) {
          fake.leftByCarryOn = const [
            (mlsGroupId: [7, 7, 7], nostrGroupId: [8, 8, 8]),
          ];
        }
        final circles = MockCircleService(
          circles: [
            TestCircleFactory.createCircle(
              mlsGroupId: const [7, 7, 7],
              nostrGroupId: const [8, 8, 8],
            ),
          ],
        );
        var listReads = 0;
        final container = _containerWith(
          fake,
          sharing: sharing,
          circleService: circles,
          extra: [
            circlesProvider.overrideWith((ref) async {
              listReads++;
              return const [];
            }),
          ],
        )..listen(circlesProvider, (_, _) {});
        addTearDown(container.dispose);
        await container.read(circlesProvider.future);
        container.read(selectedCircleIdProvider.notifier).state = const [
          7,
          7,
          7,
        ];
        expect(listReads, 1);

        final scheduler = container.read(maintenanceSchedulerProvider.notifier);
        await (inFront == null
            ? scheduler.carryOnLeaves(_burstSends)
            : scheduler.carryOnLeavesNow(
                inFront: inFront,
                migrateFirst: migrated,
              ));
        await container.read(circlesProvider.future);

        expect(sharing.removed, const [
          [7, 7, 7],
        ]);
        expect(container.read(selectedCircleIdProvider), isNull);
        expect(circles.selectionWrites, isEmpty);
        expect(listReads, 2);
      });
    }

    test('a leave still standing in front of the user is carried on again at '
        'the wait the core named, once', () {
      fakeAsync((async) {
        final fake = _FakeMaintenanceService()
          ..standingByCarryOn = const LeaveCarryOn(
            namedWait: Duration(seconds: 40),
          );
        final container = _containerWith(fake);
        container
            .read(maintenanceSchedulerProvider.notifier)
            .carryOnLeavesNow(inFront: () => true);
        async.flushMicrotasks();
        expect(fake.leaveReads, hasLength(1));

        // The health tick carries leaves on too; only the rest are counted.
        int followUps() => fake.leaveReads.length - 1 - fake.healthCalls;
        async.elapse(const Duration(seconds: 39));
        expect(followUps(), 0, reason: 'asked inside the wait');
        // The follow-up's own answer is that the leave ended.
        fake.standingByCarryOn = LeaveCarryOn.none;
        async.elapse(const Duration(seconds: 1));
        expect(followUps(), 1);

        async.elapse(const Duration(minutes: 30));
        expect(followUps(), 1, reason: 'an ended leave re-armed');
        container.dispose();
      });
    });

    test('a leave whose answer named no wait is asked again at 15 s, doubling '
        'to the health cadence, never more often', () {
      fakeAsync((async) {
        final fake = _FakeMaintenanceService()
          ..standingByCarryOn = const LeaveCarryOn(unnamedStanding: true);
        final container = _containerWith(fake);
        container
            .read(maintenanceSchedulerProvider.notifier)
            .carryOnLeavesNow(inFront: () => true);
        // The health tick carries leaves on too; only the rest are counted.
        int followUps() => fake.leaveReads.length - 1 - fake.healthCalls;
        final at = <Duration>[];
        final start = async.elapsed;
        var seen = 0;
        for (var i = 0; i < 60 * 60; i++) {
          async.elapse(const Duration(seconds: 1));
          if (followUps() > seen) {
            seen = followUps();
            at.add(async.elapsed - start);
          }
        }
        expect(at.take(4), const [
          Duration(seconds: 15),
          Duration(seconds: 45),
          Duration(seconds: 105),
          Duration(seconds: 225),
        ]);
        expect(at.length, lessThan(12), reason: 'it spun: ${at.length}');
        container.dispose();
      });
    });

    test(
      'a pause cancels the follow-up, and a background carry-on arms none',
      () {
        fakeAsync((async) {
          final fake = _FakeMaintenanceService()
            ..standingByCarryOn = const LeaveCarryOn(unnamedStanding: true);
          final container = _containerWith(fake);
          final scheduler = container.read(
            maintenanceSchedulerProvider.notifier,
          )..carryOnLeavesNow(inFront: () => true);
          async.flushMicrotasks();
          binding.handleAppLifecycleStateChanged(AppLifecycleState.paused);
          scheduler
            ..suspendForBackground()
            ..carryOnLeaves(_burstSends);
          async.flushMicrotasks();
          // Back in front with nothing re-armed: a timer the pause left would
          // fire now.
          binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
          async.elapse(const Duration(minutes: 5));

          expect(
            fake.leaveReads,
            hasLength(2),
            reason:
                'the pause left the '
                'follow-up armed, or the burst armed one',
          );
          container.dispose();
        });
      },
    );

    test('a follow-up that fires while the app is away carries nothing on', () {
      fakeAsync((async) {
        final fake = _FakeMaintenanceService()
          ..standingByCarryOn = const LeaveCarryOn(unnamedStanding: true);
        final container = _containerWith(fake);
        container
            .read(maintenanceSchedulerProvider.notifier)
            .carryOnLeavesNow(inFront: () => true);
        async.flushMicrotasks();
        // Paused, and the pause handler has not reached the scheduler yet.
        binding.handleAppLifecycleStateChanged(AppLifecycleState.paused);
        async.elapse(const Duration(seconds: 20));

        expect(fake.leaveReads, hasLength(1));
        container.dispose();
      });
    });

    test('a group update an ingest reports carries every leave on at once, '
        'past the waits', () async {
      const groupUpdate = LocationEventResult(
        kind: LocationEventKind.groupUpdate,
        mlsGroupId: [9, 9],
        epoch: 3,
      );
      final circle = TestCircleFactory.createCircle(mlsGroupId: const [9, 9]);
      final circles = MockCircleService(circles: [circle])
        ..decryptLocationResults = [
          [groupUpdate],
        ];
      final fake = _FakeMaintenanceService();
      final container = _containerWith(
        fake,
        circleService: circles,
        extra: [
          relayServiceProvider.overrideWithValue(
            MockRelayService(groupMessages: const ['{"id":"e","kind":445}']),
          ),
          identityServiceProvider.overrideWithValue(_NoIdentityService()),
        ],
      );
      addTearDown(container.dispose);

      await container
          .read(locationSharingServiceProvider)
          .fetchMemberLocations(circle: circle);
      await pumpEventQueue();

      expect(fake.pastWaitsAsks, [true]);
      expect(fake.leaveReads, [true]);
    });

    test("the live plane's group update carries every leave on at once, past "
        'the waits', () async {
      final circle = TestCircleFactory.createCircle(
        mlsGroupId: const [9, 9],
        nostrGroupId: const [8, 8],
      );
      final fake = _FakeMaintenanceService();
      final container = _containerWith(
        fake,
        circleService: MockCircleService(circles: [circle]),
        extra: [
          relayServiceProvider.overrideWithValue(MockRelayService()),
          identityServiceProvider.overrideWithValue(_NoIdentityService()),
        ],
      );
      addTearDown(container.dispose);

      await container
          .read(liveEventRouterProvider)
          .handleEvent(
            FfiRelayEvent(
              kind: FfiRelayEventKind.groupUpdate,
              nostrGroupId: Uint8List.fromList(const [8, 8]),
              changeNewlyAccepted: false,
            ),
          );
      await pumpEventQueue();

      expect(fake.pastWaitsAsks, [true]);
    });

    test("a carry-on the live plane's group update cannot start says so with "
        'fixed text, naming nothing', () async {
      final logs = LogCapture.install();
      addTearDown(logs.restore);
      final circle = TestCircleFactory.createCircle(
        mlsGroupId: const [9, 9],
        nostrGroupId: const [8, 8],
      );
      final container = _containerWith(
        _FakeMaintenanceService(),
        circleService: MockCircleService(circles: [circle]),
        extra: [
          relayServiceProvider.overrideWithValue(MockRelayService()),
          identityServiceProvider.overrideWithValue(_NoIdentityService()),
          maintenanceSchedulerProvider.overrideWith(
            _UnstartableCarryOnScheduler.new,
          ),
        ],
      );
      addTearDown(container.dispose);

      await container
          .read(liveEventRouterProvider)
          .handleEvent(
            FfiRelayEvent(
              kind: FfiRelayEventKind.groupUpdate,
              nostrGroupId: Uint8List.fromList(const [8, 8]),
              changeNewlyAccepted: false,
            ),
          );
      await pumpEventQueue();

      logs
        ..assertContains('[ServiceProvider] leaveCarryOn invalidation error')
        ..assertNoNeedles([
          _UnstartableCarryOnScheduler.plantedGroup,
          'wss://planted.example',
        ]);
    });

    test('a carry-on that throws says so with fixed text', () async {
      final logs = LogCapture.install();
      addTearDown(logs.restore);
      final fake = _FakeMaintenanceService()
        ..carryOnThrows = StateError(
          'circle ${'ef' * 16} at wss://planted.example',
        );
      final container = _containerWith(fake);
      addTearDown(container.dispose);

      await container
          .read(maintenanceSchedulerProvider.notifier)
          .carryOnLeavesNow(inFront: () => true);

      logs
        ..assertContains('[Maintenance] leave carry-on threw')
        ..assertNoNeedles(['ef' * 16, 'wss://planted.example']);
    });

    test('a follow-up is never armed while the app is away', () {
      final fake = _FakeMaintenanceService();
      final container = _containerWith(fake);
      addTearDown(container.dispose);
      final scheduler = container.read(maintenanceSchedulerProvider.notifier);
      binding.handleAppLifecycleStateChanged(AppLifecycleState.paused);

      scheduler.followUpLeave();

      expect(
        scheduler.leaveFollowUpArmedForTest,
        isFalse,
        reason: 'a timer armed in a paused app wakes it to carry a leave on',
      );
    });

    test("a press's follow-up asks at 15 s", () {
      fakeAsync((async) {
        final fake = _FakeMaintenanceService();
        final container = _containerWith(fake);
        final scheduler = container.read(maintenanceSchedulerProvider.notifier);
        expect(scheduler.leaveFollowUpArmedForTest, isFalse);
        scheduler.followUpLeave();
        expect(
          scheduler.leaveFollowUpArmedForTest,
          isTrue,
          reason: 'the e2e Phase 5 observable of a press answered leaving',
        );

        async.elapse(const Duration(seconds: 14));
        expect(fake.leaveReads, isEmpty);
        async.elapse(const Duration(seconds: 1));
        expect(fake.leaveReads, [true]);
        container.dispose();
      });
    });
  });

  group('MaintenanceScheduler — background burst fold (P4)', () {
    // While backgrounded on iOS the relay-list timer is not armed at all (the
    // foreground gate), so the ONLY way the task runs is a background burst
    // folding it in on the socket the publish just warmed. Two opposite ways to
    // get this wrong: fold on every burst (a reachability publish every 72-168
    // s, which is the battery cost this phase exists to remove) or never fold
    // (nobody can invite the account for the whole background window). The
    // deadline is what separates them.

    /// Puts the binding in the paused state a burst actually runs in, and
    /// restores it — the state is process-wide, so a leak would silently
    /// disarm every later test in this file.
    void background() {
      final binding = TestWidgetsFlutterBinding.ensureInitialized();
      addTearDown(
        () => binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed),
      );
      binding.handleAppLifecycleStateChanged(AppLifecycleState.paused);
    }

    final t0 = DateTime(2026, 9, 7, 12);

    test("a burst's leave carry-on hands no lifecycle read: it claims no "
        'foreground', () async {
      background();
      final fake = _FakeMaintenanceService();
      final container = _containerWith(fake, clock: () => t0);
      addTearDown(container.dispose);

      await container
          .read(maintenanceSchedulerProvider.notifier)
          .carryOnLeaves(_burstSends);

      expect(fake.leaveReads, [null]);
      expect(fake.leaveSends, [
        _permitted,
      ], reason: "each leave reads the burst's own word again");
    });

    test('a task that is not yet due is not folded in', () async {
      final fake = _FakeMaintenanceService();
      final container = _containerWith(fake, clock: () => t0);
      final notifier = container.read(maintenanceSchedulerProvider.notifier);

      // Initial deadline: +1 min.
      await notifier.runRelayListIfDue(
        t0.add(const Duration(seconds: 59)),
        _burstSends,
      );

      expect(fake.relayListCalls, 0);
    });

    test('a relay-list fold claims no foreground, even with the app '
        'resumed', () async {
      // A burst is never the foreground: its fold asks no inbox relay for
      // gift wraps, whatever the lifecycle reads when it lands.
      final binding = TestWidgetsFlutterBinding.ensureInitialized()
        ..handleAppLifecycleStateChanged(AppLifecycleState.resumed);
      final fake = _FakeMaintenanceService();
      final container = _containerWith(fake, clock: () => t0);
      addTearDown(container.dispose);

      await container
          .read(maintenanceSchedulerProvider.notifier)
          .runRelayListIfDue(t0.add(const Duration(minutes: 1)), _burstSends);

      expect(binding.lifecycleState, AppLifecycleState.resumed);
      expect(fake.relayListClaims, [false]);
      expect(fake.relayListSends, [
        _permitted,
      ], reason: "the pass reads the burst's own word");
    });

    test("the timer's own relay-list tick names nothing the background may "
        'send', () async {
      final binding = TestWidgetsFlutterBinding.ensureInitialized();
      addTearDown(
        () => binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed),
      );
      final fake = _FakeMaintenanceService();
      final container = _containerWith(fake, clock: () => t0);
      addTearDown(container.dispose);
      final scheduler = container.read(maintenanceSchedulerProvider.notifier);

      for (final state in [
        AppLifecycleState.resumed,
        AppLifecycleState.paused,
      ]) {
        binding.handleAppLifecycleStateChanged(state);
        await scheduler.triggerRelayListTickForTest();
      }

      expect(fake.relayListClaims, [true, false]);
      expect(fake.relayListSends, [null, null]);
    });

    test('a task whose deadline has passed is folded in', () async {
      final fake = _FakeMaintenanceService();
      final container = _containerWith(fake, clock: () => t0);
      final notifier = container.read(maintenanceSchedulerProvider.notifier);

      await notifier.runRelayListIfDue(
        t0.add(const Duration(minutes: 1)),
        _burstSends,
      );

      expect(fake.relayListCalls, 1);
      expect(
        fake.kpCalls,
        0,
        reason: "a KeyPackage is the foreground's alone, however overdue",
      );
    });

    test(
      'a fold does not run the task a second time before the next deadline',
      () async {
        // The deadline has to MOVE when the task runs, or every later burst in
        // the background window would republish.
        var now = t0;
        final fake = _FakeMaintenanceService();
        final container = _containerWith(fake, clock: () => now);
        final notifier = container.read(maintenanceSchedulerProvider.notifier);

        now = t0.add(const Duration(minutes: 2));
        await notifier.runRelayListIfDue(now, _burstSends);
        expect(fake.relayListCalls, 1);

        // Two more bursts, one publish interval apart. The re-armed nominal
        // deadline is 30 min ± 25 %, so 168 s later is inside it whatever the
        // jitter sampled.
        now = now.add(const Duration(seconds: 168));
        await notifier.runRelayListIfDue(now, _burstSends);
        now = now.add(const Duration(seconds: 168));
        await notifier.runRelayListIfDue(now, _burstSends);

        expect(
          fake.relayListCalls,
          1,
          reason: 'the fold must respect the deadline the tick just re-armed',
        );
      },
    );

    test('the fold never runs the subscription-health tick', () async {
      // A paused engine holds no REQ, so the health tick would probe nothing
      // and answer `paused` — a relay round trip for no information. It is
      // absent from `BurstMaintenance` by construction; this proves the fold
      // does not reach it by another route.
      final fake = _FakeMaintenanceService();
      final container = _containerWith(fake, clock: () => t0);
      final notifier = container.read(maintenanceSchedulerProvider.notifier);

      await notifier.runRelayListIfDue(
        t0.add(const Duration(minutes: 30)),
        _burstSends,
      );

      expect(fake.relayListCalls, 1);
      expect(fake.healthCalls, 0);
    });

    test('no health tick can land inside a burst', () {
      // The collision P4 has to make impossible. The engine's health tick
      // short-circuits only if `paused` is ALREADY true when it enters, and a
      // burst clears that flag from its open until its pause — so a tick
      // landing in between passes the gate, reads the mid-`connect()` pool as
      // dropped (`Terminated` counts as disconnected) and repairs it with the
      // FOREGROUND re-anchor: standing REQs, the inbox REQ's 96 h gift-wrap
      // replay keyed on this device's own pubkey, and a socket held until the
      // next burst's pause — plus a `reset_commit_activity` that can make the
      // burst's own settle return early on a burst that DID see commits.
      //
      // That race lives inside the Rust call, so a Dart-side re-read could not
      // close it. What closes it is that no health timer exists while the app
      // is away, and therefore none can fire into a burst.
      fakeAsync((async) {
        final binding = TestWidgetsFlutterBinding.ensureInitialized();
        addTearDown(
          () =>
              binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed),
        );
        final fake = _FakeMaintenanceService()
          ..relayListGate = Completer<void>();
        final container = _containerWith(
          fake,
          isIOS: true,
          backgroundSharing: true,
          clock: () => t0,
        );
        final notifier = container.read(maintenanceSchedulerProvider.notifier);

        // The pause a burst runs in, exactly as `MapShell._onPaused` leaves it.
        binding.handleAppLifecycleStateChanged(AppLifecycleState.paused);
        notifier.suspendForBackground();

        // A burst opens and reaches its maintenance fold, which is held open:
        // for the whole of this window the engine is UNPAUSED and its health
        // gate is down.
        unawaited(
          notifier.runRelayListIfDue(
            t0.add(const Duration(minutes: 2)),
            _burstSends,
          ),
        );
        async.flushMicrotasks();
        expect(
          fake.foldInFlight,
          isTrue,
          reason: 'anti-vacuity: the burst must really be open',
        );
        expect(
          notifier.healthArmedForTest,
          isFalse,
          reason: 'no health timer may exist while a burst is open',
        );

        // Longer than any burst and than several 15 min ticks.
        async
          ..elapse(const Duration(hours: 2))
          ..flushMicrotasks();
        expect(
          fake.healthCallsDuringFold,
          0,
          reason:
              'a health tick inside a burst re-anchors through the '
              'foreground path and leaves standing REQs behind it',
        );
        expect(fake.healthCalls, 0, reason: 'and none outside one either');

        fake.relayListGate!.complete();
        async.flushMicrotasks();
        expect(
          fake.foldInFlight,
          isFalse,
          reason: 'the burst really closed — the window above was bounded',
        );

        container.dispose();
      });
    });

    test(
      'a due task folded in while backgrounded arms no timer of its own',
      () async {
        // R14: a background Dart timer is a wake source, and the whole phase is
        // about removing wake sources. The tick's re-arm records the next
        // deadline and stops at the foreground gate.
        background();
        final fake = _FakeMaintenanceService();
        final container = _containerWith(fake, clock: () => t0);
        final notifier = container.read(maintenanceSchedulerProvider.notifier);
        expect(
          notifier.foregroundGatedTimersArmedForTest,
          isFalse,
          reason: 'anti-vacuity: a backgrounded launch arms none of them',
        );

        await notifier.runRelayListIfDue(
          t0.add(const Duration(minutes: 2)),
          _burstSends,
        );

        expect(fake.relayListCalls, 1);
        expect(
          notifier.foregroundGatedTimersArmedForTest,
          isFalse,
          reason:
              'the fold ran the work and armed nothing — the next burst is '
              'what brings the task back',
        );
      },
    );

    test('a fold does not overlap a tick that is already in flight', () async {
      final fake = _FakeMaintenanceService()..relayListGate = Completer<void>();
      final container = _containerWith(fake, clock: () => t0);
      final notifier = container.read(maintenanceSchedulerProvider.notifier);

      final first = notifier.runRelayListIfDue(
        t0.add(const Duration(minutes: 2)),
        _burstSends,
      );
      await pumpEventQueue();
      expect(fake.relayListCalls, 1);

      await notifier.runRelayListIfDue(
        t0.add(const Duration(minutes: 2)),
        _burstSends,
      );
      expect(
        fake.relayListCalls,
        1,
        reason: 'the fold reuses the tick, so it reuses the no-overlap guard',
      );

      fake.relayListGate!.complete();
      await first;
    });

    test('a fold after logout runs nothing', () async {
      final fake = _FakeMaintenanceService();
      final container = _containerWith(fake, clock: () => t0);
      final notifier = container.read(maintenanceSchedulerProvider.notifier)
        ..suspendForBackground();
      container.dispose();

      await notifier.runRelayListIfDue(
        t0.add(const Duration(hours: 1)),
        _burstSends,
      );

      expect(fake.relayListCalls, 0);
    });
  });
}

/// An identity service with no identity: the location service's own-pubkey
/// read finds none.
/// A scheduler whose carry-on cannot even start: the throw carries a group
/// id and a relay URL, which no log line may repeat.
class _UnstartableCarryOnScheduler extends MaintenanceSchedulerNotifier {
  static final String plantedGroup = 'cd' * 32;

  @override
  void build() {}

  @override
  Future<void> carryOnLeavesNow({
    bool Function()? inFront,
    bool pastWaits = false,
    bool migrateFirst = false,
  }) => throw StateError('group $plantedGroup at wss://planted.example');
}

class _NoIdentityService extends Fake implements IdentityService {
  @override
  Future<Identity?> getIdentity() async => null;

  @override
  Future<bool> hasIdentity() async => false;
}
