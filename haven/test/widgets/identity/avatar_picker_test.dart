/// Tests for the own-avatar pick → crop → set flow in `avatar_picker.dart`.
///
/// Publishing is unconditional (public-by-default, owner-directed
/// 2026-07-16) — a tap goes straight to the permission-free system photo
/// picker, then a square-locked crop/rotate editor, and only sets the avatar
/// once the user confirms the crop; there is no consent gate. These tests
/// drive the real pick/crop glue (`pickAndSetOwnAvatar`) end-to-end through a
/// fake [ImagePickerPlatform] and a fake [ImageCropperPlatform], plus a
/// source-level regression guard that fails the build if a runtime photo
/// permission is ever reintroduced.
///
/// A set or a removal succeeds on the device alone, so neither shows a
/// SnackBar: each is confirmed to a screen reader by one polite announcement,
/// and only a local fault shows (generic) copy.
library;

import 'dart:async';
import 'dart:io';
import 'dart:typed_data';

import 'package:flutter/material.dart';
import 'package:flutter/semantics.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:haven/l10n/app_localizations.dart';
import 'package:haven/src/pages/map_shell.dart';
import 'package:haven/src/providers/identity_provider.dart';
import 'package:haven/src/providers/own_profile_provider.dart';
import 'package:haven/src/providers/service_providers.dart';
import 'package:haven/src/rust/api.dart';
import 'package:haven/src/services/identity_service.dart';
import 'package:haven/src/services/nostr_circle_service.dart';
import 'package:haven/src/services/profile_service.dart';
import 'package:haven/src/services/subscription_service.dart';
import 'package:haven/src/services/system_activity_excursions.dart';
import 'package:haven/src/widgets/identity/identity_photo_header.dart';
import 'package:image_cropper_platform_interface/image_cropper_platform_interface.dart';
import 'package:image_picker_platform_interface/image_picker_platform_interface.dart';
import 'package:lucide_icons_flutter/lucide_icons.dart';
import 'package:plugin_platform_interface/plugin_platform_interface.dart';

import '../../helpers/accessibility_announcements.dart';
import '../../helpers/log_capture.dart';
import '../../mocks/mock_profile_service.dart';
import '../../mocks/mock_relay_service.dart';

/// A fake [ImagePickerPlatform] that returns a canned [XFile] (or throws)
/// without touching any platform channel, so the pick glue is testable.
class _FakeImagePicker extends ImagePickerPlatform
    with MockPlatformInterfaceMixin {
  _FakeImagePicker({this.result, this.throwError = false, this.error});

  /// The file the picker hands back (null models a user cancellation).
  final XFile? result;

  /// When true, [getImageFromSource] throws to model a picker failure.
  final bool throwError;

  /// What it throws, when set: lets a log test plant an identifier in it.
  final Exception? error;

  int callCount = 0;
  ImageSource? lastSource;
  bool? lastRequestFullMetadata;

  @override
  Future<XFile?> getImageFromSource({
    required ImageSource source,
    ImagePickerOptions options = const ImagePickerOptions(),
  }) async {
    callCount++;
    lastSource = source;
    lastRequestFullMetadata = options.requestFullMetadata;
    if (throwError) throw error ?? Exception('picker failure');
    return result;
  }
}

/// A fake [ImageCropperPlatform] that returns a canned [CroppedFile] (or
/// throws) without launching the native crop UI.
class _FakeImageCropper extends ImageCropperPlatform
    with MockPlatformInterfaceMixin {
  _FakeImageCropper({
    this.result,
    this.throwError = false,
    this.error,
    this.onCrop,
  });

  /// The cropped file the editor returns (null models a user cancellation).
  final CroppedFile? result;

  /// When true, [cropImage] throws to model an editor failure.
  final bool throwError;

  /// What it throws, when set: lets a log test plant an identifier in it.
  final Exception? error;

  /// Runs while the editor is "on screen": what the platform does to Haven
  /// meanwhile.
  final void Function()? onCrop;

  int callCount = 0;
  CropAspectRatio? lastAspectRatio;
  String? lastSourcePath;

  @override
  Future<CroppedFile?> cropImage({
    required String sourcePath,
    int? maxWidth,
    int? maxHeight,
    CropAspectRatio? aspectRatio,
    ImageCompressFormat compressFormat = ImageCompressFormat.jpg,
    int compressQuality = 90,
    List<PlatformUiSettings>? uiSettings,
  }) async {
    callCount++;
    lastSourcePath = sourcePath;
    lastAspectRatio = aspectRatio;
    onCrop?.call();
    if (throwError) throw error ?? Exception('cropper failure');
    return result;
  }
}

