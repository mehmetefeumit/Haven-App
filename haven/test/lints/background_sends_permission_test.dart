// What a call made away from the user may send is the user's choice: read from
// the platform and the process's latch for that one call
// (`background_sends_gate.dart`), and handed over with it. The bridge acts on
// what it is given and cannot tell a read from a guess.
//
// The behaviour is tested where it lives (`background_sends_gate_test`, and
// each plane's own test). This file holds the shape those cannot: that no
// other place in `lib/` spells a permission, that a background call which
// names none does not exist, and that only a caller the operating system sets
// no window hands over none.
//
// Known limits: a call through `Function.apply` or a tear-off spells no
// argument, and a value passed under another name is not followed.
@TestOn('vm')
library;

import 'dart:io';

import 'package:analyzer/dart/analysis/utilities.dart';
import 'package:analyzer/dart/ast/ast.dart';
import 'package:analyzer/dart/ast/visitor.dart';
import 'package:flutter_test/flutter_test.dart';

import '../helpers/direct_statements.dart';

/// Every `background:` and `backgroundSends:` argument in `lib/`, by file and
/// call: a read handed on to the layer that makes the bridge call, or the value
/// that layer read for it (`sends`; `null` in front of the user, where it goes
/// unread).
const _backgroundSites = <String, List<String>>{
  'lib/src/providers/service_providers.dart': [
    'NostrCircleService(backgroundSends: () => '
        'ref.read(backgroundSendsGateProvider).read())',
    'NostrSubscriptionService(background: () => '
        'ref.read(backgroundSendsGateProvider).read())',
    'MaintenanceService(background: () => '
        'ref.read(backgroundSendsGateProvider).read())',
  ],
  'lib/src/services/catchup_service.dart': [
    'runRefusedRefetch(background: () => '
        '_gate.read(window: _unboundedByOs ? null : window))',
  ],
  'lib/src/providers/maintenance_scheduler_provider.dart': [
    '_carryOn(background: sends)',
    '?(background: background)',
    '_carryOnOnce(background: next.background)',
    '?(background: ask.background)',
    'carryOnLeaves(background: background)',
    'maintainRelayList(background: burst)',
  ],
  'lib/src/services/background_catchup_worker.dart': [
    'carryOn(background: gate.read)',
  ],
  'lib/src/services/background_location_task.dart': [
    'withInjectedManager(backgroundSends: _sendsGate(_relayService!).read)',
    'resume(background: _sendsGate(relay).read)',
    'carryOn(background: _sendsGate(relay).read)',
  ],
  'lib/src/services/leaver_backstop.dart': [
    'resumeLeave(background: background)',
  ],
  'lib/src/services/maintenance_service.dart': [
    'carryOn(background: background ?? _background)',
    'resume(background: _background)',
    'maintainRelayList(background: background ?? _background)',
  ],
  'lib/src/services/nostr_circle_service.dart': [
    'ingest(background: _backgroundSends)',
  ],
  'lib/src/services/nostr_relay_service.dart': [
    'runRefusedRefetch(background: sends)',
    'maintainRelayList(background: sends)',
    'ingestDriven(background: sends)',
    'resumeDriven(background: sends)',
    'resumeLeaveDriven(background: sends)',
  ],
  'lib/src/services/nostr_subscription_service.dart': [
    'startSession(background: sends)',
    'settleBeforePause(background: sends)',
    'pauseSubscriptions(background: sends)',
  ],
};

const _gateFile = 'lib/src/services/background_sends_gate.dart';
const _workerFile = 'lib/src/services/background_catchup_worker.dart';

/// Every argument of every call, as `(call, name, value, names of its call)`.
typedef _Argument = ({
  String call,
  String name,
  String value,
  Set<String> named,
});

class _Arguments extends RecursiveAstVisitor<void> {
  final List<_Argument> found = [];
  final List<String> constructed = [];

  @override
  void visitNamedArgument(NamedArgument node) {
    final call = node.thisOrAncestorOfType<InvocationExpression>();
    final list = node.thisOrAncestorOfType<ArgumentList>();
    found.add((
      call: call is MethodInvocation ? call.methodName.name : '?',
      name: node.name.lexeme,
      value: node.argumentExpression.toSource(),
      named: {
        for (final a in list?.arguments ?? const <Argument>[])
          if (a is NamedArgument) a.name.lexeme,
      },
    ));
    super.visitNamedArgument(node);
  }

  @override
  void visitRecordLiteralNamedField(RecordLiteralNamedField node) {
    found.add((
      call: '?',
      name: node.name.lexeme,
      value: node.fieldExpression.toSource(),
      named: const {},
    ));
    super.visitRecordLiteralNamedField(node);
  }

  // An unresolved `X(...)` parses as a method call.
  @override
  void visitMethodInvocation(MethodInvocation node) {
    constructed.add(node.methodName.name);
    super.visitMethodInvocation(node);
  }

  @override
  void visitInstanceCreationExpression(InstanceCreationExpression node) {
    constructed.add(node.constructorName.type.name.lexeme);
    super.visitInstanceCreationExpression(node);
  }
}

_Arguments _argumentsIn(String source) {
  final visitor = _Arguments();
  parseString(content: source, throwIfDiagnostics: false).unit.accept(visitor);
  return visitor;
}

/// The background calls in [source] that name nothing they may send.
List<String> _unnamed(String source) => [
  for (final a in _argumentsIn(source).found)
    if (a.name == 'foreground' &&
        a.value == 'false' &&
        !a.named.contains('background') &&
        !a.named.contains('sendsEpoch'))
      a.call,
];

