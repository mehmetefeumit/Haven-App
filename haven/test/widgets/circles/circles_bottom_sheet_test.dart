/// Tests for CirclesBottomSheet widget.
///
/// Verifies that:
/// - Sheet displays circle selector dropdown
/// - Empty state is shown when no circles
/// - Members are displayed when circle is selected
/// - Dim overlay appears when dropdown is open
/// - Expansion callback is triggered correctly
library;

import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_map/flutter_map.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:haven/l10n/app_localizations.dart';
import 'package:haven/src/providers/circles_provider.dart';
import 'package:haven/src/providers/identity_provider.dart';
import 'package:haven/src/providers/location_sharing_provider.dart';
import 'package:haven/src/providers/map_controller_provider.dart';
import 'package:haven/src/providers/service_providers.dart';
import 'package:haven/src/services/circle_service.dart';
import 'package:haven/src/services/identity_service.dart';
import 'package:haven/src/services/location_sharing_service.dart';
import 'package:haven/src/test_keys.dart';
import 'package:haven/src/widgets/circles/circle_member_tile.dart';
import 'package:haven/src/widgets/circles/circles_bottom_sheet.dart';
import 'package:latlong2/latlong.dart' hide Circle;

import '../../mocks/mock_circle_service.dart';
import 'package:lucide_icons_flutter/lucide_icons.dart';

