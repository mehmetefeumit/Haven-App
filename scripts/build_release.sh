#!/usr/bin/env bash
# Build a RELEASE Haven artifact with the Stadia Maps API key injected and Dart
# obfuscation enabled. This is the BLESSED release path: a bare
# `flutter build --release` is gated to fail (see android/app/build.gradle.kts
# and ios Runner Run Script) and tells you to use this script instead.
#
# What it does that a bare `flutter build` cannot:
#   * injects STADIA_API_KEY via --dart-define-from-file (kept off argv/history)
#   * forces --obfuscate --split-debug-info (the flutter CLI has no project
#     default for these; they MUST be passed on the command line)
#   * runs the no-committed-secrets guard first (fail fast)
#   * exports HAVEN_RELEASE_WRAPPER=1 so the Gradle/Xcode release gate passes
#
# Usage:
#   scripts/build_release.sh apk         # per-ABI release APKs (--split-per-abi):
#                                        #   build/app/outputs/flutter-apk/app-arm64-v8a-release.apk
#                                        #   build/app/outputs/flutter-apk/app-armeabi-v7a-release.apk
#                                        #   build/app/outputs/flutter-apk/app-x86_64-release.apk
#                                        # These are the sideload/GitHub-Release assets
#                                        # (arm64-v8a is the primary modern-phone build).
#                                        # Splits keep each download small — a universal
#                                        # APK bundles every ABI's Flutter+Rust core (~100MB+).
#   scripts/build_release.sh appbundle   # Android App Bundle .aab (build/app/outputs/bundle/release/app-release.aab)
#                                        # NOTE: not used by the release pipeline — the
#                                        # Android channels (GitHub Release / Obtainium /
#                                        # Zapstore) all ship the per-ABI APKs above.
#   scripts/build_release.sh ios         # iOS release   (no codesign; build/ios/iphoneos)
#   scripts/build_release.sh ipa         # iOS signed App Store IPA for TestFlight
#                                        # (build/ios/ipa/*.ipa). Signing identity +
#                                        # profile must be provisioned first (Fastlane
#                                        # Match — see haven/DEVELOPMENT.md); export is
#                                        # driven by ios/ExportOptions.plist.
#                                        # BUILD_NUMBER is REQUIRED (unique build no.).
#   scripts/build_release.sh version     # print the version arguments the build would
#                                        # pass to flutter (one per line) and exit;
#                                        # builds nothing and needs no key.
#
# Version stamping (optional env; the release pipeline sets both from the git tag
# + CI run number, so the tag is the single source of truth — no pubspec edits):
#   BUILD_NAME    release version e.g. 1.2.3 or 1.2.3-beta.1. Shown in full in the
#                 app (--dart-define=HAVEN_VERSION, About page). The native stamp
#                 (CFBundleShortVersionString / Android versionName) drops any
#                 -prerelease/+build suffix (1.2.3-beta.1 -> 1.2.3). Unset -> both
#                 come from pubspec.yaml `version:` (the app shows its name, without
#                 the +build part).
#   BUILD_NUMBER  unique, monotonic build number e.g. the CI run number
#                 (-> CFBundleVersion / Android versionCode). REQUIRED for ipa.
#
# Key source (first match wins):
#   1. haven/dart_defines/secrets.json          (gitignored; local dev)
#   2. $STADIA_API_KEY env var                  (CI; written to a chmod-600 temp
#                                                file so the key never hits argv)
#
# Offline (optional env): HAVEN_GRADLE_OFFLINE=1 builds from the local Gradle
# dependency cache alone, after provisioning on CI the NDK and CMake an offline
# AGP cannot install (step 3c). The Android launch gate's build mode sets it,
# over the set android-gradle-deps.yml verified for its run; release-build.yml
# never does (scripts/ci/check_gradle_build_hardened.sh).
#
# Flutter SDK: only the one scripts/ci/flutter_pin.env pins, version and
# framework revision (scripts/ci/check_flutter_pinned.sh --verify), builds a
# release; the dependency audit judges that pin and no other SDK.
#
# Exit codes: 0 ok | 1 bad args | 2 no usable key | 3 key is empty/placeholder
#             | 4 (HAVEN_GRADLE_OFFLINE=1, CI) the NDK or CMake could not be
#               provisioned — scripts/ci/build_apk_with_retry.sh's annotation says why
#             | 5 the `flutter` on PATH is not the pinned SDK

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
HAVEN_DIR="${REPO_ROOT}/haven"
SECRETS_FILE="${HAVEN_DIR}/dart_defines/secrets.json"
SYMBOLS_DIR="${HAVEN_DIR}/build/symbols"
GUARD="${REPO_ROOT}/scripts/ci/check_no_committed_secrets.sh"
PLACEHOLDER='STADIA_API_KEY_PLACEHOLDER'
TMP_DEFINES=""
OFFLINE_INIT=""

