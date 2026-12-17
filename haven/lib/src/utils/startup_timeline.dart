/// The stages of a launch, marked on the `dart:developer` timeline so a
/// profile-mode trace shows where the time before the map goes
/// (`docs/LAUNCH_RESPONSIVENESS_PROPOSAL.md`, W0).
///
/// A timeline event is not a log line: where the VM records one, it stays in
/// the VM's in-process timeline buffer and leaves the process only when
/// someone takes a trace. Every label is a string literal and no event carries
/// arguments, so a trace taken from any build holds nothing about the user
/// (Security Rule 15): `test/lints/startup_timeline_labels_test.dart` holds
/// every `Timeline` call in `lib/` to that.
library;

import 'dart:developer' show Timeline;

import 'package:haven/src/rust/api.dart'
    show OpenDurationBucketFfi, SessionOpenPhaseFfi, SessionOpenTimingFfi;

/// A point in a launch the timeline marks.
enum StartupStage {
  /// `main()` has started the binding and installed its log silencer and
  /// error handlers: the first point in it where anything else may run.
  mainEntered,

  /// The Rust bridge is initialised.
  bridgeInitialised,

  /// The storage reset has answered whether its notice is owed.
  resetDecided,

  /// The first frame was drawn.
  firstFrame,

  /// The circle list was read for the first time.
  circlesResolved,

  /// The first fresh own fix was handed to the map.
  ownFixDrawn,

  /// The MLS session is open.
  sessionOpened,
}

final Set<StartupStage> _marked = {};

/// Marks [stage] on the timeline the first time this isolate reaches it, and
/// returns whether this was that time.
bool markStartup(StartupStage stage) {
  if (!_marked.add(stage)) return false;
  switch (stage) {
    case StartupStage.mainEntered:
      Timeline.instantSync('haven.startup.main');
    case StartupStage.bridgeInitialised:
      Timeline.instantSync('haven.startup.bridge');
    case StartupStage.resetDecided:
      Timeline.instantSync('haven.startup.reset');
    case StartupStage.firstFrame:
      Timeline.instantSync('haven.startup.firstFrame');
    case StartupStage.circlesResolved:
      Timeline.instantSync('haven.startup.circles');
    case StartupStage.ownFixDrawn:
      Timeline.instantSync('haven.startup.ownFix');
    case StartupStage.sessionOpened:
      Timeline.instantSync('haven.startup.session');
  }
  return true;
}

bool _openMarked = false;

/// Marks the bucket each stage of this isolate's first MLS session open fell
/// in, as [read] gives them, and returns whether this was that open.
///
/// A later open is not the launch's, so [read] is not called for it. A read
/// that throws leaves the stages off the trace: it must not fail the open.
bool markSessionOpenTimings(List<SessionOpenTimingFfi> Function() read) {
  if (_openMarked) return false;
  _openMarked = true;
  try {
    for (final timing in read()) {
      _markOpenStage(timing.phase, timing.bucket);
    }
  } on Object catch (_) {
    // Nothing to mark.
  }
  return true;
}

