/// Name circle page - circle naming step.
///
/// Second step of circle creation where users name their circle.
library;

import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter/semantics.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import 'package:haven/l10n/app_localizations.dart';
import 'package:haven/src/constants/circle_name_policy.dart';
import 'package:haven/src/constants/profile_refresh_tiers.dart';
import 'package:haven/src/providers/circles_provider.dart';
import 'package:haven/src/providers/identity_provider.dart';
import 'package:haven/src/providers/join_watcher_provider.dart';
import 'package:haven/src/providers/key_package_provider.dart';
import 'package:haven/src/providers/location_sharing_provider.dart';
import 'package:haven/src/providers/service_providers.dart';
import 'package:haven/src/providers/stranger_profile_provider.dart';
import 'package:haven/src/services/circle_service.dart';
import 'package:haven/src/services/fresh_secret.dart';
import 'package:haven/src/services/identity_service.dart';
import 'package:haven/src/services/publish_stagger.dart'
    show kMaxCirclesPerAccount;
import 'package:haven/src/test_keys.dart';
import 'package:haven/src/theme/theme.dart';
import 'package:haven/src/utils/bidi_isolate.dart';
import 'package:haven/src/utils/profile_refresh_trigger.dart';
import 'package:haven/src/widgets/circles/selected_members_list.dart';
import 'package:haven/src/widgets/widgets.dart';
import 'package:lucide_icons_flutter/lucide_icons.dart';

/// Second step of circle creation: naming the circle.
class NameCirclePage extends ConsumerStatefulWidget {
  /// Creates a [NameCirclePage].
  ///
  /// [initialName], when provided, pre-fills the name field — used by the
  /// Dark Matter cutover "re-create circle" flow (DM-4c).
  const NameCirclePage({
    required this.memberKeyPackages,
    this.initialName,
    super.key,
  });

  /// KeyPackage data for each member to invite.
  final List<KeyPackageData> memberKeyPackages;

  /// Pre-filled circle name, or `null` for the normal empty-name flow.
  final String? initialName;

  @override
  ConsumerState<NameCirclePage> createState() => _NameCirclePageState();
}

class _NameCirclePageState extends ConsumerState<NameCirclePage> {
  final _nameController = TextEditingController();
  final _formKey = GlobalKey<FormState>();

  @override
  void initState() {
    super.initState();
    final initialName = widget.initialName;
    if (initialName != null && initialName.isNotEmpty) {
      _nameController.text = initialName;
    }
  }

  bool _isCreating = false;
  String? _errorMessage;
  CreationStage _stage = CreationStage.idle;

