#!/usr/bin/env bash
#
# iOS simulator checkpoint — is the job's booted simulator still Booted, and
# may this lane bring it back?
#
# ## Why this exists
#
# Twice on one runner image the simulator died during a lane's first post-boot
# `flutter build ios`, before any app had run on it: B7 auth tier (job
# 148051403237) and B4 real GPS (job 141021681153). The install that followed
# failed with CoreSimulator error 405, "current state: Shutdown", and nothing
# booted it again — boot-ios-sim.sh is the job's only boot — so attempt 1 and
# its retry were both spent on a device that was gone.
#
# ## What it decides
#
# The three wrappers that build on the host before they install
# (run-b7-ios-auth-tier.sh, run-b4-ios-real-gps.sh, run-ios-bg-publish.sh) call
# `ios_sim_checkpoint` between that build and the install. At the JOB's first
# checkpoint nothing of ours has run on the simulator, so one that is not
# Booted is infrastructure: it is booted again, once per job, with every step
# bounded by wall clock and the sum priced into the lanes' overhead
# (SIM_CKPT_PRICE_SECS). At every later checkpoint an app may have run on it,
# so a dead simulator is reported and never repaired: re-booting it would
# re-roll an app that killed its own simulator into a green. A state that
# could not be read is never judged, at either kind of checkpoint: a slow
# `simctl list` is not a lost device.
#
#   0  Booted (after the one re-boot, if this was the first checkpoint), or
#      not read (IOS-SIM-UNREAD, a warning)
#   1  IOS-SIM-LOST: not Booted at a later checkpoint, after an app may have
#      run on it
#   3  IOS-SIM-INFRA: the re-boot failed, or the device is gone
#
# Neither failure is retryable: the wrapper's exit trap records it
# (ios-flake-lib.sh), and a failed re-boot is a human's re-run on a fresh
# runner.
#
# In a batch, where one job drives several lanes on one simulator
# (ios-batch.sh), "the job" above is the lane: `ios_sim_lane_boundary`, at each
# lane's end, charges a loss to the lane if it ran an app, and then boots the
# simulator again and gives the next lane a first checkpoint of its own. A lane
# whose wrapper asks after a build of its own gets another once its reset is
# done (`ios_sim_fresh_checkpoint`): no app of it has run by then.
#
# ## The first build after a boot
#
# `ios_wait_build_settings`, the last thing boot-ios-sim.sh does, waits until
# Xcode answers the question a Flutter build cannot do without, unless it is told
# that none comes next. Its own header says why.
#
# Nothing here prints the device's UDID (Security Rule 15); the self-test
# asserts it.
#
# ## Usage
#
#   source "$(dirname "${BASH_SOURCE[0]}")/ios-sim-lib.sh"
#   ios_sim_checkpoint "${SIM_UDID}" || exit $?
#
#   bash tooling/e2e/ci/ios-sim-lib.sh --self-test   # stubbed xcrun; no Xcode
#
# Written for bash 3.2 (macOS's /bin/bash). Sets no shell options when sourced,
# for the reason ios-flake-lib.sh gives.

if [[ -n "${_HAVEN_IOS_SIM_LIB_SOURCED:-}" ]]; then
  return 0 2>/dev/null || exit 0
fi
_HAVEN_IOS_SIM_LIB_SOURCED=1

# Wall-clock bounds on the re-boot path, in seconds. Not readonly only so the
# self-test can shorten one inside a subshell.
#
# The boot and its wait: the wait is the slowest whole boot step (136-215 s) of
# the 32 measured in 2026-07 and 08. Boot steps have grown since: 259 of
# 2026-12 took 244 s at the median and 480 s at worst. That step also chooses a
# runtime and may create the device, which a re-boot of a device that has
# already booted once does not, and no re-boot has been timed; so a re-boot cut
# short here (IOS-SIM-INFRA, "did not boot again") is the sign to raise the
# wait, and with it the price below and every attempt's overhead.
SIM_CKPT_BOOT_SECS=30
SIM_CKPT_BOOTSTATUS_SECS=215
# `simctl list` answers in about a second; after a CoreSimulatorService crash
# its first call also relaunches the service.
SIM_CKPT_READ_SECS=20
SIM_CKPT_LOG_CONFIG_SECS=15
# The two diagnostics: the service's PIDs and the host's free memory.
SIM_CKPT_PROBE_SECS=5
# What the whole re-boot path may cost, which the lanes' timeouts are sized
# for: check 15 of scripts/ci/check_ios_background_publish.sh reads it into
# that lane's per-attempt overhead. The self-test holds the bounds above, plus
# one poll tick of overrun for each of the six bounded calls, inside it.
SIM_CKPT_PRICE_SECS=300

# How long the host may take, after a boot, to answer for the project's build
# settings; how long one question may take before it counts as hung and is
# asked again, twice what Flutter allows one; and the answer quick enough to
# leave Flutter to, three quarters of it. In 258 jobs of 2026-12-20 to 28 the
# first build after a boot had its answer 250 s after the boot at the median and
# 415 s at worst. The slowest of 259 boot steps took 480 s, so both worsts fit
# that step's 15 minutes.
SETTINGS_WAIT_SECS=415
SETTINGS_ASK_SECS=120
SETTINGS_QUICK_SECS=45

readonly SIM_CKPT_SELF_TEST_FIXTURES=32

