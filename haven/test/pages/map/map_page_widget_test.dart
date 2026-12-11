/// What [MapPage] promises on screen while the user's OWN fix is pending, has
/// failed or was declined: the map and the circle on it are never covered.
///
/// A missing own-location says nothing about where the circle is, so nothing
/// about it may hide the circle's markers or take a pointer away from the
/// map. Each state is proven the same way — a peer marker is on screen and a
/// tap reaches it — rather than by asserting that some overlay widget is
/// absent, which a differently-named overlay would pass.
library;

import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter_map/flutter_map.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:haven/src/pages/map/map_page.dart';
import 'package:haven/src/providers/location_access_provider.dart';
import 'package:haven/src/test_keys.dart';
import 'package:haven/src/widgets/widgets.dart';
import 'package:latlong2/latlong.dart';

import 'map_page_harness.dart';

/// The page's status surface for the own fix: its one live region.
final Finder _status = find.descendant(
  of: find.byType(MapPage),
  matching: find.byWidgetPredicate(
    (widget) => widget is Semantics && (widget.properties.liveRegion ?? false),
  ),
);

final Finder _peerMarker = find.byKey(
  WidgetKeys.markerSemantics(peerAt(0, 0).pubkey),
);

/// What the page has asked the platform for a position, a permission or the
/// state of the location toggle.
///
/// The position-stream subscription is left out: `locationStreamProvider`
/// opens it as soon as anything listens, which this page has always done from
/// its first build, and on a device without the permission that subscription
/// fails without prompting. Everything else the page asks is its own doing.
List<String> _asked(MapPageHarness page) => [
  for (final call in page.geolocator.calls)
    if (call != 'getPositionStream') call,
];

/// Taps the peer marker and expects the sheet only a marker tap opens.
Future<void> _expectPeerMarkerTakesATap(
  WidgetTester tester,
  MapPageHarness page,
) async {
  expect(_peerMarker, findsOneWidget);
  await tester.tap(_peerMarker);
  await tester.pump();
  await tester.pump(const Duration(milliseconds: 500));
  expect(find.text(page.l10n.mapOpenInAppleMapsConfirm), findsOneWidget);
  await tester.tap(find.text(page.l10n.commonCancel));
  await tester.pump();
  await tester.pump(const Duration(milliseconds: 500));
  expect(find.text(page.l10n.mapOpenInAppleMapsConfirm), findsNothing);
}

/// Drags the open map and expects the camera to follow the finger.
Future<void> _expectMapPans(
  WidgetTester tester,
  MapPageHarness page, {
  Offset from = const Offset(200, 120),
}) async {
  final before = page.camera.center;
  await tester.dragFrom(from, const Offset(80, 0));
  await tester.pump();
  expect(page.camera.center, isNot(before));
}

