/// How the provisional own marker — the operating system's cached position,
/// shown until the first fresh fix — says it is not that fix.
///
/// Three cues, none of them colour alone: a hollow ring where the fresh
/// marker is a solid dot, a visible age from a minute on, and a spoken label
/// that says "approximate" and how old.
library;

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:haven/l10n/app_localizations.dart';
import 'package:haven/src/widgets/map/user_location_marker.dart';

import '../../helpers/localized_app_harness.dart';

const Color _ink = Color(0xFF0A0A0A);
const Color _white = Color(0xFFFFFFFF);

Future<void> _pump(WidgetTester tester, Duration age) async {
  await pumpLocalized(
    tester,
    Scaffold(
      body: Center(
        // The tight box a map `Marker` lays its child out in.
        child: SizedBox.square(
          dimension: ProvisionalUserLocationMarker.extent,
          child: ProvisionalUserLocationMarker(age: age),
        ),
      ),
    ),
    settle: false,
  );
  await tester.pump();
}

AppLocalizations _l10n(WidgetTester tester) =>
    AppLocalizations.of(tester.element(find.byType(Scaffold)));

/// The circle decorations of [marker], outermost first.
List<BoxDecoration> _circles(WidgetTester tester, Type marker) => [
  for (final element
      in find
          .descendant(
            of: find.byType(marker),
            matching: find.byWidgetPredicate(
              (widget) => widget is DecoratedBox || widget is Container,
            ),
          )
          .evaluate())
    if (switch (element.widget) {
          DecoratedBox(:final decoration) => decoration,
          Container(:final decoration) => decoration,
          _ => null,
        }
        case final BoxDecoration decoration
        when decoration.shape == BoxShape.circle)
      decoration,
];

void main() {
  testWidgets('the spoken label says approximate, and how old', (tester) async {
    final handle = tester.ensureSemantics();
    for (final (age, expected) in [
      (
        const Duration(seconds: 40),
        'Your approximate location, from less than a minute ago',
      ),
      (
        const Duration(seconds: 100),
        'Your approximate location, from 1 minute ago',
      ),
      (
        const Duration(minutes: 7, seconds: 59),
        'Your approximate location, from 7 minutes ago',
      ),
    ]) {
      await _pump(tester, age);

      // Exactly this: the visible pill is not read a second time after it.
      expect(
        tester.getSemantics(find.byType(ProvisionalUserLocationMarker)).label,
        expected,
      );
    }
    handle.dispose();
  });

  testWidgets('it never speaks as the fresh marker does', (tester) async {
    await _pump(tester, const Duration(minutes: 3));
    final l10n = _l10n(tester);

    expect(
      tester.getSemantics(find.byType(ProvisionalUserLocationMarker)).label,
      isNot(l10n.userLocationMarkerSemantics),
    );
  });

  testWidgets('the shape differs from the fresh marker: a ring with a light '
      'centre, not a solid dot', (tester) async {
    await _pump(tester, const Duration(minutes: 3));
    final provisional = _circles(tester, ProvisionalUserLocationMarker);

    await pumpLocalized(
      tester,
      const Scaffold(body: Center(child: UserLocationMarker())),
      settle: false,
    );
    await tester.pump();
    final fresh = _circles(tester, UserLocationMarker);

    // Fresh: the innermost circle is filled with ink.
    expect(fresh.last.color, _ink);
    // Provisional: a white disc, and on it a ring that is only a stroke.
    expect(provisional.first.color, _white);
    expect(provisional.last.color, isNull);
    final ring = provisional.last.border! as Border;
    expect(ring.top.color, _ink);
    expect(ring.top.width, 3);
  });

  testWidgets(
    'the ring keeps the 26 dp of the fresh marker inside the marker box',
    (tester) async {
      await _pump(tester, const Duration(minutes: 3));

      final disc = find.descendant(
        of: find.byType(ProvisionalUserLocationMarker),
        matching: find.byType(Container),
      );
      expect(tester.getSize(disc.first), const Size.square(26));
      // Centred on the position the marker stands for.
      expect(
        tester.getCenter(disc.first),
        tester.getCenter(find.byType(ProvisionalUserLocationMarker)),
      );
    },
  );

  testWidgets('the age is on screen from one minute on, and not before', (
    tester,
  ) async {
    await _pump(tester, const Duration(seconds: 59));
    expect(find.byType(Text), findsNothing);

    await _pump(tester, const Duration(minutes: 1));
    expect(find.text(_l10n(tester).memberMarkerMinutesShort(1)), findsOne);

    await _pump(tester, const Duration(minutes: 29, seconds: 30));
    expect(find.text(_l10n(tester).memberMarkerMinutesShort(29)), findsOne);
  });

  testWidgets('nothing animates, now or later', (tester) async {
    await _pump(tester, const Duration(minutes: 3));
    expect(tester.hasRunningAnimations, isFalse);

    await tester.pump(const Duration(seconds: 2));
    expect(tester.hasRunningAnimations, isFalse);
  });

  test('every locale has the label for every age it can show, and none of '
      'them is the label of the fresh marker', () {
    for (final locale in AppLocalizations.supportedLocales) {
      final l10n = lookupAppLocalizations(locale);
      final labels = <String>{};
      // 0, 1 and 2 have forms of their own in several locales; 30 is the
      // oldest age the marker is drawn at.
      for (final minutes in [0, 1, 2, 3, 11, 21, 30]) {
        final label = l10n.userLocationMarkerApproximateSemantics(minutes);
        expect(label.trim(), isNotEmpty, reason: '$locale, $minutes');
        expect(label, isNot(contains('{')), reason: '$locale, $minutes');
        expect(
          label,
          isNot(l10n.userLocationMarkerSemantics),
          reason: '$locale, $minutes',
        );
        labels.add(label);
      }
      // "Under a minute", "one minute" and "several" must not collapse into
      // one sentence: the age is the point of the label.
      expect(labels.length, greaterThanOrEqualTo(3), reason: '$locale');
    }
  });
}
