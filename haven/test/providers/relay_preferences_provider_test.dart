/// Tests for the relay preferences notifiers.
///
/// Covers self-healing seed in `build()`, the mutation methods (add /
/// remove / restore / wipe), and the invalidation chain that triggers
/// downstream republish when the user mutates a list.
library;

import 'dart:async';

import 'package:flutter/widgets.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:haven/src/constants/relays.dart';
import 'package:haven/src/providers/identity_provider.dart';
import 'package:haven/src/providers/relay_preferences_provider.dart';
import 'package:haven/src/providers/relay_status_provider.dart';
import 'package:haven/src/providers/service_providers.dart';
import 'package:haven/src/rust/api.dart' show DeviceClockComplaintFfi;
import 'package:haven/src/services/clock_skew_detector.dart' show ClockedSend;
import 'package:haven/src/services/identity_service.dart';
import 'package:haven/src/services/relay_preferences_service.dart';
import 'package:haven/src/services/relay_service.dart';

import '../helpers/log_capture.dart';

import '../mocks/mock_relay_preferences_service.dart';
import '../mocks/mock_relay_service.dart';

/// Minimal identity notifier that returns a fixed 32-byte secret without
/// touching the real identity service, so the best-effort removal scrub has
/// a working secret key to sign its NIP-09 deletion.
class _FakeIdentityNotifier extends IdentityNotifier {
  @override
  Future<Identity?> build() async => null;

  @override
  Future<List<int>> getSecretBytes() async => List<int>.filled(32, 7);
}

AsyncNotifierProvider<AsyncNotifier<List<String>>, List<String>> _listOf(
  RelayCategory category,
) => switch (category) {
  RelayCategory.inbox => inboxRelaysProvider,
  RelayCategory.keyPackage => keyPackageRelaysProvider,
  RelayCategory.profile => profileRelaysProvider,
};

