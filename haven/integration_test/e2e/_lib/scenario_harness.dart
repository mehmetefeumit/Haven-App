/// Per-scenario setup shared by all E2E tests.
///
/// Scenarios call [ScenarioHarness.bootstrap] in `setUpAll`. The harness
/// initialises the Rust bridge, installs the test-only keyring + relay
/// overrides, parses the dart-define role parameter, and returns a context
/// the scenario uses to access its `TestUser`s and the strfry probe.
library;

import 'package:flutter/foundation.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:haven/src/utils/image_picker_config.dart';
import 'package:integration_test/integration_test.dart';

import 'test_relay.dart';
import 'test_user.dart';

/// Which role this Patrol process is driving in a multi-instance scenario.
///
/// Set by `--dart-define=HAVEN_E2E_ROLE=alice|bob|carol|solo` when
/// launching the scenario. Single-process scenarios use [solo].
enum ScenarioRole {
  /// Single-instance scenario (the test process drives the whole flow).
  solo,

  /// Multi-instance scenario, this process plays Alice (admin / inviter).
  alice,

  /// Multi-instance scenario, this process plays Bob (first joiner).
  bob,

  /// Multi-instance scenario, this process plays Carol (second joiner).
  ///
  /// Used by the 3-user combined scenario to test admin leave + post-
  /// handoff non-admin leave with a stable two-member residual group.
  carol;

  static ScenarioRole fromEnvironment() {
    const value = String.fromEnvironment(
      'HAVEN_E2E_ROLE',
      defaultValue: 'solo',
    );
    return switch (value) {
      'alice' => ScenarioRole.alice,
      'bob' => ScenarioRole.bob,
      'carol' => ScenarioRole.carol,
      'solo' || '' => ScenarioRole.solo,
      _ => throw StateError('Unknown HAVEN_E2E_ROLE: "$value"'),
    };
  }
}

/// Shared per-scenario context. Built by [ScenarioHarness.bootstrap].
class ScenarioContext {
  ScenarioContext._({required this.role, required this.relay});

  /// The role this process is driving.
  final ScenarioRole role;

  /// The probe-layer relay client. Use [TestRelay.firstWhere] to
  /// synchronize between roles.
  final TestRelay relay;
}

/// Per-process bootstrap: once per process (a `setUpAll`), because the relay
/// overrides are install-once and a second call throws "already installed".
abstract final class ScenarioHarness {
  /// Initialises the integration-test binding, the Rust bridge, the
  /// in-memory keyring backend, the relay override, and opens a probe
  /// connection to the strfry relay.
  ///
  /// Returns a [ScenarioContext] the scenario should keep until the end
  /// of the test (calling [ScenarioContext.relay].dispose() in `tearDownAll`).
  /// [profileRelays] — the kind-0 (profile-plane) pool for scenarios that
  /// actually exercise it. Omit it and the profile plane is pointed at the
  /// circle relay, which makes it fail CLOSED (the contamination ledger
  /// excludes it, so the pool underflows and kind-0 never reaches the network)
  /// — the right default for every scenario that does not test profiles.
  ///
  /// Pass it here rather than calling `setProfileRelaysForTest` after
  /// bootstrapping: the Rust override is install-once, so a second install site
  /// throws "already installed" (CI run 30753193231). [blossomServers] — the
  /// ordered upload servers — follows the same rule (see
  /// [TestUser.bootstrapProcess]).
  ///
  /// The image picker is configured as production's `main()` configures it
  /// (`configureImagePicker`), which no integration target runs: without it a
  /// target that opens the picker would get image_picker's default document
  /// browser instead of the Photo Picker users get.
  static Future<ScenarioContext> bootstrap({
    String relayUrl = defaultStrfryUrl,
    List<String>? profileRelays,
    List<String>? blossomServers,
  }) async {
    IntegrationTestWidgetsFlutterBinding.ensureInitialized();
    configureImagePicker();
    // The gated relay goes FIRST, the position `relay.damus.io` held in the
    // production inbox seed: a Welcome sent to the first inbox relay alone is
    // then stored where only a read that answers its challenge can reach it.
    await TestUser.bootstrapProcess(
      relays: <String>[
        if (gatedInboxConfigured) gatedInboxRelayUrl,
        relayUrl,
      ],
      profileRelays: profileRelays,
      discoveryRelays: discoveryRelayUrl.isEmpty
          ? null
          : <String>[discoveryRelayUrl],
      harnessOnlyRelays: <String>[
        if (gatedInboxConfigured) gatedStoreProbeUrl,
      ],
      blossomServers: blossomServers,
    );
    final relay = await connectProbeRelay(relayUrl);
    final role = ScenarioRole.fromEnvironment();
    // No relay URL here (Log anonymity pillar: no relay URLs, the hermetic
    // pool included) — `role` alone is enough to confirm bootstrap ran.
    debugPrint('[ScenarioHarness] bootstrapped role=$role');
    return ScenarioContext._(role: role, relay: relay);
  }

  /// Default test timeout — overrides Patrol's overly generous 5-min default.
  /// Use as the `timeout:` argument on `patrolTest` / `testWidgets`.
  static const Timeout defaultTimeout = Timeout(Duration(minutes: 3));
}
