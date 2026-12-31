/// Tests for BackgroundSharingNotifier and backgroundServiceLifecycleProvider.
///
/// Groups:
///   1. BackgroundSharingNotifier.setEnabled permission gating (Test Set 3)
///   2. backgroundServiceLifecycleProvider platform matrix (Test Set 4 + T6–T8)
///   3. BackgroundSharingNotifier persistence / load (Test Set 5)
///   4. BackgroundSharingNotifier Android-seam permission cases (T9–T11)
library;

import 'dart:async';

import 'package:fake_async/fake_async.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:haven/l10n/app_localizations.dart';
import 'package:haven/src/constants/location.dart';
import 'package:haven/src/providers/background_location_provider.dart';
import 'package:haven/src/providers/identity_provider.dart';
import 'package:haven/src/providers/locale_provider.dart';
import 'package:haven/src/providers/service_providers.dart';
import 'package:haven/src/services/background_location_manager.dart';
import 'package:haven/src/services/identity_service.dart';
import 'package:haven/src/services/ios_background_session_service.dart';
import 'package:haven/src/services/ios_location_auth_service.dart';
import 'package:shared_preferences/shared_preferences.dart';

// =============================================================================
// Stub helpers
// =============================================================================

/// Creates an [EnsurePermissionsFn] that always returns [r].
EnsurePermissionsFn stubReturning(EnsurePermissionsResult r) =>
    () async => r;

/// Creates an [EnsurePermissionsFn] that throws if called.
///
/// Used to prove that disabling does NOT call the permission check.
EnsurePermissionsFn stubThatThrows() => () async {
  throw StateError('ensurePermissions must NOT be called when disabling');
};

// =============================================================================
// Fake IdentityService for Riverpod container tests
// =============================================================================

/// Minimal fake [IdentityService] that returns a fixed identity or null.
class _FakeIdentityService implements IdentityService {
  _FakeIdentityService({required this.identity});

  final Identity? identity;

  @override
  Future<Identity?> getIdentity() async => identity;

  @override
  Future<bool> hasIdentity() async => identity != null;

  @override
  Future<Identity> createIdentity() async => identity!;

  @override
  Future<Identity> importFromNsec(String nsec) async => identity!;

  @override
  Future<String> exportNsec() async => 'nsec1fake';

  @override
  Future<String> getPubkeyHex() async =>
      identity?.pubkeyHex ??
      '0000000000000000000000000000000000000000000000000000000000000000';

  @override
  Future<List<int>> getSecretBytes() async => List.filled(32, 0);

  @override
  Future<void> deleteIdentity() async {}

  @override
  Future<String?> getDisplayName() async => null;

  @override
  Future<void> setDisplayName(String? name) async {}

  @override
  Future<void> clearCache() async {}

  @override
  Future<String> sign(dynamic messageHash) async => '00' * 64;
}

// =============================================================================
// Fake service-function pair for lifecycle provider tests
// =============================================================================

/// Tracks calls to the injected start/stop functions.
class _ServiceCallTracker {
  int startCallCount = 0;
  int stopCallCount = 0;

  /// Notification text carried by the most recent start request.
  String? lastNotificationText;

  Future<void> start({
    required Function callback,
    required String notificationText,
  }) async {
    startCallCount++;
    lastNotificationText = notificationText;
  }

  Future<void> stop() async {
    stopCallCount++;
  }
}

// =============================================================================
// Fake iOS location auth service for the Always-escalation tests
// =============================================================================

/// Records [requestAlways] calls and returns a configured status. Optionally
/// throws to prove the escalation is non-blocking.
class _FakeIosLocationAuth implements IosLocationAuthService {
  _FakeIosLocationAuth({
    this.result = IosAuthStatus.always,
    this.throwOnRequest = false,
  });

  final IosAuthStatus result;
  final bool throwOnRequest;
  int requestAlwaysCallCount = 0;

  @override
  Future<IosAuthStatus> checkStatus() async => result;

  @override
  Future<IosAuthStatus> requestAlways() async {
    requestAlwaysCallCount++;
    if (throwOnRequest) {
      throw StateError('requestAlways failed');
    }
    return result;
  }
}

// =============================================================================
// Fake iOS background session service for the session-arming tests
// =============================================================================

/// Records [arm]/[disarm] calls (in order, in [calls]) and exposes counts.
///
/// [onArm] is an optional synchronous hook invoked from inside [arm] before
/// this fake's own bookkeeping runs. Tests use it to snapshot notifier state
/// (or a pre-fetched [SharedPreferences] instance) at the exact moment arm()
/// lands, proving call ordering that a plain call-count cannot.
class _FakeIosBackgroundSessionService implements IosBackgroundSessionService {
  _FakeIosBackgroundSessionService({this.onArm});

  final void Function()? onArm;
  int armCallCount = 0;
  int disarmCallCount = 0;
  final List<String> calls = [];

  bool _armed = false;

  @override
  Future<void> arm() async {
    onArm?.call();
    armCallCount++;
    calls.add('arm');
    _armed = true;
  }

  @override
  Future<void> disarm() async {
    disarmCallCount++;
    calls.add('disarm');
    _armed = false;
  }

  @override
  Future<IosBackgroundSessionStatus> status() async =>
      IosBackgroundSessionStatus(
        supported: true,
        backgroundActivitySessionHeld: false,
        serviceSessionHeld: false,
        alwaysConfirmed: false,
        // Tracked rather than pinned: `armed` is the native handler's own
        // record of whether its gates passed, so a double that reported a
        // constant would contradict the arm/disarm sequence these tests drive.
        armed: _armed,
        indicatorRequested: true,
      );
}

// =============================================================================
// D2 fakes: one running service shared by start and stop, a consent load and
// an identity read the test releases in the order it chooses
// =============================================================================

/// A foreground service that is already running, as after a boot start or a
/// swipe-away: start no-ops while it runs, stop kills it.
class _FakeFgs {
  _FakeFgs({required this.running});

  bool running;
  int startCalls = 0;
  int stopCalls = 0;

  Future<void> start({
    required Function callback,
    required String notificationText,
  }) async {
    startCalls++;
    running = true;
  }

  Future<void> stop() async {
    stopCalls++;
    running = false;
  }
}

/// The real notifier, whose consent load completes when the test says.
class _GatedSharingNotifier extends BackgroundSharingNotifier {
  _GatedSharingNotifier(Completer<bool> consent)
    : super(
        endBackgroundSends: () {},
        isAndroid: true,
        isIOS: false,
        iosLocationAuth: _FakeIosLocationAuth(),
        iosBackgroundSession: _FakeIosBackgroundSessionService(),
      ) {
    // After the real load, which would otherwise overwrite the answer.
    _consentLoaded = super.loaded.then((_) async {
      final enabled = await consent.future;
      if (mounted) state = enabled;
    });
  }

  late final Future<void> _consentLoaded;

  @override
  Future<void> get loaded => _consentLoaded;
}

/// An identity read that answers when the test says.
class _HeldIdentityService extends _FakeIdentityService {
  _HeldIdentityService(this._release) : super(identity: _loadedIdentity);

  final Completer<void> _release;

  @override
  Future<Identity?> getIdentity() async {
    await _release.future;
    return identity;
  }
}

// =============================================================================
// Shared fixture identity
// =============================================================================

final _loadedIdentity = Identity(
  pubkeyHex: 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',
  npub: 'npub1testloaded',
  createdAt: DateTime(2026),
);

// =============================================================================
// Test Set 3: BackgroundSharingNotifier.setEnabled — permission gating
// =============================================================================

