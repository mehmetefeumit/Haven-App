/// Mock implementation of [CircleService] for testing.
///
/// Provides controllable behavior for unit tests without requiring
/// Rust FFI or system keyring access.
library;

import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:haven/src/rust/api.dart'
    show LocationPublishFfi, SealedLocationFfi;
import 'package:haven/src/services/circle_service.dart';

/// A test pubkey in hex, paired with [kTestNpub].
const String kTestPubkeyHex =
    'abc123def456abc123def456abc123def456abc123def456abc123def456abcd';

/// [kTestPubkeyHex] in NIP-19 bech32 form — a REAL encoding, checksum
/// included, not a hand-typed lookalike.
///
/// Fixtures must take both halves from here rather than writing two
/// independent literals: a widget renders one form and a test searches for
/// the other, so an unrelated pair turns "never renders the hex" into an
/// assertion about a string the widget was never going to produce.
const String kTestNpub =
    'npub140qj8hh5264uzg7773t2hsfrmm69d27py000g44tcy3aaazk40xskwpam3';

/// A mock [CircleService] for testing.
///
/// Allows tests to control:
/// - What circles are returned
/// - Whether operations succeed or fail
/// - Simulation of various error conditions
class MockCircleService implements CircleService {
  /// Creates a mock circle service.
  ///
  /// By default, returns empty lists and succeeds on all operations.
  MockCircleService({
    List<Circle>? circles,
    List<Invitation>? invitations,
    this.shouldThrowOnGetCircles = false,
    this.shouldThrowOnLeaveCircle = false,
    this.errorMessage = 'Mock error',
  }) : _circles = circles ?? [],
       _invitations = invitations ?? [];

  final List<Circle> _circles;

  /// Pending invitations returned by [getPendingInvitations].
  final List<Invitation> _invitations;

  /// Whether [getVisibleCircles] should throw an exception.
  ///
  /// Settable so a test can fail a re-read of a list that was read.
  bool shouldThrowOnGetCircles;

  /// Whether [leaveCircle] should throw an exception.
  ///
  /// Settable so a test can flip it after construction (e.g. to simulate a
  /// resume whose re-run leave still fails).
  bool shouldThrowOnLeaveCircle;

  /// The error message to use when throwing exceptions.
  final String errorMessage;

  /// Tracks method calls for verification in tests.
  final List<String> methodCalls = [];

  /// Decrypted location results to return (empty = no results this call).
  List<List<LocationEventResult>> decryptLocationResults = [];
  int _decryptIndex = 0;

  /// Resets the sequential-result indices for [decryptLocationResults] and
  /// [getMembersResults].
  ///
  /// Call this before Phase 2 of a two-phase test that reuses the same
  /// [MockCircleService] instance with a new result list, so the new list
  /// is consumed from index 0 rather than wherever Phase 1 left the cursor.
  void resetResultIndices() {
    _decryptIndex = 0;
    _getMembersIndex = 0;
  }

  /// Event JSONs passed to [ingestEvent], in call order.
  ///
  /// Exposed so tests can assert the order in which events were
  /// decrypted — notably that the service sorts events ascending by
  /// `created_at` before the decrypt loop. Distinct from [methodCalls]
  /// which only records that the method fired.
  final List<String> decryptCallEventJsons = [];

  /// When non-null, [getVisibleCircles] awaits this before answering, so a
  /// test can hold a roster re-read open.
  Future<void>? getVisibleCirclesGate;

  @override
  Future<List<Circle>> getVisibleCircles() async {
    methodCalls.add('getVisibleCircles');
    final gate = getVisibleCirclesGate;
    if (gate != null) await gate;
    if (shouldThrowOnGetCircles) {
      throw CircleServiceException(errorMessage);
    }
    return _circles;
  }

  @override
  Future<Circle?> getCircle(List<int> mlsGroupId) async {
    methodCalls.add('getCircle');
    final boom = getCircleThrows;
    if (boom != null) throw boom;
    return _circles
        .where((c) => _listEquals(c.mlsGroupId, mlsGroupId))
        .firstOrNull;
  }

  /// When set, [getCircle] throws it.
  Exception? getCircleThrows;

  /// Optional override for [getMembers].
  ///
  /// When non-null, successive [getMembers] calls consume entries from this
  /// list in order (each call pops the first entry). This lets tests simulate
  /// the post-commit member roster returned after [finalizePendingCommit].
  /// When the list is exhausted, falls back to the default (looks up the
  /// circle's member list).
  List<List<CircleMember>>? getMembersResults;
  int _getMembersIndex = 0;

  /// Number of leading [getMembers] calls that should throw before
  /// falling back to the regular result pipeline. Used to simulate a
  /// transient FFI failure on the first call and success on retries.
  int getMembersThrowCount = 0;

