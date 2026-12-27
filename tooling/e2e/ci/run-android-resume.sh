#!/usr/bin/env bash
# Android resume lane, job A: background sharing comes back with NO UI launch
# after an app update and a normal restart, posts the resume notice once for
# each cause instead of a silently broken service when it may not, and an
# update never undoes the user's Stop or Force stop (owner-directed
# 2026-11-26, OD-R2/OD-R3, and 2026-12-11/12; BootResumeReceiver, ResumeRule.kt
# decideResume, ShutdownProof.kt, and the Dart system-start gate in
# background_resume_gate.dart). Job B (run-android-resume-stop.sh) runs the
# Stop, sudden-power-off and catch-up legs on its own emulator.
#
# Legs, each over the state the one before it left:
#   setup  fresh install, the setup drive (real keyring identity, a circle with
#          an accepted peer on the CI relay, sharing on, the CURRENT background
#          disclosure accepted, the service RUNNING) — "Allow all the time" is
#          NOT granted.
#   U1     `install -r` (MY_PACKAGE_REPLACED, the process killed): the resume
#          notice is posted and its cause, BACKGROUND, latched; no service.
#          The update kills by whichever of its two kills reaches the process
#          first, the installer's freeze (REASON_PACKAGE_UPDATED) or the
#          replace broadcast's force stop (REASON_USER_REQUESTED, the text
#          isUpdateKill matches); the lane cannot choose, and both must pass
#          (a failing leg names the one that ran first, RESUME-LANE-STATE).
#   R      `install -r` again, nothing changed: the update cancels U1's notice
#          and no run posts it again (once per cause); no service; the cause
#          stays latched.
#   U2     "Allow all the time" granted, `install -r`: a SYSTEM start passes
#          the gate and publishes; no notice; BACKGROUND no longer latched.
#   B1     a normal restart (`svc power shutdown`, through ShutdownThread): the
#          same proof as U2. Only the shutdown proof the running service
#          records on ACTION_SHUTDOWN lets a boot start it, so the start proves
#          the broadcast reached its receiver.
#   B2     "Allow all the time" revoked — waited onto the permission store —
#          and the revoke's kill left to settle; Haven opened again (sharing
#          started by the user), then a normal restart: the notice for the
#          new BACKGROUND cause exactly once, in either order its runs took —
#          before the reopen when the kill's sticky restart was refused (and
#          then the boot posts nothing), else after the boot.
#   U3     granted again, `install -r`: running and publishing again.
#   WU     Task Manager's Stop (`cmd activity stop-app`), then `install -r`:
#          nothing starts and no notice; the replaced run reads the stop from
#          Android's exit record (`[STOP APP] …`, never the update's
#          force-stop text) and latches user_stopped; the watchdog's and the
#          catch-up's jobs are cancelled.
#   F      Haven opened (sharing started by the user, WU's latch cleared),
#          Force stop, then `install -r`: `dumpsys package` still shows the
#          stopped state after the install, and nothing starts.
#
# Every wait is a bounded poll on a positive marker; an absence is read once
# after the marker that its decision ran, or over a named window (expect_quiet)
# where no marker exists. The host feeds the emulator's GPS with the Alice
# sentinel fix (host-needles.sh) while a leg waits for a publish.
#
# Usage (CI — the setup APK prebuilt before the emulator boots):
#   bash tooling/e2e/ci/run-android-resume.sh /tmp/integration-apks/android_resume_setup_test.apk
#
# Required env:
#   HAVEN_E2E_RELAY          ws:// URL of the strfry relay (default ws://10.0.2.2:7777).
#   RESUME_EMULATOR_OPTIONS  the options the workflow launched the emulator with
#                            (the restarts boot the same AVD with them).
# Optional env (resume-lane-lib.sh):
#   HAVEN_DRIVE_TIMEOUT      the setup drive's `timeout` (default 10m).
#   RESUME_PUBLISH_TIMEOUT   seconds for a start, and again for its first
#                            publish (default 300).
#   RESUME_NOTICE_TIMEOUT    seconds for the notice, and of each absence window
#                            (default 90).
#   RESUME_BOOT_TIMEOUT      seconds for a restarted guest's boot (default 300).
#   RESUME_PERSIST_TIMEOUT   seconds for B2's revoke to reach the permission
#                            store (default 30).
#   RESUME_STOP_TIMEOUT      seconds for a stopped app's service to go (default 30).
#
# Writes /tmp/resume-logs/ (per-leg logcat and the drive log, uploaded), every
# file of it through the log-privacy gate first; and, not uploaded,
# /tmp/resume-location-state/ (the platform's location state as each publishing
# leg ended), which a failure prints through the same gate.

