/// Tests for circles providers.
///
/// Verifies that:
/// - circlesProvider loads circles correctly
/// - circlesProvider tells a failed read from an empty list
/// - selectedCircleProvider manages selection state
library;

import 'dart:async';

import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:haven/src/providers/circles_provider.dart';
import 'package:haven/src/providers/service_providers.dart';
import 'package:haven/src/rust/api.dart'
    show DeviceClockComplaintFfi, LocationPublishFfi;
import 'package:haven/src/services/circle_service.dart';
import 'package:haven/src/services/clock_skew_detector.dart' show ClockedSend;
import 'package:haven/src/services/identity_service.dart';

import '../mocks/mock_circle_service.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  /// A container over [service], with an identity stored unless [identity]
  /// says otherwise.
  ProviderContainer containerOver(
    CircleService service, {
    IdentityService? identity,
  }) {
    final container = ProviderContainer(
      overrides: [
        circleServiceProvider.overrideWithValue(service),
        identityServiceProvider.overrideWithValue(
          identity ?? _ScriptedIdentity(() async => true),
        ),
      ],
    );
    addTearDown(container.dispose);
    return container;
  }

  /// What the selector and the sheet draw for [state]: its list, or `null`
  /// where they draw the spinner or the error instead.
  List<Circle>? shownBy(AsyncValue<List<Circle>> state) => state.when(
    skipError: true,
    data: (circles) => circles,
    loading: () => null,
    error: (_, _) => null,
  );

  group('circlesProvider', () {
    test('returns empty list when service returns empty', () async {
      final mockService = MockCircleService();
      final container = ProviderContainer(
        overrides: [circleServiceProvider.overrideWithValue(mockService)],
      );
      addTearDown(container.dispose);

      final circles = await container.read(circlesProvider.future);

      expect(circles, isEmpty);
      expect(mockService.methodCalls, contains('getVisibleCircles'));
    });

    test('with no circle left, a complaint about the time on a location goes; '
        'one about a KeyPackage stands', () async {
      final container = containerOver(MockCircleService());
      final detector = container.read(clockSkewDetectorProvider)
        ..recordRelayRejection(
          ClockedSend.location,
          DeviceClockComplaintFfi.ahead,
        )
        ..recordRelayRejection(
          ClockedSend.keyPackage,
          DeviceClockComplaintFfi.ahead,
        );
      await container.read(circlesProvider.future);
      expect(detector.complaintAbout(ClockedSend.location), isNull);
      expect(detector.complaintAbout(ClockedSend.keyPackage), isNotNull);
    });

    test('a complaint about the time on a change stands while a leave is '
        'owed, and goes when the last leave ends', () async {
      // The core lists a circle until its leave ends, and deletes its row
      // with it.
      final circles = [TestCircleFactory.createCircle()];
      final container = containerOver(MockCircleService(circles: circles));
      final detector = container.read(clockSkewDetectorProvider)
        ..recordRelayRejection(
          ClockedSend.change,
          DeviceClockComplaintFfi.ahead,
        );

      await container.read(circlesProvider.future);
      expect(detector.complaintAbout(ClockedSend.change), isNotNull);

      circles.clear();
      container.invalidate(circlesProvider);
      await container.read(circlesProvider.future);
      expect(detector.complaintAbout(ClockedSend.change), isNull);
    });

    for (final (left, service) in [
      (
        'a circle is left',
        MockCircleService(circles: [TestCircleFactory.createCircle()]),
      ),
      (
        'the circles could not be read',
        MockCircleService(shouldThrowOnGetCircles: true),
      ),
    ]) {
      test('while $left, a complaint about the time on a location '
          'stands', () async {
        final container = containerOver(service);
        final detector = container.read(clockSkewDetectorProvider)
          ..recordRelayRejection(
            ClockedSend.location,
            DeviceClockComplaintFfi.ahead,
          );
        await container
            .read(circlesProvider.future)
            .then((_) {}, onError: (Object _) {});
        expect(detector.complaintAbout(ClockedSend.location), isNotNull);
      });
    }

    test('returns circles from service', () async {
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
      final container = ProviderContainer(
        overrides: [circleServiceProvider.overrideWithValue(mockService)],
      );
      addTearDown(container.dispose);

      final circles = await container.read(circlesProvider.future);

      expect(circles.length, 2);
      expect(circles[0].displayName, 'Family');
      expect(circles[1].displayName, 'Friends');
    });

    test('a failed read is a failure, never an empty list', () async {
      final container = containerOver(
        MockCircleService(
          shouldThrowOnGetCircles: true,
          errorMessage: 'Storage error',
        ),
      );

      await expectLater(
        container.read(circlesProvider.future),
        throwsA(isA<CircleServiceException>()),
      );

      final state = container.read(circlesProvider);
      expect(state.hasError, isTrue);
      expect(
        state.hasValue,
        isFalse,
        reason: 'a list that could not be read was answered as "no circles"',
      );
    });

    test("a failure that is not the service's own is a failure too", () async {
      final container = containerOver(_ThrowingCircleService());

      await expectLater(
        container.read(circlesProvider.future),
        throwsA(isA<Exception>()),
      );
      expect(container.read(circlesProvider).hasValue, isFalse);
    });

    test('an Error, not only an Exception, is contained', () async {
      // An FFI failure need not extend Exception. Nobody awaits the read
      // here, as nobody does behind a widget: the failure must end as the
      // provider's state and nowhere else.
      final uncaught = <Object>[];
      late final ProviderContainer container;
      await runZonedGuarded(() async {
        container = containerOver(_ThrowingErrorCircleService())
          ..listen(circlesProvider, (_, _) {});
        await pumpEventQueue();
      }, (error, _) => uncaught.add(error));

      expect(uncaught, isEmpty, reason: 'the Error left the provider');
      final state = container.read(circlesProvider);
      expect(state.error, isA<StateError>());
      expect(state.hasValue, isFalse);
    });

    test('a failed re-read keeps the list that was read', () async {
      final circle = TestCircleFactory.createCircle(displayName: 'Family');
      final service = MockCircleService(circles: [circle]);
      final container = containerOver(service)
        ..listen(circlesProvider, (_, _) {});
      await container.read(circlesProvider.future);

      service.shouldThrowOnGetCircles = true;
      container.invalidate(circlesProvider);
      await expectLater(
        container.read(circlesProvider.future),
        throwsA(isA<CircleServiceException>()),
        reason: 'an awaiter is told the re-read failed',
      );

      final state = container.read(circlesProvider);
      expect(state.hasError, isTrue);
      expect(state.valueOrNull, [circle]);
      expect(shownBy(state), [circle]);
    });

    test('a re-read in flight keeps the list that was read', () async {
      final circle = TestCircleFactory.createCircle(displayName: 'Family');
      final service = MockCircleService(circles: [circle]);
      final container = containerOver(service)
        ..listen(circlesProvider, (_, _) {});
      await container.read(circlesProvider.future);

      final gate = Completer<void>();
      service.getVisibleCirclesGate = gate.future;
      container.invalidate(circlesProvider);
      await pumpEventQueue();

      final state = container.read(circlesProvider);
      expect(state.isLoading, isTrue, reason: 'premise: the re-read is out');
      expect(shownBy(state), [circle]);
      gate.complete();
      await container.read(circlesProvider.future);
    });

    test("a wiped service's refusal is the empty list, and replaces the list "
        'that was read', () async {
      // A logout: the identity is gone, so "none" is the answer — and only
      // an answer drops the list a failed read keeps.
      final circle = TestCircleFactory.createCircle(displayName: 'Family');
      final service = _WipeableCircleService(circle);
      final container = containerOver(service)
        ..listen(circlesProvider, (_, _) {});
      expect(await container.read(circlesProvider.future), [circle]);

      await service.closeAndInvalidate();
      container.invalidate(circlesProvider);

      expect(await container.read(circlesProvider.future), isEmpty);
      final state = container.read(circlesProvider);
      expect(state.hasError, isFalse);
      expect(state.valueOrNull, isEmpty);
    });

    test('with no identity stored, a failed read is the empty list', () async {
      final container = containerOver(
        MockCircleService(shouldThrowOnGetCircles: true),
        identity: _ScriptedIdentity(() async => false),
      );

      expect(await container.read(circlesProvider.future), isEmpty);
      expect(container.read(circlesProvider).hasError, isFalse);
    });

    test('while storage cannot say whether an identity is stored, a failed '
        'read stays a failure', () async {
      final container = containerOver(
        MockCircleService(shouldThrowOnGetCircles: true),
        identity: _ScriptedIdentity(
          () async => throw const IdentityStorageUnavailableException(),
        ),
      );

      await expectLater(
        container.read(circlesProvider.future),
        throwsA(isA<CircleServiceException>()),
      );
      expect(container.read(circlesProvider).hasValue, isFalse);
    });

    test(
      'a read that succeeds never asks whether an identity is stored',
      () async {
        var asked = 0;
        final container = containerOver(
          MockCircleService(),
          identity: _ScriptedIdentity(() async {
            asked++;
            return true;
          }),
        );

        await container.read(circlesProvider.future);

        expect(asked, 0);
      },
    );
  });

  group('selectedCircleIdProvider', () {
    test('initially returns null', () {
      final container = ProviderContainer();
      addTearDown(container.dispose);

      final selectedId = container.read(selectedCircleIdProvider);

      expect(selectedId, isNull);
    });

    test('can set and get selected ID', () {
      final container = ProviderContainer();
      addTearDown(container.dispose);

      container.read(selectedCircleIdProvider.notifier).state = [1, 2, 3];

      final selectedId = container.read(selectedCircleIdProvider);

      expect(selectedId, [1, 2, 3]);
    });

    test('can clear selection by setting to null', () {
      final container = ProviderContainer();
      addTearDown(container.dispose);

      container.read(selectedCircleIdProvider.notifier).state = [1, 2, 3];
      container.read(selectedCircleIdProvider.notifier).state = null;

      expect(container.read(selectedCircleIdProvider), isNull);
    });
  });

  group('selectedCircleProvider (derived)', () {
    test('returns null when no circle is selected', () {
      final mockService = MockCircleService();
      final container = ProviderContainer(
        overrides: [circleServiceProvider.overrideWithValue(mockService)],
      );
      addTearDown(container.dispose);

      final selected = container.read(selectedCircleProvider);

      expect(selected, isNull);
    });

    test('returns matching circle from circlesProvider', () async {
      final testCircle = TestCircleFactory.createCircle(
        displayName: 'Test',
        mlsGroupId: [10, 20, 30],
      );
      final mockService = MockCircleService(circles: [testCircle]);

      final container = ProviderContainer(
        overrides: [circleServiceProvider.overrideWithValue(mockService)],
      );
      addTearDown(container.dispose);

      // Load circles first so circlesProvider has data
      await container.read(circlesProvider.future);

      // Select the circle by ID
      container.read(selectedCircleIdProvider.notifier).state = [10, 20, 30];

      final selected = container.read(selectedCircleProvider);

      expect(selected, isNotNull);
      expect(selected!.displayName, 'Test');
    });

    test("keeps the selection when the circle's routing id rotates", () async {
      final circles = [
        TestCircleFactory.createCircle(
          mlsGroupId: [10, 20, 30],
          nostrGroupId: [1, 1],
        ),
      ];
      final container = ProviderContainer(
        overrides: [
          circleServiceProvider.overrideWithValue(
            MockCircleService(circles: circles),
          ),
        ],
      );
      addTearDown(container.dispose);
      await container.read(circlesProvider.future);
      container.read(selectedCircleIdProvider.notifier).state = [10, 20, 30];

      circles[0] = TestCircleFactory.createCircle(
        mlsGroupId: [10, 20, 30],
        nostrGroupId: [2, 2],
      );
      container.invalidate(circlesProvider);
      await container.read(circlesProvider.future);

      expect(container.read(selectedCircleProvider)?.nostrGroupId, [2, 2]);
    });

    test('returns null when selected ID not in circles list', () async {
      final mockService = MockCircleService(
        circles: [
          TestCircleFactory.createCircle(mlsGroupId: [1, 2, 3]),
        ],
      );

      final container = ProviderContainer(
        overrides: [circleServiceProvider.overrideWithValue(mockService)],
      );
      addTearDown(container.dispose);

      await container.read(circlesProvider.future);
      container.read(selectedCircleIdProvider.notifier).state = [99, 99, 99];

      final selected = container.read(selectedCircleProvider);

      expect(selected, isNull);
    });

    test('a failed re-read keeps the selected circle', () async {
      final circle = TestCircleFactory.createCircle(mlsGroupId: [10, 20, 30]);
      final service = MockCircleService(circles: [circle]);
      final container = containerOver(service)
        ..listen(selectedCircleProvider, (_, _) {});
      await container.read(circlesProvider.future);
      container.read(selectedCircleIdProvider.notifier).state = [10, 20, 30];
      expect(container.read(selectedCircleProvider), circle);

      service.shouldThrowOnGetCircles = true;
      container.invalidate(circlesProvider);
      await expectLater(
        container.read(circlesProvider.future),
        throwsA(isA<CircleServiceException>()),
      );

      expect(
        container.read(selectedCircleProvider),
        circle,
        reason:
            'a list that could not be re-read deselected the circle, and '
            'with it every marker drawn for it',
      );
    });

    test('a re-read in flight keeps the selected circle', () async {
      final circle = TestCircleFactory.createCircle(mlsGroupId: [10, 20, 30]);
      final service = MockCircleService(circles: [circle]);
      final container = containerOver(service)
        ..listen(selectedCircleProvider, (_, _) {});
      await container.read(circlesProvider.future);
      container.read(selectedCircleIdProvider.notifier).state = [10, 20, 30];

      final gate = Completer<void>();
      service.getVisibleCirclesGate = gate.future;
      container.invalidate(circlesProvider);
      await pumpEventQueue();

      expect(container.read(circlesProvider).isLoading, isTrue);
      expect(container.read(selectedCircleProvider), circle);
      gate.complete();
      await container.read(circlesProvider.future);
    });

    test('updates when circlesProvider refreshes with new members', () async {
      // Start with an empty-member circle
      final circleV1 = TestCircleFactory.createCircle(
        displayName: 'Family',
        mlsGroupId: [1, 2, 3],
      );

      // Use overrideWith so we can change the returned data
      var currentCircles = [circleV1];
      final container = ProviderContainer(
        overrides: [
          circlesProvider.overrideWith((ref) async => currentCircles),
        ],
      );
      addTearDown(container.dispose);

      await container.read(circlesProvider.future);
      container.read(selectedCircleIdProvider.notifier).state = [1, 2, 3];

      // First read — gets original circle with no members
      final selected = container.read(selectedCircleProvider);
      expect(selected!.members, isEmpty);

      // Update to return circle with a member
      final circleV2 = TestCircleFactory.createCircle(
        displayName: 'Family',
        mlsGroupId: [1, 2, 3],
        members: [
          const CircleMember(
            pubkey: 'new-member-pubkey',
            npub: 'npub1new-member-pubkey',
            isAdmin: false,
          ),
        ],
      );
      currentCircles = [circleV2];

      // Invalidate circlesProvider — simulates what happens when
      // a group update commit is processed
      container.invalidate(circlesProvider);
      await container.read(circlesProvider.future);

      // Derived selectedCircleProvider now reflects the updated member
      final updated = container.read(selectedCircleProvider);
      expect(updated, isNotNull);
      expect(updated!.members, hasLength(1));
      expect(updated.members.first.pubkey, 'new-member-pubkey');
    });
  });
}

