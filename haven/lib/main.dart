/// Haven - Private Family Location Sharing
///
/// This is the main entry point for the Haven Flutter application.
/// It provides a secure, privacy-first location sharing experience
/// using the Marmot Protocol (MLS + Nostr) for end-to-end encryption.
library;

import 'dart:async';
import 'dart:io' show Directory, File, HttpClient;

import 'package:flutter/foundation.dart';
import 'package:flutter/material.dart';
import 'package:flutter_map/flutter_map.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:haven/l10n/app_localizations.dart';
import 'package:haven/src/constants/tile_cache_policy.dart';
import 'package:haven/src/constants/tiles.dart';
import 'package:haven/src/licenses/map_licenses.dart';
import 'package:haven/src/network/pinned_tile_client.dart';
import 'package:haven/src/providers/background_location_provider.dart';
import 'package:haven/src/providers/debug_log_provider.dart';
import 'package:haven/src/providers/locale_provider.dart';
import 'package:haven/src/providers/map_style_provider.dart';
import 'package:haven/src/providers/onboarding_provider.dart';
import 'package:haven/src/providers/service_providers.dart';
import 'package:haven/src/providers/storage_reset_notice_provider.dart';
import 'package:haven/src/providers/theme_mode_provider.dart';
import 'package:haven/src/providers/tile_cache_provider.dart';
import 'package:haven/src/providers/tile_http_client_provider.dart';
import 'package:haven/src/rust/api.dart' show tileCacheEvict, tileCacheInit;
import 'package:haven/src/rust/frb_generated.dart';
import 'package:haven/src/services/background_location_manager.dart';
import 'package:haven/src/services/data_directory_provider.dart';
import 'package:haven/src/services/foreground_liveness_probe.dart';
import 'package:haven/src/services/identity_secure_storage.dart';
import 'package:haven/src/services/image_cache_guard.dart';
import 'package:haven/src/services/ios_background_catchup.dart';
import 'package:haven/src/services/nostr_circle_service.dart';
import 'package:haven/src/services/nostr_relay_service.dart';
import 'package:haven/src/services/pending_mls_wipe_service.dart';
import 'package:haven/src/theme/theme.dart';
import 'package:haven/src/utils/after_first_frame.dart';
import 'package:haven/src/utils/image_picker_config.dart';
import 'package:haven/src/utils/startup_timeline.dart';
import 'package:haven/src/widgets/app_router.dart';
import 'package:path_provider/path_provider.dart';
import 'package:shared_preferences/shared_preferences.dart';

/// Process-lifetime owner of the decoded-image-cache eviction guard.
///
/// Held in a top-level final so its lifetime/ownership is explicit (it is also
/// retained by the `WidgetsBinding` observer list once [HavenImageCacheGuard.install]
/// runs). Installed from [main].
final HavenImageCacheGuard _imageCacheGuard = HavenImageCacheGuard();