final _fakeIdentity = Identity(
  pubkeyHex:
      'abcd1234abcd1234abcd1234abcd1234abcd1234abcd1234abcd1234abcd1234',
  npub: 'npub1testtest0001',
  createdAt: DateTime(2024),
);

/// A minimal JPEG-ish byte string. The mock services never decode it, so the
/// exact contents only need to round-trip through the temp file unchanged.
final _bytes = Uint8List.fromList([0xFF, 0xD8, 0xFF, 0xE0, 0x01, 0x02, 0x03]);

/// Writes [_bytes] to a fresh temp file and returns it (so the flow's
/// `readAsBytes()` and best-effort delete operate on a real file).
File _writeTempFile(String name) {
  final dir = Directory.systemTemp.createTempSync('haven_avatar_test_');
  final file = File('${dir.path}/$name.jpg')..writeAsBytesSync(_bytes);
  return file;
}

/// [shown] lets a test unmount the header while the surrounding
/// [ProviderScope] (and so the sync controller) stays alive.
Widget _buildHeader(
  MockProfileService profileService, {
  ValueNotifier<bool>? shown,
}) {
  return ProviderScope(
    overrides: [
      identityProvider.overrideWith((_) async => _fakeIdentity),
      displayNameProvider.overrideWith((_) async => 'Alice'),
      profileServiceProvider.overrideWithValue(profileService),
    ],
    child: MaterialApp(
      localizationsDelegates: AppLocalizations.localizationsDelegates,
      supportedLocales: AppLocalizations.supportedLocales,
      home: Scaffold(
        body: shown == null
            ? const IdentityPhotoHeader()
            : ValueListenableBuilder<bool>(
                valueListenable: shown,
                builder: (_, on, _) =>
                    on ? const IdentityPhotoHeader() : const SizedBox(),
              ),
      ),
    ),
  );
}

/// Holds the own profile as a surface outside the header does (a member
/// avatar on the map), so a write is seen only if something invalidates it.
ProviderSubscription<AsyncValue<Profile?>> _holdOwnProfile(
  WidgetTester tester,
) => ProviderScope.containerOf(
  tester.element(find.byType(Scaffold)),
).listen(ownProfileProvider, (_, _) {});

/// The own profile those surfaces show.
Future<Profile?> _ownProfile(WidgetTester tester) => ProviderScope.containerOf(
  tester.element(find.byType(Scaffold)),
).read(ownProfileProvider.future);

/// Pumps [_buildHeader] and settles it, so callers can assert on
/// `profileService.methodCalls`.
Future<void> _pumpHeader(
  WidgetTester tester,
  MockProfileService profileService,
) async {
  await tester.pumpWidget(_buildHeader(profileService));
  await tester.pumpAndSettle();
}

/// Taps "Edit Photo" and drives the pick → crop → read → delete → set flow to
/// completion.
///
/// The flow performs real `dart:io` file reads and deletes, which
/// `pumpAndSettle` alone does NOT await (it only waits on the frame scheduler).
/// [WidgetTester.runAsync] runs the real event loop so the I/O actually
/// finishes before the final pump renders the resulting SnackBar / state.
Future<void> _tapEditPhoto(WidgetTester tester) async {
  await tester.runAsync(() async {
    await tester.tap(find.widgetWithText(TextButton, 'Edit Photo'));
    // The pick → crop → read → delete → set chain interleaves real file I/O
    // with widget rebuilds. Pump real frames while yielding to the real event
    // loop so BOTH the I/O and the rebuilds progress to completion (pumpAndSettle
    // alone never awaits real `dart:io` futures).
    for (var i = 0; i < 15; i++) {
      await tester.pump(const Duration(milliseconds: 20));
      await Future<void>.delayed(const Duration(milliseconds: 10));
    }
  });
  await tester.pump(); // final render of the resulting SnackBar / state
}

