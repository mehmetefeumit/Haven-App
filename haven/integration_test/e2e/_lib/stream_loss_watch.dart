/// What the map's position stream did across a provider loss, for a drive
/// target whose shell takes the platform's location provider away.
library;

import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:haven/src/providers/location_provider.dart';
import 'package:haven/src/services/location_service.dart';

/// Records a fix, then a fault, then a fix on [locationStreamProvider], each
/// counted only after the one before it.
///
/// Reading the provider is what tells a stream fix from a one-shot: a one-shot
/// (`getCurrentLocation`, `getCurrentLocationFresh`) returns to its caller and
/// never reaches this stream.
class StreamLossWatch {
  /// Starts watching [container]'s stream. [onLost] runs once, at the fault.
  ///
  /// The stream is re-subscribed first, so [live] means that a registration
  /// made now has delivered. Android deletes the app's registrations without
  /// an error when the install's broadcasts arrive after the launch
  /// (docs/E2E_TROUBLESHOOTING.md, failure mode 34), and a stream lost that
  /// way has nothing left to report a provider loss with.
  StreamLossWatch(ProviderContainer container, {required this.onLost}) {
    // Invalidated and then read: the read rebuilds it here, so no event of the
    // old subscription can arrive in between.
    container
      ..invalidate(locationStreamProvider)
      ..read(locationStreamProvider);
    _subscription = container.listen<AsyncValue<Position>>(
      locationStreamProvider,
      (_, next) => _onEvent(next),
    );
  }

  /// Runs once, when the live stream faults.
  final void Function() onLost;

  late final ProviderSubscription<AsyncValue<Position>> _subscription;

  /// Whether the re-subscribed stream has delivered a fix.
  bool live = false;

  /// Whether the live stream has faulted since.
  bool lost = false;

  /// The latest fix the stream delivered after that fault, or null.
  Position? fixAfterLoss;

  void _onEvent(AsyncValue<Position> next) {
    switch (next) {
      case AsyncData(:final value):
        live = true;
        if (lost) fixAfterLoss = value;
      // A re-subscribe repeats the old fault in its loading state; only the
      // first one after a fix is the loss.
      case AsyncError() when live && !lost:
        lost = true;
        onLost();
      default:
    }
  }

  /// Stops watching.
  void close() => _subscription.close();
}
