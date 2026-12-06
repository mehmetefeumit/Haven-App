/// First-run onboarding on a device, online: the real intro and create-identity
/// screens, driven by key from a fresh install with nothing pre-seeded, against
/// one hermetic relay per relay plane — then what reached which relay, read
/// from each relay's store, and what a user sees after a restart.
///
/// The runner starts every store below empty for this target
/// (`run-integration-tests.sh`, `PLANE_FIRST_PORT` and `PLANE_RELAYS`):
///
/// ```text
/// account    defaultStrfryUrl (7777)  the inbox AND KeyPackage seed: the
///                                     default-relay override seeds both lists
/// discovery  :7781                    the lookup plane
/// profile    :7778, :7779, :7780      the kind-0 pool (PROFILE_POOL_MIN = 3)
/// location   locationRelayUrl (:7782) HAVEN_E2E_LOCATION_RELAY, built into
///                                     this target's APK only
/// ```
///
/// The account relay is both own lists at once, so this topology cannot tell
/// the inbox plane from the KeyPackage plane; `relay_two_plane_privacy_test`
/// separates those two. strfry refuses an event whose signature does not
/// verify, so an event stored under the identity's pubkey is one it signed.
///
/// The location disclosure is answered "Not now" (onboarding's and the map's):
/// agreeing opens Android's "Allow all the time" page, a native excursion this
/// lane does not drive, and declining is a path every user may take.
library;

import 'dart:convert';

import 'package:flutter/foundation.dart' show debugPrint, setEquals;
import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:haven/l10n/app_localizations.dart';
import 'package:haven/main.dart';
import 'package:haven/src/pages/identity_page.dart' show IdentityPage;
import 'package:haven/src/pages/map_shell.dart';
import 'package:haven/src/pages/onboarding/create_identity_screen.dart';
import 'package:haven/src/pages/onboarding/intro_screen.dart';
import 'package:haven/src/pages/onboarding/onboarding_shell.dart';
import 'package:haven/src/providers/identity_provider.dart'
    show identityProvider;
import 'package:haven/src/providers/live_sync_provider.dart'
    show liveSyncEnabled;
import 'package:haven/src/providers/onboarding_provider.dart';
import 'package:haven/src/providers/own_reachability_provider.dart';
import 'package:haven/src/providers/relay_preferences_provider.dart'
    show normalizeRelayUrlForComparison;
import 'package:haven/src/providers/service_providers.dart';
import 'package:haven/src/rust/api.dart' show isSessionLive;
import 'package:haven/src/services/data_directory_provider.dart';
import 'package:haven/src/services/identity_secure_storage.dart';
import 'package:haven/src/test_keys.dart';
import 'package:haven/src/utils/log_alias.dart' show magnitudeBucket;
import 'package:haven/src/widgets/identity/display_name_card.dart'
    show DisplayNameCard;
import 'package:integration_test/integration_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'e2e/_lib/app_lifecycle.dart';
import 'e2e/_lib/fake_location_service.dart';
import 'e2e/_lib/pump_helpers.dart';
import 'e2e/_lib/test_relay.dart';
import 'e2e/_lib/test_user.dart';
import 'e2e/_lib/throw_time_error_capture.dart';

/// The plane stores' ports; `run-integration-tests.sh`'s self-test holds these
/// to its `PLANE_FIRST_PORT` and `PLANE_RELAYS` and to the location define
/// the build passes.
const List<int> _kProfilePorts = [7778, 7779, 7780];
const int _kDiscoveryPort = 7781;
const int _kLocationPort = 7782;

String _onHost(int port) => 'ws://${Uri.parse(defaultStrfryUrl).host}:$port';

/// From `pumpWidget` to a mounted screen: Rust start-up, the keyring and the
/// database open.
const Duration _kAppStart = Duration(minutes: 1);

/// The create tap to the disclosure that follows a reachable account:
/// `CreateIdentityScreen.finishSetupTimeout` (60 s), after which it shows its
/// setup error instead, plus the identity, seed and save before it.
const Duration _kFinishSetup = Duration(seconds: 90);

/// A relay-store condition the app's own publishes must meet: the kind-0 is
/// fire-and-forget behind the onboarding wait, as `e2e_profile_*` bound it.
const Duration _kOnRelays = Duration(seconds: 90);

/// A maintenance pass in flight when the app stops, and the one queued behind
/// it, each holding the session (Security Rule 14) until it returns.
const Duration _kPassesInFlight = Duration(minutes: 2);

/// Two app starts, the finish-setup wait, the relay waits and the stop, well
/// inside the runner's 10-minute drive bound.
const Duration _kTestTimeout = Duration(minutes: 9);

