/// Riverpod providers for user-configurable relay preferences.
///
/// Exposes the user's three relay lists ([`inboxRelaysProvider`],
/// [`keyPackageRelaysProvider`], [`profileRelaysProvider`]) as
/// `AsyncNotifier`s so the UI can call mutation methods directly on the
/// notifier rather than juggling separate service + invalidate calls.
/// [`profileRelaysProvider`] is local-only policy (never published) — see
/// [`ProfileRelaysNotifier`] for how its notifier deliberately diverges from
/// the other two.
///
/// All notifiers self-heal: their `build()` calls
/// `seedDefaultsIfUnseeded` if the storage is empty, so upgrade users who
/// never went through onboarding still get a populated list on first
/// read.
library;

import 'dart:async';
import 'dart:typed_data';

import 'package:flutter/foundation.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:haven/src/constants/relays.dart';
import 'package:haven/src/providers/circles_provider.dart';
// Intentional 2-file import cycle with key_package_provider.dart: a relay
// add/remove must DRIVE the republish (read keyPackagePublisherProvider),
// not merely mark it dirty via a marker. Dart resolves the cycle fine —
// both providers are lazily initialised top-level finals — and the read is
// the same pattern every other republish call site uses.
import 'package:haven/src/providers/identity_provider.dart';
import 'package:haven/src/providers/key_package_provider.dart';
import 'package:haven/src/providers/service_providers.dart';
import 'package:haven/src/services/clock_skew_detector.dart' show ClockedSend;
import 'package:haven/src/services/fresh_secret.dart';
import 'package:haven/src/services/nostr_circle_service.dart';
import 'package:haven/src/services/nostr_relay_preferences_service.dart';
import 'package:haven/src/services/relay_preferences_service.dart';
import 'package:haven/src/services/relay_service.dart';
import 'package:haven/src/utils/relay_url_validator.dart';

/// Provides the [`RelayPreferencesService`] singleton.
///
/// Production binding goes through the existing [`circleServiceProvider`]'s
/// [`CircleManagerFfi`] handle — fetched at every call, never held — so all
/// relay-preference operations use the same authoritative SQLCipher
/// connection as the circle storage. Tests override this with a mock.
final relayPreferencesServiceProvider = FutureProvider<RelayPreferencesService>(
  (ref) async {
    final circleService = ref.read(circleServiceProvider);
    if (circleService is! NostrCircleService) {
      throw StateError(
        'relayPreferencesServiceProvider requires a NostrCircleService '
        'in production. In tests, override this provider with a mock.',
      );
    }
    // Opened up front so the toggles below are written, not skipped, and a
    // manager that cannot open fails this build — which
    // [retryFailedRelayLoads] drops.
    await circleService.getCircleManagerFfi();
    final service = NostrRelayPreferencesService(
      circleManagerFactory: circleService.getCircleManagerFfi,
    );
    // Publishing of kind 10050 / 10002 is always on. Force-enable the
    // underlying FFI toggle so the build path never returns suppressed.
    await forceEnablePublishToggles(service);
    return service;
  },
);

/// Relay categories the app is allowed to force-enable "publish" for.
///
/// Deliberately an explicit allowlist rather than `RelayCategory.values`:
/// [`RelayCategory.profile`] has no wire kind (it is local-only policy —
/// see its doc comment) and Rust's `setPublishRelayList` throws for it.
/// Iterating `RelayCategory.values` here would attempt — and only silently
/// swallow the failure of — the exact publish this design forbids; keeping
/// this as a positive list instead means a future local-only category can
/// never start being force-published just because it was added to the enum.
@visibleForTesting
const publishableRelayCategories = <RelayCategory>[
  RelayCategory.inbox,
  RelayCategory.keyPackage,
];

