/// Map page for Haven.
///
/// Primary view showing the user's location and circle members on a map.
library;

import 'dart:async';

import 'package:clock/clock.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_map/flutter_map.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:haven/l10n/app_localizations.dart';
import 'package:haven/src/constants/tile_cache_policy.dart';
import 'package:haven/src/constants/tile_prefetch_policy.dart';
import 'package:haven/src/providers/circles_provider.dart';
import 'package:haven/src/providers/location_access_provider.dart';
import 'package:haven/src/providers/location_disclosure_provider.dart';
import 'package:haven/src/providers/location_provider.dart';
import 'package:haven/src/providers/location_sharing_provider.dart';
import 'package:haven/src/providers/map_controller_provider.dart';
import 'package:haven/src/providers/resume_extras_provider.dart';
import 'package:haven/src/providers/service_providers.dart';
import 'package:haven/src/providers/tile_cache_provider.dart';
import 'package:haven/src/providers/tile_http_client_provider.dart';
import 'package:haven/src/providers/tile_prefetch_provider.dart';
import 'package:haven/src/providers/tile_provider_config_provider.dart';
import 'package:haven/src/rust/api.dart' show tileCacheEvict;
import 'package:haven/src/services/geolocator_location_service.dart';
import 'package:haven/src/services/location_service.dart';
import 'package:haven/src/services/location_sharing_service.dart';
import 'package:haven/src/services/mls_session_handover.dart'
    show appIsForegrounded;
import 'package:haven/src/services/tile_key.dart';
import 'package:haven/src/services/tile_prefetch_service.dart';
import 'package:haven/src/theme/theme.dart';
import 'package:haven/src/utils/map_focus.dart';
import 'package:haven/src/utils/prefetch_scope.dart';
import 'package:haven/src/utils/startup_timeline.dart';
import 'package:haven/src/utils/tile_coordinates.dart';
import 'package:haven/src/widgets/widgets.dart';
import 'package:latlong2/latlong.dart';
import 'package:url_launcher/url_launcher.dart';

/// Map page displaying user location and circle members.
///
/// Renders map tiles from the active provider (Stadia Maps by default; see
/// `constants/tiles.dart`) with on-map attribution. No Google services.
class MapPage extends ConsumerStatefulWidget {
  /// Creates the map page.
  const MapPage({super.key});

  /// Whether the user's OWN location marker may be drawn.
  ///
  /// False whenever location access is blocked, even if a fix is still in
  /// memory. Haven never persists an own-location, and a dot left on the map
  /// under a "location is off" banner would assert the one thing that is no
  /// longer true — that this is where the user is NOW. Peer markers are
  /// deliberately untouched: their freshness is governed by their own
  /// publish/expiry, and hiding them would remove information the outage did
  /// not take away.
  ///
  /// Pure and static so every branch of the decision is unit-testable on its
  /// own, without composing the page state that reaches it.
  @visibleForTesting
  static bool showOwnLocationMarker({
    required bool hasFix,
    required bool accessBlocked,
  }) => hasFix && !accessBlocked;

  /// How old the operating system's cached position may be and still be
  /// used at all — drawn as the provisional own marker, or to centre the map.
  ///
  /// Android puts no age limit on that position — it is the system-wide last
  /// known one, and can predate a reboot or a flight. The bound is the one
  /// Haven already applies to a circle member's last-known position:
  /// [LocationSharingService.defaultCacheEvictionGrace], how long a position
  /// that is no longer fresh stays on the map. An older one is discarded
  /// where it is read. A marker is a claim about where the user is; and the
  /// camera is what asks the tile provider for tiles, so centring on a place
  /// the phone was days ago would tell that provider about somewhere Haven
  /// would otherwise never have asked it about.
  @visibleForTesting
  static const Duration provisionalMarkerMaxAge =
      LocationSharingService.defaultCacheEvictionGrace;

  /// Whether the provisional own marker — the cached position, [seedAge] old
  /// — may be drawn.
  ///
  /// Only until the first fresh fix, only within [provisionalMarkerMaxAge],
  /// and never while location access is blocked: it is an own-location
  /// marker, so [showOwnLocationMarker] hides it like any other.
  @visibleForTesting
  static bool showProvisionalOwnMarker({
    required bool hasFix,
    required Duration? seedAge,
    required bool accessBlocked,
  }) =>
      !hasFix &&
      seedAge != null &&
      seedAge <= provisionalMarkerMaxAge &&
      showOwnLocationMarker(hasFix: true, accessBlocked: accessBlocked);

  /// Whether the small "Getting location…" status is shown beside the map.
  ///
  /// Only while a fetch the user has consented to is actually in flight
  /// ([acquiring] is never set before the location disclosure is accepted),
  /// and never while access is blocked: that is not a locating state, and no
  /// fix will end it.
  @visibleForTesting
  static bool showLocatingIndicator({
    required bool acquiring,
    required bool hasFix,
    required bool accessBlocked,
  }) => acquiring && !hasFix && !accessBlocked;

  /// Whether the "could not get your location" banner is shown beside the
  /// map.
  ///
  /// Suppressed while access is blocked so the shell's banner is the single
  /// surface for that condition — two cards stating the same thing is worse
  /// than one that names the cause and the remedy.
  @visibleForTesting
  static bool showLocationErrorBanner({
    required bool hasFix,
    required bool hasError,
    required bool accessBlocked,
  }) => hasError && !hasFix && !accessBlocked;

  /// The point the map draws for a platform position.
  ///
  /// A latitude or longitude that is finite and in range is returned
  /// unchanged, bit for bit; one that is not becomes `0.0`. That is exactly
  /// what the Rust `LocationMessage` constructor did when this page built one
  /// per fix only to read its two coordinates back — and awaited the Rust
  /// core at startup, behind a full-screen "Initializing…", to be able to.
  /// The rule is kept here so no position the platform reports can reach the
  /// map as a non-finite or off-the-globe point; nothing the page draws waits
  /// on the bridge any more.
  @visibleForTesting
  static LatLng displayPoint({
    required double latitude,
    required double longitude,
  }) => LatLng(
    latitude.isFinite && latitude >= -90 && latitude <= 90 ? latitude : 0,
    longitude.isFinite && longitude >= -180 && longitude <= 180 ? longitude : 0,
  );

