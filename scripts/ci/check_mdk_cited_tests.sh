#!/usr/bin/env bash
# CI guard: every MDK test Haven cites as the proof of what MDK does is still a
# test at the pinned rev.
#
# A mechanism of MDK's that Haven rests on is proved by MDK's own suite, which
# Haven's CI does not run. What Haven can hold is that the proof it names
# exists: scripts/ci/mdk_cited_tests.txt lists each one by file and function,
# and this guard finds, in MDK's sources at the pinned rev, a function of that
# name under a `#[test]` or `#[tokio::test]` attribute and no `ignore`. A test
# renamed, moved, ignored or left only in a comment fails: read what it became,
# and whether the sentence that cites it still holds, before moving the line.
#
# It needs the sources cargo resolved, so it is enforced in rust-check.yml's
# soak-tooling job; its self-test runs with the guards.
#
# Usage:
#   check_mdk_cited_tests.sh              # check the list against the pin
#   check_mdk_cited_tests.sh --self-test
#
# Exit codes: 0 pass; 1 a listed test is not a running test there; 2 misuse, no
# checkout at the pinned rev, or a list that is missing, empty or malformed.

set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
readonly HERE
# shellcheck source=scripts/ci/lib/pinned_checkout.sh
. "${HERE}/lib/pinned_checkout.sh"
readonly LIST="${HERE}/mdk_cited_tests.txt"
readonly SELF_TEST_FIXTURES=15

# is_running_test <file> <name>
is_running_test() {
  awk -v want="$2" '
    function flush() { test = 0; ignored = 0 }
    {
      t = $0
      # Block comments, opened and closed at any place on a line.
      while (1) {
        if (block) { if (!(p = index(t, "*/"))) { t = ""; break } t = substr(t, p + 2); block = 0 }
        if (!(p = index(t, "/*"))) break
        rest = substr(t, p + 2); t = substr(t, 1, p - 1)
        if ((q = index(rest, "*/"))) t = t " " substr(rest, q + 2); else { block = 1; break }
      }
      sub(/^[[:space:]]+/, "", t)
      if (t == "" || t ~ /^\/\//) next
      # An attribute may run over lines: read it until its bracket closes.
      if (attr != "" || t ~ /^#\[/) {
        attr = attr " " t
        o = attr; opens = gsub(/\[/, "", o); c = attr; closes = gsub(/\]/, "", c)
        if (opens > closes) next
        if (attr ~ /#\[(tokio::)?test[](]/) test = 1
        if (attr ~ /(^|[^A-Za-z0-9_])ignore([^A-Za-z0-9_]|$)/) ignored = 1
        inline = attr; attr = ""
        if (inline ~ /\][[:space:]]*$/) next
        t = inline; sub(/^.*\][[:space:]]*/, "", t)
      }
      if (match(t, /^(pub(\([a-z]+\))? )?(async )?fn [A-Za-z0-9_]+/)) {
        name = substr(t, RSTART, RLENGTH); sub(/^.*fn /, "", name)
        if (name == want && test && !ignored) found = 1
      }
      flush()
    }
    END { exit !found }
  ' "$1"
}

check_list() { # check_list <list> <MDK repository>
  local list="$1" mdk="$2" file name extra n=0 fail=0
  if [[ ! -f "${list}" ]]; then
    echo "ERROR: ${list} is missing" >&2
    return 2
  fi
  while read -r file name extra; do
    [[ -z "${file}" || "${file}" == '#'* ]] && continue
    if [[ -z "${name}" || -n "${extra}" ]]; then
      echo "ERROR: a line of ${list##*/} is not '<file> <test>'" >&2
      return 2
    fi
    n=$((n + 1))
    if [[ ! -f "${mdk}/${file}" ]]; then
      echo "FAIL: ${file} is not in MDK at the pinned rev (cited for ${name})" >&2
      fail=1
    elif ! is_running_test "${mdk}/${file}" "${name}"; then
      echo "FAIL: ${name} is not a running test of ${file} at the pinned rev" >&2
      fail=1
    fi
  done <"${list}"
  if (( n == 0 )); then
    echo "ERROR: ${list##*/} lists no test, so nothing was checked" >&2
    return 2
  fi
  (( fail == 0 )) || return 1
  echo "OK: the ${n} MDK tests Haven cites run at the pinned rev."
}

