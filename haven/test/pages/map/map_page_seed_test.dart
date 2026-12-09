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

  testWidgets('a cached position older than the peer window centres the map '
      'but draws no marker', (tester) async {
    final page = await pumpMapPage(
      tester,
      geolocator: _withCached(const Duration(hours: 3)),
    );
    await settleAsync(tester);

    expect(page.camera.center, _cachedAt);
    expect(find.bySemanticsLabel(RegExp('approximate')), findsNothing);
    expect(find.byType(UserLocationMarker), findsNothing);
    _expectPublishPathUntouched(page);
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
