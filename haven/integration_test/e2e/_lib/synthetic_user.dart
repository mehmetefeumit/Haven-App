/// An in-process synthetic test peer.
///
/// `SyntheticUser` wraps a [TestUser] (its own `CircleManagerFfi`,
/// `NostrIdentityManager`, and per-user temp directory) and adds
/// thin helpers that drive the same MLS-over-Nostr flows the
/// production UI drives — but *programmatically*, without rendering
/// a second Flutter app.
///
/// ## Why in-process and not multi-AVD
///
/// Multi-user E2E coverage was originally architected as one
/// `flutter drive` process per role across separate AVDs,
/// coordinated through the hermetic strfry. That pattern works on
/// expensive runners (32 GB RAM, 8 vCPU) but thrashes on
/// `ubuntu-latest` (16 GB RAM, 4 vCPU) — three concurrent emulators
/// over-commit memory and the kernel paging cascade balloons EGL
/// frame times into the 1–3 s range, which Flutter's
/// `tester.pump()` cannot compensate for.
///
/// `SyntheticUser` is the industry-standard alternative (the
/// pattern element-web uses for multi-user Matrix tests):
/// **one runner runs one Flutter UI process driving one role
/// through the production UI; other roles participate in-process
/// via their FFI surfaces.** The MLS protocol path stays identical
/// to production — every encrypt / decrypt / publish / commit
/// crosses the same FFI boundary the production app uses. The
/// only thing skipped is the UI-rendering of the synthetic peers,
/// which has its own widget-test coverage under
/// `haven/test/widgets/circles/`.
///
/// ## Privacy
///
/// Synthetic peers are constructed from the same sentinel seeds
/// the multi-AVD architecture used (`aliceSeed`, `bobSeed`,
/// `carolSeed` in `test_user.dart`). The hermetic relay scope
/// guarantees no test pubkey ever reaches a production relay even
/// if the override mechanism were bypassed.
///
/// ## Shared-keyring caveat (test-only)
///
/// Alice, Bob, and Carol each instantiate their own
/// `CircleManagerFfi` against a per-user temp directory, but every
/// `CircleManagerFfi.newInstance` call resolves the same
/// `circles.db.key` entry from the *process-global* in-memory
/// keyring (`useInMemoryKeyringForTest`). Each SQLCipher database
/// is therefore encrypted with the SAME key. Per-peer isolation in
/// the test process comes from the per-user `dataDir`, not from
/// per-peer database keys — pointing one peer's `CircleManagerFfi`
/// at a different peer's `dataDir` would unlock that DB. This is
/// acceptable in the test scope because all three roles run in the
/// same Dart isolate (synthetic peers' state is intentionally
/// inspectable by the test), and the production single-tenant
/// design (one user, one device, one key) is unaffected. Do not
/// extend `SyntheticUser` to a multi-tenant production scenario
/// without first namespacing the keyring entry per `dataDir`.
library;

import 'dart:async';
import 'dart:convert';

import 'package:flutter/foundation.dart';
import 'package:haven/src/rust/api.dart';
import 'package:haven/src/utils/log_alias.dart'
    show LogAliasClass, logAliasHandle, magnitudeBucket;

import 'driven_location.dart';
import 'test_relay.dart';
import 'test_user.dart';

/// The lat/lon pair returned for one successfully-decrypted sender.
///
/// Named record so call sites stay readable without importing a
/// separate class. The fields mirror [DecryptedLocationFfi] exactly.
typedef DecryptedCoords = ({double latitude, double longitude});

/// Outcome of applying a batch of kind-445 events to a synthetic
/// peer's MDK.
///
/// `decryptedLocationSenders` is the set of sender pubkeys whose
/// location decrypted in this batch; kept for back-compat with
/// callers that only need presence (e.g. the convergence loop in
/// `_drainUntilLocationsVisible`).
///
/// `decryptedLocations` provides the actual coordinates per sender
/// (key = lowercase hex pubkey), so assertions can verify that
/// decrypt returned the **correct** coordinates and not merely that
/// it succeeded. Because Rust dedup means a given event only yields
/// a non-null result on the *first* round it decrypts, callers must
/// accumulate this map across drain rounds the same way they
/// accumulate `decryptedLocationSenders` (see
/// [SyntheticUser.drainPendingCommits] for the full rationale).
/// Coordinates are intentionally NOT written to log lines; sentinel
/// values are non-identifying today but may not remain so after a
/// future refactor — keeping them out of CI artifacts is cheap
/// forward defence.
///
/// `withheldPendingCommit` is VESTIGIAL under Dark Matter — always
/// `false`. It backed the pre-migration single-committer election, which
/// the engine's own commit-ordering/convergence replaces.
typedef ApplyEventsSummary = ({
  int locationsProcessed,
  int groupUpdatesProcessed,
  int decryptFailed,
  Set<String> decryptedLocationSenders,
  Map<String, DecryptedCoords> decryptedLocations,
  bool withheldPendingCommit,
});

/// A peer that participates in MLS/Nostr scenarios via direct FFI
/// calls plus a shared [TestRelay], without driving a Flutter UI.
class SyntheticUser {
  SyntheticUser._({required this.user, required this.keyPackageRelays});

