/// Shared harness for pumping the real [MapPage] in `flutter test`.
///
/// The page runs over the REAL [GeolocatorLocationService] with only the
/// plugin boundary ([GeolocatorWrapper]) scripted, so the access gate, the
/// stream cache and the display-only seed read are the production code paths
/// rather than a stand-in's idea of them.
library;

import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter_map/flutter_map.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:geolocator/geolocator.dart' as geo;
import 'package:haven/l10n/app_localizations.dart';
import 'package:haven/src/constants/location.dart';
import 'package:haven/src/pages/map/map_page.dart';
import 'package:haven/src/providers/background_location_provider.dart';
import 'package:haven/src/providers/circles_provider.dart';
import 'package:haven/src/providers/location_access_provider.dart';
import 'package:haven/src/providers/location_sharing_provider.dart';
import 'package:haven/src/providers/map_controller_provider.dart';
import 'package:haven/src/providers/service_providers.dart';
import 'package:haven/src/providers/tile_prefetch_provider.dart';
import 'package:haven/src/services/background_location_manager.dart';
import 'package:haven/src/services/circle_service.dart';
import 'package:haven/src/services/geolocator_location_service.dart';
import 'package:haven/src/services/location_sharing_service.dart';
import 'package:haven/src/services/tile_prefetch_service.dart';
import 'package:haven/src/utils/map_focus.dart';
import 'package:shared_preferences/shared_preferences.dart';

import '../../mocks/fake_ios_location_source.dart';
import '../../mocks/mock_profile_service.dart';

/// The plugin boundary, scripted. Every call is recorded by name so a test can
/// assert what was — and was never — asked of the platform.
class ScriptedGeolocator implements GeolocatorWrapper {
  /// Every wrapper call, in order.
  final List<String> calls = <String>[];

  /// What `isLocationServiceEnabled` answers.
  bool serviceEnabled = true;

  /// What `checkPermission` and `requestPermission` answer.
  geo.LocationPermission permission = geo.LocationPermission.whileInUse;

  /// What `getLastKnownPosition` answers.
  geo.Position? lastKnown;

  /// When set, `getLastKnownPosition` waits on it before answering.
  Completer<void>? lastKnownGate;

  /// When set, `getLastKnownPosition` fails with it.
  Exception? lastKnownError;

  /// One completer per `getCurrentPosition` call: the one-shots in flight.
  final List<Completer<geo.Position>> oneShots = <Completer<geo.Position>>[];

  /// The platform position stream of the newest subscription.
  StreamController<geo.Position>? stream;

  @override
  Future<bool> isLocationServiceEnabled() async {
    calls.add('isLocationServiceEnabled');
    return serviceEnabled;
  }

  @override
  Future<geo.LocationPermission> checkPermission() async {
    calls.add('checkPermission');
    return permission;
  }

  @override
  Future<geo.LocationPermission> requestPermission() async {
    calls.add('requestPermission');
    return permission;
  }

  @override
  Future<geo.LocationAccuracyStatus> getLocationAccuracy() async {
    calls.add('getLocationAccuracy');
    return geo.LocationAccuracyStatus.precise;
  }

  @override
  Future<geo.Position> getCurrentPosition({
    required geo.LocationSettings locationSettings,
  }) {
    calls.add('getCurrentPosition');
    final oneShot = Completer<geo.Position>();
    oneShots.add(oneShot);
    return oneShot.future;
  }

  @override
  Future<geo.Position?> getLastKnownPosition() async {
    calls.add('getLastKnownPosition');
    await lastKnownGate?.future;
    if (lastKnownError case final error?) throw error;
    return lastKnown;
  }

  @override
  Stream<geo.Position> getPositionStream({
    required geo.LocationSettings locationSettings,
  }) {
    calls.add('getPositionStream');
    return (stream = StreamController<geo.Position>()).stream;
  }
}

/// A plugin position at [latitude]/[longitude] taken at [timestamp].
geo.Position platformFix(
  double latitude,
  double longitude,
  DateTime timestamp,
) => geo.Position(
  latitude: latitude,
  longitude: longitude,
  timestamp: timestamp,
  accuracy: 5,
  altitude: 0,
  altitudeAccuracy: 1,
  heading: 0,
  headingAccuracy: 1,
  speed: 0,
  speedAccuracy: 1,
);

/// A [LocationAccessNotifier] with the platform wiring removed, so a test can
/// hold the access verdict still and move it.
class StubAccessNotifier extends LocationAccessNotifier {
  /// How many times the page asked for a re-check.
  int refreshCalls = 0;

  @override
  LocationAccessStatus build() => LocationAccessStatus.available;

  @override
  Future<void> refresh() async => refreshCalls++;

  /// Publishes [next] as the verdict.
  // A method, not a setter: it reads as the event it stands for.
  // ignore: use_setters_to_change_properties
  void moveTo(LocationAccessStatus next) => state = next;
}

class _OffBackgroundSharing extends BackgroundSharingNotifier {
  _OffBackgroundSharing()
    : super(
        endBackgroundSends: () {},
        ensurePermissions: () async => const EnsurePermissionsGranted(),
        isAndroid: false,
        isIOS: false,
      );
}