  /// Builds the Apple Maps handoff URL for [latitude]/[longitude].
  ///
  /// Carries the coordinate and nothing else — no member name, petname,
  /// pubkey or circle name — which is the promise `mapOpenInAppleMapsBody`
  /// makes in the confirmation sheet shown before this URL is opened.
  ///
  /// Pure and static so the promise is unit-testable without pumping
  /// [MapPage] (same reasoning as [showOwnLocationMarker]).
  @visibleForTesting
  static Uri appleMapsHandoffUri({
    required double latitude,
    required double longitude,
  }) => Uri.https('maps.apple.com', '/', {'ll': '$latitude,$longitude'});

  @override
  ConsumerState<MapPage> createState() => _MapPageState();
}

/// Where the map camera is: its centre, zoom and rotation.
typedef _CameraPose = ({LatLng center, double zoom, double rotation});

/// What the page has pointed the camera at on its own, weakest first. An
/// automatic move only ever goes UP this list, once per step.
enum _CameraSubject {
  /// The neutral opening view: nothing is known yet.
  nothing,

  /// The selected circle's stored positions, framed.
  peers,

  /// The operating system's cached position for this device.
  cachedPosition,

  /// The user's fresh fix.
  fix,
}

class _MapPageState extends ConsumerState<MapPage> with WidgetsBindingObserver {
  /// The user's fresh fix, as drawn. Memory only — Haven never persists an
  /// own-location — and cleared the moment location access is lost.
  LatLng? _obfuscatedLocation;
  String? _errorMessage;

  /// The operating system's cached position, held for DISPLAY ONLY until the
  /// first fresh fix replaces it: where the provisional marker is drawn, and
  /// when the platform says that position was taken.
  ///
  /// Deliberately a field of its own. It is never [_obfuscatedLocation], it
  /// never goes through [_updateLocationFromPosition] (which tells the rest
  /// of the app where the user is), and nothing here writes it to a provider,
  /// a stream, the disk or the network — so there is no route from what that
  /// read returned to something a circle is sent. (The fix request has a
  /// fallback of its own onto the same OS cache: see
  /// [_updateLocationFromPosition].) It is read only through
  /// [_readSeed], which does not hold one older than
  /// [MapPage.provisionalMarkerMaxAge]; it is dropped when it passes that
  /// age, and with the fix when access is lost, and hidden by
  /// [MapPage.showOwnLocationMarker] like any own marker. Everything that
  /// USES it reads [_liveSeed].
  ({LatLng point, DateTime takenAt})? _seed;

  /// Redraws the provisional marker when its age reaches the next whole
  /// minute, and drops [_seed] at the end of
  /// [MapPage.provisionalMarkerMaxAge]. Armed only while a seed is held and
  /// the page can be seen.
  Timer? _seedAgeTick;

  /// True when the user declined the location prominent-disclosure, so the
  /// banner reads as a calm "off" choice rather than an error.
  bool _locationDeclined = false;

  /// Ensures the location publisher is kicked exactly once after the user
  /// accepts the disclosure and a first fix is available (the publisher
  /// self-skips until the disclosure flag is set).
  bool _publisherKicked = false;

  /// Whether the [FlutterMap] has completed its first layout, so the shared
  /// [MapController] is attached and moving it is safe. Anything learned
  /// before this is applied by [_onMapReady] instead.
  bool _mapReady = false;

  /// The camera exactly as this page last put it, or null before the map is
  /// ready. The page moves the camera on its own only while the live camera
  /// still equals this — see [_followCamera].
  _CameraPose? _pagePose;

  /// The best thing the page has already pointed the camera at.
  _CameraSubject _cameraSubject = _CameraSubject.nothing;

  /// Whether a location fetch is actually in flight (the prominent disclosure
  /// has been accepted and the GPS request is running). Drives the "Getting
  /// location…" status, so the UI never claims to be locating before the user
  /// has consented to the disclosure. Every way out of [_getLocation] clears
  /// it, so it cannot strand the status on screen.
  bool _acquiringLocation = false;

  // M-D: Anticipatory tile prefetch state.

  /// The MLS group ID of the circle whose tiles were last prefetched.
  ///
  /// Guards against re-bursting when the same circle's member locations are
  /// refreshed by the poll timer. A new circle resets this to trigger a fresh
  /// burst.
  List<int>? _lastPrefetchedCircleId;

  /// Debounce timer for the prefetch burst.
  ///
  /// Cancelled on circle-switch and disposed in [dispose] so rapid
  /// circle-selection or poll-driven location refreshes collapse into a single
  /// burst.
  Timer? _prefetchDebounceTimer;

  /// Cached [TilePrefetchService] reference.
  ///
  /// Captured once in [initState] via `ref.read` so [dispose] can cancel any
  /// in-flight burst WITHOUT touching `ref` — Riverpod forbids `ref` use after
  /// the element is disposed, and the widget-dispose cancel is the only thing
  /// that stops a burst when the map is torn down (the provider is an
  /// app-lifetime singleton, so its own `onDispose` does not fire here).
  late final TilePrefetchService _prefetchService;

  // The opening view while nothing is known about where to look: the whole
  // map at its widest, centred on no place in particular. It says nothing
  // about the user, and its tiles are the same handful for everyone — where a
  // city-level default asked the tile server for one particular city on every
  // cold start. Never the resting view once a fix, a cached position or a
  // circle's stored positions are known (see [_followCamera]).
  static const _neutralCenter = LatLng(0, 0);
  static const double _minZoom = 3;
  static const _defaultZoom = 15.0;

  /// Width of the [MapControls] column, which the own-fix status keeps clear
  /// of.
  static const double _controlsWidth = 48;

  // The controller's lifetime is owned by [mapControllerProvider] so the
  // circles bottom sheet can call `move` from outside this widget. Keep a
  // locally-cached reference to avoid a provider lookup inside the build
  // path and to keep dispose semantics cheap (the provider scope disposes
  // the controller on shutdown).
  MapController get _mapController => ref.read(mapControllerProvider);