log()  { printf '\033[1;34m[build_release]\033[0m %s\n' "$*"; }
fail() { printf '\033[1;31m[build_release] FAIL:\033[0m %s\n' "$1" >&2; exit "${2:-1}"; }

# NOTE: must always return 0 — an EXIT trap whose last command is falsy flips
# the script's exit code (a bare `[[ … ]] && rm` returns 1 when no temp file
# was created, making a successful build report failure). Use an if-block.
cleanup() {
  if [[ -n "${TMP_DEFINES}" && -f "${TMP_DEFINES}" ]]; then
    rm -f "${TMP_DEFINES}"
  fi
  if [[ -n "${OFFLINE_INIT}" ]]; then
    rm -f "${OFFLINE_INIT}"
  fi
}
trap cleanup EXIT

usage() { sed -n '2,/^set -euo pipefail/p' "$0" | sed 's/^#\{1,\} \{0,1\}//; /^set -euo pipefail/d'; }

# --- 1. Validate the build target -----------------------------------------
target="${1:-}"
extra_args=()
case "${target}" in
  apk)        build_args=(apk); extra_args+=(--split-per-abi) ;;
  appbundle)  build_args=(appbundle) ;;
  ios)        build_args=(ios --no-codesign) ;;
  ipa)        build_args=(ipa)
              # Signed App Store IPA. The signing identity + "match AppStore
              # com.oblivioustech.haven" profile are provisioned out-of-band by Fastlane
              # Match and the export is driven by ios/ExportOptions.plist (manual
              # signing). BUILD_NUMBER (REQUIRED; CI passes the run number) is the
              # ONLY correct way to set a unique, monotonic TestFlight build
              # number — `flutter build` regenerates Generated.xcconfig and
              # clobbers any pbxproj/agvtool edit, and ExportOptions.plist sets
              # manageAppVersionAndBuildNumber=false. Without it the IPA would
              # silently archive as build "1" and TestFlight would reject a repeat.
              [[ -f "${HAVEN_DIR}/ios/ExportOptions.plist" ]] \
                || fail "ios/ExportOptions.plist not found (needed to export a signed IPA)" 1
              [[ -n "${BUILD_NUMBER:-}" ]] \
                || fail "BUILD_NUMBER must be set for ipa builds (CI passes github.run_number; locally e.g. BUILD_NUMBER=1)" 1
              extra_args=(--export-options-plist ios/ExportOptions.plist)
              ;;
  version)    ;;
  -h|--help)  usage; exit 0 ;;
  "")         usage; fail "missing build target (apk|appbundle|ios|ipa|version)" 1 ;;
  *)          usage; fail "unknown target '${target}' (expected apk|appbundle|ios|ipa|version)" 1 ;;
esac

# --- 1b. Version stamping (single source of truth) -------------------------
# BUILD_NAME (marketing version) and BUILD_NUMBER (unique build no.) are passed
# by the release pipeline — BUILD_NAME from the git tag, BUILD_NUMBER from the CI
# run number — so a release is fully versioned by `git tag vX.Y.Z`. Both are
# optional here (a bare local build falls back to pubspec.yaml's `version:`);
# BUILD_NUMBER is additionally required for ipa (enforced above).
version_args=()
if [[ -n "${BUILD_NAME:-}" ]]; then
  app_version="${BUILD_NAME}"
else
  app_version="$(sed -n 's/^version:[[:space:]]*\([^+[:space:]]*\).*$/\1/p' "${HAVEN_DIR}/pubspec.yaml")"
fi
# Accept pre-release / build-metadata tags (e.g. v1.2.3-beta.1 arrives here as
# BUILD_NAME=1.2.3-beta.1). The value is compiled into the app and sent in a
# User-Agent header, so nothing but a version's characters may pass.
[[ "${app_version}" =~ ^[0-9]+\.[0-9]+(\.[0-9]+)?(-[0-9A-Za-z.-]+)?(\+[0-9A-Za-z.-]+)?$ ]] \
  || fail "version '${app_version}' is not valid (expected MAJOR.MINOR[.PATCH][-prerelease][+build] — e.g. tag v1.2.3 or v1.2.3-beta.1)" 1
version_args+=(--dart-define="HAVEN_VERSION=${app_version}")
if [[ -n "${BUILD_NAME:-}" ]]; then
  # The version STAMP (Android versionName / CFBundleShortVersionString) must be
  # digits-only, so it drops the -prerelease/+build suffix. Channel/prerelease
  # ROUTING reads the full git tag elsewhere (release-build.yml prerelease flag +
  # publish_zapstore.sh beta channel), NOT this value — so v1.2.3-beta.1 still
  # ships to the beta channel.
  version_args+=(--build-name "${BUILD_NAME%%[-+]*}")
fi
if [[ -n "${BUILD_NUMBER:-}" ]]; then
  version_args+=(--build-number "${BUILD_NUMBER}")
fi
if [[ "${target}" == version ]]; then
  printf '%s\n' "${version_args[@]}"
  exit 0
