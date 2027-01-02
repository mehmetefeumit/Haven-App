/// Service providers for dependency injection.
///
/// These providers expose singleton instances of services throughout the app.
/// Override these in tests with mock implementations using ProviderScope.
library;

import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:haven/src/constants/profile_refresh_tiers.dart';
import 'package:haven/src/providers/background_location_provider.dart';
import 'package:haven/src/providers/circles_provider.dart';
import 'package:haven/src/providers/identity_provider.dart';
import 'package:haven/src/providers/invitation_provider.dart';
import 'package:haven/src/providers/live_sync_provider.dart';
import 'package:haven/src/providers/locale_provider.dart';
import 'package:haven/src/providers/maintenance_scheduler_provider.dart';
import 'package:haven/src/providers/location_sharing_provider.dart';
import 'package:haven/src/providers/member_profile_refresh_provider.dart';
// Intentional 2-file import cycle with sharing_health_provider.dart: the
// engine's status signals must DRIVE the health model's typed inputs, and that
// model in turn reads services from here. Dart resolves the cycle fine — both
// sides are lazily initialised top-level finals.
import 'package:haven/src/providers/sharing_health_provider.dart';
import 'package:haven/src/rust/api.dart';
import 'package:haven/src/services/mls_session_handover.dart';
import 'package:haven/src/services/background_location_task.dart';
import 'package:haven/src/services/background_location_manager.dart';
import 'package:haven/src/services/background_sends_gate.dart';
import 'package:haven/src/services/background_sends_permission.dart';
import 'package:haven/src/services/catchup_service.dart';
import 'package:haven/src/services/change_notices.dart';
import 'package:haven/src/services/change_taken_mark.dart';
import 'package:haven/src/services/circle_health_service.dart';
import 'package:haven/src/services/circle_service.dart';
import 'package:haven/src/services/clock_skew_detector.dart';
import 'package:haven/src/services/geolocator_location_service.dart';
import 'package:haven/src/services/identity_service.dart';
import 'package:haven/src/services/ios_background_session_service.dart';
import 'package:haven/src/services/ios_location_auth_service.dart';
import 'package:haven/src/services/ios_location_source.dart';
import 'package:haven/src/services/location_service.dart';
import 'package:haven/src/services/location_settings_launcher.dart';
import 'package:haven/src/services/location_sharing_service.dart';
import 'package:haven/src/services/maintenance_service.dart';
import 'package:haven/src/services/member_directory_service.dart';
import 'package:haven/src/services/nostr_circle_service.dart';
import 'package:haven/src/services/nostr_identity_service.dart';
import 'package:haven/src/services/nostr_member_directory_service.dart';
import 'package:haven/src/services/nostr_profile_service.dart';
import 'package:haven/src/services/nostr_relay_service.dart';
import 'package:haven/src/services/nostr_subscription_service.dart';
import 'package:haven/src/services/profile_service.dart';
import 'package:haven/src/services/publish_stagger.dart';
import 'package:haven/src/services/relay_service.dart';
import 'package:haven/src/services/subscription_service.dart';
import 'package:haven/src/services/system_activity_excursions.dart';

/// Provides the identity service singleton.
///
/// Uses [NostrIdentityService] in production.
/// Override with a mock in tests:
/// ```dart
/// ProviderScope(
///   overrides: [
///     identityServiceProvider.overrideWithValue(mockIdentityService),
///   ],
///   child: MyWidget(),
/// )
/// ```
final identityServiceProvider = Provider<IdentityService>((ref) {
  return NostrIdentityService();
});

/// Provides the location service singleton.
///
/// Uses [GeolocatorLocationService] in production.
final locationServiceProvider = Provider<LocationService>((ref) {
  return GeolocatorLocationService(
    iosSource: ref.read(iosLocationSourceProvider),
  );
});

/// Provides the CSPRNG publish stagger shared by the foreground burst
/// publisher (`locationPublisherProvider`) and the recurring per-circle
/// scheduler (`locationPublishSchedulerProvider`).
///
/// Both planes must keep two circles' kind-445 events out of the same
/// wall-clock second, because the engine binds the outer `created_at` to the
/// inner event's whole-second stamp (see [PublishStagger]). A single provider
/// means a test can neutralise the waiting where it is not the subject
/// ([PublishStagger.none]) or drive it deterministically with a seeded
/// `Random` where it is — and means the two planes can never drift apart on
/// what the bound is.
final locationPublishStaggerProvider = Provider<PublishStagger>((ref) {
  return PublishStagger();
});