/// An identity service whose only answer is whether an identity is stored.
class _ScriptedIdentity extends Fake implements IdentityService {
  _ScriptedIdentity(this._stored);

  final Future<bool> Function() _stored;

  @override
  Future<bool> hasIdentity() => _stored();
}

/// Holds one circle until it is wiped, then refuses every read as the real
/// service does behind its latch.
class _WipeableCircleService extends MockCircleService {
  _WipeableCircleService(Circle circle) : super(circles: [circle]);

  bool _wiped = false;

  @override
  Future<List<Circle>> getVisibleCircles() async {
    if (_wiped) throw const CircleServiceWipedException();
    return super.getVisibleCircles();
  }

  @override
  Future<void> closeAndInvalidate() async {
    _wiped = true;
    return super.closeAndInvalidate();
  }
}

/// A circle service that throws a generic exception.
class _ThrowingCircleService implements CircleService {
  @override
  Future<List<Circle>> getVisibleCircles() async {
    throw Exception('Keyring not available');
  }

  @override
  Future<void> resetAllSyncCursors() async {}

  @override
  Future<StoredCircleSelection> circleSelection() async =>
      const CircleSelectionUnknown();

  @override
  Future<CircleSelectionWrite> setCircleSelection(
    List<int>? mlsGroupId,
  ) async => CircleSelectionWrite.notStored;

