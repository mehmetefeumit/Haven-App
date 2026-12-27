#!/usr/bin/env bash
# CI guard: curve25519-dalek's AVX-512 backend (RUSTSEC-2026-0620) stays out of
# every Haven build.
#
# The AVX-512 backend can return a wrong point for a scalar multiplication on an
# attacker-chosen Edwards or Ristretto point; 5.1.0 fixes it, and no 4.x release
# does. The MDK v0.10.4 graph still resolves 4.1.3 (ed25519-dalek 2 and
# x25519-dalek 2 under the OpenMLS fork rev), so `haven-core/.cargo/audit.toml`
# ignores the advisory. That ignore is sound only while:
#
#   D1  every lockfile resolves curve25519-dalek as 4.x or >= 5.1. The ignore is
#       by advisory id, so without this a 5.0.x would be silenced too, and 5.0
#       selects the backend on stable from target features alone.
#   T1  no `rust-toolchain` / `rust-toolchain.toml` sits in the repository root,
#       `haven`, or any Cargo root or directory between it and the repository
#       root: rustup would build every cargo command run there with it.
#   T2  no build configuration (workflows, scripts, tooling, the Flutter
#       platform projects, cargokit.yaml, a `.cargo/config[.toml]` in any of
#       the T1 directories) selects a nightly toolchain,
#       sets RUSTC_BOOTSTRAP or passes `--cfg nightly`. 4.x compiles the
#       backend only under `cfg(nightly)`, which its build script sets only when
#       rustc reports the nightly channel, and its `#![feature]` gates refuse a
#       stable compiler unless RUSTC_BOOTSTRAP is set (src/backend/mod.rs,
#       src/lib.rs, build.rs of 4.1.3). Cargokit builds the shipped library with
#       `rustup run stable` unless cargokit.yaml names another toolchain.
#       Comments are scanned too, so prose in those paths (repo-guards.yml,
#       the workflow that runs this guard, included) must not name a token. A
#       toolchain reached through indirection (a matrix value, a repository
#       variable) is not seen.
#
# When 4.x leaves every lockfile, dependency_audit.py reports the stale ignore
# as a finding; this guard is deleted with it.
#
# Pure grep/awk, no toolchain.
#
# Usage:
#   bash scripts/ci/check_dalek_avx512_unreachable.sh
#   bash scripts/ci/check_dalek_avx512_unreachable.sh --self-test
#
# Exit codes:
#   0  unreachable (or the self-test passed)
#   1  a lockfile, toolchain file or build setting makes it reachable (or the
#      self-test failed)
#   2  a lockfile or scanned path is missing, or no curve25519-dalek was found
#      (parser rot, or the crate left the graph)

set -euo pipefail

REPO_ROOT="${REPO_ROOT_OVERRIDE:-$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)}"
readonly -a CARGO_ROOTS=(haven-core haven/rust_builder tooling/soak tooling/logscan tooling/e2e/local-relay
                         tooling/e2e/local-blossom)
readonly -a CONFIG_PATHS=(.github scripts tooling haven/rust_builder haven/android haven/ios)
# Case-insensitive. `--derive-run nightly` and `--profile nightly` (the soak
# schedule) are not toolchains and must not match.
readonly NIGHTLY_RE='rust-toolchain@nightly|toolchain["'"'"']?[[:space:]]*[:=][[:space:]]*["'"'"']?nightly|\+nightly|rustup[^;&|]*[[:space:]]nightly|rustc_bootstrap|--cfg["'"'"'=,[:space:]]*nightly'
readonly SELF="${BASH_SOURCE[0]##*/}"

# How many fixtures the self-test runs. Pinned, because a fixture that stops
# running is the one way a deleted check reports success.
readonly SELF_TEST_FIXTURES=18

log() {
  printf '\033[1;34m[check_dalek_avx512_unreachable]\033[0m %s\n' "$*"
}

