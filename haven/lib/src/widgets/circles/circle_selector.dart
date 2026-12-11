/// Circle selector dropdown widget for Haven.
///
/// An inline expanding dropdown for selecting which circle to view
/// in the bottom sheet. Replaces the horizontal chip list with a
/// vertically expanding section that works within the sliver layout.
library;

import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/material.dart';
import 'package:flutter/semantics.dart';
import 'package:flutter/services.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:haven/l10n/app_localizations.dart';
import 'package:haven/src/constants/profile_refresh_tiers.dart';
import 'package:haven/src/pages/circles/create_circle_page.dart';
import 'package:haven/src/providers/circle_attention_provider.dart';
import 'package:haven/src/providers/circles_provider.dart';
import 'package:haven/src/providers/sharing_health_provider.dart';
import 'package:haven/src/services/circle_service.dart';
import 'package:haven/src/test_keys.dart';
import 'package:haven/src/theme/theme.dart';
import 'package:haven/src/utils/profile_refresh_trigger.dart';
import 'package:haven/src/widgets/circles/circle_attention_cue.dart';
import 'package:haven/src/widgets/circles/circles_bottom_sheet.dart';
import 'package:lucide_icons_flutter/lucide_icons.dart';

/// M3 `motionDurationMedium2` (300 ms) bumped to 320 ms to land at the
/// perceptual midpoint between Material's 300 ms expand+cross-fade and
/// Linear/Notion's 350 ms disclosure timing — long enough to read as
/// intentional, short enough to never drag.
const Duration _kExpandDuration = Duration(milliseconds: 320);

/// Collapse is shorter than expand by design: per M3, accelerate-out
/// curves should resolve quickly so the user perceives "this is gone"
/// rather than "this is still going."
const Duration _kCollapseDuration = Duration(milliseconds: 240);

/// M3 `motionEasingEmphasizedDecelerate`. The panel arrives with most of
/// its motion in the first 60% of the timeline.
const Cubic _kExpandCurve = Cubic(0.05, 0.7, 0.1, 1);

/// M3 `motionEasingEmphasizedAccelerate`. Departures accelerate.
const Cubic _kCollapseCurve = Cubic(0.3, 0, 0.8, 0.15);

/// Inner-content fade interval. Items fade in only after the panel reaches
/// ~40% of its target height, so the surface arrives first and the
/// contents follow — reads as "the surface produced the contents."
const Interval _kContentFadeInterval = Interval(0.4, 1, curve: Curves.easeOut);

const double _kTriggerVerticalPadding = HavenSpacing.md;

/// On collapse, fade content out faster than the surface contracts so
/// items disappear before the bottom edge passes through them.
const Interval _kContentFadeReverseInterval = Interval(
  0,
  0.55,
  curve: Curves.easeIn,
);

/// An inline expanding dropdown for circle selection.
///
/// When collapsed, shows the selected circle name (or a placeholder).
/// When expanded, reveals a vertical list of circles with a
/// "New Circle" action at the bottom.
class CircleSelector extends ConsumerWidget {
  /// Creates a circle selector dropdown.
  const CircleSelector({super.key});

  /// The collapsed trigger row's height, the same with or without a
  /// selection, at the current text scale: what the collapsed sheet must fit.
  static double triggerHeight(BuildContext context) {
    final line = TextPainter(
      text: TextSpan(text: ' ', style: Theme.of(context).textTheme.titleSmall),
      textScaler: MediaQuery.textScalerOf(context),
      textDirection: Directionality.of(context),
    )..layout();
    final height = line.height;
    line.dispose();
    return 2 * _kTriggerVerticalPadding +
        math.max(_CircleAvatar.diameter, height);
  }

