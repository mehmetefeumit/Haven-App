/// Tests for invitation providers.
///
/// Verifies that:
/// - pendingInvitationsProvider loads invitations correctly
/// - pendingInvitationsProvider reports a failed read as an error, never as
///   an empty list
/// - invitationPollerProvider processes gift wraps correctly
/// - invitationPollerProvider handles errors and invalidates providers
library;

import 'dart:io';
import 'dart:typed_data';

import 'package:haven/src/rust/api.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:haven/src/providers/circles_provider.dart';
import 'package:haven/src/providers/invitation_provider.dart';
import 'package:haven/src/providers/relay_preferences_provider.dart';
import 'package:haven/src/providers/service_providers.dart';
import 'package:haven/src/services/background_sends_gate.dart';
import 'package:haven/src/services/circle_service.dart';
import 'package:haven/src/services/identity_service.dart';
import 'package:haven/src/services/relay_preferences_service.dart';
import 'package:haven/src/services/relay_service.dart';

import '../helpers/fake_background_sends.dart';
import '../helpers/log_capture.dart';
import '../mocks/circle_service_retention_stubs.dart';
import '../mocks/mock_circle_service.dart';
import '../mocks/mock_relay_preferences_service.dart';

/// Standard relay-prefs override with a seeded inbox list so the
/// invitation poller has somewhere to fetch gift wraps from.
/// The instant the gift-wrap floor is checked at.
final _now = DateTime.utc(2026, 10, 16, 12);