# The version of every curve25519-dalek package block, one per line.
dalek_versions() { # <lockfile>
  awk '
    /^\[/ { pkg = ($0 == "[[package]]"); name = ""; next }
    pkg && /^name = / { name = $3; gsub(/"/, "", name) }
    pkg && name == "curve25519-dalek" && /^version = / { v = $3; gsub(/"/, "", v); print v }
  ' "$1"
}

run_check() {
  local root lock v dir hits found=0
  local -a violations=()
  for root in "${CARGO_ROOTS[@]}"; do
    lock="${REPO_ROOT}/${root}/Cargo.lock"
    [[ -f "${lock}" ]] || { echo "ERROR: ${lock} not found" >&2; return 2; }
    while read -r v; do
      [[ -n "${v}" ]] || continue
      found=$(( found + 1 ))
      local major="${v%%.*}" rest="${v#*.}"
      local minor="${rest%%.*}"
      [[ "${major}" == 4 ]] || (( major > 5 )) || (( major == 5 && minor >= 1 )) \
        || violations+=("D1 ${root}/Cargo.lock: curve25519-dalek ${v} — RUSTSEC-2026-0620 is fixed only in >= 5.1.0, and the audit.toml ignore's argument holds for 4.x alone")
    done < <(dalek_versions "${lock}")
  done
  if (( found == 0 )); then
    echo "ERROR: no curve25519-dalek in any of ${CARGO_ROOTS[*]} — the parser rotted, or the crate left the graph (then delete the RUSTSEC-2026-0620 ignore and this guard together)" >&2
    return 2
  fi

  local -A dirs=()
  for root in haven "${CARGO_ROOTS[@]}"; do
    dir="${root}"
    while [[ "${dir}" == */* ]]; do dirs["${dir}"]=1; dir="${dir%/*}"; done
    dirs["${dir}"]=1
  done
  dirs[.]=1
  local -a cargo_configs=()
  for dir in "${!dirs[@]}"; do
    for v in rust-toolchain rust-toolchain.toml; do
      [[ -e "${REPO_ROOT}/${dir}/${v}" ]] \
        && violations+=("T1 ${dir}/${v}: rustup builds every cargo command under this directory with the toolchain it names")
    done
    for v in .cargo/config .cargo/config.toml; do
      [[ -f "${REPO_ROOT}/${dir}/${v}" ]] && cargo_configs+=("${dir}/${v}")
    done
  done

  for dir in "${CONFIG_PATHS[@]}"; do
    [[ -e "${REPO_ROOT}/${dir}" ]] || { echo "ERROR: ${REPO_ROOT}/${dir} not found" >&2; return 2; }
  done
  hits="$(cd "${REPO_ROOT}" && grep -rniIE "${NIGHTLY_RE}" "${CONFIG_PATHS[@]}" "${cargo_configs[@]}" \
            --exclude="${SELF}" --exclude=Cargo.lock --exclude-dir=target --exclude-dir=build \
            --exclude-dir=.dart_tool --exclude-dir=Pods 2>/dev/null || true)"
  [[ -z "${hits}" ]] || violations+=("T2 a build setting selects a nightly toolchain, sets RUSTC_BOOTSTRAP or passes --cfg nightly — any of these compiles curve25519-dalek 4.x's AVX-512 backend:"$'\n'"${hits}")

  if (( ${#violations[@]} > 0 )); then
    printf '  %s\n' "${violations[@]}" >&2
    printf '\033[1;31m[check_dalek_avx512_unreachable] FAIL:\033[0m the RUSTSEC-2026-0620 ignore in haven-core/.cargo/audit.toml no longer holds.\n' >&2
    return 1
  fi
  log "OK: curve25519-dalek is 4.x on a stable compiler or >= 5.1 (${found} resolutions in ${#CARGO_ROOTS[@]} lockfiles); no toolchain file, no nightly selection."
}

# ---------------------------------------------------------------------------
# Self-test. The two package blocks are copied from haven-core/Cargo.lock.
# ---------------------------------------------------------------------------
self_test() {
  local tmp fails=0 checked=0
  tmp="$(mktemp -d)"
  # shellcheck disable=SC2064
  trap "rm -rf '${tmp}'" RETURN

  local OLD='[[package]]
name = "curve25519-dalek"
version = "4.1.3"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "97fb8b7c4503de7d6ae7b42ab72a5a59857b4c937ec27a3d4539dba95b5ab2be"'
  local NEW='[[package]]
name = "curve25519-dalek"
version = "5.1.0"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "94c1aa5a9b7626ed65ac0cf5ea9d4f1547af89017fbac20bd4de40022fff516f"'
  local DERIVE='[[package]]
name = "curve25519-dalek-derive"
version = "0.1.1"'

  _tree() { # <tree> — every root clean, every scanned path present
    local t="$1" r
    for r in "${CARGO_ROOTS[@]}"; do
      mkdir -p "${t}/${r}"
      printf 'version = 4\n\n%s\n\n%s\n\n%s\n' "${OLD}" "${NEW}" "${DERIVE}" >"${t}/${r}/Cargo.lock"
    done
    for r in "${CONFIG_PATHS[@]}"; do mkdir -p "${t}/${r}"; done
    printf '      - uses: dtolnay/rust-toolchain@stable\n      - run: bash run-soak-core.sh --profile nightly\n' \
      >"${t}/.github/ci.yml"
    printf '_run ok 2026-07-12T06:32:34Z --derive-run nightly s1\n' >"${t}/scripts/soak_seed.sh"
    printf 'cargo:\n  release:\n    extra_flags:\n      - --locked\n' >"${t}/haven/rust_builder/cargokit.yaml"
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
  _lock() { # <tree> <root> <version> — that root resolves only <version>
    printf 'version = 4\n\n%s\n' "${OLD/4.1.3/$3}" >"$1/$2/Cargo.lock"
  }

  echo "check_dalek_avx512_unreachable.sh --self-test"
  local t
  t="${tmp}/ok"; _tree "${t}"
  _case "4.1.3 beside 5.1.0, stable toolchains, soak's nightly profile: pass" 0 "${t}"

  t="${tmp}/v420"; _tree "${t}"; _lock "${t}" tooling/soak 4.2.0
  _case "D1: 4.2.0 (needs nightly and an explicit cfg) passes" 0 "${t}"

  t="${tmp}/v500"; _tree "${t}"; _lock "${t}" haven/rust_builder 5.0.0
  _case "D1: 5.0.0 in the shipped lockfile fails" 1 "${t}"

  t="${tmp}/v500rc"; _tree "${t}"; _lock "${t}" tooling/e2e/local-blossom 5.0.0-rc.1
  _case "D1: 5.0.0-rc.1 in the last root fails" 1 "${t}"

  t="${tmp}/v321"; _tree "${t}"; _lock "${t}" haven-core 3.2.1
  _case "D1: 3.2.1 fails" 1 "${t}"

  t="${tmp}/none"; _tree "${t}"
  for r in "${CARGO_ROOTS[@]}"; do printf 'version = 4\n\n%s\n' "${DERIVE}" >"${t}/${r}/Cargo.lock"; done
  _case "no curve25519-dalek anywhere is a misconfiguration, not a pass" 2 "${t}"

  t="${tmp}/tc-root"; _tree "${t}"; printf '[toolchain]\nchannel = "nightly"\n' >"${t}/rust-toolchain.toml"
  _case "T1: rust-toolchain.toml at the repository root fails" 1 "${t}"

  t="${tmp}/tc-parent"; _tree "${t}"; printf 'nightly\n' >"${t}/tooling/e2e/rust-toolchain"
  _case "T1: rust-toolchain between a Cargo root and the repository root fails" 1 "${t}"

  t="${tmp}/cargokit"; _tree "${t}"
  printf 'cargo:\n  release:\n    toolchain: nightly\n' >"${t}/haven/rust_builder/cargokit.yaml"
  _case "T2: cargokit.yaml naming the nightly toolchain fails" 1 "${t}"

  t="${tmp}/action"; _tree "${t}"; printf '      - uses: dtolnay/rust-toolchain@nightly\n' >"${t}/.github/x.yml"
  _case "T2: dtolnay/rust-toolchain@nightly fails" 1 "${t}"

  t="${tmp}/plus"; _tree "${t}"; printf 'cargo +nightly build --release\n' >"${t}/tooling/b.sh"
  _case "T2: cargo +nightly fails" 1 "${t}"

  t="${tmp}/bootstrap"; _tree "${t}"; printf '    env:\n      RUSTC_BOOTSTRAP: 1\n' >"${t}/.github/y.yml"
  _case "T2: RUSTC_BOOTSTRAP fails" 1 "${t}"

  t="${tmp}/cfg"; _tree "${t}"; mkdir -p "${t}/haven-core/.cargo"
  printf '[build]\nrustflags = ["--cfg", "nightly"]\n' >"${t}/haven-core/.cargo/config.toml"
  _case "T2: --cfg nightly in a Cargo root's .cargo/config.toml fails" 1 "${t}"

  t="${tmp}/rustup"; _tree "${t}"; printf 'rustup default nightly\n' >"${t}/haven/ios/build.sh"
  _case "T2: rustup default nightly fails" 1 "${t}"

  t="${tmp}/env"; _tree "${t}"; printf 'HAVEN_COVERAGE_RUST_TOOLCHAIN=nightly-2026-11-01\n' >"${t}/scripts/toolchain.env"
  _case "T2: a toolchain env pinned to a nightly fails" 1 "${t}"

  t="${tmp}/prose"; _tree "${t}"
  printf '#   A guard                           scripts/ci/check_x.sh\n#     selection, no RUSTC_BOOTSTRAP in any build setting.\n' \
    >"${t}/.github/repo-guards.yml"
  _case "T2: a token in a workflow's header comment fails (prose is not exempt)" 1 "${t}"

  # The scan reads the workflow that runs this guard, so its prose must not trip it.
  t="${tmp}/real-wiring"; _tree "${t}"
  cp "${REPO_ROOT}/.github/workflows/repo-guards.yml" "${t}/.github/repo-guards.yml" 2>/dev/null \
    || printf 'RUSTC_BOOTSTRAP: missing\n' >"${t}/.github/repo-guards.yml"
  _case "the real repo-guards.yml, verbatim, passes" 0 "${t}"

  t="${tmp}/no-path"; _tree "${t}"; rm -r "${t}/haven/android"
  _case "a missing scanned path is a misconfiguration" 2 "${t}"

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
