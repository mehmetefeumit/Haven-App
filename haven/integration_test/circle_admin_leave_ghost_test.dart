/// A sole admin's leave hands the circle over first.
///
/// An admin who left without a successor would leave the others an admin-less
/// circle, or, where MDK ignored the leave, a member who is gone and still on
/// every roster (the ghost). So one press of Leave does three things in order
/// (`haven-core` `Publishing::hand_over_and_leave`): the successor is made an
/// admin, the leaver steps down, and only then is the leave proposed.
///
/// Alice, the only admin, leaves a circle Bob is in, through the driver the
/// app's own Leave button calls and against a real relay. That a relay holds
/// the proposal, and that Alice's copy then shows Bob as the only admin,
/// proves the order: a commit is applied only once a relay acknowledged it,
/// and MDK lets no admin propose their own removal. The core holds the same end
/// while relays refuse and members leave (`relay/live_sync/refused_changes.rs`
/// `a_sole_admins_leave_hands_the_circle_to_a_member_who_stays`). That the
/// remaining members then drop the leaver is `e2e_combined.dart` PHASE 5.
library;

import 'dart:io';

import 'package:flutter/foundation.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:haven/src/rust/api.dart';
import 'package:integration_test/integration_test.dart';

import 'e2e/_lib/circle_creation.dart'
    show createCircleDelivered, joinDeliveredWelcome;
import 'e2e/_lib/driven_leave.dart';
import 'e2e/_lib/test_user.dart';
import 'e2e/_lib/throw_time_error_capture.dart';

/// Sentinel seeds — deterministic, public test values. Mirror the
/// `aliceSeed` / `bobSeed` constants in
/// `integration_test/e2e/_lib/test_user.dart`.
final Uint8List _aliceSeed = Uint8List.fromList(List<int>.filled(32, 1));
final Uint8List _bobSeed = Uint8List.fromList(List<int>.filled(32, 2));

/// Synthetic relay URL embedded into MIP-00 KeyPackage and MIP-04 Welcome
/// events.
///
/// This is an FFI-level test: the Welcome passes directly between the two
/// `CircleManagerFfi` instances, and the relay carries only Bob's KeyPackage
/// and what Alice's driven leave sends, each commit applied on its
/// acknowledgement.
///
/// Resolved via `--dart-define=HAVEN_E2E_RELAY=…` so the CI workflow's
/// hermetic strfry URL flows through to this test on the emulator; falls
/// back to `ws://localhost:7777` for local runs. The default mirrors
/// `integration_test/e2e/_lib/test_relay.dart::defaultStrfryUrl`; if the
/// env-var contract ever changes, update both sites and the workflow YAML.
const String _testRelayUrl = String.fromEnvironment(
  'HAVEN_E2E_RELAY',
  defaultValue: 'ws://localhost:7777',
);