/// Provides the launcher used by the map's location-access surface to send
/// the user to the OS screen that fixes their particular blocker.
///
/// Separate from [locationServiceProvider] so a widget test can assert WHICH
/// settings screen a remedy button opens without a platform channel.
final locationSettingsLauncherProvider = Provider<LocationSettingsLauncher>((
  ref,
) {
  return const GeolocatorSettingsLauncher();
});

/// Provides the iOS CoreLocation "Always" authorization bridge.
///
/// Real `MethodChannel`-backed implementation on iOS; a no-op reporting
/// [IosAuthStatus.always] on every other platform. Override in tests with a
/// fake to exercise the iOS authorization branches.
final iosLocationAuthServiceProvider = Provider<IosLocationAuthService>((ref) {
  return createIosLocationAuthService();
});

/// Provides Haven's own iOS CoreLocation updates session.
///
/// The stream owner and the last-known source on iOS; a source that never
/// delivers on every other platform, where the position stream stays on
/// geolocator. Override in tests with a fake to drive the native side; the
/// E2E drive must NEVER override it, or the lane would prove a fake.
final iosLocationSourceProvider = Provider<IosLocationSource>((ref) {
  return createIosLocationSource();
});

/// Provides the iOS CoreLocation background session bridge.
///
/// Real `MethodChannel`-backed implementation on iOS; a no-op on every other
/// platform. Override in tests with a fake to assert the arm/disarm calls.
final iosBackgroundSessionServiceProvider =
    Provider<IosBackgroundSessionService>((ref) {
      return createIosBackgroundSessionService();
    });

/// Provides the native "may the background send?" read.
///
/// Refuses on every platform that sends nothing in the background. Override
/// in tests with a fake.
final backgroundSendsPermissionProvider = Provider<BackgroundSendsPermission>((
  ref,
) {
  return createBackgroundSendsPermission();
});

/// Which indicator sentence the iOS guidance copy must use.
enum IosIndicatorSentence {
  /// The OS status-bar arrow is the only signal: a POSITIVELY confirmed
  /// Always with Precise Location on, where the handler neither asks for the
  /// indicator nor keeps an activity session.
  arrow,

  /// The blue location bar is on screen and cannot be turned off.
  bar,
}

/// Which indicator the user will actually see while background sharing runs.
///
/// Selected on `indicatorRequested`, the SAME reading the native flag is set
/// from — `HavenLocationStreamHandler` sets
/// `showsBackgroundLocationIndicator = sessionHandler?.indicatorRequested ??
/// true`, and `HavenBackgroundSessionHandler` defines it as
/// `!alwaysConfirmed || accuracyAuthorization == .reducedAccuracy` and exports
/// it on its status channel — so Dart and Swift cannot disagree about what is
/// on screen.
///
/// NOT `alwaysConfirmed` alone: a confirmed-Always user with Precise Location
/// off keeps the indicator (their accuracy writes have no effect, and the
/// indicator is Apple's other way to keep the session running), so the arrow
/// sentence would name a signal they are not looking at. And NOT
/// `backgroundActivitySessionHeld`: `CLBackgroundActivitySession` is iOS 17+
/// and Haven deploys to iOS 15.0, so on iOS 15/16 nothing is ever held while
/// the indicator flag is on and the bar is up. Every remaining bar-showing
/// cohort also reads `indicatorRequested == true` — When-In-Use (where the bar
/// is mandatory), a provisional Always (`.authorizedAlways` while the OS still
/// treats the app as When-In-Use), and iOS 17 Always (no diagnostics API to
/// confirm with). The arrow is honest only once Always is positively confirmed
/// with Precise Location on, which is also when the handler stops asking for
/// the bar.
///
/// Null while the handler is NOT armed, which is not a third indicator but the
/// absence of a reading: `disarm()` clears `alwaysConfirmed` unconditionally,
/// so with background sharing off (or the background disclosure unaccepted, or
/// the channel silent) the predicate is a teardown residue, not a measurement
/// of this device's tier. Selecting from it there promises the blue bar to a
/// user who may get the arrow the moment sharing starts — the page has no
/// honest sentence for that reader and renders no card at all.
///
/// Invalidate after toggling background sharing and on
/// `AppLifecycleState.resumed`: the confirmation arrives asynchronously, and
/// the user may have answered the second prompt or turned Precise Location off
/// in Settings.
final iosIndicatorSentenceProvider = FutureProvider<IosIndicatorSentence?>((
  ref,
) async {
  final status = await ref.read(iosBackgroundSessionServiceProvider).status();
  if (!status.armed) return null;
  return status.indicatorRequested
      ? IosIndicatorSentence.bar
      : IosIndicatorSentence.arrow;
});

