#!/usr/bin/env bash
#
# DRILL 2, never merged: does waiting for the old app's task to go, between the
# force-stop and the uninstall, end the first launches `am start -W` never
# answers (docs/E2E_TROUBLESHOOTING.md failure mode 11b)? Drill 1's `tight` arm
# had 25 in 237.
#
#   first-launch-drill.sh <arm> <minutes> <dir holding v0.1.13.apk, v0.1.20.apk>
#
# Arms (each loops until <minutes> are up and counts every launch):
#   tight       force-stop, uninstall, install and start in ONE device shell, as
#               drill 1 had it: the control, which must still miss
#   tight-wait  the same with the library's own wait between the force-stop and
#               the uninstall
#   gate        install_fresh as the lanes run it, and the launch asked for as
#               soon as it returns; then a screen dump, a force-stop and a
#               relaunch
#
# Only the framework's lines about the package, and device-wide state in the
# framework's own words, are printed; the app is never driven past its first
# screen, so it holds no identity.
set -euo pipefail
ARM="$1"; MINUTES="$2"; APKS="$3"
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# The gate's functions and constants, without its last line (`main "$@"`).
[[ "$(tail -n 1 "${here}/run-launch-gate-android.sh")" == 'main "$@"' ]] || { echo "the gate no longer ends in main"; exit 2; }
sed '$d' "${here}/run-launch-gate-android.sh" > "${here}/.first-launch-drill-gate.sh"
# shellcheck disable=SC1091
source "${here}/.first-launch-drill-gate.sh"
rm -f "${here}/.first-launch-drill-gate.sh"
gallery() { :; } # the drill opens no picker

# The device's own clock on either side of the wait, and what it answered.
TASK_WAIT="echo \"task-wait \$(date +%s%3N) \$( ${_APP_INSTALL_TASK_CMD} ) \$(date +%s%3N)\""

T="$(mktemp -d)"; PRIV="${T}"; chmod 0700 "${T}"
declare -A N=([first]=0 [restart]=0) MISS=([first]=0 [restart]=0) ODD=([first]=0 [restart]=0)
SHOWN=0; OLD_PID=''; ITER=0
now_ms() { date +%s%3N; }

report() {
  local rc=$? k line
  for k in first restart; do
    line="TOTAL arm=${ARM} kind=${k} launches=${N[$k]} no-answer=${MISS[$k]} other-than-ok=${ODD[$k]}"
    [[ ! -s "${T}/ms.${k}" ]] || line+=" $(sort -n "${T}/ms.${k}" | awk '{ v[NR] = $1 } END { printf "answered-ms median=%d max=%d", v[int((NR + 1) / 2)], v[NR] }')"
    echo "${line}"
    [[ -z "${GITHUB_STEP_SUMMARY:-}" ]] || echo "- ${line}" >> "${GITHUB_STEP_SUMMARY}"
  done
  if [[ -s "${T}/waits" ]]; then
    line="TOTAL arm=${ARM} waits=$(wc -l < "${T}/waits") $(sort -n "${T}/waits" | awk '{ v[NR] = $1 } END { printf "ms median=%d max=%d", v[int((NR + 1) / 2)], v[NR] }')"
    echo "${line}"
    [[ -z "${GITHUB_STEP_SUMMARY:-}" ]] || echo "- ${line}" >> "${GITHUB_STEP_SUMMARY}"
  fi
  if [[ -n "${VERDICT_MSG}" ]]; then echo "::error::the drill's preconditions: ${VERDICT_MSG}"; exit 2; fi
  if (( rc != 0 )); then echo "::error::the drill itself stopped (rc ${rc})"; exit "${rc}"; fi
  if (( MISS[first] + MISS[restart] > 0 )); then
    echo "::error::REPRODUCED: ${MISS[first]} first launch(es) and ${MISS[restart]} restart(s) without an answer"; exit 1
  fi
}
trap report EXIT