void main() {
  IntegrationTestWidgetsFlutterBinding.ensureInitialized();

  setUpAll(() async {
    // Full hermetic process bootstrap, shared with the e2e lanes
    // (test_user.dart): Rust bridge init, in-memory keyring (so the test
    // doesn't need a platform Keystore/Keychain), the debug-only
    // loopback-`ws://` opt-in (so `_testRelayUrl` passes every Rust
    // `validate_relay_urls` call site), and the default-relay override.
    // The override is load-bearing for Dark Matter's KeyPackage discovery:
    // `fetchMemberKeypackage`'s cascade ends at the discovery (lookup) plane,
    // which mirrors the default-relay override in debug builds — without
    // it, the fetch below would consult the PUBLIC indexers (non-hermetic,
    // and Bob's KeyPackage only exists on the local strfry → null).
    await TestUser.bootstrapProcess(relays: [_testRelayUrl]);
  });

  group('Sole admin leave (FFI)', () {
    // testWidgets (not bare test): only a testWidgets body's failure reaches
    // the integration binding's results map and can fail the `flutter drive`
    // build. A bare test() failure is swallowed by integrationDriver — which
    // would silently hide a regression of this exact promise. See
    // test/lints/integration_test_propagation_test.dart. The `tester` is unused
    // (this drives the FFI directly, no widget tree).
    testWidgets("a sole admin's leave hands the circle over first", (
      tester,
    ) async {
      installThrowTimeErrorLogging();
      // ----------------------------------------------------------------
      // Per-test isolated data directories so a re-run can't pick up
      // SQLCipher state from a previous attempt.
      // ----------------------------------------------------------------
      final aliceDir = await Directory.systemTemp.createTemp(
        'ghost_admin_alice_',
      );
      final bobDir = await Directory.systemTemp.createTemp('ghost_admin_bob_');

      try {
        // --------------------------------------------------------------
        // Two identities loaded from sentinel seeds.
        // --------------------------------------------------------------
        final aliceIdent = await NostrIdentityManager.newInstance();
        final alicePublic = await aliceIdent.loadFromBytes(
          secretBytes: _aliceSeed,
        );
        final alicePubkeyHex = alicePublic.pubkeyHex;
        final aliceSecret = await aliceIdent.getSecretBytes();

        final bobIdent = await NostrIdentityManager.newInstance();
        final bobPub = await bobIdent.loadFromBytes(secretBytes: _bobSeed);
        final bobSecret = await bobIdent.getSecretBytes();

        // --------------------------------------------------------------
        // Two CircleManagerFfi instances — one per party. Dark Matter
        // (DM-4): construction hard-requires the identity secret bytes.
        // --------------------------------------------------------------
        final aliceCircle = await CircleManagerFfi.newInstance(
          dataDir: aliceDir.path,
          identitySecretBytes: aliceSecret,
        );
        final bobCircle = await CircleManagerFfi.newInstance(
          dataDir: bobDir.path,
          identitySecretBytes: bobSecret,
        );

        // --------------------------------------------------------------
        // 1. Bob publishes a KeyPackage so Alice can include him, via the
        //    Dark Matter maintain-key-package path (the ONE publish path).
        //    It probes/publishes to Bob's OWN NIP-65 relays, so seed that
        //    list with the test relay first.
        // --------------------------------------------------------------
        await bobCircle.addUserRelay(
          url: _testRelayUrl,
          relayType: RelayTypeFfi.nip65,
        );
        final bobRelayManager = await RelayManagerFfi.newInstance();
        await bobRelayManager.maintainKeyPackage(
          circle: bobCircle,
          identitySecretBytes: bobSecret,
        );
        final bobKpJson = (await bobRelayManager.fetchMemberKeypackage(
          pubkey: bobPub.pubkeyHex,
          circle: aliceCircle,
        )).member?.keyPackageJson;
        expect(
          bobKpJson,
          isNotNull,
          reason: 'Bob must have a discoverable KeyPackage',
        );

        // --------------------------------------------------------------
        // 2. Alice creates the circle with Bob as the only member.
        //    Alice is the sole admin.
        // --------------------------------------------------------------
        final creation = await createCircleDelivered(
          manager: aliceCircle,
          relayManager: bobRelayManager,
          identitySecretBytes: aliceSecret,
          members: [
            MemberKeyPackageFfi(
              keyPackageJson: bobKpJson!,
              authorNpub: bobPub.npub,
              inboxRelays: const <String>[_testRelayUrl],
              nip65Relays: const <String>[_testRelayUrl],
              nip65WriteRelays: const <String>[_testRelayUrl],
            ),
          ],
          name: 'Ghost Admin Test',
          circleType: 'location_sharing',
          relays: const <String>[_testRelayUrl],
          scenario: 'ghost',
        );
        final mlsGroupId = Uint8List.fromList(creation.circle.mlsGroupId);

        // --------------------------------------------------------------
        // 3. Bob takes the gift-wrap off the relay and accepts.
        // --------------------------------------------------------------
        await joinDeliveredWelcome(
          relayManager: bobRelayManager,
          invitee: bobCircle,
          inviteeSecretBytes: bobSecret,
          relays: const <String>[_testRelayUrl],
          scenario: 'ghost',
        );

        // --------------------------------------------------------------
        // 4. Alice is the only admin: with a second one there would be
        //    nothing to hand over, and the leave below would prove nothing.
        // --------------------------------------------------------------
        Future<Map<String, bool>> isAdminByMember() async => {
          for (final m in await aliceCircle.getMembers(mlsGroupId: mlsGroupId))
            m.pubkey.toLowerCase(): m.isAdmin,
        };
        final alice = alicePubkeyHex.toLowerCase();
        final bob = bobPub.pubkeyHex.toLowerCase();
        final before = await isAdminByMember();
        expect(before[alice], isTrue, reason: 'premise: Alice is an admin');
        expect(before[bob], isFalse, reason: 'premise: Bob is not');

        // --------------------------------------------------------------
        // 5. Alice leaves. Bob takes nothing in here, so the leave stands
        //    at its proposal and Alice's copy still names them both.
        // --------------------------------------------------------------
        await proposeLeaveForTest(
          relay: bobRelayManager,
          circle: aliceCircle,
          mlsGroupId: mlsGroupId,
        );

        final after = await isAdminByMember();
        expect(
          after[bob],
          isTrue,
          reason:
              'Alice left without making Bob an admin: the circle he '
              'stays in has nobody who can change it',
        );
        expect(
          after[alice],
          isFalse,
          reason:
              'Alice proposed her leave without stepping down: the '
              'others would ignore it and keep her on their roster',
        );
        debugPrint('[admin_leave_test] OK — handed over, then proposed');
      } finally {
        // Best-effort cleanup.
        try {
          await aliceDir.delete(recursive: true);
        } on Object catch (_) {}
        try {
          await bobDir.delete(recursive: true);
        } on Object catch (_) {}
      }
    }, timeout: const Timeout(Duration(minutes: 2)));
  });
}
