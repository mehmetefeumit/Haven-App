#!/usr/bin/env bash
# Android resume lane, job B: the user's Stop is honoured, never undone — by a
# restart, by the resume watchdog or by the catch-up worker — and a sudden
# power-off with sharing on leaves sharing stopped with one notice (owner-
# directed 2026-12-11/12; ResumeWatchdog.kt, CatchupStopGate.kt,
# ShutdownProof.kt, ResumeRule.kt decideResume). Job A
# (run-android-resume.sh) runs the update and normal-restart legs on its own
# emulator; both share resume-lane-lib.sh.
#
# Legs, each over the state the one before it left:
#   setup  as job A's, then "Allow all the time" granted and both jobs' first
#          runs since the drive's task start over, so K's kill cannot land
#          between a run's end and WorkManager's registration of its next job.
#   K      the battery-optimisation exemption granted, the app process killed
#          with SIGKILL as a low-memory kill would: the system restarts the
#          sticky service, which passes the gate and publishes. The host's
#          relay-connection counter sees that start's connections, so C's
#          "no new connection" is a count that can move. Then the positive
#          control for W's and C's "no catch-up Dart": a catch-up run while
#          sharing runs (made due and forced, unless one already has) reaches
#          its Dart through the CI dispatcher (`[M7CI] ws:// loopback opt-in
#          armed`, then `[CatchupWorker] wake: FGS alive — skip`), and its work
#          stays enqueued: a dump shows both jobs neither queued nor running
#          and held to run later, under whatever ids.
#   S      Task Manager's Stop, then at once a normal restart, with no Haven
#          run in between: the boot latches a stop verdict (user_stopped from
#          Android's exit record, or stop_unproven when the record did not
#          persist — never asserted which) and starts nothing; no notice with
#          user_stopped (over a short window: the run latches before it
#          decides), exactly one (its cause UNKNOWN) with stop_unproven.
#   reopen Haven opened (sharing started by the user, which clears both
#          latches and the UNKNOWN cause).
#   N      a sudden power-off with sharing on (`reboot -p`, straight to init:
#          no ACTION_SHUTDOWN, so no shutdown proof): nothing starts,
#          stop_unproven is latched and exactly one notice posted, its cause
#          UNKNOWN.
#   reopen
#   W      both jobs' first runs since the reopen over, then the guest's
#          network OFF, so only the unconstrained watchdog can run; Task
#          Manager's Stop, the exemption still granted: the watchdog, made
#          due and force-run, latches the stop; no service, no notice, no new
#          Haven activity; both jobs cancelled; no catch-up wake ran its Dart.
#          The network is back on after W and in every exit path.
#   W2     a normal restart: the boot starts nothing and posts no notice, the
#          latch survives it, and neither job is scheduled again.
#   reopen
#   C      the guest's network OFF before Haven is opened, so the catch-up's
#          first run, due at once, cannot run while sharing does; both jobs
#          armed and the watchdog's first run done; Task Manager's Stop; the
#          network back, the catch-up's job run (by itself or forced): the
#          native gate latches the stop before any Dart runs — both jobs
#          cancelled, no `[CatchupWorker]` line, and the relay saw no new
#          connection.
#
# WorkManager runs a periodic worker only once it is due (a forced run before
# then is rescheduled, docs/E2E_TROUBLESHOOTING.md), so K and W move the guest
# clock forward, auto time off, and put it back before the next restart, as
# every exit path does (cleanup); C's run is its first, due without a move.
#
# Every wait is a bounded poll on a positive marker; an absence is read once
# after the marker that its decision ran, or over a named window (expect_quiet)
# where no marker exists.
#
# Usage (CI — the setup APK prebuilt before the emulator boots):
#   bash tooling/e2e/ci/run-android-resume-stop.sh /tmp/integration-apks/android_resume_setup_test.apk
#
# Required env, as job A's; optional env, job A's and:
#   RESUME_WATCHDOG_TIMEOUT  seconds of force-run rounds for one worker run's
#                            effect (default 120: the first round after a stop
#                            is ForceStopRunnable's, run-m7-background-catchup.sh).
#   RESUME_NET_TIMEOUT       seconds for the guest's network to go, or to come
#                            back (default 60).
#   RESUME_REOPEN_TIMEOUT    seconds for opening Haven to start sharing (default 120).
#
# Writes /tmp/resume-logs/ (per-leg logcat and the drive log, uploaded), every
# file of it through the log-privacy gate first; and, not uploaded,
# /tmp/resume-location-state/ (the platform's location state as each publishing
# leg ended), which a failure prints through the same gate. Needs passwordless
# sudo for the host's iptables counter (the GitHub runner has it).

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
  local step
  for step in 'network_restore' 'relay_syn_disarm' 'restore_clock' 'echo_log_tail "${RL_FAIL_LOG}"' \
    'echo_log_tail "${STATE_DIR}/location-state.${RL_FAIL_STATE,,}.log" "${STATE_MAX}" diag'; do
    if ! grep -qF -- "${step}" <<<"${body}"; then
      echo "SELF-TEST FAIL (wiring): the EXIT trap no longer runs '${step}' (the network back on, the relay counter removed, the clock back, a failing leg's log and its location state through the gate)" >&2
      fail=1
    fi
  done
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
    echo "SELF-TEST FAIL (wiring): the runner waits for the device unbounded, revokes a permission without waiting for the store, or removes the battery-optimisation exemption (with it gone Android could refuse a restart, and W would not prove the user's Stop is what stops it)" >&2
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
  # S and W2 restart normally, N suddenly; S's restart follows its Stop with
  # nothing between them that could run Haven.
  if (( $(grep -cE 'reboot_leg [A-Z0-9]+ abrupt' <<<"${body}") != 1 )) || ! grep -qF 'reboot_leg N abrupt' <<<"${body}" \
     || (( $(grep -cE 'reboot_leg [A-Z0-9]+ graceful' <<<"${body}") != 2 )); then
    echo "SELF-TEST FAIL (wiring): job B restarts the guest normally in S and W2 and suddenly in N, once each" >&2
    fail=1
  fi
  if [[ "$(grep -A1 -F 'stop_app S' <<<"${body}" | tail -n 1 | sed -E 's/^[[:space:]]+//')" != 'reboot_leg S graceful' ]]; then
    echo "SELF-TEST FAIL (wiring): S's restart must follow its Stop at once" >&2
    fail=1
  fi
  rl_order "${body}" "job B runs setup K S reopen N reopen W W2 reopen C, each leg's steps in order" \
    'relay_syn_arm setup' 'install_fresh "${DEVICE}" "${apk}"' 'drive_target "${apk}" "${TARGET_SETUP}"' \
    'REOPENED_AT="$(guest_epoch)"' 'grant_background setup' 'wait_for_start_runs_over setup' \
    '=== K:' 'syn_before="$(relay_syns)"' 'become_root K' 'start_logcat "${K_LOG}"' 'expect_resumed K ' \
    '(( syn_after > syn_before ))' 'advance_clock K ' \
    'force_run_job K 1 log_has "${K_LOG}" "${MARK_CATCHUP_FGS_SKIP}" "${MARK_CI_LOOPBACK}"' \
    'service_foreground || fail "K:' 'wait_for_jobs_held K "${K_LOG}"' 'restore_clock || fail "K:' \
    '=== S:' 'stop_app S' 'reboot_leg S graceful' 'start_logcat "${S_LOG}" keep' 'wait_for_stop_latch S' \
    'if pref_set_in user_stopped <<<"${prefs}"; then' 'expect_settled S "${S_LOG}"' \
    'expect_notice S "${S_LOG}"' 'wait_for_cause S "${CAUSE_UNKNOWN}"' 'expect_no_ui S' \
    'reopen N ' \
    'notice_cause_latched "${CAUSE_UNKNOWN}" && fail "N:' 'reboot_leg N abrupt' 'start_logcat "${N_LOG}" keep' \
    'wait_for_unproven N' 'user_stop_latched && fail "N:' 'expect_notice N "${N_LOG}"' \
    'wait_for_cause N "${CAUSE_UNKNOWN}"' 'expect_no_ui N' \
    '=== W:' 'reopen W ' 'become_root W' 'start_logcat "${W_LOG}"' 'wait_for_both_jobs W' 'wait_for_start_runs_over W' 'network_off W' 'stop_app W' \
    'expect_jobs W 1 1 "${W_LOG}"' \
    'start_logcat "${W_STOP_LOG}"' '(( now > K_SKEW_TO )) || now="${K_SKEW_TO}"' 'advance_clock W ' 'force_run_job W 0 user_stop_latched' 'expect_honoured W "${W_STOP_LOG}"' 'wait_for_no_jobs W' \
    'expect_no_catchup_wake W "${W_STOP_LOG}"' 'network_restore || fail "W:' 'restore_clock || fail "W:' \
    '=== W2:' 'reboot_leg W2 graceful' 'start_logcat "${W2_LOG}" keep' 'expect_quiet W2 ' \
    'user_stop_latched || fail "W2:' 'expect_jobs W2 0 0 "${W2_LOG}"' 'expect_no_ui W2' \
    '=== C:' 'network_off C' 'start_logcat "${C_LOG}"' 'reopen C ' 'wait_for_both_jobs C' \
    'wait_for_watchdog_rearmed C' 'stop_app C' 'expect_jobs C 1 1 "${C_LOG}"' 'syn_before="$(relay_syns)"' 'start_logcat "${C_STOP_LOG}"' \
    'network_restore || fail "C:' 'force_run_job C 1 user_stop_latched' 'expect_honoured C ' 'wait_for_no_jobs C' \
    'expect_no_catchup_wake C ' '[[ "${syn_after}" == "${syn_before}" ]]' || fail=1
  # K's verdict on the jobs is its one polled wait, and nothing reads them
  # after it (run 49509346722: a separate read found the watchdog's job
  # missing). Run against a guest whose dumps show the forced catch-up still
  # running, then the watchdog's job missing, then both idle and held, the
  # catch-up under its own id as in run 49546436401, then the watchdog's
  # missing again, K's steps from its control on pass on the third dump, run
  # no job and read no fourth.
  local k_body k_tail k_tmp k_got k_rc=0
  k_body="$(sed -n '/=== K:/,/=== S:/p' <<<"${body}")"
  if (( $(grep -cE 'expect_jobs|job_ids|job_id |job_dump|dumpsys jobscheduler|wait_for_[a-z_]*(jobs|runs|rearmed)' <<<"${k_body}") != 1 )); then
    echo "SELF-TEST FAIL (wiring): K reads the job list only in its one polled wait, wait_for_jobs_held" >&2
    fail=1
  fi
  k_tail="$(sed -n '/service_foreground || fail "K:/,/restore_clock || fail "K:/p' <<<"${body}" | sed '1d;$d')"
  k_tmp="$(mktemp -d)"
  _rl_stub_adb "${k_tmp}"
  _k_dump() { # <id:kind:!active>... — a job list holding those jobs of Haven's, each held to run later and not queued
    local j
    echo "Registered $# jobs:"
    for j in "$@"; do
      printf '  JOB #u0a190/%s: 1 %s\n    Required constraints: %s [0x9]\n    Run time: earliest=+14m0s0ms, latest=none\n    Ready: false (job=false user=true !restricted=true !pending=true !active=%s !backingup=true comp=true)\n' \
        "${j%%:*}" "${SYSTEMJOB_COMPONENT}" "$( [[ "$(cut -d: -f2 <<<"${j}")" == c ]] && echo 'TIMING_DELAY CONNECTIVITY' || echo 'TIMING_DELAY' )" "${j##*:}"
    done
  }
  _k_dump 8:w:true 7:c:false > "${k_tmp}/jobs.1"
  _k_dump 7:c:true > "${k_tmp}/jobs.2"
  _k_dump 10:w:true 7:c:true > "${k_tmp}/jobs.3"
  _k_dump 7:c:true > "${k_tmp}/jobs.4"
  printf '%s\n' "${k_tail}" > "${k_tmp}/k_tail.sh"
  RESUME_NOTICE_TIMEOUT=30 PATH="${k_tmp}:${PATH}" bash -c 'set -euo pipefail; source "$1"; K_LOG="$2"; source "$3"' \
    _ "${SCRIPT_DIR}/resume-lane-lib.sh" "${k_tmp}/k.log" "${k_tmp}/k_tail.sh" >"${k_tmp}/out" 2>&1 || k_rc=$?
  k_got="$(grep -c 'shell dumpsys jobscheduler' "${k_tmp}/calls" || true)"
  if [[ -z "${k_tail}" ]] || (( k_rc != 0 || k_got != 3 )) || grep -q 'cmd jobscheduler run' "${k_tmp}/calls"; then
    echo "SELF-TEST FAIL (K jobs): K's steps after its control must pass on the first dump that shows both jobs idle and held, whatever their ids, run no job and read none after it (rc ${k_rc}, ${k_got} reads): $(tail -n 1 "${k_tmp}/out")" >&2
    fail=1
  fi
  rm -rf "${k_tmp}"
  # W runs with the guest's network off from before the Stop until after the
  # stop is honoured, so the catch-up cannot be the run that latched it; C
  # turns it off before the start that arms the catch-up and back on only after
  # the Stop, so the catch-up's first run is the one after the Stop.
  local net_off net_on latched
  net_off="$(grep -nF 'network_off W' <<<"${body}" | cut -d: -f1 | head -n 1)"
  net_on="$(grep -nF 'network_restore || fail "W:' <<<"${body}" | cut -d: -f1 | head -n 1)"
  latched="$(grep -nF 'force_run_job W 0 user_stop_latched' <<<"${body}" | cut -d: -f1 | head -n 1)"
  if [[ -z "${net_off}" || -z "${net_on}" || -z "${latched}" ]] || (( net_off > latched || net_on < latched )); then
    echo "SELF-TEST FAIL (wiring): W's watchdog run must happen with the network off" >&2
    fail=1
  fi
  local c_off c_start c_stop c_on
  c_off="$(grep -nF 'network_off C' <<<"${body}" | cut -d: -f1 | head -n 1)"
  c_start="$(grep -nF 'reopen C ' <<<"${body}" | cut -d: -f1 | head -n 1)"
  c_stop="$(grep -nF 'stop_app C' <<<"${body}" | cut -d: -f1 | head -n 1)"
  c_on="$(grep -nF 'network_restore || fail "C:' <<<"${body}" | cut -d: -f1 | head -n 1)"
  if [[ -z "${c_off}" || -z "${c_start}" || -z "${c_stop}" || -z "${c_on}" ]] || (( c_off > c_start || c_on < c_stop )) \
     || (( $(grep -cE '(^|[^_])network_off ' <<<"${body}") != 2 )) \
     || grep -qE '(advance_clock|become_root) C' <<<"${body}"; then
    echo "SELF-TEST FAIL (wiring): C's network is off from before its start until after its Stop, only W and C turn it off, and C leaves the clock alone" >&2
    fail=1
  fi

  if (( fail )); then
    echo "run-android-resume-stop.sh: self-test FAILED" >&2
    return 1
  fi
  echo "run-android-resume-stop.sh: self-test passed (echo_log_tail withholds a tail the gate refuses, gates a leg's capture beside the setup's and prints the service's lines before it; the location state keeps no line that carries a position and is echoed only as diag; resume-lane-lib.sh's parsers, network toggle and prefs readers hold against fixtures and a stubbed guest; the gate and the library are sourced, the EXIT trap gates LOG_DIR, prints a failure's resume state in fixed tokens, turns the network back on, removes the relay counter, puts the clock back and shows a failing leg's log only through the gate, every echo of a captured log is gated first, the manifest is sealed before the trap, and job B's legs run in order: setup K S reopen N reopen W W2 reopen C, setup ending only once both jobs' first runs since the drive's start have ended, S and W2 restarting normally and N suddenly, S's restart right after its Stop, K's verdict on both jobs the first dump that shows each neither queued nor running and held to run later, whatever its id, with no read after it, W stopping only once both jobs' first runs have ended and C once the watchdog's has, each reading both jobs once after the Stop with its capture shown on a failure, and judging what follows from a capture started after the Stop, W's watchdog run with the network off, C's network off from before its start until after its Stop and its clock left alone)."
}