# state <label> — what the system holds right now.
state() {
  echo "--- state (${1}) ---"
  timeout 40 adb -s "${DEVICE}" shell "
    P=${PKG}; OLD=${OLD_PID:-0}
    echo \"clock \$(date '+%m-%d %H:%M:%S') uptime \$(cut -d' ' -f1 /proc/uptime)\"
    echo \"system_server pid \$(pidof system_server) starts \$(getprop sys.system_server.start_count) zygote \$(pidof zygote64)\"
    echo \"app pid now: \$(pidof \$P || echo none); pid before the stop: \$OLD: \$(ps -o PID,PPID,S,WCHAN,NAME -p \$OLD 2>/dev/null | tail -n +2 | grep . || echo gone)\"
    echo 'processes in D or Z:'; ps -A -o PID,PPID,S,WCHAN,NAME | grep -E ' [DZ] ' | head -15
    dumpsys power | grep -E '^ *mWakefulness=|mScreenOffTimeoutSetting='
    dumpsys window | grep -E 'mCurrentFocus=|mFocusedApp=' | head -4
    echo 'activity records and waiting starts:'
    dumpsys activity activities | grep -E 'mWaitingActivityLaunched|mTargetComponent|opResumedActivity|mSleeping=' | head -12
    dumpsys activity activities | grep -A95 \"Hist .*\$P\" | grep -E 'Hist |processName=|app=|state=|finishing=|visibleRequested=|mVisibleRequested=|nowVisible=|launchFailed|mStartingData|idle=|pausing' | head -24
    echo 'process records:'
    dumpsys activity processes | grep -E \"\$P|pendingStart=|mPersistentStartingProcesses|waiting for|on hold\" | grep -E \"\$P|hold\" | head -16
    echo 'exit records:'
    dumpsys activity exit-info \$P | grep -oE 'timestamp=[0-9: .-]+|pid=[0-9]+|reason=[0-9]+ \\([A-Z ]+\\)|subreason=[0-9]+ \\([A-Z ]+\\)|status=[0-9]+|description=.*' | head -24
    dumpsys package \$P | grep -oE '(appId|userId)=[0-9]+|stopped=[a-z]+' | head -4
  " 2>&1 | tr -d '\r' || echo "(state read ended with rc $?)"
}

# framework <since: device epoch> — the framework's log since the iteration
# began, the uninstall included.
framework() {
  echo "--- framework log since the iteration began ---"
  timeout 30 adb -s "${DEVICE}" logcat -d -b events,system,main,crash -v threadtime -T "$1" 2>/dev/null | tr -d '\r' \
    | awk -v pkg="${PKG}" '
      { tag = $6; sub(/:$/, "", tag) }
      tag ~ /^(boot_progress_|watchdog|power_screen_|screen_toggled|am_low_memory|am_meminfo_not|wm_failed_to_pause|am_wtf|power_sleep|device_idle)/ { print; next }
      tag ~ /^(am_|wm_|pm_)/ { if (index($0, pkg) || tag ~ /^wm_(set_resumed|pause|on_paused|task_to_front|on_idle)/) print; next }
      tag !~ /^(ActivityManager|ActivityTaskManager|ActivityTaskSupervisor|WindowManager|WindowManagerShell|PackageManager|PackageInstaller|Zygote|zygote64|libprocessgroup|installd|OverlayManager|BroadcastQueue|Watchdog|lowmemorykiller|DEBUG|libc|init|CompatibilityChangeReporter|AppExitInfoTracker|CachedAppOptimizer|ProcessStats|PowerManagerService|BackupManagerService|system_server|Binder|ActivityThread)$/ { next }
      index($0, pkg) || /Destroy timeout of remove-task|refused to die|start not valid|failed to attach|Failure starting|attached to a previous|obituary|nable to (un)?freeze|exited due to signal|exited cleanly|exit zygote|WATCHDOG|[Pp]ause timeout|Slow operation|going to sleep|waking up|pre-initialized|zygote64|Fatal signal|Abort message/ { print }
    ' | sed -E 's#/data/app/[^ ]*#<app>#g' | tail -n 170 || true
}

