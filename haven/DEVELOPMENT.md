# Development Setup

## Dependencies

| Dependency | Purpose | Installation |
|------------|---------|--------------|
| [Flutter SDK](https://docs.flutter.dev/get-started/install/linux/android), the version in `scripts/ci/flutter_pin.env` | App framework | See Flutter docs. Every CI job but coverage (which measures with its own pin, `scripts/ci/coverage_toolchain.env`) installs exactly that SDK, and `scripts/build_release.sh` refuses any other (`scripts/ci/check_flutter_pinned.sh --verify`) |
| [Android SDK](https://developer.android.com/studio) | Android build tools | Via Android Studio or command-line tools. The Maven modules the release APK packages are locked in `haven/android/app/gradle.lockfile` (STRICT), and the dependency audit judges each against GitHub's maven advisories (`scripts/ci/check_maven_advisories.py`) |
| [Android NDK](https://developer.android.com/ndk) | Native development (for Rust FFI) | Installed automatically by Flutter |
| [Rust](https://rustup.rs) ≥ 1.97.1 | `haven-core` and the FFI crate | `rustup toolchain install 1.97.1` — MDK v0.10.4's SQLCipher build (`libsqlite3-sys` from `rusqlite@5ae7fdf`) uses `cfg_select!`, which older compilers reject |
| [Xcode](https://developer.apple.com/xcode/) 27 or newer (iOS only) | iOS builds, simulator and `RunnerTests` | Requires macOS Tahoe 26.6 or newer. The app targets iOS 15.0 and adopts UIScene; App Store Connect refuses an upload built below the iOS 27 SDK from April 2027, and CI builds every iOS job with the newest stable Xcode on GitHub's `xcode-27` image (`scripts/ci/check_ios_app_sdk.sh` checks the built bundle). Swift packages come from `ios/Runner.xcworkspace/xcshareddata/swiftpm/Package.resolved` and, for flutter_tools' prefetch, `ios/Runner.xcodeproj/project.xcworkspace/xcshareddata/swiftpm/Package.resolved`, which must hold the same pins and which the dependency audit judges against GitHub's Swift advisories and against the newest release `image_cropper`'s requirement allows (`scripts/ci/check_swift_packages.py`): an `image_cropper` bump, or a newer TOCropViewController release, needs the pin moved by hand in both files, version and revision |

### Flutter Installation

Download and extract the Flutter SDK:

```bash
# Download from https://docs.flutter.dev/get-started/install/linux/android
# Extract to your preferred location, e.g., ~/flutter

# Add to PATH in ~/.bashrc or ~/.zshrc
export PATH="$HOME/flutter/bin:$PATH"

# Verify installation
flutter doctor
```

### Android SDK Installation

Option 1: Install [Android Studio](https://developer.android.com/studio) (includes SDK)

Option 2: Command-line tools only:

```bash
# Download from https://developer.android.com/studio#command-line-tools-only
mkdir -p ~/Android/Sdk/cmdline-tools
unzip commandlinetools-linux-*.zip -d ~/Android/Sdk/cmdline-tools
mv ~/Android/Sdk/cmdline-tools/cmdline-tools ~/Android/Sdk/cmdline-tools/latest

# Add to PATH
export ANDROID_HOME="$HOME/Android/Sdk"
export PATH="$ANDROID_HOME/cmdline-tools/latest/bin:$ANDROID_HOME/platform-tools:$ANDROID_HOME/emulator:$PATH"

# Accept licenses
sdkmanager --licenses

# Install required components
sdkmanager "platform-tools" "platforms;android-34" "build-tools;35.0.0" "emulator"
```

## Android Emulator Setup

### Create an Android Virtual Device

```bash
# Install a system image
sdkmanager "system-images;android-34;google_apis;x86_64"

# Create AVD
avdmanager create avd \
  --name haven_test \
  --package "system-images;android-34;google_apis;x86_64" \
  --device "pixel_6"
```

### Start the Emulator

```bash
emulator -avd haven_test
```

For headless/CI environments:

```bash
emulator -avd haven_test -no-window -no-audio
```

## Running the App

### Development (with hot reload)

```bash
cd haven

# Check connected devices
flutter devices

# Run on emulator or connected device
flutter run
```

### Build APK

Debug builds need no map key — the map renders error tiles (this is expected):

```bash
flutter build apk --debug
```

**Release builds MUST go through `scripts/build_release.sh`.** A bare
`flutter build --release` is intentionally gated to fail (Android Gradle + iOS
Xcode), because the wrapper does three things a plain build cannot:

- injects the Stadia Maps API key from the gitignored
  `haven/dart_defines/secrets.json` (via `--dart-define-from-file`, kept off your
  shell history and argv),
- forces `--obfuscate --split-debug-info=build/symbols`,
- runs the no-committed-secrets guard first, and exports
  `HAVEN_RELEASE_WRAPPER=1` so the native release gate passes.

```bash
# One-time: create your local key file from the committed template
# (gitignored — NEVER commit the real key), then paste your Stadia key into it.
cp haven/dart_defines/secrets.example.json haven/dart_defines/secrets.json

# Release builds (run from the repo root):
scripts/build_release.sh apk         # -> build/app/outputs/flutter-apk/app-{arm64-v8a,armeabi-v7a,x86_64}-release.apk (per-ABI splits)
scripts/build_release.sh appbundle   # -> build/app/outputs/bundle/release/app-release.aab
scripts/build_release.sh ios         # iOS release (no codesign)
scripts/build_release.sh ipa         # iOS signed App Store IPA for TestFlight (see below)
scripts/build_release.sh version     # print the version arguments a build would use; builds nothing
```

The version the app shows (About page, licence page) is compiled in by the
wrapper as `--dart-define=HAVEN_VERSION`: the release tag's version in full
(`BUILD_NAME`, see "Cutting a release"), or `pubspec.yaml`'s `version:` without
its `+build` part when no tag is given. A build that bypasses the wrapper
(`flutter run`, `flutter test`) shows `dev`.

Why a wrapper and not a plain `flutter build`? `--dart-define`/`--obfuscate` are
consumed by the `flutter` CLI *before* Gradle/Xcode run, and Flutter exposes no
project-level default for them, so they cannot be auto-forced onto a bare build
(the leak-guard, however, *is* wired to run automatically on every release
build). Keep `build/symbols/` to de-obfuscate crash reports — it is gitignored;
archive it out-of-band, never commit it. To preview real Stadia tiles in a debug
run: `flutter run --dart-define-from-file=dart_defines/secrets.json` (from `haven/`).

> The bundled key is still extractable from any release binary — no client app
> can prevent this, and Stadia offers no app-locking. The real safeguard is
> operational and console-side — a Stadia dashboard usage cap with overage OFF,
> the 80%-credit alert email, and key rotation — so it lives in the Stadia
> account, not in this repository. (This note used to cite
> `docs/MAP_AND_PRIVACY_BACKLOG.md`, which does not exist in this tree.)

Output: `build/app/outputs/flutter-apk/app-debug.apk` (debug) /
`app-{arm64-v8a,armeabi-v7a,x86_64}-release.apk` (release, per-ABI splits — see
"Cutting a release" below).

### Android dependency lock

`android/app/gradle.lockfile` names every Maven module the release APK packages,
each Flutter plugin's included (the Flutter engine's own `io.flutter` artifacts
excepted: `scripts/ci/flutter_pin.env` holds those). A release build fails on a
module the lock does not list, on one it lists that the build no longer
reaches, and on a version `android/app/build.gradle.kts` itself declares above
the lock; but a plugin's or a transitive dependency's bump above its locked
version is pinned back down to it, and nothing fails. What catches that is CI,
which re-writes the lock from nothing and fails when it differs from the
committed one (`scripts/ci/gradle_lock.sh` has the why).

Re-write it whenever a dependency changes: an `implementation(...)` in
`android/app/build.gradle.kts`, a plugin bump in `pubspec.lock`, an AGP or Gradle
bump, or a new Flutter pin. From the repo root, with the pinned Flutter on `PATH`
and Java 21 (about 2 minutes on a warm Gradle cache):

```bash
scripts/ci/gradle_lock.sh write               # re-write it in place
scripts/ci/gradle_lock.sh check /tmp/lock     # what CI runs; a fresh lock that differs lands in /tmp/lock
```

Review the diff like any dependency change: every version in it ships. Never use
the command in the lockfile's own header (`./gradlew :app:dependencies
--write-locks`): that report resolves leniently and can write a lock without a
module it failed to fetch. Both commands also fail when the locking settings
Gradle applies are not the ones `build.gradle.kts`'s `dependencyLocking` block
declares (STRICT, only `io.flutter:*` ignored): set them there and nowhere else,
a plugin's build file included.

With no local Android toolchain, push the change: the `gradle-deps` job's lock
check fails and uploads the lock the tree resolves to as the artifact
`gradle-lockfile`, and its error names the command,
`gh run download <run id> -n gradle-lockfile -D haven/android/app`. A Dependabot
pull request needs neither: `dependabot-lockfile-sync.yml` commits the re-written
lock to it.

### Map-style previews

Settings → Map style shows each style over two fixed scenes, City (Amsterdam's
canal ring, zoom 17) and Nature (Lake Louise, zoom 16), from WebP images
bundled in `haven/assets/map_style_previews/`, so opening the page makes no
network request and costs no tile credits. `scripts/generate_map_style_previews.sh`
renders them from Stadia's cacheable Static Maps endpoint; the committed set was
generated on 2026-11-19.

- **One image per catalog config per scene**, named
  `<TileProviderConfig.id>_<scene>.webp` (`<scene>` is a `MapStylePreviewScene`
  value). The page derives the name from the config, so there is no mapping to
  maintain. A config the page offers no row for still needs its pair: Minimal
  shows `stadia_alidade_smooth_dark` in a dark theme, and a persisted selection
  may pin any catalog config.
- **960×360 px** (480×180 map pixels @2x; 180 dp is the preview box height, so
  labels appear at their native size), lossy WebP. The script checks the size.
- **No credit in the image.** The script requests `manual_attribution=true`,
  which drops Stadia's burned-in credit (the page's `BoxFit.cover` crop cut it
  mid-word on phones). Stadia's terms still require the credit, so the page's
  `StaticMapAttribution` (the config's `attribution` list and the ODbL link) is
  the **only** attribution: never remove or hide it while previews are shown.

#### Licensing — re-check before every run

Last reviewed 2026-11-19, against Stadia's Terms of Service effective
2026-11-09:

- **Raw map tiles may never be bundled or bulk-downloaded.** The terms allow
  only device-local caching within the HTTP cache headers (at most 7 days) and
  a per-device offline cache of at most 100 MB. Never build previews from tile
  URLs.
- **Images from the cacheable static maps endpoint may be stored and
  redistributed while Haven holds an active paid Stadia subscription** (ToS
  addendum; Stadia's FAQ words it as a paid plan at generation time — the ToS
  governs). Images from the standard static maps endpoint may not be stored.
- So: regenerate only with `https://tiles.stadiamaps.com/static_cacheable`, on a
  paid plan. If the paid subscription ends, the next release must ship without
  the bundled images — and so without these previews, which the page and
  `map_style_preview_assets_test.dart` require.
- Every request is billed. The script always renders the whole set: one request
  per style per scene (8 today).

Before each run, re-read the [terms](https://stadiamaps.com/terms-of-service/)
and update the review date above.

#### Tools and key

`curl` plus libwebp's `cwebp` and `webpinfo`:

- Fedora: `sudo dnf install libwebp-tools`
- Debian/Ubuntu: `sudo apt install webp`
- macOS: `brew install webp`

Key: `haven/dart_defines/secrets.json` (see "Build APK"), else
`$STADIA_API_KEY`. The script never prints the key or a URL that carries it.

#### Checklist: regenerate the previews

1. Re-check the licensing above.
2. From the repo root:

   ```bash
   STATIC_MAPS_ENDPOINT=https://tiles.stadiamaps.com/static_cacheable scripts/generate_map_style_previews.sh
   ```

   The endpoint has no default and must be a `https://tiles.stadiamaps.com/`
   URL. The committed set is replaced only once every image has rendered at the
   expected size; an image over 150 KB is reported, not refused.
3. Compare one image per scene with the live map at the same centre and zoom
   (`SCENES` in the script): City should show legible street names and POIs,
   Nature the trails. Check that no image carries Stadia's credit line in its
   bottom-right corner. If one does, `manual_attribution=true` was ignored:
   find out why in Stadia's static maps docs before committing.
4. `cd haven && flutter test test/pages/settings/`.
   `map_style_preview_assets_test.dart` fails if a preview the page can show is
   missing or mis-sized, if the directory holds a file the page cannot show, or
   if the script's `STYLES`, `SCENES` or height drift from the app.
5. Commit the changed `.webp` files.

To move a scene, edit its line in `SCENES` (keep its rationale comment true) and
regenerate. A new scene also needs a `MapStylePreviewScene` value, its
`_sceneLabel` arm and a translated label (step 5 below).

#### Checklist: add, remove or rename a map style

1. **Check the style fits.** It must be a Stadia raster style on
   `tiles.stadiamaps.com` that the plan covers and the cacheable endpoint
   renders under the same slug (the script requests `<endpoint>/<id without
   stadia_>`). TLS pinning (`lib/src/network/pinned_tile_client.dart`), the tile
   cache and the catalog's privacy note all assume that host. Its config's
   `attribution` must name every credit the style requires, because it is the
   only attribution the map and the previews show: a style that is not
   OpenMapTiles-based needs its own list, never `_stadiaBaseAttribution` (a
   Stamen style also needs © Stamen Design; satellite imagery its own credit).
2. **`lib/src/constants/tiles.dart`**: add a `kStyleId…` constant
   (`stadia_<slug>`), its `TileProviderConfig` (URL template with `{r}` and
   `?api_key={api_key}`, `attribution`, `maxNativeZoom`, `requiresApiKey: true`)
   and append it to `kTileStyleCatalog` (`stadiaAlidadeSmooth` stays first: it
   is the default). Add the slug to the catalog's privacy note. Ids are
   persisted: an id that leaves the catalog resets everyone who chose it to
   Minimal (`_decode` in `lib/src/providers/map_style_provider.dart`), so a
   rename is a removal plus an addition.
3. **`lib/src/services/tile_key.dart`**: add the slug to `_kKnownStyles`. A
   style missing there is never stored in the encrypted tile cache;
   `test/services/tile_key_test.dart` fails until it is added.
4. **`lib/src/pages/settings/map_style_settings_page.dart`**: add an `_options`
   entry (`MapStyleSelection.style(kStyleId…)`, a Lucide icon) and its
   title/subtitle resolvers. Copy and icons stay cartographic, never privacy
   vocabulary (the page header says why). `MapStyleSelection.resolve` needs no
   change for a fixed style; it knows only Minimal's light/dark pair
   (`stadiaAlidadeSmooth` / `stadiaAlidadeSmoothDark`), so a style with its own
   dark twin needs a new selection kind there, two configs and four images.
5. **l10n**: add `mapStyle<Name>Title` and `mapStyle<Name>Subtitle`, each with
   an `@` description, to `lib/l10n/app_en.arb`; translate them into all 12
   other ARB files, one AI agent per language, each checked by a separate
   reviewer agent (CLAUDE.md, "Localization"); then run `flutter gen-l10n`
   (warning-free) and `bash scripts/ci/check_l10n_parity.sh`, and commit the
   regenerated `app_localizations*.dart`.
6. **`scripts/generate_map_style_previews.sh`**: add the id to `STYLES`, in
   catalog order.
7. **Regenerate** (checklist above) and commit the new pair.
8. **Tests**: update `test/constants/tiles_test.dart` (the catalog's ordered id
   list; the shared-invariants list) and `test/pages/settings/map_style_settings_page_test.dart`
   (row count, titles and subtitles, `mapStyleLabel`, tap-to-preview).
   `map_style_preview_assets_test.dart`, `test/providers/map_style_provider_test.dart`
   and the catalog test in `test/services/tile_key_test.dart` follow the catalog
   on their own.
9. Run `flutter analyze`, `flutter test test/constants/ test/pages/settings/
   test/providers/ test/services/tile_key_test.dart` and
   `bash scripts/ci/check_tile_provider.sh`.

To remove a style, undo steps 2–6 and 8: delete its two images (the assets test
fails on a stray file), its `STYLES` entry, its slug in `_kKnownStyles` and its
keys in all 13 ARB files. Removing one makes no Stadia request.

### Install APK Manually

```bash
adb install build/app/outputs/flutter-apk/app-debug.apk
adb shell am start -n com.oblivioustech.haven/.MainActivity
```

### Cutting a release (tag → all channels)

A release is cut by pushing a version **tag** — the only manual git action. CI
never tags or commits. Pushing `vX.Y.Z` (or `vX.Y.Z-beta.N` for a pre-release) to
`origin` triggers `.github/workflows/release-build.yml`, which:

1. Runs the gate: CI's push to `main` must have passed rust-check,
   cross-check, coverage, the iOS device build, the public-profile E2E lanes, the
   iOS launch gate and the full repo-guards set (committed secrets,
   tile-provider policy and the other static invariants) on the tagged commit.
   The gate reads that verdict rather than running the checks again, so tag
   the commit a push to `main` ended on (CI runs only each push's tip). If its
   checks are still running the gate waits for them, but a later push to
   `main` cancels them (`ci.yml` cancels in-progress runs per branch), and the
   gate then fails until `gh run rerun <run id> --failed` passes them.
2. **Refuses to proceed if the release keystore isn't configured** — a tag must be
   release-signed, never debug-signed.
3. Builds the **per-ABI release APKs** (`app-arm64-v8a-release.apk`,
   `…-armeabi-v7a-…`, `…-x86_64-…`). Marketing version comes from the tag
   (`vX.Y.Z → X.Y.Z`); the base versionCode is the CI run number. The app's
   About page shows the tag's version in full (`v1.2.3-beta.1 → 1.2.3-beta.1`).
4. Creates a **GitHub Release** for the tag and attaches the per-ABI APKs +
   `.sha256` sidecars. Tags containing `-` are flagged pre-release and not marked
   "Latest".
5. Publishes to **Zapstore** (`zsp publish`, gated on `ZAPSTORE_SIGN_WITH`) and
   uploads the iOS IPA to **TestFlight** (see below).

The GitHub Release is the canonical Android channel: the **direct APK download**,
**Obtainium**, and **Zapstore** all consume the APK from it (Obtainium pulls it
per-user; Zapstore's `zsp` pulls the arm64 asset and signs the Nostr events).

Pre-reqs before the first tag: set the `ANDROID_KEYSTORE_*` secrets (so the build
is release-signed), `STADIA_API_KEY`, the iOS Match/ASC secrets, and (for
Zapstore) `ZAPSTORE_SIGN_WITH`.

**versionCode caveat (`--split-per-abi`).** Flutter overrides versionCode per ABI:
arm64-v8a = `2000 + run_number`, armeabi-v7a = `1000 + run_number`,
x86_64 = `4000 + run_number`. Each ABI's lineage stays monotonic because the base
(run number) only increases — relevant if you ever inspect a built APK's
versionCode directly.

**Publish the signing fingerprint.** After the first release-signed build, run
`apksigner verify --print-certs app-arm64-v8a-release.apk` (or
`keytool -list -v -keystore <release.jks>`) and paste the **SHA-256** into the
README's "Install (beta)" verification block so users can confirm authenticity.

### Publishing to Zapstore

The `zapstore` job runs `zsp publish` on every tag. zsp signs only the Nostr
listing/release *events* — it never re-signs the APK, so Zapstore distributes
Haven's own signed APK (same key as the GitHub Release / Obtainium builds). It
pulls the `app-arm64-v8a-release.apk` straight from the GitHub Release.

**One-time setup:**

1. **Generate a DEDICATED publishing keypair** — NOT your personal Nostr
   identity. This key only ever signs Haven's Zapstore listing; if it leaks you
   simply rotate it. With the [`nak`](https://github.com/fiatjaf/nak) CLI:
   ```bash
   nak key generate            # prints a new hex private key (save it securely)
   nak key public <hexsec>     # -> hex public key
   nak encode npub <hexpub>    # -> npub1... (goes in zapstore.yaml)
   ```
2. **Set the `pubkey` in `zapstore.yaml`** (uncomment the line and paste the
   `npub1...`). The relay fetches this file from the repo and only whitelists
   Haven if the release event's author matches this pubkey.
3. **Set the `ZAPSTORE_SIGN_WITH` GitHub secret** — pick ONE:
   - **Dedicated nsec (recommended; no server needed).** Store the key in
     `nsec1...` (or 64-char hex) form. The key sits in the CI runner env (masked
     in logs) — acceptable for a dedicated, rotatable publishing key.
   - **NIP-46 bunker (only if you run an always-on signer).** The bunker holding
     the nsec must be reachable on its relay AT THE MOMENT a tag is pushed, so it
     must live on a VPS / always-on box (not your phone/laptop). Run it
     persistently and pre-authorize zsp's client key so no human approval is
     needed:
     ```bash
     nak bunker --sec ncryptsec1... --persist \
       -k <zsp-client-pubkey-hex> \
       wss://relay.zapstore.dev wss://relay.damus.io
     # prints: bunker://<signer-pubkey>?relay=...&secret=...
     ```
     Store that whole `bunker://...` string as `ZAPSTORE_SIGN_WITH`; the nsec then
     never enters the runner. (Scope permissions to Zapstore's kinds:
     `sign_event:32267`, `sign_event:30063`, `sign_event:3063`.)
4. **Do the first publish once INTERACTIVELY** to confirm whitelisting before
   relying on CI (new-npub rejection is normal until the relay has fetched your
   committed `zapstore.yaml` and matched the pubkey):
   ```bash
   SIGN_WITH=<nsec-or-bunker> GITHUB_TOKEN=<gh-token> zsp publish -y zapstore.yaml
   ```

After that, every tagged release auto-publishes via the `zapstore` CI job
(pre-release tags → the `beta` channel). The job installs a pinned,
sha256-verified `zsp` v0.4.11 and runs `scripts/ci/publish_zapstore.sh`; it skips
cleanly until `ZAPSTORE_SIGN_WITH` is set.

### Deploy to TestFlight (iOS)

iOS release builds are signed and uploaded to TestFlight automatically when you
push a version tag (`vX.Y.Z`). All Apple-side work (Xcode, signing, upload) runs
on GitHub Actions' **`xcode-27` image** with its newest stable Xcode — you do not need a Mac. Signing uses
[Fastlane Match](https://docs.fastlane.tools/actions/match/) (certificates stored,
encrypted, in a separate private repo) and authenticates to App Store Connect with
an **API key** (no Apple ID / 2FA). The build itself still goes through
`scripts/build_release.sh ipa`, so the Stadia key injection + obfuscation + secret
guard always apply.

Pipeline (in `.github/workflows/release-build.yml`, `ios` job): install signing
assets read-only via Match → render the Team ID into `ios/ExportOptions.plist` →
`scripts/build_release.sh ipa` (single archive: compiles the Rust pod, injects the
key, obfuscates, exports a signed `.ipa`) → `check_ios_native_pinned.py` on the
packages it compiled (below) → `check_ios_app_loadable.sh` and
`check_ios_app_sdk.sh` on the archive's `Runner.app` → upload to TestFlight via
`fastlane ios upload`. The build number is the GitHub Actions run number
(`--build-number`), which is unique and monotonic — never set it in Fastlane (a
`flutter build` regenerates `Generated.xcconfig` and would clobber it).

**One-time setup (no Mac required):**

1. **Apple side.** Register the App ID `com.oblivioustech.haven` and create the app record in
   App Store Connect. Create an **App Store Connect API key** (Users and Access →
   Integrations → App Store Connect API); note the Key ID + Issuer ID and download
   the `.p8` once. The key needs **Admin** role for the one-time certificate
   bootstrap (App Manager is enough for ongoing uploads).
2. **Match repo.** Create a second **private** GitHub repo (e.g.
   `haven-ios-certificates`) — leave it empty.
3. **Generate the distribution key/CSR on Linux** (the cert itself is minted by the
   bootstrap workflow, so this is optional if you let Match create it):
   ```bash
   openssl genrsa -out dist.key 2048
   openssl req -new -key dist.key -out dist.csr -subj "/CN=Haven Distribution"
   ```
4. **Set the GitHub secrets** (repo → Settings → Secrets and variables → Actions):

   | Secret | Value |
   |---|---|
   | `MATCH_GIT_URL` | https URL of the private certs repo |
   | `MATCH_PASSWORD` | a strong passphrase you invent (encrypts the stored certs) |
   | `MATCH_GIT_BASIC_AUTHORIZATION` | `base64 -w0 <<<'github-username:PAT'` (PAT scoped to the certs repo) |
   | `APPLE_TEAM_ID` | your 10-char Apple Developer Team ID |
   | `ASC_KEY_ID` | App Store Connect API Key ID |
   | `ASC_ISSUER_ID` | App Store Connect API Issuer ID |
   | `ASC_KEY_P8_BASE64` | `base64 -w0 AuthKey_XXXX.p8` |

   (`STADIA_API_KEY` is already configured for the release pipeline.)
5. **Mint the certificate + profile once:** Actions tab → **iOS Certificates** →
   *Run workflow*. This stores them, encrypted, in the Match repo. Re-run it only
   when the distribution certificate expires (~1 year) or you rotate it.

**Cut a release — the git tag is the single source of truth for the version.**
Pushing an annotated `vMAJOR.MINOR.PATCH` tag is the *only* per-release step: the
pipeline derives the marketing version from the tag (`v1.2.3` → `1.2.3`,
CFBundleShortVersionString / Android versionName) and the build number from the CI
run number (unique + monotonic, CFBundleVersion / Android versionCode). You never
edit `pubspec.yaml` for a release, and nothing is pushed to `main`.

```bash
git tag -a v1.2.3 -m "Haven 1.2.3"   # vMAJOR.MINOR.PATCH, optional -prerelease
git push origin v1.2.3               # -> Release Build workflow -> Android + iOS/TestFlight
```

The tag must be `vX.Y.Z`, optionally with a `-prerelease` / `+build` suffix
(`v1.2.3-beta.1`); the wrapper refuses anything else. Apple requires a numeric
short-version string, so the native stamp drops the suffix (`1.2.3`), while the
app's About page shows it in full (`1.2.3-beta.1`). To re-build the same version (e.g. after
a fix to the pipeline), push a new build number by deleting and re-pushing the tag,
or just bump to the next patch — TestFlight accepts repeated versions as long as
the build number differs, which it always does (it's the run number).
A manual **Run workflow** (workflow_dispatch) on Release Build has no tag, so it
falls back to `pubspec.yaml`'s `version:` (the About page too) — handy for a
throwaway signed test build.

**Export compliance:** the first build lands in App Store Connect as *Missing
Compliance*. Answer the encryption question there (Haven ships its own
MLS/Nostr/SQLCipher crypto, so the EAR classification — likely a 740.13(e)
open-source notification or a 5D992 self-classification — is a decision for the
project owner; consider legal review before public/external testing). Once decided,
you can bake `ITSAppUsesNonExemptEncryption` into `ios/Runner/Info.plist` to skip
the per-build prompt.

> **Local builds:** day-to-day development uses Debug (`flutter run`), which needs
> no signing. `scripts/build_release.sh ipa` expects the Match-provisioned cert and
> a real Team ID in `ExportOptions.plist`, so it is really a CI/release path.

### iOS native packages (`Package.resolved`)

A plugin's remote Swift packages are resolved by Xcode, not by pub: today the
only one is `image_cropper`'s TOCropViewController. Two committed files pin
its revision, with the same pins:
`ios/Runner.xcworkspace/xcshareddata/swiftpm/Package.resolved` and
`ios/Runner.xcodeproj/project.xcworkspace/xcshareddata/swiftpm/Package.resolved`.
A `flutter build ios` resolves twice into one checkout directory: first its
prefetch (`xcodebuild -resolvePackageDependencies`, naming no workspace)
against the project's file, then the build against the workspace's. When the
plugin's `Package.swift` no longer allows a pin, Xcode re-resolves to the
newest allowed release without saying so;
`scripts/ci/check_ios_native_pinned.py`, run after ios-build's iOS build, the launch gate's candidate and the TestFlight archive, then
fails with the revision the build used and the one pinned. So a bump of `image_cropper` (or
of any plugin that brings a remote Swift package) needs both files bumped by
hand, in the same pull request:

1. Read the requirement from the new plugin version's `ios/<plugin>/Package.swift`
   (from its pub.dev archive, or `~/.pub-cache/hosted/pub.dev/<plugin>-<version>/`
   after `flutter pub get`), e.g.
   `.package(url: "https://github.com/TimOliver/TOCropViewController.git", from: "3.2.0")`.
2. Pick the newest release that requirement allows and read its commit:
   `git ls-remote --tags https://github.com/TimOliver/TOCropViewController.git`.
   For an annotated tag take the `^{}` line, the commit the tag points at.
3. In both `Package.resolved` files, set that pin's `version` and `revision`
   (the check fails while they differ). `location` is
   spelled exactly as in `Package.swift`; `identity` is its last path component,
   lowercased, without `.git`. A package the plugin newly brings is a new native
   dependency: review it, then add a pin of the same shape.
4. Let CI prove it: `ios-build` runs the check. On a Mac, after
   committing the bump (the check reads HEAD's pins), `flutter clean &&
   flutter build ios --debug --no-codesign && python3 -I ../scripts/ci/check_ios_native_pinned.py build/ios/SourcePackages`
   from `haven/` does the same; `flutter clean` drops the checkout an earlier
   build left in `build/ios/SourcePackages`. The build adds an `originHash`
   line to each file; do not commit it — it hashes the plugins' versioned
   paths, so any plugin bump makes it stale, and the check does not compare
   it.

Every pod must come from a path as well: the check refuses a `Podfile.lock` with
a spec repo or a `:git`, `:podspec` or `:http` pod.

## Verification Commands

```bash
# Format check
dart format --set-exit-if-changed .

# Lint
dart analyze

# Run tests
flutter test

# All checks
dart format --set-exit-if-changed . && dart analyze && flutter test
```

### Coverage gate (local — a superset of CI)

CI enforces line-coverage thresholds (`.github/workflows/coverage.yml`): **80%**
for Rust (`haven-core`), **50%** for Flutter (`haven`), plus the per-path floors
in `scripts/ci/coverage_floors.txt`. The FFI crate (`haven/rust_builder`,
`frb_generated.rs` excluded) is measured in a job of its own; it has no fixed
threshold, and its crate aggregate is the floor row `rust_builder|src/`, pinned
and ratcheted like every other floor rather than blended into haven-core's 80%.
The local gate runs **every gate that workflow can fail on** — all three suites
with coverage, the aggregates, the floors, the undeclared-skip check and the
rollback-path flag-off run — so a green run here means a green run there.

```bash
scripts/ci/install_git_hooks.sh              # once per clone: enables the pre-commit hook
scripts/ci/check_coverage.sh --static-only   # < 1 s  (runs on pre-commit)
scripts/ci/check_coverage.sh                 # stacks in parallel, on demand (≈ 31 min measured 2026-11-02 with --sequential, plus rust_builder: ≈ 18 min cold, 11 warm, 2026-11-28)
CHECK_FLUTTER=0 CHECK_RUST_BUILDER=0 scripts/ci/check_coverage.sh # Rust (haven-core) only
CHECK_FLUTTER=0 CHECK_RUST=0         scripts/ci/check_coverage.sh # Rust (haven/rust_builder) only
CHECK_RUST=0    CHECK_RUST_BUILDER=0 scripts/ci/check_coverage.sh # Flutter (haven) only
```

`--static-only` needs no toolchain and no test run. It checks that every floor
in the manifest obeys the file's pin rule, and that the coverage guards' own
self-tests pass — which is the single most common way the Coverage workflow goes
red, and the one that used to take an 11-minute `llvm-cov` run to discover.

**Never hand-edit a floor.** When coverage climbs past one, re-pin it:

```bash
scripts/ci/check_coverage_floors.sh --lint                 # what is wrong, and the number to write
scripts/ci/check_coverage_floors.sh --lint --fix           # correct the mechanical ones
scripts/ci/check_coverage_floors.sh --repin rust         haven-core/coverage.lcov
scripts/ci/check_coverage_floors.sh --repin rust_builder haven/rust_builder/coverage.lcov
scripts/ci/check_coverage_floors.sh --repin flutter      haven/coverage/lcov_filtered.info
```

Each lcov is the `coverage.lcov` / `lcov_filtered.info` in the matching
coverage job's uploaded report (`rust-coverage-report`,
`rust-builder-coverage-report`, `flutter-coverage-report`).

`--repin` only ever raises a floor. A path whose coverage **fell** is left
alone: that needs tests, not a smaller number.

When a change deletes a pinned file, its row becomes stale and fails every
coverage run. Remove it with the tool, in the same change:

```bash
scripts/ci/check_coverage_floors.sh --drop-stale
```

It deletes only rows whose path no longer exists in the tree, and refuses to
write while any floor is lower than the committed manifest's.

There is no pre-push hook: `git push` runs nothing, and CI's Coverage job is
what enforces these gates. Run the full gate yourself before pushing when you
want the answer sooner. Bypass a commit with `git commit --no-verify`; disable
the hook with `git config --unset core.hooksPath`. Requires `cargo-llvm-cov`
(`cargo install cargo-llvm-cov`) and the pinned rustc from
`scripts/ci/coverage_toolchain.env` (`rustup toolchain install <version>`) —
coverage is measured on a fixed toolchain because instrumented-line counts move
between compiler releases. If your Flutter SDK differs from the pin, the Flutter
percentages are reported but marked **advisory**; everything else still gates.
Thresholds can be overridden via `RUST_COVERAGE_MIN` / `FLUTTER_COVERAGE_MIN`.

## Troubleshooting

### KVM acceleration (Linux)

Android emulator requires KVM for acceptable performance:

```bash
# Check if KVM is available
kvm-ok

# Install KVM (Fedora)
sudo dnf install @virtualization

# Install KVM (Ubuntu/Debian)
sudo apt install qemu-kvm

# Add user to kvm group
sudo usermod -aG kvm $USER
# Log out and back in
```

### Flutter doctor issues

Run `flutter doctor -v` for detailed diagnostics. Common fixes:

```bash
# Accept Android licenses
flutter doctor --android-licenses

# Update Flutter
flutter upgrade
```

### `Unsupported runtime stages format version` after switching Flutter SDKs

Dozens of widget tests fail at once with:

```
Asset 'shaders/ink_sparkle.frag' manifest could not be decoded:
INVALID_ARGUMENT: Unsupported runtime stages format version. Expected 1, got 2.
```

Nothing is wrong with the tests. `flutter test` compiles the framework's
shaders with its own `impellerc` and caches them in `build/unit_test_assets`,
and it decides whether to rebuild that bundle from file mtimes alone — the SDK
that compiled it is not an input (flutter/flutter#128563). Switch SDKs (which
re-pinning the coverage floors requires) and the old bundle survives, so the
new engine is handed shader binaries it cannot read. Every Material ink splash
then throws.

`scripts/ci/check_coverage.sh` clears the bundle automatically when the SDK
changes. For a bare `flutter test` run:

```bash
rm -rf build/unit_test_assets    # or: flutter clean
```