/// Provides the reader for the settings that decide whether iOS starts Haven
/// in the background, and when it last did.
///
/// Real `MethodChannel`-backed implementation on iOS; one that reads unknown
/// on every other platform. Override in tests with a fake.
final iosBackgroundLaunchReaderProvider = Provider<IosBackgroundLaunchReader>((
  ref,
) {
  return createIosBackgroundLaunchReader();
});

/// The current Background App Refresh and Low Power Mode reading.
///
/// Invalidate on `AppLifecycleState.resumed`: both are changed in Settings or
/// Control Center, which does not restart the process.
final iosDevicePolicyProvider = FutureProvider<IosDevicePolicy>((ref) {
  return ref.read(iosBackgroundLaunchReaderProvider).devicePolicy();
});

/// Exposes the current iOS location authorization status.
///
/// Drives the "background sharing is limited to while-in-use" guidance in the
/// location settings page. Returns [IosAuthStatus.always] on non-iOS platforms
/// (no limitation). Invalidate this provider after changing the authorization
/// (e.g. right after enabling background sharing) to refresh the reading.
final iosLocationPermissionProvider = FutureProvider<IosAuthStatus>((ref) {
  return ref.read(iosLocationAuthServiceProvider).checkStatus();
});

/// Provides the circle service singleton.
///
/// Uses [NostrCircleService] in production. Its type is written out because
/// the subscription service's provider and this one name each other.
final Provider<CircleService> circleServiceProvider = Provider<CircleService>((
  ref,
) {
  // The registry's own release notification, bounded in Rust.
  Future<bool> waitForRelease(String dataDir, Duration bound) =>
      waitForSessionRelease(dataDir: dataDir, timeoutMs: bound.inMilliseconds);
  return NostrCircleService(
    relayService: ref.read(relayServiceProvider),
    // Read at the call, not here: the subscription service's engine factory
    // reads this provider, so an eager read would form a cycle.
    settleForeground: () =>
        ref.read(subscriptionServiceProvider).settleForegroundClaim(),
    backgroundSends: () => ref.read(backgroundSendsGateProvider).read(),
    // Dark Matter (DM-4): `CircleManagerFfi.newInstance` hard-requires the
    // device identity's secret bytes at construction time (it binds the
    // account identity, the NIP-59 welcome signer, and the
    // account-identity-proof signer). Re-fetched fresh on every
    // `initialize()` call rather than held (Security Rule 9).
    identitySecretBytesProvider: () =>
        ref.read(identityNotifierProvider.notifier).getSecretBytes(),
    // Recovery for the case where the Android foreground service already holds
    // the MLS database's Rule-14 guard — it can win the race on a cold
    // auto-restart, before any Activity exists, and nothing otherwise makes it
    // let go. Wired only here, in the UI isolate: the background isolate is
    // usually the holder.
    sessionHandover: (dataDir) => requestSessionHandover(
      dataDir: dataDir,
      // The process-local registry, never an error string — Haven's FFI
      // errors interpolate remote-authored text, so classifying them would
      // let a circle admin stop the user's background service at will.
      isSessionLive: (dir) => isSessionLive(dataDir: dir),
      waitForRelease: waitForRelease,
      // Asked first, on Android: a service that gives the session back is
      // not stopped and restarted for this open.
      yieldRequest: BackgroundLocationManager.sessionYield(
        isAndroid: defaultTargetPlatform == TargetPlatform.android,
      ),
      stopService: BackgroundLocationManager.stopService,
      restartService: () => BackgroundLocationManager.startService(
        callback: backgroundCallback,
        // Resolved in this isolate: the service's own isolate has no
        // localizations (see `appLocalizationsProvider`).
        notificationText: ref
            .read(appLocalizationsProvider)
            .fgsNotificationSharing,
      ),
      backgroundSharingEnabled: ref.read(backgroundSharingProvider),
    ),
    // Second recovery lever, for the holder the handover CANNOT reach: this
    // isolate's own live-sync engine, left owning the guard by a stop that
    // timed out and reinstalled the wedged core into the Rust-global `SESSION`.
    // Wired only here — the background isolate reaches the same call through
    // its own liveness-probed reclaim, and must not have a second, ungated one.
    isSessionLive: (dir) => isSessionLive(dataDir: dir),
    forceReleaseLiveSession: forceReleaseLiveSession,
    // What the pause waits on before it prompts the foreground service.
    waitForRelease: waitForRelease,
  );
});