/// NOTE ON ANDROID GATING
///
/// BackgroundSharingNotifier.setEnabled now accepts an `isAndroid` constructor
/// parameter as a test seam (T9–T11 below). The original tests below cover the
/// non-Android paths (disable + iOS/Linux enable) which always work on any
/// runner. See T9–T11 for the Android-seam versions.
void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  // ---------------------------------------------------------------------------
  // Test Set 3: setEnabled permission gating
  // ---------------------------------------------------------------------------

  group('BackgroundSharingNotifier.setEnabled — permission gating', () {
    setUp(() {
      SharedPreferences.setMockInitialValues({});
    });

    // -----------------------------------------------------------------------
    // Android-specific cases — skipped on non-Android runners.
    // These remain as documentation; see T9–T11 for the isAndroid-seam
    // equivalents that DO run on all platforms.
    // -----------------------------------------------------------------------

    test(
      'Android: enable + Granted → state true, prefs true, returns Granted',
      () async {
        final notifier = BackgroundSharingNotifier(
          endBackgroundSends: () {},
          ensurePermissions: stubReturning(const EnsurePermissionsGranted()),
        );
        await Future<void>.delayed(Duration.zero); // let _load() complete

        final result = await notifier.setEnabled(enabled: true);

        expect(notifier.state, isTrue);
        expect(result, isA<EnsurePermissionsGranted>());

        final prefs = await SharedPreferences.getInstance();
        expect(prefs.getBool(kBackgroundSharingKey), isTrue);
      },
      skip: 'Platform.isAndroid == false on runner — see T9 for seam version',
    );

    test(
      'Android: enable + NotificationDenied → state false, prefs false, '
      'returns NotificationDenied',
      () async {
        final notifier = BackgroundSharingNotifier(
          endBackgroundSends: () {},
          ensurePermissions: stubReturning(
            const EnsurePermissionsNotificationDenied(),
          ),
        );
        await Future<void>.delayed(Duration.zero);

        final result = await notifier.setEnabled(enabled: true);

        expect(notifier.state, isFalse);
        expect(result, isA<EnsurePermissionsNotificationDenied>());

        final prefs = await SharedPreferences.getInstance();
        expect(
          prefs.getBool(kBackgroundSharingKey),
          isNot(isTrue),
          reason: 'toggle must not be persisted as true when denied',
        );
      },
      skip: 'Platform.isAndroid == false on runner — see T10 for seam version',
    );

    test(
      'Android: enable + BatteryOptDenied → state true, prefs true, '
      'returns BatteryOptDenied (soft warning)',
      () async {
        final notifier = BackgroundSharingNotifier(
          endBackgroundSends: () {},
          ensurePermissions: stubReturning(
            const EnsurePermissionsBatteryOptDenied(),
          ),
        );
        await Future<void>.delayed(Duration.zero);

        final result = await notifier.setEnabled(enabled: true);

        expect(notifier.state, isTrue);
        expect(result, isA<EnsurePermissionsBatteryOptDenied>());

        final prefs = await SharedPreferences.getInstance();
        expect(
          prefs.getBool(kBackgroundSharingKey),
          isTrue,
          reason: 'battery-opt denial is a soft warning — toggle remains ON',
        );
      },
      skip: 'Platform.isAndroid == false on runner — see T11 for seam version',
    );

    // -----------------------------------------------------------------------
    // Disable case — does NOT gate on Platform.isAndroid → runs everywhere.
    // -----------------------------------------------------------------------

    test('loaded completes once the persisted consent is the state', () async {
      // The pause a shell mounted under `paused` takes waits for it: read
      // before, the consent is the constructor's `false`.
      SharedPreferences.setMockInitialValues({
        kBackgroundSharingKey: true,
        kLocationDisclosureBackgroundAcceptedKey: true,
      });
      final notifier = BackgroundSharingNotifier(
        endBackgroundSends: () {},
        ensurePermissions: stubThatThrows(),
      );
      expect(notifier.state, isFalse, reason: 'premise: still loading');

      await notifier.loaded;

      expect(notifier.state, isTrue);
    });

    test('an iOS session arm that never answers does not hold loaded past '
        'its bound, and the consent still reads off', () {
      // The pause a shell mounted under `paused` takes waits on `loaded`: a
      // platform call that never answered used to keep that pause from ever
      // running. Failing toward the pause: the state stays `false`, the
      // branch that stops everything.
      fakeAsync((async) {
        SharedPreferences.setMockInitialValues({
          kBackgroundSharingKey: true,
          kLocationDisclosureBackgroundAcceptedKey: true,
        });
        final arm = Completer<void>();
        final notifier = BackgroundSharingNotifier(
          endBackgroundSends: () {},
          ensurePermissions: stubThatThrows(),
          iosBackgroundSession: _HangingSession(arm.future),
          isIOS: true,
        );
        var loaded = false;
        unawaited(notifier.loaded.then((_) => loaded = true));

        async.elapse(kConsentArmBound - const Duration(milliseconds: 1));
        expect(loaded, isFalse, reason: 'the bound is not the wait itself');
        async.elapse(const Duration(milliseconds: 1));
        expect(loaded, isTrue);
        expect(notifier.state, isFalse);

        arm.complete();
        async.flushMicrotasks();
        expect(notifier.state, isTrue, reason: 'the answer still lands');
      });
    });

    test(
      'disable → state false, prefs false, no permission check called',
      () async {
        SharedPreferences.setMockInitialValues({kBackgroundSharingKey: true,
        kLocationDisclosureBackgroundAcceptedKey: true});

        // stubThatThrows proves the permission check is NOT called when
        // disabling (production code only checks when enabled && _isAndroid).
        final notifier = BackgroundSharingNotifier(
          endBackgroundSends: () {},
          ensurePermissions: stubThatThrows(),
        );
        await Future<void>.delayed(Duration.zero); // let _load() settle

        final result = await notifier.setEnabled(enabled: false);

        expect(notifier.state, isFalse);
        expect(result, isNull, reason: 'disabling always returns null');

        final prefs = await SharedPreferences.getInstance();
        expect(prefs.getBool(kBackgroundSharingKey), isFalse);
      },
    );

    // -----------------------------------------------------------------------
    // Non-Android enable — the Android permission gate is skipped. On this
    // Linux runner Platform.isIOS is also false, so the iOS Always escalation
    // is NOT exercised here; that path is covered by the isIOS:true seam tests
    // in the "iOS Always escalation" group below.
    // -----------------------------------------------------------------------

    test('non-Android: enable → state true, prefs true, returns null '
        '(no permission check)', () async {
      final notifier = BackgroundSharingNotifier(
        endBackgroundSends: () {},
        ensurePermissions: stubThatThrows(),
      );
      await Future<void>.delayed(Duration.zero);

      final result = await notifier.setEnabled(enabled: true);

      expect(notifier.state, isTrue);
      expect(
        result,
        isNull,
        reason: 'non-Android enable skips permission check and returns null',
      );

      final prefs = await SharedPreferences.getInstance();
      expect(prefs.getBool(kBackgroundSharingKey), isTrue);
    });
  });

  // ---------------------------------------------------------------------------
  // Test Set 4: backgroundServiceLifecycleProvider — platform matrix (T6–T8)
  // ---------------------------------------------------------------------------

  group('backgroundServiceLifecycleProvider — platform matrix (T6–T8)', () {
    setUp(() {
      SharedPreferences.setMockInitialValues({});
    });

    // -----------------------------------------------------------------------
    // T6: Android + identity loaded + enabled → startService called once
    // -----------------------------------------------------------------------
    test(
      'T6: Android + enabled=true + identity loaded → startService called once',
      () async {
        // Pre-seed prefs so BackgroundSharingNotifier._load() sets state=true
        // without a race against setEnabled().
        SharedPreferences.setMockInitialValues({kBackgroundSharingKey: true,
        kLocationDisclosureBackgroundAcceptedKey: true});

        final tracker = _ServiceCallTracker();

        final container = ProviderContainer(
          overrides: [
            platformIsAndroidProvider.overrideWithValue(true),
            identityServiceProvider.overrideWithValue(
              _FakeIdentityService(identity: _loadedIdentity),
            ),
            backgroundServiceFunctionsProvider.overrideWithValue((
              start: tracker.start,
              stop: tracker.stop,
            )),
          ],
        );
        addTearDown(container.dispose);

        // Force notifier creation so _load() fires, then pump to let
        // _load() complete (reads kBackgroundSharingKey=true from prefs).
        container.read(backgroundSharingProvider.notifier);
        await Future<void>.delayed(Duration.zero);

        // Let the identity FutureProvider resolve.
        await container.read(identityProvider.future);

        // Reading the lifecycle provider triggers its synchronous body.
        // At this point: isAndroid=true, enabled=true, identity=loaded.
        // The lifecycle provider acts only once the persisted consent has
        // loaded (a cold launch must not act on the toggle's initial false).
        await container.read(backgroundSharingLoadedProvider.future);
        container.read(backgroundServiceLifecycleProvider);

        // Allow any unawaited start/stop futures to drain.
        await Future<void>.delayed(Duration.zero);

        expect(
          tracker.startCallCount,
          equals(1),
          reason:
              'startService must be called exactly once when Android, '
              'enabled=true, and identity is loaded',
        );
        expect(
          tracker.stopCallCount,
          equals(0),
          reason: 'stopService must not be called in the happy path',
        );
      },
    );

    // -----------------------------------------------------------------------
    // The notification is the only Haven surface a backgrounded user reads,
    // and the service isolate cannot localize: it has no widget tree. So the
    // text has to be resolved HERE, in the app's language, and handed over.
    // -----------------------------------------------------------------------
    test(
      'the start request carries the notification text in the app language',
      () async {
        SharedPreferences.setMockInitialValues({
          kBackgroundSharingKey: true,
          kLocationDisclosureBackgroundAcceptedKey: true,
        });

        final tracker = _ServiceCallTracker();

        final container = ProviderContainer(
          overrides: [
            platformIsAndroidProvider.overrideWithValue(true),
            identityServiceProvider.overrideWithValue(
              _FakeIdentityService(identity: _loadedIdentity),
            ),
            backgroundServiceFunctionsProvider.overrideWithValue((
              start: tracker.start,
              stop: tracker.stop,
            )),
            localeControllerProvider.overrideWith(
              (ref) => LocaleController(const Locale('tr')),
            ),
          ],
        );
        addTearDown(container.dispose);

        container.read(backgroundSharingProvider.notifier);
        await Future<void>.delayed(Duration.zero);
        await container.read(identityProvider.future);
        // The lifecycle provider acts only once the persisted consent has
        // loaded (a cold launch must not act on the toggle's initial false).
        await container.read(backgroundSharingLoadedProvider.future);
        container.read(backgroundServiceLifecycleProvider);
        await Future<void>.delayed(Duration.zero);

        expect(
          tracker.lastNotificationText,
          lookupAppLocalizations(const Locale('tr')).fgsNotificationSharing,
          reason: 'the service must be started with the copy for the chosen '
              'language, because it can never resolve one itself',
        );
        expect(
          tracker.lastNotificationText,
          isNot(
            lookupAppLocalizations(const Locale('en')).fgsNotificationSharing,
          ),
          reason: 'and a resolution that quietly falls back to English would '
              'satisfy the assertion above only by coincidence',
        );
      },
    );

    // -----------------------------------------------------------------------
    // Resume re-assert: a silently-dead FGS must be restarted without the
    // user guessing to toggle sharing off and on.
    // -----------------------------------------------------------------------
    test(
      'a foreground resume re-asserts startService while enabled, and stops '
      'doing so once the provider is disposed',
      () async {
        SharedPreferences.setMockInitialValues({
          kBackgroundSharingKey: true,
          kLocationDisclosureBackgroundAcceptedKey: true,
        });

        final binding = TestWidgetsFlutterBinding.ensureInitialized();
        final tracker = _ServiceCallTracker();

        final container = ProviderContainer(
          overrides: [
            platformIsAndroidProvider.overrideWithValue(true),
            identityServiceProvider.overrideWithValue(
              _FakeIdentityService(identity: _loadedIdentity),
            ),
            backgroundServiceFunctionsProvider.overrideWithValue((
              start: tracker.start,
              stop: tracker.stop,
            )),
          ],
        );

        container.read(backgroundSharingProvider.notifier);
        await Future<void>.delayed(Duration.zero);
        await container.read(identityProvider.future);
        // The lifecycle provider acts only once the persisted consent has
        // loaded (a cold launch must not act on the toggle's initial false).
        await container.read(backgroundSharingLoadedProvider.future);
        container.read(backgroundServiceLifecycleProvider);
        await Future<void>.delayed(Duration.zero);
        expect(tracker.startCallCount, equals(1), reason: 'baseline start');

        // The provider's INPUTS have not changed, so nothing re-evaluates it.
        // This is exactly the state a silently-dead service leaves behind (an
        // OEM battery manager killed it; a restart after the FGS handed the
        // MLS session back failed) — and before this, the only recovery was
        // for the user to guess at toggling sharing off and on again.
        binding
          ..handleAppLifecycleStateChanged(AppLifecycleState.inactive)
          ..handleAppLifecycleStateChanged(AppLifecycleState.resumed);
        await Future<void>.delayed(Duration.zero);

        expect(
          tracker.startCallCount,
          equals(2),
          reason:
              'a resume must re-assert the service; startService itself '
              'no-ops when it is already running, and `resumed` is the only '
              'lifecycle state Android 12+ accepts a '
              'FOREGROUND_SERVICE_LOCATION start from',
        );

        // Only `resumed` re-asserts: a pause must not try to start a service
        // from a non-visible activity (Android 12+ rejects that outright).
        binding
          ..handleAppLifecycleStateChanged(AppLifecycleState.inactive)
          ..handleAppLifecycleStateChanged(AppLifecycleState.hidden)
          ..handleAppLifecycleStateChanged(AppLifecycleState.paused);
        await Future<void>.delayed(Duration.zero);
        expect(
          tracker.startCallCount,
          equals(2),
          reason: 'backgrounding must not issue a start request',
        );

        // Disposing the provider must detach the observer, or a torn-down
        // container keeps resurrecting the service after opt-out.
        container.dispose();
        binding
          ..handleAppLifecycleStateChanged(AppLifecycleState.hidden)
          ..handleAppLifecycleStateChanged(AppLifecycleState.inactive)
          ..handleAppLifecycleStateChanged(AppLifecycleState.resumed);
        await Future<void>.delayed(Duration.zero);
        expect(
          tracker.startCallCount,
          equals(2),
          reason:
              'the lifecycle observer must be removed on dispose — a leaked '
              'one would restart the service for a container that is gone',
        );
      },
    );

    test('no lifecycle observer is installed on a non-Android platform',
        () async {
      SharedPreferences.setMockInitialValues({
        kBackgroundSharingKey: true,
        kLocationDisclosureBackgroundAcceptedKey: true,
      });

      final binding = TestWidgetsFlutterBinding.ensureInitialized();
      final tracker = _ServiceCallTracker();

      final container = ProviderContainer(
        overrides: [
          platformIsAndroidProvider.overrideWithValue(false),
          identityServiceProvider.overrideWithValue(
            _FakeIdentityService(identity: _loadedIdentity),
          ),
          backgroundServiceFunctionsProvider.overrideWithValue((
            start: tracker.start,
            stop: tracker.stop,
          )),
        ],
      );
      addTearDown(container.dispose);

      container.read(backgroundSharingProvider.notifier);
      await Future<void>.delayed(Duration.zero);
      await container.read(identityProvider.future);
      container.read(backgroundServiceLifecycleProvider);

      binding
        ..handleAppLifecycleStateChanged(AppLifecycleState.inactive)
        ..handleAppLifecycleStateChanged(AppLifecycleState.resumed);
      await Future<void>.delayed(Duration.zero);

      expect(
        tracker.startCallCount,
        equals(0),
        reason:
            'iOS has no foreground service; a resume there must not reach '
            'the Android plugin at all',
      );
    });

    // -----------------------------------------------------------------------
    // T7: enabled=false → stop called; identity=null → stop called
    // -----------------------------------------------------------------------
    test(
      'T7a: Android + enabled=false → stopService called, startService not',
      () async {
        final tracker = _ServiceCallTracker();

        // Pre-seed: sharing is currently enabled.
        SharedPreferences.setMockInitialValues({kBackgroundSharingKey: false});

        final container = ProviderContainer(
          overrides: [
            platformIsAndroidProvider.overrideWithValue(true),
            identityServiceProvider.overrideWithValue(
              _FakeIdentityService(identity: _loadedIdentity),
            ),
            backgroundServiceFunctionsProvider.overrideWithValue((
              start: tracker.start,
              stop: tracker.stop,
            )),
          ],
        );
        addTearDown(container.dispose);

        // Sharing is disabled (default false via prefs).
        await container.read(identityProvider.future);
        // The lifecycle provider acts only once the persisted consent has
        // loaded (a cold launch must not act on the toggle's initial false).
        await container.read(backgroundSharingLoadedProvider.future);
        container.read(backgroundServiceLifecycleProvider);
        await Future<void>.delayed(Duration.zero);

        expect(
          tracker.stopCallCount,
          greaterThanOrEqualTo(1),
          reason:
              'stopService must be called when enabled=false even if '
              'identity is loaded',
        );
        expect(
          tracker.startCallCount,
          equals(0),
          reason:
              'startService must not be called when background sharing '
              'is disabled',
        );
      },
    );

    test(
      'T7b: Android + identity=null → stopService called, startService not',
      () async {
        final tracker = _ServiceCallTracker();

        SharedPreferences.setMockInitialValues({kBackgroundSharingKey: true,
        kLocationDisclosureBackgroundAcceptedKey: true});

        final container = ProviderContainer(
          overrides: [
            platformIsAndroidProvider.overrideWithValue(true),
            identityServiceProvider.overrideWithValue(
              // No identity — returns null.
              _FakeIdentityService(identity: null),
            ),
            backgroundServiceFunctionsProvider.overrideWithValue((
              start: tracker.start,
              stop: tracker.stop,
            )),
          ],
        );
        addTearDown(container.dispose);

        await container.read(identityProvider.future);
        // The lifecycle provider acts only once the persisted consent has
        // loaded (a cold launch must not act on the toggle's initial false).
        await container.read(backgroundSharingLoadedProvider.future);
        container.read(backgroundServiceLifecycleProvider);
        await Future<void>.delayed(Duration.zero);

        expect(
          tracker.stopCallCount,
          greaterThanOrEqualTo(1),
          reason:
              'stopService must be called when identity is null even if '
              'background sharing is toggled on',
        );
        expect(
          tracker.startCallCount,
          equals(0),
          reason: 'startService must not be called when there is no identity',
        );
      },
    );

    // -----------------------------------------------------------------------
    // T8: platformIsAndroid=false (iOS) → neither start nor stop called
    // -----------------------------------------------------------------------
    test('T8: non-Android (platformIsAndroid=false) → '
        'neither start nor stop is called (early-return)', () async {
      final tracker = _ServiceCallTracker();

      SharedPreferences.setMockInitialValues({kBackgroundSharingKey: true,
        kLocationDisclosureBackgroundAcceptedKey: true});

      final container = ProviderContainer(
        overrides: [
          // Simulate iOS / Linux test runner.
          platformIsAndroidProvider.overrideWithValue(false),
          identityServiceProvider.overrideWithValue(
            _FakeIdentityService(identity: _loadedIdentity),
          ),
          backgroundServiceFunctionsProvider.overrideWithValue((
            start: tracker.start,
            stop: tracker.stop,
          )),
        ],
      );
      addTearDown(container.dispose);

      await container.read(identityProvider.future);

      // Reading must not throw — provider must early-return silently.
      expect(
        () => container.read(backgroundServiceLifecycleProvider),
        returnsNormally,
        reason:
            'reading backgroundServiceLifecycleProvider on non-Android '
            'must not throw',
      );

      await Future<void>.delayed(Duration.zero);

      expect(
        tracker.startCallCount,
        equals(0),
        reason: 'startService must never be called on non-Android platforms',
      );
      expect(
        tracker.stopCallCount,
        equals(0),
        reason:
            'stopService must never be called by this provider on '
            'non-Android platforms (onDispose still runs but that is '
            'allowed — we verify no calls during the body execution)',
      );
    });

    // Legacy test retained from Test Set 4 for backward compatibility.
    test('non-Android (platformIsAndroid = false) is a no-op — '
        'provider reads without throwing', () {
      final container = ProviderContainer(
        overrides: [platformIsAndroidProvider.overrideWithValue(false)],
      );
      addTearDown(container.dispose);

      // Reading the provider on a non-Android platform must not throw.
      expect(
        () => container.read(backgroundServiceLifecycleProvider),
        returnsNormally,
        reason:
            'provider must return early without calling any static '
            'BackgroundLocationManager method on non-Android',
      );
    });
  });

  // ---------------------------------------------------------------------------
  // Test Set 5: BackgroundSharingNotifier persistence / load
  // ---------------------------------------------------------------------------

  group('BackgroundSharingNotifier — persistence and load', () {
    // -----------------------------------------------------------------------
    // Case 1: Loads true from prefs on construction.
    // -----------------------------------------------------------------------
    test(
      'loads true from prefs on construction when key is preset to true',
      () async {
        SharedPreferences.setMockInitialValues({kBackgroundSharingKey: true,
        kLocationDisclosureBackgroundAcceptedKey: true});

        final notifier = BackgroundSharingNotifier(
          endBackgroundSends: () {},
          ensurePermissions: stubThatThrows(),
        );

        // _load() is async fire-and-forget; pump the event loop.
        await Future<void>.delayed(Duration.zero);

        expect(
          notifier.state,
          isTrue,
          reason: 'notifier must load persisted true on construction',
        );
      },
    );

    // -----------------------------------------------------------------------
    // Case 2: Loads false (default) when key is unset.
    // -----------------------------------------------------------------------
    test(
      'loads false (default) from prefs on construction when key is unset',
      () async {
        SharedPreferences.setMockInitialValues({});

        final notifier = BackgroundSharingNotifier(
          endBackgroundSends: () {},
          ensurePermissions: stubThatThrows(),
        );
        await Future<void>.delayed(Duration.zero);

        expect(
          notifier.state,
          isFalse,
          reason: 'notifier must default to false when key is absent',
        );
      },
    );

    // -----------------------------------------------------------------------
    // Case 3: Loads false from prefs when key is explicitly false.
    // -----------------------------------------------------------------------
    test(
      'loads false from prefs on construction when key is preset to false',
      () async {
        SharedPreferences.setMockInitialValues({kBackgroundSharingKey: false});

        final notifier = BackgroundSharingNotifier(
          endBackgroundSends: () {},
          ensurePermissions: stubThatThrows(),
        );
        await Future<void>.delayed(Duration.zero);

        expect(
          notifier.state,
          isFalse,
          reason: 'notifier must load persisted false on construction',
        );
      },
    );

    // -----------------------------------------------------------------------
    // Case 4: Persists to prefs on setEnabled(false) even when initial true.
    // -----------------------------------------------------------------------
    test(
      'persists false to prefs on setEnabled(false) when initial state is true',
      () async {
        SharedPreferences.setMockInitialValues({kBackgroundSharingKey: true,
        kLocationDisclosureBackgroundAcceptedKey: true});

        final notifier = BackgroundSharingNotifier(
          endBackgroundSends: () {},
          ensurePermissions: stubThatThrows(),
        );
        await Future<void>.delayed(Duration.zero);
        expect(notifier.state, isTrue); // baseline

        await notifier.setEnabled(enabled: false);

        expect(notifier.state, isFalse);
        final prefs = await SharedPreferences.getInstance();
        expect(
          prefs.getBool(kBackgroundSharingKey),
          isFalse,
          reason:
              'setEnabled(false) must write false to prefs regardless of '
              'initial state',
        );
      },
    );

    // -----------------------------------------------------------------------
    // Case 5: Survives prefs reload — new notifier reads value persisted by
    //         the previous one.
    // -----------------------------------------------------------------------
    test(
      'survives prefs reload: new notifier reads value written by previous',
      () async {
        // The background disclosure is seeded (but NOT the sharing key) so
        // this mirrors the real flow: the UI runs
        // `ensureDisclosed(includeBackground: true)` — which writes this flag —
        // and only then calls `setEnabled`. Without it, `_load()` reconciles
        // the persisted `true` back to false and the reload assertion below
        // would fail for an unrelated reason.
        SharedPreferences.setMockInitialValues({
          kLocationDisclosureBackgroundAcceptedKey: true,
        });

        // First notifier: starts at false, then enables (non-Android path).
        final firstNotifier = BackgroundSharingNotifier(
          endBackgroundSends: () {},
          ensurePermissions: stubThatThrows(),
        );
        await Future<void>.delayed(Duration.zero);
        expect(firstNotifier.state, isFalse);

        // Enable: non-Android path returns null, no permission check.
        await firstNotifier.setEnabled(enabled: true);
        expect(firstNotifier.state, isTrue);

        // Confirm value in prefs before constructing the second notifier.
        final prefs = await SharedPreferences.getInstance();
        expect(prefs.getBool(kBackgroundSharingKey), isTrue);

        // Second notifier — simulates a new app session / widget rebuild.
        final secondNotifier = BackgroundSharingNotifier(
          endBackgroundSends: () {},
          ensurePermissions: stubThatThrows(),
        );
        await Future<void>.delayed(Duration.zero);

        expect(
          secondNotifier.state,
          isTrue,
          reason:
              'second notifier must read the true value written by the first',
        );
      },
    );

    // -----------------------------------------------------------------------
    // Case 6: fail-closed reconcile of a pre-disclosure persisted state.
    //
    // `kBackgroundSharingKey` shipped 2026-04-18; the BACKGROUND disclosure
    // flag only on 2026-06-07. A user who enabled sharing in that window has
    // `true` persisted with no background disclosure. The background publisher
    // now refuses to publish without it, so leaving the toggle on would run a
    // foreground service showing "Haven is sending and receiving location
    // information" while nothing is ever sent, with no way to recover.
    // -----------------------------------------------------------------------
    test(
      'reconciles enabled-without-background-disclosure to false and persists '
      'it',
      () async {
        SharedPreferences.setMockInitialValues({kBackgroundSharingKey: true});

        final notifier = BackgroundSharingNotifier(
          endBackgroundSends: () {},
          ensurePermissions: stubThatThrows(),
        );
        await Future<void>.delayed(Duration.zero);

        expect(
          notifier.state,
          isFalse,
          reason: 'background sharing persisted without an accepted background '
              'disclosure must fail closed, not silently keep a service that '
              'cannot publish',
        );

        final prefs = await SharedPreferences.getInstance();
        expect(
          prefs.getBool(kBackgroundSharingKey),
          isFalse,
          reason: 'the reconciled value must be PERSISTED so the toggle '
              're-shows the disclosure on the next enable, rather than '
              'reverting to the broken state on the next launch',
        );
      },
    );

    test(
      'leaves enabled state alone when the background disclosure IS accepted',
      () async {
        // The negative control for the reconcile: it must not disable a user
        // who genuinely consented.
        SharedPreferences.setMockInitialValues({
          kBackgroundSharingKey: true,
          kLocationDisclosureBackgroundAcceptedKey: true,
        });

        final notifier = BackgroundSharingNotifier(
          endBackgroundSends: () {},
          ensurePermissions: stubThatThrows(),
        );
        await Future<void>.delayed(Duration.zero);

        expect(notifier.state, isTrue);
        final prefs = await SharedPreferences.getInstance();
        expect(prefs.getBool(kBackgroundSharingKey), isTrue);
      },
    );
  });

  // ---------------------------------------------------------------------------
  // T9–T11: BackgroundSharingNotifier Android-seam permission cases
  //
  // These use the isAndroid constructor parameter to force the Android branch
  // on any test runner, removing the need to skip on Linux CI.
  // ---------------------------------------------------------------------------

  group(
    'BackgroundSharingNotifier — Android-seam permission cases (T9–T11)',
    () {
      setUp(() {
        SharedPreferences.setMockInitialValues({});
      });

      // -----------------------------------------------------------------------
      // T9: Android + enable + EnsurePermissionsGranted
      //     → state true, prefs persisted to true
      // -----------------------------------------------------------------------
      test('T9: Android (seam) + enable + Granted → state true, prefs true, '
          'returns EnsurePermissionsGranted', () async {
        final notifier = BackgroundSharingNotifier(
          endBackgroundSends: () {},
          ensurePermissions: stubReturning(const EnsurePermissionsGranted()),
          isAndroid: true,
        );
        await Future<void>.delayed(Duration.zero);

        final result = await notifier.setEnabled(enabled: true);

        expect(
          notifier.state,
          isTrue,
          reason: 'state must be true when permissions are granted on Android',
        );
        expect(
          result,
          isA<EnsurePermissionsGranted>(),
          reason: 'result must surface the Granted result to the caller',
        );

        final prefs = await SharedPreferences.getInstance();
        expect(
          prefs.getBool(kBackgroundSharingKey),
          isTrue,
          reason:
              'kBackgroundSharingKey must be persisted to true when '
              'permissions are granted',
        );
      });

      // -----------------------------------------------------------------------
      // T10: Android + enable + EnsurePermissionsNotificationDenied
      //     → state false, prefs persisted to false
      //
      // This confirms the S1 fix: notification denial is fatal — the toggle
      // must not be left as true in prefs, which would cause the service to
      // auto-start on next launch without a notification (invisible FGS on
      // Android 13+, killed immediately by many OEMs).
      // -----------------------------------------------------------------------
      test('T10: Android (seam) + enable + NotificationDenied → '
          'state false, prefs persisted to false (S1 fix)', () async {
        final notifier = BackgroundSharingNotifier(
          endBackgroundSends: () {},
          ensurePermissions: stubReturning(
            const EnsurePermissionsNotificationDenied(),
          ),
          isAndroid: true,
        );
        await Future<void>.delayed(Duration.zero);

        final result = await notifier.setEnabled(enabled: true);

        expect(
          notifier.state,
          isFalse,
          reason: 'notification denial is fatal — toggle must remain OFF',
        );
        expect(
          result,
          isA<EnsurePermissionsNotificationDenied>(),
          reason:
              'result must surface the NotificationDenied result so the '
              'caller can show error UI',
        );

        final prefs = await SharedPreferences.getInstance();
        expect(
          prefs.getBool(kBackgroundSharingKey),
          isNot(isTrue),
          reason:
              'kBackgroundSharingKey must NOT be persisted as true when '
              'notification permission is denied — a stale true would '
              'cause auto-start without a notification on next launch',
        );
      });

      // -----------------------------------------------------------------------
      // T11: Android + enable + EnsurePermissionsBatteryOptDenied
      //     → state true (soft warning), prefs persisted to true,
      //       result surfaced to caller
      // -----------------------------------------------------------------------
      test(
        'T11: Android (seam) + enable + BatteryOptDenied → '
        'state true, prefs true, returns BatteryOptDenied (soft warning)',
        () async {
          final notifier = BackgroundSharingNotifier(
            endBackgroundSends: () {},
            ensurePermissions: stubReturning(
              const EnsurePermissionsBatteryOptDenied(),
            ),
            isAndroid: true,
          );
          await Future<void>.delayed(Duration.zero);

          final result = await notifier.setEnabled(enabled: true);

          expect(
            notifier.state,
            isTrue,
            reason:
                'battery-optimization denial is a soft warning — the '
                'service can still start; toggle stays ON',
          );
          expect(
            result,
            isA<EnsurePermissionsBatteryOptDenied>(),
            reason:
                'result must surface BatteryOptDenied so the caller can '
                'show an advisory snackbar about possible Doze throttling',
          );

          final prefs = await SharedPreferences.getInstance();
          expect(
            prefs.getBool(kBackgroundSharingKey),
            isTrue,
            reason:
                'kBackgroundSharingKey must be persisted to true even when '
                'battery optimization is denied (soft warning, not fatal)',
          );
          expect(
            prefs.getBool(kBatteryOptimizationDeniedKey),
            isTrue,
            reason:
                'the denial must OUTLIVE the returned result: the settings '
                'page shows it once in a snackbar and onboarding discards it '
                'entirely, so without this the user can never afterwards '
                'discover why an OEM keeps killing the service',
          );
        },
      );

      // -----------------------------------------------------------------------
      // The granted case must CLEAR a previously recorded denial, or the
      // advisory becomes permanent once shown.
      // -----------------------------------------------------------------------
      test(
        'Android (seam) + enable + Granted clears a previously recorded '
        'battery-optimization denial',
        () async {
          SharedPreferences.setMockInitialValues({
            kBatteryOptimizationDeniedKey: true,
          });

          final notifier = BackgroundSharingNotifier(
            endBackgroundSends: () {},
            ensurePermissions: stubReturning(const EnsurePermissionsGranted()),
            isAndroid: true,
          );
          await Future<void>.delayed(Duration.zero);

          await notifier.setEnabled(enabled: true);

          final prefs = await SharedPreferences.getInstance();
          expect(
            prefs.getBool(kBatteryOptimizationDeniedKey),
            isFalse,
            reason:
                'a user who granted the exemption on a later attempt must '
                'stop seeing the advisory — a write-once flag would leave a '
                'permanent warning about a solved problem',
          );
        },
      );

      // -----------------------------------------------------------------------
      // A notification denial aborts BEFORE the battery probe, so it must not
      // fabricate a verdict about a question the OS was never asked.
      // -----------------------------------------------------------------------
      test(
        'Android (seam) + enable + NotificationDenied records no '
        'battery-optimization verdict',
        () async {
          final notifier = BackgroundSharingNotifier(
            endBackgroundSends: () {},
            ensurePermissions: stubReturning(
              const EnsurePermissionsNotificationDenied(),
            ),
            isAndroid: true,
          );
          await Future<void>.delayed(Duration.zero);

          await notifier.setEnabled(enabled: true);

          final prefs = await SharedPreferences.getInstance();
          expect(
            prefs.getBool(kBatteryOptimizationDeniedKey),
            isNull,
            reason:
                'ensurePermissions returns before probing the battery '
                'exemption on a notification denial; recording either answer '
                'would be a guess',
          );
        },
      );

      // -----------------------------------------------------------------------
      // Additional guard: Android seam + disable → ensurePermissions NOT called
      // -----------------------------------------------------------------------
      test('Android (seam) + disable → ensurePermissions not called, '
          'state false, prefs false', () async {
        SharedPreferences.setMockInitialValues({kBackgroundSharingKey: true,
        kLocationDisclosureBackgroundAcceptedKey: true});

        final notifier = BackgroundSharingNotifier(
          endBackgroundSends: () {},
          // stubThatThrows verifies the permission fn is never invoked.
          ensurePermissions: stubThatThrows(),
          isAndroid: true,
        );
        await Future<void>.delayed(Duration.zero);
        expect(notifier.state, isTrue); // verify initial load

        final result = await notifier.setEnabled(enabled: false);

        expect(notifier.state, isFalse);
        expect(
          result,
          isNull,
          reason: 'disabling on Android also returns null',
        );

        final prefs = await SharedPreferences.getInstance();
        expect(prefs.getBool(kBackgroundSharingKey), isFalse);
      });
    },
  );

  // ---------------------------------------------------------------------------
  // iOS "Always" escalation (the fix): enabling background sharing on iOS must
  // request CoreLocation "Always" via IosLocationAuthService. Uses the isIOS +
  // iosLocationAuth constructor seams so the iOS branch runs on any test
  // runner. Replaces the old dead-code escalation that called geolocator's
  // requestPermission() (a verified no-op on iOS).
  // ---------------------------------------------------------------------------

  group('BackgroundSharingNotifier — iOS Always escalation', () {
    setUp(() {
      SharedPreferences.setMockInitialValues({});
    });

    test('iOS (seam) + enable → requestAlways called once, state true, '
        'returns null', () async {
      final auth = _FakeIosLocationAuth();
      final notifier = BackgroundSharingNotifier(
        endBackgroundSends: () {},
        iosLocationAuth: auth,
        isIOS: true,
      );
      await Future<void>.delayed(Duration.zero);

      final result = await notifier.setEnabled(enabled: true);

      expect(
        auth.requestAlwaysCallCount,
        1,
        reason: 'enabling on iOS must request Always exactly once',
      );
      expect(notifier.state, isTrue);
      expect(result, isNull, reason: 'iOS enable returns null (no FGS gating)');

      final prefs = await SharedPreferences.getInstance();
      expect(prefs.getBool(kBackgroundSharingKey), isTrue);
    });

    test('iOS (seam) + enable + Always denied (whenInUse) → still enabled '
        '(escalation is non-blocking)', () async {
      final auth = _FakeIosLocationAuth(result: IosAuthStatus.whenInUse);
      final notifier = BackgroundSharingNotifier(
        endBackgroundSends: () {},
        iosLocationAuth: auth,
        isIOS: true,
      );
      await Future<void>.delayed(Duration.zero);

      await notifier.setEnabled(enabled: true);

      expect(auth.requestAlwaysCallCount, 1);
      expect(
        notifier.state,
        isTrue,
        reason: 'a denied Always must NOT revert the toggle',
      );
      final prefs = await SharedPreferences.getInstance();
      expect(prefs.getBool(kBackgroundSharingKey), isTrue);
    });

    test('iOS (seam) + enable + requestAlways throws → swallowed, toggle '
        'still ON', () async {
      final auth = _FakeIosLocationAuth(throwOnRequest: true);
      final notifier = BackgroundSharingNotifier(
        endBackgroundSends: () {},
        iosLocationAuth: auth,
        isIOS: true,
      );
      await Future<void>.delayed(Duration.zero);

      await notifier.setEnabled(enabled: true);

      expect(auth.requestAlwaysCallCount, 1);
      expect(
        notifier.state,
        isTrue,
        reason: 'a thrown Always request must not block enabling',
      );
    });

    test('iOS (seam) + disable → requestAlways NOT called', () async {
      final auth = _FakeIosLocationAuth();
      final notifier = BackgroundSharingNotifier(
        endBackgroundSends: () {},
        iosLocationAuth: auth,
        isIOS: true,
      );
      await Future<void>.delayed(Duration.zero);

      await notifier.setEnabled(enabled: false);

      expect(
        auth.requestAlwaysCallCount,
        0,
        reason: 'disabling must never request Always',
      );
      expect(notifier.state, isFalse);
    });

    test('non-iOS + enable → requestAlways NOT called', () async {
      final auth = _FakeIosLocationAuth();
      final notifier = BackgroundSharingNotifier(
        endBackgroundSends: () {},
        iosLocationAuth: auth,
        isIOS: false,
      );
      await Future<void>.delayed(Duration.zero);

      await notifier.setEnabled(enabled: true);

      expect(
        auth.requestAlwaysCallCount,
        0,
        reason: 'the iOS escalation must be gated behind the _isIOS seam',
      );
      expect(notifier.state, isTrue);
    });
  });

  // ---------------------------------------------------------------------------
  // iOS background session arming: enabling background sharing on iOS must
  // arm the CoreLocation background session bridge (CLBackgroundActivitySession
  // / CLServiceSession) so the OS keeps delivering updates while backgrounded,
  // and disabling must release it. Session-before-state-flip ordering matters
  // because the state flip rebuilds the position stream (Apple's
  // session-before-updates rule), so arm() must land first. Uses the
  // iosBackgroundSession + isIOS constructor seams so the iOS branch runs on
  // any test runner.
  // ---------------------------------------------------------------------------

  group('BackgroundSharingNotifier — iOS background session arming', () {
    setUp(() {
      SharedPreferences.setMockInitialValues({});
    });

    test(
      'iOS (seam) + enable → arm called once, after the pref is persisted, '
      'before the state flip',
      () async {
        final prefs = await SharedPreferences.getInstance();
        late BackgroundSharingNotifier notifier;
        bool? persistedAtArmTime;
        bool? stateAtArmTime;
        final session = _FakeIosBackgroundSessionService(
          onArm: () {
            persistedAtArmTime = prefs.getBool(kBackgroundSharingKey);
            stateAtArmTime = notifier.state;
          },
        );
        notifier = BackgroundSharingNotifier(
          endBackgroundSends: () {},
          iosBackgroundSession: session,
          isIOS: true,
        );
        await Future<void>.delayed(Duration.zero);

        final result = await notifier.setEnabled(enabled: true);

        expect(
          session.calls,
          ['arm'],
          reason: 'enabling on iOS must arm the session exactly once and '
              'must never disarm it',
        );
        expect(
          persistedAtArmTime,
          isTrue,
          reason: 'the toggle must be persisted BEFORE arm is called — the '
              'native arm re-reads the persisted consent and no-ops while '
              'it is off',
        );
        expect(
          stateAtArmTime,
          isFalse,
          reason: 'arm must be called BEFORE the state flip, so the position '
              'stream rebuild sees a session already held',
        );
        expect(notifier.state, isTrue);
        expect(result, isNull);

        final finalPrefs = await SharedPreferences.getInstance();
        expect(finalPrefs.getBool(kBackgroundSharingKey), isTrue);
      },
    );

    test(
      'iOS (seam) + enable + requestAlways throws → arm still called once, '
      'toggle still ON (escalation is non-blocking)',
      () async {
        final auth = _FakeIosLocationAuth(throwOnRequest: true);
        final session = _FakeIosBackgroundSessionService();
        final notifier = BackgroundSharingNotifier(
          endBackgroundSends: () {},
          iosLocationAuth: auth,
          iosBackgroundSession: session,
          isIOS: true,
        );
        await Future<void>.delayed(Duration.zero);

        await notifier.setEnabled(enabled: true);

        expect(
          session.armCallCount,
          1,
          reason: 'session arming must proceed even when the Always request '
              'throws — arming does not depend on the escalation succeeding',
        );
        expect(session.disarmCallCount, 0);
        expect(notifier.state, isTrue);
      },
    );

    test('iOS (seam) + disable → disarm called exactly once, arm never '
        'called', () async {
      final session = _FakeIosBackgroundSessionService();
      final notifier = BackgroundSharingNotifier(
        endBackgroundSends: () {},
        iosBackgroundSession: session,
        isIOS: true,
      );
      await Future<void>.delayed(Duration.zero);

      await notifier.setEnabled(enabled: false);
      // disarm() is fire-and-forget (unawaited) inside setEnabled — flush
      // the microtask queue before asserting.
      await Future<void>.delayed(Duration.zero);

      expect(session.calls, ['disarm']);
      expect(notifier.state, isFalse);
    });

    test(
      'iOS (seam) + load resolves persisted true (background disclosure '
      'accepted) → arm called once, before the state flip',
      () async {
        SharedPreferences.setMockInitialValues({
          kBackgroundSharingKey: true,
          kLocationDisclosureBackgroundAcceptedKey: true,
        });

        late BackgroundSharingNotifier notifier;
        bool? stateAtArmTime;
        final session = _FakeIosBackgroundSessionService(
          onArm: () => stateAtArmTime = notifier.state,
        );
        notifier = BackgroundSharingNotifier(
          endBackgroundSends: () {},
          iosBackgroundSession: session,
          isIOS: true,
        );
        await Future<void>.delayed(Duration.zero); // let _load() complete

        expect(
          session.calls,
          ['arm'],
          reason: 'load must re-arm the session when the persisted toggle '
              'resolves true on iOS (A3-lag re-arm)',
        );
        expect(
          stateAtArmTime,
          isFalse,
          reason: 'load must arm the session BEFORE flipping state '
              '(session-before-stream-rebuild ordering)',
        );
        expect(notifier.state, isTrue);
      },
    );

    test(
      'iOS (seam) + load resolves persisted true WITHOUT the background '
      'disclosure (fail-closed reconcile) → disarm called, arm never',
      () async {
        SharedPreferences.setMockInitialValues({kBackgroundSharingKey: true});

        final session = _FakeIosBackgroundSessionService();
        final notifier = BackgroundSharingNotifier(
          endBackgroundSends: () {},
          iosBackgroundSession: session,
          isIOS: true,
        );
        await Future<void>.delayed(Duration.zero);

        expect(
          session.calls,
          ['disarm'],
          reason: 'the native launch-time arm read the stale persisted true '
              'BEFORE this reconcile ran, so writing the pref alone would '
              'leave an OS keep-alive held for a user whose background '
              'disclosure was never accepted — the reconcile must actively '
              'disarm (and must never arm)',
        );
        expect(notifier.state, isFalse);
      },
    );

    test(
      'iOS (seam) + load resolves persisted false → arm not called',
      () async {
        SharedPreferences.setMockInitialValues({kBackgroundSharingKey: false});

        final session = _FakeIosBackgroundSessionService();
        final notifier = BackgroundSharingNotifier(
          endBackgroundSends: () {},
          iosBackgroundSession: session,
          isIOS: true,
        );
        await Future<void>.delayed(Duration.zero);

        expect(session.calls, isEmpty);
        expect(notifier.state, isFalse);
      },
    );

    test(
      'non-iOS (isIOS: false) + enable and disable → neither arm nor disarm '
      'called',
      () async {
        final session = _FakeIosBackgroundSessionService();
        final notifier = BackgroundSharingNotifier(
          endBackgroundSends: () {},
          iosBackgroundSession: session,
          isIOS: false,
        );
        await Future<void>.delayed(Duration.zero);

        await notifier.setEnabled(enabled: true);
        expect(notifier.state, isTrue);

        await notifier.setEnabled(enabled: false);
        await Future<void>.delayed(Duration.zero);
        expect(notifier.state, isFalse);

        expect(
          session.calls,
          isEmpty,
          reason: 'the CoreLocation session bridge must be gated behind the '
              '_isIOS seam on both enable and disable',
        );
      },
    );
  });

  group('backgroundServiceLifecycleProvider — a cold launch never stops a '
      'running service (D2)', () {
    setUp(() => SharedPreferences.setMockInitialValues({}));

    ({ProviderContainer container, _FakeFgs fgs}) launch({
      required Completer<bool> consent,
      required IdentityService identity,
    }) {
      final fgs = _FakeFgs(running: true);
      final container = ProviderContainer(
        overrides: [
          platformIsAndroidProvider.overrideWithValue(true),
          identityServiceProvider.overrideWithValue(identity),
          backgroundSharingProvider.overrideWith(
            (ref) => _GatedSharingNotifier(consent),
          ),
          backgroundServiceFunctionsProvider.overrideWithValue((
            start: fgs.start,
            stop: fgs.stop,
          )),
        ],
      );
      addTearDown(container.dispose);
      // Listened, as MapShell's build watches it, so it rebuilds on change.
      container.listen(backgroundServiceLifecycleProvider, (_, _) {});
      return (container: container, fgs: fgs);
    }

    test(
      'identity first, consent second: the service is never stopped',
      () async {
        final consent = Completer<bool>();
        final release = Completer<void>();
        final l = launch(
          consent: consent,
          identity: _HeldIdentityService(release),
        );

        release.complete();
        await l.container.read(identityProvider.future);
        await pumpEventQueue();
        expect(
          (l.fgs.startCalls, l.fgs.stopCalls),
          (0, 0),
          reason:
              'before the consent has loaded, the toggle reads its initial '
              'false: acting on it stops a service a boot or a swipe-away '
              'left running, and writes the stop the next boot obeys',
        );

        consent.complete(true);
        await pumpEventQueue();
        expect(l.fgs.stopCalls, 0);
        expect(l.fgs.running, isTrue);
      },
    );

    test(
      'consent first, identity second: the service is never stopped',
      () async {
        final consent = Completer<bool>();
        final release = Completer<void>();
        final l = launch(
          consent: consent,
          identity: _HeldIdentityService(release),
        );

        consent.complete(true);
        await pumpEventQueue();
        release.complete();
        await l.container.read(identityProvider.future);
        await pumpEventQueue();

        expect(
          l.fgs.stopCalls,
          0,
          reason:
              'the build where enabled and identity first both hold must '
              'not inherit a stop from the build before it',
        );
        expect(l.fgs.running, isTrue);
        expect(l.fgs.startCalls, greaterThanOrEqualTo(1));
      },
    );

    test(
      'an identity reload while sharing is on does not stop the service',
      () async {
        final consent = Completer<bool>()..complete(true);
        final l = launch(
          consent: consent,
          identity: _FakeIdentityService(identity: _loadedIdentity),
        );
        await l.container.read(identityProvider.future);
        await pumpEventQueue();

        l.container.invalidate(identityProvider);
        await l.container.read(identityProvider.future);
        await pumpEventQueue();

        expect(l.fgs.stopCalls, 0);
        expect(l.fgs.running, isTrue);
      },
    );

    test('a consent that loads false stops the service exactly once', () async {
      final consent = Completer<bool>();
      final l = launch(
        consent: consent,
        identity: _FakeIdentityService(identity: _loadedIdentity),
      );
      await l.container.read(identityProvider.future);
      await pumpEventQueue();
      expect(l.fgs.stopCalls, 0, reason: 'nothing acts before the load');

      consent.complete(false);
      await pumpEventQueue();

      expect(l.fgs.stopCalls, 1);
      expect(l.fgs.startCalls, 0);
      expect(l.fgs.running, isFalse);
    });
  });

  // On Android the stored consent is the notifier's first state when `main()`
  // supplied the preferences it had loaded, so nothing built in the same turn
  // (the position stream) sees a `false` that the load then turns on.
  group('backgroundSharingProvider — started at the stored consent on '
      'Android', () {
    Future<ProviderContainer> launch({
      required Map<String, Object> stored,
      bool isAndroid = true,
      bool launchPreferences = true,
    }) async {
      SharedPreferences.setMockInitialValues(stored);
      final prefs = await SharedPreferences.getInstance();
      final container = ProviderContainer(
        overrides: [
          platformIsAndroidProvider.overrideWithValue(isAndroid),
          if (launchPreferences)
            launchPreferencesProvider.overrideWithValue(prefs),
        ],
      );
      addTearDown(container.dispose);
      return container;
    }

    for (final (stored, consent) in <(Map<String, Object>, bool)>[
      (
        {
          kBackgroundSharingKey: true,
          kLocationDisclosureBackgroundAcceptedKey: true,
        },
        true,
      ),
      // Sharing stored on without the background disclosure: the load turns
      // it off, so it must never have read on.
      ({kBackgroundSharingKey: true}, false),
      (
        {
          kBackgroundSharingKey: true,
          kLocationDisclosureBackgroundAcceptedKey: false,
        },
        false,
      ),
      (
        {
          kBackgroundSharingKey: false,
          kLocationDisclosureBackgroundAcceptedKey: true,
        },
        false,
      ),
      ({kLocationDisclosureBackgroundAcceptedKey: true}, false),
      (<String, Object>{}, false),
    ]) {
      test('with $stored stored it starts at $consent, where the load '
          'leaves it', () async {
        final container = await launch(stored: stored);

        expect(container.read(backgroundSharingProvider), consent);

        await container.read(backgroundSharingProvider.notifier).loaded;
        expect(container.read(backgroundSharingProvider), consent);
      });
    }

    test(
      'the load turns nothing on or off, so nothing watching is rebuilt',
      () async {
        final container = await launch(
          stored: {
            kBackgroundSharingKey: true,
            kLocationDisclosureBackgroundAcceptedKey: true,
          },
        );
        final seen = <bool>[];
        container.listen<bool>(
          backgroundSharingProvider,
          (_, next) => seen.add(next),
          fireImmediately: true,
        );

        await container.read(backgroundSharingProvider.notifier).loaded;
        await pumpEventQueue();

        expect(seen, [true]);
      },
    );

    test(
      'not on another platform: it starts off and the load turns it on',
      () async {
        // iOS must hold the native session before the state reads on, which
        // only the load does.
        final container = await launch(
          stored: {
            kBackgroundSharingKey: true,
            kLocationDisclosureBackgroundAcceptedKey: true,
          },
          isAndroid: false,
        );

        expect(container.read(backgroundSharingProvider), isFalse);

        await container.read(backgroundSharingProvider.notifier).loaded;
        expect(container.read(backgroundSharingProvider), isTrue);
      },
    );

    test('not without the launch preferences: it starts off', () async {
      // An entrypoint that builds the app without running `main()`.
      final container = await launch(
        stored: {
          kBackgroundSharingKey: true,
          kLocationDisclosureBackgroundAcceptedKey: true,
        },
        launchPreferences: false,
      );

      expect(container.read(backgroundSharingProvider), isFalse);

      await container.read(backgroundSharingProvider.notifier).loaded;
      expect(container.read(backgroundSharingProvider), isTrue);
    });

    test('a stored value that cannot be read starts it off, and leaves it '
        'off', () async {
      final container = await launch(
        stored: {
          kBackgroundSharingKey: 'on',
          kLocationDisclosureBackgroundAcceptedKey: true,
        },
      );

      expect(container.read(backgroundSharingProvider), isFalse);

      await container.read(backgroundSharingProvider.notifier).loaded;
      expect(container.read(backgroundSharingProvider), isFalse);
    });

    test(
      'a load that fails leaves the consent off, whatever it started at',
      () async {
        // The stored value cannot be read, so the load fails; the notifier was
        // started on, as from a read the load can no longer confirm.
        SharedPreferences.setMockInitialValues({kBackgroundSharingKey: 'on'});
        final notifier = BackgroundSharingNotifier(
          endBackgroundSends: () {},
          ensurePermissions: stubThatThrows(),
          seed: true,
        );
        addTearDown(notifier.dispose);
        expect(notifier.state, isTrue, reason: 'premise');

        await notifier.loaded;

        expect(notifier.state, isFalse);
      },
    );
  });
}

/// An iOS background session whose arm answers only when [answer] does.
class _HangingSession extends _FakeIosBackgroundSessionService {
  _HangingSession(this.answer);

  final Future<void> answer;

  @override
  Future<void> arm() => answer;
}