# Overridable ONLY so the self-test runs hermetically, as ios_retry_state_dir.
ios_sim_state_dir() {
  echo "${HAVEN_IOS_SIM_STATE_DIR:-/tmp/haven-ios-sim}"
}

# ios_sim_bounded <secs> <command...> — run it, and stop it and everything it
# started once <secs> of wall clock have passed (macOS has no coreutils
# `timeout`). Returns the command's status, or 124 when the bound fired.
ios_sim_bounded() {
  local secs="$1" pid deadline
  shift
  "$@" &
  pid=$!
  deadline=$(( SECONDS + secs ))
  while kill -0 "${pid}" 2>/dev/null; do
    if (( SECONDS >= deadline )); then
      _ios_sim_kill_tree "${pid}"
      wait "${pid}" 2>/dev/null || true
      return 124
    fi
    sleep 1
  done
  wait "${pid}"
}

# Stopped first, so nothing in the tree can fork while it is being walked;
# killing only the top would orphan `xcrun`'s own child.
_ios_sim_kill_tree() {
  local pid="$1" child
  kill -STOP "${pid}" 2>/dev/null || return 0
  for child in $(ps -A -o pid= -o ppid= | awk -v p="${pid}" '$2 == p { print $1 }'); do
    _ios_sim_kill_tree "${child}"
  done
  kill -KILL "${pid}" 2>/dev/null || true
}

# The state simctl reports for <udid> — `absent` when no runtime lists it. A
# value of an unexpected shape is reported as `unknown`, never echoed raw.
_ios_sim_state_read() {
  xcrun simctl list devices --json | python3 -I -c '
import json, re, sys
for devs in json.load(sys.stdin)["devices"].values():
    for d in devs:
        if d.get("udid") == sys.argv[1]:
            s = d.get("state") or ""
            print(s if re.fullmatch(r"[A-Za-z ]{1,32}", s) else "unknown")
            sys.exit(0)
print("absent")
' "$1"
}

# ios_sim_state <udid> — Booted, Shutdown, …, `absent`, or `unknown` when it
# could not be read in time.
ios_sim_state() {
  local state
  state="$(ios_sim_bounded "${SIM_CKPT_READ_SECS}" _ios_sim_state_read "$1" 2>/dev/null)" \
    || state=""
  echo "${state:-unknown}"
}

# Haven's own oslog subsystem made persistent; boot-ios-sim.sh says why, and a
# re-booted device has lost it.
ios_sim_persist_log_config() {
  xcrun simctl spawn "$1" log config --subsystem frb_user \
    --mode "level:debug,persist:debug"
}

ios_sim_service_pids() {
  { pgrep -f com.apple.CoreSimulator.CoreSimulatorService 2>/dev/null || true; } \
    | sort -n | tr '\n' ' '
}

# ios_sim_state_reset — a fresh, owner-only state dir holding the service PIDs
# at boot. Called by boot-ios-sim.sh once the device is Booted, so a later
# checkpoint can say whether CoreSimulatorService was restarted under it.
ios_sim_state_reset() {
  local dir
  dir="$(ios_sim_state_dir)"
  rm -rf "${dir}"
  mkdir -m 0700 "${dir}"
  ios_sim_service_pids > "${dir}/service-pids"
}

# yes / no / unknown: is the CoreSimulatorService running now not the one
# that was running at boot?
ios_sim_service_restarted() {
  local file now then_
  file="$(ios_sim_state_dir)/service-pids"
  then_="$(cat "${file}" 2>/dev/null || true)"
  now="$(ios_sim_bounded "${SIM_CKPT_PROBE_SECS}" ios_sim_service_pids)" || now=""
  if [[ -z "${then_// /}" || -z "${now// /}" ]]; then
    echo unknown
  elif [[ "${now}" == "${then_}" ]]; then
    echo no
  else
    echo yes
  fi
}

# The host's free memory, in percent, or `unknown`.
ios_sim_memory_free() {
  local pct
  pct="$(ios_sim_bounded "${SIM_CKPT_PROBE_SECS}" memory_pressure 2>/dev/null \
           | sed -n 's/.*memory free percentage: \([0-9][0-9]*\)%.*/\1/p')" || pct=""
  if [[ -n "${pct}" ]]; then echo "${pct}%"; else echo unknown; fi
}

# A state that could not be read judges nothing: the install that follows
# fails on its own if the device is really gone, as it did before this check.
_ios_sim_unread() {
  echo "::warning::IOS-SIM-UNREAD: the simulator's state could not be read" \
       "(no answer within ${SIM_CKPT_READ_SECS}s, or one that did not parse);" \
       "not judged here, and the install goes ahead."
}

# Boots the device again and waits for it, each step bounded; 1 when it did
# not come back.
_ios_sim_reboot() {
  # `boot` refuses a device that is already booting; the wait below decides.
  ios_sim_bounded "${SIM_CKPT_BOOT_SECS}" xcrun simctl boot "$1" >/dev/null 2>&1 || true
  # Its output names the device, so none of it reaches the log.
  ios_sim_bounded "${SIM_CKPT_BOOTSTATUS_SECS}" \
    xcrun simctl bootstatus "$1" -b >/dev/null 2>&1 || return 1
  if ! ios_sim_bounded "${SIM_CKPT_LOG_CONFIG_SECS}" \
         ios_sim_persist_log_config "$1" >/dev/null 2>&1; then
    echo "WARNING: could not mark the frb_user oslog subsystem persistent again" \
         "after the re-boot; the runtime log scanner's Rust plant may be evicted." >&2
  fi
}

