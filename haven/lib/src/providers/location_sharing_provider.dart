/// Providers for location sharing state.
///
/// Provides reactive access to member locations for the selected circle
/// and periodic publishing/polling of location data.
library;

import 'package:flutter/foundation.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import 'package:haven/src/constants/feature_flags.dart';
import 'package:haven/src/constants/location.dart';
import 'package:haven/src/providers/background_location_provider.dart';
import 'package:haven/src/providers/circles_provider.dart';
import 'package:haven/src/providers/identity_provider.dart';
import 'package:haven/src/providers/live_sync_provider.dart';
import 'package:haven/src/providers/location_publish_scheduler_provider.dart';
import 'package:haven/src/providers/service_providers.dart';
import 'package:haven/src/providers/sharing_health_provider.dart';
import 'package:haven/src/services/circle_service.dart';
import 'package:haven/src/services/location_sharing_service.dart';
import 'package:haven/src/services/mls_session_handover.dart' show appIsResumed;
import 'package:haven/src/services/profile_service.dart';
import 'package:haven/src/services/publish_stagger.dart';
import 'package:haven/src/utils/log_alias.dart';
import 'package:haven/src/utils/member_display.dart';
import 'package:shared_preferences/shared_preferences.dart';

/// Provider for member locations in the currently selected circle.
///
/// Re-evaluates when the selected circle changes or when invalidated.
/// Returns an empty list if no circle is selected or the user hasn't
/// accepted membership.
final memberLocationsProvider = FutureProvider<List<MemberLocation>>((
  ref,
) async {
  final circle = ref.watch(selectedCircleProvider);
  if (circle == null) {
    debugPrint('[LocationFetch] No circle selected');
    return [];
  }
  if (circle.membershipStatus != MembershipStatus.accepted) {
    // log-scan-ok: MembershipStatus enum variant, not a circle identifier
    debugPrint(
      '[LocationFetch] Circle not accepted (status=${circle.membershipStatus})',
    );
    return [];
  }

  final identity = await ref.read(identityProvider.future);

  debugPrint(
    '[LocationFetch] Fetching locations '
    '(${magnitudeBucket(circle.relays.length)} relays)',
  );

  final service = ref.read(locationSharingServiceProvider);

  // When the live-sync engine drives receive, read the in-memory cache ONLY (no
  // network poll). Stream-pushed locations already landed in the cache via
  // `ingestStreamedLocation`; the engine's Location/GroupUpdate events invalidate
  // this provider, which re-reads here. (A GroupUpdate reconciles the roster —
  // evicting departed members — before invalidating, so the map drops leavers.)
  //
  // This provider watches only the SELECTED circle, so a stream push for a
  // NON-selected circle writes the cache but does not re-render now; the location
  // is surfaced from the (already-populated) cache when the user switches to that
  // circle — nothing is lost, it just displays on circle-switch.
  final profileService = ref.read(profileServiceProvider);

  if (liveSyncEnabled) {
    final cached = _onRoster(await service.cachedLocations(circle), circle);
    final filtered = identity == null
        ? cached
        : cached.where((loc) => loc.pubkey != identity.pubkeyHex).toList();
    return _withEffectiveNames(filtered, profileService);
  }

  try {
    final result = await service.fetchMemberLocations(circle: circle);

    // When an MLS commit/proposal was processed (e.g., new member joined),
    // refresh the circle list so selectedCircleProvider picks up the
    // updated member roster on the next evaluation.
    if (result.groupUpdated) {
      // log-scan-ok: groupUpdated is a bool, not a group identifier
      debugPrint(
        '[LocationFetch] Refreshing circles (groupUpdated=${result.groupUpdated})',
      );
      ref.invalidate(circlesProvider);
    }

    // Exclude the current user's own location — it is already shown
    // from on-device GPS via UserLocationMarker.
    final locations = _onRoster(result.locations, circle);
    final otherMembers = identity == null
        ? locations
        : locations.where((loc) => loc.pubkey != identity.pubkeyHex).toList();
    debugPrint(
      '[LocationFetch] Got ${magnitudeBucket(locations.length)} member '
      'location(s), showing ${magnitudeBucket(otherMembers.length)} '
      '(excluding self)',
    );
    // Awaited inside the try so name resolution is covered by the fallback
    // below: returning the future un-awaited put it outside the catch, and a
    // failure there surfaced as a provider error instead of an empty map.
    return await _withEffectiveNames(otherMembers, profileService);
  } on Object catch (e) {
    debugPrint('[LocationFetch] FAILED: ${e.runtimeType}');
    return [];
  }
});

