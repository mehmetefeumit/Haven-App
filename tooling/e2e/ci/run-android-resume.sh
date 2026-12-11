#!/usr/bin/env bash
# Android resume lane: background sharing comes back with NO UI launch after an
# app update, a reboot and a process kill, and posts the resume notice instead
# of a silently broken service when it may not (owner-directed 2026-11-26,
# OD-R2/OD-R3; BootResumeReceiver, ResumeRule.kt decideResume, and the Dart
# system-start gate in background_resume_gate.dart).
#
# Legs, each over the state the one before it left:
#   setup  fresh install, the setup drive (real keyring identity, a circle with
#          an accepted peer on the CI relay, sharing on, the CURRENT background
#          disclosure accepted, the service RUNNING) — "Allow all the time" is
#          NOT granted.
#   U1     `install -r` (MY_PACKAGE_REPLACED, the process killed): the resume
#          notice is posted, no service runs, nothing crashed.
#   U2     "Allow all the time" granted, `install -r` again: the service starts
#          as a SYSTEM start, passes the gate and publishes; no notice.
#   B1     the guest powered off and booted (BOOT_COMPLETED — a phone that
#          died): the same proof as U2.
#   B2     "Allow all the time" revoked — waited onto the permission store, and
#          read back as revoked after the boot — the guest restarted: the
#          notice is posted after the boot and no service runs; or, when the
#          revoke's kill already had its sticky restart refused (notice + stop)
#          before the reboot, the boot starts no service.
#   U3     granted again, `install -r`: running and publishing again (K's
#          starting state).
#   K      the battery-optimisation exemption granted, the app process killed
#          with SIGKILL as a low-memory kill would: the system restarts the
#          sticky service, which passes the gate and publishes. Proven for that
#          condition only — without the exemption Android 12+ may refuse the
#          restart, and the copy says so.
#   W      Task Manager's Stop (`cmd activity stop-app`: the process and the
#          service gone, the app's jobs kept), the exemption still granted:
#          the resume watchdog's job (ResumeWatchdog.kt), made due and
#          force-run, restarts the service as a SYSTEM start that passes the
#          gate and brings its session up; no notice, no Haven activity. No
#          publish is asserted: the guest clock runs ahead of the relay's.
#   W2     the exemption removed, stopped again: Android refuses the
#          watchdog's background start, so its run posts the resume notice and
#          records it; a second due run, proven by Android's second refusal,
#          does not post it again.
#
# WorkManager runs a periodic worker only once it is due (a forced run before
# then is rescheduled, docs/E2E_TROUBLESHOOTING.md), so before each forced run
# W and W2 move the guest clock SKEW_STEP_SECS past its current reading, auto
# time off; the clock only moves forward until W2 ends, then it and auto time
# are put back, on every exit path too (cleanup). Nothing after W2 runs.
#
# Every wait is a bounded poll. The host feeds the emulator's GPS with the
# Alice sentinel fix (host-needles.sh) while a leg waits for a publish.
#
# Usage (CI — the setup APK prebuilt before the emulator boots):
#   bash tooling/e2e/ci/run-android-resume.sh /tmp/integration-apks/android_resume_setup_test.apk
#
# Required env:
#   HAVEN_E2E_RELAY          ws:// URL of the strfry relay (default ws://10.0.2.2:7777).
#   RESUME_EMULATOR_OPTIONS  the options the workflow launched the emulator with
#                            (the restarts boot the same AVD with them).
# Optional env:
#   HAVEN_DRIVE_TIMEOUT      the setup drive's `timeout` (default 10m).
#   RESUME_PUBLISH_TIMEOUT   seconds for a resumed service's start, and again for
#                            its first publish (default 300: the 72 s repeat, a
#                            first fix and the service's start-up, with margin).
#   RESUME_NOTICE_TIMEOUT    seconds for the resume notice (default 90).
#   RESUME_BOOT_TIMEOUT      seconds for a restarted guest's boot (default 300).
#   RESUME_PERSIST_TIMEOUT   seconds for B2's revoke to reach the permission
#                            store (default 30).
#   RESUME_STOP_TIMEOUT      seconds for a stopped app's service to go (default 30).
#   RESUME_WATCHDOG_TIMEOUT  seconds of force-run rounds for one watchdog run's
#                            effect (default 120: the first round after a stop
#                            is ForceStopRunnable's, run-m7-background-catchup.sh).
#
# Writes /tmp/resume-logs/ (per-leg logcat and the drive log, uploaded), every
# file of it through the log-privacy gate first.

set -Eeuo pipefail

# shellcheck source=tooling/e2e/ci/drive-log-lib.sh
source "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/drive-log-lib.sh"
# shellcheck source=tooling/e2e/ci/app-install-lib.sh
source "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/app-install-lib.sh"
# shellcheck source=tooling/e2e/ci/logscan-gate.sh
source "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/logscan-gate.sh"
# shellcheck source=tooling/e2e/ci/location-ready-lib.sh
source "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/location-ready-lib.sh"

readonly PKG="com.oblivioustech.haven"
readonly DEVICE="emulator-5554"
readonly SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
readonly HAVEN_DIR="$(cd "${SCRIPT_DIR}/../../../haven" && pwd)"
readonly DRIVER_FILE="test_driver/integration_test.dart"
readonly TARGET_SETUP="integration_test/android_resume_setup_test.dart"
readonly LOG_DIR="/tmp/resume-logs"
# Outside LOG_DIR, which the workflow uploads whole.
readonly LOGSCAN_REPORT="/tmp/logscan-report-resume.ndjson"
readonly NEEDLE_DIR="/tmp/haven-soak/needles"

readonly DRIVE_TIMEOUT="${HAVEN_DRIVE_TIMEOUT:-10m}"
readonly DRIVE_KILL_AFTER_SECS=30
readonly RESUME_TIMEOUT="${RESUME_PUBLISH_TIMEOUT:-300}"
readonly NOTICE_TIMEOUT="${RESUME_NOTICE_TIMEOUT:-90}"
readonly BOOT_TIMEOUT="${RESUME_BOOT_TIMEOUT:-300}"
readonly SHUTDOWN_TIMEOUT="${RESUME_SHUTDOWN_TIMEOUT:-120}"
readonly ADB_READ_SECS="${RESUME_ADB_READ_SECS:-20}"
readonly PERSIST_TIMEOUT="${RESUME_PERSIST_TIMEOUT:-30}"
readonly STOP_TIMEOUT="${RESUME_STOP_TIMEOUT:-30}"
readonly WATCHDOG_TIMEOUT="${RESUME_WATCHDOG_TIMEOUT:-120}"
# Shorter than the app freezer's ~10 s, so the round after ForceStopRunnable's
# lands in the process it initialised (run-m7-background-catchup.sh).
readonly FORCE_RUN_ROUND_SECS=4
# Past a periodic run's next run time from any run at or before the guest's
# current reading: WorkManager's 15-minute interval (the request sets no flex),
# as much again in margin, and a minute.
readonly SKEW_STEP_SECS=$(( 31 * 60 ))
# How long a forced run that has had its effect may take to end.
readonly RUN_FINISH_SECS=15
# How close a read-back of the guest clock must be to the time set.
readonly CLOCK_TOLERANCE_SECS=60
readonly GEO_SECS=5

