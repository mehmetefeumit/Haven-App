/// The M8 maintenance service: a thin orchestrator that runs the scheduled,
/// engine-independent resilience tasks (`KeyPackage` republish-if-missing and
/// relay-list republish-if-drifted).
///
/// Used by the [`maintenanceSchedulerProvider`] timers. Best-effort — it never
/// throws into its caller. The heavy lifting (relay probe, live-material gate,
/// stable-`d` seeding, sign + publish) happens in Rust; this only resolves the
/// FFI handle — and, for the relay lists alone, the identity secret — forwards
/// to [RelayService], and scrubs the secret buffer afterwards.
///
/// ## Secret lifetime (Security Rule 9)
///
/// The relay-list task **re-fetches** the identity secret per call, takes
/// ownership of the fetched buffer (without copying it — a copy would leave a
/// second live secret nothing can reach), passes it to the FFI (which consumes
/// and zeroizes it Rust-side), and scrubs the Dart-side buffer in a `finally`.
/// The secret is never held across ticks.
library;

import 'package:flutter/foundation.dart';

import 'package:haven/src/models/own_relay_board.dart';
import 'package:haven/src/rust/api.dart';
import 'package:haven/src/services/background_sends_gate.dart';
import 'package:haven/src/services/circle_change_driver.dart';
import 'package:haven/src/services/circle_service.dart' show reinviteDeliveryOf;
import 'package:haven/src/services/fresh_secret.dart';
import 'package:haven/src/services/leaver_backstop.dart';
import 'package:haven/src/services/relay_service.dart';
import 'package:meta/meta.dart' show useResult;

/// What one foreground drive of the stored records found.
class OwedDrive {
  /// Creates an [OwedDrive].
  const OwedDrive({this.left = const [], this.maintenanceAfter});

  /// Each circle whose leave the drive ended, so the caller forgets it.
  final List<LeftCircle> left;

  /// How long until MDK's maintenance next has work: a time to have driven
  /// again by, zero when work came due while the drive ran, `null` when
  /// nothing is scheduled. Never a reason to hold a drive back.
  final Duration? maintenanceAfter;
}

/// Runs the scheduled M8 maintenance tasks.
class MaintenanceService {
  /// Creates a maintenance service over its injected dependencies (so it is
  /// unit-testable without the FFI bridge).
  MaintenanceService({
    required Future<CircleManagerFfi> Function() circleManagerFactory,
    required Future<List<int>> Function() identitySecretBytes,
    required RelayService relayService,
    CircleManagerFfi? Function()? currentCircleManager,
    CircleChangeDriver? changeDriver,
    void Function(List<LocationMessageResultFfi> replayed)? onReplayed,
    DateTime Function() clock = DateTime.now,
    LeaverBackstop? leaverBackstop,
    BackgroundSendsRead background = unreadBackgroundSends,
  }) : _circleManagerFactory = circleManagerFactory,
       _currentCircleManager = currentCircleManager,
       _identitySecretBytes = identitySecretBytes,
       _relayService = relayService,
       _changeDriver =
           changeDriver ??
           (relayService is CircleChangeDriver
               ? relayService as CircleChangeDriver
               : null),
       _onReplayed = onReplayed,
       _background = background,
       _leaverBackstop = leaverBackstop ?? LeaverBackstop(clock: clock);

  final Future<CircleManagerFfi> Function() _circleManagerFactory;
  final CircleManagerFfi? Function()? _currentCircleManager;
  final Future<List<int>> Function() _identitySecretBytes;
  final RelayService _relayService;
  final CircleChangeDriver? _changeDriver;
  final void Function(List<LocationMessageResultFfi> replayed)? _onReplayed;

  final LeaverBackstop _leaverBackstop;

  /// What a foreground caller's call may send once the user has left it
  /// behind; a burst names its own read.
  final BackgroundSendsRead _background;

