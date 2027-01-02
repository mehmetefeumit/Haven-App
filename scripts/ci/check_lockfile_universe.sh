#!/usr/bin/env bash
# CI guard: one MLS universe across every Cargo root that builds haven-core.
#
# haven-core, haven/rust_builder (the graph that SHIPS) and tooling/soak (the
# graph the soak rig tests) each carry their own Cargo.lock, and nothing in
# cargo makes them agree. Two openmls builds in one binary are two type graphs
# that still compile; a shipped root that lost a `[patch]` quietly builds a
# different SQLCipher than the one tested. The step this replaces (soak job,
# rust-check.yml) compared VERSIONS parsed from `cargo tree`, and version alone
# cannot see either trap: a git openmls and a crates.io release can report the
# same version, and so do the patched libsqlite3-sys and the registry one. This
# compares the full `(version, source)` pair, straight from the lockfile text —
# no cargo, no network.
#
# For every crate in the universe U below:
#   1. haven-core resolves at most one (version, source) pair;
#   2. each dependent root resolves at most one, and it is one haven-core has;
#   3. the MDK crates, and anything else resolved from the MDK repository,
#      carry exactly HAVEN_MDK_SOURCE; the openmls crates carry
#      HAVEN_OPENMLS_SOURCE, the nostr crates HAVEN_NOSTR_SOURCE and
#      async-utility HAVEN_ASYNC_UTILITY_SOURCE;
#   4. libsqlite3-sys is present in all three with HAVEN_LIBSQLITE3_VERSION and
#      HAVEN_LIBSQLITE3_SOURCE;
#   5. no root resolves anything from a git source other than those five and
#      HAVEN_HAX_SOURCE, the hax commit the `hax-lib-macros` patch names.
# The pins live in scripts/ci/mdk_pins.env. A path dependency has no `source`
# line and is recorded as `path`. Which crates must be PRESENT is
# check_mdk_supply_chain.sh's question, not this one's.
#
# Usage:
#   bash scripts/ci/check_lockfile_universe.sh
#   bash scripts/ci/check_lockfile_universe.sh --self-test
#
# Exit codes:
#   0  one universe (or the self-test passed)
#   1  a root diverges or a pin is broken (or the self-test failed)
#   2  a lockfile or the pin file is missing (misconfiguration)

set -euo pipefail

REPO_ROOT="${REPO_ROOT_OVERRIDE:-$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)}"
readonly CORE='haven-core'
readonly -a DEPENDENT_ROOTS=(haven/rust_builder tooling/soak)
readonly -a OPENMLS_CRATES=(openmls openmls_traits openmls_rust_crypto openmls_basic_credential
                            openmls_memory_storage openmls_serialization_helpers
                            openmls_libcrux_crypto openmls_sqlite_storage openmls_test)
readonly -a MDK_CRATES=(marmot-session cgka-engine cgka-traits storage-sqlite transport-nostr-peeler
                        transport-nostr-adapter)
# nostr-relay-pool and nostr-relay-builder are the crates.io 0.44 line's names
# for what nostr-sdk now holds; one coming back is a second nostr universe.
readonly -a NOSTR_CRATES=(nostr nostr-sdk nostr-database nostr-gossip nostr-memory
                          nostr-relay-pool nostr-relay-builder)
readonly -a UNIVERSE=("${OPENMLS_CRATES[@]}" "${MDK_CRATES[@]}" libsqlite3-sys rusqlite
                      "${NOSTR_CRATES[@]}" async-utility)
readonly MDK_REPO_PREFIX='git+https://github.com/marmot-protocol/mdk'

# How many fixtures the self-test runs. Pinned, because a fixture that stops
# running is the one way a deleted check reports success.
readonly SELF_TEST_FIXTURES=24

log() {
  printf '\033[1;34m[check_lockfile_universe]\033[0m %s\n' "$*"
}

