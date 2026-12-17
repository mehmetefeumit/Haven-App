/// The display-only seed: the position Android already has cached, drawn as a
/// provisional own marker until the first fresh fix.
///
/// The promise under test is the checkable one — the seed read never ENTERS
/// the publish path — not "a provisional position is never published", which
/// no test can observe. The page runs over the real location service with
/// only the plugin boundary scripted, so every assertion about the stream
/// cache and the publisher is made against the production objects.
library;

import 'dart:async';
import 'dart:ui' show AppLifecycleState;

import 'package:clock/clock.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:geolocator/geolocator.dart' as geo;
import 'package:haven/src/providers/location_access_provider.dart';
import 'package:haven/src/providers/location_provider.dart';
import 'package:haven/src/providers/map_controller_provider.dart';
import 'package:haven/src/test_keys.dart';
import 'package:haven/src/widgets/widgets.dart';
import 'package:latlong2/latlong.dart';

import 'map_page_harness.dart';

const _cachedAt = LatLng(40.4, -3.7);

/// A scripted platform whose cache holds a position [age] old.
ScriptedGeolocator _withCached(Duration age) => ScriptedGeolocator()
  ..lastKnown = platformFix(
    _cachedAt.latitude,
    _cachedAt.longitude,
    clock.now().subtract(age),
  );

Finder _provisional(MapPageHarness page, int minutes) => find.bySemanticsLabel(
  page.l10n.userLocationMarkerApproximateSemantics(minutes),
);

/// What the page has asked the platform, the position-stream subscription
/// aside: `locationStreamProvider` opens that as soon as anything listens,
/// which this page has always done from its first build.
List<String> _asked(MapPageHarness page) => [
  for (final call in page.geolocator.calls)
    if (call != 'getPositionStream') call,
];

/// Nothing the publish path reads has seen a position.
void _expectPublishPathUntouched(MapPageHarness page) {
  // The shared "where am I" the circles sheet reads.
  expect(page.container.read(obfuscatedLocationProvider), isNull);
  // The stream that drives the motion trigger.
  expect(page.container.read(locationStreamProvider).hasValue, isFalse);
  // The stream cache `getCurrentLocation` serves a publish from.
  expect(page.service.hasFreshStreamFix(now: clock.now), isFalse);
  // The publisher kick.
  expect(page.publisherBuilds, 0);
}

