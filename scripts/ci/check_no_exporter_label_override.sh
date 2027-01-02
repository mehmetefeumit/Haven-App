#!/usr/bin/env bash
# CI guard: the kind-445 exporter label must never be overridden, and the
# peeler that seals under it is built by one constructor only.
#
# Dark Matter's `transport-nostr-peeler` derives the kind-445 outer
# ChaCha20-Poly1305 key (`group_event_key`) via
# MLS-Exporter("marmot", "group-event", 32) — `DEFAULT_EXPORTER_LABEL =
# "marmot/group-event"` (peeler/src/lib.rs:74).
#
# What that wrap protects is NOT uniform across the group's traffic, and this
# header said it was until 2026-08-13 ("the SOLE MLS-level confidentiality
# layer for group traffic"). Corrected, per MARMOT_PROTOCOL_KNOWLEDGE.md
# "PURE_PLAINTEXT wire format: the confidentiality caveat":
#
#   * APPLICATION messages (the kind-25442 location rumors) are PrivateMessage
#     ALWAYS. OpenMLS's `create_message` encrypts unconditionally, and the
#     pure-plaintext policy is enforced only against `is_handshake_message()`.
#     A location is therefore double-sealed: AES-128-GCM under the epoch
#     secret tree, inside this outer wrap.
#   * COMMITS and PROPOSALS are PublicMessage, so the roster, each member's
#     Nostr identity pubkey, their 0xF2F1 identity proofs and the circle name
#     rest on this outer wrap ALONE.
#
# So the label that keys it is load-bearing for confidentiality, not just
# interop — decisively so for group-control traffic, which has no second
# layer to fall back on.
#
# The peeler exposes exactly ONE local lever that can change the derivation:
# the `with_exporter_label` override hook. Calling it — e.g. to stay on the
# legacy pre-migration "nostr" label "for compatibility" — silently forks the
# group_event_key away from every spec-compliant client AND downgrades the
# derivation (plan §4 W3; security finding F14 / §7 Rule 11). Haven must
# never call it, so the identifier must not appear ANYWHERE under
# haven-core/src or haven/rust_builder/src — comments included. Prose that
# needs to mention the hook should reference it descriptively (e.g. "the
# peeler's exporter-label override hook"): a flat token ban needs no
# comment-parsing machinery that a rewording could sidestep.
#
# The peeler has a second lever, and it is a constructor argument: every
# kind-445 event's one-time signing key and every sealing's nonce are drawn
# from the entropy source the peeler was built over. A peeler built over a
# source that can repeat seals twice under one nonce and one epoch key
# (Security Rule 11) and signs two events with one key (Rule 2). So MDK's
# peeler is built in exactly one place, over the operating system's entropy:
# `RetentionBoundPeeler`'s `Default`, in haven-core/src/nostr/mls/retention.rs,
# which every session installs. That file's own test module may build MDK's
# peeler on a clock a test can read; nothing else may build one at all. The
# scan is as flat as check 1 — comments included — and reads text only: a
# peeler built through an alias of the type, or through a `Default` the
# compiler infers, is not seen.
#
# Pure-grep gate (no Rust toolchain) so it runs fast and independently.
#
# Checks:
#   1. The token `with_exporter_label` appears in NO file under haven-core/src
#      or haven/rust_builder/src.
#   2. Under haven-core/src, haven/rust_builder/src and tooling/soak/src,
#      `NostrMlsPeeler::new` appears only inside the `#[cfg(test)]` module of
#      haven-core/src/nostr/mls/retention.rs, and `NostrMlsPeeler::default`
#      only in that file.
#
# Usage:
#   bash scripts/ci/check_no_exporter_label_override.sh
#   bash scripts/ci/check_no_exporter_label_override.sh --self-test
#
# Exit codes:
#   0  all checks pass (or the self-test passed)
#   1  the override hook is referenced, or MDK's peeler is built outside its
#      one constructor (or the self-test failed)
#   2  expected paths missing (misconfiguration)

set -euo pipefail