# One `name<TAB>version<TAB>source` row per [[package]] block. Only package
# blocks count: `[[patch.unused]]` carries the same keys and is not resolved.
pairs() { # <lockfile>
  awk '
    function flush() { if (pkg && n != "") printf "%s\t%s\t%s\n", n, v, s }
    /^\[/ { flush(); pkg = ($0 == "[[package]]"); n = ""; v = ""; s = "path"; next }
    pkg && /^name = /    { n = $3; gsub(/"/, "", n) }
    pkg && /^version = / { v = $3; gsub(/"/, "", v) }
    pkg && /^source = /  { s = $3; gsub(/"/, "", s) }
    END { flush() }
  ' "$1"
}

# The distinct `version source` pairs one root resolves for one crate.
entries() { # <pairs-file> <crate>
  awk -F'\t' -v c="$2" '$1 == c { print $2 " " $3 }' "$1" | sort -u
}

run_check() {
  local pins="${REPO_ROOT}/scripts/ci/mdk_pins.env" root lock
  [[ -f "${pins}" ]] || { echo "ERROR: ${pins} not found" >&2; return 2; }
  # shellcheck source=mdk_pins.env
  source "${pins}"

  local tmp; tmp="$(mktemp -d)"
  # shellcheck disable=SC2064
  trap "rm -rf '${tmp}'" RETURN
  for root in "${CORE}" "${DEPENDENT_ROOTS[@]}"; do
    lock="${REPO_ROOT}/${root}/Cargo.lock"
    [[ -f "${lock}" ]] || { echo "ERROR: ${lock} not found" >&2; return 2; }
    pairs "${lock}" >"${tmp}/${root//\//_}"
  done

  local -a violations=()
  local crate core_e dep_e n pair want
  for crate in "${UNIVERSE[@]}"; do
    core_e="$(entries "${tmp}/${CORE}" "${crate}")"
    n="$(grep -c . <<<"${core_e}" || true)"
    (( n <= 1 )) || violations+=("${CORE}: ${crate} resolves ${n} (version, source) pairs: ${core_e//$'\n'/; }")
    for root in "${DEPENDENT_ROOTS[@]}"; do
      dep_e="$(entries "${tmp}/${root//\//_}" "${crate}")"
      [[ -n "${dep_e}" ]] || continue
      n="$(grep -c . <<<"${dep_e}")"
      if (( n > 1 )); then
        violations+=("${root}: ${crate} resolves ${n} (version, source) pairs: ${dep_e//$'\n'/; }")
        continue
      fi
      grep -qxF -- "${dep_e}" <<<"${core_e}" \
        || violations+=("${root}: ${crate} ${dep_e} is not what ${CORE} resolves (${core_e:-absent})")
    done
  done

  for root in "${CORE}" "${DEPENDENT_ROOTS[@]}"; do
    local f="${tmp}/${root//\//_}"
    for crate in "${MDK_CRATES[@]}"; do
      while read -r pair; do
        [[ -n "${pair}" ]] || continue
        [[ "${pair#* }" == "${HAVEN_MDK_SOURCE}" ]] \
          || violations+=("${root}: ${crate} resolves from '${pair#* }', not the pinned MDK source '${HAVEN_MDK_SOURCE}'")
      done <<<"$(entries "${f}" "${crate}")"
    done
    while IFS=$'\t' read -r crate _ want; do
      [[ "${want}" == "${HAVEN_MDK_SOURCE}" ]] \
        || violations+=("${root}: ${crate} resolves from MDK source '${want}', not the pinned '${HAVEN_MDK_SOURCE}'")
    done < <(awk -F'\t' -v p="${MDK_REPO_PREFIX}" 'index($3, p) == 1' "${f}")
    for crate in "${OPENMLS_CRATES[@]}"; do
      while read -r pair; do
        [[ -n "${pair}" ]] || continue
        [[ "${pair#* }" == "${HAVEN_OPENMLS_SOURCE}" ]] \
          || violations+=("${root}: ${crate} resolves from '${pair#* }', not the pinned openmls source '${HAVEN_OPENMLS_SOURCE}'")
      done <<<"$(entries "${f}" "${crate}")"
    done
    for crate in "${NOSTR_CRATES[@]}"; do
      while read -r pair; do
        [[ -n "${pair}" ]] || continue
        [[ "${pair#* }" == "${HAVEN_NOSTR_SOURCE}" ]] \
          || violations+=("${root}: ${crate} resolves from '${pair#* }', not the pinned nostr source '${HAVEN_NOSTR_SOURCE}'")
      done <<<"$(entries "${f}" "${crate}")"
    done
    while read -r pair; do
      [[ -n "${pair}" ]] || continue
      [[ "${pair#* }" == "${HAVEN_ASYNC_UTILITY_SOURCE}" ]] \
        || violations+=("${root}: async-utility resolves from '${pair#* }', not the pinned '${HAVEN_ASYNC_UTILITY_SOURCE}'")
    done <<<"$(entries "${f}" async-utility)"
    while IFS=$'\t' read -r crate _ want; do
      case "${want}" in
        "${HAVEN_MDK_SOURCE}"|"${HAVEN_OPENMLS_SOURCE}"|"${HAVEN_NOSTR_SOURCE}"|"${HAVEN_ASYNC_UTILITY_SOURCE}"|"${HAVEN_LIBSQLITE3_SOURCE}"|"${HAVEN_HAX_SOURCE}") ;;
        *) violations+=("${root}: ${crate} resolves from git source '${want}', which scripts/ci/mdk_pins.env does not pin") ;;
      esac
    done < <(awk -F'\t' 'index($3, "git+") == 1' "${f}")
    want="${HAVEN_LIBSQLITE3_VERSION} ${HAVEN_LIBSQLITE3_SOURCE}"
    [[ "$(entries "${f}" libsqlite3-sys)" == "${want}" ]] \
      || violations+=("${root}: libsqlite3-sys is '$(entries "${f}" libsqlite3-sys | tr '\n' ';')', not the pinned '${want}'")
  done

  if (( ${#violations[@]} > 0 )); then
    printf '  %s\n' "${violations[@]}" >&2
    printf '\033[1;31m[check_lockfile_universe] FAIL:\033[0m the Cargo roots that build haven-core do not resolve one MLS universe from the pinned sources (scripts/ci/mdk_pins.env). Re-lock the diverging root, or move the pin and every manifest together.\n' >&2
    return 1
  fi
  log "OK: ${CORE}, ${DEPENDENT_ROOTS[*]} resolve one (version, source) per universe crate, on the pinned sources."
}

# ---------------------------------------------------------------------------
# Self-test. Each fixture is a whole tree (three lockfiles and a pin file) run
# through the real entry point, so the parser, the pin loading and every check
# are exercised together. Plants (a)-(d) are the four ways the version-only
# step it replaces could pass while its title claimed "one source".
# ---------------------------------------------------------------------------
self_test() {
  local tmp fails=0 checked=0
  tmp="$(mktemp -d)"
  # shellcheck disable=SC2064
  trap "rm -rf '${tmp}'" RETURN

  local REG='registry+https://github.com/rust-lang/crates.io-index'
  local R0='e391adc133a9b60e420da7a0446f014a180ac8d2' R1='17ed88612429cab69d16886fd2660a4572bbfd75'
  local OMLS='git+https://github.com/openmls/openmls.git?rev=d8f4c85cd43e8ee62723e4ba1d28ec618dd90562#d8f4c85cd43e8ee62723e4ba1d28ec618dd90562'
  local SQLC='git+https://github.com/rusqlite/rusqlite.git?rev=0f1ab7393ae5d62d44a94a5a5107c00b23d4ed58#0f1ab7393ae5d62d44a94a5a5107c00b23d4ed58'
  local NOSTR='git+https://github.com/nostrdevkit/nostr?rev=4904ffb85f60178375a1dda659a61793f36f03b8#4904ffb85f60178375a1dda659a61793f36f03b8'
  local ASYNC='git+https://github.com/yukibtc/async-utility?rev=b323ae0c1c1424b78bf8bb8832b95e86771f1dee#b323ae0c1c1424b78bf8bb8832b95e86771f1dee'
  local HAX='git+https://github.com/cryspen/hax.git?rev=8f9cb576e58f6cc7e9ed249a7d4439b0f7ed0da7#8f9cb576e58f6cc7e9ed249a7d4439b0f7ed0da7'
  mdk() { printf '%s?rev=%s#%s' "${MDK_REPO_PREFIX}" "$1" "$1"; }

  # _lock <file> <name|version|source>... — `path` writes no source line.
  _lock() {
    local file="$1" spec name version source; shift
    mkdir -p "$(dirname "${file}")"
    printf '# This file is automatically @generated by Cargo.\nversion = 4\n' >"${file}"
    for spec in "$@"; do
      IFS='|' read -r name version source <<<"${spec}"
      printf '\n[[package]]\nname = "%s"\nversion = "%s"\n' "${name}" "${version}" >>"${file}"
      [[ "${source}" == path ]] || printf 'source = "%s"\n' "${source}" >>"${file}"
    done
  }
  _pins() { # <tree> <mdk-rev> <openmls-source> <sqlite-source> <sqlite-version> <nostr-source> <async-utility-source>
    mkdir -p "$1/scripts/ci"
    printf 'HAVEN_MDK_REV=%s\nHAVEN_MDK_SOURCE="%s?rev=${HAVEN_MDK_REV}#${HAVEN_MDK_REV}"\nHAVEN_OPENMLS_SOURCE="%s"\nHAVEN_LIBSQLITE3_SOURCE="%s"\nHAVEN_LIBSQLITE3_VERSION=%s\nHAVEN_NOSTR_SOURCE="%s"\nHAVEN_ASYNC_UTILITY_SOURCE="%s"\nHAVEN_HAX_SOURCE="%s"\n' \
      "$2" "${MDK_REPO_PREFIX}" "$3" "$4" "$5" "$6" "$7" "${HAX}" >"$1/scripts/ci/mdk_pins.env"
  }
  # A tree whose three roots all resolve <specs>, pinned to <pins...>.
  _tree() { # <tree> <mdk-rev> <openmls-source> <sqlite-source> <sqlite-version> <nostr-source> <async-utility-source> -- <spec>...
    local t="$1" r
    _pins "$1" "$2" "$3" "$4" "$5" "$6" "$7"; shift 8
    for r in "${CORE}" "${DEPENDENT_ROOTS[@]}"; do _lock "${t}/${r}/Cargo.lock" "$@"; done
  }
  # PLAIN is a shape with every pin on the registry (the pins are data, not
  # code); GIT is the v0.24.0 shape, every pinned source a git one.
  local -a PLAIN=("haven-core|0.1.0|path" "marmot-session|0.9.4|$(mdk "${R0}")" "cgka-engine|0.9.4|$(mdk "${R0}")"
                  "storage-sqlite|0.9.4|$(mdk "${R0}")" "openmls|0.8.1|${REG}" "openmls_traits|0.5.0|${REG}"
                  "libsqlite3-sys|0.30.1|${REG}" "nostr|0.44.7|${REG}" "serde|1.0.228|${REG}")
  local -a GIT=("haven-core|0.1.0|path" "marmot-session|0.24.0|$(mdk "${R1}")" "cgka-engine|0.24.0|$(mdk "${R1}")"
                "marmot-forensics|0.24.0|$(mdk "${R1}")" "openmls|0.10.0-rc.1|${OMLS}" "openmls_traits|0.7.0-rc.1|${OMLS}"
                "libsqlite3-sys|0.39.1|${SQLC}" "nostr|0.45.7|${NOSTR}" "async-utility|0.3.2|${ASYNC}"
                "hax-lib-macros|0.3.7|${HAX}")
  local -a PLAIN_PINS=("${R0}" "${REG}" "${REG}" 0.30.1 "${REG}" "${REG}") GIT_PINS=("${R1}" "${OMLS}" "${SQLC}" 0.39.1 "${NOSTR}" "${ASYNC}")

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
  # _swap <tree> <root> <crate> <source> — re-source one entry in one root.
  _swap() { sed -i "/^name = \"$3\"\$/{n;n;s|.*|source = \"$4\"|}" "$1/$2/Cargo.lock"; }

  echo "check_lockfile_universe.sh --self-test"
  local t r

  t="${tmp}/today"; _tree "${t}" "${PLAIN_PINS[@]}" -- "${PLAIN[@]}"
  _case "a registry-pinned shape passes under its pins" 0 "${t}"

  t="${tmp}/bump"; _tree "${t}" "${GIT_PINS[@]}" -- "${GIT[@]}"
  _case "the v0.24.0 shape (git openmls, nostr and async-utility, patched libsqlite3-sys and hax-lib-macros) passes under its pins" 0 "${t}"

  t="${tmp}/a"; _tree "${t}" "${GIT_PINS[@]}" -- "${GIT[@]}"
  _swap "${t}" tooling/soak openmls "${REG}"
  _case "(a) soak registry openmls against haven-core's git openmls at the same version fails" 1 "${t}"

  t="${tmp}/b"; _tree "${t}" "${GIT_PINS[@]}" -- "${GIT[@]}"
  _swap "${t}" haven/rust_builder libsqlite3-sys "${REG}"
  _case "(b) rust_builder on registry libsqlite3-sys 0.39.1 (a lost [patch]) fails" 1 "${t}"

  t="${tmp}/c"; _tree "${t}" "${PLAIN_PINS[@]}" -- "${PLAIN[@]}"
  _swap "${t}" tooling/soak cgka-engine "$(mdk "${R1}")"
  _case "(c) one MDK crate on a different rev fails" 1 "${t}"

  t="${tmp}/d"; _tree "${t}" "${PLAIN_PINS[@]}" -- "${PLAIN[@]}"
  _lock "${t}/${CORE}/Cargo.lock" "${PLAIN[@]}" "libsqlite3-sys|0.32.0|${REG}"
  _case "(d) two libsqlite3-sys entries fail" 1 "${t}"

  t="${tmp}/subset"; _tree "${t}" "${PLAIN_PINS[@]}" -- "${PLAIN[@]}"
  _lock "${t}/tooling/soak/Cargo.lock" "${PLAIN[@]}" "nostr-database|0.44.0|${REG}"
  _case "a dependent root resolving a universe crate haven-core does not fails" 1 "${t}"

  t="${tmp}/twover"; _tree "${t}" "${PLAIN_PINS[@]}" -- "${PLAIN[@]}"
  _lock "${t}/haven/rust_builder/Cargo.lock" "${PLAIN[@]}" "nostr|0.44.8|${REG}"
  _case "a dependent root resolving two nostr versions fails" 1 "${t}"

  # A root alone on another source: off the pin, and split from haven-core.
  t="${tmp}/nostr-fork"; _tree "${t}" "${PLAIN_PINS[@]}" -- "${PLAIN[@]}"
  _swap "${t}" tooling/soak nostr 'git+https://github.com/rust-nostr/nostr?rev=0000000#0000000'
  _case "a nostr from another source at the same version fails" 1 "${t}"

  t="${tmp}/core-twover"; _tree "${t}" "${PLAIN_PINS[@]}" -- "${PLAIN[@]}"
  _lock "${t}/${CORE}/Cargo.lock" "${PLAIN[@]}" "nostr|0.44.8|${REG}"
  _case "haven-core resolving two nostr versions fails" 1 "${t}"

  t="${tmp}/adapter-ok"; _tree "${t}" "${PLAIN_PINS[@]}" -- "${PLAIN[@]}" "transport-nostr-adapter|0.9.4|$(mdk "${R0}")"
  _case "transport-nostr-adapter on the pinned rev passes" 0 "${t}"

  t="${tmp}/adapter-rev"; _tree "${t}" "${PLAIN_PINS[@]}" -- "${PLAIN[@]}" "transport-nostr-adapter|0.9.4|$(mdk "${R1}")"
  _case "transport-nostr-adapter on another rev fails" 1 "${t}"

  t="${tmp}/mdk-fork"; _tree "${t}" "${PLAIN_PINS[@]}" -- "${PLAIN[@]}"
  for r in "${CORE}" "${DEPENDENT_ROOTS[@]}"; do
    _swap "${t}" "${r}" cgka-engine "git+https://github.com/someone/mdk?rev=${R0}#${R0}"
  done
  _case "an MDK crate from a fork at the pinned rev fails in every root alike" 1 "${t}"

  t="${tmp}/unnamed-mdk"; _tree "${t}" "${GIT_PINS[@]}" -- "${GIT[@]}"
  _swap "${t}" "${CORE}" marmot-forensics "$(mdk "${R0}")"
  _swap "${t}" haven/rust_builder marmot-forensics "$(mdk "${R0}")"
  _swap "${t}" tooling/soak marmot-forensics "$(mdk "${R0}")"
  _case "an unnamed MDK-repo crate off the pinned rev fails in every root alike" 1 "${t}"

  t="${tmp}/no-sqlite"; _tree "${t}" "${PLAIN_PINS[@]}" -- "${PLAIN[@]}"
  _lock "${t}/tooling/soak/Cargo.lock" "${PLAIN[@]:0:6}" "${PLAIN[@]:7}"
  _case "libsqlite3-sys missing from a dependent root fails" 1 "${t}"

  t="${tmp}/sqlite-ver"; _tree "${t}" "${R0}" "${REG}" "${REG}" 0.30.2 "${REG}" "${REG}" -- "${PLAIN[@]}"
  _case "libsqlite3-sys agreeing everywhere but off the pinned version fails" 1 "${t}"

  t="${tmp}/no-fork"; _tree "${t}" "${GIT_PINS[@]}" -- "${GIT[@]}"
  for r in "${CORE}" "${DEPENDENT_ROOTS[@]}"; do _swap "${t}" "${r}" openmls "${REG}"; done
  _case "openmls agreeing everywhere but off the pinned source fails" 1 "${t}"

  t="${tmp}/no-nostr-pin"; _tree "${t}" "${GIT_PINS[@]}" -- "${GIT[@]}"
  for r in "${CORE}" "${DEPENDENT_ROOTS[@]}"; do _swap "${t}" "${r}" nostr "${REG}"; done
  _case "nostr agreeing everywhere but off the pinned source fails" 1 "${t}"

  t="${tmp}/no-async-pin"; _tree "${t}" "${GIT_PINS[@]}" -- "${GIT[@]}"
  for r in "${CORE}" "${DEPENDENT_ROOTS[@]}"; do _swap "${t}" "${r}" async-utility "${REG}"; done
  _case "async-utility agreeing everywhere but off the pinned source fails" 1 "${t}"

  t="${tmp}/unpinned-git"; _tree "${t}" "${GIT_PINS[@]}" -- "${GIT[@]}"
  for r in "${CORE}" "${DEPENDENT_ROOTS[@]}"; do
    _lock "${t}/${r}/Cargo.lock" "${GIT[@]}" "unpinned|1.0.0|git+https://github.com/someone/unpinned?rev=0000000#0000000"
  done
  _case "a crate from a git source no pin names fails in every root alike" 1 "${t}"

  t="${tmp}/hax-rev"; _tree "${t}" "${GIT_PINS[@]}" -- "${GIT[@]}"
  for r in "${CORE}" "${DEPENDENT_ROOTS[@]}"; do
    _swap "${t}" "${r}" hax-lib-macros 'git+https://github.com/cryspen/hax.git?rev=0000000#0000000'
  done
  _case "hax-lib-macros from the hax repository off the pinned commit fails in every root alike" 1 "${t}"

  t="${tmp}/outside-u"; _tree "${t}" "${PLAIN_PINS[@]}" -- "${PLAIN[@]}"
  _lock "${t}/tooling/soak/Cargo.lock" "${PLAIN[@]:0:8}" "serde|1.0.219|${REG}"
  _case "a crate outside the universe diverging between roots passes" 0 "${t}"

  t="${tmp}/no-lock"; _tree "${t}" "${PLAIN_PINS[@]}" -- "${PLAIN[@]}"
  rm "${t}/haven/rust_builder/Cargo.lock"
  _case "a missing lockfile is a misconfiguration" 2 "${t}"

  t="${tmp}/no-pins"; _tree "${t}" "${PLAIN_PINS[@]}" -- "${PLAIN[@]}"
  rm "${t}/scripts/ci/mdk_pins.env"
  _case "a missing pin file is a misconfiguration" 2 "${t}"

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