  @override
  Widget build(BuildContext context, WidgetRef ref) {
    final circlesAsync = ref.watch(circlesProvider);
    final selectedCircle = ref.watch(selectedCircleProvider);
    final isOpen = ref.watch(circleDropdownOpenProvider);

    // The error row has no trigger. A panel of names left open when the
    // first read fails could not be closed, would dim the sheet's own error
    // until tapped, and would be open again when the list arrived.
    ref.listen(circlesProvider, (_, next) {
      if (next.hasError && !next.hasValue) {
        ref.read(circleDropdownOpenProvider.notifier).state = false;
      }
    });

    // A re-read that fails keeps the list on hand: the error row is for a
    // list that was never read.
    return circlesAsync.when(
      skipError: true,
      data: (circles) => _DropdownBody(
        circles: circles,
        selectedCircle: selectedCircle,
        isOpen: isOpen,
      ),
      loading: () {
        // The names stand in for a list that has never answered; once it
        // has, there are none. No names is no answer: only the list itself
        // says there are no circles.
        final opening = ref.watch(circleNamesPreviewProvider);
        if (opening is CircleNamesKnown && opening.names.isNotEmpty) {
          return _DropdownBody(
            circles: const [],
            selectedCircle: null,
            isOpen: isOpen,
            opening: opening,
          );
        }
        return const SizedBox(
          height: 48,
          child: Center(
            child: SizedBox(
              width: 20,
              height: 20,
              child: CircularProgressIndicator(strokeWidth: 2),
            ),
          ),
        );
      },
      error: (error, _) => SizedBox(
        height: 48,
        child: Center(
          child: Text(
            AppLocalizations.of(context).circleSelectorLoadError,
            style: Theme.of(context).textTheme.bodySmall?.copyWith(
              color: Theme.of(context).colorScheme.error,
            ),
          ),
        ),
      ),
    );
  }
}

class _DropdownBody extends ConsumerStatefulWidget {
  const _DropdownBody({
    required this.circles,
    required this.selectedCircle,
    required this.isOpen,
    this.opening,
  });

  final List<Circle> circles;
  final Circle? selectedCircle;
  final bool isOpen;

  /// Non-null while the list is still opening: the names shown in its place.
  /// The same widget carries the list when it arrives, so an open panel stays
  /// open, mid-motion included, and its rows turn selectable where they are.
  final CircleNamesKnown? opening;

  @override
  ConsumerState<_DropdownBody> createState() => _DropdownBodyState();
}

