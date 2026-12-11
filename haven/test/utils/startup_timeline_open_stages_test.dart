/// Tests for [markSessionOpenTimings] on a read that answers: every stage and
/// bucket can be marked, and only the isolate's first open is read.
///
/// In a file of its own because what has been marked is the isolate's. What
/// each mark carries is held by `test/lints/startup_timeline_labels_test.dart`.
library;

import 'package:flutter_test/flutter_test.dart';
import 'package:haven/src/rust/api.dart';
import 'package:haven/src/utils/startup_timeline.dart';

void main() {
  test('every stage and bucket of the first open is marked, and a later open '
      'is not read', () {
    var reads = 0;
    List<SessionOpenTimingFfi> everyPair() {
      reads++;
      return [
        for (final phase in SessionOpenPhaseFfi.values)
          for (final bucket in OpenDurationBucketFfi.values)
            SessionOpenTimingFfi(phase: phase, bucket: bucket),
      ];
    }

    expect(markSessionOpenTimings(everyPair), isTrue);
    expect(reads, 1);

    expect(markSessionOpenTimings(everyPair), isFalse);
    expect(reads, 1);
  });
}