/// The permissions in [source] that were not read from anything.
List<String> _assumed(String source) => [
  for (final a in _argumentsIn(source).found)
    if ({'permitted', 'sendsPermitted'}.contains(a.name) && a.value == 'true')
      '${a.name}: ${a.value}',
];

Map<String, String> _lib() => {
  for (final file in Directory('lib').listSync(recursive: true))
    if (file is File &&
        file.path.endsWith('.dart') &&
        !file.path.startsWith('lib/src/rust/'))
      file.path: file.readAsStringSync(),
};

const _registersEnds =
    'registerIosBackgroundSendsEndHandler('
    'container.read(relayServiceProvider))';

/// Whether `main()` in [source] always registers iOS's end calls over the
/// app's own latch, before the wake that can drive in the background.
bool _mainRegistersEndsFirst(String source) {
  final unit = parseString(content: source, throwIfDiagnostics: false).unit;
  final main = unit.declarations.whereType<FunctionDeclaration>().singleWhere(
    (f) => f.name.lexeme == 'main',
  );
  final direct = directStatements(
    (main.functionExpression.body as BlockFunctionBody).block,
  );
  final ends = direct.indexWhere((s) => s.source == _registersEnds);
  final wake = direct.indexWhere(
    (s) => s.source.startsWith('registerIosBackgroundCatchupHandler('),
  );
  return ends >= 0 && ends < wake;
}

void main() {
  final lib = _lib();

  test('the finders see what they are for', () {
    expect(_unnamed('f() => d.resume(circle: c, foreground: false);'), [
      'resume',
    ]);
    expect(_unnamed('f() => m.maintainRelayList(foreground: false);'), [
      'maintainRelayList',
    ]);
    expect(
      _unnamed('f() => d.resume(foreground: false, background: s);'),
      isEmpty,
    );
    expect(
      _unnamed('f() => d.seal(foreground: false, sendsEpoch: e);'),
      isEmpty,
    );
    expect(_assumed('f() => BackgroundSendsFfi(epoch: e, permitted: true);'), [
      'permitted: true',
    ]);
    expect(_assumed('f() => g(sendsPermitted: true);'), hasLength(1));
    expect(
      _assumed('f() async => S(permitted: await p.permitted());'),
      isEmpty,
    );
    expect(_argumentsIn('f() => BackgroundSendsFfi(epoch: e);').constructed, [
      'BackgroundSendsFfi',
    ]);
  });

  test('every background call says what it may send', () {
    for (final entry in lib.entries) {
      expect(_unnamed(entry.value), isEmpty, reason: entry.key);
    }
  });

  test(
    'no permission in lib/ is a literal yes, and only the gate makes one',
    () {
      for (final entry in lib.entries) {
        expect(_assumed(entry.value), isEmpty, reason: entry.key);
        expect(
          _argumentsIn(entry.value).constructed.contains('BackgroundSendsFfi'),
          entry.key == _gateFile,
          reason: entry.key,
        );
      }
    },
  );

  test('every `background:` argument in lib/ is one this file names', () {
    final found = <String, List<String>>{};
    for (final entry in lib.entries) {
      final sites = [
        for (final a in _argumentsIn(entry.value).found)
          if ({'background', 'backgroundSends'}.contains(a.name))
            '${a.call}(${a.name}: ${a.value})',
      ];
      if (sites.isNotEmpty) found[entry.key] = sites;
    }
    expect(found, _backgroundSites);
  });

  // The Android service hands a drive no window and has none: the operating
  // system bounds no call of a running foreground service. A sweep is long, so
  // it says so out loud, and only WorkManager's job may.
  test('only the WorkManager worker sweeps without a window', () {
    for (final entry in lib.entries) {
      final unbounded = [
        for (final a in _argumentsIn(entry.value).found)
          if (a.name == 'unboundedByOs') a.value,
      ];
      expect(
        unbounded,
        entry.key == _workerFile ? ['true'] : isEmpty,
        reason: entry.key,
      );
    }
  });

  // `main()` cannot run under a test (it starts the bridge and the app), and
  // the registration does nothing off iOS; the handler itself is driven in
  // `ios_background_session_service_test`.
  test("main() hands iOS's end calls the app's own latch, ahead of the "
      'wake that can drive in the background', () {
    expect(
      _mainRegistersEndsFirst(File('lib/main.dart').readAsStringSync()),
      isTrue,
    );
  });

  test('a registration main() may not reach, or reaches late, is '
      'refused', () {
    const wake = 'registerIosBackgroundCatchupHandler(catchupService: c);';
    bool passes(String body) =>
        _mainRegistersEndsFirst('void main() async { $body }');

    expect(passes('$_registersEnds; $wake'), isTrue);
    for (final body in [
      wake,
      '$wake $_registersEnds;',
      'if (1 > 2) { $_registersEnds; $wake }',
      'if (1 > 2) { $_registersEnds; } $wake',
      'if (1 > 2) $_registersEnds; $wake',
      'try { await a(); } on Object { $_registersEnds; } $wake',
      'final f = () { $_registersEnds; }; $wake',
      'if (a) return; $_registersEnds; $wake',
      "if (a) throw StateError(''); $_registersEnds; $wake",
      "throw StateError(''); $_registersEnds; $wake",
      'try { a(); } on Object { rethrow; } $_registersEnds; $wake',
    ]) {
      expect(passes(body), isFalse, reason: body);
    }
  });
}