# The service's own markers (background_location_task.dart,
# background_resume_gate.dart) and the setup drive's.
readonly MARK_ARMED='[ResumeSetup] sharing service armed'
readonly MARK_SYSTEM_START='[BackgroundTask] onStart (starter=TaskStarter.system)'
# A cycle that published at least once: magnitudeBucket (log_alias.dart) prints
# 0, 1, 2-4 or 5+, and `Published to 0/1` is a cycle that published NOTHING, so
# a fixed-string match on the prefix would pass a resume that never sent a fix.
readonly MARK_PUBLISHED_RE='\[BackgroundTask\] Published to (1|2-4|5\+)/'
readonly MARK_REFUSED='[BackgroundTask] system start refused'
# Logged only once the gate passed and the session came up, with no relay.
readonly MARK_INITIALIZED='[BackgroundTask] Initialized (identity=loaded,'
# ResumeNotice.kt: its fixed id and channel, as `dumpsys notification` keys it.
readonly NOTICE_KEY="|${PKG}|4832|"
readonly NOTICE_CHANNEL="channel=haven_resume_v1"
readonly FGS_CLASS="com.pravera.flutter_foreground_task.service.ForegroundService"
readonly BG_PERM="android.permission.ACCESS_BACKGROUND_LOCATION"
readonly JOB_NAMESPACE="androidx.work.systemjobscheduler"
readonly SYSTEMJOB_COMPONENT="${PKG}/androidx.work.impl.background.systemjob.SystemJobService"
# ActivityManager's warning when Android 12+ refuses a background
# startForegroundService; one per refused start, so it counts watchdog runs.
readonly FGS_REFUSED='startForegroundService() not allowed'
readonly RESUME_PREFS="shared_prefs/haven_resume_state.xml"

# echo_log_tail <captured-log> [<lines>] — the ONLY way a captured log reaches
# the world-readable job log: the gate over that one file first, and the tail
# only when it passes.
echo_log_tail() {
  local log="$1" lines="${2:-60}" rc=0
  logscan_gate host "${NEEDLE_DIR}" -- --sink "logcat=${log}" --report "${LOGSCAN_REPORT}" || rc=$?
  if (( rc != 0 )); then
    echo "(tail of ${log##*/} withheld: log-privacy gate rc ${rc})" >&2
    return 0
  fi
  tail -n "${lines}" "${log}" >&2 || true
}

# published_in <log> — whether <log> holds a cycle that published at least once.
published_in() {
  grep -aqE -- "${MARK_PUBLISHED_RE}" "$1" 2>/dev/null
}