/// Provides the relay service singleton.
///
/// Uses [NostrRelayService] in production. Same `circleManagerFactory` shape
/// as [profileServiceProvider]: a KeyPackage is chosen by what the inviter's
/// own circle can admit, read through the manager the circle service opened.
/// Resolved per call, because the circle service is itself built over this
/// provider — which is also why this one's type is written out: the two
/// initializers name each other.
final Provider<RelayService> relayServiceProvider = Provider<RelayService>((
  ref,
) {
  return NostrRelayService(
    circleManagerFactory: () async {
      final circleService = ref.read(circleServiceProvider);
      if (circleService is! NostrCircleService) {
        throw StateError('circle service is not Nostr-backed');
      }
      return circleService.getCircleManagerFfi();
    },
    onClockRejected: (send, complaint) => ref
        .read(clockSkewDetectorProvider)
        .recordRelayRejection(send, complaint),
    onRelayAccepted: (send) =>
        ref.read(clockSkewDetectorProvider).recordRelayAccepted(send),
  );
});

/// What a background call of this isolate may send, read for each call.
final backgroundSendsGateProvider = Provider<BackgroundSendsGate>((ref) {
  return BackgroundSendsGate(
    latch: ref.watch(relayServiceProvider),
    permission: ref.watch(backgroundSendsPermissionProvider),
  );
});

/// Provides the public-Nostr-profile service singleton (M8 F2).
///
/// Uses [NostrProfileService] in production, reusing the same
/// [CircleManagerFfi] handle the circle service opened — mirrors
/// [catchupServiceProvider]/[maintenanceServiceProvider], which take the
/// same `circleManagerFactory` shape for the same reason (never open a
/// second manager over the same SQLCipher database).
final profileServiceProvider = Provider<ProfileService>((ref) {
  return NostrProfileService(
    identityService: ref.read(identityServiceProvider),
    circleManagerFactory: () async {
      final circleService = ref.read(circleServiceProvider);
      if (circleService is! NostrCircleService) {
        throw StateError('circle service is not Nostr-backed');
      }
      return circleService.getCircleManagerFfi();
    },
    // On timeout the save is still tried: a resumed app's open lapses the
    // handoff itself, and one that is not resumed fails closed.
    untilSessionOwned: () async {
      final circleService = ref.read(circleServiceProvider);
      if (circleService is NostrCircleService) {
        await circleService.untilHandoffEnded(timeout: kHandoffEndWait);
      }
    },
  );
});

/// Haven's own system-activity trips (photo picker, crop editor), whose pauses
/// hold the MLS session handoff for a bounded grace.
final systemActivityExcursionsProvider = Provider<SystemActivityExcursions>((
  ref,
) {
  final excursions = SystemActivityExcursions();
  ref.onDispose(() => excursions.endGrace(HandoffGraceEnd.disposed));
  return excursions;
});

/// Provides the member-directory service singleton.
///
/// Composes services rather than opening anything of its own: the roster
/// comes from [circleServiceProvider] and names come from the local kind-0
/// cache behind [profileServiceProvider], so the directory adds no storage
/// and no relay traffic. See `docs/MEMBER_PICKER_PLAN.md` (R2/R4).
///
/// Takes a `circleServiceFactory` that re-reads per call, exactly as
/// [profileServiceProvider] above does and for the same reason: a captured
/// instance would survive the `ref.invalidate(circleServiceProvider)` that
/// `createIdentity`/`importFromNsec` perform to retire the wiped, latched
/// service, and the picker would be empty for the rest of the process.
final memberDirectoryServiceProvider = Provider<MemberDirectoryService>((ref) {
  return NostrMemberDirectoryService(
    circleServiceFactory: () => ref.read(circleServiceProvider),
    profileService: ref.read(profileServiceProvider),
    identityService: ref.read(identityServiceProvider),
  );
});

