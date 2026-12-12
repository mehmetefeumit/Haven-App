/// The Android foreground service's DELIVERY-DRIVEN cadence: one platform
/// location request, aimed at the earliest due-time, publishing on its fixes.
///
/// The gates in front of the cycle are pinned in
/// `background_location_task_cycle_gates_test.dart` and the publish loop in
/// `background_location_task_publish_cycle_test.dart`. What lives here is the
/// part that decides WHEN the GNSS receiver runs, and it is invisible
/// everywhere else: a service that registered nothing, or registered for one
/// second, still publishes — it just publishes on a 30 s HIGH_ACCURACY
/// one-shot per wake and keeps the receiver busy for a map nobody is looking
/// at. The only symptom is battery, hours later, off-device.
///
/// The promises asserted here:
///
///  * a delivered fix, not a timer, is what drives a publish, and the steady
///    state costs ZERO one-shots ([FakeLocationService.oneShotRequests]);
///  * the request is (re-)aimed BEFORE anything is published, even when
///    nothing is due — otherwise the 72 s watchdog is the only thing left
///    driving the cycle, through the very one-shot this phase retires;
///  * the aim is the earliest PRE-SAMPLED due minus the fix lead, so the fix
///    arrives just before the circle needs it and the realized inter-publish
///    gap stays inside the kind-445 retention — and for a circle about to
///    publish, overdue or not, it is never closer than
///    `kLocationPublishMinInterval − kBackgroundFixLeadTime`;
///  * a re-registration's historical re-delivery of the fix just consumed
///    starts no second cycle, and an aligned aim is not re-registered — the
///    two halves of the loop breaker — unless the registration delivered a new
///    fix more than `kRegistrationSlack` after it was armed, which moves the
///    platform's own anchor off the aim it would be kept for;
///  * a fix that lands mid-cycle is published by a follow-up cycle, never
///    dropped;
///  * displacement triggers NOTHING: the service has no motion awareness and
///    must not acquire one (`INV-L-MOTION-TRIGGER-BOUNDED`, and the
///    disclosure copy that rests on it);
///  * the scoped `Haven:publish` wake lock is taken before the first gate and
///    released on every exit path, including the failing ones — except once a
///    stop is signalled, from when it is `onDestroy`'s alone to release, so a
///    publish the drain abandoned cannot unlock the teardown behind it;
///  * the publish pool is closed at the end of every cycle — the Android half
///    of the presence copy's "no socket between publishes".
library;

import 'dart:async';
import 'dart:math';

import 'package:flutter/foundation.dart' show debugPrint;
import 'package:flutter_test/flutter_test.dart';
import 'package:haven/src/constants/location.dart';
import 'package:haven/src/rust/api.dart';
import 'package:haven/src/services/background_location_manager.dart';
import 'package:haven/src/services/background_location_task.dart';
import 'package:haven/src/services/geolocator_location_service.dart';
import 'package:haven/src/services/location_service.dart'
    show LocationServiceException, Position;
import 'package:haven/src/services/publish_stagger.dart';
import 'package:shared_preferences/shared_preferences.dart';

import '../mocks/background_task_fakes.dart';

/// The schedule entry the cycle keeps for [key], if any.
DateTime? dueOfKey(BackgroundTaskHarness harness, String key) =>
    harness.handler.dueTrackerForTest.nextDueForTest[key];

/// The interval of the [n]th registration the cycle issued.
Duration registeredInterval(BackgroundTaskHarness harness, int n) {
  final profile = harness.location.capturedProfiles[n];
  if (profile is! BackgroundServiceStreamProfile) {
    fail(
      'registration $n asked for $profile — the foreground service must never '
      'take the map profile (1 m / 1 s), which is a continuous request',
    );
  }
  return profile.interval;
}

/// Asserts the [n]th registration aims a fix [kBackgroundFixLeadTime] ahead
/// of a due-time [dueIn] away, allowing only for the milliseconds the cycle
/// itself spent.
void expectAimedAt(
  BackgroundTaskHarness harness,
  int n, {
  required Duration dueIn,
  Duration slack = const Duration(seconds: 2),
}) {
  final want = dueIn - kBackgroundFixLeadTime;
  final got = registeredInterval(harness, n);
  expect(
    got,
    lessThanOrEqualTo(want),
    reason: 'the aim is measured from NOW, so it can only be shorter than '
        'the nominal $want by the time the cycle has already spent',
  );
  expect(
    got,
    greaterThan(want - slack),
    reason: 'a request $got against an expected $want is not measurement '
        'slack — the lead or the sampled interval is being applied wrongly',
  );
}

/// A stagger whose gap can be changed between cycles. The handler takes its
/// sampler once, at construction, so a test that needs a zero-gap seed and
/// then a burst-budget overrun switches the same instance.
class _SwitchableStagger extends PublishStagger {
  _SwitchableStagger()
    : super(
        rng: Random(1),
        minGap: Duration.zero,
        maxGap: Duration.zero,
        maxSpread: Duration.zero,
      );

  Duration gap = Duration.zero;

  @override
  Duration sampleGap({int totalPublishes = 2}) => gap;
}

/// A clock a test moves by hand, for the handler and the platform alike.
class _ManualClock {
  _ManualClock(this.now);

  DateTime now;

  DateTime call() => now;
}

/// The markers `_publishCycle` prints around a platform read, VERBATIM.
///
/// `tooling/e2e/ci/run-b1-fgs-publish.sh` times the gap between them to tell a
/// one-shot that was ANSWERED from one that ran out into
/// `getLastKnownPosition()` — the only difference between background sharing
/// surviving with no fix available and only looking as if it does. A silent
/// re-wording here takes that oracle's evidence away, so the text is pinned.
const String _coldAsk = '[BackgroundTask] cold fix: asking the platform';
const String _coldInHand = '[BackgroundTask] cold fix: in hand';

/// Runs the recovery timer a stream error scheduled, and awaits whatever cycle
/// it started.
///
/// [pumpEventQueue] advances no clock — it hops the event queue — so a recovery
/// that did not take the injected
/// [BackgroundLocationTaskHandler.streamErrorRearmDelay] (a hard-coded wait, or
/// one left to the watchdog) never runs inside it. That is what makes the
/// assertions after it about the re-arm and not about the pump.
Future<void> _settleRearm(BackgroundTaskHarness harness) async {
  await pumpEventQueue();
  final cycle = harness.handler.inFlightPublishForTest;
  if (cycle != null) await cycle;
}

