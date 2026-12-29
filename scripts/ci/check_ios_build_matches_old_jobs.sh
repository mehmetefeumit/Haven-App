#!/usr/bin/env bash
# CI guard: while it runs beside them, the merged iOS build job says exactly
# what the two jobs it replaces say (docs/CI_RESTRUCTURE_PLAN.md §8.15).
#
# ios-build.yml repeats build-check.yml's `ios` and cross-check.yml's `apple`
# on one runner. A change to either old job that is not made to the new one, or
# the reverse, would let the old jobs go on a parity they no longer have. So
# what the new file must say is derived here from the live text of both, and
# compared whole: comments and blank lines aside, nothing in it may differ but
#
#   - the names of the workflow and the job, and the job's cap of 60 minutes;
#   - the Rust toolchain and the cargo cache are set up once, as `apple` does,
#     which must cover what `ios` sets up. `shared-key` is the name rust-cache
#     gives `apple`'s own entry, so no second copy of it is saved;
#   - the build's configuration pass runs first by itself, retried on a network
#     failure (B.5);
#   - the steps `apple` does not share with `ios` come last, and run whatever
#     became of the steps before them, as in a job of their own.
#
# It goes with the old jobs.
#
# Usage:
#   check_ios_build_matches_old_jobs.sh               the repository
#   check_ios_build_matches_old_jobs.sh --self-test   mutations of it
#
# Exit: 0 the new job is the two old ones, 1 it is not, 2 usage or a missing
# file.

set -euo pipefail
export LC_ALL=C

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
readonly BUILD=.github/workflows/build-check.yml
readonly CROSS=.github/workflows/cross-check.yml
readonly MERGED=.github/workflows/ios-build.yml

code() { grep -vE '^[[:space:]]*(#|$)' "$1"; }
preamble() { code "$1" | sed '/^name: /d; /^jobs:$/q'; }
job() { # <workflow> <job key>
  code "$1" | awk -v k="  $2:" '/^jobs:$/ { j = 1; next } j && /^  [^ ]/ { on = ($0 == k); next } j && on'
}

# expected <root> — ios-build.yml as the two old jobs make it, without comments.
expected() {
  local root="$1"
  diff <(preamble "${root}/${BUILD}") <(preamble "${root}/${CROSS}") >&2 \
    || { echo "the two old workflows differ before their jobs" >&2; return 1; }
  echo "name: iOS Build"
  preamble "${root}/${BUILD}"
  echo "  ios-build:"
  awk '
    function fail(why) { print why > "/dev/stderr"; bad = 1 }
    # The part of a step from the input <from> up to <to>, without either.
    function part(t, from, to) { sub(".*\n +" from ":[ |]*", "", t); sub("\n +" to ":.*", "", t); return t }
    function covers(all, some,   a, s, i, has) {
      split(all, a, /[ ,\n]+/); for (i in a) has[a[i]] = 1
      split(some, s, /[ ,\n]+/); for (i in s) if (!(s[i] in has)) return 0
      return 1
    }
    # A step the old jobs both have, equal in both but for what <re> matches.
    function same(a, b, re, nm) {
      if (re != "") { sub(re, "\n", a); sub(re, "\n", b) }
      if (a != b) fail("the two old jobs set up \"" nm "\" differently, so one setup cannot stand for both")
    }
    FNR == 1 { f++ }
    !steps[f] && $0 == "    steps:" { steps[f] = 1; next }
    !steps[f] && /^    (name|timeout-minutes): / { if (f == 1) head = head (/name/ ? "    name: Device build and Apple cross-check" : "    timeout-minutes: 60") "\n"; next }
    !steps[f] { if (f == 1) head = head $0 "\n"; bare[f] = bare[f] $0 "\n"; next }
    /^      - / { n[f]++; nm = $0; sub(/^      - name: /, "", nm); name[f, n[f]] = nm; at[f, nm] = n[f] }
    { step[f, n[f]] = step[f, n[f]] $0 "\n" }
    END {
      sub(/    defaults:\n      run:\n        working-directory: haven\n/, "", bare[1])
      if (bare[1] == "" || bare[1] != bare[2]) fail("the two old jobs run in different environments")
      out = head "    steps:\n"
      for (i = 1; i <= n[1]; i++) {
        nm = name[1, i]; t = step[1, i]
        if ((2, nm) in at) {
          u = step[2, at[2, nm]]; delete step[2, at[2, nm]]
          if (nm == "Setup Rust") {
            same(t, u, "\n +targets: [^\n]*\n", nm)
            if (!covers(part(u, "targets", "none"), part(t, "targets", "none"))) fail("cross-check.yml sets up fewer Rust targets than the iOS build needs")
            t = u
          } else if (nm == "Cache cargo") {
            same(t, u, "\n +workspaces: .*\n +key: [^\n]*\n", nm)
            if (!covers(part(u, "workspaces", "key"), part(t, "workspaces", "key"))) fail("cross-check.yml caches fewer workspaces than the iOS build does")
            if (!match(u, /\n +key: [^\n]*/)) fail("cross-check.yml names no cache key")
            c = substr(u, RSTART, RLENGTH); sub(/key:/, "shared-key:", c)
            t = substr(u, 1, RSTART - 1) c "-apple" substr(u, RSTART + RLENGTH)
          } else same(t, u, "", nm)
        }
        if (nm == "Build iOS") {
          c = t; sub(/.*\n        run: /, "", c); sub(/\n.*/, "", c)
          out = out "      - name: Configure the iOS build\n        run: bash ../scripts/ci/retry_on_network_failure.sh -- " c " --config-only\n"
          built = 1
        }
        out = out t
      }
      if (!built) fail("build-check.yml has no step \"Build iOS\"")
      for (i = 1; i <= n[2]; i++) if ((2, i) in step) {
        t = step[2, i]; own++
        if (t !~ /\n        working-directory: /) fail("\"" name[2, i] "\" names no directory, and the merged job'\''s default is not the old one'\''s")
        sub(/\n/, "\n        if: ${{ !cancelled() }}\n", t)
        out = out t
      }
      if (!own) fail("cross-check.yml has no Apple step of its own")
      printf "%s", out
      exit bad
    }' <(job "${root}/${BUILD}" ios) <(job "${root}/${CROSS}" apple)
}

