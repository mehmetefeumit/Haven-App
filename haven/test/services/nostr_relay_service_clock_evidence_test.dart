// Every driver entry hands what its drives' relays blamed on this device's
// clock to the clock check, by variant. That the core reports it only when no
// relay accepted, and how each outcome carries it across the bridge, is
// Rust's (`rust_builder` api.rs
// `a_seal_and_a_leave_carry_their_drives_clock_evidence`,
// `a_change_an_ingest_and_a_drive_carry_their_drives_clock_evidence`).
import 'dart:io';
import 'dart:typed_data';

import 'package:analyzer/dart/analysis/utilities.dart';
import 'package:analyzer/dart/ast/ast.dart';
import 'package:analyzer/dart/ast/visitor.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:haven/src/providers/service_providers.dart';
import 'package:haven/src/rust/api.dart';
import 'package:haven/src/services/background_sends_gate.dart';
import 'package:haven/src/services/clock_skew_detector.dart';
import 'package:haven/src/services/nostr_relay_service.dart';

import '../helpers/fake_background_sends.dart';
import '../helpers/log_capture.dart';
import '../mocks/background_task_fakes.dart' show FakeSealedLocation;

/// A pool whose every driver entry answers with [clock].
class _Pool implements RelayManagerFfi {
  DeviceClockComplaintFfi? clock;
  bool sealThrows = false;

  PublishStatusFfi status = PublishStatusFfi.unresolved;

  /// Whether each outcome says a relay took a change.
  bool changeTaken = false;

  /// The fix a seal answers, if any.
  SealedLocationFfi? sealed;

  EvolutionOutcomeFfi get _change => EvolutionOutcomeFfi(
    status: status,
    welcomesDelivered: 0,
    welcomesTotal: 0,
    reinviteOwed: false,
    welcomeTooLarge: false,
    replayed: const [],
    clockRejected: clock,
    changeNewlyAccepted: changeTaken,
  );

  LeaveOutcomeFfi get _leave => LeaveOutcomeFfi(
    status: LeaveStatusFfi.proposed,
    clockRejected: clock,
    changeNewlyAccepted: changeTaken,
  );

  @override
  Future<EvolutionOutcomeFfi> addMembersDriven({
    required CircleManagerFfi circle,
    required List<int> mlsGroupId,
    required List<MemberKeyPackageFfi> members,
    required bool foreground,
  }) async => _change;

  @override
  Future<EvolutionOutcomeFfi> removeMembersDriven({
    required CircleManagerFfi circle,
    required List<int> mlsGroupId,
    required List<String> memberPubkeys,
    required bool foreground,
  }) async => _change;

  @override
  Future<EvolutionOutcomeFfi> updateCircleRelaysDriven({
    required CircleManagerFfi circle,
    required List<int> mlsGroupId,
    required List<String> relays,
    required bool foreground,
  }) async => _change;

  @override
  Future<EvolutionOutcomeFfi> adminHandoffDriven({
    required CircleManagerFfi circle,
    required List<int> mlsGroupId,
    required String successor,
    required bool foreground,
  }) async => _change;

  @override
  Future<EvolutionOutcomeFfi> selfDemoteDriven({
    required CircleManagerFfi circle,
    required List<int> mlsGroupId,
    required bool foreground,
  }) async => _change;

  @override
  Future<IngestOutcomeFfi> ingestDriven({
    required CircleManagerFfi circle,
    required String eventJson,
    required bool foreground,
    BackgroundSendsFfi? background,
  }) async => IngestOutcomeFfi(
    verdict: ReceiveVerdictFfi.applied,
    replayed: const [],
    errored: false,
    clockRejected: clock,
    changeNewlyAccepted: changeTaken,
  );

  @override
  Future<ResumeOutcomeFfi> resumeDriven({
    required CircleManagerFfi circle,
    required bool foreground,
    BackgroundSendsFfi? background,
  }) async =>
      driveOutcome(clockRejected: clock, changeNewlyAccepted: changeTaken);

  @override
  BigInt backgroundSendsEpoch() => BigInt.zero;

