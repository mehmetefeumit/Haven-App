// The diagnostic report's promise "Haven never sends it anywhere", held in
// the source: the page and its assembler — the only files that exist for the
// feature — import no I/O, network, share, launcher or file API and no FFI,
// read only the providers listed here, and call only typed reads on the
// services and readers they hold. What the page does on screen is
// `diagnostic_report_page_test.dart` (every platform message, on every
// channel, across open, build and copy).
//
// A new import, provider or service call fails this file: whoever adds one
// decides here, in review, that it sends nothing.
@TestOn('vm')
library;

import 'dart:io';

import 'package:analyzer/dart/analysis/utilities.dart';
import 'package:analyzer/dart/ast/ast.dart';
import 'package:analyzer/dart/ast/visitor.dart';
import 'package:flutter_test/flutter_test.dart';

const _page = 'lib/src/pages/settings/diagnostic_report_page.dart';
const _provider = 'lib/src/providers/diagnostic_report_provider.dart';

/// URI prefixes that could carry the report off the device or into a file.
const _forbidden = [
  'dart:io',
  'dart:ffi',
  'dart:html',
  'dart:isolate',
  'package:http/',
  'package:dio/',
  'package:web_socket',
  'package:share_plus/',
  'package:url_launcher/',
  'package:path_provider/',
  'package:file_picker/',
  'package:image_picker/',
  'package:shared_preferences/',
  'package:haven/src/rust/',
];

class _Facts extends RecursiveAstVisitor<void> {
  /// Each import as `<uri>` plus ` show <names>` when it has one.
  final List<String> imports = [];

  /// Every provider (`…Provider`) the file names, its own declarations and
  /// the Riverpod provider classes left out.
  final Set<String> providers = {};

  /// Locals bound to `ref.read(<service or reader provider>)`, by name.
  final Map<String, String> services = {};

  /// `<local>.<method>` for every method called on such a local.
  final Set<String> serviceCalls = {};

  static const _riverpodTypes = {
    'Provider',
    'FutureProvider',
    'AutoDisposeFutureProvider',
  };

  @override
  void visitImportDirective(ImportDirective node) {
    final shows = node.combinators.whereType<ShowCombinator>().expand(
      (c) => c.shownNames.map((n) => n.name),
    );
    final show = shows.isEmpty ? '' : ' show ${shows.join(', ')}';
    imports.add('${node.uri.stringValue}$show');
    super.visitImportDirective(node);
  }

  @override
  void visitSimpleIdentifier(SimpleIdentifier node) {
    if (node.name.endsWith('Provider') && !_riverpodTypes.contains(node.name)) {
      providers.add(node.name);
    }
    super.visitSimpleIdentifier(node);
  }

  @override
  void visitNamedType(NamedType node) {
    final name = node.name.lexeme;
    if (name.endsWith('Provider') && !_riverpodTypes.contains(name)) {
      providers.add(name);
    }
    super.visitNamedType(node);
  }

  @override
  void visitVariableDeclaration(VariableDeclaration node) {
    final init = node.initializer;
    if (init is MethodInvocation &&
        init.methodName.name == 'read' &&
        init.argumentList.arguments.length == 1) {
      final arg = init.argumentList.arguments.single.toSource();
      if (arg.endsWith('ServiceProvider') || arg.endsWith('ReaderProvider')) {
        services[node.name.lexeme] = arg;
      }
    }
    super.visitVariableDeclaration(node);
  }

  @override
  void visitMethodInvocation(MethodInvocation node) {
    final target = node.target;
    if (target is SimpleIdentifier && services.containsKey(target.name)) {
      serviceCalls.add('${target.name}.${node.methodName.name}');
    }
    super.visitMethodInvocation(node);
  }
}

_Facts _factsOf(String path) {
  final facts = _Facts();
  parseString(
    content: File(path).readAsStringSync(),
    throwIfDiagnostics: false,
  ).unit.accept(facts);
  return facts;
}

