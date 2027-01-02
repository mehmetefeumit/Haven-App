/// What the app forgets once a circle is known to be left, whoever ended it:
/// the press, or a carry-on that found the leave over.
library;

import 'package:flutter/foundation.dart' show listEquals;
import 'package:flutter_riverpod/flutter_riverpod.dart';

import 'package:haven/src/providers/circles_provider.dart';
import 'package:haven/src/providers/service_providers.dart';
import 'package:haven/src/services/leaver_backstop.dart' show LeftCircle;

/// Forgets each circle of a batch that was left: its positions, its selection
/// if it was the one selected, and its row in the circle list.
///
/// Idempotent, because a press and a carry-on can both learn of one leave.
final forgetLeftCirclesProvider =
    Provider<Future<void> Function(List<LeftCircle> left)>((ref) {
      return (left) async {
        if (left.isEmpty) return;
        final sharing = ref.read(locationSharingServiceProvider);
        for (final circle in left) {
          await sharing.removeCircle(
            mlsGroupId: circle.mlsGroupId,
            nostrGroupId: circle.nostrGroupId,
          );
        }
        final selected = ref.read(selectedCircleIdProvider);
        if (left.any((c) => listEquals(c.mlsGroupId, selected))) {
          // In memory only: the store forgot the selection with the circle's
          // row, and "none" was never the user's choice.
          ref.read(selectedCircleIdProvider.notifier).state = null;
        }
        ref.invalidate(circlesProvider);
      };
    });