/// The circle manager behind the REAL profile service in the handoff group:
/// records the save and whether the session was released under it.
class _RecordingCircleManager implements CircleManagerFfi {
  final List<List<int>> saved = [];
  int syncReads = 0;
  bool disposed = false;

  @override
  Future<ProfilePictureRefFfi> saveMyProfilePictureLocal({
    required List<int> raw,
  }) async {
    saved.add(raw);
    return ProfilePictureRefFfi(
      pubkeyHex: _fakeIdentity.pubkeyHex,
      sha256Hex: 'aa',
    );
  }

  @override
  Future<ProfileMetadataFfi?> getCachedProfile({
    required String pubkeyHex,
  }) async => null;

  @override
  Future<Uint8List?> getProfilePicture({required String pubkeyHex}) async =>
      null;

  /// The publish's first read; failing it ends the pass without a timer.
  @override
  Future<ProfilePendingStateFfi> profilePendingState() async {
    syncReads++;
    throw StateError('no relays in this test');
  }

  @override
  void dispose() => disposed = true;

  @override
  dynamic noSuchMethod(Invocation invocation) =>
      throw UnimplementedError('unexpected: ${invocation.memberName}');
}

class _IdentityOnlyService implements IdentityService {
  @override
  Future<Identity?> getIdentity() async => _fakeIdentity;

  @override
  dynamic noSuchMethod(Invocation invocation) =>
      throw UnimplementedError('unexpected: ${invocation.memberName}');
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  // Both platform instances are process-globals; capture the defaults and
  // restore them after every test so a fake never leaks into another test.
  late final ImagePickerPlatform originalPicker;
  late final ImageCropperPlatform originalCropper;
  setUpAll(() {
    originalPicker = ImagePickerPlatform.instance;
    originalCropper = ImageCropperPlatform.instance;
  });
  tearDown(() {
    ImagePickerPlatform.instance = originalPicker;
    ImageCropperPlatform.instance = originalCropper;
  });

