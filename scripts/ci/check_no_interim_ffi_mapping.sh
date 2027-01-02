#!/usr/bin/env bash
# CI guard: no bridge call answers in the interim.
#
# While the bridge's generated files wait for their one regeneration, a call
# whose exported surface has no word for what the core says answers in a word
# it has (`interim_ffi_mapping`, `haven/rust_builder/src/api.rs`). Each such
# body, in that module or beside its wire, carries one fixed marker. This guard
# is red while one is left, on purpose: the regeneration that gives the surface
# its words deletes them all, and no release is cut before it.
#
# A flat ban, comments included: the marker lives in comments.
#
# Pure grep, no toolchain.
#
# Usage:
#   bash scripts/ci/check_no_interim_ffi_mapping.sh
#   bash scripts/ci/check_no_interim_ffi_mapping.sh --self-test
#
# Exit codes:
#   0  no interim body is left (or the self-test passed)
#   1  one is left (or the self-test failed)
#   2  a scanned root is missing (misconfiguration)

set -euo pipefail

REPO_ROOT="${REPO_ROOT_OVERRIDE:-$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)}"
readonly -a SCAN_ROOTS=(haven/rust_builder/src haven-core/src haven/lib haven/test haven/integration_test)
readonly -a TOKENS=(INTERIM-FFI-MAPPING interim_ffi_mapping)

# How many fixtures the self-test runs. Pinned, because a fixture that stops
# running is the one way a deleted check reports success.
readonly SELF_TEST_FIXTURES=12

run_check() {
  local root token hits rc=0
  local -a patterns=()
  for root in "${SCAN_ROOTS[@]}"; do
    [[ -d "${REPO_ROOT}/${root}" ]] || { echo "ERROR: ${REPO_ROOT}/${root} not found" >&2; return 2; }
  done
  for token in "${TOKENS[@]}"; do patterns+=(-e "${token}"); done
  hits="$(cd "${REPO_ROOT}" && grep -rnF "${patterns[@]}" "${SCAN_ROOTS[@]}")" || rc=$?
  if (( rc > 1 )); then
    echo "ERROR: the scanned roots could not be read" >&2
    return 2
  fi
  if [[ -n "${hits}" ]]; then
    printf '%s\n' "${hits}" >&2
    printf '\033[1;31m[check_no_interim_ffi_mapping] FAIL:\033[0m a bridge call above still answers in the interim: regenerate the bridge with the words it lacks and delete the body and its marker.\n' >&2
    return 1
  fi
  printf '\033[1;34m[check_no_interim_ffi_mapping]\033[0m OK: no bridge call answers in the interim (%d roots).\n' "${#SCAN_ROOTS[@]}"
}

self_test() {
  local tmp fails=0 checked=0 t token r i=0
  tmp="$(mktemp -d)"
  # shellcheck disable=SC2064
  trap "rm -rf '${tmp}'" RETURN

  _tree() { # <tree>
    local dir
    for dir in "${SCAN_ROOTS[@]}"; do
      mkdir -p "$1/${dir}/src"
      printf '// Kept in the interim between two reads.\nfn answer() {}\n' >"$1/${dir}/src/clean.rs"
    done
  }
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

  echo "check_no_interim_ffi_mapping.sh --self-test"
  t="${tmp}/ok"; _tree "${t}"
  _case "a tree with no interim body passes (the word 'interim' alone is none)" 0 "${t}"

  for r in "${SCAN_ROOTS[@]}"; do
    for token in "${TOKENS[@]}"; do
      i=$(( i + 1 ))
      t="${tmp}/plant-${i}"; _tree "${t}"
      printf '    /// %s: planted.\n' "${token}" >"${t}/${r}/src/planted.rs"
      _case "'${token}' in ${r} fails" 1 "${t}"
    done
  done

  t="${tmp}/missing"; _tree "${t}"; rm -r "${t}/haven/rust_builder/src"
  _case "a missing root is a misconfiguration" 2 "${t}"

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
