// Static guard: `kTileMaxRetention`/`kTileIdlePurgeAge` must actually reach
// the eviction call, not merely exist as unread constants.
//
// `flutter test` cannot execute `tileCacheEvict` itself — it is a generated
// Rust-FFI binding with no `RustLib.init()` in the unit-test environment (see
// CLAUDE.md, "Widget tests with Rust FFI"). What CAN be pinned without the
// bridge is that both cold-start call sites still pass these identifiers
// rather than a re-typed literal, matching the wiring-only pattern in
// `publish_decorrelation_wiring_test.dart`. It matches identifiers, never
// prose, so a comment rewrite cannot satisfy or break it.
//
// The start-up call is also pinned to how it is scheduled: handed to
// `runAfterFirstFrame`, which runs it after the first frame and, with no
// frame, at a bound (`test/utils/after_first_frame_test.dart`). Called bare
// it would run beside the work that draws the first frame; handed to a
// frame callback alone it would never run in a process that draws none, and
// this call is what enforces the retention there.

import 'dart:io';

import 'package:analyzer/dart/analysis/utilities.dart';
import 'package:analyzer/dart/ast/ast.dart';
import 'package:analyzer/dart/ast/visitor.dart';
import 'package:flutter_test/flutter_test.dart';

String _read(String relativePath) {
  final file = File(relativePath);
  if (!file.existsSync()) {
    fail(
      'expected source file not found: $relativePath (has it moved? this '
      'test pins a privacy invariant to its call site)',
    );
  }
  return file.readAsStringSync();
}

/// Strips `//`/`///` line comments so a comment merely mentioning the
/// identifiers can never satisfy this test on its own.
String _codeOnly(String source) => source
    .split('\n')
    .where((line) => !line.trimLeft().startsWith('//'))
    .join('\n');

/// The name of the nearest call each `tileCacheEvict(...)` in [source] is an
/// argument of, however deeply — `null` for one that is no call's argument.
List<String?> _evictionSchedulers(String source) {
  final visitor = _EvictionCalls();
  parseString(content: source).unit.accept(visitor);
  return visitor.schedulers;
}

class _EvictionCalls extends RecursiveAstVisitor<void> {
  final List<String?> schedulers = [];

  @override
  void visitMethodInvocation(MethodInvocation node) {
    if (node.methodName.name == 'tileCacheEvict') {
      schedulers.add(_enclosingCall(node));
    }
    super.visitMethodInvocation(node);
  }

  /// Chained calls on the eviction's own result (`.catchError`) and wrappers
  /// that only mark it unawaited are looked through.
  String? _enclosingCall(AstNode node) {
    for (var up = node.parent; up != null; up = up.parent) {
      if (up is! ArgumentList) continue;
      final call = up.parent;
      if (call is! MethodInvocation) continue;
      if (call.methodName.name == 'unawaited') continue;
      return call.methodName.name;
    }
    return null;
  }
}

void main() {
  group('the start-up eviction waits for the first frame, or its bound', () {
    test('the detector names the call an eviction is handed to', () {
      expect(
        _evictionSchedulers('''
void a() {
  unawaited(tileCacheEvict(maxBytes: 1).catchError((Object _) => 0));
}
void b() {
  later(() => unawaited(tileCacheEvict(maxBytes: 1).catchError((_) => 0)));
}
'''),
        [null, 'later'],
      );
    });

    test('lib/main.dart hands its one eviction to runAfterFirstFrame', () {
      expect(_evictionSchedulers(_read('lib/main.dart')), [
        'runAfterFirstFrame',
      ]);
    });
  });

  group('tile eviction call sites pass the named retention constants', () {
    for (final path in [
      'lib/main.dart',
      'lib/src/pages/map/map_page.dart',
    ]) {
      group(path, () {
        late String code;

        setUp(() => code = _codeOnly(_read(path)));

        test('idleAgeSecs is wired to kTileIdlePurgeAge', () {
          expect(
            code,
            contains('idleAgeSecs: kTileIdlePurgeAge.inSeconds'),
            reason: '$path no longer passes kTileIdlePurgeAge to the '
                'eviction call',
          );
        });

        test('maxRetentionSecs is wired to kTileMaxRetention', () {
          expect(
            code,
            contains('maxRetentionSecs: kTileMaxRetention.inSeconds'),
            reason: '$path no longer passes kTileMaxRetention to the '
                'eviction call — the "up to seven days" privacy promise '
                'would no longer be enforced there',
          );
        });
      });
    }
  });
}
