// Static guard: nothing about the user can reach the `dart:developer`
// timeline (Security Rule 15).
//
// A timeline event is not a log line: where the VM records one, it stays in
// the VM's in-process timeline buffer until someone takes a trace — but a
// trace is a file somebody saves and shares. So every
// `Timeline` call in `lib/` passes its label as a plain string literal — no
// interpolation, no variable, nothing computed — and passes nothing else: no
// `arguments:` map, which is where an id, a name, a count or a coordinate
// would ride. `TimelineTask`, whose methods take the same map on an instance
// this scan could not follow, and a torn-off `Timeline` member, which could
// be called with anything elsewhere, are refused outright.
//
// The labels are a closed set, enumerated here: the start-up stages, and one
// per stage and duration bucket of the MLS session's open. The buckets are
// read from the bridge at one site and reach nothing but the timeline.
//
// The last half pins the start-up stages to where they are marked: a stage
// nothing marks is a hole in the trace that no test would otherwise see.
//
// The detector is unit-tested against known-bad and known-good snippets so
// it cannot rot into a vacuous pass.
@TestOn('vm')
library;

import 'dart:io';

import 'package:analyzer/dart/analysis/utilities.dart';
import 'package:analyzer/dart/ast/ast.dart';
import 'package:analyzer/dart/ast/visitor.dart';
import 'package:analyzer/source/line_info.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:haven/src/rust/api.dart'
    show OpenDurationBucketFfi, SessionOpenPhaseFfi;
import 'package:haven/src/utils/startup_timeline.dart';

class _TimelineVisitor extends RecursiveAstVisitor<void> {
  _TimelineVisitor(this._lineInfo);

  final LineInfo _lineInfo;
  final List<String> violations = <String>[];

  void _flag(AstNode node, String why) => violations.add(
    'line ${_lineInfo.getLocation(node.offset).lineNumber}: $why',
  );

  static bool _isTimeline(Expression? target) =>
      (target is SimpleIdentifier && target.name == 'Timeline') ||
      (target is PrefixedIdentifier && target.identifier.name == 'Timeline');

  static bool _isPlainLiteral(Expression e) =>
      e is SimpleStringLiteral ||
      (e is AdjacentStrings && e.strings.every(_isPlainLiteral));

  @override
  void visitMethodInvocation(MethodInvocation node) {
    if (_isTimeline(node.target)) {
      final arguments = node.argumentList.arguments;
      final positional = arguments.where((a) => a is! NamedExpression);
      if (positional.isNotEmpty && !_isPlainLiteral(positional.first)) {
        _flag(node, 'a timeline label that is not a plain string literal');
      }
      if (positional.length > 1 || arguments.any((a) => a is NamedExpression)) {
        _flag(node, 'a timeline call that passes more than its label');
      }
    }
    super.visitMethodInvocation(node);
  }

  @override
  void visitPrefixedIdentifier(PrefixedIdentifier node) {
    if (node.prefix.name == 'Timeline') {
      _flag(node, 'a Timeline member used without being called');
    }
    super.visitPrefixedIdentifier(node);
  }

  @override
  void visitPropertyAccess(PropertyAccess node) {
    if (_isTimeline(node.target)) {
      _flag(node, 'a Timeline member used without being called');
    }
    super.visitPropertyAccess(node);
  }

  @override
  void visitSimpleIdentifier(SimpleIdentifier node) {
    if (node.name == 'TimelineTask') _flag(node, 'TimelineTask');
    super.visitSimpleIdentifier(node);
  }

  @override
  void visitNamedType(NamedType node) {
    if (node.name.lexeme == 'TimelineTask') _flag(node, 'TimelineTask');
    super.visitNamedType(node);
  }
}

/// Every way [source] could put something other than a fixed label on the
/// timeline.
List<String> timelineViolations(String source) {
  final parsed = parseString(content: source, throwIfDiagnostics: false);
  final visitor = _TimelineVisitor(parsed.lineInfo);
  parsed.unit.accept(visitor);
  return visitor.violations;
}

/// Every literal timeline label in [source], under the record pattern of the
/// switch case it is in, or under `''` when it is in none.
Map<String, List<String>> timelineLabels(String source) {
  final visitor = _LabelVisitor();
  parseString(content: source, throwIfDiagnostics: false).unit.accept(visitor);
  return visitor.labels;
}

class _LabelVisitor extends RecursiveAstVisitor<void> {
  final Map<String, List<String>> labels = {};