set -Eeuo pipefail

# shellcheck source=tooling/e2e/ci/drive-log-lib.sh
source "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/drive-log-lib.sh"
# shellcheck source=tooling/e2e/ci/app-install-lib.sh
source "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/app-install-lib.sh"
# shellcheck source=tooling/e2e/ci/logscan-gate.sh
source "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/logscan-gate.sh"
# shellcheck source=tooling/e2e/ci/location-ready-lib.sh
source "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/location-ready-lib.sh"
# shellcheck source=tooling/e2e/ci/resume-lane-lib.sh
source "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/resume-lane-lib.sh"

readonly SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
readonly HAVEN_DIR="$(cd "${SCRIPT_DIR}/../../../haven" && pwd)"
readonly DRIVER_FILE="test_driver/integration_test.dart"
readonly TARGET_SETUP="integration_test/android_resume_setup_test.dart"
readonly DRIVE_TIMEOUT="${HAVEN_DRIVE_TIMEOUT:-10m}"
readonly DRIVE_KILL_AFTER_SECS=30

# echo_log_tail <captured-log> [<lines> [<sink class>]] — the ONLY way a
# captured log reaches the world-readable job log: the gate over that one file
# first, and only when it passes the leg's context lines (LEG_CONTEXT_RE, the
# last LEG_CONTEXT_MAX) and then the tail (none for <lines> 0). A file that is
# not a logcat capture is gated as `diag`, the class no rule is scoped out of.
# A leg's capture is gated beside the setup's, as the directory gate gates
# them all: alone it holds too few lines and not every plant the class needs.
echo_log_tail() {
  local log="$1" lines="${2:-60}" class="${3:-logcat}" rc=0 sink
  local setup="${log%/*}/logcat.setup.log"
  sink="${class}=${log}"
  if [[ "${class}" == logcat && "${log}" != "${setup}" && -f "${setup}" ]]; then
    sink="${sink},${setup}"
  fi
  logscan_gate host "${NEEDLE_DIR}" -- --sink "${sink}" --report "${LOGSCAN_REPORT}" || rc=$?
  if (( rc != 0 )); then
    echo "(tail of ${log##*/} withheld: log-privacy gate rc ${rc})" >&2
    return 0
  fi
  echo "--- ${log##*/}: the service's lines and the platform's answers ---" >&2
  grep -aE -- "${LEG_CONTEXT_RE}" "${log}" | tail -n "${LEG_CONTEXT_MAX}" >&2 || true
  (( lines > 0 )) || return 0
  echo "--- ${log##*/}: the last ${lines} lines ---" >&2
  tail -n "${lines}" "${log}" >&2 || true
}

# echo_leg_state <leg> — a publishing leg's capture, context lines only, and
# the platform state it ended in.
echo_leg_state() {
  echo_log_tail "${LOG_DIR}/logcat.${1,,}.log" 0
  echo_log_tail "${STATE_DIR}/location-state.${1,,}.log" "${STATE_MAX}" diag
}