Override _relayPrefsOverride() {
  return relayPreferencesServiceProvider.overrideWith(
    (ref) async => MockRelayPreferencesService(
      initialRelays: const {
        RelayCategory.inbox: ['wss://default-a'],
        RelayCategory.keyPackage: ['wss://default-b'],
      },
    ),
  );
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  group('pendingInvitationsProvider', () {
    test('returns invitations from service', () async {
      final invitation = _createTestInvitation(circleName: 'Family');
      final mockService = _MockCircleServiceWithInvitations([invitation]);
      final container = ProviderContainer(
        overrides: [circleServiceProvider.overrideWithValue(mockService)],
      );
      addTearDown(container.dispose);

      final invitations = await container.read(
        pendingInvitationsProvider.future,
      );

      expect(invitations.length, 1);
      expect(invitations[0].circleName, 'Family');
    });

    test('returns empty list when service returns empty', () async {
      final mockService = _MockCircleServiceWithInvitations([]);
      final container = ProviderContainer(
        overrides: [circleServiceProvider.overrideWithValue(mockService)],
      );
      addTearDown(container.dispose);

      final invitations = await container.read(
        pendingInvitationsProvider.future,
      );

      expect(invitations, isEmpty);
    });

    test('a CircleServiceException is an error, not an empty list', () async {
      final mockService = _ThrowingCircleServiceInvitations(
        exception: const CircleServiceException('Storage error'),
      );
      final container = ProviderContainer(
        overrides: [circleServiceProvider.overrideWithValue(mockService)],
      );
      addTearDown(container.dispose);

      // "No invitations" would be a claim the failed read never made.
      await expectLater(
        container.read(pendingInvitationsProvider.future),
        throwsA(isA<CircleServiceException>()),
      );
      expect(container.read(pendingInvitationsProvider).hasError, isTrue);
    });

    test('an FFI Error is a typed error with fixed text, and nothing it '
        'carried reaches the log', () async {
      final capture = LogCapture.install();
      final mockService = _ThrowingCircleServiceInvitations(
        error: StateError('FFI error at wss://planted.example ${'ab' * 32}'),
      );
      final container = ProviderContainer(
        overrides: [circleServiceProvider.overrideWithValue(mockService)],
      );
      addTearDown(container.dispose);

      await expectLater(
        container.read(pendingInvitationsProvider.future),
        throwsA(
          isA<CircleServiceException>().having(
            (e) => e.message,
            'message',
            'Failed to load invitations',
          ),
        ),
      );
      capture.assertNoNeedles(['wss://planted.example', 'ab' * 32]);
    });
  });

  group('invitationPollerProvider', () {
    test('returns 0 when no identity exists', () async {
      final mockIdentityService = _MockIdentityService(identityExists: false);
      final mockCircleService = MockCircleService();
      final mockRelayService = _MockRelayService();

      final container = ProviderContainer(
        overrides: [
          identityServiceProvider.overrideWithValue(mockIdentityService),
          circleServiceProvider.overrideWithValue(mockCircleService),
          relayServiceProvider.overrideWithValue(mockRelayService),
          _relayPrefsOverride(),
        ],
      );
      addTearDown(container.dispose);

      final newCount = await container.read(invitationPollerProvider.future);

      expect(newCount, 0);
    });

    test("looks back the engine's inbox lookback: a Welcome held 72 h and "
        'backdated two days is still asked for', () async {
      // NIP-59 backdates a wrap's `created_at` up to two days, and an
      // unanswered invitation is held for 72 h; the window is Rust's
      // `INBOX_GIFTWRAP_LOOKBACK_SECS` (the bridge is not loaded here, so the
      // getter answers its mirror, held equal below).
      final relay = _MockRelayService();
      final container = ProviderContainer(
        overrides: [
          identityServiceProvider.overrideWithValue(
            _MockIdentityService(identityExists: true),
          ),
          circleServiceProvider.overrideWithValue(MockCircleService()),
          relayServiceProvider.overrideWithValue(relay),
          _relayPrefsOverride(),
          invitationClockProvider.overrideWithValue(() => _now),
        ],
      );
      addTearDown(container.dispose);

      await container.read(invitationPollerProvider.future);

      expect(
        relay.lastFetchSince,
        _now.subtract(const Duration(days: 7)),
        reason:
            'a narrower window never fetches a wrap backdated past it, and '
            "a wider one asks for more than the engine's own inbox lookback",
      );
      expect(inboxGiftWrapLookback, fallbackInboxGiftWrapLookback);
    });

    test("the lookback's fallback mirrors INBOX_GIFTWRAP_LOOKBACK_SECS", () {
      final match =
          RegExp(
            r'pub const INBOX_GIFTWRAP_LOOKBACK_SECS: i64 = ([\d_]+);',
          ).firstMatch(
            File('../haven-core/src/relay/cursor.rs').readAsStringSync(),
          );
      expect(match, isNotNull, reason: 'the Rust constant moved or changed');
      expect(
        Duration(seconds: int.parse(match!.group(1)!.replaceAll('_', ''))),
        fallbackInboxGiftWrapLookback,
        reason: 'a unit test would assert a window the app never asks for',
      );
    });

    test(
      'returns count of new invitations when gift wraps are found',
      () async {
        final mockIdentityService = _MockIdentityService(identityExists: true);
        final mockCircleService = MockCircleService();
        final mockRelayService = _MockRelayService(
          giftWraps: ['{"kind":1059,"content":"..."}'],
        );

        final container = ProviderContainer(
          overrides: [
            identityServiceProvider.overrideWithValue(mockIdentityService),
            circleServiceProvider.overrideWithValue(mockCircleService),
            relayServiceProvider.overrideWithValue(mockRelayService),
            _relayPrefsOverride(),
          ],
        );
        addTearDown(container.dispose);

        final newCount = await container.read(invitationPollerProvider.future);

        expect(newCount, 1);
        expect(
          mockCircleService.methodCalls,
          contains('processGiftWrappedInvitation'),
        );
      },
    );

    test(
      'advances NO sync cursor: the poll path is cursor-free end to end',
      () async {
        final mockIdentityService = _MockIdentityService(identityExists: true);
        final mockCircleService = MockCircleService();
        final mockRelayService = _MockRelayService(
          giftWraps: [
            '{"kind":1059,"created_at":1700000100,"content":"a"}',
            '{"kind":1059,"created_at":1700000300,"content":"b"}',
            '{"kind":1059,"created_at":1700000200,"content":"c"}',
          ],
        );

        final container = ProviderContainer(
          overrides: [
            identityServiceProvider.overrideWithValue(mockIdentityService),
            circleServiceProvider.overrideWithValue(mockCircleService),
            relayServiceProvider.overrideWithValue(mockRelayService),
            _relayPrefsOverride(),
          ],
        );
        addTearDown(container.dispose);

        await container.read(invitationPollerProvider.future);

        // Anti-vacuity FIRST: all three wraps really were handled, so the
        // assertion below is about the cursor and not about an inert poll.
        expect(
          mockCircleService.methodCalls
              .where((c) => c == 'processGiftWrappedInvitation')
              .length,
          3,
        );
        // The defect: this poll used to raise the persisted `inbox_1059`
        // cursor to the newest handled wrapper's outer `created_at`
        // (1700000300 here). That field is chosen by whoever built the wrap,
        // and a kind:1059 that peels cleanly costs one NIP-44 encryption to a
        // published npub — so a future-dated wrap parked the cursor above the
        // wall clock, and since the derived REQ floor is capped at `now`,
        // every later inbox floor was pinned at `now`. NIP-59 backdates every
        // gift wrap by up to 48h, so a floor at `now` filters out even a wrap
        // published this second: invitations stopped arriving, permanently and
        // across restarts. Dart has no cursor write path at all now.
        expect(
          mockCircleService.methodCalls.where(
            (c) => c.toLowerCase().contains('cursor'),
          ),
          isEmpty,
          reason:
              'the invitation poll must not write any sync cursor: the '
              'inbox cursor is anchored in Rust on the inbox REQ own local '
              'open time, never on a gift wrap timestamp',
        );
      },
    );

    test(
      'skips already-processed invitations (CircleServiceException)',
      () async {
        final mockIdentityService = _MockIdentityService(identityExists: true);
        final mockCircleService = _MockCircleServiceThrowsOnProcess(
          exception: const CircleServiceException('Already processed'),
        );
        final mockRelayService = _MockRelayService(
          giftWraps: [
            '{"kind":1059,"content":"duplicate1"}',
            '{"kind":1059,"content":"duplicate2"}',
          ],
        );

        final container = ProviderContainer(
          overrides: [
            identityServiceProvider.overrideWithValue(mockIdentityService),
            circleServiceProvider.overrideWithValue(mockCircleService),
            relayServiceProvider.overrideWithValue(mockRelayService),
            _relayPrefsOverride(),
          ],
        );
        addTearDown(container.dispose);

        final newCount = await container.read(invitationPollerProvider.future);

        // Should return 0 since all were duplicates
        expect(newCount, 0);
      },
    );

    test('returns 0 when fetchGiftWraps throws Exception', () async {
      final mockIdentityService = _MockIdentityService(identityExists: true);
      final mockCircleService = MockCircleService();
      final mockRelayService = _MockRelayService(shouldThrowOnFetch: true);

      final container = ProviderContainer(
        overrides: [
          identityServiceProvider.overrideWithValue(mockIdentityService),
          circleServiceProvider.overrideWithValue(mockCircleService),
          relayServiceProvider.overrideWithValue(mockRelayService),
          _relayPrefsOverride(),
        ],
      );
      addTearDown(container.dispose);

      final newCount = await container.read(invitationPollerProvider.future);

      expect(newCount, 0);
    });

    test('returns 0 when fetchGiftWraps returns empty list', () async {
      final mockIdentityService = _MockIdentityService(identityExists: true);
      final mockCircleService = MockCircleService();
      final mockRelayService = _MockRelayService(giftWraps: []);

      final container = ProviderContainer(
        overrides: [
          identityServiceProvider.overrideWithValue(mockIdentityService),
          circleServiceProvider.overrideWithValue(mockCircleService),
          relayServiceProvider.overrideWithValue(mockRelayService),
          _relayPrefsOverride(),
        ],
      );
      addTearDown(container.dispose);

      final newCount = await container.read(invitationPollerProvider.future);

      expect(newCount, 0);
    });

    test('invalidates providers when new invitations found', () async {
      final mockIdentityService = _MockIdentityService(identityExists: true);
      final mockCircleService = MockCircleService();
      final mockRelayService = _MockRelayService(
        giftWraps: ['{"kind":1059,"content":"new"}'],
      );

      final container = ProviderContainer(
        overrides: [
          identityServiceProvider.overrideWithValue(mockIdentityService),
          circleServiceProvider.overrideWithValue(mockCircleService),
          relayServiceProvider.overrideWithValue(mockRelayService),
          _relayPrefsOverride(),
        ],
      );
      addTearDown(container.dispose);

      // Read providers first to establish state
      await container.read(pendingInvitationsProvider.future);
      await container.read(circlesProvider.future);

      // Now poll for invitations
      final newCount = await container.read(invitationPollerProvider.future);
      expect(newCount, 1);

      // Providers should be invalidated (will re-fetch on next read)
      // We can verify this by checking that the providers are in loading state
      final pendingState = container.read(pendingInvitationsProvider);
      final circlesState = container.read(circlesProvider);

      // After invalidation, reading should trigger a new fetch
      expect(pendingState.isRefreshing || !pendingState.hasValue, isTrue);
      expect(circlesState.isRefreshing || !circlesState.hasValue, isTrue);
    });

    test(
      'returns 0 and does not invalidate when service returns null (already processed)',
      () async {
        // Arrange: service always returns null — simulates AlreadyProcessed mapped to Ok(None).
        final mockIdentityService = _MockIdentityService(identityExists: true);
        final mockCircleService = _MockCircleServiceReturnsNull();
        final mockRelayService = _MockRelayService(
          giftWraps: [
            '{"kind":1059,"content":"already_processed_1"}',
            '{"kind":1059,"content":"already_processed_2"}',
          ],
        );

        final container = ProviderContainer(
          overrides: [
            identityServiceProvider.overrideWithValue(mockIdentityService),
            circleServiceProvider.overrideWithValue(mockCircleService),
            relayServiceProvider.overrideWithValue(mockRelayService),
            _relayPrefsOverride(),
          ],
        );
        addTearDown(container.dispose);

        // Prime pendingInvitationsProvider and circlesProvider so we can detect
        // whether they are invalidated.
        await container.read(pendingInvitationsProvider.future);
        await container.read(circlesProvider.future);
        final pendingVersionBefore = container
            .read(pendingInvitationsProvider)
            .asData
            ?.value;

        // Capture debug output to verify no error/skip log is emitted.
        final logs = LogCapture.install();

        final newCount = await container.read(invitationPollerProvider.future);

        // Must return 0: null results are not counted.
        expect(newCount, 0, reason: 'null results must not be counted');

        // pendingInvitationsProvider must NOT have been invalidated (no new invitations).
        final pendingVersionAfter = container
            .read(pendingInvitationsProvider)
            .asData
            ?.value;
        expect(
          pendingVersionBefore,
          pendingVersionAfter,
          reason:
              'pendingInvitationsProvider must not be invalidated when count is 0',
        );

        // The poller must NOT log a "skipped gift-wrap" line for null returns —
        // null is a silent no-op, not a failure.
        final skipLogs = logs.lines.where(
          (l) =>
              l != null && l.contains('[InvitationPoller] skipped gift-wrap'),
        );
        expect(
          skipLogs,
          isEmpty,
          reason:
              'null (already-processed) must not emit a skipped-gift-wrap log',
        );
      },
    );

    test(
      'counts 1 and invalidates providers when batch has one real and one null',
      () async {
        // Arrange: first gift wrap → Invitation, second → null (already processed).
        final mockIdentityService = _MockIdentityService(identityExists: true);
        final mockCircleService = _MockCircleServiceMixedBatch();
        final mockRelayService = _MockRelayService(
          giftWraps: [
            '{"kind":1059,"content":"new_gift_wrap"}',
            '{"kind":1059,"content":"already_processed"}',
          ],
        );

        final container = ProviderContainer(
          overrides: [
            identityServiceProvider.overrideWithValue(mockIdentityService),
            circleServiceProvider.overrideWithValue(mockCircleService),
            relayServiceProvider.overrideWithValue(mockRelayService),
            _relayPrefsOverride(),
          ],
        );
        addTearDown(container.dispose);

        // Prime the providers so invalidation is observable.
        await container.read(pendingInvitationsProvider.future);
        await container.read(circlesProvider.future);

        final newCount = await container.read(invitationPollerProvider.future);

        // Exactly 1 new invitation (the non-null one).
        expect(
          newCount,
          1,
          reason: 'exactly one non-null result should be counted',
        );

        // Both dependent providers must be invalidated.
        final pendingState = container.read(pendingInvitationsProvider);
        final circlesState = container.read(circlesProvider);
        expect(
          pendingState.isRefreshing || !pendingState.hasValue,
          isTrue,
          reason:
              'pendingInvitationsProvider must be invalidated after 1 new invitation',
        );
        expect(
          circlesState.isRefreshing || !circlesState.hasValue,
          isTrue,
          reason: 'circlesProvider must be invalidated after 1 new invitation',
        );
      },
    );
  });

  group('invitationPollerProvider two-plane', () {
    test('polls ONLY the user inbox relays — never public defaults', () async {
      final mockIdentityService = _MockIdentityService(identityExists: true);
      final mockCircleService = MockCircleService();
      final mockRelayService = _MockRelayService();

      final container = ProviderContainer(
        overrides: [
          identityServiceProvider.overrideWithValue(mockIdentityService),
          circleServiceProvider.overrideWithValue(mockCircleService),
          relayServiceProvider.overrideWithValue(mockRelayService),
          relayPreferencesServiceProvider.overrideWith(
            (ref) async => MockRelayPreferencesService(
              initialRelays: const {
                RelayCategory.inbox: ['wss://private.example.com'],
                RelayCategory.keyPackage: ['wss://private.example.com'],
              },
            ),
          ),
        ],
      );
      addTearDown(container.dispose);

      await container.read(invitationPollerProvider.future);

      // I3: the poll set is EXACTLY the user's inbox relays.
      expect(mockRelayService.lastFetchRelays, ['wss://private.example.com']);
      // The public defaults must never be force-added to the poll set.
      for (final d in const [
        'wss://relay.damus.io',
        'wss://relay.primal.net',
        'wss://nos.lol',
      ]) {
        expect(mockRelayService.lastFetchRelays, isNot(contains(d)));
      }
    });

    test('an empty inbox list polls nothing: no relay is asked for this '
        "npub's gift wraps", () async {
      // Before: the seed defaults were polled. A user with no inbox list
      // advertises no kind 10050, so no inviter sends them a Welcome (NIP-17):
      // a `#p` REQ to the seed relays only told them this npub.
      final mockIdentityService = _MockIdentityService(identityExists: true);
      final mockCircleService = MockCircleService();
      final mockRelayService = _MockRelayService();

      final container = ProviderContainer(
        overrides: [
          identityServiceProvider.overrideWithValue(mockIdentityService),
          circleServiceProvider.overrideWithValue(mockCircleService),
          relayServiceProvider.overrideWithValue(mockRelayService),
          _relayPrefsOverride(),
          // Force the inbox empty (the production notifier self-heals to a
          // non-empty list).
          inboxRelaysProvider.overrideWith(_EmptyInboxNotifier.new),
        ],
      );
      addTearDown(container.dispose);

      expect(await container.read(invitationPollerProvider.future), 0);
      expect(
        mockRelayService.lastFetchRelays,
        isNull,
        reason: 'gift wraps were asked for outside the inbox relays',
      );
    });
  });
}

