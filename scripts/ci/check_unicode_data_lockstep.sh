#!/usr/bin/env bash
# CI guard: every Cargo root resolves the Unicode data haven-core does.
#
# haven-core's invisible-character table (src/directory/invisible.rs) is
# enumerated by hand from one Unicode release, and
# `the_table_is_re_enumerated_when_the_unicode_data_moves` fails when
# unicode-normalization or unicode-segmentation ships a newer one. That test
# compiles against haven-core's own Cargo.lock only. haven/rust_builder — the
# resolution that SHIPS — and the tooling roots each carry their own lockfile,
# so a bump there moves the app's or a lane's Unicode data while the table and
# its test still see the old release: Dependabot's patch-updates pull request
# of 2026-11-28 moved unicode-normalization 0.1.25 -> 0.1.26 (Unicode 17 -> 18)
# in four roots and left haven-core alone, and CI was green on it.
#
# For each crate below, haven-core must resolve exactly one (version, source)
# pair, and every other tracked Cargo.lock that contains the crate must resolve
# only that pair. Roots are every Cargo.lock git tracks, so a new root is held
# without editing this file. Version alone would pass a git fork of the same
# number, so the source is compared too. Pure awk over the lockfile text.
#
# Usage:
#   bash scripts/ci/check_unicode_data_lockstep.sh
#   bash scripts/ci/check_unicode_data_lockstep.sh --self-test
#
# Exit codes:
#   0  every root agrees with haven-core (or the self-test passed)
#   1  a root diverges, or haven-core resolves a crate twice (or the self-test
#      failed)
#   2  haven-core's lockfile is missing or untracked, or it no longer resolves
#      a crate below (the table's test lost its reference: change this guard
#      with it)

set -euo pipefail

REPO_ROOT="${REPO_ROOT_OVERRIDE:-$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)}"
readonly CORE_LOCK='haven-core/Cargo.lock'
readonly -a CRATES=(unicode-normalization unicode-segmentation)

# Pinned, because a fixture that stops running is the one way a deleted check
# reports success.
readonly SELF_TEST_FIXTURES=12

log() {
  printf '\033[1;34m[check_unicode_data_lockstep]\033[0m %s\n' "$*"
}