  @override
  Future<CircleNamesPreview> circleNamesPreview() async =>
      const CircleNamesUnknown();

  @override
  Future<CircleRecoveryCause?> circleRecovery(Circle circle) async => null;

  @override
  Future<List<String>> unmadeRemovalMembers(List<int> mlsGroupId) async =>
      const [];

  @override
  Future<void> closeAndInvalidate() async {}

  @override
  Future<void> wipeAllMlsState() async {}

  @override
  Future<void> acknowledgeStorageReset() async {}

  @override
  Future<bool> retryQuarantinedCircle(List<int> mlsGroupId) async => false;

  @override
  Future<KeyPackageAdmission> checkMemberKeyPackage({
    required String keyPackageJson,
    List<int>? mlsGroupId,
  }) async => KeyPackageAdmission.admissible;

  @override
  Future<void> pruneProcessedGiftWraps({DateTime? now}) async {}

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
  Future<List<Invitation>> getPendingInvitations() async => [];

  @override
  Future<Circle> acceptInvitation(List<int> mlsGroupId) async {
    throw UnimplementedError();
  }

  @override
  Future<Invitation?> processGiftWrappedInvitation({
    required List<int> identitySecretBytes,
    required String giftWrapEventJson,
  }) async {
    throw UnimplementedError();
  }