/// Force-enables the "publish relay list" toggle for every category in
/// [publishableRelayCategories].
///
/// Extracted out of [relayPreferencesServiceProvider] so the exclusion of
/// [RelayCategory.profile] is directly unit-testable against a mock,
/// without spinning up the real FFI-backed provider chain.
@visibleForTesting
Future<void> forceEnablePublishToggles(RelayPreferencesService service) async {
  for (final category in publishableRelayCategories) {
    try {
      await service.setPublishRelayList(category, value: true);
    } on Object catch (e) {
      debugPrint(
        'force-enable publish(${category.name}) failed (non-fatal): '
        '${e.runtimeType}',
      );
    }
  }
}

/// Common surface implemented by [InboxRelaysNotifier] and
/// [KeyPackageRelaysNotifier] so UI helpers can dispatch on
/// [RelayCategory] without losing static typing.
abstract interface class RelayCategoryNotifier {
  /// Adds a relay to this category.
  Future<void> addRelay(String url);

  /// Removes a relay from this category. Returns whether a row was
  /// actually removed.
  Future<bool> removeRelay(String url);

  /// Adds any missing default relays without removing custom entries.
  Future<void> restoreDefaults();

  /// Destructively resets the list to exactly the defaults.
  Future<void> wipeAndReset();
}

/// Best-effort two-plane removal hygiene for every relay a list edit drops,
/// by a removal or by a reset to the defaults.
///
/// Builds a NIP-09 deletion of the user's last relay-list event for [urls],
/// so those relays stop serving a list that may still name a private relay
/// the user is now keeping private, then hands its delivery and the dropped
/// relays' disconnect to [_deliverScrubThenDisconnect] without waiting.
///
/// Only the build is awaited, and the caller republishes the new list after
/// it: the deletion names the stale event and covers every list of its kind
/// dated at or before it, and its build records its date as the floor the new
/// list is dated after, so a relay holding both keeps the new list. Its
/// delivery runs up to the publish ladder's
/// ~49 s against an unreachable relay — the usual reason to drop one — and
/// waiting for it would hold the edit's confirmation and keep the kept
/// relays serving the old list, naming the dropped relay, all that time.
/// Never throws: an edit must not be blocked by a relay that ignores NIP-09
/// or is unreachable; the corrected list on the kept relays still reflects
/// the truth globally via its newer `created_at`.
Future<void> _retireDroppedRelays(
  Ref ref,
  RelayCategory category,
  List<String> urls,
) async {
  if (urls.isEmpty) return;
  // What the relays blamed on the clock may have come from one dropped here,
  // and the kept ones may take nothing new; the republish that follows raises
  // it again where one of those still refuses.
  final sent = switch (category) {
    RelayCategory.inbox => const [ClockedSend.inboxRelayList],
    RelayCategory.keyPackage => const [
      ClockedSend.keyPackageRelayList,
      ClockedSend.keyPackage,
    ],
    RelayCategory.profile => const <ClockedSend>[],
  };
  for (final send in sent) {
    ref.read(clockSkewDetectorProvider).withdrawComplaint(send);
  }
  final relayService = ref.read(relayServiceProvider);
  RelayPreferencesService? service;
  String? deletion;
  var targets = const <String>[];
  // Zeroed on every exit path (success, early return, catch) — mirrors the
  // secret-lifetime convention in key_package_provider / background_location_task
  // (Security Rule #9: minimize the lifetime of the Dart heap copy).
  Uint8List? secretBuffer;
  try {
    final opened = await ref.read(relayPreferencesServiceProvider.future);
    service = opened;
    final identityNotifier = ref.read(identityNotifierProvider.notifier);
    secretBuffer = takeSecretOwnership(await identityNotifier.getSecretBytes());
    final scrub = await opened.buildRelayRemovalScrub(
      identitySecretBytes: secretBuffer,
      category: category,
      droppedRelays: urls,
    );
    if (!scrub.suppressed && scrub.targets.isNotEmpty) {
      deletion = scrub.deletionEventJson;
      targets = scrub.targets;
    }
  } on Object catch (e) {
    debugPrint('Relay removal scrub failed (best-effort): ${e.runtimeType}');
  } finally {
    secretBuffer?.fillRange(0, secretBuffer.length, 0);
  }
  final retirement = _deliverScrubThenDisconnect(
    relayService,
    service,
    deletion,
    targets,
    urls,
  );
  _retirementsInFlight.add(retirement);
  unawaited(
    retirement.whenComplete(() => _retirementsInFlight.remove(retirement)),
  );
}