  @override
  Future<List<CircleMember>> getMembers(List<int> mlsGroupId) async {
    methodCalls.add('getMembers');
    if (getMembersThrowCount > 0) {
      getMembersThrowCount--;
      throw const CircleServiceException(
        'simulated transient getMembers failure',
      );
    }
    final results = getMembersResults;
    if (results != null && _getMembersIndex < results.length) {
      return results[_getMembersIndex++];
    }
    final circle = await getCircle(mlsGroupId);
    return circle?.members ?? [];
  }

  /// Configurable return value for [createCircle].
  ///
  /// When non-null, [createCircle] returns this value. When null, returns a
  /// default [CircleCreationResult] with welcomesSent == welcomesTotal ==
  /// `memberKeyPackages.length` (full delivery) and a circle built via
  /// [TestCircleFactory.createCircle] with the given [name].
  CircleCreationResult? createCircleResult;

  @override
  Future<CircleCreationResult> createCircle({
    required List<int> identitySecretBytes,
    required List<KeyPackageData> memberKeyPackages,
    required String name,
    required CircleType circleType,
    String? description,
    List<String>? relays,
  }) async {
    methodCalls.add('createCircle');
    return createCircleResult ??
        CircleCreationResult(
          circle: TestCircleFactory.createCircle(displayName: name),
          welcomesSent: memberKeyPackages.length,
          welcomesTotal: memberKeyPackages.length,
        );
  }

  @override
  Future<List<Invitation>> getPendingInvitations() async {
    methodCalls.add('getPendingInvitations');
    final boom = getPendingInvitationsThrows;
    if (boom != null) throw boom;
    return List<Invitation>.of(_invitations);
  }

  @override
  Future<Circle> acceptInvitation(List<int> mlsGroupId) async {
    methodCalls.add('acceptInvitation');
    throw UnimplementedError('acceptInvitation not implemented in mock');
  }

  @override
  Future<void> declineInvitation(List<int> mlsGroupId) async {
    methodCalls.add('declineInvitation');
  }

  /// What [rejoinOffersForInvitation] answers, in turn; once spent, the last.
  List<List<RejoinOffer>> rejoinOffers = const [[]];
  int _rejoinReads = 0;

  /// The offers [confirmGroupRejoin] was handed, in order.
  final List<RejoinOffer> confirmedOffers = [];

  /// What [confirmGroupRejoin] answers, in turn: a [Circle] or an exception
  /// to throw; once spent, the last.
  List<Object> rejoinConfirms = const [];
  int _rejoinConfirmsMade = 0;

  @override
  Future<List<RejoinOffer>> rejoinOffersForInvitation(
    List<int> invitationId,
  ) async {
    methodCalls.add('rejoinOffersForInvitation');
    final i = _rejoinReads < rejoinOffers.length
        ? _rejoinReads
        : rejoinOffers.length - 1;
    _rejoinReads++;
    return rejoinOffers[i];
  }

  @override
  Future<Circle> confirmGroupRejoin(
    List<int> invitationId,
    RejoinOffer offer,
  ) async {
    methodCalls.add('confirmGroupRejoin');
    confirmedOffers.add(offer);
    final i = _rejoinConfirmsMade < rejoinConfirms.length
        ? _rejoinConfirmsMade
        : rejoinConfirms.length - 1;
    _rejoinConfirmsMade++;
    final answer = rejoinConfirms[i];
    if (answer is Circle) return answer;
    throw answer as Exception;
  }

  @override
  Future<void> declineGroupRejoin(List<int> invitationId) async {
    methodCalls.add('declineGroupRejoin');
  }

  /// A REFERENCE (not a copy) to the last `identitySecretBytes` passed to
  /// [processGiftWrappedInvitation], so a test can assert the caller zeroized
  /// the buffer after use (Security Rule 9).
  List<int>? processGiftWrappedInvitationSecretRef;

  /// When true, [processGiftWrappedInvitation] throws (to prove the caller's
  /// zeroize still runs on the error path).
  bool shouldThrowOnProcessGiftWrappedInvitation = false;

  /// When set, answers [processGiftWrappedInvitation] for each wrap JSON in
  /// place of the default new invitation (a throw included).
  Future<Invitation?> Function(String giftWrapEventJson)?
  processGiftWrappedInvitationHandler;

  /// When set, [getPendingInvitations] throws it.
  Error? getPendingInvitationsThrows;

  @override
  Future<Invitation?> processGiftWrappedInvitation({
    required List<int> identitySecretBytes,
    required String giftWrapEventJson,
  }) async {
    methodCalls.add('processGiftWrappedInvitation');
    processGiftWrappedInvitationSecretRef = identitySecretBytes;
    if (shouldThrowOnProcessGiftWrappedInvitation) {
      throw Exception('mock process failure');
    }
    final handler = processGiftWrappedInvitationHandler;
    if (handler != null) return handler(giftWrapEventJson);
    return Invitation(
      mlsGroupId: const [1, 2, 3, 4],
      circleName: 'Mock Circle',
      inviterPubkey: 'mock_inviter_pubkey',
      inviterNpub: 'npub1mockinviter',
      invitedAt: DateTime.now(),
    );
  }

