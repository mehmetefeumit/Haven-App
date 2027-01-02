/// Host tests for [StreamLossWatch], the verdict of the B3 lane's stream-loss
/// leg: over the production location service and access notifier, on a
/// controllable plugin, it reports a recovery only for a fix the map's stream
/// itself delivered after it had faulted.
library;

import 'dart:async';

import 'package:fake_async/fake_async.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:geolocator/geolocator.dart' as geo;
import 'package:haven/src/constants/location.dart';
import 'package:haven/src/providers/background_location_provider.dart';
import 'package:haven/src/providers/location_access_provider.dart';
import 'package:haven/src/providers/service_providers.dart';
import 'package:haven/src/services/background_location_manager.dart';
import 'package:haven/src/services/background_location_task.dart'
    show kStreamErrorRearmDelay;
import 'package:haven/src/services/geolocator_location_service.dart';
import 'package:shared_preferences/shared_preferences.dart';

import '../../integration_test/e2e/_lib/stream_loss_watch.dart';

geo.Position _fix(double latitude) => geo.Position(
  latitude: latitude,
  longitude: 0,
  timestamp: DateTime.now(),
  accuracy: 5,
  altitude: 0,
  altitudeAccuracy: 0,
  heading: 0,
  headingAccuracy: 0,
  speed: 0,
  speedAccuracy: 0,
);

/// Geolocator with location on and granted throughout, as it reads while the
/// process serving the provider dies. Each listen gets a stream of its own.
class _Plugin implements GeolocatorWrapper {
  final List<StreamController<geo.Position>> streams = [];
  double oneShotLatitude = 0;

  @override
  Stream<geo.Position> getPositionStream({
    required geo.LocationSettings locationSettings,
  }) {
    streams.add(StreamController<geo.Position>());
    return streams.last.stream;
  }

  @override
  Future<geo.Position> getCurrentPosition({
    required geo.LocationSettings locationSettings,
  }) async => _fix(oneShotLatitude);

  @override
  Future<geo.Position?> getLastKnownPosition() async => null;

  @override
  Future<bool> isLocationServiceEnabled() async => true;

  @override
  Future<geo.LocationPermission> checkPermission() async =>
      geo.LocationPermission.whileInUse;

  @override
  Future<geo.LocationPermission> requestPermission() async =>
      geo.LocationPermission.whileInUse;

  @override
  Future<geo.LocationAccuracyStatus> getLocationAccuracy() async =>
      geo.LocationAccuracyStatus.precise;
}

class _SharingOff extends BackgroundSharingNotifier {
  _SharingOff()
    : super(
        endBackgroundSends: () {},
        ensurePermissions: () async => const EnsurePermissionsGranted(),
        isAndroid: false,
        isIOS: false,
      );
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  late _Plugin plugin;
  late ProviderContainer container;
  late int losses;

  // Riverpod runs a scheduled rebuild on a zero timer, not on a microtask.
  void settle(FakeAsync async) => async.elapse(Duration.zero);

  void onFakeClock(
    String description,
    void Function(FakeAsync async, StreamLossWatch watch) body,
  ) => test(
    description,
    () => fakeAsync((async) {
      SharedPreferences.setMockInitialValues(<String, Object>{
        kLocationDisclosureAcceptedKey: true,
      });
      plugin = _Plugin();
      container = ProviderContainer(
        overrides: [
          locationServiceProvider.overrideWithValue(
            GeolocatorLocationService(geolocator: plugin, isIOS: false),
          ),
          backgroundSharingProvider.overrideWith((ref) => _SharingOff()),
        ],
        // The map's own listener: what re-arms a faulted stream.
      )..listen(locationAccessProvider, (_, _) {});
      // The stream as the app has held it so far, with a fix delivered.
      plugin.streams.single.add(_fix(1));
      settle(async);

      losses = 0;
      final watch = StreamLossWatch(container, onLost: () => losses++);
      settle(async);
      body(async, watch);

      watch.close();
      container.dispose();
      settle(async);
    }),
  );

  void lose() => plugin.streams.last.addError(
    const geo.LocationServiceDisabledException(),
  );

  onFakeClock('only a fix of a registration made now makes the stream live', (
    async,
    watch,
  ) {
    expect(plugin.streams, hasLength(2), reason: 'it re-subscribes');
    expect(watch.live, isFalse, reason: 'the fix it held was carried over');

    plugin.streams.last.add(_fix(1));
    settle(async);
    expect(watch.live, isTrue);

    plugin.streams.last.add(_fix(2));
    settle(async);
    expect(watch.lost, isFalse);
    expect(watch.fixAfterLoss, isNull, reason: 'nothing was lost yet');
  });

  onFakeClock('the app re-arming the stream after a loss is the recovery', (
    async,
    watch,
  ) {
    plugin.streams.last.add(_fix(1));
    settle(async);
    lose();
    settle(async);
    expect(watch.lost, isTrue);
    expect(losses, 1);

    async.elapse(kStreamErrorRearmDelay);
    expect(plugin.streams, hasLength(3), reason: 'the app re-subscribed');
    expect(
      watch.fixAfterLoss,
      isNull,
      reason: 'a re-subscribe carries the old fault, and delivers nothing',
    );

    plugin.streams.last.add(_fix(2));
    settle(async);
    expect(watch.fixAfterLoss?.latitude, 2);
    expect(losses, 1);
  });

  onFakeClock('a fault before the stream was live is not the loss', (
    async,
    watch,
  ) {
    lose();
    settle(async);
    expect(watch.lost, isFalse);
    expect(losses, 0);
  });

  onFakeClock('a one-shot after the loss is not a recovery', (async, watch) {
    plugin.streams.last.add(_fix(1));
    settle(async);
    lose();
    settle(async);

    plugin.oneShotLatitude = 2;
    double? served;
    unawaited(
      container
          .read(locationServiceProvider)
          .getCurrentLocationFresh()
          .then((position) => served = position.latitude),
    );
    async.elapse(kStreamErrorRearmDelay * 4);

    expect(served, 2, reason: 'anti-vacuity: the one-shot was served');
    expect(watch.fixAfterLoss, isNull);
  });
}
