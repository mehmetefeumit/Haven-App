// Copy accuracy for what the Relays page says about an empty relay list.
//
// Two promises the code keeps, and nothing wider:
//
// * Haven refuses to remove the last relay of a list
//   (`storage_relay_prefs.rs` `remove_user_relay`,
//   `remove_user_relay_blocks_last_in_category`). It does not keep a list from
//   being empty: a failed seed leaves one empty, which is when the "no relays"
//   note shows. So the info panels promise the refusal, never that Haven
//   "always keeps" a relay.
// * The "no relays" note is one note for every empty list, the Inbox and the
//   KeyPackage list both included (`_HoldNotes` shows each hold once), so it
//   never says exactly one list is empty.
// * "When you remove a relay, Haven asks it to delete your old list": a relay
//   dropped from the Inbox or KeyPackage list — removed, or reset away — is
//   sent the list deletion the relay-preferences service built for it, before
//   it is disconnected. The sentence is checked against the notifiers'
//   behaviour, so it reddens when that request stops being sent; it promises
//   that request, not that it is the only one, so exactly what a removal
//   publishes is pinned in `relay_preferences_provider_test.dart`. What the
//   deletion names is proved at the socket in `api.rs` (one name, split for
//   width): the_removal_scrub_deletes_the_last_published_list_at_the_dropped_
//   relay_only_via_real_ffi.
//
// Each banned claim is proved non-vacuous against a FROZEN copy of the
// sentence that made it, never a live ARB value. English only: no other
// locale carries these keys yet.
@TestOn('vm')
library;

import 'package:flutter/widgets.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:haven/l10n/app_localizations.dart';
import 'package:haven/src/providers/identity_provider.dart';
import 'package:haven/src/providers/relay_preferences_provider.dart';
import 'package:haven/src/providers/service_providers.dart';
import 'package:haven/src/services/identity_service.dart';
import 'package:haven/src/services/relay_preferences_service.dart';

import '../mocks/mock_relay_preferences_service.dart';
import '../mocks/mock_relay_service.dart';

class _FakeIdentityNotifier extends IdentityNotifier {
  @override
  Future<Identity?> build() async => null;

  @override
  Future<List<int>> getSecretBytes() async => List<int>.filled(32, 7);
}

void main() {
  final l10n = lookupAppLocalizations(const Locale('en'));

  group('the info panels promise the refusal, not a list never empty', () {
    final standing = RegExp(r'\balways keeps\b', caseSensitive: false);
    final refusal = RegExp(
      r"\bwon't let you remove the last relay\b",
      caseSensitive: false,
    );
    const frozen =
        'You can add or remove relays. Haven always keeps at least one. Every '
        'relay on this list is public: anyone can see it in your relay list. '
        'When you remove a relay, Haven asks it to delete your old relay list.';

    test('the banned claim matches the copy that made it', () {
      expect(standing.hasMatch(frozen), isTrue);
      expect(refusal.hasMatch(frozen), isFalse);
    });

    for (final (name, text) in [
      ('relaySettingsInboxInfoActions', l10n.relaySettingsInboxInfoActions),
      (
        'relaySettingsKeyPackageInfoActions',
        l10n.relaySettingsKeyPackageInfoActions,
      ),
    ]) {
      test(name, () {
        expect(text, isNot(matches(standing)));
        expect(text, matches(refusal));
      });
    }
  });

  test('the no-relays note is true when both lists are empty', () {
    final oneList = RegExp(
      r'\bone of your lists\b|\bits\b',
      caseSensitive: false,
    );
    const frozen =
        'One of your lists above has no relays, so Haven has nowhere to '
        'publish it. Restore its defaults to publish it again.';
    expect(oneList.hasMatch(frozen), isTrue);
    expect(l10n.relaySettingsHeldNoRelays, isNot(matches(oneList)));
  });

  group('the info panels promise a deletion request Haven sends', () {
    final promise = RegExp(
      r'\bWhen you remove a relay, Haven asks it to delete your old '
      r'(relay )?list\.',
    );
    // One of the mock's defaults, so a reset drops only the other relay.
    const kept = 'wss://default-a';
    const dropped = 'wss://dropped.example.com';

    for (final (name, text, category) in [
      (
        'relaySettingsInboxInfoActions',
        l10n.relaySettingsInboxInfoActions,
        RelayCategory.inbox,
      ),
      (
        'relaySettingsKeyPackageInfoActions',
        l10n.relaySettingsKeyPackageInfoActions,
        RelayCategory.keyPackage,
      ),
    ]) {
      for (final (how, edit)
          in <(String, Future<void> Function(RelayCategoryNotifier))>[
            ('a removal', (notifier) => notifier.removeRelay(dropped)),
            ('a reset', (notifier) => notifier.wipeAndReset()),
          ]) {
        test('$name, after $how', () async {
          expect(text, matches(promise));
          final prefs = MockRelayPreferencesService(
            initialRelays: {
              category: const [kept, dropped],
            },
          );
          final relays = MockRelayService();
          final c = ProviderContainer(
            overrides: [
              relayPreferencesServiceProvider.overrideWith(
                (ref) async => prefs,
              ),
              relayServiceProvider.overrideWithValue(relays),
              identityNotifierProvider.overrideWith(_FakeIdentityNotifier.new),
            ],
          );
          addTearDown(c.dispose);
          final inbox = category == RelayCategory.inbox;
          await c.read(
            inbox
                ? inboxRelaysProvider.future
                : keyPackageRelaysProvider.future,
          );

          await edit(
            inbox
                ? c.read(inboxRelaysProvider.notifier)
                : c.read(keyPackageRelaysProvider.notifier),
          );

          // The delivery is not waited for by the edit; it is here.
          await droppedRelaysRetired();

          expect(prefs.log.where((e) => e.startsWith('scrub:')), [
            'scrub:${category.name}:$dropped',
          ]);
          // The mock answers at once, so its two logs pair call by call.
          expect(
            [
              for (var i = 0; i < relays.publishedEvents.length; i++)
                (
                  relays.publishedEvents[i],
                  relays.publishEventRelayCalls[i].join(' '),
                ),
            ],
            contains(('{"kind":5,"scrub":true}', dropped)),
            reason: 'the list deletion is sent to the relay removed',
          );
          expect(
            relays.methodCalls.indexOf('publishEvent'),
            lessThan(relays.methodCalls.indexOf('disconnectRelay:$dropped')),
            reason: 'asked before the relay is let go',
          );
        });
      }
    }
  });
}
