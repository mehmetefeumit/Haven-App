/// Who owns the map camera.
///
/// The page moves it on its own for three things — the cached position, the
/// first fresh fix and the selected circle's stored positions — and only
/// while the camera is exactly where the page last put it. Anything the user
/// did to it since (a drag, a zoom button, a tap-to-focus glide) wins: it is
/// never moved from under them and never cancelled.
library;

import 'dart:async';

import 'package:clock/clock.dart';
import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:haven/src/providers/map_controller_provider.dart';
import 'package:haven/src/utils/map_focus.dart';
import 'package:haven/src/widgets/widgets.dart';
import 'package:latlong2/latlong.dart';

import 'map_page_harness.dart';

const _cachedAt = LatLng(40.4, -3.7);
const _fixAt = LatLng(41.5, -4.5);

/// A platform whose cached position is held back until the test releases it.
ScriptedGeolocator _withHeldCache() => ScriptedGeolocator()
  ..lastKnown = platformFix(
    _cachedAt.latitude,
    _cachedAt.longitude,
    clock.now().subtract(const Duration(minutes: 2)),
  )
  ..lastKnownGate = Completer<void>();

void _deliverPeers(MapPageHarness page) =>
    page.container.read(peersProvider.notifier).state = [
      peerAt(10, 10),
      peerAt(
        12,
        12,
        pubkey:
            'c1c2c3c4c5c6c7c8c9c0c1c2c3c4c5c6c7c8c9c0c1c2c3c4c5c6c7c8c9c0c1c2',
        displayName: 'Kim',
      ),
    ];

void _deliverFix(MapPageHarness page) => page.geolocator.oneShots.last.complete(
  platformFix(_fixAt.latitude, _fixAt.longitude, clock.now()),
);