/// What each plane may hold once onboarding is done, every event of it this
/// identity's; nothing else exists to write to a store this target started.
const Set<int> _kAccountKinds = {10002, 10050, 30443};
const Set<int> _kDiscoveryKinds = {10002, 10050};
const Set<int> _kProfileKinds = {0};

Set<String> _named(Map<String, dynamic> event) {
  final tag = event['kind'] == 10050 ? 'relay' : 'r';
  return {
    for (final t in event['tags'] as List<dynamic>)
      if (t is List && t.length >= 2 && t[0] == tag && t[1] is String)
        normalizeRelayUrlForComparison(t[1] as String),
  };
}

/// The newest replaceable copy of [kind] by [author] (NIP-01: newest
/// `created_at`, the lower id on a tie).
Map<String, dynamic>? _newest(
  Iterable<Map<String, dynamic>> events,
  int kind,
  String author,
) {
  Map<String, dynamic>? newest;
  for (final e in events) {
    if (e['kind'] != kind || e['pubkey'] != author) continue;
    final at = e['created_at'] as int;
    final best = newest?['created_at'] as int?;
    if (best == null ||
        at > best ||
        (at == best &&
            (e['id'] as String).compareTo(newest!['id'] as String) < 0)) {
      newest = e;
    }
  }
  return newest;
}

bool _names(Map<String, dynamic>? event, List<String> addresses) =>
    event != null &&
    setEquals(_named(event), {
      for (final a in addresses) normalizeRelayUrlForComparison(a),
    });

bool _profileNamed(Map<String, dynamic>? event, String pseudonym) {
  if (event == null) return false;
  final content = jsonDecode(event['content'] as String);
  return content is Map<String, dynamic> &&
      content['name'] == pseudonym &&
      content['display_name'] == pseudonym;
}

Future<List<Map<String, dynamic>>> _stored(TestRelay store) async => [
  for (final e in await store.dumpStore()) e.raw,
];

Future<bool> _identityStored() async =>
    await identitySecureStorage.read(key: identityStorageKey) != null;

/// One store per plane, with the role a failure names it by.
final class _Plane {
  _Plane(this.role, this.store, this.kinds);

  final String role;
  final TestRelay store;
  final Set<int> kinds;
}