drive_target() {
  local apk="$1" target="$2" drivelog="$3" drc=0
  echo "[drive] ${target} on ${DEVICE} (timeout ${DRIVE_TIMEOUT})"
  # --keep-app-running: the service the drive starts is the state every leg
  # tests, and flutter drive's default teardown would force-stop it.
  ( cd "${HAVEN_DIR}" && timeout --kill-after="${DRIVE_KILL_AFTER_SECS}s" "${DRIVE_TIMEOUT}" flutter drive \
      --no-pub \
      --keep-app-running \
      --device-id "${DEVICE}" \
      --use-application-binary "${apk}" \
      --driver "${DRIVER_FILE}" \
      --target "${target}" ) > "${drivelog}" 2>&1 || drc=$?
  local grc=0
  logscan_gate host "${NEEDLE_DIR}" -- --sink "drive=${drivelog}" --report "${LOGSCAN_REPORT}" || grc=$?
  if (( grc != 0 )); then
    fail "log-privacy gate failed on the drive log of ${target} (rc ${grc})."
  fi
  cat "${drivelog}" || true
  (( drc == 0 )) || fail "drive of ${target} failed (rc=${drc})."
  if drive_log_reports_test_failure "${drivelog}"; then
    drive_log_failure_evidence "${drivelog}" >&2
    fail "drive of ${target} exited 0 but the on-device suite reported failures."
  fi
}