/// Forces an empty inbox list (the production notifier self-heals to a
/// non-empty one).
class _EmptyInboxNotifier extends InboxRelaysNotifier {
  @override
  Future<List<String>> build() async => [];
}

/// Creates a test invitation with default values.
Invitation _createTestInvitation({
  List<int>? mlsGroupId,
  String circleName = 'Test Circle',
  String inviterPubkey = 'test_pubkey',
  String inviterNpub = 'npub1test',
  DateTime? invitedAt,
}) {
  return Invitation(
    mlsGroupId: mlsGroupId ?? [1, 2, 3, 4],
    circleName: circleName,
    inviterPubkey: inviterPubkey,
    inviterNpub: inviterNpub,
    invitedAt: invitedAt ?? DateTime.now(),
  );
}

// ==========================================================================
// Mock Implementations
// ==========================================================================

/// Mock circle service that returns specific invitations.
class _MockCircleServiceWithInvitations
    with CircleServiceRetentionStubs
    implements CircleService {
  _MockCircleServiceWithInvitations(this._invitations);

  final List<Invitation> _invitations;

  @override
  Future<List<Invitation>> getPendingInvitations() async => _invitations;

  @override
  Future<List<Circle>> getVisibleCircles() async => [];

  @override
  Future<Circle?> getCircle(List<int> mlsGroupId) async => null;

  @override
  Future<List<CircleMember>> getMembers(List<int> mlsGroupId) async => [];

  @override
  Future<CircleCreationResult> createCircle({
    required List<KeyPackageData> memberKeyPackages,
    required String name,
    required CircleType circleType,
    String? description,
    List<String>? relays,
  }) async {
    throw UnimplementedError();
  }

  @override
  Future<Circle> acceptInvitation(List<int> mlsGroupId) async {
    throw UnimplementedError();
  }

  @override
  Future<void> declineInvitation(List<int> mlsGroupId) async {}

  @override
  Future<LeaveDelivery> leaveCircle({required List<int> mlsGroupId}) async =>
      LeaveDelivery.left;

  @override
  Future<ChangeDelivery> removeMember({
    required List<int> mlsGroupId,
    required String memberPubkeyHex,
  }) async => ChangeDelivery.applied;

  @override
  Future<Invitation?> processGiftWrappedInvitation({
    required List<int> identitySecretBytes,
    required String giftWrapEventJson,
  }) async {
    return _createTestInvitation();
  }

  @override
  Future<LocationSeal> sealLocation({
    required List<int> mlsGroupId,
    required double latitude,
    required double longitude,
    BigInt? sendsEpoch,
  }) async => throw UnimplementedError();

  @override
  Future<LocationPublishFfi> publishSealedLocation(LocationSealed seal) async =>
      throw UnimplementedError();

  @override
  Future<String> signDeletionEvent({
    required List<int> identitySecretBytes,
    required List<String> eventIds,
  }) async => throw UnimplementedError();
}