  @override
  Future<void> declineInvitation(List<int> mlsGroupId) async {}

  @override
  Future<LeaveDelivery> leaveCircle({required List<int> mlsGroupId}) async =>
      LeaveDelivery.left;

  @override
  Future<List<RejoinOffer>> rejoinOffersForInvitation(
    List<int> invitationId,
  ) async => const [];

  @override
  Future<Circle> confirmGroupRejoin(
    List<int> invitationId,
    RejoinOffer offer,
  ) => throw UnimplementedError();

  @override
  Future<void> declineGroupRejoin(List<int> invitationId) async {}

  @override
  Future<ChangeDelivery> removeMember({
    required List<int> mlsGroupId,
    required String memberPubkeyHex,
  }) async => ChangeDelivery.applied;

  @override
  Future<AddMemberResult> addMember({
    required List<int> mlsGroupId,
    required List<KeyPackageData> memberKeyPackages,
  }) async => throw UnimplementedError();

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
  Future<void> upsertLastKnownLocation({
    required List<int> nostrGroupId,
    required String senderPubkey,
    required double latitude,
    required double longitude,
    required String geohash,
    required DateTime timestamp,
    required DateTime expiresAt,
    required DateTime purgeAfter,
    required DateTime updatedAt,
    String? displayName,
  }) async {}