  /// Constructs a synthetic identity from [seed] and publishes its
  /// KeyPackage and its relay lists (kind 10050 inbox, kind 10002) to
  /// [relay] before returning.
  ///
  /// The published event is the canonical kind 30443 (addressable,
  /// Marmot v2) ONLY — the legacy kind 443 twin is retired under Dark
  /// Matter, and Haven's KeyPackage selection is 30443-only.
  ///
  /// [seedOffset] deterministically varies the trailing seed byte so
  /// callers that bootstrap several users from the SAME base seed onto a
  /// relay that is not reset between tests get a DISTINCT identity each
  /// time. Reusing a pubkey on a still-populated relay makes the
  /// maintenance tick ADOPT the earlier instance's on-relay 30443 slot
  /// (action=seededD, nothing published) instead of publishing this
  /// instance's KeyPackage — see the `relaysHealed` gate below.
  ///
  /// Throws if the relay rejects an event (an indicator of a
  /// strfry misconfiguration or a malformed event).
  static Future<SyntheticUser> bootstrap({
    required String role,
    required Uint8List seed,
    required TestRelay relay,
    int seedOffset = 0,
  }) async {
    final user = await TestUser.bootstrap(
      role: role,
      seed: _seedWithOffset(seed, seedOffset),
    );
    try {
      // Dark Matter (DM-4): `maintain_key_package` is now the ONE publish
      // path for `KeyPackage` material (kind 30443 only — the legacy kind
      // 443 twin is retired) — there is no longer a bare "sign, don't
      // publish" FFI call. It probes/publishes to the account's OWN NIP-65
      // relays (never a directly-passed relay list), so this synthetic
      // peer's NIP-65 relay list must include the hermetic relay FIRST —
      // mirrors the production relay-preferences seeding an onboarding
      // identity goes through before its first KeyPackage publish.
      //
      // On a gated lane the gated relay heads both lists first, as the
      // default-relay override puts it at the head of the app's: inviters
      // then deliver to it, and only a read that answers its challenge, or a
      // Welcome that also reached the next relay, is served (see
      // [acceptInvitationViaRelay]).
      if (gatedInboxConfigured) {
        for (final type in <RelayTypeFfi>[
          RelayTypeFfi.nip65,
          RelayTypeFfi.inbox,
        ]) {
          await user.circleManager.addUserRelay(
            url: gatedInboxRelayUrl,
            relayType: type,
          );
        }
      }
      await user.circleManager.addUserRelay(
        url: relay.url,
        relayType: RelayTypeFfi.nip65,
      );
      // A Welcome is delivered only to the invitee's kind-10050 inbox list
      // (haven-core `welcome_route`): a peer that publishes none cannot be
      // invited, and the driven create refuses with `missingWelcomeRelays`.
      await user.circleManager.addUserRelay(
        url: relay.url,
        relayType: RelayTypeFfi.inbox,
      );

      final secret = await user.getSecretBytes();
      final relayManager = await RelayManagerFfi.newInstance();
      try {
        final outcome = await relayManager.maintainKeyPackage(
          circle: user.circleManager,
          identitySecretBytes: secret,
        );
        if (outcome.relaysHealed < 1) {
          // Test-runner diagnostic: name the usual culprit per action so a
          // CI log alone pinpoints the cause. `seededD` with zero heals
          // means the relay ALREADY serves a canonical 30443 for this
          // pubkey; the tick adopted that `d` slot and published nothing —
          // but the on-relay KeyPackage belongs to an EARLIER bootstrap of
          // the same seed (its MLS private key lives in that instance's
          // disposed storage), so this instance is NOT discoverable.
          final hint = switch (outcome.action) {
            KpMaintenanceActionFfi.seededD =>
              ' Hint: action=seededD means a 30443 for this pubkey already '
                  'exists on the relay — usually an earlier test in this '
                  'process bootstrapped the SAME seed onto a relay that is '
                  'not reset between tests. Pass a distinct seedOffset so '
                  'each bootstrap owns its identity.',
            // The "tracked slot served everywhere" reading needs an ALREADY
            // tracked `d`, which a fresh data dir does not have — so on a
            // fresh dir this outcome can only be the zero-responder branch.
            // Reading the counts distinguishes the two instead of asserting
            // the one that cannot apply: run 31868809387 lost an hour to the
            // old hint, which named a reused dataDir for what was a dead
            // network.
            KpMaintenanceActionFfi.alreadyHealthy =>
              outcome.relaysTargeted == 0
                  ? ' Hint: action=alreadyHealthy with relaysTargeted=0 means '
                      'NO relay was configured for this account — the '
                      'bootstrap did not install the hermetic relay.'
                  : outcome.respondersProbed == 0
                      ? ' Hint: action=alreadyHealthy with '
                          'relaysTargeted='
                          '${magnitudeBucket(outcome.relaysTargeted)} but '
                          'respondersProbed=0 means every relay was '
                          'unreachable on this tick, so the maintenance tick '
                          'correctly failed closed. Suspect the guest network '
                          '(a default-network handover strands a freshly '
                          'opened socket), not the KeyPackage code.'
                      : ' Hint: action=alreadyHealthy with '
                          '${magnitudeBucket(outcome.respondersProbed)} '
                          'responder(s) means the probe saw a tracked slot '
                          'already served — check for a reused dataDir.',
            _ => '',
          };
          throw StateError(
            "$role's KeyPackage maintenance did not reach the hermetic "
            'relay (action=${outcome.action.name}, '
            'errors=${magnitudeBucket(outcome.relayErrors)}).$hint',
          );
        }
        debugPrint(
          '[SyntheticUser:$role] KeyPackage published '
          '(action=${outcome.action.name})',
        );

        // The relay-list tick a real install runs: it publishes the inbox
        // list (10050) and the NIP-65 list (10002) to the account's own
        // relays, here the hermetic one alone. A list the relay already
        // serves for this pubkey is as good as a fresh one — unlike a
        // KeyPackage it holds no private material — but `alreadyCurrent`
        // with no responder is a dead network, not a published list.
        final lists = await relayManager.maintainRelayList(
          circle: user.circleManager,
          identitySecretBytes: secret,
          // A peer with no Relays page has no refusal to warn of.
          foreground: false,
        );
        final inbox = lists.inbox;
        final inboxServed = inbox.action == RelayListActionFfi.republished ||
            (inbox.action == RelayListActionFfi.alreadyCurrent &&
                inbox.respondersProbed > 0);
        if (!inboxServed) {
          throw StateError(
            "$role's inbox relay list did not reach the hermetic relay "
            '(action=${inbox.action.name}, '
            'responders=${magnitudeBucket(inbox.respondersProbed)}, '
            'errors=${magnitudeBucket(inbox.relayErrors)}), so no Welcome '
            'can be routed to this peer.',
          );
        }

        return SyntheticUser._(
          user: user,
          keyPackageRelays: <String>[relay.url],
        );
      } finally {
        await relayManager.shutdown();
        // Best-effort wipe of the local copy of the secret. Rust-side is
        // already Zeroizing-wrapped (see api.rs:load_from_bytes); this
        // covers the Dart-side List<int> that crossed the FFI boundary.
        for (var i = 0; i < secret.length; i++) {
          secret[i] = 0;
        }
      }
    } on Object {
      await user.dispose();
      rethrow;
    }
  }