/// Mock circle service that throws on getPendingInvitations.
class _ThrowingCircleServiceInvitations
    with CircleServiceRetentionStubs
    implements CircleService {
  _ThrowingCircleServiceInvitations({this.exception, this.error})
    : assert(
        exception != null || error != null,
        'Must provide either exception or error',
      );

  final Exception? exception;
  final Error? error;

  @override
  Future<List<Invitation>> getPendingInvitations() async {
    if (exception != null) throw exception!;
    if (error != null) throw error!;
    throw StateError('Invalid state');
  }

  @override
  Future<List<Circle>> getVisibleCircles() async => [];

  @override
  Future<Circle?> getCircle(List<int> mlsGroupId) async => null;

  @override
  Future<List<CircleMember>> getMembers(List<int> mlsGroupId) async => [];

  @override
  Future<CircleCreationResult> createCircle({
    required List<KeyPackageData> memberKeyPackages,
    required String name,
    required CircleType circleType,
    String? description,
    List<String>? relays,
  }) async {
    throw UnimplementedError();
  }

  @override
  Future<Circle> acceptInvitation(List<int> mlsGroupId) async {
    throw UnimplementedError();
  }

  @override
  Future<void> declineInvitation(List<int> mlsGroupId) async {}

  @override
  Future<LeaveDelivery> leaveCircle({required List<int> mlsGroupId}) async =>
      LeaveDelivery.left;

  @override
  Future<ChangeDelivery> removeMember({
    required List<int> mlsGroupId,
    required String memberPubkeyHex,
  }) async => ChangeDelivery.applied;

  @override
  Future<Invitation?> processGiftWrappedInvitation({
    required List<int> identitySecretBytes,
    required String giftWrapEventJson,
  }) async {
    throw UnimplementedError();
  }

  @override
  Future<LocationSeal> sealLocation({
    required List<int> mlsGroupId,
    required double latitude,
    required double longitude,
    BigInt? sendsEpoch,
  }) async => throw UnimplementedError();

  @override
  Future<LocationPublishFfi> publishSealedLocation(LocationSealed seal) async =>
      throw UnimplementedError();

  @override
  Future<String> signDeletionEvent({
    required List<int> identitySecretBytes,
    required List<String> eventIds,
  }) async => throw UnimplementedError();
}