// One literal per stage and bucket, never a label put together from the two:
// the scan that holds every label to a literal could not read that.
void _markOpenStage(SessionOpenPhaseFfi phase, OpenDurationBucketFfi bucket) {
  switch ((phase, bucket)) {
    case (SessionOpenPhaseFfi.total, OpenDurationBucketFfi.under10Ms):
      Timeline.instantSync('haven.startup.open.total.under10Ms');
    case (SessionOpenPhaseFfi.total, OpenDurationBucketFfi.under30Ms):
      Timeline.instantSync('haven.startup.open.total.under30Ms');
    case (SessionOpenPhaseFfi.total, OpenDurationBucketFfi.under100Ms):
      Timeline.instantSync('haven.startup.open.total.under100Ms');
    case (SessionOpenPhaseFfi.total, OpenDurationBucketFfi.under300Ms):
      Timeline.instantSync('haven.startup.open.total.under300Ms');
    case (SessionOpenPhaseFfi.total, OpenDurationBucketFfi.under1S):
      Timeline.instantSync('haven.startup.open.total.under1S');
    case (SessionOpenPhaseFfi.total, OpenDurationBucketFfi.under3S):
      Timeline.instantSync('haven.startup.open.total.under3S');
    case (SessionOpenPhaseFfi.total, OpenDurationBucketFfi.atLeast3S):
      Timeline.instantSync('haven.startup.open.total.atLeast3S');
    case (SessionOpenPhaseFfi.storageOpen, OpenDurationBucketFfi.under10Ms):
      Timeline.instantSync('haven.startup.open.storageOpen.under10Ms');
    case (SessionOpenPhaseFfi.storageOpen, OpenDurationBucketFfi.under30Ms):
      Timeline.instantSync('haven.startup.open.storageOpen.under30Ms');
    case (SessionOpenPhaseFfi.storageOpen, OpenDurationBucketFfi.under100Ms):
      Timeline.instantSync('haven.startup.open.storageOpen.under100Ms');
    case (SessionOpenPhaseFfi.storageOpen, OpenDurationBucketFfi.under300Ms):
      Timeline.instantSync('haven.startup.open.storageOpen.under300Ms');
    case (SessionOpenPhaseFfi.storageOpen, OpenDurationBucketFfi.under1S):
      Timeline.instantSync('haven.startup.open.storageOpen.under1S');
    case (SessionOpenPhaseFfi.storageOpen, OpenDurationBucketFfi.under3S):
      Timeline.instantSync('haven.startup.open.storageOpen.under3S');
    case (SessionOpenPhaseFfi.storageOpen, OpenDurationBucketFfi.atLeast3S):
      Timeline.instantSync('haven.startup.open.storageOpen.atLeast3S');
    case (SessionOpenPhaseFfi.engineBuild, OpenDurationBucketFfi.under10Ms):
      Timeline.instantSync('haven.startup.open.engineBuild.under10Ms');
    case (SessionOpenPhaseFfi.engineBuild, OpenDurationBucketFfi.under30Ms):
      Timeline.instantSync('haven.startup.open.engineBuild.under30Ms');
    case (SessionOpenPhaseFfi.engineBuild, OpenDurationBucketFfi.under100Ms):
      Timeline.instantSync('haven.startup.open.engineBuild.under100Ms');
    case (SessionOpenPhaseFfi.engineBuild, OpenDurationBucketFfi.under300Ms):
      Timeline.instantSync('haven.startup.open.engineBuild.under300Ms');
    case (SessionOpenPhaseFfi.engineBuild, OpenDurationBucketFfi.under1S):
      Timeline.instantSync('haven.startup.open.engineBuild.under1S');
    case (SessionOpenPhaseFfi.engineBuild, OpenDurationBucketFfi.under3S):
      Timeline.instantSync('haven.startup.open.engineBuild.under3S');
    case (SessionOpenPhaseFfi.engineBuild, OpenDurationBucketFfi.atLeast3S):
      Timeline.instantSync('haven.startup.open.engineBuild.atLeast3S');
    case (SessionOpenPhaseFfi.groupHydration, OpenDurationBucketFfi.under10Ms):
      Timeline.instantSync('haven.startup.open.groupHydration.under10Ms');
    case (SessionOpenPhaseFfi.groupHydration, OpenDurationBucketFfi.under30Ms):
      Timeline.instantSync('haven.startup.open.groupHydration.under30Ms');
    case (SessionOpenPhaseFfi.groupHydration, OpenDurationBucketFfi.under100Ms):
      Timeline.instantSync('haven.startup.open.groupHydration.under100Ms');
    case (SessionOpenPhaseFfi.groupHydration, OpenDurationBucketFfi.under300Ms):
      Timeline.instantSync('haven.startup.open.groupHydration.under300Ms');
    case (SessionOpenPhaseFfi.groupHydration, OpenDurationBucketFfi.under1S):
      Timeline.instantSync('haven.startup.open.groupHydration.under1S');
    case (SessionOpenPhaseFfi.groupHydration, OpenDurationBucketFfi.under3S):
      Timeline.instantSync('haven.startup.open.groupHydration.under3S');
    case (SessionOpenPhaseFfi.groupHydration, OpenDurationBucketFfi.atLeast3S):
      Timeline.instantSync('haven.startup.open.groupHydration.atLeast3S');
  }
}