/// Every [_deliverScrubThenDisconnect] still running, process-wide.
final Set<Future<void>> _retirementsInFlight = {};

/// Completes once every dropped relay's retirement started so far — its
/// deletion's delivery, then its disconnect — has ended.
@visibleForTesting
Future<void> droppedRelaysRetired() => Future.wait(_retirementsInFlight);

/// Publishes [deletion] to [targets], then disconnects each of [dropped] that
/// is on neither published list by then and is no lookup relay. Never throws.
///
/// Detached from the edit, so it is handed what it needs and never a `Ref`:
/// the notifier that started it may be disposed before it ends.
///
/// The disconnect waits for the publish to settle, so the deletion can still
/// be delivered. A relay the user put back on either list meanwhile keeps its
/// socket, and so does one dropped from one list but still on the other, or
/// one that is a lookup relay, which the republish of both lists is also sent
/// to: the pool would redial it on that list's next use or the next lookup
/// (`register_publish_relays`), and a late teardown can cut a send or a read
/// in flight to it. When the lists cannot be read, every dropped relay but a
/// lookup relay is disconnected, as before the re-check; a relay re-added
/// meanwhile is then redialed on next use.
Future<void> _deliverScrubThenDisconnect(
  RelayService relayService,
  RelayPreferencesService? service,
  String? deletion,
  List<String> targets,
  List<String> dropped,
) async {
  if (deletion != null) {
    try {
      await relayService.publishEvent(eventJson: deletion, relays: targets);
    } on Object catch (e) {
      debugPrint('Relay removal scrub failed (best-effort): ${e.runtimeType}');
    }
  }
  final kept = <String>{};
  try {
    for (final category in publishableRelayCategories) {
      for (final url in await service?.listRelays(category) ?? <String>[]) {
        kept.add(normalizeRelayUrlForComparison(url));
      }
    }
  } on Object catch (_) {
    // The production service logs its own failure, by type.
    kept.clear();
  }
  kept.addAll(discoveryRelays.map(normalizeRelayUrlForComparison));
  for (final url in dropped) {
    // Never rethrows, by its contract.
    if (!kept.contains(normalizeRelayUrlForComparison(url))) {
      await relayService.disconnectRelay(url);
    }
  }
}

/// Resets [category] to exactly its defaults, and returns the list it now
/// holds and the relays the reset dropped.
Future<(List<String>, List<String>)> _wipeAndResetDefaults(
  RelayPreferencesService service,
  RelayCategory category,
) async {
  final before = await service.listRelays(category);
  await service.wipeAndResetDefaults(category);
  final after = await service.listRelays(category);
  return (
    after,
    [
      for (final url in before)
        if (!after.contains(url)) url,
    ],
  );
}