/// A circle service whose user chose to have no circle selected. With nothing
/// ever chosen, a lone circle would be selected at launch (owner decision D1).
MockCircleService _noneChosen(List<Circle> circles) =>
    MockCircleService(circles: circles)
      ..storedSelection = const NoCircleChosen();

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  group('CirclesBottomSheet', () {
    testWidgets('renders without errors', (tester) async {
      final mockService = MockCircleService();

      await tester.pumpWidget(
        ProviderScope(
          overrides: [circleServiceProvider.overrideWithValue(mockService)],
          child: MaterialApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: Scaffold(
              body: Stack(
                children: [CirclesBottomSheet(onExpansionChanged: (_) {})],
              ),
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();

      expect(find.byType(DraggableScrollableSheet), findsOneWidget);
    });

    testWidgets('shows empty state when no circles exist', (tester) async {
      final mockService = MockCircleService(circles: []);
      final sheetController = DraggableScrollableController();
      addTearDown(sheetController.dispose);

      await tester.pumpWidget(
        ProviderScope(
          overrides: [circleServiceProvider.overrideWithValue(mockService)],
          child: MaterialApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: Scaffold(
              body: Stack(
                children: [
                  CirclesBottomSheet(
                    onExpansionChanged: (_) {},
                    controller: sheetController,
                  ),
                ],
              ),
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();

      // The collapsed peek holds only the handle and the selector; the
      // content below needs the sheet open.
      sheetController.jumpTo(0.5);
      await tester.pumpAndSettle();

      expect(find.text('No Circles Yet'), findsOneWidget);
      expect(find.text('Create Circle'), findsOneWidget);
    });

    testWidgets('shows circle selector when circles exist', (tester) async {
      final testCircles = [
        TestCircleFactory.createCircle(displayName: 'Family'),
      ];
      final mockService = _noneChosen(testCircles);

      await tester.pumpWidget(
        ProviderScope(
          overrides: [circleServiceProvider.overrideWithValue(mockService)],
          child: MaterialApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: Scaffold(
              body: Stack(
                children: [CirclesBottomSheet(onExpansionChanged: (_) {})],
              ),
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();

      // No circle selected — should show placeholder text
      expect(find.text('Select a circle'), findsOneWidget);
    });

    testWidgets('shows hint when circles exist but none selected', (
      tester,
    ) async {
      final testCircles = [
        TestCircleFactory.createCircle(displayName: 'Family'),
      ];
      final mockService = _noneChosen(testCircles);
      final sheetController = DraggableScrollableController();
      addTearDown(sheetController.dispose);

      await tester.pumpWidget(
        ProviderScope(
          overrides: [circleServiceProvider.overrideWithValue(mockService)],
          child: MaterialApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: Scaffold(
              body: Stack(
                children: [
                  CirclesBottomSheet(
                    onExpansionChanged: (_) {},
                    controller: sheetController,
                  ),
                ],
              ),
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();

      // The collapsed peek holds only the handle and the selector; the
      // content below needs the sheet open.
      sheetController.jumpTo(0.5);
      await tester.pumpAndSettle();

      expect(find.text('Select a circle to view members'), findsOneWidget);
    });

    testWidgets('shows circle header when circle is selected', (tester) async {
      final testMembers = [
        TestCircleFactory.createMember(
          pubkey:
              'abc123def456abc123def456abc123def456abc123def456abc123def456abcd',
          displayName: 'Alice',
          isAdmin: true,
        ),
        TestCircleFactory.createMember(
          pubkey:
              'def456abc123def456abc123def456abc123def456abc123def456abc123defg',
          displayName: 'Bob',
        ),
      ];
      final testCircle = TestCircleFactory.createCircle(
        displayName: 'Family',
        members: testMembers,
      );
      final mockService = MockCircleService(circles: [testCircle]);
      final sheetController = DraggableScrollableController();

      await tester.pumpWidget(
        ProviderScope(
          overrides: [
            circleServiceProvider.overrideWithValue(mockService),
            selectedCircleProvider.overrideWith((ref) => testCircle),
          ],
          child: MaterialApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: Scaffold(
              body: Stack(
                children: [
                  CirclesBottomSheet(
                    onExpansionChanged: (_) {},
                    controller: sheetController,
                  ),
                ],
              ),
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();

      // Expand the sheet so header content is visible
      sheetController.jumpTo(0.5);
      await tester.pumpAndSettle();

      // Circle name appears only in the dropdown trigger (not duplicated in header)
      expect(find.text('Family'), findsOneWidget);

      // Should show member count in header
      expect(find.text('2 members'), findsOneWidget);
    });

    testWidgets('shows dim overlay when dropdown is open', (tester) async {
      final testCircles = [
        TestCircleFactory.createCircle(displayName: 'Family'),
      ];
      final mockService = _noneChosen(testCircles);
      final sheetController = DraggableScrollableController();
      addTearDown(sheetController.dispose);

      await tester.pumpWidget(
        ProviderScope(
          overrides: [
            circleServiceProvider.overrideWithValue(mockService),
            circleDropdownOpenProvider.overrideWith((ref) => true),
          ],
          child: MaterialApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: Scaffold(
              body: Stack(
                children: [
                  CirclesBottomSheet(
                    onExpansionChanged: (_) {},
                    controller: sheetController,
                  ),
                ],
              ),
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();

      // Expand the sheet so SliverFillRemaining has room to lay out
      // its child — at the 0.12 collapsed default the remaining
      // viewport is too small to render the hint.
      sheetController.jumpTo(0.5);
      await tester.pumpAndSettle();

      // Dim scrim is layered over the content (ColoredBox with
      // semi-transparent black inside the _DimmableBox stack).
      expect(find.byType(ColoredBox), findsWidgets);

      // The "select to view members" hint stays mounted underneath the
      // scrim — preserves its widget identity across dropdown toggles
      // and avoids the abrupt pop-out that the previous if/else swap
      // produced. Visually it's covered by the scrim's 0.18 alpha
      // overlay; structurally it's still in the tree.
      expect(find.text('Select a circle to view members'), findsOneWidget);
    });

    testWidgets('tapping the dim scrim closes the dropdown', (tester) async {
      final testCircles = [
        TestCircleFactory.createCircle(displayName: 'Family'),
      ];
      final mockService = MockCircleService(circles: testCircles);
      final sheetController = DraggableScrollableController();
      addTearDown(sheetController.dispose);

      late WidgetRef testRef;
      await tester.pumpWidget(
        ProviderScope(
          overrides: [
            circleServiceProvider.overrideWithValue(mockService),
            circleDropdownOpenProvider.overrideWith((ref) => true),
          ],
          child: MaterialApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: Scaffold(
              body: Stack(
                children: [
                  Consumer(
                    builder: (context, ref, _) {
                      testRef = ref;
                      return CirclesBottomSheet(
                        onExpansionChanged: (_) {},
                        controller: sheetController,
                      );
                    },
                  ),
                ],
              ),
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();
      sheetController.jumpTo(0.5);
      await tester.pumpAndSettle();

      expect(testRef.read(circleDropdownOpenProvider), isTrue);

      // Tap somewhere on the dimmed area — anywhere in the lower half
      // of the sheet hits the scrim layer inside _DimmableBox.
      final size = tester.getSize(find.byType(CirclesBottomSheet));
      await tester.tapAt(Offset(size.width / 2, size.height * 0.7));
      await tester.pumpAndSettle();

      expect(testRef.read(circleDropdownOpenProvider), isFalse);
    });

    group('a list that cannot be read', () {
      // "No Circles Yet" is an answer. The sheet gives it only for a list
      // that was read and is empty.
      Future<ProviderContainer> pumpSheet(
        WidgetTester tester,
        MockCircleService service,
      ) async {
        final container = ProviderContainer(
          overrides: [
            circleServiceProvider.overrideWithValue(service),
            identityServiceProvider.overrideWithValue(_StoredIdentity()),
          ],
        );
        addTearDown(container.dispose);
        final sheetController = DraggableScrollableController();
        addTearDown(sheetController.dispose);
        await tester.pumpWidget(
          UncontrolledProviderScope(
            container: container,
            child: MaterialApp(
              localizationsDelegates: AppLocalizations.localizationsDelegates,
              supportedLocales: AppLocalizations.supportedLocales,
              home: Scaffold(
                body: Stack(
                  children: [
                    CirclesBottomSheet(
                      onExpansionChanged: (_) {},
                      controller: sheetController,
                    ),
                  ],
                ),
              ),
            ),
          ),
        );
        await tester.pumpAndSettle();
        // The collapsed peek holds only the handle and the selector; the
        // content below needs the sheet open.
        sheetController.jumpTo(0.5);
        await tester.pumpAndSettle();
        return container;
      }

      testWidgets('a first read that fails says so, in fixed copy', (
        tester,
      ) async {
        await pumpSheet(
          tester,
          MockCircleService(
            shouldThrowOnGetCircles: true,
            errorMessage: 'Storage error',
          ),
        );

        expect(find.text('Could not load circles'), findsOneWidget);
        expect(
          find.text('No Circles Yet'),
          findsNothing,
          reason: 'a list that could not be read was answered "no circles"',
        );
        expect(find.textContaining('Storage error'), findsNothing);
      });

      testWidgets('a re-read that fails keeps the circle and its members', (
        tester,
      ) async {
        final family = TestCircleFactory.createCircle(
          displayName: 'Family',
          members: [TestCircleFactory.createMember(displayName: 'Alice')],
        );
        final service = MockCircleService(circles: [family]);
        final container = await pumpSheet(tester, service);
        container.read(selectedCircleIdProvider.notifier).state =
            family.mlsGroupId;
        await tester.pumpAndSettle();
        expect(find.byType(CircleMemberTile), findsOneWidget);

        service.shouldThrowOnGetCircles = true;
        container.invalidate(circlesProvider);
        await tester.pumpAndSettle();

        expect(container.read(circlesProvider).hasError, isTrue);
        expect(
          find.byType(CircleMemberTile),
          findsOneWidget,
          reason: 'the selected circle left the sheet on a failed re-read',
        );
        expect(find.text('No Circles Yet'), findsNothing);
        expect(find.text('Could not load circles'), findsNothing);
      });

      testWidgets('a re-read in flight keeps the circle and its members', (
        tester,
      ) async {
        final family = TestCircleFactory.createCircle(
          displayName: 'Family',
          members: [TestCircleFactory.createMember(displayName: 'Alice')],
        );
        final service = MockCircleService(circles: [family]);
        final container = await pumpSheet(tester, service);
        container.read(selectedCircleIdProvider.notifier).state =
            family.mlsGroupId;
        await tester.pumpAndSettle();

        final gate = Completer<void>();
        service.getVisibleCirclesGate = gate.future;
        container.invalidate(circlesProvider);
        await tester.pump();

        expect(container.read(circlesProvider).isLoading, isTrue);
        expect(find.byType(CircleMemberTile), findsOneWidget);
        expect(find.text('No Circles Yet'), findsNothing);

        gate.complete();
        await tester.pumpAndSettle();
      });
    });
  });

  // ---------------------------------------------------------------------------
  // Tap-to-focus flow: tapping a circle member with a known last-known
  // location must move the shared MapController to that position and fire
  // [CirclesBottomSheet.onMemberFocused] so the parent shell can collapse
  // the sheet. Members without a cached location must be inert.
  // ---------------------------------------------------------------------------

  group('CirclesBottomSheet — tap-to-focus', () {
    const selfPubkey =
        'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa';
    const bobPubkey =
        'bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb';
    const carolPubkey =
        'cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc';

    MemberLocation makeLoc({
      required String pubkey,
      required double latitude,
      required double longitude,
    }) {
      return MemberLocation(
        pubkey: pubkey,
        latitude: latitude,
        longitude: longitude,
        geohash: '9q8',
        timestamp: DateTime.now(),
        expiresAt: DateTime.now().add(const Duration(hours: 23)),
        receivedAt: null,
      );
    }

    Identity buildIdentity() => Identity(
      pubkeyHex: selfPubkey,
      npub: 'npub1self',
      createdAt: DateTime(2025),
    );

    // Set up platform-channel capture for haptic feedback so the tap path
    // doesn't log a "no implementation" warning in tests. We don't assert
    // on the haptic call itself — it's a UX sprinkle, not a contract.
    setUp(() {
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
          .setMockMethodCallHandler(
            SystemChannels.platform,
            (call) async => null,
          );
    });

    tearDown(() {
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
          .setMockMethodCallHandler(SystemChannels.platform, null);
    });

    Future<_FakeMapController> pumpSheetWith(
      WidgetTester tester, {
      required Circle circle,
      required List<MemberLocation> locations,
      LatLng? selfLatLng,
      Identity? identity,
      VoidCallback? onMemberFocused,
    }) async {
      final mockService = MockCircleService(circles: [circle]);
      final sheetController = DraggableScrollableController();
      final fakeController = _FakeMapController();
      addTearDown(sheetController.dispose);

      await tester.pumpWidget(
        ProviderScope(
          overrides: [
            circleServiceProvider.overrideWithValue(mockService),
            selectedCircleProvider.overrideWith((ref) => circle),
            memberLocationsProvider.overrideWith((_) async => locations),
            obfuscatedLocationProvider.overrideWith((_) => selfLatLng),
            identityProvider.overrideWith((_) async => identity),
            displayNameProvider.overrideWith((_) async => null),
            mapControllerProvider.overrideWithValue(fakeController),
          ],
          child: MaterialApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: Scaffold(
              body: Stack(
                children: [
                  CirclesBottomSheet(
                    onExpansionChanged: (_) {},
                    controller: sheetController,
                    onMemberFocused: onMemberFocused,
                  ),
                ],
              ),
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();

      // Expand the sheet to 0.85 so member tiles are laid out and tappable.
      sheetController.jumpTo(0.85);
      await tester.pumpAndSettle();

      return fakeController;
    }

    testWidgets('tapping a member with a known location moves the shared map '
        'controller to their coordinates', (tester) async {
      final bob = TestCircleFactory.createMember(
        pubkey: bobPubkey,
        displayName: 'Bob',
      );
      final circle = TestCircleFactory.createCircle(members: [bob]);
      final fake = await pumpSheetWith(
        tester,
        circle: circle,
        locations: [
          makeLoc(pubkey: bobPubkey, latitude: 37.42, longitude: -122.08),
        ],
        identity: buildIdentity(),
      );

      await tester.tap(find.byType(CircleMemberTile).first);
      await tester.pumpAndSettle();

      expect(fake.moveCalls, hasLength(1));
      final call = fake.moveCalls.single;
      expect(call.center.latitude, closeTo(37.42, 1e-9));
      expect(call.center.longitude, closeTo(-122.08, 1e-9));
    });

    testWidgets(
      'zoom floor of 14 applies when current zoom is below the threshold',
      (tester) async {
        final bob = TestCircleFactory.createMember(
          pubkey: bobPubkey,
          displayName: 'Bob',
        );
        final circle = TestCircleFactory.createCircle(members: [bob]);
        final fake = await pumpSheetWith(
          tester,
          circle: circle,
          locations: [
            makeLoc(pubkey: bobPubkey, latitude: 37.42, longitude: -122.08),
          ],
          identity: buildIdentity(),
        );
        fake.fakeCamera = fake.fakeCamera.withPosition(zoom: 10);
        // sanity — confirm our fake zoom is actually below the floor
        expect(fake.fakeCamera.zoom, lessThan(14));

        await tester.tap(find.byType(CircleMemberTile).first);
        await tester.pumpAndSettle();

        expect(fake.moveCalls.single.zoom, 14.0);
      },
    );

    testWidgets('existing zoom is preserved when already above the floor', (
      tester,
    ) async {
      final bob = TestCircleFactory.createMember(
        pubkey: bobPubkey,
        displayName: 'Bob',
      );
      final circle = TestCircleFactory.createCircle(members: [bob]);
      final fake = await pumpSheetWith(
        tester,
        circle: circle,
        locations: [
          makeLoc(pubkey: bobPubkey, latitude: 37.42, longitude: -122.08),
        ],
        identity: buildIdentity(),
      );
      fake.fakeCamera = fake.fakeCamera.withPosition(zoom: 17);

      await tester.tap(find.byType(CircleMemberTile).first);
      await tester.pumpAndSettle();

      expect(fake.moveCalls.single.zoom, 17.0);
    });

    testWidgets('tapping self uses obfuscatedLocationProvider', (tester) async {
      final self = TestCircleFactory.createMember(pubkey: selfPubkey);
      final circle = TestCircleFactory.createCircle(members: [self]);
      const selfLatLng = LatLng(51.5074, -0.1278);
      final fake = await pumpSheetWith(
        tester,
        circle: circle,
        // memberLocations never contains self (filtered upstream), but the
        // tile must still be tappable because the self path reads
        // obfuscatedLocationProvider.
        locations: const [],
        selfLatLng: selfLatLng,
        identity: buildIdentity(),
      );

      await tester.tap(find.byType(CircleMemberTile).first);
      await tester.pumpAndSettle();

      expect(fake.moveCalls, hasLength(1));
      expect(fake.moveCalls.single.center.latitude, closeTo(51.5074, 1e-9));
      expect(fake.moveCalls.single.center.longitude, closeTo(-0.1278, 1e-9));
    });

    testWidgets('tapping a member without a cached location is a no-op', (
      tester,
    ) async {
      final bob = TestCircleFactory.createMember(
        pubkey: bobPubkey,
        displayName: 'Bob',
      );
      final circle = TestCircleFactory.createCircle(members: [bob]);
      var collapseCount = 0;
      final fake = await pumpSheetWith(
        tester,
        circle: circle,
        locations: const [],
        identity: buildIdentity(),
        onMemberFocused: () => collapseCount++,
      );

      // The tile is still in the tree and still responds to hit-tests, but
      // the disabled ListTile must not invoke onTap.
      await tester.tap(find.byType(CircleMemberTile).first);
      await tester.pumpAndSettle();

      expect(fake.moveCalls, isEmpty);
      expect(collapseCount, 0);
      expect(find.text('No recent location'), findsOneWidget);
    });

    testWidgets('tapping self without an obfuscated fix yet is a no-op', (
      tester,
    ) async {
      final self = TestCircleFactory.createMember(pubkey: selfPubkey);
      final circle = TestCircleFactory.createCircle(members: [self]);
      final fake = await pumpSheetWith(
        tester,
        circle: circle,
        locations: const [],
        identity: buildIdentity(),
      );

      await tester.tap(find.byType(CircleMemberTile).first);
      await tester.pumpAndSettle();

      expect(fake.moveCalls, isEmpty);
    });

    testWidgets('onMemberFocused fires after a successful tap-to-focus', (
      tester,
    ) async {
      final bob = TestCircleFactory.createMember(
        pubkey: bobPubkey,
        displayName: 'Bob',
      );
      final circle = TestCircleFactory.createCircle(members: [bob]);
      var collapseCount = 0;
      await pumpSheetWith(
        tester,
        circle: circle,
        locations: [
          makeLoc(pubkey: bobPubkey, latitude: 37.42, longitude: -122.08),
        ],
        identity: buildIdentity(),
        onMemberFocused: () => collapseCount++,
      );

      await tester.tap(find.byType(CircleMemberTile).first);
      await tester.pumpAndSettle();

      expect(collapseCount, 1);
    });

    testWidgets(
      'no per-member locator icon is rendered (removed); members without a '
      'location still show the no-location hint',
      (tester) async {
        final bob = TestCircleFactory.createMember(
          pubkey: bobPubkey,
          displayName: 'Bob',
        );
        final carol = TestCircleFactory.createMember(
          pubkey: carolPubkey,
          displayName: 'Carol',
        );
        final circle = TestCircleFactory.createCircle(members: [bob, carol]);
        await pumpSheetWith(
          tester,
          circle: circle,
          // Only Bob has a cached location.
          locations: [
            makeLoc(pubkey: bobPubkey, latitude: 37.42, longitude: -122.08),
          ],
          identity: buildIdentity(),
        );

        // The per-member locator/crosshair icon was removed from the list;
        // even a tappable member (Bob) no longer renders one. The tap-to-focus
        // behaviour itself is covered by the tap-to-focus tests above.
        expect(find.byIcon(LucideIcons.locateFixed), findsNothing);
        // Carol (no cached location) still shows the no-location hint.
        expect(find.text('No recent location'), findsOneWidget);
      },
    );

    testWidgets(
      'memberLocationsProvider loading state renders tiles as no-location '
      'and swallows taps without crashing',
      (tester) async {
        final bob = TestCircleFactory.createMember(
          pubkey: bobPubkey,
          displayName: 'Bob',
        );
        final circle = TestCircleFactory.createCircle(members: [bob]);
        final mockService = MockCircleService(circles: [circle]);
        final sheetController = DraggableScrollableController();
        final fakeController = _FakeMapController();
        addTearDown(sheetController.dispose);

        // Never-completing future — the provider stays in AsyncLoading for
        // the duration of the test so we exercise the `valueOrNull ?? []`
        // branch in circles_bottom_sheet.dart.
        await tester.pumpWidget(
          ProviderScope(
            overrides: [
              circleServiceProvider.overrideWithValue(mockService),
              selectedCircleProvider.overrideWith((ref) => circle),
              memberLocationsProvider.overrideWith(
                (_) => Completer<List<MemberLocation>>().future,
              ),
              obfuscatedLocationProvider.overrideWith((_) => null),
              identityProvider.overrideWith((_) async => buildIdentity()),
              displayNameProvider.overrideWith((_) async => null),
              mapControllerProvider.overrideWithValue(fakeController),
            ],
            child: MaterialApp(
              localizationsDelegates: AppLocalizations.localizationsDelegates,
              supportedLocales: AppLocalizations.supportedLocales,
              home: Scaffold(
                body: Stack(
                  children: [
                    CirclesBottomSheet(
                      onExpansionChanged: (_) {},
                      controller: sheetController,
                    ),
                  ],
                ),
              ),
            ),
          ),
        );
        // pump (not pumpAndSettle — future never completes).
        await tester.pump();
        sheetController.jumpTo(0.85);
        await tester.pump();

        // Tile renders with the no-location subtitle while the provider
        // is still loading; tapping it must be inert.
        expect(find.text('No recent location'), findsOneWidget);
        expect(find.byIcon(LucideIcons.locateFixed), findsNothing);

        await tester.tap(find.byType(CircleMemberTile).first);
        await tester.pump();

        expect(fakeController.moveCalls, isEmpty);
      },
    );

    // Roster presence is the WHOLE membership signal Haven has. Processing
    // an MLS Welcome emits nothing on the wire and leaves no artifact any
    // other device can see, so a member row can never mean "they joined" or
    // "they are active" — only "an MLS-authenticated commit placed this
    // verified identity in the group". The one participation signal that
    // does exist locally is a decrypted location, and it is right here in
    // this build method: gating rows on it would silently hide every real
    // co-member who has sharing turned off. This test fails the moment the
    // list is "improved" by filtering on activity.
    testWidgets(
      'every roster member gets a row even when nobody has ever sent a '
      'location',
      (tester) async {
        final self = TestCircleFactory.createMember(
          pubkey: selfPubkey,
          displayName: 'Alice',
        );
        final bob = TestCircleFactory.createMember(
          pubkey: bobPubkey,
          displayName: 'Bob',
        );
        final carol = TestCircleFactory.createMember(
          pubkey: carolPubkey,
          displayName: 'Carol',
        );
        final circle = TestCircleFactory.createCircle(
          members: [self, bob, carol],
        );

        await pumpSheetWith(
          tester,
          circle: circle,
          // Nobody has ever sent a location and the viewer has no fix of
          // their own, so the sheet knows all three are silent and renders
          // them anyway.
          locations: const [],
          identity: buildIdentity(),
        );

        expect(find.byType(CircleMemberTile), findsNWidgets(3));
        for (final pubkey in const [selfPubkey, bobPubkey, carolPubkey]) {
          expect(
            find.byKey(WidgetKeys.memberTile(pubkey)),
            findsOneWidget,
            reason:
                'A roster member with no cached location must still be '
                'listed — silence is not absence from the circle.',
          );
        }
        expect(find.text('No recent location'), findsNWidgets(3));
      },
    );
  });

  // ---------------------------------------------------------------------------
  // sheetExpansionForSize: the normalization that drives the map dim overlay.
  // A residual a hair above the collapsed snap (left by MapShell's
  // programmatic collapse, or any sub-snap settle) must report as exactly 0
  // so the overlay is torn down and the map stays interactive — the
  // root-cause half of the "map frozen until I touch the panel" fix. The
  // overlay's matching pointer-routing guard lives in
  // test/widgets/common/dim_overlay_test.dart.
  // ---------------------------------------------------------------------------
  group('sheetExpansionForSize', () {
    test('reports exactly 0 at the collapsed snap', () {
      expect(sheetExpansionForSize(0.12), 0.0);
    });

    test('snaps a sub-snap residual just above the snap to 0', () {
      // A programmatic settle can leave ~1e-3 of size above the snap.
      expect(sheetExpansionForSize(0.1209), 0.0);
    });

    test('snaps the worst-case programmatic-collapse residual to 0', () {
      // MapShell._animateSheetTo early-returns within 0.01 *size* of the min
      // snap, so the sheet can rest as high as 0.13 (raw expansion ~0.0137)
      // — still imperceptible, still must read as collapsed.
      expect(sheetExpansionForSize(0.13), 0.0);
    });

    test('treats sizes below the min snap as fully collapsed', () {
      // A value below the min snap (e.g. transient undershoot) reads as
      // collapsed.
      expect(sheetExpansionForSize(0.10), 0.0);
    });

    test('does not snap when raw expansion exceeds the epsilon band', () {
      // Just past the 0.02 epsilon band — must report the real value, not 0.
      const size = 0.12 + 0.03 * (0.85 - 0.12); // raw ≈ 0.03
      expect(sheetExpansionForSize(size), closeTo(0.03, 1e-9));
    });

    test('reports a real expansion at the mid snap', () {
      // (0.55 - 0.12) / (0.85 - 0.12) ≈ 0.5890.
      expect(sheetExpansionForSize(0.55), closeTo(0.5890, 1e-3));
    });

    test('reports 1.0 at the fully expanded snap', () {
      expect(sheetExpansionForSize(0.85), 1.0);
    });

    test('clamps oversize values to 1.0', () {
      expect(sheetExpansionForSize(0.95), 1.0);
    });
  });

  // ---------------------------------------------------------------------------
  // selectSnapTargetForTesting: which detent a release lands on, given the
  // current size and release velocity (logical px/s; negative dy = upward =
  // opening). This is the "more intention" contract — a casual quick nudge
  // must settle to the *nearest* detent, and advancing a detent by flick must
  // take a deliberately firm gesture (>= kFlickVelocityForTesting). Thresholds
  // and detents are referenced via the production re-exports so the tests
  // can't drift from the shipped values.
  // ---------------------------------------------------------------------------
  group('selectSnapTargetForTesting', () {
    const snaps = kSnapSizesForTesting; // [0.12, 0.30, 0.55, 0.85]
    final collapsed = snaps[0];
    final peek = snaps[1];
    final half = snaps[2];
    final expanded = snaps[3];

    const belowFlick = kFlickVelocityForTesting - 1;
    const atFlick = kFlickVelocityForTesting;
    const belowBallistic = kBallisticVelocityForTesting - 1;
    const atBallistic = kBallisticVelocityForTesting;

    test('a clean lift with no velocity settles to the nearest detent', () {
      expect(selectSnapTargetForTesting(collapsed + 0.01, 0), collapsed);
      expect(selectSnapTargetForTesting(peek - 0.02, 0), peek);
      expect(selectSnapTargetForTesting(half + 0.03, 0), half);
      expect(selectSnapTargetForTesting(expanded - 0.02, 0), expanded);
    });

    test('a small sub-gate upward nudge from collapsed stays collapsed', () {
      // The core "smallest move must not extend the tray" guarantee: a
      // quick-but-gentle nudge that has not crossed the collapsed/peek
      // midpoint and is below the flick gate falls back to collapsed.
      expect(
        selectSnapTargetForTesting(collapsed + 0.03, -belowFlick),
        collapsed,
      );
    });

    test('a sub-gate drag past the midpoint settles up by geometry', () {
      // Past the collapsed/peek midpoint the nearest detent is peek even
      // with no flick — deliberate dragging still opens the tray.
      final midpoint = (collapsed + peek) / 2;
      expect(selectSnapTargetForTesting(midpoint + 0.001, -belowFlick), peek);
    });

    test('a firm upward flick advances exactly one detent', () {
      expect(selectSnapTargetForTesting(collapsed, -atFlick), peek);
      expect(selectSnapTargetForTesting(peek, -atFlick), half);
      expect(selectSnapTargetForTesting(half, -atFlick), expanded);
    });

    test('a firm downward flick retreats exactly one detent', () {
      expect(selectSnapTargetForTesting(expanded, atFlick), half);
      expect(selectSnapTargetForTesting(half, atFlick), peek);
      expect(selectSnapTargetForTesting(peek, atFlick), collapsed);
    });

    test('a sub-ballistic flick still moves only one detent', () {
      expect(selectSnapTargetForTesting(collapsed, -belowBallistic), peek);
    });

    test('a hard ballistic fling jumps straight to the extreme', () {
      expect(selectSnapTargetForTesting(collapsed, -atBallistic), expanded);
      expect(selectSnapTargetForTesting(peek, -atBallistic), expanded);
      expect(selectSnapTargetForTesting(expanded, atBallistic), collapsed);
      expect(selectSnapTargetForTesting(half, atBallistic), collapsed);
    });

    test('a flick beyond the top/bottom detent clamps to it', () {
      expect(selectSnapTargetForTesting(expanded, -atFlick), expanded);
      expect(selectSnapTargetForTesting(collapsed, atFlick), collapsed);
    });
  });

  // ---------------------------------------------------------------------------
  // The collapsed sheet must hold the whole header — drag handle and the
  // selector's trigger — however short the screen and large the text: the
  // 12 % floor alone is 72 dp on a 600 dp screen, less than the header needs.
  // ---------------------------------------------------------------------------
  group('collapsed sheet fits its header', () {
    Finder trigger() => find.ancestor(
      of: find.byIcon(LucideIcons.chevronDown),
      matching: find.byType(InkWell),
    );

    Future<void> pumpSheet(
      WidgetTester tester, {
      required Circle? selected,
      required double scale,
      DraggableScrollableController? controller,
      ValueChanged<double>? onExpansionChanged,
    }) async {
      final circle = TestCircleFactory.createCircle(displayName: 'Family');
      await tester.pumpWidget(
        ProviderScope(
          overrides: [
            circleServiceProvider.overrideWithValue(
              MockCircleService(circles: [circle]),
            ),
            selectedCircleProvider.overrideWith((ref) => selected),
          ],
          child: MaterialApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            builder: (context, child) => MediaQuery(
              data: MediaQuery.of(
                context,
              ).copyWith(textScaler: TextScaler.linear(scale)),
              child: child!,
            ),
            home: Scaffold(
              body: Stack(
                children: [
                  CirclesBottomSheet(
                    onExpansionChanged: onExpansionChanged ?? (_) {},
                    controller: controller,
                  ),
                ],
              ),
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();
    }

    void setScreen(WidgetTester tester, Size size) {
      tester.view.physicalSize = size;
      tester.view.devicePixelRatio = 1;
    }

    for (final scale in [1.0, 2.0]) {
      for (final withSelection in [false, true]) {
        testWidgets('shows the whole trigger at rest on a 320x600 screen '
            '(text scale $scale, '
            '${withSelection ? 'a circle selected' : 'no selection'})', (
          tester,
        ) async {
          setScreen(tester, const Size(320, 600));
          addTearDown(tester.view.reset);

          await pumpSheet(
            tester,
            selected: withSelection
                ? TestCircleFactory.createCircle(displayName: 'Family')
                : null,
            scale: scale,
          );

          expect(tester.takeException(), isNull);
          expect(tester.getRect(trigger()).bottom, lessThanOrEqualTo(600));
        });
      }
    }

    testWidgets(
      'a collapsed sheet follows its snap down when the screen grows',
      (tester) async {
        setScreen(tester, const Size(320, 400));
        addTearDown(tester.view.reset);
        final controller = DraggableScrollableController();
        addTearDown(controller.dispose);
        var expansion = -1.0;

        await pumpSheet(
          tester,
          selected: null,
          scale: 1,
          controller: controller,
          onExpansionChanged: (value) => expansion = value,
        );
        // Moved and collapsed again, so the sheet no longer sits at its
        // initial size, which the framework would re-apply by itself.
        controller.jumpTo(kCirclesBottomSheetMaxSizeForTesting);
        await tester.pumpAndSettle();
        controller.jumpTo(0);
        await tester.pumpAndSettle();
        final shortScreenSnap = controller.size;
        expect(shortScreenSnap, greaterThan(kSnapSizesForTesting.first));

        setScreen(tester, const Size(320, 800));
        await tester.pumpAndSettle();

        expect(controller.size, kSnapSizesForTesting.first);
        expect(expansion, 0);
      },
    );

    testWidgets(
      'a sheet nudged within the no-snap band still follows its snap down',
      (tester) async {
        setScreen(tester, const Size(320, 400));
        addTearDown(tester.view.reset);
        final controller = DraggableScrollableController();
        addTearDown(controller.dispose);
        var expansion = -1.0;

        await pumpSheet(
          tester,
          selected: null,
          scale: 1,
          controller: controller,
          onExpansionChanged: (value) => expansion = value,
        );
        controller.jumpTo(0);
        await tester.pumpAndSettle();
        // Where a drag released short of the snap threshold leaves it: too
        // little movement to snap, so it rests just above the detent.
        controller.jumpTo(controller.size + 0.004);
        await tester.pumpAndSettle();
        expect(expansion, 0);

        setScreen(tester, const Size(320, 800));
        await tester.pumpAndSettle();

        expect(controller.size, kSnapSizesForTesting.first);
        expect(expansion, 0);
      },
    );

    testWidgets(
      'a finger on the collapsed sheet keeps it through a resize, and its '
      'drag takes effect',
      (tester) async {
        setScreen(tester, const Size(320, 400));
        addTearDown(tester.view.reset);
        final controller = DraggableScrollableController();
        addTearDown(controller.dispose);

        await pumpSheet(
          tester,
          selected: null,
          scale: 1,
          controller: controller,
        );
        controller.jumpTo(0);
        await tester.pumpAndSettle();
        final heldSize = controller.size;

        final gesture = await tester.startGesture(tester.getCenter(trigger()));
        setScreen(tester, const Size(320, 800));
        await tester.pump();
        await tester.pump();

        expect(controller.size, heldSize);

        for (var i = 0; i < 20; i++) {
          await gesture.moveBy(const Offset(0, -10));
          await tester.pump(const Duration(milliseconds: 16));
        }
        expect(controller.size, greaterThan(heldSize));
        // Held still before lifting: a slow release snaps to the nearest
        // detent rather than flinging.
        await tester.pump(const Duration(milliseconds: 300));
        await gesture.up();
        await tester.pumpAndSettle();

        expect(kSnapSizesForTesting, contains(controller.size));
        expect(controller.size, greaterThan(heldSize));
      },
    );

    test('a raised collapsed snap replaces the detents below it', () {
      const collapsed = 0.35;
      // Slow release just above the 0.30 peek: it is gone, so the nearest
      // detent is the raised snap.
      expect(
        selectSnapTargetForTesting(0.31, 0, collapsedSize: collapsed),
        collapsed,
      );
      // A flick down from the mid detent skips straight to it.
      expect(
        selectSnapTargetForTesting(
          0.55,
          kFlickVelocityForTesting,
          collapsedSize: collapsed,
        ),
        collapsed,
      );
      // A hard fling down lands on it, not on the 12 % floor.
      expect(
        selectSnapTargetForTesting(
          0.85,
          kBallisticVelocityForTesting,
          collapsedSize: collapsed,
        ),
        collapsed,
      );
      // Resting on it reads as fully collapsed, so no dim covers the map.
      expect(sheetExpansionForSize(collapsed, collapsedSize: collapsed), 0);
    });
  });
}

/// An identity is stored, so a failed circle read is a failure.
class _StoredIdentity extends Fake implements IdentityService {
  @override
  Future<bool> hasIdentity() async => true;

  @override
  Future<Identity?> getIdentity() async => null;
}

/// Minimal test fake for flutter_map's [MapController]. Only [move] and
/// [camera] are exercised by the tap-to-focus path; everything else
/// inherits `Fake`'s `noSuchMethod` so an accidental new call in the
/// production code immediately surfaces as a test failure instead of
/// silently succeeding.
class _FakeMapController extends Fake implements MapController {
  final List<({LatLng center, double zoom})> moveCalls = [];

  MapCamera fakeCamera = MapCamera(
    crs: const Epsg3857(),
    center: const LatLng(0, 0),
    zoom: 15,
    rotation: 0,
    nonRotatedSize: const Size(400, 800),
  );

  @override
  MapCamera get camera => fakeCamera;

  @override
  bool move(
    LatLng center,
    double zoom, {
    Offset offset = Offset.zero,
    String? id,
  }) {
    moveCalls.add((center: center, zoom: zoom));
    fakeCamera = fakeCamera.withPosition(center: center, zoom: zoom);
    return true;
  }
}
