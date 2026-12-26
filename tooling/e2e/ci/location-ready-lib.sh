#!/usr/bin/env bash
# shellcheck disable=SC2034  # LR_MSG is read by the sourcing script
#
# The location stack of a freshly booted AVD, brought to the state every
# location lane assumes before it drives. SOURCED by the lanes that need an OS
# fix (run-b1-fgs-publish.sh, run-b3-real-gps.sh, run-b5-permission-revocation
# .sh, run-b6-location-provider-toggle.sh, run-android-resume.sh); run directly
# only for --self-test.
#
# ## Why a lane cannot assume it
#
# Every emulator job boots a never-booted AVD (the AVD cache went in commit
# 24de3ce), and `sys.boot_completed` says nothing about location.
# geolocator's LocationManagerClient asks for the platform's `fused` provider
# whenever it is enabled, else `gps`, and errors out at once when no provider is
# enabled (`determineProvider` -> locationServicesDisabled); on this google_apis
# image `fused` is served by Play services. This is a PRECONDITION: a stack not
# yet up fails fast, named as infrastructure, instead of surfacing as a drive's
# product findings. It is not shown to be what failed B5 (job 141190017299) or
# B3 (job 141158115196). B5's stream errored with location on, which this
# plugin also reaches through `onProviderDisabled` on the provider it already
# chose — the Play-services reap of failure mode 19 (docs/E2E_TROUBLESHOOTING
# .md) — and the foreground stream was not then re-subscribed after such a
# fault (since fixed); neither is a readiness question.
#
# ## What it does
#
# Within LR_READY_SECS, one bounded round trip per pass turns the location
# switch on if it reads off, reads it back, and reads `dumpsys location`, until
# the switch reads `true`, the `gps` provider is enabled, and the `fused`
# provider, where the image has one, is enabled and not a test provider. The
# `enabled=` line is LocationProviderManager.dump's (AOSP 14): started, allowed
# by its service, and the switch on for the user — exactly what
# getProviders(true) filters on. No fix is waited for: nothing outside an app
# can make a provider compute one, and each lane's drive asserts its own.
#
# Fixed words only on the way out: the dump's `last location=` lines are the
# injected point, a log needle (Security Rule 15), and are never printed.
#
# ## Usage
#
#   source "${SCRIPT_DIR}/location-ready-lib.sh"
#   location_ready "${DEVICE}" || infra "location stack not ready: ${LR_MSG}"
#
#   location_ready <device>  0 ready (LR_MSG says how it got there); 3
#                            infrastructure when it never read ready within
#                            LR_READY_SECS (LR_MSG says what was not).
#   location_ready_after_gms_restart <device>
#                            the same gate, once Play services has made its one
#                            start-up restart or LR_GMS_RESTART_SECS has passed.
#   lr_verdict               one pass's output on stdin -> ready | unread |
#                            location-off | gps-<state> | fused-<state>
#
#   bash tooling/e2e/ci/location-ready-lib.sh --self-test     # stub adb

# Overridable only so --self-test can run the window in seconds.
readonly LR_READY_SECS="${LR_READY_SECS:-120}"
readonly LR_ADB_SECS="${LR_ADB_SECS:-10}"
readonly LR_GMS_RESTART_SECS="${LR_GMS_RESTART_SECS:-120}"

# One pass. The switch is set only when it reads off, so a lane whose switch is
# already on sees no settings write: a re-enable is what starts the GNSS HAL
# hazard run-b6-location-provider-toggle.sh documents.
# shellcheck disable=SC2016  # expanded by the device's shell
readonly _LR_PASS='[ "$(cmd location is-location-enabled)" = true ] || { echo haven-location-set; cmd location set-location-enabled true; }; echo "haven-location-enabled $(cmd location is-location-enabled)"; dumpsys location'