  group('pickAndSetOwnAvatar (pick → square crop → set)', () {
    testWidgets(
      'picked + cropped image flows to setOwnAvatar with a square lock, '
      'announces the success without a SnackBar, and deletes both temp '
      'files',
      (tester) async {
        final pickedFile = _writeTempFile('picked');
        final croppedFile = _writeTempFile('cropped');
        final picker = _FakeImagePicker(result: XFile(pickedFile.path));
        ImagePickerPlatform.instance = picker;
        final cropper = _FakeImageCropper(
          result: CroppedFile(croppedFile.path),
        );
        ImageCropperPlatform.instance = cropper;

        final svc = MockProfileService();
        await _pumpHeader(tester, svc);
        final announcements =
            captureAccessibilityAnnouncementsWithPriority(tester);

        await _tapEditPhoto(tester);

        // The picker was asked for no extra metadata (no iOS photo-library
        // permission), and the editor was opened on the picked file, locked
        // to a 1:1 square.
        expect(picker.lastRequestFullMetadata, isFalse);
        expect(cropper.callCount, 1);
        expect(cropper.lastSourcePath, pickedFile.path);
        expect(cropper.lastAspectRatio?.ratioX, 1);
        expect(cropper.lastAspectRatio?.ratioY, 1);

        // The cropped bytes reached the LOCAL profile-service save.
        final setAvatarCall = svc.methodCalls.firstWhere(
          (c) => c.method == 'setOwnAvatar',
        );
        expect(setAvatarCall.args['raw'], equals(_bytes));
        // The local save also triggers the background publish.
        expect(
          svc.methodCalls.map((c) => c.method),
          contains('syncOwnProfile'),
        );

        // Success is local truth only: no SnackBar, one polite announcement.
        expect(find.byType(SnackBar), findsNothing);
        expect(
          announcements,
          [
            (
              message: AppLocalizations.of(
                tester.element(find.byType(IdentityPhotoHeader)),
              ).avatarPickerPhotoUpdatedAnnouncement,
              assertiveness: Assertiveness.polite,
            ),
          ],
          reason: 'a screen-reader user hears the photo was updated, once, '
              'without interrupting speech',
        );

        // Both temp files are cleaned up after the bytes are read (privacy).
        expect(pickedFile.existsSync(), isFalse);
        expect(croppedFile.existsSync(), isFalse);
      },
    );

    testWidgets('a local set failure shows only the generic error and '
        'announces nothing', (tester) async {
      final pickedFile = _writeTempFile('picked');
      final croppedFile = _writeTempFile('cropped');
      ImagePickerPlatform.instance = _FakeImagePicker(
        result: XFile(pickedFile.path),
      );
      ImageCropperPlatform.instance = _FakeImageCropper(
        result: CroppedFile(croppedFile.path),
      );

      final svc = MockProfileService()..shouldThrowOnSetOwnAvatar = true;
      await _pumpHeader(tester, svc);
      final announcements = captureAccessibilityAnnouncements(tester);

      await _tapEditPhoto(tester);

      expect(find.byType(SnackBar), findsOneWidget);
      expect(
        find.textContaining('Could not update your photo'),
        findsOneWidget,
      );
      expect(announcements, isEmpty);
      expect(svc.syncOwnProfileCalls, 0);
    });

    testWidgets('a set completed after the header unmounted still triggers '
        'one sync', (tester) async {
      final pickedFile = _writeTempFile('picked');
      final croppedFile = _writeTempFile('cropped');
      ImagePickerPlatform.instance = _FakeImagePicker(
        result: XFile(pickedFile.path),
      );
      ImageCropperPlatform.instance = _FakeImageCropper(
        result: CroppedFile(croppedFile.path),
      );
      final gate = Completer<void>();
      final svc = MockProfileService()..setOwnAvatarGate = gate;
      final shown = ValueNotifier<bool>(true);
      addTearDown(shown.dispose);
      await tester.pumpWidget(_buildHeader(svc, shown: shown));
      await tester.pumpAndSettle();
      final held = _holdOwnProfile(tester);
      addTearDown(held.close);

      await _tapEditPhoto(tester);
      expect(
        svc.methodCalls.map((c) => c.method),
        contains('setOwnAvatar'),
        reason: 'anti-vacuity: the local save is held in flight',
      );
      shown.value = false;
      await tester.pump();
      expect(find.byType(IdentityPhotoHeader), findsNothing);

      gate.complete();
      await tester.pump();

      expect(
        svc.syncOwnProfileCalls,
        1,
        reason: 'the local write succeeded, so the publish must not wait '
            'for the next resume',
      );
      expect(
        (await _ownProfile(tester))?.pictureBytes,
        isNotNull,
        reason: 'the new photo shows everywhere, not only once the page is '
            'back',
      );
    });

    testWidgets('cancelling the picker never opens the editor or sets', (
      tester,
    ) async {
      ImagePickerPlatform.instance = _FakeImagePicker(); // null -> cancelled
      // The cropper must never be invoked when the picker is cancelled, so it
      // needs no result (and we avoid leaking an unused temp file).
      final cropper = _FakeImageCropper();
      ImageCropperPlatform.instance = cropper;

      final svc = MockProfileService();
      await _pumpHeader(tester, svc);

      await _tapEditPhoto(tester);

      expect(cropper.callCount, 0);
      expect(
        svc.methodCalls.map((c) => c.method),
        isNot(contains('setOwnAvatar')),
      );
      expect(find.byType(SnackBar), findsNothing);
    });

    testWidgets('cancelling the crop sets nothing and shows no SnackBar', (
      tester,
    ) async {
      final pickedFile = _writeTempFile('picked');
      ImagePickerPlatform.instance = _FakeImagePicker(
        result: XFile(pickedFile.path),
      );
      // Cropper returns null -> user backed out of the editor.
      ImageCropperPlatform.instance = _FakeImageCropper();

      final svc = MockProfileService();
      await _pumpHeader(tester, svc);

      await _tapEditPhoto(tester);

      expect(
        svc.methodCalls.map((c) => c.method),
        isNot(contains('setOwnAvatar')),
      );
      expect(find.byType(SnackBar), findsNothing);
      // The picked temp is still cleaned up even though the user cancelled.
      expect(pickedFile.existsSync(), isFalse);
    });

    testWidgets('a crop failure shows a generic SnackBar and sets nothing', (
      tester,
    ) async {
      final pickedFile = _writeTempFile('picked');
      ImagePickerPlatform.instance = _FakeImagePicker(
        result: XFile(pickedFile.path),
      );
      ImageCropperPlatform.instance = _FakeImageCropper(throwError: true);

      final svc = MockProfileService();
      await _pumpHeader(tester, svc);

      await _tapEditPhoto(tester);

      expect(
        svc.methodCalls.map((c) => c.method),
        isNot(contains('setOwnAvatar')),
      );
      expect(
        find.textContaining('Could not update your photo'),
        findsOneWidget,
      );
      expect(pickedFile.existsSync(), isFalse);
    });

    testWidgets('a picker failure shows a generic SnackBar and never crops', (
      tester,
    ) async {
      ImagePickerPlatform.instance = _FakeImagePicker(throwError: true);
      final cropper = _FakeImageCropper();
      ImageCropperPlatform.instance = cropper;

      final svc = MockProfileService();
      await _pumpHeader(tester, svc);

      await _tapEditPhoto(tester);

      expect(cropper.callCount, 0);
      expect(
        svc.methodCalls.map((c) => c.method),
        isNot(contains('setOwnAvatar')),
      );
      expect(
        find.textContaining('Could not update your photo'),
        findsOneWidget,
      );
    });
  });