  /// Convenience: Bob with the canonical sentinel seed, published to
  /// [relay].
  ///
  /// [seedOffset] deterministically varies Bob's trailing seed byte so
  /// callers that construct many short-lived Bobs on the SAME shared relay
  /// (the M11 group) get a DISTINCT identity per caller instead of reusing
  /// `bobSeed` outright. Kind-1059 gift-wraps are not replaceable, so a
  /// fixed seed reused across scenarios keeps accumulating gift-wraps for
  /// the same recurring pubkey and degrades `acceptInvitationViaRelay`'s
  /// `#p` lookup from O(1) to a growing scan. `0` (the default) reproduces
  /// the original canonical seed unchanged, so every other existing caller
  /// is unaffected.
  static Future<SyntheticUser> bob(TestRelay relay, {int seedOffset = 0}) =>
      bootstrap(
        role: 'bob',
        seed: _seedWithOffset(bobSeed, seedOffset),
        relay: relay,
      );

  /// Convenience: Carol with the canonical sentinel seed, published to
  /// [relay]. See [bob]'s [seedOffset] doc for the rationale.
  static Future<SyntheticUser> carol(TestRelay relay, {int seedOffset = 0}) =>
      bootstrap(
        role: 'carol',
        seed: _seedWithOffset(carolSeed, seedOffset),
        relay: relay,
      );

  /// Convenience: Dave with the canonical sentinel seed, published to
  /// [relay].
  ///
  /// Dave is the fourth sentinel role, used primarily by the
  /// FE-2 "decline/ignore invitation" scenario where a peer receives a
  /// gift-wrapped Welcome but never calls `acceptInvitation`.
  static Future<SyntheticUser> dave(TestRelay relay) =>
      bootstrap(role: 'dave', seed: daveSeed, relay: relay);

  /// Returns [base] unchanged when [offset] is `0`; otherwise a 32-byte
  /// copy with its trailing byte shifted by [offset] (wrapping mod 256).
  /// Keeps the seed the same recognizable length and "family" (the leading
  /// 31 bytes, e.g. all `0x02` for Bob) while deriving a pubkey distinct
  /// from every other offset used on the same relay.
  static Uint8List _seedWithOffset(Uint8List base, int offset) {
    if (offset == 0) return base;
    final seed = Uint8List.fromList(base);
    seed[seed.length - 1] = (seed[seed.length - 1] + offset) & 0xFF;
    return seed;
  }

  /// The underlying [TestUser] — exposed so scenarios can read pubkey/npub
  /// or, in edge cases, drive its FFI directly.
  final TestUser user;

  /// Relay URLs the KeyPackage event records as the user's "inbox" for
  /// follow-up Welcome delivery. In the consolidated scenario this is
  /// always `[strfryUrl]`.
  final List<String> keyPackageRelays;

  /// Short role used in log lines ("bob", "carol", …).
  String get role => user.role;

  /// The user's pubkey in NIP-19 bech32 form.
  String get npub => user.npub;

  /// The user's pubkey as lowercase hex.
  String get pubkeyHex => user.pubkeyHex;

  // ===========================================================================
  // Phase A — accept gift-wrapped invitation (Welcome → MDK state)
  // ===========================================================================

