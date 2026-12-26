/// Tests for `removeLegacyTileCache` (main.dart) — the pre-`runApp` step that
/// deletes flutter_map's old plaintext tile cache.
///
/// `main()` awaits it before `runApp`, so a step that does not complete leaves
/// the user on the splash screen; every case below awaits it.
library;

import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:haven/main.dart';
import 'package:shared_preferences/shared_preferences.dart';

const _migratedKey = 'tile_cache_migrated_v1';

/// A directory that is there and cannot be deleted. Permission bits would not
/// do: CI containers run as root, which ignores them.
class _UndeletableDirectory extends Fake implements Directory {
  @override
  bool existsSync() => true;

  @override
  Future<FileSystemEntity> delete({bool recursive = false}) async =>
      throw const FileSystemException('delete refused');
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  late Directory root;
  late Directory legacyCache;
  late SharedPreferences prefs;

  Future<void> plantTiles() async {
    await legacyCache.create();
    await File('${legacyCache.path}/sizeMonitor.bin').writeAsBytes([0]);
    await File('${legacyCache.path}/tile').writeAsBytes([1, 2, 3]);
  }

  setUp(() async {
    SharedPreferences.setMockInitialValues(<String, Object>{});
    prefs = await SharedPreferences.getInstance();
    root = await Directory.systemTemp.createTemp('legacy_tile_cache_');
    legacyCache = Directory('${root.path}/fm_cache');
  });

  tearDown(() => root.delete(recursive: true));

  test('planted tiles are deleted and the flag is set', () async {
    await plantTiles();
    final other = await File('${root.path}/other').create();

    await removeLegacyTileCache(prefs, cacheRoot: () async => root);

    expect(legacyCache.existsSync(), isFalse);
    expect(other.existsSync(), isTrue);
    expect(prefs.getBool(_migratedKey), isTrue);
  });

  test('no old cache: the flag is set and nothing is created', () async {
    await removeLegacyTileCache(prefs, cacheRoot: () async => root);

    expect(root.listSync(), isEmpty);
    expect(prefs.getBool(_migratedKey), isTrue);
  });

  test('completes when nothing can be created under the cache root', () async {
    final file = await File('${root.path}/not_a_directory').create();
    await expectLater(
      Directory('${file.path}/fm_cache').create(recursive: true),
      throwsA(isA<FileSystemException>()),
    );

    await removeLegacyTileCache(
      prefs,
      cacheRoot: () async => Directory(file.path),
    );

    expect(file.existsSync(), isTrue);
  });

  test(
    'completes with the flag unset when the cache root is unknown',
    () async {
      await removeLegacyTileCache(
        prefs,
        cacheRoot: () async => throw const FileSystemException('no cache root'),
      );

      expect(prefs.getBool(_migratedKey), isNull);
    },
  );

  test('a failed delete leaves the flag unset, and the next run deletes the '
      'tiles', () async {
    await plantTiles();

    await IOOverrides.runZoned(
      () => removeLegacyTileCache(prefs, cacheRoot: () async => root),
      createDirectory: (_) => _UndeletableDirectory(),
    );

    expect(prefs.getBool(_migratedKey), isNull);

    await removeLegacyTileCache(prefs, cacheRoot: () async => root);

    expect(legacyCache.existsSync(), isFalse);
    expect(prefs.getBool(_migratedKey), isTrue);
  });

  test('flag already set: nothing is touched', () async {
    await prefs.setBool(_migratedKey, true);
    await plantTiles();

    await removeLegacyTileCache(prefs, cacheRoot: () async => root);

    expect(legacyCache.listSync(), hasLength(2));
  });
}