/// Mock circle service that throws on processGiftWrappedInvitation.
class _MockCircleServiceThrowsOnProcess
    with CircleServiceRetentionStubs
    implements CircleService {
  _MockCircleServiceThrowsOnProcess({required this.exception});

  final Exception exception;

  @override
  Future<List<Invitation>> getPendingInvitations() async => [];

  @override
  Future<List<Circle>> getVisibleCircles() async => [];

  @override
  Future<Circle?> getCircle(List<int> mlsGroupId) async => null;

  @override
  Future<List<CircleMember>> getMembers(List<int> mlsGroupId) async => [];

  @override
  Future<CircleCreationResult> createCircle({
    required List<KeyPackageData> memberKeyPackages,
    required String name,
    required CircleType circleType,
    String? description,
    List<String>? relays,
  }) async {
    throw UnimplementedError();
  }

  @override
  Future<Circle> acceptInvitation(List<int> mlsGroupId) async {
    throw UnimplementedError();
  }

  @override
  Future<void> declineInvitation(List<int> mlsGroupId) async {}

  @override
  Future<LeaveDelivery> leaveCircle({required List<int> mlsGroupId}) async =>
      LeaveDelivery.left;

  @override
  Future<ChangeDelivery> removeMember({
    required List<int> mlsGroupId,
    required String memberPubkeyHex,
  }) async => ChangeDelivery.applied;

  @override
  Future<Invitation?> processGiftWrappedInvitation({
    required List<int> identitySecretBytes,
    required String giftWrapEventJson,
  }) async {
    throw exception;
  }

  @override
  Future<LocationSeal> sealLocation({
    required List<int> mlsGroupId,
    required double latitude,
    required double longitude,
    BigInt? sendsEpoch,
  }) async => throw UnimplementedError();

  @override
  Future<LocationPublishFfi> publishSealedLocation(LocationSealed seal) async =>
      throw UnimplementedError();

  @override
  Future<String> signDeletionEvent({
    required List<int> identitySecretBytes,
    required List<String> eventIds,
  }) async => throw UnimplementedError();
}