class _DropdownBodyState extends ConsumerState<_DropdownBody>
    with SingleTickerProviderStateMixin {
  /// Single timeline for height, content fade, and chevron rotation. A
  /// shared controller is what makes the open feel like one motion
  /// rather than several near-synchronized ones.
  late final AnimationController _controller;
  late final Animation<double> _expandAnimation;
  late final Animation<double> _fadeAnimation;
  late final Animation<double> _chevronAnimation;

  /// True while the panel content should be in the widget tree. Stays
  /// true during the entire collapse animation and is cleared on
  /// `dismissed`, which fully unmounts the panel — important so that
  /// (a) accessibility tools don't read out hidden circle names,
  /// (b) widget tests can assert collapsed-state by widget presence,
  /// (c) dropdown items can't be tab-focused when off-screen.
  bool _isPanelMounted = false;

  @override
  void initState() {
    super.initState();
    _controller = AnimationController(
      vsync: this,
      duration: _kExpandDuration,
      reverseDuration: _kCollapseDuration,
      value: widget.isOpen ? 1.0 : 0.0,
    );
    _controller.addStatusListener(_onAnimationStatus);
    _expandAnimation = CurvedAnimation(
      parent: _controller,
      curve: _kExpandCurve,
      reverseCurve: _kCollapseCurve,
    );
    _fadeAnimation = CurvedAnimation(
      parent: _controller,
      curve: _kContentFadeInterval,
      reverseCurve: _kContentFadeReverseInterval,
    );
    _chevronAnimation = Tween<double>(
      begin: 0,
      end: 0.5,
    ).animate(_expandAnimation);
    _isPanelMounted = widget.isOpen;
  }

  @override
  void didUpdateWidget(_DropdownBody oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.isOpen != oldWidget.isOpen) {
      _animateTo(widget.isOpen);
      _fireHaptic();
      _announce(widget.isOpen);
    }
  }

  @override
  void dispose() {
    _controller
      ..removeStatusListener(_onAnimationStatus)
      ..dispose();
    super.dispose();
  }

  void _onAnimationStatus(AnimationStatus status) {
    if (status == AnimationStatus.dismissed && _isPanelMounted) {
      setState(() => _isPanelMounted = false);
    }
  }

  void _animateTo(bool open) {
    // Mount before animating forward so the first frame already has
    // the panel in the tree (would otherwise pop in late). On reverse
    // we keep it mounted until `dismissed` fires.
    if (open && !_isPanelMounted) {
      setState(() => _isPanelMounted = true);
    }
    // Reduce-motion: skip the timeline entirely. Haptic + semantic
    // announcement still fire so the interaction is acknowledged.
    // Manually drive _isPanelMounted since the dismissed status
    // listener fires synchronously here and a no-op transition won't.
    if (MediaQuery.disableAnimationsOf(context)) {
      _controller.value = open ? 1.0 : 0.0;
      if (!open && _isPanelMounted) {
        setState(() => _isPanelMounted = false);
      }
      return;
    }
    if (open) {
      _controller.forward();
    } else {
      _controller.reverse();
    }
  }

  void _fireHaptic() {
    unawaited(HapticFeedback.selectionClick());
  }

  void _announce(bool open) {
    if (!mounted) return;
    final view = View.maybeOf(context);
    if (view == null) return;
    final l10n = AppLocalizations.of(context);
    unawaited(
      SemanticsService.sendAnnouncement(
        view,
        open
            ? l10n.circleSelectorExpandedAnnouncement
            : l10n.circleSelectorCollapsedAnnouncement,
        Directionality.of(context),
      ),
    );
  }

  /// The circle the resting trigger's cue opens: the first accepted circle
  /// that needs attention and is NOT the selected one, so a circle the closed
  /// list hides is still marked at rest. The selected circle's own mark is
  /// its details button in the header, and the dot on its avatar here.
  Circle? _otherNeedingAttention() {
    final selected = widget.selectedCircle;
    for (final circle in widget.circles) {
      if (circle != selected &&
          circle.membershipStatus == MembershipStatus.accepted &&
          _needsAttention(circle)) {
        return circle;
      }
    }
    return null;
  }

  bool _needsAttention(Circle? circle) =>
      circle != null &&
      ref.watch(circleNeedsAttentionProvider(sharingCircleKey(circle)));

  /// One tap from the cue: [circle] selected, the list closed, and its
  /// details opened.
  void _openDetails(Circle circle) {
    ref.read(circleDropdownOpenProvider.notifier).state = false;
    ref.read(circleSelectionControllerProvider).choose(circle.mlsGroupId);
    unawaited(showCircleDetails(context, ref, circle));
  }

  @override
  Widget build(BuildContext context) {
    final colorScheme = Theme.of(context).colorScheme;

    return Column(
      mainAxisSize: MainAxisSize.min,
      children: [
        _TriggerRow(
          selectedCircle: widget.selectedCircle,
          opening: widget.opening,
          isOpen: widget.isOpen,
          chevronAnimation: _chevronAnimation,
          onTap: () {
            ref.read(circleDropdownOpenProvider.notifier).state =
                !widget.isOpen;
          },
          selectedNeedsAttention: _needsAttention(widget.selectedCircle),
          attentionCircle: _otherNeedingAttention(),
          onOpenDetails: _openDetails,
        ),
        // ClipRRect outside SizeTransition: the bottom corners stay
        // rounded throughout the expansion (the clip rect tracks the
        // animated child size), matching the sheet's top-corner radius.
        // SizeTransition's axisAlignment = -1 anchors the top edge so
        // the panel grows downward from the trigger row. The panel
        // unmounts after the collapse animation completes — see
        // [_isPanelMounted] for why.
        if (_isPanelMounted)
          ClipRRect(
            borderRadius: const BorderRadius.vertical(
              bottom: Radius.circular(HavenSpacing.base),
            ),
            child: SizeTransition(
              axisAlignment: -1,
              sizeFactor: _expandAnimation,
              child: FadeTransition(
                opacity: _fadeAnimation,
                child: _ExpandedPanel(
                  circles: widget.circles,
                  selectedCircle: widget.selectedCircle,
                  opening: widget.opening,
                  colorScheme: colorScheme,
                  needsAttention: _needsAttention,
                  onOpenDetails: _openDetails,
                  onSelected: (circle, {required isSelected}) {
                    // Both are the user's choice, and both are stored: a
                    // deselect is honoured at the next launch too.
                    ref
                        .read(circleSelectionControllerProvider)
                        .choose(isSelected ? null : circle.mlsGroupId);
                    ref.read(circleDropdownOpenProvider.notifier).state = false;
                    // §6.2: refresh member/own public profiles on
                    // circle-select (a no-op when re-selecting the same
                    // circle to close the dropdown).
                    if (!isSelected) {
                      triggerProfileRefresh(
                        ref,
                        maxAge: profileInteractiveMaxAge,
                      );
                    }
                  },
                  onNewCircle: () {
                    ref.read(circleDropdownOpenProvider.notifier).state = false;
                    Navigator.push(
                      context,
                      MaterialPageRoute<void>(
                        builder: (context) => const CreateCirclePage(),
                      ),
                    );
                  },
                ),
              ),
            ),
          ),
      ],
    );
  }
}

