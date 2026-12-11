/// Tests for CircleSelector dropdown widget.
///
/// Verifies that:
/// - Collapsed state shows placeholder or selected circle name
/// - The trigger keeps one height with or without a selection
/// - Tapping trigger opens/closes the dropdown
/// - Selecting a circle updates the provider and closes the dropdown
/// - Tapping a selected circle deselects it
/// - "New Circle" navigates to CreateCirclePage
/// - Loading and error states display correctly
/// - Arrow icon rotates when dropdown is open
/// - Reduce-motion bypasses the expand animation
/// - Panel unmounts after collapse animation completes
/// - Emoji / non-Latin circle names show correct grapheme in the avatar
library;

import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:haven/l10n/app_localizations.dart';
import 'package:haven/src/pages/circles/create_circle_page.dart';
import 'package:haven/src/providers/circles_provider.dart';
import 'package:haven/src/providers/service_providers.dart';
import 'package:haven/src/services/circle_service.dart';
import 'package:haven/src/services/identity_service.dart';
import 'package:haven/src/widgets/circles/circle_selector.dart';

import '../../mocks/mock_circle_service.dart';
import 'package:lucide_icons_flutter/lucide_icons.dart';

/// An identity is stored, so a failed circle read is a failure.
class _StoredIdentity extends Fake implements IdentityService {
  @override
  Future<bool> hasIdentity() async => true;
}

