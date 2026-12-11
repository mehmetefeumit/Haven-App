/// User location marker widget for Haven map.
library;

import 'dart:ui' as ui;

import 'package:flutter/material.dart';
import 'package:haven/l10n/app_localizations.dart';
import 'package:haven/src/widgets/map/member_marker.dart' show kMarkerKeyline;

/// A marker showing the user's current location on the map.
///
/// A static dot: an 18 dp core, a 3 dp white ring and a 1 px keyline, 26 dp
/// in all. Achromatic because green means "sharing" in this design system and
/// the dot shows on any fix; constant ink, never a `ColorScheme` token,
/// because the basemap is chosen independently of the theme.
class UserLocationMarker extends StatelessWidget {
  /// Creates a user location marker.
  const UserLocationMarker({super.key});

  static const Color _core = Color(0xFF0A0A0A);

  @override
  Widget build(BuildContext context) {
    final l10n = AppLocalizations.of(context);
    return Semantics(
      label: l10n.userLocationMarkerSemantics,
      // `Center` frees the dot from the tight box a `Marker` imposes.
      child: Center(
        widthFactor: 1,
        heightFactor: 1,
        child: SizedBox.square(
          dimension: 26,
          // A `Container`, not a `DecoratedBox`: only it insets the child by
          // the keyline's width, which keeps the ring at 24 dp.
          child: Container(
            decoration: BoxDecoration(
              shape: BoxShape.circle,
              border: Border.all(color: kMarkerKeyline),
              boxShadow: [
                BoxShadow(
                  color: Colors.black.withValues(alpha: 0.25),
                  blurRadius: 4,
                  offset: const Offset(0, 2),
                ),
              ],
            ),
            child: DecoratedBox(
              decoration: BoxDecoration(
                shape: BoxShape.circle,
                color: _core,
                border: Border.all(color: Colors.white, width: 3),
              ),
            ),
          ),
        ),
      ),
    );
  }
}

/// The user's own position as the operating system last had it cached: drawn
/// until the first fresh fix arrives, and unmistakably not that fix.
///
/// A hollow ring where [UserLocationMarker] is a solid dot. The difference is
/// SHAPE, so telling the two apart never depends on telling two colours
/// apart, and from a minute old it carries its age in the same compact pill a
/// member's stale marker carries. A screen reader hears both things the ring
/// and the pill say — that the position is approximate, and how old it is.
///
/// Static, like the dot and for the same reason: `flutter_map` wraps the map
/// in one `RepaintBoundary`, so an animation here would redraw every tile and
/// every member marker at the display refresh rate.
class ProvisionalUserLocationMarker extends StatelessWidget {
  /// Creates the provisional marker for a cached position [age] old.
  const ProvisionalUserLocationMarker({required this.age, super.key});

  /// How long ago the cached position was taken.
  final Duration age;

  /// Side of the square `Marker` box this widget is laid out in: the 26 dp
  /// ring, centred on the position, with room for the age pill beside it.
  static const double extent = 96;

  static const Color _ring = Color(0xFF0A0A0A);

  @override
  Widget build(BuildContext context) {
    final l10n = AppLocalizations.of(context);
    final minutes = age.inMinutes;
    return Semantics(
      label: l10n.userLocationMarkerApproximateSemantics(minutes),
      child: Stack(
        alignment: Alignment.center,
        clipBehavior: Clip.none,
        children: [
          SizedBox.square(
            dimension: 26,
            // White disc under a dark ring: the centre stays light where the
            // fresh dot's is solid, on any basemap.
            child: Container(
              padding: const EdgeInsets.all(2),
              decoration: BoxDecoration(
                shape: BoxShape.circle,
                color: Colors.white,
                border: Border.all(color: kMarkerKeyline),
                boxShadow: [
                  BoxShadow(
                    color: Colors.black.withValues(alpha: 0.25),
                    blurRadius: 4,
                    offset: const Offset(0, 2),
                  ),
                ],
              ),
              child: DecoratedBox(
                decoration: BoxDecoration(
                  shape: BoxShape.circle,
                  border: Border.all(color: _ring, width: 3),
                ),
              ),
            ),
          ),
          // Under a minute there is no figure worth showing; the ring alone
          // says "not live". The label above is the spoken form of the pill.
          if (minutes >= 1)
            ExcludeSemantics(
              child: Transform.translate(
                // Below the ring and off its centre, so the pill never sits
                // on the position itself.
                offset: const Offset(16, 22),
                child: Container(
                  decoration: ShapeDecoration(
                    color: Colors.white,
                    shape: const StadiumBorder(
                      side: BorderSide(color: kMarkerKeyline),
                    ),
                    shadows: [
                      BoxShadow(
                        color: Colors.black.withValues(alpha: 0.25),
                        blurRadius: 4,
                        offset: const Offset(0, 2),
                      ),
                    ],
                  ),
                  padding: const EdgeInsets.symmetric(
                    horizontal: 4,
                    vertical: 2,
                  ),
                  child: Text(
                    l10n.memberMarkerMinutesShort(minutes),
                    // Bounded like a member's pill: a map label that grows
                    // without limit covers the thing it labels.
                    textScaler: MediaQuery.textScalerOf(
                      context,
                    ).clamp(maxScaleFactor: 1.3),
                    style: const TextStyle(
                      fontSize: 11,
                      fontWeight: FontWeight.w600,
                      color: Color(0xFF525252),
                      fontFeatures: [ui.FontFeature.tabularFigures()],
                      height: 1,
                    ),
                  ),
                ),
              ),
            ),
        ],
      ),
    );
  }
}