/// Mock identity service for testing.
class _MockIdentityService implements IdentityService {
  _MockIdentityService({required this.identityExists});

  /// Whether an identity exists (controls return value of getIdentity).
  final bool identityExists;

  static final _testIdentity = Identity(
    pubkeyHex:
        'abc123def456abc123def456abc123def456abc123def456abc123def456abcd',
    npub: 'npub1test',
    createdAt: DateTime(2024),
  );

  static final _testSecretBytes = List<int>.generate(32, (i) => i);

  @override
  Future<Identity?> getIdentity() async {
    return identityExists ? _testIdentity : null;
  }

  @override
  // A fresh copy per call: the contract on `IdentityService` is that
  // ownership transfers, and a caller that scrubs what it is handed would
  // zero this STATIC for every later test in the file.
  Future<List<int>> getSecretBytes() async =>
      Uint8List.fromList(_testSecretBytes);

  @override
  Future<bool> hasIdentity() async => identityExists;

  @override
  Future<Identity> createIdentity() async => _testIdentity;

  @override
  Future<Identity> importFromNsec(String nsec) async => _testIdentity;

  @override
  Future<String> exportNsec() async => 'nsec1test';

  @override
  Future<String> sign(Uint8List messageHash) async => 'signature';

  @override
  Future<String> getPubkeyHex() async => _testIdentity.pubkeyHex;