  group('removeOwnAvatar (local removal, no SnackBar on success)', () {
    MockProfileService serviceWithPhoto() => MockProfileService(
      ownProfile: Profile(
        pubkeyHex: _fakeIdentity.pubkeyHex,
        pictureBytes: Uint8List.fromList([0xFF, 0xD8, 0xFF, 0xE0]),
        pictureHash: 'mock-hash',
      ),
    );

    Future<void> confirmRemove(WidgetTester tester) async {
      await tester.tap(find.widgetWithText(TextButton, 'Remove'));
      await tester.pumpAndSettle();
      await tester.tap(
        find.descendant(
          of: find.byType(AlertDialog),
          matching: find.widgetWithText(TextButton, 'Remove'),
        ),
      );
      await tester.pumpAndSettle();
    }

    testWidgets(
      'removeOwnAvatar announces Photo removed without a SnackBar and '
      'triggers a sync',
      (tester) async {
        // A save is waiting and its backoff is not due: only the
        // unconditional trigger syncs now, the due-gated retry would not.
        final svc = serviceWithPhoto()
          ..nextPendingState = const ProfilePendingState(
            pending: true,
            retryDue: false,
            nextRetryInSecs: 120,
          );
        await _pumpHeader(tester, svc);
        final announcements =
            captureAccessibilityAnnouncementsWithPriority(tester);

        await confirmRemove(tester);

        expect(
          svc.methodCalls.where((c) => c.method == 'removeOwnAvatar'),
          hasLength(1),
        );
        expect(find.byType(SnackBar), findsNothing);
        expect(
          announcements,
          [
            (
              message: AppLocalizations.of(
                tester.element(find.byType(IdentityPhotoHeader)),
              ).avatarPickerPhotoRemoved,
              assertiveness: Assertiveness.polite,
            ),
          ],
          reason: 'a screen-reader user hears the photo was removed, once, '
              'without interrupting speech',
        );
        expect(
          svc.syncOwnProfileCalls,
          1,
          reason: 'a fresh edit resets the ladder, so the removal syncs at '
              'once and exactly once',
        );
      },
    );

    testWidgets(
      'a removal completed after the header unmounted still triggers one '
      'sync',
      (tester) async {
        final gate = Completer<void>();
        final svc = serviceWithPhoto()..removeOwnAvatarGate = gate;
        final shown = ValueNotifier<bool>(true);
        addTearDown(shown.dispose);
        await tester.pumpWidget(_buildHeader(svc, shown: shown));
        await tester.pumpAndSettle();
        final held = _holdOwnProfile(tester);
        addTearDown(held.close);

        await confirmRemove(tester);
        expect(
          svc.methodCalls.where((c) => c.method == 'removeOwnAvatar'),
          hasLength(1),
          reason: 'anti-vacuity: the local removal is held in flight',
        );
        shown.value = false;
        await tester.pump();
        expect(find.byType(IdentityPhotoHeader), findsNothing);

        gate.complete();
        await tester.pump();

        expect(svc.syncOwnProfileCalls, 1);
        expect(
          (await _ownProfile(tester))?.pictureBytes,
          isNull,
          reason: 'the removed photo is gone everywhere, not only once the '
              'page is back',
        );
      },
    );

    testWidgets(
      'removeOwnAvatar failing locally shows only the generic remove error',
      (tester) async {
        final svc = serviceWithPhoto()..shouldThrowOnRemoveOwnAvatar = true;
        await _pumpHeader(tester, svc);
        final announcements = captureAccessibilityAnnouncements(tester);

        await tester.tap(find.widgetWithText(TextButton, 'Remove'));
        await tester.pumpAndSettle();
        await tester.tap(
          find.descendant(
            of: find.byType(AlertDialog),
            matching: find.widgetWithText(TextButton, 'Remove'),
          ),
        );
        await tester.pump();
        await tester.pump(const Duration(milliseconds: 200));

        final l10n = AppLocalizations.of(
          tester.element(find.byType(IdentityPhotoHeader)),
        );
        expect(find.byType(SnackBar), findsOneWidget);
        expect(find.text(l10n.avatarPickerRemoveError), findsOneWidget);
        expect(
          find.textContaining('generic'),
          findsNothing,
          reason: 'the raw service error never reaches the UI (Rule 8)',
        );
        expect(
          announcements,
          isEmpty,
          reason: 'a failed removal must not announce "Photo removed"',
        );
        expect(svc.syncOwnProfileCalls, 0);
      },
    );
  });

