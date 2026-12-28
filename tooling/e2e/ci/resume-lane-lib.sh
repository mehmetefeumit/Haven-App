#!/usr/bin/env bash
#
# The Android resume lane's device helpers, parsers and constants. SOURCED,
# never run: by run-android-resume.sh (job A: the update and boot legs) and
# run-android-resume-stop.sh (job B: the user's Stop legs), one definition so
# the two jobs read the device the same way.
#
# Nothing here calls another library's waiting function (logscan_gate,
# install_app, location_ready): check_e2e_lane_budget.sh could not count such
# a wait, so the runners make those calls. A function that must show a log's
# tail on failure calls fail_with_log, and the runner's EXIT trap echoes it
# through the gate.
#
# Every wait is a bounded poll on a positive marker; an absence is read once
# after the marker that the decision ran, or over a named window where no
# marker exists. The prefs file Haven's native resume state lives in
# (ResumeRule.kt ResumeState) is read through run-as, as SharedPreferences
# writes it.

# shellcheck source=tooling/e2e/ci/guest-net-lib.sh
source "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/guest-net-lib.sh"

readonly PKG="com.oblivioustech.haven"
readonly DEVICE="emulator-5554"
readonly LOG_DIR="/tmp/resume-logs"
# Outside LOG_DIR, which the workflow uploads whole.
readonly LOGSCAN_REPORT="/tmp/logscan-report-resume.ndjson"
readonly NEEDLE_DIR="/tmp/haven-soak/needles"

readonly RESUME_TIMEOUT="${RESUME_PUBLISH_TIMEOUT:-300}"
readonly NOTICE_TIMEOUT="${RESUME_NOTICE_TIMEOUT:-90}"
readonly BOOT_TIMEOUT="${RESUME_BOOT_TIMEOUT:-300}"
readonly SHUTDOWN_TIMEOUT="${RESUME_SHUTDOWN_TIMEOUT:-120}"
readonly ADB_READ_SECS="${RESUME_ADB_READ_SECS:-20}"
readonly PERSIST_TIMEOUT="${RESUME_PERSIST_TIMEOUT:-30}"
readonly STOP_TIMEOUT="${RESUME_STOP_TIMEOUT:-30}"
readonly WATCHDOG_TIMEOUT="${RESUME_WATCHDOG_TIMEOUT:-120}"
readonly NET_TIMEOUT="${RESUME_NET_TIMEOUT:-60}"
# Opening Haven: the activity's launch, the setup target's reopen branch (no
# setup is made again) and the service's start, a cold engine each.
readonly REOPEN_TIMEOUT="${RESUME_REOPEN_TIMEOUT:-120}"
# After a stop latch: a run latches the stop (BootResume.resume's enforce, the
# watchdog's, the catch-up gate's) BEFORE it decides and acts, and what it
# could then do wrong — startForegroundService or the notice's post — follows
# in the same run within moments. The window in which neither may appear.
readonly SETTLE_SECS="${RESUME_SETTLE_SECS:-20}"
# Shorter than the app freezer's ~10 s, so the round after ForceStopRunnable's
# lands in the process it initialised (run-m7-background-catchup.sh).
readonly FORCE_RUN_ROUND_SECS=4
# Past a periodic run's next run time from any run at or before the guest's
# current reading: WorkManager's 15-minute interval, as much again in margin,
# and a minute.
readonly SKEW_STEP_SECS=$(( 31 * 60 ))
# A periodic worker's first run is due when it is enqueued (workmanager 0.10
# applies no flex) and each later one 15 minutes after the last: a watchdog
# job held further out than this from the start that armed it has had its
# immediate first run.
readonly REARM_MIN_SECS=$(( 10 * 60 ))
# How close a read-back of the guest clock must be to the time set.
readonly CLOCK_TOLERANCE_SECS=60
readonly GEO_SECS=5

# The service's own markers (background_location_task.dart,
# background_resume_gate.dart) and the setup target's.
readonly MARK_ARMED='[ResumeSetup] sharing service armed'
readonly MARK_REOPENED='[ResumeSetup] sharing started by a reopen'
readonly MARK_SYSTEM_START='[BackgroundTask] onStart (starter=TaskStarter.system)'
readonly MARK_USER_START='[BackgroundTask] onStart (starter=TaskStarter.developer)'
# A cycle that published at least once: magnitudeBucket (log_alias.dart) prints
# 0, 1, 2-4 or 5+, and `Published to 0/1` is a cycle that published NOTHING, so
# a fixed-string match on the prefix would pass a resume that never sent a fix.
readonly MARK_PUBLISHED_RE='\[BackgroundTask\] Published to (1|2-4|5\+)/'
readonly MARK_REFUSED='[BackgroundTask] system start refused'
# Every Dart path of a catch-up wake prints this prefix first
# (background_catchup_worker.dart), so its absence is a wake whose Dart never ran.
readonly MARK_CATCHUP='[CatchupWorker]'
# A catch-up wake's Dart while the service runs (kCatchupWorkerFgsAliveMarker),
# and the CI dispatcher's (m7_worker_ci_oneoff.dart kM7CiLoopbackArmedMarker):
# K's positive control, which shows the cold worker this APK registers runs
# Dart that can reach the CI relay, so C's and W's "no Dart, no connection"
# can fail.
readonly MARK_CATCHUP_FGS_SKIP='[CatchupWorker] wake: FGS alive — skip'
readonly MARK_CI_LOOPBACK='[M7CI] ws:// loopback opt-in armed'
# ResumeNotice.kt: its fixed id and channel, as `dumpsys notification` keys it.
readonly NOTICE_KEY="|${PKG}|4832|"
readonly NOTICE_CHANNEL="channel=haven_resume_v1"
readonly FGS_CLASS="com.pravera.flutter_foreground_task.service.ForegroundService"
readonly BG_PERM="android.permission.ACCESS_BACKGROUND_LOCATION"
# What says where a leg stopped: the service's own lines, the location plugin's,
# WorkManager's and what the platform answered them. A raw tail is other
# processes' lines.
# The runners' echo_log_tail prints these first.
readonly LEG_CONTEXT_RE=' flutter : |FlutterGeolocator|opStatusCode|oblivioustech.*(died|Killing|[Ff]oreground)|gms\.persistent.*(died|Killing)|Start proc [0-9]+:com\.google\.android\.gms\.persistent|WM-(WorkerWrapper|SystemJobScheduler|SystemJobService|ForceStopRunnable|Processor)|Start proc [0-9]+:com\.oblivioustech|Force stopping com\.oblivioustech'
readonly LEG_CONTEXT_MAX=200
# What the platform holds about location when a publishing leg ends, read by
# save_location_state: the app's location app-ops, and the location service's
# lines for its providers (who serves each, what is asked of it, each
# registration, its event log). Never a verdict. Kept OUTSIDE LOG_DIR, so it is
# not uploaded and reaches the job log only through echo_log_tail, on a failure.
readonly STATE_DIR="${RESUME_STATE_DIR:-/tmp/resume-location-state}"
readonly STATE_READ_SECS=10
readonly STATE_KEEP_RE="provider|Provider|listeners:|service[:=]|enabled=|allowed=|identity=|connected|[Tt]hrottl|LOCATION|${PKG}|com\.google\.android\.gms"
# A line that carries a position is dropped at the read.
readonly STATE_DROP_RE='Location\[|[0-9]\.[0-9]{4,}'
readonly STATE_MAX=400
readonly JOB_NAMESPACE="androidx.work.systemjobscheduler"
readonly SYSTEMJOB_COMPONENT="${PKG}/androidx.work.impl.background.systemjob.SystemJobService"
# A job read that failed or holds no job list: never "no job".
readonly JOBS_UNREADABLE="the job list could not be read (dumpsys jobscheduler failed or printed no job list), so neither job's registration is known."
readonly RESUME_PREFS="shared_prefs/haven_resume_state.xml"
# ResumeRule.kt ResumeCause: the bits of notice_causes.
readonly CAUSE_BACKGROUND=4
readonly CAUSE_UNKNOWN=16
# The host-side count of connections opened to the CI relay's port: strfry
# logs none at its E2E verbosity (docs/CI_HARDENING_BACKLOG.md), so a counting
# rule in the host's OUTPUT chain sees every connection the emulator, whose
# guest reaches 10.0.2.2 through host loopback, opens to it.
readonly RELAY_PORT=7777
readonly RELAY_SYN_COMMENT="haven-resume-relay-syn"

LOGCAT_PID=""
GEO_PID=""
CLOCK_SKEWED=0
SAVED_AUTO_TIME=""
NET_OFF=0
SYN_RULE=0
REOPENED_AT=""
RL_FAIL_LOG=""
# The capture start_logcat last started: the leg a failure ends in.
RL_LEG_LOG=""
# A publishing leg that did not publish: the runner's EXIT trap shows the
# location state it ended in, beside the publishing legs before it.
RL_FAIL_STATE=""

fail() {
  echo "RESUME-LANE-FAIL: $*" >&2
  exit 1
}

# fail_with_log <log> <message> — fails, and the runner's EXIT trap shows the
# tail of <log> once the log-privacy gate has passed it.
fail_with_log() {
  RL_FAIL_LOG="$1"
  fail "$2"
}

# --- Parsers: pure, stdin or arguments in, a verdict out -------------------

# published_in <log> — whether <log> holds a cycle that published at least once.
published_in() {
  grep -aqE -- "${MARK_PUBLISHED_RE}" "$1" 2>/dev/null
}

# location_state_lines — stdin save_location_state's reads, stdout what is kept.
location_state_lines() {
  tr -d '\r' | grep -aE -- "${STATE_KEEP_RE}" | grep -avE -- "${STATE_DROP_RE}" || true
}

