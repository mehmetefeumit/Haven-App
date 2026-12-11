/// Tests for [markStartup] and [markSessionOpenTimings]: each launch stage is
/// marked once per isolate, and only the first session open is read.
///
/// What the timeline may carry is held by
/// `test/lints/startup_timeline_labels_test.dart`; an open whose every stage
/// is marked is in `startup_timeline_open_stages_test.dart`, which needs an
/// isolate of its own.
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

  test('a failed read of the open timings does not fail the open, and no '
      'later open is read in its place', () {
    expect(
      markSessionOpenTimings(() => throw StateError('the read failed')),
      isTrue,
    );

    var reads = 0;
    expect(
      markSessionOpenTimings(() {
        reads++;
        return const [];
      }),
      isFalse,
    );
    expect(reads, 0);
  });
}