# ios_sim_checkpoint <udid> — see the header.
ios_sim_checkpoint() {
  local udid="$1" dir first state restarted free
  dir="$(ios_sim_state_dir)"
  first="${dir}/first-checkpoint"
  state="$(ios_sim_state "${udid}")"

  if [[ -f "${first}" ]]; then
    case "${state}" in
      Booted) return 0 ;;
      unknown) _ios_sim_unread; return 0 ;;
      absent)
        echo "::error::IOS-SIM-INFRA: the simulator this job booted is no longer" \
             "listed by CoreSimulator. Not retryable on this runner." >&2
        return 3
        ;;
    esac
    if [[ "$(cat "${first}")" == handed ]]; then
      echo "::error::IOS-SIM-LOST: the simulator is '${state}', not Booted, and" \
           "an app has run on it since a checkpoint could last boot it, so its loss" \
           "is not attributed to infrastructure and it is not booted again." >&2
      return 1
    fi
    echo "::error::IOS-SIM-INFRA: the simulator is '${state}', not Booted, and" \
         "the one re-boot was already spent. Not retryable on this runner." >&2
    return 3
  fi

  [[ -d "${dir}" ]] || mkdir -m 0700 "${dir}"
  echo used > "${first}"
  case "${state}" in
    Booted) echo handed > "${first}"; return 0 ;;
    # Handed over unjudged: an app runs on it next, so no later checkpoint may
    # re-boot it.
    unknown) echo handed > "${first}"; _ios_sim_unread; return 0 ;;
    absent)
      echo "::error::IOS-SIM-INFRA: the simulator this job booted is no longer" \
           "listed by CoreSimulator. Not retryable on this runner." >&2
      return 3
      ;;
  esac

  restarted="$(ios_sim_service_restarted)"
  free="$(ios_sim_memory_free)"
  if ! _ios_sim_reboot "${udid}"; then
    echo "::error::IOS-SIM-INFRA: the simulator was '${state}' at the lane's first" \
         "checkpoint, before any app of the lane ran on it, and did not boot again within" \
         "${SIM_CKPT_BOOTSTATUS_SECS}s (service restarted since boot: ${restarted};" \
         "host memory free: ${free}). Not retryable on this runner: re-run the job." >&2
    return 3
  fi
  echo "::warning::IOS-SIM-INFRA: the simulator was '${state}' at the lane's first" \
       "checkpoint, before any app of the lane ran on it, and was booted again (service" \
       "restarted since boot: ${restarted}; host memory free: ${free})."
  echo handed > "${first}"
  return 0
}

# ios_sim_fresh_checkpoint — the next checkpoint is a first one again. Only for a
# caller that knows that no app has run since the last one.
ios_sim_fresh_checkpoint() { rm -f "$(ios_sim_state_dir)/first-checkpoint"; }

# ios_sim_handed_over — a checkpoint has passed the simulator to the lane, so an
# app may have run on it.
ios_sim_handed_over() { [[ "$(cat "$(ios_sim_state_dir)/first-checkpoint" 2>/dev/null)" == handed ]]; }

# ios_sim_lane_boundary <udid> <driven|idle> — a batch's lane has ended. If it
# drove an app on the simulator, one that is not Booted now is that lane's loss,
# whatever its drive said; an idle lane's is nobody's. No app of the next lane
# has run yet, so booting again re-rolls nothing.
#
#   0  Booted, or not read (the marker stays, so a loss found later is still
#      IOS-SIM-LOST and never re-booted away); or gone in an idle lane, and
#      booted again for the next one
#   1  IOS-SIM-LOST: the lane lost it; booted again for the next one
#   3  gone, and it cannot be booted again: no lane can follow
ios_sim_lane_boundary() {
  local udid="$1" driven="$2" state seen
  state="$(ios_sim_state "${udid}")"
  case "${state}" in
    Booted) ios_sim_fresh_checkpoint; return 0 ;;
    unknown)
      echo "::warning::IOS-SIM-UNREAD: the simulator's state could not be read at" \
           "the end of this lane; the next lane's reset decides whether it is there."
      return 0
      ;;
  esac
  seen="(service restarted since boot: $(ios_sim_service_restarted); host memory free: $(ios_sim_memory_free))"
  if [[ "${driven}" == driven ]]; then
    echo "::error::IOS-SIM-LOST: the simulator is '${state}', not Booted, at the end" \
         "of a lane that ran an app on it, so its loss is this lane's ${seen}." >&2
  else
    echo "::warning::IOS-SIM-INFRA: the simulator is '${state}', not Booted, and" \
         "this lane ran no app on it, so its loss is not this lane's ${seen}."
  fi
  if [[ "${state}" == absent ]] || ! _ios_sim_reboot "${udid}"; then
    echo "::error::IOS-SIM-INFRA: the simulator could not be booted again; no" \
         "further lane of this job can run. Re-run the job." >&2
    return 3
  fi
  ios_sim_state_reset
  echo "The simulator was booted again for the next lane."
  [[ "${driven}" != driven ]]
}

# The host's load averages (1, 5 and 15 minutes).
_ios_host_load() { uptime | sed 's/.*load averages*: *//'; }