# haven_job_ids_in <constrained> — reads `dumpsys jobscheduler` on stdin and
# prints the id of every registered WorkManager job of Haven's whose required
# constraints name CONNECTIVITY or BATTERY_NOT_LOW (1: the catch-up worker's)
# or neither (0: the resume watchdog's). The id is printed in either unique-id
# form, `#u0aN/` or a namespace's `<ns>:u0aN/`.
haven_job_ids_in() {
  awk -v comp="${SYSTEMJOB_COMPONENT}" -v want="$1" '
    function flush() { if (ours && constrained == want && id != "") print id; ours = 0 }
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

# haven_job_lines_in — reads `dumpsys jobscheduler` on stdin and prints, for
# each job of Haven's WorkManager, its id and what JobScheduler holds it on:
# a failed wait's evidence of which job is missing and why the other waits.
haven_job_lines_in() {
  awk -v comp="${SYSTEMJOB_COMPONENT}" '
    /^[ \t]*JOB [^ ]*u[0-9]+a[0-9]+\/[0-9]+:/ {
      ours = index($0, comp) > 0
      if (ours) { id = $0; sub(/^[ \t]*JOB [^ ]*u[0-9]+a[0-9]+\//, "", id); sub(/:.*/, "", id); print "job " id }
      next
    }
    /^[^ \t]/ { ours = 0 }
    ours && /(Required|Satisfied|Unsatisfied) constraints:|Run time:|Ready:/ { sub(/^[ \t]+/, "  "); print }'
}

# job_earliest_secs_in <id> — reads `dumpsys jobscheduler` on stdin and prints
# how many seconds from now job <id> of Haven's may first run, from its
# `earliest=+<duration>`; nothing when it may run now or reads otherwise.
job_earliest_secs_in() {
  awk -v comp="${SYSTEMJOB_COMPONENT}" -v want="$1" '
    /^[ \t]*JOB [^ ]*u[0-9]+a[0-9]+\/[0-9]+:/ {
      id = $0; sub(/^[ \t]*JOB [^ ]*u[0-9]+a[0-9]+\//, "", id); sub(/:.*/, "", id)
      ours = index($0, comp) > 0 && id == want
      next
    }
    /^[^ \t]/ { ours = 0 }
    ours && match($0, /earliest=\+[0-9dhms]+/) {
      d = substr($0, RSTART + 10, RLENGTH - 10); s = 0; n = ""
      for (i = 1; i <= length(d); i++) {
        c = substr(d, i, 1)
        if (c ~ /[0-9]/) { n = n c; continue }
        if (c == "d") s += n * 86400
        else if (c == "h") s += n * 3600
        else if (c == "m" && substr(d, i + 1, 1) == "s") { i++; n = ""; continue }
        else if (c == "m") s += n * 60
        else if (c == "s") s += n
        n = ""
      }
      print s; exit
    }'
}

# job_run_state_in <id> — reads `dumpsys jobscheduler` on stdin and prints, from
# job <id>'s `Ready:` line (JobSchedulerService.dump), `idle` when it reads
# `!pending=true` and `!active=true`, `busy` when either reads false, and
# nothing when the line or either field is absent.
job_run_state_in() {
  awk -v comp="${SYSTEMJOB_COMPONENT}" -v want="$1" '
    /^[ \t]*JOB [^ ]*u[0-9]+a[0-9]+\/[0-9]+:/ {
      id = $0; sub(/^[ \t]*JOB [^ ]*u[0-9]+a[0-9]+\//, "", id); sub(/:.*/, "", id)
      ours = index($0, comp) > 0 && id == want
      next
    }
    /^[^ \t]/ { ours = 0 }
    ours && /^[ \t]*Ready:/ {
      p = match($0, /!pending=(true|false)/) ? substr($0, RSTART + 9, RLENGTH - 9) : ""
      a = match($0, /!active=(true|false)/) ? substr($0, RSTART + 8, RLENGTH - 8) : ""
      if (p != "" && a != "") print ((p == "true" && a == "true") ? "idle" : "busy")
      exit
    }'
}

# pref_set_in <key> — reads haven_resume_state.xml on stdin: whether boolean
# <key> reads true, as SharedPreferences writes it.
pref_set_in() {
  grep -qE "<boolean name=\"$1\" value=\"true\" ?/>"
}

# notice_cause_latched_in <bit> — reads haven_resume_state.xml on stdin:
# whether notice_causes, an int, has <bit> set.
notice_cause_latched_in() {
  local v
  v="$(sed -nE 's/.*<int name="notice_causes" value="([0-9]+)" ?\/>.*/\1/p' | head -n 1)"
  [[ "${v}" =~ ^[0-9]+$ ]] && (( (v & $1) != 0 ))
}

# update_kill_first_in — reads a leg's logcat on stdin: which of an update's
# two kills ended Haven's process first, the only one whose exit record is
# written — `replace-broadcast` (the replace broadcast's force stop, which
# reads as REASON_USER_REQUESTED), `installer` (the installer's freeze kill)
# or `none`. Prints the token alone, never the line.
update_kill_first_in() {
  tr -d '\r' | awk -v pkg="${PKG}" '
    !found && index($0, "ActivityManager: Killing ") && index($0, ": stop " pkg " due to ") {
      if ($0 ~ / due to pkg removed$/) { print "replace-broadcast"; found = 1 }
      else if ($0 ~ / due to installPackageLI$/) { print "installer"; found = 1 }
    }
    END { if (!found) print "none" }'
}

# rl_state_line_in <kill token> — reads haven_resume_state.xml on stdin and
# prints a failing leg's resume state in fixed tokens: both latches, the
# notice causes' bits and <kill token>; `prefs=unread` when no map was read.
# No pid, instant, exit-record key or URL is ever printed.
rl_state_line_in() {
  local prefs causes stopped=0 unproven=0
  prefs="$(cat)"
  if ! grep -qE '<map ?/?>' <<<"${prefs}"; then
    echo "RESUME-LANE-STATE: prefs=unread update_kill=$1"
    return 0
  fi
  pref_set_in user_stopped <<<"${prefs}" && stopped=1
  pref_set_in stop_unproven <<<"${prefs}" && unproven=1
  causes="$(sed -nE 's/.*<int name="notice_causes" value="([0-9]+)" ?\/>.*/\1/p' <<<"${prefs}")"
  causes="${causes%%$'\n'*}"
  [[ "${causes}" =~ ^[0-9]+$ ]] || causes=unset
  echo "RESUME-LANE-STATE: user_stopped=${stopped} stop_unproven=${unproven} notice_causes=${causes} update_kill=$1"
}

# package_stopped_in — reads `dumpsys package` on stdin: whether user 0's
# record carries the stopped state a force stop sets.
package_stopped_in() {
  grep -qE '^[[:space:]]*User 0:.*[[:space:]]stopped=true([[:space:]]|$)'
}

# activity_records_in — reads `dumpsys activity activities` on stdin and
# prints, once each, the record of every activity of Haven's it lists.
activity_records_in() {
  grep -F " ${PKG}/" | grep -oE 'ActivityRecord\{[0-9a-f]+' | sort -u || true
}

# net_has_default_in <summary> — the guest-net-lib.sh summary names a default
# network that is CONNECTED and has the INTERNET capability.
net_has_default_in() {
  local def
  def="$(sed -n 's/^default \([0-9][0-9]*\)$/\1/p' <<<"${1:-}")"
  [[ -n "${def}" ]] && grep -qE "^net ${def} [A-Z_|]+ CONNECTED validated=[01] internet=1 " <<<"${1:-}"
}

# syn_count_in — reads `iptables -L OUTPUT -v -x -n` on stdin and prints the
# packet count of the relay counting rule; nothing when it is not there.
syn_count_in() {
  awk -v c="/* ${RELAY_SYN_COMMENT} */" 'index($0, c) > 0 && $1 ~ /^[0-9]+$/ { print $1; exit }'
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

# --- Device helpers ---------------------------------------------------------

# start_logcat <file> [keep] — clears the device buffers first so a leg sees
# only its own markers, except after a boot (`keep`): the receiver may already
# have acted, and a fresh boot's buffer holds nothing older.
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
  RL_LEG_LOG="$1"
}

stop_logcat() {
  if [[ -n "${LOGCAT_PID}" ]] && kill -0 "${LOGCAT_PID}" 2>/dev/null; then
    kill "${LOGCAT_PID}" 2>/dev/null || true
  fi
}

# The emulator's GPS, fed with the Alice sentinel fix (host-needles.sh) while a
# leg waits for a publish. `geo fix` takes LONGITUDE first.
start_geo() {
  stop_geo
  ( while :; do
      adb -s "${DEVICE}" emu geo fix "${HN_COORD_ALICE##*,}" "${HN_COORD_ALICE%%,*}" >/dev/null 2>&1 || true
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

# wait_for_marker <log> <marker> — <marker> in <log> within RESUME_TIMEOUT.
wait_for_marker() {
  local logfile="$1" marker="$2"
  local deadline=$(( SECONDS + RESUME_TIMEOUT ))
  while (( SECONDS < deadline )); do
    grep -aqF -- "${marker}" "${logfile}" 2>/dev/null && return 0
    sleep 2
  done
  return 1
}

# wait_for_markers <log> <marker>... — every <marker> in <log>, in any order,
# within REOPEN_TIMEOUT.
wait_for_markers() {
  local logfile="$1" m missing
  shift
  local deadline=$(( SECONDS + REOPEN_TIMEOUT ))
  while (( SECONDS < deadline )); do
    missing=0
    for m in "$@"; do
      grep -aqF -- "${m}" "${logfile}" 2>/dev/null || missing=1
    done
    (( missing )) || return 0
    sleep 2
  done
  return 1
}

# wait_for_publish <log> — a cycle that published, within RESUME_TIMEOUT.
wait_for_publish() {
  local logfile="$1"
  local deadline=$(( SECONDS + RESUME_TIMEOUT ))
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

package_stopped() {
  local out
  out="$(timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell dumpsys package "${PKG}" 2>/dev/null)" \
    && package_stopped_in <<<"${out}"
}

# resume_prefs — Haven's native resume state, as the debug app's own uid reads it.
resume_prefs() {
  timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell run-as "${PKG}" cat "${RESUME_PREFS}" 2>/dev/null || true
}

user_stop_latched() {
  resume_prefs | pref_set_in user_stopped
}

stop_unproven_latched() {
  resume_prefs | pref_set_in stop_unproven
}

notice_cause_latched() {
  resume_prefs | notice_cause_latched_in "$1"
}

# rl_state_line — the runners' EXIT trap, on a failure: the guest's resume
# state and which update kill came first in the leg it ended in, to stderr.
rl_state_line() {
  local kill=none
  if [[ -n "${RL_LEG_LOG}" && -f "${RL_LEG_LOG}" ]]; then
    kill="$(update_kill_first_in < "${RL_LEG_LOG}")"
  fi
  resume_prefs | rl_state_line_in "${kill}" >&2
}

# wait_for_stop_latch <leg> — either stop verdict latched: the positive marker
# that a run read the stop (or could not rule one out) after a boot or update.
wait_for_stop_latch() {
  local deadline=$(( SECONDS + NOTICE_TIMEOUT )) prefs
  while (( SECONDS < deadline )); do
    prefs="$(resume_prefs)"
    if pref_set_in user_stopped <<<"${prefs}" || pref_set_in stop_unproven <<<"${prefs}"; then
      return 0
    fi
    sleep 2
  done
  fail "$1: no run latched a stop verdict within ${NOTICE_TIMEOUT}s."
}

# wait_for_user_stop <leg> — the user-stop latch alone.
wait_for_user_stop() {
  local deadline=$(( SECONDS + NOTICE_TIMEOUT ))
  while (( SECONDS < deadline )); do
    resume_prefs | pref_set_in user_stopped && return 0
    sleep 2
  done
  fail "$1: no run latched the user's stop within ${NOTICE_TIMEOUT}s."
}

# wait_for_unproven <leg> — the cannot-tell latch alone.
wait_for_unproven() {
  local deadline=$(( SECONDS + NOTICE_TIMEOUT ))
  while (( SECONDS < deadline )); do
    resume_prefs | pref_set_in stop_unproven && return 0
    sleep 2
  done
  fail "$1: no run latched the unproven end within ${NOTICE_TIMEOUT}s."
}

# adbd as root, for the permission store and the guest clock. It restarts
# adbd, which ends a running logcat capture, so it runs before the leg's
# capture starts; a cold boot leaves adbd unprivileged again.
become_root() {
  timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" root >/dev/null 2>&1 || true
  local deadline=$(( SECONDS + ADB_READ_SECS )) uid
  while (( SECONDS < deadline )); do
    uid="$(timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell id -u 2>/dev/null | tr -d '\r' || true)"
    [[ "${uid}" == 0 ]] && return 0
    sleep 1
  done
  fail "$1: adbd did not come back as root within ${ADB_READ_SECS}s."
}

# Runtime-permission changes reach disk on a DEFERRED write, and a power-off
# before it lands brings the old grant back at the next boot (run
# 45810833225's B2 resumed and published after a revoke made seconds before
# the power-off). So the leg waits, bounded, for the permission store's
# modification time to move past the one read before the revoke.
revoke_background_persisted() {
  local leg="$1" store before now
  store="$(timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell \
    'ls /data/misc_de/0/apexdata/com.android.permission/runtime-permissions.xml /data/system/users/0/runtime-permissions.xml 2>/dev/null' \
    | head -n 1 | tr -d '\r' || true)"
  [[ -n "${store}" ]] || fail "${leg}: no runtime-permissions store found on the guest."
  before="$(timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell stat -c %Y "${store}" 2>/dev/null | tr -d '\r' || true)"
  [[ "${before}" =~ ^[0-9]+$ ]] || fail "${leg}: the runtime-permissions store's modification time is unreadable."
  # One whole second past the read, so the write the revoke schedules cannot
  # share `before`'s second and go unseen.
  sleep 1
  timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell pm revoke "${PKG}" "${BG_PERM}" >/dev/null 2>&1 \
    || fail "${leg}: could not revoke ${BG_PERM}."
  local deadline=$(( SECONDS + PERSIST_TIMEOUT ))
  while (( SECONDS < deadline )); do
    now="$(timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell stat -c %Y "${store}" 2>/dev/null | tr -d '\r' || true)"
    [[ "${now}" =~ ^[0-9]+$ ]] && (( now > before )) && return 0
    sleep 1
  done
  fail "${leg}: the revoke did not reach the runtime-permissions store within ${PERSIST_TIMEOUT}s."
}

# wait_for_no_service <leg> — the activity manager holds no record of the
# service at all: not running, not pending and not scheduled to restart, so
# nothing the revoke's kill set off is still to come.
wait_for_no_service() {
  local deadline=$(( SECONDS + RESUME_TIMEOUT )) out
  while (( SECONDS < deadline )); do
    out="$(timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell dumpsys activity services "${PKG}" 2>/dev/null || true)"
    [[ -n "${out}" ]] && ! grep -qF -- "${FGS_CLASS}" <<<"${out}" && return 0
    sleep 2
  done
  fail "$1: the service, or a restart of it, was still on record ${RESUME_TIMEOUT}s after the revoke."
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

grant_background() {
  adb -s "${DEVICE}" shell pm grant "${PKG}" "${BG_PERM}" >/dev/null 2>&1 || fail "$1: could not grant ${BG_PERM}."
  background_granted || fail "$1: ${BG_PERM} does not read back as granted."
}

app_pid() {
  timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell pidof "${PKG}" 2>/dev/null | tr -d '\r' || true
}

# save_location_state <leg> — one bounded read; one that fails leaves a short
# or empty file. The app-ops first: the location service's event log is the tail.
save_location_state() {
  local out="${STATE_DIR}/location-state.${1,,}.log"
  mkdir -p "${STATE_DIR}"
  { timeout "${STATE_READ_SECS}" adb -s "${DEVICE}" shell "cmd appops get ${PKG}; dumpsys location" 2>/dev/null || true
  } | location_state_lines > "${out}" || true
}

# A resumed service: a SYSTEM start, then a publish, then no notice. The
# platform's location state is saved as the publish wait ends, either way.
expect_resumed() {
  local leg="$1" log="$2" published=1
  start_geo
  wait_for_marker "${log}" "${MARK_SYSTEM_START}" \
    || fail_with_log "${log}" "${leg}: no system start of the service within ${RESUME_TIMEOUT}s."
  wait_for_publish "${log}" || published=0
  save_location_state "${leg}"
  if (( ! published )); then
    RL_FAIL_STATE="${leg}"
    fail_with_log "${log}" "${leg}: the resumed service did not publish within ${RESUME_TIMEOUT}s."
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
  wait_for_notice || fail_with_log "${log}" "${leg}: no resume notice within ${NOTICE_TIMEOUT}s."
  # The notice is the positive marker that the decision ran, so the service's
  # absence is read once, with no timed absence wait.
  service_foreground && fail "${leg}: a service runs although the resume rule refuses it."
  assert_no_crash "${leg}"
  echo "[${leg}] PASS: the resume notice is posted, no service runs."
}

# expect_quiet <leg> <log> — the window in which a boot or an update that may
# start nothing must not: no system start, no service, no resume notice. No
# decision a run makes there leaves a marker to wait for instead, so the
# absence is read over NOTICE_TIMEOUT.
expect_quiet() {
  local leg="$1" log="$2"
  local deadline=$(( SECONDS + NOTICE_TIMEOUT ))
  while (( SECONDS < deadline )); do
    if grep -aqF -- "${MARK_SYSTEM_START}" "${log}" 2>/dev/null; then
      fail_with_log "${log}" "${leg}: the service started although nothing may start it."
    fi
    service_foreground && fail "${leg}: a service runs although nothing may start it."
    if notice_posted; then
      fail_with_log "${log}" "${leg}: the resume notice is posted although nothing may post it."
    fi
    sleep 2
  done
  assert_no_crash "${leg}"
}

# expect_settled <leg> <log> — after a stop latch, the SETTLE_SECS window in
# which the run that latched it finishes its decision: no system start, no
# service and no resume notice may appear in it.
expect_settled() {
  local leg="$1" log="$2"
  local deadline=$(( SECONDS + SETTLE_SECS ))
  while (( SECONDS < deadline )); do
    if grep -aqF -- "${MARK_SYSTEM_START}" "${log}" 2>/dev/null; then
      fail_with_log "${log}" "${leg}: the service started again after the user stopped Haven."
    fi
    service_foreground && fail "${leg}: a service runs although the user stopped Haven."
    if notice_posted; then
      fail_with_log "${log}" "${leg}: the resume notice is posted although the user stopped Haven."
    fi
    sleep 2
  done
}

# log_has <log> <marker>... — every <marker> is in <log> (force_run_job's
# check for K's positive control).
log_has() {
  local log="$1" m
  shift
  for m in "$@"; do
    grep -aqF -- "${m}" "${log}" 2>/dev/null || return 1
  done
}

# wait_for_cause <leg> <bit> — notice_causes has <bit>: the cause is latched
# by the commit that follows a real post.
wait_for_cause() {
  local deadline=$(( SECONDS + NOTICE_TIMEOUT ))
  while (( SECONDS < deadline )); do
    resume_prefs | notice_cause_latched_in "$2" && return 0
    sleep 2
  done
  fail "$1: the notice is posted but its cause (bit $2) was not latched within ${NOTICE_TIMEOUT}s."
}

# expect_no_ui <leg> — a booted guest lists no Haven activity: nothing the
# boot ran launched UI.
expect_no_ui() {
  [[ -z "$(haven_activity_records)" ]] || fail "$1: a Haven activity is on record after the boot; a background run launched UI."
}

# wait_for_notice_gone <leg> — the notice an earlier leg posted is cancelled
# (an update cancels a package's notifications), so a later window starts
# from none.
wait_for_notice_gone() {
  local deadline=$(( SECONDS + NOTICE_TIMEOUT ))
  while (( SECONDS < deadline )); do
    notice_posted || return 0
    sleep 2
  done
  fail "$1: the earlier resume notice is still posted ${NOTICE_TIMEOUT}s after the update."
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

# force_stop <leg> [<log>] — Settings' Force stop: the package enters the
# stopped state, read back; a failure shows <log>, which names any start of
# Haven's that followed.
force_stop() {
  timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell am force-stop "${PKG}" >/dev/null 2>&1 \
    || fail "$1: am force-stop did not complete."
  package_stopped && return 0
  local msg="$1: the package is not in the stopped state after a force stop."
  [[ -n "${2:-}" ]] && fail_with_log "$2" "${msg}"
  fail "${msg}"
}

# job_ids <constrained> — Haven's WorkManager jobs of that kind (haven_job_ids_in).
job_ids() {
  timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell dumpsys jobscheduler 2>/dev/null | haven_job_ids_in "$1" || true
}

# job_id <constrained> — the one job of that kind, or nothing while
# ForceStopRunnable reschedules it. Two cannot be told apart: it prints them
# and returns 1, for the caller to fail outside its command substitution.
job_id() {
  local ids
  ids="$(job_ids "$1" | tr '\n' ' ')"
  echo "${ids% }"
  (( $(wc -w <<<"${ids}") <= 1 ))
}

# job_dump — one `dumpsys jobscheduler`; fails when the read failed or holds
# no job list, which is never "no job".
job_dump() {
  local dump
  dump="$(timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell dumpsys jobscheduler 2>/dev/null)" || return 1
  grep -qE '^[[:space:]]*Registered [0-9]+ jobs?:' <<<"${dump}" || return 1
  printf '%s\n' "${dump}"
}

# jobs_judged_in <watchdog 0|1> <catch-up 0|1> [held] — reads a job_dump on
# stdin and prints what is wrong with Haven's two jobs, nothing when each is
# registered, or not, as asked. With `held`, each registered one must also be
# neither queued nor running (job_run_state_in) and held to run later: a
# forced run's job reads a future earliest while it runs. Queued or running is
# judged first, so "not held to run later" names only a job due now and idle.
jobs_judged_in() {
  local dump w c kind id name
  dump="$(cat)"
  w="$(haven_job_ids_in 0 <<<"${dump}" | tr '\n' ' ')"; w="${w% }"
  c="$(haven_job_ids_in 1 <<<"${dump}" | tr '\n' ' ')"; c="${c% }"
  if [[ "${w}" == *' '* ]]; then echo "more than one unconstrained WorkManager job (${w}); the watchdog's is not identifiable."
  elif [[ "${c}" == *' '* ]]; then echo "more than one constrained WorkManager job (${c}); the catch-up's is not identifiable."
  elif (( $1 )) && [[ -z "${w}" ]]; then echo "the resume watchdog's job is not registered."
  elif (( ! $1 )) && [[ -n "${w}" ]]; then echo "the resume watchdog's job is registered (job ${w})."
  elif (( $2 )) && [[ -z "${c}" ]]; then echo "the catch-up's job is not registered."
  elif (( ! $2 )) && [[ -n "${c}" ]]; then echo "the catch-up's job is registered (job ${c})."
  elif [[ "${3:-}" == held ]]; then
    for kind in 0 1; do
      if (( kind )); then id="${c}" name="the catch-up's"; else id="${w}" name="the resume watchdog's"; fi
      [[ -n "${id}" ]] || continue
      case "$(job_run_state_in "${id}" <<<"${dump}")" in
        idle) ;;
        busy) echo "${name} job (job ${id}) is queued or running."; return 0 ;;
        *) echo "${name} job (job ${id}): whether it is queued or running could not be read (no Ready: line with both !pending= and !active=)."; return 0 ;;
      esac
      if ! [[ "$(job_earliest_secs_in "${id}" <<<"${dump}")" =~ ^[0-9]+$ ]]; then
        echo "${name} job (job ${id}) is not held to run later."
        return 0
      fi
    done
  fi
}

# expect_jobs <leg> <watchdog 0|1> <catch-up 0|1> [<log>] — each job
# registered, or not, judged from one dump; a read that failed or holds no job
# list is never read as "no job". A failure prints Haven's jobs from that dump
# and shows <log>, the leg's capture, when given.
expect_jobs() {
  local leg="$1" log="${4:-}" dump msg
  if ! dump="$(job_dump)"; then
    msg="${JOBS_UNREADABLE}"
  else
    msg="$(jobs_judged_in "$2" "$3" <<<"${dump}")"
    [[ -z "${msg}" ]] && return 0
    echo "--- Haven's WorkManager jobs ---" >&2
    haven_job_lines_in <<<"${dump}" >&2
  fi
  [[ -n "${log}" ]] && fail_with_log "${log}" "${leg}: ${msg}"
  fail "${leg}: ${msg}"
}

# wait_for_both_jobs <leg> [<log>] — the watchdog's job and the catch-up's
# both registered: a task start arms the first natively and the second from
# Dart, after the gate. A failure names the missing job, prints Haven's jobs
# and shows <log>, the start's capture, when given.
wait_for_both_jobs() {
  local deadline=$(( SECONDS + NOTICE_TIMEOUT )) dump w c missing
  while (( SECONDS < deadline )); do
    dump="$(timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell dumpsys jobscheduler 2>/dev/null || true)"
    w="$(haven_job_ids_in 0 <<<"${dump}")"
    c="$(haven_job_ids_in 1 <<<"${dump}")"
    [[ -n "${w}" && -n "${c}" ]] && return 0
    sleep 2
  done
  missing="the watchdog's and the catch-up's jobs were"
  [[ -n "${w}" ]] && missing="the catch-up's job was"
  [[ -n "${c}" ]] && missing="the watchdog's job was"
  echo "--- Haven's WorkManager jobs at the deadline ---" >&2
  haven_job_lines_in <<<"${dump}" >&2
  local msg="$1: ${missing} not registered within ${NOTICE_TIMEOUT}s of the start."
  [[ -n "${2:-}" ]] && fail_with_log "$2" "${msg}"
  fail "${msg}"
}

# wait_for_no_jobs <leg> — both jobs gone: the cancel a latched stop issues
# runs on WorkManager's serial executor, after the latch is written.
wait_for_no_jobs() {
  local deadline=$(( SECONDS + NOTICE_TIMEOUT ))
  while (( SECONDS < deadline )); do
    [[ -z "$(job_ids 0)$(job_ids 1)" ]] && return 0
    sleep 2
  done
  fail "$1: the watchdog's or the catch-up's job is still registered ${NOTICE_TIMEOUT}s after the stop latched."
}

# wait_for_start_runs_over <leg> — both jobs' immediate first runs since the
# last start have ended: JobScheduler holds each again past REOPENED_AT +
# REARM_MIN_SECS, so none is dispatched while a force stop is in flight
# (Android 14 sets the stopped state before it kills the process and cancels
# the package's jobs only when PACKAGE_RESTARTED arrives; a job bound between
# the two launches SystemJobService, which clears it), nor, for Task Manager's
# Stop, caught between its run and WorkManager's re-registration of it.
# Uptime-counted, like wait_for_watchdog_rearmed.
wait_for_start_runs_over() {
  local deadline=$(( SECONDS + WATCHDOG_TIMEOUT )) dump kind id secs now held
  # With no reopen read, the threshold would read as 0 and pass at once.
  [[ "${REOPENED_AT}" =~ ^[0-9]+$ ]] || fail "$1: no start instant to wait for the first runs from."
  while (( SECONDS < deadline )); do
    dump="$(timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell dumpsys jobscheduler 2>/dev/null || true)"
    now="$(guest_epoch)"
    held=0
    for kind in 0 1; do
      id="$(haven_job_ids_in "${kind}" <<<"${dump}" | tr '\n' ' ')"
      id="${id% }"
      [[ "${id}" =~ ^[0-9]+$ ]] || continue
      secs="$(job_earliest_secs_in "${id}" <<<"${dump}")"
      [[ "${secs}" =~ ^[0-9]+$ && "${now}" =~ ^[0-9]+$ ]] || continue
      (( now + secs > REOPENED_AT + REARM_MIN_SECS )) && held=$(( held + 1 ))
    done
    (( held == 2 )) && return 0
    sleep 2
  done
  echo "--- Haven's WorkManager jobs at the deadline ---" >&2
  haven_job_lines_in <<<"${dump}" >&2
  fail "$1: the watchdog's and the catch-up's first runs since the start did not both end within ${WATCHDOG_TIMEOUT}s."
}

# wait_for_watchdog_rearmed <leg> — the watchdog's immediate first run since
# the last start has ended: JobScheduler holds it again, not to run before the
# guest clock passes REOPENED_AT + REARM_MIN_SECS. JobScheduler counts its
# delay in uptime, so this reads true only while the guest clock has not moved
# since that start.
wait_for_watchdog_rearmed() {
  local deadline=$(( SECONDS + WATCHDOG_TIMEOUT )) id dump secs now
  while (( SECONDS < deadline )); do
    dump="$(timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell dumpsys jobscheduler 2>/dev/null || true)"
    id="$(haven_job_ids_in 0 <<<"${dump}" | tr '\n' ' ')"
    id="${id% }"
    if [[ "${id}" =~ ^[0-9]+$ ]]; then
      secs="$(job_earliest_secs_in "${id}" <<<"${dump}")"
      now="$(guest_epoch)"
      if [[ "${secs}" =~ ^[0-9]+$ && "${now}" =~ ^[0-9]+$ ]] \
         && (( now + secs > REOPENED_AT + REARM_MIN_SECS )); then
        return 0
      fi
    fi
    sleep 2
  done
  fail "$1: the watchdog's first run since the start did not end within ${WATCHDOG_TIMEOUT}s."
}

# wait_for_jobs_held <leg> [<log>] — K's verdict on both jobs, the first dump
# in which each is registered once, neither queued nor running, and held to
# run later. A run's end can leave its job out of the list until the work is
# scheduled again, under a new id or the same one (run 49546436401: the
# catch-up back under its id 3), so an id tells nothing; a forced run's job
# reads a future earliest while it runs, so its own `Ready:` line says whether
# it is queued or running. After K's clock move a run can start in-process with no
# change to the list, so a separate read after this could land in a gap. A job
# due now and idle is run: an owed run can sit undispatched past this window
# (run 49440033904: still unrun 86 s into K). Unlike
# wait_for_start_runs_over it reads no guest clock. At the deadline it fails
# with the last dump's verdict and Haven's jobs from it, and shows <log>.
wait_for_jobs_held() {
  local deadline=$(( SECONDS + NOTICE_TIMEOUT )) dump msg="${JOBS_UNREADABLE}"
  while (( SECONDS < deadline )); do
    if dump="$(job_dump)"; then
      msg="$(jobs_judged_in 1 1 held <<<"${dump}")"
      [[ -z "${msg}" ]] && return 0
      [[ "${msg}" =~ \(job\ ([0-9]+)\)\ is\ not\ held\ to\ run\ later\.$ ]] && run_job "${BASH_REMATCH[1]}"
    else
      msg="${JOBS_UNREADABLE}"
    fi
    sleep 2
  done
  if [[ -n "${dump}" ]]; then
    echo "--- Haven's WorkManager jobs at the deadline ---" >&2
    haven_job_lines_in <<<"${dump}" >&2
  fi
  msg="$1: after ${NOTICE_TIMEOUT}s, ${msg}"
  [[ -n "${2:-}" ]] && fail_with_log "$2" "${msg}"
  fail "${msg}"
}

# The namespace WorkManager 2.10 schedules into on API 34+, with the plain form
# for an image whose `cmd jobscheduler` has no `-n` (run_one_job in
# run-m7-background-catchup.sh). The caller's effect poll is the verdict.
run_job() {
  local id="$1" out
  out="$(timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell cmd jobscheduler run -f -n "${JOB_NAMESPACE}" "${PKG}" "${id}" 2>&1 || true)"
  if grep -qiE 'error|unknown option|invalid|no such|not found|could not find' <<<"${out}"; then
    timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell cmd jobscheduler run -f "${PKG}" "${id}" >/dev/null 2>&1 || true
  fi
}

# force_run_job <leg> <constrained> <check...> — force-runs that job, a round
# every FORCE_RUN_ROUND_SECS, until <check> holds: after a stop the first run
# lands in a fresh process whose ForceStopRunnable interrupts and reschedules
# it, and a later round runs it. Stops at the first round <check> holds, so a
# run never follows the one that had the effect. When it never holds, Haven's
# jobs from one last dump say whether the job was there to run.
force_run_job() {
  local leg="$1" kind="$2" round=0 id
  shift 2
  local deadline=$(( SECONDS + WATCHDOG_TIMEOUT ))
  while (( SECONDS < deadline )); do
    "$@" && return 0
    round=$(( round + 1 ))
    id="$(job_id "${kind}")" || fail "${leg}: more than one WorkManager job of the kind forced (${id}); the one to run is not identifiable."
    echo "[${leg}] force-run round ${round}: job ${id:-<rescheduling>}"
    if [[ -n "${id}" ]]; then
      run_job "${id}"
    fi
    sleep "${FORCE_RUN_ROUND_SECS}"
  done
  "$@" && return 0
  echo "--- Haven's WorkManager jobs at the deadline ---" >&2
  timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell dumpsys jobscheduler 2>/dev/null | haven_job_lines_in >&2 || true
  return 1
}

guest_epoch() {
  timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell date +%s 2>/dev/null | tr -d '\r' || true
}

# set_guest_time <epoch-secs> — AlarmManager's shell command, else toybox
# `date` (adbd is root for the legs that move it); the read-back is the verdict.
set_guest_time() {
  local secs="$1"
  timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell cmd alarm set-time "$(( secs * 1000 ))" >/dev/null 2>&1 || true
  near "$(guest_epoch)" "${secs}" && return 0
  timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell date -u "$(toybox_set_arg "${secs}")" >/dev/null 2>&1 || true
  near "$(guest_epoch)" "${secs}"
}

# advance_clock <leg> <which> <epoch-secs> — a periodic run made due: auto
# time off (once), the guest clock set to <epoch-secs>, never back.
advance_clock() {
  local leg="$1" which="$2" to="$3" at
  if (( ! CLOCK_SKEWED )); then
    SAVED_AUTO_TIME="$(timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell settings get global auto_time 2>/dev/null | tr -d '\r' || true)"
    CLOCK_SKEWED=1
    timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell settings put global auto_time 0 >/dev/null 2>&1 \
      || fail "${leg}: could not turn automatic time off."
  fi
  at="$(guest_epoch)"
  [[ "${at}" =~ ^[0-9]+$ && "${to}" =~ ^[0-9]+$ ]] || fail "${leg}: the guest clock is unreadable."
  (( to > at )) || fail "${leg}: ${which} is already due at the guest's clock; nothing would tell it from an earlier run."
  set_guest_time "${to}" || fail "${leg}: could not move the guest clock ahead to make ${which} due."
  echo "[${leg}] guest clock moved $(( to - at ))s ahead for ${which}."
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

net_summary() {
  guest_net_summary "$(timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell dumpsys connectivity 2>/dev/null || true)"
}

# network_off <leg> — Wi-Fi and mobile data off, until the guest has no
# network that could carry a connection: a job that needs one cannot run.
# Both settings outlive a reboot, so network_restore runs after the leg and in
# every exit path.
network_off() {
  NET_OFF=1
  timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell svc wifi disable >/dev/null 2>&1 || true
  timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell svc data disable >/dev/null 2>&1 || true
  local deadline=$(( SECONDS + NET_TIMEOUT ))
  while (( SECONDS < deadline )); do
    guest_net_is_down "$(net_summary)" && return 0
    sleep 2
  done
  fail "$1: the guest still has a network ${NET_TIMEOUT}s after Wi-Fi and mobile data were turned off."
}

# network_restore — both back on, until a connected default network carries
# the internet again; a no-op when nothing turned them off.
network_restore() {
  (( NET_OFF )) || return 0
  timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell svc wifi enable >/dev/null 2>&1 || true
  timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell svc data enable >/dev/null 2>&1 || true
  local deadline=$(( SECONDS + NET_TIMEOUT ))
  while (( SECONDS < deadline )); do
    if net_has_default_in "$(net_summary)"; then
      NET_OFF=0
      return 0
    fi
    sleep 2
  done
  return 1
}

# relay_syn_arm / relay_syns / relay_syn_disarm — the host-side count of
# connections opened to the relay's port (RELAY_PORT above): a rule with no
# target only counts, and leaves the chain's verdict as it was.
relay_syn_arm() {
  sudo iptables -I OUTPUT -p tcp --dport "${RELAY_PORT}" --syn -m comment --comment "${RELAY_SYN_COMMENT}" \
    || fail "$1: could not add the relay connection counter."
  SYN_RULE=1
}

relay_syns() {
  sudo iptables -L OUTPUT -v -x -n 2>/dev/null | syn_count_in || true
}

relay_syn_disarm() {
  (( SYN_RULE )) || return 0
  sudo iptables -D OUTPUT -p tcp --dport "${RELAY_PORT}" --syn -m comment --comment "${RELAY_SYN_COMMENT}" || return 1
  SYN_RULE=0
}

haven_activity_records() {
  timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell dumpsys activity activities 2>/dev/null | activity_records_in
}

# reopen <leg> <log> — the user opens Haven: its activity launched as the
# launcher launches it, where the setup target, already run once, starts
# sharing as the app does (a task start the user made, which ends every stop
# latch); then the home screen. REOPENED_AT is the guest's clock just after
# that start.
reopen() {
  local leg="$1" log="$2"
  service_foreground && fail "${leg}: sharing already runs before Haven is opened."
  # The markers below are the verdict; `-W` only paces the launch.
  timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell am start -W -n "${PKG}/.MainActivity" >/dev/null 2>&1 || true
  wait_for_markers "${log}" "${MARK_USER_START}" "${MARK_REOPENED}" \
    || fail_with_log "${log}" "${leg}: opening Haven did not start sharing within ${REOPEN_TIMEOUT}s."
  REOPENED_AT="$(guest_epoch)"
  [[ "${REOPENED_AT}" =~ ^[0-9]+$ ]] || fail "${leg}: the guest clock is unreadable."
  service_foreground || fail "${leg}: the service the user started is not a foreground service."
  local prefs
  prefs="$(resume_prefs)"
  pref_set_in user_stopped <<<"${prefs}" && fail "${leg}: the user-stop latch survived the user's start."
  pref_set_in stop_unproven <<<"${prefs}" && fail "${leg}: the unproven-end latch survived the user's start."
  timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell input keyevent KEYCODE_HOME >/dev/null 2>&1 || true
  echo "[${leg}] reopened: the user's start, both latches clear."
}

# expect_honoured <leg> <log> <records> — a stop honoured. The latch read set
# is the positive marker that a run read the stop; it is written BEFORE that
# run decides, so the decision's absences are read over expect_settled's
# window, not once. <records> are Haven's activity records before the stop; a
# new one is UI a background run launched.
expect_honoured() {
  local leg="$1" log="$2" before="$3" now
  expect_settled "${leg}" "${log}"
  now="$(haven_activity_records)"
  if [[ -n "$(comm -13 <(printf '%s\n' "${before}" | sort -u) <(printf '%s\n' "${now}" | sort -u) | grep -v '^$' || true)" ]]; then
    fail "${leg}: a new Haven activity is on record; a background run launched UI."
  fi
  assert_no_crash "${leg}"
  echo "[${leg}] PASS: the stop latched; no service, no notice, no UI."
}

# expect_no_catchup_wake <leg> <log> — no Dart of a catch-up wake ran.
expect_no_catchup_wake() {
  if grep -aqF -- "${MARK_CATCHUP}" "$2"; then
    fail_with_log "$2" "$1: a catch-up wake ran its Dart after the user's stop."
  fi
}

# restart_guest <graceful|abrupt> — the guest powered off, and the same AVD
# booted again with the workflow's own options. `graceful` goes through
# ShutdownThread (`svc power shutdown`), which sends ACTION_SHUTDOWN as the
# power menu, a low battery and an OTA do; `abrupt` is `reboot -p`, which goes
# straight to init and sends nothing, as a crash or a battery cut-out.
restart_guest() {
  local emulator="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-}}/emulator/emulator" avd
  local port="${DEVICE#emulator-}"
  [[ -x "${emulator}" ]] || fail "no emulator launcher under the SDK root to boot the guest again."
  [[ -n "${RESUME_EMULATOR_OPTIONS:-}" ]] || fail "RESUME_EMULATOR_OPTIONS is unset."
  avd="$(timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" emu avd name 2>/dev/null | head -n 1 | tr -d '\r' || true)"
  [[ -n "${avd}" && "${avd}" != KO* ]] || fail "the emulator did not name its AVD."
  case "$1" in
    graceful) timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell svc power shutdown >/dev/null 2>&1 || true ;;
    abrupt) timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell reboot -p >/dev/null 2>&1 || true ;;
    *) fail "restart_guest: unknown mode '$1'." ;;
  esac
  local deadline=$(( SECONDS + SHUTDOWN_TIMEOUT ))
  # The emulator process itself, as the M7 lane reads it: a helper that merely
  # carries `-avd` in its argv would hold the wait for its whole budget.
  while (( SECONDS < deadline )); do
    pgrep -f 'qemu-system' >/dev/null 2>&1 || break
    sleep 2
  done
  pgrep -f 'qemu-system' >/dev/null 2>&1 \
    && fail "the emulator was still running ${SHUTDOWN_TIMEOUT}s after the guest was powered off ($1)."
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

# reboot_leg <leg> <graceful|abrupt>
reboot_leg() {
  local leg="$1"
  echo "[${leg}] restarting the guest ($2): powered off, then the same AVD booted again..."
  restart_guest "$2"
  wait_for_boot || fail "${leg}: the guest did not boot within ${BOOT_TIMEOUT}s of its restart."
  adb -s "${DEVICE}" shell wm dismiss-keyguard >/dev/null 2>&1 || true
}

# --- Self-test --------------------------------------------------------------

# _rl_stub_adb <dir> — an `adb` on PATH that plays the guest from files in
# <dir>: Wi-Fi and data state (wifi, data), the resume prefs (prefs), the
# notification, service and activity dumps (notification, services,
# activities), the job dump and its read's exit status (jobs, jobs.N for the
# Nth read, after-run for the read after a job run, jobs-rc), and records
# every call (calls).
_rl_stub_adb() {
  cat > "$1/adb" <<'STUB'
#!/usr/bin/env bash
d="$(dirname "$0")"
printf '%s\n' "$*" >> "${d}/calls"
args="$*"
case "${args}" in
  *'shell svc wifi disable'*) echo off > "${d}/wifi" ;;
  *'shell svc wifi enable'*) [[ -f "${d}/stuck" ]] || echo on > "${d}/wifi" ;;
  *'shell svc data disable'*) [[ -f "${d}/stuck" ]] || echo off > "${d}/data" ;;
  *'shell svc data enable'*) [[ -f "${d}/stuck" ]] || echo on > "${d}/data" ;;
  *'shell dumpsys connectivity'*)
    printf 'Active default network: %s\n\nCurrent Networks:\n' "$( [[ "$(cat "${d}/data")" == on ]] && echo 100 || echo none )"
    if [[ "$(cat "${d}/data")" == on ]]; then
      printf '  NetworkAgentInfo{network{100}  handle{1}  ni{MOBILE[LTE] CONNECTED extra: x} lp{{InterfaceName: eth0}}  nc{[ Transports: CELLULAR Capabilities: INTERNET&NOT_RESTRICTED&VALIDATED ]}}\n'
    fi
    if [[ "$(cat "${d}/wifi")" == on ]]; then
      printf '  NetworkAgentInfo{network{101}  handle{2}  ni{WIFI CONNECTED extra: } lp{{InterfaceName: wlan0}}  nc{[ Transports: WIFI Capabilities: INTERNET&NOT_RESTRICTED ]}}\n'
    fi ;;
  *"shell run-as "*" cat shared_prefs/haven_resume_state.xml"*) cat "${d}/prefs" ;;
  *'shell dumpsys notification'*) cat "${d}/notification" 2>/dev/null ;;
  *'shell dumpsys activity services'*) cat "${d}/services" 2>/dev/null ;;
  *'shell dumpsys activity activities'*) cat "${d}/activities" 2>/dev/null ;;
  *'dumpsys location'*) cat "${d}/location" 2>/dev/null ;;
  *'shell dumpsys jobscheduler'*)
    # jobs.N, when present, is the Nth read's dump; the last one serves after it.
    if [[ -f "${d}/jobs.1" ]]; then
      n=$(( $(cat "${d}/jobs.n" 2>/dev/null || echo 0) + 1 )); echo "${n}" > "${d}/jobs.n"
      while (( n > 1 )) && [[ ! -f "${d}/jobs.${n}" ]]; do n=$(( n - 1 )); done
      cat "${d}/jobs.${n}"
    else
      cat "${d}/jobs" 2>/dev/null
    fi
    [[ -f "${d}/jobs-rc" ]] && exit "$(cat "${d}/jobs-rc")" ;;
  *'shell date +%s'*) cat "${d}/epoch" 2>/dev/null ;;
  # A run makes after-run the next dump, as a job comes back only after its run.
  *'cmd jobscheduler run'*) [[ -f "${d}/after-run" ]] && mv "${d}/after-run" "${d}/jobs.$(( $(cat "${d}/jobs.n" 2>/dev/null || echo 0) + 1 ))" ;;
  *) ;;