  @override
  Future<void> deleteIdentity() async {}

  @override
  Future<String?> getDisplayName() async => null;

  @override
  Future<void> setDisplayName(String? name) async {}

  @override
  Future<void> clearCache() async {}
}

/// Mock relay service for testing.
class _MockRelayService with FakeSendsLatch implements RelayService {
  @override
  Future<CatchupResult> runCatchup({
    required CircleManagerFfi circle,
    required String ownPubkeyHex,
    required BackgroundSendsFfi sends,
    int maxDurationSecs = 20,
  }) async => const CatchupResult.empty();

  @override
  Future<CatchupResult> runRefusedRefetch({
    required CircleManagerFfi circle,
    required bool Function() inFront,
    required BackgroundSendsRead background,
    int maxDurationSecs = 20,
  }) async => const CatchupResult.empty();

  @override
  Future<KeyPackageMaintenanceOutcome> maintainKeyPackage({
    required CircleManagerFfi circle,
    required bool foreground,
  }) async => const KeyPackageMaintenanceHealthy(
    canonicalOnRelays: 1,
    respondersProbed: 1,
  );

  @override
  Future<RelayListMaintenanceResult> maintainRelayList({
    required CircleManagerFfi circle,
    required List<int> identitySecretBytes,
    required bool Function() inFront,
    required BackgroundSendsRead background,
  }) async => const RelayListMaintenanceResult.failed();

  @override
  Future<SubscriptionHealthResult> maintainSubscriptionHealth({
    required bool foreground,
  }) async => const SubscriptionHealthResult.empty();

  _MockRelayService({
    this.giftWraps = const [],
    this.shouldThrowOnFetch = false,
  });

  final List<String> giftWraps;
  final bool shouldThrowOnFetch;

  /// Records the `relays` argument of the most recent [`fetchGiftWraps`]
  /// call so tests can assert the two-plane poll-target set.
  List<String>? lastFetchRelays;

  /// The `since` of the most recent [`fetchGiftWraps`] call.
  DateTime? lastFetchSince;

  @override
  Future<List<String>> fetchGiftWraps({
    required List<String> relays,
    DateTime? since,
  }) async {
    lastFetchRelays = relays;
    lastFetchSince = since;
    if (shouldThrowOnFetch) {
      throw const RelayServiceException('Network error');
    }
    return giftWraps;
  }

  @override
  Future<List<RelayGiftWrapFetch>> fetchGiftWrapsPerRelay({
    required List<String> relays,
    DateTime? since,
  }) async => [];

  @override
  Future<List<String>> fetchNip65Relays(String pubkey) async => [];

  @override
  Future<KeyPackageData?> fetchKeyPackage(
    String pubkey, {
    List<int>? mlsGroupId,
  }) async => null;

  @override
  Future<PublishResult> publishEvent({
    required String eventJson,
    required List<String> relays,
  }) async {
    throw UnimplementedError();
  }

  @override
  Future<List<String>> fetchGroupMessages({
    required List<int> nostrGroupId,
    required List<String> relays,
    DateTime? since,
    int? limit,
  }) async => [];

  @override
  Future<void> disconnectRelay(String url) async {}
}