  @override
  Widget build(BuildContext context) {
    final l10n = AppLocalizations.of(context);
    final colorScheme = Theme.of(context).colorScheme;
    final members = [for (final kp in widget.memberKeyPackages) kp.pubkey];
    // The last confirmation before the circle exists names each person, not
    // just their key. CreateCirclePage, still mounted beneath this route,
    // holds these same identities, so watching them here asks nothing new.
    final names = <String, String>{
      for (final npub in members)
        if (ref.watch(stagedMemberIdentityProvider(npub))?.name
            case final name?)
          npub: name,
    };

    // Leaving while the circle is being created would drop the outcome — a
    // created circle and who was not invited — with nowhere left to say it.
    // The back arrow goes with it, and a back gesture hears why it waits.
    return PopScope(
      canPop: !_isCreating,
      onPopInvokedWithResult: (didPop, _) {
        if (!didPop) _announceProgress(l10n);
      },
      child: Scaffold(
        appBar: AppBar(
          automaticallyImplyLeading: !_isCreating,
          title: Text(l10n.nameCircleTitle),
        ),
        // The form below uses a `Spacer` to push the Create button to the
        // bottom of the viewport. Without a scrollable wrapper, that flex
        // layout overflows the moment the soft keyboard appears (autofocus
        // on the name input means it pops up immediately on this page).
        // The LayoutBuilder + ConstrainedBox(minHeight:) + IntrinsicHeight
        // pattern gives the Column at least the available viewport height —
        // so Spacer keeps its design intent when there is room — while
        // allowing it to grow and scroll once the keyboard reduces the
        // viewport below the natural content size. SafeArea handles
        // notches/gesture insets so the bottom inset measurement is
        // accurate on all form factors.
        body: SafeArea(
          child: LayoutBuilder(
            builder: (context, constraints) => SingleChildScrollView(
              padding: const EdgeInsets.all(HavenSpacing.base),
              child: ConstrainedBox(
                constraints: BoxConstraints(
                  minHeight: constraints.maxHeight - 2 * HavenSpacing.base,
                ),
                child: IntrinsicHeight(
                  child: Form(
                    key: _formKey,
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.stretch,
                      children: [
                        // Circle icon preview
                        Center(
                          child: Container(
                            width: 80,
                            height: 80,
                            decoration: BoxDecoration(
                              color: colorScheme.primaryContainer,
                              shape: BoxShape.circle,
                            ),
                            child: Icon(
                              LucideIcons.users,
                              size: 40,
                              color: colorScheme.onPrimaryContainer,
                            ),
                          ),
                        ),
                        const SizedBox(height: HavenSpacing.lg),

                        // Circle name input
                        TextFormField(
                          key: WidgetKeys.circleNameInput,
                          controller: _nameController,
                          // Grapheme clusters (Flutter's own `maxLength`
                          // counts via the `characters` package, never
                          // splitting a cluster) — matches the real cap
                          // `sanitize_circle_name` enforces at rest, so
                          // nothing typed here is ever silently truncated
                          // after Create is tapped.
                          maxLength: kCircleNameMaxGraphemes,
                          decoration: InputDecoration(
                            labelText: l10n.nameCircleNameLabel,
                            hintText: l10n.nameCircleNameHint,
                            border: const OutlineInputBorder(),
                          ),
                          validator: (value) {
                            if (value == null || value.trim().isEmpty) {
                              return l10n.nameCircleNameEmptyError;
                            }
                            if (value.length > kCircleNameMaxLength) {
                              return l10n.nameCircleNameTooLongError;
                            }
                            return null;
                          },
                          textCapitalization: TextCapitalization.words,
                          autofocus: true,
                          enabled: !_isCreating,
                          // A circle name names a social grouping; the keyboard
                          // learned-word dictionary is outside Haven's storage
                          // and its logout wipe.
                          enableIMEPersonalizedLearning: false,
                        ),
                        const SizedBox(height: HavenSpacing.lg),

                        // Member summary
                        Card(
                          child: Padding(
                            padding: const EdgeInsets.all(HavenSpacing.base),
                            child: Column(
                              crossAxisAlignment: CrossAxisAlignment.start,
                              children: [
                                Row(
                                  children: [
                                    const Icon(LucideIcons.users, size: 20),
                                    const SizedBox(width: HavenSpacing.sm),
                                    Expanded(
                                      child: Text(
                                        l10n.nameCircleMembersToInvite(
                                          widget.memberKeyPackages.length,
                                        ),
                                        style: Theme.of(
                                          context,
                                        ).textTheme.titleSmall,
                                      ),
                                    ),
                                  ],
                                ),
                                const SizedBox(height: HavenSpacing.sm),
                                SelectedMembersSummary(
                                  members: members,
                                  names: names,
                                ),
                              ],
                            ),
                          ),
                        ),
                        const SizedBox(height: HavenSpacing.base),

                        // What sharing in this circle means
                        Container(
                          padding: const EdgeInsets.all(HavenSpacing.base),
                          decoration: BoxDecoration(
                            color: colorScheme.surfaceContainerHighest,
                            borderRadius: BorderRadius.circular(12),
                          ),
                          child: Text(
                            l10n.nameCircleSharingInfo,
                            style: Theme.of(context).textTheme.bodySmall
                                ?.copyWith(color: colorScheme.onSurfaceVariant),
                          ),
                        ),

                        const Spacer(),

                        // Creation progress
                        if (_isCreating) _buildProgress(),

                        // Error message. `liveRegion` is what makes a refusal
                        // AUDIBLE (WCAG 2.1 SC 4.1.3): the same setState that
                        // sets `_errorMessage` clears `_isCreating`, which
                        // takes `_buildProgress` — the page's only other live
                        // region — out of the tree, so without this the
                        // message appears in silence. It is an INSERTED node
                        // carrying its label, the shape Flutter's own SnackBar
                        // uses, and never a mounted node whose text changes:
                        // `_createCircle` clears the message before every
                        // retry, so each refusal is a fresh insertion.
                        if (_errorMessage != null)
                          Padding(
                            padding: const EdgeInsets.only(
                              bottom: HavenSpacing.base,
                            ),
                            child: Semantics(
                              liveRegion: true,
                              child: Text(
                                _errorMessage!,
                                style: TextStyle(color: colorScheme.error),
                              ),
                            ),
                          ),

                        // Create button
                        FilledButton(
                          key: WidgetKeys.createCircleConfirm,
                          onPressed: _isCreating ? null : _createCircle,
                          child: _isCreating
                              ? Row(
                                  mainAxisSize: MainAxisSize.min,
                                  mainAxisAlignment: MainAxisAlignment.center,
                                  children: [
                                    SizedBox(
                                      width: 20,
                                      height: 20,
                                      child: CircularProgressIndicator(
                                        strokeWidth: 2,
                                        valueColor: AlwaysStoppedAnimation(
                                          colorScheme.onPrimary,
                                        ),
                                      ),
                                    ),
                                    const SizedBox(width: HavenSpacing.sm),
                                    Text(_stage.label(l10n)),
                                  ],
                                )
                              : Text(l10n.nameCircleCreateCta),
                        ),
                      ],
                    ),
                  ),
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }

  Widget _buildProgress() {
    final l10n = AppLocalizations.of(context);
    return Semantics(
      liveRegion: true,
      label: l10n.nameCircleProgressSemantics(_stage.label(l10n)),
      child: Padding(
        padding: const EdgeInsets.only(bottom: HavenSpacing.base),
        child: Column(
          children: [
            Semantics(
              value: l10n.nameCirclePercentComplete(
                (_stage.progress * 100).round(),
              ),
              child: LinearProgressIndicator(value: _stage.progress),
            ),
            const SizedBox(height: HavenSpacing.sm),
            Text(
              _stage.label(l10n),
              style: Theme.of(context).textTheme.bodySmall,
            ),
          ],
        ),
      ),
    );
  }

  void _announceProgress(AppLocalizations l10n) {
    unawaited(
      SemanticsService.sendAnnouncement(
        View.of(context),
        l10n.nameCircleProgressSemantics(_stage.label(l10n)),
        Directionality.of(context),
      ),
    );
  }

  Future<void> _createCircle() async {
    if (!_formKey.currentState!.validate()) return;

    final l10n = AppLocalizations.of(context);

    setState(() {
      _isCreating = true;
      _errorMessage = null;
      _stage = CreationStage.creatingGroup;
    });

    try {
      final circleService = ref.read(circleServiceProvider);
      final identityNotifier = ref.read(identityNotifierProvider.notifier);

      // Create the circle using the CircleService. `createCircle` takes raw
      // bytes (not a `secretProvider`), so fetch fresh via `withFreshSecret`
      // and let it scrub the copy the instant the call returns — Security
      // Rule 9: minimize exposure rather than holding a long-lived local.
      final result = await withFreshSecret(
        identityNotifier.getSecretBytes,
        (secret) => circleService.createCircle(
          identitySecretBytes: secret,
          memberKeyPackages: widget.memberKeyPackages,
          name: _nameController.text.trim(),
          circleType: CircleType.locationSharing,
        ),
      );

      // The driver recorded each founding Welcome and sends it from that
      // record; the circle it founded is canonical whatever reached a relay —
      // nothing further to publish here.
      if (!mounted) return;

      final total = result.welcomesTotal;
      final sentCount = result.welcomesSent;

      // Auto-select the newly created circle so the map immediately
      // shows member locations without requiring a manual tap. Stored as the
      // user's choice: creating it is what put it in front of them.
      ref
          .read(circleSelectionControllerProvider)
          .choose(result.circle.mlsGroupId);

      // Refresh circle list and trigger immediate location publishing.
      // read() after invalidate() is required for fire-and-forget
      // FutureProviders that nothing watches.
      ref
        ..invalidate(circlesProvider)
        ..invalidate(keyPackagePublisherProvider)
        ..read(keyPackagePublisherProvider)
        ..invalidate(locationPublisherProvider)
        ..read(locationPublisherProvider)
        ..invalidate(memberLocationsProvider);
      // The new circle's members join the union a profile refresh asks for.
      triggerProfileRefresh(ref, maxAge: profileInteractiveMaxAge);

      // Kick off the admin-side burst-poll window so the new joiner's
      // first wire activity (commit / first location) is picked up
      // within seconds rather than on the next 30 s / 60 s tick. The
      // burst self-terminates after a jittered 150–240 s window.
      ref
          .read(joinWatcherProvider.notifier)
          .startAdminWatch(result.circle.mlsGroupId);

      setState(() => _stage = CreationStage.complete);

      if (mounted) {
        // Isolated: a right-to-left name must not reorder the sentence.
        final name = bidiIsolate(_nameController.text.trim());

        // Report sending truthfully: sentCount is the number of Welcomes a
        // relay acked, which can be less than `total` (the number of
        // invitees), down to none — the circle exists either way, and the
        // rest are sent again while the app is open, for up to a day. The
        // message still leads with the circle being created: this screen
        // pops twice on success, so a snackbar reporting only the invitations
        // would leave the user without confirmation of the thing they just
        // did.
        if (sentCount < total) {
          debugPrint('[CircleCreate] partial invitation send');
          // It stays up to be read; "Show who" names whose are still owed.
          final message = l10n.nameCircleCreatedSentSoFarSnack(
            name,
            sentCount,
            total,
          );
          ScaffoldMessenger.of(context).showSnackBar(
            longMessageSnackBar(
              context,
              message,
              action: missedInvitationsAction(
                navigator: Navigator.of(context),
                l10n: l10n,
                message: message,
                unsent: result.unsentNpubs,
                sent: sentCount,
                total: total,
              ),
            ),
          );
          // A SnackBar is not a live region; spoken with the name raw.
          unawaited(
            SemanticsService.sendAnnouncement(
              View.of(context),
              l10n.nameCircleCreatedSentSoFarSnack(
                _nameController.text.trim(),
                sentCount,
                total,
              ),
              Directionality.of(context),
            ),
          );
        } else {
          ScaffoldMessenger.of(context).showSnackBar(
            SnackBar(content: Text(l10n.nameCircleCreatedSnack(name, total))),
          );
        }

        // Pop back to circles page (pop twice: NameCircle and CreateCircle)
        Navigator.of(context)
          ..pop() // Pop NameCirclePage
          ..pop(); // Pop CreateCirclePage
      }
    } on CircleInviteesUnreachableException catch (_) {
      // Nothing was made, and the remedy is the invitee's: the generic
      // "please try again" copy would point at a button that fails the same
      // way. Precedes the CircleServiceException clause — it is a subtype.
      debugPrint('[CircleCreate] invitee unreachable');
      if (mounted) {
        setState(() {
          _errorMessage = l10n.memberCannotReceiveInvitations;
          _isCreating = false;
          _stage = CreationStage.idle;
        });
      }
    } on CircleNoLocationRelayException catch (_) {
      // Definitive: no retry or remedy changes it, so neither the generic
      // "please try again" copy nor any hint of one. Precedes the
      // CircleServiceException clause — it is a subtype.
      debugPrint('[CircleCreate] no location relay');
      if (mounted) {
        setState(() {
          _errorMessage = l10n.circleCreateRefusedNoLocationRelay;
          _isCreating = false;
          _stage = CreationStage.idle;
        });
      }
    } on CircleFullException catch (_) {
      // Definitive for these people: the same create is refused the same
      // way, so no "please try again", and fewer people can help only when
      // there were several. Precedes the CircleServiceException clause — it
      // is a subtype.
      debugPrint('[CircleCreate] circle full');
      if (mounted) {
        setState(() {
          _errorMessage = widget.memberKeyPackages.length == 1
              ? l10n.circleCreateRefusedCircleFullOne
              : l10n.circleCreateRefusedCircleFull;
          _isCreating = false;
          _stage = CreationStage.idle;
        });
      }
    } on CircleRosterFullException catch (_) {
      // A refusal, not a failure: the generic "please try again" copy below
      // would send the user back to a button that can never succeed. Must
      // precede the CircleServiceException clause — it is a subtype.
      debugPrint('[CircleCreate] roster full');
      if (mounted) {
        setState(() {
          _errorMessage = l10n.nameCircleRosterFullError(kMaxCirclesPerAccount);
          _isCreating = false;
          _stage = CreationStage.idle;
        });
      }
    } on IdentityServiceException catch (_) {
      debugPrint('[CircleCreate] Identity error');
      if (mounted) {
        setState(() {
          _errorMessage = l10n.nameCircleIdentityError;
          _isCreating = false;
          _stage = CreationStage.idle;
        });
      }
    } on CircleServiceException catch (_) {
      debugPrint('[CircleCreate] Service error');
      if (mounted) {
        setState(() {
          _errorMessage = l10n.nameCircleCreateError;
          _isCreating = false;
          _stage = CreationStage.idle;
        });
      }
    } on Object catch (_) {
      debugPrint('[CircleCreate] Unexpected error');
      if (mounted) {
        setState(() {
          _errorMessage = l10n.nameCircleCreateError;
          _isCreating = false;
          _stage = CreationStage.idle;
        });
      }
    }
  }

  @override
  void dispose() {
    _nameController.dispose();
    super.dispose();
  }
}

/// Circle creation stages for progress display.
enum CreationStage {
  /// Not started.
  idle,

  /// Creating the circle and sending its invitations: one call does both.
  creatingGroup,

  /// Creation complete.
  complete;

  /// Human-readable, localized label for this stage.
  String label(AppLocalizations l10n) => switch (this) {
    CreationStage.idle => '',
    CreationStage.creatingGroup => l10n.nameCircleStageCreatingGroup,
    CreationStage.complete => l10n.nameCircleStageComplete,
  };

  /// Progress value (0.0 to 1.0) for this stage.
  double get progress => switch (this) {
    CreationStage.idle => 0.0,
    CreationStage.creatingGroup => 0.5,
    CreationStage.complete => 1.0,
  };
}