  @override
  Future<SealOutcomeFfi> sealLocationDriven({
    required CircleManagerFfi circle,
    required List<int> mlsGroupId,
    required LocationMessage location,
    required bool foreground,
    required BigInt sendsEpoch,
  }) async {
    if (sealThrows) throw StateError('seal failed');
    return SealOutcomeFfi(
      sealed: sealed,
      replayed: const [],
      errored: false,
      clockRejected: clock,
      changeNewlyAccepted: changeTaken,
    );
  }

  bool newlyAccepted = false;
  bool publishedCurrent = false;
  int relaysHealed = 0;

  @override
  Future<KpMaintenanceOutcomeFfi> maintainKeyPackage({
    required CircleManagerFfi circle,
    required bool foreground,
  }) async => KpMaintenanceOutcomeFfi(
    action: KpMaintenanceActionFfi.alreadyHealthy,
    canonicalOnRelays: 1,
    relaysTargeted: 1,
    respondersProbed: 1,
    relaysHealed: relaysHealed,
    relayErrors: 0,
    expiredInitKeyPurged: false,
    publishedCurrent: publishedCurrent,
    newlyAccepted: newlyAccepted,
    clockRejected: clock,
  );

  RelayListActionFfi inbox = RelayListActionFfi.alreadyCurrent;
  RelayListActionFfi packageList = RelayListActionFfi.alreadyCurrent;

  /// Whether the inbox list, not the package's, carries [clock].
  bool inboxRefused = false;

  RelayListCategoryOutcomeFfi _list(
    RelayListActionFfi action, {
    required bool refused,
  }) => RelayListCategoryOutcomeFfi(
    action: action,
    respondersProbed: 1,
    relaysHealed: 0,
    relayErrors: 0,
    ownConfirmed: false,
    clockRejected: refused ? clock : null,
  );

  @override
  Future<RelayListMaintenanceOutcomeFfi> maintainRelayList({
    required CircleManagerFfi circle,
    required List<int> identitySecretBytes,
    required bool foreground,
    BackgroundSendsFfi? background,
  }) async {
    listSends.add(background);
    return RelayListMaintenanceOutcomeFfi(
      inbox: _list(inbox, refused: inboxRefused),
      keyPackage: _list(packageList, refused: !inboxRefused),
    );
  }

  /// What each relay-list pass was told the background may send.
  final List<BackgroundSendsFfi?> listSends = [];

  @override
  Future<LeaveOutcomeFfi> leaveDriven({
    required CircleManagerFfi circle,
    required List<int> mlsGroupId,
  }) async => _leave;

  @override
  Future<LeaveOutcomeFfi> resumeLeaveDriven({
    required CircleManagerFfi circle,
    required List<int> mlsGroupId,
    required bool foreground,
    BackgroundSendsFfi? background,
  }) async => _leave;

  @override
  void dispose() {}

  @override
  bool get isDisposed => false;

  @override
  dynamic noSuchMethod(Invocation invocation) =>
      throw UnimplementedError('unexpected call: ${invocation.memberName}');
}

class _Manager implements CircleManagerFfi {
  @override
  void dispose() {}

  @override
  bool get isDisposed => false;

  @override
  dynamic noSuchMethod(Invocation invocation) =>
      throw UnimplementedError('unexpected call: ${invocation.memberName}');
}

/// A fix that records its disposal.
class _Fix implements LocationMessage {
  int disposed = 0;

  @override
  void dispose() => disposed++;

  @override
  bool get isDisposed => disposed > 0;

  @override
  dynamic noSuchMethod(Invocation invocation) =>
      throw UnimplementedError('unexpected call: ${invocation.memberName}');
}

bool _front() => true;