# lr_provider_state <name> — the provider's state from `dumpsys location` on
# stdin: absent, mock, enabled, disabled, or unread (a block with no
# `enabled=` line). The block runs from `<name> provider:` (` [mock]` before
# the colon for a test provider) to the next line indented no deeper.
lr_provider_state() {
  tr -d '\r' | awk -v prov="$1" '
    $0 ~ ("^[ ]*" prov " provider( \\[mock\\])?:[ ]*$") {
      seen = 1
      mock = (index($0, "[mock]") > 0)
      indent = match($0, /[^ ]/) - 1
      inblock = 1
      next
    }
    inblock {
      if ($0 ~ /^[ ]*$/) next
      if (match($0, /[^ ]/) - 1 <= indent) { inblock = 0; next }
      # The manager prints its own line before the provider dumps itself.
      if (state == "" && $0 ~ /^[ ]*enabled=true[ ]*$/) state = "enabled"
      if (state == "" && $0 ~ /^[ ]*enabled=false[ ]*$/) state = "disabled"
    }
    END {
      if (!seen) { print "absent"; exit }
      if (mock) { print "mock"; exit }
      if (state == "") { print "unread"; exit }
      print state
    }'
}

lr_verdict() {
  local out switch gps fused
  out="$(tr -d '\r')"
  switch="$(awk '$1 == "haven-location-enabled" { print $2; exit }' <<<"${out}")"
  if [[ -z "${switch}" ]]; then echo unread; return 0; fi
  if [[ "${switch}" != true ]]; then echo location-off; return 0; fi
  gps="$(lr_provider_state gps <<<"${out}")"
  if [[ "${gps}" != enabled ]]; then echo "gps-${gps}"; return 0; fi
  fused="$(lr_provider_state fused <<<"${out}")"
  case "${fused}" in
    enabled|absent) echo ready ;;
    *) echo "fused-${fused}" ;;
  esac
}

# _lr_words <verdict> — a verdict in fixed words.
_lr_words() {
  case "$1" in
    unread) echo 'adb brought back no answer' ;;
    location-off) echo 'the location switch read off' ;;
    *-*) echo "the ${1%%-*} provider read ${1#*-}" ;;
  esac
}

location_ready() {
  local device="$1" start out verdict='unread' how='was already on'
  LR_MSG=''
  start="$(date +%s)"
  while (( $(date +%s) - start < LR_READY_SECS )); do
    out="$(timeout "${LR_ADB_SECS}" adb -s "${device}" shell "${_LR_PASS}" 2>/dev/null)" || true
    if grep -qx 'haven-location-set' <<<"${out//$'\r'/}"; then how='read off and was turned on'; fi
    verdict="$(lr_verdict <<<"${out}")"
    if [[ "${verdict}" == ready ]]; then
      LR_MSG="ready after $(( $(date +%s) - start )) s; the location switch ${how}; gps enabled, fused enabled or absent"
      return 0
    fi
    sleep 1
  done
  LR_MSG="not ready within ${LR_READY_SECS} s: on the last read $(_lr_words "${verdict}"); the location switch ${how}"
  return 3
}