/// Notifier for the user's Inbox (kind 10050) relay list.
class InboxRelaysNotifier extends AsyncNotifier<List<String>>
    implements RelayCategoryNotifier {
  @override
  Future<List<String>> build() async {
    // Watched, so a rebuilt service rebuilds this list — including a build
    // still awaiting the service's earlier failure (all three lists).
    final service = await ref.watch(relayPreferencesServiceProvider.future);
    var list = await service.listRelays(RelayCategory.inbox);
    // Self-heal: cover upgrade users who never went through onboarding.
    // If seeding fails (e.g., a transient SQLite lock at startup), we
    // fall back to the compile-time default constant rather than
    // entering AsyncError. Without the fallback, a single hiccup
    // strands the relay settings page in an error state for the rest
    // of the session — there is no automatic retry.
    if (list.isEmpty) {
      try {
        await service.seedDefaultsIfUnseeded();
        list = await service.listRelays(RelayCategory.inbox);
      } on Object catch (e) {
        debugPrint('Inbox seed failed (using fallback): ${e.runtimeType}');
        list = List<String>.from(fallbackDefaultInboxRelays);
      }
    }
    return list;
  }

  /// Adds a relay and refreshes downstream state.
  ///
  /// Throws [`RelayValidationError`] for malformed URLs.
  @override
  Future<void> addRelay(String url) async {
    final service = await ref.read(relayPreferencesServiceProvider.future);
    await service.addRelay(RelayCategory.inbox, url);
    state = AsyncValue.data(await service.listRelays(RelayCategory.inbox));
    _invalidateDownstream();
  }

  /// Removes a relay and refreshes downstream state. Returns whether a
  /// row was actually removed.
  ///
  /// Throws [`RelayValidationError`] when the URL is invalid OR when
  /// removal would leave the category empty.
  @override
  Future<bool> removeRelay(String url) async {
    final service = await ref.read(relayPreferencesServiceProvider.future);
    final removed = await service.removeRelay(RelayCategory.inbox, url);
    state = AsyncValue.data(await service.listRelays(RelayCategory.inbox));
    if (removed) {
      await _retireDroppedRelays(ref, RelayCategory.inbox, [url]);
    }
    _invalidateDownstream();
    return removed;
  }

  /// Adds any missing default relays without removing the user's
  /// custom ones.
  @override
  Future<void> restoreDefaults() async {
    final service = await ref.read(relayPreferencesServiceProvider.future);
    await service.restoreDefaults(RelayCategory.inbox);
    state = AsyncValue.data(await service.listRelays(RelayCategory.inbox));
    _invalidateDownstream();
  }

  /// Destructively resets the list to exactly the default set. UI MUST
  /// gate behind a confirmation dialog.
  @override
  Future<void> wipeAndReset() async {
    final service = await ref.read(relayPreferencesServiceProvider.future);
    final (list, dropped) = await _wipeAndResetDefaults(
      service,
      RelayCategory.inbox,
    );
    state = AsyncValue.data(list);
    await _retireDroppedRelays(ref, RelayCategory.inbox, dropped);
    _invalidateDownstream();
  }

  /// Invalidates every other provider that depends on the inbox list.
  void _invalidateDownstream() {
    // Inbox affects the gift-wrap polling target list.
    // KeyPackage publisher also publishes kind 10050 (inbox relay list)
    // — see `_publishRelayListIfEnabled` in `key_package_provider.dart`
    // — so inbox-list mutations must republish it too. Bumping the
    // marker ALONE is not enough: `keyPackagePublisherProvider` is a
    // listener-less FutureProvider, so a marker change only marks it dirty;
    // the trailing `read` is what actually drives the rebuild that
    // republishes kind 30443/10002/10050 to the updated relay set. Every
    // other republish call site (map_shell, invitation_card,
    // name_circle_page, onboarding) pairs the invalidate with a read for
    // the same reason; without the read, an added inbox relay would not be
    // advertised (no kind 10050 republish) until the next app resume.
    _bumpMarkers(ref, [
      invitationInvalidatorProvider,
      keyPackagePublisherInvalidatorProvider,
    ]);
    ref.read(keyPackagePublisherProvider);
  }
}