  @override
  Future<List<DecryptedLocation>> snapshotLastKnownForCircle({
    required List<int> nostrGroupId,
    DateTime? now,
  }) async => const [];

  @override
  Future<void> removeLastKnownMember({
    required List<int> nostrGroupId,
    required String senderPubkey,
  }) async {}

  @override
  Future<void> removeLastKnownCircle({required List<int> nostrGroupId}) async {}

  @override
  Future<void> wipeAllLastKnownLocations() async {}

  @override
  Future<int> pruneExpiredLastKnown({DateTime? now}) async => 0;

  @override
  Future<List<DirectoryEntry>> rankedDirectoryMembers({DateTime? now}) async =>
      const [];

  @override
  Future<bool> reconcileMemberDirectory({DateTime? now}) async => true;

  @override
  Future<Map<String, String>> allContactDisplayNames() async => const {};

  @override
  Future<IngestResult> ingestEvent({required String eventJson}) async =>
      throw UnimplementedError();

  @override
  Future<String> signDeletionEvent({
    required List<int> identitySecretBytes,
    required List<String> eventIds,
  }) async => throw UnimplementedError();

  @override
  Future<String?> getContactDisplayName({required String pubkey}) async => null;

  @override
  Future<void> setContactDisplayName({
    required String pubkey,
    String? displayName,
  }) async {}

  @override
  Future<EpochRepairResult> repairCircleEpoch(
    Circle circle, {
    required String selfPubkeyHex,
  }) async => const EpochRepairScheduled();

  @override
  Future<ChangeDelivery> updateCircleRelays({
    required List<int> mlsGroupId,
    required List<String> newRelays,
  }) async => ChangeDelivery.applied;
}

/// A circle service that throws an Error (not Exception).
///
/// This simulates FFI errors that may not extend Exception.
class _ThrowingErrorCircleService implements CircleService {
  @override
  Future<List<Circle>> getVisibleCircles() async {
    // Throw an Error, not an Exception - simulates FFI behavior
    throw StateError('MLS error: Storage Error: Keyring not available');
  }

  @override
  Future<void> resetAllSyncCursors() async {}

  @override
  Future<StoredCircleSelection> circleSelection() async =>
      const CircleSelectionUnknown();