/// Reads change notices, and acknowledges only the ones a screen showed: the
/// change card in Circle details. The circle service is read at each use.
final changeNoticesProvider = Provider<ChangeNotices>(
  (ref) => ChangeNotices(
    manager: () async {
      final circleService = ref.read(circleServiceProvider);
      if (circleService is! NostrCircleService) {
        throw StateError('circle service is not Nostr-backed');
      }
      return circleService.getCircleManagerFfi();
    },
  ),
);

/// What Android's background isolates leave word of for the clock check.
final changeTakenMarkProvider = Provider<ChangeTakenMark>(
  (_) => ChangeTakenMark(),
);

/// Provides the device-clock skew detector singleton.
///
/// A singleton because its whole value is corroboration across sources: the
/// peer signal needs samples from distinct MLS members, which arrive across
/// different circles and different receive planes, and one detector per caller
/// would never accumulate two of them.
final clockSkewDetectorProvider = Provider<ClockSkewDetector>((ref) {
  final detector = ClockSkewDetector(
    onChangeRefused: ref.watch(changeTakenMarkProvider).refused,
  );
  ref.onDispose(detector.dispose);
  return detector;
});

/// Provides the per-circle delivery-health recorder.
///
/// Same `circleManagerFactory` shape as [profileServiceProvider], for the same
/// reason: never open a second manager over the same SQLCipher database.
final circleHealthServiceProvider = Provider<CircleHealthService>((ref) {
  return NostrCircleHealthService(
    circleManagerFactory: () async {
      final circleService = ref.read(circleServiceProvider);
      if (circleService is! NostrCircleService) {
        throw StateError('circle service is not Nostr-backed');
      }
      return circleService.getCircleManagerFfi();
    },
    onPeerEvent: () => _safeInvalidate(
      () => ref.read(sharingHealthProvider.notifier).recordPeerDelivery(),
      'sharingHealth',
    ),
  );
});

/// Provides the location sharing service singleton.
///
/// Uses [LocationSharingService] for encrypt-publish-fetch-decrypt pipeline.
final locationSharingServiceProvider = Provider<LocationSharingService>((ref) {
  return LocationSharingService(
    circleService: ref.read(circleServiceProvider),
    relayService: ref.read(relayServiceProvider),
    identityService: ref.read(identityServiceProvider),
    clockSkewDetector: ref.read(clockSkewDetectorProvider),
    healthService: ref.read(circleHealthServiceProvider),
    onGroupStateChanged: () => _carryOnLeavesPastWaits(ref),
  );
});

/// A group update an ingest reported may be the commit that ends a leave
/// this device asked for: every leave is carried on at once, past the waits,
/// while the app is in front (the lifecycle read stops it otherwise).
void _carryOnLeavesPastWaits(Ref ref) => _safeInvalidate(
  () => unawaited(
    ref
        .read(maintenanceSchedulerProvider.notifier)
        .carryOnLeavesNow(inFront: appIsResumed, pastWaits: true),
  ),
  'leaveCarryOn',
);

/// Helper: invalidate a provider, swallowing any failure (Security/robustness —
/// an invalidation throw must never break the stream loop).
///
/// [providerKind] is always a compile-time literal naming which provider this
/// call targets (e.g. `'circles'`) — never user data.
void _safeInvalidate(void Function() invalidate, String providerKind) {
  try {
    invalidate();
  } on Object catch (e) {
    debugPrint(
      '[ServiceProvider] $providerKind invalidation error: ${e.runtimeType}',
    );
  }
}