void main() {
  group('an untouched camera follows what the page learns', () {
    testWidgets('stored peer positions are framed when nothing is known '
        'about the user', (tester) async {
      final page = await pumpMapPage(
        tester,
        peers: [
          peerAt(48.85, 2.35),
          peerAt(
            45.76,
            4.84,
            pubkey:
                'c1c2c3c4c5c6c7c8c9c0c1c2c3c4c5c6c7c8c9c0c1c2c3c4c5c6c7c8c9c0'
                'c1c2',
          ),
        ],
      );
      await settleAsync(tester);

      final bounds = page.camera.visibleBounds;
      expect(bounds.contains(const LatLng(48.85, 2.35)), isTrue);
      expect(bounds.contains(const LatLng(45.76, 4.84)), isTrue);
      // Framed, not merely somewhere inside a view of the whole world.
      expect(page.camera.zoom, greaterThan(5));
    });

    testWidgets('one stored peer is framed no closer than the launch zoom', (
      tester,
    ) async {
      final page = await pumpMapPage(tester, peers: [peerAt(48.85, 2.35)]);
      await settleAsync(tester);

      expect(page.camera.zoom, 15);
      expect(
        page.camera.visibleBounds.contains(const LatLng(48.85, 2.35)),
        isTrue,
      );
    });

    testWidgets('the cached position outranks the peers, and the fresh fix '
        'outranks both', (tester) async {
      final geolocator = _withHeldCache();
      final page = await pumpMapPage(
        tester,
        geolocator: geolocator,
        peers: [peerAt(48.85, 2.35)],
      );
      await settleAsync(tester);
      expect(
        page.camera.visibleBounds.contains(const LatLng(48.85, 2.35)),
        isTrue,
      );

      geolocator.lastKnownGate!.complete();
      await settleAsync(tester);
      expect(page.camera.center, _cachedAt);

      _deliverFix(page);
      await settleAsync(tester);
      expect(page.camera.center, _fixAt);
      expect(page.camera.zoom, 15);
    });

    testWidgets('peers that arrive after the fix do not take the camera off '
        'the user', (tester) async {
      final page = await pumpMapPage(tester);
      await settleAsync(tester);
      _deliverFix(page);
      await settleAsync(tester);

      _deliverPeers(page);
      await settleAsync(tester);

      expect(page.camera.center, _fixAt);
    });
  });

  group('a camera the user has taken is left alone', () {
    testWidgets('a drag in flight is not moved or cancelled by the cached '
        'position, the peer fit or the fresh fix', (tester) async {
      final geolocator = _withHeldCache();
      final page = await pumpMapPage(tester, geolocator: geolocator);
      await settleAsync(tester);

      final finger = await tester.startGesture(const Offset(200, 300));
      await finger.moveBy(const Offset(40, 0));
      await tester.pump();
      await finger.moveBy(const Offset(40, 0));
      await tester.pump();
      final held = page.camera.center;
      expect(held, isNot(const LatLng(0, 0)));
      final heldZoom = page.camera.zoom;

      geolocator.lastKnownGate!.complete();
      await settleAsync(tester);
      expect(page.camera.center, held);

      _deliverPeers(page);
      await settleAsync(tester);
      expect(page.camera.center, held);

      _deliverFix(page);
      await settleAsync(tester);
      expect(page.camera.center, held);
      expect(page.camera.zoom, heldZoom);
      // The fix was not lost — it is drawn; it just did not take the camera.
      expect(find.byType(UserLocationMarker), findsOneWidget);

      // The finger still has the map.
      await finger.moveBy(const Offset(40, 0));
      await tester.pump();
      final further = page.camera.center;
      expect(further.longitude, lessThan(held.longitude));
      expect(page.camera.zoom, heldZoom);
      await finger.up();
      await tester.pump(const Duration(seconds: 2));
      await tester.pump();
    });

    testWidgets('a tap-to-focus glide in flight reaches its target through '
        'the cached position, the peer fit and the fresh fix', (tester) async {
      const glideTo = LatLng(48.852, 2.353);
      final geolocator = _withHeldCache();
      final page = await pumpMapPage(
        tester,
        geolocator: geolocator,
        // One stored peer, so the page itself has put the camera somewhere a
        // glide can start from.
        peers: [peerAt(48.85, 2.35)],
        overlay: Consumer(
          builder: (context, ref, _) => Align(
            alignment: Alignment.topLeft,
            child: TextButton(
              onPressed: () => focusMapOnPoint(
                ref: ref,
                context: context,
                target: glideTo,
                announcementName: 'Sam',
              ),
              child: const Text('focus'),
            ),
          ),
        ),
      );
      await settleAsync(tester);
      final start = page.camera.center;
      expect(page.camera.zoom, 15);

      await tester.tap(find.text('focus'));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 100));
      final midway = page.camera.center;
      expect(midway, isNot(start));
      expect(midway, isNot(glideTo));

      geolocator.lastKnownGate!.complete();
      await settleAsync(tester);
      _deliverPeers(page);
      await settleAsync(tester);
      _deliverFix(page);
      await settleAsync(tester);
      // The fix was not lost — the rest of the app has it; it just did not
      // take the camera. (Its marker is far outside this view.)
      expect(page.container.read(obfuscatedLocationProvider), _fixAt);

      await tester.pump(const Duration(milliseconds: 500));
      await tester.pump();

      expect(page.camera.center, glideTo);
      expect(page.camera.zoom, 15);
    });

    testWidgets('a zoom button is a camera move of the user: the fresh fix '
        'does not undo it', (tester) async {
      final page = await pumpMapPage(tester, peers: [peerAt(48.85, 2.35)]);
      await settleAsync(tester);
      final framed = page.camera.center;

      await tester.tap(find.byTooltip(page.l10n.mapControlsZoomOut));
      await tester.pump();
      expect(page.camera.zoom, 14);

      _deliverFix(page);
      await settleAsync(tester);

      expect(page.camera.center, framed);
      expect(page.camera.zoom, 14);
    });

    testWidgets('recentre before any fix asks for one, and that fix then '
        'centres the map', (tester) async {
      final page = await pumpMapPage(tester);
      await settleAsync(tester);
      await tester.dragFrom(const Offset(200, 300), const Offset(80, 0));
      await tester.pump(const Duration(seconds: 2));
      await tester.pump();
      final dragged = page.camera.center;

      await tester.tap(find.byTooltip(page.l10n.mapControlsRecenter));
      await settleAsync(tester);
      expect(page.camera.center, dragged);
      expect(page.geolocator.oneShots, hasLength(2));

      _deliverFix(page);
      await settleAsync(tester);

      expect(page.camera.center, _fixAt);
      expect(page.camera.zoom, 15);
    });

    testWidgets('recentre before any fix does not hold the camera against a '
        'later drag', (tester) async {
      final page = await pumpMapPage(tester);
      await settleAsync(tester);

      await tester.tap(find.byTooltip(page.l10n.mapControlsRecenter));
      await settleAsync(tester);
      await tester.dragFrom(const Offset(200, 300), const Offset(80, 0));
      await tester.pump(const Duration(seconds: 2));
      await tester.pump();
      final dragged = page.camera.center;

      _deliverFix(page);
      await settleAsync(tester);

      expect(page.camera.center, dragged);
    });

    testWidgets('recentre with a fix goes home: '
        'it clears zoom and rotation', (tester) async {
      final page = await pumpMapPage(tester);
      await settleAsync(tester);
      _deliverFix(page);
      await settleAsync(tester);
      await tester.tap(find.byTooltip(page.l10n.mapControlsZoomIn));
      await tester.pump();
      expect(page.camera.zoom, 16);

      await tester.tap(find.byTooltip(page.l10n.mapControlsRecenter));
      await settleAsync(tester);

      expect(page.camera.center, _fixAt);
      expect(page.camera.zoom, 15);
      expect(page.camera.rotation, 0);
    });
  });
}
