import 'package:haven/src/rust/api.dart';
import 'package:haven/src/services/background_sends_gate.dart';
import 'package:haven/src/services/background_sends_permission.dart';

/// The process's latch, faked: each end moves the token on by one, as the
/// core's does.
mixin FakeSendsLatch implements BackgroundSendsLatch {
  /// Every read and end, in order: `epoch`, `end`.
  final List<String> latchCalls = [];

  /// How many times the background's sends were ended.
  int get sendsEnded => latchCalls.where((c) => c == 'end').length;

  /// The token a read made now answers.
  BigInt get sendsEpochNow => BigInt.from(sendsEnded);

  /// Whether the core would begin a location seal handed [epoch] now: only
  /// under a token no end has passed.
  bool mayBeginLocation(BigInt? epoch) => epoch == sendsEpochNow;

  /// Whether it would begin a change handed [sends] now.
  bool mayBegin(BackgroundSendsFfi sends) =>
      sends.permitted && mayBeginLocation(sends.epoch);

  /// When set, a read of the token throws it.
  Object? latchThrows;

  /// Runs inside each read of the token, before it answers.
  Future<void> Function()? onEpochRead;

  @override
  Future<BigInt> backgroundSendsEpoch() async {
    latchCalls.add('epoch');
    await onEpochRead?.call();
    final error = latchThrows;
    if (error != null) return Future<BigInt>.error(error);
    return sendsEpochNow;
  }

  @override
  void endBackgroundSends() => latchCalls.add('end');
}

/// A latch alone.
class FakeLatch with FakeSendsLatch {}

/// The platform's word, scripted. [log] takes one entry a read.
class FakeSendsPermission implements BackgroundSendsPermission {
  FakeSendsPermission({this.answer = true, this.log, this.onRead});

  bool answer;
  final List<String>? log;

  /// Runs inside each read, before it answers.
  Future<void> Function()? onRead;
  int reads = 0;

  @override
  Future<bool> permitted() async {
    reads++;
    log?.add('permission');
    await onRead?.call();
    return answer;
  }
}

/// A gate over [latch] whose platform answers [permitted].
BackgroundSendsGate fakeSendsGate({
  BackgroundSendsLatch? latch,
  bool permitted = true,
}) => BackgroundSendsGate(
  latch: latch ?? FakeLatch(),
  permission: FakeSendsPermission(answer: permitted),
);

/// A drive that had nothing to do, bar what is given.
ResumeOutcomeFfi driveOutcome({
  List<LocationMessageResultFfi> replayed = const [],
  List<ReinviteFfi> reinvites = const [],
  List<LeftCircleFfi> left = const [],
  BigInt? retryAfterMs,
  BigInt? maintenanceAfterMs,
  bool cutShort = false,
  bool errored = false,
  DeviceClockComplaintFfi? clockRejected,
  bool changeNewlyAccepted = false,
}) => ResumeOutcomeFfi(
  replayed: replayed,
  reinvites: reinvites,
  left: left,
  retryAfterMs: retryAfterMs,
  maintenanceAfterMs: maintenanceAfterMs,
  cutShort: cutShort,
  errored: errored,
  clockRejected: clockRejected,
  changeNewlyAccepted: changeNewlyAccepted,
);
