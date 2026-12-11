/// Tests for the map page's response to a lost location access — in
/// particular the stale-position decision.
///
/// ## Pure statics plus a wiring guard
///
/// The surface and marker decisions are pure statics on [MapPage] — the
/// pattern `MapShell.shouldKeepPublishingWhilePaused` established here —
/// so every combination of their inputs is tested below without composing
/// the page state that reaches it, plus an AST guard proving the page
/// actually calls them. The composed page is pumped in
/// `map_page_widget_test.dart`, `map_page_seed_test.dart` and
/// `map_page_camera_test.dart`; on a device it is exercised by
/// `integration_test/b6_location_provider_toggle_test.dart`.
@TestOn('vm')
library;

import 'dart:io';

import 'package:analyzer/dart/analysis/utilities.dart';
import 'package:analyzer/dart/ast/ast.dart';
import 'package:analyzer/dart/ast/visitor.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:haven/src/pages/map/map_page.dart';
import 'package:haven/src/services/location_sharing_service.dart';

/// Counts `MapPage.<name>(...)` calls inside class [className].
int countStaticCalls(
  String source, {
  required String className,
  required String method,
}) {
  final unit = parseString(content: source, throwIfDiagnostics: false).unit;
  final visitor = _StaticCallVisitor(className: className, method: method);
  unit.accept(visitor);
  return visitor.count;
}

/// Whether class [className] reads [provider] through `ref.watch`.
bool watchesProvider(
  String source, {
  required String className,
  required String provider,
}) {
  final unit = parseString(content: source, throwIfDiagnostics: false).unit;
  final visitor = _WatchVisitor(className: className, provider: provider);
  unit.accept(visitor);
  return visitor.found;
}

class _StaticCallVisitor extends RecursiveAstVisitor<void> {
  _StaticCallVisitor({required this.className, required this.method});

  final String className;
  final String method;
  int count = 0;

  @override
  void visitMethodInvocation(MethodInvocation node) {
    final target = node.target;
    if (target is SimpleIdentifier &&
        target.name == className &&
        node.methodName.name == method) {
      count++;
    }
    super.visitMethodInvocation(node);
  }
}

class _WatchVisitor extends RecursiveAstVisitor<void> {
  _WatchVisitor({required this.className, required this.provider});

  final String className;
  final String provider;
  bool found = false;

  @override
  void visitMethodInvocation(MethodInvocation node) {
    if (node.methodName.name == 'watch') {
      final args = node.argumentList.arguments;
      if (args.isNotEmpty) {
        final first = args.first;
        if (first is SimpleIdentifier && first.name == provider) found = true;
        // `ref.watch(someProvider).isBlocked` parses the same way; the
        // property access is on the invocation, not inside it.
      }
    }
    super.visitMethodInvocation(node);
  }
}