class _ExpandedPanel extends StatelessWidget {
  const _ExpandedPanel({
    required this.circles,
    required this.selectedCircle,
    required this.opening,
    required this.colorScheme,
    required this.onSelected,
    required this.onNewCircle,
    required this.needsAttention,
    required this.onOpenDetails,
  });

  final List<Circle> circles;
  final Circle? selectedCircle;
  final CircleNamesKnown? opening;
  final ColorScheme colorScheme;
  final void Function(Circle circle, {required bool isSelected}) onSelected;
  final VoidCallback onNewCircle;
  final bool Function(Circle circle) needsAttention;
  final void Function(Circle circle) onOpenDetails;

  @override
  Widget build(BuildContext context) {
    final opening = this.opening;
    final count = opening?.names.length ?? circles.length;
    return Column(
      mainAxisSize: MainAxisSize.min,
      children: [
        Divider(
          height: 1,
          indent: HavenSpacing.base,
          endIndent: HavenSpacing.base,
          color: colorScheme.outlineVariant,
        ),
        Material(
          color: colorScheme.surfaceContainerLow,
          child: ConstrainedBox(
            constraints: const BoxConstraints(maxHeight: 300),
            child: ListView.builder(
              shrinkWrap: true,
              physics: count <= 8 ? const NeverScrollableScrollPhysics() : null,
              padding: EdgeInsets.zero,
              itemCount: count,
              itemBuilder: (context, index) {
                if (opening != null) {
                  return _OpeningCircleItem(
                    name: opening.names[index],
                    isSelected: index == opening.selected,
                  );
                }
                final circle = circles[index];
                final isSelected = circle == selectedCircle;
                return _CircleListItem(
                  circle: circle,
                  isSelected: isSelected,
                  onTap: () => onSelected(circle, isSelected: isSelected),
                  needsAttention: needsAttention(circle),
                  onOpenDetails: () => onOpenDetails(circle),
                );
              },
            ),
          ),
        ),
        // A circle is created on the session the list is waiting for.
        if (opening == null) ...[
          Divider(
            height: 1,
            indent: HavenSpacing.base,
            endIndent: HavenSpacing.base,
            color: colorScheme.outlineVariant,
          ),
          _NewCircleTile(onTap: onNewCircle),
        ],
      ],
    );
  }
}

class _TriggerRow extends StatelessWidget {
  const _TriggerRow({
    required this.selectedCircle,
    required this.opening,
    required this.isOpen,
    required this.chevronAnimation,
    required this.onTap,
    required this.selectedNeedsAttention,
    required this.attentionCircle,
    required this.onOpenDetails,
  });

  final Circle? selectedCircle;

  /// Non-null while the list is still opening. Its selected name is shown
  /// as the last selection, never as a circle: it has no key and no details.
  final CircleNamesKnown? opening;
  final bool isOpen;
  final Animation<double> chevronAnimation;
  final VoidCallback onTap;

  /// Whether the selected circle needs attention: dots its avatar, which is
  /// all of it a collapsed sheet shows — the header's button is below the
  /// fold there.
  final bool selectedNeedsAttention;

  /// The circle the cue opens — never the selected one; `null` when no other
  /// circle needs attention.
  final Circle? attentionCircle;
  final void Function(Circle circle) onOpenDetails;

