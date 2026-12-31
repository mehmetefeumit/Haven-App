/// Providers for circle state management.
///
/// Provides reactive access to circles and selection state for the
/// draggable bottom sheet interface.
library;

import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:haven/src/providers/service_providers.dart';
import 'package:haven/src/services/circle_service.dart';
import 'package:haven/src/services/clock_skew_detector.dart' show ClockedSend;
import 'package:haven/src/services/identity_service.dart';
import 'package:haven/src/services/nostr_circle_service.dart';
import 'package:haven/src/services/pending_mls_wipe_service.dart';
import 'package:haven/src/utils/startup_timeline.dart';
import 'package:shared_preferences/shared_preferences.dart';

/// Provider for the list of visible circles.
///
/// Fetches circles from [CircleService] and makes them available
/// reactively throughout the app.
///
/// A read that fails is a failure, never an empty list: Riverpod keeps the
/// last list read beside the error, so a reader that takes `valueOrNull`, or
/// `when(skipError: true)`, goes on showing the circles the user is in, and
/// one with nothing to keep shows that the list could not be read. Awaiting
/// `.future` throws either way.
///
/// A failed read re-reads itself the next time the circle session opens: on
/// Android the resume's open can lose the Rule-14 guard to the foreground
/// service, and nothing else would ask again until the process died.
///
/// One failure is an answer. With the service wiped by a logout, or no
/// identity stored, there are no circles, and the empty list is returned as
/// data: only data replaces the list an error keeps, and one identity's
/// circles must not stay beside the next one's failed read.
final circlesProvider = FutureProvider<List<Circle>>((ref) async {
  final circleService = ref.read(circleServiceProvider);
  final identityService = ref.read(identityServiceProvider);
  // Taken before the read, so an open that completes while it fails counts.
  final reopened = circleService is NostrCircleService
      ? circleService.nextSessionOpen
      : null;
  var current = true;
  ref.onDispose(() => current = false);
  try {
    final circles = await circleService.getVisibleCircles();
    markStartup(StartupStage.circlesResolved);
    // Awaited, so the list and the selection restored over it reach the
    // screen together.
    if (current) {
      // With no circle left nothing is sent to one, so nothing could end a
      // complaint about it. A circle whose leave is still owed is listed until
      // the leave ends (its row goes with it), so that one's complaint stands.
      if (circles.isEmpty) {
        ref.read(clockSkewDetectorProvider)
          ..withdrawComplaint(ClockedSend.location)
          ..withdrawComplaint(ClockedSend.change);
      }
      await ref.read(circleSelectionControllerProvider).restoreOver(circles);
    }
    return circles;
  } on Object catch (e) {
    // FFI errors may not extend Exception: keyring init failures, storage
    // errors, MLS errors and a refused open all land here.
    debugPrint('Failed to load circles: ${e.runtimeType}');
    if (reopened != null) {
      unawaited(
        reopened.then((_) {
          if (current) ref.invalidateSelf();
        }),
      );
    }
    // By type and by the identity service's own answer, never by what the
    // error says (Rule 8).
    if (e is CircleServiceWipedException ||
        await _noIdentityStored(identityService)) {
      return const [];
    }
    rethrow;
  }
});

/// The circle names shown while [circlesProvider] has never answered (W3.3):
/// read once from the encrypted circle store, without the session the list
/// waits for.
///
/// Names only — no id, no roster, no health — so nothing can be selected,
/// published to or read for what it shows, and its one reader is the circle
/// selector (`test/lints/circle_names_preview_sites_test.dart`).
///
/// Unknown until the read lands, and for good once the list answers: the list
/// is then the only word on the user's circles, and the names are not read
/// again. Unknown, without asking the store, while a logout wipe is still
/// owed or no identity is loaded: the store on disk may then be the previous
/// identity's.
final circleNamesPreviewProvider =
    NotifierProvider<CircleNamesPreviewNotifier, CircleNamesPreview>(
      CircleNamesPreviewNotifier.new,
    );

/// Holds [circleNamesPreviewProvider]'s one read.
class CircleNamesPreviewNotifier extends Notifier<CircleNamesPreview> {
  @override
  CircleNamesPreview build() {
    var wanted = true;
    ref.onDispose(() => wanted = false);
    late final ProviderSubscription<AsyncValue<List<Circle>>> list;
    list = ref.listen(circlesProvider, (_, circles) {
      if (!wanted || !_answered(circles)) return;
      wanted = false;
      list.close();
      state = const CircleNamesUnknown();
    });
    if (_answered(list.read())) {
      wanted = false;
      list.close();
    } else {
      unawaited(_read(() => wanted));
    }
    return const CircleNamesUnknown();
  }

  static bool _answered(AsyncValue<List<Circle>> list) =>
      list.hasValue || list.hasError;

  Future<void> _read(bool Function() wanted) async {
    final preview = await _fromStore();
    if (wanted()) state = preview;
  }