  // NOTE: `finalizePendingCommit` / `clearPendingCommit` /
  // `publishEvolutionEvent` were removed from `CircleService` — the Dark
  // Matter engine owns publish-before-apply for every commit internally
  // (see `NostrCircleService`'s `_publishAndConfirm`), so there is nothing
  // left for the receiver-side decrypt path to publish or finalize.

  // NOTE: `groupsNeedingSelfUpdate` / `selfUpdate` were removed from
  // `CircleService` — MIP-02/03 leaf-key rotation is now engine-internal
  // under Dark Matter (see `self_update_provider.dart`).

  /// Group ids passed to [leaveCircle], in order.
  final List<List<int>> leaveCircleCalledWith = [];

  @override
  Future<LeaveDelivery> leaveCircle({required List<int> mlsGroupId}) async {
    methodCalls.add('leaveCircle');
    await leaveCircleGate?.future;
    leaveCircleCalledWith.add(List<int>.of(mlsGroupId));
    if (shouldThrowOnLeaveCircle) {
      throw CircleServiceException(errorMessage);
    }
    return leaveCircleDelivery;
  }

  /// When set, [leaveCircle] answers only once it completes.
  Completer<void>? leaveCircleGate;

  /// Group ids passed to [leaveDisbandedCircle], in order.
  final List<List<int>> leaveDisbandedCalledWith = [];

  @override
  Future<void> leaveDisbandedCircle({required List<int> mlsGroupId}) async {
    methodCalls.add('leaveDisbandedCircle');
    leaveDisbandedCalledWith.add(List<int>.of(mlsGroupId));
    if (shouldThrowOnLeaveCircle) {
      throw CircleServiceException(errorMessage);
    }
  }

  /// What [leaveCircle] returns when it does not throw.
  LeaveDelivery leaveCircleDelivery = LeaveDelivery.left;

  /// Pubkeys passed to [removeMember], in call order, paired with the group id.
  final List<({List<int> mlsGroupId, String memberPubkeyHex})>
  removeMemberCalls = [];

  /// Whether [removeMember] should throw an exception.
  bool shouldThrowOnRemoveMember = false;

  /// Runs inside [removeMember], after the call is recorded and before it
  /// returns. Lets a test observe state DURING the removal (the in-flight
  /// marker the member list renders progress from) or throw something other
  /// than a [CircleServiceException] — the FFI boundary raises `Error`s too.
  void Function()? onRemoveMember;

  /// When non-null, [removeMember] awaits this before returning, so a test
  /// can hold one removal open and prove what a second attempt does.
  Future<void>? removeMemberGate;

  @override
  Future<ChangeDelivery> removeMember({
    required List<int> mlsGroupId,
    required String memberPubkeyHex,
  }) async {
    methodCalls.add('removeMember');
    removeMemberCalls.add((
      mlsGroupId: List<int>.of(mlsGroupId),
      memberPubkeyHex: memberPubkeyHex,
    ));
    onRemoveMember?.call();
    final gate = removeMemberGate;
    if (gate != null) await gate;
    if (shouldThrowOnRemoveMember) {
      throw const CircleServiceException('Mock removeMember error');
    }
    if (removeMemberDelivery != ChangeDelivery.applied) {
      return removeMemberDelivery;
    }
    // Mirrors the real service: a subsequent getVisibleCircles() is a fresh
    // read of the (now-changed) engine state, not a cache of the pre-removal
    // roster. Without this, a test pumping the real provider chain (rather
    // than overriding selectedCircleProvider with a frozen snapshot) could
    // never observe a successful removal.
    final index = _circles.indexWhere(
      (c) => _listEquals(c.mlsGroupId, mlsGroupId),
    );
    if (index != -1) {
      final circle = _circles[index];
      _circles[index] = Circle(
        mlsGroupId: circle.mlsGroupId,
        nostrGroupId: circle.nostrGroupId,
        displayName: circle.displayName,
        circleType: circle.circleType,
        relays: circle.relays,
        membershipStatus: circle.membershipStatus,
        members: circle.members
            .where((m) => m.pubkey != memberPubkeyHex)
            .toList(),
        createdAt: circle.createdAt,
        updatedAt: circle.updatedAt,
        engineState: circle.engineState,
      );
    }
    return ChangeDelivery.applied;
  }

  /// Gives the circle [mlsGroupId] the engine [state] every later read
  /// carries, as the core's persisted state does (for example MDK halting
  /// it: [CircleEngineState.unrecoverable]).
  void setEngineState(List<int> mlsGroupId, CircleEngineState state) {
    final index = _circles.indexWhere(
      (c) => _listEquals(c.mlsGroupId, mlsGroupId),
    );
    final circle = _circles[index];
    _circles[index] = Circle(
      mlsGroupId: circle.mlsGroupId,
      nostrGroupId: circle.nostrGroupId,
      displayName: circle.displayName,
      circleType: circle.circleType,
      relays: circle.relays,
      membershipStatus: circle.membershipStatus,
      members: circle.members,
      createdAt: circle.createdAt,
      updatedAt: circle.updatedAt,
      engineState: state,
    );
  }