  /// Receives this peer's invitation the way the app does and applies it:
  /// the product's per-relay inbox fetch over this peer's STORED inbox list,
  /// `CircleManagerFfi.processGiftWrappedInvitation`, then `acceptInvitation`.
  /// Returns the resulting [CircleWithMembersFfi].
  ///
  /// [relay] is a synchronisation barrier only: the read waits until [relay]
  /// holds a gift wrap addressed to this peer, so the one fetch after it is
  /// deterministic. The Welcome itself is never taken from [relay] — reading
  /// the raw store would pass a regression in which the Welcome sits only on
  /// a relay the invitee cannot read, which is exactly what this helper
  /// exists to catch.
  ///
  /// On a gated lane ([gatedInboxConfigured]) it also proves the gate was
  /// exercised and passed (A5, owner-directed 2026-11-16): the gated relay
  /// heads this peer's inbox list, every relay of that list served the read —
  /// the gated one only after this peer's read answered its NIP-42 challenge
  /// — each served the very Welcome this peer joined through, and the gated
  /// relay's own store holds it.
  ///
  /// Throws on timeout, on no fetched gift wrap yielding an applicable
  /// Welcome, or on a gated lane where any of that does not hold.
  Future<CircleWithMembersFfi> acceptInvitationViaRelay({
    required TestRelay relay,
    Duration timeout = const Duration(seconds: 90),
  }) async {
    debugPrint(
      '[SyntheticUser:$role] waiting for gift-wrap addressed to '
      '${_pkHandle(pubkeyHex)}',
    );
    await relay.firstWhere(
      filter: <String, dynamic>{
        'kinds': <int>[1059],
        '#p': <String>[pubkeyHex],
        'limit': 1,
      },
      timeout: timeout,
    );

    final inbox = await user.circleManager.listUserRelays(
      relayType: RelayTypeFfi.inbox,
    );
    final fetched = await _readInbox(inbox);

    // Every wrap any relay sent, de-duplicated by id, tried until one applies:
    // with a pubkey reused on a store that is not wiped between tests, a STALE
    // Welcome (its single-use KeyPackage absent from this fresh keystore) can
    // be among them, and NIP-59's randomized `created_at` gives no order.
    final wraps = <String, String>{};
    for (final fetch in fetched) {
      for (final eventJson in fetch.events) {
        final id = (jsonDecode(eventJson) as Map<String, dynamic>)['id'];
        if (id is String) wraps.putIfAbsent(id, () => eventJson);
      }
    }
    for (final MapEntry(key: id, value: eventJson) in wraps.entries) {
      final joined = await _tryApplyGiftWrap(id, eventJson);
      if (joined == null) continue;
      if (gatedInboxConfigured) {
        _assertEveryInboxRelayServed(inbox, fetched, id);
        await _assertGatedStoreHolds(id);
      }
      return joined;
    }
    throw StateError(
      '[SyntheticUser:$role] no gift-wrap the product read from '
      '${magnitudeBucket(inbox.length)} inbox relay(s) yielded an applicable '
      'Welcome (${magnitudeBucket(wraps.length)} fetched)',
    );
  }

  /// One product read of [inbox], as the Invitations page makes it.
  Future<List<RelayGiftWrapFetchFfi>> _readInbox(List<String> inbox) async {
    final lookback = inboxGiftWrapLookbackSecs();
    final now = DateTime.now().millisecondsSinceEpoch ~/ 1000;
    final relayManager = await RelayManagerFfi.newInstance();
    try {
      return await relayManager.fetchGiftWrapsPerRelay(
        circle: user.circleManager,
        relays: inbox,
        since: now - lookback,
      );
    } finally {
      await relayManager.shutdown();
    }
  }

  /// The read's half of the vacuity guard: the gated relay heads [inbox],
  /// and each relay of [inbox] was read once, [InboxReadFfi.served], with the
  /// Welcome [id] among what it served. The gated relay serves a gift wrap
  /// only to a read that answered its challenge, so its copy proves the
  /// product's inbox read authenticated; the plain relay's proves the Welcome
  /// reached every inbox relay, not only the first.
  void _assertEveryInboxRelayServed(
    List<String> inbox,
    List<RelayGiftWrapFetchFfi> fetched,
    String id,
  ) {
    String canon(String url) =>
        url.toLowerCase().replaceAll(RegExp(r'/+$'), '');
    if (inbox.isEmpty || canon(inbox.first) != canon(gatedInboxRelayUrl)) {
      throw StateError(
        '[SyntheticUser:$role] the gated relay does not head the stored inbox '
        'list, so this read cannot prove the gate was passed.',
      );
    }
    for (final url in inbox) {
      final reads = fetched.where((f) => canon(f.relayUrl) == canon(url));
      final servedIt = reads.length == 1 &&
          reads.single.read == InboxReadFfi.served &&
          reads.single.events.any(
            (json) => (jsonDecode(json) as Map<String, dynamic>)['id'] == id,
          );
      if (!servedIt) {
        final which = canon(url) == canon(gatedInboxRelayUrl)
            ? 'the gated inbox relay'
            : 'an ungated inbox relay';
        throw StateError(
          '[SyntheticUser:$role] $which was not read once, served, with '
          'Welcome ${_eventHandle(id)} among what it sent.',
        );
      }
    }
  }

  /// The store's half: the gated route's own store holds the Welcome [id],
  /// read past the gate, so what the gated relay served came from the store
  /// it fronts and no other.
  Future<void> _assertGatedStoreHolds(String id) async {
    final store = await connectProbeRelay(gatedStoreProbeUrl);
    try {
      await store.firstWhere(
        filter: <String, dynamic>{
          'ids': <String>[id],
        },
        timeout: const Duration(seconds: 15),
      );
    } on TimeoutException {
      throw StateError(
        '[SyntheticUser:$role] the gated store does not hold Welcome '
        '${_eventHandle(id)}: the gate was never exercised.',
      );
    } finally {
      await store.dispose();
    }
  }