void main() {
  late MockRelayPreferencesService mock;
  late MockRelayService mockRelayService;
  late ProviderContainer container;

  setUp(() {
    mock = MockRelayPreferencesService();
    mockRelayService = MockRelayService();
    container = ProviderContainer(
      overrides: [
        relayPreferencesServiceProvider.overrideWith((ref) async => mock),
        relayServiceProvider.overrideWithValue(mockRelayService),
      ],
    );
    addTearDown(container.dispose);
  });

  group('InboxRelaysNotifier', () {
    test('self-heals empty storage by seeding defaults', () async {
      final list = await container.read(inboxRelaysProvider.future);
      expect(mock.didSeed, isTrue);
      expect(list, isNotEmpty);
    });

    test('a failed seed falls back to the inbox defaults, never a relay '
        'that gates gift-wrap reads', () async {
      final failing = MockRelayPreferencesService(seedThrows: true);
      final c = ProviderContainer(
        overrides: [
          relayPreferencesServiceProvider.overrideWith((ref) async => failing),
          relayServiceProvider.overrideWithValue(MockRelayService()),
        ],
      );
      addTearDown(c.dispose);
      final inbox = await c.read(inboxRelaysProvider.future);
      expect(failing.didSeed, isTrue);
      expect(inbox, fallbackDefaultInboxRelays);
      expect(inbox, isNot(contains('wss://relay.damus.io')));
      // The KeyPackage list keeps the account seed, which that relay serves.
      expect(
        await c.read(keyPackageRelaysProvider.future),
        fallbackDefaultRelays,
      );
      expect(fallbackDefaultRelays, contains('wss://relay.damus.io'));
    });

    test('returns existing list without seeding when not empty', () async {
      final pre = MockRelayPreferencesService(
        initialRelays: const {
          RelayCategory.inbox: ['wss://existing.example.com'],
          RelayCategory.keyPackage: ['wss://kp.example.com'],
        },
      );
      final c = ProviderContainer(
        overrides: [
          relayPreferencesServiceProvider.overrideWith((ref) async => pre),
          relayServiceProvider.overrideWithValue(MockRelayService()),
        ],
      );
      addTearDown(c.dispose);
      final list = await c.read(inboxRelaysProvider.future);
      expect(pre.didSeed, isFalse);
      expect(list, ['wss://existing.example.com']);
    });

    test('addRelay rebuilds what is built from the inbox list', () async {
      container.listen(relayStatusProvider, (_, _) {});
      await container.read(inboxRelaysProvider.future);
      await container.read(keyPackageRelaysProvider.future);
      final statusBefore = container.read(relayStatusProvider);
      final pollerMarker = container.read(invitationInvalidatorProvider);
      final publisherMarker = container.read(
        keyPackagePublisherInvalidatorProvider,
      );
      final notifier = container.read(inboxRelaysProvider.notifier);
      await notifier.addRelay('wss://added.example.com');
      final after = await container.read(inboxRelaysProvider.future);
      expect(after, contains('wss://added.example.com'));
      // A marker that is invalidated rather than advanced rebuilds to the same
      // 0, and nothing watching it rebuilds.
      final statusAfter = container.read(relayStatusProvider);
      expect(
        statusBefore.relays.map((r) => r.relayUrl),
        isNot(contains('wss://added.example.com')),
      );
      expect(
        statusAfter.relays.map((r) => r.relayUrl),
        contains('wss://added.example.com'),
      );
      expect(
        container.read(invitationInvalidatorProvider),
        greaterThan(pollerMarker),
      );
      expect(
        container.read(keyPackagePublisherInvalidatorProvider),
        greaterThan(publisherMarker),
      );
    });

    test('removeRelay refuses to delete the last relay', () async {
      final pre = MockRelayPreferencesService(
        initialRelays: const {
          RelayCategory.inbox: ['wss://only.example.com'],
          RelayCategory.keyPackage: [
            'wss://x.example.com',
            'wss://y.example.com',
          ],
        },
      );
      final c = ProviderContainer(
        overrides: [
          relayPreferencesServiceProvider.overrideWith((ref) async => pre),
          relayServiceProvider.overrideWithValue(MockRelayService()),
        ],
      );
      addTearDown(c.dispose);
      await c.read(inboxRelaysProvider.future);
      expect(
        () => c
            .read(inboxRelaysProvider.notifier)
            .removeRelay('wss://only.example.com'),
        throwsA(isA<RelayValidationError>()),
      );
    });

    test('removeRelay disconnects the relay on success', () async {
      final pre = MockRelayPreferencesService(
        initialRelays: const {
          RelayCategory.inbox: ['wss://a.example.com', 'wss://b.example.com'],
          RelayCategory.keyPackage: [],
        },
      );
      final mockRelay = MockRelayService();
      final c = ProviderContainer(
        overrides: [
          relayPreferencesServiceProvider.overrideWith((ref) async => pre),
          relayServiceProvider.overrideWithValue(mockRelay),
        ],
      );
      addTearDown(c.dispose);
      await c.read(inboxRelaysProvider.future);
      final removed = await c
          .read(inboxRelaysProvider.notifier)
          .removeRelay('wss://b.example.com');
      expect(removed, isTrue);
      // Disconnect now goes through RelayService, not the prefs service, once
      // the removal's detached retirement ends.
      await droppedRelaysRetired();
      expect(
        mockRelay.methodCalls,
        contains('disconnectRelay:wss://b.example.com'),
      );
    });

    test('restoreDefaults preserves existing custom entries', () async {
      final pre = MockRelayPreferencesService(
        initialRelays: const {
          RelayCategory.inbox: ['wss://custom.example.com'],
          RelayCategory.keyPackage: ['wss://kp.example.com'],
        },
      );
      final c = ProviderContainer(
        overrides: [
          relayPreferencesServiceProvider.overrideWith((ref) async => pre),
          relayServiceProvider.overrideWithValue(MockRelayService()),
        ],
      );
      addTearDown(c.dispose);
      await c.read(inboxRelaysProvider.future);
      await c.read(inboxRelaysProvider.notifier).restoreDefaults();
      final after = await c.read(inboxRelaysProvider.future);
      expect(after, contains('wss://custom.example.com'));
      expect(after, contains('wss://default-a'));
    });

    test('wipeAndReset removes user customizations', () async {
      final pre = MockRelayPreferencesService(
        initialRelays: const {
          RelayCategory.inbox: ['wss://custom.example.com'],
          RelayCategory.keyPackage: ['wss://kp.example.com'],
        },
      );
      final c = ProviderContainer(
        overrides: [
          relayPreferencesServiceProvider.overrideWith((ref) async => pre),
          relayServiceProvider.overrideWithValue(MockRelayService()),
        ],
      );
      addTearDown(c.dispose);
      await c.read(inboxRelaysProvider.future);
      await c.read(inboxRelaysProvider.notifier).wipeAndReset();
      final after = await c.read(inboxRelaysProvider.future);
      expect(after, isNot(contains('wss://custom.example.com')));
    });
  });

  group('KeyPackageRelaysNotifier', () {
    test('addRelay rebuilds what is built from the KeyPackage list', () async {
      container.listen(relayStatusProvider, (_, _) {});
      await container.read(inboxRelaysProvider.future);
      await container.read(keyPackageRelaysProvider.future);
      final statusBefore = container.read(relayStatusProvider);
      final publisherMarker = container.read(
        keyPackagePublisherInvalidatorProvider,
      );
      await container
          .read(keyPackageRelaysProvider.notifier)
          .addRelay('wss://kp-added.example.com');
      final statusAfter = container.read(relayStatusProvider);
      expect(
        statusBefore.relays.map((r) => r.relayUrl),
        isNot(contains('wss://kp-added.example.com')),
      );
      expect(
        statusAfter.relays.map((r) => r.relayUrl),
        contains('wss://kp-added.example.com'),
      );
      expect(
        container.read(keyPackagePublisherInvalidatorProvider),
        greaterThan(publisherMarker),
      );
    });
  });

  // "When you remove a relay, Haven asks it to delete your old list": every
  // relay a published list drops — by a removal or by "Restore defaults" — is
  // sent the deletion, then disconnected unless it is on a list again. The
  // deletion is BUILT before the smaller list is republished, so it names the
  // stale list; it is DELIVERED without holding the edit, which returns, and
  // republishes, while a dead relay is still being asked. A relay that will
  // not take it never blocks the edit.
  for (final category in publishableRelayCategories) {
    group('retiring a dropped ${category.name} relay', () {
      const keep = 'wss://default-a';
      const dropA = 'wss://custom-a.example.com';
      const dropB = 'wss://custom-b.example.com';
      const deletion = '{"kind":5,"scrub":true}';
      final other = category == RelayCategory.inbox
          ? RelayCategory.keyPackage
          : RelayCategory.inbox;
      late MockRelayPreferencesService prefs;
      late MockRelayService relays;
      late ProviderContainer c;

      setUp(() async {
        prefs = MockRelayPreferencesService(
          initialRelays: {
            category: const [keep, dropA, dropB],
          },
        );
        relays = MockRelayService();
        c = ProviderContainer(
          overrides: [
            relayPreferencesServiceProvider.overrideWith((ref) async => prefs),
            relayServiceProvider.overrideWithValue(relays),
            identityNotifierProvider.overrideWith(_FakeIdentityNotifier.new),
          ],
        );
        addTearDown(c.dispose);
        // A retirement outlives its container; none may leak into the next
        // test's `droppedRelaysRetired`.
        addTearDown(() async {
          final gate = relays.publishEventGate;
          if (gate != null && !gate.isCompleted) gate.complete();
          await droppedRelaysRetired();
        });
        // The republish is driven by this marker: recording its bump in both
        // logs orders it against the scrub's build and the relay calls.
        c.listen(keyPackagePublisherInvalidatorProvider, (_, _) {
          relays.methodCalls.add('republish');
          prefs.log.add('republish');
        });
        await c.read(_listOf(category).future);
      });

      RelayCategoryNotifier notifier() => switch (category) {
        RelayCategory.inbox => c.read(inboxRelaysProvider.notifier),
        RelayCategory.keyPackage => c.read(keyPackageRelaysProvider.notifier),
        RelayCategory.profile => throw StateError('never published'),
      };

      Iterable<String> disconnects() =>
          relays.methodCalls.where((e) => e.startsWith('disconnectRelay:'));

      /// Which complaints stand after [edit], of one of each kind.
      Future<Set<ClockedSend>> standingAfter(Future<void> edit) async {
        await edit;
        final detector = c.read(clockSkewDetectorProvider);
        return {
          for (final send in ClockedSend.values)
            if (detector.complaintAbout(send) != null) send,
        };
      }

      void blameTheClockForAll() {
        for (final send in ClockedSend.values) {
          c
              .read(clockSkewDetectorProvider)
              .recordRelayRejection(send, DeviceClockComplaintFfi.ahead);
        }
      }

      for (final wipe in [false, true]) {
        test(
          '${wipe ? 'a reset' : 'a removal'} drops the clock complaint about '
          'what that relay was sent, and no other',
          () async {
            blameTheClockForAll();
            expect(
              await standingAfter(
                wipe
                    ? notifier().wipeAndReset()
                    : notifier().removeRelay(dropA),
              ),
              {
                ClockedSend.location,
                ClockedSend.change,
                if (category == RelayCategory.inbox) ...{
                  ClockedSend.keyPackage,
                  ClockedSend.keyPackageRelayList,
                } else
                  ClockedSend.inboxRelayList,
              },
            );
          },
        );
      }

      test('adding a relay leaves every clock complaint: the one that refused '
          'is still on the list', () async {
        blameTheClockForAll();
        expect(
          await standingAfter(notifier().addRelay('wss://new.example.com')),
          ClockedSend.values.toSet(),
        );
      });

      test('a removal builds the deletion, republishes without waiting for '
          'the relay, and disconnects it once the deletion settles', () async {
        relays.publishEventGate = Completer<void>();

        expect(await notifier().removeRelay(dropA), isTrue);

        expect(
          prefs.log.where((e) => e.startsWith('scrub:') || e == 'republish'),
          ['scrub:${category.name}:$dropA', 'republish'],
          reason: 'the deletion is built before the new list exists',
        );
        expect(relays.publishEventRelayCalls, [
          [dropA],
        ]);
        expect(relays.methodCalls, [
          'publishEvent',
          'republish',
        ], reason: 'the relay is still being asked, so it keeps its socket');

        relays.publishEventGate!.complete();
        await droppedRelaysRetired();

        expect(relays.publishedEvents, [deletion]);
        expect(relays.methodCalls, [
          'publishEvent',
          'republish',
          'disconnectRelay:$dropA',
        ]);
      });

      test('a reset builds one deletion for every relay it drops, '
          'republishes without waiting, then disconnects each', () async {
        relays.publishEventGate = Completer<void>();

        await notifier().wipeAndReset();

        expect(await c.read(_listOf(category).future), isNot(contains(dropA)));
        expect(
          prefs.log.where((e) => e.startsWith('scrub:') || e == 'republish'),
          ['scrub:${category.name}:$dropA,$dropB', 'republish'],
          reason: 'the deletion is built before the new list exists',
        );
        expect(relays.publishEventRelayCalls, [
          [dropA, dropB],
        ]);
        expect(relays.methodCalls, ['publishEvent', 'republish']);

        relays.publishEventGate!.complete();
        await droppedRelaysRetired();

        expect(relays.publishedEvents, [deletion]);
        expect(relays.methodCalls, [
          'publishEvent',
          'republish',
          'disconnectRelay:$dropA',
          'disconnectRelay:$dropB',
        ]);
      });

      test('a deletion no relay takes still ends in the disconnect, and '
          'nothing escapes or names a relay in the log', () async {
        final logs = LogCapture.install();
        // The reset drops only dropB: the removal took dropA first.
        for (final (edit, dropped) in <(Future<void> Function(), String)>[
          (() => notifier().removeRelay(dropA), dropA),
          (() => notifier().wipeAndReset(), dropB),
        ]) {
          final gate = relays.publishEventGate = Completer<void>();
          relays.methodCalls.clear();

          await edit();
          expect(relays.methodCalls, ['publishEvent', 'republish']);

          gate.completeError(
            const RelayServiceException('no relay took it: $dropA $dropB'),
          );
          await droppedRelaysRetired();

          expect(
            await c.read(_listOf(category).future),
            isNot(contains(dropped)),
          );
          expect(relays.methodCalls, [
            'publishEvent',
            'republish',
            'disconnectRelay:$dropped',
          ]);
        }
        logs
          ..assertContains('Relay removal scrub failed (best-effort)')
          ..assertNoNeedles([dropA, dropB, 'no relay took it']);
      });

      test('a relay put back on either list before its deletion settles '
          'keeps its socket', () async {
        relays.publishEventGate = Completer<void>();
        expect(await notifier().removeRelay(dropA), isTrue);
        await notifier().addRelay(dropA);
        relays.publishEventGate!.complete();
        await droppedRelaysRetired();
        expect(disconnects(), isEmpty);

        relays.publishEventGate = Completer<void>();
        await notifier().wipeAndReset();
        // Listed on the other published list meanwhile.
        await prefs.addRelay(other, dropB);
        relays.publishEventGate!.complete();
        await droppedRelaysRetired();

        expect(disconnects(), [
          'disconnectRelay:$dropA',
        ], reason: 'only the relay on neither list is let go');
      });

      test('when the lists cannot be read again, every dropped relay is '
          'disconnected', () async {
        relays.publishEventGate = Completer<void>();
        await notifier().wipeAndReset();
        await prefs.addRelay(other, dropA);
        prefs.listThrowsFor.add(other);
        relays.publishEventGate!.complete();
        await droppedRelaysRetired();

        expect(disconnects(), [
          'disconnectRelay:$dropA',
          'disconnectRelay:$dropB',
        ]);
      });

      test('a dropped lookup relay keeps its socket, the republish of both '
          'lists being sent there too, even when the lists cannot be read '
          'again', () async {
        final lookup = discoveryRelays.first;
        await prefs.addRelay(category, lookup);
        expect(await notifier().removeRelay(lookup), isTrue);
        await droppedRelaysRetired();
        expect(relays.publishEventRelayCalls, [
          [lookup],
        ], reason: 'premise: the lookup relay is sent the deletion');
        expect(disconnects(), isEmpty);

        await prefs.addRelay(category, lookup);
        relays.publishEventGate = Completer<void>();
        await notifier().wipeAndReset();
        prefs.listThrowsFor.add(other);
        relays.publishEventGate!.complete();
        await droppedRelaysRetired();

        expect(disconnects(), [
          'disconnectRelay:$dropA',
          'disconnectRelay:$dropB',
        ], reason: 'a relay on no list and no lookup relay is still let go');
      });

      test(
        'a reset that drops nothing sends and disconnects nothing',
        () async {
          await notifier().wipeAndReset();
          await droppedRelaysRetired();
          relays.methodCalls.clear();
          prefs.log.clear();

          await notifier().wipeAndReset();
          await droppedRelaysRetired();

          expect(prefs.log.where((e) => e.startsWith('scrub:')), isEmpty);
          expect(relays.methodCalls, isNot(contains('publishEvent')));
          expect(disconnects(), isEmpty);
        },
      );

      // With nothing to deliver, the disconnect still waits for the lists'
      // re-read, so it is not ordered against the republish: each edit's
      // calls are pinned as a set, the edits in order.
      test('with no list on record nothing is sent, and the dropped relays '
          'are still disconnected', () async {
        prefs.nothingPublished = true;

        expect(await notifier().removeRelay(dropA), isTrue);
        await droppedRelaysRetired();
        final afterRemoval = relays.methodCalls.length;
        await notifier().wipeAndReset();
        await droppedRelaysRetired();

        expect(relays.publishedEvents, isEmpty);
        expect(
          relays.methodCalls.sublist(0, afterRemoval),
          unorderedEquals(['disconnectRelay:$dropA', 'republish']),
        );
        expect(
          relays.methodCalls.sublist(afterRemoval),
          unorderedEquals(['disconnectRelay:$dropB', 'republish']),
        );
      });

      test('a deletion that cannot be built never blocks the edit', () async {
        prefs.scrubThrows = const RelayPreferencesException('down');

        expect(await notifier().removeRelay(dropA), isTrue);
        await droppedRelaysRetired();
        final afterRemoval = relays.methodCalls.length;
        await notifier().wipeAndReset();
        await droppedRelaysRetired();

        expect(await c.read(_listOf(category).future), isNot(contains(dropB)));
        expect(relays.publishedEvents, isEmpty);
        expect(
          relays.methodCalls.sublist(0, afterRemoval),
          unorderedEquals(['disconnectRelay:$dropA', 'republish']),
        );
        expect(
          relays.methodCalls.sublist(afterRemoval),
          unorderedEquals(['disconnectRelay:$dropB', 'republish']),
        );
      });
    });
  }

  group('ProfileRelaysNotifier', () {
    test(
      'self-heals empty storage by seeding profile-plane defaults',
      () async {
        final list = await container.read(profileRelaysProvider.future);
        expect(mock.didSeed, isTrue);
        expect(list, isNotEmpty);
      },
    );

    test('returns existing list without seeding when not empty', () async {
      final pre = MockRelayPreferencesService(
        initialRelays: const {
          RelayCategory.profile: ['wss://existing-profile.example.com'],
        },
      );
      final c = ProviderContainer(
        overrides: [
          relayPreferencesServiceProvider.overrideWith((ref) async => pre),
          relayServiceProvider.overrideWithValue(MockRelayService()),
        ],
      );
      addTearDown(c.dispose);
      final list = await c.read(profileRelaysProvider.future);
      expect(pre.didSeed, isFalse);
      expect(list, ['wss://existing-profile.example.com']);
    });

    test('addRelay updates state', () async {
      await container.read(profileRelaysProvider.future);
      final notifier = container.read(profileRelaysProvider.notifier);
      await notifier.addRelay('wss://added-profile.example.com');
      final after = await container.read(profileRelaysProvider.future);
      expect(after, contains('wss://added-profile.example.com'));
    });

    test('removeRelay refuses to delete the last relay', () async {
      final pre = MockRelayPreferencesService(
        initialRelays: const {
          RelayCategory.profile: ['wss://only-profile.example.com'],
        },
      );
      final c = ProviderContainer(
        overrides: [
          relayPreferencesServiceProvider.overrideWith((ref) async => pre),
          relayServiceProvider.overrideWithValue(MockRelayService()),
        ],
      );
      addTearDown(c.dispose);
      await c.read(profileRelaysProvider.future);
      expect(
        () => c
            .read(profileRelaysProvider.notifier)
            .removeRelay('wss://only-profile.example.com'),
        throwsA(isA<RelayValidationError>()),
      );
    });

    test(
      'removeRelay does NOT scrub and does NOT disconnect — diverges from '
      'Inbox/KeyPackage because the profile list is never published',
      () async {
        final pre = MockRelayPreferencesService(
          initialRelays: const {
            RelayCategory.profile: [
              'wss://keep-profile.example.com',
              'wss://drop-profile.example.com',
            ],
          },
        );
        final mockRelay = MockRelayService();
        final c = ProviderContainer(
          overrides: [
            relayPreferencesServiceProvider.overrideWith((ref) async => pre),
            relayServiceProvider.overrideWithValue(mockRelay),
            // A working identity is available (scrub COULD run if the
            // notifier attempted it) — proves the omission is deliberate,
            // not merely a side-effect of a missing secret.
            identityNotifierProvider.overrideWith(_FakeIdentityNotifier.new),
          ],
        );
        addTearDown(c.dispose);
        await c.read(profileRelaysProvider.future);

        final removed = await c
            .read(profileRelaysProvider.notifier)
            .removeRelay('wss://drop-profile.example.com');
        expect(removed, isTrue);

        // No two-plane NIP-09 removal scrub was built for the dropped
        // relay — there is no published list to have a stale copy of.
        expect(
          pre.log,
          isNot(contains('scrub:profile:wss://drop-profile.example.com')),
        );
        // No persistent-socket disconnect either — profile reads/writes go
        // through a throwaway per-call relay manager, never the persistent
        // `RelayService` client Inbox/KeyPackage ride. In fact RelayService
        // is never touched at all for a profile removal.
        expect(mockRelay.methodCalls, isEmpty);
      },
    );

    test('wipeAndReset, like removeRelay, neither scrubs nor disconnects the '
        'relays it drops', () async {
      final pre = MockRelayPreferencesService(
        initialRelays: const {
          RelayCategory.profile: ['wss://custom-profile.example.com'],
        },
      );
      final mockRelay = MockRelayService();
      final c = ProviderContainer(
        overrides: [
          relayPreferencesServiceProvider.overrideWith((ref) async => pre),
          relayServiceProvider.overrideWithValue(mockRelay),
          identityNotifierProvider.overrideWith(_FakeIdentityNotifier.new),
        ],
      );
      addTearDown(c.dispose);
      await c.read(profileRelaysProvider.future);

      await c.read(profileRelaysProvider.notifier).wipeAndReset();

      expect(pre.log.where((e) => e.startsWith('scrub:')), isEmpty);
      expect(mockRelay.methodCalls, isEmpty);
    });

    test('restoreDefaults preserves existing custom entries', () async {
      final pre = MockRelayPreferencesService(
        initialRelays: const {
          RelayCategory.profile: ['wss://custom-profile.example.com'],
        },
      );
      final c = ProviderContainer(
        overrides: [
          relayPreferencesServiceProvider.overrideWith((ref) async => pre),
          relayServiceProvider.overrideWithValue(MockRelayService()),
        ],
      );
      addTearDown(c.dispose);
      await c.read(profileRelaysProvider.future);
      await c.read(profileRelaysProvider.notifier).restoreDefaults();
      final after = await c.read(profileRelaysProvider.future);
      expect(after, contains('wss://custom-profile.example.com'));
      // Profile-plane defaults are a distinct string family from the
      // Inbox/KeyPackage ones the mock uses (see
      // `MockRelayPreferencesService.restoreDefaults`) — the same
      // plane-separation fixture convention as `seedDefaultsIfUnseeded`.
      expect(after, contains('wss://profile-default-a'));
    });

    test('wipeAndReset removes user customizations', () async {
      final pre = MockRelayPreferencesService(
        initialRelays: const {
          RelayCategory.profile: ['wss://custom-profile.example.com'],
        },
      );
      final c = ProviderContainer(
        overrides: [
          relayPreferencesServiceProvider.overrideWith((ref) async => pre),
          relayServiceProvider.overrideWithValue(MockRelayService()),
        ],
      );
      addTearDown(c.dispose);
      await c.read(profileRelaysProvider.future);
      await c.read(profileRelaysProvider.notifier).wipeAndReset();
      final after = await c.read(profileRelaysProvider.future);
      expect(after, isNot(contains('wss://custom-profile.example.com')));
    });
  });

  group('profilePoolStatusProvider', () {
    test('surfaces the service-reported status', () async {
      final pre = MockRelayPreferencesService(
        poolStatus: const ProfilePoolStatus(
          configured: 5,
          excluded: 3,
          usable: 2,
          isUnderflow: true,
        ),
      );
      final c = ProviderContainer(
        overrides: [
          relayPreferencesServiceProvider.overrideWith((ref) async => pre),
          relayServiceProvider.overrideWithValue(MockRelayService()),
        ],
      );
      addTearDown(c.dispose);

      final status = await c.read(profilePoolStatusProvider.future);
      expect(status.configured, 5);
      expect(status.excluded, 3);
      expect(status.usable, 2);
      expect(status.isUnderflow, isTrue);
    });

    test('defaults to a healthy (non-underflow) pool', () async {
      final status = await container.read(profilePoolStatusProvider.future);
      expect(status.isUnderflow, isFalse);
    });

    test('recomputes when the Profile relay list changes', () async {
      final pre = MockRelayPreferencesService(
        initialRelays: const {
          RelayCategory.profile: ['wss://only-profile.example.com'],
        },
      );
      final c = ProviderContainer(
        overrides: [
          relayPreferencesServiceProvider.overrideWith((ref) async => pre),
          relayServiceProvider.overrideWithValue(MockRelayService()),
        ],
      );
      addTearDown(c.dispose);

      await c.read(profilePoolStatusProvider.future);
      final callsBefore = pre.log.where((e) => e == 'profilePoolStatus').length;

      await c
          .read(profileRelaysProvider.notifier)
          .addRelay('wss://second-profile.example.com');
      // profileRelaysProvider's new state triggers profilePoolStatusProvider
      // (which `ref.watch`es it) to rebuild and re-query the status.
      await c.read(profilePoolStatusProvider.future);
      final callsAfter = pre.log.where((e) => e == 'profilePoolStatus').length;
      expect(callsAfter, greaterThan(callsBefore));
    });
  });

  group('publishableRelayCategories / forceEnablePublishToggles', () {
    test('excludes RelayCategory.profile from the publish allowlist', () {
      expect(
        publishableRelayCategories,
        containsAll(<RelayCategory>[
          RelayCategory.inbox,
          RelayCategory.keyPackage,
        ]),
      );
      expect(
        publishableRelayCategories,
        isNot(contains(RelayCategory.profile)),
      );
    });

    test('force-enables publish only for Inbox/KeyPackage — regression: the '
        'service-provider init loop must never call setPublishRelayList for '
        'profile', () async {
      final freshMock = MockRelayPreferencesService();
      await forceEnablePublishToggles(freshMock);
      expect(freshMock.log, contains('toggle:inbox=true'));
      expect(freshMock.log, contains('toggle:keyPackage=true'));
      expect(freshMock.log, isNot(contains('toggle:profile=true')));
    });
  });

  // A relay read that failed — while the Android handoff held the manager, or
  // on a store that did not answer — is cached as an `AsyncError` nothing else
  // retries. The resume path and the Relays page both drop it through this.
  group('retryFailedRelayLoads', () {
    late MockRelayPreferencesService prefs;
    late ProviderContainer c;
    late bool serviceFails;

    setUp(() {
      prefs = MockRelayPreferencesService(
        initialRelays: const {
          RelayCategory.inbox: ['wss://inbox.example.com'],
          RelayCategory.keyPackage: ['wss://kp.example.com'],
          RelayCategory.profile: ['wss://profile.example.com'],
        },
      );
      serviceFails = false;
      c = ProviderContainer(
        overrides: [
          relayPreferencesServiceProvider.overrideWith((ref) async {
            if (serviceFails) throw StateError('handoff');
            return prefs;
          }),
          relayServiceProvider.overrideWithValue(MockRelayService()),
        ],
      );
      addTearDown(c.dispose);
    });

    Future<WidgetRef> widgetRef(WidgetTester tester) async {
      late WidgetRef captured;
      await tester.pumpWidget(
        UncontrolledProviderScope(
          container: c,
          child: Consumer(
            builder: (_, ref, _) {
              captured = ref;
              return const SizedBox();
            },
          ),
        ),
      );
      return captured;
    }

    int reads(RelayCategory category) =>
        prefs.log.where((e) => e == 'list:${category.name}').length;

    testWidgets('loads the lists whose read failed', (tester) async {
      final ref = await widgetRef(tester);
      prefs.listThrowsFor.addAll({
        RelayCategory.keyPackage,
        RelayCategory.profile,
      });
      await expectLater(
        c.read(keyPackageRelaysProvider.future),
        throwsA(isA<RelayPreferencesException>()),
      );
      await expectLater(
        c.read(profileRelaysProvider.future),
        throwsA(isA<RelayPreferencesException>()),
      );
      prefs.listThrowsFor.clear();

      retryFailedRelayLoads(ref);

      expect(await c.read(keyPackageRelaysProvider.future), [
        'wss://kp.example.com',
      ]);
      expect(await c.read(profileRelaysProvider.future), [
        'wss://profile.example.com',
      ]);
    });

    testWidgets('loads the lists built on a service that failed to open', (
      tester,
    ) async {
      final ref = await widgetRef(tester);
      serviceFails = true;
      await expectLater(
        c.read(keyPackageRelaysProvider.future),
        throwsA(isA<StateError>()),
      );
      serviceFails = false;

      retryFailedRelayLoads(ref);

      expect(await c.read(keyPackageRelaysProvider.future), [
        'wss://kp.example.com',
      ]);
    });

    testWidgets(
      'loads every list still being built over a service that failed',
      (tester) async {
        final ref = await widgetRef(tester);
        serviceFails = true;
        await expectLater(
          c.read(relayPreferencesServiceProvider.future),
          throwsA(isA<StateError>()),
        );
        serviceFails = false;
        final lists = [
          inboxRelaysProvider,
          keyPackageRelaysProvider,
          profileRelaysProvider,
        ];
        // First read on the Relays page's first frame: each build is still
        // awaiting the service's cached failure when the retry runs.
        for (final list in lists) {
          c.read(list.future).ignore();
        }
        expect(lists.every((l) => c.read(l).isLoading), isTrue);

        retryFailedRelayLoads(ref);

        expect(await c.read(inboxRelaysProvider.future), [
          'wss://inbox.example.com',
        ]);
        expect(await c.read(keyPackageRelaysProvider.future), [
          'wss://kp.example.com',
        ]);
        expect(await c.read(profileRelaysProvider.future), [
          'wss://profile.example.com',
        ]);
      },
    );

    testWidgets('loads the relay status read from a failed list', (
      tester,
    ) async {
      final ref = await widgetRef(tester);
      final watching = c.listen(relayStatusProvider, (_, _) {});
      prefs.listThrowsFor.add(RelayCategory.keyPackage);
      await c.read(inboxRelaysProvider.future);
      await expectLater(
        c.read(keyPackageRelaysProvider.future),
        throwsA(isA<RelayPreferencesException>()),
      );
      Iterable<String> own() => c
          .read(relayStatusProvider)
          .relays
          .where((r) => r.own)
          .map((r) => r.relayUrl);
      expect(own(), ['wss://inbox.example.com']);
      prefs.listThrowsFor.clear();

      retryFailedRelayLoads(ref);

      await c.read(keyPackageRelaysProvider.future);
      expect(own(), ['wss://inbox.example.com', 'wss://kp.example.com']);

      // Nothing watches any more: the board poll stops with it.
      watching.close();
      await tester.pump();
    });

    testWidgets('loads the profile-pool status whose read failed', (
      tester,
    ) async {
      final ref = await widgetRef(tester);
      prefs.profilePoolStatusThrows = const RelayPreferencesException('down');
      await expectLater(
        c.read(profilePoolStatusProvider.future),
        throwsA(isA<RelayPreferencesException>()),
      );
      prefs.profilePoolStatusThrows = null;

      retryFailedRelayLoads(ref);

      expect((await c.read(profilePoolStatusProvider.future)).usable, 8);
    });

    testWidgets('re-reads nothing that loaded and builds nothing never read', (
      tester,
    ) async {
      final ref = await widgetRef(tester);
      await c.read(inboxRelaysProvider.future);
      prefs.listThrowsFor.add(RelayCategory.keyPackage);
      await expectLater(
        c.read(keyPackageRelaysProvider.future),
        throwsA(isA<RelayPreferencesException>()),
      );
      prefs.listThrowsFor.clear();

      retryFailedRelayLoads(ref);
      await c.read(keyPackageRelaysProvider.future);

      expect(reads(RelayCategory.inbox), 1);
      expect(reads(RelayCategory.keyPackage), 2);
      expect(reads(RelayCategory.profile), 0);
      expect(c.exists(profileRelaysProvider), isFalse);
      expect(c.exists(profilePoolStatusProvider), isFalse);
    });
  });
}
