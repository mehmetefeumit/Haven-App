// Static guard for the circle names shown at launch (W3.3): they are names
// on one widget, and can become nothing else.
//
// While the circle list is still opening, the circle selector shows the
// circles' names, read from the encrypted circle store ahead of the session.
// Three things make that safe, and none of them is a behaviour a widget test
// can see break:
//
//  1. What is read is no circle. `CircleNamesKnown` holds names and an index:
//     no id, no roster, no health. A field added to it is how a name would
//     start to identify a circle to some other call.
//  2. It reaches one reader. The publish scheduler, the stored-position read,
//     the member directory, the circle list and the selection never mention
//     the names, their provider or the store read behind them — so nothing
//     can be published to, or read for, a name. A new mention anywhere is a
//     visible edit here, with "what can this do with a name?" answered in
//     review; a floor would let one land silently.
//  3. It is asked for only by that provider, which only a mounted widget
//     reads — after `main()` has retried a logout wipe that failed and run
//     the storage reset. Before the retry, the store on disk may be the
//     previous identity's.
//
// The detectors are unit-tested against known-bad and known-good snippets so
// they cannot rot into a vacuous pass.
@TestOn('vm')
library;

import 'dart:io';

import 'package:analyzer/dart/analysis/utilities.dart';
import 'package:analyzer/dart/ast/ast.dart';
import 'package:analyzer/dart/ast/token.dart';
import 'package:flutter_test/flutter_test.dart';

/// The provider, alone: who can read the names.
const _provider = 'circleNamesPreviewProvider';

/// The store read: the service method and the bridge function share the name.
const _read = 'circleNamesPreview';

/// Every name by which code can hold, ask for or pass on the names.
const Set<String> _watched = {
  _provider,
  _read,
  'CircleNamesPreviewNotifier',
  'CircleNamesPreview',
  'CircleNamesKnown',
  'CircleNamesUnknown',
  'CircleNamesPreviewFfi',
  // The generated API object's entry behind the bridge function.
  'crateApiCircleNamesPreview',
};

/// One mention in code: the top-level declaration it sits in, and the name.
typedef Mention = ({String within, String name});

/// The top-level declaration that holds [offset], by name.
String _declarationAt(CompilationUnit unit, int offset) {
  for (final member in unit.declarations) {
    if (offset < member.offset || offset >= member.end) continue;
    return switch (member) {
      ClassDeclaration() => member.namePart.typeName.lexeme,
      MixinDeclaration() => member.name.lexeme,
      EnumDeclaration() => member.namePart.typeName.lexeme,
      ExtensionDeclaration() => member.name?.lexeme ?? '<extension>',
      FunctionDeclaration() => member.name.lexeme,
      TypeAlias() => member.name.lexeme,
      TopLevelVariableDeclaration() =>
        member.variables.variables.first.name.lexeme,
      _ => '<declaration>',
    };
  }
  return '<directive>';
}

/// Every mention of a [names] member in [source]'s code. Comments and string
/// contents are not code: a token scan never sees them.
List<Mention> mentionsIn(String source, {Set<String> names = _watched}) {
  final unit = parseString(content: source, throwIfDiagnostics: false).unit;
  final mentions = <Mention>[];
  for (
    Token? token = unit.beginToken;
    token != null && !token.isEof;
    token = token.next
  ) {
    if (token.isIdentifier && names.contains(token.lexeme)) {
      mentions.add((
        within: _declarationAt(unit, token.offset),
        name: token.lexeme,
      ));
    }
  }
  return mentions;
}

/// Whether [source] constructs a `Circle`: `Circle(` or `Circle.named(`.
bool buildsACircle(String source) {
  final unit = parseString(content: source, throwIfDiagnostics: false).unit;
  for (
    Token? token = unit.beginToken;
    token != null && !token.isEof;
    token = token.next
  ) {
    if (!token.isIdentifier || token.lexeme != 'Circle') continue;
    final next = token.next;
    if (next == null) continue;
    if (next.type == TokenType.OPEN_PAREN) return true;
    if (next.type == TokenType.PERIOD &&
        next.next?.next?.type == TokenType.OPEN_PAREN) {
      return true;
    }
  }
  return false;
}