# ios_wait_build_settings — wait until Xcode answers quickly for the app's
# build settings, or SETTINGS_WAIT_SECS have passed. Never fails.
#
# `flutter build ios` and `flutter test -d <simulator>` ask
# `xcodebuild -showBuildSettings` for the simulator before they build. Flutter
# gives it 60 s, asks once more, and then fails with "No Xcode build settings
# have been found". Right after a boot the host can need longer (job
# 161464269967 lost both tries). So the same question, in the words of
# flutter_tools' getBuildSettings for `flutter build ios --simulator`, is asked
# here first, with more time, and again until an answer is quick. That makes
# the failure rarer and does not rule it out: two jobs of 45 lost both tries
# right after answers of 14 and 16 s (docs/E2E_TROUBLESHOOTING.md failure mode
# 36), so a batch makes its first build after the boot without Flutter and does
# not wait.
# The project must have been configured already (prebuild-ios-app.sh), as it is
# when Flutter asks. A lane's FLUTTER_XCODE_ARCHS is in the question because
# Flutter puts it there.
#
# No answer is a warning too: Flutter's own tries come after this and may still
# succeed, and if they do not, it fails under its own message.
ios_wait_build_settings() {
  local haven deadline left start took rc answered=0
  haven="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../../haven" && pwd)"
  deadline=$(( SECONDS + SETTINGS_WAIT_SECS ))
  while (( (left = deadline - SECONDS) > 0 )); do
    (( left <= SETTINGS_ASK_SECS )) || left=${SETTINGS_ASK_SECS}
    start=${SECONDS} rc=0
    ios_sim_bounded "${left}" xcrun xcodebuild \
      -clonedSourcePackagesDirPath "${haven}/build/ios/SourcePackages" \
      -skipPackagePluginValidation -skipPackageSignatureValidation \
      -project "${haven}/ios/Runner.xcodeproj" -scheme Runner -configuration Debug \
      -sdk iphonesimulator -destination 'generic/platform=iOS Simulator' \
      -showBuildSettings "BUILD_DIR=${haven}/build/ios" \
      ${FLUTTER_XCODE_ARCHS:+"ARCHS=${FLUTTER_XCODE_ARCHS}"} >/dev/null 2>&1 || rc=$?
    took=$(( SECONDS - start ))
    if (( rc == 124 )); then
      echo "Xcode build settings: no answer in ${took} s (host load $(_ios_host_load))"
      continue
    fi
    echo "Xcode build settings: exit ${rc} after ${took} s (host load $(_ios_host_load))"
    if (( rc != 0 )); then
      echo "::warning::Xcode refused the build settings query (exit ${rc}), so this" \
           "wait shows nothing; Flutter's own query decides."
      return 0
    fi
    (( took > SETTINGS_QUICK_SECS )) || return 0
    answered=1
  done
  if (( answered )); then
    echo "::warning::Xcode answers the build settings query, but not yet within" \
         "${SETTINGS_QUICK_SECS} s, and Flutter allows 60 s and one more try (host" \
         "load $(_ios_host_load))."
  else
    echo "::warning::Xcode has not answered the build settings query once in" \
         "${SETTINGS_WAIT_SECS} s after the simulator booted (host load" \
         "$(_ios_host_load)); an overloaded runner, not the change, is the likely" \
         "cause. If a build now ends in \"No Xcode build settings have been found\", re-run the job."
  fi
}

# ---------------------------------------------------------------------------
# --self-test: a stub xcrun, pgrep and memory_pressure on PATH; the stub
# records every boot, wait and log-config call.
# ---------------------------------------------------------------------------
ios_sim_lib_self_test() {
  local tmp ran=0 fail=0 real_pgrep
  tmp="$(mktemp -d)"
  # shellcheck disable=SC2064
  trap "rm -rf '${tmp}'" RETURN
  mkdir -p "${tmp}/bin"
  # Realistic, so the no-UDID assertion below has something to find; joined at
  # run time because check_no_committed_secrets.sh refuses a UUID literal.
  local target other
  target="$(printf '%s-%s' 5D6C2A1E-93B4-4F0A-8C11 2E7A9B3D4F60)"
  other="$(printf '%s-%s' 0B1C2D3E-4F50-4617-8293 A4B5C6D7E8F9)"

  cat > "${tmp}/bin/xcrun" <<'STUB'
#!/usr/bin/env bash
if [[ "$1" == xcodebuild ]]; then
  echo "$*" >> "${FAKE_SIM}/events"
  if [[ "${FAKE_ASK:-}" == hang-once ]]; then
    (( $(grep -c ^xcodebuild "${FAKE_SIM}/events") > 1 )) || exec sleep 600
    exit 0
  fi
  exit "${FAKE_ASK:-0}"
fi
[[ "$1" == simctl ]] || exit 1
shift
case "$1" in
  list)
    [[ "${FAKE_LIST:-}" != hang ]] || exec sleep 600
    cat "${FAKE_SIM}/devices.json"
    ;;
  boot) echo boot >> "${FAKE_SIM}/events"; exit "${FAKE_BOOT_RC:-0}" ;;
  bootstatus)
    echo bootstatus >> "${FAKE_SIM}/events"
    echo "Monitoring boot status for iPhone 17 ($2)."
    if [[ "${FAKE_BOOTSTATUS:-}" == hang ]]; then
      echo $$ > "${FAKE_SIM}/stub.pid"
      sleep 600 &
      echo $! > "${FAKE_SIM}/sleep.pid"
      wait
    fi
    exit "${FAKE_BOOTSTATUS_RC:-0}"
    ;;
  spawn) echo "log-config $3 $4 $5 $6 $7 $8" >> "${FAKE_SIM}/events" ;;
  *) exit 1 ;;