  /// What [removeMember] returns when it does not throw; only `applied`
  /// changes the roster.
  ChangeDelivery removeMemberDelivery = ChangeDelivery.applied;

  /// Calls to [addMember], in order.
  ///
  /// Each entry captures the mlsGroupId, the member pubkeys (parsed from
  /// each [KeyPackageData.pubkey]) and the raw [KeyPackageData] list.
  final List<
    ({
      List<int> mlsGroupId,
      List<String> memberPubkeys,
      List<KeyPackageData> memberKeyPackages,
    })
  >
  addMemberCalls = [];

  /// Whether [addMember] should throw a [CircleServiceException].
  bool shouldThrowOnAddMember = false;

  /// Configurable return value for [addMember].
  ///
  /// When non-null, [addMember] returns this value. When null, returns an
  /// applied [AddMemberResult] with one Welcome of one delivered.
  AddMemberResult? addMemberResult;

  @override
  Future<AddMemberResult> addMember({
    required List<int> mlsGroupId,
    required List<KeyPackageData> memberKeyPackages,
  }) async {
    methodCalls.add('addMember');
    addMemberCalls.add((
      mlsGroupId: List<int>.of(mlsGroupId),
      memberPubkeys: memberKeyPackages.map((kp) => kp.pubkey).toList(),
      memberKeyPackages: List<KeyPackageData>.of(memberKeyPackages),
    ));
    if (shouldThrowOnAddMember) {
      throw const CircleServiceException('Mock addMember error');
    }
    return addMemberResult ??
        const AddMemberResult(
          delivery: ChangeDelivery.applied,
          welcomesDelivered: 1,
          welcomesTotal: 1,
        );
  }

  /// `mlsGroupId`s passed to [sealLocation], in call order — lets a test
  /// assert exactly WHICH circle(s) were published to (e.g. per-circle
  /// scheduling).
  final List<List<int>> encryptedMlsGroupIds = [];

  /// Optional gate awaited at the START of every [sealLocation] call (after
  /// recording the call). Set it to an incomplete `Completer` to hold publishes
  /// open and prove serialization; complete it to release them.
  Completer<void>? encryptGate;

  /// Wall-clock instant at which each [sealLocation] call was entered, in
  /// call order.
  ///
  /// The kind-445 `created_at` is stamped inside the seal (the engine
  /// binds the outer event's timestamp to the inner app event's whole-second
  /// clock), so the separation between these instants IS the separation
  /// between two circles' published `created_at` values. Tests assert on it
  /// directly rather than on the shape of the call, so a change back to a
  /// parallel dispatch is caught by what an observer would see rather than by
  /// what the source looks like.
  final List<DateTime> encryptCallTimes = [];

  /// Number of [sealLocation] calls currently in flight, and the high-water
  /// mark across the test. A peak above 1 means the caller dispatched
  /// concurrently.
  int _encryptInFlight = 0;
  int encryptConcurrencyPeak = 0;

  /// Makes [sealLocation] yield to the event loop once while it is counted
  /// as in flight.
  ///
  /// Off by default so existing tests keep their synchronous-completion
  /// ordering. It must be ON for [encryptConcurrencyPeak] to mean anything:
  /// without a real suspension the mock's whole body runs to completion at
  /// call time, so even a `Future.wait` over every circle records a peak of 1
  /// and the concurrency observation silently proves nothing. The real
  /// seal is an FFI round trip and always suspends.
  bool encryptSuspends = false;

  /// Hex-encoded `mlsGroupId`s whose [sealLocation] must fail.
  ///
  /// Lets a test prove that one failing circle does not abort a sequential
  /// multi-circle burst — the isolation `Future.wait` used to provide per
  /// element and a naive `for` loop would lose.
  final Set<String> encryptLocationThrowKeys = {};

  /// When set, the NEXT [sealLocation] call answers held instead of sealing,
  /// and the field is cleared: the core holding the circle's sends.
  bool holdNextSeal = false;

  /// What the next [sealLocation] call's drives hand back, then cleared.
  List<LocationEventResult> sealReplays = const [];

  /// What the next [publishSealedLocation] calls answer, each consumed in
  /// order; once spent, a send is accepted.
  List<LocationPublishFfi> publishAnswers = [];

  /// When set, [publishSealedLocation] throws it.
  Exception? publishSealedThrows;