  @override
  Widget build(BuildContext context) {
    final l10n = AppLocalizations.of(context);
    final colorScheme = Theme.of(context).colorScheme;
    final textTheme = Theme.of(context).textTheme;

    final circle = attentionCircle;
    final openingName = opening?.selectedName;
    // The cue sits beside the trigger, not inside it: its own 48 dp target
    // and its own node, so one tap from the resting sheet opens that other
    // circle's details rather than the list.
    return Row(
      children: [
        Expanded(
          child: Semantics(
            button: true,
            expanded: isOpen,
            label: l10n.circleSelectorLabel,
            child: InkWell(
              onTap: onTap,
              child: Padding(
                padding: const EdgeInsets.symmetric(
                  horizontal: HavenSpacing.base,
                  vertical: _kTriggerVerticalPadding,
                ),
                child: Row(
                  children: [
                    if (selectedCircle != null) ...[
                      // No name of its own: the header's details button and
                      // the announcer say it.
                      Badge(
                        key: WidgetKeys.circleSelectedAttentionDot,
                        isLabelVisible: selectedNeedsAttention,
                        smallSize: 10,
                        backgroundColor: colorScheme.error,
                        child: _CircleAvatar(name: selectedCircle!.displayName),
                      ),
                      const SizedBox(width: HavenSpacing.md),
                      Expanded(
                        key: WidgetKeys.circleSelectorActive(
                          selectedCircle!.nostrGroupId
                              .map((b) => b.toRadixString(16).padLeft(2, '0'))
                              .join(),
                        ),
                        child: Text(
                          selectedCircle!.displayName,
                          style: textTheme.titleSmall,
                          overflow: TextOverflow.ellipsis,
                        ),
                      ),
                    ] else if (openingName != null) ...[
                      _CircleAvatar(name: openingName),
                      const SizedBox(width: HavenSpacing.md),
                      Expanded(
                        child: Text(
                          openingName,
                          style: textTheme.titleSmall,
                          overflow: TextOverflow.ellipsis,
                        ),
                      ),
                    ] else ...[
                      // Laid out like the selected state (avatar-sized slot,
                      // one ellipsized line) so the press highlight keeps
                      // its height when a circle is picked.
                      SizedBox.square(
                        dimension: _CircleAvatar.diameter,
                        child: Icon(
                          LucideIcons.users,
                          color: colorScheme.onSurfaceVariant,
                        ),
                      ),
                      const SizedBox(width: HavenSpacing.md),
                      Expanded(
                        child: Text(
                          // Whether a circle is selected is the list's to
                          // say.
                          opening == null
                              ? l10n.circleSelectorPlaceholder
                              : l10n.circleSelectorStillLoading,
                          style: textTheme.titleSmall?.copyWith(
                            color: colorScheme.onSurfaceVariant,
                          ),
                          overflow: TextOverflow.ellipsis,
                        ),
                      ),
                    ],
                    if (opening != null) ...[
                      SizedBox.square(
                        dimension: 16,
                        child: CircularProgressIndicator(
                          strokeWidth: 2,
                          // Beside a name; alone, the text has said it.
                          semanticsLabel: openingName == null
                              ? null
                              : l10n.circleSelectorStillLoading,
                        ),
                      ),
                      const SizedBox(width: HavenSpacing.sm),
                    ],
                    RotationTransition(
                      turns: chevronAnimation,
                      child: Icon(
                        LucideIcons.chevronDown,
                        color: colorScheme.onSurfaceVariant,
                      ),
                    ),
                  ],
                ),
              ),
            ),
          ),
        ),
        if (circle != null)
          CircleAttentionCue(
            key: WidgetKeys.circleAttentionCue,
            // Named for its circle: it sits beside the selected one's name
            // and is never about that one.
            label: l10n.circleRowAttentionSemantics(circle.displayName),
            onPressed: () => onOpenDetails(circle),
          ),
      ],
    );
  }
}

class _CircleAvatar extends StatelessWidget {
  const _CircleAvatar({required this.name});

  static const double diameter = 32;

  /// The circle's display name: all the avatar is drawn from.
  final String name;