  group('avatar_picker source regression guard', () {
    String readSource() => File(
      'lib/src/widgets/identity/avatar_picker.dart',
    ).readAsStringSync();

    test('does not reintroduce a runtime photo permission gate', () {
      final source = readSource();
      expect(
        source.contains('permission_handler'),
        isFalse,
        reason: 'The system photo picker is permission-free; reintroducing '
            'permission_handler re-creates the Android settings dead-end.',
      );
      expect(source.contains('Permission.photos'), isFalse);
      expect(source.contains('openAppSettings'), isFalse);
    });

    test('still asks the picker for no extra metadata (no iOS photo-library '
        'permission)', () {
      expect(readSource().contains('requestFullMetadata: false'), isTrue);
    });

    test('still routes the picked photo through a square-locked crop editor',
        () {
      final source = readSource();
      expect(source.contains('ImageCropper()'), isTrue);
      expect(
        source.contains('CropAspectRatio(ratioX: 1, ratioY: 1)'),
        isTrue,
        reason: 'Avatars are stored square; the editor must lock 1:1.',
      );
    });

    test(
      'does not reintroduce a public-profile publish-consent gate before '
      'the picker',
      () {
        // Publishing is unconditional (public-by-default, owner-directed
        // 2026-07-16) — a tap must go straight to the picker with no consent
        // check in front of it.
        expect(readSource().contains('ensureConsent('), isFalse);
      },
    );
  });