  /// Carries on every leave this device asked for ([LeaverBackstop.carryOn]);
  /// [inFront] is a foreground caller's lifecycle read, `null` for a burst,
  /// which names the [background] read of what it may send; [pastWaits] asks
  /// every circle whatever wait it last named. Never throws.
  Future<LeaveCarryOn> carryOnLeaves({
    bool Function()? inFront,
    BackgroundSendsRead? background,
    bool pastWaits = false,
  }) async {
    final driver = _changeDriver;
    if (driver == null) return LeaveCarryOn.none;
    final CircleManagerFfi circle;
    try {
      circle = await _circleManagerFactory();
    } on Object catch (e) {
      debugPrint('[Maintenance] leave carry-on failed: ${e.runtimeType}');
      return LeaveCarryOn.none;
    }
    return _leaverBackstop.carryOn(
      manager: circle,
      driver: driver,
      inFront: inFront,
      background: background ?? _background,
      pastWaits: pastWaits,
    );
  }

  /// Forgets every wait this service holds: an identity's circles are not
  /// the next one's.
  void forget() {
    _leaverBackstop.forget();
  }

  /// Drives everything stored that has something due: sends, the leaves asked
  /// for, the re-invites MDK owes — begun only in front of the user. [inFront]
  /// is read again as the call is made: one the user has left behind by then
  /// is told so, and what it may send. `null` when nothing was driven. Never
  /// throws.
  ///
  /// What the drive handed back is handed to the `onReplayed` callback; its
  /// locations are already stored.
  Future<OwedDrive?> driveOwed({required bool Function() inFront}) async {
    final driver = _changeDriver;
    if (driver == null || !inFront()) return null;
    try {
      final driven = await driver.resume(
        circle: await _circleManagerFactory(),
        inFront: inFront,
        background: _background,
      );
      _onReplayed?.call(driven.replayed);
      if (driven.errored) {
        debugPrint('[Maintenance] drive ended on an error');
      }
      // Which kinds, never how many (Rule 15).
      for (final delivery in {
        for (final r in driven.reinvites) reinviteDeliveryOf(r.result),
      }) {
        debugPrint('[Maintenance] re-invite: $delivery');
      }
      final after = driven.maintenanceAfterMs;
      return OwedDrive(
        left: [
          for (final l in driven.left)
            (
              mlsGroupId: l.mlsGroupId.toList(),
              nostrGroupId: l.nostrGroupId.toList(),
            ),
        ],
        maintenanceAfter: after == null
            ? null
            : Duration(milliseconds: after.toInt()),
      );
    } on Object catch (e) {
      debugPrint('[Maintenance] drive failed: ${e.runtimeType}');
      return null;
    }
  }

  /// Runs a `KeyPackage` maintenance tick (kinds 30443 + 443).
  ///
  /// [foreground] is the caller's claim, handed on untouched: see
  /// [RelayService.maintainKeyPackage].
  ///
  /// Never throws — a scheduled tick that throws kills its own reschedule.
  /// A failure is returned as a [KeyPackageMaintenanceFailed], so a dead
  /// publish path never reads as a healthy one.
  @useResult
  Future<KeyPackageMaintenanceOutcome> maintainKeyPackage({
    required bool foreground,
  }) async {
    // Before the session is asked for: away from the user the tick does
    // nothing, so a session that cannot open is no failure of it.
    if (!foreground) return const KeyPackageMaintenanceAwaitingForeground();
    try {
      return await _relayService.maintainKeyPackage(
        circle: await _circleManagerFactory(),
        foreground: foreground,
      );
    } on Object catch (e) {
      debugPrint('[Maintenance] KeyPackage tick failed: ${e.runtimeType}');
      return const KeyPackageMaintenanceFailed(
        KeyPackageFailureKind.tickErrored,
      );
    }
  }