  @override
  Future<LocationSeal> sealLocation({
    required List<int> mlsGroupId,
    required double latitude,
    required double longitude,
  }) async {
    encryptedMlsGroupIds.add(mlsGroupId);
    encryptCallTimes.add(DateTime.now());
    methodCalls.add('sealLocation');
    _encryptInFlight++;
    if (_encryptInFlight > encryptConcurrencyPeak) {
      encryptConcurrencyPeak = _encryptInFlight;
    }
    try {
      if (encryptSuspends) {
        await Future<void>.delayed(Duration.zero);
      }
      if (encryptGate != null) {
        await encryptGate!.future;
      }
      final key = mlsGroupId
          .map((b) => b.toRadixString(16).padLeft(2, '0'))
          .join();
      if (encryptLocationThrowKeys.contains(key)) {
        throw const CircleServiceException('Failed to seal location');
      }
      final replayed = sealReplays;
      sealReplays = const [];
      // Consumed once, so a test can make exactly one publish cycle held and
      // the next seal.
      if (holdNextSeal) {
        holdNextSeal = false;
        return LocationSendHeld(replayed: replayed);
      }
      return LocationSealed(_MockSealed(), replayed: replayed);
    } finally {
      _encryptInFlight--;
    }
  }

  @override
  Future<LocationPublishFfi> publishSealedLocation(LocationSealed seal) async {
    methodCalls.add('publishSealedLocation');
    final boom = publishSealedThrows;
    if (boom != null) throw boom;
    if (publishAnswers.isEmpty) return LocationPublishFfi.accepted;
    final answer = publishAnswers.first;
    publishAnswers = publishAnswers.sublist(1);
    return answer;
  }

  /// Last-known location rows stored in the mock — at most one per
  /// `(nostrGroupId, senderPubkey)`, exactly as the real table's primary key
  /// enforces.
  final List<Map<String, Object?>> lastKnownRows = [];