# The distinct `version source` pairs a lockfile resolves for one crate. Only
# [[package]] blocks count: `[[patch.unused]]` carries the same keys.
entries() { # <lockfile> <crate>
  awk -v c="$2" '
    function flush() { if (pkg && n == c) print v " " s }
    /^\[/ { flush(); pkg = ($0 == "[[package]]"); n = ""; v = ""; s = "path"; next }
    pkg && /^name = /    { n = $3; gsub(/"/, "", n) }
    pkg && /^version = / { v = $3; gsub(/"/, "", v) }
    pkg && /^source = /  { s = $3; gsub(/"/, "", s) }
    END { flush() }
  ' "$1" | sort -u
}

run_check() {
  local -a locks=()
  local lock
  while IFS= read -r -d '' lock; do locks+=("${lock}"); done \
    < <(git -C "${REPO_ROOT}" ls-files -z -- ':(glob)**/Cargo.lock')
  [[ " ${locks[*]} " == *" ${CORE_LOCK} "* && -f "${REPO_ROOT}/${CORE_LOCK}" ]] \
    || { echo "ERROR: ${CORE_LOCK} is missing or not tracked" >&2; return 2; }

  local -a violations=()
  local crate core_e e n
  for crate in "${CRATES[@]}"; do
    core_e="$(entries "${REPO_ROOT}/${CORE_LOCK}" "${crate}")"
    n="$(grep -c . <<<"${core_e}" || true)"
    if (( n == 0 )); then
      echo "ERROR: ${CORE_LOCK} no longer resolves ${crate}; the invisible-table test and this guard move together" >&2
      return 2
    fi
    if (( n > 1 )); then
      violations+=("${CORE_LOCK}: ${crate} resolves ${n} (version, source) pairs: ${core_e//$'\n'/; }")
      continue
    fi
    for lock in "${locks[@]}"; do
      [[ "${lock}" != "${CORE_LOCK}" ]] || continue
      while read -r e; do
        [[ -z "${e}" || "${e}" == "${core_e}" ]] \
          || violations+=("${lock}: ${crate} ${e}, but ${CORE_LOCK} resolves ${core_e}")
      done <<<"$(entries "${REPO_ROOT}/${lock}" "${crate}")"
    done
  done

  if (( ${#violations[@]} > 0 )); then
    printf '  %s\n' "${violations[@]}" >&2
    printf '\033[1;31m[check_unicode_data_lockstep] FAIL:\033[0m a Cargo root resolves Unicode data haven-core does not. Move unicode-normalization/unicode-segmentation in every root at once, haven-core included, and re-derive the table in haven-core/src/directory/invisible.rs in the same change.\n' >&2
    return 1
  fi
  log "OK: ${#locks[@]} tracked Cargo.lock file(s) resolve ${CRATES[*]} as ${CORE_LOCK} does."
}

# ---------------------------------------------------------------------------
# Self-test. Each fixture is a git tree of lockfiles run through the real entry
# point, so root discovery, the parser and the comparison are exercised
# together. The skew fixture is the 2026-11-28 pull request's shape.
# ---------------------------------------------------------------------------
self_test() {
  local tmp fails=0 checked=0
  tmp="$(mktemp -d)"
  # shellcheck disable=SC2064
  trap "rm -rf '${tmp}'" RETURN

  local REG='registry+https://github.com/rust-lang/crates.io-index'
  local FORK='git+https://github.com/someone/unicode-normalization?rev=0000000#0000000'
  local -a TODAY=("unicode-normalization|0.1.25|${REG}" "unicode-segmentation|1.13.3|${REG}" "serde|1.0.228|${REG}")

  # _lock <tree> <root> <name|version|source>... — `path` writes no source line.
  _lock() {
    local file="$1/$2/Cargo.lock" spec name version source; shift 2
    mkdir -p "$(dirname "${file}")"
    printf '# This file is automatically @generated by Cargo.\nversion = 4\n' >"${file}"
    for spec in "$@"; do
      IFS='|' read -r name version source <<<"${spec}"
      printf '\n[[package]]\nname = "%s"\nversion = "%s"\n' "${name}" "${version}" >>"${file}"
      [[ "${source}" == path ]] || printf 'source = "%s"\n' "${source}" >>"${file}"
    done
  }
  # A tree whose shipped and tooling roots all resolve TODAY.
  _tree() { # <tree>
    local r
    for r in haven-core haven/rust_builder tooling/soak tooling/logscan tooling/e2e/local-relay; do
      _lock "$1" "${r}" "haven-core|0.1.0|path" "${TODAY[@]}"
    done
    _lock "$1" tooling/e2e/local-blossom "serde|1.0.228|${REG}"
  }
  _track() { git -C "$1" init -q && git -C "$1" add -A; }

  _case() { # _case <label> <want-rc> <tree>
    local label="$1" want="$2" got=0
    checked=$(( checked + 1 ))
    REPO_ROOT_OVERRIDE="$3" bash "${BASH_SOURCE[0]}" >/dev/null 2>&1 || got=$?
    if [[ "${got}" -eq "${want}" ]]; then
      printf '  \033[1;32mPASS\033[0m %s\n' "${label}"
    else
      printf '  \033[1;31mFAIL\033[0m %s (want rc=%d, got rc=%d)\n' "${label}" "${want}" "${got}" >&2
      fails=1
    fi
  }

  echo "check_unicode_data_lockstep.sh --self-test"
  local t

  t="${tmp}/today"; _tree "${t}"; _track "${t}"
  _case "every root on haven-core's Unicode data passes (a root without the crates included)" 0 "${t}"

  t="${tmp}/pr98"; _tree "${t}"
  _lock "${t}" haven/rust_builder "unicode-normalization|0.1.26|${REG}" "unicode-segmentation|1.13.3|${REG}"
  _track "${t}"
  _case "the shipped rust_builder on unicode-normalization 0.1.26 against haven-core's 0.1.25 fails" 1 "${t}"

  t="${tmp}/seg"; _tree "${t}"
  _lock "${t}" tooling/logscan "unicode-normalization|0.1.25|${REG}" "unicode-segmentation|1.14.0|${REG}"
  _track "${t}"
  _case "a tooling root on another unicode-segmentation fails" 1 "${t}"

  t="${tmp}/fork"; _tree "${t}"
  _lock "${t}" tooling/soak "unicode-normalization|0.1.25|${FORK}" "unicode-segmentation|1.13.3|${REG}"
  _track "${t}"
  _case "the same version from another source fails" 1 "${t}"

  t="${tmp}/twover"; _tree "${t}"
  _lock "${t}" tooling/soak "${TODAY[@]}" "unicode-normalization|0.1.26|${REG}"
  _track "${t}"
  _case "a root resolving haven-core's version and another one fails" 1 "${t}"

  t="${tmp}/core-twover"; _tree "${t}"
  _lock "${t}" haven-core "${TODAY[@]}" "unicode-segmentation|1.14.0|${REG}"
  _track "${t}"
  _case "haven-core resolving two unicode-segmentation versions fails" 1 "${t}"

  t="${tmp}/new-root"; _tree "${t}"
  _lock "${t}" tooling/new-tool "unicode-normalization|0.1.26|${REG}"
  _track "${t}"
  _case "a root no list names is found and held" 1 "${t}"

  t="${tmp}/untracked"; _tree "${t}"; _track "${t}"
  _lock "${t}" target/scratch "unicode-normalization|0.1.26|${REG}"
  _case "an untracked lockfile is not a root" 0 "${t}"

  t="${tmp}/patch-unused"; _tree "${t}"
  printf '\n[[patch.unused]]\nname = "unicode-normalization"\nversion = "0.1.26"\n' \
    >>"${t}/haven/rust_builder/Cargo.lock"
  _track "${t}"
  _case "an unused [patch] entry is not a resolution" 0 "${t}"

  t="${tmp}/other-crate"; _tree "${t}"
  _lock "${t}" tooling/soak "unicode-normalization|0.1.25|${REG}" "unicode-segmentation|1.13.3|${REG}" "serde|1.0.219|${REG}"
  _track "${t}"
  _case "another crate diverging between roots passes" 0 "${t}"

  t="${tmp}/core-gone"; _tree "${t}"
  _lock "${t}" haven-core "unicode-normalization|0.1.25|${REG}"
  _track "${t}"
  _case "haven-core no longer resolving unicode-segmentation is a misconfiguration" 2 "${t}"

  t="${tmp}/no-core"; _tree "${t}"; rm "${t}/haven-core/Cargo.lock"; _track "${t}"
  _case "a missing haven-core lockfile is a misconfiguration" 2 "${t}"

  if (( fails )); then
    echo "self-test: FAILED" >&2
    return 1
  fi
  if (( checked != SELF_TEST_FIXTURES )); then
    echo "self-test: ran ${checked} fixture(s), expected exactly ${SELF_TEST_FIXTURES}. A fixture was added or removed without moving the pin — the one way a deleted fixture reports success." >&2
    return 1
  fi
  echo "self-test: OK (${checked}/${SELF_TEST_FIXTURES} fixtures)"
}

case "${1:-}" in
  --self-test) self_test ;;
  '') run_check ;;
  *) echo "usage: $(basename "$0") [--self-test]" >&2; exit 2 ;;
esac