/// Parses one engine-delivered location `content` into a [DecryptedLocation],
/// or null when the payload is not one of ours.
///
/// Reuses the Rust serde schema (no Dart duplication). Null is a routine
/// answer, not a failure to retry, and covers two inbound shapes: an inner
/// event of a kind Haven does not own — the Rust receive gate folds those to
/// an EMPTY content, which every circle with a co-member on another Marmot
/// client produces — and a legacy `haven-avatar-*` chunk from a pre-migration
/// client (plan D8 / protocol review 4.3). The engine already advanced past
/// the event at the Rust layer regardless of this outcome, so the caller drops
/// it silently. The FFI error never leaves this function (Security Rule 8).
///
/// Named rather than inlined into [subscriptionServiceProvider] so the
/// production pairing with the Rust parser is what tests exercise.
Future<DecryptedLocation?> parseStreamedLocation(
  String content,
  String senderPubkey,
) async {
  try {
    final ffi = await parseEngineLocation(
      contentJson: content,
      senderPubkey: senderPubkey,
    );
    return DecryptedLocation(
      senderPubkey: ffi.senderPubkey,
      latitude: ffi.latitude,
      longitude: ffi.longitude,
      geohash: ffi.geohash,
      timestamp: DateTime.fromMillisecondsSinceEpoch(ffi.timestamp * 1000),
      expiresAt: DateTime.fromMillisecondsSinceEpoch(ffi.expiresAt * 1000),
    );
  } on Object catch (e) {
    debugPrint(
      '[ServiceProvider] parseEngineLocation skipped: ${e.runtimeType}',
    );
    return null;
  }
}

/// Runs the refused-object refetch when the live engine reports an object it
/// refused for a local resource bound: the live plane would otherwise leave it
/// to the next catch-up. Every other reason is ignored.
@visibleForTesting
void requestCatchupOnRefetchOwed(
  FfiSyncStatusReason reason,
  RefetchCatchupCoalescer catchup,
) {
  if (reason != FfiSyncStatusReason.refetchOwed) return;
  catchup.request();
}

/// Runs the refused-object refetch at most once at a time, and no sooner than
/// [minInterval] after the previous one started.
///
/// A flood of refusals reports one `refetchOwed` per batch, and each refetch
/// already asks for everything owed: requests that arrive while one runs, or
/// within [minInterval] of its start, fold into ONE run afterwards, so an
/// outsider's flood costs a bounded rate of work, and no request is lost.
class RefetchCatchupCoalescer {
  /// Coalesces calls to the refetch it is given. [now] and [wait] are the
  /// clock and the delay it schedules the trailing run with.
  RefetchCatchupCoalescer(
    this._runRefetch, {
    DateTime Function()? now,
    Future<void> Function(Duration)? wait,
    this.minInterval = kRefetchMinInterval,
  }) : _now = now ?? DateTime.now,
       _wait = wait ?? Future<void>.delayed;

  final Future<Object?> Function() _runRefetch;
  final DateTime Function() _now;
  final Future<void> Function(Duration) _wait;

  /// The least time between the starts of two refetches.
  final Duration minInterval;

  bool _running = false;
  bool _trailing = false;
  DateTime? _lastStart;

  /// Asks for a refetch: now if none ran recently, else once more later.
  void request() {
    if (_running) {
      _trailing = true;
      return;
    }
    unawaited(_drive());
  }

  Future<void> _drive() async {
    _running = true;
    do {
      _trailing = false;
      final last = _lastStart;
      if (last != null) {
        final due = last.add(minInterval).difference(_now());
        if (due > Duration.zero) await _wait(due);
      }
      _lastStart = _now();
      try {
        await _runRefetch();
      } on Object catch (e) {
        debugPrint('[LiveSync] refetch failed: ${e.runtimeType}');
      }
    } while (_trailing);
    _running = false;
  }
}

/// The least time between two refused-object refetches the live plane asks
/// for.
const Duration kRefetchMinInterval = Duration(minutes: 1);

