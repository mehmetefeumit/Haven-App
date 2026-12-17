/// The one secure-storage configuration the identity secret key is read and
/// written under, in every isolate and the E2E harness.
///
/// The options are part of where the key lives: a read under different ones
/// can miss it or, on Android, take a path that deletes it. So every site
/// uses [identitySecureStorage], and `identity_secure_storage_pinned_test.dart`
/// holds both that and each option's value.
library;

// Every option that decides what happens to the key is spelled out, defaults
// included, so none moves with the plugin's defaults. The ones that only name
// where it lives (`accountName`, `preferencesKeyPrefix`, `storageNamespace`)
// are left unset, since setting one can only relocate the data; the pinned
// test holds what they emit.
// ignore_for_file: avoid_redundant_argument_values

import 'package:flutter_secure_storage/flutter_secure_storage.dart';

/// Secure-storage key of the identity secret bytes (base64).
const String identityStorageKey = 'haven.nostr.identity';

/// Secure storage for the identity secret key.
///
/// Android: `resetOnError: false`, because the plugin's default answers any
/// failed read or decrypt by deleting the stored data (one entry, or all of
/// it) and reporting success, which Haven would read as "no identity" and
/// replace with a new key. The ciphers are pinned at the plugin's current
/// defaults, which the stored key is encrypted under: a changed default would
/// run the plugin's algorithm migration, which rewrites every entry under a
/// new wrapping key (it deletes the old one only under a storage namespace,
/// which is never set). `migrateWithBackup` stays off.
///
/// iOS: readable from first unlock until reboot, never synchronised, never
/// restored onto another device. The Secure Enclave stays off: with it on,
/// the plugin looks for a wrapped companion item, finds none and reports no
/// key.
///
/// The data file's name (`FlutterSecureStorage`), the key prefix's default,
/// the wrapped-key file and the Keystore alias are native defaults in 11.x,
/// not Dart options, so `identity_secure_storage_pinned_test.dart` cannot
/// hold them; the launch gates' upgrade legs do.
const FlutterSecureStorage identitySecureStorage = FlutterSecureStorage(
  iOptions: IOSOptions(
    accessibility: KeychainAccessibility.first_unlock_this_device,
    synchronizable: false,
    useSecureEnclave: false,
  ),
  aOptions: AndroidOptions(
    resetOnError: false,
    migrateOnAlgorithmChange: true,
    migrateWithBackup: false,
    enforceBiometrics: false,
    keyCipherAlgorithm:
        KeyCipherAlgorithm.RSA_ECB_OAEPwithSHA_256andMGF1Padding,
    storageCipherAlgorithm: StorageCipherAlgorithm.AES_GCM_NoPadding,
  ),
);