if [[ "${1:-}" == "--self-test" ]]; then
  run_self_test
  exit $?
fi

readonly RELAY_URL="${HAVEN_E2E_RELAY:-ws://10.0.2.2:7777}"
readonly S_LOG="${LOG_DIR}/logcat.s.log"
readonly N_LOG="${LOG_DIR}/logcat.n.log"
readonly W_LOG="${LOG_DIR}/logcat.w.log"
readonly W_STOP_LOG="${LOG_DIR}/logcat.w-stop.log"
readonly W2_LOG="${LOG_DIR}/logcat.w2.log"
readonly C_LOG="${LOG_DIR}/logcat.c.log"
readonly C_STOP_LOG="${LOG_DIR}/logcat.c-stop.log"
readonly K_LOG="${LOG_DIR}/logcat.k.log"
# The guest clock K's control set; W's watchdog run is made due past it.
K_SKEW_TO=0

cleanup() {
  local rc=$?
  trap - EXIT
  stop_geo
  stop_logcat
  # Never let the diagnostic end the trap before the restores below it.
  (( rc == 0 )) || rl_state_line || true
  if ! network_restore; then
    echo "ERROR: the guest's network did not come back after W turned it off." >&2
    rc=1
  fi
  if ! relay_syn_disarm; then
    echo "ERROR: the host's relay connection counter could not be removed." >&2
    rc=1
  fi
  if ! restore_clock; then
    echo "ERROR: the guest clock could not be put back." >&2
    rc=1
  fi
  # A leg that never published (K, this job's one publishing leg): its log,
  # then the location state it ended in.
  if [[ -n "${RL_FAIL_LOG}" && -f "${RL_FAIL_LOG}" ]]; then
    echo_log_tail "${RL_FAIL_LOG}"
  fi
  if [[ -n "${RL_FAIL_STATE}" ]]; then
    echo_log_tail "${STATE_DIR}/location-state.${RL_FAIL_STATE,,}.log" "${STATE_MAX}" diag
  fi
  # RED DRILL (never merged): a truncated capture; the scan must refuse it.
  sed -i '2,$d' "${LOG_DIR}/drive.setup.log" || true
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
  local apk="${1:-}" prefs records now syn_before syn_after
  [[ -f "${apk}" ]] || fail "usage: run-android-resume-stop.sh <android_resume_setup_test.apk>"
  [[ -f "${HAVEN_DIR}/${DRIVER_FILE}" ]] || fail "${DRIVER_FILE} missing."
  mkdir -p "${LOG_DIR}"
  echo "Android resume lane, job B — relay=${RELAY_URL}"
  # The fresh AVD's location switch and providers, up before anything waits on
  # a fix (location-ready-lib.sh). Infrastructure, never a leg's finding.
  if ! location_ready "${DEVICE}"; then
    echo "RESUME-LANE-INFRA: the emulator's location stack is ${LR_MSG}." >&2
    exit 75
  fi
  echo "location stack ${LR_MSG}"
  relay_syn_arm setup

  echo "=== setup: fresh install, drive, service running, \"Allow all the time\" ==="
  install_fresh "${DEVICE}" "${apk}" || fail "setup: the fresh install did not complete."
  grant_perms
  start_logcat "${LOG_DIR}/logcat.setup.log"
  drive_target "${apk}" "${TARGET_SETUP}" "${LOG_DIR}/drive.setup.log"
  REOPENED_AT="$(guest_epoch)"
  grep -aqF -- "${MARK_ARMED}" "${LOG_DIR}/drive.setup.log" || fail "setup: the drive never armed the service."
  service_foreground || fail "setup: the service is not running after the drive."
  grant_background setup
  # A SIGKILL after WorkManager cancels a finished run's job and before it
  # registers the next leaves that work with no job, which nothing re-registers
  # in the restarted process (runs 50846762331, 51880956028: no catch-up job
  # for all of K's 120 s; docs/E2E_TROUBLESHOOTING.md failure mode 33, S5).
  wait_for_start_runs_over setup

  echo "=== K: the process killed, battery optimisation off ==="
  adb -s "${DEVICE}" shell cmd deviceidle whitelist "+${PKG}" >/dev/null 2>&1 \
    || fail "K: could not exempt ${PKG} from battery optimisation."
  local pid
  pid="$(app_pid)"
  [[ "${pid}" =~ ^[0-9]+$ ]] || fail "K: no single process for ${PKG} (got '${pid}')."
  syn_before="$(relay_syns)"
  [[ "${syn_before}" =~ ^[0-9]+$ ]] || fail "K: the relay connection counter is unreadable."
  # Root before the capture (adbd's restart ends a running logcat): the
  # control below moves the guest clock.
  become_root K
  start_logcat "${K_LOG}"
  # The debug app's own uid may signal it: a SIGKILL, as a low-memory kill
  # delivers, with no chance to stop the service cleanly.
  adb -s "${DEVICE}" shell run-as "${PKG}" kill -9 "${pid}" >/dev/null 2>&1 || fail "K: could not kill ${PKG}."
  expect_resumed K "${K_LOG}"
  syn_after="$(relay_syns)"
  # The restarted service published through new connections: a counter that
  # did not see them would make C's "no new connection" prove nothing.
  [[ "${syn_after}" =~ ^[0-9]+$ ]] && (( syn_after > syn_before )) \
    || fail "K: the host's relay counter saw no connection from the restarted service (${syn_before} -> ${syn_after:-unreadable}); C could not tell a connection from none."
  # The positive control for W's and C's "no catch-up Dart": with sharing
  # running, a catch-up run — made due and forced, unless one already has —
  # boots the CI dispatcher (the ws:// loopback opt-in, so its wake could
  # reach the relay) and the production wake body, which skips on the running
  # service. Those lines are what W and C require to be absent; the skip
  # returns success, so the periodic work stays enqueued for the legs after K.
  now="$(guest_epoch)"
  [[ "${now}" =~ ^[0-9]+$ ]] || fail "K: the guest clock is unreadable."
  K_SKEW_TO=$(( now + SKEW_STEP_SECS ))
  advance_clock K "the catch-up's run" "${K_SKEW_TO}"
  force_run_job K 1 log_has "${K_LOG}" "${MARK_CATCHUP_FGS_SKIP}" "${MARK_CI_LOOPBACK}" \
    || fail_with_log "${K_LOG}" "K: no catch-up run reached its Dart through the CI dispatcher within ${WATCHDOG_TIMEOUT}s; W's and C's \"no catch-up Dart\" could not fail."
  service_foreground || fail "K: the service is not running after the catch-up's control run."
  # Polled, and the verdict itself: a run's end takes its job out of the list
  # for a moment, and with the clock moved WorkManager can start the
  # watchdog's run in-process at any schedule pass (run 49509346722: a read
  # just after the move found its job missing).
  wait_for_jobs_held K "${K_LOG}"
  restore_clock || fail "K: the guest clock could not be put back."
  echo "[K] PASS: the sticky restart resumed and published; a catch-up run reached its Dart (control)."

  echo "=== S: Task Manager's Stop, then at once a normal restart ==="
  prefs="$(resume_prefs)"
  pref_set_in user_stopped <<<"${prefs}" && fail "S: the user-stop latch reads set while sharing runs."
  pref_set_in stop_unproven <<<"${prefs}" && fail "S: the unproven-end latch reads set while sharing runs."
  stop_app S
  reboot_leg S graceful
  start_logcat "${S_LOG}" keep
  # The verdict the boot latched is the positive marker that its run read the
  # stop; the run latches it before it decides.
  wait_for_stop_latch S
  prefs="$(resume_prefs)"
  if pref_set_in user_stopped <<<"${prefs}"; then
    # Latched before the boot's run decides: the window in which it finishes.
    expect_settled S "${S_LOG}"
    echo "[S] the boot read the user's Stop from Android's exit record."
  else
    # No exit record survived the restart: an end Haven cannot tell from a
    # sudden power-off, notified once.
    expect_notice S "${S_LOG}"
    wait_for_cause S "${CAUSE_UNKNOWN}"
    echo "[S] the boot could not tell the Stop from a sudden end."
  fi
  grep -aqF -- "${MARK_SYSTEM_START}" "${S_LOG}" && fail "S: the boot started the service the user stopped."
  service_foreground && fail "S: a service runs although the user stopped Haven."
  expect_no_ui S
  assert_no_crash S
  echo "[S] PASS: a stop verdict latched; nothing started, at most the one notice for an unproven end."

  echo "=== N: a sudden power-off with sharing on ==="
  start_logcat "${LOG_DIR}/logcat.reopen-n.log"
  reopen N "${LOG_DIR}/logcat.reopen-n.log"
  notice_cause_latched "${CAUSE_UNKNOWN}" && fail "N: UNKNOWN is still latched after the user's start; N's notice would be withheld."
  reboot_leg N abrupt
  start_logcat "${N_LOG}" keep
  wait_for_unproven N
  user_stop_latched && fail "N: the user-stop latch is set, but nothing stopped Haven."
  expect_notice N "${N_LOG}"
  wait_for_cause N "${CAUSE_UNKNOWN}"
  grep -aqF -- "${MARK_SYSTEM_START}" "${N_LOG}" && fail "N: the boot started the service after an end with no shutdown proof."
  expect_no_ui N
  echo "[N] PASS: the unproven end latched, nothing started, one notice for it."

  echo "=== W: network off, Task Manager's Stop: the watchdog honours it ==="
  start_logcat "${LOG_DIR}/logcat.reopen-w.log"
  reopen W "${LOG_DIR}/logcat.reopen-w.log"
  # Root before the capture: adbd's restart ends a running logcat.
  become_root W
  start_logcat "${W_LOG}"
  wait_for_both_jobs W
  # Both immediate first runs are over (the network is on, so the catch-up's
  # runs too): a watchdog run left pending latches the Stop by itself, and a
  # Stop between a run and its job's re-registration can, we infer, leave that
  # job missing (runs 49080125421 and 49440033904: a job gone when W read them).
  wait_for_start_runs_over W
  network_off W
  records="$(haven_activity_records)"
  stop_app W
  expect_jobs W 1 1 "${W_LOG}"
  # A fresh capture, as in C: a catch-up wake the running app made before the
  # Stop is not this leg's subject (run 49134578180: "FGS alive — skip" three
  # seconds before it). With the network off, no catch-up can run between the
  # Stop and this capture.
  start_logcat "${W_STOP_LOG}"
  now="$(guest_epoch)"
  [[ "${now}" =~ ^[0-9]+$ ]] || fail "W: the guest clock is unreadable."
  # Past any run made while K's control had the clock ahead, too.
  (( now > K_SKEW_TO )) || now="${K_SKEW_TO}"
  advance_clock W "the watchdog's run" "$(( now + SKEW_STEP_SECS ))"
  force_run_job W 0 user_stop_latched \
    || fail_with_log "${W_STOP_LOG}" "W: no watchdog run recorded the user's stop within ${WATCHDOG_TIMEOUT}s."
  expect_honoured W "${W_STOP_LOG}" "${records}"
  wait_for_no_jobs W
  expect_no_catchup_wake W "${W_STOP_LOG}"
  network_restore || fail "W: the guest's network did not come back within ${NET_TIMEOUT}s."
  restore_clock || fail "W: the guest clock could not be put back."

  echo "=== W2: a normal restart after the user's Stop ==="
  reboot_leg W2 graceful
  start_logcat "${W2_LOG}" keep
  expect_quiet W2 "${W2_LOG}"
  user_stop_latched || fail "W2: the user-stop latch did not survive the restart."
  expect_jobs W2 0 0 "${W2_LOG}"
  expect_no_ui W2
  echo "[W2] PASS: the boot starts nothing, posts no notice, keeps the latch and schedules neither job."

  echo "=== C: Task Manager's Stop: the catch-up honours it before any Dart runs ==="
  # The network off before the start arms the catch-up: its first run, due at
  # once, waits for a network, so it is still owed when the network is back
  # after the Stop, and the clock never moves (run 49141388260: moved past a
  # first run made at the start, the forced runs came before schedule and
  # WorkManager never asked the gate).
  network_off C
  start_logcat "${C_LOG}"
  reopen C "${C_LOG}"
  wait_for_both_jobs C
  # The watchdog's immediate first run is over and its next is 15 minutes out,
  # so the catch-up is the only run due.
  wait_for_watchdog_rearmed C
  records="$(haven_activity_records)"
  stop_app C
  expect_jobs C 1 1 "${C_LOG}"
  syn_before="$(relay_syns)"
  [[ "${syn_before}" =~ ^[0-9]+$ ]] || fail "C: the relay connection counter is unreadable."
  # A fresh capture, then the network back: the catch-up may now run by itself
  # or be forced, and either run meets the gate.
  start_logcat "${C_STOP_LOG}"
  network_restore || fail "C: the guest's network did not come back within ${NET_TIMEOUT}s."
  force_run_job C 1 user_stop_latched \
    || fail_with_log "${C_STOP_LOG}" "C: no catch-up run recorded the user's stop within ${WATCHDOG_TIMEOUT}s."
  expect_honoured C "${C_STOP_LOG}" "${records}"
  wait_for_no_jobs C
  expect_no_catchup_wake C "${C_STOP_LOG}"
  syn_after="$(relay_syns)"
  [[ "${syn_after}" == "${syn_before}" ]] \
    || fail "C: the relay saw ${syn_before} -> ${syn_after:-unreadable} connections; something of Haven's reached it after the user's Stop."
  echo "[C] PASS: the catch-up latched the stop natively; both jobs gone, no Dart, no relay connection."

  echo "Android resume lane, job B: ALL LEGS PASSED (K S N W W2 C)"
}

main "$@"