/// Feeds one engine status reason to the sharing-health model's typed
/// subscription inputs.
///
/// The engine now EMITS these (Unit C's Rust half): `relayError` is raised when
/// a relay ends one of our REQs with `CLOSED` — which the relay pool then
/// deletes and never re-issues — or when the ingest worker dies, and those are
/// exactly the two ways the receive plane goes dead while every flag in the app
/// still reads healthy. `connected` / `backgroundResumed` are the engine
/// reporting that it has re-issued, so they clear the verdict.
///
/// The other reasons deliberately feed nothing here: `disconnected` /
/// `reconnecting` are per-relay socket transitions that
/// [SyncStatusNotifier] already aggregates into the phase the health model
/// listens to (a momentary drop on mobile is not an outage), and
/// `unprocessable` / `inboxError` are per-event failures that say nothing about
/// whether the subscription still exists. `paused` is the deliberate absence of
/// a subscription between background bursts — feeding it in either direction
/// would be a lie: it neither proves the receive plane is whole nor reports it
/// lost. The switch is exhaustive so a new FFI variant is a compile error
/// rather than a silently ignored signal.
///
/// Named rather than inlined into [subscriptionServiceProvider] so the
/// production mapping is what tests exercise (same reason as
/// [parseStreamedLocation]).
@visibleForTesting
void recordRelaySubscriptionSignal(
  SharingHealthNotifier health,
  FfiSyncStatusReason reason,
) {
  switch (reason) {
    case FfiSyncStatusReason.relayError:
      health.recordRelaySubscriptionLost();
    case FfiSyncStatusReason.connected:
    case FfiSyncStatusReason.backgroundResumed:
      health.recordRelaySubscriptionRestored();
    case FfiSyncStatusReason.connecting:
    case FfiSyncStatusReason.reconnecting:
    case FfiSyncStatusReason.disconnected:
    case FfiSyncStatusReason.unprocessable:
    case FfiSyncStatusReason.inboxError:
    case FfiSyncStatusReason.sessionStarted:
    case FfiSyncStatusReason.sessionStopped:
    case FfiSyncStatusReason.paused:
    case FfiSyncStatusReason.refetchOwed:
      break;
  }
}

/// Routes the live-sync engine's events into the same providers and
/// persistence the pollers feed.
///
/// Every identity-scoped dependency is read at the event, never captured
/// here: this router, like the service over it, lives for the process, and
/// one identity's circle service, relay list or pubkey must not be used for
/// the next (see `identityScopedProviders`). A provider of its own so that
/// wiring can be driven without the bridge.
final liveEventRouterProvider = Provider<LiveEventRouter>((ref) {
  final refetchCatchup = RefetchCatchupCoalescer(
    () => ref.read(catchupServiceProvider).runRefusedRefetch(),
  );
  return LiveEventRouter(
    circleService: () => ref.read(circleServiceProvider),
    circlesSnapshot: () => ref.read(circlesProvider.future),
    secretBytes: () =>
        ref.read(identityNotifierProvider.notifier).getSecretBytes(),
    parseLocation: parseStreamedLocation,
    ingestLocation: (circle, decrypted) => ref
        .read(locationSharingServiceProvider)
        .ingestStreamedLocation(circle: circle, decrypted: decrypted),
    reconcileRoster: (circle) =>
        ref.read(locationSharingServiceProvider).reconcileRoster(circle),
    onLocationsChanged: () => _safeInvalidate(
      () => ref.invalidate(memberLocationsProvider),
      'memberLocations',
    ),
    onGroupUpdated: (circle) {
      _carryOnLeavesPastWaits(ref);
      _safeInvalidate(() => ref.invalidate(circlesProvider), 'circles');
      _safeInvalidate(
        () => ref.invalidate(memberLocationsProvider),
        'memberLocations',
      );
      // A roster change usually means members we have never resolved. Those
      // pubkeys have no cache row, so they bypass the staleness gate and this
      // is what stops a newly added member rendering as a bare npub.
      // Union-scoped (§1.7) — the notifier rebuilds it from `circlesProvider`.
      _safeInvalidate(
        () => unawaited(
          ref
              .read(memberProfileRefreshProvider.notifier)
              .refreshAll(maxAge: profileInteractiveMaxAge),
        ),
        'memberProfiles',
      );
    },
    onInvitationReceived: () {
      _safeInvalidate(
        () => ref.invalidate(pendingInvitationsProvider),
        'pendingInvitations',
      );
      _safeInvalidate(() => ref.invalidate(circlesProvider), 'circles');
    },
    onStatus: (reason) {
      _safeInvalidate(
        () => ref.read(syncStatusProvider.notifier).onStatus(reason),
        'syncStatus',
      );
      // Guarded SEPARATELY from the line above: these are two independent
      // consumers of one signal, and a failure to reach either must not cost
      // the other.
      _safeInvalidate(
        () => recordRelaySubscriptionSignal(
          ref.read(sharingHealthProvider.notifier),
          reason,
        ),
        'sharingHealth',
      );
      _safeInvalidate(
        () => requestCatchupOnRefetchOwed(reason, refetchCatchup),
        'catchup',
      );
    },
    onClockRejected: (complaint) => _safeInvalidate(
      () => ref
          .read(clockSkewDetectorProvider)
          .recordRelayRejection(ClockedSend.change, complaint),
      'clockSkew',
    ),
    onChangeNewlyAccepted: () => _safeInvalidate(
      () => ref
          .read(clockSkewDetectorProvider)
          .recordRelayAccepted(ClockedSend.change),
      'clockSkew',
    ),
  );
});