void main() {
  late _Pool pool;
  late List<(ClockedSend, DeviceClockComplaintFfi)> heard;
  late List<ClockedSend> accepted;
  late _Fix fix;
  late NostrRelayService service;
  final m = _Manager();
  const g = [1, 2];

  setUp(() {
    pool = _Pool();
    heard = [];
    accepted = [];
    fix = _Fix();
    service = NostrRelayService(
      openPool: () async => pool,
      onClockRejected: (send, complaint) => heard.add((send, complaint)),
      onRelayAccepted: accepted.add,
      fixOf: (_, _) async => fix,
    );
  });

  final entries = <String, Future<Object?> Function(NostrRelayService)>{
    'addMembers': (s) => s.addMembers(
      circle: m,
      mlsGroupId: g,
      members: const [],
      foreground: true,
    ),
    'removeMembers': (s) => s.removeMembers(
      circle: m,
      mlsGroupId: g,
      memberPubkeys: const [],
      foreground: true,
    ),
    'updateCircleRelays': (s) => s.updateCircleRelays(
      circle: m,
      mlsGroupId: g,
      relays: const [],
      foreground: true,
    ),
    'adminHandoff': (s) => s.adminHandoff(
      circle: m,
      mlsGroupId: g,
      successor: 'a',
      foreground: true,
    ),
    'selfDemote': (s) =>
        s.selfDemote(circle: m, mlsGroupId: g, foreground: true),
    'ingest': (s) => s.ingest(
      circle: m,
      eventJson: '{}',
      inFront: _front,
      background: unreadBackgroundSends,
    ),
    'resume': (s) =>
        s.resume(circle: m, inFront: _front, background: unreadBackgroundSends),
    'sealLocation': (s) => s.sealLocation(
      circle: m,
      mlsGroupId: g,
      latitude: 1,
      longitude: 2,
      inFront: _front,
      sendsEpoch: BigInt.zero,
    ),
    'leave': (s) => s.leave(circle: m, mlsGroupId: g),
    'resumeLeave': (s) => s.resumeLeave(
      circle: m,
      mlsGroupId: g,
      inFront: _front,
      background: unreadBackgroundSends,
    ),
  };

  for (final MapEntry(key: name, value: call) in entries.entries) {
    test("$name hands its drives' clock evidence over, each direction as "
        'itself, and nothing when they blamed nothing', () async {
      for (final complaint in DeviceClockComplaintFfi.values) {
        pool.clock = complaint;
        await call(service);
      }
      pool.clock = null;
      await call(service);

      expect(heard, [
        for (final complaint in DeviceClockComplaintFfi.values)
          (ClockedSend.change, complaint),
      ]);
    });
  }

  test('an outcome that wraps one, at any depth, counts as one', () {
    final unit = parseString(
      content:
          '''
${File('lib/src/rust/api.dart').readAsStringSync()}
class WrappedFfi { final ResumeOutcomeFfi drive; }
class ListedFfi { final List<WrappedFfi>? drives; }
abstract class Later { Future<ListedFfi> wrappedDriven(); }
''',
      throwIfDiagnostics: false,
    ).unit;
    final carriers = _carriers(unit);
    expect(carriers, containsAll(['WrappedFfi', 'ListedFfi']));
    final answering = _Answering(carriers);
    unit.accept(answering);
    expect(answering.entries, contains('wrappedDriven'));
  });

  test('every bridge entry whose outcome says a relay took a change is one '
      'heard here, and the live plane is the one other source', () {
    final unit = parseString(
      content: File('lib/src/rust/api.dart').readAsStringSync(),
      throwIfDiagnostics: false,
    ).unit;
    final carriers = _carriers(unit);
    expect(carriers, {
      'EvolutionOutcomeFfi',
      'IngestOutcomeFfi',
      'ResumeOutcomeFfi',
      'SealOutcomeFfi',
      'LeaveOutcomeFfi',
      'FfiRelayEvent',
    });
    final answering = _Answering(carriers.difference({'FfiRelayEvent'}));
    unit.accept(answering);
    expect(answering.entries, {
      for (final name in entries.keys) '${name}Driven',
    });
  });

  // The clock check itself, behind the app's own wiring: a complaint about a
  // change ends when an outcome says a relay took one, and on nothing less.
  for (final MapEntry(key: name, value: call) in entries.entries) {
    test('$name ends the complaint about a change when its outcome says a '
        'relay took one, and only then', () async {
      final detector = ClockSkewDetector();
      final wired = NostrRelayService(
        openPool: () async => pool,
        onClockRejected: detector.recordRelayRejection,
        onRelayAccepted: detector.recordRelayAccepted,
        fixOf: (_, _) async => fix,
      );
      for (final send in ClockedSend.values) {
        detector.recordRelayRejection(send, DeviceClockComplaintFfi.ahead);
      }

      // No other word of an outcome ends it, a confirmed change's included.
      for (final status in PublishStatusFfi.values) {
        pool.status = status;
        await call(wired);
      }
      expect(
        detector.complaintAbout(ClockedSend.change),
        isNotNull,
        reason: 'nothing said a relay took a change',
      );

      pool
        ..status = PublishStatusFfi.unresolved
        ..changeTaken = true;
      await call(wired);
      expect(
        {
          for (final send in ClockedSend.values)
            if (detector.complaintAbout(send) == null) send,
        },
        {ClockedSend.change},
      );
    });
  }

  test(
    'a seal that answers a fix still says a relay took a change, and '
    'keeps the complaint, which may be about the fix, to its caller',
    () async {
      final seal = entries['sealLocation']!;
      pool.sealed = FakeSealedLocation(eventJson: '{}', relays: const []);

      await seal(service);
      expect(accepted, isEmpty);

      pool.changeTaken = true;
      await seal(service);
      expect(accepted, [ClockedSend.change]);

      pool
        ..changeTaken = false
        ..clock = DeviceClockComplaintFfi.ahead;
      await seal(service);
      expect(heard, isEmpty);
      expect(accepted, hasLength(1));
    },
  );

  group("the account's own publications", () {
    Future<void> keyPackage() =>
        service.maintainKeyPackage(circle: m, foreground: true);
    Future<void> relayLists() => service.maintainRelayList(
      circle: m,
      identitySecretBytes: Uint8List(32),
      inFront: _front,
      background: unreadBackgroundSends,
    );

    test('a relay-list pass hands on what the background may send', () async {
      final sends = BackgroundSendsFfi(permitted: true, epoch: BigInt.two);
      for (final background in [sends, null]) {
        await service.maintainRelayList(
          circle: m,
          identitySecretBytes: Uint8List(32),
          inFront: neverInFront,
          background: () async => background,
        );
      }
      expect(pool.listSends, [sends, null]);
    });

    test('a package refused over the clock is a complaint about packages, '
        'even while the one served stays current', () async {
      pool
        ..clock = DeviceClockComplaintFfi.ahead
        ..publishedCurrent = true;
      await keyPackage();
      expect(heard, [(ClockedSend.keyPackage, DeviceClockComplaintFfi.ahead)]);
      expect(accepted, isEmpty);
    });

    test('a package a relay took, or one put back on a relay, ends it; one '
        'merely still served does not', () async {
      pool.publishedCurrent = true;
      await keyPackage();
      expect(accepted, isEmpty, reason: 'served says nothing about a refusal');

      pool.newlyAccepted = true;
      await keyPackage();
      expect(accepted, [ClockedSend.keyPackage]);

      pool
        ..newlyAccepted = false
        ..relaysHealed = 1;
      await keyPackage();
      expect(accepted, [ClockedSend.keyPackage, ClockedSend.keyPackage]);
      expect(heard, isEmpty);
    });

    for (final inbox in [false, true]) {
      final (list, other) = inbox
          ? (ClockedSend.inboxRelayList, ClockedSend.keyPackageRelayList)
          : (ClockedSend.keyPackageRelayList, ClockedSend.inboxRelayList);

      test('a refused ${inbox ? 'inbox' : 'package'} list is a complaint about '
          'that list, though the other one was taken', () async {
        pool
          ..clock = DeviceClockComplaintFfi.behind
          ..inboxRefused = inbox
          ..inbox = RelayListActionFfi.republished
          ..packageList = RelayListActionFfi.republished;
        await relayLists();
        expect(heard, [(list, DeviceClockComplaintFfi.behind)]);
        expect(accepted, [other]);
      });

      test('a later pass that reaches only the other list does not end the '
          'complaint about the ${inbox ? 'inbox' : 'package'} one', () async {
        const republished = RelayListActionFfi.republished;
        const unreached = RelayListActionFfi.unacknowledged;
        pool
          ..clock = DeviceClockComplaintFfi.behind
          ..inboxRefused = inbox
          ..inbox = unreached
          ..packageList = unreached;
        await relayLists();
        pool
          ..clock = null
          ..inbox = inbox ? unreached : republished
          ..packageList = inbox ? republished : unreached;
        await relayLists();
        expect(accepted, [other]);

        accepted.clear();
        pool
          ..inbox = inbox ? republished : RelayListActionFfi.alreadyCurrent
          ..packageList = inbox
              ? RelayListActionFfi.alreadyCurrent
              : republished;
        await relayLists();
        expect(accepted, [list]);
      });
    }

    test('a list a relay took ends it; any other answer does not', () async {
      for (final action in RelayListActionFfi.values) {
        accepted.clear();
        pool.inbox = action;
        await relayLists();
        expect(
          accepted,
          action == RelayListActionFfi.republished
              ? [ClockedSend.inboxRelayList]
              : isEmpty,
          reason: action.name,
        );
      }
    });
  });

  test('a refused package shows the clock banner to an account with no '
      'circle, and only a package taken ends it', () {
    final container = ProviderContainer();
    addTearDown(container.dispose);
    final relay = container.read(relayServiceProvider) as NostrRelayService
      ..hearClockEvidenceForTest(
        ClockedSend.keyPackage,
        DeviceClockComplaintFfi.ahead,
      );
    ClockSkewSignal signal() =>
        container.read(clockSkewDetectorProvider).status.signal;
    expect(signal(), ClockSkewSignal.relayRejectedTimestamp);

    for (final other in ClockedSend.values) {
      if (other == ClockedSend.keyPackage) continue;
      relay.hearRelayAcceptedForTest(other);
      expect(
        signal(),
        ClockSkewSignal.relayRejectedTimestamp,
        reason: '$other',
      );
    }
    relay.hearRelayAcceptedForTest(ClockedSend.keyPackage);
    expect(signal(), ClockSkewSignal.none);
  });

  test('a seal holds its fix no longer than the seal that reads it', () async {
    await entries['sealLocation']!(service);
    expect(fix.disposed, 1);

    fix = _Fix();
    pool.sealThrows = true;
    await expectLater(entries['sealLocation']!(service), throwsStateError);
    expect(fix.disposed, 1, reason: 'a seal that failed kept the fix');
  });

  test("the app's relay service hands its drives' clock evidence to the "
      'clock check', () {
    final container = ProviderContainer();
    addTearDown(container.dispose);

    (container.read(relayServiceProvider) as NostrRelayService)
        .hearClockEvidenceForTest(
          ClockedSend.change,
          DeviceClockComplaintFfi.behind,
        );

    expect(
      container.read(clockSkewDetectorProvider).status.complaint,
      DeviceClockComplaint.behind,
    );
  });

  test('a clock check the live router cannot reach says so with fixed text, '
      'naming nothing', () async {
    final logs = LogCapture.install();
    final container = ProviderContainer(
      overrides: [
        clockSkewDetectorProvider.overrideWithValue(_UnreachableDetector()),
      ],
    );
    addTearDown(container.dispose);

    await container
        .read(liveEventRouterProvider)
        .handleEvent(
          const FfiRelayEvent(
            kind: FfiRelayEventKind.status,
            clockRejected: DeviceClockComplaintFfi.ahead,
            changeNewlyAccepted: false,
          ),
        );

    logs
      ..assertContains('[ServiceProvider] clockSkew invalidation error')
      ..assertNoNeedles(['cd' * 32, 'wss://planted.example']);
  });

  test("the app's live router hands a live drive's clock verdict to the "
      'clock check', () async {
    final container = ProviderContainer();
    addTearDown(container.dispose);

    await container
        .read(liveEventRouterProvider)
        .handleEvent(
          const FfiRelayEvent(
            kind: FfiRelayEventKind.status,
            clockRejected: DeviceClockComplaintFfi.behind,
            changeNewlyAccepted: false,
          ),
        );

    expect(
      container.read(clockSkewDetectorProvider).status.complaint,
      DeviceClockComplaint.behind,
    );
  });

  test("a change a relay took, said by the app's live plane, ends the "
      'complaint about one; the same event without it does not', () async {
    final container = ProviderContainer();
    addTearDown(container.dispose);
    final detector = container.read(clockSkewDetectorProvider);
    for (final send in ClockedSend.values) {
      detector.recordRelayRejection(send, DeviceClockComplaintFfi.ahead);
    }
    Set<ClockedSend> ended() => {
      for (final send in ClockedSend.values)
        if (detector.complaintAbout(send) == null) send,
    };
    Future<void> status({required bool taken}) => container
        .read(liveEventRouterProvider)
        .handleEvent(
          FfiRelayEvent(
            kind: FfiRelayEventKind.status,
            changeNewlyAccepted: taken,
          ),
        );

    await status(taken: false);
    expect(ended(), isEmpty);
    await status(taken: true);
    expect(ended(), {ClockedSend.change});
  });

  test("the app's relay service clears the clock check on an acknowledged "
      'change', () {
    final container = ProviderContainer();
    addTearDown(container.dispose);
    final relay = container.read(relayServiceProvider) as NostrRelayService
      ..hearClockEvidenceForTest(
        ClockedSend.change,
        DeviceClockComplaintFfi.ahead,
      );
    expect(container.read(clockSkewDetectorProvider).status.isSkewed, isTrue);

    relay.hearRelayAcceptedForTest(ClockedSend.change);

    expect(container.read(clockSkewDetectorProvider).status.isSkewed, isFalse);
  });
}