  /// Decrypts [giftWrapJson] and applies its Welcome, returning the joined
  /// circle.
  ///
  /// Returns `null` (rather than throwing) when this particular gift-wrap is
  /// not applicable — malformed, already accepted, or its single-use
  /// KeyPackage is absent from the keystore — so [acceptInvitationViaRelay]
  /// can fall through to the next candidate. Re-fetches and zeroes the
  /// identity secret per attempt (Security Rule #9: minimize exposure).
  Future<CircleWithMembersFfi?> _tryApplyGiftWrap(
    String id,
    String giftWrapJson,
  ) async {
    final secret = await user.getSecretBytes();
    InvitationFfi? invitation;
    try {
      invitation = (await user.circleManager.processGiftWrappedInvitation(
        identitySecretBytes: secret,
        giftWrapEventJson: giftWrapJson,
      )).invitation;
    } on Object catch (e) {
      debugPrint(
        '[SyntheticUser:$role] gift-wrap ${_eventHandle(id)} '
        'did not process (${e.runtimeType}); trying another',
      );
    } finally {
      for (var i = 0; i < secret.length; i++) {
        secret[i] = 0;
      }
    }
    if (invitation == null) return null;

    try {
      // `invitation.mlsGroupId` is the pre-join stand-in id — actually the
      // gift-wrap event id the invitation was keyed by; `acceptInvitation`
      // accepts by that same id.
      final outcome = await user.circleManager.acceptInvitation(
        giftWrapId: invitation.mlsGroupId,
      );
      final accepted = outcome.joined;
      if (accepted == null) {
        // A gift wrap for a KeyPackage this peer no longer holds; the core
        // has declined it. Another gift wrap may still apply.
        debugPrint(
          '[SyntheticUser:$role] acceptInvitation: this invitation needs a '
          'new invite; trying another gift-wrap',
        );
        return null;
      }
      final circleHandle = logAliasHandle(
        LogAliasClass.circle,
        invitation.circleName,
      );
      debugPrint(
        '[SyntheticUser:$role] acceptInvitation OK '
        '(circle=$circleHandle, '
        'inviter=${_pkHandle(invitation.inviterPubkey)}, '
        'members=${magnitudeBucket(accepted.members.length)})',
      );
      return accepted;
    } on Object catch (e) {
      debugPrint(
        '[SyntheticUser:$role] acceptInvitation did not apply '
        '(${e.runtimeType}); trying another gift-wrap',
      );
      return null;
    }
  }

  // ===========================================================================
  // Phase B — publish a peer location
  // ===========================================================================

  /// Seals a location into a kind-445 event through this peer's driver and
  /// sends nothing: the signed event, for a scenario that puts it on a relay
  /// itself. Never print it.
  Future<String> sealLocationEvent({
    required CircleWithMembersFfi circle,
    required double latitude,
    required double longitude,
  }) async => (await sealLocationForTest(
    relay: await _driverPool(),
    circle: user.circleManager,
    mlsGroupId: circle.circle.mlsGroupId,
    latitude: latitude,
    longitude: longitude,
  )).eventJson;

  /// Seals a location into a kind-445 event through this peer's driver and
  /// sends it once to the relays the circle's routing names, which the
  /// scenario points at [relay]; returns once [relay] holds the event.
  ///
  /// Returns the published event id, so scenarios can correlate the publish
  /// with later assertions.
  Future<String> publishLocation({
    required CircleWithMembersFfi circle,
    required double latitude,
    required double longitude,
    required TestRelay relay,
  }) async {
    final sealed = await publishLocationForTest(
      relay: await _driverPool(),
      circle: user.circleManager,
      mlsGroupId: circle.circle.mlsGroupId,
      latitude: latitude,
      longitude: longitude,
    );
    final id = sealed.eventId;
    await relay.firstWhere(
      filter: <String, dynamic>{
        'ids': <String>[id],
      },
    );
    // Coordinates are intentionally NOT logged here. The kind-445
    // published to strfry is encrypted at MLS; the surrounding
    // logcat is uploaded as a CI failure artifact and printing
    // plaintext lat/lon there would defeat the encryption we just
    // performed. Sentinel coords are not personally identifying
    // today, but a future change that wires a real geofix into
    // this helper would silently regress the privacy posture.
    debugPrint('[SyntheticUser:$role] published location '
        'evt=${_eventHandle(id)}');
    return id;
  }

  // ===========================================================================
  // Phase C — drain pending kind-445 commits / location messages
  // ===========================================================================

  /// Fetches every kind-445 event on [relay] tagged with this circle's
  /// `nostrGroupId`, decrypts each via the synthetic peer's
  /// `CircleManagerFfi`, and returns a summary of what was processed.
  ///
  /// The production `LocationSharingService` distinguishes between
  /// location messages and group-update commits via the
  /// `LocationEventKind` discriminator (mirrors the FFI
  /// `LocationMessageResultKindFfi`). This drainer surfaces both via
  /// the returned record so scenarios can assert on the
  /// MLS-protocol-level outcome (e.g., a non-zero
  /// `groupUpdatesProcessed` after Alice's AdminHandoff).
  ///
  /// ## Why the return record includes `decryptedLocationSenders`
  ///
  /// The Rust-side dedup (`_seenEventIds` + MDK's own
  /// `PreviouslyFailed` skip path) means that calling this method
  /// twice on the same relay state returns events the second time
  /// too — the relay filter has no cursor of its own — but those
  /// events `decryptLocation` returns null for (Rust says
  /// "already-seen"). Counting `locationsProcessed` across
  /// successive drains would inflate vacuously, so scenarios that
  /// gate on "all expected peers have been observed" must compare
  /// the *identity set* across drains, not the raw count. The
  /// returned `decryptedLocationSenders` is the union of sender
  /// pubkeys observed in this one drain call; the caller is
  /// responsible for accumulating across calls.
  ///
  /// Decrypt failures are logged but not thrown — events sent BEFORE
  /// this peer's MLS epoch caught up may legitimately fail to decrypt;
  /// the test should retry after waiting for relevant commits to land.
  Future<ApplyEventsSummary> drainPendingCommits({
    required TestRelay relay,
    required CircleWithMembersFfi circle,
    DateTime? since,
    Duration collectTimeout = const Duration(seconds: 5),
    int maxEvents = 200,
  }) async {
    final nostrGroupIdHex = _bytesToHex(circle.circle.nostrGroupId);
    final filter = <String, dynamic>{
      'kinds': const <int>[445],
      '#h': <String>[nostrGroupIdHex],
      'limit': maxEvents,
    };
    if (since != null) {
      filter['since'] = since.millisecondsSinceEpoch ~/ 1000;
    }

    // collectN returns whatever's accumulated when the timeout fires
    // (it doesn't throw on partial collection), so a short timeout is
    // the right shape for "drain what's available right now".
    final events = await relay.collectN(
      count: maxEvents,
      filter: filter,
      timeout: collectTimeout,
    );

    // Sort ascending by `created_at` as a best-effort ordering for
    // independent application messages (locations) and single-commit
    // transitions. This is sufficient for Phase 4 (locations are
    // order-independent) and Phase 6 (a non-admin leave is a single
    // commit). It is NOT sufficient for a multi-commit epoch sequence
    // like `LeavePlan::AdminHandoff` — Nostr `created_at` is 1-second
    // resolution and cannot order commits published within the same
    // second, and one out-of-order submission permanently poisons
    // MDK's sticky `Unprocessable` cache (see
    // docs/E2E_TROUBLESHOOTING.md). For that case the caller must use
    // [applyArrivalOrdered] with events captured live in publish
    // order. Dart's `List.sort` is stable, so equal-`created_at`
    // events keep their relay-arrival order.
    final ordered = events
        .map(
          (e) =>
              (createdAt: (e.raw['created_at'] as int?) ?? 0, event: e),
        )
        .toList()
      ..sort((a, b) => a.createdAt.compareTo(b.createdAt));

    return _applyEventsInOrder(
      [for (final entry in ordered) entry.event],
      context: 'drainPendingCommits',
    );
  }