# The lane's parsers and its wiring, with no device: resume-lane-lib.sh's
# shared checks, the gate in front of every echo, and this job's leg order.
run_self_test() {
  local tmp fail=0 rc real_run body fn gate_line echo_line fake
  tmp="$(mktemp -d)"
  fake="${tmp}/fake-scan.sh"
  printf '%s\n' '#!/usr/bin/env bash' 'exit "${FAKE_SCAN_RC}"' > "${fake}"
  printf 'line one\nline two\n' > "${tmp}/logcat.x.log"
  rc=0
  HAVEN_LOGSCAN= SECRET_SCAN="${fake}" FAKE_SCAN_RC=3 \
    echo_log_tail "${tmp}/logcat.x.log" > "${tmp}/out" 2>&1 || rc=$?
  if (( rc != 0 )) || grep -qF 'line two' "${tmp}/out" || ! grep -qF 'withheld' "${tmp}/out"; then
    echo "SELF-TEST FAIL (echo_log_tail): a refusing gate must withhold the tail and say so (rc ${rc})" >&2
    fail=1
  fi
  rc=0
  HAVEN_LOGSCAN= SECRET_SCAN="${fake}" FAKE_SCAN_RC=0 \
    echo_log_tail "${tmp}/logcat.x.log" > "${tmp}/out" 2>&1 || rc=$?
  if (( rc != 0 )) || ! grep -qF 'line two' "${tmp}/out"; then
    echo "SELF-TEST FAIL (echo_log_tail): a clean gate must print the tail (rc ${rc})" >&2
    fail=1
  fi
  { printf '%s\n' '12-11 10:00:00.000  1  1 I flutter : [BackgroundTask] early line'
    printf 'filler %s\n' {1..80}; } > "${tmp}/logcat.y.log"
  rc=0
  HAVEN_LOGSCAN= SECRET_SCAN="${fake}" FAKE_SCAN_RC=0 \
    echo_log_tail "${tmp}/logcat.y.log" > "${tmp}/out" 2>&1 || rc=$?
  if (( rc != 0 )) || ! grep -qF 'early line' "${tmp}/out" || grep -qxF 'filler 1' "${tmp}/out"; then
    echo "SELF-TEST FAIL (echo_log_tail): a clean gate must print the service's lines from before the tail, and no other line from there (rc ${rc})" >&2
    fail=1
  fi
  rc=0
  HAVEN_LOGSCAN= SECRET_SCAN="${fake}" FAKE_SCAN_RC=3 \
    echo_log_tail "${tmp}/logcat.y.log" > "${tmp}/out" 2>&1 || rc=$?
  if (( rc != 0 )) || grep -qF 'early line' "${tmp}/out"; then
    echo "SELF-TEST FAIL (echo_log_tail): a refusing gate must withhold the service's lines with the tail (rc ${rc})" >&2
    fail=1
  fi
  # A leg's capture is gated with the setup's beside it, and only a leg's.
  printf '%s\n' '#!/usr/bin/env bash' 'printf "%s\n" "${@##*/}" > "${FAKE_SCAN_ARGS}"' > "${tmp}/record-scan.sh"
  printf 'x\n' > "${tmp}/logcat.setup.log"
  printf 'x\n' > "${tmp}/location-state.x.log"
  local gated want_gated
  for want_gated in 'logcat.x.log logcat.setup.log|logcat.x.log|logcat' 'logcat.setup.log|logcat.setup.log|logcat' \
    'location-state.x.log|location-state.x.log|diag' 'logcat.x.log|logcat.x.log|logcat|alone'; do
    [[ "${want_gated}" != *'|alone' ]] || rm -f "${tmp}/logcat.setup.log"
    IFS='|' read -r want_gated fn gated _ <<<"${want_gated}"
    rc=0
    HAVEN_LOGSCAN= SECRET_SCAN="${tmp}/record-scan.sh" FAKE_SCAN_ARGS="${tmp}/args" \
      echo_log_tail "${tmp}/${fn}" 0 "${gated}" > "${tmp}/out" 2>&1 || rc=$?
    gated="$(paste -sd' ' "${tmp}/args")"
    if (( rc != 0 )) || [[ "${gated}" != "${want_gated}" ]]; then
      echo "SELF-TEST FAIL (echo_log_tail): ${fn} was gated as '${gated}', want '${want_gated}' (rc ${rc})" >&2
      fail=1
    fi
  done
  rm -rf "${tmp}"

  resume_lane_lib_self_test || fail=1

  real_run="$(grep -v '^[[:space:]]*#' "${BASH_SOURCE[0]}" | sed '/^run_self_test() {/,/^}/d')"
  if ! grep -qF 'echo_log_tail "${STATE_DIR}/' <<<"${real_run}" \
     || grep -F 'echo_log_tail "${STATE_DIR}/' <<<"${real_run}" | grep -qvE ' diag$'; then
    echo "SELF-TEST FAIL (wiring): the platform's location state must be echoed, and only as a \`diag\` sink, the class no rule is scoped out of" >&2
    fail=1
  fi
  if ! grep -qE '^source .*/logscan-gate\.sh"$' <<<"${real_run}" || ! grep -qE '^source .*/resume-lane-lib\.sh"$' <<<"${real_run}"; then
    echo "SELF-TEST FAIL (wiring): logscan-gate.sh or resume-lane-lib.sh is no longer sourced" >&2
    fail=1
  fi
  body="$(sed -n '/^cleanup() {/,/^}/p' <<<"${real_run}")"
  if ! grep -qF 'logscan_gate_dir host "${NEEDLE_DIR}" "${LOG_DIR}" "${LOGSCAN_REPORT}"' <<<"${body}"; then
    echo "SELF-TEST FAIL (wiring): the EXIT trap no longer gates LOG_DIR through logscan_gate_dir" >&2
    fail=1
  fi
  if ! grep -qF 'restore_clock' <<<"${body}" || ! grep -qF 'echo_log_tail "${RL_FAIL_LOG}"' <<<"${body}" \
     || ! grep -qF 'U3) echo_leg_state U2; echo_leg_state B1 ;;' <<<"${body}" \
     || ! grep -qF 'echo_log_tail "${STATE_DIR}/location-state.${RL_FAIL_STATE,,}.log" "${STATE_MAX}" diag' <<<"${body}"; then
    echo "SELF-TEST FAIL (wiring): the EXIT trap no longer puts the guest clock back, or no longer shows a failing leg's log, the publishing legs before it and its location state through the gate" >&2
    fail=1
  fi
  if ! grep -qxF '  (( rc == 0 )) || rl_state_line || true' <<<"${body}" \
     || (( $(grep -n -m1 'rl_state_line' <<<"${body}" | cut -d: -f1) < $(grep -n -m1 'stop_logcat' <<<"${body}" | cut -d: -f1) )); then
    echo "SELF-TEST FAIL (wiring): the EXIT trap no longer prints a failure's resume state, once the leg's capture has ended" >&2
    fail=1
  fi
  for fn in echo_log_tail drive_target; do
    body="$(sed -n "/^${fn}() {/,/^}/p" <<<"${real_run}")"
    gate_line="$(grep -n 'logscan_gate host "${NEEDLE_DIR}" -- --sink' <<<"${body}" | cut -d: -f1 | head -n 1)"
    echo_line="$(grep -nE '^[[:space:]]*(cat|tail|head) ' <<<"${body}" | cut -d: -f1 | head -n 1)"
    if [[ -z "${gate_line}" || -z "${echo_line}" ]] || (( echo_line < gate_line )) \
       || (( "$(grep -cE '^[[:space:]]*(cat|tail|head) ' <<<"${body}")" != 1 )); then
      echo "SELF-TEST FAIL (wiring): ${fn} must gate (line ${gate_line:-none}) before its one echo (line ${echo_line:-none})" >&2
      fail=1
    fi
  done
  if sed '/^echo_log_tail() {/,/^}/d; /^drive_target() {/,/^}/d' <<<"${real_run}" \
       | grep -qE '(^|[;&|][[:space:]]*)[[:space:]]*(cat|tail|head|less|more)[[:space:]]+[^|]*(logcat|drivelog|drive\.|LOG_DIR)'; then
    echo "SELF-TEST FAIL (wiring): a captured log is echoed outside echo_log_tail/drive_target, i.e. before any gate" >&2
    fail=1
  fi
  if grep -qE 'wait-for-device|pm revoke|whitelist "-\$\{PKG\}"' <<<"${real_run}"; then
    echo "SELF-TEST FAIL (wiring): the runner waits for the device unbounded, revokes a permission without waiting for the store, or removes the battery-optimisation exemption" >&2
    fail=1
  fi
  local seal_line trap_line
  seal_line="$(grep -n -m1 '^logscan_seal host "${NEEDLE_DIR}" "${SEAL_EXTRA\[@\]}" || seal_rc=$?$' "${BASH_SOURCE[0]}")"
  trap_line="$(grep -n -m1 '^trap cleanup EXIT$' "${BASH_SOURCE[0]}")"
  if [[ -z "${seal_line}" || -z "${trap_line}" ]] || (( ${seal_line%%:*} > ${trap_line%%:*} )); then
    echo "SELF-TEST FAIL (wiring): the manifest must be sealed once, before the EXIT trap is armed" >&2
    fail=1
  fi

  body="$(sed -n '/^main() {/,/^}/p' <<<"${real_run}")"
  # Every restart of this job is a normal one: the shutdown proof is what
  # B1's start and B2's notice rest on.
  if grep -qE 'reboot_leg [A-Z0-9]+ abrupt' <<<"${body}" || (( $(grep -cE 'reboot_leg [A-Z0-9]+ graceful' <<<"${body}") != 2 )); then
    echo "SELF-TEST FAIL (wiring): job A restarts the guest twice, both normally (B1, B2)" >&2
    fail=1
  fi
  rl_order "${body}" "job A runs setup U1 R U2 B1 B2 U3 WU F, each leg's steps in order" \
    'install_fresh "${DEVICE}" "${apk}"' 'drive_target "${apk}" "${TARGET_SETUP}"' \
    'background_granted && fail "setup:' \
    '=== U1:' 'install_app "${DEVICE}" "${apk}" || fail "U1:' 'expect_notice U1 ' \
    'wait_for_cause U1 "${CAUSE_BACKGROUND}"' \
    '=== R:' 'install_app "${DEVICE}" "${apk}" || fail "R:' 'wait_for_notice_gone R' 'expect_quiet R ' \
    'notice_cause_latched "${CAUSE_BACKGROUND}" || fail "R:' \
    '=== U2:' 'grant_background U2' 'install_app "${DEVICE}" "${apk}" || fail "U2:' 'expect_resumed U2 ' \
    'notice_cause_latched "${CAUSE_BACKGROUND}" && fail "U2:' \
    '=== B1:' 'reboot_leg B1 graceful' 'start_logcat "${LOG_DIR}/logcat.b1.log" keep' 'expect_resumed B1 ' \
    '=== B2:' 'become_root B2' 'start_logcat "${B2_REVOKE_LOG}"' 'revoke_background_persisted B2' \
    'wait_for_no_service B2' 'if notice_cause_latched "${CAUSE_BACKGROUND}"; then' 'notice_posted || fail "B2:' \
    'notice_posted && fail "B2:' 'reopen B2 "${B2_REVOKE_LOG}"' 'reboot_leg B2 graceful' \
    'background_granted && fail "B2: ${BG_PERM} reads granted again' 'start_logcat "${B2_LOG}" keep' 'expect_quiet B2 "${B2_LOG}"' \
    'expect_notice B2 "${B2_LOG}"' 'wait_for_cause B2 "${CAUSE_BACKGROUND}"' \
    '=== U3:' 'grant_background U3' 'install_app "${DEVICE}" "${apk}" || fail "U3:' 'expect_resumed U3 ' \
    '=== WU:' 'wait_for_both_jobs WU' 'pref_set_in user_stopped <<<"${prefs}" && fail "WU:' 'stop_app WU' \
    'install_app "${DEVICE}" "${apk}" || fail "WU:' 'wait_for_user_stop WU' 'stop_unproven_latched && fail "WU:' \
    'wait_for_no_jobs WU' 'expect_quiet WU ' \
    '=== F:' 'reopen F ' 'wait_for_start_runs_over F' 'force_stop F' 'service_foreground && fail "F:' 'install_app "${DEVICE}" "${apk}" || fail "F:' 'package_stopped || fail "F:' \
    'expect_quiet F ' 'package_stopped || fail "F: the stopped state' || fail=1

  if (( fail )); then
    echo "run-android-resume.sh: self-test FAILED" >&2
    return 1
  fi
  echo "run-android-resume.sh: self-test passed (echo_log_tail withholds a tail the gate refuses, gates a leg's capture beside the setup's and prints the service's lines before it; the location state keeps no line that carries a position and is echoed only as diag; resume-lane-lib.sh's parsers, network toggle and prefs readers hold against fixtures and a stubbed guest; the gate and the library are sourced, the EXIT trap gates LOG_DIR, prints a failure's resume state in fixed tokens, puts the clock back and shows a failing leg's log only through the gate, every echo of a captured log is gated first, the manifest is sealed before the trap, and job A's legs run in order: setup U1 R U2 B1 B2 U3 WU F, both restarts normal, F force-stopping only once the start's first runs have ended)."
}

