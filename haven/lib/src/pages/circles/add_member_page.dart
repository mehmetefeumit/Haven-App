/// Add member page — lets a circle admin invite new members to an
/// already-created circle.
library;

import 'dart:async';
import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter/semantics.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import 'package:haven/l10n/app_localizations.dart';
import 'package:haven/src/constants/profile_refresh_tiers.dart';
import 'package:haven/src/pages/circles/qr_scanner_page.dart';
import 'package:haven/src/providers/circles_provider.dart';
import 'package:haven/src/providers/identity_provider.dart';
import 'package:haven/src/providers/join_watcher_provider.dart';
import 'package:haven/src/providers/location_sharing_provider.dart';
import 'package:haven/src/providers/member_directory_provider.dart';
import 'package:haven/src/providers/service_providers.dart';
import 'package:haven/src/providers/sharing_health_provider.dart';
import 'package:haven/src/services/circle_service.dart';
import 'package:haven/src/services/member_directory_service.dart';
import 'package:haven/src/services/relay_service.dart';
import 'package:haven/src/test_keys.dart';
import 'package:haven/src/theme/theme.dart';
import 'package:haven/src/utils/bidi_isolate.dart';
import 'package:haven/src/utils/member_pick_state.dart';
import 'package:haven/src/utils/npub_validator.dart';
import 'package:haven/src/utils/profile_refresh_trigger.dart';
import 'package:haven/src/widgets/circles/member_picker.dart';
import 'package:haven/src/widgets/circles/staged_member_identities.dart';
import 'package:haven/src/widgets/widgets.dart';
import 'package:lucide_icons_flutter/lucide_icons.dart';

/// What became of an add, as the page hands it back to whoever opened it.
enum AddMemberPageResult {
  /// Every invitation was sent.
  done,

  /// The invite awaits its relays: the circle's sharing card says so.
  awaiting,

  /// Made, with invitations still owed: the snack and the change card say so.
  partial,
}

/// Page that lets a circle admin add new members to an existing circle.
///
/// Shares its shape with the create-circle step: a [MemberSearchField], the
/// [MemberPickerResults] list of people already known from other circles,
/// and the [PendingMemberTile] staging list — combined with confirmation on
/// a single screen, because the circle already exists and there is no
/// naming step to follow.
class AddMemberPage extends ConsumerStatefulWidget {
  /// Creates an [AddMemberPage].
  const AddMemberPage({required this.circle, super.key});

  /// The circle to add members to.
  final Circle circle;

  @override
  ConsumerState<AddMemberPage> createState() => _AddMemberPageState();
}