check() { # <root>
  local root="$1" f want
  for f in "${BUILD}" "${CROSS}" "${MERGED}"; do
    [[ -r "${root}/${f}" ]] || { echo "check_ios_build_matches_old_jobs.sh: ${f} is missing" >&2; return 2; }
  done
  want="$(expected "${root}")" || { echo "FAIL: what ${MERGED} must say cannot be derived (above)" >&2; return 1; }
  diff -u --label "the two old jobs" --label "${MERGED}" <(printf '%s\n' "${want}") <(code "${root}/${MERGED}") >&2 \
    || { echo "FAIL: ${MERGED} is not the two old jobs; make the change in both places" >&2; return 1; }
}

self_test() { # <dir>
  local tmp="$1" cases=0 failures=0 name want file mutation got f
  readonly CASES=31
  # case_of <name> <0 passes, 1 fails>: judges the tree in ${tmp}/m
  case_of() {
    got=0
    check "${tmp}/m" >/dev/null 2>&1 || got=$?
    cases=$(( cases + 1 ))
    [[ "${got}" == "$2" ]] && return
    failures=$(( failures + 1 ))
    echo "self-test FAILED: $1 (rc ${got}, wanted $2)" >&2
  }
  fresh() {
    rm -rf "${tmp:?}/m"; mkdir -p "${tmp}/m/.github/workflows"
    for f in "${BUILD}" "${CROSS}" "${MERGED}"; do cp "${REPO_ROOT}/${f}" "${tmp}/m/${f}"; done
  }
  mutate() { # <workflow file> <sed program>; a mutation that changes nothing is a failure
    f="${tmp}/m/.github/workflows/$1"
    sed -E "$2" "${f}" > "${tmp}/mutated"
    ! cmp -s "${f}" "${tmp}/mutated" || { echo "self-test FAILED: '$2' changes nothing in $1" >&2; failures=$(( failures + 1 )); }
    mv "${tmp}/mutated" "${f}"
  }

  fresh; case_of "the repository passes" 0
  while IFS='|' read -r name want file mutation; do
    fresh; mutate "${file}" "${mutation}"; case_of "${name}" "${want}"
  done <<'ROWS'
a comment of the new job|0|ios-build.yml|s/^( *)# Security Rule 15.*/\1# Changed./
a comment and a cap of an old job|0|build-check.yml|s/^( *)# (The slowest|A hang).*/\1# Changed./; s/^    timeout-minutes: 45$/    timeout-minutes: 50/
another job of an old workflow|0|cross-check.yml|s/x86_64-pc-windows-msvc/aarch64-pc-windows-msvc/
the new job drops the SDK check|1|ios-build.yml|/check_ios_app_sdk/d
the new job drops the logger probe|1|ios-build.yml|/name: Probe the iOS/,/run:/d
the new job drops the native-pins check|1|ios-build.yml|/name: Check the iOS build's native/,/run:/d
the new job drops the macOS check|1|ios-build.yml|/name: Check macOS/,/run:/d
the new job drops the iOS check|1|ios-build.yml|/name: Check iOS /,/run:/d
the new job's cross-check may fail|1|ios-build.yml|s/(cargo check --target aarch64-apple-darwin)/\1 || true/
the new job's cross-check stops at a red build|1|ios-build.yml|/!cancelled/d
the new job's build is conditional|1|ios-build.yml|s/^(      - name: Build iOS)$/\1\n        if: github.event_name == 'push'/
the new job's build is a release one|1|ios-build.yml|s/--debug --no-codesign$/--release --no-codesign/
the new job configures without the retry|1|ios-build.yml|s/bash .*retry_on_network_failure.sh -- //
the new job configures another build|1|ios-build.yml|s/--debug --no-codesign --config-only/--config-only/
the new job continues on error|1|ios-build.yml|s/^(    runs-on: .*)$/\1\n    continue-on-error: true/
the new job has an environment of its own|1|ios-build.yml|s/^(    runs-on: .*)$/\1\n    env:\n      RUSTFLAGS: -Awarnings/
the new workflow has a second job|1|ios-build.yml|$s/$/\n  other:\n    runs-on: ubuntu-latest/
the new job saves a cache entry of its own|1|ios-build.yml|s/shared-key: .*/key: ios-build-xcode27/
the new job loses the darwin target|1|ios-build.yml|s/aarch64-apple-darwin, //
the old build gains a flag|1|build-check.yml|s/^(        run: flutter build ios .*)$/\1 --verbose/
the old build gains a step|1|build-check.yml|$s/$/\n      - name: Another check\n        run: "true"/
the old build needs another Rust target|1|build-check.yml|s/^(          targets: aarch64-apple-ios)$/\1, x86_64-apple-ios/
the old build caches another workspace|1|build-check.yml|/^  ios:/,$s/workspaces: haven-core/workspaces: tooling/
the old build is renamed|1|build-check.yml|s/name: Build iOS$/name: Build the app/
the old cross-check gains a flag|1|cross-check.yml|s/(cargo check --target aarch64-apple-ios)/\1 --all-features/
the old cross-check moves to another Rust|1|cross-check.yml|0,/toolchain: stable/s/toolchain: stable/toolchain: beta/
the old cross-check moves to another runner|1|cross-check.yml|s/runs-on: xcode-27/runs-on: macos-latest/
the old cross-check names no directory|1|cross-check.yml|0,/working-directory:/{/working-directory:/d}
ROWS
  fresh
  mutate build-check.yml 's/^(        run: flutter build ios .*)$/\1 --verbose/'
  mutate ios-build.yml 's/^(        run: .*flutter build ios --debug --no-codesign)/\1 --verbose/'
  case_of "a change made to the old build and the new passes" 0
  fresh; rm "${tmp}/m/${MERGED}"; case_of "a missing workflow is rc 2" 2

  if (( failures > 0 || cases != CASES )); then
    echo "check_ios_build_matches_old_jobs.sh: self-test FAILED (${failures} failed, ${cases} of ${CASES} cases ran)" >&2
    return 1
  fi
  echo "check_ios_build_matches_old_jobs.sh: self-test passed (${cases}/${cases})."
}

case "${1:-}" in
  "")
    check "${REPO_ROOT}" || exit
    echo "check_ios_build_matches_old_jobs.sh: OK — ios-build.yml runs what build-check.yml's ios and cross-check.yml's apple run."
    ;;
  --self-test)
    TMP="$(mktemp -d)"
    trap 'rm -rf "${TMP:?}"' EXIT
    self_test "${TMP}"
    ;;
  *) echo "usage: $0 [--self-test]" >&2; exit 2 ;;
esac