REPO_ROOT="${REPO_ROOT_OVERRIDE:-$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)}"
CORE_SRC_DIR="${REPO_ROOT}/haven-core/src"
FFI_SRC_DIR="${REPO_ROOT}/haven/rust_builder/src"
SOAK_SRC_DIR="${REPO_ROOT}/tooling/soak/src"
PEELER_HOME="${CORE_SRC_DIR}/nostr/mls/retention.rs"
FORBIDDEN_TOKEN='with_exporter_label'
PEELER_NEW='NostrMlsPeeler::new'
PEELER_DEFAULT='NostrMlsPeeler::default'

log() {
  printf '\033[1;34m[check_no_exporter_label_override]\033[0m %s\n' "$*"
}

fail() {
  printf '\033[1;31m[check_no_exporter_label_override] FAIL:\033[0m %s\n' "$*" >&2
  exit 1
}

if [[ "${1:-}" == "--self-test" ]]; then
  tmp="$(mktemp -d)"
  trap 'rm -rf "${tmp}"' EXIT
  run_on() { set +e; REPO_ROOT_OVERRIDE="$1" bash "${BASH_SOURCE[0]}" >/dev/null 2>&1; echo $?; set -e; }
  roots=(haven-core/src haven/rust_builder/src tooling/soak/src)
  home="haven-core/src/nostr/mls/retention.rs"

  # The control holds everything check 2 allows: the one constructor, and the
  # home file's test module building MDK's peeler itself.
  mkdir -p "${tmp}/clean/haven-core/src/nostr/mls" "${tmp}/clean/haven/rust_builder/src" \
    "${tmp}/clean/tooling/soak/src"
  cat > "${tmp}/clean/${home}" <<'RS'
