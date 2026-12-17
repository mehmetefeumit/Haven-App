/// The map's status surfaces for the user's OWN fix: "still looking" and
/// "could not get one".
///
/// Both are small and sit beside the map, never over it. A missing own
/// location says nothing about where the circle is, so neither may hide a
/// member's marker or take a pointer away from the map — a full-viewport
/// scrim or error state did both, for as long as a cold GPS fix takes.
///
/// Access that is actually BLOCKED (the device toggle off, the permission
/// gone) is not said here: `LocationAccessBanner` names that cause and its
/// remedy from the shell's status slot, and `MapPage` shows neither of these
/// while it stands.
library;

import 'package:flutter/material.dart';
import 'package:haven/l10n/app_localizations.dart';
import 'package:haven/src/theme/theme.dart';
import 'package:haven/src/utils/reduce_motion.dart';
import 'package:lucide_icons_flutter/lucide_icons.dart';

/// A pill saying the user's location is being fetched.
///
/// Takes no pointer at all — a drag that starts on it pans the map — and is
/// one live region carrying the existing "Getting location…" copy, so a
/// screen reader hears the state when it appears without losing focus (WCAG
/// 2.1 SC 4.1.3 Status Messages).
class OwnLocationLocatingIndicator extends StatelessWidget {
  /// Creates the locating indicator.
  const OwnLocationLocatingIndicator({super.key});

  @override
  Widget build(BuildContext context) {
    final l10n = AppLocalizations.of(context);
    final colorScheme = Theme.of(context).colorScheme;
    return IgnorePointer(
      child: Semantics(
        container: true,
        liveRegion: true,
        // Set explicitly, with the visual subtree excluded: the spinner would
        // otherwise add a second, unlabelled progress node to the region.
        label: l10n.mapGettingLocation,
        child: ExcludeSemantics(
          child: Material(
            color: colorScheme.surface,
            elevation: 2,
            shape: const StadiumBorder(),
            child: Padding(
              padding: const EdgeInsets.symmetric(
                horizontal: HavenSpacing.md,
                vertical: HavenSpacing.sm,
              ),
              child: Row(
                mainAxisSize: MainAxisSize.min,
                children: [
                  if (reduceMotionOf(context))
                    Icon(
                      LucideIcons.locate,
                      size: 16,
                      color: colorScheme.onSurfaceVariant,
                    )
                  else
                    // Its own layer: the spinner repaints every frame, and
                    // nothing around it should repaint with it.
                    const RepaintBoundary(
                      child: SizedBox.square(
                        dimension: 16,
                        child: CircularProgressIndicator(strokeWidth: 2),
                      ),
                    ),
                  const SizedBox(width: HavenSpacing.sm),
                  Flexible(
                    child: Text(
                      l10n.mapGettingLocation,
                      style: Theme.of(context).textTheme.labelLarge?.copyWith(
                        color: colorScheme.onSurface,
                      ),
                    ),
                  ),
                ],
              ),
            ),
          ),
        ),
      ),
    );
  }
}

/// A banner saying the user's own location could not be read, with a retry.
///
/// The same card idiom as `LocationAccessBanner`: one live-region node that
/// speaks title and message as a single sentence, and the remedy as its own
/// focusable button outside that node. The status text scrolls under a
/// `Flexible` and the button does not, so with a bounded height from the
/// caller the retry stays on screen at any text scale.
class OwnLocationErrorBanner extends StatelessWidget {
  /// Creates the banner.
  const OwnLocationErrorBanner({
    required this.title,
    required this.message,
    required this.onRetry,
    this.declined = false,
    super.key,
  });

  /// Short headline naming what happened.
  final String title;

  /// Body saying what it means for the map.
  final String message;

  /// Asks for the location again.
  final VoidCallback onRetry;

  /// Whether the user declined the location disclosure. That is a choice, not
  /// a fault, so the card is drawn calm rather than in the error colours.
  final bool declined;

  @override
  Widget build(BuildContext context) {
    final l10n = AppLocalizations.of(context);
    final colorScheme = Theme.of(context).colorScheme;
    final textTheme = Theme.of(context).textTheme;
    final background = declined
        ? colorScheme.surfaceContainerHigh
        : colorScheme.errorContainer;
    final foreground = declined
        ? colorScheme.onSurface
        : colorScheme.onErrorContainer;

    return Card(
      margin: EdgeInsets.zero,
      color: background,
      child: Padding(
        padding: const EdgeInsets.all(HavenSpacing.base),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Flexible(
              child: SingleChildScrollView(
                child: Semantics(
                  container: true,
                  liveRegion: true,
                  label: '$title\n$message',
                  child: ExcludeSemantics(
                    child: Row(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        // Decorative: the headline beside it says the same.
                        Icon(
                          declined
                              ? LucideIcons.mapPinOff
                              : LucideIcons.triangleAlert,
                          color: foreground,
                        ),
                        const SizedBox(width: HavenSpacing.md),
                        Expanded(
                          child: Column(
                            crossAxisAlignment: CrossAxisAlignment.start,
                            children: [
                              Text(
                                title,
                                style: textTheme.titleSmall?.copyWith(
                                  color: foreground,
                                ),
                              ),
                              const SizedBox(height: HavenSpacing.xs),
                              Text(
                                message,
                                style: textTheme.bodySmall?.copyWith(
                                  color: foreground,
                                ),
                              ),
                            ],
                          ),
                        ),
                      ],
                    ),
                  ),
                ),
              ),
            ),
            const SizedBox(height: HavenSpacing.sm),
            Align(
              alignment: AlignmentDirectional.centerEnd,
              child: TextButton(
                style: TextButton.styleFrom(
                  foregroundColor: foreground,
                  minimumSize: const Size(48, 48),
                ),
                onPressed: onRetry,
                child: Text(l10n.commonTryAgain),
              ),
            ),
          ],
        ),
      ),
    );
  }
}