/// Notifier for the user's `KeyPackage` (kind 10002) relay list.
class KeyPackageRelaysNotifier extends AsyncNotifier<List<String>>
    implements RelayCategoryNotifier {
  @override
  Future<List<String>> build() async {
    final service = await ref.watch(relayPreferencesServiceProvider.future);
    var list = await service.listRelays(RelayCategory.keyPackage);
    // Self-heal: cover upgrade users; fall back to compile-time defaults
    // on storage failure rather than stranding the UI in AsyncError.
    if (list.isEmpty) {
      try {
        await service.seedDefaultsIfUnseeded();
        list = await service.listRelays(RelayCategory.keyPackage);
      } on Object catch (e) {
        debugPrint('KP seed failed (using fallback): ${e.runtimeType}');
        list = List<String>.from(fallbackDefaultRelays);
      }
    }
    return list;
  }

  /// Adds a relay and refreshes downstream state.
  @override
  Future<void> addRelay(String url) async {
    final service = await ref.read(relayPreferencesServiceProvider.future);
    await service.addRelay(RelayCategory.keyPackage, url);
    state = AsyncValue.data(await service.listRelays(RelayCategory.keyPackage));
    _invalidateDownstream();
  }

  /// Removes a relay and refreshes downstream state.
  @override
  Future<bool> removeRelay(String url) async {
    final service = await ref.read(relayPreferencesServiceProvider.future);
    final removed = await service.removeRelay(RelayCategory.keyPackage, url);
    state = AsyncValue.data(await service.listRelays(RelayCategory.keyPackage));
    if (removed) {
      await _retireDroppedRelays(ref, RelayCategory.keyPackage, [url]);
    }
    _invalidateDownstream();
    return removed;
  }

  /// Adds any missing default relays without removing custom ones.
  @override
  Future<void> restoreDefaults() async {
    final service = await ref.read(relayPreferencesServiceProvider.future);
    await service.restoreDefaults(RelayCategory.keyPackage);
    state = AsyncValue.data(await service.listRelays(RelayCategory.keyPackage));
    _invalidateDownstream();
  }

  /// Destructively resets the list. UI MUST gate behind a dialog.
  @override
  Future<void> wipeAndReset() async {
    final service = await ref.read(relayPreferencesServiceProvider.future);
    final (list, dropped) = await _wipeAndResetDefaults(
      service,
      RelayCategory.keyPackage,
    );
    state = AsyncValue.data(list);
    await _retireDroppedRelays(ref, RelayCategory.keyPackage, dropped);
    _invalidateDownstream();
  }

  void _invalidateDownstream() {
    // KeyPackage list changes affect the kind 30443/10002 publisher.
    // Bumping the marker ALONE is not enough: keyPackagePublisher
    // Provider is a listener-less FutureProvider, so a marker change only
    // marks it dirty; the trailing `read` is what actually drives the
    // rebuild that republishes the KeyPackage (30443) and its relay list
    // (10002) to the updated relay set — matching every other republish
    // call site. Without the read, an added KeyPackage relay would not
    // receive the user's KeyPackage until the next app resume.
    _bumpMarkers(ref, [keyPackagePublisherInvalidatorProvider]);
    ref.read(keyPackagePublisherProvider);
  }
}

