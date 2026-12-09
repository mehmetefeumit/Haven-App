/// The stages of a launch, marked on the `dart:developer` timeline so a
/// profile-mode trace shows where the time before the map goes
/// (`docs/LAUNCH_RESPONSIVENESS_PROPOSAL.md`, W0).
///
/// A timeline event is not a log line: nothing is recorded unless a trace is
/// being taken. Every label is a string literal and no event carries
/// arguments, so a trace taken from any build holds nothing about the user
/// (Security Rule 15): `test/lints/startup_timeline_labels_test.dart` holds
/// every `Timeline` call in `lib/` to that.
library;

import 'dart:developer' show Timeline;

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