  /// Applies [events] to this peer's MDK **in the given order**,
  /// without re-sorting.
  ///
  /// Use this for a multi-commit MLS epoch sequence (e.g.
  /// `LeavePlan::AdminHandoff`'s AdminHandoff → SelfDemote →
  /// SelfRemove) where [events] were captured live via
  /// [TestRelay.events] *before* the publisher acted, so their list
  /// order is wire-arrival order — which, for a single publisher
  /// emitting commits sequentially (awaiting each relay OK), is
  /// exactly MLS-epoch order. This is the only reliable epoch
  /// ordering available to a receiver: the alternative,
  /// [drainPendingCommits], sorts by Nostr `created_at`, which has
  /// 1-second resolution and cannot order same-second commits — and
  /// a single out-of-order submission permanently poisons MDK's
  /// sticky `Unprocessable` cache.
  ///
  /// Re-applying already-processed events is harmless (MDK's dedup
  /// returns `Ok(None)`), so callers may re-pass a growing buffer
  /// across retry rounds.
  ///
  /// [finalizeAutoCommit] no longer selects between "commit" and
  /// "withhold" — it is kept only so existing call sites do not all need
  /// to change their signature at once, and has NO effect. The
  /// pre-migration MDK stack let a caller leave a receiver-side
  /// auto-commit staged-but-uncommitted, which powered the
  /// single-committer election `_reconcileHandoff` used to referee a
  /// concurrent admin-handoff leave; the Dark Matter engine owns
  /// commit-ordering and convergence internally, so there is no fork left
  /// for Dart to referee and nothing to withhold.
  ///
  /// A RECEIVE-side auto-commit (the eviction a peer's `SelfRemove`
  /// proposal calls for) is recorded and driven by the fanout driver inside
  /// the ingest, to the circle's relays, applied only on an
  /// acknowledgement (Rule 13) — the same path production's poll takes.
  Future<ApplyEventsSummary> applyArrivalOrdered(
    List<TestRelayEvent> events, {
    required TestRelay relay,
    bool finalizeAutoCommit = true,
  }) {
    return _applyEventsInOrder(events, context: 'applyArrivalOrdered');
  }

  /// Shared decrypt-and-apply loop for [drainPendingCommits] and
  /// [applyArrivalOrdered]. Processes [events] in the exact order
  /// given (the caller owns ordering policy); the engine applies any
  /// resulting group state change internally.
  Future<ApplyEventsSummary> _applyEventsInOrder(
    List<TestRelayEvent> events, {
    required String context,
  }) async {
    var locationsProcessed = 0;
    var groupUpdatesProcessed = 0;
    var decryptFailed = 0;
    final decryptedSenders = <String>{};
    // Coordinates per sender (lowercase hex key). Only the first
    // successful decrypt for a given sender is recorded per the
    // [drainPendingCommits] contract: Rust dedup means repeat calls on
    // the same event return an empty result, so callers must accumulate
    // across drain rounds.
    final decryptedLocations = <String, DecryptedCoords>{};
    // Vestigial under Dark Matter — the engine owns commit ordering, so
    // there is no Dart-side election left to withhold a commit for.
    const withheldPendingCommit = false;
    for (final event in events) {
      final eventJson = jsonEncode(event.raw);
      try {
        final results = await ingestForTest(
          relay: await _driverPool(),
          circle: user.circleManager,
          eventJson: eventJson,
        );
        for (final result in results) {
          switch (result.kind) {
            case LocationMessageResultKindFfi.location:
              final location = result.location;
              if (location == null) continue;
              locationsProcessed++;
              final senderKey = location.senderPubkey.toLowerCase();
              decryptedSenders.add(senderKey);
              // Only store the first successful result; subsequent drains
              // for the same event return no result (dedup), so this map
              // entry is stable.
              decryptedLocations[senderKey] = (
                latitude: location.latitude,
                longitude: location.longitude,
              );
            case LocationMessageResultKindFfi.joined:
            case LocationMessageResultKindFfi.groupUpdate:
            case LocationMessageResultKindFfi.invalidated:
              groupUpdatesProcessed++;
            case LocationMessageResultKindFfi.unrecoverable:
              debugPrint(
                '[SyntheticUser:$role] $context: group entered '
                'Unrecoverable state for evt=${_eventHandle(event.id)}',
              );
          }
        }
      } on Object catch (e) {
        decryptFailed++;
        debugPrint(
          '[SyntheticUser:$role] decrypt failed for evt='
          '${_eventHandle(event.id)}: ${e.runtimeType}',
        );
      }
    }
    debugPrint(
      '[SyntheticUser:$role] $context: '
      'events=${magnitudeBucket(events.length)} '
      'locations=${magnitudeBucket(locationsProcessed)} '
      'groupUpdates=${magnitudeBucket(groupUpdatesProcessed)} '
      'decryptFailed=${magnitudeBucket(decryptFailed)} '
      'distinctSenders=${magnitudeBucket(decryptedSenders.length)} '
      'withheldPendingCommit=$withheldPendingCommit',
    );
    return (
      locationsProcessed: locationsProcessed,
      groupUpdatesProcessed: groupUpdatesProcessed,
      decryptFailed: decryptFailed,
      decryptedLocationSenders: decryptedSenders,
      decryptedLocations: decryptedLocations,
      withheldPendingCommit: withheldPendingCommit,
    );
  }