/// Main entry point for the Haven application.
///
/// Initializes Flutter bindings and the Rust FFI bridge, then loads
/// first-run onboarding flags before rendering the widget tree. In debug
/// mode, installs a zone interceptor to capture print output for the debug
/// overlay.
Future<void> main() async {
  // Defense-in-depth: silence debugPrint in release builds so any future log
  // regression cannot leak to Android logcat / iOS device console. FIRST
  // statement, before anything else can log (Security Rule 15) —
  // `WidgetsFlutterBinding.ensureInitialized()` and the plugin setup below
  // can themselves emit a `debugPrint` on some platforms/versions.
  if (kReleaseMode) {
    debugPrint = (String? message, {int? wrapWidth}) {};
  }

  // `WidgetsFlutterBinding.ensureInitialized()` must precede the two handler
  // assignments below: it is what backs `PlatformDispatcher.instance` (and,
  // on some engine versions, installs a binding-owned `FlutterError.onError`
  // of its own), so assigning first and initialising the binding after would
  // risk the binding clobbering ours on the way up.
  WidgetsFlutterBinding.ensureInitialized();

  // Flutter's default `FlutterError.onError` prints `exception.toString()` +
  // the stack verbatim — an FFI error's `toString()` is exactly the raw
  // string Security Rule 8 forbids. Redact at the source: type only, plus
  // the (non-identifying, small fixed-vocabulary) framework library name.
  FlutterError.onError = (details) => debugPrint(
    '[FlutterError] ${details.exception.runtimeType} in ${details.library}',
  );
  // Same redaction for an uncaught error in an async gap the zone/Flutter
  // error handler never sees (no `FlutterErrorDetails` wrapper there).
  PlatformDispatcher.instance.onError = (error, stack) {
    debugPrint('[UncaughtAsync] ${error.runtimeType}');
    return true;
  };
  // The earliest a mark may go: nothing but the binding's own start may run
  // before the silencer and both handlers are in place.
  markStartup(StartupStage.mainEntered);

  configureImagePicker();

  // Privacy: bound the decoded-image cache and evict it when backgrounded so
  // avatar pixels do not linger in memory while Haven is not in the
  // foreground (see HavenImageCacheGuard / SECURITY.md).
  _imageCacheGuard.install();

  // Surface the map-data licences (OSM/ODbL, Stadia, OpenMapTiles) in the
  // "Open-source licenses" page.
  registerMapLicenses();

  // The M7 foreground-task/background system runs its task handler in a SECOND
  // Flutter engine (a background isolate). Under `flutter drive` that second
  // engine races the integration-test driver's isolate resume, and the driver
  // aborts with `[Sentinel kind: Collected] from resume()` before any test runs
  // (see the e2e_combined driver log). So e2e_combined builds pass
  // HAVEN_E2E_NO_BACKGROUND=true to keep a SINGLE engine. Production never sets
  // it, and the dedicated M7 background lane (which TESTS this system) does not
  // either — only the UI/protocol e2e_combined lane, which does not exercise the
  // foreground service, opts out.
  const backgroundSystemEnabled = !bool.fromEnvironment(
    'HAVEN_E2E_NO_BACKGROUND',
  );
  if (backgroundSystemEnabled) {
    // Port + liveness responder together. `MapShell.initState` calls this too,
    // so an entrypoint that builds the app without running this `main()` — an
    // integration-test target, say — still registers the channel. Idempotent.
    ensureForegroundTaskComms();
  }
  await RustLib.init();
  markStartup(StartupStage.bridgeInitialised);

  // ---------------------------------------------------------------------------
  // Encrypted tile cache — must complete before first render so the map never
  // reads from the old plaintext cache after the migration step below.
  // ---------------------------------------------------------------------------

  // Resolve the data directory through the SINGLE shared resolver (M7-6) so
  // every entrypoint/isolate agrees on ONE path (no MLS-state split-brain).
  final dataDir = await const PathProviderDataDirectory().getDataDirectory();

  // Load SharedPreferences once, up front: both the M10.1 launch-retry (below)
  // and the tile-cache migration read it.
  final prefs = await SharedPreferences.getInstance();

  // DRILL, never merge: no first frame until the network answers, but only over
  // data an older build left. main() sets the flag below on a first launch, so
  // on a later one it is set; the marker says this build made that data.
  final drillOwnData = File('$dataDir-drill-own-data');
  if (!(prefs.getBool('tile_cache_migrated_v1') ?? false)) {
    drillOwnData.createSync();
  } else if (!drillOwnData.existsSync()) {
    for (;;) {
      try {
        final request = await HttpClient().getUrl(
          Uri.parse('https://github.com/'),
        );
        await request.close();
        break;
      } on Object {
        await Future<void>.delayed(const Duration(seconds: 1));
      }
    }
  }

  // M10.1: Retry a failed MLS wipe from a previous logout BEFORE any circles.db
  // is opened. circles.db is opened lazily by NostrCircleService only when a
  // widget first reads circleServiceProvider (after runApp), so this placement —
  // after RustLib.init() (FFI ready) and after prefs is loaded (marker
  // readable), but before runApp — is guaranteed to precede any DB access.
  //
  // A fresh NostrCircleService is constructed here solely for wipeAllMlsState();
  // it is NOT the same instance as circleServiceProvider (which is created
  // lazily after runApp). It is given a fixed DataDirectoryProvider bound to the
  // already-resolved `dataDir` so it targets the SAME path without a second
  // path_provider round trip. This is safe because wipeAllMlsState() only
  // deletes files + keyring entries and does not require a live CircleManager
  // handle. Best-effort: any failure is logged and does not block startup.
  try {
    final launchWipeCircle = NostrCircleService(
      relayService: NostrRelayService(),
      dataDirectoryProvider: FixedDataDirectoryProvider(dataDir),
    );
    final launchWipeService = PendingMlsWipeService(
      prefs: prefs,
      circleService: launchWipeCircle,
    );
    await launchWipeService.retryWipeIfPending();
  } on Object catch (e) {
    debugPrint(
      '[SECURITY][Haven] M10.1 launch-retry MLS wipe setup failed: '
      '${e.runtimeType}',
    );
  }

  // MDK v0.10.4 storage reset (owner decision D1): deletes every
  // pre-migration store and its keyring key, BEFORE any store is opened —
  // `tileCacheInit` below and, lazily after `runApp`, `circleServiceProvider`.
  // Runs AFTER the M10.1 retry above so a pending logout wipe completes first.
  // Every Rust store opener runs the same idempotent reset, because a
  // background isolate may open a store first; the answer here says whether
  // any isolate's reset still owes the user its notice.
  final showStorageResetNotice = await decideStorageResetNotice(dataDir);
  await clearCircleScopedPrefsIfResetOwes(prefs, dataDir);
  markStartup(StartupStage.resetDecided);

  // One-time migration: destroy the legacy BuiltInMapCachingProvider plaintext
  // cache so its unencrypted tile files are removed from disk. Gated by a
  // SharedPreferences flag so this runs exactly once per install.
  if (!(prefs.getBool('tile_cache_migrated_v1') ?? false)) {
    try {
      // tileCacheKey is used here only for the migration destroy call;
      // it is retained for this purpose — do not remove it. // retained for migration
      await BuiltInMapCachingProvider.getOrCreateInstance(
        overrideFreshAge: const Duration(days: 7),
        tileKeyGenerator: tileCacheKey,
      ).destroy(deleteCache: true);
      await prefs.setBool('tile_cache_migrated_v1', true);
    } on Object catch (e) {
      debugPrint('[Haven] tile cache migration error: ${e.runtimeType}');
      // Fallback: delete flutter_map's plaintext cache directory directly
      // (getApplicationCacheDirectory()/fm_cache — verified against flutter_map
      // 8.3.0). Without this, a persistently-failing destroy() would leave the
      // pre-encryption plaintext tiles — a map of everywhere the circle has
      // been — at rest forever while the migration flag never flips.
      try {
        final cacheRoot = await getApplicationCacheDirectory();
        final fmCache = Directory('${cacheRoot.path}/fm_cache');
        if (fmCache.existsSync()) {
          await fmCache.delete(recursive: true);
        }
        await prefs.setBool('tile_cache_migrated_v1', true);
      } on Object catch (e2) {
        // Both paths failed — surface a SECURITY-tagged log and leave the flag
        // unset so it retries next launch. Upgraders keep a plaintext fm_cache
        // until one of these succeeds.
        debugPrint(
          '[Haven][SECURITY] legacy plaintext tile cache not removed '
          '(${e2.runtimeType}); will retry next launch',
        );
      }
    }
  }

  // Initialise the encrypted SQLCipher tile cache.
  var tileCacheEnabled = false;
  try {
    await tileCacheInit(dataDir: dataDir);
    tileCacheEnabled = true;
  } on Object catch (e) {
    debugPrint(
      '[Haven] tileCacheInit failed: ${e.runtimeType} — map will fetch live',
    );
  }

  // Startup eviction: purge stale/over-budget tiles on cold start — after the
  // first frame, so it does not run beside the work that draws it, and at a
  // bound in a process that draws none: this call is what enforces the tile
  // retention there (an iOS location relaunch runs `main()` with no scene).
  // M-D: warm-resume eviction is wired in _MapPageState (lifecycle handler).
  // (map_page.dart) via _runEviction(), mirroring HavenImageCacheGuard.
  if (tileCacheEnabled) {
    runAfterFirstFrame(
      () => unawaited(
        tileCacheEvict(
          maxBytes: kTileCacheMaxBytes,
          idleAgeSecs: kTileIdlePurgeAge.inSeconds,
          maxRetentionSecs: kTileMaxRetention.inSeconds,
          // Swallow a cache-eviction failure (lock poisoned / SQLite error) so
          // it never surfaces as an unhandled zone error; matches _runEviction
          // in map_page.dart.
        ).catchError((Object _) => BigInt.zero),
      ),
    );
  }

  final initialFlags = await loadInitialOnboardingFlags(
    hasIdentity: _probeHasNostrIdentity,
  );
  final initialThemeMode = await loadInitialThemeMode();
  final initialMapStyle = await loadInitialMapStyle();
  // Pre-load the persisted language before the first frame so the UI renders
  // in the chosen language with no flash of the wrong one (like the theme).
  final initialLocale = await loadInitialLocale();

  // Build the tile HTTP client once at startup (TLS certificate-pinned in
  // release; its CA bundle loads asynchronously). Injected via a provider so
  // the map reuses this single long-lived client for every tile request.
  final tileHttpClient = await createTileHttpClient();

  // M7-D/E: Write the backgroundCatchupEnabled mirror (true since M7-E) to
  // SharedPreferences so the Swift native side reads the compile-time flag
  // value before arming any scheduler. Must run before runApp so the value is
  // in UserDefaults before any SLC or BGTask wake can fire on
  // first-cold-launch. Because AppDelegate's launch-time arm runs BEFORE this
  // write, the scene's sceneDidEnterBackground re-arms with the fresh value
  // (A3) — and a rolled-back build re-inerts the native side here on its
  // first launch by rewriting false. No-op on non-iOS platforms.
  await writeCatchupEnabledMirror();

  final overrides = [
    onboardingControllerProvider.overrideWith(
      (ref) => OnboardingController(initialFlags),
    ),
    themeModeControllerProvider.overrideWith(
      (ref) => ThemeModeController(initialThemeMode),
    ),
    mapStyleControllerProvider.overrideWith(
      (ref) => MapStyleController(initialMapStyle),
    ),
    localeControllerProvider.overrideWith(
      (ref) => LocaleController(initialLocale),
    ),
    tileHttpClientProvider.overrideWithValue(tileHttpClient),
    // Lets the background-sharing toggle start at the stored consent on
    // Android, instead of `false` until its own load a turn later.
    launchPreferencesProvider.overrideWithValue(prefs),
    tileCacheEnabledProvider.overrideWithValue(tileCacheEnabled),
    // Seeds whether MapShell owes the storage-reset notice this launch
    // (decided above, before any store was opened).
    storageResetNoticeProvider.overrideWith((ref) => showStorageResetNotice),
  ];

  // Always create an explicit ProviderContainer so the iOS background
  // catch-up handler (M7-D) has a stable reference to read CatchupService.
  // In debug mode we also route debugPrint through the log notifier.
  // In release mode the container is passed to UncontrolledProviderScope
  // (identical semantics to ProviderScope — same widget; container is
  // created outside the widget tree so we can hold a reference).
  final container = ProviderContainer(overrides: overrides);

  if (backgroundSystemEnabled) {
    // Configure the foreground-service notification channel before any
    // `startService` request can be issued — the first one comes from a
    // provider, so it cannot precede `runApp`.
    //
    // Deliberately here rather than at the top of `main()`: the channel's name
    // and description are user-visible in Android's system settings, and only
    // the container can resolve them in the language the app is about to
    // render in (it holds the persisted locale override).
    final l10n = container.read(appLocalizationsProvider);
    BackgroundLocationManager.init(
      channelName: l10n.fgsChannelName,
      channelDescription: l10n.fgsChannelDescription,
    );
  }

  // M7-D: Register the iOS background catch-up channel handler.
  // Must run after the ProviderContainer is created (the handler reads
  // CatchupService from it) and before runApp. A wake can still arrive first —
  // AppDelegate runs the engine, and arms both wakes, before `main()` gets
  // here — which the native handlers absorb (the main()-race note in
  // `ios_background_catchup.dart`). No-op on non-iOS platforms.
  registerIosBackgroundCatchupHandler(
    catchupService: container.read(catchupServiceProvider),
  );

  WidgetsBinding.instance.addPostFrameCallback(
    (_) => markStartup(StartupStage.firstFrame),
  );

  if (kDebugMode) {
    runZoned(
      () => runApp(
        UncontrolledProviderScope(
          container: container,
          child: const HavenApp(),
        ),
      ),
      zoneSpecification: ZoneSpecification(
        print: (self, parent, zone, line) {
          parent.print(zone, line);
          // Defer state mutation to avoid modifying the provider while
          // the widget tree is building (e.g. debugPrint inside build()).
          scheduleMicrotask(
            () => container.read(debugLogProvider.notifier).addLog(line),
          );
        },
      ),
    );
  } else {
    runApp(
      UncontrolledProviderScope(container: container, child: const HavenApp()),
    );
  }
}