# watchdog_job_ids_in — reads `dumpsys jobscheduler` on stdin and prints the
# id of every registered WorkManager job of Haven's whose required constraints
# name neither CONNECTIVITY nor BATTERY_NOT_LOW: the resume watchdog has none,
# the catch-up worker both. The id is printed in either unique-id form, `#u0aN/`
# or a namespace's `<ns>:u0aN/`.
watchdog_job_ids_in() {
  awk -v comp="${SYSTEMJOB_COMPONENT}" '
    function flush() { if (ours && !constrained && id != "") print id; ours = 0 }
    /^[ \t]*JOB [^ ]*u[0-9]+a[0-9]+\/[0-9]+:/ {
      flush()
      ours = index($0, comp) > 0; constrained = 0
      id = $0; sub(/^[ \t]*JOB [^ ]*u[0-9]+a[0-9]+\//, "", id); sub(/:.*/, "", id)
      next
    }
    /^[^ \t]/ { flush() }
    ours && /Required constraints:/ && /CONNECTIVITY|BATTERY_NOT_LOW/ { constrained = 1 }
    END { flush() }' | sort -un
}

# notice_record_in — reads `dumpsys notification` on stdin and prints the
# resume notice's record identity: every post makes a new NotificationRecord,
# so an unchanged identity is a notice not posted again.
notice_record_in() {
  grep -F -- "${NOTICE_KEY}" | grep -F -- "${NOTICE_CHANNEL}" \
    | grep -oE 'NotificationRecord\(0x[0-9a-f]+' | head -n 1 || true
}

# job_state_ended_in — reads `cmd jobscheduler get-job-state` on stdin: true
# for a state JobScheduler printed (JobSchedulerService.getJobState) that is not
# `active`, or for a job it no longer has; an answer it did not print (an adb
# error, an unknown option, nothing) is not an end.
job_state_ended_in() {
  local out
  out="$(cat)"
  grep -qw 'active' <<<"${out}" && return 1
  grep -qF 'unknown(' <<<"${out}" && return 0
  grep -qwE 'pending|ready|waiting|no-component|backing-up|user-stopped|source-user-stopped' <<<"${out}"
}

# refused_starts_in <log> — how many times <log> shows Android refusing a
# background start of the sharing service.
refused_starts_in() {
  grep -aF -- "${FGS_REFUSED}" "$1" 2>/dev/null | grep -cF -- "${FGS_CLASS}" || true
}

# toybox_set_arg <epoch-secs> — the UTC SET argument toybox `date -u` takes
# (MMDDhhmmCCYY.ss).
toybox_set_arg() {
  date -u -d "@$1" +%m%d%H%M%Y.%S
}

# near <a> <b> — both whole numbers, at most CLOCK_TOLERANCE_SECS apart.
near() {
  [[ "$1" =~ ^[0-9]+$ && "$2" =~ ^[0-9]+$ ]] || return 1
  local d=$(( $1 - $2 ))
  (( d < 0 )) && d=$(( -d ))
  (( d <= CLOCK_TOLERANCE_SECS ))
}

# --self-test — hermetic: no device, no relay. The wiring, read from this file
# with comments stripped: the gate library is sourced; the EXIT trap gates
# LOG_DIR; every echo of a captured log goes through echo_log_tail or
# drive_target, each gating before its one echo; the manifest is sealed before
# the trap; no `adb wait-for-device`; and the restart passes the workflow's own
# emulator options; W and W2 run after K in order. Plus the helpers: a refusing
# gate withholds a tail, the watchdog's job is told from the catch-up worker's,
# the notice's record identity is read, and Android's refusals are counted.
run_self_test() {
  local tmp fail=0 rc real_run body fn gate_line echo_line fake
  tmp="$(mktemp -d)"
  # shellcheck disable=SC2064
  trap "rm -rf '${tmp}'" RETURN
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

  local line want got
  while IFS='|' read -r want line; do
    printf '%s\n' "I/flutter: ${line}" > "${tmp}/publish.log"
    got=0
    published_in "${tmp}/publish.log" && got=1
    if [[ "${got}" != "${want}" ]]; then
      echo "SELF-TEST FAIL (publish marker): '${line}' read as published=${got}, want ${want}" >&2
      fail=1
    fi
  done <<'FIXTURES'
0|[BackgroundTask] Published to 0/1 due circle(s)
0|[BackgroundTask] Published to 0/2-4 due circle(s)
0|[BackgroundTask] Published to
1|[BackgroundTask] Published to 1/1 due circle(s)
1|[BackgroundTask] Published to 2-4/5+ due circle(s)
1|[BackgroundTask] Published to 5+/5+ due circle(s)
FIXTURES

  # The watchdog's job among Haven's: unconstrained, in either id form; the
  # catch-up worker's, another app's and a non-job line are never it.
  local dump
  dump_job() { # <unique-id> <component> <required constraints>
    printf '  JOB %s: 6412553 %s\n    JobInfo:\n      Requires: charging=false batteryNotLow=false\n    Required constraints: %s [0x90000000]\n' "$1" "$2" "$3"
  }
  dump="Registered 4 jobs:
$(dump_job '#u0a190/7' "${SYSTEMJOB_COMPONENT}" 'TIMING_DELAY CONNECTIVITY BATTERY_NOT_LOW')
$(dump_job '#u0a190/8' "${SYSTEMJOB_COMPONENT}" 'TIMING_DELAY')
$(dump_job '#u0a172/9' 'com.other.app/androidx.work.impl.background.systemjob.SystemJobService' 'TIMING_DELAY')
$(dump_job '#u0a190/10' "${SYSTEMJOB_COMPONENT}" 'TIMING_DELAY BATTERY_NOT_LOW')
Job history:
     -1m2s   START: #u0a190/7 ${SYSTEMJOB_COMPONENT}"
  got="$(watchdog_job_ids_in <<<"${dump}" | tr '\n' ' ')"
  if [[ "${got}" != "8 " ]]; then
    echo "SELF-TEST FAIL (watchdog job): read '${got}' from the '#' form, want '8 '" >&2
    fail=1
  fi
  dump="$(dump_job "${JOB_NAMESPACE}:u0a190/11" "${SYSTEMJOB_COMPONENT}" 'TIMING_DELAY')
$(dump_job "${JOB_NAMESPACE}:u0a190/12" "${SYSTEMJOB_COMPONENT}" 'TIMING_DELAY CONNECTIVITY')"
  got="$(watchdog_job_ids_in <<<"${dump}" | tr '\n' ' ')"
  if [[ "${got}" != "11 " ]]; then
    echo "SELF-TEST FAIL (watchdog job): read '${got}' from the namespace form, want '11 '" >&2
    fail=1
  fi
  got="$(watchdog_job_ids_in <<<"Registered 0 jobs:" | tr '\n' ' ')"
  if [[ -n "${got}" ]]; then
    echo "SELF-TEST FAIL (watchdog job): read '${got}' with no job registered" >&2
    fail=1
  fi
  # The notice's record identity, and nothing from another notification.
  local rec="NotificationRecord(0x0a1b2c3d: pkg=${PKG} user=UserHandle{0} id=4832 tag=null importance=3 key=0${NOTICE_KEY}null|10190: Notification(${NOTICE_CHANNEL} flags=0x10))"
  got="$(notice_record_in <<<"NotificationRecord(0x0000beef: pkg=${PKG} id=1 key=0|${PKG}|1|null|10190: Notification(channel=fgs))
${rec}")"
  if [[ "${got}" != 'NotificationRecord(0x0a1b2c3d' ]]; then
    echo "SELF-TEST FAIL (notice record): read '${got}', want the resume notice's identity" >&2
    fail=1
  fi
  printf '%s\n' "W ActivityManager: ${FGS_REFUSED} due to mAllowStartForeground false: service ${PKG}/${FGS_CLASS}" \
    "W ActivityManager: ${FGS_REFUSED} due to mAllowStartForeground false: service com.other.app/.Svc" \
    "W ActivityManager: ${FGS_REFUSED} due to mAllowStartForeground false: service ${PKG}/${FGS_CLASS}" > "${tmp}/refused.log"
  got="$(refused_starts_in "${tmp}/refused.log")"
  if [[ "${got}" != 2 ]]; then
    echo "SELF-TEST FAIL (refused starts): counted '${got}', want 2" >&2
    fail=1
  fi

  local state
  for state in 'waiting' 'pending' 'ready' $'unknown(u0a190/jid7)\nCould not find job 7 in package app.haven / namespace ns / user 0'; do
    job_state_ended_in <<<"${state}" || { echo "SELF-TEST FAIL (job state): '${state}' read as still running" >&2; fail=1; }
  done
  for state in 'active' 'pending active' 'error: closed' 'error: device offline' "Error: unknown option '-n'" ''; do
    job_state_ended_in <<<"${state}" && { echo "SELF-TEST FAIL (job state): '${state}' read as ended" >&2; fail=1; }
  done

  got="$(toybox_set_arg 1796947200)"
  if [[ "${got}" != '121100002026.00' ]]; then
    echo "SELF-TEST FAIL (clock): toybox SET for 2026-12-11T00:00:00Z read '${got}', want 121100002026.00" >&2
    fail=1
  fi
  if ! near 1000 1060 || near 1000 1061 || near 1061 1000 || near '' 1000 || near x 1000; then
    echo "SELF-TEST FAIL (clock): near must hold within ${CLOCK_TOLERANCE_SECS}s only, for whole numbers only" >&2
    fail=1
  fi

  real_run="$(grep -v '^[[:space:]]*#' "${BASH_SOURCE[0]}" | sed '/^run_self_test() {/,/^}/d')"
  if ! grep -qE '^source .*/logscan-gate\.sh"$' <<<"${real_run}"; then
    echo "SELF-TEST FAIL (wiring): logscan-gate.sh is no longer sourced" >&2
    fail=1
  fi
  body="$(sed -n '/^cleanup() {/,/^}/p' <<<"${real_run}")"
  if ! grep -qF 'logscan_gate_dir host "${NEEDLE_DIR}" "${LOG_DIR}" "${LOGSCAN_REPORT}"' <<<"${body}"; then
    echo "SELF-TEST FAIL (wiring): the EXIT trap no longer gates LOG_DIR through logscan_gate_dir" >&2
    fail=1
  fi
  if ! grep -qF 'restore_clock' <<<"${body}"; then
    echo "SELF-TEST FAIL (wiring): the EXIT trap no longer puts the guest clock back" >&2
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
  if grep -qF 'wait-for-device' <<<"${real_run}"; then
    echo "SELF-TEST FAIL (wiring): \`adb wait-for-device\` is in the real run; wait for the device with a bounded poll" >&2
    fail=1
  fi
  local seal_line trap_line
  seal_line="$(grep -n -m1 '^logscan_seal host "${NEEDLE_DIR}" "${SEAL_EXTRA\[@\]}" || seal_rc=$?$' "${BASH_SOURCE[0]}")"
  trap_line="$(grep -n -m1 '^trap cleanup EXIT$' "${BASH_SOURCE[0]}")"
  if [[ -z "${seal_line}" || -z "${trap_line}" ]] || (( ${seal_line%%:*} > ${trap_line%%:*} )); then
    echo "SELF-TEST FAIL (wiring): the manifest must be sealed once, before the EXIT trap is armed" >&2
    fail=1
  fi
  body="$(sed -n '/^restart_guest() {/,/^}/p' <<<"${real_run}")"
  if ! grep -qF '${RESUME_EMULATOR_OPTIONS}' <<<"${body}" || ! grep -qF -- '-no-snapshot-load' <<<"${body}"; then
    echo "SELF-TEST FAIL (wiring): the restart must boot the AVD with the workflow's own options and no snapshot" >&2
    fail=1
  fi
  # B2's revoke must survive the power-off: adbd made root before the leg's
  # capture (its restart would end it), the revoke made only through
  # revoke_background_persisted, and the grant read again after the boot.
  body="$(sed -n '/^main() {/,/^}/p' <<<"${real_run}")"
  local step at prev=0
  for step in 'become_root || fail ' 'start_logcat "${LOG_DIR}/logcat.b2-revoke.log"' \
    'revoke_background_persisted' 'reboot_leg B2' 'background_granted && fail "B2: ${BG_PERM} reads granted again after the restart'; do
    at="$(grep -nF -- "${step}" <<<"${body}" | cut -d: -f1 | head -n 1 || true)"
    if [[ -z "${at}" ]] || (( at <= prev )); then
      echo "SELF-TEST FAIL (wiring): B2 must run, in order, root, its capture, the persisted revoke, the reboot and the post-boot grant read; '${step}' is missing or out of order" >&2
      fail=1
      break
    fi
    prev="${at}"
  done
  if grep -qF 'pm revoke' <<<"${body}"; then
    echo "SELF-TEST FAIL (wiring): main revokes a permission without waiting for the write to reach the store" >&2
    fail=1
  fi
  # W runs on K's state (the exemption granted); W2 removes it before its stop,
  # and proves a second refused run before it reads the notice unchanged.
  prev=0
  for step in 'expect_resumed K ' 'become_root || fail "W:' 'start_logcat "${W_LOG}"' 'stop_app W' \
    'advance_clock W "its run"' 'force_run_watchdog W ' 'expect_restarted W ' \
    'whitelist "-${PKG}"' 'stop_app W2' 'advance_clock W2 "the first run"' 'force_run_watchdog W2 notice_posted' \
    'await_run_finished W2 "the first run"' 'advance_clock W2 "the second run"' 'force_run_watchdog W2 second_refusal' '[[ "${second}" == "${first}" ]]' \
    'restore_clock || fail'; do
    at="$(grep -nF -- "${step}" <<<"${body}" | cut -d: -f1 | head -n 1 || true)"
    if [[ -z "${at}" ]] || (( at <= prev )); then
      echo "SELF-TEST FAIL (wiring): W and W2 must run after K, in order, each forced run made due first, the second only once the first has ended, and the clock put back at the end; '${step}' is missing or out of order" >&2
      fail=1
      break
    fi
    prev="${at}"
  done
  local workflow="${SCRIPT_DIR}/../../../.github/workflows/e2e-android-resume.yml" launched passed
  launched="$(grep -m1 -E '^[[:space:]]+emulator-options: -no-snapshot-save' "${workflow}" | sed -E 's/^[[:space:]]+emulator-options: //')"
  passed="$(grep -m1 -E '^[[:space:]]+RESUME_EMULATOR_OPTIONS: ' "${workflow}" | sed -E 's/^[[:space:]]+RESUME_EMULATOR_OPTIONS: //')"
  if [[ -z "${launched}" || "${launched}" != "${passed}" ]]; then
    echo "SELF-TEST FAIL (wiring): RESUME_EMULATOR_OPTIONS ('${passed}') differs from the emulator step's options ('${launched}')" >&2
    fail=1
  fi
  if (( fail )); then
    echo "run-android-resume.sh: self-test FAILED" >&2
    return 1
  fi
  echo "run-android-resume.sh: self-test passed (a cycle that published nothing is no publish; echo_log_tail withholds a tail the gate refuses; the gate library is sourced, the EXIT trap gates LOG_DIR, every echo of a captured log goes through the gate first, the manifest is sealed before the trap, no adb wait-for-device, the restart boots the AVD with the workflow's own options, B2's revoke is waited onto the permission store and read back after the boot, the watchdog's job is told apart in either id form, the notice's record, Android's refusals and a job's state are read, the clock helpers hold, the EXIT trap puts the clock back, and W and W2 run after K in order, each forced run made due first and W2's second only once its first has ended)."
}

if [[ "${1:-}" == "--self-test" ]]; then
  run_self_test
  exit $?
fi

readonly RELAY_URL="${HAVEN_E2E_RELAY:-ws://10.0.2.2:7777}"
readonly COORD_LAT="${HN_COORD_ALICE%%,*}"
readonly COORD_LON="${HN_COORD_ALICE##*,}"
LOGCAT_PID=""
GEO_PID=""

cleanup() {
  local rc=$?
  trap - EXIT
  stop_geo
  if [[ -n "${LOGCAT_PID}" ]] && kill -0 "${LOGCAT_PID}" 2>/dev/null; then
    kill "${LOGCAT_PID}" 2>/dev/null || true
  fi
  if ! restore_clock; then
    echo "ERROR: the guest clock could not be put back after W/W2 moved it." >&2
    rc=1
  fi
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

fail() {
  echo "RESUME-LANE-FAIL: $*" >&2
  exit 1
}

# start_logcat <file> [keep] — clears the device buffers first so a leg sees only
# its own markers, except after a boot (`keep`): the receiver may already have
# started the service, and a fresh boot's buffer holds nothing older.
start_logcat() {
  if [[ -n "${LOGCAT_PID}" ]] && kill -0 "${LOGCAT_PID}" 2>/dev/null; then
    kill "${LOGCAT_PID}" 2>/dev/null || true
  fi
  if [[ "${2:-}" != keep ]]; then
    adb -s "${DEVICE}" logcat -c || true
    adb -s "${DEVICE}" logcat -b crash -c || true
  fi
  adb -s "${DEVICE}" logcat -v threadtime > "$1" 2>&1 &
  LOGCAT_PID=$!
}

# The emulator's GPS, fed while a leg waits for a publish. `geo fix` takes
# LONGITUDE first.
start_geo() {
  stop_geo
  ( while :; do
      adb -s "${DEVICE}" emu geo fix "${COORD_LON}" "${COORD_LAT}" >/dev/null 2>&1 || true
      sleep "${GEO_SECS}"
    done ) &
  GEO_PID=$!
}

stop_geo() {
  if [[ -n "${GEO_PID}" ]] && kill -0 "${GEO_PID}" 2>/dev/null; then
    kill "${GEO_PID}" 2>/dev/null || true
  fi
  GEO_PID=""
}

wait_for_marker() {
  local logfile="$1" marker="$2" timeout_s="$3"
  local deadline=$(( SECONDS + timeout_s ))
  while (( SECONDS < deadline )); do
    grep -aqF -- "${marker}" "${logfile}" 2>/dev/null && return 0
    sleep 2
  done
  return 1
}

wait_for_publish() {
  local logfile="$1" timeout_s="$2"
  local deadline=$(( SECONDS + timeout_s ))
  while (( SECONDS < deadline )); do
    published_in "${logfile}" && return 0
    sleep 2
  done
  return 1
}

notice_posted() {
  local out
  out="$(timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell dumpsys notification --noredact 2>/dev/null || true)"
  grep -F -- "${NOTICE_KEY}" <<<"${out}" | grep -qF -- "${NOTICE_CHANNEL}"
}

wait_for_notice() {
  local deadline=$(( SECONDS + NOTICE_TIMEOUT ))
  while (( SECONDS < deadline )); do
    notice_posted && return 0
    sleep 2
  done
  return 1
}

service_foreground() {
  local out
  out="$(timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell dumpsys activity services "${PKG}" 2>/dev/null || true)"
  grep -qF -- "${FGS_CLASS}" <<<"${out}" && grep -qF 'isForeground=true' <<<"${out}"
}

background_granted() {
  local out
  out="$(timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell dumpsys package "${PKG}" 2>/dev/null || true)"
  grep -qF "${BG_PERM}: granted=true" <<<"${out}"
}

# adbd as root, for the permission store revoke_background_persisted reads. It
# restarts adbd, which ends a running logcat capture, so it runs before the
# leg's capture starts; a cold boot leaves adbd unprivileged again.
become_root() {
  timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" root >/dev/null 2>&1 || true
  local deadline=$(( SECONDS + ADB_READ_SECS )) uid
  while (( SECONDS < deadline )); do
    uid="$(timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell id -u 2>/dev/null | tr -d '\r' || true)"
    [[ "${uid}" == 0 ]] && return 0
    sleep 1
  done
  return 1
}

# Runtime-permission changes reach disk on a DEFERRED write, and a power-off
# before it lands brings the old grant back at the next boot (run
# 45810833225's B2 resumed and published after a revoke made seconds before
# `reboot -p`). So the leg waits, bounded, for the permission store's
# modification time to move past the one read before the revoke.
revoke_background_persisted() {
  local store before now
  store="$(timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell \
    'ls /data/misc_de/0/apexdata/com.android.permission/runtime-permissions.xml /data/system/users/0/runtime-permissions.xml 2>/dev/null' \
    | head -n 1 | tr -d '\r' || true)"
  [[ -n "${store}" ]] || fail "B2: no runtime-permissions store found on the guest."
  before="$(timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell stat -c %Y "${store}" 2>/dev/null | tr -d '\r' || true)"
  [[ "${before}" =~ ^[0-9]+$ ]] || fail "B2: the runtime-permissions store's modification time is unreadable."
  # One whole second past the read, so the write the revoke schedules cannot
  # share `before`'s second and go unseen.
  sleep 1
  timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell pm revoke "${PKG}" "${BG_PERM}" >/dev/null 2>&1 \
    || fail "B2: could not revoke ${BG_PERM}."
  local deadline=$(( SECONDS + PERSIST_TIMEOUT ))
  while (( SECONDS < deadline )); do
    now="$(timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell stat -c %Y "${store}" 2>/dev/null | tr -d '\r' || true)"
    [[ "${now}" =~ ^[0-9]+$ ]] && (( now > before )) && return 0
    sleep 1
  done
  fail "B2: the revoke did not reach the runtime-permissions store within ${PERSIST_TIMEOUT}s."
}

assert_no_crash() {
  local out
  out="$(timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" logcat -b crash -d 2>/dev/null || true)"
  if grep -qF "${PKG}" <<<"${out}"; then
    fail "$1: the crash buffer names ${PKG}."
  fi
}

grant_perms() {
  local perm
  for perm in android.permission.ACCESS_FINE_LOCATION \
    android.permission.ACCESS_COARSE_LOCATION \
    android.permission.POST_NOTIFICATIONS; do
    adb -s "${DEVICE}" shell pm grant "${PKG}" "${perm}" >/dev/null 2>&1 \
      || fail "could not grant ${perm}"
  done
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

# A resumed service: a SYSTEM start, then a publish, then no notice.
expect_resumed() {
  local leg="$1" log="$2"
  start_geo
  if ! wait_for_marker "${log}" "${MARK_SYSTEM_START}" "${RESUME_TIMEOUT}"; then
    echo_log_tail "${log}"
    fail "${leg}: no system start of the service within ${RESUME_TIMEOUT}s."
  fi
  if ! wait_for_publish "${log}" "${RESUME_TIMEOUT}"; then
    echo_log_tail "${log}"
    fail "${leg}: the resumed service did not publish within ${RESUME_TIMEOUT}s."
  fi
  stop_geo
  service_foreground || fail "${leg}: the service published but is not a foreground service."
  if grep -aqF -- "${MARK_REFUSED}" "${log}"; then
    fail "${leg}: the gate refused a start the resume rule allows."
  fi
  notice_posted && fail "${leg}: the resume notice is posted although sharing resumed."
  assert_no_crash "${leg}"
  echo "[${leg}] PASS: system start, published, no notice."
}

# A refused resume: the notice, and no service.
expect_notice() {
  local leg="$1" log="$2"
  if ! wait_for_notice; then
    echo_log_tail "${log}"
    fail "${leg}: no resume notice within ${NOTICE_TIMEOUT}s."
  fi
  # The notice is the positive marker that the decision ran, so the service's
  # absence is read once, with no timed absence wait.
  service_foreground && fail "${leg}: a service runs although the resume rule refuses it."
  assert_no_crash "${leg}"
  echo "[${leg}] PASS: the resume notice is posted, no service runs."
}

# stop_app <leg> — Task Manager's Stop (Android 13+): the process and the
# service go, the app's jobs stay (developer.android.com, "Handle user-initiated
# stopping of apps running foreground services").
stop_app() {
  local leg="$1"
  timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell cmd activity stop-app "${PKG}" >/dev/null 2>&1 \
    || fail "${leg}: cmd activity stop-app did not complete."
  local deadline=$(( SECONDS + STOP_TIMEOUT ))
  while (( SECONDS < deadline )); do
    service_foreground || return 0
    sleep 2
  done
  fail "${leg}: the service still runs ${STOP_TIMEOUT}s after the app was stopped."
}

watchdog_job_ids() {
  timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell dumpsys jobscheduler 2>/dev/null | watchdog_job_ids_in || true
}

# The one watchdog job, or nothing while ForceStopRunnable reschedules it.
# Two unconstrained jobs cannot be told apart: it prints them and returns 1, for
# the caller to fail outside its command substitution.
watchdog_job_id() {
  local ids
  ids="$(watchdog_job_ids | tr '\n' ' ')"
  echo "${ids% }"
  (( $(wc -w <<<"${ids}") <= 1 ))
}

# The namespace WorkManager 2.10 schedules into on API 34+, with the plain form
# for an image whose `cmd jobscheduler` has no `-n` (run_one_job in
# run-m7-background-catchup.sh). The caller's effect poll is the verdict.
run_watchdog_job() {
  local id="$1" out
  out="$(timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell cmd jobscheduler run -f -n "${JOB_NAMESPACE}" "${PKG}" "${id}" 2>&1 || true)"
  if grep -qiE 'error|unknown option|invalid|no such|not found|could not find' <<<"${out}"; then
    timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell cmd jobscheduler run -f "${PKG}" "${id}" >/dev/null 2>&1 || true
  fi
}

# force_run_watchdog <leg> <check...> — force-runs the watchdog's job, a round
# every FORCE_RUN_ROUND_SECS, until <check> holds: after a stop the first run
# lands in a fresh process whose ForceStopRunnable interrupts and reschedules
# it, and a later round runs it. Stops at the first round <check> holds, so a
# run never follows the one that had the effect.
force_run_watchdog() {
  local leg="$1" round=0 id
  shift
  local deadline=$(( SECONDS + WATCHDOG_TIMEOUT ))
  while (( SECONDS < deadline )); do
    "$@" && return 0
    round=$(( round + 1 ))
    id="$(watchdog_job_id)" || fail "${leg}: more than one unconstrained WorkManager job (${id}); the watchdog's is not identifiable."
    echo "[${leg}] force-run round ${round}: job ${id:-<rescheduling>}"
    if [[ -n "${id}" ]]; then
      WATCHDOG_RAN_ID="${id}"
      run_watchdog_job "${id}"
    fi
    sleep "${FORCE_RUN_ROUND_SECS}"
  done
  "$@"
}

# watchdog_run_finished <id> — JobScheduler no longer runs job <id> (gone or
# rescheduled counts as ended).
watchdog_run_finished() {
  timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell cmd jobscheduler get-job-state -n "${JOB_NAMESPACE}" "${PKG}" "$1" 2>&1 \
    | job_state_ended_in
}

# await_run_finished <leg> <which> — the last forced run has ended. WorkManager
# writes a periodic run's next run time before it tells JobScheduler the run is
# over (WorkerWrapper.launch, then Processor.onExecuted), so a clock moved after
# this makes the next run due; moved before it, the run's reset could land past
# the move and every later round would run before schedule.
await_run_finished() {
  local leg="$1" which="$2"
  [[ -n "${WATCHDOG_RAN_ID}" ]] || fail "${leg}: no watchdog job was run for ${which}."
  local deadline=$(( SECONDS + RUN_FINISH_SECS ))
  while (( SECONDS < deadline )); do
    watchdog_run_finished "${WATCHDOG_RAN_ID}" && return 0
    sleep 1
  done
  fail "${leg}: JobScheduler still runs the watchdog's job ${RUN_FINISH_SECS}s after ${which} had its effect."
}

W_LOG="${LOG_DIR}/logcat.w.log"
W2_LOG="${LOG_DIR}/logcat.w2.log"
W2_REFUSALS=0
WATCHDOG_RAN_ID=""
watchdog_restarted() {
  grep -aqF -- "${MARK_SYSTEM_START}" "${W_LOG}" 2>/dev/null || service_foreground
}
second_refusal() {
  (( $(refused_starts_in "${W2_LOG}") > W2_REFUSALS ))
}
notice_record() {
  timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell dumpsys notification --noredact 2>/dev/null | notice_record_in || true
}
notice_latched() {
  timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell run-as "${PKG}" cat "${RESUME_PREFS}" 2>/dev/null \
    | grep -qE '<boolean name="notice_posted" value="true" ?/>'
}

guest_epoch() {
  timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell date +%s 2>/dev/null | tr -d '\r' || true
}

# set_guest_time <epoch-secs> — AlarmManager's shell command, else toybox
# `date` (adbd is root for W and W2); the read-back is the verdict.
set_guest_time() {
  local secs="$1"
  timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell cmd alarm set-time "$(( secs * 1000 ))" >/dev/null 2>&1 || true
  near "$(guest_epoch)" "${secs}" && return 0
  timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell date -u "$(toybox_set_arg "${secs}")" >/dev/null 2>&1 || true
  near "$(guest_epoch)" "${secs}"
}

CLOCK_SKEWED=0
SAVED_AUTO_TIME=""
# advance_clock <leg> <which> — the watchdog's next run made due: auto time off
# (once), the guest clock SKEW_STEP_SECS past its own reading.
advance_clock() {
  local leg="$1" which="$2" at
  if (( ! CLOCK_SKEWED )); then
    SAVED_AUTO_TIME="$(timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell settings get global auto_time 2>/dev/null | tr -d '\r' || true)"
    CLOCK_SKEWED=1
    timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell settings put global auto_time 0 >/dev/null 2>&1 \
      || fail "${leg}: could not turn automatic time off."
  fi
  at="$(guest_epoch)"
  [[ "${at}" =~ ^[0-9]+$ ]] || fail "${leg}: the guest clock is unreadable."
  set_guest_time "$(( at + SKEW_STEP_SECS ))" \
    || fail "${leg}: could not move the guest clock ahead to make ${which} due."
  echo "[${leg}] guest clock moved ${SKEW_STEP_SECS}s ahead for ${which}."
}

# restore_clock — the host's time and the saved auto-time setting back on the
# guest; a no-op when nothing moved them.
restore_clock() {
  (( CLOCK_SKEWED )) || return 0
  set_guest_time "$(date +%s)" || return 1
  if [[ "${SAVED_AUTO_TIME}" =~ ^[01]$ ]]; then
    timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell settings put global auto_time "${SAVED_AUTO_TIME}" >/dev/null 2>&1 || return 1
  else
    timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell settings delete global auto_time >/dev/null 2>&1 || return 1
  fi
  CLOCK_SKEWED=0
}

haven_activity_shown() {
  timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell dumpsys activity activities 2>/dev/null \
    | grep -F 'ActivityRecord{' | grep -qF " ${PKG}/"
}

# A watchdog restart under a clock ahead of the relay's: a SYSTEM start that
# passed the gate and brought its session up, foreground, with no notice and
# no Haven activity. A publish is not asserted (its created_at is ahead).
expect_restarted() {
  local leg="$1" log="$2"
  if ! wait_for_marker "${log}" "${MARK_INITIALIZED}" "${RESUME_TIMEOUT}"; then
    echo_log_tail "${log}"
    fail "${leg}: the restarted service did not bring its session up within ${RESUME_TIMEOUT}s."
  fi
  grep -aqF -- "${MARK_SYSTEM_START}" "${log}" || fail "${leg}: the service ran, but not as a SYSTEM start."
  grep -aqF -- "${MARK_REFUSED}" "${log}" && fail "${leg}: the gate refused a start the resume rule allows."
  service_foreground || fail "${leg}: the service is up but not a foreground service."
  notice_posted && fail "${leg}: the resume notice is posted although sharing restarted."
  haven_activity_shown && fail "${leg}: a Haven activity is shown; the restart launched UI."
  assert_no_crash "${leg}"
  echo "[${leg}] PASS: system start, gate passed, session up, foreground; no notice, no UI."
}

restart_guest() {
  local emulator="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-}}/emulator/emulator" avd
  local port="${DEVICE#emulator-}"
  [[ -x "${emulator}" ]] || fail "no emulator launcher under the SDK root to boot the guest again."
  [[ -n "${RESUME_EMULATOR_OPTIONS:-}" ]] || fail "RESUME_EMULATOR_OPTIONS is unset."
  avd="$(timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" emu avd name 2>/dev/null | head -n 1 | tr -d '\r' || true)"
  [[ -n "${avd}" && "${avd}" != KO* ]] || fail "the emulator did not name its AVD."
  timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell reboot -p >/dev/null 2>&1 || true
  local deadline=$(( SECONDS + SHUTDOWN_TIMEOUT ))
  # The emulator process itself, as the M7 lane reads it: a helper that merely
  # carries `-avd` in its argv would hold the wait for its whole budget.
  while (( SECONDS < deadline )); do
    pgrep -f 'qemu-system' >/dev/null 2>&1 || break
    sleep 2
  done
  pgrep -f 'qemu-system' >/dev/null 2>&1 \
    && fail "the emulator was still running ${SHUTDOWN_TIMEOUT}s after the guest was powered off."
  # shellcheck disable=SC2086 # the workflow's emulator options, split as the action splits them
  setsid "${emulator}" -port "${port}" -avd "${avd}" ${RESUME_EMULATOR_OPTIONS} -no-snapshot-load \
    > /dev/null 2>&1 < /dev/null &
}

# Complete only once a read has seen the property NOT at 1, so the guest being
# left can never count.
wait_for_boot() {
  local deadline=$(( SECONDS + BOOT_TIMEOUT )) bc seen_down=0
  while (( SECONDS < deadline )); do
    bc="$(timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell getprop sys.boot_completed 2>/dev/null | tr -d '\r' || true)"
    if [[ "${bc}" != "1" ]]; then
      seen_down=1
    elif (( seen_down )); then
      return 0
    fi
    sleep 2
  done
  return 1
}

reboot_leg() {
  local leg="$1"
  echo "[${leg}] restarting the guest: powered off, then the same AVD booted again..."
  restart_guest
  wait_for_boot || fail "${leg}: the guest did not boot within ${BOOT_TIMEOUT}s of its restart."
  adb -s "${DEVICE}" shell wm dismiss-keyguard >/dev/null 2>&1 || true
}

main() {
  local apk="${1:-}"
  [[ -f "${apk}" ]] || fail "usage: run-android-resume.sh <android_resume_setup_test.apk>"
  [[ -f "${HAVEN_DIR}/${DRIVER_FILE}" ]] || fail "${DRIVER_FILE} missing."
  mkdir -p "${LOG_DIR}"
  echo "Android resume lane — relay=${RELAY_URL}"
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

  echo "=== U2: update with \"Allow all the time\" ==="
  adb -s "${DEVICE}" shell pm grant "${PKG}" "${BG_PERM}" >/dev/null 2>&1 || fail "U2: could not grant ${BG_PERM}."
  background_granted || fail "U2: ${BG_PERM} does not read back as granted."
  start_logcat "${LOG_DIR}/logcat.u2.log"
  install_app "${DEVICE}" "${apk}" || fail "U2: install -r did not complete."
  expect_resumed U2 "${LOG_DIR}/logcat.u2.log"

  echo "=== B1: reboot with \"Allow all the time\" ==="
  reboot_leg B1
  start_logcat "${LOG_DIR}/logcat.b1.log" keep
  expect_resumed B1 "${LOG_DIR}/logcat.b1.log"

  echo "=== B2: reboot after \"Allow all the time\" is revoked ==="
  become_root || fail "B2: adbd did not come back as root within ${ADB_READ_SECS}s."
  start_logcat "${LOG_DIR}/logcat.b2-revoke.log"
  revoke_background_persisted
  background_granted && fail "B2: ${BG_PERM} still reads back as granted."
  reboot_leg B2
  # A grant back after the boot is a precondition the lane failed to set, not
  # a resume verdict: the rule would rightly start the service.
  background_granted && fail "B2: ${BG_PERM} reads granted again after the restart; the revoke did not survive it."
  start_logcat "${LOG_DIR}/logcat.b2.log" keep
  if grep -aqF -- "${MARK_REFUSED}" "${LOG_DIR}/logcat.b2-revoke.log"; then
    # The revoke killed the process and its sticky restart was refused before
    # the reboot: that refusal posted the notice and recorded Haven's stop, so
    # the boot rightly starts nothing, and there is no second notice to wait for.
    if wait_for_marker "${LOG_DIR}/logcat.b2.log" "${MARK_SYSTEM_START}" "${NOTICE_TIMEOUT}"; then
      echo_log_tail "${LOG_DIR}/logcat.b2.log"
      fail "B2: the boot started the service after a refused sticky restart had recorded Haven's stop."
    fi
    service_foreground && fail "B2: a service runs although the resume rule refused it."
    assert_no_crash B2
    echo "[B2] PASS: refused before the restart (notice + stop); the boot starts nothing."
  else
    expect_notice B2 "${LOG_DIR}/logcat.b2.log"
  fi

  echo "=== U3: update with \"Allow all the time\" again ==="
  adb -s "${DEVICE}" shell pm grant "${PKG}" "${BG_PERM}" >/dev/null 2>&1 || fail "U3: could not grant ${BG_PERM}."
  start_logcat "${LOG_DIR}/logcat.u3.log"
  install_app "${DEVICE}" "${apk}" || fail "U3: install -r did not complete."
  expect_resumed U3 "${LOG_DIR}/logcat.u3.log"

  echo "=== K: the process killed, battery optimisation off ==="
  adb -s "${DEVICE}" shell cmd deviceidle whitelist "+${PKG}" >/dev/null 2>&1 \
    || fail "K: could not exempt ${PKG} from battery optimisation."
  local pid
  pid="$(timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell pidof "${PKG}" 2>/dev/null | tr -d '\r' || true)"
  [[ "${pid}" =~ ^[0-9]+$ ]] || fail "K: no single process for ${PKG} (got '${pid}')."
  start_logcat "${LOG_DIR}/logcat.k.log"
  # The debug app's own uid may signal it: a SIGKILL, as a low-memory kill
  # delivers, with no chance to stop the service cleanly.
  adb -s "${DEVICE}" shell run-as "${PKG}" kill -9 "${pid}" >/dev/null 2>&1 || fail "K: could not kill ${PKG}."
  expect_resumed K "${LOG_DIR}/logcat.k.log"

  echo "=== W: Task Manager's Stop, battery optimisation off: the watchdog restarts sharing ==="
  # Root before the capture: adbd's restart ends a running logcat.
  become_root || fail "W: adbd did not come back as root within ${ADB_READ_SECS}s."
  local wid
  wid="$(watchdog_job_id)" || fail "W: more than one unconstrained WorkManager job (${wid}); the watchdog's is not identifiable."
  [[ -n "${wid}" ]] || fail "W: the resume watchdog's job is not registered while sharing runs."
  start_logcat "${W_LOG}"
  stop_app W
  wid="$(watchdog_job_id)" || fail "W: more than one unconstrained WorkManager job (${wid}); the watchdog's is not identifiable."
  [[ -n "${wid}" ]] || fail "W: the stop removed the resume watchdog's job."
  # Nothing but the watchdog may start the service from here; a start already
  # in the capture would be someone else's.
  grep -aqF -- "${MARK_SYSTEM_START}" "${W_LOG}" && fail "W: the service started again before the watchdog ran."
  advance_clock W "its run"
  if ! force_run_watchdog W watchdog_restarted; then
    echo_log_tail "${W_LOG}"
    fail "W: the watchdog's runs did not restart the service within ${WATCHDOG_TIMEOUT}s."
  fi
  expect_restarted W "${W_LOG}"

  echo "=== W2: Task Manager's Stop, battery optimisation on: one notice per stop ==="
  adb -s "${DEVICE}" shell cmd deviceidle whitelist "-${PKG}" >/dev/null 2>&1 \
    || fail "W2: could not remove ${PKG}'s battery-optimisation exemption."
  start_logcat "${W2_LOG}"
  stop_app W2
  notice_posted && fail "W2: the resume notice is posted before the watchdog ran."
  advance_clock W2 "the first run"
  if ! force_run_watchdog W2 notice_posted; then
    echo_log_tail "${W2_LOG}"
    service_foreground && fail "W2: Android let the watchdog start the service without the exemption; this leg's premise does not hold."
    fail "W2: the watchdog's runs posted no resume notice within ${WATCHDOG_TIMEOUT}s."
  fi
  W2_REFUSALS="$(refused_starts_in "${W2_LOG}")"
  (( W2_REFUSALS >= 1 )) || fail "W2: the notice came without Android refusing the watchdog's start (no '${FGS_REFUSED}' for the service)."
  notice_latched || fail "W2: the notice is posted but ${RESUME_PREFS} does not record it."
  local first second
  first="$(notice_record)"
  [[ -n "${first}" ]] || fail "W2: the resume notice's record is unreadable."
  await_run_finished W2 "the first run"
  advance_clock W2 "the second run"
  if ! force_run_watchdog W2 second_refusal; then
    echo_log_tail "${W2_LOG}"
    fail "W2: no second watchdog run reached Android's refusal within ${WATCHDOG_TIMEOUT}s."
  fi
  second="$(notice_record)"
  [[ "${second}" == "${first}" ]] || fail "W2: the second run posted the resume notice again (${first:-none} -> ${second:-none})."
  service_foreground && fail "W2: a service runs although Android refused the watchdog's start."
  assert_no_crash W2
  restore_clock || fail "W2: the guest clock could not be put back."
  echo "[W2] PASS: Android refused both runs' start; the notice was posted once."

  echo "Android resume lane: ALL LEGS PASSED (U1 U2 B1 B2 U3 K W W2)"
}

main "$@"