/// Provides the live-sync subscription service (M6-3).
///
/// Builds a [LiveSyncFfi] engine (via the single authoritative MLS manager +
/// the own pubkey) and hands its `liveEvents()` stream to
/// [liveEventRouterProvider]. Nothing constructs the engine until a caller
/// invokes `start()`, and nothing does in the `HAVEN_LIVE_SYNC=false` build.
final subscriptionServiceProvider = Provider<SubscriptionService>((ref) {
  return NostrSubscriptionService(
    router: ref.read(liveEventRouterProvider),
    background: () => ref.read(backgroundSendsGateProvider).read(),
    // Read at the call, not here: the health model watches providers that
    // read this one, so an eager read would form a cycle.
    onStopOutcome: (outcome) => _safeInvalidate(
      () => ref.read(sharingHealthProvider.notifier).recordStopOutcome(outcome),
      'sharingHealth',
    ),
    engineFactory: () async {
      final circleService = ref.read(circleServiceProvider);
      if (circleService is! NostrCircleService) {
        throw const SubscriptionServiceException(
          'circle service is not Nostr-backed',
        );
      }
      // Check identity BEFORE opening the circle manager. `getCircleManagerFfi`
      // would SQLite-create circles.db + a keyring key on a fresh (post-logout)
      // service — so a live-sync restart racing an identity delete must bail
      // here, not re-create state the M10 wipe removed (defence-in-depth atop
      // the `_wiped` latch, which the delete flow keeps active across logout).
      final identity = await ref.read(identityProvider.future);
      if (identity == null) {
        throw const SubscriptionServiceException('no active identity');
      }
      final manager = await circleService.getCircleManagerFfi();
      return LiveSyncFfi.newInstance(
        circle: manager,
        ownPubkeyHex: identity.pubkeyHex,
      );
    },
  );
});

/// Provides the M7 catch-up service (fork-safe receive-only sweep) used on
/// foreground resume and by the background wake paths.
final catchupServiceProvider = Provider<CatchupService>((ref) {
  return CatchupService(
    relayService: ref.read(relayServiceProvider),
    gate: ref.read(backgroundSendsGateProvider),
    circleManagerFactory: () async {
      final circleService = ref.read(circleServiceProvider);
      if (circleService is! NostrCircleService) {
        throw StateError('circle service is not Nostr-backed');
      }
      return circleService.getCircleManagerFfi();
    },
    ownPubkeyHex: () async =>
        (await ref.read(identityProvider.future))?.pubkeyHex,
  );
});

/// Provides the M8 maintenance service (scheduled `KeyPackage` + relay-list
/// republish-if-missing) driven by the [`maintenanceSchedulerProvider`] timers.
///
/// Engine-independent — it fixes reachability on today's poll path and is
/// active whenever an identity is present, regardless of `liveSyncEnabled`.
final maintenanceServiceProvider = Provider<MaintenanceService>((ref) {
  return MaintenanceService(
    relayService: ref.read(relayServiceProvider),
    background: () => ref.read(backgroundSendsGateProvider).read(),
    circleManagerFactory: () async {
      final circleService = ref.read(circleServiceProvider);
      if (circleService is! NostrCircleService) {
        throw StateError('circle service is not Nostr-backed');
      }
      return circleService.getCircleManagerFfi();
    },
    currentCircleManager: () {
      final circleService = ref.read(circleServiceProvider);
      return circleService is NostrCircleService
          ? circleService.currentCircleManagerFfi
          : null;
    },
    // Resolved per tick (not at construction): if `identityNotifierProvider`
    // is disposed by a concurrent logout when a tick fires, this `ref.read`
    // may throw — that is caught by `MaintenanceService.maintainRelayList`,
    // which fails closed (no publish).
    identitySecretBytes: () =>
        ref.read(identityNotifierProvider.notifier).getSecretBytes(),
    onReplayed: (replayed) {
      final circleService = ref.read(circleServiceProvider);
      if (circleService is NostrCircleService) {
        circleService.absorbReplayed(replayed);
      }
    },
  );
});
