#!/usr/bin/env bash
# Nothing ships that the launch gates have not started (docs/LAUNCH_GATE.md).
#
# v0.1.14's APKs died at every process start and were published anyway: the
# release workflow built, checksummed and released them without ever
# launching one. The gates now sit between build and publish, and that holds
# only as long as the wiring does. A dropped `needs:`, a publish step moved
# back into the build job, or a gate taken out of ci.yml or the verdict gate
# would each remove the guarantee while every remaining job stays green, so
# this guard reads the wiring itself:
#
#   G1 release-build.yml's android-launch-gate calls launch-gate-android.yml on
#      the artifact `android` uploads (haven-release-android).
#   G2 every job that publishes APKs to the GitHub Release needs
#      android-launch-gate and checks the gate's tested_sha256.
#   G3 Zapstore, which pulls the APK from the Release, needs publish.
#   G4 ios-launch-gate calls launch-gate-ios.yml, the TestFlight job needs it,
#      and that job runs check_ios_app_loadable.sh before uploading.
#   G5 the job attaching the iOS simulator build needs ios-launch-gate.
#   G6 ci.yml calls both launch-gate workflows.
#   G7 check_ci_verdict.sh holds launch-gate-ios.yml among its gate workflows.
#   G8 the Release is written whole before it is published, because a
#      published Release is immutable here: one job writes it, its upload sets
#      `draft: true` (a prerelease would otherwise be created published), and
#      that job publishes it after the upload. v0.1.16's simulator asset was
#      refused because a second job attached it after the first had published.
#   G9 the TestFlight job runs check_ios_app_sdk.sh before uploading,
#      launch-gate-ios.yml runs it on the candidate before launching it, and
#      every job of ios-build.yml that builds the iOS app runs it on that
#      build: from April 2027 App Store Connect refuses a build below the iOS
#      27 SDK.
#   G10 every job that builds for iOS or boots a simulator runs on the
#      TestFlight job's runner and selects its Xcode before building, and that
#      runner is an `xcode-NN` image with NN at least check_ios_app_sdk.sh's
#      IOS_SDK_FLOOR: the gate and the lanes test what TestFlight receives, and
#      the label cannot fall below the floor the archive is held to.
#   G11 launch-gate-ios.yml runs the app's XCTest bundle (RunnerTests) on the
#      booted simulator in three steps before any upload, the build before the
#      legs (which run whatever it did) and the rest after them, each under
#      its pinned `if:`, never continue-on-error, under `set -euo
#      pipefail`: a build-for-testing of arm64 alone and a
#      test-without-building of what it built, each writing its transcript to
#      a file, failing its step when xcodebuild fails and printing no file,
#      then a report that runs whenever the build was attempted. The report
#      reads both steps' outcomes and both transcripts; a build or run that
#      did not succeed, a failed case and a run in which no case passed each
#      echo an ::error:: and `exit 1`; and the summary it prints is
#      scan-logs.sh's sink, the one thing printed, scanned before it is
#      printed and not written after. Between the build and the legs, under
#      the build's `if:`, ios_sim_checkpoint boots a simulator that died in the
#      build again.
#   G12 no release is built before its predecessors' upgrade fixtures are
#      found: every job of release-build.yml that needs no other runs, on a
#      tag, check_upgrade_fixture_present.sh on the tags
#      `launch-gate-previous-apk.sh predecessors` picks for it, and no job's
#      `if:` runs it past a failed need. The step is the only enforcement of
#      the fixture each release adds (docs/LAUNCH_GATE.md).
#   G13 rust-check.yml's haven-core-suite job, which the release gate requires
#      (check_ci_verdict.sh), builds the previous release's peer and then runs
#      the mixed-version exchange, each with mixed_version_exchange.sh as its
#      step's command under `set -o pipefail`, appended to the suite's
#      transcript, before that transcript's scan, in a step that is neither
#      conditional nor continue-on-error: the exchange is no cargo test, so
#      nothing else notices a step that stops running it.
#   G14 the iOS gate's runner pins its baseline at v0.1.19 — the last release
#      whose iOS build stored the identity key through
#      flutter_secure_storage_darwin 0.2.0, which every later build reads only
#      through darwin's legacy Keychain fallback — in one uncommented
#      `readonly BASELINE_TAG='v0.1.19'`, and its main() runs the baseline leg
#      once: after the first 11.x release the upgrade leg stores no such item.
#   G15 nothing is released with a dependency finding (owner decision D1):
#      every job of release-build.yml that needs no other runs
#      `python3 -I scripts/ci/dependency_audit.py full` as its step's whole
#      command, under no `if:` and never continuing on error. G12 holds every
#      other job behind those jobs, and the audit refuses any finding on the
#      tagged tree, including one ci.yml's change-scoped audit let through
#      because the change did not bring it.
#   G16 what ships compiled the committed native pins: the TestFlight job runs
#      check_ios_native_pinned.py on build/ios/SourcePackages before uploading,
#      launch-gate-ios.yml runs it on haven/build/ios/SourcePackages before
#      launching the candidate, and every xcodebuild of the step that names
#      the candidate (CANDIDATE_APP=) clones there
#      (-clonedSourcePackagesDirPath): the config pass's prefetch clones there
#      as well, so without it the check would read a resolution nothing
#      compiled.
#   G17 the iOS gate's runner opens its egress block between legs and nowhere
#      else: every leg_upgrade call of main() comes directly after
#      `reopen_egress_between_legs || return 3`, and nothing else in the runner
#      calls it. Inside a leg the source's data must survive, so a Haven build
#      is installed there; what an opening proves first is the runner's
#      --self-test.
#   G18 ios-build.yml's job that builds the iOS app also probes that build for
#      SQLCipher's logger and runs `cargo check` in haven/rust_builder, whose
#      platform code it is for, for the macOS and the iOS target; those two may
#      run after a failed step but under no other condition. A step that is
#      gone is no failed job.
#
# G4, G9, G16 and G18 read a script only from a step's `run:` line whose whole
# command is `bash <script> <args>` (`python3 -I` for a .py; no prefix, and no
# `||`, `&&`, `;`, pipe, subshell or comment after it) in a step that is
# neither conditional nor continue-on-error and names no `shell:` (a shell
# template can run anything in its place): a comment naming it, the call
# commented out, echoed, or with its failure swallowed is not a check that
# runs.
#
# Usage:
#   bash scripts/ci/check_release_launch_gated.sh             # check the tree
#   bash scripts/ci/check_release_launch_gated.sh --self-test # mutation tests
#
# Exit codes: 0 wired; 1 a check failed; 2 a file is missing or unreadable.

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
readonly RELEASE_REL='.github/workflows/release-build.yml'
readonly CI_REL='.github/workflows/ci.yml'
readonly VERDICT_REL='scripts/ci/check_ci_verdict.sh'
readonly LAUNCH_GATE_IOS_REL='.github/workflows/launch-gate-ios.yml'
readonly SDK_CHECK_REL='scripts/ci/check_ios_app_sdk.sh'
readonly IOS_BUILD_REL='.github/workflows/ios-build.yml'
readonly RUST_CHECK_REL='.github/workflows/rust-check.yml'
readonly IOS_RUNNER_REL='tooling/e2e/ci/run-launch-gate-ios.sh'
# What makes a job an Apple-toolchain job (G10): it builds for iOS or boots a
# simulator. Read from lines that are neither comments nor a --self-test.
export APPLE_BUILD_ERE='boot-ios-sim\.sh|flutter build (ios|ipa)|build_release\.sh ipa|xcodebuild|aarch64-apple-ios'
# Pinned, because a mutation that stops running is a deleted check.
readonly SELF_TEST_MUTATIONS=137

# The block of one top-level job (`  <key>:` up to the next one).
job_block() { # <workflow> <job key>
  awk -v k="  $2:" '
    /^jobs:/ { j = 1; next }
    j && /^  [A-Za-z0-9_-]+:[[:space:]]*$/ { inside = ($0 == k) ; next }
    j && inside { print }
  ' "$1"
}

# Job keys of a workflow whose block matches every given ERE.
jobs_matching() { # <workflow> <ere>...
  local wf="$1" key; shift
  for key in $(awk '/^jobs:/ { j = 1; next } j && /^  [A-Za-z0-9_-]+:[[:space:]]*$/ { k = $1; sub(/:$/, "", k); print k }' "${wf}"); do
    local block re ok=1
    block="$(job_block "${wf}" "${key}")"
    for re in "$@"; do grep -Eq -- "${re}" <<<"${block}" || { ok=0; break; }; done
    (( ok )) && echo "${key}"
  done
  return 0
}