esac
exit 0
STUB
  chmod +x "$1/adb"
}

# resume_lane_lib_self_test — the parsers against fixtures, the network
# toggle and the prefs readers against a stubbed guest, and this library's own
# wiring. Prints each failure; returns 1 on any.
resume_lane_lib_self_test() {
  local tmp fail=0 got line want lib_code
  tmp="$(mktemp -d)"

  while IFS='|' read -r want line; do
    printf '%s\n' "I/flutter: ${line}" > "${tmp}/publish.log"
    got=0
    published_in "${tmp}/publish.log" && got=1
    [[ "${got}" == "${want}" ]] || { echo "SELF-TEST FAIL (publish marker): '${line}' read as published=${got}, want ${want}" >&2; fail=1; }
  done <<'FIXTURES'
0|[BackgroundTask] Published to 0/1 due circle(s)
0|[BackgroundTask] Published to 0/2-4 due circle(s)
0|[BackgroundTask] Published to
1|[BackgroundTask] Published to 1/1 due circle(s)
1|[BackgroundTask] Published to 2-4/5+ due circle(s)
1|[BackgroundTask] Published to 5+/5+ due circle(s)
FIXTURES

  got="$(printf '%s\r\n' '  fused provider:' '    last location=Location[fused 1.5,2.5 hAcc=5.0]' \
    '    enabled=true' '    provider accuracy (m): 5.000001' '  Antenna Infos: []' | location_state_lines)"
  if [[ "${got}" != $'  fused provider:\n    enabled=true' ]]; then
    echo "SELF-TEST FAIL (location state): a provider's lines must be kept without their line ends, and a line that carries a position or is about nothing kept must be dropped" >&2
    fail=1
  fi

  # Haven's jobs told apart: the watchdog unconstrained, the catch-up with
  # either constraint, in either id form; another app's and a non-job line
  # are never either.
  local dump
  dump_job() { # <unique-id> <component> <required constraints> [<run time>]
    printf '  JOB %s: 6412553 %s\n    JobInfo:\n      Requires: charging=false batteryNotLow=false\n    Required constraints: %s [0x90000000]\n    Run time: earliest=%s, latest=none, original latest=none\n' "$1" "$2" "$3" "${4:-none}"
  }
  dump="Registered 4 jobs:
$(dump_job '#u0a190/7' "${SYSTEMJOB_COMPONENT}" 'TIMING_DELAY CONNECTIVITY BATTERY_NOT_LOW')
$(dump_job '#u0a190/8' "${SYSTEMJOB_COMPONENT}" 'TIMING_DELAY' '+14m58s951ms')
$(dump_job '#u0a172/9' 'com.other.app/androidx.work.impl.background.systemjob.SystemJobService' 'TIMING_DELAY')
$(dump_job '#u0a190/10' "${SYSTEMJOB_COMPONENT}" 'TIMING_DELAY BATTERY_NOT_LOW' '+1h2m3s4ms')
Job history:
     -1m2s   START: #u0a190/7 ${SYSTEMJOB_COMPONENT}"
  got="$(haven_job_ids_in 0 <<<"${dump}" | tr '\n' ' ')"
  [[ "${got}" == "8 " ]] || { echo "SELF-TEST FAIL (watchdog job): read '${got}' from the '#' form, want '8 '" >&2; fail=1; }
  got="$(haven_job_ids_in 1 <<<"${dump}" | tr '\n' ' ')"
  [[ "${got}" == "7 10 " ]] || { echo "SELF-TEST FAIL (catch-up job): read '${got}' from the '#' form, want '7 10 '" >&2; fail=1; }
  got="$(job_earliest_secs_in 8 <<<"${dump}")"
  [[ "${got}" == 898 ]] || { echo "SELF-TEST FAIL (earliest run): job 8 read '${got}', want 898" >&2; fail=1; }
  got="$(job_earliest_secs_in 10 <<<"${dump}")"
  [[ "${got}" == 3723 ]] || { echo "SELF-TEST FAIL (earliest run): job 10 read '${got}', want 3723" >&2; fail=1; }
  for line in 7 9 11; do
    got="$(job_earliest_secs_in "${line}" <<<"${dump}")"
    [[ -z "${got}" ]] || { echo "SELF-TEST FAIL (earliest run): job ${line} (due now, another app's, absent) read '${got}'" >&2; fail=1; }
  done
  dump="$(dump_job "${JOB_NAMESPACE}:u0a190/11" "${SYSTEMJOB_COMPONENT}" 'TIMING_DELAY')
$(dump_job "${JOB_NAMESPACE}:u0a190/12" "${SYSTEMJOB_COMPONENT}" 'TIMING_DELAY CONNECTIVITY')"
  got="$(haven_job_ids_in 0 <<<"${dump}" | tr '\n' ' ')$(haven_job_ids_in 1 <<<"${dump}" | tr '\n' ' ')"
  [[ "${got}" == "11 12 " ]] || { echo "SELF-TEST FAIL (jobs): read '${got}' from the namespace form, want '11 12 '" >&2; fail=1; }
  got="$(haven_job_ids_in 0 <<<"Registered 0 jobs:")$(haven_job_ids_in 1 <<<"Registered 0 jobs:")"
  [[ -z "${got}" ]] || { echo "SELF-TEST FAIL (jobs): read '${got}' with no job registered" >&2; fail=1; }
  dump="Registered 2 jobs:
$(dump_job '#u0a190/7' "${SYSTEMJOB_COMPONENT}" 'TIMING_DELAY CONNECTIVITY')
$(dump_job '#u0a172/9' 'com.other.app/androidx.work.impl.background.systemjob.SystemJobService' 'TIMING_DELAY')
Job history:"
  got="$(haven_job_lines_in <<<"${dump}")"
  if [[ "${got}" != $'job 7\n  Required constraints: TIMING_DELAY CONNECTIVITY [0x90000000]\n  Run time: earliest=none, latest=none, original latest=none' ]]; then
    echo "SELF-TEST FAIL (job lines): read '${got}', want job 7's id, constraints and run time and nothing of another app's" >&2
    fail=1
  fi

  # The latches as SharedPreferences writes them, in either tag form; false,
  # absent, another key, the wrong type or an unreadable file is no latch.
  local key xml
  for key in user_stopped stop_unproven; do
    for xml in \
      $'<map>\n    <int name="notice_causes" value="4" />\n    <boolean name="'"${key}"'" value="true" />\n</map>' \
      '<map><boolean name="'"${key}"'" value="true"/></map>'; do
      pref_set_in "${key}" <<<"${xml}" || { echo "SELF-TEST FAIL (${key}): a set latch read as clear: ${xml}" >&2; fail=1; }
    done
    for xml in \
      $'<map>\n    <boolean name="'"${key}"'" value="false" />\n</map>' \
      $'<map>\n    <boolean name="alive_at_shutdown" value="true" />\n    <int name="sharing_pid" value="4321" />\n</map>' \
      '<map><string name="'"${key}"'">true</string></map>' \
      'run-as: package not debuggable: com.oblivioustech.haven' ''; do
      pref_set_in "${key}" <<<"${xml}" && { echo "SELF-TEST FAIL (${key}): '${xml}' read as set" >&2; fail=1; }
    done
  done
  pref_set_in stop_unproven <<<'<boolean name="user_stopped" value="true" />' \
    && { echo "SELF-TEST FAIL (stop_unproven): the user-stop latch read as the unproven one" >&2; fail=1; }
  # notice_causes: each bit on its own and among others; an int of another
  # name, a boolean of this one, and nothing are no cause.
  while IFS='|' read -r want key xml; do
    got=0
    notice_cause_latched_in "${key}" <<<"${xml}" && got=1
    [[ "${got}" == "${want}" ]] || { echo "SELF-TEST FAIL (notice_causes): bit ${key} of '${xml}' read ${got}, want ${want}" >&2; fail=1; }
  done <<'FIXTURES'
1|4|<map><int name="notice_causes" value="4" /></map>
1|16|<map><int name="notice_causes" value="16"/></map>
1|4|<map><int name="notice_causes" value="21" /></map>
1|16|<map><int name="notice_causes" value="31" /></map>
0|4|<map><int name="notice_causes" value="16" /></map>
0|16|<map><int name="notice_causes" value="15" /></map>
0|4|<map><int name="notice_causes" value="0" /></map>
0|4|<map><int name="sharing_pid" value="4" /></map>
0|4|<map><boolean name="notice_causes" value="true" /></map>
0|4|<map><boolean name="notice_posted" value="true" /></map>
0|4|run-as: package not debuggable
0|4|
FIXTURES

  # Which kill ended the process first, from its own kill line only: the
  # force-stop lines name no process, another app's kill is not Haven's, and
  # nothing is a token of its own.
  local am='12-25 03:00:05.271   519   570 I ActivityManager:'
  while IFS='|' read -r want line; do
    got="$(printf '%s\r\n' "${line//@/${am}}" | update_kill_first_in)"
    [[ "${got}" == "${want}" ]] || { echo "SELF-TEST FAIL (update kill): '${line}' read '${got}', want ${want}" >&2; fail=1; }
  done <<FIXTURES
replace-broadcast|@ Killing 4757:${PKG}/u0a192 (adj 0): stop ${PKG} due to pkg removed
installer|@ Killing 4645:${PKG}/u0a192 (adj 0): stop ${PKG} due to installPackageLI
none|@ Force stopping ${PKG} appid=10192 user=0: pkg removed
none|@ Force stopping ${PKG} appid=10192 user=-1: installPackageLI
none|@ Killing 4001:com.other.app/u0a201 (adj 0): stop com.other.app due to pkg removed
none|@ Killing 4757:${PKG}/u0a192 (adj 0): stop ${PKG} due to user request after error
none|
FIXTURES
  got="$(printf '%s\n' "${am} Force stopping ${PKG} appid=10192 user=0: pkg removed" \
    "${am} Killing 4645:${PKG}/u0a192 (adj 0): stop ${PKG} due to installPackageLI" \
    "${am} Killing 4757:${PKG}/u0a192 (adj 0): stop ${PKG} due to pkg removed" | update_kill_first_in)"
  [[ "${got}" == installer ]] || { echo "SELF-TEST FAIL (update kill): the first kill must decide, read '${got}'" >&2; fail=1; }
  # The state line: fixed tokens only, whatever else the file holds; a read
  # that found no map says so rather than reading as no latch.
  while IFS='|' read -r want xml; do
    got="$(rl_state_line_in installer <<<"${xml}")"
    [[ "${got}" == "RESUME-LANE-STATE: ${want} update_kill=installer" ]] \
      || { echo "SELF-TEST FAIL (state line): '${xml}' read '${got}', want '${want}'" >&2; fail=1; }
  done <<'FIXTURES'
user_stopped=1 stop_unproven=0 notice_causes=unset|<map><boolean name="user_stopped" value="true" /><int name="sharing_pid" value="4757" /><long name="sharing_started_at" value="1798164005271" /><string name="known_exits">4757:1798164005271</string></map>
user_stopped=0 stop_unproven=1 notice_causes=16|<map><boolean name="stop_unproven" value="true" /><int name="notice_causes" value="16" /></map>
user_stopped=0 stop_unproven=0 notice_causes=4|<map><boolean name="user_stopped" value="false" /><int name="notice_causes" value="4"/></map>
user_stopped=0 stop_unproven=0 notice_causes=unset|<map />
prefs=unread|run-as: package not debuggable: com.oblivioustech.haven
prefs=unread|
FIXTURES
  got="$(rl_state_line_in none <<<$'<map>\n    <int name="notice_causes" value="20" />\n    <boolean name="stop_unproven" value="true" />\n</map>')"
  [[ "${got}" == 'RESUME-LANE-STATE: user_stopped=0 stop_unproven=1 notice_causes=20 update_kill=none' ]] \
    || { echo "SELF-TEST FAIL (state line): SharedPreferences' own layout read '${got}'" >&2; fail=1; }

  # The stopped state of user 0 only, as a whole flag.
  package_stopped_in <<<$'Packages:\n  Package [com.oblivioustech.haven] (1a2b):\n    User 0: ceDataInode=1 installed=true hidden=false suspended=false distractionFlags=0 stopped=true notLaunched=false enabled=0' \
    || { echo "SELF-TEST FAIL (stopped state): a stopped package read as running" >&2; fail=1; }
  for xml in '    User 0: ceDataInode=1 installed=true stopped=false notLaunched=false' \
    '    User 10: ceDataInode=1 installed=true stopped=true notLaunched=false' \
    '    User 0: ceDataInode=1 installed=true stopped=trueish' ''; do
    package_stopped_in <<<"${xml}" && { echo "SELF-TEST FAIL (stopped state): '${xml}' read as stopped" >&2; fail=1; }
  done

  # Haven's activity records, once each; another app's never.
  got="$(activity_records_in <<<"  * ActivityRecord{a1b2c3 u0 ${PKG}/.MainActivity t12}
      mResumedActivity: ActivityRecord{a1b2c3 u0 ${PKG}/.MainActivity t12}
  * ActivityRecord{d4e5f6 u0 com.android.launcher3/.Launcher t1}" | tr '\n' ' ')"
  [[ "${got}" == 'ActivityRecord{a1b2c3 ' ]] || { echo "SELF-TEST FAIL (activities): read '${got}'" >&2; fail=1; }

  # The relay counter's packets, from its own rule only.
  got="$(syn_count_in <<<"Chain OUTPUT (policy ACCEPT 0 packets, 0 bytes)
    pkts      bytes target     prot opt in     out     source               destination
       9      540 ACCEPT     tcp  --  *      *       0.0.0.0/0            0.0.0.0/0            tcp dpt:${RELAY_PORT}
      12      720            tcp  --  *      *       0.0.0.0/0            0.0.0.0/0            tcp dpt:${RELAY_PORT} flags:0x17/0x02 /* ${RELAY_SYN_COMMENT} */")"
  [[ "${got}" == 12 ]] || { echo "SELF-TEST FAIL (relay counter): read '${got}', want 12" >&2; fail=1; }
  got="$(syn_count_in <<<'Chain OUTPUT (policy ACCEPT 0 packets, 0 bytes)')"
  [[ -z "${got}" ]] || { echo "SELF-TEST FAIL (relay counter): read '${got}' with no counting rule" >&2; fail=1; }

  got="$(toybox_set_arg 1796947200)"
  [[ "${got}" == '121100002026.00' ]] || { echo "SELF-TEST FAIL (clock): toybox SET for 2026-12-11T00:00:00Z read '${got}', want 121100002026.00" >&2; fail=1; }
  if ! near 1000 1060 || near 1000 1061 || near 1061 1000 || near '' 1000 || near x 1000; then
    echo "SELF-TEST FAIL (clock): near must hold within ${CLOCK_TOLERANCE_SECS}s only, for whole numbers only" >&2
    fail=1
  fi

  # The network toggle against a stubbed guest: off holds once no network
  # could carry a connection, restore once a connected default network is
  # back, each read back; a guest whose network does not go fails off, and
  # restore is a no-op when nothing turned it off.
  local stub="${tmp}/stub" rc
  mkdir -p "${stub}"
  _rl_stub_adb "${stub}"
  echo on > "${stub}/wifi"; echo on > "${stub}/data"
  rc=0
  ( PATH="${stub}:${PATH}"; NET_OFF=0; network_restore; [[ ! -s "${stub}/calls" ]] ) || rc=$?
  (( rc == 0 )) || { echo "SELF-TEST FAIL (network): restore with nothing turned off called the guest" >&2; fail=1; }
  rc=0
  ( PATH="${stub}:${PATH}"; network_off T >/dev/null 2>&1
    [[ "$(cat "${stub}/wifi")$(cat "${stub}/data")" == offoff ]] || exit 3
    network_restore || exit 4
    [[ "$(cat "${stub}/wifi")$(cat "${stub}/data")" == onon && "${NET_OFF}" == 0 ]] || exit 5 ) || rc=$?
  (( rc == 0 )) || { echo "SELF-TEST FAIL (network): off then restore against the stubbed guest ended rc ${rc}" >&2; fail=1; }
  grep -qx -- "-s ${DEVICE} shell svc wifi disable" "${stub}/calls" && grep -qx -- "-s ${DEVICE} shell svc data disable" "${stub}/calls" \
    || { echo "SELF-TEST FAIL (network): off did not turn both Wi-Fi and mobile data off" >&2; fail=1; }
  echo on > "${stub}/wifi"; echo on > "${stub}/data"; : > "${stub}/stuck"
  rc=0
  RESUME_NET_TIMEOUT=2 PATH="${stub}:${PATH}" \
    bash -c 'set -euo pipefail; source "$1"; network_off T' _ "${BASH_SOURCE[0]}" >/dev/null 2>&1 || rc=$?
  (( rc != 0 )) || { echo "SELF-TEST FAIL (network): a guest whose data network stays up passed network_off" >&2; fail=1; }
  rm -f "${stub}/stuck"
  rc=0
  ( PATH="${stub}:${PATH}"; NET_OFF=1; echo off > "${stub}/wifi"; echo off > "${stub}/data"; : > "${stub}/stuck"
    RESUME_NET_TIMEOUT=2 bash -c 'set -euo pipefail; source "$1"; NET_OFF=1; network_restore' _ "${BASH_SOURCE[0]}" ) >/dev/null 2>&1 || rc=$?
  (( rc != 0 )) || { echo "SELF-TEST FAIL (network): a network that does not come back passed network_restore" >&2; fail=1; }
  rm -f "${stub}/stuck"

  # The EXIT trap's state line reads the guest's prefs and the leg's capture
  # start_logcat last started, and prints its tokens alone.
  printf '%s\n' '<map><boolean name="user_stopped" value="true" /><string name="known_exits">4757:1798164005271</string></map>' > "${stub}/prefs"
  printf '%s\n' "${am} Killing 4757:${PKG}/u0a192 (adj 0): stop ${PKG} due to pkg removed" > "${tmp}/logcat.leg.log"
  got="$(PATH="${stub}:${PATH}" bash -c 'set -euo pipefail; source "$1"; start_logcat "$2"; stop_logcat; wait
      printf "%s\n" "$3" > "$2"; rl_state_line' _ "${BASH_SOURCE[0]}" "${tmp}/logcat.leg.log" "$(cat "${tmp}/logcat.leg.log")" 2>&1)"
  [[ "${got}" == 'RESUME-LANE-STATE: user_stopped=1 stop_unproven=0 notice_causes=unset update_kill=replace-broadcast' ]] \
    || { echo "SELF-TEST FAIL (state line): the trap's read of the stubbed guest printed '${got}'" >&2; fail=1; }
  got="$(PATH="${stub}:${PATH}" bash -c 'set -euo pipefail; source "$1"; rl_state_line' _ "${BASH_SOURCE[0]}" 2>&1)"
  [[ "${got}" == 'RESUME-LANE-STATE: user_stopped=1 stop_unproven=0 notice_causes=unset update_kill=none' ]] \
    || { echo "SELF-TEST FAIL (state line): with no leg captured it printed '${got}'" >&2; fail=1; }

  # A force stop waits for both of the start's first runs to end: a job due
  # now, or one held to run before REOPENED_AT + REARM_MIN_SECS, keeps it
  # waiting; both held past it end the wait.
  echo 1000 > "${stub}/epoch"
  local held="$(( REARM_MIN_SECS / 60 + 4 ))m0s0ms" early="$(( REARM_MIN_SECS / 60 - 1 ))m0s0ms" jobs
  for jobs in "none ${held}" "${held} none" "${early} ${held}" "${held} ${early}"; do
    { dump_job '#u0a190/7' "${SYSTEMJOB_COMPONENT}" 'TIMING_DELAY' "+${jobs% *}"
      dump_job '#u0a190/8' "${SYSTEMJOB_COMPONENT}" 'TIMING_DELAY CONNECTIVITY' "+${jobs#* }"; } \
      | sed 's/earliest=+none/earliest=none/' > "${stub}/jobs"
    rc=0
    RESUME_WATCHDOG_TIMEOUT=2 PATH="${stub}:${PATH}" \
      bash -c 'set -euo pipefail; source "$1"; REOPENED_AT=1000; wait_for_start_runs_over T' _ "${BASH_SOURCE[0]}" >/dev/null 2>&1 || rc=$?
    (( rc != 0 )) || { echo "SELF-TEST FAIL (start runs): watchdog/catch-up held '${jobs}' ended the wait" >&2; fail=1; }
  done
  { dump_job '#u0a190/7' "${SYSTEMJOB_COMPONENT}" 'TIMING_DELAY' "+${held}"
    dump_job '#u0a190/8' "${SYSTEMJOB_COMPONENT}" 'TIMING_DELAY CONNECTIVITY' "+${held}"; } > "${stub}/jobs"
  rc=0
  RESUME_WATCHDOG_TIMEOUT=2 PATH="${stub}:${PATH}" \
    bash -c 'set -euo pipefail; source "$1"; REOPENED_AT=1000; wait_for_start_runs_over T' _ "${BASH_SOURCE[0]}" >/dev/null 2>&1 || rc=$?
  (( rc == 0 )) || { echo "SELF-TEST FAIL (start runs): both jobs held past the threshold did not end the wait (rc ${rc})" >&2; fail=1; }
  # With no reopen read, the wait cannot pass.
  rc=0
  RESUME_WATCHDOG_TIMEOUT=2 PATH="${stub}:${PATH}" \
    bash -c 'set -euo pipefail; source "$1"; REOPENED_AT=; wait_for_start_runs_over T' _ "${BASH_SOURCE[0]}" >/dev/null 2>&1 || rc=$?
  (( rc != 0 )) || { echo "SELF-TEST FAIL (start runs): with no reopen read, both jobs held ${held} ended the wait" >&2; fail=1; }

  # A forced job whose effect never shows fails with Haven's jobs from a last
  # dump, which says whether the job was there to run.
  local frj_out
  { echo 'Registered 1 jobs:'; dump_job '#u0a190/8' "${SYSTEMJOB_COMPONENT}" 'TIMING_DELAY CONNECTIVITY' "+${held}"; } > "${stub}/jobs"
  rc=0
  frj_out="$(RESUME_WATCHDOG_TIMEOUT=1 PATH="${stub}:${PATH}" \
    bash -c 'set -euo pipefail; source "$1"; force_run_job T 1 false' _ "${BASH_SOURCE[0]}" 2>&1 >/dev/null)" || rc=$?
  (( rc != 0 )) && grep -qF -- "--- Haven's WorkManager jobs at the deadline ---" <<<"${frj_out}" && grep -qxF 'job 8' <<<"${frj_out}" \
    || { echo "SELF-TEST FAIL (force run): an effect that never showed did not fail with the job list (rc ${rc}): ${frj_out}" >&2; fail=1; }

  # K's verdict on both jobs, polled: it passes on the first dump that shows
  # each registered once, neither queued nor running by its own Ready: line,
  # and held to run later, whatever its id, and it fails at its deadline on
  # what the last dump shows, unreadable never read as absent. It runs a job
  # due now and idle, and only that one.
  _rl_held() { # <dump> — wait_for_jobs_held on the stub; prints rc, the dump reads, the ids run (? for a run in another form), then its output
    printf '%s\n' "$1" > "${stub}/jobs"
    : > "${stub}/calls"
    local rc=0 out runs line id prefix="-s ${DEVICE} shell cmd jobscheduler run -f -n ${JOB_NAMESPACE} ${PKG} "
    out="$(RESUME_NOTICE_TIMEOUT="${RL_HELD_SECS:-2}" PATH="${stub}:${PATH}" bash -c 'set -euo pipefail; source "$1"
        trap '\''echo "failed_log=${RL_FAIL_LOG}" >&2'\'' EXIT
        wait_for_jobs_held T "$2"' _ "${BASH_SOURCE[0]}" "${tmp}/held.log" 2>&1)" || rc=$?
    grep 'cmd jobscheduler run' "${stub}/calls" > "${stub}/runs" || true
    runs=""
    while IFS= read -r line; do
      id="${line#"${prefix}"}"
      [[ "${id}" != "${line}" && "${id}" =~ ^[0-9]+$ ]] || id='?'
      [[ " ${runs} " == *" ${id} "* ]] || runs="${runs:+${runs} }${id}"
    done < "${stub}/runs"
    printf 'rc=%s reads=%s runs=%s\n%s' "${rc}" "$(grep -c 'shell dumpsys jobscheduler' "${stub}/calls" || true)" "${runs}" "${out}"
  }
  # A job's Ready: line as JobSchedulerService.dump prints it (AOSP
  # android14-release): idle (neither queued nor running, as run 49546436401's
  # two jobs read at K's deadline), queued, running, or a line missing one of
  # the two fields, or none.
  _rl_ready() { # <idle|queued|running|nopending|noactive|none>
    case "$1" in
      idle) echo '    Ready: false (job=false user=true !restricted=true !pending=true !active=true !backingup=true comp=true)' ;;
      queued) echo '    Ready: false (job=true user=true !restricted=true !pending=false !active=true !backingup=true comp=true)' ;;
      running) echo '    Ready: false (job=true user=true !restricted=true !pending=true !active=false !backingup=true comp=true)' ;;
      nopending) echo '    Ready: false (job=false user=true !restricted=true !active=true !backingup=true comp=true)' ;;
      noactive) echo '    Ready: false (job=false user=true !restricted=true !pending=true !backingup=true comp=true)' ;;
      none) ;;
    esac
  }
  _rl_dump() { # <id:kind:state:run time>... — a job list holding those jobs of Haven's
    local j
    echo "Registered $# jobs:"
    for j in "$@"; do
      dump_job "#u0a190/${j%%:*}" "${SYSTEMJOB_COMPONENT}" "$( [[ "$(cut -d: -f2 <<<"${j}")" == c ]] && echo 'TIMING_DELAY CONNECTIVITY' || echo 'TIMING_DELAY' )" "${j#*:*:*:}"
      echo '    Restricted due to: none.'
      _rl_ready "$(cut -d: -f3 <<<"${j}")"
    done
  }
  # Each job's state from its own Ready: line: a job with none never takes the
  # next one's, and another app's job is never Haven's.
  dump="$(_rl_dump 6:w:none:none 1:w:idle:none 2:c:queued:none 3:c:running:none 4:w:nopending:none 5:w:noactive:none
    dump_job '#u0a172/7' 'com.other.app/androidx.work.impl.background.systemjob.SystemJobService' 'TIMING_DELAY'; _rl_ready idle)"
  for line in 1:idle 2:busy 3:busy 4: 5: 6: 7: 11:; do
    got="$(job_run_state_in "${line%%:*}" <<<"${dump}")"
    [[ "${got}" == "${line#*:}" ]] || { echo "SELF-TEST FAIL (run state): job ${line%%:*} read '${got}', want '${line#*:}'" >&2; fail=1; }
  done
  while IFS='|' read -r want jobs runs; do
    # shellcheck disable=SC2086 # the job list is words
    got="$(_rl_held "$(_rl_dump ${jobs})")"
    if [[ -z "${want}" ]]; then
      [[ "${got}" == 'rc=0 reads=1 runs='$'\n'* ]] || { echo "SELF-TEST FAIL (jobs held): jobs '${jobs}' must pass on the first dump, running nothing (${got})" >&2; fail=1; }
    elif [[ "${got}" != "rc=1 reads="*" runs=${runs}"$'\n'* ]] || ! grep -qF "T: after 2s, ${want}" <<<"${got}" \
       || ! grep -qxF "failed_log=${tmp}/held.log" <<<"${got}" || ! grep -qx 'job [0-9]*' <<<"${got}"; then
      echo "SELF-TEST FAIL (jobs held): jobs '${jobs}' must fail with '${want}', run '${runs}' and nothing else, Haven's jobs printed and the capture named (${got})" >&2
      fail=1
    fi
  done <<FIXTURES
