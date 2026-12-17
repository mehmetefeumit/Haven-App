/// A circle's stored positions reach the tile provider only while the app is
/// in front (Security Rule 10).
///
/// The last-selected circle is restored at launch (owner decision D1), so a
/// process the operating system started for a location event — no scene, the
/// lifecycle still the engine's `detached` seed — holds a selected circle and
/// its members' stored positions with nobody looking at it. Framing those
/// members moves the camera, and the camera is what asks for tiles; the
/// prefetch asks for the tiles around them outright. Neither may happen until
/// the app is in front, and both happen then without the user doing anything.
library;

import 'dart:ui' show AppLifecycleState, Size;

import 'package:flutter_test/flutter_test.dart';
import 'package:haven/src/constants/tile_prefetch_policy.dart';
import 'package:haven/src/constants/tiles.dart';
import 'package:haven/src/providers/location_sharing_provider.dart';
import 'package:haven/src/rust/frb_generated.dart';
import 'package:haven/src/services/tile_prefetch_service.dart';
import 'package:latlong2/latlong.dart';

import '../../mocks/mock_circle_service.dart';
import 'map_page_harness.dart';

const _peer = LatLng(48.85, 2.35);

/// Records each burst the page asks for.
class _RecordingPrefetch implements TilePrefetchService {
  final List<List<LatLng>> bursts = <List<LatLng>>[];

  @override
  Future<void> prefetch({
    required List<LatLng> points,
    required TileProviderConfig config,
    required int landingZoom,
    required bool retina,
  }) async => bursts.add(List<LatLng>.of(points));

  @override
  void cancel() {}
}

/// The bridge, for the one call the page makes after a burst: the cache
/// sweep.
class _EvictOnlyBridge implements RustLibApi {
  @override
  Future<BigInt> crateApiTileCacheEvict({
    required int maxBytes,
    required int idleAgeSecs,
    required int maxRetentionSecs,
  }) async => BigInt.zero;

  @override
  dynamic noSuchMethod(Invocation invocation) =>
      throw UnimplementedError('unexpected call: ${invocation.memberName}');
}

/// Mounts the page as an iOS location relaunch does: under the engine's
/// `detached` seed, drawing only the warm-up frame `runApp` draws without a
/// vsync, with a selection already restored and one stored peer position.
Future<(MapPageHarness, _RecordingPrefetch)> _pumpWithNobodyLooking(
  WidgetTester tester,
) async {
  addTearDown(
    () => tester.binding.handleAppLifecycleStateChanged(
      AppLifecycleState.resumed,
    ),
  );
  tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.detached);
  final prefetch = _RecordingPrefetch();
  final page = await pumpMapPage(
    tester,
    peers: [peerAt(_peer.latitude, _peer.longitude)],
    selectedCircle: TestCircleFactory.createCircle(),
    prefetch: prefetch,
  );
  tester.binding.scheduleWarmUpFrame();
  await settleAsync(tester);
  // Premise: that frame laid the map out, so the page could move the camera.
  expect(page.camera.nonRotatedSize, const Size(400, 800));
  return (page, prefetch);
}

void main() {
  setUpAll(() => RustLib.initMock(api: _EvictOnlyBridge()));

  testWidgets('mounted with nobody looking, the page neither frames the '
      "restored circle's members nor prefetches around them, however long "
      'the clock runs', (tester) async {
    final (page, prefetch) = await _pumpWithNobodyLooking(tester);

    await tester.pump(kPrefetchDebounce);
    await tester.pump(const Duration(hours: 1));
    await settleAsync(tester);

    expect(page.camera.center, const LatLng(0, 0));
    expect(page.camera.zoom, 3);
    expect(prefetch.bursts, isEmpty);

    // A scene that connects without becoming active reports `inactive` and
    // no `resumed`: still nobody in front.
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
    await settleAsync(tester);
    await tester.pump(const Duration(hours: 1));
    await settleAsync(tester);

    expect(page.camera.center, const LatLng(0, 0));
    expect(page.camera.zoom, 3);
    expect(prefetch.bursts, isEmpty);
  });

  testWidgets('when the app comes to the front, the members are framed and '
      'prefetched around once, without a tap', (tester) async {
    final (page, prefetch) = await _pumpWithNobodyLooking(tester);
    await tester.pump(const Duration(hours: 1));
    expect(prefetch.bursts, isEmpty);

    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
    await settleAsync(tester);

    expect(page.camera.visibleBounds.contains(_peer), isTrue);
    expect(page.camera.zoom, 15);
    expect(prefetch.bursts, isEmpty, reason: 'still inside the debounce');

    await tester.pump(kPrefetchDebounce);
    await settleAsync(tester);
    expect(prefetch.bursts, [
      [_peer],
    ]);

    await tester.pump(const Duration(hours: 1));
    await settleAsync(tester);
    expect(prefetch.bursts, hasLength(1));
  });

  testWidgets("the shell's own re-read of the positions at that resume does "
      'not make a second burst', (tester) async {
    final (page, prefetch) = await _pumpWithNobodyLooking(tester);

    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
    page.container.invalidate(memberLocationsProvider);
    await settleAsync(tester);
    await tester.pump(kPrefetchDebounce);
    await settleAsync(tester);
    // And again, once the burst has run.
    page.container.invalidate(memberLocationsProvider);
    await settleAsync(tester);
    await tester.pump(const Duration(hours: 1));
    await settleAsync(tester);

    expect(page.camera.visibleBounds.contains(_peer), isTrue);
    expect(prefetch.bursts, [
      [_peer],
    ]);
  });
}
