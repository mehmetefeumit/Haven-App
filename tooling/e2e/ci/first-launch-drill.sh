#!/usr/bin/env bash
#
# DRILL, never merged: how often does the first launch after an uninstall and a
# fresh install get no answer from `am start -W`, and what is the system's state
# when it does? Jobs 160567173976 and 162636170251 are the two known misses.
#
#   first-launch-drill.sh <arm> <minutes> <dir holding v0.1.13.apk, v0.1.20.apk>
#
# Arms (each loops until <minutes> are up and counts every launch):
#   gate     the gate's own steps: install_fresh (force-stop, uninstall, install,
#            both barriers), the three grants, a log call, `am start -W`; then a
#            screen dump, a force-stop and a relaunch, the control
#   dwell    the same, with 20 s of screen dumps before the next uninstall
#   tight    force-stop, uninstall, install and start in ONE device shell: no
#            barrier, no adb round trip between them
#   restart  no uninstall at all: `am start -S -W`, the shortest gap from a kill
#            to a start. The last minutes provoke four causes on purpose and
#            print what each looks like from outside (SIGNATURE lines)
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
      index($0, pkg) || /refused to die|start not valid|failed to attach|Failure starting|attached to a previous|obituary|nable to (un)?freeze|exited due to signal|exited cleanly|exit zygote|WATCHDOG|[Pp]ause timeout|Slow operation|going to sleep|waking up|pre-initialized|zygote64|Fatal signal|Abort message/ { print }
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

grants() {
  local p
  for p in POST_NOTIFICATIONS ACCESS_FINE_LOCATION ACCESS_COARSE_LOCATION; do
    dev shell pm grant "${PKG}" "android.permission.${p}" >/dev/null 2>&1 || true
  done
}

# signature <name> <seconds> <device command> — a cause provoked on purpose, and
# what the gate would have seen of it.
signature() {
  local name="$1" secs="$2" cmd="$3" since rc=0 answer
  since="$(device_now)"
  timeout "${secs}" adb -s "${DEVICE}" shell "${cmd}" > "${T}/sig" 2>&1 || rc=$?
  answer="$(tr -d '\r' < "${T}/sig" | grep -E '^(Status|LaunchState|Error)' | tr '\n' ' ' || true)"
  if (( rc == 124 )); then answer="NO ANSWER in ${secs} s"; fi
  pp_focused "${DEVICE}" "${PRIV}"
  echo "SIGNATURE ${name}: am: ${answer:-nothing} (rc ${rc}); process: $(pid_now | grep -q . && echo running || echo none); input focus $(_pp_focus_words "${PP_FOCUSED}")"
  SIG_RC="${rc}"
  if (( rc == 124 )) || [[ "${name}" == late-force-stop || "${name}" == start-never-attached ]]; then
    state "signature ${name}"; framework "${since}"
  fi
  dev shell "am force-stop ${PKG}" >/dev/null 2>&1 || true
}

signatures() {
  local i
  timeout 30 adb -s "${DEVICE}" root || true
  timeout 60 adb -s "${DEVICE}" wait-for-device
  echo "signatures: adb is $(dev shell id -u | tr -d '\r')"
  # A force-stop that lands on the new process while its start is waited on.
  for i in 1 2 3; do
    signature late-force-stop 25 "am force-stop ${PKG}; while pidof ${PKG} >/dev/null; do :; done; am start -W -n ${ACTIVITY} & until pidof ${PKG} >/dev/null; do :; done; am force-stop ${PKG}; wait"
  done
  # The new process stopped before it can attach.
  for i in 1 2 3; do
    signature start-never-attached 25 "am force-stop ${PKG}; while pidof ${PKG} >/dev/null; do :; done; am start -W -n ${ACTIVITY} & until p=\$(pidof ${PKG}); do :; done; kill -STOP \$p; wait"
  done
  # The display asleep.
  signature display-asleep 25 "am force-stop ${PKG}; input keyevent KEYCODE_SLEEP; am start -W -n ${ACTIVITY}"
  dev shell "input keyevent KEYCODE_WAKEUP; wm dismiss-keyguard" >/dev/null 2>&1 || true
  # The old process not seen to die in time: the system's 10 s bound cut to 1 ms.
  dev shell device_config put activity_manager process_kill_timeout 1
  for (( i = 0; i < 25; i++ )); do
    dev shell "am start -W -n ${ACTIVITY}" >/dev/null 2>&1 || true
    signature old-process-not-dead 20 "am start -S -W -n ${ACTIVITY}"
    (( SIG_RC != 124 )) || break
  done
  dev shell device_config delete activity_manager process_kill_timeout || true
}

preconditions
dev logcat -G 4M >/dev/null 2>&1 || true
for v in v0.1.13 v0.1.20; do timeout 120 adb -s "${DEVICE}" push "${APKS}/${v}.apk" "/data/local/tmp/${v}.apk" >/dev/null; done
END=$(( $(date +%s) + MINUTES * 60 ))
if [[ "${ARM}" == restart ]]; then
  END=$(( END - 720 ))
  install_fresh "${DEVICE}" "${APKS}/v0.1.20.apk"
  dev shell am start -W -n "${ACTIVITY}" >/dev/null 2>&1 || true
fi
while (( $(date +%s) < END )); do
  ITER=$(( ITER + 1 ))
  v=v0.1.13; (( ITER % 2 )) || v=v0.1.20
  read_pid; since="$(device_now)"; t0="$(now_ms)"
  case "${ARM}" in
    gate|dwell)
      install_fresh "${DEVICE}" "${APKS}/${v}.apk" > "${T}/install" 2>&1 || { cat "${T}/install"; exit 3; }
      grants
      # The gate clears the logs here; a read of the same cost keeps them.
      dev logcat -b all -g >/dev/null 2>&1 || true
      launch first "am start -W -n ${ACTIVITY}" "${since}" "${t0}"
      dev shell "uiautomator dump /sdcard/drill.xml >/dev/null 2>&1; rm -f /sdcard/drill.xml" || true
      read_pid; since="$(device_now)"; t0="$(now_ms)"
      dev shell am force-stop "${PKG}" >/dev/null 2>&1 || true
      launch restart "am start -W -n ${ACTIVITY}" "${since}" "${t0}"
      if [[ "${ARM}" == dwell ]]; then
        until_s=$(( $(date +%s) + 20 ))
        while (( $(date +%s) < until_s )); do
          dev shell "uiautomator dump /sdcard/drill.xml >/dev/null 2>&1; rm -f /sdcard/drill.xml" || true
        done
      fi ;;
    tight)
      launch first "am force-stop ${PKG}; pm uninstall ${PKG} >/dev/null 2>&1; pm install -r /data/local/tmp/${v}.apk >/dev/null; am start -W -n ${ACTIVITY}" "${since}" "${t0}" ;;
    restart)
      launch restart "am start -S -W -n ${ACTIVITY}" "${since}" "${t0}" ;;
    *) echo "unknown arm"; exit 2 ;;
  esac
  (( ITER % 25 )) || echo "progress: iteration ${ITER}, first ${N[first]}/${MISS[first]} missed, restart ${N[restart]}/${MISS[restart]} missed"
done
[[ "${ARM}" != restart ]] || signatures
