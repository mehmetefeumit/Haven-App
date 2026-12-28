#!/usr/bin/env bash
# CI guard: exactly one iOS simulator lane builds the app for x86_64 beside
# arm64, and it proves that it did. Until the lane's old workflow is deleted
# that lane is two jobs, the old one and its batch.
#
# Left alone, a simulator build compiles the whole Rust core twice, the second
# time for an x86_64 slice no runner executes: 344 s of a 925 s cold build
# (docs/CI_RESTRUCTURE_PLAN.md B.7, E1). So every lane narrows its builds with
# `FLUTTER_XCODE_ARCHS: arm64`, which Flutter hands to each xcodebuild it runs
# as ARCHS=arm64. But no other build in the pipeline compiles
# x86_64-apple-ios, so one lane keeps both: the profile one, the only simulator
# E2E lane a release requires (check_ci_verdict.sh). Dropping that lane's check
# and narrowing it too would end that with every job green, and a lane that
# lost the variable would only be slower.
#
#   A1  every job that builds for a simulator, or boots one, either sets
#       `FLUTTER_XCODE_ARCHS: arm64` in its own env, or makes every build of
#       the app with an xcodebuild that says ARCHS=arm64 (the launch gate)
#   A2  each profile job exists and sets no such variable
#   A3  no workflow names a FLUTTER_XCODE_ variable anywhere else, or with
#       another value: an empty one would reach Xcode as `ARCHS=`
#   A4  each profile job runs the step below, word for word, after its pre-build
#       and before its drive, whose own build narrows the app
#
# The iOS batches are judged as they run, one job per batch
# (scripts/ci/lib/lane_render.sh).
#
# Usage:
#   check_ios_simulator_arch.sh               the repository
#   check_ios_simulator_arch.sh --self-test   mutations of it
#
# Exit: 0 holds, 1 a rule is broken, 2 usage, or the batches do not render.

set -euo pipefail
export LC_ALL=C

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
# shellcheck source=scripts/ci/lib/lane_render.sh
source "${REPO_ROOT}/scripts/ci/lib/lane_render.sh"

readonly BOTH_ARCHS='e2e-profile.yml e2e_profile_ios
e2e-ios-batches.yml batch-ios-profile'
readonly STEP='      - name: Check that both simulator architectures were built
        run: |
          app=haven/build/ios/iphonesimulator/Runner.app
          for f in haven/build/ios/Debug-iphonesimulator/rust_lib_haven/librust_lib_haven.a \
                   "${app}/Frameworks/rust_lib_haven.framework/rust_lib_haven" \
                   "${app}/Runner" "${app}/Runner.debug.dylib"; do
            archs=" $(lipo -archs "${f}" || true) "
            echo "${f}:${archs}"
            [[ "${archs}" == *" arm64 "* && "${archs}" == *" x86_64 "* ]] \
              || { echo "::error::${f##*/} is missing, or was not built for both arm64 and x86_64"; exit 1; }
          done'

# jobs_of <workflow> — a row per job that builds for a simulator or boots one:
# `<file> <job> set|own|both`, `both` being neither of A1's two ways; and a row
# `<file> - stray` for each other line that names a FLUTTER_XCODE_ variable.
# Comments are no code, and a `--self-test` builds nothing.
jobs_of() {
  awk -v file="${1##*/}" '
    function out() {
      if (sim) print file, job, (narrowed ? "set" : (own && !wide) ? "own" : "both")
      else if (narrowed) print file, "-", "stray"
      sim = narrowed = own = wide = env = 0
    }
    /^[[:space:]]*#/ { next }
    { line = held $0; held = "" }
    line ~ /\\$/ { held = substr(line, 1, length(line) - 1); next }
    /^jobs:/ { jobs = 1 }
    jobs && /^  [A-Za-z0-9_-]+:/ { out(); job = $1; sub(/:$/, "", job) }
    /^    [a-z-]+:/ { env = ($0 == "    env:") }
    line ~ /FLUTTER_XCODE_/ {
      if (env && line == "      FLUTTER_XCODE_ARCHS: arm64") narrowed = 1; else print file, "-", "stray"
    }
    line ~ /--self-test/ { next }
    line ~ /boot-ios-sim[.]sh|prebuild-ios-app[.]sh|iphonesimulator|flutter build ios.* --simulator/ { sim = 1 }
    line ~ /prebuild-ios-app[.]sh|run-(ios|b[0-9]-ios)-[a-z-]+[.]sh|flutter (build ios|test) / && line !~ / --config-only/ { wide = 1 }
    line ~ /xcodebuild .*Runner[.]xcworkspace/ && line !~ / test-without-building / { if (line ~ / ARCHS=arm64 /) own = 1; else wide = 1 }
    END { out() }' "$1"
}