/// The classes of [unit] that have a `changeNewlyAccepted`, or a field that
/// holds one of them, at any depth.
Set<String> _carriers(CompilationUnit unit) {
  final fields = _FlagFields();
  unit.accept(fields);
  final carriers = {...fields.classes};
  int before;
  do {
    before = carriers.length;
    for (final MapEntry(key: name, value: types) in fields.types.entries) {
      if (types.any((t) => _names(t, carriers))) carriers.add(name);
    }
  } while (carriers.length > before);
  return carriers;
}

/// Whether the type written [source] names one of [types], bare or inside
/// another type.
bool _names(String source, Set<String> types) =>
    types.any((t) => RegExp('\\b$t\\b').hasMatch(source));

/// Every class that declares the flag, and the field types of every class.
class _FlagFields extends RecursiveAstVisitor<void> {
  final Set<String> classes = {};
  final Map<String, List<String>> types = {};
  String? _class;

  @override
  void visitClassDeclaration(ClassDeclaration node) {
    _class = RegExp(r'\bclass (\w+)').firstMatch(node.toSource())?.group(1);
    super.visitClassDeclaration(node);
  }

  @override
  void visitFieldDeclaration(FieldDeclaration node) {
    final type = node.fields.type;
    if (type != null) (types[_class!] ??= []).add(type.toSource());
    if (node.fields.variables.any(
      (v) => v.name.lexeme == 'changeNewlyAccepted',
    )) {
      classes.add(_class!);
    }
  }
}

/// Every method and function that answers one of the given types.
class _Answering extends RecursiveAstVisitor<void> {
  _Answering(this.types);

  final Set<String> types;
  final Set<String> entries = {};

  void _note(TypeAnnotation? type, String name) {
    if (type != null && _names(type.toSource(), types)) entries.add(name);
  }

  @override
  void visitMethodDeclaration(MethodDeclaration node) =>
      _note(node.returnType, node.name.lexeme);

  @override
  void visitFunctionDeclaration(FunctionDeclaration node) =>
      _note(node.returnType, node.name.lexeme);
}

/// A clock check that cannot take a verdict: the throw carries a group id and
/// a relay URL, which no log line may repeat.
class _UnreachableDetector extends ClockSkewDetector {
  @override
  void recordRelayRejection(
    ClockedSend send,
    DeviceClockComplaintFfi complaint,
  ) => throw StateError('group ${'cd' * 32} at wss://planted.example');
}