if [[ "${1:-}" == "--self-test" ]]; then
  run_self_test
  exit $?
fi

readonly RELAY_URL="${HAVEN_E2E_RELAY:-ws://10.0.2.2:7777}"
readonly B2_REVOKE_LOG="${LOG_DIR}/logcat.b2-revoke.log"
readonly B2_LOG="${LOG_DIR}/logcat.b2.log"

cleanup() {
  local rc=$?
  trap - EXIT
  stop_geo
  stop_logcat
  # Never let the diagnostic end the trap before the restores below it.
  (( rc == 0 )) || rl_state_line || true
  if ! restore_clock; then
    echo "ERROR: the guest clock could not be put back." >&2
    rc=1
  fi
  # A leg that never published: the publishing legs before it first, to read
  # it against, then its log, then the location state it ended in.
  case "${RL_FAIL_STATE}" in
    B1) echo_leg_state U2 ;;
    U3) echo_leg_state U2; echo_leg_state B1 ;;
  esac
  if [[ -n "${RL_FAIL_LOG}" && -f "${RL_FAIL_LOG}" ]]; then
    echo_log_tail "${RL_FAIL_LOG}"
  fi
  if [[ -n "${RL_FAIL_STATE}" ]]; then
    echo_log_tail "${STATE_DIR}/location-state.${RL_FAIL_STATE,,}.log" "${STATE_MAX}" diag
  fi
  # RED DRILL (never merged): a planted needle in what the diagnostics print.
  bash "${SCRIPT_DIR}/red-drill-needle.sh" || true
  echo "== Log-privacy gate over ${LOG_DIR} (Security Rules 6 and 15) =="
  if ! logscan_gate_dir host "${NEEDLE_DIR}" "${LOG_DIR}" "${LOGSCAN_REPORT}"; then
    echo "ERROR: log-privacy gate failed on the resume lane's logs — see the line(s) above." >&2
    rc=1
  fi
  exit "${rc}"
}