|8:w:idle:+${held} 7:c:idle:+${held}|
the catch-up's job (job 7) is queued or running.|8:w:idle:+${held} 7:c:running:+${held}|
the catch-up's job (job 7) is queued or running.|8:w:idle:+${held} 7:c:queued:+${held}|
the resume watchdog's job (job 8) is queued or running.|8:w:running:none 7:c:idle:+${held}|
the resume watchdog's job (job 8) is queued or running.|8:w:queued:none 7:c:idle:+${held}|
the catch-up's job (job 7): whether it is queued or running could not be read|8:w:idle:+${held} 7:c:none:+${held}|
the catch-up's job (job 7): whether it is queued or running could not be read|8:w:idle:+${held} 7:c:noactive:+${held}|
the catch-up's job (job 7): whether it is queued or running could not be read|8:w:idle:+${held} 7:c:nopending:+${held}|
the resume watchdog's job (job 8): whether it is queued or running could not be read|8:w:none:none 7:c:idle:+${held}|
the resume watchdog's job (job 8) is not held to run later.|8:w:idle:none 7:c:idle:+${held}|8
the catch-up's job (job 9) is not held to run later.|8:w:idle:+${held} 9:c:idle:none|9
the resume watchdog's job is not registered.|9:c:idle:none|
the catch-up's job is not registered.|8:w:idle:none|
more than one constrained WorkManager job (7 10); the catch-up's is not identifiable.|8:w:idle:+${held} 7:c:idle:none 10:c:idle:none|
FIXTURES
  # Run 49546436401's K: the forced catch-up back under its own id 3, the
  # watchdog as job 4, both idle and held (the job lines as that run
  # printed them at its deadline) — the first dump is the verdict.
  got="$(_rl_held "Registered 2 jobs:
  JOB ${JOB_NAMESPACE}:u0a192/3: 6412553 ${SYSTEMJOB_COMPONENT}
    Required constraints: BATTERY_NOT_LOW TIMING_DELAY CONNECTIVITY [0x90000002]
    Satisfied constraints: BATTERY_NOT_LOW CONNECTIVITY DEVICE_NOT_DOZING BACKGROUND_NOT_RESTRICTED TARE_WEALTH WITHIN_QUOTA [0x1b400002]
    Unsatisfied constraints: TIMING_DELAY [0x80000000]
    Run time: earliest=+13m27s231ms, latest=none, original latest=none
    Restricted due to: none.
    Ready: false (job=false user=true !restricted=true !pending=true !active=true !backingup=true comp=true)
  JOB ${JOB_NAMESPACE}:u0a192/4: 6412553 ${SYSTEMJOB_COMPONENT}
    Required constraints: TIMING_DELAY [0x80000000]
    Satisfied constraints: DEVICE_NOT_DOZING BACKGROUND_NOT_RESTRICTED TARE_WEALTH WITHIN_QUOTA [0xb400000]
    Unsatisfied constraints: TIMING_DELAY [0x80000000]
    Run time: earliest=+13m27s276ms, latest=none, original latest=none
    Restricted due to: none.
    Ready: false (job=false user=true !restricted=true !pending=true !active=true !backingup=true comp=true)")"
  [[ "${got}" == 'rc=0 reads=1 runs='$'\n'* ]] || { echo "SELF-TEST FAIL (jobs held): run 49546436401's jobs at K's deadline, the forced one back under its own id, must pass on the first dump, running nothing (${got})" >&2; fail=1; }
  for jobs in '' "Can't find service: jobscheduler"; do
    got="$(_rl_held "${jobs}")"
    if [[ "${got}" != 'rc=1 reads='*' runs='$'\n'* ]] || ! grep -qF 'T: after 2s, the job list could not be read' <<<"${got}" || grep -qF 'registered.' <<<"${got}"; then
      echo "SELF-TEST FAIL (jobs held): an unreadable dump ('${jobs}') must fail as unreadable, never as a job absent (${got})" >&2
      fail=1
    fi
  done
  echo 124 > "${stub}/jobs-rc"
  got="$(_rl_held "$(_rl_dump "8:w:idle:+${held}" "7:c:idle:+${held}")")"
  rm -f "${stub}/jobs-rc"
  [[ "${got}" == 'rc=1 '* ]] && grep -qF 'T: after 2s, the job list could not be read' <<<"${got}" \
    || { echo "SELF-TEST FAIL (jobs held): a read that timed out must fail as unreadable, whatever it printed (${got})" >&2; fail=1; }
  # One dump is the verdict: the first good one ends the wait with nothing read
  # after it (a gap in the next would otherwise fail it), and a gap before it
  # is waited out.
  _rl_dump "8:w:idle:+${held}" "9:c:idle:+${held}" > "${stub}/jobs.1"
  _rl_dump "9:c:idle:+${held}" > "${stub}/jobs.2"
  got="$(RL_HELD_SECS=20 _rl_held 'unused')"
  [[ "${got}" == 'rc=0 reads=1 runs='$'\n'* ]] || { echo "SELF-TEST FAIL (jobs held): a good first dump must be the verdict, with no read after it (${got})" >&2; fail=1; }
  _rl_dump "9:c:idle:+${held}" > "${stub}/jobs.1"
  _rl_dump "10:w:idle:+${held}" "9:c:idle:+${held}" > "${stub}/jobs.2"
  rm -f "${stub}/jobs.n"
  got="$(RL_HELD_SECS=20 _rl_held 'unused')"
  [[ "${got}" == 'rc=0 reads=2 runs='$'\n'* ]] || { echo "SELF-TEST FAIL (jobs held): a job missing from one dump and back in the next must pass on the second (${got})" >&2; fail=1; }
  # A job held to run later but queued or running is waited out, never run, and
  # passes once a later dump shows it idle under the same id.
  for line in running queued; do
    rm -f "${stub}"/jobs.[0-9]* "${stub}/jobs.n"
    _rl_dump "8:w:idle:+${held}" "7:c:${line}:+${held}" > "${stub}/jobs.1"
    _rl_dump "8:w:idle:+${held}" "7:c:idle:+${held}" > "${stub}/jobs.2"
    got="$(RL_HELD_SECS=20 _rl_held 'unused')"
    [[ "${got}" == 'rc=0 reads=2 runs='$'\n'* ]] || { echo "SELF-TEST FAIL (jobs held): a catch-up held to run later but ${line} must run nothing and pass once idle (${got})" >&2; fail=1; }
  done
  # An owed run not yet dispatched (due now and idle) is run by its id in
  # WorkManager's namespace, and its job back held, under the same id, passes.
  rm -f "${stub}"/jobs.[0-9]* "${stub}/jobs.n"
  _rl_dump "8:w:idle:+${held}" "9:c:idle:none" > "${stub}/jobs.1"
  _rl_dump "8:w:idle:+${held}" "9:c:idle:+${held}" > "${stub}/after-run"
  got="$(RL_HELD_SECS=20 _rl_held 'unused')"
  [[ "${got}" == 'rc=0 reads=2 runs=9'$'\n'* ]] || { echo "SELF-TEST FAIL (jobs held): a catch-up due now must be run, and pass once it is back held (${got})" >&2; fail=1; }
  rm -f "${stub}/after-run"
  rm -f "${stub}"/jobs.[0-9]* "${stub}/jobs.n"

  # expect_jobs judges both kinds from ONE dump: a missing job fails by name
  # with Haven's jobs printed and the leg's capture named for the EXIT trap; a
  # read that failed or holds no job list fails as unreadable, whatever is
  # expected, never as an absent job.
  _rl_jobs() { # <watchdog> <catch-up> — expect_jobs on the stub; prints rc, the dump reads, then its output
    local rc=0 out
    : > "${stub}/calls"
    out="$(PATH="${stub}:${PATH}" bash -c 'set -euo pipefail; source "$1"
        trap '\''echo "failed_log=${RL_FAIL_LOG}" >&2'\'' EXIT
        expect_jobs T "$2" "$3" "$4"' _ "${BASH_SOURCE[0]}" "$1" "$2" "${tmp}/jobs.log" 2>&1)" || rc=$?
    printf 'rc=%s reads=%s\n%s' "${rc}" "$(grep -c 'shell dumpsys jobscheduler' "${stub}/calls" || true)" "${out}"
  }
  { echo 'Registered 2 jobs:'; dump_job '#u0a190/8' "${SYSTEMJOB_COMPONENT}" 'TIMING_DELAY' "+${held}"; } > "${stub}/jobs"
  got="$(_rl_jobs 1 1)"
  if [[ "${got}" != 'rc=1 reads=1'$'\n'* ]] || ! grep -qF "T: the catch-up's job is not registered." <<<"${got}" \
     || ! grep -qx 'job 8' <<<"${got}" || ! grep -qxF "failed_log=${tmp}/jobs.log" <<<"${got}"; then
    echo "SELF-TEST FAIL (expect_jobs): the watchdog's job alone must fail 1 1 on the catch-up's, from one read, printing Haven's jobs and naming the capture (${got})" >&2
    fail=1
  fi
  dump_job '#u0a190/7' "${SYSTEMJOB_COMPONENT}" 'TIMING_DELAY CONNECTIVITY' "+${held}" >> "${stub}/jobs"
  got="$(_rl_jobs 1 1)"
  [[ "${got}" == 'rc=0 reads=1'$'\n'* ]] || { echo "SELF-TEST FAIL (expect_jobs): both jobs must pass 1 1 from one read (${got})" >&2; fail=1; }
  echo 'Registered 0 jobs:' > "${stub}/jobs"
  got="$(_rl_jobs 0 0)"
  [[ "${got}" == 'rc=0 reads=1'$'\n'* ]] || { echo "SELF-TEST FAIL (expect_jobs): an empty job list must pass 0 0 (${got})" >&2; fail=1; }
  # A present job fails 0 0 by name, and two of a kind are never one.
  while IFS='|' read -r want jobs; do
    { echo "Registered $(wc -w <<<"${jobs}") jobs:"
      for line in ${jobs}; do
        dump_job "#u0a190/${line%:*}" "${SYSTEMJOB_COMPONENT}" "$( [[ "${line#*:}" == c ]] && echo 'TIMING_DELAY CONNECTIVITY' || echo 'TIMING_DELAY' )" "+${held}"
      done; } > "${stub}/jobs"
    got="$(_rl_jobs "${want%% *}" "$(cut -d' ' -f2 <<<"${want}")")"
    if [[ "${got}" != 'rc=1 reads=1'$'\n'* ]] || ! grep -qF "T: ${want#* * }" <<<"${got}"; then
      echo "SELF-TEST FAIL (expect_jobs): jobs '${jobs}' under ${want%% *} $(cut -d' ' -f2 <<<"${want}") must fail with '${want#* * }' (${got})" >&2
      fail=1
    fi
  done <<'FIXTURES'
0 0 the catch-up's job is registered (job 7).|7:c
0 0 the resume watchdog's job is registered (job 8).|8:w
1 1 more than one constrained WorkManager job (7 10); the catch-up's is not identifiable.|8:w 7:c 10:c
1 1 more than one unconstrained WorkManager job (8 9); the watchdog's is not identifiable.|8:w 9:w 7:c
FIXTURES
  # The last: a list cut short by the read's timeout.
  for jobs in '' "Can't find service: jobscheduler" 'Registered 1 jobs:'; do
    printf '%s\n' "${jobs}" > "${stub}/jobs"
    [[ "${jobs}" == Registered* ]] && echo 124 > "${stub}/jobs-rc"
    for want in '0 0' '1 1'; do
      got="$(_rl_jobs "${want% *}" "${want#* }")"
      if [[ "${got}" != 'rc=1 reads=1'$'\n'* ]] || ! grep -qF 'T: the job list could not be read' <<<"${got}" || grep -qF 'registered' <<<"${got}"; then
        echo "SELF-TEST FAIL (expect_jobs): an unreadable read ('${jobs}') must fail ${want} as unreadable, never as a job registered or not (${got})" >&2
        fail=1
      fi
    done
  done
  rm -f "${stub}/jobs-rc"

  # The prefs readers through run-as on the stubbed guest.
  printf '%s\n' '<map>' '    <boolean name="stop_unproven" value="true" />' '    <int name="notice_causes" value="16" />' '</map>' > "${stub}/prefs"
  rc=0
  ( PATH="${stub}:${PATH}"
    stop_unproven_latched || exit 3
    user_stop_latched && exit 4
    notice_cause_latched "${CAUSE_UNKNOWN}" || exit 5
    notice_cause_latched "${CAUSE_BACKGROUND}" && exit 6
    wait_for_stop_latch T >/dev/null 2>&1 || exit 7
    exit 0 ) || rc=$?
  (( rc == 0 )) || { echo "SELF-TEST FAIL (prefs): the stubbed guest's prefs read wrong (rc ${rc})" >&2; fail=1; }

  # The stop oracles against the stubbed guest: a clean guest passes
  # expect_honoured, and the notice, a running service, a system start in the
  # log or a new Haven activity each fails it; a catch-up wake's line fails
  # expect_no_catchup_wake, and K's control needs both of its markers.
  local rec='  * ActivityRecord{a1b2c3 u0 com.oblivioustech.haven/.MainActivity t12}' case_rc
  printf '%s\n' "${rec}" > "${stub}/activities"
  : > "${stub}/notification"; : > "${stub}/services"; : > "${tmp}/honour.log"
  _rl_honour() { # <want 0|1> <what> — expect_honoured on the stub's current state
    case_rc=0
    RESUME_SETTLE_SECS=3 PATH="${stub}:${PATH}" \
      bash -c 'set -euo pipefail; source "$1"; expect_honoured T "$2" "$3"' _ "${BASH_SOURCE[0]}" "${tmp}/honour.log" "$(activity_records_in <<<"${rec}")" \
      >/dev/null 2>&1 || case_rc=$?
    if { (( $1 == 0 )) && (( case_rc != 0 )); } || { (( $1 == 1 )) && (( case_rc == 0 )); }; then
      echo "SELF-TEST FAIL (expect_honoured): $2 (rc ${case_rc})" >&2
      fail=1
    fi
  }
  _rl_honour 0 'a clean guest must pass'
  printf 'NotificationRecord(0x1: pkg=%s user=UserHandle{0} id=4832 tag=null key=0%s10190: Notification(%s ...))\n' \
    "${PKG}" "${NOTICE_KEY}" "${NOTICE_CHANNEL}" > "${stub}/notification"
  _rl_honour 1 'a posted resume notice must fail it'
  : > "${stub}/notification"
  printf '  * ServiceRecord{9f u0 %s/%s}\n    isForeground=true foregroundId=1\n' "${PKG}" "${FGS_CLASS}" > "${stub}/services"
  _rl_honour 1 'a running foreground service must fail it'
  : > "${stub}/services"
  printf 'I flutter : %s\n' "${MARK_SYSTEM_START}" > "${tmp}/honour.log"
  _rl_honour 1 'a system start in the log must fail it'
  : > "${tmp}/honour.log"
  printf '%s\n%s\n' "${rec}" '  * ActivityRecord{d4e5f6 u0 com.oblivioustech.haven/.MainActivity t13}' > "${stub}/activities"
  _rl_honour 1 'a new Haven activity must fail it'
  printf '%s\n' "${rec}" > "${stub}/activities"
  printf 'I flutter : %s\n' '[CatchupWorker] wake: consent disabled — no-op' > "${tmp}/wake.log"
  case_rc=0
  ( expect_no_catchup_wake T "${tmp}/wake.log" ) >/dev/null 2>&1 || case_rc=$?
  (( case_rc != 0 )) || { echo "SELF-TEST FAIL (expect_no_catchup_wake): a catch-up wake's line passed" >&2; fail=1; }
  : > "${tmp}/wake.log"
  case_rc=0
  ( expect_no_catchup_wake T "${tmp}/wake.log" ) >/dev/null 2>&1 || case_rc=$?
  (( case_rc == 0 )) || { echo "SELF-TEST FAIL (expect_no_catchup_wake): a log with no wake failed" >&2; fail=1; }
  printf 'I flutter : %s\n' "${MARK_CATCHUP_FGS_SKIP}" > "${tmp}/wake.log"
  log_has "${tmp}/wake.log" "${MARK_CATCHUP_FGS_SKIP}" "${MARK_CI_LOOPBACK}" \
    && { echo "SELF-TEST FAIL (K control): the skip line without the CI dispatcher's passed" >&2; fail=1; }
  printf 'I flutter : %s\n' "${MARK_CI_LOOPBACK}" >> "${tmp}/wake.log"
  log_has "${tmp}/wake.log" "${MARK_CATCHUP_FGS_SKIP}" "${MARK_CI_LOOPBACK}" \
    || { echo "SELF-TEST FAIL (K control): both markers present read as missing" >&2; fail=1; }

  # expect_resumed saves the platform's location state as its publish wait
  # ends, either way, and names a leg that did not publish for the EXIT trap.
  _rl_resumed() { # <log> — expect_resumed on the stub; prints rc, the leg named and the saved state
    local rc=0 out
    out="$(RESUME_PUBLISH_TIMEOUT=3 RESUME_STATE_DIR="${tmp}/state" PATH="${stub}:${PATH}" \
      bash -c 'set -euo pipefail; source "$1"
        trap '\''echo "failed=${RL_FAIL_STATE}"'\'' EXIT
        expect_resumed T "$2"' _ "${BASH_SOURCE[0]}" "$1" 2>/dev/null)" || rc=$?
    printf 'rc=%s %s state=%s' "${rc}" "${out##*$'\n'}" "$(cat "${tmp}/state/location-state.t.log" 2>/dev/null)"
  }
  printf '%s\n' '  gps provider:' '    last location=Location[gps 1.5,2.5]' '    enabled=true' > "${stub}/location"
  printf 'I flutter : %s\n' "${MARK_SYSTEM_START}" > "${tmp}/resumed.log"
  got="$(_rl_resumed "${tmp}/resumed.log")"
  [[ "${got}" == $'rc=1 failed=T state=  gps provider:\n    enabled=true' ]] \
    || { echo "SELF-TEST FAIL (expect_resumed): a leg that never published must fail, be named, and leave the location state it ended in without a position (${got})" >&2; fail=1; }
  rm -rf "${tmp}/state"
  printf 'I flutter : %s\n' '[BackgroundTask] Published to 1/1 due circle(s)' >> "${tmp}/resumed.log"
  printf '  * ServiceRecord{9f u0 %s/%s}\n    isForeground=true foregroundId=1\n' "${PKG}" "${FGS_CLASS}" > "${stub}/services"
  got="$(_rl_resumed "${tmp}/resumed.log")"
  [[ "${got}" == $'rc=0 failed= state=  gps provider:\n    enabled=true' ]] \
    || { echo "SELF-TEST FAIL (expect_resumed): a leg that published must pass, be named for nothing, and still leave its location state (${got})" >&2; fail=1; }
  : > "${stub}/services"

  # This library's own wiring, comments and the self-test stripped.
  lib_code="$(grep -v '^[[:space:]]*#' "${BASH_SOURCE[0]}" | sed '/^_rl_stub_adb() {/,/^}/d; /^resume_lane_lib_self_test() {/,/^}/d')"
  local body
  body="$(sed -n '/^restart_guest() {/,/^}/p' <<<"${lib_code}")"
  if ! grep -qF '${RESUME_EMULATOR_OPTIONS}' <<<"${body}" || ! grep -qF -- '-no-snapshot-load' <<<"${body}"; then
    echo "SELF-TEST FAIL (wiring): the restart must boot the AVD with the workflow's own options and no snapshot" >&2
    fail=1
  fi
  if ! grep -qE '^[[:space:]]+graceful\) .*shell svc power shutdown ' <<<"${body}" \
     || ! grep -qE '^[[:space:]]+abrupt\) .*shell reboot -p ' <<<"${body}" \
     || (( $(grep -c 'svc power\|reboot -p' <<<"${body}") != 2 )); then
    echo "SELF-TEST FAIL (wiring): a graceful restart must go through ShutdownThread (svc power shutdown) and an abrupt one through init (reboot -p), one each" >&2
    fail=1
  fi
  if grep -qE '(^|[;&|][[:space:]]*)[[:space:]]*(cat|tail|head|less|more)[[:space:]]+[^|]*(logcat|drivelog|drive\.|LOG_DIR|log")' <<<"${lib_code}"; then
    echo "SELF-TEST FAIL (wiring): the library echoes a captured log; only a runner may, after its gate" >&2
    fail=1
  fi
  if grep -qE 'logscan_|install_app|install_fresh|location_ready' <<<"${lib_code}"; then
    echo "SELF-TEST FAIL (wiring): the library calls another library's waiting function; the budget cannot count it" >&2
    fail=1
  fi
  if grep -qF 'wait-for-device' <<<"${lib_code}"; then
    echo "SELF-TEST FAIL (wiring): \`adb wait-for-device\`; wait for the device with a bounded poll" >&2
    fail=1
  fi
  if (( $(grep -c 'pm revoke' <<<"${lib_code}") != 1 )) \
     || ! sed -n '/^revoke_background_persisted() {/,/^}/p' <<<"${lib_code}" | grep -qF 'pm revoke'; then
    echo "SELF-TEST FAIL (wiring): a permission is revoked without waiting for the write to reach the store" >&2
    fail=1
  fi
  if grep -qF 'whitelist "-${PKG}"' <<<"${lib_code}"; then
    echo "SELF-TEST FAIL (wiring): the battery-optimisation exemption is removed; Android could then refuse a restart for its own reasons" >&2
    fail=1
  fi
  local workflow="${BASH_SOURCE[0]%/*}/../../../.github/workflows/e2e-android-resume.yml" launched passed
  launched="$(grep -E '^[[:space:]]+emulator-options: ' "${workflow}" | sed -E 's/^[[:space:]]+emulator-options: //' | sort -u)"
  passed="$(grep -E '^[[:space:]]+RESUME_EMULATOR_OPTIONS: ' "${workflow}" | sed -E 's/^[[:space:]]+RESUME_EMULATOR_OPTIONS: //' | sort -u)"
  if [[ -z "${launched}" || "${launched}" != "${passed}" || "$(wc -l <<<"${launched}")" != 1 ]] \
     || (( $(grep -cE '^[[:space:]]+RESUME_EMULATOR_OPTIONS: ' "${workflow}") != 2 )); then
    echo "SELF-TEST FAIL (wiring): both jobs' RESUME_EMULATOR_OPTIONS ('${passed}') must equal their emulator steps' options ('${launched}')" >&2
    fail=1
  fi
  rm -rf "${tmp}"
  return "${fail}"
}

# rl_order <body> <what> <step>... — each step appears in <body> after the
# one before it (the first line containing it past the previous step's).
rl_order() {
  local body="$1" what="$2" step at prev=0
  shift 2
  for step in "$@"; do
    at="$(awk -v s="${step}" -v p="${prev}" 'NR > p && index($0, s) { print NR; exit }' <<<"${body}")"
    if [[ -z "${at}" ]]; then
      echo "SELF-TEST FAIL (wiring): ${what}; '${step}' is missing or out of order" >&2
      return 1
    fi
    prev="${at}"
  done
}