void main() {
  for (final path in [_page, _provider]) {
    test('$path imports nothing that could send, save or share', () {
      for (final uri in _factsOf(path).imports) {
        expect(
          _forbidden.where(uri.startsWith),
          isEmpty,
          reason: '$path imports $uri',
        );
      }
    });
  }

  test('the page imports only what draws it and copies the text', () {
    expect(
      _closedDiff(_factsOf(_page).imports, {
        'package:flutter/material.dart',
        'package:flutter/services.dart',
        'package:flutter_riverpod/flutter_riverpod.dart',
        'package:haven/l10n/app_localizations.dart',
        'package:haven/src/providers/diagnostic_report_provider.dart',
        'package:haven/src/test_keys.dart',
        'package:haven/src/theme/theme.dart',
        'package:lucide_icons_flutter/lucide_icons.dart',
      }),
      isEmpty,
      reason: _changed('imports', _page),
    );
  });

  test('the page reads the report and nothing else', () {
    final facts = _factsOf(_page);
    expect(
      _closedDiff(facts.providers, {'diagnosticReportProvider'}),
      isEmpty,
      reason: _changed('providers', _page),
    );
    expect(
      _closedDiff(_bindings(facts), {}),
      isEmpty,
      reason: _changed('held services', _page),
    );
  });

  test('the assembler imports state and types, and from the relay service '
      'only its read outcome', () {
    expect(
      _closedDiff(_factsOf(_provider).imports, {
        'package:flutter/foundation.dart',
        'package:flutter_riverpod/flutter_riverpod.dart',
        'package:haven/src/constants/app_version.dart',
        'package:haven/src/models/own_relay_board.dart',
        'package:haven/src/providers/background_location_provider.dart',
        'package:haven/src/providers/clock_skew_provider.dart',
        'package:haven/src/providers/live_sync_provider.dart',
        'package:haven/src/providers/location_access_provider.dart',
        'package:haven/src/providers/location_disclosure_provider.dart',
        'package:haven/src/providers/location_provider.dart',
        'package:haven/src/providers/own_reachability_provider.dart',
        'package:haven/src/providers/relay_preferences_provider.dart',
        'package:haven/src/providers/relay_status_provider.dart',
        'package:haven/src/providers/service_providers.dart',
        'package:haven/src/services/android_background_location.dart',
        'package:haven/src/services/circle_service.dart',
        'package:haven/src/services/clock_skew_detector.dart',
        'package:haven/src/services/ios_background_session_service.dart',
        'package:haven/src/services/ios_location_auth_service.dart',
        'package:haven/src/services/relay_service.dart show InboxRead',
        'package:haven/src/utils/log_alias.dart show magnitudeBucket',
      }),
      isEmpty,
      reason: _changed('imports', _provider),
    );
  });

  test('the assembler reads only state providers, and no publishing, relay '
      'or sync service', () {
    expect(
      _closedDiff(_factsOf(_provider).providers, {
        'androidSystemRestrictionsReadProvider',
        'backgroundDisclosureCurrentProvider',
        'backgroundLocationStatusProvider',
        'backgroundSharingLoadedProvider',
        'backgroundSharingProvider',
        'batteryOptimizationDeniedProvider',
        'circleHealthServiceProvider',
        'circleServiceProvider',
        'clockSkewProvider',
        'diagnosticReportClockProvider',
        'inboxRelaysProvider',
        'iosBackgroundLaunchReaderProvider',
        'iosLocationPermissionProvider',
        'isIOSProvider',
        'keyPackageRelaysProvider',
        'locationAccessProvider',
        'ownReachabilityProvider',
        'platformIsAndroidProvider',
        'relayStatusProvider',
        'syncStatusProvider',
      }),
      isEmpty,
      reason: _changed('providers', _provider),
    );
  });

  test('on the services and reader it holds, the assembler calls only '
      'reads', () {
    final facts = _factsOf(_provider);
    expect(
      _closedDiff(_bindings(facts), {
        'circleService = ref.read(circleServiceProvider)',
        'health = ref.read(circleHealthServiceProvider)',
        'reader = ref.read(iosBackgroundLaunchReaderProvider)',
      }),
      isEmpty,
      reason: _changed('held services', _provider),
    );
    expect(
      _closedDiff(facts.serviceCalls, {
        'circleService.getVisibleCircles',
        'circleService.circleRecovery',
        'health.read',
        'reader.devicePolicy',
        'reader.backgroundStarts',
      }),
      isEmpty,
      reason: _changed('service calls', _provider),
    );
  });
}

/// Each service local as `<local> = ref.read(<provider>)`.
Iterable<String> _bindings(_Facts facts) =>
    facts.services.entries.map((e) => '${e.key} = ref.read(${e.value})');

/// What [found] adds to (`+`) and drops from (`-`) the closed [allowed] list,
/// the review lever this file exists for.
List<String> _closedDiff(Iterable<String> found, Set<String> allowed) {
  final actual = found.toSet();
  return [
    for (final added in actual.difference(allowed)) '+ $added',
    for (final removed in allowed.difference(actual)) '- $removed',
  ];
}

String _changed(String what, String path) =>
    'the $what of $path changed. Decide here, in review, that the change '
    'cannot send the diagnostic report anywhere (no I/O, network, share, '
    'file or FFI path, and no publishing, relay or sync service), then '
    'update the list in test/lints/diagnostic_report_sends_nothing_test.dart';
