/// Tests for [markStartup]: each launch stage is marked once per isolate.
///
/// What the timeline may carry is held by
/// `test/lints/startup_timeline_labels_test.dart`.
library;

import 'package:flutter_test/flutter_test.dart';
import 'package:haven/src/utils/startup_timeline.dart';

void main() {
  test('a stage is marked the first time it is reached, and never again', () {
    // One test for every stage: what has been marked is the isolate's, so a
    // second test could not start from nothing.
    for (final stage in StartupStage.values) {
      expect(markStartup(stage), isTrue, reason: '$stage, first reached');
    }
    for (final stage in StartupStage.values) {
      expect(markStartup(stage), isFalse, reason: '$stage, reached again');
    }
  });
}