  /// How old the cached position is, or null without one. A position the
  /// platform stamped ahead of this device's clock is "just now", never a
  /// negative age.
  Duration? get _seedAge {
    final seed = _seed;
    if (seed == null) return null;
    final age = clock.now().difference(seed.takenAt);
    return age.isNegative ? Duration.zero : age;
  }

  /// [_seed] while it is inside [MapPage.provisionalMarkerMaxAge], else null.
  ///
  /// [_seedAgeTick] drops an expired seed, but that timer is stopped while
  /// the page cannot be seen, so the field can outlive the window until it
  /// can be again. Nothing may act on it then: this is the read.
  ({LatLng point, DateTime takenAt})? get _liveSeed {
    final age = _seedAge;
    return age != null && age <= MapPage.provisionalMarkerMaxAge ? _seed : null;
  }

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    // Capture the prefetch service now (ref.read is valid in initState) so
    // dispose() can cancel without `ref`. The provider is a singleton, so this
    // reference stays valid for the widget's lifetime.
    _prefetchService = ref.read(tilePrefetchServiceProvider);
    // Nothing is awaited before the map builds: the first frame IS the map,
    // and the fix, the cached position and the circle's positions each
    // arrive onto it when they are ready.
    unawaited(_getLocation());
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    _seedAgeTick?.cancel();
    _prefetchDebounceTimer?.cancel();
    _prefetchService.cancel();
    super.dispose();
  }

  /// Cancels any in-flight prefetch burst when the app moves to the background.
  ///
  /// Mirrors `HavenImageCacheGuard`: background suspension must not continue
  /// writing member-area tiles to the encrypted cache — both for battery
  /// frugality and to avoid extending the at-rest exposure window.
  ///
  /// The warm-resume eviction that used to live here now rides
  /// [lastResumeExtrasAtProvider] (see `build`): a disk scan on every glance
  /// bought nothing, and both this page and `MapShell` observe the same resume
  /// — whichever ran first would have stamped the other out of its turn.
  ///
  /// The provisional marker's age tick stops only where the page cannot be
  /// seen (`hidden`, `paused`) — a redraw nobody can see is a wake for
  /// nothing — and is re-armed when it can be again, with the age brought up
  /// to date and a seed that passed the window in the meantime dropped.
  /// `inactive` is not such a state: a window beside a focused split-screen
  /// neighbour reads `inactive` for as long as that lasts, on screen, and can
  /// come back from `hidden` to it with no `resumed` at all.
  ///
  /// At `resumed` the circle's positions are shown as if they had just
  /// arrived: whatever [_showPeers] held back while nobody was looking — the
  /// whole of a launch no scene had entered — happens now. Nothing else is
  /// certain to re-deliver them: the shell's resume re-reads them only
  /// outside its debounce, and only if it gets that far.
  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state == AppLifecycleState.paused ||
        state == AppLifecycleState.inactive ||
        state == AppLifecycleState.hidden) {
      _prefetchDebounceTimer?.cancel();
      _prefetchService.cancel();
    }
    if (state == AppLifecycleState.paused ||
        state == AppLifecycleState.hidden) {
      _seedAgeTick?.cancel();
      _seedAgeTick = null;
    } else if ((state == AppLifecycleState.resumed ||
            state == AppLifecycleState.inactive) &&
        _seed != null) {
      setState(_armSeedAgeTick);
    }
    if (state == AppLifecycleState.resumed) {
      _showPeers(ref.read(memberLocationsProvider));
    }
  }

  /// Runs tile-cache eviction fire-and-forget, swallowing errors so a
  /// disabled cache never surfaces to the UI.
  void _runEviction() {
    unawaited(
      tileCacheEvict(
        maxBytes: kTileCacheMaxBytes,
        idleAgeSecs: kTileIdlePurgeAge.inSeconds,
        maxRetentionSecs: kTileMaxRetention.inSeconds,
        // tileCacheEvict returns Future<BigInt>; the error handler must also
        // return BigInt to satisfy Dart's Future type constraints.
      ).catchError((Object _) => BigInt.zero),
    );
  }

  /// Handles every position-stream state, not just the happy one.
  ///
  /// This was `next.whenData(_updateLocationFromPosition)`, which runs ONLY for
  /// `AsyncData`. An `AsyncError` — the plugin's mid-stream
  /// `LocationServiceDisabledException` when the OS location provider is
  /// switched off, or a revoked permission — was dropped on the floor, as was
  /// a stream that simply stopped, and the map went on drawing the last fix as
  /// though it were current. [locationAccessProvider] owns the user-facing
  /// verdict (it is the only thing that can ask the platform WHY, and it also
  /// covers the silent-stop case that no listener can see); this listener must
  /// simply stop treating a dead stream as a healthy one.
  void _onPositionStreamEvent(
    AsyncValue<Position>? previous,
    AsyncValue<Position> next,
  ) {
    if (next is AsyncError<Position>) {
      // Type only — never the raw error (Security Rule 8).
      debugPrint('[MapPage] position stream error: ${next.error.runtimeType}');
      return;
    }
    if (next is AsyncData<Position>) {
      // Only while somebody can see the map. On iOS with background sharing on
      // this stream keeps delivering for the whole background window, and each
      // fix here costs a `setState` and a provider write on a tree that
      // renders no frames. The publish path reads its own fix from the service
      // and is untouched; the marker catches up from the next fix after
      // resume. The user-initiated one-shot in `_getLocation` is deliberately
      // NOT gated — the app is `inactive` behind the permission sheet, and the
      // "Getting location…" status clears only when a fix lands.
      if (!ref.read(appForegroundProvider)) return;
      _updateLocationFromPosition(next.value);
    }
    // AsyncLoading: a (re)subscribe is in flight; keep the current view.
  }

  /// Processes a position the location service returned as a fix — a stream
  /// fix, or the one-shot's answer, which is the service's own last-known
  /// fallback when the one-shot fails
  /// ([GeolocatorLocationService.getCurrentLocation]). Never the display
  /// read's answer: see [_seed].
  void _updateLocationFromPosition(Position position) {
    if (!mounted) return;

    final point = MapPage.displayPoint(
      latitude: position.latitude,
      longitude: position.longitude,
    );

    _seedAgeTick?.cancel();
    _seedAgeTick = null;
    setState(() {
      _obfuscatedLocation = point;
      // The fresh fix replaces the cached position for good.
      _seed = null;
      _acquiringLocation = false;
      // A live fix supersedes any earlier "location off" / error banner.
      _errorMessage = null;
      _locationDeclined = false;
    });
    markStartup(StartupStage.ownFixDrawn);

    // Publish the fix so the circles sheet can recenter on the current user
    // without reaching into this widget's private state.
    ref.read(obfuscatedLocationProvider.notifier).state = point;

    // Open on the user — unless the user has taken the camera since.
    _followCamera();
  }

  /// Reads the operating system's cached position ONCE per attempt, for
  /// display only, and keeps it in [_seed] — unless it is older than
  /// [MapPage.provisionalMarkerMaxAge], in which case it is not held at all.
  ///
  /// Called only from [_getLocation], after the location disclosure has been
  /// accepted and the device's location is on; the service method checks the
  /// permission without ever prompting for it. Not awaited by the fix request
  /// it runs beside, and its outcome changes nothing about that request: an
  /// empty cache or a failed read is not an error and is not an access loss.
  Future<void> _readSeed(LocationService service) async {
    // Only ever a stand-in for a fix there is not yet. A later attempt reads
    // again: the cache can only have become newer.
    if (_obfuscatedLocation != null) return;
    // The cached read exists on the production service only; any other
    // [LocationService] simply has no provisional marker.
    if (service is! GeolocatorLocationService) return;

    Position? cached;
    try {
      cached = await service.lastKnownPositionForDisplay();
    } on Object catch (e) {
      // Type only — never the raw error (Security Rule 8).
      debugPrint('[MapPage] cached position read failed: ${e.runtimeType}');
      return;
    }
    if (cached == null || !mounted) return;
    // A fresh fix that got here first is the better answer, and a position
    // that arrives after access was lost may not be held at all.
    if (_obfuscatedLocation != null ||
        ref.read(locationAccessProvider).isBlocked) {
      return;
    }
    // Too old to say where the user is, and so too old to draw or to move
    // the camera to (see [MapPage.provisionalMarkerMaxAge]). A timestamp
    // ahead of this device's clock is "just now".
    if (clock.now().difference(cached.timestamp) >
        MapPage.provisionalMarkerMaxAge) {
      return;
    }

    final seed = (
      point: MapPage.displayPoint(
        latitude: cached.latitude,
        longitude: cached.longitude,
      ),
      takenAt: cached.timestamp,
    );
    setState(() {
      _seed = seed;
      _armSeedAgeTick();
    });
    _followCamera();
  }

  /// Drops the cached position and its redraw timer.
  void _clearSeed() {
    _seedAgeTick?.cancel();
    _seedAgeTick = null;
    if (_seed == null || !mounted) return;
    setState(() => _seed = null);
  }

  /// Arms [_seedAgeTick] for the next moment the provisional marker changes
  /// — its age reaching the next whole minute, or the end of the window —
  /// and drops a seed that is already past it. Changes what is drawn, so it
  /// is always called inside `setState`.
  void _armSeedAgeTick() {
    _seedAgeTick?.cancel();
    _seedAgeTick = null;
    final age = _seedAge;
    if (age == null) return;
    if (age > MapPage.provisionalMarkerMaxAge) {
      // The marker goes; the camera stays where it is.
      _seed = null;
      return;
    }
    var wait = Duration(minutes: age.inMinutes + 1) - age;
    final left = MapPage.provisionalMarkerMaxAge - age;
    if (left < wait) wait = left + const Duration(milliseconds: 1);
    _seedAgeTick = Timer(wait, () {
      if (!mounted) return;
      setState(_armSeedAgeTick);
    });
  }

  /// Called once the map finishes its first layout. The camera is where this
  /// page's [MapOptions] put it; anything learned before now is applied here.
  void _onMapReady() {
    _mapReady = true;
    _pagePose = _poseOf(_mapController.camera);
    _followCamera();
  }

  static _CameraPose _poseOf(MapCamera camera) =>
      (center: camera.center, zoom: camera.zoom, rotation: camera.rotation);

  /// Points the camera at the best thing known — the fresh fix, else the
  /// cached position, else the selected circle's stored positions — if, and
  /// only if, the camera is still exactly where this page last put it.
  ///
  /// That condition is the whole rule. A drag, a pinch, a zoom button and a
  /// tap-to-focus glide all leave the camera somewhere this page did not put
  /// it, and from then on it belongs to the user: nothing here moves it from
  /// under a finger, and nothing cancels a glide in flight (the glide stops
  /// itself the moment it sees a pose it did not set). [_recenterMap] is how
  /// the user hands the camera back.
  ///
  /// Each subject takes the camera at most once and only from a weaker one,
  /// so a later fix or a refreshed circle never re-centres a map that is
  /// already showing something at least as good.
  void _followCamera() {
    if (!_mapReady || !mounted) return;
    final controller = _mapController;
    if (_pagePose != _poseOf(controller.camera)) return;

    final fix = _obfuscatedLocation;
    final seed = _liveSeed;
    if (fix != null) {
      if (_cameraSubject == _CameraSubject.fix) return;
      controller.move(fix, _defaultZoom);
      _cameraSubject = _CameraSubject.fix;
    } else if (seed != null) {
      if (_cameraSubject.index >= _CameraSubject.cachedPosition.index) return;
      controller.move(seed.point, _defaultZoom);
      _cameraSubject = _CameraSubject.cachedPosition;
    } else {
      if (_cameraSubject.index >= _CameraSubject.peers.index) return;
      // Framing the members asks the tile provider about them: see
      // [_showPeers].
      if (!appIsForegrounded()) return;
      final peers = ref.read(memberLocationsProvider).valueOrNull;
      if (peers == null || peers.isEmpty) return;
      final view = MediaQuery.of(context);
      controller.fitCamera(
        CameraFit.coordinates(
          coordinates: [
            for (final peer in peers) LatLng(peer.latitude, peer.longitude),
          ],
          // Clear of the status bar and of the collapsed sheet, with room
          // for a marker's own size at the edges.
          padding: EdgeInsets.fromLTRB(
            HavenSpacing.xxl,
            view.padding.top + HavenSpacing.xxl,
            HavenSpacing.xxl,
            view.size.height * collapsedSheetSize(context) + HavenSpacing.xxl,
          ),
          // One member, or several in one place, would otherwise zoom to the
          // map's limit: no closer than the view the app opens on a fix with.
          maxZoom: _defaultZoom,
          minZoom: _minZoom,
        ),
      );
      _cameraSubject = _CameraSubject.peers;
    }
    _pagePose = _poseOf(controller.camera);
  }

  /// Frames the selected circle's stored positions and schedules the tile
  /// prefetch around them — only while the app is in front.
  ///
  /// Both ask the tile provider about where the circle's members are (the
  /// camera is what requests tiles). The last-selected circle is restored at
  /// launch, so a process nobody is looking at — one iOS started for a
  /// location event, which no scene may ever connect to — has a selection
  /// and its positions too, and must ask for neither (Security Rule 10).
  /// [appIsForegrounded] is `resumed` and nothing else on a device, whose
  /// lifecycle is the engine's `detached` seed until the platform reports
  /// one; only a host test binding has none. [didChangeAppLifecycleState]
  /// calls this again at `resumed`, so what was held back happens when the
  /// app comes to the front, whether or not anything re-delivers the
  /// positions then.
  void _showPeers(AsyncValue<List<MemberLocation>> peers) {
    if (!appIsForegrounded()) return;

    // The circle's stored positions are somewhere to open the map while
    // nothing is known about the user — never a move once the user, a
    // fix or a cached position has the camera (see [_followCamera]).
    _followCamera();

    final locations = peers.valueOrNull;
    if (locations == null || locations.isEmpty) return;

    final circle = ref.read(selectedCircleProvider);
    if (circle == null) return;

    // Skip if we already prefetched for this circle (poll-refresh no-op).
    final lastId = _lastPrefetchedCircleId;
    if (lastId != null && listEquals(lastId, circle.mlsGroupId)) {
      return;
    }

    // Cancel any pending debounce from a previous circle-switch.
    _prefetchDebounceTimer?.cancel();
    _prefetchService.cancel();

    _prefetchDebounceTimer = Timer(kPrefetchDebounce, () {
      if (!mounted) return;
      _triggerPrefetch(locations, circle.mlsGroupId);
    });
  }

  /// Gets the current location once.
  Future<void> _getLocation() async {
    // Show the in-app prominent disclosure BEFORE any path that triggers the
    // OS location permission prompt (Google Play "disclosure before
    // collection"). `getCurrentLocation()` calls `requestPermission()`
    // internally, so the gate must run first. The accepted flag is persisted,
    // so repeat calls (recenter, retry) do not re-prompt.
    final disclosed = await ref
        .read(locationDisclosureControllerProvider.notifier)
        .ensureDisclosed(context, includeBackground: false);
    if (!mounted) return;
    // Read only here, after the first await: this method runs from
    // initState(), and an inherited-widget lookup made while initState() is
    // still on the stack is one Flutter forbids
    // ("dependOnInheritedWidgetOfExactType() ... called before initState()
    // completed").
    final l10n = AppLocalizations.of(context);
    if (!disclosed) {
      setState(() {
        _locationDeclined = true;
        _errorMessage = l10n.mapLocationOffMessage;
      });
      return;
    }

    final locationService = ref.read(locationServiceProvider);

    // Disclosure accepted: a fetch is now genuinely in flight. Clear any prior
    // error / declined state so the "Getting location…" status replaces the
    // banner while this attempt runs.
    setState(() {
      _acquiringLocation = true;
      _locationDeclined = false;
      _errorMessage = null;
    });

    try {
      final serviceEnabled = await locationService.isLocationServiceEnabled();
      if (!serviceEnabled) {
        // Location is off as of this read: a cached position may not stay on
        // the map as though it still said where the user is.
        _clearSeed();
        throw Exception('Location services are disabled');
      }

      // Display only, and beside the fix request rather than before it: the
      // cached position is on screen in milliseconds where a cold fix takes
      // seconds, and what this read returns never becomes the fix (see
      // [_seed]).
      unawaited(_readSeed(locationService));

      final position = await locationService.getCurrentLocation();
      if (!mounted) return;
      _updateLocationFromPosition(position);

      // Disclosure accepted + first fix obtained → kick the publisher once so
      // the first location share happens promptly instead of waiting for the
      // next periodic tick (the publisher self-skips until disclosure is set).
      if (!_publisherKicked) {
        _publisherKicked = true;
        ref
          ..invalidate(locationPublisherProvider)
          ..read(locationPublisherProvider);
      }
    } on Object catch (e) {
      // `on Object`, not `on Exception`: nothing above this method catches
      // for it, so an Error escaping here would leave "Getting location…" on
      // screen with no request behind it. Type only — never the raw error
      // (Security Rule 8).
      debugPrint('Location error occurred: ${e.runtimeType}');
      if (!mounted) return;
      // Ask WHY, immediately. This is the one detection trigger that does not
      // depend on the position stream at all, so a cold start with location
      // already off surfaces the right cause without waiting for a stream that
      // may never emit or error.
      unawaited(ref.read(locationAccessProvider.notifier).refresh());
      setState(() {
        _acquiringLocation = false;
        _errorMessage = l10n.mapLocationUnavailable;
      });
    }
  }

  void _recenterMap() {
    // The cached position stands in until there is a fix; while access is
    // blocked there is neither (both were cleared), so this degrades to a
    // re-check: the button becomes the user's manual "I fixed it, look again"
    // affordance.
    final home = _obfuscatedLocation ?? _liveSeed?.point;
    if (home != null) {
      // Reset to the app's launch view: recenter on the user, restore the
      // default zoom, and clear any manual rotation back to north-up. This
      // makes the button a one-tap "take me home" rather than only nudging
      // the center while leaving a zoomed-out or rotated camera in place.
      resetMapToHome(
        controller: _mapController,
        target: home,
        defaultZoom: _defaultZoom,
      );
    }
    if (_mapReady) {
      // The tap hands the camera back to the page: wherever it is now is
      // where the page "put" it, so the fix this tap asks for centres the map
      // when it lands — unless the user moves the map again first. It asked
      // for the user's own location, so the circle's positions no longer
      // qualify.
      _pagePose = _poseOf(_mapController.camera);
      _cameraSubject = _obfuscatedLocation != null
          ? _CameraSubject.fix
          : _liveSeed != null
          ? _CameraSubject.cachedPosition
          : _CameraSubject.peers;
    }
    unawaited(_getLocation());
  }

  void _zoomIn() {
    _mapController.move(
      _mapController.camera.center,
      _mapController.camera.zoom + 1,
    );
  }

  void _zoomOut() {
    _mapController.move(
      _mapController.camera.center,
      _mapController.camera.zoom - 1,
    );
  }

  /// iOS-only: offers an explicit "Open in Apple Maps" action for a member
  /// marker (Apple App Review Guideline 4.0 affordance).
  ///
  /// User-initiated and disclosed: a confirmation sheet states that only the
  /// coordinate is sent. The member's name and pubkey are NOT sent to Apple.
  Future<void> _onMemberMarkerTap({
    required double latitude,
    required double longitude,
    String? name,
  }) async {
    final l10n = AppLocalizations.of(context);
    final label = (name != null && name.isNotEmpty)
        ? name
        : l10n.mapThisLocation;
    final open = await showModalBottomSheet<bool>(
      context: context,
      builder: (sheetContext) => SafeArea(
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            ListTile(
              title: Text(
                l10n.mapOpenInAppleMapsTitle(label),
                style: Theme.of(sheetContext).textTheme.titleMedium,
              ),
              subtitle: Text(l10n.mapOpenInAppleMapsBody),
            ),
            ListTile(
              leading: const Icon(Icons.map_outlined),
              title: Text(l10n.mapOpenInAppleMapsConfirm),
              onTap: () => Navigator.of(sheetContext).pop(true),
            ),
            ListTile(
              leading: const Icon(Icons.close),
              title: Text(l10n.commonCancel),
              onTap: () => Navigator.of(sheetContext).pop(false),
            ),
          ],
        ),
      ),
    );
    if ((open ?? false) && mounted) {
      await _openInAppleMaps(latitude: latitude, longitude: longitude);
    }
  }

  /// Opens the given coordinate in Apple Maps via an https universal link.
  ///
  /// Sends only the latitude/longitude — never identity (pubkey) or
  /// timestamp. See [MapPage.appleMapsHandoffUri] for the URL itself.
  Future<void> _openInAppleMaps({
    required double latitude,
    required double longitude,
  }) async {
    final l10n = AppLocalizations.of(context);
    final uri = MapPage.appleMapsHandoffUri(
      latitude: latitude,
      longitude: longitude,
    );
    try {
      await launchUrl(uri, mode: LaunchMode.externalApplication);
    } on Object catch (e) {
      debugPrint('Open in Apple Maps failed: ${e.runtimeType}');
      if (mounted) {
        ScaffoldMessenger.of(
          context,
        ).showSnackBar(SnackBar(content: Text(l10n.mapOpenMapsError)));
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    // Listen to location stream for updates.
    ref.listen<AsyncValue<Position>>(
      locationStreamProvider,
      _onPositionStreamEvent,
    );

    // Warm-resume eviction: purge stale/over-budget tiles when the shell's
    // resume-extras window opens, not on every foreground return, and without
    // restarting a prefetch burst (that fires from the memberLocations
    // listener when the UI resumes). The stamp changing IS the decision.
    // ignore: cascade_invocations — ref.listen returns void, cascade not valid.
    ref.listen<DateTime?>(
      lastResumeExtrasAtProvider,
      (previous, next) => _runEviction(),
    );

    // Drop the last fix — and the cached position standing in for one — the
    // moment access is lost. `showOwnLocationMarker` already gates both
    // markers on the same condition, so this is belt-and-braces on the
    // display side — its real job is to stop Haven holding an own-location it
    // can no longer vouch for.
    // ignore: cascade_invocations — ref.listen returns void, cascade not valid.
    ref.listen<LocationAccessStatus>(locationAccessProvider, (previous, next) {
      if (!next.isBlocked || !mounted) return;
      if (_obfuscatedLocation == null && _seed == null) return;
      _seedAgeTick?.cancel();
      _seedAgeTick = null;
      setState(() {
        _obfuscatedLocation = null;
        _seed = null;
        _acquiringLocation = false;
      });
    });

    // M-D: Single listener for anticipatory tile prefetch on circle-selection.
    //
    // Fires when member locations arrive for a newly-selected circle. Scoped
    // to nearest-to-camera members and debounced by [kPrefetchDebounce] so
    // rapid circle-switching or poll-driven refreshes do not spray bursts.
    //
    // Pattern mirrors the locationStreamProvider listener above: one
    // `ref.listen` per provider, no `addPostFrameCallback`, `AsyncData`-gated.
    // ignore: cascade_invocations — ref.listen returns void, cascade not valid.
    ref.listen<AsyncValue<List<MemberLocation>>>(
      memberLocationsProvider,
      (previous, next) => _showPeers(next),
    );

    // Make the map extend behind the system status bar
    return AnnotatedRegion<SystemUiOverlayStyle>(
      value: SystemUiOverlayStyle(
        statusBarColor: Colors.transparent,
        statusBarIconBrightness: Theme.of(context).brightness == Brightness.dark
            ? Brightness.light
            : Brightness.dark,
      ),
      child: Scaffold(extendBodyBehindAppBar: true, body: _buildBody()),
    );
  }

  Widget _buildBody() {
    final l10n = AppLocalizations.of(context);
    // Watched (not read) so the map's own overlays follow the live access
    // state, and so this page keeps `locationAccessProvider` alive even if the
    // shell's banner is ever moved or removed — detection must not depend on
    // one widget staying where it is.
    final accessBlocked = ref.watch(locationAccessProvider).isBlocked;
    final hasFix = _obfuscatedLocation != null;

    // Calculate bottom offset for map controls (above collapsed sheet)
    final screenHeight = MediaQuery.of(context).size.height;
    final sheetCollapsedHeight = screenHeight * collapsedSheetSize(context);

    final showError = MapPage.showLocationErrorBanner(
      hasFix: hasFix,
      hasError: _errorMessage != null,
      accessBlocked: accessBlocked,
    );
    final showLocating =
        !showError &&
        MapPage.showLocatingIndicator(
          acquiring: _acquiringLocation,
          hasFix: hasFix,
          accessBlocked: accessBlocked,
        );

    return Stack(
      children: [
        // Map. NOTE: the map canvas and everything geographic on it (tiles,
        // north-up orientation, member-marker screen positions, off-screen
        // bearing indicators) must NEVER be mirrored under RTL — geography is
        // not reading-direction. Only the surrounding chrome mirrors.
        _buildMap(accessBlocked: accessBlocked),

        // Map controls (positioned above the collapsed bottom sheet).
        // Intentionally pinned bottom-RIGHT in both LTR and RTL: zoom/recenter
        // controls follow the native-map convention (Google/Apple Maps) of a
        // fixed corner rather than mirroring with reading direction.
        Positioned(
          right: HavenSpacing.base,
          bottom: sheetCollapsedHeight + HavenSpacing.base,
          child: MapControls(
            onZoomIn: _zoomIn,
            onZoomOut: _zoomOut,
            onRecenter: _recenterMap,
          ),
        ),

        // The own fix's status, beside the map and never over it: a missing
        // own-location says nothing about where the circle is, so it may not
        // hide a member's marker or take a pointer from the map. Pinned
        // bottom-LEFT in both LTR and RTL, the mirror of the controls' fixed
        // corner, and bounded above so the banner keeps its retry on screen
        // at any text scale (see [OwnLocationErrorBanner]).
        //
        // A declined disclosure is a calm "off" choice, not an error; a real
        // GPS/service failure is shown as one. Both are suppressed while
        // access is blocked — the shell's banner names that cause and its
        // remedy. The two never show together: a new attempt clears the
        // error before it starts.
        if (showError || showLocating)
          Positioned(
            left: HavenSpacing.base,
            right: HavenSpacing.base + _controlsWidth + HavenSpacing.base,
            top: MediaQuery.paddingOf(context).top + HavenSpacing.base,
            bottom: sheetCollapsedHeight + HavenSpacing.base,
            child: Align(
              alignment: Alignment.bottomLeft,
              child: showError
                  ? ConstrainedBox(
                      constraints: const BoxConstraints(maxWidth: 360),
                      child: OwnLocationErrorBanner(
                        title: _locationDeclined
                            ? l10n.mapLocationOffTitle
                            : l10n.mapLocationErrorTitle,
                        message: _errorMessage!,
                        declined: _locationDeclined,
                        onRetry: _getLocation,
                      ),
                    )
                  : const OwnLocationLocatingIndicator(),
            ),
          ),
      ],
    );
  }

  Widget _buildMap({required bool accessBlocked}) {
    final memberLocations = ref.watch(memberLocationsProvider);
    // Resolve the active tile style against the live theme brightness, so an
    // "Auto" map-style selection swaps between the light/dark Alidade basemaps
    // as the app theme changes. `_buildMap` depends on `Theme.of(context)`
    // already, so it rebuilds (and re-resolves) on every brightness change.
    final tileConfig = ref.watch(
      tileProviderConfigProvider(Theme.of(context).brightness),
    );
    // Long-lived tile HTTP client (TLS certificate-pinned to Stadia's CA in
    // release builds; see network/pinned_tile_client.dart). Same instance for
    // every tile request, so NetworkTileProvider must not own/close it.
    final tileHttpClient = ref.watch(tileHttpClientProvider);
    // The "Open in Apple Maps" affordance is iOS-only (Apple Review 4.0).
    final isIos = Theme.of(context).platform == TargetPlatform.iOS;

    // Member locations shared by the on-screen marker layer and the
    // off-screen edge-indicator overlay. Loading/error collapse to empty so
    // both layers simply render nothing until data arrives.
    final locations = memberLocations.valueOrNull ?? const <MemberLocation>[];
    // Logical pixels occluded by the collapsed bottom sheet, reserved so
    // droplets and the optical centre stay above it.
    final bottomInset =
        MediaQuery.of(context).size.height * collapsedSheetSize(context);
    final fix = _obfuscatedLocation;
    final seed = _seed;
    final seedAge = _seedAge;

    return FlutterMap(
      mapController: _mapController,
      options: MapOptions(
        initialCenter: _neutralCenter,
        initialZoom: _minZoom,
        minZoom: _minZoom,
        maxZoom: 18,
        onMapReady: _onMapReady,
      ),
      children: [
        // Base tiles are only fetched when a usable API key is configured.
        // With only the placeholder key (CI / dev) a Stadia request 401s and,
        // in integration tests, the in-flight TLS connect leaks a
        // cancelled-connection SocketException at teardown — so render a
        // neutral surface and never touch the network.
        // Mirrors the prefetch guard in tile_prefetch_service.dart. Users
        // with a real key are unaffected.
        if (tileConfig.apiKeyConfigured)
          TileLayer(
            urlTemplate: tileConfig.urlTemplate,
            additionalOptions: tileConfig.additionalOptions,
            userAgentPackageName: tileConfig.userAgentPackageName,
            maxNativeZoom: tileConfig.maxNativeZoom,
            retinaMode: RetinaMode.isHighDensity(context),
            tileProvider: NetworkTileProvider(
              // Certificate-pinned client (release) shared via the provider.
              // Passed in (not created internally), so NetworkTileProvider
              // will not close it on dispose — correct for an app-lifetime
              // singleton.
              httpClient: tileHttpClient,
              // A contactable User-Agent is set only for endpoints that
              // require one (the OSM dev fallback); flutter_map honours a
              // caller-supplied User-Agent via putIfAbsent. Stadia is
              // api-key authenticated and must NOT receive a Haven string.
              headers: <String, String>{
                if (tileConfig.userAgentHeader != null)
                  'User-Agent': tileConfig.userAgentHeader!,
              },
              // Suppress transient 403/404/429 throws in release (graceful
              // error tiles); debug still surfaces errors for diagnosis.
              // The analyzer evaluates kDebugMode as true and flags this as
              // the default, but the value genuinely differs in release builds.
              // ignore: avoid_redundant_argument_values
              silenceExceptions: !kDebugMode,
              // Use the encrypted SQLCipher tile cache. Initialised at
              // startup in main.dart; falls back to live-only if init failed.
              cachingProvider: ref.watch(tileCachingProviderProvider),
            ),
            // Never log the tile URL (it carries the api_key) — only the type.
            errorTileCallback: (tile, error, stackTrace) =>
                debugPrint('Tile load error: ${error.runtimeType}'),
            evictErrorTileStrategy: EvictErrorTileStrategy.notVisible,
          )
        else
          // No usable API key: render a calm neutral surface behind the
          // marker layers. It EXPANDS rather than being `Positioned.fill`: a
          // tile layer is what gives the map's internal stack its size, and
          // without one a positioned surface leaves that stack as big as the
          // marker layer alone — nothing at all while no member is on the
          // map, which lays the whole page out at zero size, controls and
          // gestures included.
          const SizedBox.expand(child: ColoredBox(color: Color(0xFFE0E0E0))),

        // Unified member markers: one continuous teardrop per member — a
        // centred circle while in view, growing a tail and detaching into a
        // shrinking edge droplet as they leave the viewport, with no swap.
        // Placed below the user-location marker so the user's own dot stays on
        // top. Tapping an off-screen marker recenters the map; an on-screen one
        // opens Apple Maps on iOS (handled per-marker by the layer).
        MemberMarkersLayer(
          members: locations,
          bottomInset: bottomInset,
          onFocusMember: _focusOffScreenMember,
          onMarkerTap: isIos
              ? (member) => _onMemberMarkerTap(
                  latitude: member.latitude,
                  longitude: member.longitude,
                  name: member.displayName,
                )
              : null,
        ),

        // User location marker. Hidden whenever location access is blocked —
        // see [MapPage.showOwnLocationMarker] for why the marker goes rather
        // than being restyled as stale.
        if (fix != null &&
            MapPage.showOwnLocationMarker(
              hasFix: true,
              accessBlocked: accessBlocked,
            ))
          MarkerLayer(
            markers: [
              Marker(
                point: fix,
                width: 32,
                height: 32,
                child: const UserLocationMarker(),
              ),
            ],
          )
        // Until the first fresh fix: the operating system's cached position,
        // drawn as provisional and only while it is recent enough to be worth
        // a marker — see [MapPage.showProvisionalOwnMarker].
        else if (seed != null &&
            seedAge != null &&
            MapPage.showProvisionalOwnMarker(
              hasFix: false,
              seedAge: seedAge,
              accessBlocked: accessBlocked,
            ))
          MarkerLayer(
            markers: [
              Marker(
                point: seed.point,
                width: ProvisionalUserLocationMarker.extent,
                height: ProvisionalUserLocationMarker.extent,
                child: ProvisionalUserLocationMarker(age: seedAge),
              ),
            ],
          ),

        // Attribution is only an obligation when real tiles are shown.
        if (tileConfig.apiKeyConfigured) MapAttribution(config: tileConfig),
      ],
    );
  }

  // ---------------------------------------------------------------------------
  // M-D: Anticipatory tile prefetch helpers
  // ---------------------------------------------------------------------------

  /// Fires the prefetch burst for [locations] sorted by distance from the
  /// current camera centre, capped by [kPrefetchMaxTilesTotal].
  ///
  /// Called after the debounce timer fires; safe to call only when [mounted].
  void _triggerPrefetch(List<MemberLocation> locations, List<int> circleId) {
    if (!mounted) return;
    if (!_mapReady) return;
    // Asked again where the request is made: see [_showPeers].
    if (!appIsForegrounded()) return;

    final tileConfig = ref.read(
      tileProviderConfigProvider(Theme.of(context).brightness),
    );

    // Guard: only prefetch hosts the cache will actually store (i.e. ones
    // that TileKey.tryParse can parse). This prevents spurious GETs to the
    // dev OSM fallback, whose apiKeyConfigured is true but whose URL is not
    // cacheable.
    final sampleUrl = expandTileUrl(tileConfig, 0, 0, 0, retina: false);
    if (TileKey.tryParse(sampleUrl) == null) return;

    // Nearest-to-camera scoping (frugal, privacy-preserving).
    // Sort member locations by squared-degree distance from the camera centre.
    final cameraCenter = _mapController.camera.center;
    final points = nearestMemberPoints(locations, cameraCenter);

    // Derive the landing zoom: the zoom the user actually lands on when
    // viewing a member.
    //
    // File:line reference:
    //   map_focus.dart:28 — focusMapOnPoint uses minZoom=14 as the floor.
    //   map_page.dart minZoom=[_minZoom], maxZoom=18 (MapOptions).
    final landingZoomInt = prefetchLandingZoom(
      _mapController.camera.zoom,
      tileConfig.maxNativeZoom,
    );

    final retina = RetinaMode.isHighDensity(context);

    _lastPrefetchedCircleId = circleId;

    unawaited(
      _prefetchService
          .prefetch(
            points: points,
            config: tileConfig,
            landingZoom: landingZoomInt,
            retina: retina,
          )
          .then((_) => _runEviction()),
    );
  }

  /// Recenters the map on an off-screen [member] when its edge droplet is
  /// tapped, reusing the same camera move, haptic, and screen-reader
  /// announcement as tapping the member in the list.
  void _focusOffScreenMember(MemberLocation member) {
    final name = (member.displayName != null && member.displayName!.isNotEmpty)
        ? member.displayName!
        : AppLocalizations.of(context).mapMemberFallbackName;
    focusMapOnPoint(
      ref: ref,
      context: context,
      target: LatLng(member.latitude, member.longitude),
      announcementName: name,
    );
  }
}