/// A circle member's stored position at [latitude]/[longitude].
MemberLocation peerAt(
  double latitude,
  double longitude, {
  String pubkey =
      'b1b2b3b4b5b6b7b8b9b0b1b2b3b4b5b6b7b8b9b0b1b2b3b4b5b6b7b8b9b0b1b2',
  String displayName = 'Sam',
}) => MemberLocation(
  pubkey: pubkey,
  latitude: latitude,
  longitude: longitude,
  geohash: 'u000',
  timestamp: DateTime(2026),
  expiresAt: DateTime(2026).add(const Duration(hours: 1)),
  receivedAt: null,
  displayName: displayName,
);

/// The selected circle's stored peer positions; a test writes it to deliver
/// them mid-test.
final peersProvider = StateProvider<List<MemberLocation>>((_) => const []);

/// Everything a test drives or reads after [pumpMapPage].
class MapPageHarness {
  /// Creates the handle.
  MapPageHarness(this._tester, this.geolocator, this.service, this.access);

  final WidgetTester _tester;

  /// The scripted plugin boundary.
  final ScriptedGeolocator geolocator;

  /// The real location service over [geolocator].
  final GeolocatorLocationService service;

  /// The access verdict the page watches.
  final StubAccessNotifier access;

  /// How many times the publisher provider was built — the publisher kick.
  int publisherBuilds = 0;

  /// The page's provider container.
  ProviderContainer get container =>
      ProviderScope.containerOf(_tester.element(find.byType(MapPage)));

  /// The live map camera.
  MapCamera get camera => container.read(mapControllerProvider).camera;

  /// The page's localizations.
  AppLocalizations get l10n =>
      AppLocalizations.of(_tester.element(find.byType(MapPage)));
}

/// Pumps [MapPage] and returns its harness. Does not settle: the locating
/// indicator animates for as long as a fix is pending.
///
/// [disclosed] seeds the persisted location-disclosure acceptance. [platform]
/// is the theme platform; iOS makes an on-screen peer marker tappable (it
/// offers "Open in Apple Maps"), which is how a test proves a pointer reaches
/// the marker layer. [overlay] is stacked above the page, for a test-owned
/// control. [selectedCircle] is the circle [peers] belong to, and [prefetch]
/// stands in for the tile prefetcher: the page prefetches only around a
/// selected circle's members.
Future<MapPageHarness> pumpMapPage(
  WidgetTester tester, {
  bool disclosed = true,
  ScriptedGeolocator? geolocator,
  List<MemberLocation> peers = const [],
  TargetPlatform platform = TargetPlatform.android,
  Widget? overlay,
  Circle? selectedCircle,
  TilePrefetchService? prefetch,
}) async {
  SharedPreferences.setMockInitialValues({
    if (disclosed) kLocationDisclosureAcceptedKey: true,
  });
  // The recentre glide is process-global; one left running by an earlier test
  // would move this test's camera.
  addTearDown(cancelMapFocusGlide);
  // A phone in portrait: the status surfaces sit beside the map controls and
  // above the collapsed sheet, and that layout is the one being promised.
  tester.view.physicalSize = const Size(400, 800);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.reset);
  final scripted = geolocator ?? ScriptedGeolocator();
  final harness = MapPageHarness(
    tester,
    scripted,
    GeolocatorLocationService(
      geolocator: scripted,
      isIOS: false,
      iosSource: FakeIosLocationSource(),
    ),
    StubAccessNotifier(),
  );
  await tester.pumpWidget(
    ProviderScope(
      overrides: [
        locationServiceProvider.overrideWithValue(harness.service),
        locationAccessProvider.overrideWith(() => harness.access),
        backgroundSharingProvider.overrideWith((_) => _OffBackgroundSharing()),
        profileServiceProvider.overrideWithValue(MockProfileService()),
        selectedCircleProvider.overrideWithValue(selectedCircle),
        if (prefetch != null)
          tilePrefetchServiceProvider.overrideWithValue(prefetch),
        peersProvider.overrideWith((_) => peers),
        memberLocationsProvider.overrideWith(
          (ref) async => ref.watch(peersProvider),
        ),
        locationPublisherProvider.overrideWith((ref) async {
          harness.publisherBuilds++;
          return 0;
        }),
      ],
      child: MaterialApp(
        theme: ThemeData(platform: platform),
        localizationsDelegates: AppLocalizations.localizationsDelegates,
        supportedLocales: AppLocalizations.supportedLocales,
        home: Stack(children: [const MapPage(), if (overlay != null) overlay]),
      ),
    ),
  );
  return harness;
}

/// Lets every already-completed future and platform reply run, and draws the
/// result. Bounded pumps rather than `pumpAndSettle`, which never returns
/// while the locating indicator spins.
Future<void> settleAsync(WidgetTester tester) async {
  for (var i = 0; i < 10; i++) {
    await tester.pump();
  }
}

/// [settleAsync], then lets the peer markers' entrance finish so a marker is
/// where a finger would find it.
Future<void> settleMarkers(WidgetTester tester) async {
  await settleAsync(tester);
  await tester.pump(const Duration(seconds: 1));
  await tester.pump();
}
