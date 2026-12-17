// W3.3: the circle selector shows the circles' names while the circle list is
// still opening.
//
// What is held here, state by state: with no names the selector is exactly
// what it was (a spinner); with names it shows them as still loading — heard
// as such, not selectable, and never as a selection; a store that knows of no
// circle is never shown as "no circles"; and the moment the list answers it
// is the list that is on screen, with no frame of spinner between, whatever
// the names said, and a tap on a real row lands at once even while the panel
// is still opening.
import 'dart:async';
import 'dart:ui' show Tristate;

import 'package:flutter/material.dart';
import 'package:flutter/semantics.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:haven/l10n/app_localizations.dart';
import 'package:haven/src/providers/circles_provider.dart';
import 'package:haven/src/providers/service_providers.dart';
import 'package:haven/src/services/circle_service.dart';
import 'package:haven/src/services/identity_service.dart';
import 'package:haven/src/services/pending_mls_wipe_service.dart';
import 'package:haven/src/test_keys.dart';
import 'package:haven/src/widgets/circles/circle_selector.dart';
import 'package:lucide_icons_flutter/lucide_icons.dart';
import 'package:shared_preferences/shared_preferences.dart';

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
  );
  final hiking = TestCircleFactory.createCircle(
    mlsGroupId: [2, 2],
    nostrGroupId: [2, 9],
    displayName: 'Hiking',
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

  /// Pumps the selector and lets the names land; the list is still held.
  Future<ProviderContainer> pumpSelector(
    WidgetTester tester,
    MockCircleService service,
  ) async {
    await tester.pumpWidget(
      ProviderScope(
        overrides: [
          circleServiceProvider.overrideWithValue(service),
          identityServiceProvider.overrideWithValue(_LoadedIdentity()),
        ],
        child: const MaterialApp(
          localizationsDelegates: AppLocalizations.localizationsDelegates,
          supportedLocales: AppLocalizations.supportedLocales,
          home: Scaffold(body: CircleSelector()),
        ),
      ),
    );
    await tester.pump();
    await tester.pump();
    return ProviderScope.containerOf(
      tester.element(find.byType(CircleSelector)),
    );
  }

  /// Opens the panel and lets it finish arriving. A spinner never settles.
  Future<void> openPanel(WidgetTester tester) async {
    await tester.tap(find.byIcon(LucideIcons.chevronDown));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 400));
  }

  /// The list answers, and exactly one frame is drawn.
  Future<void> listAnswers(WidgetTester tester) async {
    listGate.complete();
    // What a real frame is preceded by: the answer reaching its listeners.
    await tester.idle();
    await tester.pump();
  }

  /// Exactly what the selector drew before there were names to show.
  void expectTheSpinnerAlone(WidgetTester tester) {
    expect(find.byType(CircularProgressIndicator), findsOneWidget);
    expect(find.byIcon(LucideIcons.chevronDown), findsNothing);
    expect(find.text(_stillLoading), findsNothing);
    expect(find.text('Select a circle'), findsNothing);
    expect(find.byType(ListTile), findsNothing);
    expect(
      tester.getSize(
        find
            .ancestor(
              of: find.byType(CircularProgressIndicator),
              matching: find.byType(SizedBox),
            )
            .last,
      ),
      const Size(800, 48),
    );
  }

  group('no names to show', () {
    testWidgets('a store that cannot say: the spinner, as before', (
      tester,
    ) async {
      final service = opening(const CircleNamesUnknown());

      await pumpSelector(tester, service);

      expectTheSpinnerAlone(tester);
      expect(service.namesPreviewReads, 1);
    });

    testWidgets('a store that knows of no circle: the spinner, never "no '
        'circles" and never a prompt to select one', (tester) async {
      await pumpSelector(tester, opening(CircleNamesKnown(const [])));

      expectTheSpinnerAlone(tester);
    });

    testWidgets('a logout wipe still owed: the spinner, and the store is not '
        'asked', (tester) async {
      SharedPreferences.setMockInitialValues({kPendingMlsWipeKey: true});
      final service = opening(CircleNamesKnown(const ['Family']));

      await pumpSelector(tester, service);

      expectTheSpinnerAlone(tester);
      expect(find.text('Family'), findsNothing);
      expect(service.namesPreviewReads, 0);
    });
  });

  group('names, with none of them the last selection', () {
    final names = CircleNamesKnown(const ['Family', 'Hiking']);

    testWidgets('the trigger says the list is still loading, not that no '
        'circle is selected', (tester) async {
      await pumpSelector(tester, opening(names));

      expect(find.text(_stillLoading), findsOneWidget);
      expect(find.text('Select a circle'), findsNothing);
      expect(find.byIcon(LucideIcons.chevronDown), findsOneWidget);
      expect(find.byType(CircularProgressIndicator), findsOneWidget);
      // Closed: no name is on screen.
      expect(find.text('Family'), findsNothing);
    });

    testWidgets('the trigger is the height the selector settles at', (
      tester,
    ) async {
      await pumpSelector(tester, opening(names));

      final context = tester.element(find.byType(CircleSelector));
      expect(
        tester.getSize(find.byType(InkWell)).height,
        CircleSelector.triggerHeight(context),
      );
    });

    testWidgets('opened, every name is listed as still loading, with no "New '
        'Circle"', (tester) async {
      await pumpSelector(tester, opening(names));

      await openPanel(tester);

      expect(find.text('Family'), findsOneWidget);
      expect(find.text('Hiking'), findsOneWidget);
      // One under each name, one in the trigger.
      expect(find.text(_stillLoading), findsNWidgets(3));
      expect(find.byIcon(LucideIcons.check), findsNothing);
      expect(find.text('New Circle'), findsNothing);
      // A name is not a circle: it has none of a circle's keys.
      expect(
        find.byKey(WidgetKeys.circleTile(_hex(family.nostrGroupId))),
        findsNothing,
      );
    });

    testWidgets('a tap on a name selects nothing and stores nothing', (
      tester,
    ) async {
      final service = opening(names);
      final container = await pumpSelector(tester, service);
      await openPanel(tester);

      await tester.tap(find.text('Hiking'));
      await tester.pump();

      expect(container.read(selectedCircleIdProvider), isNull);
      expect(container.read(selectedCircleProvider), isNull);
      expect(service.selectionWrites, isEmpty);
      // The panel is as it was.
      expect(container.read(circleDropdownOpenProvider), isTrue);
      expect(find.text('Hiking'), findsOneWidget);
    });

    testWidgets('a screen reader hears each name and that it is still '
        'loading, as something that cannot be chosen', (tester) async {
      final semantics = tester.ensureSemantics();
      await pumpSelector(tester, opening(names));
      await openPanel(tester);

      final row = tester.getSemantics(find.text('Hiking'));
      final data = row.getSemanticsData();
      expect(data.label, contains('Hiking'));
      expect(data.label, contains(_stillLoading));
      expect(data.flagsCollection.isEnabled, Tristate.isFalse);
      expect(data.flagsCollection.isButton, isFalse);
      expect(data.hasAction(SemanticsAction.tap), isFalse);

      // The trigger says it once.
      final trigger = tester
          .getSemantics(find.byIcon(LucideIcons.chevronDown))
          .getSemanticsData();
      expect(trigger.label, contains('Circle selector'));
      expect(_stillLoading.allMatches(trigger.label), hasLength(1));
      semantics.dispose();
    });
  });

  group('names, with one of them the last selection', () {
    final names = CircleNamesKnown(const ['Family', 'Hiking'], selected: 1);

    testWidgets('the trigger shows that name, marked as still loading', (
      tester,
    ) async {
      await pumpSelector(tester, opening(names));

      expect(find.text('Hiking'), findsOneWidget);
      expect(find.text('Family'), findsNothing);
      expect(find.text('Select a circle'), findsNothing);
      expect(find.byType(CircularProgressIndicator), findsOneWidget);
      expect(find.byIcon(LucideIcons.chevronDown), findsOneWidget);
    });

    testWidgets('a screen reader hears the name and that it is still loading', (
      tester,
    ) async {
      final semantics = tester.ensureSemantics();
      await pumpSelector(tester, opening(names));

      final trigger = tester
          .getSemantics(find.text('Hiking'))
          .getSemanticsData();
      expect(trigger.label, contains('Circle selector'));
      expect(trigger.label, contains('Hiking'));
      expect(_stillLoading.allMatches(trigger.label), hasLength(1));
      semantics.dispose();
    });

    testWidgets('it is shown as the last selection, never as a selection: '
        'nothing is selected, and it carries no circle key', (tester) async {
      final service = opening(names);
      final container = await pumpSelector(tester, service);

      expect(container.read(selectedCircleIdProvider), isNull);
      expect(container.read(selectedCircleProvider), isNull);
      expect(container.read(circlesProvider).hasValue, isFalse);
      expect(service.selectionWrites, isEmpty);
      expect(
        find.byKey(WidgetKeys.circleSelectorActive(_hex(hiking.nostrGroupId))),
        findsNothing,
      );
      expect(find.byKey(WidgetKeys.circleSelectedAttentionDot), findsNothing);
      expect(find.byKey(WidgetKeys.circleAttentionCue), findsNothing);
    });

    testWidgets('opened, its row carries the check and still cannot be '
        'chosen', (tester) async {
      final service = opening(names);
      final container = await pumpSelector(tester, service);
      await openPanel(tester);

      expect(find.byIcon(LucideIcons.check), findsOneWidget);
      await tester.tap(find.text('Family'));
      await tester.pump();

      expect(container.read(selectedCircleIdProvider), isNull);
      expect(service.selectionWrites, isEmpty);
    });
  });

  group('the list answers', () {
    final names = CircleNamesKnown(const ['Family', 'Hiking'], selected: 1);

    testWidgets('with data: the list is on screen in the next frame, with no '
        'spinner between', (tester) async {
      final service = opening(names)
        ..storedSelection = CircleChosen(hiking.mlsGroupId);
      await pumpSelector(tester, service);

      await listAnswers(tester);

      expect(find.byType(CircularProgressIndicator), findsNothing);
      expect(find.text(_stillLoading), findsNothing);
      expect(
        find.byKey(WidgetKeys.circleSelectorActive(_hex(hiking.nostrGroupId))),
        findsOneWidget,
      );
      // The same row, where it was: the name did not move.
      expect(find.text('Hiking'), findsOneWidget);
    });

    testWidgets('with data that differs from the names: the list wins', (
      tester,
    ) async {
      // The open ended the circle that was selected, and renamed the other.
      final renamed = TestCircleFactory.createCircle(
        mlsGroupId: [1, 1],
        nostrGroupId: [1, 9],
        displayName: 'Home',
      );
      final service = opening(names, circles: [renamed])
        ..storedSelection = const NoCircleChosen();
      await pumpSelector(tester, service);
      expect(find.text('Hiking'), findsOneWidget);

      await listAnswers(tester);
      expect(find.text('Hiking'), findsNothing);
      expect(find.text('Select a circle'), findsOneWidget);

      await openPanel(tester);
      expect(find.text('Home'), findsOneWidget);
      expect(find.text('Family'), findsNothing);
      expect(find.text('Hiking'), findsNothing);
      expect(find.text('New Circle'), findsOneWidget);
    });

    testWidgets('with no circles: only now does the selector say so', (
      tester,
    ) async {
      final service = opening(names, circles: []);
      await pumpSelector(tester, service);

      await listAnswers(tester);

      expect(find.text('Hiking'), findsNothing);
      expect(find.text('Select a circle'), findsOneWidget);
      expect(find.byType(CircularProgressIndicator), findsNothing);
    });

    testWidgets('with a failure and no list to keep: the failure is shown, '
        'not the names', (tester) async {
      final service = opening(names)..shouldThrowOnGetCircles = true;
      await pumpSelector(tester, service);
      expect(find.text('Hiking'), findsOneWidget);

      await listAnswers(tester);
      await tester.pump();

      expect(find.text('Failed to load circles'), findsOneWidget);
      expect(find.text('Hiking'), findsNothing);
      expect(find.text(_stillLoading), findsNothing);
      expect(find.byType(CircularProgressIndicator), findsNothing);
    });

    testWidgets('with a failure while the panel of names is open: the panel '
        'is closed, and is not open again when the list arrives', (
      tester,
    ) async {
      final service = opening(names)..shouldThrowOnGetCircles = true;
      final container = await pumpSelector(tester, service);
      await openPanel(tester);
      expect(container.read(circleDropdownOpenProvider), isTrue);

      await listAnswers(tester);
      await tester.pump();

      expect(find.text('Failed to load circles'), findsOneWidget);
      expect(
        container.read(circleDropdownOpenProvider),
        isFalse,
        reason:
            'no trigger is left on screen to close it, and the sheet dims '
            'its content for as long as it is open',
      );

      service
        ..shouldThrowOnGetCircles = false
        ..getVisibleCirclesGate = null;
      container.invalidate(circlesProvider);
      await tester.pump();
      await tester.idle();
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 400));

      expect(find.byIcon(LucideIcons.chevronDown), findsOneWidget);
      expect(find.text('New Circle'), findsNothing);
    });

    testWidgets('a re-read that fails keeps the list, and the names are not '
        'read again', (tester) async {
      final service = opening(names)
        ..storedSelection = CircleChosen(hiking.mlsGroupId);
      final container = await pumpSelector(tester, service);
      await listAnswers(tester);

      service
        ..getVisibleCirclesGate = null
        ..shouldThrowOnGetCircles = true;
      container.invalidate(circlesProvider);
      await tester.pump();
      await tester.pump();

      expect(container.read(circlesProvider).hasError, isTrue);
      expect(
        find.byKey(WidgetKeys.circleSelectorActive(_hex(hiking.nostrGroupId))),
        findsOneWidget,
      );
      expect(find.byType(CircularProgressIndicator), findsNothing);
      expect(find.text(_stillLoading), findsNothing);
      expect(service.namesPreviewReads, 1);
    });

    testWidgets('a re-read under way never brings the names back', (
      tester,
    ) async {
      final service = opening(names)
        ..storedSelection = CircleChosen(hiking.mlsGroupId);
      final container = await pumpSelector(tester, service);
      await listAnswers(tester);

      final reread = Completer<void>();
      service.getVisibleCirclesGate = reread.future;
      container.invalidate(circlesProvider);
      await tester.pump();
      await tester.pump();

      expect(container.read(circlesProvider).isLoading, isTrue);
      expect(find.byType(CircularProgressIndicator), findsNothing);
      expect(find.text(_stillLoading), findsNothing);
      expect(service.namesPreviewReads, 1);
      reread.complete();
      await tester.pump();
    });
  });

  group('input while the panel is in motion', () {
    final names = CircleNamesKnown(const ['Family', 'Hiking']);

    double panelExtent(WidgetTester tester) =>
        tester.getSize(find.byType(SizeTransition)).height;

    /// How far the panel's one motion has come, 0 to 1.
    double panelProgress(WidgetTester tester) => tester
        .widget<SizeTransition>(find.byType(SizeTransition))
        .sizeFactor
        .value;

    testWidgets('the list arriving mid-opening does not restart the motion, '
        'and a tap on a real row lands at once', (tester) async {
      final service = opening(names)..storedSelection = const NoCircleChosen();
      final container = await pumpSelector(tester, service);

      await tester.tap(find.byIcon(LucideIcons.chevronDown));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 120));
      final before = panelProgress(tester);
      expect(before, inExclusiveRange(0, 1));

      // The list answers while the panel is still arriving. No time passes:
      // the motion is where it was, neither begun again nor jumped to its
      // end.
      await listAnswers(tester);
      expect(container.read(circleDropdownOpenProvider), isTrue);
      expect(panelProgress(tester), before);
      final row = find.byKey(WidgetKeys.circleTile(_hex(family.nostrGroupId)));
      expect(row, findsOneWidget);

      // No frame is waited for: the row is real the moment it is there.
      await tester.tap(row);
      expect(container.read(selectedCircleIdProvider), family.mlsGroupId);
      await tester.pumpAndSettle();

      expect(service.selectionWrites, [family.mlsGroupId]);
      expect(container.read(circleDropdownOpenProvider), isFalse);
      expect(
        find.byKey(WidgetKeys.circleSelectorActive(_hex(family.nostrGroupId))),
        findsOneWidget,
      );
    });

    testWidgets('a panel opened on the names stays open on the list', (
      tester,
    ) async {
      final service = opening(names)..storedSelection = const NoCircleChosen();
      await pumpSelector(tester, service);
      await openPanel(tester);
      final settled = panelExtent(tester);

      await listAnswers(tester);

      // The rows are where they were; "New Circle" is added below them.
      expect(panelExtent(tester), greaterThan(settled));
      expect(
        find.byKey(WidgetKeys.circleTile(_hex(hiking.nostrGroupId))),
        findsOneWidget,
      );
      expect(find.text('New Circle'), findsOneWidget);
    });

    testWidgets('a tap on the trigger mid-opening closes the panel of names', (
      tester,
    ) async {
      final container = await pumpSelector(tester, opening(names));

      await tester.tap(find.byIcon(LucideIcons.chevronDown));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 120));
      await tester.tap(find.byIcon(LucideIcons.chevronDown));
      expect(container.read(circleDropdownOpenProvider), isFalse);
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 400));

      expect(find.text('Family'), findsNothing);
    });
  });
}