void main() {
  testWidgets('a recent cached position is drawn as provisional, with its '
      'age, and the map centres on it', (tester) async {
    final handle = tester.ensureSemantics();
    final page = await pumpMapPage(
      tester,
      geolocator: _withCached(const Duration(minutes: 7)),
    );
    await settleAsync(tester);

    expect(_provisional(page, 7), findsOneWidget);
    // The age is on screen too, not only spoken.
    expect(find.text(page.l10n.memberMarkerMinutesShort(7)), findsOneWidget);
    // It is not the solid dot that means "this is where you are now".
    expect(find.byType(UserLocationMarker), findsNothing);
    expect(page.camera.center, _cachedAt);
    expect(page.camera.zoom, 15);
    // Still looking: the cached position is not the answer.
    expect(find.text(page.l10n.mapGettingLocation), findsOneWidget);
    handle.dispose();
  });

  testWidgets('the cached position never enters the publish path', (
    tester,
  ) async {
    final page = await pumpMapPage(
      tester,
      geolocator: _withCached(const Duration(minutes: 7)),
    );
    await settleAsync(tester);
    // Long enough for anything that would have reacted to a position to react.
    await tester.pump(const Duration(seconds: 5));
    await settleAsync(tester);

    expect(_provisional(page, 7), findsOneWidget);
    _expectPublishPathUntouched(page);
    expect(page.access.refreshCalls, 0);
  });

  group('a cached position older than the window is not held at all', () {
    // The camera is what asks the tile provider for tiles. An old cached
    // position — from before a flight, from days ago — moving it would tell
    // that provider about a place Haven would otherwise never have asked
    // about, so past the window the position is dropped where it is read.
    ScriptedGeolocator withOldCacheHeldBack() =>
        _withCached(const Duration(hours: 3))
          ..lastKnownGate = Completer<void>();

    testWidgets('the map stays on its opening view, nothing is drawn, and '
        'Recenter has nowhere to go', (tester) async {
      final geolocator = withOldCacheHeldBack();
      final page = await pumpMapPage(tester, geolocator: geolocator);
      await settleAsync(tester);
      final opening = page.camera;
      expect(opening.center, const LatLng(0, 0));
      expect(opening.zoom, 3);

      geolocator.lastKnownGate!.complete();
      await settleAsync(tester);

      expect(page.camera.center, opening.center);
      expect(page.camera.zoom, opening.zoom);
      expect(page.camera.rotation, opening.rotation);
      expect(find.byType(ProvisionalUserLocationMarker), findsNothing);
      expect(find.byType(UserLocationMarker), findsNothing);
      expect(find.bySemanticsLabel(RegExp('approximate')), findsNothing);
      // Still simply waiting for the fix, as with an empty cache.
      expect(find.text(page.l10n.mapGettingLocation), findsOneWidget);
      expect(geolocator.oneShots, hasLength(1));
      _expectPublishPathUntouched(page);

      // Recenter goes to the position the page holds; it holds none. The
      // read it repeats finds the same old position and drops it again.
      geolocator.lastKnownGate = null;
      await tester.tap(find.byTooltip(page.l10n.mapControlsRecenter));
      await settleAsync(tester);

      expect(_asked(page).where((c) => c == 'getLastKnownPosition'), [
        'getLastKnownPosition',
        'getLastKnownPosition',
      ]);
      expect(page.camera.center, opening.center);
      expect(page.camera.zoom, opening.zoom);
      expect(find.byType(ProvisionalUserLocationMarker), findsNothing);
      _expectPublishPathUntouched(page);
    });

    testWidgets("it does not take the camera from the circle's positions", (
      tester,
    ) async {
      final geolocator = withOldCacheHeldBack();
      final page = await pumpMapPage(
        tester,
        geolocator: geolocator,
        peers: [peerAt(48.85, 2.35)],
      );
      await settleAsync(tester);
      final framed = page.camera;
      expect(framed.visibleBounds.contains(const LatLng(48.85, 2.35)), isTrue);
      expect(framed.zoom, 15);

      geolocator.lastKnownGate!.complete();
      await settleAsync(tester);

      expect(page.camera.center, framed.center);
      expect(page.camera.zoom, framed.zoom);
      expect(find.byType(ProvisionalUserLocationMarker), findsNothing);
      _expectPublishPathUntouched(page);
    });

    testWidgets('one inside the window ages out of it: the marker goes, the '
        'camera is not moved back, and Recenter no longer returns to it', (
      tester,
    ) async {
      final page = await pumpMapPage(
        tester,
        geolocator: _withCached(const Duration(minutes: 28)),
      );
      await settleAsync(tester);
      expect(_provisional(page, 28), findsOneWidget);
      expect(page.camera.center, _cachedAt);

      await tester.pump(const Duration(minutes: 3));
      await tester.pump();
      expect(find.byType(ProvisionalUserLocationMarker), findsNothing);
      expect(page.camera.center, _cachedAt);
      expect(page.camera.zoom, 15);

      await tester.dragFrom(const Offset(200, 300), const Offset(80, 0));
      await tester.pump(const Duration(seconds: 2));
      await tester.pump();
      final dragged = page.camera.center;
      expect(dragged, isNot(_cachedAt));

      await tester.tap(find.byTooltip(page.l10n.mapControlsRecenter));
      await settleAsync(tester);

      expect(page.camera.center, dragged);
      expect(find.byType(ProvisionalUserLocationMarker), findsNothing);
      _expectPublishPathUntouched(page);
    });

    testWidgets('one that passes the window while the app is not in front '
        'is not used either, though its redraw timer is stopped', (
      tester,
    ) async {
      final page = await pumpMapPage(
        tester,
        geolocator: _withCached(const Duration(minutes: 28)),
      );
      await settleAsync(tester);
      expect(page.camera.center, _cachedAt);
      await tester.dragFrom(const Offset(200, 300), const Offset(80, 0));
      await tester.pump(const Duration(seconds: 2));
      await tester.pump();
      final dragged = page.camera.center;

      // Off screen: the page stops its age timer there (and only there — it
      // runs on while the map is visible but not focused), so nothing clears
      // the position as it expires.
      addTearDown(
        () => tester.binding.handleAppLifecycleStateChanged(
          AppLifecycleState.resumed,
        ),
      );
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.hidden);
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.paused);
      await tester.pump(const Duration(minutes: 5));

      await tester.tap(find.byTooltip(page.l10n.mapControlsRecenter));
      await settleAsync(tester);

      expect(page.camera.center, dragged);
      _expectPublishPathUntouched(page);

      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
      await settleAsync(tester);
      expect(find.byType(ProvisionalUserLocationMarker), findsNothing);
      expect(page.camera.center, dragged);
    });
  });

  testWidgets('the age keeps counting, and the marker goes when it passes '
      'the window', (tester) async {
    final page = await pumpMapPage(
      tester,
      geolocator: _withCached(const Duration(minutes: 28)),
    );
    await settleAsync(tester);
    expect(_provisional(page, 28), findsOneWidget);

    await tester.pump(const Duration(minutes: 1));
    await tester.pump();
    expect(_provisional(page, 29), findsOneWidget);

    await tester.pump(const Duration(minutes: 2));
    await tester.pump();
    expect(find.bySemanticsLabel(RegExp('approximate')), findsNothing);
  });

  testWidgets('visible but not focused, the age keeps counting and the '
      'marker goes when it passes the window', (tester) async {
    final page = await pumpMapPage(
      tester,
      geolocator: _withCached(const Duration(minutes: 26)),
    );
    await settleAsync(tester);
    expect(_provisional(page, 26), findsOneWidget);

    addTearDown(
      () => tester.binding.handleAppLifecycleStateChanged(
        AppLifecycleState.resumed,
      ),
    );
    // A split-screen neighbour has the focus: the map is still on screen.
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
    await tester.pump(const Duration(minutes: 1));
    await tester.pump();
    expect(_provisional(page, 27), findsOneWidget);

    // Off screen and back beside the neighbour, never focused: `resumed` is
    // not reported on the way back.
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.hidden);
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.paused);
    await tester.pump(const Duration(minutes: 1));
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.hidden);
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
    await tester.pump();
    expect(_provisional(page, 28), findsOneWidget);

    await tester.pump(const Duration(minutes: 3));
    await tester.pump();
    expect(find.byType(ProvisionalUserLocationMarker), findsNothing);
  });

  testWidgets('the first fresh fix replaces it', (tester) async {
    final page = await pumpMapPage(
      tester,
      geolocator: _withCached(const Duration(minutes: 7)),
    );
    await settleAsync(tester);
    expect(_provisional(page, 7), findsOneWidget);

    page.geolocator.oneShots.single.complete(
      platformFix(41.5, -4.5, clock.now()),
    );
    await settleAsync(tester);

    expect(find.bySemanticsLabel(RegExp('approximate')), findsNothing);
    expect(find.byType(UserLocationMarker), findsOneWidget);
    expect(page.camera.center, const LatLng(41.5, -4.5));
    // The fresh fix — and only it — is what the rest of the app hears about.
    expect(
      page.container.read(obfuscatedLocationProvider),
      const LatLng(41.5, -4.5),
    );
    expect(page.publisherBuilds, 1);

    // And the cached position does not come back with the next minute.
    await tester.pump(const Duration(minutes: 1));
    await tester.pump();
    expect(find.bySemanticsLabel(RegExp('approximate')), findsNothing);
  });

  testWidgets('a fresh fix from the stream replaces it too', (tester) async {
    final page = await pumpMapPage(
      tester,
      geolocator: _withCached(const Duration(minutes: 7)),
    );
    await settleAsync(tester);
    expect(_provisional(page, 7), findsOneWidget);

    page.geolocator.stream!.add(platformFix(41.5, -4.5, clock.now()));
    await settleAsync(tester);

    expect(find.bySemanticsLabel(RegExp('approximate')), findsNothing);
    expect(find.byType(UserLocationMarker), findsOneWidget);
  });

  testWidgets('losing location access clears it, and regaining access does '
      'not bring it back', (tester) async {
    final page = await pumpMapPage(
      tester,
      geolocator: _withCached(const Duration(minutes: 7)),
    );
    await settleAsync(tester);
    expect(_provisional(page, 7), findsOneWidget);

    page.access.moveTo(LocationAccessStatus.serviceDisabled);
    await settleAsync(tester);
    expect(find.bySemanticsLabel(RegExp('approximate')), findsNothing);

    page.access.moveTo(LocationAccessStatus.available);
    await settleAsync(tester);
    expect(find.bySemanticsLabel(RegExp('approximate')), findsNothing);
  });

  testWidgets('switching the device location off clears it the next time '
      'the page looks', (tester) async {
    final geolocator = _withCached(const Duration(minutes: 7));
    final page = await pumpMapPage(tester, geolocator: geolocator);
    await settleAsync(tester);
    expect(_provisional(page, 7), findsOneWidget);

    geolocator.serviceEnabled = false;
    await tester.tap(find.byTooltip(page.l10n.mapControlsRecenter));
    await settleAsync(tester);

    expect(find.bySemanticsLabel(RegExp('approximate')), findsNothing);
    _expectPublishPathUntouched(page);
  });

  testWidgets('a cached position that arrives after access was lost is not '
      'drawn', (tester) async {
    final geolocator = _withCached(const Duration(minutes: 7))
      ..lastKnownGate = Completer<void>();
    final page = await pumpMapPage(tester, geolocator: geolocator);
    await settleAsync(tester);

    page.access.moveTo(LocationAccessStatus.permissionDenied);
    await settleAsync(tester);
    geolocator.lastKnownGate!.complete();
    await settleAsync(tester);
    page.access.moveTo(LocationAccessStatus.available);
    await settleAsync(tester);

    expect(find.bySemanticsLabel(RegExp('approximate')), findsNothing);
    expect(page.camera.center, const LatLng(0, 0));
  });

  testWidgets('the cache is not read before the location disclosure is '
      'accepted, and is read once it is', (tester) async {
    final page = await pumpMapPage(
      tester,
      disclosed: false,
      geolocator: _withCached(const Duration(minutes: 7)),
    );
    await settleAsync(tester);
    await tester.pump(const Duration(seconds: 1));

    expect(find.byKey(WidgetKeys.locationDisclosureAgree), findsOneWidget);
    expect(_asked(page), isEmpty);
    expect(find.bySemanticsLabel(RegExp('approximate')), findsNothing);

    await tester.tap(find.byKey(WidgetKeys.locationDisclosureAgree));
    await settleAsync(tester);
    await tester.pump(const Duration(seconds: 1));
    await settleAsync(tester);

    expect(page.geolocator.calls, contains('getLastKnownPosition'));
    expect(_provisional(page, 7), findsOneWidget);
  });

  testWidgets('a declined disclosure never reads the cache', (tester) async {
    final page = await pumpMapPage(
      tester,
      disclosed: false,
      geolocator: _withCached(const Duration(minutes: 7)),
    );
    await settleAsync(tester);
    await tester.pump(const Duration(seconds: 1));
    await tester.tap(find.byKey(WidgetKeys.locationDisclosureNotNow));
    await settleAsync(tester);
    await tester.pump(const Duration(seconds: 1));

    expect(_asked(page), isEmpty);
    expect(find.bySemanticsLabel(RegExp('approximate')), findsNothing);
  });

  testWidgets('without the permission the cache is not read, and the seed '
      'adds no prompt of its own', (tester) async {
    final geolocator = _withCached(const Duration(minutes: 7))
      ..permission = geo.LocationPermission.denied;
    final page = await pumpMapPage(tester, geolocator: geolocator);
    await settleAsync(tester);

    expect(geolocator.calls, isNot(contains('getLastKnownPosition')));
    // One prompt: the fix request's own, as before this change.
    expect(
      geolocator.calls.where((call) => call == 'requestPermission'),
      hasLength(1),
    );
    expect(find.bySemanticsLabel(RegExp('approximate')), findsNothing);
    _expectPublishPathUntouched(page);
  });

  testWidgets('with the device location switched off the cache is not read', (
    tester,
  ) async {
    final geolocator = _withCached(const Duration(minutes: 7))
      ..serviceEnabled = false;
    await pumpMapPage(tester, geolocator: geolocator);
    await settleAsync(tester);

    expect(geolocator.calls, isNot(contains('getLastKnownPosition')));
    expect(find.bySemanticsLabel(RegExp('approximate')), findsNothing);
  });

  testWidgets('an empty cache is not an access loss: nothing is drawn and '
      'the fix is still awaited', (tester) async {
    final page = await pumpMapPage(tester);
    await settleAsync(tester);

    expect(page.geolocator.calls, contains('getLastKnownPosition'));
    expect(find.bySemanticsLabel(RegExp('approximate')), findsNothing);
    expect(page.access.refreshCalls, 0);
    expect(find.text(page.l10n.mapLocationErrorTitle), findsNothing);
    expect(find.text(page.l10n.mapGettingLocation), findsOneWidget);
    expect(page.geolocator.oneShots, hasLength(1));
  });

  testWidgets('a cache read that fails is not an error the user sees', (
    tester,
  ) async {
    final geolocator = ScriptedGeolocator()
      ..lastKnownError = PlatformException(code: 'unavailable');
    final page = await pumpMapPage(tester, geolocator: geolocator);
    await settleAsync(tester);

    expect(tester.takeException(), isNull);
    expect(page.access.refreshCalls, 0);
    expect(find.text(page.l10n.mapLocationErrorTitle), findsNothing);
    expect(find.text(page.l10n.mapGettingLocation), findsOneWidget);
  });
}