  /// Whether an arriving fix outranks the stored row, mirroring the
  /// `last_known_locations` upsert's `WHERE` clause
  /// (`haven-core/src/circle/storage.rs`).
  ///
  /// A fake that accepted every write could never disagree with the in-memory
  /// cache, so the one defect this models — the store keeping a fix the cache
  /// rejected, or the reverse — would be invisible to every test that uses it.
  /// Rank is `min(timestamp, ceiling)` where the ceiling is the LATER of the
  /// two `updatedAt`s; ties break on `timestamp`.
  static bool _outranksStoredRow(
    Map<String, Object?> stored, {
    required DateTime timestamp,
    required DateTime updatedAt,
  }) {
    final storedTs = stored['timestamp']! as DateTime;
    final storedAt = stored['updatedAt']! as DateTime;
    final ceiling = updatedAt.isAfter(storedAt) ? updatedAt : storedAt;
    final mine = timestamp.isAfter(ceiling) ? ceiling : timestamp;
    final theirs = storedTs.isAfter(storedAt) ? storedAt : storedTs;
    final rank = mine.compareTo(theirs);
    return rank > 0 || (rank == 0 && timestamp.isAfter(storedTs));
  }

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
  }) async {
    methodCalls.add('upsertLastKnownLocation');
    final existing = lastKnownRows
        .where(
          (r) =>
              r['senderPubkey'] == senderPubkey &&
              listEquals(r['nostrGroupId']! as List<int>, nostrGroupId),
        )
        .firstOrNull;
    if (existing != null &&
        !_outranksStoredRow(
          existing,
          timestamp: timestamp,
          updatedAt: updatedAt,
        )) {
      // Silently ignored, exactly as the SQL's `WHERE` does.
      return;
    }
    if (existing != null) lastKnownRows.remove(existing);
    lastKnownRows.add({
      'nostrGroupId': nostrGroupId,
      'senderPubkey': senderPubkey,
      'latitude': latitude,
      'longitude': longitude,
      'geohash': geohash,
      'timestamp': timestamp,
      'expiresAt': expiresAt,
      'purgeAfter': purgeAfter,
      'updatedAt': updatedAt,
      'displayName': displayName,
    });
  }

  /// Optional override: when non-null, [snapshotLastKnownForCircle]
  /// returns these rows filtered by `nostrGroupId` instead of the
  /// default empty list. Lets tests simulate rehydration from the
  /// persistent store after e.g. an `onAppPaused` cycle.
  List<DecryptedLocation>? snapshotLastKnownRows;

  @override
  Future<List<DecryptedLocation>> snapshotLastKnownForCircle({
    required List<int> nostrGroupId,
    DateTime? now,
  }) async {
    methodCalls.add('snapshotLastKnownForCircle');
    final override = snapshotLastKnownRows;
    if (override != null) return List<DecryptedLocation>.of(override);
    return const [];
  }

  /// Calls to [removeLastKnownMember], in order.
  final List<({List<int> nostrGroupId, String senderPubkey})>
  removeLastKnownMemberCalls = [];

  /// Whether [removeLastKnownMember] should throw — the post-removal
  /// cleanup path, which must never turn a completed removal into a
  /// reported failure.
  bool shouldThrowOnRemoveLastKnownMember = false;

  @override
  Future<void> removeLastKnownMember({
    required List<int> nostrGroupId,
    required String senderPubkey,
  }) async {
    methodCalls.add('removeLastKnownMember');
    removeLastKnownMemberCalls.add((
      nostrGroupId: List<int>.of(nostrGroupId),
      senderPubkey: senderPubkey,
    ));
    if (shouldThrowOnRemoveLastKnownMember) {
      throw const CircleServiceException('Mock removeLastKnownMember error');
    }
    lastKnownRows.removeWhere(
      (row) =>
          _listEquals(row['nostrGroupId']! as List<int>, nostrGroupId) &&
          row['senderPubkey'] == senderPubkey,
    );
  }

  @override
  Future<void> removeLastKnownCircle({required List<int> nostrGroupId}) async {
    methodCalls.add('removeLastKnownCircle');
    lastKnownRows.removeWhere(
      (row) => _listEquals(row['nostrGroupId']! as List<int>, nostrGroupId),
    );
  }

  @override
  Future<void> wipeAllLastKnownLocations() async {
    methodCalls.add('wipeAllLastKnownLocations');
    lastKnownRows.clear();
  }

  @override
  Future<void> resetAllSyncCursors() async {
    methodCalls.add('resetAllSyncCursors');
  }

  @override
  Future<void> closeAndInvalidate() async {
    methodCalls.add('closeAndInvalidate');
  }

  @override
  Future<void> wipeAllMlsState() async {
    methodCalls.add('wipeAllMlsState');
  }

  /// When true, [acknowledgeStorageReset] throws.
  bool shouldThrowOnAcknowledgeStorageReset = false;

  @override
  Future<void> acknowledgeStorageReset() async {
    methodCalls.add('acknowledgeStorageReset');
    if (shouldThrowOnAcknowledgeStorageReset) {
      throw CircleServiceException(errorMessage);
    }
  }

  /// What [retryQuarantinedCircle] answers.
  bool retryQuarantinedCircleResult = false;

  @override
  Future<bool> retryQuarantinedCircle(List<int> mlsGroupId) async {
    methodCalls.add('retryQuarantinedCircle');
    return retryQuarantinedCircleResult;
  }

  /// What [circleRecovery] answers.
  CircleRecoveryCause? recoveryCause;

  /// When set, [circleRecovery] throws it.
  Object? recoveryError;

  /// The circles [circleRecovery] was asked about, in order.
  final List<Circle> recoveryReads = [];

  @override
  Future<CircleRecoveryCause?> circleRecovery(Circle circle) async {
    methodCalls.add('circleRecovery');
    recoveryReads.add(circle);
    final error = recoveryError;
    if (error != null) return Future.error(error);
    return recoveryCause;
  }

  /// What [unmadeRemovalMembers] answers.
  List<String> unmadeRemoval = const [];

  /// When set, [unmadeRemovalMembers] throws it.
  Object? unmadeRemovalError;

  @override
  Future<List<String>> unmadeRemovalMembers(List<int> mlsGroupId) async {
    methodCalls.add('unmadeRemovalMembers');
    final error = unmadeRemovalError;
    if (error != null) return Future.error(error);
    return unmadeRemoval;
  }

  /// What [checkMemberKeyPackage] answers.
  KeyPackageAdmission keyPackageAdmission = KeyPackageAdmission.admissible;

  @override
  Future<KeyPackageAdmission> checkMemberKeyPackage({
    required String keyPackageJson,
    List<int>? mlsGroupId,
  }) async {
    methodCalls.add('checkMemberKeyPackage');
    return keyPackageAdmission;
  }

  @override
  Future<void> pruneProcessedGiftWraps({DateTime? now}) async {
    methodCalls.add('pruneProcessedGiftWraps');
  }

  @override
  Future<int> pruneExpiredLastKnown({DateTime? now}) async {
    methodCalls.add('pruneExpiredLastKnown');
    return 0;
  }

  /// Rows returned by [rankedDirectoryMembers]. Settable directly by tests.
  List<DirectoryEntry> directoryEntries = [];

  /// Whether [rankedDirectoryMembers] should throw.
  bool shouldThrowOnRankedDirectoryMembers = false;

  /// `now` captured from the last [rankedDirectoryMembers] call.
  DateTime? rankedDirectoryMembersCalledWithNow;

  @override
  Future<List<DirectoryEntry>> rankedDirectoryMembers({DateTime? now}) async {
    methodCalls.add('rankedDirectoryMembers');
    rankedDirectoryMembersCalledWithNow = now;
    if (shouldThrowOnRankedDirectoryMembers) {
      throw const CircleServiceException('Mock rankedDirectoryMembers error');
    }
    return List<DirectoryEntry>.of(directoryEntries);
  }

  /// Return value for [reconcileMemberDirectory]. Defaults to `true`
  /// (refreshed, nothing deferred).
  bool reconcileMemberDirectoryResult = true;

  /// Whether [reconcileMemberDirectory] should throw.
  bool shouldThrowOnReconcileMemberDirectory = false;

  /// Number of times [reconcileMemberDirectory] has been called.
  int reconcileMemberDirectoryCallCount = 0;

  /// Run (if set) on every [reconcileMemberDirectory] call, before it
  /// returns — lets a test simulate the real relationship between the two
  /// calls (a reconcile is what makes a later [rankedDirectoryMembers] read
  /// non-empty) by mutating [directoryEntries] here.
  void Function(MockCircleService mock)? reconcileMemberDirectoryEffect;

  @override
  Future<bool> reconcileMemberDirectory({DateTime? now}) async {
    methodCalls.add('reconcileMemberDirectory');
    reconcileMemberDirectoryCallCount++;
    if (shouldThrowOnReconcileMemberDirectory) {
      throw const CircleServiceException(
        'Mock reconcileMemberDirectory error',
      );
    }
    reconcileMemberDirectoryEffect?.call(this);
    return reconcileMemberDirectoryResult;
  }

  /// Return value for [allContactDisplayNames]. Settable directly by tests.
  Map<String, String> contactDisplayNames = {};

  /// Whether [allContactDisplayNames] should throw.
  bool shouldThrowOnAllContactDisplayNames = false;

  @override
  Future<Map<String, String>> allContactDisplayNames() async {
    methodCalls.add('allContactDisplayNames');
    if (shouldThrowOnAllContactDisplayNames) {
      throw const CircleServiceException('Mock allContactDisplayNames error');
    }
    return Map<String, String>.of(contactDisplayNames);
  }

  /// What [circleSelection] answers. A [setCircleSelection] that is stored
  /// replaces it, as the encrypted circle store would.
  StoredCircleSelection storedSelection = const CircleNeverChosen();

  /// When non-null, [circleSelection] awaits this before answering, so a test
  /// can act while the stored selection is being read.
  Future<void>? circleSelectionGate;

  /// Every id handed to [setCircleSelection], in call order; `null` is the
  /// choice of no circle.
  final List<List<int>?> selectionWrites = [];

  /// What [setCircleSelection] answers. Anything but
  /// [CircleSelectionWrite.stored] leaves [storedSelection] as it was.
  CircleSelectionWrite selectionWriteOutcome = CircleSelectionWrite.stored;

  /// When set, [setCircleSelection] throws it: a fake breaking the
  /// interface's "never throws", which the caller must survive.
  Object? selectionWriteThrows;

  /// How many times [circleSelection] was asked. Counted here and not in
  /// [methodCalls], whose exact contents many tests of other reads pin.
  int selectionReads = 0;

  @override
  Future<StoredCircleSelection> circleSelection() async {
    selectionReads++;
    final gate = circleSelectionGate;
    if (gate != null) await gate;
    return storedSelection;
  }

  @override
  Future<CircleSelectionWrite> setCircleSelection(List<int>? mlsGroupId) async {
    selectionWrites.add(mlsGroupId);
    final boom = selectionWriteThrows;
    // Thrown as given: the test chose it.
    // ignore: only_throw_errors
    if (boom != null) throw boom;
    if (selectionWriteOutcome == CircleSelectionWrite.stored) {
      storedSelection = mlsGroupId == null
          ? const NoCircleChosen()
          : CircleChosen(mlsGroupId);
    }
    return selectionWriteOutcome;
  }

  /// What [circleNamesPreview] answers.
  CircleNamesPreview namesPreview = const CircleNamesUnknown();

  /// When non-null, [circleNamesPreview] awaits this before answering.
  Future<void>? namesPreviewGate;

  /// How many times [circleNamesPreview] was asked. Not in [methodCalls],
  /// as [selectionReads] is not.
  int namesPreviewReads = 0;

  @override
  Future<CircleNamesPreview> circleNamesPreview() async {
    namesPreviewReads++;
    final gate = namesPreviewGate;
    if (gate != null) await gate;
    return namesPreview;
  }

  /// The (0-based) [decryptLocationResults] indices whose [ingestEvent]
  /// call answers held: the engine took the event in later.
  final Set<int> ingestHeld = {};

  /// The (0-based) [decryptLocationResults] indices whose [ingestEvent]
  /// call throws instead of answering.
  final Set<int> ingestThrowsAt = {};

  @override
  Future<IngestResult> ingestEvent({required String eventJson}) async {
    // Recorded as 'decryptLocation', the name every test that reads
    // `methodCalls` for a received event already uses.
    methodCalls.add('decryptLocation');
    decryptCallEventJsons.add(eventJson);
    if (_decryptIndex < decryptLocationResults.length) {
      final index = _decryptIndex;
      if (ingestThrowsAt.contains(index)) {
        _decryptIndex++;
        throw const CircleServiceException('Failed to decrypt location');
      }
      return IngestResult(
        results: decryptLocationResults[_decryptIndex++],
        held: ingestHeld.contains(index),
      );
    }
    return const IngestResult(results: [], held: false);
  }

  // NOTE: `signKeyPackageEvent` / `recordPublishedKeyPackages` were removed
  // from `CircleService` — `KeyPackage` publish now lives entirely behind
  // `RelayService.maintainKeyPackage` (see `key_package_provider.dart`).

  /// Whether [signDeletionEvent] should throw an exception.
  bool shouldThrowOnDeletion = false;

  @override
  Future<String> signDeletionEvent({
    required List<int> identitySecretBytes,
    required List<String> eventIds,
  }) async {
    methodCalls.add('signDeletionEvent');
    if (shouldThrowOnDeletion) {
      throw const CircleServiceException('Mock deletion error');
    }
    return '{"id":"mock-deletion","kind":5}';
  }

  /// Local nicknames set (or cleared, via `null`) via
  /// [setContactDisplayName], keyed by pubkey.
  final Map<String, String?> nicknames = {};

  /// Whether [setContactDisplayName] should throw an exception.
  bool shouldThrowOnSetContactDisplayName = false;

  /// When set, [setContactDisplayName] waits on it before writing (or
  /// throwing), so a test can observe the in-flight state.
  Completer<void>? setContactDisplayNameGate;

  /// Whether [getContactDisplayName] should throw an exception.
  bool shouldThrowOnGetContactDisplayName = false;

  @override
  Future<String?> getContactDisplayName({required String pubkey}) async {
    methodCalls.add('getContactDisplayName');
    if (shouldThrowOnGetContactDisplayName) {
      throw const CircleServiceException('Mock getContactDisplayName error');
    }
    return nicknames[pubkey];
  }

  @override
  Future<void> setContactDisplayName({
    required String pubkey,
    String? displayName,
  }) async {
    methodCalls.add('setContactDisplayName');
    await setContactDisplayNameGate?.future;
    if (shouldThrowOnSetContactDisplayName) {
      throw const CircleServiceException('Mock setContactDisplayName error');
    }
    nicknames[pubkey] = displayName;
  }

  /// Calls to [updateCircleRelays], in order.
  final List<({List<int> mlsGroupId, List<String> newRelays})>
  updateCircleRelayCalls = [];

  /// Whether [updateCircleRelays] should throw an exception.
  bool shouldThrowOnUpdateCircleRelays = false;


  /// Recorded [repairCircleEpoch] invocations, in order.
  final List<({Circle circle, String selfPubkeyHex})> repairCircleEpochCalls =
      [];

  /// What [repairCircleEpoch] returns when it does not throw.
  EpochRepairResult repairCircleEpochResult = const EpochRepairApplied();

  /// When set, [repairCircleEpoch] throws this instead of returning.
  Object? repairCircleEpochError;

  @override
  Future<EpochRepairResult> repairCircleEpoch(
    Circle circle, {
    required String selfPubkeyHex,
  }) async {
    methodCalls.add('repairCircleEpoch');
    repairCircleEpochCalls.add((
      circle: circle,
      selfPubkeyHex: selfPubkeyHex,
    ));
    if (repairCircleEpochError != null) throw repairCircleEpochError!;
    return repairCircleEpochResult;
  }

  @override
  Future<ChangeDelivery> updateCircleRelays({
    required List<int> mlsGroupId,
    required List<String> newRelays,
  }) async {
    methodCalls.add('updateCircleRelays');
    updateCircleRelayCalls.add((
      mlsGroupId: List<int>.of(mlsGroupId),
      newRelays: List<String>.of(newRelays),
    ));
    if (shouldThrowOnUpdateCircleRelays) {
      throw const CircleServiceException('Mock updateCircleRelays error');
    }
    return ChangeDelivery.applied;
  }

  bool _listEquals(List<int> a, List<int> b) {
    if (a.length != b.length) return false;
    for (var i = 0; i < a.length; i++) {
      if (a[i] != b[i]) return false;
    }
    return true;
  }
}