# Whether a job's single-line `needs:` names a job.
needs_has() { # <workflow> <job key> <needed>
  job_block "$1" "$2" | grep -E '^    needs:' | head -n1 | tr -d '[] ' | sed 's/^needs://' \
    | tr ',' '\n' | grep -qx -- "$3"
}

# A `run:` line whose whole command is `<launcher> <script> <args>`; the
# default <args> refuse `||`, `&&`, `;`, a pipe, a subshell, a redirect and a
# comment.
run_line() { # <script path ERE> [<args ERE>] [<launcher>]
  printf '^[[:space:]]*(-[[:space:]]+)?run:[[:space:]]+%s %s %s' "${3:-bash}" "$1" "${2:-[^|;&#\`()<>]+$}"
}

# Whether a step whose line matches <run ERE> is neither conditional nor
# continue-on-error and comes before the first line matching <later ERE>, which
# must exist ('' for no such line). Reads a job block or one-job workflow. YAML
# folds a deeper-indented line after `run:` into its command, so such a step
# does not run the matched line alone.
gated_step() { # <run ERE> <later ERE>
  E="$1" B="$2" awk '
    function flush() { if (hit && !soft && !late) ok = 1; hit = 0; soft = 0; late = 0 }
    /^      - / { flush() }
    /^      (- |  )(if|continue-on-error|shell):/ { soft = 1 }
    folds && /^         [[:space:]]*[^[:space:]#]/ { soft = 1 }
    /[^[:space:]]/ { folds = 0 }
    $0 ~ ENVIRON["E"] { hit = 1; late = later; folds = 1 }
    ENVIRON["B"] != "" && $0 ~ ENVIRON["B"] { later = 1 }
    END { flush(); exit !(ok && (ENVIRON["B"] == "" || later)) }'
}

# The steps of a job block or one-job workflow holding an uncommented line that
# matches <ERE>, each followed by a line holding only \035.
steps_with() { # <ERE>
  E="$1" awk '
    function flush() { if (hit) { for (i = 1; i <= n; i++) print buf[i]; print "\035" } n = 0; hit = 0 }
    /^      - / { flush(); on = 1 }
    !on { next }
    { buf[++n] = $0 }
    $0 !~ /^[[:space:]]*#/ && $0 ~ ENVIRON["E"] { hit = 1 }
    END { flush() }'
}

# A step's `run: |` body as commands: indentation and comments dropped, `\`
# continuations joined, and an inline `python3 -I -c '…'` program's lines left
# out (they are Python, not shell).
run_body() { # a step on stdin
  awk -v q="'" '
    /^        run: \|[[:space:]]*$/ { on = 1; next }
    on && /^        [A-Za-z-]+:/ { on = 0 }
    !on { next }
    { l = $0; sub(/^[[:space:]]+/, "", l) }
    py { if (substr(l, 1, 1) != q) next; py = 0 }
    l == "" || l ~ /^#/ { next }
    { if (acc != "") l = acc " " l; acc = "" }
    l ~ /\\$/ { sub(/[[:space:]]*\\$/, "", l); acc = l; next }
    { print l }
    l ~ ("python3 -I -c " q "$") { py = 1 }'
}

# Whether <body> holds the given lines consecutively.
has_seq() { # <body> <line>...
  local body=$'\n'"$1"$'\n' want=$'\n' l; shift
  for l in "$@"; do want+="${l}"$'\n'; done
  [[ "${body}" == *"${want}"* ]]
}

# "<runs-on>\t<xcode-versions, space-joined>\t<1 when setup-xcode precedes the
# first build line, else 0>" for one job.
toolchain_of() { # <workflow> <job key>
  job_block "$1" "$2" | awk '
    /^[[:space:]]*#/ { next }
    /^    runs-on:/ { r = $0; sub(/^    runs-on:[[:space:]]*/, "", r); sub(/[[:space:]]+#.*$/, "", r) }
    /^[[:space:]]+uses: maxim-lobanov\/setup-xcode@/ && !built { selected = 1 }
    /^          xcode-version:/ { v = $0; sub(/^          xcode-version:[[:space:]]*/, "", v); xc = xc (xc == "" ? "" : " ") v }
    $0 ~ ENVIRON["APPLE_BUILD_ERE"] && $0 !~ /--self-test/ { built = 1 }
    END { printf "%s\t%s\t%d\n", r, xc, selected }'
}

check() { # <root>
  local root="$1" rel="$1/${RELEASE_REL}" ci="$1/${CI_REL}" verdict="$1/${VERDICT_REL}"
  local lg="$1/${LAUNCH_GATE_IOS_REL}" sdk="$1/${SDK_CHECK_REL}"
  local rc="$1/${RUST_CHECK_REL}" ios_runner="$1/${IOS_RUNNER_REL}"
  local f errs=0 key target line step publishers ios_jobs writers builders roots
  local upload='^[[:space:]]*(-[[:space:]]+)?run:[[:space:]]+bundle exec fastlane ios upload'
  local drive='^[[:space:]]*command:[[:space:]]+bash tooling/e2e/ci/run-launch-gate-ios\.sh '
  for f in "${rel}" "${ci}" "${verdict}" "${lg}" "${sdk}" "${root}/${IOS_BUILD_REL}" "${rc}" "${ios_runner}"; do
    [[ -r "${f}" ]] || { echo "ERROR: ${f#"${root}"/} not found" >&2; return 2; }
  done
  err() { echo "FAIL $1" >&2; errs=$((errs + 1)); }

  job_block "${rel}" android-launch-gate | grep -q 'uses: ./.github/workflows/launch-gate-android.yml' \
    && job_block "${rel}" android-launch-gate | grep -q 'candidate_artifact: haven-release-android' \
    || err "G1: android-launch-gate must call launch-gate-android.yml on haven-release-android"

  publishers="$(jobs_matching "${rel}" 'softprops/action-gh-release' 'app-\*-release\.apk')"
  [[ -n "${publishers}" ]] || err "G2: no job publishes the APKs (expected publish)"
  for key in ${publishers}; do
    needs_has "${rel}" "${key}" android-launch-gate \
      || err "G2: ${key} publishes APKs without needing android-launch-gate"
    job_block "${rel}" "${key}" | grep -q 'needs.android-launch-gate.outputs.tested_sha256' \
      || err "G2: ${key} publishes APKs without checking the gate's tested_sha256"
  done

  needs_has "${rel}" zapstore publish || err "G3: zapstore must need publish"

  job_block "${rel}" ios-launch-gate | grep -q 'uses: ./.github/workflows/launch-gate-ios.yml' \
    || err "G4: ios-launch-gate must call launch-gate-ios.yml"
  ios_jobs="$(jobs_matching "${rel}" 'fastlane ios upload')"
  [[ -n "${ios_jobs}" ]] || err "G4: no job uploads to TestFlight (expected ios)"
  for key in ${ios_jobs}; do
    needs_has "${rel}" "${key}" ios-launch-gate || err "G4: ${key} uploads to TestFlight without needing ios-launch-gate"
    job_block "${rel}" "${key}" | gated_step "$(run_line '\.\./scripts/ci/check_ios_app_loadable\.sh')" "${upload}" \
      || err "G4: ${key} must run check_ios_app_loadable.sh before fastlane ios upload, unconditionally and as its step's whole command"
    job_block "${rel}" "${key}" | gated_step "$(run_line '\.\./scripts/ci/check_ios_app_sdk\.sh')" "${upload}" \
      || err "G9: ${key} must run check_ios_app_sdk.sh before fastlane ios upload, unconditionally and as its step's whole command"
    job_block "${rel}" "${key}" \
      | gated_step "$(run_line '\.\./scripts/ci/check_ios_native_pinned\.py' 'build/ios/SourcePackages[[:space:]]*$' 'python3 -I')" "${upload}" \
      || err "G16: ${key} must run check_ios_native_pinned.py build/ios/SourcePackages before fastlane ios upload, unconditionally and as its step's whole command"
  done
  gated_step "$(run_line 'scripts/ci/check_ios_native_pinned\.py' 'haven/build/ios/SourcePackages[[:space:]]*$' 'python3 -I')" "${drive}" <"${lg}" \
    || err "G16: launch-gate-ios.yml must run check_ios_native_pinned.py haven/build/ios/SourcePackages before launching the candidate, unconditionally and as its step's whole command"
  builds="$(steps_with 'CANDIDATE_APP=' <"${lg}" | run_body | grep -E 'xcodebuild' || true)"
  [[ -n "${builds}" ]] \
    && ! grep -vFq ' -clonedSourcePackagesDirPath "${PWD}/../build/ios/SourcePackages" ' <<<"${builds}" \
    || err "G16: every xcodebuild of launch-gate-ios.yml's candidate step (the one setting CANDIDATE_APP) must clone into haven/build/ios/SourcePackages (-clonedSourcePackagesDirPath), where the pin check reads"
  gated_step "$(run_line 'scripts/ci/check_ios_app_sdk\.sh' '--simulator "\$\{CANDIDATE_APP\}"[[:space:]]*$')" "${drive}" <"${lg}" \
    || err "G9: launch-gate-ios.yml must run check_ios_app_sdk.sh --simulator on the candidate before launching it, unconditionally and as its step's whole command"
  builders="$(jobs_matching "${root}/${IOS_BUILD_REL}" '^[[:space:]]*(-[[:space:]]+)?run:[[:space:]]+flutter build ios ')"
  [[ -n "${builders}" ]] || err "G9: no ${IOS_BUILD_REL##*/} job builds the iOS app"
  for key in ${builders}; do
    job_block "${root}/${IOS_BUILD_REL}" "${key}" | gated_step "$(run_line '\.\./scripts/ci/check_ios_app_sdk\.sh')" '' \
      || err "G9: ${IOS_BUILD_REL##*/} ${key} must run check_ios_app_sdk.sh on its iOS build, unconditionally and as its step's whole command"
    job_block "${root}/${IOS_BUILD_REL}" "${key}" \
      | gated_step "$(run_line '\.\./scripts/ci/check_sqlcipher_logger_omitted\.sh' 'build/ios/iphoneos/Runner\.app[[:space:]]*$')" '' \
      || err "G18: ${IOS_BUILD_REL##*/} ${key} must run check_sqlcipher_logger_omitted.sh on its iOS build, unconditionally and as its step's whole command"
    for target in aarch64-apple-darwin aarch64-apple-ios; do
      line="^        run: cargo check --target ${target}[[:space:]]*\$"
      step="$(job_block "${root}/${IOS_BUILD_REL}" "${key}" | grep -vxF '        if: ${{ !cancelled() }}' | steps_with "${line}")"
      gated_step "${line}" '' <<<"${step}" && grep -qxF '        working-directory: haven/rust_builder' <<<"${step}" \
        || err "G18: ${IOS_BUILD_REL##*/} ${key} must run cargo check --target ${target} in haven/rust_builder as its step's whole command, under no condition but !cancelled()"
    done
  done

  local tf tf_runs tf_xc floor wf runs xc sel
  floor="$(sed -n 's/^readonly IOS_SDK_FLOOR=\([0-9][0-9]*\)$/\1/p' "${sdk}")"
  [[ -n "${floor}" ]] || err "G10: ${SDK_CHECK_REL} declares no IOS_SDK_FLOOR"
  for key in ${ios_jobs}; do
    IFS=$'\t' read -r tf_runs tf_xc sel <<<"$(toolchain_of "${rel}" "${key}")"
    if [[ ! "${tf_runs}" =~ ^xcode-([0-9]+)(-xlarge)?$ ]] || [[ -z "${floor}" ]] || (( BASH_REMATCH[1] < floor )); then
      err "G10: ${key} must run on an xcode-NN image at or above the iOS SDK floor (${floor:-?}), not '${tf_runs}'"
    fi
    [[ -n "${tf_xc}" ]] || err "G10: ${key} selects no Xcode"
    tf="${key}"
  done
  for wf in "${root}"/.github/workflows/*.yml; do
    for key in $(awk '/^jobs:/ { j = 1; next } j && /^  [A-Za-z0-9_-]+:[[:space:]]*$/ { k = $1; sub(/:$/, "", k); print k }' "${wf}"); do
      # Read to the end: a `grep -q` that stops early can SIGPIPE its writer,
      # which pipefail would turn into a job skipped unseen.
      job_block "${wf}" "${key}" | grep -v '^[[:space:]]*#' | grep -v -- '--self-test' \
        | grep -E -- "${APPLE_BUILD_ERE}" >/dev/null || continue
      IFS=$'\t' read -r runs xc sel <<<"$(toolchain_of "${wf}" "${key}")"
      [[ -n "${tf:-}" && "${runs}" == "${tf_runs}" && "${xc}" == "${tf_xc}" && "${sel}" == 1 ]] \
        || err "G10: ${wf##*/} ${key} must run on ${tf_runs:-?} and select xcode-version ${tf_xc:-?} before it builds, as the TestFlight job does (has '${runs}', '${xc}')"
    done
  done

  # shellcheck disable=SC2016 # workflow text, expanded by the workflow's shell
  local scan='bash tooling/e2e/ci/scan-logs.sh --manifest-dir /tmp/haven-soak/needles --sink diag="${summary}" --report /tmp/ios-logscan/runner-tests.ndjson'
  local after_boot="        if: \${{ !cancelled() && steps.sim.outcome == 'success' }}"
  local pinned="${after_boot% \}\}} && steps.drive.outcome != 'skipped' }}"
  local build_ere='xcodebuild build-for-testing -workspace Runner\.xcworkspace -scheme Runner'
  local run_ere='-only-testing:RunnerTests'
  local checkpoint='^[[:space:]]*ios_sim_checkpoint "\$\{UDID\}"$'
  local report_ere='--report /tmp/ios-logscan/runner-tests\.ndjson'
  local step bstep rstep pstep body
  # Sets step to the one launch-gate-ios.yml step holding <ERE>.
  one_step() { # <ERE> <what it does>
    local s k
    s="$(steps_with "$1" <"${lg}")"
    k="$(grep -c $'^\035$' <<<"${s}" || true)"
    [[ "${k}" == 1 ]] || { err "G11: launch-gate-ios.yml must $2 in exactly one step (found ${k})"; return 1; }
    step="${s%$'\n\035'}"
  }
  # Whether <step> runs under <if>, never continue-on-error, under set -e.
  hard_step() { # <step> <if line> <name>
    grep -Fxq -- "$2" <<<"$1" || err "G11: the RunnerTests $3 step must run under its pinned if: ($2)"
    ! grep -Eq '^      (- |  )continue-on-error:' <<<"$1" || err "G11: the RunnerTests $3 step must not be continue-on-error"
    [[ "$(run_body <<<"$1" | head -n1)" == 'set -euo pipefail' ]] || err "G11: the RunnerTests $3 step must start with set -euo pipefail"
  }
  # Whether <step> prints no file: only the report prints, and only after its scan.
  prints_nothing() { # <step>
    run_body <<<"$1" | awk '/(^|[;&|(]|then |do |else )[[:space:]]*(cat|tail|head|less|more)([[:space:]]|$)/ { bad = 1 } END { exit bad }'
  }
  bstep='' rstep='' pstep=''
  one_step "${build_ere}" 'build RunnerTests (xcodebuild build-for-testing of the Runner scheme)' && bstep="${step}"
  one_step "${run_ere}" 'run RunnerTests (xcodebuild test-without-building -only-testing:RunnerTests)' && rstep="${step}"
  one_step "${report_ere}" "scan the RunnerTests summary (scan-logs.sh --report /tmp/ios-logscan/runner-tests.ndjson)" && pstep="${step}"
  one_step "${checkpoint}" 'boot a dead simulator again (ios_sim_checkpoint) before the drive' && hard_step "${step}" "${after_boot}" checkpoint
  D="${drive}" A="${build_ere}" P="${checkpoint}" B="${run_ere}" C="${report_ere}" awk '
    /^[[:space:]]*#/ { next }
    $0 ~ ENVIRON["D"] && !d { d = NR }
    /^[[:space:]]*(-[[:space:]]+)?uses:[[:space:]]+actions\/upload-artifact@/ && !up { up = NR }
    $0 ~ ENVIRON["A"] && !a { a = NR }
    $0 ~ ENVIRON["P"] && !p { p = NR }
    $0 ~ ENVIRON["B"] && !b { b = NR }
    $0 ~ ENVIRON["C"] && !c { c = NR }
    END { exit !(a && p > a && d > p && b > d && c > b && (!up || c < up)) }' "${lg}" \
    || err "G11: the RunnerTests build must come before the drive, so the simulator settles meanwhile, the checkpoint between them, and its run and report after it, in that order and before every upload"
  one_step "${drive}" 'launch the candidate' && { grep -Fxq -- "${after_boot}" <<<"${step}" || err "G11: the drive must run under its pinned if:, whatever the RunnerTests build did (${after_boot})"; }
  if [[ -n "${bstep}" ]]; then
    hard_step "${bstep}" "${after_boot}" build
    grep -Fxq '        id: runner-tests-build' <<<"${bstep}" || err "G11: the RunnerTests build step must have id runner-tests-build"
    run_body <<<"${bstep}" | grep -Eq '^\(cd haven/ios && xcodebuild build-for-testing -workspace Runner\.xcworkspace -scheme Runner .*-derivedDataPath "\$\{RUNNER_TEMP\}/runner-tests-dd" .*ARCHS=arm64 .*\) >"\$\{RUNNER_TEMP\}/runner-tests-out/build\.out" 2>&1$' \
      || err "G11: the RunnerTests build must build arm64 alone into runner-tests-dd, its transcript to runner-tests-out/build.out, failing its step when it fails"
    prints_nothing "${bstep}" || err "G11: the RunnerTests build step may print no file; the report prints its transcript, scanned"
  fi
  if [[ -n "${rstep}" ]]; then
    hard_step "${rstep}" "        if: \${{ !cancelled() && steps.runner-tests-build.outcome == 'success' }}" run
    grep -Fxq '        id: runner-tests' <<<"${rstep}" || err "G11: the RunnerTests run step must have id runner-tests"
    run_body <<<"${rstep}" | grep -Eq '^\(cd haven/ios && xcodebuild test-without-building -workspace Runner\.xcworkspace -scheme Runner .*-only-testing:RunnerTests .*-derivedDataPath "\$\{RUNNER_TEMP\}/runner-tests-dd"\) >"\$\{RUNNER_TEMP\}/runner-tests-out/test\.out" 2>&1$' \
      || err "G11: the RunnerTests run must test what the build step built, its transcript to runner-tests-out/test.out, failing its step when it fails"
    prints_nothing "${rstep}" || err "G11: the RunnerTests run step may print no file; the report prints its transcript, scanned"
  fi
  if [[ -n "${pstep}" ]]; then
    hard_step "${pstep}" "${pinned}" report
    body="$(run_body <<<"${pstep}")"
    # shellcheck disable=SC2016
    { grep -Fxq '          BUILD_OUTCOME: ${{ steps.runner-tests-build.outcome }}' <<<"${pstep}" \
      && grep -Fxq '          RUN_OUTCOME: ${{ steps.runner-tests.outcome }}' <<<"${pstep}"; } \
      || err "G11: the RunnerTests report must read the build and run steps' outcomes"
    # shellcheck disable=SC2016
    { grep -Fxq 'out="${RUNNER_TEMP}/runner-tests-out"' <<<"${body}" \
      && grep -Fxq "' \"\${out}/build.out\" \"\${out}/test.out\" >\"\${summary}\"" <<<"${body}"; } \
      || err "G11: the RunnerTests summary must be filtered from both transcripts"
    # shellcheck disable=SC2016
    grep -Fxq 'passed="$(grep -cE "^[[:space:]]*Test [Cc]ase '"'.*'"' passed" "${summary}" || true)"' <<<"${body}" \
      || err "G11: the passed count must be read from the summary's passed test cases"
    # shellcheck disable=SC2016
    grep -Fxq 'failed="$(grep -cE "^[[:space:]]*Test [Cc]ase '"'.*'"' failed" "${summary}" || true)"' <<<"${body}" \
      || err "G11: the failed count must be read from the summary's failed test cases"
    # shellcheck disable=SC2016
    has_seq "${body}" 'if [[ "${BUILD_OUTCOME}" != success || "${RUN_OUTCOME}" != success ]] || (( failed != 0 )); then' \
      'echo "::error::RunnerTests failed (build ${BUILD_OUTCOME}, run ${RUN_OUTCOME}, ${failed} failed)"' 'exit 1' \
      || err "G11: a build or run that did not succeed, or a failed test case, must echo its ::error:: and exit 1"
    has_seq "${body}" 'if (( passed == 0 )); then' 'echo "::error::RunnerTests ran no test case"' 'exit 1' \
      || err "G11: a run in which no test case passed must echo its ::error:: and exit 1"
    grep -Fxq -- "${scan}" <<<"${body}" \
      || err "G11: the RunnerTests summary must be scan-logs.sh's sink, at a command position whose failure fails the step"
    S="${scan}" awk '
      $0 == ENVIRON["S"] { s = 1 }
      /(^|[;&|(]|then |do |else )[[:space:]]*(cat|tail|head|less|more)([[:space:]]|$)/ && !(s && $0 == "cat \"${summary}\"") { bad = 1 }
      END { exit bad }' <<<"${body}" \
      || err "G11: the RunnerTests report may print only the scanned summary (cat \"\${summary}\"), after its scan"
    S="${scan}" awk '
      s && /summary/ && $0 != "cat \"${summary}\"" { bad = 1 }
      $0 == ENVIRON["S"] { s = 1 }
      END { exit bad }' <<<"${body}" \
      || err "G11: nothing may write or rename the RunnerTests summary after its scan"
  fi

  for key in $(jobs_matching "${rel}" 'app-ios-simulator\.zip' 'softprops/action-gh-release'); do
    needs_has "${rel}" "${key}" ios-launch-gate || err "G5: ${key} attaches the simulator build without needing ios-launch-gate"
  done

  grep -q '^    uses: ./.github/workflows/launch-gate-android.yml' "${ci}" || err "G6: ci.yml must call launch-gate-android.yml"
  grep -q '^    uses: ./.github/workflows/launch-gate-ios.yml' "${ci}" || err "G6: ci.yml must call launch-gate-ios.yml"

  grep -Eq '^readonly GATE_WORKFLOWS=\(.*\blaunch-gate-ios\.yml\b' "${verdict}" \
    || err "G7: check_ci_verdict.sh GATE_WORKFLOWS must include launch-gate-ios.yml"

  writers="$(jobs_matching "${rel}" 'softprops/action-gh-release')"
  if [[ "$(wc -w <<<"${writers}")" -ne 1 ]]; then
    err "G8: exactly one job may write the GitHub Release (found: ${writers//$'\n'/ })"
  else
    job_block "${rel}" "${writers}" | awk '
      /uses: softprops\/action-gh-release/ { up = 1 }
      up && /^          draft: true$/ { draft = 1 }
      up && /-F draft=false/ { published = 1 }
      END { exit !(draft && published) }' \
      || err "G8: ${writers} must upload with draft: true and only then publish (-F draft=false)"
  fi

  roots="$(awk '
    /^jobs:/ { j = 1; next }
    j && /^  [A-Za-z0-9_-]+:[[:space:]]*$/ { if (k != "" && !n) print k; k = $1; sub(/:$/, "", k); n = 0; next }
    j && /^    needs:/ { n = 1 }
    END { if (k != "" && !n) print k }' "${rel}")"
  [[ -n "${roots}" ]] || err "G12: release-build.yml has no job that needs no other"
  for key in ${roots}; do
    # One step: the tag-only condition, the predecessors and the check; and
    # nothing in the job lets a red one pass.
    job_block "${rel}" "${key}" | awk '
      function done_step() { if (cond && pick && check) ok = 1; cond = pick = check = 0 }
      /^      - / { done_step() }
      /^        if: github\.ref_type == .tag.$/ { cond = 1 }
      /launch-gate-previous-apk\.sh predecessors --previous-of "\$\{GITHUB_REF_NAME\}"/ { pick = 1 }
      /check_upgrade_fixture_present\.sh/ { check = 1 }
      /continue-on-error:/ { lenient = 1 }
      END { done_step(); exit !(ok && !lenient) }' \
      || err "G12: ${key} needs no job, so it must run check_upgrade_fixture_present.sh on the predecessors of the tag, in a step with if: github.ref_type == 'tag', and never continue on error"
  done
  ! grep -Eq '^    if:.*(always|failure|cancelled)\(\)' "${rel}" \
    || err "G12: a job's if: runs it past a failed need, so past the fixture check"
  for key in ${roots}; do
    job_block "${rel}" "${key}" | gated_step '^        run: python3 -I scripts/ci/dependency_audit\.py full$' '' \
      || err "G15: ${key} needs no job, so it must run python3 -I scripts/ci/dependency_audit.py full as a whole step, with no if: and never continuing on error"
  done

  local suite step phase cmd n
  suite="$(job_block "${rc}" haven-core-suite)"
  for phase in peers run; do
    # shellcheck disable=SC2016 # workflow text, expanded by the workflow's shell
    cmd='bash ../scripts/ci/mixed_version_exchange.sh '"${phase}"' "${RUNNER_TEMP}/release-peers" 2>&1 | tee -a "${RUNNER_TEMP}/haven-core-suite-cargo-test.log"'
    step="$(steps_with "mixed_version_exchange\\.sh ${phase} " <<<"${suite}")"
    n="$(grep -c $'^\035$' <<<"${step}" || true)"
    if [[ "${n}" != 1 ]]; then
      err "G13: rust-check.yml haven-core-suite must run mixed_version_exchange.sh ${phase} in exactly one step (found ${n})"
      continue
    fi
    step="${step%$'\n\035'}"
    [[ "$(run_body <<<"${step}")" == "set -o pipefail"$'\n'"${cmd}" ]] \
      || err "G13: the mixed_version_exchange.sh ${phase} step's run must be exactly: set -o pipefail, then ${cmd}"
    ! grep -Eq '^      (- |  )(if|continue-on-error):' <<<"${step}" \
      || err "G13: the mixed_version_exchange.sh ${phase} step must be neither conditional nor continue-on-error"
  done
  awk '
    /^[[:space:]]*#/ { next }
    /mixed_version_exchange\.sh peers / && !p { p = NR }
    /mixed_version_exchange\.sh run / && !r { r = NR }
    /--sink rust-test="\$\{RUNNER_TEMP\}\/haven-core-suite-cargo-test\.log"/ && !s { s = NR }
    END { exit !(p && r && s && p < r && r < s) }' <<<"${suite}" \
    || err "G13: haven-core-suite must build the release peers, then run the exchange, then scan the transcript"

  [[ "$(grep -E '^[[:space:]]*readonly[[:space:]]+BASELINE_TAG=' "${ios_runner}")" == "readonly BASELINE_TAG='v0.1.19'" ]] \
    && [[ "$(grep -cE '(^|[^#[:alnum:]_])BASELINE_TAG=' "${ios_runner}")" == 1 ]] \
    || err "G14: run-launch-gate-ios.sh must pin its baseline in exactly one line, readonly BASELINE_TAG='v0.1.19'"
  awk '
    /^main\(\) \{/ { m = 1; next }
    m && /^}/ { m = 0 }
    m && /^[[:space:]]+leg_upgrade baseline "\$\{BASELINE_TAG\}" / { n++ }
    END { exit n != 1 }' "${ios_runner}" \
    || err "G14: run-launch-gate-ios.sh main() must run leg_upgrade baseline from BASELINE_TAG once"

  awk '
    /^[[:space:]]*#/ { next }
    /^main\(\) \{/ { m = 1 }
    m && /^}/ { m = 0 }
    m && /leg_upgrade/ { legs++; if (prev !~ /^[[:space:]]+reopen_egress_between_legs \|\| return 3$/) bad = 1 }
    /reopen_egress_between_legs/ && $0 != "reopen_egress_between_legs() {" { opens++ }
    NF { prev = $0 }
    END { exit !(legs && opens == legs && !bad) }' "${ios_runner}" \
    || err "G17: run-launch-gate-ios.sh main() must run reopen_egress_between_legs || return 3 directly before each leg_upgrade, and nothing else may call it"

  (( errs == 0 )) || return 1
  echo "release launch gates wired (G1-G18)"
}

self_test() {
  local tmp ran=0 rc
  tmp="$(mktemp -d)"; trap 'rm -rf "${tmp}"' RETURN
  fresh() {
    rm -rf "${tmp}/r"; mkdir -p "${tmp}/r/.github/workflows" "${tmp}/r/scripts/ci"
    cp "${REPO_ROOT}"/.github/workflows/*.yml "${tmp}/r/.github/workflows/"
    cp "${REPO_ROOT}/${VERDICT_REL}" "${tmp}/r/${VERDICT_REL}"
    cp "${REPO_ROOT}/${SDK_CHECK_REL}" "${tmp}/r/${SDK_CHECK_REL}"
    mkdir -p "${tmp}/r/$(dirname "${IOS_RUNNER_REL}")"
    cp "${REPO_ROOT}/${IOS_RUNNER_REL}" "${tmp}/r/${IOS_RUNNER_REL}"
  }
  expect() { # <label> <want rc> <file rel> <sed program or ''>
    fresh
    [[ -z "$4" ]] || sed -i -E "$4" "${tmp}/r/$3"
    rc=0; check "${tmp}/r" >/dev/null 2>&1 || rc=$?
    [[ "${rc}" == "$2" ]] || { echo "self-test FAIL: ${1}: rc ${rc}, want $2" >&2; return 1; }
    ran=$((ran + 1))
  }
  expect "the tree as committed" 0 "${RELEASE_REL}" ''
  expect "publish no longer needs the gate" 1 "${RELEASE_REL}" 's/needs: \[android, android-launch-gate, ios-launch-gate\]/needs: [android, ios-launch-gate]/'
  expect "publish skips the digest check" 1 "${RELEASE_REL}" '/needs\.android-launch-gate\.outputs\.tested_sha256/d'
  expect "the gate tests another artifact" 1 "${RELEASE_REL}" 's/candidate_artifact: haven-release-android/candidate_artifact: something-else/'
  expect "zapstore runs off the build" 1 "${RELEASE_REL}" 's/needs: \[publish\]$/needs: [android]/'
  expect "TestFlight no longer waits for iOS" 1 "${RELEASE_REL}" 's/needs: \[gate, ios-launch-gate\]/needs: [gate]/'
  expect "the IPA load check is dropped" 1 "${RELEASE_REL}" '/check_ios_app_loadable\.sh/d'
  expect "ci.yml drops the iOS gate" 1 "${CI_REL}" '/uses: \.\/\.github\/workflows\/launch-gate-ios\.yml/d'
  expect "ci.yml drops the Android gate" 1 "${CI_REL}" '/uses: \.\/\.github\/workflows\/launch-gate-android\.yml/d'
  expect "the simulator build is attached untested" 1 "${RELEASE_REL}" 's/needs: \[android, android-launch-gate, ios-launch-gate\]/needs: [android, android-launch-gate]/'
  expect "the release is created published" 1 "${RELEASE_REL}" '/^          draft: true$/d'
  expect "the draft is never published" 1 "${RELEASE_REL}" 's/-F draft=false/-F draft=true/'
  expect "a second job writes the release" 1 "${RELEASE_REL}" 's/^(      - name: Skipped \(no Zapstore secret\))$/      - uses: softprops\/action-gh-release@v2\n\1/'
  expect "the verdict gate drops iOS" 1 "${VERDICT_REL}" 's/ launch-gate-ios\.yml\)/)/'
  expect "the IPA load check is commented out" 1 "${RELEASE_REL}" 's/^        run: (bash \.\.\/scripts\/ci\/check_ios_app_loadable\.sh .*)$/        # run: \1/'
  expect "the IPA SDK check is dropped" 1 "${RELEASE_REL}" '/check_ios_app_sdk\.sh/d'
  expect "the IPA SDK check is commented out" 1 "${RELEASE_REL}" 's/^        run: (bash \.\.\/scripts\/ci\/check_ios_app_sdk\.sh .*)$/        # run: \1/'
  expect "the IPA SDK check runs after the upload" 1 "${RELEASE_REL}" '/check_ios_app_sdk\.sh/d; s/^(        run: bundle exec fastlane ios upload)$/\1\n      - run: bash ..\/scripts\/ci\/check_ios_app_sdk.sh late/'
  expect "the gate's SDK check is dropped" 1 "${LAUNCH_GATE_IOS_REL}" '/check_ios_app_sdk\.sh/d'
  expect "the gate's SDK check is commented out" 1 "${LAUNCH_GATE_IOS_REL}" 's/^        run: (bash scripts\/ci\/check_ios_app_sdk\.sh .*)$/        # run: \1/'
  expect "the gate runs on another image" 1 "${LAUNCH_GATE_IOS_REL}" 's/^    runs-on: xcode-27$/    runs-on: macos-26/'
  expect "the gate selects another Xcode" 1 "${LAUNCH_GATE_IOS_REL}" "s/xcode-version: latest-stable/xcode-version: '27.0'/"
  expect "TestFlight stops selecting Xcode" 1 "${RELEASE_REL}" '/xcode-version: latest-stable/d'
  expect "an iOS lane runs on another image" 1 ".github/workflows/e2e-ios.yml" 's/^    runs-on: xcode-27 /    runs-on: macos-latest /'
  expect "an iOS compile check selects no Xcode" 1 "${IOS_BUILD_REL}" '/maxim-lobanov\/setup-xcode@/d'
  expect "an iOS compile check builds before it selects Xcode" 1 "${IOS_BUILD_REL}" 's/^(      - name: Select Xcode)$/      - run: cargo check --target aarch64-apple-ios\n\1/'
  expect "the SDK floor rises above the runner's Xcode" 1 "${SDK_CHECK_REL}" 's/^readonly IOS_SDK_FLOOR=[0-9]+$/readonly IOS_SDK_FLOOR=28/'
  expect "the gate drops the app's XCTest bundle" 1 "${LAUNCH_GATE_IOS_REL}" '/-only-testing:RunnerTests/d'
  expect "an XCTest run with no test case passes" 1 "${LAUNCH_GATE_IOS_REL}" '/RunnerTests ran no test case/d'
  expect "the XCTest step is continue-on-error" 1 "${LAUNCH_GATE_IOS_REL}" 's/^(        if: .*steps\.sim\.outcome == .success. && steps\.drive\.outcome != .skipped. \}\})$/\1\n        continue-on-error: true/'
  expect "the XCTest step never runs" 1 "${LAUNCH_GATE_IOS_REL}" 's/^        if: .*steps\.sim\.outcome == .success. && steps\.drive\.outcome != .skipped. \}\}$/        if: ${{ false }}/'
  expect "a failed test case exits 0" 1 "${LAUNCH_GATE_IOS_REL}" '/echo "::error::RunnerTests failed /{n;s/exit 1/exit 0/}'
  expect "a run with no test case exits 0" 1 "${LAUNCH_GATE_IOS_REL}" '/echo "::error::RunnerTests ran no test case"/{n;s/exit 1/exit 0/}'
  expect "a failed run is never tested for" 1 "${LAUNCH_GATE_IOS_REL}" 's/^(          )if \[\[ "\$\{BUILD_OUTCOME\}" .* then$/\1if false; then/'
  expect "a failed build is never tested for" 1 "${LAUNCH_GATE_IOS_REL}" 's/"\$\{BUILD_OUTCOME\}" != success \|\| //'
  expect "the report reads no run outcome" 1 "${LAUNCH_GATE_IOS_REL}" 's/^(          RUN_OUTCOME: ).*/\1success/'
  expect "the report leaves the build transcript out" 1 "${LAUNCH_GATE_IOS_REL}" 's/ "\$\{out\}\/build\.out" "\$\{out\}\/test\.out"/ "${out}\/test.out"/'
  expect "the report is skipped when the build fails" 1 "${LAUNCH_GATE_IOS_REL}" '/name: Report the app.s XCTest bundle/{n;s/.*/        if: $\{\{ success() \}\}/}'
  expect "the report is continue-on-error" 1 "${LAUNCH_GATE_IOS_REL}" '/name: Report the app.s XCTest bundle/{n;s/$/\n        continue-on-error: true/}'
  expect "the report runs without set -e" 1 "${LAUNCH_GATE_IOS_REL}" '/name: Report the app.s XCTest bundle/,/set -euo pipefail/{/set -euo pipefail/d}'
  expect "the XCTest build compiles every simulator arch" 1 "${LAUNCH_GATE_IOS_REL}" 's/ARCHS=arm64 ONLY_ACTIVE_ARCH=YES (COMPILER_INDEX_STORE_ENABLE=NO\))/\1/'
  expect "the XCTest build's failure is swallowed" 1 "${LAUNCH_GATE_IOS_REL}" 's/(>"\$\{RUNNER_TEMP\}\/runner-tests-out\/build\.out" 2>&1)$/\1 || true/'
  expect "the XCTest run is skipped after a good build" 1 "${LAUNCH_GATE_IOS_REL}" "s/^(        if: .*)steps\.runner-tests-build\.outcome == .success. \}\}$/\1false }}/"
  expect "the XCTest run is continue-on-error" 1 "${LAUNCH_GATE_IOS_REL}" 's/^(        if: .*steps\.runner-tests-build\.outcome == .success. \}\})$/\1\n        continue-on-error: true/'
  expect "the XCTest build prints its raw transcript" 1 "${LAUNCH_GATE_IOS_REL}" 's/^(            >"\$\{RUNNER_TEMP\}\/runner-tests-out\/build\.out" 2>&1)$/\1\n          cat "${RUNNER_TEMP}\/runner-tests-out\/build.out"/'
  expect "the XCTest run prints its raw transcript" 1 "${LAUNCH_GATE_IOS_REL}" 's/^(            >"\$\{RUNNER_TEMP\}\/runner-tests-out\/test\.out" 2>&1)$/\1\n          tail -n 50 "${RUNNER_TEMP}\/runner-tests-out\/test.out"/'
  expect "the XCTest build comes after the drive" 1 "${LAUNCH_GATE_IOS_REL}" '/^      - name: Build the app.s XCTest bundle$/,/build\.out" 2>&1$/{H;d}; /^          command: bash tooling\/e2e\/ci\/run-launch-gate-ios\.sh /G'
  expect "no checkpoint after the XCTest build" 1 "${LAUNCH_GATE_IOS_REL}" '/ios_sim_checkpoint "/d'
  expect "the checkpoint comes before the XCTest build" 1 "${LAUNCH_GATE_IOS_REL}" '/^      - name: Boot the simulator again if it died$/,/ios_sim_checkpoint "/d; s/^(      - name: Build the app.s XCTest bundle)$/      - name: Boot the simulator again if it died\n        if: ${{ !cancelled() \&\& steps.sim.outcome == '"'success'"' }}\n        run: |\n          set -euo pipefail\n          ios_sim_checkpoint "${UDID}"\n\1/'
  expect "the checkpoint is continue-on-error" 1 "${LAUNCH_GATE_IOS_REL}" '/^      - name: Boot the simulator again if it died$/s/$/\n        continue-on-error: true/'
  expect "a failed XCTest build skips the drive" 1 "${LAUNCH_GATE_IOS_REL}" '/^        id: drive$/{n;d}'
  expect "the XCTest run tests a build of its own" 1 "${LAUNCH_GATE_IOS_REL}" 's/xcodebuild test-without-building -workspace/xcodebuild test -workspace/'
  expect "a run with no passed case is never tested for" 1 "${LAUNCH_GATE_IOS_REL}" 's/if \(\( passed == 0 \)\); then/if false; then/'
  expect "xcodebuild's failure is swallowed" 1 "${LAUNCH_GATE_IOS_REL}" 's/(>"\$\{RUNNER_TEMP\}\/runner-tests-out\/test\.out" 2>&1)$/\1 || true/'
  expect "the XCTest step runs after an upload" 1 "${LAUNCH_GATE_IOS_REL}" 's/^(      - name: Run the app.s XCTest bundle)$/      - uses: actions\/upload-artifact@v6\n\1/'
  expect "the passed count is forged" 1 "${LAUNCH_GATE_IOS_REL}" 's/^(          passed=).*/\1"1"/'
  expect "the failed count is forged" 1 "${LAUNCH_GATE_IOS_REL}" 's/^(          failed=).*/\1"0"/'
  expect "the XCTest summary is printed unscanned" 1 "${LAUNCH_GATE_IOS_REL}" '/--sink diag="\$\{summary\}"/d; /bash tooling\/e2e\/ci\/scan-logs\.sh --manifest-dir \/tmp\/haven-soak\/needles \\$/d'
  expect "the XCTest summary is printed before its scan" 1 "${LAUNCH_GATE_IOS_REL}" '/^          cat "\$\{summary\}"$/d; s/^(          bash tooling\/e2e\/ci\/scan-logs\.sh --manifest-dir \/tmp\/haven-soak\/needles \\)$/          cat "${summary}"\n\1/'
  expect "the XCTest summary's scan cannot fail the step" 1 "${LAUNCH_GATE_IOS_REL}" 's/(--sink diag="\$\{summary\}" --report \/tmp\/ios-logscan\/runner-tests\.ndjson)$/\1 || true/'
  expect "the XCTest scan reads another file" 1 "${LAUNCH_GATE_IOS_REL}" 's/--sink diag="\$\{summary\}"/--sink diag=\/dev\/null/'
  expect "the XCTest summary is written after its scan" 1 "${LAUNCH_GATE_IOS_REL}" '/^          printf .RunnerTests: build /{h;d}; /--report \/tmp\/ios-logscan\/runner-tests\.ndjson$/G'
  expect "the XCTest step runs without set -e" 1 "${LAUNCH_GATE_IOS_REL}" '/name: Run the app.s XCTest bundle/,/set -euo pipefail/{/set -euo pipefail/d}'
  expect "the IPA load check only echoes" 1 "${RELEASE_REL}" 's/^(        run: )(bash \.\.\/scripts\/ci\/check_ios_app_loadable\.sh .*)$/\1echo \2/'
  expect "the IPA load check's failure is ignored" 1 "${RELEASE_REL}" 's/^(        run: bash \.\.\/scripts\/ci\/check_ios_app_loadable\.sh .*)$/\1 || true/'
  expect "the IPA load check is continue-on-error" 1 "${RELEASE_REL}" 's/^(        run: bash \.\.\/scripts\/ci\/check_ios_app_loadable\.sh .*)$/        continue-on-error: true\n\1/'
  expect "the IPA SDK check only echoes" 1 "${RELEASE_REL}" 's/^(        run: )(bash \.\.\/scripts\/ci\/check_ios_app_sdk\.sh .*)$/\1echo \2/'
  expect "the IPA SDK check's failure is ignored" 1 "${RELEASE_REL}" 's/^(        run: bash \.\.\/scripts\/ci\/check_ios_app_sdk\.sh .*)$/\1 || true/'
  expect "the IPA SDK check is skipped" 1 "${RELEASE_REL}" 's/^(        run: bash \.\.\/scripts\/ci\/check_ios_app_sdk\.sh .*)$/        if: false\n\1/'
  expect "the gate's SDK check's failure is ignored" 1 "${LAUNCH_GATE_IOS_REL}" 's/^(        run: bash scripts\/ci\/check_ios_app_sdk\.sh .*)$/\1 || true/'
  expect "the gate's SDK check is continue-on-error" 1 "${LAUNCH_GATE_IOS_REL}" 's/^(        run: bash scripts\/ci\/check_ios_app_sdk\.sh .*)$/        continue-on-error: true\n\1/'
  expect "ios-build drops its SDK check" 1 "${IOS_BUILD_REL}" '/check_ios_app_sdk\.sh/d'
  expect "ios-build's SDK check's failure is ignored" 1 "${IOS_BUILD_REL}" 's/^(        run: bash \.\.\/scripts\/ci\/check_ios_app_sdk\.sh .*)$/\1 || true/'
  expect "ios-build's SDK check is skipped" 1 "${IOS_BUILD_REL}" 's/^(        run: bash \.\.\/scripts\/ci\/check_ios_app_sdk\.sh .*)$/        if: false\n\1/'
  expect "ios-build moves off the TestFlight runner" 1 "${IOS_BUILD_REL}" 's/^    runs-on: .*/    runs-on: macos-latest/'
  expect "ios-build builds no iOS app" 1 "${IOS_BUILD_REL}" 's/^(        run: )flutter build ios .*$/\1true/'
  expect "ios-build drops its SQLCipher probe" 1 "${IOS_BUILD_REL}" '/check_sqlcipher_logger_omitted\.sh/d'
  expect "ios-build's SQLCipher probe reads no build" 1 "${IOS_BUILD_REL}" 's/(check_sqlcipher_logger_omitted\.sh) build.*$/\1/'
  expect "ios-build's SQLCipher probe is skipped" 1 "${IOS_BUILD_REL}" 's/^(        run: bash \.\.\/scripts\/ci\/check_sqlcipher_logger_omitted\.sh .*)$/        if: false\n\1/'
  expect "the macOS compile check is dropped" 1 "${IOS_BUILD_REL}" '/^        run: cargo check --target aarch64-apple-darwin$/d'
  expect "the iOS compile check is dropped" 1 "${IOS_BUILD_REL}" '/^        run: cargo check --target aarch64-apple-ios$/d'
  expect "the iOS compile check checks macOS again" 1 "${IOS_BUILD_REL}" 's/(cargo check --target aarch64-apple-)ios$/\1darwin/'
  expect "the macOS compile check runs on main only" 1 "${IOS_BUILD_REL}" '/^      - name: Check macOS /,/run:/s/!cancelled\(\)/github.ref == "refs\/heads\/main"/'
  expect "the iOS compile check compiles haven-core" 1 "${IOS_BUILD_REL}" '/^      - name: Check iOS /,/run:/s/haven\/rust_builder/haven-core/'
  expect "ios-build's SDK check's failure is ignored on a folded line" 1 "${IOS_BUILD_REL}" 's/^(        run: bash \.\.\/scripts\/ci\/check_ios_app_sdk\.sh .*)$/\1\n\n          || true/'
  expect "the macOS compile check's failure is ignored on a folded line" 1 "${IOS_BUILD_REL}" 's/^(        run: cargo check --target aarch64-apple-darwin)$/\1\n         || true/'
  expect "the iOS compile check continues on error" 1 "${IOS_BUILD_REL}" 's/^(        run: cargo check --target aarch64-apple-ios)$/        continue-on-error: true\n\1/'
  expect "the upgrade-fixture step is dropped" 1 "${RELEASE_REL}" '/- name: Require the previous release.s upgrade fixture/,/check_upgrade_fixture_present\.sh/d'
  expect "the upgrade-fixture step runs on a dispatch too" 1 "${RELEASE_REL}" '/Require the previous release.s upgrade fixture/,/check_upgrade_fixture_present/{/if: github\.ref_type/d}'
  expect "the upgrade-fixture step is handed a fixed tag" 1 "${RELEASE_REL}" 's/--previous-of "\$\{GITHUB_REF_NAME\}"/--previous-of v0.1.19/'
  expect "the upgrade-fixture step continues on error" 1 "${RELEASE_REL}" '/Require the previous release.s upgrade fixture/,/check_upgrade_fixture_present/{s/^(        if: github\.ref_type == .tag.)$/\1\n        continue-on-error: true/}'
  expect "android no longer waits for the gate job" 1 "${RELEASE_REL}" '0,/^    needs: \[gate\]$/{/^    needs: \[gate\]$/d}'
  expect "a job runs past a failed need" 1 "${RELEASE_REL}" 's/^    if: github\.ref_type == .tag.$/    if: always()/'
  expect "the mixed-version exchange is dropped" 1 "${RUST_CHECK_REL}" '/- name: Mixed-version exchange/,/mixed_version_exchange\.sh run /d'
  expect "the release peer is never built" 1 "${RUST_CHECK_REL}" '/- name: Build the release peer$/,/mixed_version_exchange\.sh peers /d'
  expect "the exchange continues on error" 1 "${RUST_CHECK_REL}" 's/^(      - name: Mixed-version exchange)$/\1\n        continue-on-error: true/'
  expect "the peer step is skipped" 1 "${RUST_CHECK_REL}" 's/^(      - name: Build the release peer)$/\1\n        if: false/'
  expect "the exchange's failure is swallowed" 1 "${RUST_CHECK_REL}" 's/(mixed_version_exchange\.sh run .*)$/\1 || true/'
  expect "the exchange runs without pipefail" 1 "${RUST_CHECK_REL}" '/- name: Mixed-version exchange/,/mixed_version_exchange\.sh run /{/set -o pipefail/d}'
  expect "the exchange writes a transcript nothing scans" 1 "${RUST_CHECK_REL}" 's/(mixed_version_exchange\.sh run .*)haven-core-suite-cargo-test\.log"$/\1other.log"/'
  expect "the scan reads another transcript" 1 "${RUST_CHECK_REL}" 's/--sink rust-test="\$\{RUNNER_TEMP\}\/haven-core-suite-cargo-test\.log"/--sink rust-test="${RUNNER_TEMP}\/elsewhere.log"/'
  expect "the exchange runs after the scan" 1 "${RUST_CHECK_REL}" '/^      - name: Mixed-version exchange$/,/mixed_version_exchange\.sh run /{H;d}; /--sink rust-test="\$\{RUNNER_TEMP\}\/haven-core-suite-cargo-test\.log"$/G'
  expect "the iOS baseline is re-pinned" 1 "${IOS_RUNNER_REL}" "s/^readonly BASELINE_TAG='v0\.1\.19'$/readonly BASELINE_TAG='v0.1.20'/"
  expect "the iOS baseline pin is dropped" 1 "${IOS_RUNNER_REL}" '/^readonly BASELINE_TAG=/d'
  expect "the iOS baseline is overridden later" 1 "${IOS_RUNNER_REL}" "s/^(readonly PF_ANCHOR=.*)$/\1\nBASELINE_TAG='v0.1.20'/"
  expect "the iOS baseline yields to the environment" 1 "${IOS_RUNNER_REL}" "s/^readonly BASELINE_TAG='v0\.1\.19'$/readonly BASELINE_TAG=\"\$\{HAVEN_BASELINE:-v0.1.19\}\"/"
  expect "the iOS baseline leg is commented out" 1 "${IOS_RUNNER_REL}" 's/^(    )(leg_upgrade baseline )/\1# \2/'
  expect "the iOS baseline leg is dropped" 1 "${IOS_RUNNER_REL}" '/^    leg_upgrade baseline /d'
  expect "the block stays shut before the upgrade leg" 1 "${IOS_RUNNER_REL}" '/^    reopen_egress_between_legs /{N;s/.*\n(    leg_upgrade upgrade )/\1/}'
  expect "the block opens inside the upgrade leg" 1 "${IOS_RUNNER_REL}" '/^    reopen_egress_between_legs /{N;s/.*\n(    leg_upgrade baseline )/\1/}; s/^(  note "leg \$\{leg\}-source: PASS .*)$/\1\n  reopen_egress_between_legs || return 3/'
  expect "the block opens after the upgrade leg" 1 "${IOS_RUNNER_REL}" '/^    reopen_egress_between_legs /{N;s/^(.*)\n(    leg_upgrade upgrade .*)$/\2\n\1/}'
  expect "a leg opens the block as well as main()" 1 "${IOS_RUNNER_REL}" 's/^(  note "leg \$\{leg\}-source: PASS .*)$/\1\n  reopen_egress_between_legs || return 3/'
  expect "an opening's failure is swallowed" 1 "${IOS_RUNNER_REL}" 's/^(    reopen_egress_between_legs \|\| )return 3$/\1true/'
  expect "the release's dependency audit is dropped" 1 "${RELEASE_REL}" '/- name: Refuse to release with any dependency finding/,/dependency_audit\.py full$/d'
  expect "the release's dependency audit runs on a tag only" 1 "${RELEASE_REL}" 's/^(      - name: Refuse to release with any dependency finding)$/\1\n        if: github.ref_type != .tag./'
  expect "the release's dependency audit continues on error" 1 "${RELEASE_REL}" 's/^(      - name: Refuse to release with any dependency finding)$/\1\n        continue-on-error: true/'
  expect "the release's dependency audit's failure is swallowed" 1 "${RELEASE_REL}" 's/^(        run: python3 -I scripts\/ci\/dependency_audit\.py full)$/\1 || true/'
  expect "the release's dependency audit's failure is swallowed on a folded line" 1 "${RELEASE_REL}" 's/^(        run: python3 -I scripts\/ci\/dependency_audit\.py full)$/\1\n          || true/'
  expect "the release's dependency audit judges a change only" 1 "${RELEASE_REL}" 's/dependency_audit\.py full$/dependency_audit.py change HEAD~1/'
  expect "the archive's native-pin check is dropped" 1 "${RELEASE_REL}" '/check_ios_native_pinned\.py/d'
  expect "the archive's native-pin check is commented out" 1 "${RELEASE_REL}" 's/^        run: (python3 -I \.\.\/scripts\/ci\/check_ios_native_pinned\.py .*)$/        # run: \1/'
  expect "the archive's native-pin check runs after the upload" 1 "${RELEASE_REL}" '/check_ios_native_pinned\.py/d; s/^(        run: bundle exec fastlane ios upload)$/\1\n      - run: python3 -I ..\/scripts\/ci\/check_ios_native_pinned.py build\/ios\/SourcePackages/'
  expect "the archive's native-pin check's failure is ignored" 1 "${RELEASE_REL}" 's/^(        run: python3 -I \.\.\/scripts\/ci\/check_ios_native_pinned\.py .*)$/\1 || true/'
  expect "the archive's native-pin check is skipped" 1 "${RELEASE_REL}" 's/^(        run: python3 -I \.\.\/scripts\/ci\/check_ios_native_pinned\.py .*)$/        if: false\n\1/'
  expect "the archive's native-pin check reads another directory" 1 "${RELEASE_REL}" 's/(check_ios_native_pinned\.py )build\/ios\/SourcePackages$/\1build\/ios\/Elsewhere/'
  expect "the gate's native-pin check is dropped" 1 "${LAUNCH_GATE_IOS_REL}" '/check_ios_native_pinned\.py/d'
  expect "the gate's native-pin check is continue-on-error" 1 "${LAUNCH_GATE_IOS_REL}" 's/^(        run: python3 -I scripts\/ci\/check_ios_native_pinned\.py .*)$/        continue-on-error: true\n\1/'
  expect "the gate's native-pin check reads another directory" 1 "${LAUNCH_GATE_IOS_REL}" 's/(check_ios_native_pinned\.py )haven\/build\/ios\/SourcePackages$/\1build\/ios\/SourcePackages/'
  expect "the gate's native-pin check runs after the launch" 1 "${LAUNCH_GATE_IOS_REL}" '/check_ios_native_pinned\.py/d; s/^(          command: bash tooling\/e2e\/ci\/run-launch-gate-ios\.sh .*)$/\1\n      - run: python3 -I scripts\/ci\/check_ios_native_pinned.py haven\/build\/ios\/SourcePackages/'
  expect "the gate's build clones its packages elsewhere" 1 "${LAUNCH_GATE_IOS_REL}" 's/-clonedSourcePackagesDirPath "\$\{PWD\}\/\.\.\/build\/ios\/SourcePackages"/-clonedSourcePackagesDirPath "${RUNNER_TEMP}\/spm"/'
  expect "the gate's build drops its clone directory" 1 "${LAUNCH_GATE_IOS_REL}" '/-clonedSourcePackagesDirPath/d'
  expect "the archive's native-pin check names a shell" 1 "${RELEASE_REL}" 's/^(        run: python3 -I \.\.\/scripts\/ci\/check_ios_native_pinned\.py .*)$/        shell: true {0}\n\1/'
  expect "the gate's native-pin check names a shell" 1 "${LAUNCH_GATE_IOS_REL}" 's/^(        run: python3 -I scripts\/ci\/check_ios_native_pinned\.py .*)$/        shell: true {0}\n\1/'
  expect "a second candidate build clones nowhere" 1 "${LAUNCH_GATE_IOS_REL}" 's/^(            SYMROOT="\$\{PWD\}\/\.\.\/build\/ios" build\))$/\1\n          (cd ios \&\& xcodebuild -workspace Runner.xcworkspace -scheme Runner build)/'
  expect "a candidate build spelled otherwise clones nowhere" 1 "${LAUNCH_GATE_IOS_REL}" 's/^(            SYMROOT="\$\{PWD\}\/\.\.\/build\/ios" build\))$/\1\n          xcodebuild -workspace ios\/Runner.xcworkspace -scheme Runner build/'
  expect "the candidate is named by a step that built nothing" 1 "${LAUNCH_GATE_IOS_REL}" 's/^(          app="\$\{RUNNER_TEMP\}\/candidate\/Runner\.app")$/      - name: Name the candidate\n        working-directory: haven\n        run: |\n\1/'
  expect "the peer is built after the exchange" 1 "${RUST_CHECK_REL}" '/^      - name: Build the release peer$/,/mixed_version_exchange\.sh peers /{H;d}; /mixed_version_exchange\.sh run /G'
  # A mutation whose sed matches nothing leaves rc 0 and fails above; this
  # catches a case that stopped running at all.
  (( ran == SELF_TEST_MUTATIONS )) || { echo "self-test FAIL: ran ${ran} cases, pinned ${SELF_TEST_MUTATIONS}" >&2; return 1; }
  echo "self-test: ${ran} cases passed"
}

case "${1:-}" in
  --self-test) self_test ;;
  "") check "${REPO_ROOT}" ;;
  *) echo "usage: $0 [--self-test]" >&2; exit 2 ;;
esac