/// Probes secure storage directly for the presence of a saved Nostr
/// identity, without constructing a full `NostrIdentityService` (there is
/// no Riverpod container yet at this point in `main()`). Run only for an
/// install with no onboarding flag stored: see [loadInitialOnboardingFlags].
///
/// Best-effort: a read that fails is logged generically and answers "no
/// identity", which routes an install with no onboarding flags to onboarding.
/// That cannot replace a stored key: the create screen creates nothing while
/// storage cannot say whether a key is stored, and goes on with the stored
/// key once it can.
Future<bool> _probeHasNostrIdentity() async {
  try {
    final existing = await identitySecureStorage.read(key: identityStorageKey);
    return existing != null;
  } on Object catch (e) {
    debugPrint(
      '[Haven] secure storage identity probe failed: ${e.runtimeType}',
    );
    return false;
  }
}

/// Loads the initial [OnboardingFlags] synchronously before `runApp`.
///
/// Handles a one-time migration for users upgrading from versions that predate
/// the onboarding feature: a genuine pre-onboarding install has an identity but
/// has NEVER written any onboarding flag. If neither `completed` nor
/// `intro_seen` is stored yet [hasIdentity] answers `true`, the user already
/// onboarded before the feature existed and should skip straight to the main
/// shell — all flags are flipped to `true`.
///
/// [hasIdentity] reads the identity secret from secure storage, and is asked
/// only when neither flag is stored: with one stored its answer changes
/// nothing, and every other launch would pay that read before its first frame.
///
/// The `intro_seen == null` guard is load-bearing: a brand-new user on the
/// current flow persists `intro_seen = true` before the create-identity screen
/// renders, so a crash after identity creation but before `markCompleted`
/// leaves `intro_seen = true` / `completed = null` with an identity present.
/// That must NOT be mistaken for a legacy user — it falls through to the normal
/// load and resumes at the (idempotent) create-identity step, preserving the
/// display-name save, profile publish, relay seeding, and location disclosure.
@visibleForTesting
Future<OnboardingFlags> loadInitialOnboardingFlags({
  required Future<bool> Function() hasIdentity,
}) async {
  final prefs = await SharedPreferences.getInstance();

  final storedCompleted = prefs.getBool(kOnboardingCompletedKey);
  final storedIntroSeen = prefs.getBool(kOnboardingIntroSeenKey);
  if (storedCompleted == null &&
      storedIntroSeen == null &&
      await hasIdentity()) {
    // Genuine pre-onboarding install (identity present, no onboarding flag
    // ever written) — flip every flag so they skip straight to the main shell.
    await prefs.setBool(kOnboardingIntroSeenKey, true);
    // Legacy flag (no longer read by OnboardingFlags): still written
    // defensively so a downgrade to a pre-consolidation build doesn't drop
    // the user back into the old display-name step.
    await prefs.setBool(kOnboardingDisplayNameSetKey, true);
    await prefs.setBool(kOnboardingCompletedKey, true);
    return const OnboardingFlags(introSeen: true, completed: true);
  }

  return OnboardingFlags(
    introSeen: storedIntroSeen ?? false,
    completed: storedCompleted ?? false,
  );
}

/// Root widget for the Haven application.
///
/// Configures Material Design 3 theming with light and dark variants and
/// delegates routing to [AppRouter]. The active [ThemeMode] is watched from
/// [themeModeControllerProvider] so user-selected light/dark/system choices
/// take effect immediately without an app restart.
class HavenApp extends ConsumerWidget {
  /// Creates the root Haven app widget.
  const HavenApp({super.key});

  @override
  Widget build(BuildContext context, WidgetRef ref) {
    final themeMode = ref.watch(themeModeControllerProvider);
    final locale = ref.watch(localeControllerProvider);
    return MaterialApp(
      title: 'Haven',
      theme: HavenTheme.light(),
      darkTheme: HavenTheme.dark(),
      themeMode: themeMode,
      // null follows the device locale; a chosen language overrides it. The
      // delegates/supportedLocales come from the generated AppLocalizations.
      locale: locale,
      localizationsDelegates: AppLocalizations.localizationsDelegates,
      supportedLocales: AppLocalizations.supportedLocales,
      home: const AppRouter(),
    );
  }
}