void main() {
  IntegrationTestWidgetsFlutterBinding.ensureInitialized();
  resumeAppBeforeEachTest();

  testWidgets(
    'a fresh install onboards online: its lists, KeyPackage and profile reach '
    'their own planes only, and a restart lands on the map with the same name',
    (tester) async {
      installThrowTimeErrorLogging();
      const account = defaultStrfryUrl;
      final discovery = _onHost(_kDiscoveryPort);
      final profile = [for (final p in _kProfilePorts) _onHost(p)];
      expect(
        locationRelayUrl == _onHost(_kLocationPort),
        isTrue,
        reason:
            'the APK of this target must be built with its location relay '
            '(build-integration-apks.sh), or the location plane is unread',
      );

      await TestUser.bootstrapProcess(
        relays: [account],
        profileRelays: profile,
        discoveryRelays: [discovery],
      );
      final prefs = await SharedPreferences.getInstance();
      expect(
        await _identityStored(),
        isFalse,
        reason: 'a fresh install holds no identity',
      );
      expect(
        prefs.getBool(kOnboardingIntroSeenKey) == null &&
            prefs.getBool(kOnboardingCompletedKey) == null,
        isTrue,
        reason: 'a fresh install has written no onboarding flag',
      );

      final planes = <_Plane>[
        _Plane('account', await connectProbeRelay(account), _kAccountKinds),
        _Plane(
          'discovery',
          await connectProbeRelay(discovery),
          _kDiscoveryKinds,
        ),
        for (var i = 0; i < profile.length; i++)
          _Plane(
            'profile ${i + 1}',
            await connectProbeRelay(profile[i]),
            _kProfileKinds,
          ),
        _Plane('location', await connectProbeRelay(locationRelayUrl), const {}),
      ];
      final accountStore = planes[0].store;
      final discoveryStore = planes[1].store;
      final profileStores = [
        for (final p in planes.where((p) => p.role.startsWith('profile')))
          p.store,
      ];
      // Everything a store holds at the end was sent after this point.
      for (final plane in planes) {
        expect(
          (await plane.store.dumpStore()).isEmpty,
          isTrue,
          reason: 'the ${plane.role} store starts empty',
        );
      }

      // The flags as main() loads them before runApp.
      Future<OnboardingFlags> launchFlags() async =>
          loadInitialOnboardingFlags(hasIdentity: await _identityStored());

      Widget app(OnboardingFlags flags) {
        return ProviderScope(
          overrides: [
            onboardingControllerProvider.overrideWith(
              (ref) => OnboardingController(flags),
            ),
            locationServiceProvider.overrideWithValue(
              FakeLocationService(
                latitude: aliceFakeLatitude,
                longitude: aliceFakeLongitude,
              ),
            ),
          ],
          child: const HavenApp(),
        );
      }

      ProviderContainer container() => ProviderScope.containerOf(
        tester.element(find.byType(HavenApp)),
        listen: false,
      );

      // Pumps while [condition] is read, so the app keeps running meanwhile.
      Future<void> pumpUntilTrue(
        Future<bool> Function() condition, {
        required String what,
        required Duration timeout,
      }) async {
        final deadline = DateTime.now().add(timeout);
        while (DateTime.now().isBefore(deadline)) {
          await tester.pump(const Duration(milliseconds: 500));
          if (await condition()) return;
        }
        fail('"$what" did not hold within ${timeout.inSeconds}s.');
      }

      // MapPage asks for the foreground disclosure at every mount until it is
      // agreed to.
      Future<void> declineMapDisclosure(String step) async {
        final notNow = find.byKey(WidgetKeys.locationDisclosureNotNow);
        await pumpUntilFound(
          tester,
          notNow,
          timeout: _kAppStart,
          description: '[$step] the location disclosure on the map',
        );
        await tapWhenHittable(tester, notNow);
        await pumpUntilGone(
          tester,
          notNow,
          description: '[$step] the disclosure, dismissed',
        );
      }

      // The database's single session (Security Rule 14) must be free before
      // the next app opens it: the engine stops, the circle service drops its
      // handle, and a pass still running holds one more until it returns.
      Future<void> stopApp() async {
        final dataDir = await const PathProviderDataDirectory()
            .getDataDirectory();
        final c = container();
        await pumpUntilCondition(
          tester,
          () =>
              !(c.read(maintenanceServiceProvider).ownRelayBoard()?.running ??
                  false),
          description: 'no maintenance pass is running as the app stops',
          timeout: _kPassesInFlight,
        );
        if (liveSyncEnabled) await c.read(subscriptionServiceProvider).stop();
        await c.read(circleServiceProvider).closeAndInvalidate();
        await tester.pumpWidget(const SizedBox.shrink());
        await pumpUntilTrue(
          () async => !await isSessionLive(dataDir: dataDir),
          what: 'the stopped app released the session',
          timeout: _kPassesInFlight,
        );
      }

      var appRunning = false;
      try {
        // ---------------------------------------------------------------
        // 1. Onboarding, through the UI.
        // ---------------------------------------------------------------
        final firstFlags = await launchFlags();
        expectAppResumed();
        await tester.pumpWidget(app(firstFlags));
        appRunning = true;
        await pumpUntilFound(
          tester,
          find.byType(IntroScreen),
          timeout: _kAppStart,
          description: 'the intro screen of a fresh install',
        );
        await tapWhenHittable(tester, find.byKey(WidgetKeys.introCta));
        final nameField = find.descendant(
          of: find.byType(CreateIdentityScreen),
          matching: find.byType(TextField),
        );
        await pumpUntilFound(
          tester,
          nameField,
          description: 'the create-identity screen',
        );
        final pseudonym = tester.widget<TextField>(nameField).controller!.text;
        expect(
          pseudonym.trim().isNotEmpty && pseudonym.trim() == pseudonym,
          isTrue,
          reason: 'the display-name field is pre-filled with a pseudonym',
        );

        await tapWhenHittable(tester, find.byKey(WidgetKeys.createIdentityCta));
        final disclosure = find.byKey(WidgetKeys.locationDisclosureNotNow);
        final setupError = find.byKey(WidgetKeys.createIdentitySetupError);
        await pumpUntilCondition(
          tester,
          () =>
              disclosure.evaluate().isNotEmpty ||
              setupError.evaluate().isNotEmpty,
          description: 'finishing setup ended',
          timeout: _kFinishSetup,
        );
        expect(
          setupError,
          findsNothing,
          reason:
              'finishing setup failed: the relay lists and KeyPackage were '
              'not proven where an inviter looks',
        );
        await tapWhenHittable(tester, disclosure);
        await pumpUntilFound(
          tester,
          find.byType(MapShell),
          timeout: _kAppStart,
          description: 'the map after onboarding',
        );
        await pumpUntilCondition(
          tester,
          () => container().read(identityProvider).valueOrNull != null,
          description: 'the created identity resolved',
          timeout: _kAppStart,
        );
        final me = container().read(identityProvider).requireValue!.pubkeyHex;
        expect(
          container().read(ownReachabilityProvider).status ==
              OwnReachability.ready,
          isTrue,
          reason: 'onboarding ends only once the account is reachable',
        );
        expect(
          prefs.getBool(kOnboardingCompletedKey),
          isTrue,
          reason: 'onboarding is persisted as complete',
        );
        await declineMapDisclosure('first run');
        debugPrint('[onboarding-online] onboarding reached the map');

        // ---------------------------------------------------------------
        // 2. What reached the relays.
        // ---------------------------------------------------------------
        await pumpUntilTrue(
          () async {
            final held = await _stored(accountStore);
            return _names(_newest(held, 10002, me), [account]) &&
                _names(_newest(held, 10050, me), [account]) &&
                _newest(held, 30443, me) != null;
          },
          what: 'the account store serves both lists and the KeyPackage',
          timeout: _kOnRelays,
        );
        await pumpUntilTrue(
          () async {
            final held = await _stored(discoveryStore);
            return _names(_newest(held, 10002, me), [account]) &&
                _names(_newest(held, 10050, me), [account]);
          },
          what: 'the discovery store serves a copy of both lists',
          timeout: _kOnRelays,
        );
        for (var i = 0; i < profileStores.length; i++) {
          await pumpUntilTrue(
            () async => _profileNamed(
              _newest(await _stored(profileStores[i]), 0, me),
              pseudonym,
            ),
            what: 'profile ${i + 1} serves the kind-0 named as the field was',
            timeout: _kOnRelays,
          );
        }
        debugPrint('[onboarding-online] every plane holds its events');

        // ---------------------------------------------------------------
        // 3. A restart: the persisted flags, the same identity and name.
        // ---------------------------------------------------------------
        await stopApp();
        appRunning = false;
        final restartFlags = await launchFlags();
        expect(
          restartFlags.completed,
          isTrue,
          reason: 'a restart reads onboarding as complete',
        );
        expectAppResumed();
        await tester.pumpWidget(app(restartFlags));
        appRunning = true;
        await pumpUntilFound(
          tester,
          find.byType(MapShell),
          timeout: _kAppStart,
          description: 'the map after a restart',
        );
        expect(
          find.byType(OnboardingShell),
          findsNothing,
          reason: 'a restart does not show onboarding again',
        );
        await pumpUntilCondition(
          tester,
          () => container().read(identityProvider).valueOrNull != null,
          description: 'the stored identity resolved after a restart',
          timeout: _kAppStart,
        );
        expect(
          container().read(identityProvider).requireValue!.pubkeyHex == me,
          isTrue,
          reason: 'a restart loads the identity onboarding created',
        );
        await declineMapDisclosure('restart');

        final l10n = AppLocalizations.of(tester.element(find.byType(MapShell)));
        await tapWhenHittable(tester, find.byTooltip(l10n.commonSettings));
        await pumpUntilFound(
          tester,
          find.text(l10n.settingsIdentityTitle),
          description: 'the Settings page',
        );
        await tapWhenHittable(tester, find.text(l10n.settingsIdentityTitle));
        await pumpUntilFound(
          tester,
          find.byType(IdentityPage),
          description: 'the Identity page',
        );
        final shownName = find.descendant(
          of: find.byType(DisplayNameCard),
          matching: find.byType(TextField),
        );
        await pumpUntilCondition(
          tester,
          () =>
              shownName.evaluate().length == 1 &&
              tester.widget<TextField>(shownName).controller!.text == pseudonym,
          description: 'the Identity page shows the onboarding name',
        );

        // ---------------------------------------------------------------
        // 4. Nothing reached a plane it does not belong to.
        // ---------------------------------------------------------------
        for (final plane in planes) {
          final held = await _stored(plane.store);
          final foreign = held.where((e) => e['pubkey'] != me).length;
          final kinds = {for (final e in held) e['kind'] as int};
          expect(
            foreign,
            0,
            reason:
                'every event on the ${plane.role} store is by this identity: '
                'nothing else was created, so no ephemeral-key kind 445 and no '
                'gift-wrapped kind 1059 either',
          );
          expect(
            kinds,
            plane.kinds,
            reason: 'the ${plane.role} store holds exactly its own kinds',
          );
          debugPrint(
            '[onboarding-online] ${plane.role}: '
            '${magnitudeBucket(held.length)} event(s), all within its plane',
          );
        }
        expect(
          (await _stored(accountStore)).where((e) => e['kind'] == 30443).length,
          1,
          reason: 'exactly one KeyPackage is current on the account store',
        );
      } finally {
        for (final plane in planes) {
          await plane.store.dispose();
        }
        if (appRunning) {
          try {
            await stopApp();
          } on Object catch (e) {
            // The body's own failure, if any, is the verdict.
            debugPrint(
              '[onboarding-online] app teardown failed: ${e.runtimeType}',
            );
          }
        }
        await TestUser.clearPreSeededIdentity();
      }
    },
    timeout: const Timeout(_kTestTimeout),
  );
}