  // ===========================================================================
  // Phase D — leave the circle (non-admin path only)
  // ===========================================================================

  /// Drives the non-admin leave flow:
  ///   1. `planLeave` confirms this peer is `LeavePlanKindFfi.nonAdmin`
  ///   2. `proposeLeave` produces the SelfRemove commit
  ///   3. publish the commit to [relay]
  ///   4. `completeLeave` advances local MDK state
  ///
  /// Throws if `planLeave` produces any other variant — the synthetic
  /// peer is expected to be non-admin in the residual two-member group
  /// (admin status moved to the lex-smallest non-self member when
  /// Alice left via UI).
  Future<void> leaveAsNonAdmin({
    required CircleWithMembersFfi circle,
    required TestRelay relay,
  }) async {
    final plan = await user.circleManager.planLeave(
      mlsGroupId: circle.circle.mlsGroupId,
      selfPubkeyHex: pubkeyHex,
    );
    debugPrint(
      '[SyntheticUser:$role] planLeave → ${plan.kind.name}',
    );
    // Exhaustive switch with explicit arms per LeavePlanKindFfi
    // variant. Future variants added to `haven-core`'s LeavePlan
    // surface compile cleanly here (no exhaustiveness enforcement
    // because FRB generates plain enums) but throw a named
    // diagnostic at runtime, making the failure message actionable
    // when the test invariant changes.
    switch (plan.kind) {
      case LeavePlanKindFfi.nonAdmin:
        break; // expected path — fall through to the propose+publish steps
      case LeavePlanKindFfi.adminHandoff:
      case LeavePlanKindFfi.adminDemote:
      case LeavePlanKindFfi.abandon:
      case LeavePlanKindFfi.orphanLocalOnly:
        throw StateError(
          '[SyntheticUser:$role] leaveAsNonAdmin invoked but planLeave '
          'returned ${plan.kind.name}. Test invariant violated: this '
          'synthetic peer should not be admin (or sole-remaining / '
          'orphaned) in the residual group.',
        );
    }

    // `propose_leave` returns a bare SelfRemove *proposal* event JSON — a
    // remaining member commits it later (RFC 9420 §12.1.2), so there is no
    // `PendingStateRef` here to confirm or roll back on publish failure.
    final proposalEventJson = await user.circleManager.proposeLeave(
      mlsGroupId: circle.circle.mlsGroupId,
    );
    // A fresh peer's first leave is always a new proposal; `null` (already
    // requested this epoch) would mean the scenario left it twice.
    if (proposalEventJson == null) {
      throw StateError(
        '[SyntheticUser:$role] leaveAsNonAdmin: leave already requested',
      );
    }
    final (accepted, _) = await relay.publishAndAwaitOk(proposalEventJson);
    if (!accepted) {
      // Never the relay's OK reason text (remote-authored prose, Security
      // Rule 15) — the boolean rejection is the whole diagnostic here.
      throw StateError(
        '[SyntheticUser:$role] relay rejected SelfRemove',
      );
    }
    await user.circleManager.completeLeave(
      mlsGroupId: circle.circle.mlsGroupId,
    );
    debugPrint(
      '[SyntheticUser:$role] leaveAsNonAdmin complete',
    );
  }

  /// Removes [memberPubkeyHexes] from [circle] as an admin, through this
  /// peer's fanout driver: the product's driven removal, staged under its
  /// durable record, sent to the circle's relays and applied only on a relay's
  /// acknowledgement (Security Rule 13). Returns where the change stands.
  Future<EvolutionOutcomeFfi> removeMembers({
    required CircleWithMembersFfi circle,
    required List<String> memberPubkeyHexes,
  }) async {
    final outcome = await (await _driverPool()).removeMembersDriven(
      circle: user.circleManager,
      mlsGroupId: circle.circle.mlsGroupId,
      memberPubkeys: memberPubkeyHexes,
      // The harness acts for a user in front of the app, as the remove
      // button does.
      foreground: true,
    );
    debugPrint(
      '[SyntheticUser:$role] removeMembers → ${outcome.status.name}',
    );
    return outcome;
  }

  // ===========================================================================
  // Phase D2 — publish this peer's public profile
  // ===========================================================================

