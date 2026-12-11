/// A circle list that cannot be read is never shown as "no circles".
///
/// The empty state invites the user to create a circle; shown for a list that
/// failed to load, it tells someone with circles that they have none.
library;

import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:haven/l10n/app_localizations.dart';
import 'package:haven/src/pages/circles/circles_page.dart';
import 'package:haven/src/providers/circles_provider.dart';
import 'package:haven/src/providers/identity_provider.dart';
import 'package:haven/src/services/circle_service.dart';

Future<void> _pump(
  WidgetTester tester,
  Future<List<Circle>> Function() circles,
) async {
  await tester.pumpWidget(
    ProviderScope(
      overrides: [
        identityProvider.overrideWith((ref) async => null),
        circlesProvider.overrideWith((ref) => circles()),
      ],
      child: const MaterialApp(
        localizationsDelegates: AppLocalizations.localizationsDelegates,
        supportedLocales: AppLocalizations.supportedLocales,
        home: CirclesPage(),
      ),
    ),
  );
  await tester.pumpAndSettle();
}

void main() {
  testWidgets('a list that cannot be read says so, in fixed copy', (
    tester,
  ) async {
    await _pump(
      tester,
      () async => throw const CircleServiceException('group 0a1b2c failed'),
    );

    expect(find.text('Could not load circles'), findsOneWidget);
    expect(find.text('No Circles Yet'), findsNothing);
    expect(find.textContaining('0a1b2c'), findsNothing);
  });

  testWidgets('a list read with no circle in it is the empty state', (
    tester,
  ) async {
    await _pump(tester, () async => const []);

    expect(find.text('No Circles Yet'), findsOneWidget);
    expect(find.text('Could not load circles'), findsNothing);
  });
}