# lr_gms_verdict — `dumpsys activity exit-info com.google.android.gms` on stdin
# -> restarted | none | no-answer | no-header | bad-record. `restarted` is an
# exit of the persistent process, the one that serves the `fused` provider. The
# grammar is AppExitInfoTracker's and ApplicationExitInfo.dump's (AOSP 14).
# Strict, so that a dump this parser cannot follow never reads as `none`.
lr_gms_verdict() {
  tr -d '\r' | awk '
    NF { lines++ }
    /^ACTIVITY MANAGER PROCESS EXIT INFO \(dumpsys activity exit-info\)$/ { header = 1 }
    /^ +ApplicationExitInfo #[0-9]+:$/ { records++ }
    /^ +process=[^ ]+ reason=[0-9]+ \(/ {
      parsed++
      if ($1 == "process=com.google.android.gms.persistent") hit = 1
    }
    END {
      if (!lines) { print "no-answer"; exit }
      if (!header) { print "no-header"; exit }
      if (parsed != records) { print "bad-record"; exit }
      print (hit ? "restarted" : "none")
    }'
}

# location_ready_after_gms_restart <device> — location_ready, once Play
# services has made the one restart it makes after a fresh AVD's first boot
# (at most 111 s after it in the captures read; docs/E2E_TROUBLESHOOTING.md,
# failure mode 15e). A restart that lands in an open GPS session can deadlock
# the image's GNSS HAL against LocationManagerService, and the watchdog then
# kills system_server. Read from the exit record, not from a changed pid: a
# restart that came before the first read leaves no change to see. A record
# outlives a reboot, so this is for a lane that has not rebooted its AVD.
# Never a verdict: past LR_GMS_RESTART_SECS the lane goes on, and its one
# HAVEN-GMS-RESTART line says whether no restart was recorded or the records
# could not be read — only the second is a parser to fix.
location_ready_after_gms_restart() {
  local device="$1" start out gms='no-answer'
  start="$(date +%s)"
  while (( $(date +%s) - start < LR_GMS_RESTART_SECS )); do
    out="$(timeout "${LR_ADB_SECS}" adb -s "${device}" shell dumpsys activity exit-info com.google.android.gms 2>/dev/null)" || true
    gms="$(lr_gms_verdict <<<"${out}")"
    [[ "${gms}" == restarted ]] && break
    sleep 1
  done
  case "${gms}" in
    restarted) echo "HAVEN-GMS-RESTART: SEEN — Play services had restarted after $(( $(date +%s) - start )) s" ;;
    none) echo "HAVEN-GMS-RESTART: NOT SEEN — the exit records were read and held no restart of Play services within ${LR_GMS_RESTART_SECS} s; going on" ;;
    *) echo "HAVEN-GMS-RESTART: NOT READABLE — the exit records could not be read (${gms}) at the end of ${LR_GMS_RESTART_SECS} s; going on" ;;
  esac
  location_ready "${device}"
}

# ---------------------------------------------------------------------------
# --self-test: the parser over dumps in AOSP 14's grammar, and the window over
# a stub adb that answers from a script of passes.
# ---------------------------------------------------------------------------

_lr_dump() {
  # $1 fused header suffix ('' | ' [mock]' | 'none'), $2 fused enabled, $3 gps enabled
  echo 'Location Manager State:'
  echo '  Location Providers:'
  echo '    passive provider:'
  echo '      service: ProviderRequest[OFF]'
  echo '      last location=null'
  echo '      enabled=true'
  echo '      allowed=true'
  if [[ "$1" != none ]]; then
    echo "    fused provider$1:"
    echo '      service: ProviderRequest[OFF]'
    echo '      last location=Location[fused 1.000000,2.000000 hAcc=5.0]'
    echo "      enabled=$2"
    echo "      allowed=$2"
  fi
  echo '    gps provider:'
  echo '      service: ProviderRequest[OFF]'
  echo '      listeners:'
  echo '        Registration[enabled=true]'
  echo '      last location=null'
  echo "      enabled=$3"
  echo "      allowed=$3"
  echo '      mStarted=false'
  echo '  Historical Aggregate Location Provider Data:'
  echo '    gps:'
  echo '      enabled=true'
}