# launch <first|restart> <device command> <since> <started: host ms> — one launch
# exactly as asked, never retried; the evidence when it gets no answer.
launch() {
  local kind="$1" cmd="$2" since="$3" t0="$4" asked pid rc=0 ms server word early=''
  server="$(timeout 5 adb -s "${DEVICE}" shell pidof system_server | tr -d '\r' || true)"
  asked="$(now_ms)"
  timeout "${LAUNCH_SECS}" adb -s "${DEVICE}" shell "${cmd}" > "${T}/am" 2>&1 & pid=$!
  while kill -0 "${pid}" 2>/dev/null; do
    # Before the 10 s after which the system gives up on a process that does not
    # attach, or on an old one that does not die.
    if [[ -z "${early}" ]] && (( $(now_ms) - asked > 8000 )); then
      early=1; state "8 s after the request, still unanswered" > "${T}/early"
    fi
    sleep 0.1
  done
  wait "${pid}" || rc=$?
  ms=$(( $(now_ms) - asked ))
  N[$kind]=$(( N[$kind] + 1 ))
  # A launch behind a wait that did not end in "gone" measures nothing.
  if [[ "${cmd}" == *task-wait* ]]; then
    read -r _ w0 word w1 < <(tr -d '\r' < "${T}/am" | grep '^task-wait ' || true) || true
    if [[ "${word:-}" != haven-task-gone ]]; then
      echo "the wait before iteration ${ITER}'s uninstall answered ${word:-nothing}"
      state "the wait"; framework "${since}"; exit 3
    fi
    echo $(( w1 - w0 )) >> "${T}/waits"
  fi
  if tr -d '\r' < "${T}/am" | grep -qx 'Status: ok'; then
    word="$(tr -d '\r' < "${T}/am" | sed -n 's/^LaunchState: //p')"
    if [[ "${word}" == UNKNOWN* ]]; then
      ODD[$kind]=$(( ODD[$kind] + 1 )); echo "ODD ${kind} #${N[$kind]}: Status: ok with LaunchState ${word} (${ms} ms)"
      framework "${since}"
    fi
    echo "${ms}" >> "${T}/ms.${kind}"
    return 0
  fi
  if (( rc != 124 )); then
    ODD[$kind]=$(( ODD[$kind] + 1 ))
    echo "ODD ${kind} #${N[$kind]}: rc ${rc} after ${ms} ms: $(tr -d '\r' < "${T}/am" | grep -E '^(Status|Error|LaunchState|cmd)' | tr '\n' ' ')"
    framework "${since}"
    return 0
  fi
  MISS[$kind]=$(( MISS[$kind] + 1 )); SHOWN=$(( SHOWN + 1 ))
  echo "MISS ${kind} #${N[$kind]} iteration ${ITER}: no answer in ${LAUNCH_SECS} s; asked $(( asked - t0 )) ms after the stop began; system_server before: ${server:-unread}"
  if (( SHOWN > 6 )); then
    echo "(evidence shown for the first six only)"
  else
    cat "${T}/early" 2>/dev/null || true
    state "after ${LAUNCH_SECS} s"
    framework "${since}"
  fi
  # Is the device stuck, or only that one start? It changes no count.
  rc=0
  timeout 20 adb -s "${DEVICE}" shell am start -W -n "${ACTIVITY}" > "${T}/am2" 2>&1 || rc=$?
  echo "a second start afterwards: rc ${rc} $(tr -d '\r' < "${T}/am2" | grep -E '^(Status|LaunchState|Error|Warning)' | tr '\n' ' ')"
  dev shell am force-stop "${PKG}" >/dev/null 2>&1 || true
}

device_now() { timeout 5 adb -s "${DEVICE}" shell date '+%s.%3N' | tr -d '\r' || true; }
read_pid() { OLD_PID="$(pid_now || true)"; OLD_PID="${OLD_PID%% *}"; }

preconditions
dev logcat -G 4M >/dev/null 2>&1 || true
for v in v0.1.13 v0.1.20; do timeout 120 adb -s "${DEVICE}" push "${APKS}/${v}.apk" "/data/local/tmp/${v}.apk" >/dev/null; done
END=$(( $(date +%s) + MINUTES * 60 ))
while (( $(date +%s) < END )); do
  ITER=$(( ITER + 1 ))
  v=v0.1.13; (( ITER % 2 )) || v=v0.1.20
  read_pid; since="$(device_now)"; t0="$(now_ms)"
  case "${ARM}" in
    gate)
      install_fresh "${DEVICE}" "${APKS}/${v}.apk" > "${T}/install" 2>&1 || { cat "${T}/install"; exit 3; }
      launch first "am start -W -n ${ACTIVITY}" "${since}" "${t0}"
      dev shell "uiautomator dump /sdcard/drill.xml >/dev/null 2>&1; rm -f /sdcard/drill.xml" || true
      read_pid; since="$(device_now)"; t0="$(now_ms)"
      dev shell am force-stop "${PKG}" >/dev/null 2>&1 || true
      launch restart "am start -W -n ${ACTIVITY}" "${since}" "${t0}" ;;
    tight)
      launch first "am force-stop ${PKG}; pm uninstall ${PKG} >/dev/null 2>&1; pm install -r /data/local/tmp/${v}.apk >/dev/null; am start -W -n ${ACTIVITY}" "${since}" "${t0}" ;;
    tight-wait)
      launch first "am force-stop ${PKG}; ${TASK_WAIT}; pm uninstall ${PKG} >/dev/null 2>&1; pm install -r /data/local/tmp/${v}.apk >/dev/null; am start -W -n ${ACTIVITY}" "${since}" "${t0}" ;;
    *) echo "unknown arm"; exit 2 ;;
  esac
  (( ITER % 25 )) || echo "progress: iteration ${ITER}, first ${N[first]}/${MISS[first]} missed, restart ${N[restart]}/${MISS[restart]} missed"
done
