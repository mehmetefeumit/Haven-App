#!/usr/bin/env bash
# CI guard: every Android lane that feeds the emulator a GPS fix waits for the
# location stack first.
#
# Each emulator job boots a never-booted AVD, whose location switch and
# providers need not be up when boot completes. tooling/e2e/ci/
# location-ready-lib.sh's location_ready is the precondition that makes such a
# stack fail fast as named infrastructure instead of as a drive's product
# findings. Presence only, not order: the resume lane seeds from a function
# defined above the main() that gates, so source order proves nothing. Rule: a
# tooling/e2e/ci/run-*.sh whose code (not a comment) runs `adb ... emu geo fix`,
# itself or in a tooling/e2e/ci library it sources (the resume lanes seed from
# resume-lane-lib.sh), also sources location-ready-lib.sh and calls
# location_ready_after_gms_restart, which waits out Play services' one start-up
# restart before the gate: a restart inside an open GPS session can kill
# system_server (docs/E2E_TROUBLESHOOTING.md, failure mode 15e). A lane in
# NO_RESTART_WAIT calls location_ready instead, for the reason on its line; an
# entry that names no lane that seeds a fix fails.
#
# Usage:
#   check_location_lanes_ready.sh [<root>]
#   check_location_lanes_ready.sh --self-test
#
# Exit: 0 holds; 1 a lane breaks it; 2 no lane seeds a fix (the rule would be
# vacuous), or a failed self-test.

set -euo pipefail
export LC_ALL=C

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
readonly REPO_ROOT

# <lane script> <why it needs no wait for Play services' restart>
readonly NO_RESTART_WAIT="
run-b6-location-provider-toggle.sh the egress guard cuts Play services off, and it did not restart in any capture read
run-android-resume.sh its first GPS session opened over two minutes after the restart in every capture read
run-android-resume-stop.sh its first GPS session opened at least 48 s after the restart in every capture read
"

# _code <file> — the file without comment lines and trailing comments.
_code() {
  sed -E -e '/^[[:space:]]*#/d' -e 's/[[:space:]]+#.*$//' "$1"
}

# _sourced_code <root> <code> — the code of every tooling/e2e/ci library
# <code> sources, one level deep.
_sourced_code() {
  local root="$1" lib
  while IFS= read -r lib; do
    [[ -n "${lib}" && -f "${root}/tooling/e2e/ci/${lib}" ]] && _code "${root}/tooling/e2e/ci/${lib}"
  done < <(sed -nE 's#^[[:space:]]*source[[:space:]].*/([A-Za-z0-9_.-]+\.sh)"?[[:space:]]*$#\1#p' <<<"$2")
  return 0
}

check() {
  local root="$1" exempt="${2-${NO_RESTART_WAIT}}" f code gate seeds="" lanes=0 rc=0
  for f in "${root}"/tooling/e2e/ci/run-*.sh; do
    [[ -f "${f}" ]] || continue
    code="$(_code "${f}")"
    # Not piped: a match that ends `grep -q` early SIGPIPEs a writer, and
    # pipefail would leave the lane out of the count.
    grep -qE 'adb[^|;&]*[[:space:]]emu[[:space:]]+geo[[:space:]]+fix' \
      <<<"${code}"$'\n'"$(_sourced_code "${root}" "${code}")" || continue
    lanes=$(( lanes + 1 ))
    seeds+="${f##*/}"$'\n'
    gate=location_ready_after_gms_restart
    if grep -qE "^${f##*/} [^ ]" <<<"${exempt}"; then gate=location_ready; fi
    if ! grep -qE '^[[:space:]]*source[[:space:]].*/location-ready-lib\.sh"?[[:space:]]*$' <<<"${code}"; then
      echo "FAIL ${f#"${root}/"}: seeds a GPS fix without sourcing location-ready-lib.sh"
      rc=1
    elif ! grep -qE "(^|[[:space:]!])${gate}[[:space:]]+\"" <<<"${code}"; then
      echo "FAIL ${f#"${root}/"}: seeds a GPS fix without calling ${gate}"
      rc=1
    fi
  done
  while read -r f _; do
    if [[ -n "${f}" ]] && ! grep -qxF "${f}" <<<"${seeds}"; then
      echo "FAIL NO_RESTART_WAIT names ${f}, which is no lane that seeds a GPS fix"
      rc=1
    fi
  done <<<"${exempt}"
  if (( lanes == 0 )); then
    echo "check_location_lanes_ready: no lane under ${root}/tooling/e2e/ci seeds a GPS fix" >&2
    return 2
  fi
  (( rc == 0 )) && echo "check_location_lanes_ready: OK — ${lanes} lane(s) seed a GPS fix, each behind its location gate"
  return "${rc}"
}