/// [locations] of members on [circle]'s roster only.
///
/// A removal the fanout driver applies after it answered "awaiting relays" is
/// learnt from the roster alone — nothing forgets the member's cached or
/// persisted location then — so the read holds what is shown to the roster.
/// A roster that was not read (empty: it always lists this device) filters
/// nothing.
List<MemberLocation> _onRoster(List<MemberLocation> locations, Circle circle) {
  if (circle.members.isEmpty) return locations;
  final roster = {for (final m in circle.members) m.pubkey.toLowerCase()};
  return [
    for (final l in locations)
      if (roster.contains(l.pubkey.toLowerCase())) l,
  ];
}

/// Attaches each member's effective display name (plan D6 / Flutter review
/// F4) to [MemberLocation.displayName], resolved **cache-only** —
/// [ProfileService.getCachedMemberProfiles] never touches the network — so
/// this 30s-poll/live-sync path never triggers a relay fetch merely by
/// rendering the map. A no-op (returns [locations] unchanged) when
/// [publicProfilesEnabled] is off, so no profile lookups happen at all in
/// that build.
///
/// ONE batch read for the whole emission, not one read per member: the
/// markers wait on this, and a per-member loop made them wait on one store
/// round trip (and a thumbnail decrypt this path then threw away) for every
/// person in the circle. Names still arrive WITH the markers — a marker is
/// never drawn first under its fallback and renamed a moment later.
///
/// The npub-fallback tier of [resolveEffectiveMemberName] is deliberately
/// unused here: a marker with no resolved name keeps `displayName == null`
/// so the existing pubkey-derived initials / generic semantics fallback in
/// `marker_metrics.dart` / `member_marker.dart` applies exactly as before —
/// markers have no npub to fall back to, only a hex pubkey. The member's own
/// `pubkey` is passed as the sentinel `npubFallback` purely to detect (via
/// equality) whether the resolver actually found a name, without
/// duplicating its precedence logic.
Future<List<MemberLocation>> _withEffectiveNames(
  List<MemberLocation> locations,
  ProfileService profileService,
) async {
  if (!publicProfilesEnabled || locations.isEmpty) return locations;

  // The batch read is documented never to throw. The catch stays anyway: a
  // failed name lookup must cost the names, never the markers — the same
  // degradation the per-member read had.
  var profiles = const <String, Profile>{};
  try {
    profiles = await profileService.getCachedMemberProfiles([
      for (final loc in locations) loc.pubkey,
    ]);
  } on Object catch (e) {
    debugPrint(
      '[LocationFetch] cached profile lookup failed: ${e.runtimeType}',
    );
  }

  return [
    for (final loc in locations)
      _withEffectiveName(
        loc,
        resolveEffectiveMemberName(
          localOverride: loc.displayName,
          // Keyed by the pubkey exactly as it was asked for — the same
          // exact-match the per-member read used, so no member gains or
          // loses a name through a letter-case difference.
          profile: profiles[loc.pubkey],
          npubFallback: loc.pubkey,
        ),
      ),
  ];
}

MemberLocation _withEffectiveName(MemberLocation loc, String name) =>
    name == loc.pubkey ? loc : loc.copyWith(displayName: name);