/// A circle service whose user chose to have no circle selected. With nothing
/// ever chosen, a lone circle would be selected at launch (owner decision D1).
MockCircleService _noneChosen(List<Circle> circles) =>
    MockCircleService(circles: circles)
      ..storedSelection = const NoCircleChosen();

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  group('CircleSelector', () {
    testWidgets('shows loading indicator while fetching circles', (
      tester,
    ) async {
      final mockService = MockCircleService();

      await tester.pumpWidget(
        ProviderScope(
          overrides: [circleServiceProvider.overrideWithValue(mockService)],
          child: const MaterialApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: Scaffold(body: CircleSelector()),
          ),
        ),
      );

      expect(find.byType(CircularProgressIndicator), findsOneWidget);

      await tester.pumpAndSettle();

      expect(find.byType(CircularProgressIndicator), findsNothing);
    });

    testWidgets('shows "Select a circle" when no circle selected', (
      tester,
    ) async {
      final testCircles = [
        TestCircleFactory.createCircle(displayName: 'Family'),
      ];
      final mockService = _noneChosen(testCircles);

      await tester.pumpWidget(
        ProviderScope(
          overrides: [circleServiceProvider.overrideWithValue(mockService)],
          child: const MaterialApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: Scaffold(body: CircleSelector()),
          ),
        ),
      );
      await tester.pumpAndSettle();

      expect(find.text('Select a circle'), findsOneWidget);
      expect(find.byIcon(LucideIcons.chevronDown), findsOneWidget);
      expect(find.byIcon(LucideIcons.users), findsOneWidget);
    });

    testWidgets('shows selected circle name when circle is selected', (
      tester,
    ) async {
      final testCircle = TestCircleFactory.createCircle(displayName: 'Family');
      final mockService = MockCircleService(circles: [testCircle]);

      await tester.pumpWidget(
        ProviderScope(
          overrides: [
            circleServiceProvider.overrideWithValue(mockService),
            selectedCircleProvider.overrideWith((ref) => testCircle),
          ],
          child: const MaterialApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: Scaffold(body: CircleSelector()),
          ),
        ),
      );
      await tester.pumpAndSettle();

      expect(find.text('Family'), findsOneWidget);
      expect(find.text('Select a circle'), findsNothing);
    });

    group('trigger row height', () {
      // The trigger's InkWell is the press highlight the user sees; it must
      // not jump in height when a selection replaces the placeholder.
      Future<Size> triggerSize(
        WidgetTester tester, {
        required Circle? selected,
        required double scale,
        required TextDirection direction,
      }) async {
        final circle =
            selected ?? TestCircleFactory.createCircle(displayName: 'Family');
        await tester.pumpWidget(
          ProviderScope(
            key: UniqueKey(),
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
                child: Directionality(textDirection: direction, child: child!),
              ),
              home: const Scaffold(body: CircleSelector()),
            ),
          ),
        );
        await tester.pumpAndSettle();
        expect(tester.takeException(), isNull);
        return tester.getSize(
          find.ancestor(
            of: find.byIcon(LucideIcons.chevronDown),
            matching: find.byType(InkWell),
          ),
        );
      }

      for (final scale in [1.0, 2.0]) {
        for (final direction in TextDirection.values) {
          testWidgets('is the same with and without a selection '
              '(text scale $scale, ${direction.name})', (tester) async {
            // Narrow enough that a wrapping label at 2x would show.
            tester.view.physicalSize = const Size(320, 640);
            tester.view.devicePixelRatio = 1;
            addTearDown(tester.view.reset);

            final placeholder = await triggerSize(
              tester,
              selected: null,
              scale: scale,
              direction: direction,
            );
            final selected = await triggerSize(
              tester,
              selected: TestCircleFactory.createCircle(displayName: 'Family'),
              scale: scale,
              direction: direction,
            );

            expect(placeholder.height, selected.height);
            expect(placeholder.height, greaterThanOrEqualTo(48));
            // The collapsed sheet sizes itself from this derivation.
            expect(
              CircleSelector.triggerHeight(
                tester.element(find.byType(CircleSelector)),
              ),
              selected.height,
            );
          });
        }
      }
    });

    testWidgets('tapping trigger opens dropdown and shows circle list', (
      tester,
    ) async {
      final testCircles = [
        TestCircleFactory.createCircle(
          mlsGroupId: [1, 2, 3],
          displayName: 'Family',
        ),
        TestCircleFactory.createCircle(
          mlsGroupId: [4, 5, 6],
          displayName: 'Friends',
        ),
      ];
      final mockService = MockCircleService(circles: testCircles);

      await tester.pumpWidget(
        ProviderScope(
          overrides: [circleServiceProvider.overrideWithValue(mockService)],
          child: MaterialApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            theme: ThemeData(splashFactory: InkSplash.splashFactory),
            home: const Scaffold(body: CircleSelector()),
          ),
        ),
      );
      await tester.pumpAndSettle();

      // Initially dropdown is closed — no circle list items visible
      expect(find.text('New Circle'), findsNothing);

      // Tap the trigger row
      await tester.tap(find.text('Select a circle'));
      await tester.pumpAndSettle();

      // Circle list items and "New Circle" should appear
      expect(find.text('Family'), findsOneWidget);
      expect(find.text('Friends'), findsOneWidget);
      expect(find.text('New Circle'), findsOneWidget);
    });

    testWidgets('tapping trigger again closes dropdown', (tester) async {
      final testCircles = [
        TestCircleFactory.createCircle(displayName: 'Family'),
      ];
      final mockService = _noneChosen(testCircles);

      await tester.pumpWidget(
        ProviderScope(
          overrides: [
            circleServiceProvider.overrideWithValue(mockService),
            // Start with dropdown open
            circleDropdownOpenProvider.overrideWith((ref) => true),
          ],
          child: MaterialApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            theme: ThemeData(splashFactory: InkSplash.splashFactory),
            home: const Scaffold(body: CircleSelector()),
          ),
        ),
      );
      await tester.pumpAndSettle();

      // Dropdown open — list visible
      expect(find.text('New Circle'), findsOneWidget);

      // Tap trigger to close
      await tester.tap(find.text('Select a circle'));
      await tester.pumpAndSettle();

      // List should be hidden
      expect(find.text('New Circle'), findsNothing);
    });

    testWidgets('selecting a circle updates provider and closes dropdown', (
      tester,
    ) async {
      final testCircle = TestCircleFactory.createCircle(displayName: 'Family');
      final mockService = _noneChosen([testCircle]);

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
            theme: ThemeData(splashFactory: InkSplash.splashFactory),
            home: Scaffold(
              body: Consumer(
                builder: (context, ref, _) {
                  testRef = ref;
                  return const CircleSelector();
                },
              ),
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();

      // Tap the circle in the list
      await tester.tap(find.text('Family'));
      await tester.pumpAndSettle();

      // Provider should be updated
      expect(testRef.read(selectedCircleProvider), testCircle);
      // Dropdown should be closed
      expect(testRef.read(circleDropdownOpenProvider), isFalse);
    });

    testWidgets('tapping selected circle deselects it', (tester) async {
      final testCircle = TestCircleFactory.createCircle(displayName: 'Family');
      final mockService = MockCircleService(circles: [testCircle]);

      late WidgetRef testRef;

      await tester.pumpWidget(
        ProviderScope(
          overrides: [
            circleServiceProvider.overrideWithValue(mockService),
            // Pre-select the circle via its ID
            selectedCircleIdProvider.overrideWith(
              (ref) => testCircle.mlsGroupId,
            ),
            circleDropdownOpenProvider.overrideWith((ref) => true),
          ],
          child: MaterialApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            theme: ThemeData(splashFactory: InkSplash.splashFactory),
            home: Scaffold(
              body: Consumer(
                builder: (context, ref, _) {
                  testRef = ref;
                  return const CircleSelector();
                },
              ),
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();

      // Should show check icon for the selected circle
      expect(find.byIcon(LucideIcons.check), findsOneWidget);

      // Tap the selected circle in the list to deselect
      // Family appears both in trigger row and in list — tap the ListTile one
      await tester.tap(find.widgetWithText(ListTile, 'Family').first);
      await tester.pumpAndSettle();

      // ID provider should be null (deselected)
      expect(testRef.read(selectedCircleIdProvider), isNull);
    });

    testWidgets('"New Circle" navigates to CreateCirclePage', (tester) async {
      final testCircles = [
        TestCircleFactory.createCircle(displayName: 'Family'),
      ];
      final mockService = MockCircleService(circles: testCircles);

      await tester.pumpWidget(
        ProviderScope(
          overrides: [
            circleServiceProvider.overrideWithValue(mockService),
            circleDropdownOpenProvider.overrideWith((ref) => true),
          ],
          child: MaterialApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            theme: ThemeData(splashFactory: InkSplash.splashFactory),
            home: const Scaffold(body: CircleSelector()),
          ),
        ),
      );
      await tester.pumpAndSettle();

      await tester.tap(find.text('New Circle'));
      await tester.pumpAndSettle();

      expect(find.byType(CreateCirclePage), findsOneWidget);
    });

    group('a list that cannot be read', () {
      // What the user must never see is "Select a circle" over an empty
      // dropdown while the circles they are in merely could not be read.
      Future<ProviderContainer> pumpSelector(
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
        await tester.pumpWidget(
          UncontrolledProviderScope(
            container: container,
            child: const MaterialApp(
              localizationsDelegates: AppLocalizations.localizationsDelegates,
              supportedLocales: AppLocalizations.supportedLocales,
              home: Scaffold(body: CircleSelector()),
            ),
          ),
        );
        await tester.pumpAndSettle();
        return container;
      }

      testWidgets('a first read that fails says so, in fixed copy', (
        tester,
      ) async {
        await pumpSelector(
          tester,
          MockCircleService(
            shouldThrowOnGetCircles: true,
            errorMessage: 'Network error',
          ),
        );

        expect(find.text('Failed to load circles'), findsOneWidget);
        expect(
          find.text('Select a circle'),
          findsNothing,
          reason: 'a list that could not be read was offered as an empty one',
        );
        expect(find.textContaining('Network error'), findsNothing);
      });

      testWidgets('the failure stays up through the re-read behind it', (
        tester,
      ) async {
        final service = MockCircleService(shouldThrowOnGetCircles: true);
        final container = await pumpSelector(tester, service);

        final gate = Completer<void>();
        service.getVisibleCirclesGate = gate.future;
        container.invalidate(circlesProvider);
        await tester.pump();

        expect(container.read(circlesProvider).isLoading, isTrue);
        expect(find.text('Failed to load circles'), findsOneWidget);
        expect(find.byType(CircularProgressIndicator), findsNothing);

        service.shouldThrowOnGetCircles = false;
        gate.complete();
        await tester.pumpAndSettle();
        expect(find.text('Select a circle'), findsOneWidget);
      });

      testWidgets('a re-read that fails keeps the circles and the selection', (
        tester,
      ) async {
        final family = TestCircleFactory.createCircle(displayName: 'Family');
        final service = MockCircleService(circles: [family]);
        final container = await pumpSelector(tester, service);
        container.read(selectedCircleIdProvider.notifier).state =
            family.mlsGroupId;
        await tester.pumpAndSettle();
        expect(find.text('Family'), findsOneWidget);

        service.shouldThrowOnGetCircles = true;
        container.invalidate(circlesProvider);
        await tester.pumpAndSettle();

        expect(container.read(circlesProvider).hasError, isTrue);
        expect(
          find.text('Family'),
          findsOneWidget,
          reason: 'the selected circle left the trigger on a failed re-read',
        );
        expect(find.text('Select a circle'), findsNothing);
        expect(find.text('Failed to load circles'), findsNothing);

        // And the dropdown it opens still lists it.
        await tester.tap(find.text('Family'));
        await tester.pumpAndSettle();
        expect(find.text('New Circle'), findsOneWidget);
        expect(find.text('Family'), findsNWidgets(2));
      });

      testWidgets('a re-read in flight keeps the circles and the selection', (
        tester,
      ) async {
        final family = TestCircleFactory.createCircle(displayName: 'Family');
        final service = MockCircleService(circles: [family]);
        final container = await pumpSelector(tester, service);
        container.read(selectedCircleIdProvider.notifier).state =
            family.mlsGroupId;
        await tester.pumpAndSettle();

        final gate = Completer<void>();
        service.getVisibleCirclesGate = gate.future;
        container.invalidate(circlesProvider);
        await tester.pump();

        expect(container.read(circlesProvider).isLoading, isTrue);
        expect(find.text('Family'), findsOneWidget);
        expect(find.text('Select a circle'), findsNothing);
        expect(find.byType(CircularProgressIndicator), findsNothing);

        gate.complete();
        await tester.pumpAndSettle();
      });
    });

    testWidgets('arrow icon rotates when dropdown is open', (tester) async {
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
            theme: ThemeData(splashFactory: InkSplash.splashFactory),
            home: const Scaffold(body: CircleSelector()),
          ),
        ),
      );
      await tester.pumpAndSettle();

      // Scope to the chevron RotationTransition: Scaffold ships an
      // internal FloatingActionButton transition widget that contains
      // its own RotationTransition, so a bare byType match is
      // ambiguous.
      final chevronFinder = find.descendant(
        of: find.byType(CircleSelector),
        matching: find.byType(RotationTransition),
      );

      // Closed: chevron animation value should be 0 (no rotation).
      var rotation = tester.widget<RotationTransition>(chevronFinder);
      expect(rotation.turns.value, 0);

      // Open dropdown
      await tester.tap(find.text('Select a circle'));
      await tester.pumpAndSettle();

      // Open: chevron should have rotated half a turn (0.5).
      rotation = tester.widget<RotationTransition>(chevronFinder);
      expect(rotation.turns.value, closeTo(0.5, 1e-9));
    });

    testWidgets('shows check icon for selected circle in list', (tester) async {
      final testCircles = [
        TestCircleFactory.createCircle(
          mlsGroupId: [1, 2, 3],
          displayName: 'Family',
        ),
        TestCircleFactory.createCircle(
          mlsGroupId: [4, 5, 6],
          displayName: 'Friends',
        ),
      ];
      final mockService = MockCircleService(circles: testCircles);

      await tester.pumpWidget(
        ProviderScope(
          overrides: [
            circleServiceProvider.overrideWithValue(mockService),
            selectedCircleProvider.overrideWith((ref) => testCircles[0]),
            circleDropdownOpenProvider.overrideWith((ref) => true),
          ],
          child: MaterialApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            theme: ThemeData(splashFactory: InkSplash.splashFactory),
            home: const Scaffold(body: CircleSelector()),
          ),
        ),
      );
      await tester.pumpAndSettle();

      // Check icon should appear for "Family" (selected) but not "Friends"
      expect(find.byIcon(LucideIcons.check), findsOneWidget);
    });

    testWidgets('panel content unmounts after collapse animation completes', (
      tester,
    ) async {
      final testCircles = [
        TestCircleFactory.createCircle(displayName: 'Family'),
      ];
      final mockService = _noneChosen(testCircles);

      await tester.pumpWidget(
        ProviderScope(
          overrides: [
            circleServiceProvider.overrideWithValue(mockService),
            circleDropdownOpenProvider.overrideWith((ref) => true),
          ],
          child: MaterialApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            theme: ThemeData(splashFactory: InkSplash.splashFactory),
            home: const Scaffold(body: CircleSelector()),
          ),
        ),
      );
      await tester.pumpAndSettle();

      // While open, the panel mounts the New Circle tile.
      expect(find.text('New Circle'), findsOneWidget);

      // Tap trigger to close. After the collapse animation lands the
      // status listener unmounts the panel — important for screen
      // readers and tab order, not just visual hiding.
      await tester.tap(find.text('Select a circle'));
      await tester.pumpAndSettle();

      expect(find.text('New Circle'), findsNothing);
    });

    testWidgets(
      'reduce-motion: opens to final state without running the animation',
      (tester) async {
        final testCircles = [
          TestCircleFactory.createCircle(displayName: 'Family'),
        ];
        final mockService = _noneChosen(testCircles);

        await tester.pumpWidget(
          ProviderScope(
            overrides: [circleServiceProvider.overrideWithValue(mockService)],
            child: MediaQuery(
              data: const MediaQueryData(disableAnimations: true),
              child: MaterialApp(
                localizationsDelegates: AppLocalizations.localizationsDelegates,
                supportedLocales: AppLocalizations.supportedLocales,
                theme: ThemeData(splashFactory: InkSplash.splashFactory),
                home: const Scaffold(body: CircleSelector()),
              ),
            ),
          ),
        );
        await tester.pumpAndSettle();

        await tester.tap(find.text('Select a circle'));
        // Single pump: no animation should run, so the next frame already
        // has the panel at full size — no `pumpAndSettle` needed.
        await tester.pump();

        final chevronFinder = find.descendant(
          of: find.byType(CircleSelector),
          matching: find.byType(RotationTransition),
        );
        final rotation = tester.widget<RotationTransition>(chevronFinder);
        expect(rotation.turns.value, closeTo(0.5, 1e-9));
        expect(find.text('New Circle'), findsOneWidget);
      },
    );

    testWidgets('toggling fires a selection-click haptic', (tester) async {
      final testCircles = [
        TestCircleFactory.createCircle(displayName: 'Family'),
      ];
      final mockService = _noneChosen(testCircles);

      // Capture HapticFeedback platform calls. The helper goes through
      // SystemChannels.platform with method "HapticFeedback.vibrate" and
      // a string argument naming the feedback type.
      final hapticTypes = <String>[];
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
          .setMockMethodCallHandler(SystemChannels.platform, (call) async {
            if (call.method == 'HapticFeedback.vibrate' &&
                call.arguments is String) {
              hapticTypes.add(call.arguments as String);
            }
            return null;
          });
      addTearDown(() {
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
            .setMockMethodCallHandler(SystemChannels.platform, null);
      });

      await tester.pumpWidget(
        ProviderScope(
          overrides: [circleServiceProvider.overrideWithValue(mockService)],
          child: MaterialApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            theme: ThemeData(splashFactory: InkSplash.splashFactory),
            home: const Scaffold(body: CircleSelector()),
          ),
        ),
      );
      await tester.pumpAndSettle();

      await tester.tap(find.text('Select a circle'));
      await tester.pumpAndSettle();

      expect(hapticTypes, contains('HapticFeedbackType.selectionClick'));
    });
  });

  group('the selection is restored at launch and stored (D1)', () {
    final family = TestCircleFactory.createCircle(
      mlsGroupId: [1, 1],
      nostrGroupId: [1, 9],
      displayName: 'Family',
    );
    final friends = TestCircleFactory.createCircle(
      mlsGroupId: [2, 2],
      nostrGroupId: [2, 9],
      displayName: 'Friends',
    );

    Future<ProviderContainer> pumpSelector(
      WidgetTester tester,
      MockCircleService service, {
      bool open = false,
    }) async {
      await tester.pumpWidget(
        ProviderScope(
          overrides: [
            circleServiceProvider.overrideWithValue(service),
            if (open) circleDropdownOpenProvider.overrideWith((ref) => true),
          ],
          child: const MaterialApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: Scaffold(body: CircleSelector()),
          ),
        ),
      );
      await tester.pumpAndSettle();
      return ProviderScope.containerOf(
        tester.element(find.byType(CircleSelector)),
      );
    }

    testWidgets('with nothing ever chosen, the only circle is selected', (
      tester,
    ) async {
      final service = MockCircleService(circles: [family]);

      await pumpSelector(tester, service);

      expect(find.text('Family'), findsOneWidget);
      expect(find.text('Select a circle'), findsNothing);
      expect(service.selectionWrites, isEmpty);
    });

    testWidgets('the stored circle is selected, among several', (tester) async {
      final service = MockCircleService(circles: [family, friends])
        ..storedSelection = CircleChosen(friends.mlsGroupId);

      await pumpSelector(tester, service);

      expect(find.text('Friends'), findsOneWidget);
      expect(find.text('Select a circle'), findsNothing);
    });

    testWidgets('with nothing ever chosen, several circles select none', (
      tester,
    ) async {
      await pumpSelector(tester, MockCircleService(circles: [family, friends]));

      expect(find.text('Select a circle'), findsOneWidget);
    });

    testWidgets('a tap on a circle selects it at once and stores it', (
      tester,
    ) async {
      final service = MockCircleService(circles: [family, friends]);
      final container = await pumpSelector(tester, service, open: true);

      await tester.tap(find.text('Friends'));
      // Before any frame: the store has not answered.
      expect(container.read(selectedCircleIdProvider), friends.mlsGroupId);
      await tester.pumpAndSettle();

      expect(service.selectionWrites, [friends.mlsGroupId]);
      expect(find.text('Friends'), findsOneWidget);
    });

    testWidgets(
      'a tap on the selected circle deselects it and stores the choice of no '
      'circle',
      (tester) async {
        final service = MockCircleService(circles: [family, friends])
          ..storedSelection = CircleChosen(friends.mlsGroupId);
        final container = await pumpSelector(tester, service, open: true);

        // The name is on the trigger and on its row; the row is the last.
        await tester.tap(find.text('Friends').last);
        await tester.pumpAndSettle();

        expect(container.read(selectedCircleIdProvider), isNull);
        expect(service.selectionWrites, [null]);
        expect(service.storedSelection, isA<NoCircleChosen>());
        expect(find.text('Select a circle'), findsOneWidget);
      },
    );

    testWidgets('a tap selects although the store cannot be written', (
      tester,
    ) async {
      final service = MockCircleService(circles: [family, friends])
        ..selectionWriteOutcome = CircleSelectionWrite.notStored;
      final container = await pumpSelector(tester, service, open: true);

      await tester.tap(find.text('Friends'));
      await tester.pumpAndSettle();

      expect(container.read(selectedCircleIdProvider), friends.mlsGroupId);
      expect(find.text('Friends'), findsOneWidget);
      expect(find.text('Select a circle'), findsNothing);
    });
  });

  group('CircleSelector _CircleAvatar — grapheme-safe initial', () {
    // These tests open the dropdown so _CircleAvatar widgets are mounted, then
    // inspect the Text inside each CircleAvatar to verify the initial grapheme.
    // Before the fix, `displayName[0]` on an emoji name returns a lone UTF-16
    // surrogate which Flutter renders as '?' (replacement glyph).

    testWidgets(
      'emoji-prefixed circle name shows emoji grapheme in avatar, not "?"',
      (tester) async {
        // '🎉 Party' — '🎉' is a surrogate pair; [0] gives a lone surrogate.
        final testCircle = TestCircleFactory.createCircle(
          displayName: '🎉 Party',
        );
        final mockService = MockCircleService(circles: [testCircle]);

        await tester.pumpWidget(
          ProviderScope(
            overrides: [
              circleServiceProvider.overrideWithValue(mockService),
              circleDropdownOpenProvider.overrideWith((ref) => true),
            ],
            child: MaterialApp(
              localizationsDelegates: AppLocalizations.localizationsDelegates,
              supportedLocales: AppLocalizations.supportedLocales,
              theme: ThemeData(splashFactory: InkSplash.splashFactory),
              home: const Scaffold(body: CircleSelector()),
            ),
          ),
        );
        await tester.pumpAndSettle();

        // The dropdown list item includes a _CircleAvatar which contains a
        // CircleAvatar whose child is a Text.  There may be multiple
        // CircleAvatar widgets (e.g. in other parts of the UI), so we find
        // the Text that is a descendant of the list and contains only one
        // character cluster.
        final avatarTexts = tester
            .widgetList<Text>(
              find.descendant(
                of: find.byType(CircleSelector),
                matching: find.byType(Text),
              ),
            )
            .where(
              (t) =>
                  t.data != null &&
                  t.data != '🎉 Party' &&
                  t.data != 'Select a circle' &&
                  t.data != 'New Circle',
            )
            .toList();

        // At least one Text should carry the avatar glyph.
        expect(
          avatarTexts.any((t) => t.data == '🎉'),
          isTrue,
          reason:
              'Expected the emoji grapheme "🎉" as the avatar initial, '
              'got: ${avatarTexts.map((t) => t.data).toList()}',
        );
      },
    );

    testWidgets(
      'Cyrillic circle name shows uppercased first Cyrillic letter in avatar',
      (tester) async {
        final testCircle = TestCircleFactory.createCircle(displayName: 'Семья');
        final mockService = _noneChosen([testCircle]);

        await tester.pumpWidget(
          ProviderScope(
            overrides: [
              circleServiceProvider.overrideWithValue(mockService),
              circleDropdownOpenProvider.overrideWith((ref) => true),
            ],
            child: MaterialApp(
              localizationsDelegates: AppLocalizations.localizationsDelegates,
              supportedLocales: AppLocalizations.supportedLocales,
              theme: ThemeData(splashFactory: InkSplash.splashFactory),
              home: const Scaffold(body: CircleSelector()),
            ),
          ),
        );
        await tester.pumpAndSettle();

        // The Cyrillic initial 'С' should appear exactly once as the avatar
        // text (the title 'Семья' is a separate Text widget).
        expect(find.text('С'), findsOneWidget);
      },
    );

    testWidgets(
      'regional-indicator flag circle name shows flag grapheme in avatar',
      (tester) async {
        // '🇩🇪 Deutschland' — two regional-indicator code points, one grapheme.
        final testCircle = TestCircleFactory.createCircle(
          displayName: '🇩🇪 Deutschland',
        );
        final mockService = MockCircleService(circles: [testCircle]);

        await tester.pumpWidget(
          ProviderScope(
            overrides: [
              circleServiceProvider.overrideWithValue(mockService),
              circleDropdownOpenProvider.overrideWith((ref) => true),
            ],
            child: MaterialApp(
              localizationsDelegates: AppLocalizations.localizationsDelegates,
              supportedLocales: AppLocalizations.supportedLocales,
              theme: ThemeData(splashFactory: InkSplash.splashFactory),
              home: const Scaffold(body: CircleSelector()),
            ),
          ),
        );
        await tester.pumpAndSettle();

        final avatarTexts = tester
            .widgetList<Text>(
              find.descendant(
                of: find.byType(CircleSelector),
                matching: find.byType(Text),
              ),
            )
            .where(
              (t) =>
                  t.data != null &&
                  t.data != '🇩🇪 Deutschland' &&
                  t.data != 'Select a circle' &&
                  t.data != 'New Circle',
            )
            .toList();

        expect(
          avatarTexts.any((t) => t.data == '🇩🇪'),
          isTrue,
          reason:
              'Expected the flag grapheme "🇩🇪" as the avatar initial, '
              'got: ${avatarTexts.map((t) => t.data).toList()}',
        );
      },
    );
  });
}