  @override
  Widget build(BuildContext context) {
    final colorScheme = Theme.of(context).colorScheme;
    // Desaturated HSL hue derived from the circle name keeps each circle
    // visually distinct without the loud Colors.primaries palette.
    final hue = (name.hashCode.abs() % 360).toDouble();
    final tint = HSLColor.fromAHSL(1, hue, 0.30, 0.55).toColor();

    return CircleAvatar(
      radius: diameter / 2,
      backgroundColor: tint.withValues(alpha: 0.18),
      child: Text(
        name.isNotEmpty ? name.characters.first.toUpperCase() : '?',
        style: TextStyle(
          fontSize: 14,
          fontWeight: FontWeight.bold,
          color: colorScheme.onSurface,
        ),
      ),
    );
  }
}

class _CircleListItem extends StatelessWidget {
  const _CircleListItem({
    required this.circle,
    required this.isSelected,
    required this.onTap,
    required this.needsAttention,
    required this.onOpenDetails,
  });

  final Circle circle;
  final bool isSelected;
  final VoidCallback onTap;
  final bool needsAttention;
  final VoidCallback onOpenDetails;

  @override
  Widget build(BuildContext context) {
    final colorScheme = Theme.of(context).colorScheme;
    final memberText = AppLocalizations.of(
      context,
    ).commonMemberCount(circle.members.length);

    // Material(transparency) shields ListTile from Flutter's
    // intermediate-ColoredBox/DecoratedBox assertion (3.42+). The Material
    // painted by _ExpandedPanel's `surfaceContainerLow` is rendered via a
    // ColoredBox inside the Material widget; without this transparent
    // Material directly above ListTile, the ancestor walk hits that
    // ColoredBox before reaching a Material and trips the assertion.
    final hex = circle.nostrGroupId
        .map((b) => b.toRadixString(16).padLeft(2, '0'))
        .join();
    return Material(
      key: WidgetKeys.circleTile(hex),
      type: MaterialType.transparency,
      child: ListTile(
        dense: true,
        leading: _CircleAvatar(name: circle.displayName),
        title: needsAttention
            ? Semantics(
                label: AppLocalizations.of(
                  context,
                ).circleRowAttentionSemantics(circle.displayName),
                excludeSemantics: true,
                child: Text(circle.displayName),
              )
            : Text(circle.displayName),
        subtitle: Text(memberText),
        trailing: needsAttention || isSelected
            ? Row(
                mainAxisSize: MainAxisSize.min,
                children: [
                  if (needsAttention)
                    CircleAttentionCue(
                      key: WidgetKeys.circleRowAttentionCue(hex),
                      onPressed: onOpenDetails,
                    ),
                  if (isSelected)
                    Icon(LucideIcons.check, color: colorScheme.primary),
                ],
              )
            : null,
        onTap: onTap,
      ),
    );
  }
}

/// A circle known by name only, while the list is still opening: it says so,
/// and cannot be selected.
class _OpeningCircleItem extends StatelessWidget {
  const _OpeningCircleItem({required this.name, required this.isSelected});

  final String name;
  final bool isSelected;

  @override
  Widget build(BuildContext context) {
    return Material(
      type: MaterialType.transparency,
      child: ListTile(
        dense: true,
        enabled: false,
        leading: _CircleAvatar(name: name),
        title: Text(name),
        subtitle: Text(AppLocalizations.of(context).circleSelectorStillLoading),
        trailing: isSelected
            ? Icon(LucideIcons.check, color: Theme.of(context).disabledColor)
            : null,
      ),
    );
  }
}

class _NewCircleTile extends StatelessWidget {
  const _NewCircleTile({required this.onTap});

  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final colorScheme = Theme.of(context).colorScheme;

    return Material(
      type: MaterialType.transparency,
      child: ListTile(
        dense: true,
        leading: CircleAvatar(
          radius: 16,
          backgroundColor: colorScheme.primaryContainer,
          child: Icon(
            LucideIcons.plus,
            size: 18,
            color: colorScheme.onPrimaryContainer,
          ),
        ),
        title: Text(
          AppLocalizations.of(context).circleSelectorNewCircle,
          style: TextStyle(color: colorScheme.primary),
        ),
        onTap: onTap,
      ),
    );
  }
}
