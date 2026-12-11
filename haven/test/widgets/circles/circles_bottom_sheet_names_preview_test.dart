// W3.3 in the circles sheet: names in the selector while the circle list is
// still opening, and nothing more than names.
//
// The sheet's own content — the empty state, the "select a circle" hint, the
// selected circle's header and members — is the list's to give. Until the
// list answers the sheet shows what it showed before (a spinner), whatever
// the names say: a store that knows of no circle is never "No Circles Yet",
// and a name that was the last selection opens no circle.
import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:haven/l10n/app_localizations.dart';
import 'package:haven/src/providers/circles_provider.dart';
import 'package:haven/src/providers/service_providers.dart';
import 'package:haven/src/services/circle_service.dart';
import 'package:haven/src/services/identity_service.dart';
import 'package:haven/src/services/pending_mls_wipe_service.dart';
import 'package:haven/src/test_keys.dart';
import 'package:haven/src/widgets/circles/circle_member_tile.dart';
import 'package:haven/src/widgets/circles/circles_bottom_sheet.dart';
import 'package:lucide_icons_flutter/lucide_icons.dart';
import 'package:shared_preferences/shared_preferences.dart';

import '../../helpers/sheet_health_overrides.dart';
import '../../mocks/mock_circle_service.dart';

const _stillLoading = 'Still loading…';

class _LoadedIdentity extends Fake implements IdentityService {
  @override
  Future<Identity?> getIdentity() async => Identity(
    pubkeyHex: kTestPubkeyHex,
    npub: kTestNpub,
    createdAt: DateTime.utc(2026),
  );

  @override
  Future<bool> hasIdentity() async => true;
}

