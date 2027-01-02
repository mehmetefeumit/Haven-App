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
      // What is left of the text names the background only to say what
      // happened there or does not.
      final rest = value
          .replaceAll(
            RegExp('in the background when (it.s|Haven is) $_permission'),
            '',
          )
          .replaceAll('changed while Haven was in the background', '')
          .replaceAll('isn’t shared in the background', '');
      expect(rest, isNot(contains('background')), reason: '$key: $value');
    }
    for (final MapEntry(:key, :value) in {
      'changeNoteWelcomeOwed': l.changeNoteWelcomeOwed,
      'changeNoteWelcomeTooLarge': l.changeNoteWelcomeTooLarge,
      'changeNoteCircleFull': l.changeNoteCircleFull,
      'invitationOwnChangeUnresolvedError':
          l.invitationOwnChangeUnresolvedError,
      'relaySettingsLegendKeyPackageClock':
          l.relaySettingsLegendKeyPackageClock,
      'sharingHealthRepairScheduled': l.sharingHealthRepairScheduled,
      'sharingHealthBodyRelaysRequireAuth':
          l.sharingHealthBodyRelaysRequireAuth,
    }.entries) {
      expect(value, isNot(contains('background')), reason: '$key: $value');
    }
  });

  test('the permission is the one the descriptions define', () {
    // A condition added to or dropped from either platform's answer changes
    // what the term means: the definition in five `@` descriptions of
    // `app_en.arb`, and every translation of it, must follow.
    String squeezed(String path) =>
        File(path).readAsStringSync().replaceAll(RegExp(r'\s+'), ' ');
    expect(
      squeezed(
        'android/app/src/main/kotlin/com/oblivioustech/haven/ResumeRule.kt',
      ),
      contains(
        'fun backgroundSendsPermitted( stop: StopVerdict, '
        'serviceStopped: Boolean, sharingOn: Boolean, '
        'disclosureCurrent: Boolean, locationGranted: Boolean, '
        'backgroundRequired: Boolean, backgroundGranted: Boolean, '
        '): Boolean = stop == StopVerdict.NONE && !serviceStopped && '
        'sharingOn && resumeCauses(disclosureCurrent, locationGranted, '
        'backgroundRequired, backgroundGranted) == 0 ',
      ),
    );
    final ios = squeezed('ios/Runner/HavenBackgroundSessionHandler.swift');
    expect(
      ios,
      contains(
        'static func backgroundSendsPermitted() -> Bool { '
        'CLLocationManager().authorizationStatus == .authorizedAlways && '
        'resumeConsented() }',
      ),
    );
    expect(
      ios,
      contains(
        'return defaults.bool(forKey: kBgSharingKey) '
        '&& defaults.bool(forKey: kFgDisclosureKey) '
        '&& defaults.bool(forKey: kBgDisclosureKey) '
        '&& defaults.integer(forKey: kBgDisclosureVersionKey) >= '
        'kBgDisclosureResumeVersion }',
      ),
    );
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

  test('a too-large invitation is not to be made again as it stands', () {
    // The same relays refuse the same size again: the invited person's relays
    // change first, and only then is a new invitation worth making.
    expect(
      l.changeNoteWelcomeTooLarge,
      matches(
        RegExp(
          'Adding them again won’t help on its own. '
          'First, they need .* on a relay that accepts larger messages. '
          r'Then you can remove them and add them again\.$',
        ),
      ),
    );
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
      // Nothing joins until the user accepts again.
      expect(text, endsWith('You can accept it later.'));
      expect(text, isNot(contains('Haven')));
    },
  );

  test('the KeyPackage clock line stays conditional', () {
    expect(
      l.relaySettingsLegendKeyPackageClock,
      allOf(startsWith('If '), contains('may not be able to invite you')),
    );
  });
}
