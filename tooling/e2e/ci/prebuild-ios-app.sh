#!/usr/bin/env bash
# prebuild-ios-app.sh — the cold iOS app build, once per job, before the
# simulator boots and outside the drive step's `nick-fields/retry` attempt.
#
# Usage: HAVEN_LIVE_SYNC=<true|false> prebuild-ios-app.sh [--config-only] <scenario path relative to haven/>
#        prebuild-ios-app.sh --build-only        what --config-only configured
#
# A job that builds after the boot (e2e-ios-batches.yml) runs the two halves
# apart, one on each side of it. Its build is Xcode's own, with Flutter's
# arguments: Flutter first asks Xcode for the build settings and fails if two
# tries of 60 s bring none, and a host that has just booted a simulator can take
# longer (docs/E2E_TROUBLESHOOTING.md failure mode 36). `xcodebuild` has no such
# limit, and Flutter does not ask again before a whole build has been made.
#
# The pod builds the Rust staticlib with thin LTO in debug too
# (haven/rust_builder/ios/rust_lib_haven.podspec: -force_load needs it). Since
# then a cold simulator build inside the attempt, with the simulator resident,
# has taken 900-1650 s; build-check.yml's cold debug build of the same crate
# graph, for the device and with no simulator, takes 333-468 s. In CI run
# 41492770461 a 1492 s build left e2e_profile_ios 52 s of its 30-minute attempt:
# the timeout killed a healthy app before its first test, the retry gate rightly
# refused an attempt that never reached classification, and the lane went red
# with nothing tested. Here a slow build fails under this step's own cap, by
# name, and leaves the attempt its incremental rebuild (107-158 s in that run)
# plus the test.
#
# The invocation is the one run-b4-ios-real-gps.sh, run-b7-ios-auth-tier.sh and
# run-ios-bg-publish.sh make inside their attempts — generic simulator
# destination, Debug, same build directory and so the same cargokit target dir —
# which is what lets their build and `flutter test -d <udid>` reuse it. No
# `--no-codesign`: it changes the build settings the later builds compare.
# HAVEN_LIVE_SYNC is required, as everywhere the app is compiled
# (check_live_sync_define_declared.sh), though nothing built here is trusted:
# what runs is what the attempt itself (re)builds with its own defines. The
# second half has the define and the target from the first.

set -euo pipefail

cd "$(dirname "$0")/../../../haven"

if [[ "$*" == --build-only ]]; then
  cd ios
  xcrun xcodebuild -quiet -clonedSourcePackagesDirPath "${PWD%/ios}/build/ios/SourcePackages" \
    -workspace Runner.xcworkspace -scheme Runner -configuration Debug \
    -sdk iphonesimulator -destination 'generic/platform=iOS Simulator' \
    "BUILD_DIR=${PWD%/ios}/build/ios" FLUTTER_SUPPRESS_ANALYTICS=true COMPILER_INDEX_STORE_ENABLE=NO \
    ${FLUTTER_XCODE_ARCHS:+"ARCHS=${FLUTTER_XCODE_ARCHS}"}
  # Where Flutter leaves the app it built, and the architecture check reads it.
  ditto ../build/ios/Debug-iphonesimulator/Runner.app ../build/ios/iphonesimulator/Runner.app
  exit 0
fi

config_only=0
if [[ "${1:-}" == --config-only ]]; then config_only=1; shift; fi
if [[ $# -ne 1 ]]; then
  echo "usage: HAVEN_LIVE_SYNC=<true|false> $0 [--config-only] <scenario path relative to haven/> | --build-only" >&2
  exit 2
fi
if [[ ! "${HAVEN_LIVE_SYNC:-}" =~ ^(true|false)$ ]]; then
  echo "ERROR: HAVEN_LIVE_SYNC must be exactly 'true' or 'false' (got '${HAVEN_LIVE_SYNC:-}')." >&2
  exit 2
fi

# The config pass runs `pod install`, and CocoaPods does not retry adding its
# trunk source on a fresh runner: a lost DNS lookup failed e2e_ios there (run
# 43740289712), as it did v0.1.15's launch gate. A network-level failure of
# that pass, and only that, runs it again; the build after it fetches nothing
# CocoaPods would, and cargo retries its own fetches.
bash ../scripts/ci/retry_on_network_failure.sh -- flutter build ios --simulator --debug --config-only --target "$1" \
  --dart-define=HAVEN_LIVE_SYNC="${HAVEN_LIVE_SYNC}"
(( config_only )) \
  || flutter build ios --simulator --debug --target "$1" \
    --dart-define=HAVEN_LIVE_SYNC="${HAVEN_LIVE_SYNC}"