esac
STUB
  real_pgrep="$(command -v pgrep || echo false)"
  cat > "${tmp}/bin/pgrep" <<STUB
#!/usr/bin/env bash
if [[ "\$1" == -f ]]; then cat "\${FAKE_SIM}/pids" 2>/dev/null; exit 0; fi
exec "${real_pgrep}" "\$@"
STUB
  cat > "${tmp}/bin/memory_pressure" <<'STUB'
#!/usr/bin/env bash
echo "System-wide memory free percentage: 41%"
STUB
  chmod +x "${tmp}/bin/xcrun" "${tmp}/bin/pgrep" "${tmp}/bin/memory_pressure"

  dev() { printf '{"name":"iPhone 17","udid":"%s","state":"%s","isAvailable":true}' "$1" "$2"; }
  # fixture <devices object body> — fresh stub state, and a state dir as
  # boot-ios-sim.sh leaves it (service PID 4242).
  fixture() {
    rm -rf "${tmp}/sim" "${tmp}/state"
    mkdir -p "${tmp}/sim"
    printf '{"devices":{%s}}' "$1" > "${tmp}/sim/devices.json"
    : > "${tmp}/sim/events"
    echo 4242 > "${tmp}/sim/pids"
    FAKE_SIM="${tmp}/sim" PATH="${tmp}/bin:${PATH}" HAVEN_IOS_SIM_STATE_DIR="${tmp}/state" \
      ios_sim_state_reset
  }
  # check <desc> <want rc> <want events, ;-joined> <ERE the output must hold, or ->
  # [env assignments ...] — runs one checkpoint and judges it.
  local out_all="${tmp}/all-output"
  : > "${out_all}"
  check() {
    local desc="$1" want_rc="$2" want_events="$3" want_out="$4" rc=0 out events
    shift 4
    ran=$(( ran + 1 ))
    out="$(env "$@" FAKE_SIM="${tmp}/sim" PATH="${tmp}/bin:${PATH}" \
             HAVEN_IOS_SIM_STATE_DIR="${tmp}/state" \
             bash -c 'source "$1"
               [[ -z "${TEST_BOOTSTATUS_SECS:-}" ]] || SIM_CKPT_BOOTSTATUS_SECS="${TEST_BOOTSTATUS_SECS}"
               [[ -z "${TEST_READ_SECS:-}" ]] || SIM_CKPT_READ_SECS="${TEST_READ_SECS}"
               [[ -z "${TEST_ASK_SECS:-}" ]] || SETTINGS_ASK_SECS="${TEST_ASK_SECS}"
               # A clock of its own: each ask takes the next of these seconds.
               [[ -z "${TEST_ANSWERS:-}" ]] || ios_sim_bounded() {
                 local secs="${TEST_ANSWERS%% *}"
                 TEST_ANSWERS="${TEST_ANSWERS#* }"
                 echo "ask $(( $1 / 10 ))x" >> "${FAKE_SIM}/events"
                 (( secs < $1 )) || { SECONDS=$(( SECONDS + $1 )); return 124; }
                 SECONDS=$(( SECONDS + secs ))
               }
               "${TEST_CALL:-ios_sim_checkpoint}" "$2" ${TEST_ARG:-}' _ "${BASH_SOURCE[0]}" "${target}" 2>&1)" \
      || rc=$?
    printf '%s\n' "${out}" >> "${out_all}"
    events="$(tr '\n' ';' < "${tmp}/sim/events")"
    [[ "${want_events}" != "ask;"* ]] || events="$(sed 's/xcodebuild [^;]*;/ask;/g' <<<"${events}")"
    if (( rc != want_rc )) || [[ "${events}" != "${want_events}" ]] \
       || { [[ "${want_out}" != - ]] && ! grep -qE -- "${want_out}" <<<"${out}"; }; then
      printf 'SELF-TEST FAIL: %s: rc %s (want %s), events "%s" (want "%s")\n%s\n' \
        "${desc}" "${rc}" "${want_rc}" "${events}" "${want_events}" "${out}" >&2
      fail=1
      return
    fi
    printf '  PASS %s\n' "${desc}"
  }

  # (1) Booted: nothing to do, and the first checkpoint is spent.
  fixture "\"rt.27-2\":[$(dev "${target}" Booted)]"
  check "a Booted simulator passes untouched" 0 "" -
  # (2) …so a later checkpoint that finds it Shutdown never re-boots it: an
  #     app has run on it.
  sed -i.bak 's/"Booted"/"Shutdown"/' "${tmp}/sim/devices.json"
  check "a later checkpoint after an app ran is IOS-SIM-LOST, never re-booted" 1 "" \
    '^::error::IOS-SIM-LOST'

  # (3) THE INCIDENT: Shutdown at the job's first checkpoint. Boot, wait, then
  #     the log config, in that order, and one warning with both diagnostics.
  fixture "\"rt.27-2\":[$(dev "${target}" Shutdown)]"
  echo 5151 > "${tmp}/sim/pids"
  check "a Shutdown simulator at the first checkpoint is re-booted, in order" 0 \
    "boot;bootstatus;log-config log config --subsystem frb_user --mode level:debug,persist:debug;" \
    "^::warning::IOS-SIM-INFRA: .*'Shutdown'.*service restarted since boot: yes; host memory free: 41%"
  # (4) …and only once per job: the next checkpoint finds it handed.
  check "the re-boot is spent: a later Shutdown is IOS-SIM-LOST" 1 \
    "boot;bootstatus;log-config log config --subsystem frb_user --mode level:debug,persist:debug;" '^::error::IOS-SIM-LOST'

  # (5) A re-boot that does not come back is IOS-SIM-INFRA, rc 3, and spends
  #     the first checkpoint without handing the device over.
  fixture "\"rt.27-2\":[$(dev "${target}" Shutdown)]"
  check "a failed re-boot is IOS-SIM-INFRA" 3 "boot;bootstatus;" \
    '^::error::IOS-SIM-INFRA: .*did not boot again.*service restarted since boot: no' \
    FAKE_BOOT_RC=1 FAKE_BOOTSTATUS_RC=1
  check "after a failed re-boot a later checkpoint is IOS-SIM-INFRA, not booted" 3 \
    "boot;bootstatus;" "^::error::IOS-SIM-INFRA: .*one re-boot was already spent"

  # (6) A HUNG wait is cut at its bound, and nothing it started survives. The
  #     bound may fire before the stub has recorded its PIDs, so an unrecorded
  #     one is not a failure here; (6b) proves the tree kill on a tree known
  #     to exist.
  fixture "\"rt.27-2\":[$(dev "${target}" Shutdown)]"
  check "a hung bootstatus is bounded" 3 "boot;bootstatus;" '^::error::IOS-SIM-INFRA' \
    FAKE_BOOTSTATUS=hang TEST_BOOTSTATUS_SECS=2
  local p stat
  _ios_sim_dead() { # <pid>
    stat="$(ps -o stat= -p "$1" 2>/dev/null || true)"
    [[ -z "${stat}" || "${stat}" == Z* ]]
  }
  for p in "$(cat "${tmp}/sim/stub.pid" 2>/dev/null)" "$(cat "${tmp}/sim/sleep.pid" 2>/dev/null)"; do
    if [[ -n "${p}" ]] && ! _ios_sim_dead "${p}"; then
      echo "SELF-TEST FAIL: a hung bootstatus left a live process behind" >&2
      fail=1
    fi
  done

  # (6b) The tree kill reaches a grandchild. The tree says it exists through a
  #      FIFO before it is killed; the read's ceiling bounds a failure only.
  ran=$(( ran + 1 ))
  local top grandchild=""
  mkfifo "${tmp}/tree-ready"
  exec 3<>"${tmp}/tree-ready"
  bash -c 'sleep 600 & echo "$!" > "$1"; wait' _ "${tmp}/tree-ready" &
  top=$!
  read -r -t 60 -u 3 grandchild || true
  exec 3>&-
  if [[ -z "${grandchild}" ]]; then
    kill -KILL "${top}" 2>/dev/null || true
    wait "${top}" 2>/dev/null || true
    echo "SELF-TEST FAIL: the tree to kill never started" >&2; fail=1
  else
    _ios_sim_kill_tree "${top}"
    wait "${top}" 2>/dev/null || true
    if _ios_sim_dead "${top}" && _ios_sim_dead "${grandchild}"; then
      printf '  PASS the tree kill reaches a grandchild\n'
    else
      echo "SELF-TEST FAIL: the tree kill left a process of the tree alive" >&2; fail=1
      kill -KILL "${grandchild}" 2>/dev/null || true
    fi
  fi

  # (U) A state that could not be read is never judged. At the first
  #     checkpoint the device is handed over without a re-boot, so a later
  #     loss is IOS-SIM-LOST; at a later one, a slow read is not a loss.
  fixture "\"rt.27-2\":[$(dev "${target}" Shutdown)]"
  printf '{"devices":' > "${tmp}/sim/devices.json"
  check "an unparseable state at the first checkpoint proceeds, unjudged" 0 "" \
    '^::warning::IOS-SIM-UNREAD'
  check "a state read that hangs at a later checkpoint proceeds, unjudged" 0 "" \
    '^::warning::IOS-SIM-UNREAD' FAKE_LIST=hang TEST_READ_SECS=1
  printf '{"devices":{"rt.27-2":[%s]}}' "$(dev "${target}" Shutdown)" > "${tmp}/sim/devices.json"
  check "after an unread first checkpoint a later loss is IOS-SIM-LOST" 1 "" \
    '^::error::IOS-SIM-LOST'

  # (7) A device CoreSimulator no longer lists cannot be booted: rc 3.
  fixture "\"rt.27-2\":[$(dev "${other}" Booted)]"
  check "an absent device is IOS-SIM-INFRA" 3 "" '^::error::IOS-SIM-INFRA: .*no longer'

  # (8) The parse picks the target among several runtimes and devices.
  fixture "\"rt.27-0\":[$(dev "${other}" Booted)],\"rt.27-2\":[$(dev "${other}" Booted),$(dev "${target}" Shutting\ Down)]"
  ran=$(( ran + 1 ))
  local got
  got="$(FAKE_SIM="${tmp}/sim" PATH="${tmp}/bin:${PATH}" ios_sim_state "${target}")"
  if [[ "${got}" != "Shutting Down" ]]; then
    echo "SELF-TEST FAIL: the target's state was read as '${got}'" >&2; fail=1
  else
    printf '  PASS the parse reads the target among several runtimes\n'
  fi

  # (9) The service-restart diagnostic: same PIDs, other PIDs, nothing
  #     recorded at boot, nothing running now.
  ran=$(( ran + 1 ))
  local spec want case_pids case_rec results=""
  for spec in 'no|4242|4242' 'yes|5151|4242' 'unknown|4242|' 'unknown||4242'; do
    IFS='|' read -r want case_pids case_rec <<<"${spec}"
    echo "${case_rec}" > "${tmp}/sim/pids"
    FAKE_SIM="${tmp}/sim" PATH="${tmp}/bin:${PATH}" ios_sim_service_pids > "${tmp}/state/service-pids"
    echo "${case_pids}" > "${tmp}/sim/pids"
    got="$(FAKE_SIM="${tmp}/sim" PATH="${tmp}/bin:${PATH}" HAVEN_IOS_SIM_STATE_DIR="${tmp}/state" \
             ios_sim_service_restarted)"
    [[ "${got}" == "${want}" ]] || results="${results} ${spec}->${got}"
  done
  if [[ -n "${results}" ]]; then
    echo "SELF-TEST FAIL: the service-restart diagnostic misread:${results}" >&2; fail=1
  else
    printf '  PASS the service-restart diagnostic reads yes, no and unknown\n'
  fi

  # (10) boot-ios-sim.sh's reset: fresh, owner-only, the PIDs recorded.
  ran=$(( ran + 1 ))
  mkdir -p "${tmp}/state"; echo handed > "${tmp}/state/first-checkpoint"
  echo 4242 > "${tmp}/sim/pids"
  FAKE_SIM="${tmp}/sim" PATH="${tmp}/bin:${PATH}" HAVEN_IOS_SIM_STATE_DIR="${tmp}/state" \
    ios_sim_state_reset
  if [[ -e "${tmp}/state/first-checkpoint" || "$(cat "${tmp}/state/service-pids")" != "4242 " ]] \
     || [[ "$(ls -ld "${tmp}/state" | cut -c1-10)" != drwx------ ]]; then
    echo "SELF-TEST FAIL: the state reset left a stale checkpoint, lost the PIDs" \
         "or is not owner-only" >&2
    fail=1
  else
    printf '  PASS the state reset is fresh, owner-only and records the service\n'
  fi

  # (11) The price covers every bound on the re-boot path, one 1 s poll tick
  #      of overrun each (read, two probes, boot, wait, log config).
  ran=$(( ran + 1 ))
  local sum=$(( SIM_CKPT_READ_SECS + 2 * SIM_CKPT_PROBE_SECS + SIM_CKPT_BOOT_SECS \
                + SIM_CKPT_BOOTSTATUS_SECS + SIM_CKPT_LOG_CONFIG_SECS + 6 ))
  if (( sum > SIM_CKPT_PRICE_SECS )); then
    echo "SELF-TEST FAIL: the re-boot path can take ${sum}s, over its price of" \
         "${SIM_CKPT_PRICE_SECS}s; raise the price and the lanes' overhead together" >&2
    fail=1
  else
    printf '  PASS the re-boot path (%ss) fits its price (%ss)\n' "${sum}" "${SIM_CKPT_PRICE_SECS}"
  fi

  # (B) The lane boundary of a batch. Booted: the next lane has a first
  #     checkpoint of its own, so a simulator lost before its app is re-booted.
  local reboot="boot;bootstatus;log-config log config --subsystem frb_user --mode level:debug,persist:debug;"
  fixture "\"rt.27-2\":[$(dev "${target}" Booted)]"
  echo handed > "${tmp}/state/first-checkpoint"
  check "a lane that leaves the simulator Booted hands the next one a first checkpoint" 0 "" - \
    TEST_CALL=ios_sim_lane_boundary TEST_ARG=driven
  sed -i.bak 's/"Booted"/"Shutdown"/' "${tmp}/sim/devices.json"
  check "…so a loss before the next lane's app is re-booted, not LOST" 0 "${reboot}" \
    '^::warning::IOS-SIM-INFRA'
  # A loss at the lane's end is that lane's, and booted again for the next.
  fixture "\"rt.27-2\":[$(dev "${target}" Shutdown)]"
  echo handed > "${tmp}/state/first-checkpoint"
  check "a simulator lost by a lane reds that lane and is booted for the next" 1 "${reboot}" \
    "^::error::IOS-SIM-LOST: .*'Shutdown'.*this lane's" TEST_CALL=ios_sim_lane_boundary TEST_ARG=driven
  fixture "\"rt.27-2\":[$(dev "${target}" Shutdown)]"
  check "one that cannot be booted again ends the batch" 3 "boot;bootstatus;" \
    '^::error::IOS-SIM-INFRA: .*no further lane' TEST_CALL=ios_sim_lane_boundary TEST_ARG=driven \
    FAKE_BOOTSTATUS_RC=1
  # A lane that ran no app on it is not charged with it.
  fixture "\"rt.27-2\":[$(dev "${target}" Shutdown)]"
  check "a loss in a lane that ran no app is not that lane's, and is booted for the next" 0 "${reboot}" \
    '^::warning::IOS-SIM-INFRA: .*not this lane' TEST_CALL=ios_sim_lane_boundary TEST_ARG=idle
  fixture "\"rt.27-2\":[$(dev "${target}" Shutdown)]"
  check "…and one that cannot be booted again still ends the batch" 3 "boot;bootstatus;" \
    '^::error::IOS-SIM-INFRA: .*no further lane' TEST_CALL=ios_sim_lane_boundary TEST_ARG=idle \
    FAKE_BOOTSTATUS_RC=1
  # Not read: the marker stays, or a later re-boot would hide this lane's loss.
  fixture "\"rt.27-2\":[$(dev "${target}" Booted)]"
  echo handed > "${tmp}/state/first-checkpoint"
  printf '{"devices":' > "${tmp}/sim/devices.json"
  check "an unread boundary keeps the checkpoint spent" 0 "" '^::warning::IOS-SIM-UNREAD' \
    TEST_CALL=ios_sim_lane_boundary TEST_ARG=driven
  if [[ "$(cat "${tmp}/state/first-checkpoint" 2>/dev/null)" != handed ]]; then
    echo "SELF-TEST FAIL: an unread boundary gave the next lane a re-boot" >&2; fail=1
  fi

  # (12) No line any checkpoint printed names a device (Security Rule 15).
  ran=$(( ran + 1 ))
  if grep -qiE '[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}' "${out_all}"; then
    echo "SELF-TEST FAIL: a checkpoint printed a UDID" >&2; fail=1
  else
    printf '  PASS no checkpoint output names a device\n'
  fi

  # (S) The build settings. One ask, in Flutter's words, when it is quick.
  local haven
  haven="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../../haven" && pwd)"
  fixture "\"rt.27-2\":[$(dev "${target}" Booted)]"
  check "a host that answers is asked once, as Flutter will ask" 0 \
    "xcodebuild -clonedSourcePackagesDirPath ${haven}/build/ios/SourcePackages -skipPackagePluginValidation -skipPackageSignatureValidation -project ${haven}/ios/Runner.xcodeproj -scheme Runner -configuration Debug -sdk iphonesimulator -destination generic/platform=iOS Simulator -showBuildSettings BUILD_DIR=${haven}/build/ios;" \
    '^Xcode build settings: exit 0 after [0-9]+ s \(host load [0-9]' TEST_CALL=ios_wait_build_settings
  : > "${tmp}/sim/events"
  check "and with the architecture the lane builds, when it names one" 0 \
    "xcodebuild -clonedSourcePackagesDirPath ${haven}/build/ios/SourcePackages -skipPackagePluginValidation -skipPackageSignatureValidation -project ${haven}/ios/Runner.xcodeproj -scheme Runner -configuration Debug -sdk iphonesimulator -destination generic/platform=iOS Simulator -showBuildSettings BUILD_DIR=${haven}/build/ios ARCHS=arm64;" \
    '^Xcode build settings: exit 0' TEST_CALL=ios_wait_build_settings FLUTTER_XCODE_ARCHS=arm64
  : > "${tmp}/sim/events"
  check "a slow answer is not cut at Flutter's 60 s, and another is asked for" 0 "ask 12x;ask 12x;" \
    '^Xcode build settings: exit 0 after 1[0-2] s' TEST_CALL=ios_wait_build_settings TEST_ANSWERS="100 10 "
  : > "${tmp}/sim/events"
  check "a host that answers only slowly is left to Flutter, with a warning" 0 \
    "ask 12x;ask 12x;ask 12x;ask 11x;ask 1x;" '^::warning::Xcode answers .* not yet within 45 s' \
    TEST_CALL=ios_wait_build_settings TEST_ANSWERS="100 100 100 100 100 "
  : > "${tmp}/sim/events"
  check "a refused query is Flutter's to report" 0 "ask;" '^::warning::Xcode refused .*exit 65' \
    TEST_CALL=ios_wait_build_settings FAKE_ASK=65
  : > "${tmp}/sim/events"
  check "a host that never answers is asked to the end, and left to Flutter with a warning" 0 \
    "ask 12x;ask 12x;ask 12x;ask 5x;" '^::warning::Xcode has not answered .* once in 415 s .*overloaded runner, not the change' \
    TEST_CALL=ios_wait_build_settings TEST_ANSWERS="999 999 999 999 "
  : > "${tmp}/sim/events"
  check "a question that hangs is cut and asked again" 0 "ask;ask;" '^Xcode build settings: exit 0' \
    TEST_CALL=ios_wait_build_settings TEST_ASK_SECS=5 FAKE_ASK=hang-once
  # The step both run in has 15 minutes; the slowest boot measured took 480 s.
  ran=$(( ran + 1 ))
  if (( SETTINGS_WAIT_SECS + 480 > 900 || SETTINGS_QUICK_SECS >= 60 )); then
    echo "SELF-TEST FAIL: the wait for the build settings does not fit the boot step," \
         "or calls an answer quick that Flutter would cut" >&2; fail=1
  else
    printf '  PASS the wait fits beside the slowest boot, and quick is quicker than Flutter needs\n'
  fi

  if (( ran != SIM_CKPT_SELF_TEST_FIXTURES )); then
    echo "SELF-TEST FAIL: ran ${ran} fixtures, expected ${SIM_CKPT_SELF_TEST_FIXTURES}" >&2
    fail=1
  fi
  if (( fail )); then echo "ios-sim-lib.sh --self-test: FAILED" >&2; return 1; fi
  echo "ios-sim-lib.sh --self-test: all ${ran} fixtures passed"
}

if [[ "${BASH_SOURCE[0]}" == "${0}" ]]; then
  set -euo pipefail
  if [[ "${1:-}" == "--self-test" ]]; then
    ios_sim_lib_self_test
    exit $?
  fi
  echo "ios-sim-lib.sh is a sourced library; pass --self-test to verify it." >&2
  exit 2
fi