void main() {
  testWidgets('the first frame is the map: nothing is awaited before it', (
    tester,
  ) async {
    await pumpMapPage(tester);

    expect(find.byType(FlutterMap), findsOneWidget);
    expect(find.byType(HavenLoadingIndicator), findsNothing);
    expect(find.byType(HavenErrorDisplay), findsNothing);
  });

  testWidgets('with nothing known yet the map opens on a neutral wide view, '
      'never on a city', (tester) async {
    final page = await pumpMapPage(tester);
    await settleAsync(tester);

    // As wide as the map goes, so the view says nothing about anywhere.
    expect(page.camera.zoom, 3);
    expect(page.camera.center, const LatLng(0, 0));
    const london = LatLng(51.5074, -0.1278);
    expect(
      const Distance().as(LengthUnit.Kilometer, page.camera.center, london),
      greaterThan(1000),
    );
  });

  group('while the own fix is pending', () {
    testWidgets('the peer marker is drawn and takes a tap', (tester) async {
      final page = await pumpMapPage(
        tester,
        peers: [peerAt(48.85, 2.35)],
        platform: TargetPlatform.iOS,
      );
      await settleMarkers(tester);

      expect(page.geolocator.oneShots, hasLength(1));
      await _expectPeerMarkerTakesATap(tester, page);
    });

    testWidgets('a small live-region status says a fix is on its way', (
      tester,
    ) async {
      final handle = tester.ensureSemantics();
      final page = await pumpMapPage(tester);
      await settleAsync(tester);

      expect(find.text(page.l10n.mapGettingLocation), findsOneWidget);
      final node = tester.getSemantics(_status);
      expect(node.label, page.l10n.mapGettingLocation);
      expect(node.flagsCollection.isLiveRegion, isTrue);
      // Small: a status beside the map, not a cover over it.
      final size = tester.getSize(_status);
      expect(size.height, lessThan(80));
      expect(size.width, lessThan(320));
      handle.dispose();
    });

    testWidgets('the status takes no pointer: a drag that starts on it pans '
        'the map', (tester) async {
      final page = await pumpMapPage(tester);
      await settleAsync(tester);

      await _expectMapPans(
        tester,
        page,
        from: tester.getCenter(find.text(page.l10n.mapGettingLocation)),
      );
    });

    testWidgets('the status goes once the fix lands', (tester) async {
      final page = await pumpMapPage(tester);
      await settleAsync(tester);

      page.geolocator.oneShots.single.complete(
        platformFix(40.4, -3.7, DateTime.utc(2026)),
      );
      await settleAsync(tester);

      expect(find.text(page.l10n.mapGettingLocation), findsNothing);
      expect(find.byType(UserLocationMarker), findsOneWidget);
    });
  });

  group('when the own fix fails', () {
    Future<MapPageHarness> pumpFailed(
      WidgetTester tester, {
      TargetPlatform platform = TargetPlatform.android,
    }) async {
      final page = await pumpMapPage(
        tester,
        peers: [peerAt(48.85, 2.35)],
        platform: platform,
      );
      await settleMarkers(tester);
      page.geolocator.oneShots.single.completeError(TimeoutException('no fix'));
      await settleAsync(tester);
      return page;
    }

    testWidgets('the peer marker is still drawn and still takes a tap', (
      tester,
    ) async {
      final page = await pumpFailed(tester, platform: TargetPlatform.iOS);

      expect(find.text(page.l10n.mapLocationErrorTitle), findsOneWidget);
      await _expectPeerMarkerTakesATap(tester, page);
    });

    testWidgets('the map still pans under the banner', (tester) async {
      final page = await pumpFailed(tester);

      await _expectMapPans(tester, page);
    });

    testWidgets('a banner names the failure in one live-region sentence', (
      tester,
    ) async {
      final handle = tester.ensureSemantics();
      final page = await pumpFailed(tester);

      expect(find.text(page.l10n.mapLocationErrorTitle), findsOneWidget);
      expect(find.text(page.l10n.mapLocationUnavailable), findsOneWidget);
      expect(find.text(page.l10n.mapGettingLocation), findsNothing);
      final node = tester.getSemantics(_status);
      expect(
        node.label,
        '${page.l10n.mapLocationErrorTitle}\n'
        '${page.l10n.mapLocationUnavailable}',
      );
      expect(node.flagsCollection.isLiveRegion, isTrue);
      // The failure asks the platform why, as it always did.
      expect(page.access.refreshCalls, 1);
      handle.dispose();
    });

    testWidgets('retry is a full-size target, asks again, and the banner '
        'gives way to the fix', (tester) async {
      final handle = tester.ensureSemantics();
      final page = await pumpFailed(tester);
      final retry = find.widgetWithText(TextButton, page.l10n.commonTryAgain);

      final target = tester.getSize(retry);
      expect(target.width, greaterThanOrEqualTo(48));
      expect(target.height, greaterThanOrEqualTo(48));
      expect(
        tester.getSemantics(retry),
        matchesSemantics(
          label: page.l10n.commonTryAgain,
          isButton: true,
          hasEnabledState: true,
          isEnabled: true,
          isFocusable: true,
          hasFocusAction: true,
          hasTapAction: true,
        ),
      );

      await tester.tap(retry);
      await settleAsync(tester);

      expect(page.geolocator.oneShots, hasLength(2));
      expect(find.text(page.l10n.mapLocationErrorTitle), findsNothing);
      expect(find.text(page.l10n.mapGettingLocation), findsOneWidget);

      page.geolocator.oneShots.last.complete(
        platformFix(40.4, -3.7, DateTime.utc(2026)),
      );
      await settleAsync(tester);

      expect(find.text(page.l10n.mapGettingLocation), findsNothing);
      expect(find.text(page.l10n.mapLocationErrorTitle), findsNothing);
      expect(find.byType(UserLocationMarker), findsOneWidget);
      handle.dispose();
    });

    testWidgets('the banner stays on screen with its retry at twice the '
        'text size', (tester) async {
      tester.platformDispatcher.textScaleFactorTestValue = 2;
      addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
      final page = await pumpFailed(tester);

      expect(tester.takeException(), isNull);
      final retry = tester.getRect(
        find.widgetWithText(TextButton, page.l10n.commonTryAgain),
      );
      expect(retry.top, greaterThanOrEqualTo(0));
      expect(retry.bottom, lessThanOrEqualTo(800));
    });
  });

  group('when the location disclosure is declined', () {
    testWidgets('nothing claims to be locating before the user has agreed', (
      tester,
    ) async {
      final page = await pumpMapPage(tester, disclosed: false);
      await settleMarkers(tester);

      expect(find.byKey(WidgetKeys.locationDisclosureNotNow), findsOneWidget);
      expect(find.text(page.l10n.mapGettingLocation), findsNothing);
      expect(_status, findsNothing);
      // And nothing has been asked of the platform.
      expect(_asked(page), isEmpty);
    });

    testWidgets('the map stays open with a calm banner, the peer marker '
        'takes a tap, and retry offers the disclosure again', (tester) async {
      final handle = tester.ensureSemantics();
      final page = await pumpMapPage(
        tester,
        disclosed: false,
        peers: [peerAt(48.85, 2.35)],
        platform: TargetPlatform.iOS,
      );
      await settleMarkers(tester);
      await tester.tap(find.byKey(WidgetKeys.locationDisclosureNotNow));
      await settleMarkers(tester);

      expect(find.text(page.l10n.mapLocationOffTitle), findsOneWidget);
      expect(find.text(page.l10n.mapLocationOffMessage), findsOneWidget);
      expect(find.text(page.l10n.mapGettingLocation), findsNothing);
      final node = tester.getSemantics(_status);
      expect(
        node.label,
        '${page.l10n.mapLocationOffTitle}\n${page.l10n.mapLocationOffMessage}',
      );
      expect(node.flagsCollection.isLiveRegion, isTrue);
      expect(_asked(page), isEmpty);

      await _expectPeerMarkerTakesATap(tester, page);
      await _expectMapPans(tester, page);

      await tester.tap(
        find.widgetWithText(TextButton, page.l10n.commonTryAgain),
      );
      await settleMarkers(tester);
      expect(find.byKey(WidgetKeys.locationDisclosureAgree), findsOneWidget);
      handle.dispose();
    });
  });

  group('while location access is blocked', () {
    testWidgets('the page adds no surface of its own: the shell banner names '
        'the cause', (tester) async {
      final page = await pumpMapPage(tester, peers: [peerAt(48.85, 2.35)]);
      await settleMarkers(tester);
      page.geolocator.oneShots.single.completeError(TimeoutException('no fix'));
      await settleAsync(tester);
      expect(find.text(page.l10n.mapLocationErrorTitle), findsOneWidget);

      page.access.moveTo(LocationAccessStatus.serviceDisabled);
      await settleAsync(tester);

      expect(_status, findsNothing);
      expect(find.text(page.l10n.mapLocationErrorTitle), findsNothing);
      expect(find.text(page.l10n.mapGettingLocation), findsNothing);
      expect(_peerMarker, findsOneWidget);
    });

    testWidgets('a fix still in flight is not announced as locating', (
      tester,
    ) async {
      final page = await pumpMapPage(tester);
      await settleAsync(tester);
      expect(find.text(page.l10n.mapGettingLocation), findsOneWidget);

      page.access.moveTo(LocationAccessStatus.permissionDenied);
      await settleAsync(tester);

      expect(find.text(page.l10n.mapGettingLocation), findsNothing);
      expect(_status, findsNothing);
    });
  });
}
