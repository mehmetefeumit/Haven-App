/// Tests for tile-provider configuration constants.
///
/// Verifies the values and invariants documented in
/// `lib/src/constants/tiles.dart`.  These tests deliberately do NOT import
/// flutter_map or any tile-loading logic; they are pure Dart assertions on
/// the constant values themselves so they run in the lightweight unit-test
/// environment with no platform channels.
library;

import 'package:flutter_test/flutter_test.dart';
import 'package:haven/src/constants/app_version.dart';
import 'package:haven/src/constants/tiles.dart';

void main() {
  group('defaultTileProvider', () {
    test('id is stadia_alidade_smooth', () {
      expect(defaultTileProvider.id, 'stadia_alidade_smooth');
    });

    test('urlTemplate contains tiles.stadiamaps.com', () {
      expect(
        defaultTileProvider.urlTemplate,
        contains('tiles.stadiamaps.com'),
      );
    });

    test('urlTemplate contains {r} retina-pixel token', () {
      expect(defaultTileProvider.urlTemplate, contains('{r}'));
    });

    test('urlTemplate contains ?api_key={api_key} query token', () {
      expect(
        defaultTileProvider.urlTemplate,
        contains('?api_key={api_key}'),
      );
    });

    // SECURITY / OSM compliance #17: The raw OSM endpoint must never be
    // the release default (OSMF tile-usage policy + CI guard).
    test(
      'SECURITY: urlTemplate does NOT point at tile.openstreetmap.org',
      () {
        expect(
          defaultTileProvider.urlTemplate,
          isNot(contains('tile.openstreetmap.org')),
        );
      },
    );

    group('attribution', () {
      test('has exactly 3 entries', () {
        expect(defaultTileProvider.attribution, hasLength(3));
      });

      test('first entry is Stadia Maps', () {
        expect(defaultTileProvider.attribution[0].text, 'Stadia Maps');
      });

      test('second entry is OpenMapTiles', () {
        expect(defaultTileProvider.attribution[1].text, 'OpenMapTiles');
      });

      test('third entry is OpenStreetMap', () {
        expect(defaultTileProvider.attribution[2].text, 'OpenStreetMap');
      });

      test(
        'OpenStreetMap entry url equals kOsmCopyrightUrl',
        () {
          final osmEntry = defaultTileProvider.attribution
              .firstWhere((a) => a.text == 'OpenStreetMap');
          expect(osmEntry.url, kOsmCopyrightUrl);
        },
      );
    });

    test(
      'apiKeyConfigured is false when only the placeholder is set',
      () {
        // In the test environment no STADIA_API_KEY dart-define is supplied,
        // so stadiaApiKey == stadiaApiKeyPlaceholder.
        expect(defaultTileProvider.apiKeyConfigured, isFalse);
      },
    );
  });

  group('osmRawDevFallback', () {
    test('id is osm_raw_dev', () {
      expect(osmRawDevFallback.id, 'osm_raw_dev');
    });

    test('maxNativeZoom is 19', () {
      expect(osmRawDevFallback.maxNativeZoom, 19);
    });

    test('urlTemplate contains tile.openstreetmap.org', () {
      expect(
        osmRawDevFallback.urlTemplate,
        contains('tile.openstreetmap.org'),
      );
    });

    test('userAgentHeader is not null', () {
      expect(osmRawDevFallback.userAgentHeader, isNotNull);
    });

    test('userAgentHeader names the build version', () {
      expect(
        osmRawDevFallback.userAgentHeader,
        startsWith('Haven/$havenVersion ('),
      );
    });

    test('requiresApiKey is false', () {
      expect(osmRawDevFallback.requiresApiKey, isFalse);
    });

    test(
      'apiKeyConfigured is true (no key required → always configured)',
      () {
        expect(osmRawDevFallback.apiKeyConfigured, isTrue);
      },
    );
  });

  group('additional Stadia style configs', () {
    test('stadiaAlidadeSmoothDark has the dark slug and id', () {
      expect(stadiaAlidadeSmoothDark.id, kStyleIdAlidadeSmoothDark);
      expect(
        stadiaAlidadeSmoothDark.urlTemplate,
        contains('/tiles/alidade_smooth_dark/'),
      );
    });

    test('stadiaOsmBright has the osm_bright slug and id', () {
      expect(stadiaOsmBright.id, kStyleIdOsmBright);
      expect(stadiaOsmBright.urlTemplate, contains('/tiles/osm_bright/'));
    });

    test('stadiaOutdoors has the outdoors slug and id', () {
      expect(stadiaOutdoors.id, kStyleIdOutdoors);
      expect(stadiaOutdoors.urlTemplate, contains('/tiles/outdoors/'));
    });

    // Shared invariants every new config must hold (PNG + retina + key auth +
    // base attribution), so a wrong extension or missing token cannot ship.
    for (final config in const [
      stadiaAlidadeSmoothDark,
      stadiaOsmBright,
      stadiaOutdoors,
    ]) {
      group('${config.id} invariants', () {
        test('targets tiles.stadiamaps.com', () {
          expect(config.urlTemplate, contains('tiles.stadiamaps.com'));
        });

        test('is PNG with the {r} retina token', () {
          expect(config.urlTemplate, contains('{r}.png'));
        });

        test('carries the ?api_key={api_key} query token', () {
          expect(config.urlTemplate, contains('?api_key={api_key}'));
        });

        test('requires an API key', () {
          expect(config.requiresApiKey, isTrue);
        });

        test('maxNativeZoom is 20', () {
          expect(config.maxNativeZoom, 20);
        });

        test('shares the 3-entry base attribution', () {
          expect(config.attribution, hasLength(3));
          expect(config.attribution[0].text, 'Stadia Maps');
          expect(config.attribution[1].text, 'OpenMapTiles');
          expect(config.attribution[2].text, 'OpenStreetMap');
        });

        test('does NOT point at tile.openstreetmap.org', () {
          expect(
            config.urlTemplate,
            isNot(contains('tile.openstreetmap.org')),
          );
        });
      });
    }
  });

  group('kTileStyleCatalog', () {
    test('contains the four shipped styles in order', () {
      expect(
        kTileStyleCatalog.map((c) => c.id).toList(),
        const [
          kStyleIdAlidadeSmooth,
          kStyleIdAlidadeSmoothDark,
          kStyleIdOsmBright,
          kStyleIdOutdoors,
        ],
      );
    });

    test('every id is unique and non-empty', () {
      final ids = kTileStyleCatalog.map((c) => c.id).toList();
      expect(ids.toSet(), hasLength(ids.length));
      expect(ids.every((id) => id.isNotEmpty), isTrue);
    });

    test('every style targets Stadia and requires a key', () {
      for (final config in kTileStyleCatalog) {
        expect(config.urlTemplate, contains('tiles.stadiamaps.com'));
        expect(config.requiresApiKey, isTrue);
      }
    });

    test('no style uses the raw OSM endpoint', () {
      for (final config in kTileStyleCatalog) {
        expect(
          config.urlTemplate,
          isNot(contains('tile.openstreetmap.org')),
        );
      }
    });

    test('the first entry is the release default provider', () {
      expect(kTileStyleCatalog.first, same(defaultTileProvider));
    });
  });
}