/// Notifier for the user's Profile-plane (kind-0 lookup/publish) relay list.
///
/// DIVERGES from [InboxRelaysNotifier]/[KeyPackageRelaysNotifier] in ways
/// that matter for the profile/location plane split, not just code shape:
///
/// * Never calls `buildRelayListPublish` / `buildUnpublishRelayList` /
///   `recordPublishedRelayList` / `buildRelayRemovalScrub`. The profile
///   category has no publishable form (Rust throws for it) — there is no
///   relay-list event to build, publish, record, or scrub.
/// * [addRelay] / [removeRelay] are pure local storage writes: no relay-list
///   event is ever built or published for this category, so there is
///   nothing to invalidate `keyPackagePublisherProvider` for — doing so
///   would republish kind 30443/10002/10050 for a change that has nothing
///   to do with any of those lists. Unlike the other two notifiers, this
///   class therefore has no `_invalidateDownstream` step: nothing else
///   currently watches the profile category (`relayStatusProvider` watches
///   only the inbox + KeyPackage lists), and `state = AsyncValue.data(...)`
///   already drives this list's own UI rebuild.
/// * [removeRelay] and [wipeAndReset] do NOT run the two-plane NIP-09
///   removal scrub — that scrub exists to clean up a *published* list's
///   stale copy on a dropped relay, and the profile list is never published
///   anywhere to begin with.
/// * Neither calls `RelayService.disconnectRelay` — profile
///   lookups/publishes go through a throwaway per-call relay connection
///   (`CircleManagerFfi`'s profile methods), not the persistent
///   `nostr_sdk::Client` the Inbox/KeyPackage categories ride, so there is
///   no long-lived socket to tear down.
class ProfileRelaysNotifier extends AsyncNotifier<List<String>>
    implements RelayCategoryNotifier {
  @override
  Future<List<String>> build() async {
    final service = await ref.watch(relayPreferencesServiceProvider.future);
    var list = await service.listRelays(RelayCategory.profile);
    // Self-heal: cover upgrade users who never went through onboarding. On a
    // transient seed failure, fall back to the PROFILE-PLANE compile-time
    // defaults — never `fallbackDefaultRelays` (the account/location-plane
    // list), which would silently reintroduce cross-plane contamination
    // into the very fallback meant to keep the UI usable.
    if (list.isEmpty) {
      try {
        await service.seedDefaultsIfUnseeded();
        list = await service.listRelays(RelayCategory.profile);
      } on Object catch (e) {
        debugPrint('Profile seed failed (using fallback): ${e.runtimeType}');
        list = List<String>.from(fallbackDefaultProfileRelays);
      }
    }
    return list;
  }

  /// Adds a relay and refreshes state.
  ///
  /// Throws [`RelayValidationError`] for malformed URLs. Advisory-only:
  /// succeeds even for a relay already flagged by
  /// [profileRelayContaminationProvider] — the user may have no
  /// uncontaminated alternative, and adding a relay to the profile plane
  /// must never be blocked by a warning.
  @override
  Future<void> addRelay(String url) async {
    final service = await ref.read(relayPreferencesServiceProvider.future);
    await service.addRelay(RelayCategory.profile, url);
    state = AsyncValue.data(await service.listRelays(RelayCategory.profile));
  }

  /// Removes a relay and refreshes state. Returns whether a row was
  /// actually removed. See the class doc for why this skips the scrub and
  /// disconnect steps [InboxRelaysNotifier]/[KeyPackageRelaysNotifier] run.
  @override
  Future<bool> removeRelay(String url) async {
    final service = await ref.read(relayPreferencesServiceProvider.future);
    final removed = await service.removeRelay(RelayCategory.profile, url);
    state = AsyncValue.data(await service.listRelays(RelayCategory.profile));
    return removed;
  }

  /// Adds back any missing curated-pool entries without removing the
  /// user's custom additions.
  @override
  Future<void> restoreDefaults() async {
    final service = await ref.read(relayPreferencesServiceProvider.future);
    await service.restoreDefaults(RelayCategory.profile);
    state = AsyncValue.data(await service.listRelays(RelayCategory.profile));
  }

  /// Destructively resets the list to exactly the curated profile pool. UI
  /// MUST gate behind a confirmation dialog.
  @override
  Future<void> wipeAndReset() async {
    final service = await ref.read(relayPreferencesServiceProvider.future);
    await service.wipeAndResetDefaults(RelayCategory.profile);
    state = AsyncValue.data(await service.listRelays(RelayCategory.profile));
  }
}

/// User's Inbox (kind 10050) relay list.
final inboxRelaysProvider =
    AsyncNotifierProvider<InboxRelaysNotifier, List<String>>(
      InboxRelaysNotifier.new,
    );

/// User's `KeyPackage` (kind 10002) relay list.
final keyPackageRelaysProvider =
    AsyncNotifierProvider<KeyPackageRelaysNotifier, List<String>>(
      KeyPackageRelaysNotifier.new,
    );

/// User's Profile-plane (kind-0 lookup/publish) relay list.
///
/// **Local-only policy** — never published, structurally disjoint from
/// [inboxRelaysProvider] / [keyPackageRelaysProvider]'s relays. See
/// [ProfileRelaysNotifier] and [RelayCategory.profile].
final profileRelaysProvider =
    AsyncNotifierProvider<ProfileRelaysNotifier, List<String>>(
      ProfileRelaysNotifier.new,
    );