/// The instance fields of class [name] in [source], as `type name`.
List<String> fieldsOf(String source, String name) {
  final unit = parseString(content: source, throwIfDiagnostics: false).unit;
  final type = unit.declarations.whereType<ClassDeclaration>().singleWhere(
    (c) => c.namePart.typeName.lexeme == name,
  );
  final fields = <String>[];
  for (final member in type.body.childEntities.whereType<FieldDeclaration>()) {
    final kind = '${member.isStatic ? 'static ' : ''}${member.fields.type}';
    for (final variable in member.fields.variables) {
      fields.add('$kind ${variable.name.lexeme}');
    }
  }
  return fields;
}

/// The offsets at which [source] calls a function or method named [name].
List<int> callsOf(String source, String name) {
  final unit = parseString(content: source, throwIfDiagnostics: false).unit;
  return [
    for (
      Token? token = unit.beginToken;
      token != null && !token.isEof;
      token = token.next
    )
      if (token.isIdentifier &&
          token.lexeme == name &&
          token.next?.type == TokenType.OPEN_PAREN)
        token.offset,
  ];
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

const _service = 'lib/src/services/circle_service.dart';
const _nostrService = 'lib/src/services/nostr_circle_service.dart';
const _providers = 'lib/src/providers/circles_provider.dart';
const _scope = 'lib/src/providers/identity_scope.dart';
const _selector = 'lib/src/widgets/circles/circle_selector.dart';

void main() {
  group('the detectors', () {
    test('a mention is found with the declaration it sits in', () {
      expect(
        mentionsIn('''
import 'x.dart' show CircleNamesKnown;
final scheduler = Provider((ref) => ref.read(circleNamesPreviewProvider));
class Directory {
  CircleNamesPreview? names;
  Future<void> load(CircleService s) async => names = await s.circleNamesPreview();
}
void f(Object o) { if (o is CircleNamesKnown) g(o.names); }
'''),
        [
          (within: '<directive>', name: 'CircleNamesKnown'),
          (within: 'scheduler', name: 'circleNamesPreviewProvider'),
          (within: 'Directory', name: 'CircleNamesPreview'),
          (within: 'Directory', name: 'circleNamesPreview'),
          (within: 'f', name: 'CircleNamesKnown'),
        ],
      );
    });

    test('a tear-off, a prefixed call and a type argument are mentions', () {
      expect(
        mentionsIn('''
final read = api.circleNamesPreview;
final a = frb.circleNamesPreview(dataDir: d);
final List<CircleNamesKnown> kept = [];
''').map((m) => m.name),
        ['circleNamesPreview', 'circleNamesPreview', 'CircleNamesKnown'],
      );
    });

    test("the generated bridge's own entry is a mention", () {
      // The store read reached past the bridge function, straight on the
      // generated API object.
      expect(
        mentionsIn('''
final a = RustLib.instance.api.crateApiCircleNamesPreview(dataDir: d);
final read = RustLib.instance.api.crateApiCircleNamesPreview;
''').map((m) => m.name),
        ['crateApiCircleNamesPreview', 'crateApiCircleNamesPreview'],
      );
    });

    test('a comment, a string and a longer name are not mentions', () {
      expect(
        mentionsIn('''
// circleNamesPreviewProvider must not be read here.
/// See [CircleNamesKnown].
const note = 'circleNamesPreview(CircleNamesUnknown)';
final circleNamesPreviewProviderish = 1;
'''),
        isEmpty,
      );
    });

    test('a constructed Circle is seen, a mentioned one is not', () {
      expect(buildsACircle('final c = Circle(mlsGroupId: id);'), isTrue);
      expect(buildsACircle('final c = const Circle(mlsGroupId: id);'), isTrue);
      expect(buildsACircle('final c = Circle.fromFfi(ffi);'), isTrue);
      expect(
        buildsACircle('''
// Circle(mlsGroupId: id)
final List<Circle> circles = [];
Circle? pick(Circle a) => a;
final n = CircleNamesKnown(names);
final avatar = _CircleAvatar(name: name);
'''),
        isFalse,
      );
    });

    test('fields are read with their types, statics marked', () {
      const source = '''
class K {
  K(this.names);
  final List<String> names;
  final int? selected;
  static const double diameter = 32;
  String? get selectedName => null;
}
''';
      expect(fieldsOf(source, 'K'), [
        'List<String> names',
        'int? selected',
        'static double diameter',
      ]);
    });

    test('a call is found, a mention that is not a call is not', () {
      const source = '''
void main() {
  runApp(a);
  final f = runApp;
  // runApp(b)
}
''';
      expect(callsOf(source, 'runApp'), hasLength(1));
    });
  });

  group('what is read is no circle', () {
    late String service;
    setUpAll(() => service = File(_service).readAsStringSync());

    test('the names carry names and an index, and nothing else', () {
      expect(fieldsOf(service, 'CircleNamesKnown'), [
        'List<String> names',
        'int? selected',
      ]);
      expect(fieldsOf(service, 'CircleNamesUnknown'), isEmpty);
      expect(fieldsOf(service, 'CircleNamesPreview'), isEmpty);
    });

    test('no Circle is built where the names are held or shown', () {
      // A `Circle` built from a name would be selectable and publishable.
      for (final path in [_providers, _selector]) {
        expect(
          buildsACircle(File(path).readAsStringSync()),
          isFalse,
          reason: '$path constructs a Circle',
        );
      }
    });
  });

  group('who can reach the names', () {
    late Map<String, List<Mention>> found;

    setUpAll(() {
      found = {
        for (final file in _libSources())
          if (mentionsIn(file.readAsStringSync()) case final mentions
              when mentions.isNotEmpty)
            file.path: mentions,
      };
    });

    Set<String> sites(bool Function(Mention) test) => {
      for (final MapEntry(key: path, value: mentions) in found.entries)
        for (final mention in mentions.where(test)) '$path#${mention.within}',
    };

    test('every mention of them, by file and declaration', () {
      expect(sites((_) => true), {
        // The types and the interface's one read.
        '$_service#CircleService',
        '$_service#CircleNamesPreview',
        '$_service#CircleNamesUnknown',
        '$_service#CircleNamesKnown',
        // The read itself, behind the wipe latch.
        '$_nostrService#NostrCircleService',
        // The provider and its notifier.
        '$_providers#$_provider',
        '$_providers#CircleNamesPreviewNotifier',
        // Scrubbed with the circle list.
        '$_scope#identityScopedProviders',
        // The one reader, and the widgets it hands the names down to.
        '$_selector#CircleSelector',
        '$_selector#_DropdownBody',
        '$_selector#_ExpandedPanel',
        '$_selector#_TriggerRow',
      });
    });

    test('the provider is read by the circle selector alone', () {
      expect(sites((m) => m.name == _provider), {
        '$_providers#$_provider',
        '$_scope#identityScopedProviders',
        '$_selector#CircleSelector',
      });
    });

    test('the store is asked by the provider alone', () {
      expect(sites((m) => m.name == _read), {
        '$_service#CircleService',
        '$_nostrService#NostrCircleService',
        '$_providers#CircleNamesPreviewNotifier',
      });
    });

    test('the scan reads the files it is there for', () {
      // A vacuous pass would look the same as a clean one.
      expect(_libSources().length, greaterThan(100));
      expect(found[_selector], isNotEmpty);
    });
  });

  group('when the store can be asked', () {
    test('main() retries a failed logout wipe, then runs the storage reset, '
        'before any widget — and so any read of the names — exists', () {
      final main = File('lib/main.dart').readAsStringSync();

      final order = [
        callsOf(main, 'retryWipeIfPending').single,
        callsOf(main, 'decideStorageResetNotice').single,
        callsOf(main, 'runApp').first,
      ];
      expect(order, orderedEquals([...order]..sort()));
      expect(mentionsIn(main), isEmpty);
    });
  });
}