  @override
  void visitMethodInvocation(MethodInvocation node) {
    final label = node.argumentList.arguments.firstOrNull;
    if (_TimelineVisitor._isTimeline(node.target) && label is StringLiteral) {
      final pattern = node
          .thisOrAncestorOfType<SwitchPatternCase>()
          ?.guardedPattern
          .pattern;
      labels
          .putIfAbsent(
            pattern is RecordPattern ? pattern.toSource() : '',
            () => [],
          )
          .add(label.stringValue ?? label.toSource());
    }
    super.visitMethodInvocation(node);
  }
}

/// Where each of [names] is written as an identifier in [source].
Map<String, int> _mentions(String source, Set<String> names) {
  final visitor = _MentionVisitor(names);
  parseString(content: source, throwIfDiagnostics: false).unit.accept(visitor);
  return visitor.counts;
}

class _MentionVisitor extends RecursiveAstVisitor<void> {
  _MentionVisitor(this._names);

  final Set<String> _names;
  final Map<String, int> counts = {};

  void _count(String name) {
    if (_names.contains(name)) counts[name] = (counts[name] ?? 0) + 1;
  }

  @override
  void visitSimpleIdentifier(SimpleIdentifier node) {
    _count(node.name);
    super.visitSimpleIdentifier(node);
  }

  @override
  void visitNamedType(NamedType node) {
    _count(node.name.lexeme);
    super.visitNamedType(node);
  }
}

/// The `markStartup(StartupStage.x)` calls in [source] by stage name, and
/// every other call by its source up to the argument list, each with its
/// offsets; and, by stage name, the call each mark is an argument of, if any.
({
  Map<String, List<int>> marks,
  Map<String, List<int>> calls,
  Map<String, String?> markedWithin,
})
_calls(String source) {
  final visitor = _CallVisitor();
  parseString(content: source, throwIfDiagnostics: false).unit.accept(visitor);
  return (
    marks: visitor.marks,
    calls: visitor.calls,
    markedWithin: visitor.markedWithin,
  );
}

class _CallVisitor extends RecursiveAstVisitor<void> {
  final Map<String, List<int>> marks = {};
  final Map<String, List<int>> calls = {};
  final Map<String, String?> markedWithin = {};

  @override
  void visitMethodInvocation(MethodInvocation node) {
    final name = node.methodName.name;
    if (name == 'markStartup') {
      final stage = node.argumentList.arguments.single;
      // Anything but a named stage is recorded under its source, which no
      // stage name matches.
      final key =
          stage is PrefixedIdentifier && stage.prefix.name == 'StartupStage'
          ? stage.identifier.name
          : stage.toSource();
      marks.putIfAbsent(key, () => []).add(node.offset);
      markedWithin[key] = node
          .thisOrAncestorMatching<MethodInvocation>(
            (n) => n is MethodInvocation && n != node,
          )
          ?.methodName
          .name;
    } else {
      final target = node.target;
      final key = target == null ? name : '${target.toSource()}.$name';
      calls.putIfAbsent(key, () => []).add(node.offset);
    }
    super.visitMethodInvocation(node);
  }
}

Iterable<File> _libSources() {
  final lib = Directory('lib');
  expect(
    lib.existsSync(),
    isTrue,
    reason: 'run this test from the `haven/` package root',
  );
  return lib
      .listSync(recursive: true)
      .whereType<File>()
      .where((f) => f.path.endsWith('.dart'))
      // The generated bridge and localizations are not hand-written.
      .where((f) => !f.path.contains('/rust/') && !f.path.contains('/l10n/'))
      .toList()
    ..sort((a, b) => a.path.compareTo(b.path));
}