/// Relays that already carry this account's location-plane traffic, and are
/// therefore excluded from real profile lookups by the Rust contamination
/// ledger.
///
/// Mirrors the ledger's write sites, one Dart source per Rust
/// `ContaminationSource`:
///
/// * `CircleRouting` — every circle's own kind-445 relay set
///   ([circlesProvider]);
/// * `Inbox` — the Welcome-delivery inbox list (kind 10050,
///   [inboxRelaysProvider]);
/// * `KeyPackage` — the KeyPackage list (kind 30443 plus its kind-10002
///   advertisement, [keyPackageRelaysProvider]);
/// * `Discovery` — the discovery (lookup) plane ([discoveryRelays]), which
///   serves this account's `KeyPackage` / NIP-65 lookups of *other* users and
///   holds the copy of its own relay lists (owner decision OD-B,
///   2026-11-12).
///   "This IP asked for pubkey X's KeyPackage" is a stronger co-membership
///   signal than a kind-0 lookup, which is why Rust records it.
///
/// **Advisory only.** Backs the Profile section's per-row contamination
/// warning: a Profile relay whose URL is in this set has already seen this
/// account's encrypted circle traffic, gift wraps or pre-invitation lookups,
/// so adding it to the profile plane too lets that relay's operator join
/// "who this account shares location with" against "whose profile this
/// account looks up" — the exact correlation the profile/location plane
/// split exists to prevent. This provider only ever informs; it never blocks
/// adding or keeping such a relay in [ProfileRelaysNotifier] — the user may
/// have no uncontaminated alternative.
///
/// Deliberately does NOT read the Rust contamination ledger
/// ([`CircleManagerFfi.profilePoolStatus`]'s `excluded` count): that ledger
/// is append-only/historical and — by design — never lets a relay URL cross
/// the FFI boundary (see `ProfilePoolStatusFfi`'s doc), so it cannot back a
/// per-row UI. This provider is therefore a live, Dart-side APPROXIMATION,
/// and it under-warns in exactly two ways:
///
/// 1. **Historical.** A relay that carried this account's traffic in the
///    past but has since been removed from every list above still has a
///    ledger row (contamination is permanent) and no warning here.
/// 2. **Welcome-cascade relays** (`ContaminationSource::Welcome`). The
///    cascade resolves each invitee's delivery relays at send time from
///    *their* inbox / NIP-65 lists and persists the result in no list Dart
///    can read, so there is nothing to union in. This one is unfixable on
///    the Dart side without a new FFI surface that would have to emit relay
///    URLs the ledger deliberately never exports.
///
/// Both asymmetries are safe — they can only under-warn, never over-block —
/// and neither contradicts the fail-closed Rust ledger, which keeps
/// excluding a contaminated relay from real profile lookups regardless of
/// what this provider displays.
///
/// Memoized by Riverpod's `Provider` (recomputed only when [circlesProvider],
/// [inboxRelaysProvider] or [keyPackageRelaysProvider] change, not on every
/// widget build). [discoveryRelays] is not watched because it is a process
/// constant (a shipped list plus an install-once debug override), exactly as
/// on the Rust side.
final profileRelayContaminationProvider = Provider<Set<String>>((ref) {
  final circles = ref.watch(circlesProvider).valueOrNull ?? const [];
  final inbox = ref.watch(inboxRelaysProvider).valueOrNull ?? const [];
  final keyPackage =
      ref.watch(keyPackageRelaysProvider).valueOrNull ?? const [];
  return {
    for (final circle in circles)
      for (final url in circle.relays) normalizeRelayUrlForComparison(url),
    for (final url in inbox) normalizeRelayUrlForComparison(url),
    for (final url in keyPackage) normalizeRelayUrlForComparison(url),
    for (final url in discoveryRelays) normalizeRelayUrlForComparison(url),
  };
});