# step_held <workflow> <job> — A4.
step_held() {
  JOB="  $2:" WANT="${STEP}" awk '
    function step_end() {
      if (step == ENVIRON["WANT"] "\n" && built && !driven) held = 1
      if (step ~ /prebuild-ios-app[.]sh / && step !~ / --config-only/) built = 1
      if (step ~ /run-ios-sim-scenario[.]sh/) driven = 1
      step = ""
    }
    /^  [A-Za-z0-9_-]+:/ { step_end(); on = ($0 == ENVIRON["JOB"]); next }
    !on || /^[[:space:]]*(#|$)/ { next }
    /^      - / { step_end() }
    { step = step $0 "\n" }
    END { step_end(); exit !(held && driven) }' "$1"
}

# check <dir of rendered workflows>
check() {
  local f rows file job how fail=0
  rows="$(for f in "$1"/*.yml; do jobs_of "${f}"; done)"
  err() { echo "FAIL $*" >&2; fail=1; }
  while read -r file job how; do
    if [[ "${how}" == stray ]]; then
      err "A3 ${file} names a FLUTTER_XCODE_ variable that is not 'FLUTTER_XCODE_ARCHS: arm64' in the env of a job that builds for a simulator"
    elif grep -qxF "${file} ${job}" <<<"${BOTH_ARCHS}"; then
      [[ "${how}" == both ]] || err "A2 ${job} of ${file} builds arm64 alone: it is the lane that compiles x86_64-apple-ios"
    elif [[ "${how}" == both ]]; then
      err "A1 ${job} of ${file} builds for a simulator without 'FLUTTER_XCODE_ARCHS: arm64' in its env, so it compiles the Rust core for x86_64 too"
    fi
  done <<<"${rows}"
  while read -r file job; do
    if ! grep -q "^${file} ${job} " <<<"${rows}"; then
      err "A2 no simulator job '${job}' in ${file}: name the lane that compiles x86_64-apple-ios here"
    elif ! step_held "$1/${file}" "${job}"; then
      err "A4 ${job} of ${file} must run this step, word for word, between its pre-build and its drive:"
      printf '%s\n' "${STEP}" >&2
    fi
  done <<<"${BOTH_ARCHS}"
  return "${fail}"
}

self_test() {
  local tmp="$1" cases=0 failures=0 name rule file mutation got
  readonly CASES=30
  lane_render_workflows "${REPO_ROOT}" "${tmp}/tree" || return 2
  result() { # <name> <0 when as wanted>
    cases=$(( cases + 1 ))
    if [[ "$2" == 0 ]]; then return; fi
    failures=$(( failures + 1 ))
    echo "self-test FAILED: $1" >&2
  }

  got=0; check "${tmp}/tree" >/dev/null 2>&1 || got=$?
  result "the repository passes" "${got}"
  got=0; grep -q '^e2e-ios-batches.yml batch-.* set$' <<<"$(jobs_of "${tmp}/tree/e2e-ios-batches.yml")" || got=1
  result "a rendered batch is a simulator job" "${got}"
  # Each mutation is an awk program over one rendered workflow, and names the
  # one rule it must break.
  while IFS='|' read -r name rule file mutation; do
    rm -rf "${tmp:?}/m"; cp -R "${tmp}/tree" "${tmp}/m"
    awk "${mutation}" "${tmp}/tree/${file}" > "${tmp}/m/${file}"
    got=0
    ! cmp -s "${tmp}/tree/${file}" "${tmp}/m/${file}" || got=1
    ! check "${tmp}/m" > /dev/null 2> "${tmp}/err" || got=1
    [[ "$(grep -oE '^FAIL A[0-9]' "${tmp}/err" | sort -u)" == "FAIL ${rule}" ]] || got=1
    result "${name} breaks ${rule} alone" "${got}"
  done <<'ROWS'
the core lanes without the variable|A1|e2e-ios.yml|!/FLUTTER_XCODE_ARCHS/
the auth-tier lane without it|A1|e2e-ios-auth-tier.yml|!/FLUTTER_XCODE_ARCHS/
the real-GPS lane without it|A1|e2e-ios-real-gps.yml|!/FLUTTER_XCODE_ARCHS/
the background-publish lane without it|A1|e2e-ios-background-publish.yml|!/FLUTTER_XCODE_ARCHS/
a batch without it|A1|e2e-ios-batches.yml|!/FLUTTER_XCODE_ARCHS/
a variable in a comment only|A1|e2e-ios.yml|{ sub(/      FLUTTER_XCODE_ARCHS/, "      # FLUTTER_XCODE_ARCHS"); print }
a candidate of the launch gate built for both|A1|launch-gate-ios.yml|{ if (!n && sub(/ARCHS=arm64 /, "")) n = 1; print }
an XCTest bundle of the launch gate built for both|A1|launch-gate-ios.yml|/ARCHS=arm64 / && n++ == 1 { sub(/ARCHS=arm64 /, "") } { print }
a Flutter build in the launch gate|A1|launch-gate-ios.yml|{ print; if (/^    steps:/) print "      - run: flutter build ios --simulator --debug" }
the profile lane with the variable|A2|e2e-profile.yml|{ print; if (/^  e2e_profile_ios:/) on = 1; if (on && /^    env:/) print "      FLUTTER_XCODE_ARCHS: arm64" }
no profile job|A2|e2e-profile.yml|/^  e2e_profile_ios:/ { exit } { print }
the profile batch with the variable|A2|e2e-ios-batches.yml|{ print; if (/HAVEN_BATCH: ios-profile$/) print "      FLUTTER_XCODE_ARCHS: arm64" }
no profile batch|A2|e2e-ios-batches.yml|/^  batch-/ { off = /^  batch-ios-profile:/ } !off
an empty value|A3|e2e-ios.yml|{ print; if (/^      FLUTTER_XCODE_ARCHS/) print "      FLUTTER_XCODE_ARCHS: \"\"" }
another architecture beside arm64|A3|e2e-ios.yml|{ print; if (/^      FLUTTER_XCODE_ARCHS/) print "      FLUTTER_XCODE_ARCHS: arm64 x86_64" }
a step that sets it again|A3|e2e-ios-batches.yml|{ print; if (/boot-ios-sim.sh/) print "        env:\n          FLUTTER_XCODE_ARCHS: arm64" }
a step that sets it for the rest of the profile job|A3|e2e-profile.yml|{ print; if (/^  e2e_profile_ios:/) on = 1; if (on && /^    steps:/) print "      - run: echo FLUTTER_XCODE_ARCHS=arm64 >> \"${GITHUB_ENV}\"" }
the variable in a job that builds for no simulator|A3|audit.yml|{ print; if (/^    runs-on:/ && !n++) print "    env:\n      FLUTTER_XCODE_ARCHS: arm64" }
no architecture check|A4|e2e-profile.yml|/name: Check that both simulator/ { off = 1; next } off && /^      - / { off = 0 } !off
a check that is allowed to fail|A4|e2e-profile.yml|{ print; if (/name: Check that both simulator/) print "        continue-on-error: true" }
a check for arm64 alone|A4|e2e-profile.yml|{ sub(/ && "[$][{]archs[}]" == [*]" x86_64 "[*]/, ""); print }
a check with no build before it|A4|e2e-profile.yml|{ sub(/prebuild-ios-app[.]sh/, "boot-ios-sim.sh"); print }
a check after the drive|A4|e2e-profile.yml|{ print; if (/^  e2e_profile_ios:/) on = 1; if (on && /prebuild-ios-app[.]sh/) print "      - run: bash tooling/e2e/ci/run-ios-sim-scenario.sh x" }
no architecture check in the batch|A4|e2e-ios-batches.yml|/name: Check that both simulator/ { off = 1; next } off && /^      - / { off = 0 } !off
the batch's check before its cold build|A4|e2e-ios-batches.yml|/^  batch-/ { on = /^  batch-ios-profile:/ } on && /prebuild-ios-app[.]sh/ && !/config-only/ { sub(/prebuild-ios-app[.]sh/, "boot-ios-sim.sh") } { print }
ROWS

  # The step itself, on a stub lipo that reads a file's architectures from it:
  # it passes only when each of the four files is there and holds both.
  local app=haven/build/ios/iphonesimulator/Runner.app
  local -a files=(haven/build/ios/Debug-iphonesimulator/rust_lib_haven/librust_lib_haven.a
    "${app}/Frameworks/rust_lib_haven.framework/rust_lib_haven" "${app}/Runner" "${app}/Runner.debug.dylib")
  mkdir -p "${tmp}/bin" "${tmp}/${files[0]%/*}" "${tmp}/${files[1]%/*}"
  printf '%s\n' '#!/usr/bin/env bash' '[[ $# == 2 && "$1" == -archs ]] || exit 9' 'cat "$2"' > "${tmp}/bin/lipo"
  chmod +x "${tmp}/bin/lipo"
  run_step() { (cd "${tmp}" && PATH="${tmp}/bin:${PATH}" bash -e -c "$(sed -n '3,$p' <<<"${STEP}")" >/dev/null 2>&1); }
  whole() { local f; for f in "${files[@]}"; do echo "arm64 x86_64" > "${tmp}/${f}"; done; }
  whole; got=0; run_step || got=$?
  result "the step passes on four files of both architectures" "${got}"
  got=0
  for file in "${files[@]}"; do
    whole; echo arm64 > "${tmp}/${file}"; ! run_step || got=1
    whole; echo x86_64 > "${tmp}/${file}"; ! run_step || got=1
  done
  result "the step fails when any one file holds one architecture alone" "${got}"
  got=0
  for file in "${files[@]}"; do whole; rm "${tmp:?}/${file}"; ! run_step || got=1; done
  result "the step fails when any one file is missing" "${got}"

  if (( failures > 0 || cases != CASES )); then
    echo "check_ios_simulator_arch.sh: self-test FAILED (${failures} failed, ${cases} of ${CASES} cases ran)" >&2
    return 1
  fi
  echo "check_ios_simulator_arch.sh: self-test passed (${cases}/${cases})."
}

case "${1:-}" in
  "" | --self-test) ;;
  *) echo "usage: $0 [--self-test]" >&2; exit 2 ;;
esac
TMP="$(mktemp -d)"
trap 'rm -rf "${TMP:?}"' EXIT
if [[ -n "${1:-}" ]]; then
  self_test "${TMP}"
else
  lane_render_workflows "${REPO_ROOT}" "${TMP}" || exit 2
  check "${TMP}" || exit 1
  echo "check_ios_simulator_arch.sh: OK — the profile lane builds arm64 and x86_64 and checks that it did; every other simulator lane builds arm64 alone."
fi