# shellcheck disable=SC2016  # the fixtures are lane source, never expanded here
self_test() {
  local tmp ran=0 failed=0 rc
  tmp="$(mktemp -d)"
  trap 'rm -rf "${tmp}"' RETURN
  mkdir -p "${tmp}/tooling/e2e/ci"
  local lane="${tmp}/tooling/e2e/ci/run-x.sh"
  local src='source "${SCRIPT_DIR}/location-ready-lib.sh"'
  local gate='if ! location_ready_after_gms_restart "${DEVICE}"; then exit 75; fi'
  local seed='adb -s "${DEVICE}" emu geo fix "${LON}" "${LAT}"'
  local exempt=''
  # A sound lane beside every fixture, so a fixture that is no lane is not
  # read as the vacuous tree.
  printf '%s\n' "${src}" "${gate}" "${seed}" > "${tmp}/tooling/e2e/ci/run-ok.sh"

  _case() {  # <name> <want-rc> <lines>...
    local name="$1" want="$2"; shift 2
    printf '%s\n' "$@" > "${lane}"
    rc=0; check "${tmp}" "${exempt}" >/dev/null 2>&1 || rc=$?
    ran=$(( ran + 1 ))
    if (( rc == want )); then echo "  ok   ${name}"
    else echo "  FAIL ${name}: want rc ${want}, got ${rc}" >&2; failed=$(( failed + 1 )); fi
  }

  _case 'a gated lane passes' 0 "${src}" "${gate}" "${seed}"
  _case 'the gate as `… "$dev" ||` passes' 0 "${src}" 'location_ready_after_gms_restart "${DEVICE}" || exit 75' "${seed}"
  _case 'the gate that does not wait for Play services to restart fails' 1 "${src}" 'location_ready "${DEVICE}" || exit 75' "${seed}"
  exempt='run-x.sh it never restarts here'
  _case '... and passes in a lane exempted with a reason' 0 "${src}" 'location_ready "${DEVICE}" || exit 75' "${seed}"
  exempt='run-x.sh '
  _case '... and not in one exempted without' 1 "${src}" 'location_ready "${DEVICE}" || exit 75' "${seed}"
  exempt='run-gone.sh it never restarts here'
  _case 'an exemption for a lane that is gone fails' 1 "${src}" "${gate}" "${seed}"
  exempt=''
  _case 'a seed without the gate fails' 1 "${src}" "${seed}"
  _case 'a commented-out gate fails' 1 "${src}" "# ${gate}" "${seed}"
  _case 'a gate whose library is not sourced fails' 1 "${gate}" "${seed}"
  _case 'a commented-out source fails' 1 "# ${src}" "${gate}" "${seed}"
  _case 'a seed in a background loop is a seed' 1 "${src}" '( while sleep 5; do adb -s "${DEVICE}" emu geo fix 1 2 >/dev/null 2>&1 || true; done ) &'
  _case 'a seed named only in a comment needs no gate' 0 '# `adb emu geo fix` sets the position' 'echo hi'
  printf '%s\n' "start_geo() { ${seed}; }" > "${tmp}/tooling/e2e/ci/seed-lib.sh"
  _case 'a seed in a sourced library needs the gate in the lane' 1 'source "${SCRIPT_DIR}/seed-lib.sh"' 'start_geo'
  _case 'a seed in a sourced library behind the gate passes' 0 'source "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/seed-lib.sh"' "${src}" "${gate}" 'start_geo'
  rm "${tmp}/tooling/e2e/ci/run-ok.sh"
  _case 'no lane seeding a fix is vacuous' 2 'echo hi'

  if (( failed > 0 || ran != 15 )); then
    echo "check_location_lanes_ready --self-test: FAILED (${failed} failed, ${ran} of 15 cases ran)" >&2
    return 2
  fi
  echo "check_location_lanes_ready --self-test: all ${ran} cases passed"
}

case "${1:-}" in
  --self-test) self_test ;;
  *) check "${1:-${REPO_ROOT}}" ;;
esac