void main() {
  // -------------------------------------------------------------------------
  // The stale-position decision
  // -------------------------------------------------------------------------

  group('MapPage.showOwnLocationMarker (the stale-position decision)', () {
    test('a live fix with access intact is drawn', () {
      expect(
        MapPage.showOwnLocationMarker(hasFix: true, accessBlocked: false),
        isTrue,
      );
    });

    test('a fix held from BEFORE the outage is NOT drawn', () {
      // The decision under review: the marker goes rather than being restyled.
      // Haven never persists an own-location, so a dot under a "location is
      // off" banner asserts the one thing that is no longer true — that this
      // is where the user is now.
      expect(
        MapPage.showOwnLocationMarker(hasFix: true, accessBlocked: true),
        isFalse,
      );
    });

    test('no fix draws nothing, blocked or not', () {
      expect(
        MapPage.showOwnLocationMarker(hasFix: false, accessBlocked: false),
        isFalse,
      );
      expect(
        MapPage.showOwnLocationMarker(hasFix: false, accessBlocked: true),
        isFalse,
      );
    });
  });

  // -------------------------------------------------------------------------
  // The own-fix status surfaces, which must not fight the access banner
  // -------------------------------------------------------------------------

  group('MapPage.showLocatingIndicator', () {
    test('shows while a consented fetch is genuinely in flight', () {
      expect(
        MapPage.showLocatingIndicator(
          acquiring: true,
          hasFix: false,
          accessBlocked: false,
        ),
        isTrue,
      );
    });

    test('never shows before a fetch has started', () {
      // `acquiring` is set only after the location disclosure is accepted, so
      // this is also "nothing claims to be locating before the user agreed".
      expect(
        MapPage.showLocatingIndicator(
          acquiring: false,
          hasFix: false,
          accessBlocked: false,
        ),
        isFalse,
      );
    });

    test('blocked access is NOT a locating state', () {
      // Without this, clearing the marker on an access loss would leave
      // "Getting location…" on the map for a fix nothing can deliver.
      expect(
        MapPage.showLocatingIndicator(
          acquiring: true,
          hasFix: false,
          accessBlocked: true,
        ),
        isFalse,
      );
    });

    test('a fix ends it, even with a second request still in flight', () {
      expect(
        MapPage.showLocatingIndicator(
          acquiring: true,
          hasFix: true,
          accessBlocked: false,
        ),
        isFalse,
      );
    });
  });

  group('MapPage.showLocationErrorBanner', () {
    test('shows for a plain error with no fix', () {
      // The declined disclosure and a transient GPS failure both surface —
      // as a banner beside the map, which is what replaced the full-screen
      // error state that hid the circle (`map_page_widget_test.dart` proves
      // the map stays usable under it).
      expect(
        MapPage.showLocationErrorBanner(
          hasFix: false,
          hasError: true,
          accessBlocked: false,
        ),
        isTrue,
      );
    });

    test('is suppressed while access is blocked', () {
      // The shell's banner names the cause AND the remedy. Two cards saying
      // the same thing is worse than one.
      expect(
        MapPage.showLocationErrorBanner(
          hasFix: false,
          hasError: true,
          accessBlocked: true,
        ),
        isFalse,
      );
    });

    test('never shows over a map that still has a fix', () {
      expect(
        MapPage.showLocationErrorBanner(
          hasFix: true,
          hasError: true,
          accessBlocked: false,
        ),
        isFalse,
      );
    });

    test('never shows without an error', () {
      expect(
        MapPage.showLocationErrorBanner(
          hasFix: false,
          hasError: false,
          accessBlocked: false,
        ),
        isFalse,
      );
    });
  });

  // -------------------------------------------------------------------------
  // The provisional own marker (the operating system's cached position)
  // -------------------------------------------------------------------------

  group('MapPage.showProvisionalOwnMarker', () {
    const window = MapPage.provisionalMarkerMaxAge;

    test('the draw window is the last-known window peers are held to', () {
      // One figure for "how old may a last-known position be and still be on
      // the map", not a second one invented for the user's own marker.
      expect(window, LocationSharingService.defaultCacheEvictionGrace);
    });

    test('a cached position inside the window is drawn', () {
      for (final age in [Duration.zero, const Duration(minutes: 7), window]) {
        expect(
          MapPage.showProvisionalOwnMarker(
            hasFix: false,
            seedAge: age,
            accessBlocked: false,
          ),
          isTrue,
          reason: 'age $age',
        );
      }
    });

    test('one past the window is not', () {
      for (final age in [
        window + const Duration(microseconds: 1),
        const Duration(days: 3),
      ]) {
        expect(
          MapPage.showProvisionalOwnMarker(
            hasFix: false,
            seedAge: age,
            accessBlocked: false,
          ),
          isFalse,
          reason: 'age $age',
        );
      }
    });

    test('a fresh fix always replaces it', () {
      expect(
        MapPage.showProvisionalOwnMarker(
          hasFix: true,
          seedAge: const Duration(minutes: 1),
          accessBlocked: false,
        ),
        isFalse,
      );
    });

    test('blocked access hides it like any own marker', () {
      expect(
        MapPage.showProvisionalOwnMarker(
          hasFix: false,
          seedAge: const Duration(minutes: 1),
          accessBlocked: true,
        ),
        isFalse,
      );
    });

    test('no cached position draws nothing', () {
      expect(
        MapPage.showProvisionalOwnMarker(
          hasFix: false,
          seedAge: null,
          accessBlocked: false,
        ),
        isFalse,
      );
    });
  });

  // -------------------------------------------------------------------------
  // The drawn point: what the Rust round trip used to do, without the bridge
  // -------------------------------------------------------------------------

  group('MapPage.displayPoint', () {
    test('a valid coordinate is drawn bit for bit', () {
      for (final (latitude, longitude) in [
        (37.7749295, -122.4194155),
        (-33.868819999999999, 151.20929000000001),
        (0.0, 0.0),
        (-0.0, -0.0),
        (90.0, 180.0),
        (-90.0, -180.0),
        (5e-324, -5e-324),
        (89.99999999999999, 179.99999999999997),
      ]) {
        final point = MapPage.displayPoint(
          latitude: latitude,
          longitude: longitude,
        );
        expect(
          identical(point.latitude, latitude),
          isTrue,
          reason: 'latitude $latitude came back as ${point.latitude}',
        );
        expect(
          identical(point.longitude, longitude),
          isTrue,
          reason: 'longitude $longitude came back as ${point.longitude}',
        );
      }
    });

    test('a component that is not on the globe becomes zero, on its own', () {
      // What `LocationMessage::new` did (haven-core `location/types.rs`):
      // each component is validated separately, and the other is kept.
      for (final bad in [
        double.nan,
        double.infinity,
        double.negativeInfinity,
        90.00000000000001,
        -90.00000000000001,
        1e9,
      ]) {
        final point = MapPage.displayPoint(latitude: bad, longitude: 12.5);
        expect(point.latitude, 0, reason: 'latitude $bad');
        expect(point.longitude, 12.5, reason: 'latitude $bad');
      }
      for (final bad in [
        double.nan,
        double.infinity,
        double.negativeInfinity,
        180.00000000000003,
        -180.00000000000003,
        1e9,
      ]) {
        final point = MapPage.displayPoint(latitude: 12.5, longitude: bad);
        expect(point.latitude, 12.5, reason: 'longitude $bad');
        expect(point.longitude, 0, reason: 'longitude $bad');
      }
    });
  });

  // -------------------------------------------------------------------------
  // Wiring: the decisions must be the ones the page actually makes
  // -------------------------------------------------------------------------

  group('detector self-tests', () {
    test('counts a static call on the named class', () {
      const source = '''
class _S {
  Widget build() {
    if (MapPage.showOwnLocationMarker(hasFix: true, accessBlocked: false)) {
      return const Marker();
    }
    return const SizedBox();
  }
}
''';
      expect(
        countStaticCalls(
          source,
          className: 'MapPage',
          method: 'showOwnLocationMarker',
        ),
        1,
      );
      expect(
        countStaticCalls(source, className: 'MapPage', method: 'somethingElse'),
        0,
      );
    });

    test('does not mistake a hand-rolled condition for the helper', () {
      const source = '''
class _S {
  Widget build() {
    if (_obfuscatedLocation != null) return const Marker();
    return const SizedBox();
  }
}
''';
      expect(
        countStaticCalls(
          source,
          className: 'MapPage',
          method: 'showOwnLocationMarker',
        ),
        0,
        reason: 'reverting to the old raw guard must be visible here',
      );
    });

    test('detects a watched provider', () {
      const good = '''
class _S {
  Widget build() {
    final blocked = ref.watch(locationAccessProvider).isBlocked;
    return Text('\$blocked');
  }
}
''';
      expect(
        watchesProvider(
          good,
          className: '_MapPageState',
          provider: 'locationAccessProvider',
        ),
        isTrue,
      );

      const bad = '''
class _S {
  Widget build() => const SizedBox();
}
''';
      expect(
        watchesProvider(
          bad,
          className: '_MapPageState',
          provider: 'locationAccessProvider',
        ),
        isFalse,
      );
    });
  });

  group('the real source', () {
    late String source;

    setUpAll(() {
      final file = File('lib/src/pages/map/map_page.dart');
      expect(
        file.existsSync(),
        isTrue,
        reason: 'map_page.dart moved — update this guard, do not delete it',
      );
      source = file.readAsStringSync();
    });

    test('the user marker is gated on showOwnLocationMarker', () {
      // Otherwise the pure decision above is tested and used nowhere.
      expect(
        countStaticCalls(
          source,
          className: 'MapPage',
          method: 'showOwnLocationMarker',
        ),
        greaterThanOrEqualTo(1),
      );
    });

    test('both own-fix surfaces are gated on their helpers', () {
      expect(
        countStaticCalls(
          source,
          className: 'MapPage',
          method: 'showLocatingIndicator',
        ),
        greaterThanOrEqualTo(1),
      );
      expect(
        countStaticCalls(
          source,
          className: 'MapPage',
          method: 'showLocationErrorBanner',
        ),
        greaterThanOrEqualTo(1),
      );
    });

    test('the provisional marker is gated on showProvisionalOwnMarker', () {
      expect(
        countStaticCalls(
          source,
          className: 'MapPage',
          method: 'showProvisionalOwnMarker',
        ),
        greaterThanOrEqualTo(1),
      );
    });

    test('every position the page draws goes through displayPoint', () {
      // The fresh fix and the cached position: two sites, and a third that
      // skipped the rule would be a way to draw a non-finite point.
      expect(
        countStaticCalls(source, className: 'MapPage', method: 'displayPoint'),
        2,
      );
    });

    test('the page does not reach for the Rust core to draw', () {
      // It used to await `HavenCore.newInstance()` behind a full-screen
      // "Initializing…" before building the map at all.
      expect(source, isNot(contains('HavenCore')));
    });

    test('the page watches the access state itself', () {
      // Keeps `locationAccessProvider` alive from the page as well as the
      // shell's banner, so detection does not depend on one widget staying
      // where it is.
      expect(
        watchesProvider(
          source,
          className: '_MapPageState',
          provider: 'locationAccessProvider',
        ),
        isTrue,
      );
    });
  });
}
