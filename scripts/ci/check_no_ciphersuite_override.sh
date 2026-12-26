#!/usr/bin/env bash
# CI guard: the set of MLS ciphersuites a session operates is MDK's default,
# 0x0001 alone, and no Haven source names the setter that would change it.
#
# At MDK v0.24.0 `SessionConfig` starts with an empty list
# (marmot-session/src/session.rs:285), which the session leaves to the engine
# (session.rs:680), and the engine's builder then operates its primary suite
# alone: `DEFAULT_CIPHERSUITE`, MLS_128_DHKEMX25519_AES128GCM_SHA256_Ed25519,
# 0x0001 (cgka-engine/src/engine.rs:90, 714, 962). The owner's decision for
# the MDK v0.24 migration is that Haven stays on that set: `session_config`
# (haven-core/src/nostr/mls/open.rs) calls no ciphersuite setter, and
# `build_runtime` beside it turns both automatic upgrade tiers off and holds
# every post-quantum upgrade.
#
# The lever that widens the set is the setter `supported_ciphersuites`, on
# `SessionConfig` (session.rs:351) and, under the same name, on the engine's
# builder (engine.rs:829). So the identifier appears in NO file under
# haven-core/src, haven/rust_builder/src or tooling/soak/src, test modules
# and comments included: a test that widened the set would prove a session
# Haven does not ship. Prose that needs the setter can say "MDK's ciphersuite
# setter", and a test that needs the identifier as a needle builds it from
# two pieces; a flat ban needs no parsing a rewording could sidestep.
#
# The scan reads text and sees this one identifier, whatever follows it (a
# call, a turbofish, a path). The read accessor `supported_ciphersuite_ids()`
# is another word and passes, so the engine builder's setter of that same
# name is not seen. What a session operates is proved by behaviour in
# open.rs's test module, which this guard stands beside.
#
# Pure grep, no toolchain.
#
# Usage:
#   bash scripts/ci/check_no_ciphersuite_override.sh
#   bash scripts/ci/check_no_ciphersuite_override.sh --self-test
#
# Exit codes:
#   0  the identifier is absent (or the self-test passed)
#   1  the identifier appears in a scanned tree (or the self-test failed)
#   2  a scanned root is missing (misconfiguration)

set -euo pipefail

REPO_ROOT="${REPO_ROOT_OVERRIDE:-$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)}"
ROOTS=(haven-core/src haven/rust_builder/src tooling/soak/src)
FORBIDDEN_TOKEN='supported_ciphersuites'

log() {
  printf '\033[1;34m[check_no_ciphersuite_override]\033[0m %s\n' "$*"
}

fail() {
  printf '\033[1;31m[check_no_ciphersuite_override] FAIL:\033[0m %s\n' "$*" >&2
  exit 1
}

if [[ "${1:-}" == "--self-test" ]]; then
  tmp="$(mktemp -d)"
  trap 'rm -rf "${tmp}"' EXIT
  run_on() { set +e; REPO_ROOT_OVERRIDE="$1" bash "${BASH_SOURCE[0]}" >/dev/null 2>&1; echo $?; set -e; }

  # Spelled out here, apart from the scan's own two settings, so that
  # narrowing either one fails this self-test.
  ROOTS=(haven-core/src haven/rust_builder/src tooling/soak/src)
  FORBIDDEN_TOKEN='supported_ciphersuites'

  # The control holds what must pass: the config with no setter, the read
  # accessor, and a test's needle built from two pieces.
  for root in "${ROOTS[@]}"; do
    mkdir -p "${tmp}/clean/${root}"
  done
  cat > "${tmp}/clean/haven-core/src/open.rs" <<'RS'
fn session_config() -> SessionConfig {
    SessionConfig::with_storage(storage).supported_app_components(components())
}

#[cfg(test)]
mod tests {
    fn operated(rt: &Runtime) -> Vec<u16> {
        rt.supported_ciphersuite_ids()
    }

    fn needle() -> &'static str {
        concat!("supported_", "ciphersuites")
    }
}
RS
  [[ "$(run_on "${tmp}/clean")" == 0 ]] || fail "self-test: a clean tree must pass"

  # $1 = what the plant is, $2 = file under the tree, $3 = the line.
  plant_fails() {
    cp -r "${tmp}/clean" "${tmp}/planted"
    printf '%s\n' "$3" >> "${tmp}/planted/$2"
    [[ "$(run_on "${tmp}/planted")" == 1 ]] || fail "self-test: $1 must exit 1"
    rm -rf "${tmp}/planted"
  }

  for root in "${ROOTS[@]}"; do
    plant_fails "the setter called under ${root}" "${root}/session.rs" \
      "let config = config.${FORBIDDEN_TOKEN}([0x0001, 0x0020]);"
    plant_fails "the setter called with a turbofish under ${root}" "${root}/session.rs" \
      "let config = config.${FORBIDDEN_TOKEN}::<Vec<u16>>(suites);"
    plant_fails "the setter named as a path under ${root}" "${root}/session.rs" \
      "let widen = SessionConfig::${FORBIDDEN_TOKEN};"
    plant_fails "the setter called in a test module under ${root}" "${root}/session.rs" \
      "$(printf '#[cfg(test)]\nmod tests {\n    fn wide(config: SessionConfig) { config.%s([0x0020]); }\n}' "${FORBIDDEN_TOKEN}")"
    plant_fails "the setter named in a comment under ${root}" "${root}/session.rs" \
      "// .${FORBIDDEN_TOKEN}(suites)"
  done

  for root in "${ROOTS[@]}"; do
    cp -r "${tmp}/clean" "${tmp}/missing"
    rm -rf "${tmp}/missing/${root}"
    [[ "$(run_on "${tmp}/missing")" == 2 ]] || fail "self-test: a missing ${root} must exit 2"
    rm -rf "${tmp}/missing"
  done

  log "OK: self-test passed — the config without the setter, the read accessor and a split needle pass; the setter called, turbofished, named as a path, in a test module or in a comment fails under each root; a missing root is a misconfiguration."
  exit 0
fi

scanned=()
for root in "${ROOTS[@]}"; do
  [[ -d "${REPO_ROOT}/${root}" ]] || { echo "ERROR: ${REPO_ROOT}/${root} not found" >&2; exit 2; }
  scanned+=("${REPO_ROOT}/${root}")
done

log "Scanning ${ROOTS[*]} for '${FORBIDDEN_TOKEN}' ..."
# -a: a file grep takes for binary is still read as text.
hits="$(grep -rnaF "${FORBIDDEN_TOKEN}" "${scanned[@]}" 2>/dev/null || true)"
if [[ -n "${hits}" ]]; then
  printf '%s\n' "${hits}" >&2
  fail "'${FORBIDDEN_TOKEN}' found in Haven source — it is the setter that changes the set of MLS ciphersuites a session operates, which stays MDK's default, 0x0001 alone (owner decision, MDK v0.24 migration)"
fi

log "OK: no ciphersuite setter — a session operates MDK's default set, MLS ciphersuite 0x0001 alone."