# The drive floor is what `flutter drive` prints on the HOST in a complete
# --keep-app-running transcript (run-m7-background-catchup.sh derives the 9).
# No relay log is captured here.
readonly -a SEAL_EXTRA=(--floor drive=9)
seal_rc=0
logscan_seal host "${NEEDLE_DIR}" "${SEAL_EXTRA[@]}" || seal_rc=$?
if (( seal_rc != 0 )); then
  echo "ERROR: could not seal this lane's needle manifest (rc ${seal_rc})." >&2
  exit 1
fi

trap cleanup EXIT

main() {
  local apk="${1:-}" prefs
  [[ -f "${apk}" ]] || fail "usage: run-android-resume.sh <android_resume_setup_test.apk>"
  [[ -f "${HAVEN_DIR}/${DRIVER_FILE}" ]] || fail "${DRIVER_FILE} missing."
  mkdir -p "${LOG_DIR}"
  echo "Android resume lane, job A — relay=${RELAY_URL}"
  # The fresh AVD's location switch and providers, up before anything waits on
  # a fix (location-ready-lib.sh). Infrastructure, never a leg's finding.
  if ! location_ready "${DEVICE}"; then
    echo "RESUME-LANE-INFRA: the emulator's location stack is ${LR_MSG}." >&2
    exit 75
  fi
  echo "location stack ${LR_MSG}"

  echo "=== setup: fresh install, drive, service running ==="
  install_fresh "${DEVICE}" "${apk}" || fail "setup: the fresh install did not complete."
  grant_perms
  start_logcat "${LOG_DIR}/logcat.setup.log"
  drive_target "${apk}" "${TARGET_SETUP}" "${LOG_DIR}/drive.setup.log"
  grep -aqF -- "${MARK_ARMED}" "${LOG_DIR}/drive.setup.log" || fail "setup: the drive never armed the service."
  service_foreground || fail "setup: the service is not running after the drive."
  background_granted && fail "setup: \"Allow all the time\" is already granted; U1 would prove nothing."

  echo "=== U1: update without \"Allow all the time\" ==="
  start_logcat "${LOG_DIR}/logcat.u1.log"
  install_app "${DEVICE}" "${apk}" || fail "U1: install -r did not complete."
  expect_notice U1 "${LOG_DIR}/logcat.u1.log"
  wait_for_cause U1 "${CAUSE_BACKGROUND}"

  echo "=== R: update again, nothing changed: no second notice ==="
  start_logcat "${LOG_DIR}/logcat.r.log"
  install_app "${DEVICE}" "${apk}" || fail "R: install -r did not complete."
  # The update cancels the package's notifications (U1's included); a run
  # that posted it again for the same cause would keep it up.
  wait_for_notice_gone R
  expect_quiet R "${LOG_DIR}/logcat.r.log"
  notice_cause_latched "${CAUSE_BACKGROUND}" || fail "R: BACKGROUND is no longer latched; a later update would notify again."
  echo "[R] PASS: no second notice for the same cause, no service, the cause still latched."

  echo "=== U2: update with \"Allow all the time\" ==="
  grant_background U2
  start_logcat "${LOG_DIR}/logcat.u2.log"
  install_app "${DEVICE}" "${apk}" || fail "U2: install -r did not complete."
  expect_resumed U2 "${LOG_DIR}/logcat.u2.log"
  notice_cause_latched "${CAUSE_BACKGROUND}" && fail "U2: BACKGROUND is still latched although it no longer holds; a later revoke would not notify."

  echo "=== B1: a normal restart with \"Allow all the time\" ==="
  reboot_leg B1 graceful
  start_logcat "${LOG_DIR}/logcat.b1.log" keep
  expect_resumed B1 "${LOG_DIR}/logcat.b1.log"

  echo "=== B2: \"Allow all the time\" revoked, Haven opened, a normal restart ==="
  become_root B2
  start_logcat "${B2_REVOKE_LOG}"
  revoke_background_persisted B2
  background_granted && fail "B2: ${BG_PERM} still reads back as granted."
  # The revoke kills the process; whatever its sticky restart does, it has
  # done once no record of the service is left.
  wait_for_no_service B2
  local refused=0
  if notice_cause_latched "${CAUSE_BACKGROUND}"; then
    # The sticky restart was refused: its notice is THE notice for the cause.
    refused=1
    notice_posted || fail "B2: BACKGROUND is latched but no notice is posted."
    echo "[B2] the revoke's restart was refused before the reopen: notice posted, cause latched."
  else
    notice_posted && fail "B2: a notice is posted but BACKGROUND is not latched."
  fi
  reopen B2 "${B2_REVOKE_LOG}"
  reboot_leg B2 graceful
  # A grant back after the boot is a precondition the lane failed to set, not
  # a resume verdict: the rule would rightly start the service.
  background_granted && fail "B2: ${BG_PERM} reads granted again after the restart; the revoke did not survive it."
  start_logcat "${B2_LOG}" keep
  if (( refused )); then
    expect_quiet B2 "${B2_LOG}"
    notice_cause_latched "${CAUSE_BACKGROUND}" || fail "B2: the cause latched before the reopen is gone after the boot."
    echo "[B2] PASS: notified once, before the reopen; the boot starts nothing and posts nothing."
  else
    expect_notice B2 "${B2_LOG}"
    wait_for_cause B2 "${CAUSE_BACKGROUND}"
    grep -aqF -- "${MARK_SYSTEM_START}" "${B2_LOG}" && fail "B2: the boot started the service although the resume rule refuses it."
    echo "[B2] PASS: notified once, after the boot; no service."
  fi

  echo "=== U3: update with \"Allow all the time\" again ==="
  grant_background U3
  start_logcat "${LOG_DIR}/logcat.u3.log"
  install_app "${DEVICE}" "${apk}" || fail "U3: install -r did not complete."
  expect_resumed U3 "${LOG_DIR}/logcat.u3.log"

  echo "=== WU: Task Manager's Stop, then an update ==="
  wait_for_both_jobs WU "${LOG_DIR}/logcat.u3.log"
  prefs="$(resume_prefs)"
  pref_set_in user_stopped <<<"${prefs}" && fail "WU: the user-stop latch reads set while sharing runs."
  pref_set_in stop_unproven <<<"${prefs}" && fail "WU: the unproven-end latch reads set while sharing runs."
  start_logcat "${LOG_DIR}/logcat.wu.log"
  stop_app WU
  install_app "${DEVICE}" "${apk}" || fail "WU: install -r did not complete."
  # The Stop's record is REASON_USER_REQUESTED in Task Manager's own words,
  # not the update's force-stop text, and the update finds no process to kill,
  # so no later record hides it: the verdict is the user's stop, whichever
  # run read it first.
  wait_for_user_stop WU
  stop_unproven_latched && fail "WU: the unproven-end latch is set although the Stop's own record names it."
  wait_for_no_jobs WU
  expect_quiet WU "${LOG_DIR}/logcat.wu.log"
  echo "[WU] PASS: the Stop latched across the update; nothing started, no notice, no job left."

  echo "=== F: Force stop, then an update ==="
  # Haven opened first (the user's start clears WU's latch), so the force stop
  # stops a running service and only the stopped state can hold the update.
  start_logcat "${LOG_DIR}/logcat.f.log"
  reopen F "${LOG_DIR}/logcat.f.log"
  # The start's first runs are due at once (run 49191000605: a force stop half
  # a second after it read back not stopped), so the stop waits them out.
  wait_for_start_runs_over F
  force_stop F "${LOG_DIR}/logcat.f.log"
  service_foreground && fail "F: the service still runs after the force stop."
  install_app "${DEVICE}" "${apk}" || fail "F: install -r did not complete."
  package_stopped || fail "F: the update cleared the stopped state a force stop set."
  expect_quiet F "${LOG_DIR}/logcat.f.log"
  package_stopped || fail "F: the stopped state is gone after the update's window."
  echo "[F] PASS: the stopped state survives the update; nothing started, no notice."

  echo "Android resume lane, job A: ALL LEGS PASSED (U1 R U2 B1 B2 U3 WU F)"
}

main "$@"
