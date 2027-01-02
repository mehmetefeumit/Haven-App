/// Turning background sharing off ends what a background call already under
/// way may still send: stored first, so no later wake reads the old choice,
/// then the latch, then the return to the user.
///
/// Driven over the plugin's own channel, because a store that refuses a write
/// is one of the promises.
library;

import 'package:flutter/services.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:haven/src/constants/location.dart';
import 'package:haven/src/providers/background_location_provider.dart';
import 'package:haven/src/providers/service_providers.dart';
import 'package:haven/src/services/background_location_manager.dart';
import 'package:shared_preferences/shared_preferences.dart';

import '../mocks/mock_relay_service.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  const channel = MethodChannel('plugins.flutter.io/shared_preferences');
  final store = <String, Object>{};

  /// Every write of the consent and every end of the sends, in order.
  final log = <String>[];

  /// What a write answers: true stores it, false or an error does not.
  late bool Function() write;

  setUp(() {
    SharedPreferences.resetStatic();
    log.clear();
    store
      ..clear()
      ..['flutter.$kBackgroundSharingKey'] = true
      ..['flutter.$kLocationDisclosureBackgroundAcceptedKey'] = true;
    write = () => true;
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(channel, (call) async {
          if (call.method == 'getAll') return Map<String, Object>.from(store);
          final args = (call.arguments as Map).cast<String, Object>();
          final key = args['key']! as String;
          if (key != 'flutter.$kBackgroundSharingKey') return true;
          log.add('write ${args['value']}');
          if (!write()) return false;
          store[key] = args['value']!;
          return true;
        });
  });

  tearDown(() {
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(channel, null);
    SharedPreferences.resetStatic();
  });

  Future<BackgroundSharingNotifier> loaded({
    bool isAndroid = false,
    EnsurePermissionsResult permissions = const EnsurePermissionsGranted(),
  }) async {
    final notifier = BackgroundSharingNotifier(
      isAndroid: isAndroid,
      ensurePermissions: () async => permissions,
      endBackgroundSends: () => log.add('end'),
    );
    addTearDown(notifier.dispose);
    await notifier.loaded;
    return notifier;
  }

  test('off: stored, then ended, then returned', () async {
    final notifier = await loaded();
    expect(notifier.state, isTrue, reason: 'premise');
    expect(log, isEmpty, reason: 'loading an accepted choice ends nothing');

    await notifier.setEnabled(enabled: false);
    log.add('returned');

    expect(log, ['write false', 'end', 'returned']);
    expect(store['flutter.$kBackgroundSharingKey'], isFalse);
    expect(notifier.state, isFalse);
  });

  test("as the app wires it, off moves the process's latch", () async {
    final relay = MockRelayService();
    final container = ProviderContainer(
      overrides: [relayServiceProvider.overrideWithValue(relay)],
    );
    addTearDown(container.dispose);
    await container.read(backgroundSharingLoadedProvider.future);
    expect(container.read(backgroundSharingProvider), isTrue);
    expect(relay.sendsEnded, 0);

    await container
        .read(backgroundSharingProvider.notifier)
        .setEnabled(enabled: false);

    expect(relay.sendsEnded, 1);
  });

  test('on ends nothing', () async {
    store['flutter.$kBackgroundSharingKey'] = false;
    final notifier = await loaded();
    await notifier.setEnabled(enabled: true);
    expect(notifier.state, isTrue);
    expect(log, ['write true']);
  });

  test('Android refusing the notification: stored off, then ended', () async {
    final notifier = await loaded(
      isAndroid: true,
      permissions: const EnsurePermissionsNotificationDenied(),
    );
    await notifier.setEnabled(enabled: true);
    log.add('returned');
    expect(notifier.state, isFalse);
    expect(log, ['write false', 'end', 'returned']);
  });

  test('a load that finds no accepted disclosure: stored off, then '
      'ended', () async {
    store.remove('flutter.$kLocationDisclosureBackgroundAcceptedKey');
    final notifier = await loaded();
    expect(notifier.state, isFalse);
    expect(log, ['write false', 'end']);
  });

  for (final (how, refuse) in <(String, bool Function())>[
    ('answers no', () => false),
    ('throws', () => throw PlatformException(code: 'store')),
  ]) {
    test('a store that $how to off still ends the sends, and the switch '
        'shows what the store holds', () async {
      final notifier = await loaded();
      write = refuse;
      await notifier.setEnabled(enabled: false);
      expect(log, ['write false', 'end']);
      expect(
        notifier.state,
        isTrue,
        reason: 'every later wake reads the store, which still says on',
      );
      expect(
        await BackgroundLocationManager.isBackgroundSharingEnabled(),
        isTrue,
        reason: "the catch-up's own read finds what the store holds",
      );
    });

    test('a store that $how to on leaves the switch off', () async {
      store['flutter.$kBackgroundSharingKey'] = false;
      final notifier = await loaded(isAndroid: true);
      write = refuse;
      await notifier.setEnabled(enabled: true);
      expect(notifier.state, isFalse);
      expect(
        await BackgroundLocationManager.isBackgroundSharingEnabled(),
        isFalse,
        reason: 'a choice the store never took lets no wake run',
      );
    });
  }
}
