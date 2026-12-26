#!/usr/bin/env bash
#
# Whether the Android system process (system_server) restarted across a drive.
# SOURCED by the lanes whose verdict turns on it (run-b1-fgs-publish.sh,
# run-b3-real-gps.sh, run-b5-permission-revocation.sh); run directly only for
# --self-test.
#
# A lane reads the identity before its drive and again after it (B5, which
# drives twice, in `fail()` itself), and its `fail()` reports infrastructure
# (rc 75) instead of a product finding only when the two prove a restart. Fixed
# words only on the way out: the pid and the start count are compared, never
# printed (Security Rule 15).
#
# ## Usage
#
#   source "${SCRIPT_DIR}/system-server-lib.sh"
#   SYSTEM_SERVER_BEFORE="$(read_system_server_identity "${DEVICE}")"
#   … the drive …
#   SYSTEM_SERVER_AFTER="$(system_server_identity_settled "${DEVICE}")"
#   system_server_restarted "${SYSTEM_SERVER_BEFORE}" "${SYSTEM_SERVER_AFTER}"
#
#   bash tooling/e2e/ci/system-server-lib.sh --self-test     # stub adb

# The identity reads: each one bounded, and after the drive retried for up to
# SYSTEM_SERVER_SETTLE_SECS while no system_server is running yet — init
# restarts zygote at once, so a restarted one has a pid within seconds.
# Overridable only so --self-test can run the window in seconds.
readonly SYSTEM_SERVER_READ_SECS="${SYSTEM_SERVER_READ_SECS:-5}"
readonly SYSTEM_SERVER_SETTLE_SECS="${SYSTEM_SERVER_SETTLE_SECS:-20}"

# system_server_restarted <before> <after> — 0 (true) iff the Android system
# process was RESTARTED between two `read_system_server_identity` reads, each
# "<pid>|<start count>".
#
# CI run 44532048143: the drive delivered the pause, the app's platform thread
# went silent, and ~95 s later the app logged `DeadSystemException`, its VM
# service vanished, and a `dumpsys location` read a moment later listed only
# the `passive` provider — a system_server still booting. The oracle then
# blamed MapShell ("the handoff never completed") for the OS dying under it.
#
# Proof is a new process, never a log line: a changed pid, or a higher
# `sys.system_server.start_count` (SystemServer.java increments it on every
# start). `DeadSystemException` alone is NOT proof — the framework also throws
# it for a FAILED_TRANSACTION on a small parcel, which binder-buffer exhaustion
# in the APP can cause — and an unreadable read proves nothing either way.
system_server_restarted() {
  local before_pid before_count after_pid after_count
  IFS='|' read -r before_pid before_count <<<"${1:-}"
  IFS='|' read -r after_pid after_count <<<"${2:-}"
  [[ "${before_pid}" =~ ^[0-9]+$ ]] || return 1
  if [[ "${before_count}" =~ ^[0-9]+$ && "${after_count}" =~ ^[0-9]+$ ]] \
     && (( after_count > before_count )); then
    return 0
  fi
  [[ "${after_pid}" =~ ^[0-9]+$ ]] && (( after_pid != before_pid ))
}

# read_system_server_identity <device> — "<pid>|<start count>" from the device
# in one bounded round trip; either field is empty when it cannot be read.
read_system_server_identity() {
  # shellcheck disable=SC2016 # expanded by the device's shell, not this one
  timeout "${SYSTEM_SERVER_READ_SECS}" adb -s "$1" shell \
    'echo "$(pidof system_server)|$(getprop sys.system_server.start_count)"' \
    2>/dev/null | tr -d '\r' || true
}

# system_server_identity_settled <device> — the read after a drive. A
# system_server that died is restarted by init within seconds, but between the
# two there is none to read, so an empty pid is read again until the settle
# bound; still empty, `system_server_restarted` proves no restart. Always 0:
# the caller runs under `set -e` and must still reach its verdict.
system_server_identity_settled() {
  local identity
  identity="$(read_system_server_identity "$1")"
  local settle_deadline=$((SECONDS + SYSTEM_SERVER_SETTLE_SECS))
  while [[ ! "${identity%%|*}" =~ ^[0-9]+$ ]] && (( SECONDS < settle_deadline )); do
    sleep 1
    identity="$(read_system_server_identity "$1")"
  done
  echo "${identity}"
}

