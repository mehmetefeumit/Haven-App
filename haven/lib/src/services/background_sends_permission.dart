/// May the background send? The user's own choices, read natively.
///
/// Native, because the answer needs the platform's record of a Stop and the
/// live grants, and because it must be readable on every engine: the UI, the
/// Android foreground service and the WorkManager worker's private one.
library;

import 'dart:io' show Platform;

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';

/// Reads whether a background process may send group changes now.
// One method by design: a fake is how a caller's test makes the choice.
// ignore: one_member_abstracts
abstract class BackgroundSendsPermission {
  /// True only when the platform said so. Read afresh at every call; never
  /// throws, and everything but a plain yes is a no.
  Future<bool> permitted();
}

/// Returns the platform's [BackgroundSendsPermission].
///
/// A function beside its provider: the service and worker isolates have no
/// `ProviderContainer`.
BackgroundSendsPermission createBackgroundSendsPermission() {
  if (Platform.isAndroid) {
    return const MethodChannelBackgroundSendsPermission.android();
  }
  if (Platform.isIOS) return const MethodChannelBackgroundSendsPermission.ios();
  return const NeverBackgroundSendsPermission();
}

/// [BackgroundSendsPermission] over the platform's channel.
class MethodChannelBackgroundSendsPermission
    implements BackgroundSendsPermission {
  /// The in-tree plugin (`android/background_sends`) the generated registrant
  /// attaches to every engine.
  const MethodChannelBackgroundSendsPermission.android()
    : channel = const MethodChannel('haven.app/background_sends');

  /// The native `HavenBackgroundSessionHandler`.
  const MethodChannelBackgroundSendsPermission.ios()
    : channel = const MethodChannel('haven.app/ios_background_session');

  /// The channel asked.
  @visibleForTesting
  final MethodChannel channel;

  @override
  Future<bool> permitted() async {
    try {
      final answer = await channel.invokeMethod<Object?>(
        'backgroundSendsPermitted',
      );
      return answer == true;
    } on Object catch (e) {
      debugPrint('[BackgroundSends] read failed: ${e.runtimeType}');
      return false;
    }
  }
}

/// [BackgroundSendsPermission] where nothing sends in the background.
class NeverBackgroundSendsPermission implements BackgroundSendsPermission {
  /// Creates a [NeverBackgroundSendsPermission].
  const NeverBackgroundSendsPermission();

  @override
  Future<bool> permitted() async => false;
}