class _AddMemberPageState extends ConsumerState<AddMemberPage>
    with StagedMemberIdentities {
  /// Selected member npubs.
  final List<String> _selectedMembers = [];

  /// [_selectedMembers], mirrored as a [Set] so the picker's O(1) staged-npub
  /// lookup never rebuilds a fresh `Set` from the list on every keystroke —
  /// kept in sync wherever [_selectedMembers] is mutated.
  final Set<String> _stagedNpubs = {};

  /// This circle's member pubkeys, LOWER-CASED once: [resolveMemberPickState]
  /// requires its `circleMemberPubkeysHex` already normalised, so folding
  /// happens here — once, when the roster is known — rather than per
  /// rendered row per keystroke. `widget.circle` does not change for the
  /// life of this page, so this needs computing only once.
  late final Set<String> _circleMemberPubkeysHexLower = {
    for (final member in widget.circle.members) member.pubkey.toLowerCase(),
  };

  /// This circle's member npubs, computed once for the same reason as
  /// [_circleMemberPubkeysHexLower].
  late final Set<String> _circleMemberNpubs = {
    for (final member in widget.circle.members) member.npub,
  };

  /// Validation status per member.
  final Map<String, ValidationStatus> _memberStatus = {};

  /// KeyPackage data per member (when validated).
  final Map<String, KeyPackageData> _memberKeyPackages = {};

  /// Error messages per member.
  final Map<String, String> _memberErrors = {};

  /// Members a Retry can still turn valid: a lookup that failed, a package
  /// that could not be used, or one from a Haven that needs updating — which
  /// opening Haven replaces with a current one.
  final Set<String> _retryable = {};

  /// True while the add operation is in flight.
  bool _isAdding = false;

  /// What is currently typed in the search field, held here because the list
  /// beside the field is derived from it. The field itself still owns the
  /// text that renders the caret.
  String _query = '';

  /// The search field's text, held here so staging from the typed-npub row
  /// can clear it.
  final _searchController = TextEditingController();

  /// The search field's focus, held here so staging from the typed-npub row,
  /// which then leaves the tree, can hand it back.
  final _searchFocusNode = FocusNode();

  @override
  void dispose() {
    _searchController.dispose();
    _searchFocusNode.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final l10n = AppLocalizations.of(context);
    final colorScheme = Theme.of(context).colorScheme;

    // Someone who shares no circles yet has nobody to pick, so the guidance
    // is still the right content; someone who does gets rows instead of a
    // placeholder telling them to type. Loading counts as neither.
    final directory = ref.watch(memberDirectoryProvider);
    final directoryIsEmpty = directory.valueOrNull?.entries.isEmpty ?? false;
    final showGuidance = _selectedMembers.isEmpty && directoryIsEmpty;

    return Scaffold(
      appBar: AppBar(
        title: Text(l10n.addMemberTitle(widget.circle.displayName)),
      ),
      body: Padding(
        // Keep the bottom CTA clear of the gesture/home indicator without
        // reflowing the whole body. `paddingOf`, NOT `viewPaddingOf`: the
        // engine collapses `padding` to zero while the keyboard covers the
        // home indicator, whereas `viewPadding` deliberately does not — so
        // reading the latter reserves 34px of dead space below the keyboard
        // line, in exactly the squeezed case this layout exists to survive.
        padding: EdgeInsets.fromLTRB(
          HavenSpacing.base,
          HavenSpacing.base,
          HavenSpacing.base,
          HavenSpacing.base + MediaQuery.paddingOf(context).bottom,
        ),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            // ONE viewport for everything except the CTA. Pinning the search
            // field, the roster header and the disclosure above a pinned
            // button made the fixed chrome taller than the body at a 2x text
            // scale — the page could not lay out at all, and clipped chrome
            // discloses nothing and cannot be tapped. Only the primary action
            // stays put; the rest scrolls when it has to.
            Expanded(
              child: CustomScrollView(
                slivers: [
                  SliverToBoxAdapter(
                    child: MemberSearchField(
                      controller: _searchController,
                      focusNode: _searchFocusNode,
                      onMemberAdded: _onMemberAdded,
                      onQrScanRequested: _openQrScanner,
                      onQueryChanged: (query) => setState(() => _query = query),
                      entryStateFor: _entryStateFor,
                    ),
                  ),
                  const SliverToBoxAdapter(
                    child: SizedBox(height: HavenSpacing.lg),
                  ),
                  if (_selectedMembers.isNotEmpty) ...[
                    SliverToBoxAdapter(
                      child: Padding(
                        padding: const EdgeInsets.only(bottom: HavenSpacing.sm),
                        // Wrap, not Row: at a large text scale the count and
                        // "Clear all" together exceed the body width, and a
                        // Row can only overflow where a Wrap moves the button
                        // to its own line.
                        child: Wrap(
                          alignment: WrapAlignment.spaceBetween,
                          crossAxisAlignment: WrapCrossAlignment.center,
                          children: [
                            Text(
                              l10n.createCircleSelectedCount(
                                _selectedMembers.length,
                              ),
                              style: Theme.of(context).textTheme.titleSmall,
                            ),
                            TextButton(
                              onPressed: _clearAll,
                              child: Text(l10n.commonClearAll),
                            ),
                          ],
                        ),
                      ),
                    ),
                    SliverList.builder(
                      itemCount: _selectedMembers.length,
                      itemBuilder: _buildMemberTile,
                    ),
                  ],
                  MemberPickerResults(
                    query: _query,
                    stagedNpubs: _stagedNpubs,
                    circleMemberPubkeysHex: _circleMemberPubkeysHexLower,
                    circleMemberNpubs: _circleMemberNpubs,
                    onSelected: _onCandidateSelected,
                    onStrangerSelected: _onStrangerSelected,
                  ),
                  if (showGuidance)
                    SliverFillRemaining(
                      hasScrollBody: false,
                      child: Column(
                        // Without this the note shrink-wraps to its longest
                        // wrapped line while the populated branch renders it
                        // edge to edge, so the box would change width the
                        // moment a member is added.
                        crossAxisAlignment: CrossAxisAlignment.stretch,
                        children: [
                          Expanded(child: _buildEmptyState()),
                          _buildSharingNote(),
                        ],
                      ),
                    )
                  else
                    SliverToBoxAdapter(child: _buildSharingNote()),
                ],
              ),
            ),
            const SizedBox(height: HavenSpacing.base),

            FilledButton(
              key: WidgetKeys.addMemberConfirm,
              onPressed: (_canAdd && !_isAdding) ? _onAddMembers : null,
              child: _isAdding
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
                        Text(_sendButtonLabel(l10n, inProgress: true)),
                      ],
                    )
                  : Text(_sendButtonLabel(l10n, inProgress: false)),
            ),
          ],
        ),
      ),
    );
  }

  /// Whether [npub] can be staged, answered entirely from what is already on
  /// this device — so it holds with no network, unlike the KeyPackage-derived
  /// check in [_validateMember] below.
  MemberPickState _entryStateFor(String npub) {
    return resolveEntryPickState(
      npub,
      stagedNpubs: _stagedNpubs,
      circleMemberNpubs: _circleMemberNpubs,
      selfNpub: ref.read(identityProvider).valueOrNull?.npub,
    );
  }

  void _onCandidateSelected(MemberCandidate candidate) =>
      _onMemberAdded(candidate.npub);

  void _onStrangerSelected(String npub) {
    _onMemberAdded(npub);
    _searchController.clear();
    _searchFocusNode.requestFocus();
  }

  Widget _buildEmptyState() {
    final l10n = AppLocalizations.of(context);

    return HavenEmptyState(
      density: HavenEmptyStateDensity.compact,
      icon: LucideIcons.userPlus,
      title: l10n.createCircleEmptyTitle,
      message: l10n.createCircleEmptyMessage,
    );
  }

  Widget _buildMemberTile(BuildContext context, int index) {
    final npub = _selectedMembers[index];
    final status = _memberStatus[npub] ?? ValidationStatus.validating;
    final error = _memberErrors[npub];
    final retryable = _retryable.contains(npub);

    return StagedMemberTile(
      npub: npub,
      status: status,
      errorMessage: error,
      onRemove: () => _onMemberRemoved(npub),
      onRetry: retryable ? () => _retryMember(npub) : null,
    );
  }

  /// What adding a member means — kept as a neutral, plain-language note (not
  /// a green security badge) per the app's color doctrine.
  Widget _buildSharingNote() {
    final colorScheme = Theme.of(context).colorScheme;

    return Padding(
      padding: const EdgeInsets.only(top: HavenSpacing.base),
      child: Container(
        padding: const EdgeInsets.all(HavenSpacing.base),
        decoration: BoxDecoration(
          color: colorScheme.surfaceContainerHighest,
          borderRadius: BorderRadius.circular(12),
        ),
        child: Text(
          AppLocalizations.of(context).addMemberInfo,
          style: Theme.of(
            context,
          ).textTheme.bodySmall?.copyWith(color: colorScheme.onSurfaceVariant),
        ),
      ),
    );
  }

  bool get _canAdd {
    if (_selectedMembers.isEmpty) return false;
    return _selectedMembers.every(
      (npub) => _memberStatus[npub] == ValidationStatus.valid,
    );
  }

  /// Label for the send button, pluralized by the number of selected members.
  String _sendButtonLabel(AppLocalizations l10n, {required bool inProgress}) {
    final count = _selectedMembers.length;
    if (inProgress) {
      return l10n.addMemberSendingInvitation(count);
    }
    return l10n.addMemberSendInvitation(count);
  }

  void _onMemberAdded(String npub) {
    holdStagedIdentity(npub);
    setState(() {
      _selectedMembers.add(npub);
      _stagedNpubs.add(npub);
      _memberStatus[npub] = ValidationStatus.validating;
    });
    _validateMember(npub);
  }

  void _onMemberRemoved(String npub) {
    releaseStagedIdentity(npub);
    setState(() {
      _selectedMembers.remove(npub);
      _stagedNpubs.remove(npub);
      _memberStatus.remove(npub);
      _memberKeyPackages.remove(npub);
      _memberErrors.remove(npub);
      _retryable.remove(npub);
    });
  }

  void _clearAll() {
    releaseAllStagedIdentities();
    setState(() {
      _selectedMembers.clear();
      _stagedNpubs.clear();
      _memberStatus.clear();
      _memberKeyPackages.clear();
      _memberErrors.clear();
      _retryable.clear();
    });
  }

  Future<void> _validateMember(String npub) async {
    final relayService = ref.read(relayServiceProvider);
    try {
      // Chosen for THIS circle: a package it cannot admit is never preferred
      // to one it can.
      final keyPackage = await relayService.fetchKeyPackage(
        npub,
        mlsGroupId: widget.circle.mlsGroupId,
      );
      if (!mounted || !_selectedMembers.contains(npub)) return;
      final l10n = AppLocalizations.of(context);

      if (keyPackage == null) {
        // Someone who set up Haven a moment ago is findable a moment later.
        setState(() {
          _memberStatus[npub] = ValidationStatus.invalid;
          _memberErrors[npub] = l10n.memberLookupNotFound;
          _retryable.add(npub);
        });
        return;
      }

      // MDK's own admission check for THIS circle decides, so a person this
      // page admits is one the invite will accept. Checked BEFORE the
      // already-in-circle exclusion: an older Haven is blocked regardless of
      // membership overlap.
      final admission = await ref
          .read(circleServiceProvider)
          .checkMemberKeyPackage(
            keyPackageJson: keyPackage.eventJson,
            mlsGroupId: widget.circle.mlsGroupId,
          );
      if (admission != KeyPackageAdmission.admissible) {
        if (mounted && _selectedMembers.contains(npub)) {
          setState(() {
            if (admission == KeyPackageAdmission.needsUpdate) {
              _memberStatus[npub] = ValidationStatus.needsUpdate;
              _memberErrors[npub] = l10n.pendingMemberNeedsUpdate;
              _retryable.add(npub);
            } else {
              _memberStatus[npub] = ValidationStatus.invalid;
              _memberErrors[npub] = l10n.memberKeyPackageStale;
              _retryable.add(npub);
            }
          });
        }
        return;
      }

      // Exclude members who are already in this circle.
      // The KeyPackage event JSON carries the member's hex pubkey; compare
      // against circle.members[].pubkey (also hex). Do not compare npub↔hex
      // directly — the picker works in npub space.
      try {
        final eventMap =
            jsonDecode(keyPackage.eventJson) as Map<String, dynamic>;
        final hex = eventMap['pubkey'] as String;
        if (widget.circle.members.any((m) => m.pubkey == hex)) {
          if (mounted && _selectedMembers.contains(npub)) {
            setState(() {
              _memberStatus[npub] = ValidationStatus.invalid;
              _memberErrors[npub] = l10n.addMemberAlreadyInCircle;
            });
          }
          return;
        }
      } on Object catch (_) {
        // JSON parse failure — skip the exclusion check, do not crash.
      }

      if (mounted && _selectedMembers.contains(npub)) {
        setState(() {
          _memberStatus[npub] = ValidationStatus.valid;
          _memberKeyPackages[npub] = keyPackage;
          _retryable.remove(npub);
        });
      }
    } on RelayServiceException catch (e) {
      debugPrint(
        'Relay error fetching KeyPackage for member: ${e.runtimeType}',
      );
      if (!mounted || !_selectedMembers.contains(npub)) return;
      final l10n = AppLocalizations.of(context);
      setState(() {
        _memberStatus[npub] = ValidationStatus.invalid;
        _memberErrors[npub] = l10n.memberLookupIncomplete;
        _retryable.add(npub);
      });
    } on Object catch (e) {
      debugPrint('Unexpected error fetching KeyPackage: ${e.runtimeType}');
      if (!mounted || !_selectedMembers.contains(npub)) return;
      final l10n = AppLocalizations.of(context);
      setState(() {
        _memberStatus[npub] = ValidationStatus.invalid;
        _memberErrors[npub] = l10n.createCircleSomethingWentWrong;
        _retryable.add(npub);
      });
    }
  }

  void _retryMember(String npub) {
    setState(() {
      _memberStatus[npub] = ValidationStatus.validating;
      _memberErrors.remove(npub);
      _retryable.remove(npub);
    });
    _validateMember(npub);
  }

  Future<void> _openQrScanner() async {
    final result = await Navigator.push<String>(
      context,
      MaterialPageRoute(builder: (context) => const QrScannerPage()),
    );

    if (result != null && mounted) {
      final l10n = AppLocalizations.of(context);
      final npub = NpubValidator.extract(result);
      if (npub == null) {
        ScaffoldMessenger.of(
          context,
        ).showSnackBar(SnackBar(content: Text(l10n.createCircleNoIdInQr)));
        return;
      }
      // A scanned code is an entry, so it answers to the same three refusals
      // as a typed one: scanning your own QR code must not stage you either.
      final refusal = memberPickRefusalMessage(l10n, _entryStateFor(npub));
      if (refusal != null) {
        ScaffoldMessenger.of(
          context,
        ).showSnackBar(SnackBar(content: Text(refusal)));
        return;
      }
      _onMemberAdded(npub);
    }
  }

  Future<void> _onAddMembers() async {
    final keyPackages = _selectedMembers
        .where(_memberKeyPackages.containsKey)
        .map((npub) => _memberKeyPackages[npub]!)
        .toList();

    if (keyPackages.isEmpty) return;

    final l10n = AppLocalizations.of(context);

    setState(() => _isAdding = true);
    // Captured before the await: leaving the page mid-add must not drop the
    // outcome, which the root messenger and navigator can still report.
    final container = ProviderScope.containerOf(context, listen: false);
    final messenger = ScaffoldMessenger.of(context);
    final navigator = Navigator.of(context);
    final navigatorContext = navigator.context;
    final view = View.of(context);
    final direction = Directionality.of(context);
    // Shown with the circle's name isolated, and spoken with it raw: a screen
    // reader would read the isolate marks aloud.
    void report(String shown, String spoken) {
      messenger.showSnackBar(longMessageSnackBar(navigatorContext, shown));
      // A SnackBar is not a live region.
      unawaited(SemanticsService.sendAnnouncement(view, spoken, direction));
    }

    void refused() {
      if (mounted) setState(() => _isAdding = false);
      messenger.showSnackBar(SnackBar(content: Text(l10n.addMemberError)));
    }

    try {
      final result = await container
          .read(circleServiceProvider)
          .addMember(
            mlsGroupId: widget.circle.mlsGroupId,
            memberKeyPackages: keyPackages,
          );
      // Not made: the existing error copy, and "try again" is honest.
      if (result.delivery == ChangeDelivery.rejected) {
        refused();
        return;
      }

      container
        ..invalidate(circlesProvider)
        ..invalidate(memberLocationsProvider);
      // Made, so the new members join the union a profile refresh asks for —
      // including while the invite still awaits its relays.
      triggerProfileRefreshIn(container, maxAge: profileInteractiveMaxAge);

      if (result.delivery == ChangeDelivery.awaitingRelays) {
        // Never an error: the commit is staged and sent again until a relay
        // takes it. The circle's sharing card says so at once, since the
        // user's own action made the hold.
        container
            .read(sharingHealthProvider.notifier)
            .recordDeferredSend(sharingCircleKey(widget.circle), byUser: true);
        if (mounted) navigator.pop(AddMemberPageResult.awaiting);
        return;
      }

      container
          .read(joinWatcherProvider.notifier)
          .startAdminWatch(widget.circle.mlsGroupId);

      // Isolated: a joined circle's name is the inviter's, and a
      // right-to-left one must not reorder the sentence around it.
      final rawName = widget.circle.displayName;
      final circleName = bidiIsolate(rawName);
      if (!navigatorContext.mounted) return;
      final AddMemberPageResult outcome;
      if (result.welcomeTooLarge) {
        // First: adding that person again as things stand would end the same.
        report(l10n.changeNoteWelcomeTooLarge, l10n.changeNoteWelcomeTooLarge);
        outcome = AddMemberPageResult.partial;
      } else if (result.reinviteOwed) {
        // Applied with no Welcome left to deliver: the copy's remedy (remove
        // them and add them again) is the one that works.
        report(
          l10n.addMemberReinviteNeeded(circleName),
          l10n.addMemberReinviteNeeded(rawName),
        );
        outcome = AddMemberPageResult.partial;
      } else if (result.welcomesDelivered == result.welcomesTotal) {
        messenger.showSnackBar(
          SnackBar(
            content: Text(
              l10n.addMemberSentToCircle(result.welcomesTotal, circleName),
            ),
          ),
        );
        outcome = AddMemberPageResult.done;
      } else {
        // The rest are sent again by the driver, for up to 95 hours: "sent so
        // far", never "sent".
        report(
          l10n.addMemberSentSoFar(
            result.welcomesDelivered,
            result.welcomesTotal,
            circleName,
          ),
          l10n.addMemberSentSoFar(
            result.welcomesDelivered,
            result.welcomesTotal,
            rawName,
          ),
        );
        outcome = AddMemberPageResult.partial;
      }

      if (mounted) navigator.pop(outcome);
    } on CircleInviteesUnreachableException catch (_) {
      // Nothing was made: the remedy is the invitee's, not a retry as is.
      debugPrint('[AddMember] Invitee unreachable');
      if (mounted) setState(() => _isAdding = false);
      messenger.showSnackBar(
        longMessageSnackBar(
          navigatorContext,
          l10n.memberCannotReceiveInvitations,
          error: true,
        ),
      );
    } on CircleFullException catch (_) {
      // Nothing was made, and asking again as it stands is refused the same
      // way: no retry is offered. Fewer people can help only when there were
      // several.
      debugPrint('[AddMember] Circle full');
      if (mounted) setState(() => _isAdding = false);
      messenger.showSnackBar(
        longMessageSnackBar(
          navigatorContext,
          keyPackages.length == 1
              ? l10n.addMemberCircleFull
              : l10n.addMemberCircleFullSeveral,
          error: true,
        ),
      );
    } on CircleServiceException catch (_) {
      debugPrint('[AddMember] Service error');
      refused();
    } on Object catch (_) {
      debugPrint('[AddMember] Unexpected error');
      refused();
    }
  }
}