/// Publishes the user's current location to all accepted circles.
///
/// The one-shot "publish to every circle now" burst: cold start, app resume,
/// motion trigger, and the accept/create UI. (The recurring device cadence
/// belongs to `locationPublishSchedulerProvider`.) Returns the number of
/// circles published to.
///
/// ## Decorrelation (privacy)
///
/// The circles are published SEQUENTIALLY, in a CSPRNG order, with a CSPRNG
/// gap of more than one second before each one after the first
/// ([PublishStagger]). This used to be a `Future.wait` over every circle,
/// which put all N encrypts in the same wall-clock second — and because the
/// engine binds the outer kind-445 `created_at` to the inner event's
/// whole-second timestamp, that produced N events carrying a byte-identical
/// `created_at`. Exact equality inside a signed event links otherwise
/// unlinkable pseudonymous circles to one device for anyone holding those
/// events, including from different relays or from an archive.
///
/// This is the highest-frequency burst path there is — cold start
/// (`map_shell.dart`), every significant-motion trigger, and every resume more
/// than 30 s after the last one (`MapShell`'s resume debounce sits ABOVE its
/// invalidate, so a glance inside that window reaches nothing here) — and on
/// iOS it is ALSO the background publish path (iOS has no foreground service;
/// background publishes arrive through the motion trigger).
///
/// Freshness cost: the last circle in a burst publishes at most
/// `PublishStagger.maxSpreadFor(n)` later than the first, using the same GPS
/// fix — 30 s up to `kMaxCirclesPerBurst`, and growing by ~3 s per circle past
/// it, because this path is deliberately NOT capped. A one-shot is a "publish
/// to everyone NOW" promise (cold start, resume, motion, accept/create), so
/// deferring its tail would silently drop coverage with no next tick to pick
/// it up; the recurring burst can defer because another one is already
/// scheduled.
///
/// Two consequences of that, stated rather than assumed — and both are about
/// rosters `kMaxCirclesPerAccount` (10) refuses, so they bound the mechanism
/// rather than describing anything a user can reach. The fix stays inside
/// `kStreamPositionMaxAge` (168 s — the app's own bound on a publishable fix)
/// up to 56 circles. But the burst only finishes inside
/// `kLocationPublishOverlapGuard` (60 s) up to 20 circles: from 21 a one-shot
/// can still be publishing when the guard would allow the next one to begin.
/// What happens then is a SUPERSEDE rather than an interleave — every trigger
/// does `invalidate` + `read`, so the in-flight burst's `onDispose` sets
/// `superseded` and it stops at its next gap boundary, with the replacement
/// re-shuffling from the start. Two consequences, and they are the reason the
/// tail's cover past twenty circles is a probability and not a promise: the
/// abandoned burst never reaches its tail, and the one publish already awaiting
/// the FFI when the invalidate lands can still overlap the replacement's first
/// — bounded by the engine's session mutex rather than by this timing (Rule
/// 14), and costing interleaved `created_at` stamps rather than correctness.
final locationPublisherProvider = FutureProvider<int>((ref) async {
  debugPrint('[LocationPublish] Provider executing...');

  // A burst now spans tens of seconds, so it can outlive its own provider:
  // every trigger does `invalidate` + `read`, and the app can background
  // mid-burst. A superseded burst must stop rather than keep publishing
  // behind the one that replaced it.
  var superseded = false;
  ref.onDispose(() => superseded = true);

  final identity = await ref.read(identityProvider.future);
  if (identity == null) {
    debugPrint('[LocationPublish] No identity — skipping');
    return 0;
  }
  debugPrint('[LocationPublish] Identity loaded');

  // Do not trigger the OS location permission prompt until the user has seen
  // and accepted the in-app prominent disclosure (shown on the map screen).
  // The publisher runs on the same first frame as the map, so without this
  // gate it could prompt before the disclosure — violating Google Play's
  // "disclosure before collection" rule. Stays a no-op until the flag is set;
  // the map screen invalidates this provider once the user accepts.
  final prefs = await SharedPreferences.getInstance();
  if (!(prefs.getBool(kLocationDisclosureAcceptedKey) ?? false)) {
    debugPrint('[LocationPublish] Disclosure not accepted yet — skipping');
    return 0;
  }

  final service = ref.read(locationSharingServiceProvider);
  final circleService = ref.read(circleServiceProvider);
  final locationService = ref.read(locationServiceProvider);
  final gate = ref.read(backgroundSendsGateProvider);

  try {
    final position = await locationService.getCurrentLocation();
    debugPrint('[LocationPublish] GPS fix acquired');

    final circles = await circleService.getVisibleCircles();
    // Rule 8: only a circle live on this device's engine is published to.
    // Every other would be refused at the seal anyway; skipping it here
    // avoids a noisy per-tick deferral a retry of the publish cannot fix.
    final accepted = filterPublishEligibleCircles(circles);

    debugPrint(
      '[LocationPublish] ${magnitudeBucket(circles.length)} visible '
      'circle(s), ${magnitudeBucket(accepted.length)} accepted',
    );

    if (accepted.isEmpty) {
      debugPrint('[LocationPublish] No accepted circles to publish to');
      return 0;
    }

    // Publish to the accepted circles ONE AT A TIME, in a CSPRNG order, with a
    // CSPRNG gap of more than one second before each publish after the first.
    //
    // NEVER restore `Future.wait` here. Parallel dispatch puts every circle's
    // seal in the same wall-clock second, and the engine stamps
    // the outer kind-445 `created_at` from the inner event's whole-second
    // clock — so parallel dispatch is exactly the shared-`created_at` leak,
    // not merely a co-timing hint. The gap must exceed one second for the same
    // reason: sub-second jitter cannot move a whole-second stamp.
    final stagger = ref.read(locationPublishStaggerProvider);
    final order = stagger.shuffled(accepted);
    final gaps = stagger.sampleGaps(order.length);

    var published = 0;
    for (var i = 0; i < order.length; i++) {
      if (gaps[i] > Duration.zero) {
        await Future<void>.delayed(gaps[i]);
      }
      // The latch's token before the check, so an end of the background's
      // sends landing after it stops this one.
      final sendsEpoch = await gate.readEpoch();
      if (superseded) {
        debugPrint(
          '[LocationPublish] Burst superseded — stopping after '
          '${magnitudeBucket(published)}/${magnitudeBucket(order.length)} '
          'circle(s)',
        );
        break;
      }
      // Away from the user, only under the choice that lets this device
      // share there, read after the token.
      if (!appIsResumed() &&
          (sendsEpoch == null || !ref.read(backgroundSharingProvider))) {
        debugPrint('[LocationPublish] left behind — stopping');
        break;
      }
      final circle = order[i];
      debugPrint(
        '[LocationPublish] Encrypting '
        '(${magnitudeBucket(circle.relays.length)} relays)',
      );
      try {
        final outcome = await service.publishLocation(
          mlsGroupId: circle.mlsGroupId,
          nostrGroupId: circle.nostrGroupId,
          latitude: position.latitude,
          longitude: position.longitude,
          sendsEpoch: sendsEpoch,
        );
        // Switched, not cast: a variant added later must be a COMPILE error
        // here, not a runtime one on the publish path.
        final bool acked;
        switch (outcome) {
          case LocationPublishDeferred():
            // Not a publish verdict: the core held the circle's sends, so no
            // relay accepted or rejected anything.
            debugPrint('[LocationPublish] send held by the core');
            _recordDeferredSend(ref, circle);
            // NOT counted as published: `published` is what this burst
            // reports as delivered, and a held send delivered nothing.
            continue;
          case LocationPublishStopped():
            // Ended with the background's sends: no fault, nothing to retry.
            continue;
          case LocationPublishSent(acked: final a):
            acked = a;
        }
        // A send no relay took delivered nothing: told to the health model,
        // so a send plane cannot die without the user being told.
        _recordPublishOutcome(ref, circle, acked: acked);
        debugPrint('[LocationPublish] Published');
        published++;
      } on Object catch (_) {
        debugPrint('[LocationPublish] Publish failed for circle');
        _recordPublishOutcome(ref, circle, acked: false);
      }
    }

    return published;
  } on Object catch (e) {
    debugPrint('[LocationPublish] FAILED: ${e.runtimeType}');
    return 0;
  }
});

/// Feeds a deferred send to the sharing-health model.
///
/// Never throws, for the same reason [_recordPublishOutcome] does not.
void _recordDeferredSend(Ref ref, Circle circle) {
  try {
    ref
        .read(sharingHealthProvider.notifier)
        .recordDeferredSend(sharingCircleKey(circle));
  } on Object catch (e) {
    debugPrint('[LocationPublish] deferred record failed: ${e.runtimeType}');
  }
}

/// Feeds one publish verdict to the sharing-health model.
///
/// Never throws: this is diagnostics, and a failure to record must not be able
/// to abort the burst it is observing.
void _recordPublishOutcome(Ref ref, Circle circle, {required bool acked}) {
  try {
    ref
        .read(sharingHealthProvider.notifier)
        .recordPublishOutcome(sharingCircleKey(circle), acked: acked);
  } on Object catch (e) {
    debugPrint('[LocationPublish] health record failed: ${e.runtimeType}');
  }
}
