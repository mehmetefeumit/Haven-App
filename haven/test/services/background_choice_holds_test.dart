/// A choice against background sends holds: each test makes the choice, then
/// has a background wake try to send.
///
/// The wake is the real one (`CatchupService.runCatchup`, over the real gate).
/// What the bridge does with the token and the permission it is handed is the
/// core's (`haven-core`), modelled by [FakeSendsLatch.mayBegin].
library;

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:haven/l10n/app_localizations.dart';
import 'package:haven/src/constants/location.dart';
import 'package:haven/src/providers/location_disclosure_provider.dart';
import 'package:haven/src/providers/service_providers.dart';
import 'package:haven/src/rust/api.dart';
import 'package:haven/src/services/background_sends_gate.dart';
import 'package:haven/src/services/background_sends_permission.dart';
import 'package:haven/src/services/catchup_service.dart';
import 'package:haven/src/services/ios_background_session_service.dart';
import 'package:haven/src/services/relay_service.dart';
import 'package:haven/src/test_keys.dart';
import 'package:shared_preferences/shared_preferences.dart';

import '../helpers/fake_background_sends.dart';
import '../mocks/mock_relay_service.dart';

/// The bridge's side of a wake: it begins its change only under what it was
/// handed, checked when it holds the session.
class _Relay extends MockRelayService {
  /// Runs while a wake waits for the session, after its gate was read.
  Future<void> Function()? whileWaiting;

  /// How many wakes got here, and how many began their change.
  int wakes = 0;
  int begun = 0;

  @override
  Future<CatchupResult> runCatchup({
    required CircleManagerFfi circle,
    required String ownPubkeyHex,
    required BackgroundSendsFfi sends,
    int maxDurationSecs = 20,
  }) async {
    wakes++;
    await whileWaiting?.call();
    if (mayBegin(sends)) begun++;
    return const CatchupResult.empty();
  }
}

class _Manager extends Fake implements CircleManagerFfi {}

/// A background wake over [relay], as the operating system starts one.
Future<void> _wake(_Relay relay, BackgroundSendsPermission permission) =>
    CatchupService(
      gate: BackgroundSendsGate(latch: relay, permission: permission),
      relayService: relay,
      circleManagerFactory: () async => _Manager(),
      ownPubkeyHex: () async => 'own',
    ).runCatchup(isBackgroundWake: true);

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  late _Relay relay;

  setUp(() {
    relay = _Relay();
    SharedPreferences.setMockInitialValues({
      kBackgroundSharingKey: true,
      kLocationDisclosureAcceptedKey: true,
      kLocationDisclosureBackgroundAcceptedKey: true,
    });
  });

  for (final agrees in [false, true]) {
    testWidgets('${agrees ? 'Agree' : '"Not now"'} on the updated disclosure: '
        '${agrees ? 'a later wake may send' : 'neither a wake already '
                  'waiting nor a later one begins a send'}', (tester) async {
      late WidgetRef app;
      await tester.pumpWidget(
        ProviderScope(
          overrides: [relayServiceProvider.overrideWithValue(relay)],
          child: MaterialApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: Consumer(
              builder: (context, ref, _) {
                app = ref;
                return const Scaffold();
              },
            ),
          ),
        ),
      );

      // The wake under way was told yes: only the choice can stop it.
      relay.whileWaiting = () async {
        final asked = app
            .read(locationDisclosureControllerProvider.notifier)
            .reconfirmBackgroundIfOwed(tester.element(find.byType(Scaffold)));
        await tester.pumpAndSettle();
        await tester.tap(
          find.byKey(
            agrees
                ? WidgetKeys.locationDisclosureAgree
                : WidgetKeys.locationDisclosureNotNow,
          ),
        );
        await tester.pumpAndSettle();
        expect(await asked, agrees, reason: 'premise: the choice was made');
      };
      await _wake(relay, FakeSendsPermission());
      expect(relay.wakes, 1, reason: 'premise');
      expect(relay.begun, agrees ? 1 : 0);

      // The platform's own rule reads the acceptance the choice left behind.
      relay.whileWaiting = null;
      final prefs = await SharedPreferences.getInstance();
      await _wake(
        relay,
        FakeSendsPermission(
          answer: backgroundResumeDisclosureAcceptedIn(prefs, isIOS: false),
        ),
      );
      expect(relay.wakes, 2, reason: 'premise');
      expect(relay.begun, agrees ? 2 : 0);
    });
  }

  test('Always lost on iOS: neither a wake already waiting nor a later one '
      'begins a send', () async {
    // The native handler's answer, over the channel it answers on.
    var always = true;
    const channel = MethodChannelIosBackgroundSessionService.channel;
    final messenger =
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
          ..setMockMethodCallHandler(
            channel,
            (call) async => call.method == 'backgroundSendsPermitted' && always,
          );
    addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
    const permission = MethodChannelBackgroundSendsPermission.ios();

    await _wake(relay, permission);
    expect(relay.begun, 1, reason: 'premise: under Always a wake sends');

    relay.whileWaiting = () async {
      always = false;
      await handleIosBackgroundSendsEnd(const MethodCall('alwaysLost'), relay);
    };
    await _wake(relay, permission);
    expect(relay.wakes, 2, reason: 'premise');
    expect(relay.begun, 1, reason: 'it was told yes before the choice');

    relay.whileWaiting = null;
    await _wake(relay, permission);
    expect(relay.wakes, 3, reason: 'premise');
    expect(relay.begun, 1);
  });
}
