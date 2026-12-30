// Copy accuracy for the English of the texts the MDK v0.24.0 migration wrote.
//
// Each sentence held here is one the code decides, so a reworded text or a
// changed rule must meet again:
//
//   1. "Allowed to restart sharing on its own" is ONE permission
//      (`backgroundSendsPermitted`), so it is worded the same wherever it is
//      named, and nothing promises background sending without it.
//   2. An unaccepted invitation is sent for `WELCOME_LIFE_SECS` at most, which
//      the texts round up to whole days, and what follows is a new invite.
//   3. A refusal for size, and a clock that recovered, claim no more than the
//      code knows: not that nothing left the phone, not that sharing works.
//
// English only: the vocabulary of a translation is its reviewer's.
@TestOn('vm')
library;

import 'dart:io';

import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:haven/l10n/app_localizations.dart';

const _permission = 'allowed to restart sharing on its own';

const _dayWords = {2: 'two', 3: 'three', 4: 'four', 5: 'five'};

void main() {
  final l = lookupAppLocalizations(const Locale('en'));

  final sentSoFar = <String, String>{
    for (final total in const [1, 3]) ...{
      'nameCircleCreatedSentSoFarSnack $total': l
          .nameCircleCreatedSentSoFarSnack('C', 0, total),
      'addMemberSentSoFar $total': l.addMemberSentSoFar(0, total, 'C'),
    },
  };

  test('background sending is promised only under the one permission', () {
    for (final MapEntry(:key, :value) in {
      ...sentSoFar,
      'sharingHealthBodyAwaitingRelays': l.sharingHealthBodyAwaitingRelays,
      'sharingHealthBodyAwaitsForeground': l.sharingHealthBodyAwaitsForeground,
      'relaySettingsLegendNotOnRelay': l.relaySettingsLegendNotOnRelay,
    }.entries) {
      expect(
        RegExp(
          'in the background when (it.s|Haven is) $_permission',
        ).allMatches(value),
        hasLength(1),
        reason: '$key: $value',
      );
    }
  });

  test('an invitation is said to be sent for as long as the core sends it', () {
    final source = File(
      '../haven-core/src/relay/runtime_transport.rs',
    ).readAsStringSync();
    final hours = int.parse(
      RegExp(
        r'const WELCOME_LIFE_SECS: u64 = (\d+) \* 3_600;',
      ).firstMatch(source)!.group(1)!,
    );
    final days = _dayWords[(hours / 24).ceil()];
    for (final MapEntry(:key, :value) in sentSoFar.entries) {
      expect(value, contains('for up to $days days,'), reason: key);
      expect(
        value,
        endsWith('joined by then, remove them and add them again.'),
        reason: '$key: the remedy comes last',
      );
    }
  });

  test('an invitation no longer sent is not said to be still sent', () {
    expect(l.changeNoteWelcomeOwed, isNot(contains('keeps sending')));
    expect(l.changeNoteWelcomeTooLarge, isNot(contains('keeps sending')));
  });

  test('a refusal for size does not say nothing was sent', () {
    for (final text in [
      l.addMemberCircleFull,
      l.addMemberCircleFullSeveral,
      l.changeNoteCircleFull,
    ]) {
      expect(text.toLowerCase(), isNot(contains('nothing was sent')));
      expect(text, matches(RegExp('[Nn]obody was added')));
    }
  });

  test('a recovered clock does not claim sharing or invitations work', () {
    expect(
      l.clockSkewResolvedAnnouncement.toLowerCase(),
      isNot(matches(RegExp('shar|location|invit|again'))),
    );
    expect(
      'Haven is sharing your location again.'.toLowerCase(),
      matches(RegExp('shar|location|invit|again')),
    );
  });

  test(
    'a refused rejoin promises no quick end and says who made the change',
    () {
      final text = l.invitationOwnChangeUnresolvedError;
      expect(text, isNot(matches(RegExp('soon|moment|shortly|try again'))));
      expect(text, contains('this phone made'));
      expect(text, contains('Your invitation is kept.'));
    },
  );

  test('the KeyPackage clock line stays conditional', () {
    expect(
      l.relaySettingsLegendKeyPackageClock,
      allOf(startsWith('If '), contains('may not be able to invite you')),
    );
  });
}