run_check() {
  local mdk
  # shellcheck source=scripts/ci/mdk_pins.env
  . "${HERE}/mdk_pins.env"
  mdk="$(pinned_checkout mdk "${HAVEN_MDK_REV:-}")" || return 2
  check_list "${LIST}" "${mdk}"
}

self_test() {
  local tmp fails=0 checked=0
  tmp="$(mktemp -d)"
  # shellcheck disable=SC2064
  trap "rm -rf '${tmp}'" RETURN
  mkdir -p "${tmp}/mdk/crates/a/tests"
  _verdict() { # _verdict <label> <want> <got>
    checked=$((checked + 1))
    if [[ "$2" == "$3" ]]; then
      printf '  \033[1;32mPASS\033[0m %s\n' "$1"
    else
      printf '  \033[1;31mFAIL\033[0m %s (want rc=%s, got rc=%s)\n' "$1" "$2" "$3" >&2
      fails=1
    fi
  }
  # _case <label> <want-rc> <source> [list text]
  _case() {
    local got=0
    printf '%s\n' "$3" >"${tmp}/mdk/crates/a/tests/t.rs"
    printf '%s\n' "${4-crates/a/tests/t.rs a_commit_waits}" >"${tmp}/list"
    check_list "${tmp}/list" "${tmp}/mdk" >/dev/null 2>&1 || got=$?
    _verdict "$1" "$2" "${got}"
  }
  echo "check_mdk_cited_tests.sh --self-test"
  _case "a #[test] passes" 0 '#[test]
fn a_commit_waits() {}'
  _case "a #[tokio::test] over lines, with a comment below it, passes" 0 '#[tokio::test(
    flavor = "multi_thread"
)]
// Why it waits.
#[allow(clippy::too_many_lines)]
async fn a_commit_waits() {'
  _case "a renamed test FAILS" 1 '#[test]
fn a_commit_waits_longer() {}'
  _case "an ignored test FAILS" 1 '#[test]
#[ignore = "slow"]
fn a_commit_waits() {}'
  _case "a test ignored by a cfg_attr FAILS" 1 '#[cfg_attr(not(feature = "slow"), ignore)]
#[tokio::test]
async fn a_commit_waits() {}'
  _case "a name only in a comment FAILS" 1 '// #[test]
// fn a_commit_waits() {}
/// See `a_commit_waits`.
#[test]
fn another() {}'
  _case "a test inside a block comment FAILS" 1 '/*
#[test]
fn a_commit_waits() {}
*/'
  _case "a helper that is no test FAILS" 1 '#[test]
fn another() {}
fn a_commit_waits() {}'
  _case "a file that moved FAILS" 1 '#[test]
fn a_commit_waits() {}' 'crates/a/tests/gone.rs a_commit_waits'
  _case "one gone among two FAILS" 1 '#[test]
fn a_commit_waits() {}' 'crates/a/tests/t.rs a_commit_waits
crates/a/tests/t.rs a_commit_is_gone'
  _case "an empty list cannot be judged" 2 '' ''
  _case "a list of comments cannot be judged" 2 '' '# crates/a/tests/t.rs a_commit_waits'
  _case "a line without a name cannot be judged" 2 '' 'crates/a/tests/t.rs'
  local got=0
  check_list "${tmp}/none" "${tmp}/mdk" >/dev/null 2>&1 || got=$?
  _verdict "a missing list cannot be judged" 2 "${got}"
  got=0
  CARGO_HOME="${tmp}/cargo" run_check >/dev/null 2>&1 || got=$?
  _verdict "a missing checkout cannot be judged" 2 "${got}"

  if (( fails )); then echo "self-test: FAILED" >&2; return 1; fi
  if (( checked != SELF_TEST_FIXTURES )); then
    echo "self-test: ran ${checked} fixture(s), expected exactly ${SELF_TEST_FIXTURES}." >&2
    return 1
  fi
  echo "self-test: OK (${checked} fixtures)"
}

case "${1:-}" in
  --self-test) self_test ;;
  '') run_check ;;
  *) echo "usage: $(basename "$0") [--self-test]" >&2; exit 2 ;;
esac