  group('pickAndSetOwnAvatar (no consent gate)', () {
    testWidgets(
      'tapping Edit Photo goes straight to the picker with no dialog',
      (tester) async {
        // A cancelled picker (null result) — the point of this test is that
        // NO dialog appears in front of it, not the pick outcome itself.
        ImagePickerPlatform.instance = _FakeImagePicker();
        final cropper = _FakeImageCropper();
        ImageCropperPlatform.instance = cropper;

        final svc = MockProfileService();
        await _pumpHeader(tester, svc);

        await _tapEditPhoto(tester);

        expect(
          find.byType(AlertDialog),
          findsNothing,
          reason:
              'Publishing is unconditional — there is no consent dialog to '
              'show before opening the picker.',
        );
        expect(cropper.callCount, 0);
        expect(
          svc.methodCalls.map((c) => c.method),
          isNot(contains('setOwnAvatar')),
        );
      },
    );

    testWidgets(
      'tapping the change-photo badge also goes straight to the picker',
      (tester) async {
        ImagePickerPlatform.instance = _FakeImagePicker();
        ImageCropperPlatform.instance = _FakeImageCropper();

        final jpegHeader = Uint8List.fromList([0xFF, 0xD8, 0xFF, 0xE0]);
        final svc = MockProfileService(
          ownProfile: Profile(
            pubkeyHex: _fakeIdentity.pubkeyHex,
            pictureBytes: jpegHeader,
            pictureHash: 'mock-hash',
          ),
        );
        await _pumpHeader(tester, svc);

        await tester.runAsync(() async {
          await tester.tap(find.byIcon(LucideIcons.camera));
          for (var i = 0; i < 15; i++) {
            await tester.pump(const Duration(milliseconds: 20));
            await Future<void>.delayed(const Duration(milliseconds: 10));
          }
        });
        await tester.pump();

        expect(find.byType(AlertDialog), findsNothing);
      },
    );
  });

  group('each failure stage leaves one identifier-free debug line', () {
    // Rule 15: the type only. Identifiers are planted where a careless line
    // would pick them up — the thrown error's own text, and the file path.
    const npub =
        'npub1qqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqp9k8z0';

    Future<LogCapture> runFlow(
      WidgetTester tester, {
      required MockProfileService svc,
    }) async {
      await _pumpHeader(tester, svc);
      // Restored inside the body: testWidgets checks that debugPrint is back
      // before addTearDown callbacks run.
      final log = LogCapture();
      try {
        await _tapEditPhoto(tester);
      } finally {
        log.restore();
      }
      return log;
    }

    testWidgets('the picker', (tester) async {
      final secret = Directory.systemTemp.path;
      ImagePickerPlatform.instance = _FakeImagePicker(
        throwError: true,
        error: Exception('$npub $secret'),
      );
      final log = await runFlow(tester, svc: MockProfileService());
      log
        ..assertContains('[Avatar] pick failed: _Exception')
        ..assertNoNeedles([npub, secret]);
    });

    testWidgets('the crop editor', (tester) async {
      final picked = _writeTempFile('picked');
      ImagePickerPlatform.instance = _FakeImagePicker(
        result: XFile(picked.path),
      );
      ImageCropperPlatform.instance = _FakeImageCropper(
        throwError: true,
        error: Exception('$npub ${picked.path}'),
      );
      final log = await runFlow(tester, svc: MockProfileService());
      log
        ..assertContains('[Avatar] crop failed: _Exception')
        ..assertNoNeedles([npub, picked.path]);
    });

    testWidgets('reading the cropped file', (tester) async {
      final picked = _writeTempFile('picked');
      // A path that does not exist: the read throws a FileSystemException
      // whose own text carries it.
      final missing = '${picked.parent.path}/$npub.jpg';
      ImagePickerPlatform.instance = _FakeImagePicker(
        result: XFile(picked.path),
      );
      ImageCropperPlatform.instance = _FakeImageCropper(
        result: CroppedFile(missing),
      );
      final log = await runFlow(tester, svc: MockProfileService());
      log
        ..assertContains('[Avatar] read failed: PathNotFoundException')
        ..assertNoNeedles([npub, missing, picked.path]);
    });

    testWidgets('the save', (tester) async {
      final picked = _writeTempFile('picked');
      final cropped = _writeTempFile('cropped');
      ImagePickerPlatform.instance = _FakeImagePicker(
        result: XFile(picked.path),
      );
      ImageCropperPlatform.instance = _FakeImageCropper(
        result: CroppedFile(cropped.path),
      );
      final svc = MockProfileService()
        ..setOwnAvatarError = StateError('$npub ${cropped.path}');
      final log = await runFlow(tester, svc: svc);
      log
        ..assertContains('[Avatar] save failed: StateError')
        ..assertNoNeedles([npub, cropped.path, picked.path]);
    });
  });