  /// Runs a relay-list maintenance tick (kind 10002 `KeyPackage`, then kind
  /// 10050 inbox).
  ///
  /// Returns [RelayListMaintenanceResult.failed] on any failure — never
  /// throws, and never a value that reads as a current list.
  ///
  /// [inFront] is the caller's lifecycle read, handed on untouched: see
  /// [RelayService.maintainRelayList]. [background] is a burst's read of what
  /// it may send.
  Future<RelayListMaintenanceResult> maintainRelayList({
    required bool Function() inFront,
    BackgroundSendsRead? background,
  }) async {
    // Own the fetched buffer so the `finally` can scrub it: Dart has no
    // `zeroize`. Ownership only — not `withFreshSecret`, whose 32-byte
    // precondition is the FFI's to judge.
    Uint8List? secretBuffer;
    try {
      final circle = await _circleManagerFactory();
      secretBuffer = takeSecretOwnership(await _identitySecretBytes());
      return await _relayService.maintainRelayList(
        circle: circle,
        identitySecretBytes: secretBuffer,
        inFront: inFront,
        background: background ?? _background,
      );
    } on Object catch (e) {
      debugPrint('[Maintenance] relay-list tick failed: ${e.runtimeType}');
      return const RelayListMaintenanceResult.failed();
    } finally {
      secretBuffer?.fillRange(0, secretBuffer.length, 0);
    }
  }

  /// Runs a subscription-health maintenance tick (engine-coupled).
  ///
  /// Unlike the other two tasks this needs neither the identity secret nor the
  /// circle handle — it only reads the live-sync engine's session — so it
  /// forwards straight to [RelayService.maintainSubscriptionHealth], which is
  /// itself best-effort and self-gates to a no-op when the engine is off.
  ///
  /// [foreground] is the caller's claim, handed on untouched: see
  /// [RelayService.maintainSubscriptionHealth].
  Future<SubscriptionHealthResult> maintainSubscriptionHealth({
    required bool foreground,
  }) async {
    try {
      return await _relayService.maintainSubscriptionHealth(
        foreground: foreground,
      );
    } on Object catch (e) {
      debugPrint('[Maintenance] health orchestration failed: ${e.runtimeType}');
      return const SubscriptionHealthResult.empty();
    }
  }

  /// What the own-relay passes found and are doing, or `null` while no
  /// session is open or the read failed.
  ///
  /// Never opens a session: the Relays page reads this every half second, and
  /// an open that fails latches nothing, so each read would re-run the keyring
  /// set-up and the database open.
  OwnRelayBoard? ownRelayBoard() {
    final circle = _currentCircleManager?.call();
    if (circle == null) return null;
    try {
      return ownRelayBoardOf(circle.ownRelayBoard());
    } on Object catch (e) {
      debugPrint('[Maintenance] board read failed: ${e.runtimeType}');
      return null;
    }
  }
}

/// The board as the Dart side reads it.
@visibleForTesting
OwnRelayBoard ownRelayBoardOf(OwnRelayBoardFfi board) {
  OwnKindBoard kind(OwnKindBoardFfi k) => OwnKindBoard(
    hold: switch (k.hold) {
      null => null,
      OwnPublishHoldFfi.awaitingResetAcknowledgement =>
        OwnPublishHold.awaitingResetAcknowledgement,
      OwnPublishHoldFfi.noRelaysConfigured => OwnPublishHold.noRelaysConfigured,
      OwnPublishHoldFfi.publishingSuppressed =>
        OwnPublishHold.publishingSuppressed,
    },
    checkedSecsAgo: k.checkedSecsAgo,
    cells: [
      for (final c in k.cells)
        OwnRelayCell(
          relayUrl: c.relayUrl,
          status: switch (c.status) {
            OwnRelayStatusFfi.checking => OwnRelayStatus.checking,
            OwnRelayStatusFfi.current => OwnRelayStatus.current,
            OwnRelayStatusFfi.publishing => OwnRelayStatus.publishing,
            OwnRelayStatusFfi.missing => OwnRelayStatus.missing,
            OwnRelayStatusFfi.outdated => OwnRelayStatus.outdated,
            OwnRelayStatusFfi.refused => OwnRelayStatus.refused,
            OwnRelayStatusFfi.unconfirmed => OwnRelayStatus.unconfirmed,
            OwnRelayStatusFfi.noAnswer => OwnRelayStatus.noAnswer,
          },
        ),
    ],
  );
  return OwnRelayBoard(
    running: board.running,
    lookupRelays: board.lookupRelays,
    keyPackage: kind(board.keyPackage),
    relayList: kind(board.relayList),
    inboxRelayList: kind(board.inboxRelayList),
    inboxReads: [
      for (final r in board.inboxReads)
        OwnInboxRead(relayUrl: r.relayUrl, read: inboxReadOf(r.read)),
    ],
  );
}