String _hex(List<int> bytes) =>
    bytes.map((b) => b.toRadixString(16).padLeft(2, '0')).join();

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  final family = TestCircleFactory.createCircle(
    mlsGroupId: [1, 1],
    nostrGroupId: [1, 9],
    displayName: 'Family',
    members: [TestCircleFactory.createMember(displayName: 'Alice')],
  );
  final hiking = TestCircleFactory.createCircle(
    mlsGroupId: [2, 2],
    nostrGroupId: [2, 9],
    displayName: 'Hiking',
    members: [TestCircleFactory.createMember(displayName: 'Bob')],
  );

  late Completer<void> listGate;

  setUp(() => SharedPreferences.setMockInitialValues({}));

  /// A circle service whose list is held open, with [names] in its store.
  MockCircleService opening(CircleNamesPreview names, {List<Circle>? circles}) {
    // Made in the test's own zone: one made in `setUp` would complete outside
    // the fake clock a widget test runs on.
    listGate = Completer<void>();
    return MockCircleService(circles: circles ?? [family, hiking])
      ..namesPreview = names
      ..getVisibleCirclesGate = listGate.future;
  }

  /// Pumps the sheet, half open so its content has room, and lets the names
  /// land; the list is still held.
  Future<ProviderContainer> pumpSheet(
    WidgetTester tester,
    MockCircleService service,
  ) async {
    final container = ProviderContainer(
      overrides: [
        circleServiceProvider.overrideWithValue(service),
        identityServiceProvider.overrideWithValue(_LoadedIdentity()),
        ...sheetHealthOverrides(),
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
    await tester.pump();
    sheetController.jumpTo(0.5);
    await tester.pump();
    await tester.pump();
    return container;
  }

  /// The list answers, and exactly one frame is drawn.
  Future<void> listAnswers(WidgetTester tester) async {
    listGate.complete();
    // What a real frame is preceded by: the answer reaching its listeners.
    await tester.idle();
    await tester.pump();
  }

  /// Nothing the list alone may say is on screen.
  void expectNothingOfTheList() {
    expect(find.text('No Circles Yet'), findsNothing);
    expect(find.byKey(WidgetKeys.circlesCreateCta), findsNothing);
    expect(find.text('Select a circle to view members'), findsNothing);
    expect(find.text('Could not load circles'), findsNothing);
    expect(find.byType(CircleMemberTile), findsNothing);
    expect(find.byKey(WidgetKeys.circleDetailsButton), findsNothing);
  }

  group('while the list is still opening', () {
    testWidgets('a store that cannot say: two spinners, as before', (
      tester,
    ) async {
      await pumpSheet(tester, opening(const CircleNamesUnknown()));

      // The selector's and the content's.
      expect(find.byType(CircularProgressIndicator), findsNWidgets(2));
      expect(find.text(_stillLoading), findsNothing);
      expectNothingOfTheList();
    });

    testWidgets('names: the selector says it is still loading, and the '
        'content waits for the list', (tester) async {
      await pumpSheet(
        tester,
        opening(CircleNamesKnown(const ['Family', 'Hiking'])),
      );

      expect(find.text(_stillLoading), findsOneWidget);
      expect(find.byIcon(LucideIcons.chevronDown), findsOneWidget);
      expectNothingOfTheList();
    });

    testWidgets('a name that was the last selection: shown in the selector, '
        'and no circle is opened for it', (tester) async {
      final service = opening(
        CircleNamesKnown(const ['Family', 'Hiking'], selected: 0),
      );
      final container = await pumpSheet(tester, service);

      // In the selector, and nowhere else.
      expect(find.text('Family'), findsOneWidget);
      expectNothingOfTheList();
      expect(find.text('Alice'), findsNothing);
      expect(container.read(selectedCircleProvider), isNull);
      expect(container.read(selectedCircleIdProvider), isNull);
      // No member was read, and nothing was stored, for a name.
      expect(service.methodCalls, ['getVisibleCircles']);
      expect(service.selectionWrites, isEmpty);
    });

    testWidgets('a store that knows of no circle is never "No Circles Yet"', (
      tester,
    ) async {
      await pumpSheet(tester, opening(CircleNamesKnown(const [])));

      expect(find.byType(CircularProgressIndicator), findsNWidgets(2));
      expectNothingOfTheList();
    });

    testWidgets('a logout wipe still owed: no name is shown', (tester) async {
      SharedPreferences.setMockInitialValues({kPendingMlsWipeKey: true});
      final service = opening(CircleNamesKnown(const ['Family'], selected: 0));

      await pumpSheet(tester, service);

      expect(find.text('Family'), findsNothing);
      expect(find.byType(CircularProgressIndicator), findsNWidgets(2));
      expect(service.namesPreviewReads, 0);
    });
  });

  group('the list answers', () {
    final names = CircleNamesKnown(const ['Family', 'Hiking'], selected: 0);

    testWidgets('with data: the circle and its members replace the names in '
        'one frame, with no spinner left', (tester) async {
      final service = opening(names)
        ..storedSelection = CircleChosen(family.mlsGroupId);
      await pumpSheet(tester, service);

      await listAnswers(tester);

      expect(find.byType(CircularProgressIndicator), findsNothing);
      expect(find.text(_stillLoading), findsNothing);
      expect(find.byType(CircleMemberTile), findsOneWidget);
      expect(
        find.byKey(WidgetKeys.circleSelectorActive(_hex(family.nostrGroupId))),
        findsOneWidget,
      );
    });

    testWidgets('with no circles, whatever the names said: only now "No '
        'Circles Yet"', (tester) async {
      await pumpSheet(tester, opening(names, circles: []));
      expect(find.text('No Circles Yet'), findsNothing);

      await listAnswers(tester);

      expect(find.text('No Circles Yet'), findsOneWidget);
      expect(find.text('Family'), findsNothing);
      expect(find.byType(CircularProgressIndicator), findsNothing);
    });

    testWidgets('with circles the store knew nothing of: the list is shown', (
      tester,
    ) async {
      final service = opening(CircleNamesKnown(const []))
        ..storedSelection = CircleChosen(hiking.mlsGroupId);
      await pumpSheet(tester, service);

      await listAnswers(tester);

      expect(find.byType(CircleMemberTile), findsOneWidget);
      expect(find.text('No Circles Yet'), findsNothing);
    });

    testWidgets('with a failure and no list to keep: the failure is shown, '
        'not the names and not "No Circles Yet"', (tester) async {
      final service = opening(names)..shouldThrowOnGetCircles = true;
      await pumpSheet(tester, service);

      await listAnswers(tester);
      await tester.pump();

      expect(find.text('Could not load circles'), findsOneWidget);
      expect(find.text('Failed to load circles'), findsOneWidget);
      expect(find.text('Family'), findsNothing);
      expect(find.text('No Circles Yet'), findsNothing);
      expect(find.byType(CircularProgressIndicator), findsNothing);
    });

    testWidgets('a re-read that fails keeps the list, and the names stay '
        'gone', (tester) async {
      final service = opening(names)
        ..storedSelection = CircleChosen(family.mlsGroupId);
      final container = await pumpSheet(tester, service);
      await listAnswers(tester);

      service
        ..getVisibleCirclesGate = null
        ..shouldThrowOnGetCircles = true;
      container.invalidate(circlesProvider);
      await tester.pump();
      await tester.pump();

      expect(container.read(circlesProvider).hasError, isTrue);
      expect(find.byType(CircleMemberTile), findsOneWidget);
      expect(find.byType(CircularProgressIndicator), findsNothing);
      expect(find.text(_stillLoading), findsNothing);
      expect(service.namesPreviewReads, 1);
    });
  });

  group('input while the sheet is in motion', () {
    final names = CircleNamesKnown(const ['Family', 'Hiking']);

    testWidgets('the list arriving while the panel of names opens and the '
        'content dims: a tap on a real row lands at once', (tester) async {
      final service = opening(names)..storedSelection = const NoCircleChosen();
      final container = await pumpSheet(tester, service);

      await tester.tap(find.byIcon(LucideIcons.chevronDown));
      await tester.pump();
      // Mid-motion: the panel is arriving and the content is dimming.
      await tester.pump(const Duration(milliseconds: 120));
      expect(find.text('Hiking'), findsOneWidget);

      await listAnswers(tester);
      expect(container.read(circleDropdownOpenProvider), isTrue);
      final row = find.byKey(WidgetKeys.circleTile(_hex(family.nostrGroupId)));
      expect(row, findsOneWidget);

      await tester.tap(row);
      expect(container.read(selectedCircleIdProvider), family.mlsGroupId);
      await tester.pumpAndSettle();

      expect(service.selectionWrites, [family.mlsGroupId]);
      expect(find.byType(CircleMemberTile), findsOneWidget);
      expect(find.text('Alice'), findsOneWidget);
    });

    testWidgets('a tap on the dimmed content closes the panel of names', (
      tester,
    ) async {
      final container = await pumpSheet(tester, opening(names));
      await tester.tap(find.byIcon(LucideIcons.chevronDown));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 400));
      expect(find.text('Hiking'), findsOneWidget);

      final size = tester.getSize(find.byType(MaterialApp));
      await tester.tapAt(Offset(size.width / 2, size.height * 0.95));
      expect(container.read(circleDropdownOpenProvider), isFalse);
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 400));

      expect(find.text('Hiking'), findsNothing);
    });
  });
}