_lr_self_test() {
  local tmp ran=0 failed=0 got rc
  tmp="$(mktemp -d)"
  # shellcheck disable=SC2064  # tmp is fixed here
  trap "rm -rf '${tmp}'" RETURN

  _case() {  # <name> <want> <got>
    ran=$(( ran + 1 ))
    if [[ "$2" == "$3" ]]; then echo "  ok   $1"
    else echo "  FAIL $1: want '$2', got '$3'" >&2; failed=$(( failed + 1 )); fi
  }
  _pass() {  # <switch line> <dump args...>
    echo "haven-location-enabled $1"; shift; _lr_dump "$@"
  }

  _case 'both providers enabled is ready' ready "$(_pass true '' true true | lr_verdict)"
  _case 'fused not yet served is not ready' fused-disabled "$(_pass true '' false true | lr_verdict)"
  _case 'a test provider on fused is not ready' fused-mock "$(_pass true ' [mock]' true true | lr_verdict)"
  _case 'an image with no fused provider needs gps only' ready "$(_pass true none x true | lr_verdict)"
  _case 'gps disabled is not ready, whatever its registrations say' gps-disabled "$(_pass true '' true false | lr_verdict)"
  _case 'the switch off is not ready' location-off "$(_pass false '' true true | lr_verdict)"
  _case 'no switch line is unread' unread "$( _lr_dump '' true true | lr_verdict)"
  _case 'no answer is unread' unread "$(printf '' | lr_verdict)"
  _case 'a dump with no gps block reads gps absent' gps-absent "$(printf 'haven-location-enabled true\n    fused provider:\n      enabled=true\n' | lr_verdict)"
  _case 'CRLF line ends parse' ready "$(_pass true '' true true | sed 's/$/\r/' | lr_verdict)"

  # The window, over a stub adb that prints pass N's answer on its Nth call.
  mkdir -p "${tmp}/bin"
  cat > "${tmp}/bin/adb" <<'STUB'
#!/usr/bin/env bash
n=$(( $(cat "${LR_STUB_DIR}/calls" 2>/dev/null || echo 0) + 1 ))
echo "${n}" > "${LR_STUB_DIR}/calls"
f="${LR_STUB_DIR}/pass.${n}"
[[ -f "${f}" ]] || f="${LR_STUB_DIR}/pass.last"
[[ "$(head -1 "${f}")" == hang ]] && exec sleep 30
cat "${f}"
STUB
  chmod +x "${tmp}/bin/adb"

  # A child bash, through env: this shell already holds the bounds readonly.
  _window() {  # <ready-secs> <adb-secs> ; passes already written; prints "rc|msg"
    rm -f "${tmp}/calls"
    # shellcheck disable=SC2016  # expanded by the child
    env PATH="${tmp}/bin:${PATH}" LR_STUB_DIR="${tmp}" LR_READY_SECS="$1" LR_ADB_SECS="$2" \
      bash -c 'source "$1"; rc=0; location_ready emulator-5554 || rc=$?; echo "${rc}|${LR_MSG}"' \
      _ "${_LR_LIB}"
  }

  { echo haven-location-set; _pass true '' false true; } > "${tmp}/pass.1"
  _pass true '' false true > "${tmp}/pass.2"
  _pass true '' true true > "${tmp}/pass.last"
  got="$(_window 20 5)"
  _case 'a switch turned on and fused served on the third pass is ready' 0 "${got%%|*}"
  _case '... and says the switch was turned on' 1 "$(grep -c 'read off and was turned on' <<<"${got}")"
  _case '... after three passes' 3 "$(cat "${tmp}/calls")"

  rm -f "${tmp}"/pass.*
  _pass true '' false true > "${tmp}/pass.last"
  got="$(_window 2 5)"
  _case 'fused never served is infrastructure' 3 "${got%%|*}"
  _case '... named' 1 "$(grep -c 'the fused provider read disabled' <<<"${got}")"
  _case '... and carries no position' 0 "$(grep -c 'Location\[' <<<"${got}")"

  rm -f "${tmp}"/pass.*
  echo hang > "${tmp}/pass.last"
  rc="$(date +%s)"
  got="$(_window 2 1)"
  _case 'a hung adb is bounded and unread' 3 "${got%%|*}"
  _case '... named' 1 "$(grep -c 'adb brought back no answer' <<<"${got}")"
  _case '... within the window plus one pass' 1 "$(( $(date +%s) - rc <= 2 + 1 + 1 + 1 ))"

  # Play services' restart, from its exit records, then the gate above.
  _exits() {  # <process name>...
    echo 'ACTIVITY MANAGER PROCESS EXIT INFO (dumpsys activity exit-info)'
    echo 'Last Timestamp of Persistence Into Persistent Storage: 1970-01-01 00:00:00.000'
    (( $# > 0 )) || return 0  # nothing died: no package block at all
    echo '  package: com.google.android.gms'
    echo '    Historical Process Exit for uid=10131'
    local name n=0
    for name in "$@"; do
      echo "        ApplicationExitInfo #${n}:"
      echo '          timestamp=2026-12-15 17:19:05.364 pid=1422 realUid=10131 packageUid=10131 definingUid=10131 user=0'
      echo "          process=${name} reason=2 (SIGNALED) subreason=0 (UNKNOWN) status=9"
      echo '          importance=125 pss=0.00 rss=212MB description=null state=empty trace=null'
      n=$(( n + 1 ))
    done
  }
  local persistent=com.google.android.gms.persistent
  _case 'an exit of the persistent process is the restart' restarted "$(_exits com.google.android.gms "${persistent}" | lr_gms_verdict)"
  _case '... CRLF line ends too' restarted "$(_exits "${persistent}" | sed 's/$/\r/' | lr_gms_verdict)"
  _case 'an exit of any other Play services process is not' none "$(_exits com.google.android.gms "${persistent}2" | lr_gms_verdict)"
  _case 'a dump with no record yet is not' none "$(_exits | lr_gms_verdict)"
  _case 'no answer is not a dump with no record' no-answer "$(lr_gms_verdict <<<'')"
  _case 'nor is an answer that is no exit-info dump' no-header "$(echo "Can't find service: activity" | lr_gms_verdict)"
  _case 'nor is a record this parser cannot follow' bad-record "$(_exits "${persistent}" | sed 's/process=/processName=/' | lr_gms_verdict)"

  _gms_window() {  # <gms-secs> <ready-secs> ; passes already written; prints the line, then "rc|msg"
    rm -f "${tmp}/calls"
    # shellcheck disable=SC2016  # expanded by the child
    env PATH="${tmp}/bin:${PATH}" LR_STUB_DIR="${tmp}" LR_GMS_RESTART_SECS="$1" LR_READY_SECS="$2" LR_ADB_SECS=1 \
      bash -c 'set -euo pipefail; source "$1"; rc=0; location_ready_after_gms_restart emulator-5554 || rc=$?; echo "${rc}|${LR_MSG}"' \
      _ "${_LR_LIB}"
  }
  _gms_line() { sed -nE 's/^HAVEN-GMS-RESTART: ([A-Z ]+) — .*/\1/p' <<<"${got}"; }
  _gms_rc() { sed -nE 's/^([0-9]+)\|.*/\1/p' <<<"${got}"; }
  rm -f "${tmp}"/pass.*
  _exits com.google.android.gms > "${tmp}/pass.1"
  _exits com.google.android.gms "${persistent}" > "${tmp}/pass.2"
  _pass true '' false true > "${tmp}/pass.3"
  _pass true '' true true > "${tmp}/pass.last"
  got="$(_gms_window 20 20)"
  _case 'the gate is read only once Play services has restarted' '0|4' "$(_gms_rc)|$(cat "${tmp}/calls")"
  _case '... and one line says so' SEEN "$(_gms_line)"

  rm -f "${tmp}"/pass.*
  _exits > "${tmp}/pass.last"
  got="$(_gms_window 2 1)"
  _case 'no restart within the bound is said as that' 'NOT SEEN' "$(_gms_line)"

  rm -f "${tmp}"/pass.*
  _pass true '' true true > "${tmp}/pass.last"
  got="$(_gms_window 2 20)"
  _case 'records that cannot be read are said as that' 'NOT READABLE' "$(_gms_line)"
  _case '... and are no verdict: the lane goes on' 0 "$(_gms_rc)"

  rm -f "${tmp}"/pass.*
  _exits "${persistent}" > "${tmp}/pass.1"
  _pass true '' false true > "${tmp}/pass.last"
  got="$(_gms_window 20 2)"
  _case 'providers that never come back after the restart are infrastructure' 3 "$(_gms_rc)"

  if (( failed > 0 || ran != 32 )); then
    echo "location-ready-lib.sh --self-test: FAILED (${failed} failed, ${ran} of 32 fixtures ran)" >&2
    return 1
  fi
  echo "location-ready-lib.sh --self-test: all ${ran} fixtures passed"
}

_LR_LIB="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/$(basename "${BASH_SOURCE[0]}")"

if [[ "${BASH_SOURCE[0]}" == "${0}" ]]; then
  set -euo pipefail
  case "${1:-}" in
    --self-test) _lr_self_test ;;
    *) echo "location-ready-lib.sh is a sourced library; pass --self-test to test it." >&2; exit 2 ;;
  esac
fi