/// Mock service where [processGiftWrappedInvitation] always returns null —
/// simulates the FFI returning `Ok(None)` for already-processed gift wraps
/// (i.e., `CircleError::AlreadyProcessed` mapped to `null` in Dart).
class _MockCircleServiceReturnsNull
    with CircleServiceRetentionStubs
    implements CircleService {
  @override
  Future<List<Invitation>> getPendingInvitations() async => [];

  @override
  Future<List<Circle>> getVisibleCircles() async => [];

  @override
  Future<Circle?> getCircle(List<int> mlsGroupId) async => null;

  @override
  Future<List<CircleMember>> getMembers(List<int> mlsGroupId) async => [];

  @override
  Future<CircleCreationResult> createCircle({
    required List<KeyPackageData> memberKeyPackages,
    required String name,
    required CircleType circleType,
    String? description,
    List<String>? relays,
  }) async => throw UnimplementedError();

  @override
  Future<Circle> acceptInvitation(List<int> mlsGroupId) async =>
      throw UnimplementedError();

  @override
  Future<void> declineInvitation(List<int> mlsGroupId) async {}

  @override
  Future<LeaveDelivery> leaveCircle({required List<int> mlsGroupId}) async =>
      LeaveDelivery.left;

  @override
  Future<ChangeDelivery> removeMember({
    required List<int> mlsGroupId,
    required String memberPubkeyHex,
  }) async => ChangeDelivery.applied;

  @override
  Future<Invitation?> processGiftWrappedInvitation({
    required List<int> identitySecretBytes,
    required String giftWrapEventJson,
  }) async => null; // Already-processed — silent no-op.

  @override
  Future<LocationSeal> sealLocation({
    required List<int> mlsGroupId,
    required double latitude,
    required double longitude,
    BigInt? sendsEpoch,
  }) async => throw UnimplementedError();

  @override
  Future<LocationPublishFfi> publishSealedLocation(LocationSealed seal) async =>
      throw UnimplementedError();

  @override
  Future<String> signDeletionEvent({
    required List<int> identitySecretBytes,
    required List<String> eventIds,
  }) async => throw UnimplementedError();
}

/// Mock service for mixed-batch tests: the first call returns a real
/// [Invitation], the second call returns null (already-processed).
class _MockCircleServiceMixedBatch
    with CircleServiceRetentionStubs
    implements CircleService {
  int _callCount = 0;

  @override
  Future<List<Invitation>> getPendingInvitations() async => [];

  @override
  Future<List<Circle>> getVisibleCircles() async => [];

  @override
  Future<Circle?> getCircle(List<int> mlsGroupId) async => null;

  @override
  Future<List<CircleMember>> getMembers(List<int> mlsGroupId) async => [];

  @override
  Future<CircleCreationResult> createCircle({
    required List<KeyPackageData> memberKeyPackages,
    required String name,
    required CircleType circleType,
    String? description,
    List<String>? relays,
  }) async => throw UnimplementedError();

  @override
  Future<Circle> acceptInvitation(List<int> mlsGroupId) async =>
      throw UnimplementedError();

  @override
  Future<void> declineInvitation(List<int> mlsGroupId) async {}

  @override
  Future<LeaveDelivery> leaveCircle({required List<int> mlsGroupId}) async =>
      LeaveDelivery.left;

  @override
  Future<ChangeDelivery> removeMember({
    required List<int> mlsGroupId,
    required String memberPubkeyHex,
  }) async => ChangeDelivery.applied;

  @override
  Future<Invitation?> processGiftWrappedInvitation({
    required List<int> identitySecretBytes,
    required String giftWrapEventJson,
  }) async {
    _callCount++;
    if (_callCount == 1) {
      // First gift wrap is new — return a real invitation.
      return Invitation(
        mlsGroupId: const [0xAA, 0xBB, 0xCC, 0xDD],
        circleName: 'New Circle',
        inviterPubkey: 'alice_pubkey',
        inviterNpub: 'npub1alice',
        invitedAt: DateTime.now(),
      );
    }
    // Subsequent calls → already-processed (null).
    return null;
  }

  @override
  Future<LocationSeal> sealLocation({
    required List<int> mlsGroupId,
    required double latitude,
    required double longitude,
    BigInt? sendsEpoch,
  }) async => throw UnimplementedError();

  @override
  Future<LocationPublishFfi> publishSealedLocation(LocationSealed seal) async =>
      throw UnimplementedError();

  @override
  Future<String> signDeletionEvent({
    required List<int> identitySecretBytes,
    required List<String> eventIds,
  }) async => throw UnimplementedError();
}