/// Captures `debugPrint` output for the current test, restoring the original
/// in a tear-down. Returns the live log list.
List<String?> _captureDebugPrint() {
  final log = <String?>[];
  final original = debugPrint;
  debugPrint = (String? message, {int? wrapWidth}) => log.add(message);
  addTearDown(() => debugPrint = original);
  return log;
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  late FakeWakeLockChannel lock;

  setUp(() {
    SharedPreferences.setMockInitialValues(backgroundOwnsPublishingPrefs());
    lock = FakeWakeLockChannel();
  });

  tearDown(() => lock.detach());

  /// A harness whose first cycle is fed by the S+ historical delivery, i.e.
  /// the steady state after a handoff on a modern device.
  Future<BackgroundTaskHarness> deliveringHarness({
    int circles = 1,
    int jitteredSecs = 100,
    PublishStagger? stagger,
  }) async {
    final harness = await BackgroundTaskHarness.start(
      circles: [for (var i = 1; i <= circles; i++) circleFixture(seed: i)],
      events: FakeLocationEventService(jitteredSecs: jitteredSecs),
      stagger: stagger,
    );
    harness.location.historicalFix = freshFix();
    return harness;
  }

  group('the cadence rides deliveries, not the watchdog', () {
    test('a delivered fix drives the cycle without a one-shot', () async {
      final circle = circleFixture(seed: 1);
      final harness = await BackgroundTaskHarness.start(
        circles: [circle],
        events: FakeLocationEventService(jitteredSecs: 100),
      );
      harness.location.historicalFix = freshFix();

      // Cycle 1: the handoff. It registers, the provider answers with its
      // cached last location, and that fix is what gets published.
      await harness.tick(DateTime.now());
      expect(harness.manager.sealCalls, hasLength(1));

      // Cycle 2: a genuine delivery at the circle's next due-time.
      harness.handler.dueTrackerForTest.markBurstPublished(
        [scheduleKeyOf(circle)],
        DateTime.now(),
      );
      await harness.deliverFix(freshFix(latitude: 40.7128, longitude: -74));

      expect(harness.manager.sealCalls, hasLength(2));
      expect(
        harness.manager.sealCalls.last.latitude,
        40.7128,
        reason: 'the publish carries the fix that woke it, not a re-read',
      );
      expect(
        harness.location.oneShotRequests,
        0,
        reason: 'the 30 s HIGH_ACCURACY one-shot is what this phase retires; '
            'a steady state that still pays one per publish saves nothing',
      );
      expect(
        harness.location.fixRequests,
        2,
        reason: 'the cycle must keep going through getCurrentLocation() — it '
            'is the one access-gated coordinate producer',
      );
    });

    test('a re-delivered fix with an identical timestamp runs no second '
        'cycle', () async {
      final harness = await deliveringHarness();
      await harness.tick(DateTime.now());
      final published = harness.manager.sealCalls.length;
      final fix = freshFix();
      harness.handler.dueTrackerForTest.markBurstPublished(
        [scheduleKeyOf(circleFixture(seed: 1))],
        DateTime.now(),
      );
      await harness.deliverFix(fix);
      expect(harness.manager.sealCalls.length, published + 1);

      // The circle is due AGAIN, so the only thing standing between the
      // replay and a second kind-445 carrying the identical coordinate is the
      // dedupe — and the roster read is what tells a cycle that ran and found
      // nothing from no cycle at all.
      harness.handler.dueTrackerForTest.markBurstPublished(
        [scheduleKeyOf(circleFixture(seed: 1))],
        DateTime.now(),
      );
      final cycles = harness.manager.rosterReads;

      // Every re-registration re-delivers the fix just consumed (S+
      // historical delivery). Without the timestamp dedupe that is one
      // spurious cycle per registration, forever.
      await harness.deliverFix(fix);

      expect(
        harness.manager.sealCalls.length,
        published + 1,
        reason: 'the same fix must not be published twice',
      );
      expect(
        harness.manager.rosterReads,
        cycles,
        reason: 'a replay carries no new information, so it must not cost a '
            'cycle at all — not even one that reads the roster and returns',
      );
      expect(harness.location.oneShotRequests, 0);
    });

    test('a delivery with nothing due publishes nothing and keeps the '
        'registration', () async {
      final harness = await deliveringHarness();
      await harness.tick(DateTime.now());
      final registrations = harness.location.capturedProfiles.length;

      await harness.deliverFix(freshFix());

      expect(
        harness.manager.sealCalls,
        hasLength(1),
        reason: 'the circle is armed 100 s out; a fix arriving early is '
            'consumed silently, not published',
      );
      expect(
        harness.location.capturedProfiles,
        hasLength(registrations),
        reason: 'the aim did not move, so re-registering would only cost a '
            'cancel + listen and another historical re-delivery',
      );
    });

    test('a circle whose routing id rotates keeps the schedule it had',
        () async {
      final harness = await deliveringHarness();
      await harness.tick(DateTime.now());
      final due = Map.of(harness.handler.dueTrackerForTest.nextDueForTest);

      harness.manager.circles = [circleFixture(seed: 1, routedAs: 7)];
      await harness.deliverFix(freshFix());

      expect(
        harness.manager.sealCalls,
        hasLength(1),
        reason: 'a rotated circle read as a new one is due at once',
      );
      expect(harness.handler.dueTrackerForTest.nextDueForTest, due);
    });

    test('a delivery that finds a circle due within the horizon publishes '
        'only that circle', () async {
      final one = circleFixture(seed: 1);
      final two = circleFixture(seed: 2);
      final harness = await BackgroundTaskHarness.start(
        circles: [one, two],
        events: FakeLocationEventService(jitteredSecs: 100),
      );
      harness.location.historicalFix = freshFix();
      await harness.tick(DateTime.now());
      expect(harness.manager.sealCalls, hasLength(2));

      // Circle one comes due; circle two stays 100 s out.
      harness.handler.dueTrackerForTest.markBurstPublished(
        [scheduleKeyOf(one)],
        DateTime.now(),
      );
      await harness.deliverFix(freshFix());

      expect(harness.manager.sealCalls, hasLength(3));
      expect(
        hexOf(harness.manager.sealCalls.last.mlsGroupId),
        hexOf(one.circle.mlsGroupId),
        reason: 'a shared fix must not collapse two circles onto one publish '
            'instant — the decorrelation the per-circle schedule exists for',
      );
    });

    test('a large displacement between two deliveries publishes nothing '
        'early', () async {
      // The foreground service has NO motion awareness and must not acquire
      // one: `INV-L-MOTION-TRIGGER-BOUNDED` says the extra motion-triggered
      // publish exists only in the UI isolate, and the disclosure copy is
      // written against that bound.
      final harness = await deliveringHarness();
      await harness.tick(DateTime.now());
      final publishes = harness.manager.sealCalls.length;

      // ~9000 km, far past kMotionTriggerDistanceMeters, inside one cadence.
      await harness.deliverFix(freshFix(latitude: 51.5, longitude: -0.12));
      await harness.deliverFix(freshFix(latitude: -33.86, longitude: 151.2));

      expect(
        harness.manager.sealCalls.length,
        publishes,
        reason: 'distance must not be a publish trigger in this isolate — a '
            'displacement-driven kind-445 is an activity-level leak the copy '
            'does not disclose for the background service',
      );
    });
  });

  group('the registration is aimed before anything is published', () {
    test('the registration is re-issued to the earliest pre-sampled due '
        'BEFORE the first publish', () async {
      final harness = await deliveringHarness();
      int? registrationsAtFirstEncrypt;
      harness.manager.sealOutcome = (id) {
        registrationsAtFirstEncrypt ??=
            harness.location.capturedProfiles.length;
        return harness.manager.sealedOutcomeFor(id);
      };

      await harness.tick(DateTime.now());

      expect(
        registrationsAtFirstEncrypt,
        1,
        reason: 'a publish can sit on a relay ladder for tens of seconds, and '
            'a teardown can cut the cycle short; the cadence has to already '
            'be armed by then or it is lost with the cycle',
      );
      expectAimedAt(harness, 0, dueIn: const Duration(seconds: 100));
    });

    test('a circle published overdue is aimed from its publish, never from '
        'its past due-time', () async {
      // CI run 34511084722: the registration went silent, the watchdog found
      // the circle overdue, and planning its publish AT that past due-time
      // aimed the request for it that much early — down to the 31 s floor.
      // The fix it bought arrived with nothing due: one acquisition and one
      // wake for nothing, then a second, shorter registration.
      final harness = await deliveringHarness();
      final base = DateTime.now();
      await harness.tick(base);

      harness.handler.dueTrackerForTest.markBurstPublished(
        [scheduleKeyOf(circleFixture(seed: 1))],
        DateTime.now().subtract(kBackgroundRepeatInterval),
      );
      final silent = base.add(kStreamPositionMaxAge * 2);
      harness.location.clock = () => silent;
      await harness.tick(silent);

      expect(harness.manager.sealCalls, hasLength(2));
      expectAimedAt(harness, 1, dueIn: const Duration(seconds: 100));
    });

    test('the shortest sampled interval is aimed no closer than '
        'kLocationPublishMinInterval − kBackgroundFixLeadTime', () async {
      // The platform is handed whole milliseconds (`inMilliseconds`
      // truncates), so an aim even microseconds short of J − lead — planned
      // from a due-time the cycle has already passed, or measured from a
      // clock read later than the plan's — reaches it as 61 999 ms at J = 72:
      // under the floor promised for a circle just published, and under the
      // B1 lane's oracle.
      final harness = await deliveringHarness(
        jitteredSecs: kLocationPublishMinInterval.inSeconds,
      );

      await harness.tick(DateTime.now());

      expect(harness.manager.sealCalls, hasLength(1));
      expect(
        registeredInterval(harness, 0),
        greaterThanOrEqualTo(
          kLocationPublishMinInterval - kBackgroundFixLeadTime,
        ),
        reason: 'INV-L-ANDROID-BACKGROUND-SINGLE-GNSS-REQUEST',
      );
    });

    test('a tick with nothing due from Idle registers for the earliest due '
        'and never one-shots', () async {
      final harness = await deliveringHarness();
      await harness.tick(DateTime.now());
      expect(harness.location.capturedProfiles, hasLength(1));

      // The provider drops the request (a revoked provider, an unbound plugin
      // service): the isolate is back to Idle with every circle armed ~100 s
      // out. Nothing is due, so a cycle that only registered when it had
      // something to publish would leave the watchdog to drive sharing
      // through the one-shot it just retired.
      harness.location.failStream(Exception('provider disabled'));
      await harness.tick(DateTime.now().add(const Duration(seconds: 10)));

      expect(
        harness.location.capturedProfiles,
        hasLength(2),
        reason: 'the registration must be re-armed even with nothing due',
      );
      expectAimedAt(harness, 1, dueIn: const Duration(seconds: 100));
      expect(
        harness.manager.sealCalls,
        hasLength(1),
        reason: 'nothing was due, so nothing more was published',
      );
      expect(
        harness.location.oneShotRequests,
        0,
        reason: 'a nothing-due cycle returns before it collects at all',
      );
    });

    test('an aligned registration is never re-issued', () async {
      final harness = await deliveringHarness();
      await harness.tick(DateTime.now());
      expect(harness.location.capturedProfiles, hasLength(1));

      for (var i = 0; i < 3; i++) {
        await harness.deliverFix(freshFix(latitude: 51.0 + i));
      }

      expect(
        harness.location.capturedProfiles,
        hasLength(1),
        reason: 'a re-registration re-delivers the fix just consumed, which '
            'would drive another cycle, which would re-register: the '
            'alignment slack is the loop breaker',
      );
    });

    test('a failed publish leaves the circle due and shortens the '
        'registration to the retry cadence', () async {
      final harness = await deliveringHarness();
      harness.relay.publishError = Exception('relay refused');

      final base = DateTime.now();
      await harness.tick(base);

      expect(
        dueOfKey(harness, scheduleKeyOf(circleFixture(seed: 1))),
        isNotNull,
      );
      expect(
        dueOfKey(
          harness,
          scheduleKeyOf(circleFixture(seed: 1)),
        )!.isAfter(base.add(const Duration(seconds: 1))),
        isFalse,
        reason: 'a failed publish is not a publish: the circle stays due',
      );
      expect(
        harness.location.capturedProfiles,
        hasLength(2),
        reason: 'the first aim was the optimistic ~90 s one; a failure has to '
            'pull the retry back in, or the next attempt waits a full '
            'jittered interval instead of the watchdog period',
      );
      expectAimedAt(
        harness,
        1,
        dueIn: kBackgroundRepeatInterval,
      );
      expect(
        registeredInterval(harness, 1),
        kBackgroundRepeatInterval - kBackgroundFixLeadTime,
        reason: 'exactly, not a millisecond under: the platform receives '
            'whole milliseconds, and the B1 lane bounds every registration '
            'after the first publish at this value',
      );
    });

    test('the registration is armed within the horizon surplus of the '
        'delivery that triggered it', () async {
      // The arithmetic bound: a fix is asked for `lead` before the due-time,
      // and `dueKeysUpTo` only looks `horizon` ahead — so a registration
      // issued more than `horizon - lead` after its triggering delivery aims
      // the NEXT fix outside the window that would select the circle it is
      // for. What makes it hold is placement, not speed: the two steps whose
      // own budgets each exceed the surplus on their own — the one-shot
      // (`kOneShotLocationTimeout`) and the publish burst
      // (`kPublishStaggerMaxSpread`) — both sit AFTER it.
      const surplus = Duration(seconds: 20);
      expect(kBackgroundFixHorizon - kBackgroundFixLeadTime, surplus);
      expect(kOneShotLocationTimeout, greaterThan(surplus));
      expect(kPublishStaggerMaxSpread, greaterThan(surplus));

      final harness = await deliveringHarness();
      await harness.tick(DateTime.now());
      harness.handler.dueTrackerForTest.markBurstPublished(
        [scheduleKeyOf(circleFixture(seed: 1))],
        DateTime.now(),
      );
      // A different interval for the next cadence, so the aim genuinely moves
      // and the re-registration this test measures actually happens.
      harness.events.jitteredSecs = 160;

      var registrationsAtFix = -1;
      var registrationsAtEncrypt = -1;
      harness.location.onGetCurrentLocation = () =>
          registrationsAtFix = harness.location.capturedProfiles.length;
      harness.manager.sealOutcome = (id) {
        registrationsAtEncrypt = harness.location.capturedProfiles.length;
        return harness.manager.sealedOutcomeFor(id);
      };

      final deliveredAt = DateTime.now();
      await harness.deliverFix(freshFix());
      final armedWithin = DateTime.now().difference(deliveredAt);

      expect(harness.location.capturedProfiles, hasLength(2));
      expect(
        registrationsAtFix,
        2,
        reason: 'the fix read can block for kOneShotLocationTimeout, which '
            'alone exceeds the surplus',
      );
      expect(
        registrationsAtEncrypt,
        2,
        reason: 'the publish burst can spend kPublishStaggerMaxSpread, which '
            'alone exceeds the surplus',
      );
      expect(
        armedWithin,
        lessThan(surplus),
        reason: 'measured end to end, so a future step inserted above the '
            'registration and slow only in production still has to justify '
            'itself here',
      );
    });

    test('an eligible roster that empties cancels the registration', () async {
      final harness = await deliveringHarness();
      await harness.tick(DateTime.now());
      expect(harness.location.streamListeners, 1);

      harness.manager.circles = [];
      await harness.deliverFix(freshFix());

      expect(
        harness.location.streamListeners,
        0,
        reason: 'no circle can ever be published to, so keeping the receiver '
            'scheduled buys the user nothing but drain',
      );
    });
  });

  group('a fix delivered mid-cycle is not lost', () {
    /// Two circles, both due, with a burst budget that only fits the first —
    /// so the second is STILL due when the cycle ends, which is the state a
    /// follow-up has to serve.
    ///
    /// Seeded with a zero-gap stagger and widened afterwards, exactly as
    /// `background_location_task_publish_cycle_test.dart` does: the seed has
    /// to put both circles inside the fix horizon, and only then may the gap
    /// exceed the spread.
    Future<(BackgroundTaskHarness, _SwitchableStagger)> deferringHarness()
    async {
      final stagger = _SwitchableStagger();
      final harness = await BackgroundTaskHarness.start(
        circles: [circleFixture(seed: 1), circleFixture(seed: 2)],
        events: FakeLocationEventService(jitteredSecs: 100),
        stagger: stagger,
      );
      harness.location.historicalFix = freshFix();
      await harness.tick(DateTime.now());
      stagger.gap = kPublishStaggerMaxSpread + const Duration(seconds: 1);
      for (final seed in [1, 2]) {
        harness.handler.dueTrackerForTest.markBurstPublished(
          [scheduleKeyOf(circleFixture(seed: seed))],
          DateTime.now(),
        );
      }
      return (harness, stagger);
    }

    test('a fix delivered mid-cycle is consumed by a follow-up cycle, never '
        'lost', () async {
      final (harness, _) = await deferringHarness();
      final seeded = harness.manager.sealCalls.length;
      final second = freshFix(latitude: 40.7128, longitude: -74);
      harness.relay.onPublish = (_) {
        harness.relay.onPublish = null;
        harness.location.deliverFix(second);
      };

      await harness.deliverFix(freshFix(latitude: 51.5, longitude: -0.12));

      expect(
        harness.manager.sealCalls.length,
        seeded + 2,
        reason: 'the burst budget deferred the second circle; the fix that '
            'landed mid-cycle is what a follow-up publishes it from',
      );
      expect(
        harness.manager.sealCalls.last.latitude,
        40.7128,
        reason: 'the follow-up published the PENDING fix, not a re-read of '
            'the one the first cycle already used',
      );
      expect(
        harness.location.oneShotRequests,
        0,
        reason: 'a follow-up that one-shots has lost the fix it was for',
      );
    });

    test('with no delivery mid-cycle the deferred circle waits for the next '
        'one', () async {
      // The control for the test above: the follow-up must be caused by the
      // pending FIX, not by the deferral on its own.
      final (harness, _) = await deferringHarness();
      final seeded = harness.manager.sealCalls.length;

      await harness.deliverFix(freshFix(latitude: 51.5, longitude: -0.12));

      expect(harness.manager.sealCalls.length, seeded + 1);
    });

    test('a follow-up cycle dedupes the historical re-delivery of the '
        'pending fix', () async {
      final (harness, _) = await deferringHarness();
      final second = freshFix(latitude: 40.7128, longitude: -74);
      harness.relay.onPublish = (_) {
        harness.relay.onPublish = null;
        harness.location.deliverFix(second);
      };
      await harness.deliverFix(freshFix(latitude: 51.5, longitude: -0.12));
      final publishes = harness.manager.sealCalls.length;

      // The follow-up's own re-registration replays that same fix.
      await harness.deliverFix(second);

      expect(
        harness.manager.sealCalls.length,
        publishes,
        reason: 'without recording the pending fix as consumed, every '
            're-registration costs one spurious nothing-due cycle',
      );
    });
  });

  group('the first cycle after a handoff', () {
    test('waits the production constant, not whatever a test set', () {
      // The wait is shortened by the harness so an undelivered cycle costs
      // the suite nothing. Nothing else would notice if the seam's default
      // drifted away from the constant, and a production wait of zero would
      // put the 30 s one-shot back on every handoff.
      expect(
        BackgroundLocationTaskHandler().firstDeliveryWait,
        kFirstDeliveryWait,
      );
    });

    test('awaits the historical delivery and needs no one-shot', () async {
      final harness = await deliveringHarness();

      await harness.tick(DateTime.now());

      expect(harness.manager.sealCalls, hasLength(1));
      expect(
        harness.location.oneShotRequests,
        0,
        reason: "the FGS isolate has its own service, so the map's warm fix "
            'is not in its cache; on S+ the registration itself answers with '
            "the provider's last location within milliseconds",
      );
    });

    test('without a historical delivery the first cycle one-shots once',
        () async {
      // API 23-30: no historical delivery exists, so the wait lapses and the
      // fallback runs — exactly as it always did.
      final harness = await BackgroundTaskHarness.start(
        circles: [circleFixture(seed: 1)],
        events: FakeLocationEventService(jitteredSecs: 100),
      );

      await harness.tick(DateTime.now());

      expect(harness.manager.sealCalls, hasLength(1));
      expect(
        harness.location.oneShotRequests,
        1,
        reason: 'once, never twice: a second acquisition per cycle is the '
            'cost this phase exists to remove',
      );
    });
  });

  group('the watchdog only covers what a delivery cannot', () {
    test('the watchdog with a fresh delivery touches nothing', () async {
      final harness = await deliveringHarness();
      await harness.tick(DateTime.now());
      final registrations = harness.location.capturedProfiles.length;
      final fixes = harness.location.fixRequests;

      await harness.tick(DateTime.now().add(const Duration(seconds: 72)));

      expect(harness.manager.sealCalls, hasLength(1));
      expect(harness.location.capturedProfiles, hasLength(registrations));
      expect(
        harness.location.fixRequests,
        fixes,
        reason: 'a delivering registration IS the cadence; a watchdog that '
            'ran a cycle anyway would re-introduce the 72 s poll',
      );
    });

    test('a tick that finds nothing to do leaves the cadence alive', () async {
      // The third input the test above never performs. `onRepeatEvent` records
      // the future it starts as THE in-flight cycle, and this no-op return
      // never reaches the method that clears that record — so a field left
      // pointing at a COMPLETED future makes every later tick, delivery and
      // handoff signal read "a cycle is already running" and return. The
      // symptom is the one this service exists not to have: one publish per
      // backgrounding, then silence, on the ordinary healthy path.
      final harness = await deliveringHarness();
      await harness.tick(DateTime.now());
      expect(harness.manager.sealCalls, hasLength(1));

      await harness.tick(DateTime.now().add(const Duration(seconds: 72)));

      // A circle comes due and the registration delivers for it, exactly as
      // the steady state does 100 s after the publish above.
      harness.handler.dueTrackerForTest.markBurstPublished(
        [scheduleKeyOf(circleFixture(seed: 1))],
        DateTime.now(),
      );
      await harness.deliverFix(freshFix());

      expect(
        harness.manager.sealCalls,
        hasLength(2),
        reason: 'a tick that had nothing to do must leave the isolate able to '
            'publish the next delivery — a latched single-flight field stops '
            'background sharing silently, ~72 s after it starts',
      );
    });

    test('the watchdog after kStreamPositionMaxAge of silence takes the '
        'one-shot fallback and re-registers', () async {
      // Indoors on a GNSS-only device the platform hibernates the provider
      // and its retry alarms wake nothing, so this is the ONLY thing that
      // publishes — which is why the plugin's permanent wake lock stays.
      final harness = await deliveringHarness();
      final base = DateTime.now();
      await harness.tick(base);
      expect(harness.location.oneShotRequests, 0);

      // The circle comes due during the silence, and the cached fix ages out
      // of kStreamPositionMaxAge while nothing is delivered.
      harness.handler.dueTrackerForTest.markBurstPublished(
        [scheduleKeyOf(circleFixture(seed: 1))],
        DateTime.now(),
      );
      final silent = base.add(kStreamPositionMaxAge * 2);
      harness.location.clock = () => silent;
      await harness.tick(silent);

      expect(
        harness.manager.sealCalls,
        hasLength(2),
        reason: 'the circle came due during the silence and must still be '
            'published, from the last known position if need be',
      );
      expect(
        harness.location.oneShotRequests,
        1,
        reason: 'the cached fix aged out, so the cycle falls through to the '
            'one-shot chain — the fallback the one-shot survives for',
      );
      expect(
        harness.location.capturedProfiles,
        hasLength(2),
        reason: 'a silent registration is re-issued, not trusted',
      );
    });

    test('a stream error re-arms the registration instead of latching Idle',
        () async {
      final harness = await deliveringHarness();
      final base = DateTime.now();
      await harness.tick(base);

      harness.location.failStream(Exception('provider disabled'));

      // Well inside kStreamPositionMaxAge: the ERROR, not staleness, is what
      // this tick has to act on. Without it the isolate would sit Armed on a
      // dead registration until the freshness window expired.
      await harness.tick(base.add(const Duration(seconds: 10)));

      expect(harness.location.capturedProfiles, hasLength(2));
      expect(harness.location.streamListeners, 1);
    });
  });

  group('a registration the platform kills is re-armed promptly', () {
    // The wedge this group exists for, measured: in CI run 35950857266 Play
    // services reaped its own persistent process to reload a configuration, the
    // FGS's stream reported `LocationServiceDisabledException` 1 s later, and
    // the isolate then sat on a dead registration for 67 s until the watchdog
    // noticed. Two publishes reached the relay in that proof window and NEITHER
    // was delivery-driven: the cadence P2a promises had silently degraded to
    // the cache-miss fallback the watchdog exists to be. Nothing in the app
    // said so, which is the signature of the FA wedge class.

    test('a stream error re-arms without waiting for a watchdog tick, and the '
        'next delivery on the new registration publishes', () async {
      final harness = await deliveringHarness();
      await harness.tick(DateTime.now());
      expect(harness.location.capturedProfiles, hasLength(1));
      expect(harness.manager.sealCalls, hasLength(1));

      final log = _captureDebugPrint();
      harness.location.failStream(Exception('provider process died'));
      await _settleRearm(harness);

      expect(
        harness.location.capturedProfiles,
        hasLength(2),
        reason: 'no tick was fired, so a second registration here can only '
            'have come from the error itself — which is the whole point: the '
            'watchdog is up to kBackgroundRepeatInterval away, and until it '
            'arrives the delivery-driven cadence is dead',
      );
      expect(harness.location.streamListeners, 1);
      expect(
        log,
        contains('[BackgroundTask] cycle trigger=stream-error'),
        reason: 'the B1 oracle classifies cycles by this marker; a recovery '
            'that announced itself as a delivery would be counted as one',
      );

      // The circle comes due and the RE-ARMED registration is what serves it.
      harness.handler.dueTrackerForTest.markBurstPublished(
        [scheduleKeyOf(circleFixture(seed: 1))],
        DateTime.now(),
      );
      await harness.deliverFix(freshFix(latitude: 40.7128, longitude: -74));

      expect(harness.manager.sealCalls, hasLength(2));
      expect(
        harness.manager.sealCalls.last.latitude,
        40.7128,
        reason: "the publish rides the recovered registration's own delivery "
            '— not a one-shot the watchdog paid for later',
      );
      expect(
        harness.location.oneShotRequests,
        0,
        reason: 'a recovery that restored the cadence costs no acquisition '
            'beyond the one the circle was going to need anyway',
      );
    });

    // The B1 cadence oracle's anchor, pinned in the marker's own text. On S+
    // the platform measures a new request's first delivery from its last
    // location, not from the registration, so a recovery armed 13 s after the
    // fix it follows delivers ~13 s before its own ask runs out (CI run
    // 46116377002). The oracle reads that age off this line, and only as an
    // offset: an instant here would be a Rule-15 breach.
    test('the registration marker carries the age of the newest fix in hand, '
        'as an offset', () async {
      final base = DateTime.now();
      var now = base;
      final harness = await deliveringHarness();
      harness.handler.clockForTest = () => now;
      harness.location.clock = () => now;
      harness.location.historicalFix = freshFix(at: base);
      final log = _captureDebugPrint();

      // Armed BEFORE the cycle's first fix arrives: nothing is in hand yet.
      await harness.tick(base);
      expect(harness.manager.sealCalls, hasLength(1));
      expect(
        log,
        contains('[BackgroundTask] registration armed (90s, fix none)'),
      );

      // A delivery with nothing due publishes nothing and re-arms nothing,
      // but the platform measures the next delivery from it all the same.
      now = base.add(const Duration(seconds: 5));
      await harness.deliverFix(freshFix(at: now));
      expect(harness.manager.sealCalls, hasLength(1));
      expect(harness.location.capturedProfiles, hasLength(1));

      now = base.add(const Duration(seconds: 18, milliseconds: 400));
      harness.location.failStream(Exception('provider process died'));
      await _settleRearm(harness);

      expect(
        log.last,
        '[BackgroundTask] registration armed (71s, fix -13s)',
        reason: 'the recovery re-aims at the same target (71.6 s left) and '
            'the fix it follows was taken 13.4 s earlier; whole seconds, '
            'truncated toward zero, so the oracle never over-credits the age',
      );
    });

    test('a fix the cycle acquired itself is an anchor too, and an older '
        'answer never moves the anchor back', () async {
      final base = DateTime.now();
      var now = base;
      final harness = await deliveringHarness();
      harness.handler.clockForTest = () => now;
      harness.location.clock = () => now;
      harness.location.historicalFix = freshFix(at: base);
      await harness.tick(base);
      expect(harness.manager.sealCalls, hasLength(1));

      // The circle is overdue and the registration silent past
      // kStreamPositionMaxAge, so the watchdog re-issues it and the one-shot
      // chain answers with a last-known position months older than the fix
      // already in hand — the provider caches what it last produced, and that
      // older answer is not where it measures from.
      now = base.add(const Duration(seconds: 200));
      final log = _captureDebugPrint();
      await harness.tick(now);
      expect(harness.location.oneShotRequests, 1);
      expect(harness.manager.sealCalls, hasLength(2));
      expect(
        log,
        contains('[BackgroundTask] registration armed (90s, fix -200s)'),
      );

      now = base.add(const Duration(seconds: 210));
      harness.location.failStream(Exception('provider process died'));
      await _settleRearm(harness);
      expect(log.last, '[BackgroundTask] registration armed (80s, fix -210s)');
    });

    test('a one-shot fix taken with nothing delivered is the anchor', () async {
      final base = DateTime.now();
      var now = base;
      final harness = await BackgroundTaskHarness.start(
        circles: [circleFixture(seed: 1)],
        events: FakeLocationEventService(jitteredSecs: 100),
        location: FakeLocationService(
          fix: () async =>
              freshFix(at: base.subtract(const Duration(seconds: 3))),
        ),
      );
      harness.handler.clockForTest = () => now;
      harness.location.clock = () => now;
      await harness.tick(base);
      expect(harness.location.oneShotRequests, 1);
      expect(harness.manager.sealCalls, hasLength(1));

      final log = _captureDebugPrint();
      now = base.add(const Duration(seconds: 10));
      harness.location.failStream(Exception('provider process died'));
      await _settleRearm(harness);
      expect(log.last, '[BackgroundTask] registration armed (80s, fix -13s)');
    });

    test('the recovery cycle publishes nothing that is not due', () async {
      final harness = await deliveringHarness();
      await harness.tick(DateTime.now());
      final publishes = harness.manager.sealCalls.length;
      final fixes = harness.location.fixRequests;

      harness.location.failStream(Exception('provider process died'));
      await _settleRearm(harness);

      expect(
        harness.location.capturedProfiles,
        hasLength(2),
        reason: 'the anti-vacuity half: everything below is about what a '
            'recovery cycle did NOT do, which is worthless if none ran',
      );
      expect(
        harness.manager.sealCalls,
        hasLength(publishes),
        reason: 'the circle is armed 100 s out; a recovery is a re-aim, not a '
            'publish trigger, or every provider hiccup would spend an extra '
            'kind-445 and pull the decorrelated schedule forward',
      );
      expect(
        harness.location.fixRequests,
        fixes,
        reason: 'nothing due means the cycle returns above the one gated '
            'coordinate producer — it never collects at all',
      );
      expect(harness.location.oneShotRequests, 0);
    });

    test('the recovery re-aims at the SAME due instant, never under the '
        'platform floor', () async {
      final harness = await deliveringHarness();
      await harness.tick(DateTime.now());
      expectAimedAt(harness, 0, dueIn: const Duration(seconds: 100));

      harness.location.failStream(Exception('provider process died'));
      await _settleRearm(harness);

      expect(harness.location.capturedProfiles, hasLength(2));
      expectAimedAt(harness, 1, dueIn: const Duration(seconds: 100));
      expect(
        registeredInterval(harness, 1),
        greaterThanOrEqualTo(kMinFixRequestInterval),
        reason: 'a recovery asks for the REMAINDER of an interval already at '
            'least kLocationPublishMinInterval long, so it can legitimately '
            'sit below the 62 s steady-state figure — but never below the '
            'platform floor, which is not a cadence choice',
      );
    });

    test('a registration the platform ENDS is re-armed the same way, and says '
        'so', () async {
      // `onDone`, not `onError`: a provider that is removed rather than failed
      // completes the stream. The isolate is then Idle with a schedule it can
      // no longer serve, and only this or the watchdog can say so.
      final harness = await deliveringHarness();
      await harness.tick(DateTime.now());
      expect(harness.location.streamListeners, 1);

      final log = _captureDebugPrint();
      harness.location.endStream();
      await _settleRearm(harness);

      expect(harness.location.capturedProfiles, hasLength(2));
      expect(harness.location.streamListeners, 1);
      expect(
        log,
        contains('[BackgroundTask] fix stream closed'),
        reason: 'this path reports no error, so without its own line the B1 '
            "lane's triage reads a done-driven recovery as a cycle nothing "
            'asked for',
      );
    });

    test('an error below the registration step still gets its recovery, after '
        'the cycle', () async {
      // The error lands DURING the publish burst — past step 7c, so the cycle
      // in flight has already re-armed for a schedule that no longer exists and
      // will not re-arm again. Standing the recovery down for "a cycle is
      // running" would drop it for good: the allowance is already spent, and
      // only a NEW fix restores it — which cannot arrive on a registration
      // nothing is going to replace. Silent, indefinite, and exactly the wedge
      // this whole mechanism exists to close.
      final harness = await deliveringHarness();
      var failed = false;
      harness.relay.onPublish = (_) {
        if (failed) return;
        failed = true;
        harness.location.failStream(Exception('provider process died'));
      };
      // The cycle is PARKED in its fetch step, so "the recovery timer fired
      // while a cycle was in flight" is an ordering the test establishes rather
      // than one it hopes for. Awaiting the tick instead would let the cycle
      // finish first on some schedulings and the hole would go unexercised.
      final parked = Completer<void>();
      harness.sharing.onFetch = (_) => parked.future;

      final cycle = harness.tick(DateTime.now());
      await pumpEventQueue();
      expect(harness.manager.sealCalls, hasLength(1));
      expect(
        harness.handler.inFlightPublishForTest,
        isNotNull,
        reason: 'the park must hold, or the timer below fires with no cycle in '
            'flight and this test asserts the easy case',
      );
      final registrations = harness.location.capturedProfiles.length;

      parked.complete();
      await cycle;
      await _settleRearm(harness);

      expect(
        harness.location.capturedProfiles,
        hasLength(registrations + 1),
        reason: 'the recovery waits for the cycle it cannot interrupt, then '
            'runs — once',
      );
      expect(harness.location.streamListeners, 1);
    });

    test('a second error on the re-armed registration waits for the watchdog',
        () async {
      final harness = await deliveringHarness();
      final base = DateTime.now();
      await harness.tick(base);

      harness.location.failStream(Exception('provider process died'));
      await _settleRearm(harness);
      expect(harness.location.capturedProfiles, hasLength(2));

      // Nothing has been delivered on the new registration, so nothing says it
      // works. A provider the USER switched off errors again the moment it is
      // re-listened to, and B6's contract is that publishing then stops and is
      // surfaced — not that the isolate re-arms every few seconds forever.
      harness.location.failStream(Exception('provider process died'));
      await _settleRearm(harness);

      expect(
        harness.location.capturedProfiles,
        hasLength(2),
        reason: 'one recovery per registration that has not proved itself; a '
            'second is a re-arm loop against a provider that cannot answer',
      );

      // And the watchdog still owns it, so the bound costs no liveness.
      await harness.tick(base.add(kBackgroundRepeatInterval));
      expect(harness.location.capturedProfiles, hasLength(3));
    });

    test('a delivery restores the allowance the recovery spent', () async {
      // The other half of the bound: "one per registration" must mean one per
      // registration, not one per service lifetime, or a device that recovers
      // and then loses the provider again hours later waits out the watchdog
      // for no reason.
      final harness = await deliveringHarness();
      await harness.tick(DateTime.now());

      harness.location.failStream(Exception('provider process died'));
      await _settleRearm(harness);
      expect(harness.location.capturedProfiles, hasLength(2));

      harness.handler.dueTrackerForTest.markBurstPublished(
        [scheduleKeyOf(circleFixture(seed: 1))],
        DateTime.now(),
      );
      await harness.deliverFix(freshFix(latitude: 40.7128, longitude: -74));
      final registrations = harness.location.capturedProfiles.length;

      harness.location.failStream(Exception('provider process died'));
      await _settleRearm(harness);

      expect(harness.location.capturedProfiles, hasLength(registrations + 1));
    });

    test('a recovery pending when the service stops starts no cycle at all',
        () async {
      final harness = await deliveringHarness();
      await harness.tick(DateTime.now());
      final registrations = harness.location.capturedProfiles.length;
      final cycles = harness.manager.rosterReads;

      final log = _captureDebugPrint();
      harness.location.failStream(Exception('provider process died'));
      await harness.handler.onDestroy(DateTime.now(), false);
      await _settleRearm(harness);

      expect(
        log,
        isNot(contains('[BackgroundTask] cycle trigger=stream-error')),
        reason: '`_publishCycle` would stand a late cycle down on its own stop '
            'check, so the outcome alone proves nothing about this timer — the '
            'marker does. It is also not cosmetic: the B1 oracle attributes '
            'every power sample to the most recent trigger line, and one '
            'printed by a torn-down isolate mis-attributes whatever follows it',
      );
      expect(
        harness.location.capturedProfiles,
        hasLength(registrations),
        reason: 'a timer that outlived onDestroy would arm a platform location '
            'request underneath a torn-down isolate — nobody to publish it, '
            'and nobody left to cancel it',
      );
      expect(harness.manager.rosterReads, cycles);
      expect(harness.location.streamListeners, 0);
    });

    test('the recovery waits the production constant, well inside the watchdog '
        'period', () {
      // The harness zeroes the wait so the cycle tests above are about WHAT the
      // recovery does. Nothing else would notice if the seam's default drifted:
      // a production zero would re-listen before the provider process that just
      // died has reloaded (2 s in the capture this was measured from), and a
      // production value near the watchdog period would make the whole
      // mechanism a no-op.
      expect(
        BackgroundLocationTaskHandler().streamErrorRearmDelay,
        kStreamErrorRearmDelay,
      );
      expect(kStreamErrorRearmDelay, greaterThan(Duration.zero));
      expect(
        kStreamErrorRearmDelay * 10,
        lessThanOrEqualTo(kBackgroundRepeatInterval),
      );
    });
  });

  group('a registration that delivered off its arm is re-aimed', () {
    // The shape of the FGS lane's red runs on PRs #112 and #113: Play services
    // reaped the provider 26 s into a 90 s ask, the recovery re-armed the 64 s
    // remainder, and the restarted provider measured that registration from
    // the fix taken BEFORE the reap — delivering at fix + ask + TTFF, 24 s
    // before the aim. Nothing was due inside the horizon, the aim had not
    // moved, so the registration was kept; its next delivery was 90 % of an
    // interval past that early fix, and the circle waited for the watchdog.
    const reAimed = '[BackgroundTask] registration re-aimed (delivered ';

    /// The handoff at `base` (the circle published, due again at +100 s, the
    /// registration asking 90 s), then the reap at +26 s and its recovery.
    ///
    /// [skew] stamps every fix that far off the handler's clock, as a device
    /// whose wall clock is set wrong does: the platform's freshness is judged
    /// in the fix's frame, the handler's decisions in its own.
    Future<(BackgroundTaskHarness, _ManualClock, DateTime)> reapedHarness({
      Duration skew = Duration.zero,
      List<CircleWithMembersFfi>? circles,
    }) async {
      final clock = _ManualClock(DateTime.now());
      final base = clock.now;
      final harness = await BackgroundTaskHarness.start(
        circles: circles ?? [circleFixture(seed: 1)],
        events: FakeLocationEventService(jitteredSecs: 100),
      );
      harness.handler.clockForTest = clock.call;
      harness.location.clock = () => clock.now.add(skew);
      harness.location.historicalFix = freshFix(at: base.add(skew));
      await harness.tick(base);
      expect(harness.manager.sealCalls, hasLength(1));
      expect(registeredInterval(harness, 0), const Duration(seconds: 90));

      clock.now = base.add(const Duration(seconds: 26));
      harness.location.failStream(Exception('provider process died'));
      await _settleRearm(harness);
      expect(
        registeredInterval(harness, 1),
        const Duration(seconds: 64),
        reason: 'the recovery re-aims at the same due, asking the remainder',
      );
      return (harness, clock, base);
    }

    /// Delivers a fix taken now (in the fix's own frame) at [at] past [base].
    Future<void> deliverAt(
      BackgroundTaskHarness harness,
      _ManualClock clock,
      DateTime base,
      Duration at, {
      Duration skew = Duration.zero,
      double latitude = 51.5074,
    }) {
      clock.now = base.add(at);
      return harness.deliverFix(
        freshFix(at: clock.now.add(skew), latitude: latitude),
      );
    }

    test('an early delivery with nothing due re-aims the registration from '
        'that delivery, and the circle publishes on the next one', () async {
      final (harness, clock, base) = await reapedHarness();
      final log = _captureDebugPrint();

      // The cycle's work before its plan takes time, so the plan is not the
      // delivery: each roster read here costs 3 s, and the cycle makes two.
      harness.manager.onRosterRead = () =>
          clock.now = clock.now.add(const Duration(seconds: 3));
      // fix (base) + ask (64 s from +26) + a 2 s TTFF: 24 s before the aim,
      // so the due (+100 s) is 34 s out — outside the 30 s horizon.
      await deliverAt(harness, clock, base, const Duration(seconds: 66));
      harness.manager.onRosterRead = null;

      expect(
        harness.manager.sealCalls,
        hasLength(1),
        reason: 'nothing is due within the horizon of an early fix',
      );
      expect(harness.location.oneShotRequests, 0);
      expect(
        harness.location.capturedProfiles,
        hasLength(3),
        reason:
            'kept, this registration next delivers a whole 0.9 x 64 s '
            'after the fix just delivered — 30 s past the due — and the '
            'circle waits for the watchdog',
      );
      expect(
        registeredInterval(harness, 2),
        kMinFixRequestInterval + const Duration(seconds: 6),
        reason:
            'the aim is 24 s away, so the platform floor applies, 31 s past '
            'the plan at +72 s — asked from the delivery at +66 s, where the '
            'platform measures it from; asked from the plan, the platform '
            'would hold it back only 25 s, under MIN_REQUEST_DELAY_MS',
      );
      final marker = log.indexOf(
        '[BackgroundTask] registration re-aimed (delivered 40s after the arm)',
      );
      expect(
        marker,
        isNot(-1),
        reason: 'the B1 oracle binds the short arm to it',
      );
      expect(
        log[marker + 1],
        '[BackgroundTask] registration armed (37s, fix -6s)',
        reason: 'the marker is bound to the arm it licenses, in the same cycle',
      );

      // The re-aimed request delivers at its fix + 37 s.
      await deliverAt(
        harness,
        clock,
        base,
        const Duration(seconds: 103),
        latitude: 40.7128,
      );

      expect(
        harness.manager.sealCalls,
        hasLength(2),
        reason:
            'no tick was fired: the delivery the re-aim bought is what '
            'published, not the watchdog',
      );
      expect(harness.manager.sealCalls.last.latitude, 40.7128);
      expect(harness.location.oneShotRequests, 0);
    });

    test(
      'a delivery the horizon serves publishes and is not a re-aim',
      () async {
        // 20 s and 5 s before the aim: early, but the circle is due inside the
        // horizon, so the aim moves and the re-registration is the ordinary
        // one.
        for (final (early, ask) in const [(20, 120), (5, 105)]) {
          final clock = _ManualClock(DateTime.now());
          final base = clock.now;
          final harness = await BackgroundTaskHarness.start(
            circles: [circleFixture(seed: 1)],
            events: FakeLocationEventService(jitteredSecs: 100),
          );
          harness.handler.clockForTest = clock.call;
          harness.location.clock = clock.call;
          harness.location.historicalFix = freshFix(at: base);
          await harness.tick(base);
          final log = _captureDebugPrint();

          clock.now = base.add(Duration(seconds: 90 - early));
          // The cycle waits for the circle's slot before it publishes; the
          // clock is moved there at the fix read instead of slept through.
          harness.location.onGetCurrentLocation = () =>
              clock.now = base.add(const Duration(seconds: 100));
          await harness.deliverFix(freshFix(at: clock.now));

          expect(harness.manager.sealCalls, hasLength(2), reason: '${early}s');
          expect(
            log,
            contains('[BackgroundTask] registration armed (${ask}s, fix 0s)'),
            reason: '${early}s before the aim',
          );
          expect(
            log.where((l) => l?.startsWith(reAimed) ?? false),
            isEmpty,
            reason:
                'an aim that moved is re-registered for that reason alone '
                '(${early}s before the aim)',
          );
        }
      },
    );

    test("the re-aim's replay of the fix just consumed costs no cycle and no "
        'registration', () async {
      final (harness, clock, base) = await reapedHarness();
      final log = _captureDebugPrint();
      bool isCycle(String? line) =>
          line?.startsWith('[BackgroundTask] cycle trigger=') ?? false;
      final early = freshFix(at: base.add(const Duration(seconds: 66)));
      clock.now = base.add(const Duration(seconds: 66));
      await harness.deliverFix(early);
      expect(harness.location.capturedProfiles, hasLength(3));
      expect(
        log.where(isCycle),
        hasLength(1),
        reason:
            'one delivery, one cycle — the replay the re-aim drew landed '
            'inside it and was deduped',
      );
      final reads = harness.manager.rosterReads;

      clock.now = base.add(const Duration(seconds: 67));
      await harness.deliverFix(early);

      expect(log.where(isCycle), hasLength(1));
      expect(harness.manager.rosterReads, reads);
      expect(
        harness.location.capturedProfiles,
        hasLength(3),
        reason:
            'a replay sets no delivery instant, so it can never re-aim: '
            'the loop breaker still holds',
      );
    });

    test('a delivery exactly kRegistrationSlack after the arm keeps the '
        'registration, and one a second later re-aims it', () async {
      final clock = _ManualClock(DateTime.now());
      final base = clock.now;
      final harness = await deliveringHarness();
      harness.handler.clockForTest = clock.call;
      harness.location.clock = clock.call;
      harness.location.historicalFix = freshFix(at: base);
      await harness.tick(base);
      final log = _captureDebugPrint();

      clock.now = base.add(kRegistrationSlack);
      await harness.deliverFix(freshFix(at: clock.now));
      expect(
        harness.location.capturedProfiles,
        hasLength(1),
        reason:
            'inclusive, like registrationIsAligned: a fresh registration '
            'delivers its one ungated fix within it, and re-aiming that would '
            'loop',
      );
      expect(log.where((l) => l?.startsWith(reAimed) ?? false), isEmpty);

      clock.now = base.add(kRegistrationSlack + const Duration(seconds: 1));
      await harness.deliverFix(freshFix(at: clock.now));
      expect(harness.location.capturedProfiles, hasLength(2));
      expect(
        registeredInterval(harness, 1),
        const Duration(seconds: 84),
        reason: 'the unchanged aim (+90 s), measured from the delivery (+6 s)',
      );
      expect(
        log,
        contains(
          '[BackgroundTask] registration re-aimed (delivered 6s after the arm)',
        ),
      );
    });

    test('the marker is fixed words and an offset, and no identifier reaches '
        'the log of the cycle that prints it', () async {
      const name = 'Planted Petname Circle';
      const relay = 'wss://planted-relay.example';
      final fixture = circleFixture(seed: 1, routedAs: 0xd7);
      final planted = CircleWithMembersFfi(
        circle: CircleFfi(
          mlsGroupId: fixture.circle.mlsGroupId,
          nostrGroupId: fixture.circle.nostrGroupId,
          displayName: name,
          circleType: fixture.circle.circleType,
          relays: const [relay],
          createdAt: fixture.circle.createdAt,
          updatedAt: fixture.circle.updatedAt,
        ),
        membershipStatus: fixture.membershipStatus,
        members: fixture.members,
        engineState: fixture.engineState,
      );
      final (harness, clock, base) = await reapedHarness(circles: [planted]);
      final log = _captureDebugPrint();

      clock.now = base.add(const Duration(seconds: 66));
      await harness.deliverFix(
        Position(
          latitude: 37.4219983,
          longitude: -122.0840575,
          timestamp: clock.now,
        ),
      );

      expect(
        log,
        contains(
          '[BackgroundTask] registration re-aimed '
          '(delivered 40s after the arm)',
        ),
      );
      final needles = <String>[
        name,
        relay,
        hexOf(planted.circle.mlsGroupId),
        hexOf(planted.circle.nostrGroupId),
        planted.members.single.pubkey,
        planted.members.single.npub,
        '37.42',
        '122.08',
      ];
      for (final line in log) {
        for (final needle in needles) {
          expect(
            line,
            isNot(contains(needle)),
            reason: 'Rule 15: an identifier reached the re-aim cycle log',
          );
        }
      }
    });

    test('a device clock hours off changes nothing: the instants are the '
        "handler's own, never the fix's", () async {
      for (final skew in const [Duration(hours: 6), Duration(hours: -6)]) {
        final (harness, clock, base) = await reapedHarness(skew: skew);
        final log = _captureDebugPrint();

        await deliverAt(
          harness,
          clock,
          base,
          const Duration(seconds: 27),
          skew: skew,
        );
        expect(
          harness.location.capturedProfiles,
          hasLength(2),
          reason:
              'a delivery 1 s after the arm is on it, whatever the fix '
              'says the time is (skew $skew)',
        );

        await deliverAt(
          harness,
          clock,
          base,
          const Duration(seconds: 66),
          skew: skew,
        );
        expect(
          harness.location.capturedProfiles,
          hasLength(3),
          reason: 'skew $skew',
        );
        expect(
          registeredInterval(harness, 2),
          kMinFixRequestInterval,
          reason:
              'measured from the delivery on the handler clock: from the '
              "fix's own stamp it would be hours, or under the floor "
              '(skew $skew)',
        );
        expect(
          log,
          contains(
            '[BackgroundTask] registration re-aimed (delivered 40s after the '
            'arm)',
          ),
        );
      }
    });

    test('a stop between the delivery and the re-aim prints no marker and '
        'arms nothing', () async {
      final (harness, clock, base) = await reapedHarness();
      final log = _captureDebugPrint();
      Future<void>? teardown;
      harness.location.onRegistrationCancelled = () {
        harness.location.onRegistrationCancelled = null;
        teardown = harness.handler.onDestroy(clock.now, false);
      };

      await deliverAt(harness, clock, base, const Duration(seconds: 66));
      expect(
        teardown,
        isNotNull,
        reason:
            "the stop must land inside the re-aim's cancel, or this "
            'proves nothing about the order of the marker and the stop check',
      );
      await teardown;

      expect(
        log.where((l) => l?.startsWith(reAimed) ?? false),
        isEmpty,
        reason:
            'the B1 oracle binds a marker to the arm after it; one with '
            'no arm would license whatever arm came next',
      );
      expect(harness.location.capturedProfiles, hasLength(2));
      expect(harness.location.streamListeners, 0);
    });

    test('a burst that defers a circle due at the kept aim re-aims at the '
        'floor, and the deferred circle publishes on its delivery', () async {
      // Two circles due at the same instant, and a burst budget that fits
      // only one. The deferred one keeps the aim where it was, so today's
      // registration — delivered at its aim, 90 s after its arm — would be
      // kept and the deferred circle would wait for the watchdog.
      final clock = _ManualClock(DateTime.now());
      final base = clock.now;
      final stagger = _SwitchableStagger();
      final harness = await BackgroundTaskHarness.start(
        circles: [circleFixture(seed: 1), circleFixture(seed: 2)],
        events: FakeLocationEventService(jitteredSecs: 100),
        stagger: stagger,
      );
      harness.handler.clockForTest = clock.call;
      harness.location.clock = clock.call;
      harness.location.historicalFix = freshFix(at: base);
      await harness.tick(base);
      expect(harness.manager.sealCalls, hasLength(2));
      expect(registeredInterval(harness, 0), const Duration(seconds: 90));
      stagger.gap = kPublishStaggerMaxSpread + const Duration(seconds: 1);
      final log = _captureDebugPrint();

      clock.now = base.add(const Duration(seconds: 90));
      harness.location.onGetCurrentLocation = () =>
          clock.now = base.add(const Duration(seconds: 100));
      await harness.deliverFix(freshFix(at: clock.now));

      expect(harness.manager.sealCalls, hasLength(3));
      expect(
        log,
        contains(
          '[BackgroundTask] registration re-aimed '
          '(delivered 90s after the arm)',
        ),
      );
      expect(harness.location.capturedProfiles, hasLength(2));
      expect(
        registeredInterval(harness, 1),
        kMinFixRequestInterval,
        reason:
            'the deferred circle wants a fix as soon as the platform will '
            'schedule one',
      );
      final published = hexOf(harness.manager.sealCalls.last.mlsGroupId);

      harness.location.onGetCurrentLocation = null;
      await harness.deliverFix(
        freshFix(at: clock.now = base.add(const Duration(seconds: 121))),
      );

      expect(
        harness.manager.sealCalls,
        hasLength(4),
        reason:
            'no tick was fired: the re-aim delivery served the deferred '
            'circle',
      );
      expect(
        hexOf(harness.manager.sealCalls.last.mlsGroupId),
        isNot(published),
      );
    });
  });

  group('ownership hand-offs', () {
    test('the foreground taking ownership cancels the registration and '
        'empties the schedule', () async {
      final harness = await deliveringHarness();
      await harness.tick(DateTime.now());
      expect(harness.location.streamListeners, 1);

      await BackgroundLocationManager.markForegroundActive(active: true);
      await harness.tick(DateTime.now().add(const Duration(seconds: 10)));

      expect(
        harness.location.streamListeners,
        0,
        reason: 'two isolates holding a location registration at once is '
            'exactly the state the ownership stamp exists to prevent',
      );
      expect(harness.handler.dueTrackerForTest.nextDueForTest, isEmpty);
    });

    test('a tick that yields to the foreground leaves the isolate able to '
        'take publishing back', () async {
      // The ownership mirror of the no-op tick above: this exit never reaches
      // the cycle either, so a latch here means the handoff BACK to the
      // background never happens and the user's location stops leaving the
      // device for as long as the app stays backgrounded.
      final harness = await deliveringHarness();

      await BackgroundLocationManager.markForegroundActive(active: true);
      await harness.tick(DateTime.now());
      expect(
        harness.manager.sealCalls,
        isEmpty,
        reason: 'the foreground owns publishing; two writers on one MLS group '
            'is what this yield exists to prevent',
      );

      // A real instant, not a synthetic future one: the tick's timestamp is
      // what every circle is seeded due AT, and a due-time past the burst
      // budget would defer the publish for a reason that has nothing to do
      // with the handoff under test.
      await BackgroundLocationManager.markForegroundActive(active: false);
      await harness.tick(DateTime.now());

      expect(
        harness.manager.sealCalls,
        hasLength(1),
        reason: 'the foreground let go, so the next tick owns publishing and '
            'must run a cycle rather than read a completed future as one',
      );
      expect(harness.location.streamListeners, 1);
    });

    test('the paused signal runs a cycle immediately and the resumed signal '
        'cancels immediately', () async {
      final harness = await deliveringHarness();

      await harness.signal(kForegroundPausedSignal);

      expect(
        harness.manager.sealCalls,
        hasLength(1),
        reason: 'waiting for the next 72 s watchdog tick to notice the '
            'handoff is up to 72 s of nobody publishing',
      );
      expect(harness.location.streamListeners, 1);

      await harness.signal(kForegroundResumedSignal);

      expect(
        harness.location.streamListeners,
        0,
        reason: 'the UI re-takes its own 1 Hz stream on resume; the service '
            'must have let go before that, not a delivery later',
      );
    });

    test('a resume during a cycle outlives the registration that cycle '
        're-arms', () async {
      // The signal cancels immediately, but a cycle already past its own
      // ownership gate can arm a request AFTER that cancel — here through the
      // retry cadence a failed publish sets. The UI isolate is re-taking its
      // 1 Hz stream at that moment, so what is left behind is the two-live-
      // requests state the ownership stamp exists to prevent.
      final harness = await deliveringHarness();
      harness.relay.publishError = Exception('relay down');
      harness.relay.onPublish = (_) =>
          harness.handler.onReceiveData(kForegroundResumedSignal);

      await harness.tick(DateTime.now());
      await pumpEventQueue();

      expect(
        harness.location.streamListeners,
        0,
        reason: 'the resumed signal only ever REMOVES capability, so nothing '
            'the cycle it interrupted arms may survive it',
      );
    });

    test('a paused signal while the foreground stamp is still fresh registers '
        'nothing', () async {
      // The signal is a prompt, never an authorisation: it goes through the
      // same reloaded-prefs ownership gate as every other input.
      SharedPreferences.setMockInitialValues({
        ...backgroundOwnsPublishingPrefs(),
        kForegroundActiveAtMsKey: DateTime.now().millisecondsSinceEpoch,
      });
      final harness = await deliveringHarness();

      await harness.signal(kForegroundPausedSignal);

      expect(harness.location.capturedProfiles, isEmpty);
      expect(harness.location.fixRequests, 0);
      expect(harness.manager.sealCalls, isEmpty);
    });
  });

  group('the scoped publish wake lock', () {
    test('is acquired before the first gate and released on every exit path',
        () async {
      // Success, and then each way out: no identity, nothing due, an encrypt
      // that throws and a relay that throws. A lock leaked on a failure path
      // is a CPU held awake until the native 30 s timeout on every cycle.
      final harness = await deliveringHarness();
      await harness.tick(DateTime.now());
      expect(lock.acquireCalls, isNotEmpty);
      expect(lock.held, isFalse, reason: 'released on the success path');

      for (final timeout in lock.acquireCalls) {
        expect(
          timeout,
          kPublishWakeLockTimeout,
          reason: 'the native side coerces into [1, MAX_TIMEOUT_MS]; asking '
              'for more is how the two sides drift apart unnoticed',
        );
      }

      // Nothing due.
      await harness.deliverFix(freshFix());
      expect(lock.held, isFalse);

      // The encrypt throws.
      harness.handler.dueTrackerForTest.markBurstPublished(
        [scheduleKeyOf(circleFixture(seed: 1))],
        DateTime.now(),
      );
      harness.manager.sealOutcome = (_) =>
          throw StateError('engine unavailable');
      await harness.deliverFix(freshFix());
      expect(lock.held, isFalse, reason: 'released after an encrypt throw');

      // The relay throws.
      harness.manager.sealOutcome = harness.manager.sealedOutcomeFor;
      harness.relay.publishError = Exception('relay down');
      harness.handler.dueTrackerForTest.markBurstPublished(
        [scheduleKeyOf(circleFixture(seed: 1))],
        DateTime.now(),
      );
      await harness.deliverFix(freshFix());
      expect(lock.held, isFalse, reason: 'released after a relay throw');
    });

    test('is held before the first encrypt and re-taken before the fetch',
        () async {
      final harness = await deliveringHarness();
      var heldAtEncrypt = false;
      var acquiresAtEncrypt = 0;
      var acquiresAtFetch = 0;
      harness.manager.sealOutcome = (id) {
        heldAtEncrypt = lock.held;
        acquiresAtEncrypt = lock.acquireCalls.length;
        return harness.manager.sealedOutcomeFor(id);
      };
      harness.sharing.onFetch = (_) =>
          acquiresAtFetch = lock.acquireCalls.length;

      await harness.tick(DateTime.now());

      expect(
        heldAtEncrypt,
        isTrue,
        reason: 'the fix is on its way off the device by then; the CPU hold '
            "has to be Haven's own and bounded before that, not a race",
      );
      expect(
        acquiresAtFetch,
        greaterThan(acquiresAtEncrypt),
        reason: 'a stagger wait plus a publish can spend most of the 30 s '
            'budget, so the fetch takes its own — the guarantee is "never '
            'held more than 30 s past the LAST acquire"',
      );
    });

    test('an identity-less cycle still releases what it took', () async {
      final harness = await BackgroundTaskHarness.start(
        circles: [circleFixture(seed: 1)],
        identityPubkey: null,
      );

      await harness.tick(DateTime.now());

      expect(
        lock.acquireCalls,
        isNotEmpty,
        reason: 'the lock is taken above the first gate, so a gate that '
            'returns is exactly the path a leak hides on',
      );
      expect(lock.held, isFalse);
    });

    test('onDestroy cancels the registration before draining, holds the lock '
        'through the drain and releases it last', () async {
      final harness = await deliveringHarness();
      Future<void>? teardown;
      var listenersDuringDrain = -1;
      harness.relay.onPublish = (_) async {
        teardown ??= harness.handler.onDestroy(DateTime.now(), false);
        await pumpEventQueue();
        listenersDuringDrain = harness.location.streamListeners;
      };
      // The Rule-14 handback is the LAST thing the teardown does, and the only
      // sample that can see the state it runs in. Sampling `lock.held` from
      // inside the drained publish instead proves nothing: the cycle's own
      // `finally` has not run yet there, so the lock reads held whatever
      // `onDestroy` does afterwards.
      var heldAtHandback = false;
      harness.manager.onDispose = () => heldAtHandback = lock.held;
      // Every release, paired with whether the handback had already happened.
      // Once the stop is signalled there must be exactly ONE, the teardown's
      // own, after the handback: the drained cycle's `finally` stands down on
      // the same signal, because the lock is not reference-counted and its
      // release would drop the teardown's hold whenever it lands.
      final disposedAtEachRelease = <bool>[];
      lock.onRelease =
          () => disposedAtEachRelease.add(harness.manager.disposed);

      await harness.tick(DateTime.now());
      expect(teardown, isNotNull);
      await teardown!;

      expect(
        listenersDuringDrain,
        0,
        reason: 'a registration still delivering into a torn-down isolate is '
            'a fix nobody can publish and a receiver nobody turns off',
      );
      expect(
        heldAtHandback,
        isTrue,
        reason: "the plugin's permanent lock is already gone by then "
            '(stopForegroundService releases it synchronously before Dart '
            'runs), so the relay shutdown and this Rule-14 handback would '
            'otherwise be the one part of the teardown with no wake source '
            'at all',
      );
      expect(
        disposedAtEachRelease,
        [isTrue],
        reason: 'exactly one release, and it comes after the handback — not '
            'from the drained cycle on its way out, and not from the Kotlin '
            'lifecycle listeners that run before Dart has even begun',
      );
      expect(lock.held, isFalse);
    });

    test('the hold is re-taken after the unbounded commit-critical drain, '
        'never inherited across it', () async {
      // The other wait `onDestroy` performs, and the one that can outlast the
      // native 30 s ceiling on its own: the driver entries in flight beside a
      // location's seal and send are drained WITHOUT a budget
      // (`NostrRelayService.inFlightNonLocationDrives`). A hold taken before
      // it is therefore worth nothing to the relay shutdown and manager
      // dispose that follow.
      final handler = BackgroundLocationTaskHandler()
        ..teardownDrainBudget = Duration.zero
        ..inFlightPublishForTest = Completer<void>().future;
      final wedgedFetch = Completer<void>();
      handler.relayServiceForTest = FakeNostrRelayService()
        ..inFlightNonLocationDrives = wedgedFetch.future;

      final destroy = handler.onDestroy(DateTime.now(), false);
      await pumpEventQueue();
      final acquiresBeforeTheFetchFinished = lock.acquireCalls.length;

      wedgedFetch.complete();
      await destroy;

      expect(
        lock.acquireCalls.length,
        greaterThan(acquiresBeforeTheFetchFinished),
        reason: 'the teardown that follows an unbounded wait must take its '
            'own hold; inheriting one from before the wait is a lock the '
            'native timeout may already have dropped',
      );
      expect(lock.held, isFalse, reason: 'and the last word is a release');
    });

    test('a publish abandoned by the drain releases nothing when it finally '
        'lands, and takes nothing either', () async {
      // The drain is BOUNDED, and past the budget the abandoned publish keeps
      // running — in Rust, for as long as its relay ladder takes
      // (`mls_session_handover.dart`). Whenever it lands, its own `finally`
      // runs; the native lock is `setReferenceCounted(false)`, so a release
      // there drops the hold `onDestroy` re-took for everything after the
      // drain. That hold is the whole point: the plugin's permanent lock is
      // already gone (`stopForegroundService` releases it synchronously
      // before Dart runs), so the unbounded Rule-13 wait, the relay shutdown
      // and the Rule-14 handback would have no wake source at all.
      final harness = await deliveringHarness();
      final wedgedPublish = Completer<void>();
      final wedgedFetch = Completer<void>();
      Future<void>? teardown;
      harness.handler.teardownDrainBudget = Duration.zero;
      harness.relay.inFlightNonLocationDrives = wedgedFetch.future;
      harness.relay.onPublish = (_) async {
        teardown ??= harness.handler.onDestroy(DateTime.now(), false);
        await wedgedPublish.future;
      };

      final cycle = harness.tick(DateTime.now());
      // The zero budget lapses and the teardown settles into the unbounded
      // commit-critical wait, under the hold it took for it.
      await pumpEventQueue();
      expect(teardown, isNotNull);
      final acquiresAtAbandon = lock.acquireCalls.length;

      // ...and only now does the abandoned publish land.
      wedgedPublish.complete();
      await cycle;

      expect(
        lock.held,
        isTrue,
        reason: "from the stop signal on the scoped lock is onDestroy's "
            'alone — it releases once, after its drain. A cycle it abandoned '
            'that releases on its way out unlocks the CPU under the Rule-13 '
            'wait, the relay shutdown and the Rule-14 handback that follow',
      );
      expect(
        lock.acquireCalls.length,
        acquiresAtAbandon,
        reason: 'and it takes no new hold on its way out either: one acquired '
            'after onDestroy has already released would outlive the teardown '
            'with only the native 30 s ceiling to end it',
      );

      wedgedFetch.complete();
      await teardown!;
      expect(lock.held, isFalse, reason: 'and the last word is a release');
    });

    test('a cycle that starts after the stop signal takes no hold and arms '
        'no request', () async {
      // Not every route into the cycle knows a stop is in progress: the
      // pending-delivery follow-up in `_runCycleWithIdleTracking` runs after
      // the drain has abandoned the cycle it belongs to, and the plugin can
      // still hand the isolate a handoff signal — the entry point driven here
      // — while the teardown is inside its unbounded Rule-13 wait. Such a
      // cycle has nothing to publish, must not re-arm the platform request the
      // teardown just cancelled, and must not take a hold whose release now
      // belongs to `onDestroy` alone.
      final harness = await deliveringHarness();
      final wedgedFetch = Completer<void>();
      harness.relay.inFlightNonLocationDrives = wedgedFetch.future;
      final teardown = harness.handler.onDestroy(DateTime.now(), false);
      await pumpEventQueue();
      final acquires = lock.acquireCalls.length;
      final rosterReads = harness.manager.rosterReads;
      final registrations = harness.location.capturedProfiles.length;

      await harness.signal(kForegroundPausedSignal);

      expect(
        harness.manager.rosterReads,
        rosterReads,
        reason: 'the cycle must stand down above its first roster read — '
            'everything below it opens a session, a socket or a platform '
            'request underneath a teardown',
      );
      expect(
        harness.location.capturedProfiles.length,
        registrations,
        reason: 'a request armed here outlives the isolate that armed it: '
            'onDestroy has already cancelled, and nothing runs after it',
      );
      expect(
        lock.acquireCalls.length,
        acquires,
        reason: 'and a hold taken here is one onDestroy will not release — it '
            'releases exactly once, and it may already have done so',
      );
      expect(lock.held, isTrue, reason: 'the teardown still owns the hold');

      wedgedFetch.complete();
      await teardown;
      expect(lock.held, isFalse);
    });

    test('the teardown tail keeps its hold when the abandoned publish lands '
        'under it, with no commit-critical work to drain', () async {
      // The same abandonment on the overwhelmingly common teardown: nothing
      // commit-critical open, so all that is left after the drain is the tail
      // — the relay shutdown and the Rule-14 handback. `manager.onDispose` is
      // the only sample that can see the state the handback runs in.
      final harness = await deliveringHarness();
      final wedgedPublish = Completer<void>();
      Future<void>? teardown;
      late final Future<void> cycle;
      harness.handler.teardownDrainBudget = Duration.zero;
      harness.relay.onPublish = (_) async {
        teardown ??= harness.handler.onDestroy(DateTime.now(), false);
        await wedgedPublish.future;
      };
      // The teardown's own pool close is the one await between the abandoned
      // drain and the handback, so landing the publish from inside it ORDERS
      // the two instead of racing them.
      var landed = false;
      harness.relay.onShutdown = () async {
        if (landed) return;
        landed = true;
        wedgedPublish.complete();
        await cycle;
      };
      var heldAtHandback = false;
      harness.manager.onDispose = () => heldAtHandback = lock.held;

      cycle = harness.tick(DateTime.now());
      await cycle;
      await teardown!;

      expect(
        landed,
        isTrue,
        reason: 'anti-vacuity: the abandoned publish has to have landed '
            'BEFORE the handback, or this samples a teardown nothing '
            'interfered with',
      );
      expect(
        heldAtHandback,
        isTrue,
        reason: 'the Rule-14 handback is the last thing that frees the MLS '
            'session slot for the foreground, and it must not run on a CPU a '
            'cycle onDestroy abandoned handed back on its way out',
      );
      expect(lock.held, isFalse);
    });
  });

  group('the publish pool does not outlive the cycle', () {
    test('the publish pool is shut down at the end of every cycle', () async {
      final harness = await deliveringHarness();
      await harness.tick(DateTime.now());
      expect(
        harness.relay.shutdownCalls,
        1,
        reason: 'the Android presence claim is that no socket stays open '
            'between publishes; a pool closed only at teardown keeps one for '
            'the whole backgrounded session',
      );

      harness.handler.dueTrackerForTest.markBurstPublished(
        [scheduleKeyOf(circleFixture(seed: 1))],
        DateTime.now(),
      );
      await harness.deliverFix(freshFix());

      expect(harness.relay.shutdownCalls, 2);
      expect(
        harness.relay.published,
        hasLength(2),
        reason: 'a closed pool must re-connect on the next cycle, not stay '
            'shut — otherwise this saves the socket and loses the publish',
      );
    });

    test('a foreground resume mid-burst still closes the pool', () async {
      // The re-check between publishes protects the MLS single-writer
      // invariant, and it left the cycle by the one exit that skips the close
      // below — so on every resume-mid-burst the socket the Android presence
      // copy says is gone between publishes outlived the whole burst.
      final harness = await deliveringHarness(circles: 2);
      harness.relay.onPublish = (_) =>
          BackgroundLocationManager.markForegroundActive(active: true);

      await harness.tick(DateTime.now());

      expect(
        harness.manager.sealCalls,
        hasLength(1),
        reason: 'the second circle must not advance an MLS epoch while the '
            'foreground owns publishing again',
      );
      expect(
        harness.relay.shutdownCalls,
        1,
        reason: 'leaving the burst early is still leaving the cycle; the pool '
            'closes on the way out or the presence claim has a hole exactly '
            'where the user came back',
      );
    });
  });

  group('the cold-fix markers say which fix was published', () {
    test('a cycle with no fresh fix brackets the platform read with them',
        () async {
      final harness = await deliveringHarness();
      final base = DateTime.now();
      await harness.tick(base);

      // The circle comes due during the silence and the cached fix ages out,
      // so this cycle has to ask the platform — the state the no-fix chain
      // runs in.
      harness.handler.dueTrackerForTest.markBurstPublished(
        [scheduleKeyOf(circleFixture(seed: 1))],
        DateTime.now(),
      );
      final silent = base.add(kStreamPositionMaxAge * 2);
      harness.location.clock = () => silent;
      final logs = _captureDebugPrint();
      List<String?>? atRead;
      harness.location.onGetCurrentLocation = () => atRead = List.of(logs);

      await harness.tick(silent);

      expect(harness.location.oneShotRequests, 1);
      expect(
        atRead,
        contains(_coldAsk),
        reason: 'the ask marker has to precede the platform read: the lane '
            'times the one-shot from it, and a marker printed afterwards '
            'would time something else',
      );
      expect(
        atRead,
        isNot(contains(_coldInHand)),
        reason: 'a fix is only in hand once the read has returned one',
      );
      expect(logs.where((l) => l == _coldAsk), hasLength(1));
      expect(logs.where((l) => l == _coldInHand), hasLength(1));
      expect(logs.indexOf(_coldAsk), lessThan(logs.indexOf(_coldInHand)));
    });

    test('a cycle served from a delivered fix prints neither', () async {
      // The steady state must stay silent, or every delivery-driven publish
      // reads as one the platform was asked for.
      final logs = _captureDebugPrint();
      final harness = await deliveringHarness();

      await harness.tick(DateTime.now());

      expect(harness.location.oneShotRequests, 0);
      expect(logs, isNot(contains(_coldAsk)));
      expect(logs, isNot(contains(_coldInHand)));
    });

    test('a platform read that produces nothing prints no in-hand marker',
        () async {
      // The chain's last link failing — the one-shot runs out AND
      // `getLastKnownPosition()` is empty — is background sharing stopping.
      // An in-hand marker there would report a publish that never happened.
      final logs = _captureDebugPrint();
      final harness = await BackgroundTaskHarness.start(
        circles: [circleFixture(seed: 1)],
        events: FakeLocationEventService(jitteredSecs: 100),
        location: FakeLocationService(
          fix: () async => throw LocationServiceException('no fix'),
        ),
      );

      await harness.tick(DateTime.now());

      expect(harness.manager.sealCalls, isEmpty);
      expect(logs, contains(_coldAsk));
      expect(logs, isNot(contains(_coldInHand)));
    });
  });
}
