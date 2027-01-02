// Source lint: an integration test reads an event back from a relay after the
// publish it awaits, never through a wait opened before it.
//
// strfry serves a stored event to any later REQ, but can lose the push to one
// already open (see `TestRelay.firstWhere`). A wait kept in a variable while
// the test publishes rests on that push, and has failed a lane whose event was
// acknowledged by, and stored on, both relays (CI run 50720387300).
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';

/// Waits opened before the event on purpose, by file, with how many. Each still
/// rests on strfry's push.
const _openedFirst = <String, int>{
  // The publish is started by a provider and has no answer to await.
  'integration_test/relay_customization_trigger_test.dart': 1,
  // Two wait for what the app sends when its UI is driven, two for the first
  // event after an instant in a circle the app keeps publishing to.
  'integration_test/e2e/e2e_combined.dart': 4,
};

/// A relay wait (`filter:` tells it from `Iterable.firstWhere`) stored
/// un-awaited.
final _storedWait = RegExp(r'=\s*[\w.]+\.firstWhere\(\s*filter:');

void main() {
  test('the detector tells a stored wait from an awaited one', () {
    expect(
      _storedWait.hasMatch('final f = r2.firstWhere(\n  filter: x);'),
      isTrue,
    );
    expect(
      _storedWait.hasMatch('final e = await r2.firstWhere(\n  filter: x);'),
      isFalse,
    );
    expect(_storedWait.hasMatch('final m = all.firstWhere((e) => e)'), isFalse);
  });

  test('no relay wait is opened before the publish the test awaits', () {
    final found = <String, int>{};
    for (final file
        in Directory('integration_test')
            .listSync(recursive: true)
            .whereType<File>()
            .where((f) => f.path.endsWith('.dart'))) {
      final waits = _storedWait.allMatches(file.readAsStringSync()).length;
      if (waits > 0) found[file.path] = waits;
    }
    expect(
      found,
      _openedFirst,
      reason: 'await TestRelay.firstWhere after the publish instead',
    );
  });
}