/// Health of the profile-plane relay pool, as counts only (never URLs).
///
/// Backs the Relay settings page's underflow warning banner: when
/// [ProfilePoolStatus.isUnderflow] is `true`, contamination and/or removals
/// have eaten so many Profile relays that kind-0 lookups are paused
/// fail-closed, and members' cached names/photos stop updating with no
/// other visible signal. Watches [profileRelaysProvider] so editing the
/// Profile relay list (add/remove/restore/wipe, including the banner's own
/// "restore defaults" recovery action) recomputes this immediately, without
/// requiring a manual page refresh.
final profilePoolStatusProvider = FutureProvider<ProfilePoolStatus>((
  ref,
) async {
  // `.future`, not the bare provider: awaiting it means this build doesn't
  // resolve until `profileRelaysProvider` has itself settled, and correctly
  // re-runs whenever that settled value later changes. Watching the bare
  // (`AsyncValue`-typed) provider instead — discarding its "loading" first
  // snapshot — races Riverpod's own dependency tracking: the settle can
  // land *after* this build has already returned its first, stale-input
  // result, and the pending rebuild it schedules then has no listener to
  // drive it (same "listener-less FutureProvider" trap documented on the
  // invalidator providers below), leaving every subsequent
  // `ref.read(profilePoolStatusProvider.future)` hanging forever.
  await ref.watch(profileRelaysProvider.future);
  final service = await ref.read(relayPreferencesServiceProvider.future);
  return service.profilePoolStatus();
});

/// Drops every relay-preference read that cached a failure, so the next read
/// retries instead of showing "Failed to load relays." for the rest of the
/// process.
///
/// The lists watch the service, so dropping it rebuilds them; each is still
/// dropped on its own for a read of its own that failed over a healthy
/// service, as is the profile-pool status, which `ref.read`s the service. A
/// provider never read is left unbuilt, and one holding data is left alone.
void retryFailedRelayLoads(WidgetRef ref) {
  for (final provider in <ProviderBase<AsyncValue<Object?>>>[
    relayPreferencesServiceProvider,
    inboxRelaysProvider,
    keyPackageRelaysProvider,
    profileRelaysProvider,
    profilePoolStatusProvider,
  ]) {
    if (ref.exists(provider) && ref.read(provider).hasError) {
      ref.invalidate(provider);
    }
  }
}

/// Normalizes a relay URL for set-membership comparison (e.g. the
/// contamination check above).
///
/// Reuses [validateRelayUrl]'s canonicalization — lowercased scheme + host,
/// trailing slash stripped off the root path — the SAME normalization
/// already applied to every relay URL before it is written to storage
/// (`add_relay_sheet.dart` runs it before a URL is ever submitted), so URLs
/// read back from the FFI should already be in this form. Falls through to
/// a bare trim + lowercase for a value [validateRelayUrl] cannot parse (it
/// is a strict *input* validator — e.g. it rejects a bare `wss://` with no
/// host) so comparison stays total instead of silently dropping a malformed
/// stored entry out of the contamination set.
///
/// Public (not `@visibleForTesting`) because `relay_settings_page.dart`
/// calls it directly to key into [profileRelayContaminationProvider]'s set.
String normalizeRelayUrlForComparison(String url) =>
    validateRelayUrl(url).canonicalUrl ?? url.trim().toLowerCase();

// ===================== Invalidator providers =====================
//
// These exist solely so the relay-preference notifiers can invalidate
// downstream state without taking a hard import dependency on those
// modules (which would cause cyclic imports). The downstream providers
// (invitation_provider.dart, key_package_provider.dart) watch these as plain
// `Object` markers and rebuild when they change.
//
// To couple a downstream provider to one of these, simply
// `ref.watch(invitationInvalidatorProvider);` somewhere in its build
// path, and bump it ([_bumpMarkers]) to force the downstream rebuild.
// Never `ref.invalidate` one: it rebuilds to the same 0, and Riverpod
// rebuilds a dependent only when the value it watches changes.

/// Advances each marker so everything watching it rebuilds.
void _bumpMarkers(Ref ref, List<StateProvider<int>> markers) {
  for (final marker in markers) {
    ref.read(marker.notifier).state++;
  }
}

/// Invalidate marker watched by `invitationProvider`.
final invitationInvalidatorProvider = StateProvider<int>((ref) => 0);

/// Invalidate marker watched by `keyPackagePublisherProvider`.
final keyPackagePublisherInvalidatorProvider = StateProvider<int>((ref) => 0);