  /// Saves [displayName] (and [picture], when given) as this peer's public
  /// profile and publishes it, through the same local-first save and sync the
  /// Identity page drives. Returns what the sync did.
  Future<ProfileSyncOutcomeFfi> publishProfile({
    required String displayName,
    Uint8List? picture,
  }) async {
    await user.circleManager.saveMyProfileLocal(displayName: displayName);
    if (picture != null) {
      await user.circleManager.saveMyProfilePictureLocal(raw: picture);
    }
    final secret = await user.getSecretBytes();
    try {
      final result = await user.circleManager.syncMyProfile(
        identitySecretBytes: secret,
      );
      debugPrint(
        '[SyntheticUser:$role] profile sync → ${result.outcome.name}',
      );
      return result.outcome;
    } finally {
      secret.fillRange(0, secret.length, 0);
    }
  }

  // ===========================================================================
  // Phase E — read MDK membership state
  // ===========================================================================

  /// Returns the current member list for [mlsGroupId] as MDK sees it
  /// on this synthetic peer.
  Future<List<CircleMemberFfi>> getMembers(Uint8List mlsGroupId) {
    return user.circleManager.getMembers(mlsGroupId: mlsGroupId);
  }

  /// Re-reads the full circle metadata from this peer's local MDK
  /// state — used after a `drainPendingCommits` cycle so scenarios
  /// can assert on the up-to-date membership / admin set.
  Future<CircleWithMembersFfi?> getCircle(Uint8List mlsGroupId) {
    return user.circleManager.getCircle(mlsGroupId: mlsGroupId);
  }

  // NOTE: `clearPendingCommit(Uint8List mlsGroupId)` was removed (Dark
  // Matter DM-4b). It backed the handoff single-committer election's
  // "loser drops its withheld receiver-side auto-commit" step — the Dark
  // Matter engine now owns publish-before-apply AND commit-ordering /
  // convergence entirely internally (via typed `PendingStateRef` tokens
  // scoped to a single publish call, not a Dart-visible per-group pending
  // commit), so there is no longer a Dart-side "pending commit for this
  // group" to discard. See `applyArrivalOrdered`'s `finalizeAutoCommit` doc.

  /// Reads the current MLS epoch for [mlsGroupId] from this peer's local
  /// MDK instance.
  ///
  /// The epoch counter is an unsigned integer that advances by exactly 1 for
  /// every committed MLS operation (Add, Remove, Update, or a receiver-side
  /// auto-commit). It is NOT on the wire (it lives inside the NIP-44-encrypted
  /// kind-445 payload), so reading it per-manager here is the only way to
  /// assert key-rotation progress without decrypting group messages.
  ///
  /// Backed by the same `groupEpoch` accessor the circle-details sheet uses,
  /// so this reads exactly what production reads. Throws if the group does not
  /// exist in this peer's MDK instance.
  ///
  /// Returns an [int] rather than [BigInt] for ergonomic arithmetic in
  /// assertion helpers; MLS epochs are unsigned 64-bit but realistic test
  /// groups stay well within 2^53 (Dart's safe integer range).
  Future<int> currentEpoch(List<int> mlsGroupId) async {
    final epoch = await user.circleManager.groupEpoch(
      mlsGroupId: mlsGroupId,
    );
    return epoch.toInt();
  }

  // NOTE: `stageAndFinalizeSelfUpdate` was removed (Dark Matter DM-4b). It
  // called the legacy-path `self_update` FFI method to manufacture racing /
  // out-of-order commits for the M11 concurrent-commit-convergence proxy
  // scenarios in `e2e_combined.dart` — `self_update` (and
  // `finalizePendingCommit`) no longer exist: MIP-02/03 leaf-key rotation
  // is engine-internal under Dark Matter (see `self_update_provider.dart`),
  // and the engine now owns commit-ordering/convergence for concurrent
  // commits internally rather than exposing a Dart-visible stage-then-
  // finalize-without-publish seam to manufacture them. There is no
  // equivalent FFI call left to build this specific race with. The
  // M11-scenario call sites in `e2e_combined.dart` that depended on this
  // (and on the now-removed `clearPendingCommit` election helper) test the
  // concurrent-commit-fork problem class Dark Matter's engine is adopted
  // specifically to own — re-designing that coverage against the new
  // engine belongs with the Rust-side black-box convergence e2e the
  // migration plan calls for (`MDK_DARKMATTER_MIGRATION_PLAN.md` §5.7),
  // not a mechanical Dart port.

  /// Releases the underlying [TestUser] and this peer's driver pool.
  Future<void> dispose() async {
    await _driver?.shutdown();
    await user.dispose();
  }

  /// This peer's fanout driver pool, opened on first use: every location it
  /// seals and every event it takes in goes through it, as in production.
  RelayManagerFfi? _driver;
  Future<RelayManagerFfi> _driverPool() async =>
      _driver ??= await RelayManagerFfi.newInstance();

  /// Takes [eventJson] in through this peer's driver, as production's poll
  /// does, and answers what it handed back.
  Future<List<LocationMessageResultFfi>> ingest(String eventJson) async =>
      ingestForTest(
        relay: await _driverPool(),
        circle: user.circleManager,
        eventJson: eventJson,
      );

  // ===========================================================================
  // Internal helpers
  // ===========================================================================

  static String _bytesToHex(List<int> bytes) =>
      bytes.map((b) => b.toRadixString(16).padLeft(2, '0')).join();

  /// Per-process salted handle for a pubkey (Security Rule 15 / the Log
  /// anonymity pillar): a truncated hex prefix is still a partial
  /// identifier, so this never slices the string — it aliases it.
  static String _pkHandle(String hex) =>
      logAliasHandle(LogAliasClass.peer, hex);

  /// Same, for an event id — a distinct [LogAliasClass] so a pubkey and an
  /// event id that happen to share bytes never alias to the same handle.
  static String _eventHandle(String hex) =>
      logAliasHandle(LogAliasClass.event, hex);
}