/// Creates test circle data for use in tests.
class TestCircleFactory {
  /// Creates a test circle with default values.
  static Circle createCircle({
    List<int>? mlsGroupId,
    List<int>? nostrGroupId,
    String displayName = 'Test Circle',
    List<CircleMember>? members,
    MembershipStatus membershipStatus = MembershipStatus.accepted,
    List<String>? relays,
    CircleEngineState engineState = CircleEngineState.live,
  }) {
    return Circle(
      mlsGroupId: mlsGroupId ?? [1, 2, 3, 4],
      nostrGroupId: nostrGroupId ?? [5, 6, 7, 8],
      displayName: displayName,
      circleType: CircleType.locationSharing,
      relays: relays ?? const ['wss://relay.example.com'],
      membershipStatus: membershipStatus,
      members: members ?? const [],
      createdAt: DateTime(2024),
      updatedAt: DateTime(2024),
      engineState: engineState,
    );
  }

  /// Creates a test circle member with default values.
  static CircleMember createMember({
    String? pubkey,
    String? npub,
    String? displayName,
    bool isAdmin = false,
  }) {
    return CircleMember(
      pubkey: pubkey ?? kTestPubkeyHex,
      npub: npub ?? kTestNpub,
      displayName: displayName,
      isAdmin: isAdmin,
    );
  }
}

/// A sealed location the mock hands round; it holds nothing.
class _MockSealed implements SealedLocationFfi {
  @override
  void dispose() {}

  @override
  bool get isDisposed => false;
}