  @override
  Future<CircleSelectionWrite> setCircleSelection(
    List<int>? mlsGroupId,
  ) async => CircleSelectionWrite.notStored;

  @override
  Future<CircleNamesPreview> circleNamesPreview() async =>
      const CircleNamesUnknown();

  @override
  Future<CircleRecoveryCause?> circleRecovery(Circle circle) async => null;

  @override
  Future<List<String>> unmadeRemovalMembers(List<int> mlsGroupId) async =>
      const [];

  @override
  Future<void> closeAndInvalidate() async {}

  @override
  Future<void> wipeAllMlsState() async {}

  @override
  Future<void> acknowledgeStorageReset() async {}

  @override
  Future<bool> retryQuarantinedCircle(List<int> mlsGroupId) async => false;

  @override
  Future<KeyPackageAdmission> checkMemberKeyPackage({
    required String keyPackageJson,
    List<int>? mlsGroupId,
  }) async => KeyPackageAdmission.admissible;

  @override
  Future<void> pruneProcessedGiftWraps({DateTime? now}) async {}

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
  Future<List<Invitation>> getPendingInvitations() async => [];

  @override
  Future<Circle> acceptInvitation(List<int> mlsGroupId) async {
    throw UnimplementedError();
  }

  @override
  Future<Invitation?> processGiftWrappedInvitation({
    required List<int> identitySecretBytes,
    required String giftWrapEventJson,
  }) async {
    throw UnimplementedError();
  }

  @override
  Future<void> declineInvitation(List<int> mlsGroupId) async {}

  @override
  Future<LeaveDelivery> leaveCircle({required List<int> mlsGroupId}) async =>
      LeaveDelivery.left;

  @override
  Future<List<RejoinOffer>> rejoinOffersForInvitation(
    List<int> invitationId,
  ) async => const [];

  @override
  Future<Circle> confirmGroupRejoin(
    List<int> invitationId,
    RejoinOffer offer,
  ) => throw UnimplementedError();

  @override
  Future<void> declineGroupRejoin(List<int> invitationId) async {}

  @override
  Future<ChangeDelivery> removeMember({
    required List<int> mlsGroupId,
    required String memberPubkeyHex,
  }) async => ChangeDelivery.applied;

  @override
  Future<AddMemberResult> addMember({
    required List<int> mlsGroupId,
    required List<KeyPackageData> memberKeyPackages,
  }) async => throw UnimplementedError();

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
  Future<void> upsertLastKnownLocation({
    required List<int> nostrGroupId,
    required String senderPubkey,
    required double latitude,
    required double longitude,
    required String geohash,
    required DateTime timestamp,
    required DateTime expiresAt,
    required DateTime purgeAfter,
    required DateTime updatedAt,
    String? displayName,
  }) async {}

  @override
  Future<List<DecryptedLocation>> snapshotLastKnownForCircle({
    required List<int> nostrGroupId,
    DateTime? now,
  }) async => const [];

  @override
  Future<void> removeLastKnownMember({
    required List<int> nostrGroupId,
    required String senderPubkey,
  }) async {}

  @override
  Future<void> removeLastKnownCircle({required List<int> nostrGroupId}) async {}

  @override
  Future<void> wipeAllLastKnownLocations() async {}

  @override
  Future<int> pruneExpiredLastKnown({DateTime? now}) async => 0;

  @override
  Future<List<DirectoryEntry>> rankedDirectoryMembers({DateTime? now}) async =>
      const [];

  @override
  Future<bool> reconcileMemberDirectory({DateTime? now}) async => true;

  @override
  Future<Map<String, String>> allContactDisplayNames() async => const {};

  @override
  Future<IngestResult> ingestEvent({required String eventJson}) async =>
      throw UnimplementedError();

  @override
  Future<String> signDeletionEvent({
    required List<int> identitySecretBytes,
    required List<String> eventIds,
  }) async => throw UnimplementedError();

  @override
  Future<String?> getContactDisplayName({required String pubkey}) async => null;

  @override
  Future<void> setContactDisplayName({
    required String pubkey,
    String? displayName,
  }) async {}

  @override
  Future<EpochRepairResult> repairCircleEpoch(
    Circle circle, {
    required String selfPubkeyHex,
  }) async => const EpochRepairScheduled();

  @override
  Future<ChangeDelivery> updateCircleRelays({
    required List<int> mlsGroupId,
    required List<String> newRelays,
  }) async => ChangeDelivery.applied;
}