# system_death_markers <file>... — the system-death markers present in the
# captures, by fixed name only (never the matched line: Security Rule 15).
# Evidence printed beside an infrastructure verdict, never the verdict itself.
system_death_markers() {
  local marker
  for marker in 'WATCHDOG KILLING SYSTEM PROCESS' 'FATAL EXCEPTION IN SYSTEM PROCESS' \
                'DeadSystemException'; do
    if LC_ALL=C grep -aqF -- "${marker}" "$@" 2>/dev/null; then
      echo "${marker}"
    fi
  done
}

# ---------------------------------------------------------------------------
# --self-test: the restart proof and the markers over fixtures, and the reads
# over a stub adb that answers from a script of reads.
# ---------------------------------------------------------------------------

_ss_self_test() {
  local -r SELF_TEST_FIXTURES=21
  local tmp ran=0 failed=0 got start
  tmp="$(mktemp -d)"
  # shellcheck disable=SC2064  # tmp is fixed here
  trap "rm -rf '${tmp}'" RETURN

  _case() {  # <name> <want> <got>
    ran=$(( ran + 1 ))
    if [[ "$2" == "$3" ]]; then echo "  ok   $1"
    else echo "  FAIL $1: want '$2', got '$3'" >&2; failed=$(( failed + 1 )); fi
  }

  # (69) Only a NEW process proves a system death — a changed pid or a higher
  #      start count — and an unreadable read, on either side, proves nothing
  #      (CI run 44532048143).
  local -a ss_cases=(
    '1;516|1;516|1;the same process is no restart'
    '0;516|1;1873|1;a changed pid is a restart'
    '0;516|1;516|2;a higher start count is a restart'
    '0;516|;1873|;a changed pid with no start count is a restart'
    '1;516|1;;an unreadable read after the drive proves nothing'
    '1;516|1;|1;no system_server yet, same start count, proves nothing'
    '0;516|2;|3;a higher start count is a restart even with no pid to read'
    '1;;1873|2;no read before the drive proves nothing'
    '1;|1;1873|2;no pid before the drive proves nothing'
    '1;516|1;error: device offline;a non-numeric read proves nothing'
  )
  local ss_case want before after desc
  for ss_case in "${ss_cases[@]}"; do
    IFS=';' read -r want before after desc <<<"${ss_case}"
    got=0
    system_server_restarted "${before}" "${after}" || got=1
    _case "${desc}" "${want}" "${got}"
  done

  # (70) Each marker present is named, by fixed name, and never the line that
  #      carried it.
  printf '%s\n' \
    'E/EventChannel#flutter.baseflow.com/geolocator_updates_android( 4271): DeadSystemException: The system died; earlier logs will point to the root cause relay#planted' \
    > "${tmp}/deadsystem.log"
  printf '%s\n' \
    '11-19 14:26:18.000   516   540 W Watchdog: *** WATCHDOG KILLING SYSTEM PROCESS: Blocked in handler on foreground thread (android.fg) for 66s' \
    > "${tmp}/watchdog.log"
  printf '%s\n' '11-19 14:26:18.000  4271  4271 I flutter : [b1] PAUSE_DELIVERED pid=4271' \
    > "${tmp}/healthy.log"
  _case 'the markers present are named alone' \
    "$(printf '%s\n' 'WATCHDOG KILLING SYSTEM PROCESS' 'DeadSystemException')" \
    "$(system_death_markers "${tmp}/healthy.log" "${tmp}/deadsystem.log" "${tmp}/watchdog.log")"
  _case 'a healthy capture names no marker' '' \
    "$(system_death_markers "${tmp}/healthy.log" "${tmp}/absent.log")"

  # The reads, over a stub adb that prints read N's answer on its Nth call.
  mkdir -p "${tmp}/bin"
  cat > "${tmp}/bin/adb" <<'STUB'
#!/usr/bin/env bash
n=$(( $(cat "${SS_STUB_DIR}/calls" 2>/dev/null || echo 0) + 1 ))
echo "${n}" > "${SS_STUB_DIR}/calls"
f="${SS_STUB_DIR}/read.${n}"
[[ -f "${f}" ]] || f="${SS_STUB_DIR}/read.last"
[[ "$(head -1 "${f}")" == hang ]] && exec sleep 30
printf '%s\r\n' "$(cat "${f}")"
STUB
  chmod +x "${tmp}/bin/adb"

  # A child bash under `set -euo pipefail`, through env: this shell already
  # holds the bounds readonly. Prints "<rc>;<identity>".
  _settled() {  # <settle-secs> <read-secs> ; reads already written
    rm -f "${tmp}/calls"
    # shellcheck disable=SC2016  # expanded by the child
    env PATH="${tmp}/bin:${PATH}" SS_STUB_DIR="${tmp}" \
      SYSTEM_SERVER_SETTLE_SECS="$1" SYSTEM_SERVER_READ_SECS="$2" \
      bash -c 'set -euo pipefail; source "$1"; rc=0
               got="$(system_server_identity_settled emulator-5554)" || rc=$?
               echo "${rc};${got}"' _ "${_SS_LIB}"
  }

  echo '516|1' > "${tmp}/read.last"
  rm -f "${tmp}/calls"
  # shellcheck disable=SC2016  # expanded by the child
  got="$(env PATH="${tmp}/bin:${PATH}" SS_STUB_DIR="${tmp}" \
    bash -c 'source "$1"; read_system_server_identity emulator-5554' _ "${_SS_LIB}")"
  _case 'a read strips the device CR' '516|1' "${got}"

  got="$(_settled 20 5)"
  _case 'a system_server running after the drive is read once' '0;516|1' "${got}"
  _case '... in one adb call, with no wait' 1 "$(cat "${tmp}/calls")"

  rm -f "${tmp}"/read.*
  echo '|1' > "${tmp}/read.1"
  echo '|1' > "${tmp}/read.2"
  echo '52981|2' > "${tmp}/read.last"
  got="$(_settled 20 5)"
  _case 'a restarted system_server is read once it has a pid' '0;52981|2' "${got}"
  _case '... on the third read' 3 "$(cat "${tmp}/calls")"

  rm -f "${tmp}"/read.*
  echo '|1' > "${tmp}/read.last"
  start="$(date +%s)"
  got="$(_settled 2 1)"
  _case 'no pid within the settle bound returns the last read, rc 0' '0;|1' "${got}"
  _case '... within the bound, one tick, one read' 1 "$(( $(date +%s) - start <= 2 + 1 + 1 + 1 ))"

  rm -f "${tmp}"/read.*
  echo hang > "${tmp}/read.last"
  start="$(date +%s)"
  got="$(_settled 2 1)"
  _case 'a hung adb reads empty, rc 0' '0;' "${got}"
  _case '... within the bound, one tick, the first and last reads' 1 \
    "$(( $(date +%s) - start <= 1 + 2 + 1 + 1 + 1 ))"

  if (( failed > 0 || ran != SELF_TEST_FIXTURES )); then
    echo "system-server-lib.sh --self-test: FAILED (${failed} failed, ${ran} of ${SELF_TEST_FIXTURES} fixtures ran)" >&2
    return 1
  fi
  echo "system-server-lib.sh --self-test: all ${ran} fixtures passed"
}

_SS_LIB="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/$(basename "${BASH_SOURCE[0]}")"

if [[ "${BASH_SOURCE[0]}" == "${0}" ]]; then
  set -euo pipefail
  case "${1:-}" in
    --self-test) _ss_self_test ;;
    *) echo "system-server-lib.sh is a sourced library; pass --self-test to test it." >&2; exit 2 ;;
  esac
fi