  Future<CircleNamesPreview> _fromStore() async {
    try {
      final circleService = ref.read(circleServiceProvider);
      final identityService = ref.read(identityServiceProvider);
      final wipe = PendingMlsWipeService(
        prefs: await SharedPreferences.getInstance(),
        circleService: circleService,
      );
      if (wipe.isPending) return const CircleNamesUnknown();
      if (await identityService.getIdentity() == null) {
        return const CircleNamesUnknown();
      }
      // Read again: a logout marks its wipe before anything else.
      if (wipe.isPending) return const CircleNamesUnknown();
      return await circleService.circleNamesPreview();
    } on Object catch (e) {
      debugPrint('Failed to preview the circle names: ${e.runtimeType}');
      return const CircleNamesUnknown();
    }
  }
}

/// Whether storage says no identity is stored: `false` while it holds one or
/// cannot say.
Future<bool> _noIdentityStored(IdentityService identityService) async {
  try {
    return !await identityService.hasIdentity();
  } on Object {
    return false;
  }
}

/// The local MLS epoch for one circle, or `null` when it cannot be read.
///
/// The epoch is a monotonic commit counter: it advances by exactly one for
/// every applied MLS commit (a membership change or a key update). Members of
/// a converged circle all report the same number, so a persistent mismatch
/// between two devices is the signature of the desync that stops messages
/// decrypting. The circle-details sheet surfaces it for that diagnosis.
///
/// Resolves to `null` — never to an error — when there is no live MLS group
/// for the circle ([Circle.isQuarantined]) or the manager is unavailable.
/// Callers hide the epoch entirely in that case rather than surfacing a
/// failure, so the line degrades to a bare member count.
///
/// Keyed by [Circle], whose equality and `hashCode` are both derived from
/// `mlsGroupId` alone — so the cache entry is per-group and survives roster
/// changes. `autoDispose` makes each re-open of the sheet re-read the epoch
/// instead of serving a stale number.
final AutoDisposeFutureProviderFamily<int?, Circle> circleEpochProvider =
    FutureProvider.autoDispose.family<int?, Circle>((ref, circle) async {
  final circleService = ref.read(circleServiceProvider);
  if (circleService is! NostrCircleService) return null;
  try {
    final manager = await circleService.getCircleManagerFfi();
    final epoch = await manager.groupEpoch(mlsGroupId: circle.mlsGroupId);
    return epoch.toInt();
  }
  // FFI errors may not extend Exception, so a bare catch clause is required.
  // A missing group is an expected outcome here, not an anomaly.
  // ignore: avoid_catches_without_on_clauses
  catch (e) {
    debugPrint('Failed to read circle epoch: ${e.runtimeType}');
    return null;
  }
});

/// How long, in seconds, Haven asks relays to keep the location messages **this
/// device** sends to one circle — or `null` when that cannot be read.
///
/// The effective window, not the circle's declaration. A circle Haven created
/// declares Haven's own window; a circle created by another Marmot client may
/// declare a much shorter one (honoured as declared, so relays drop this
/// phone's location almost immediately), a longer one (capped back to Haven's
/// own), or none at all (Haven's own). Only the effective value answers the
/// question the sheet is asked — "will my location still be there when my
/// circle looks?" — so that is what the subtitle renders, and the copy names
/// whose messages it describes.
///
/// Resolves to `null` — never to an error — when there is no live MLS group for
/// the circle or the manager is unavailable, so the segment disappears instead
/// of the sheet reporting a window for a circle that cannot send at all.
/// Mirrors [circleEpochProvider] in keying, disposal and failure handling.
final AutoDisposeFutureProviderFamily<int?, Circle>
    circleLocationExpiryProvider =
    FutureProvider.autoDispose.family<int?, Circle>((ref, circle) async {
  final circleService = ref.read(circleServiceProvider);
  if (circleService is! NostrCircleService) return null;
  try {
    final manager = await circleService.getCircleManagerFfi();
    final secs = await manager.outgoingLocationExpirySecs(
      mlsGroupId: circle.mlsGroupId,
    );
    return secs.toInt();
  }
  // FFI errors may not extend Exception, so a bare catch clause is required.
  // A missing group is an expected outcome here, not an anomaly.
  // ignore: avoid_catches_without_on_clauses
  catch (e) {
    debugPrint('Failed to read circle location expiry: ${e.runtimeType}');
    return null;
  }
});

/// Stores the MLS group ID of the currently selected circle.
///
/// A choice the user makes is written through
/// [CircleSelectionController.choose], which also stores it; a write made
/// here directly is in memory only, which is right for a circle that ended.
/// The full [Circle] object is derived by [selectedCircleProvider], which
/// always reflects the latest member list from [circlesProvider].
final selectedCircleIdProvider = StateProvider<List<int>?>((ref) => null);