  group(
    'a crop that returns while the Android session is being handed off',
    () {
      // Background sharing on: the crop editor pauses Haven, the pause starts
      // handing the MLS session to the foreground service, and the result
      // arrives before the window has focus, so Dart reads `inactive`. The
      // pause is run here exactly as `_onPaused` wires it (MapShell cannot be
      // pumped; the wiring itself is source-pinned in
      // `map_shell_detached_release_test.dart`).
      testWidgets('the chosen photo is saved and published while the app is '
          'still inactive, without the user picking again, and nothing is '
          'handed over', (tester) async {
        final picked = _writeTempFile('picked');
        final cropped = _writeTempFile('cropped');
        final manager = _RecordingCircleManager();
        final circle = NostrCircleService.withInjectedManager(
          relayService: MockRelayService(),
          injectedManager: manager,
        );
        final binding = tester.binding;
        addTearDown(
          () =>
              binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed),
        );
        late SystemActivityExcursions excursions;
        var turn = 0;

        ImagePickerPlatform.instance = _FakeImagePicker(
          result: XFile(picked.path),
        );
        ImageCropperPlatform.instance = _FakeImageCropper(
          result: CroppedFile(cropped.path),
          onCrop: () {
            binding.handleAppLifecycleStateChanged(AppLifecycleState.paused);
            final pausedTurn = ++turn;
            unawaited(
              MapShell.handOffMlsSession(
                untilReleased: () => MapShell.untilHandoffReleased(circle),
                prompt: () {},
                engineStop: Future.value(LiveSyncStopOutcome.stopped),
                ownershipWrites: const [],
                releaseSession: () {
                  circle.releaseForHandoff();
                  return true;
                },
                announce: ({required handedOff}) {},
                superseded: () => turn != pausedTurn,
                grace: excursions.graceForPause(),
                untilSaved: () => excursions.saved,
              ),
            );
            // onActivityResult runs before the window regains focus.
            binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
          },
        );

        await tester.pumpWidget(
          ProviderScope(
            overrides: [
              identityProvider.overrideWith((_) async => _fakeIdentity),
              displayNameProvider.overrideWith((_) async => 'Alice'),
              identityServiceProvider.overrideWithValue(_IdentityOnlyService()),
              circleServiceProvider.overrideWithValue(circle),
            ],
            child: const MaterialApp(
              localizationsDelegates: AppLocalizations.localizationsDelegates,
              supportedLocales: AppLocalizations.supportedLocales,
              home: Scaffold(body: IdentityPhotoHeader()),
            ),
          ),
        );
        await tester.pumpAndSettle();
        excursions = ProviderScope.containerOf(
          tester.element(find.byType(IdentityPhotoHeader)),
        ).read(systemActivityExcursionsProvider);
        final announcements = captureAccessibilityAnnouncementsWithPriority(
          tester,
        );

        await _tapEditPhoto(tester);

        expect(
          binding.lifecycleState,
          AppLifecycleState.inactive,
          reason: 'anti-vacuity: all of this happened before the resume',
        );
        expect(manager.saved, [_bytes], reason: 'the photo was saved');
        expect(manager.syncReads, greaterThan(0), reason: 'and published');
        expect(manager.disposed, isFalse, reason: 'on the session it opened');
        expect(find.byType(SnackBar), findsNothing);
        expect(announcements.map((a) => a.message), [
          AppLocalizations.of(
            tester.element(find.byType(IdentityPhotoHeader)),
          ).avatarPickerPhotoUpdatedAnnouncement,
        ]);

        await tester.runAsync(() async {
          binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
          turn++;
          excursions.endGrace(HandoffGraceEnd.resumed);
          await pumpEventQueue();
        });
        expect(
          manager.disposed,
          isFalse,
          reason:
              'the user came back inside the grace: nothing was handed '
              'over, so no service takeover and no stop/restart',
        );
      });
    },
  );
}