fi

# --- 2. Resolve the key source, refusing empty/placeholder ------------------
defines_path=""
if [[ -f "${SECRETS_FILE}" ]]; then
  grep -Fq "${PLACEHOLDER}" "${SECRETS_FILE}" \
    && fail "STADIA_API_KEY is still the placeholder in ${SECRETS_FILE}" 3
  grep -Eq '"STADIA_API_KEY"[[:space:]]*:[[:space:]]*"[^"]+"' "${SECRETS_FILE}" \
    || fail "STADIA_API_KEY missing or empty in ${SECRETS_FILE}" 3
  defines_path="${SECRETS_FILE}"
  log "using key from ${SECRETS_FILE}"
elif [[ -n "${STADIA_API_KEY:-}" && "${STADIA_API_KEY}" != "${PLACEHOLDER}" ]]; then
  # CI / power-user path: materialize a 600-perm temp file so the key never
  # appears in argv or the process table (unlike --dart-define=KEY=...).
  TMP_DEFINES="$(mktemp)"
  chmod 600 "${TMP_DEFINES}"
  printf '{ "STADIA_API_KEY": "%s" }\n' "${STADIA_API_KEY}" > "${TMP_DEFINES}"
  defines_path="${TMP_DEFINES}"
  log "using STADIA_API_KEY from environment (temp dart-define file)"
else
  fail "no usable key: create ${SECRETS_FILE} from secrets.example.json, or export STADIA_API_KEY" 2
fi

# The key is now in the dart-define file; drop it from the environment so child
# processes (flutter/gradle/xcodebuild) don't inherit it via /proc/<pid>/environ.
unset STADIA_API_KEY || true

# --- 3. Fail fast if any secret is committed -------------------------------
log "running no-committed-secrets guard..."
bash "${GUARD}"

# --- 3a. Only the audited SDK builds a release ------------------------------
bash "${REPO_ROOT}/scripts/ci/check_flutter_pinned.sh" --verify \
  || fail "the flutter on PATH is not the SDK scripts/ci/flutter_pin.env pins; install that one" 5

# --- 3b. CI: Flutter's included Gradle build gets the Maven Central fallback
#         (why: scripts/ci/maven-central-fallback.init.gradle.kts). Same
#         install as scripts/ci/build_apk_with_retry.sh. ---------------------
if [[ "${GITHUB_ACTIONS:-}" == "true" ]]; then
  init_d="${GRADLE_USER_HOME:-${HOME}/.gradle}/init.d"
  mkdir -p "${init_d}"
  cp "${REPO_ROOT}/scripts/ci/maven-central-fallback.init.gradle.kts" \
    "${init_d}/haven-maven-central-fallback.init.gradle.kts"
fi

# --- 3c. HAVEN_GRADLE_OFFLINE=1 (the Android launch gate's build mode, never
#         release-build.yml): build from this run's verified dependency set
#         alone. Same switch as scripts/ci/build_apk_with_retry.sh, removed
#         by cleanup(); and, first, the NDK and CMake an offline AGP cannot
#         install for Flutter's forceNdkDownload (provisioned on CI only). ---
case "${HAVEN_GRADLE_OFFLINE:-}" in
  '') ;;
  1)
    # Its own codes (2, 3) mean "no usable key" and "placeholder key" here.
    bash "${REPO_ROOT}/scripts/ci/build_apk_with_retry.sh" --provision-only \
      || fail "the NDK or CMake an offline build needs could not be provisioned (see the annotation above)" 4
    OFFLINE_INIT="${GRADLE_USER_HOME:-${HOME}/.gradle}/init.d/haven-gradle-offline.init.gradle.kts"
    mkdir -p "$(dirname "${OFFLINE_INIT}")"
    cp "${REPO_ROOT}/scripts/ci/gradle-offline.init.gradle.kts" "${OFFLINE_INIT}"
    log "building OFFLINE from the Gradle dependency cache"
    ;;
  *) fail "HAVEN_GRADLE_OFFLINE must be 1 or empty, not '${HAVEN_GRADLE_OFFLINE}'" 1 ;;
esac

# --- 4. Build (release-gated: HAVEN_RELEASE_WRAPPER tells the native gate
#        this is the sanctioned path) ---------------------------------------
export HAVEN_RELEASE_WRAPPER=1
mkdir -p "${SYMBOLS_DIR}"
log "building release ${target} (obfuscated; symbols -> ${SYMBOLS_DIR})"
cd "${HAVEN_DIR}"
flutter build "${build_args[@]}" \
  --release \
  --dart-define-from-file="${defines_path}" \
  --obfuscate \
  --split-debug-info="${SYMBOLS_DIR}" \
  ${version_args[@]+"${version_args[@]}"} \
  ${extra_args[@]+"${extra_args[@]}"}

log "done. Keep ${SYMBOLS_DIR} to de-obfuscate crash reports (never commit it)."