/// The user's choice of circle, and its restore at launch (owner decision D1).
///
/// The choice is stored in the encrypted circle store alone, through
/// [CircleService.circleSelection] and [CircleService.setCircleSelection]:
/// never in a preference or any other store. One per identity
/// (`identityScopedProviders`), so nothing of an identity's selection
/// outlives it and the next identity's first list read restores its own.
final circleSelectionControllerProvider = Provider<CircleSelectionController>((
  ref,
) {
  final controller = CircleSelectionController._(ref);
  ref.onDispose(() => controller._disposed = true);
  return controller;
});

/// See [circleSelectionControllerProvider].
class CircleSelectionController {
  CircleSelectionController._(this._ref);

  final Ref _ref;
  bool _disposed = false;

  /// The stored selection was applied for this identity, or the user chose
  /// first: nothing is restored after either.
  bool _settled = false;

  /// The store writes, one behind the other: each is a bridge call of its
  /// own, and two in flight together could reach the store in either order,
  /// leaving the older choice for the next launch to restore.
  Future<void> _writes = Future<void>.value();

  /// A choice the user made: the circle [mlsGroupId] names, or none with
  /// `null`. It takes effect at once; storing it is not waited for, and a
  /// store that cannot be written does not undo it. Choices are stored in
  /// the order they were made.
  void choose(List<int>? mlsGroupId) {
    _settled = true;
    _ref.read(selectedCircleIdProvider.notifier).state = mlsGroupId;
    final service = _ref.read(circleServiceProvider);
    // [_store] never throws, so a failed write does not stop the next.
    _writes = _writes.then((_) => _store(service, mlsGroupId));
  }

  Future<void> _store(CircleService service, List<int>? mlsGroupId) async {
    try {
      final outcome = await service.setCircleSelection(mlsGroupId);
      if (outcome != CircleSelectionWrite.stored) {
        debugPrint('[CircleSelection] not stored: ${outcome.name}');
      }
    } on Object catch (e) {
      debugPrint('[CircleSelection] store failed: ${e.runtimeType}');
    }
  }

  /// Applies the stored selection over [circles], the list just read for
  /// this identity. Once: a later list read restores nothing, so a user who
  /// deselects stays deselected. Never throws.
  ///
  /// A store that cannot be read restores nothing and is asked again at the
  /// next list read. A circle the user never chose is selected only when it
  /// is the only one, and that is not stored: a second circle arriving later
  /// must not inherit a choice nobody made.
  Future<void> restoreOver(List<Circle> circles) async {
    if (_settled || _disposed) return;
    final StoredCircleSelection stored;
    try {
      stored = await _ref.read(circleServiceProvider).circleSelection();
    } on Object catch (e) {
      debugPrint('[CircleSelection] read failed: ${e.runtimeType}');
      return;
    }
    // The identity ended, or the user chose, while the store was read.
    if (_settled || _disposed) return;
    final List<int>? restored;
    switch (stored) {
      case CircleSelectionUnknown():
        return;
      case NoCircleChosen():
        restored = null;
      case CircleChosen(:final mlsGroupId):
        // Only a circle the list holds: every row of it is one a tap selects.
        restored = circles.any((c) => listEquals(c.mlsGroupId, mlsGroupId))
            ? mlsGroupId
            : null;
      case CircleNeverChosen():
        restored = circles.length == 1 ? circles.single.mlsGroupId : null;
    }
    _settled = true;
    final selected = _ref.read(selectedCircleIdProvider.notifier);
    // A selection already made, however it was, is not replaced.
    if (restored != null && selected.state == null) selected.state = restored;
  }
}

/// Provider for the currently selected circle.
///
/// Derives the full [Circle] from [circlesProvider] by matching
/// [selectedCircleIdProvider], so a read here always carries an
/// up-to-date member list — even after MLS group state changes
/// (e.g., a new member joining via commit).
///
/// Watching this alone does NOT rebuild on a roster change: [Circle]
/// compares by `mlsGroupId` only, so Riverpod treats a same-circle,
/// fewer-members recomputation as unchanged and notifies nobody. Widgets
/// that render members must also watch [circlesProvider], whose fresh
/// list always notifies — that is what propagates a removal to the tree.
///
/// Returns `null` when no circle is selected or when the selected
/// circle is no longer in the visible list (e.g., after leaving). A re-read
/// in flight, or one that failed, leaves the selection on the last list read:
/// it is not what deselects a circle and removes its markers.
final selectedCircleProvider = Provider<Circle?>((ref) {
  final selectedId = ref.watch(selectedCircleIdProvider);
  if (selectedId == null) return null;

  final circles = ref.watch(circlesProvider).valueOrNull;
  return circles
      ?.where((c) => listEquals(c.mlsGroupId, selectedId))
      .firstOrNull;
});

/// Whether the circle dropdown selector is currently expanded.
final circleDropdownOpenProvider = StateProvider<bool>((ref) => false);