impl Default for RetentionBoundPeeler {
    fn default() -> Self {
        Self {
            inner: NostrMlsPeeler::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    fn mdk_peeler() -> NostrMlsPeeler {
        NostrMlsPeeler::new(Arc::new(OsEntropy), Arc::new(FixedClock))
    }
}
RS
  [[ "$(run_on "${tmp}/clean")" == 0 ]] || fail "self-test: a clean tree must pass"

  # $1 = what the plant is, $2 = file under the tree, $3 = the line; `>>`
  # appends it, so a plant in the home file lands after its test module.
  plant_fails() {
    cp -r "${tmp}/clean" "${tmp}/planted"
    mkdir -p "$(dirname "${tmp}/planted/$2")"
    printf '%s\n' "$3" >> "${tmp}/planted/$2"
    [[ "$(run_on "${tmp}/planted")" == 1 ]] || fail "self-test: $1 must exit 1"
    rm -rf "${tmp}/planted"
  }

  for root in haven-core/src haven/rust_builder/src; do
    plant_fails "the override hook under ${root} (in a comment)" "${root}/hook.rs" \
      "// .${FORBIDDEN_TOKEN}(label)"
  done
  for root in "${roots[@]}"; do
    plant_fails "MDK's peeler built under ${root}" "${root}/session.rs" \
      "let peeler = ${PEELER_NEW}(entropy, clock);"
    plant_fails "MDK's peeler defaulted under ${root}" "${root}/session.rs" \
      "let peeler = ${PEELER_DEFAULT}();"
    plant_fails "MDK's peeler built in a test module under ${root}" "${root}/session.rs" \
      "$(printf '#[cfg(test)]\nmod tests {\n    fn peer() { %s(entropy, clock); }\n}' "${PEELER_NEW}")"
  done
  plant_fails "MDK's peeler built in the home file after its test module" "${home}" \
    "fn replayable() { ${PEELER_NEW}(entropy, clock); }"
  plant_fails "MDK's peeler defaulted in another file of the home file's name" \
    "haven-core/src/relay/retention.rs" "let peeler = ${PEELER_DEFAULT}();"

  cp -r "${tmp}/clean" "${tmp}/planted"
  { printf 'fn replayable() { %s(entropy, clock); }\n' "${PEELER_NEW}"; cat "${tmp}/clean/${home}"; } \
    > "${tmp}/planted/${home}"
  [[ "$(run_on "${tmp}/planted")" == 1 ]] \
    || fail "self-test: MDK's peeler built in the home file before its test module must exit 1"
  rm -rf "${tmp}/planted"

  for root in "${roots[@]}"; do
    cp -r "${tmp}/clean" "${tmp}/missing"
    rm -rf "${tmp}/missing/${root}"
    [[ "$(run_on "${tmp}/missing")" == 2 ]] || fail "self-test: a missing ${root} must exit 2"
    rm -rf "${tmp}/missing"
  done

  log "OK: self-test passed — the one constructor and its file's test module pass; the hook, and MDK's peeler built or defaulted anywhere else, fail; a missing root is a misconfiguration."
  exit 0
fi

[[ -d "${CORE_SRC_DIR}" ]] || { echo "ERROR: ${CORE_SRC_DIR} not found" >&2; exit 2; }
[[ -d "${FFI_SRC_DIR}" ]] || { echo "ERROR: ${FFI_SRC_DIR} not found" >&2; exit 2; }
[[ -d "${SOAK_SRC_DIR}" ]] || { echo "ERROR: ${SOAK_SRC_DIR} not found" >&2; exit 2; }

# ---------------------------------------------------------------------------
# Check 1: the override hook is named nowhere in Haven's Rust source. Fixed-
# string match (-F), every file type, comments included — see header for why
# the ban is deliberately flat.
# ---------------------------------------------------------------------------
log "Scanning haven-core/src and haven/rust_builder/src for '${FORBIDDEN_TOKEN}' ..."
hits="$(grep -rnF "${FORBIDDEN_TOKEN}" "${CORE_SRC_DIR}" "${FFI_SRC_DIR}" 2>/dev/null || true)"
if [[ -n "${hits}" ]]; then
  printf '%s\n' "${hits}" >&2
  fail "'${FORBIDDEN_TOKEN}' found in Haven source — the peeler's exporter-label override hook is the only local lever that can downgrade the kind-445 exporter derivation away from \"marmot/group-event\" and must never be called (plan §4 W3 / security F14)"
fi

# ---------------------------------------------------------------------------
# Check 2: MDK's peeler is built by the one constructor only. Same flat match
# as check 1, over the three trees that build a session.
# ---------------------------------------------------------------------------

# Every line naming token $1 in a scanned tree, the home file's left out.
outside_home() {
  { grep -rnF "$1" "${CORE_SRC_DIR}" "${FFI_SRC_DIR}" "${SOAK_SRC_DIR}" 2>/dev/null || true; } \
    | awk -v home="${PEELER_HOME}:" 'index($0, home) != 1'
}

# The home file's lines naming token $1 outside a `#[cfg(test)]` module. The
# module is found by rustfmt's layout, which CI holds: the attribute and
# `mod <name> {` at column 0, closed by a `}` at column 0.
home_outside_tests() {
  [[ -f "${PEELER_HOME}" ]] || return 0
  awk -v token="$1" -v home="${PEELER_HOME}" '
    prev == "#[cfg(test)]" && /^mod [A-Za-z0-9_]+ \{$/ { inside = 1 }
    !inside && index($0, token) { printf "%s:%d:%s\n", home, FNR, $0 }
    inside && $0 == "}" { inside = 0 }
    { prev = $0 }
  ' "${PEELER_HOME}"
}

log "Scanning haven-core/src, haven/rust_builder/src and tooling/soak/src for a second constructor of MDK's peeler ..."
hits="$(outside_home "${PEELER_NEW}"; home_outside_tests "${PEELER_NEW}"; outside_home "${PEELER_DEFAULT}")"
if [[ -n "${hits}" ]]; then
  printf '%s\n' "${hits}" >&2
  fail "MDK's peeler is built outside RetentionBoundPeeler's one constructor — at this MDK version the peeler's one-time key and nonce come from the entropy source its constructor is handed, so only the one constructor over the operating system's entropy may build it (Security Rules 2 and 11)"
fi

log "OK: no exporter-label override, and one constructor of MDK's peeler — the kind-445 derivation stays on the spec label, its keys and nonces on the operating system's entropy."