void main() {
  final helper = File('lib/src/utils/startup_timeline.dart');
  const circleService = 'lib/src/services/nostr_circle_service.dart';

  group('timeline detector', () {
    test('accepts a literal label and nothing else', () {
      expect(
        timelineViolations('''
void f() {
  Timeline.instantSync('haven.startup.main');
  Timeline.startSync('a ' 'b');
  Timeline.finishSync();
  developer.Timeline.instantSync("x");
}
'''),
        isEmpty,
      );
    });

    test('flags a label built from data', () {
      const sources = [
        r"void f(String id) { Timeline.instantSync('circle $id'); }",
        r"void f(String id) { Timeline.instantSync('circle ${id.length}'); }",
        'void f(String label) { Timeline.instantSync(label); }',
        "void f(int n) { Timeline.instantSync('circles' + n.toString()); }",
        'void f(Stage s) { Timeline.instantSync(s.label); }',
        r"void f(String id) { Timeline.startSync('a ' 'b $id'); }",
        "void f(bool b) { Timeline.instantSync(b ? 'x' : 'y'); }",
        r"void f(String id) { developer.Timeline.instantSync('c $id'); }",
      ];
      for (final source in sources) {
        expect(timelineViolations(source), hasLength(1), reason: source);
      }
    });

    test('flags an arguments map, and anything else beside the label', () {
      const sources = [
        "void f(int n) { Timeline.instantSync('x', arguments: {'n': n}); }",
        "void f() { Timeline.instantSync('x', arguments: const {}); }",
        "void f() { Timeline.startSync('x', flow: Flow.begin()); }",
        "void f() { Timeline.timeSync('x', () => work()); }",
      ];
      for (final source in sources) {
        expect(timelineViolations(source), hasLength(1), reason: source);
      }
    });

    test('flags a torn-off member and any TimelineTask', () {
      const sources = [
        'final mark = Timeline.instantSync;',
        'final now = Timeline.now;',
        'void f() { TimelineTask().start(label()); }',
        'TimelineTask? task;',
        'final make = TimelineTask.new;',
      ];
      for (final source in sources) {
        expect(timelineViolations(source), isNotEmpty, reason: source);
      }
    });

    test('ignores the word in a comment or a string', () {
      expect(
        timelineViolations('''
// Timeline.instantSync(label) must never be written.
const note = 'Timeline.instantSync(id)';
'''),
        isEmpty,
      );
    });
  });

  group('label reader', () {
    test('reads each label under the case it is marked in', () {
      expect(
        timelineLabels('''
void f(A a, B b) {
  Timeline.instantSync('plain');
  switch (a) {
    case A.x:
      Timeline.instantSync('in a case of one');
  }
  switch ((a, b)) {
    case (A.x, B.y):
      Timeline.instantSync('first');
    case (A.z, B.y):
      Timeline.instantSync('second ' 'half');
      developer.Timeline.instantSync('third');
  }
}
'''),
        {
          '': ['plain', 'in a case of one'],
          '(A.x, B.y)': ['first'],
          '(A.z, B.y)': ['second half', 'third'],
        },
      );
    });

    test('reads nothing that is not a timeline label', () {
      expect(
        timelineLabels('''
// Timeline.instantSync('in a comment');
const note = "Timeline.instantSync('in a string')";
void f() {
  other.instantSync('not the timeline');
  Timeline.finishSync();
}
'''),
        isEmpty,
      );
    });
  });

  group('repository scan', () {
    test('every Timeline call in lib/ passes one literal label and no '
        'arguments', () {
      final offenders = <String>[
        for (final file in _libSources())
          for (final v in timelineViolations(file.readAsStringSync()))
            '${file.path}:$v',
      ];
      expect(
        offenders,
        isEmpty,
        reason:
            'A timeline label is a fixed literal and an event carries no '
            'arguments: a trace must hold nothing about the user (Security '
            'Rule 15).\nOffenders:\n  ${offenders.join('\n  ')}',
      );
    });

    test('the scan reaches the calls it is there for', () {
      // A vacuous pass would look the same as a clean one.
      expect(
        'Timeline.instantSync('.allMatches(helper.readAsStringSync()).length,
        StartupStage.values.length +
            SessionOpenPhaseFfi.values.length *
                OpenDurationBucketFfi.values.length,
      );
    });
  });

  group('the labels are a closed set', () {
    test('only the start-up helper marks the timeline', () {
      expect(
        [
          for (final file in _libSources())
            if (timelineLabels(file.readAsStringSync()).isNotEmpty) file.path,
        ],
        [helper.path],
      );
    });

    test('a start-up stage is one of seven fixed labels', () {
      expect(timelineLabels(helper.readAsStringSync())[''], [
        'haven.startup.main',
        'haven.startup.bridge',
        'haven.startup.reset',
        'haven.startup.firstFrame',
        'haven.startup.circles',
        'haven.startup.ownFix',
        'haven.startup.session',
      ]);
    });

    test('a stage of the session open is marked by one label, made of the '
        'stage and its bucket and nothing else', () {
      final labels = {...timelineLabels(helper.readAsStringSync())}..remove('');
      expect(labels, {
        for (final phase in SessionOpenPhaseFfi.values)
          for (final bucket in OpenDurationBucketFfi.values)
            '(SessionOpenPhaseFfi.${phase.name}, '
                'OpenDurationBucketFfi.${bucket.name})': [
              'haven.startup.open.${phase.name}.${bucket.name}',
            ],
      });
    });

    test('the helper calls the timeline and nothing that could carry a '
        'bucket elsewhere', () {
      final source = helper.readAsStringSync();
      expect(_calls(source).calls.keys.toSet(), {
        'Timeline.instantSync',
        '_marked.add',
        'read',
        '_markOpenStage',
      });
      // The bridge for the two enums; no call above is one of its own.
      expect(
        [
          for (final directive in parseString(
            content: source,
          ).unit.directives.whereType<ImportDirective>())
            directive.uri.stringValue,
        ],
        ['dart:developer', 'package:haven/src/rust/api.dart'],
      );
    });

    test('the buckets are read at one site and named nowhere but the '
        'helper', () {
      const names = {
        'sessionOpenTimings',
        'SessionOpenTimingFfi',
        'SessionOpenPhaseFfi',
        'OpenDurationBucketFfi',
      };
      final found = <String, Set<String>>{};
      for (final file in _libSources()) {
        for (final name in _mentions(file.readAsStringSync(), names).keys) {
          found.putIfAbsent(name, () => {}).add(file.path);
        }
      }
      expect(found, {
        'sessionOpenTimings': {circleService},
        'SessionOpenTimingFfi': {helper.path},
        'SessionOpenPhaseFfi': {helper.path},
        'OpenDurationBucketFfi': {helper.path},
      });
      expect(_mentions(File(circleService).readAsStringSync(), names), {
        'sessionOpenTimings': 1,
      });
    });

    test('the session open is marked, then its stages, before any caller '
        'is told it is open', () {
      final source = File(circleService).readAsStringSync();
      final (:marks, :calls, markedWithin: _) = _calls(source);
      final order = [
        marks['sessionOpened']!.single,
        calls['markSessionOpenTimings']!.single,
        calls['completer.complete']!.single,
      ];
      expect(order, orderedEquals([...order]..sort()));
      expect(
        source.substring(order[1], order[2]).trimRight(),
        'markSessionOpenTimings(manager.sessionOpenTimings);',
        reason: "the timings are the opened manager's own",
      );
      expect(
        [
          for (final file in _libSources())
            if (_calls(
              file.readAsStringSync(),
            ).calls.containsKey('markSessionOpenTimings'))
              file.path,
        ],
        [circleService],
      );
    });
  });

  group('start-up stages', () {
    const main = 'lib/main.dart';
    // Where each stage is marked. A stage that moves is re-pinned here.
    const sites = {
      'mainEntered': main,
      'bridgeInitialised': main,
      'resetDecided': main,
      'firstFrame': main,
      'circlesResolved': 'lib/src/providers/circles_provider.dart',
      'ownFixDrawn': 'lib/src/pages/map/map_page.dart',
      'sessionOpened': circleService,
    };

    test('each is marked from exactly one site', () {
      expect(sites.keys.toSet(), {for (final s in StartupStage.values) s.name});
      final found = <String, List<String>>{};
      for (final file in _libSources()) {
        _calls(file.readAsStringSync()).marks.forEach((stage, offsets) {
          for (final _ in offsets) {
            found.putIfAbsent(stage, () => []).add(file.path);
          }
        });
      }
      expect(found, {
        for (final MapEntry(:key, :value) in sites.entries) key: [value],
      });
    });

    test('main() marks its stages where they happen', () {
      final (:marks, :calls, :markedWithin) = _calls(
        File(main).readAsStringSync(),
      );
      final order = [
        marks['mainEntered']!.single,
        calls['RustLib.init']!.single,
        marks['bridgeInitialised']!.single,
        calls['decideStorageResetNotice']!.single,
        marks['resetDecided']!.single,
        marks['firstFrame']!.single,
        calls['runApp']!.first,
      ];
      expect(
        order,
        orderedEquals([...order]..sort()),
        reason: 'a stage marked out of order measures something else',
      );
      // In a frame callback: inline, it would mark the moment main() reached
      // that line. The others are statements of main() itself.
      expect(markedWithin, {
        'mainEntered': null,
        'bridgeInitialised': null,
        'resetDecided': null,
        'firstFrame': 'addPostFrameCallback',
      });
    });
  });
}
