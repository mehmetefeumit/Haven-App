#!/usr/bin/env bash
#
# The one entry point of .github/workflows/e2e-ios-batches.yml: a batch of iOS
# lanes, one after another, on one simulator and one warm build of the app
# (docs/CI_RESTRUCTURE_PLAN.md Appendix B, §8.12).
#
# A batch and its lanes are the `ios_batches` of tooling/e2e/lanes.json. This
# script only sequences existing scripts: a lane's drive is the runner every
# iOS lane uses (run-ios-sim-scenario.sh), its oracles are the Android lanes'
# (wire-oracles-lib.sh), its scan is scan-logs.sh.
#
#   plan <batch>             the slots' lane ids and caps, for GITHUB_OUTPUT
#   prebuild <batch>         the one cold build, before the first lane
#   attempt <lane> <udid>    one attempt of a lane. The lane's first one resets
#                            the simulator and the host first, and drives
#                            nothing unless every step of it is proven done
#   stop                     the lane's relays and recorder
#   finish <lane> <outcome>  the lane's oracles, its window of the simulator's
#                            log, the scan, the staging, and its result; <lane>
#                            is empty for a slot the batch does not use
#   verdict <batch>          the table of results; red if any lane is not a pass
#   render <file>            the workflow as the batches run, for the guards
#                            (scripts/ci/lib/lane_render.sh)
#   --self-test              hermetic: a stubbed simulator and stubbed runners,
#                            against the workflow whose lanes these are
#
# ## Results
#
#   pass       the drive, every oracle and the scan
#   product    the app failed, or broke a privacy rule, or lost the simulator
#   infra      the runner's own IOS-SIM-INFRA verdict
#   harness    the lane was set up wrong
#   unproven   nothing was shown either way: the reset before the lane could not
#              be proven done, the app never started a test (the one stall that
#              is retried, twice), or an instrument could not see
#   not-run    its step never ran, or the simulator could not be booted again
#
# Every one but `pass` is red; the word only says where to look.
#
# Nothing here prints the simulator's UDID (Security Rule 15); the self-test
# asserts it. Written for bash 3.2, the Macs' /bin/bash, with no GNU-only flag.

set -euo pipefail

BATCH_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="${HAVEN_LANE_REPO_ROOT:-$(cd "${BATCH_DIR}/../../.." && pwd)}"
MANIFEST="${REPO_ROOT}/tooling/e2e/lanes.json"
WORKFLOW_REL=.github/workflows/e2e-ios-batches.yml
PINNED_IDS_FILE="${REPO_ROOT}/scripts/ci/check_all_jobs_passed.sh"
STATE="${RUNNER_TEMP:-/tmp}/ios-batch"
# The one directory the workflow uploads: what `finish` staged, by lane.
OUT="${RUNNER_TEMP:-/tmp}/lanes"
# Where the runners and servers leave their fixed-name files.
HOST_TMP=/tmp
readonly BUNDLE_ID=com.oblivioustech.haven
readonly SLOTS=3
# GitHub's own limit on a job.
readonly MAX_JOB_CAP=360
# Two attempts and what surrounds them: the arithmetic every iOS lane's step
# cap already followed.
readonly STEP_CAP_OVER_ATTEMPTS=5
# The relays (7777, 7778 gated) and the recorder's listens.
readonly LANE_PORTS="7777 7778 7788 7789 7790 7791 7792"
readonly SIM_LOG_FULL_CAP_BYTES=67108864
# Wall-clock bounds, in seconds. A simulator that stopped answering must cost a
# lane its verdict, not the job. The self-test's copy of this file has its own
# HOST_TMP and shorter waits.
RESET_SECS=30
GONE_SECS=10
LOG_SECS=180
ORACLE_SECS=60

# shellcheck source=tooling/e2e/ci/ios-sim-lib.sh
source "${BATCH_DIR}/ios-sim-lib.sh"
# shellcheck source=tooling/e2e/ci/ios-flake-lib.sh
source "${BATCH_DIR}/ios-flake-lib.sh"
# shellcheck source=tooling/e2e/ci/wire-oracles-lib.sh
source "${BATCH_DIR}/wire-oracles-lib.sh"
WIRE_RUN_DIR="${HOST_TMP}"
DRIVE_LOG="${HOST_TMP}/flutter-ios-test.log"

die() { echo "ios-batch.sh: $*" >&2; exit 2; }

oracle_bounded() { ios_sim_bounded "${ORACLE_SECS}" "$@"; }

# ---------------------------------------------------------------------------
# The manifest
# ---------------------------------------------------------------------------

lane_of() {
  local row
  row="$(jq -c --arg id "$1" '.ios_batches[].lanes[] | select(.id == $id)' "${MANIFEST}")"
  [[ -n "${row}" ]] || die "no iOS lane '$1' in the manifest"
  echo "${row}"
}
lanes_of() { jq -r --arg b "$1" '.ios_batches[] | select(.id == $b) | .lanes[].id' "${MANIFEST}"; }
field() { jq -r ".$2" <<<"$1"; }
has_recorder() { [[ "$(field "$1" recorder)" == true ]]; }
step_cap_of() { echo $(( 2 * $(field "$1" attempt_min) + STEP_CAP_OVER_ATTEMPTS )); }
# The name run-ios-sim-scenario.sh keeps a scenario's transcript under.
transcript_of() {
  local slug
  slug="$(field "$1" scenario)"; slug="${slug##*/}"
  echo "flutter-ios-test.${slug%.dart}.log"
}

# callers — every `<workflow> <batch> <job_cap>` that calls the batch workflow;
# `?` for an input that is not written beside the call.
callers() {
  local f
  for f in "${REPO_ROOT}"/.github/workflows/*.yml; do
    awk -v f="${f##*/}" -v call="uses: ./${WORKFLOW_REL}" '
      function out() { if (on) print f, (b == "" ? "?" : b), (c == "" ? "?" : c); on = 0; b = c = "" }
      /^  [A-Za-z0-9_-]+:/ { out() }
      /^[[:space:]]*#/ { next }
      index($0, call) { on = 1 }
      on && $1 == "batch:" { b = $2 }
      on && $1 == "job_cap:" { c = $2 }
      END { out() }' "${f}"
  done
}

# validate — every rule a batch must meet, one line per violation.
validate() {
  local id scenario got want wf batch cap
  jq -r --argjson slots "${SLOTS}" '
    def err(id; msg): "\(id): \(msg)";
    # The prefix tells these ids from the Android rows in the lists both share.
    def idre: "^ios(-[a-z0-9]+)+$";
    if (.ios_batches | type) != "array" or (.ios_batches | length) == 0 then "manifest: no ios_batches"
    else
      ([.lanes[].id, .ios_batches[].id, .ios_batches[].lanes[].id] | group_by(.) | map(select(length > 1)) | .[] | "manifest: duplicate id \(.[0])"),
      (.ios_batches[] | (.id // "?") as $b |
        (if ($b | test(idre) | not) then err($b; "bad id") else empty end),
        (if (.why // "") == "" then err($b; "no why") else empty end),
        (if (keys - ["id", "why", "lanes"] | length) > 0 then err($b; "unknown field") else empty end),
        (if (.lanes | length) < 1 or (.lanes | length) > $slots then err($b; "a batch holds 1 to \($slots) lanes, the workflow\u0027s slots") else empty end),
        (.lanes[] | (.id // "?") as $id |
          (if ($id | test(idre) | not) then err($id; "bad id") else empty end),
          (if (.why // "") == "" then err($id; "no why") else empty end),
          (if (.scenario // "" | test("^integration_test/[A-Za-z0-9_/]+\\.dart$") | not) then err($id; "scenario must be integration_test/….dart") else empty end),
          (if (.recorder | type) != "boolean" then err($id; "recorder must be true or false") else empty end),
          (if (.attempt_min | type) != "number" or .attempt_min < 1 or (.attempt_min | floor) != .attempt_min then err($id; "attempt_min must be a positive integer") else empty end),
          (if has("drive_floor") and (.drive_floor | IN(1, 2, 3, 4) | not) then err($id; "drive_floor must be 1 to 4, the lines every iOS transcript has") else empty end),
          (if (.env | type) != "object" then err($id; "env must be an object")
           else
             (if (.env.HAVEN_LIVE_SYNC // "" | tostring | test("^(true|false)$") | not) then err($id; "env must declare HAVEN_LIVE_SYNC as true or false") else empty end),
             (.env | to_entries[] |
               (if (.key | test("^HAVEN_(E2E_[A-Z0-9_]+|LIVE_SYNC)$") | not) then err($id; "env key \(.key) is not a define of the app: the scan, the recorder and the paths are this script\u0027s own") else empty end),
               (if (.value | type) != "string" or (.value | test("^[A-Za-z0-9:/.,_-]+$") | not) then err($id; "env \(.key) must be a plain one-line string")
                elif (.value | contains("://")) and (.value | split(",") | all(test("^(ws|http)://(localhost|127\\.0\\.0\\.1):[0-9]{2,5}$")) | not) then err($id; "env \(.key) names an address that is not loopback: no lane may reach a public host")
                else empty end))
           end),
          (if (keys - ["id", "why", "scenario", "env", "recorder", "drive_floor", "attempt_min"] | length) > 0 then err($id; "unknown field") else empty end)))
    end' "${MANIFEST}" 2>/dev/null || echo "manifest: ios_batches does not parse"
  while IFS=$'\t' read -r id scenario; do
    [[ -f "${REPO_ROOT}/haven/${scenario}" ]] || echo "${id}: haven/${scenario} does not exist"
  done < <(jq -r '.ios_batches[]?.lanes[]? | "\(.id)\t\(.scenario)"' "${MANIFEST}" 2>/dev/null)

  got="$(jq -r '.ios_batches[]?.lanes[]?.id' "${MANIFEST}" 2>/dev/null | LC_ALL=C sort | tr '\n' ' ')"
  want="$(sed -n 's/^readonly PINNED_IOS_LANE_IDS="\([^"]*\)"$/\1/p' "${PINNED_IDS_FILE}" | tr ' ' '\n' | LC_ALL=C sort | tr '\n' ' ')"
  [[ -n "${want}" && "${got}" == "${want}" ]] \
    || echo "manifest: iOS lane ids (${got% }) differ from PINNED_IOS_LANE_IDS in check_all_jobs_passed.sh (${want% })"

  got="$(callers)"
  while read -r wf batch cap; do
    [[ -n "${wf}" ]] || continue
    [[ -n "$(lanes_of "${batch}" 2>/dev/null)" ]] || echo "${wf}: calls the batch '${batch}', which the manifest does not hold"
    [[ "${cap}" =~ ^[0-9]+$ ]] && (( cap <= MAX_JOB_CAP )) || echo "${wf}: job_cap '${cap}' for ${batch} is not a number up to ${MAX_JOB_CAP}"
  done <<<"${got}"
  while IFS= read -r id; do
    [[ "$(awk -v b="${id}" '$2 == b { print $3 }' <<<"${got}" | sort -u | grep -c .)" == 1 ]] \
      || echo "${id}: no workflow runs it, or two disagree on its job_cap"
  done < <(jq -r '.ios_batches[]?.id' "${MANIFEST}" 2>/dev/null)
}

require_valid() {
  local problems
  command -v jq >/dev/null || die "jq is not on this machine; the manifest cannot be read"
  problems="$(validate)"
  [[ -z "${problems}" ]] || { printf 'ios-batch.sh: %s\n' "${problems}" >&2; die "the iOS batches do not validate"; }
}

# ---------------------------------------------------------------------------
# What a lane runs: one text for the run and for `render`.
# ---------------------------------------------------------------------------

# lane_env <row> <sentinel> — a lane's environment, as KEY=value lines.
lane_env() {
  jq -r '.env | to_entries[] | "\(.key)=\(.value)"' <<<"$1"
  echo HAVEN_LOGSCAN=true
  if has_recorder "$1"; then
    echo HAVEN_LOGSCAN_PROFILE=proxy
    echo "HAVEN_WIRE_SENTINEL=$2"
  else
    echo HAVEN_LOGSCAN_PROFILE=host
  fi
  jq -r '.drive_floor // empty | "HAVEN_LOGSCAN_DRIVE_FLOOR=\(.)"' <<<"$1"
}
export_lane_env() { # <row> <lane's state dir>
  local line
  while IFS= read -r line; do export "${line?}"; done < <(lane_env "$1" "$(cat "$2/sentinel" 2>/dev/null || true)")
  # The runner's verdicts, by lane: two lanes drive the same scenario.
  export HAVEN_IOS_RETRY_STATE_DIR="$2/retry"
}

# drive_cmd <row> <udid> — an attempt's command.
drive_cmd() {
  local servers=""
  ! has_recorder "$1" \
    || servers="bash tooling/e2e/ci/start-local-relay.sh 7777 && bash tooling/e2e/ci/start-local-relay.sh 7778 gated && "
  echo "${servers}bash tooling/e2e/ci/rotate-needle-dir.sh && $(! has_recorder "$1" || echo "${WIRE_START} && ")bash tooling/e2e/ci/run-ios-sim-scenario.sh $(field "$1" scenario) $2"
}

stop_cmds() {
  echo "${WIRE_STOP}"
  echo "bash tooling/e2e/ci/stop-local-relay.sh"
  echo "bash tooling/e2e/ci/stop-local-relay.sh gated"
}

prebuild_cmd() { # <row>
  echo "HAVEN_LIVE_SYNC=$(jq -r '.env.HAVEN_LIVE_SYNC' <<<"$1") bash tooling/e2e/ci/prebuild-ios-app.sh $(field "$1" scenario)"
}

# scan_cmd <row> — the scan of what a lane staged, each file under its class.
# The recorder's summary is named only when there is one.
scan_cmd() {
  local s='${STAGE}'
  echo "bash tooling/e2e/ci/scan-logs.sh --manifest-dir /tmp/haven-soak/needles" \
    "--sink ios=${s}/sim-unified.log,${s}/sim-unified-full.log --sink drive=${s}/$(transcript_of "$1")" \
    "$(! has_recorder "$1" || echo "--sink relay=${s}/relay.log,${s}/relay-gated.log --sink proxy=${s}/wire-proxy.log ")--report \"\${LANE_STATE}/logscan.ndjson\""
}

# ---------------------------------------------------------------------------
# plan, prebuild, stop
# ---------------------------------------------------------------------------

cmd_plan() { # <batch>
  local n=0 id row
  require_valid
  [[ -n "$(lanes_of "$1")" ]] || die "no batch '$1' in the manifest"
  while IFS= read -r id; do
    n=$(( n + 1 ))
    row="$(lane_of "${id}")"
    printf 'lane%s=%s\nlane%s_attempt=%s\nlane%s_step_cap=%s\n' \
      "${n}" "${id}" "${n}" "$(field "${row}" attempt_min)" "${n}" "$(step_cap_of "${row}")"
  done < <(lanes_of "$1")
  # An unused slot's caps are numbers all the same: nothing may ever evaluate
  # an empty one.
  while (( n < SLOTS )); do
    n=$(( n + 1 ))
    printf 'lane%s=\nlane%s_attempt=1\nlane%s_step_cap=1\n' "${n}" "${n}" "${n}"
  done
}

cmd_prebuild() { # <batch>
  require_valid
  cd "${REPO_ROOT}"
  bash -c "$(prebuild_cmd "$(lane_of "$(lanes_of "$1" | head -n 1)")")"
}

cmd_stop() {
  cd "${REPO_ROOT}"
  bash -c "$(stop_cmds)"
}

# ---------------------------------------------------------------------------
# The reset between lanes
# ---------------------------------------------------------------------------

# said <what> <rc> — a reset step's one line, in fixed words, so that a first
# run on a new Xcode says which command did not do what it is documented to do.
said() {
  case "$2" in
    0) echo "reset: $1: done" ;;
    124) echo "reset: $1: could not tell (no answer in time)"; return 1 ;;
    *) echo "reset: $1: refused (exit $2)"; return 1 ;;
  esac
}
# sim_step <what> <simctl args...>
sim_step() {
  local what="$1" rc=0
  shift
  ios_sim_bounded "${RESET_SECS}" xcrun simctl "$@" >/dev/null 2>&1 || rc=$?
  said "${what}" "${rc}"
}

# remove_app <udid> — ends Haven and the Settings app, and removes Haven with
# its container. Their codes decide nothing: an app that is not running or not
# installed is refused too. app_gone is what proves it.
remove_app() {
  sim_step "Haven ended (refused: it was not running)" terminate "$1" "${BUNDLE_ID}" || true
  sim_step "Settings ended (refused: it was not running)" terminate "$1" com.apple.Preferences || true
  sim_step "Haven removed (refused: it may not have been installed)" uninstall "$1" "${BUNDLE_ID}" || true
}

# app_gone <udid> — the simulator lists its apps, and Haven is not one. Asked
# until GONE_SECS, since the list may outlast an uninstall by a moment; a list
# without the Settings app is no list.
app_gone() {
  local apps="${STATE}/apps" deadline=$(( SECONDS + GONE_SECS )) listed=0
  while :; do
    listed=0
    if ios_sim_bounded "${RESET_SECS}" xcrun simctl listapps "$1" >"${apps}" 2>/dev/null \
       && grep -qF '"com.apple.Preferences"' "${apps}"; then
      listed=1
      grep -qF "\"${BUNDLE_ID}\"" "${apps}" || { said "Haven and its container gone" 0; return; }
    fi
    (( SECONDS < deadline )) || break
    sleep 1
  done
  if (( listed )); then
    echo "reset: Haven and its container gone: refused (still listed)"
  else
    echo "reset: Haven and its container gone: could not tell (the simulator does not list its apps)"
  fi
  return 1
}

# ports_closed — no server of the lane before still listens.
ports_closed() {
  local port open deadline=$(( SECONDS + GONE_SECS ))
  command -v nc >/dev/null || { echo "reset: the last lane's servers gone: could not tell (no nc)"; return 1; }
  while :; do
    open=0
    for port in ${LANE_PORTS}; do ! nc -z 127.0.0.1 "${port}" >/dev/null 2>&1 || open=1; done
    (( open )) || { said "the last lane's servers gone" 0; return; }
    (( SECONDS < deadline )) || break
    sleep 1
  done
  echo "reset: the last lane's servers gone: refused (a port still answers)"
  return 1
}

# host_files_gone — the transcripts, the relays' and the recorder's logs, the
# journal and the needles of the lane before.
host_files_gone() {
  local left
  rm -rf "${HOST_TMP:?}"/flutter-ios-test.* "${HOST_TMP:?}"/haven-local-relay* \
    "${HOST_TMP:?}"/haven-wire-* "${HOST_TMP:?}"/ios-logscan \
    "${HOST_TMP:?}"/haven-soak/needles/* 2>/dev/null || true
  left="$(find "${HOST_TMP}/" -maxdepth 1 \( -name 'flutter-ios-test.*' -o -name 'haven-local-relay*' \
      -o -name 'haven-wire-*' -o -name ios-logscan \) 2>/dev/null | wc -l)$(
    find "${HOST_TMP}/haven-soak/needles" -type f 2>/dev/null | wc -l)"
  if [[ "${left//[[:space:]]/}" == 00 ]]; then said "the last lane's logs, journal and needles gone" 0; return; fi
  echo "reset: the last lane's logs, journal and needles gone: refused (some are still there)"
  return 1
}

# lane_reset <udid> — leaves nothing of the lane before; 0 only when every step
# is proven done. All of them run, so one log shows all that is wrong.
#
# It removes the app and never installs one. The lane's own `flutter test`
# installs next, after the runner's own uninstall, and that is where the launch
# failure docs/E2E_TROUBLESHOOTING.md describes for a first launch right after
# an install could show: as the runner's launch stall, retried once as before.
lane_reset() {
  local ok=0
  ports_closed || ok=1
  host_files_gone || ok=1
  remove_app "$1"
  app_gone "$1" || ok=1
  sim_step "the keychain emptied" keychain "$1" reset || ok=1
  sim_step "every app's permissions reset" privacy "$1" reset all || ok=1
  sim_step "the simulated location cleared" location "$1" clear || ok=1
  case "$(ios_sim_state "$1")" in
    Booted) said "the simulator is Booted" 0 ;;
    unknown) echo "reset: the simulator is Booted: could not tell (its state was not read)"; ok=1 ;;
    *) echo "reset: the simulator is Booted: refused (it is not)"; ok=1 ;;
  esac
  return "${ok}"
}

# ---------------------------------------------------------------------------
# attempt
# ---------------------------------------------------------------------------

cmd_attempt() { # <lane> <udid>
  local row dir="${STATE}/$1" rc=0
  row="$(lane_of "$1")"
  [[ -n "$2" ]] || die "no simulator to drive"
  mkdir -p -m 0700 "${dir}/retry"
  rm -f "${dir}/drive.rc"
  if [[ -f "${STATE}/sim.down" ]]; then
    echo "::error::lane $1 is not run: the simulator could not be booted again after an earlier lane."
    exit 3
  fi
  # Once per lane. A second attempt never repeats it: a reset that was not
  # proven, or was cut off, is a reason to stop and not one to try again.
  if [[ ! -f "${dir}/reset" ]]; then
    echo begun > "${dir}/reset"
    # The simulator's name, for `finish`; a file only the job reads.
    echo "$2" > "${dir}/udid"
    if lane_reset "$2"; then
      echo "HAVEN_WIRE_SENTINEL:$(openssl rand -hex 16)" > "${dir}/sentinel"
      date '+%Y-%m-%d %H:%M:%S' > "${dir}/start"
      echo proven > "${dir}/reset"
    fi
  fi
  if [[ "$(cat "${dir}/reset")" != proven ]]; then
    echo "::error::lane $1 is not driven: the reset before it was not proven done (the \`reset:\` lines say which step), so it could not be told from the lane before."
    exit 3
  fi
  export_lane_env "${row}" "${dir}"
  cd "${REPO_ROOT}"
  bash -c "$(drive_cmd "${row}" '"$1"')" _ "$2" || rc=$?
  echo "${rc}" > "${dir}/drive.rc"
  exit "${rc}"
}

# ---------------------------------------------------------------------------
# finish
# ---------------------------------------------------------------------------

# run_lane_oracles <row> <passed> — the recorder's own account on every drive,
# its journal's oracles on one that passed.
run_lane_oracles() {
  local name rc worst=0
  has_recorder "$1" || return 0
  [[ "$2" != 1 ]] || wire_evidence
  for name in ${WIRE_ORACLES}; do
    [[ "${name}" == proxy-sidecar || "$2" == 1 ]] || continue
    rc=0
    run_wire_oracle "${name}" || rc=$?
    worst="$(worse_rc "${worst}" "${rc}")"
  done
  return "${worst}"
}

# in_window <start> <file> — the export has entries, and none is from before
# the lane: a sink that spans two lanes is searched for one lane's needles only.
in_window() {
  awk -v start="$1" '
    /^[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9] [0-9][0-9]:[0-9][0-9]:[0-9][0-9]\.[0-9]+[+-][0-9][0-9][0-9][0-9] / {
      n++; if (substr($0, 1, 19) < start) early = 1
    }
    END { exit !(n && !early) }' "$2"
}

full_export() { # <archive> <start>
  log show --archive "$1" --start "$2" --style syslog 2>/dev/null | tail -c "${SIM_LOG_FULL_CAP_BYTES}"
}

# collect <row> <dir> <stage> — the lane's logs. 3 when the simulator's log is
# not this lane's window alone; that export is then not staged.
collect() {
  local archive="${HOST_TMP}/sim.logarchive" start f rc=0
  start="$(cat "$2/start")"
  rm -rf "${archive:?}"
  ios_sim_bounded "${LOG_SECS}" xcrun simctl spawn "$(cat "$2/udid")" log collect --output "${archive}" >/dev/null 2>&1 || true
  ios_sim_bounded "${LOG_SECS}" log show --archive "${archive}" --start "${start}" --style syslog --info --debug \
    --predicate 'subsystem == "frb_user" OR process == "Runner"' > "$3/sim-unified.log" 2>/dev/null || true
  ios_sim_bounded "${LOG_SECS}" full_export "${archive}" "${start}" > "$3/sim-unified-full.log" || true
  rm -rf "${archive:?}"
  for f in sim-unified.log sim-unified-full.log; do
    if ! in_window "${start}" "$3/${f}"; then
      rm -f "$3/${f}"
      echo "::error::${f} is empty or holds entries from before this lane, so it cannot be judged by this lane's needles; it is not kept."
      rc=3
    fi
  done
  f="$(transcript_of "$1")"
  cp "${HOST_TMP}/${f}" "$3/${f}" 2>/dev/null || cp "${DRIVE_LOG}" "$3/${f}" 2>/dev/null || true
  if has_recorder "$1"; then
    cp "${HOST_TMP}/haven-local-relay.log" "$3/relay.log" 2>/dev/null || true
    cp "${HOST_TMP}/haven-local-relay-gated.log" "$3/relay-gated.log" 2>/dev/null || true
    cp "${HOST_TMP}/haven-wire-proxy.log" "$3/wire-proxy.log" 2>/dev/null || true
    oracle_bounded bash tooling/e2e/ci/summarize-wire-journal.sh "${WIRE_JOURNAL}" "$3/wire-summary.log" || true
  fi
  return "${rc}"
}

# drive_class <row> <dir> <outcome> — what the drive says, by its code and the
# verdict its runner recorded.
drive_class() {
  local rc
  rc="$(cat "$2/drive.rc" 2>/dev/null || echo none)"
  if [[ "$3" == success && "${rc}" == 0 ]]; then echo pass; return; fi
  case "$(ios_retry_verdict_field "$(HAVEN_IOS_RETRY_STATE_DIR="$2/retry" ios_retry_verdict_file "$(field "$1" scenario)")" 1)" in
    infrastructure) echo infra ;;
    genuine) echo product ;;
    absent) if [[ "${rc}" == 2 ]]; then echo harness; else echo unproven; fi ;;
    *) echo unproven ;;
  esac
}

cmd_finish() { # <lane> <outcome>
  local row dir="${STATE}/$1" stage class detail oracle_rc=0 scan_rc=0 window_rc=0 bound_rc=0
  local -a summary=()
  if [[ -z "$1" ]]; then echo "this slot holds no lane"; return 0; fi
  row="$(lane_of "$1")"
  mkdir -p -m 0700 "${dir}"
  if [[ -f "${STATE}/sim.down" ]]; then
    class=not-run; detail="infrastructure: the simulator could not be booted again after an earlier lane"
  elif [[ "$2" == skipped || ! -f "${dir}/reset" ]]; then
    class=not-run; detail="its step did not run"
  elif [[ "$(cat "${dir}/reset")" != proven ]]; then
    class=unproven; detail="the reset before it was not proven done, so nothing was driven"
  else
    cd "${REPO_ROOT}"
    export_lane_env "${row}" "${dir}"
    # The oracles' names for the recorder's journal and the relays behind it.
    export WIRE_JOURNAL="${HOST_TMP}/haven-wire-journal.ndjson" WIRE_UPSTREAM=ws://127.0.0.1:7777 WIRE_GATED_UPSTREAM=ws://127.0.0.1:7778
    class="$(drive_class "${row}" "${dir}" "$2")"
    run_lane_oracles "${row}" "$([[ "${class}" != pass ]] || echo 1)" || oracle_rc=$?
    # Before the export, so that nothing of this lane is written after it.
    remove_app "$(cat "${dir}/udid")"
    # Staged beside the upload and moved into it only after the scan, so a cap
    # or a cancel in between leaves nothing to upload.
    stage="${dir}/stage"
    rm -rf "${stage:?}" "${OUT:?}/$1"
    mkdir -p "${stage}" "${OUT}"
    collect "${row}" "${dir}" "${stage}" || window_rc=$?
    [[ ! -f "${stage}/wire-summary.log" ]] || summary=(--sink "diag=${stage}/wire-summary.log")
    STAGE="${stage}" LANE_STATE="${dir}" bash -c "$(scan_cmd "${row}")"' "$@"' _ ${summary[@]+"${summary[@]}"} || scan_rc=$?
    if (( scan_rc == 1 )); then
      rm -rf "${stage:?}"
      mkdir -p "${stage}"
      echo "Logs withheld: the log-privacy gate tripped on them." > "${stage}/LEAK_DETECTED.txt"
    fi
    mv "${stage}" "${OUT}/$1"
    (( scan_rc != 0 )) || scan_rc="${window_rc}"
    rm -f "${HOST_TMP:?}"/haven-soak/needles/*.needles.decl "${HOST_TMP:?}"/haven-soak/needles/*.needles.json "${HOST_TMP:?}"/haven-soak/needles/*.canaries.json
    detail="drive ${class} (rc $(cat "${dir}/drive.rc" 2>/dev/null || echo none)), oracles rc ${oracle_rc}, scan rc ${scan_rc}"
    if (( oracle_rc == 1 || scan_rc == 1 )); then class=product
    elif [[ "${class}" == pass ]] && (( oracle_rc != 0 || scan_rc != 0 )); then class=unproven; fi
  fi
  if [[ -f "${dir}/udid" && ! -f "${STATE}/sim.down" ]]; then
    ios_sim_lane_boundary "$(cat "${dir}/udid")" || bound_rc=$?
    (( bound_rc != 3 )) || : > "${STATE}/sim.down"
    if (( bound_rc != 0 )); then class=product; detail="${detail}; the simulator was lost during it"; fi
  fi
  printf '%s\t%s\n' "${class}" "${detail}" > "${dir}/result"
  echo "lane $1: ${class}: ${detail}"
  [[ "${class}" == pass ]]
}

# ---------------------------------------------------------------------------
# verdict
# ---------------------------------------------------------------------------

cmd_verdict() { # <batch>
  local id class detail red=0 table="| Lane | Result | |
| --- | --- | --- |
"
  [[ -n "$(lanes_of "$1")" ]] || die "no batch '$1' in the manifest"
  while IFS= read -r id; do
    class=""
    IFS=$'\t' read -r class detail 2>/dev/null < "${STATE}/${id}/result" || true
    # A `finish` that was killed, or never ran, recorded nothing.
    if [[ -z "${class}" ]]; then class=not-run; detail="it left no result"; fi
    table="${table}| ${id} | ${class} | ${detail} |
"
    if [[ "${class}" != pass ]]; then
      red=1
      echo "::error title=${id}::${class}: ${detail}"
    fi
  done < <(lanes_of "$1")
  printf '%s' "${table}"
  printf '%s' "${table}" >> "${GITHUB_STEP_SUMMARY:-/dev/null}"
  return "${red}"
}

# ---------------------------------------------------------------------------
# render
# ---------------------------------------------------------------------------

# slot_text <n> and tail_text — what the workflow holds from its first slot to
# its end, but for comments, blank lines and the pins of its actions. Held
# whole, so that no `||`, no `continue-on-error`, no weaker `if:` and no other
# upload path can stand in the file and be missing from what the guards read.
slot_text() {
  sed "s/@N@/$1/g" <<'YAML'
      - name: Lane @N@ — ${{ steps.plan.outputs.lane@N@ }}
        id: lane@N@
        if: ${{ !cancelled() && steps.prebuild.outcome == 'success' && steps.plan.outputs.lane@N@ != '' }}
        timeout-minutes: ${{ fromJSON(steps.plan.outputs.lane@N@_step_cap) }}
        env:
          HAVEN_LANE: ${{ steps.plan.outputs.lane@N@ }}
        uses: nick-fields/retry
        with:
          timeout_minutes: ${{ steps.plan.outputs.lane@N@_attempt }}
          max_attempts: 2
          command: bash tooling/e2e/ci/ios-batch.sh attempt "${HAVEN_LANE}" "${{ steps.sim.outputs.udid }}"
      - name: Lane @N@ — stop its servers
        if: always()
        timeout-minutes: 2
        run: bash tooling/e2e/ci/ios-batch.sh stop
      - name: Lane @N@ — oracles, diagnostics, scan, stage
        if: ${{ !cancelled() && steps.checkout.outcome == 'success' }}
        timeout-minutes: 20
        run: bash tooling/e2e/ci/ios-batch.sh finish "${{ steps.plan.outputs.lane@N@ }}" "${{ steps.lane@N@.outcome }}"
YAML
}
tail_text() {
  cat <<'YAML'
      - name: Upload failure artifacts
        if: failure()
        uses: actions/upload-artifact
        with:
          name: e2e-${{ inputs.batch }}-${{ github.run_id }}-${{ github.run_attempt }}
          path: ${{ runner.temp }}/lanes/
          retention-days: 14
          if-no-files-found: ignore
      - name: Discard needle manifests
        if: always()
        run: rm -f /tmp/haven-soak/needles/*.needles.decl /tmp/haven-soak/needles/*.needles.json /tmp/haven-soak/needles/*.canaries.json
      - name: Batch verdict
        if: always()
        run: bash tooling/e2e/ci/ios-batch.sh verdict "${HAVEN_BATCH}"
YAML
}
readonly PREBUILD_LINE='        run: bash tooling/e2e/ci/ios-batch.sh prebuild "${HAVEN_BATCH}"'

indent() { sed "s/^/$1/"; }

# render_batch <file> <batch> <job cap> — the workflow's one job as that batch
# runs it: its caps, each slot's environment and commands written in, and the
# slots it does not use gone.
render_batch() {
  local file="$1" batch="$2" cap="$3" line n=0 row="" id="" skip=0 blk="          "
  while IFS= read -r line; do
    if [[ "${line}" == "      - name: Lane "[1-9]" — "* ]]; then
      line="${line/\$\{\{ steps.plan.outputs.lane?/@LANE@}"
      n="${line#      - name: Lane }"; n="${n%% *}"
      id="$(lanes_of "${batch}" | sed -n "${n}p")"
      skip=1
      if [[ -n "${id}" ]]; then skip=0; row="$(lane_of "${id}")"; fi
      line="${line/@LANE@ \}\}/${id}}"
    elif [[ "${line}" == "      - name: "* ]]; then
      skip=0
    fi
    (( ! skip )) || continue
    case "${line}" in
      "  batch:") echo "  batch-${batch}:" ;;
      '    timeout-minutes: ${{ inputs.job_cap }}') echo "    timeout-minutes: ${cap}" ;;
      '      HAVEN_BATCH: ${{ inputs.batch }}')
        printf '      HAVEN_BATCH: %s\n      HAVEN_LOGSCAN: "true"\n' "${batch}"
        # What a runner infers from a recorder's exports; the lane without one
        # says `host` in its own step.
        ! jq -e --arg b "${batch}" 'any(.ios_batches[] | select(.id == $b) | .lanes[]; .recorder)' "${MANIFEST}" >/dev/null \
          || echo '      HAVEN_LOGSCAN_PROFILE: proxy' ;;
      "${PREBUILD_LINE}")
        echo "        run: $(prebuild_cmd "$(lane_of "$(lanes_of "${batch}" | head -n 1)")")" ;;
      *"steps.plan.outputs.lane${n} != ''"*) echo "${line/steps.plan.outputs.lane${n}/'${id}'}" ;;
      '        timeout-minutes: ${{ fromJSON('*) echo "        timeout-minutes: $(step_cap_of "${row}")" ;;
      '          timeout_minutes: '*) echo "          timeout_minutes: $(field "${row}" attempt_min)" ;;
      '          HAVEN_LANE: '*)
        lane_env "${row}" "\${{ env.HAVEN_WIRE_SENTINEL }}" | sed -E 's/^([A-Z0-9_]+)=(.*)$/          \1: "\2"/' ;;
      '          command: bash tooling/e2e/ci/ios-batch.sh attempt '*)
        echo "          command: $(drive_cmd "${row}" '${{ steps.sim.outputs.udid }}')" ;;
      '        run: bash tooling/e2e/ci/ios-batch.sh stop')
        echo '        run: |'
        stop_cmds | indent "${blk}" ;;
      '        run: bash tooling/e2e/ci/ios-batch.sh finish '*)
        echo '        run: |'
        echo "${blk}bash tooling/e2e/ci/ios-batch.sh finish \"${id}\" \"\${{ steps.lane${n}.outcome }}\""
        if has_recorder "${row}"; then
          echo "${blk}HAVEN_WIRE_SENTINEL=\"\$(cat \"\${RUNNER_TEMP}/ios-batch/${id}/sentinel\")\""
          for line in ${WIRE_ORACLES}; do wire_oracle_cmd "${line}"; done | indent "${blk}"
        fi
        scan_cmd "${row}" | indent "${blk}" ;;
      *) echo "${line//'${{ inputs.batch }}'/${batch}}" ;;
    esac
  done < <(sed '1,/^jobs:$/d' "${file}")
}

cmd_render() { # <file>
  local out="$1" workflow="${REPO_ROOT}/${WORKFLOW_REL}" n batch cap code first
  require_valid
  [[ -f "${workflow}" ]] || die "${WORKFLOW_REL} does not exist, so no iOS batch can be checked. If it was renamed, rename WORKFLOW_REL with it"
  code="$(grep -vE '^[[:space:]]*(#|$)' "${workflow}" | sed -E 's/^( *uses: [^@ ]+)@.*$/\1/')"
  first="$(grep -n '^      - name: Lane ' <<<"${code}" | head -n 1 | cut -d: -f1 || true)"
  [[ -n "${first}" ]] || die "${WORKFLOW_REL} holds no lane slot"
  if ! diff <(tail -n "+${first}" <<<"${code}") <(for (( n = 1; n <= SLOTS; n++ )); do slot_text "${n}"; done; tail_text) >&2; then
    die "${WORKFLOW_REL}, from its first slot on, is not the text render knows (above); what it shows the guards would not be what runs. Change slot_text or tail_text with it"
  fi
  # Before the slots: one job, its cap from the caller, the build literal.
  code="$(head -n "$(( first - 1 ))" <<<"${code}")"
  [[ "$(grep -cE '^  [A-Za-z0-9_-]+:$' <<<"$(sed '1,/^jobs:$/d' <<<"${code}")")" == 1 ]] || die "${WORKFLOW_REL} must hold one job"
  for n in '  batch:' '    timeout-minutes: ${{ inputs.job_cap }}' '      HAVEN_BATCH: ${{ inputs.batch }}' "${PREBUILD_LINE}"; do
    [[ "$(grep -cxF -- "${n}" <<<"${code}")" == 1 ]] || die "${WORKFLOW_REL} must hold this line once: ${n}"
  done
  ! grep -q 'continue-on-error' <<<"${code}" || die "${WORKFLOW_REL}: a step before the lanes is continue-on-error"
  {
    sed -n '1,/^jobs:$/p' "${workflow}"
    while read -r batch cap; do
      render_batch "${workflow}" "${batch}" "${cap}"
    done < <(callers | cut -d' ' -f2- | sort -u)
  } > "${out}"
  if grep -nE '^[^#]*(steps\.plan\.outputs\.|ios-batch\.sh (attempt|prebuild|stop))' "${out}" >&2 \
     || sed '1,/^jobs:$/d' "${out}" | grep -nE 'inputs\.' >&2; then
    die "render left the lines above unfilled in ${out}"
  fi
}

# ---------------------------------------------------------------------------
# Self-test
# ---------------------------------------------------------------------------

# self_test — the script itself, in a tree of its own, where every simulator,
# server and runner it calls is a stub that notes the call in `calls`.
self_test() {
  local tmp T failures=0 cases=0
  readonly SELF_TEST_CASES=139
  readonly UDID=SIM-UDID-4711
  # Not local: the EXIT trap outlives this function.
  SELF_TEST_TMP="$(mktemp -d)"
  trap 'rm -rf "${SELF_TEST_TMP:?}"' EXIT
  tmp="${SELF_TEST_TMP}"
  T="${tmp}/tree"

  ok() { cases=$(( cases + 1 )); }
  bad() { cases=$(( cases + 1 )); failures=$(( failures + 1 )); echo "self-test FAILED: $*" >&2; }
  # is <what> <want> <got>
  is() {
    if [[ "$2" == "$3" ]]; then ok; else
      bad "$1"; diff <(printf '%s\n' "$2") <(printf '%s\n' "$3") | sed 's/^/       | /' >&2 || true
    fi
  }
  # says <what> <want rc> <text or -> <command...>: its code, and a text in what it prints
  says() {
    local what="$1" want="$2" text="$3" rc=0
    shift 3
    "$@" >"${tmp}/out" 2>&1 || rc=$?
    cat "${tmp}/out" >> "${tmp}/all-output"
    if [[ "${rc}" == "${want}" ]] && { [[ "${text}" == - ]] || grep -qF -- "${text}" "${tmp}/out"; }; then ok; else
      bad "${what}: exit ${rc}, want ${want} saying '${text}'"; sed 's/^/       | /' "${tmp}/out" >&2
    fi
  }

  # The tree: this script and what it sources, the manifest, the workflows.
  mkdir -p "${T}/tooling/e2e/ci" "${T}/.github/workflows" "${T}/scripts/ci" "${T}/haven" "${tmp}/bin"
  # Its name for the world outside, and its longest waits, are the test's.
  sed -e "s|^HOST_TMP=.*|HOST_TMP='${tmp}/host'|" -e 's/^RESET_SECS=.*/RESET_SECS=1/' -e 's/^GONE_SECS=.*/GONE_SECS=1/' \
    "${BATCH_DIR}/ios-batch.sh" > "${T}/tooling/e2e/ci/ios-batch.sh"
  cp "${BATCH_DIR}"/{ios-sim-lib,ios-flake-lib,drive-log-lib,wire-oracles-lib}.sh "${T}/tooling/e2e/ci/"
  cp "${MANIFEST}" "${T}/tooling/e2e/lanes.json"
  cp "${REPO_ROOT}/${WORKFLOW_REL}" "${REPO_ROOT}/.github/workflows/ci.yml" "${T}/.github/workflows/"
  cp "${PINNED_IDS_FILE}" "${T}/scripts/ci/"
  local f
  while IFS= read -r f; do mkdir -p "${T}/haven/$(dirname "${f}")"; : > "${T}/haven/${f}"; done \
    < <(jq -r '.ios_batches[].lanes[].scenario' "${MANIFEST}")
  cp "${T}/tooling/e2e/lanes.json" "${tmp}/lanes.json"
  cp "${T}/${WORKFLOW_REL}" "${tmp}/workflow.yml"

  # Every other script: one line per call, and the code FAKE_RC names for it.
  local stub='#!/usr/bin/env bash
n="${0##*/}"
echo "${n} $*${HAVEN_WIRE_PROXY_ROUTES:+ ${HAVEN_WIRE_PROXY_ROUTES}}" >> "${FAKE_CALLS}"
[[ " ${FAKE_RC:-} " =~ " ${n}="([0-9]+)" " ]] && exit "${BASH_REMATCH[1]}"
exit 0'
  for f in start-local-relay start-wire-proxy stop-local-relay stop-wire-proxy rotate-needle-dir prebuild-ios-app \
           check-proxy-sidecar-summary check-wire-journal check-wire-planes check-wire-correlation; do
    printf '%s\n' "${stub}" > "${T}/tooling/e2e/ci/${f}.sh"
  done
  cat > "${T}/tooling/e2e/ci/summarize-wire-journal.sh" <<'SH'
#!/usr/bin/env bash
echo "summarize-wire-journal.sh ${1##*/}" >> "${FAKE_CALLS}"
echo summary > "$2"
SH
  # The scan cannot judge a file that is not there.
  cat > "${T}/tooling/e2e/ci/scan-logs.sh" <<'SH'
#!/usr/bin/env bash
echo "scan-logs.sh $*" >> "${FAKE_CALLS}"
for a in "$@"; do
  [[ "$a" == *=/* ]] || continue
  for p in $(tr , ' ' <<<"${a#*=}"); do [[ -f "$p" ]] || exit 3; done
done
exit "${FAKE_SCAN:-0}"
SH
  # A drive: what it can see of the lane before, then what it leaves itself.
  cat > "${T}/tooling/e2e/ci/run-ios-sim-scenario.sh" <<'SH'
#!/usr/bin/env bash
echo "run-ios-sim-scenario.sh $*" >> "${FAKE_CALLS}"
env | grep '^HAVEN_' | grep -vE '^HAVEN_(IOS_|LANE_|BATCH)' | LC_ALL=C sort > "${FAKE}/drive-env"
ls "${FAKE}/host" "${FAKE}/host/haven-soak/needles" 2>/dev/null | grep -E '^(flutter-ios|haven-wire|haven-local-relay|ios-logscan|last-)' > "${FAKE}/leftovers"
for f in haven keychain privacy; do [[ ! -e "${FAKE}/sim/$f" ]] || echo "$f" >> "${FAKE}/leftovers"; done
s="${1##*/}"
printf '%s\n' 'wire-journal sentinel acked as 1 conn=c-1' 'announced MLS group id #2' > "${FAKE}/host/flutter-ios-test.log"
cp "${FAKE}/host/flutter-ios-test.log" "${FAKE}/host/flutter-ios-test.${s%.dart}.log"
printf 'aa\nbb\n' > "${FAKE}/host/ids"
echo "${FAKE}/host/ids" > "${FAKE}/host/haven-wire-proxy.mlsgroupidpath"
mkdir -p "${FAKE}/host/haven-soak/needles"
for f in haven-local-relay.log haven-local-relay-gated.log haven-wire-proxy.log haven-wire-journal.ndjson haven-soak/needles/last-run.needles.json; do
  echo x > "${FAKE}/host/$f"
done
touch "${FAKE}/sim/haven" "${FAKE}/sim/keychain" "${FAKE}/sim/privacy"
if [[ -n "${FAKE_LOSE:-}" ]]; then echo Shutdown > "${FAKE}/sim/state"; fi
if [[ -n "${FAKE_WORD:-}" ]]; then
  printf '%s\t1\tr\n' "${FAKE_WORD}" > "${HAVEN_IOS_RETRY_STATE_DIR}/haven-ios-retry-verdict-${1//\//-}"
fi
exit "${FAKE_DRIVE:-0}"
SH
  # The simulator. FAKE_SIM is `<verb>=<code>`, `<verb>=hang` or `listapps=empty`.
  # Every command names the device, as the real one's messages do.
  cat > "${tmp}/bin/xcrun" <<'SH'
#!/usr/bin/env bash
shift
echo "simctl $*" >> "${FAKE_CALLS}"
[[ " ${FAKE_SIM:-} " != *" $1=hang "* ]] || exec /bin/sleep 20
rc=0
[[ " ${FAKE_SIM:-} " =~ " $1="([0-9]+)" " ]] && rc="${BASH_REMATCH[1]}"
if [[ "$1" == list ]]; then
  printf '{"devices":{"r":[{"udid":"%s","state":"%s"}]}}\n' "${FAKE_UDID}" "$(cat "${FAKE}/sim/state")"
  exit "${rc}"
fi
echo "device $2 said something"; echo "device $2 warned" >&2
case "$1" in
  listapps)
    [[ " ${FAKE_SIM:-} " == *" listapps=empty "* ]] || echo '"com.apple.Preferences" = {'
    [[ ! -e "${FAKE}/sim/haven" ]] || echo '"com.oblivioustech.haven" = {' ;;
  uninstall) (( rc )) || rm -f "${FAKE:?}/sim/haven" ;;
  keychain | privacy) (( rc )) || rm -f "${FAKE:?}/sim/$1" ;;
  boot) (( rc )) || echo Booted > "${FAKE}/sim/state" ;;
  spawn) [[ "$*" != *'log collect'* ]] || echo archive > "${*: -1}" ;;
esac
exit "${rc}"
SH
  cat > "${tmp}/bin/log" <<'SH'
#!/usr/bin/env bash
echo "log $*" >> "${FAKE_CALLS}"
[[ "${FAKE_LOG:-}" != empty ]] || exit 0
echo 'Timestamp                       (process)[PID]'
[[ "${FAKE_LOG:-}" != early ]] || echo '2001-01-01 00:00:00.000001+0000  localhost Runner[1]: another lane'
echo "$(date '+%Y-%m-%d %H:%M:%S').000001+0000  localhost Runner[1]: a line"
SH
  printf '%s\n' '#!/usr/bin/env bash' '[[ " ${FAKE_PORTS:-} " == *" ${*: -1} "* ]]' > "${tmp}/bin/nc"
  printf '%s\n' "${stub}" | sed 's|^n=.*|n="${1##*/}"; shift|' > "${tmp}/bin/dart"
  # ios_sim_bounded looks once a second; a stub has answered long before.
  printf '%s\n' '#!/bin/sh' 'exec /bin/sleep 0.02' > "${tmp}/bin/sleep"
  printf '%s\n' '#!/bin/sh' 'echo "System-wide memory free percentage: 40%"' > "${tmp}/bin/memory_pressure"
  chmod +x "${tmp}"/bin/*

  fresh() { # a new job, on a Mac and a simulator that hold another run's things
    rm -rf "${tmp:?}"/{host,sim,rt,sim-state,calls,summary}
    mkdir -p "${tmp}/host/haven-soak/needles" "${tmp}/sim" "${tmp}/rt" "${tmp}/sim-state"
    echo Booted > "${tmp}/sim/state"
    touch "${tmp}/calls" "${tmp}"/sim/{haven,keychain,privacy} "${tmp}"/host/{flutter-ios-test.log,haven-wire-journal.ndjson,haven-local-relay.log} \
      "${tmp}/host/haven-soak/needles/last-run.canaries.json"
    cp "${tmp}/lanes.json" "${T}/tooling/e2e/lanes.json"
    cp "${tmp}/workflow.yml" "${T}/${WORKFLOW_REL}"
  }
  ib() { # ib [VAR=value...] <verb> [args]: the script under test
    local -a v=()
    while [[ "$1" == *=* ]]; do v+=("$1"); shift; done
    env -u HAVEN_LANE_REPO_ROOT PATH="${tmp}/bin:${PATH}" RUNNER_TEMP="${tmp}/rt" HAVEN_IOS_SIM_STATE_DIR="${tmp}/sim-state" \
      GITHUB_STEP_SUMMARY="${tmp}/summary" FAKE="${tmp}" FAKE_CALLS="${tmp}/calls" FAKE_UDID="${UDID}" \
      ${v[@]+"${v[@]}"} bash "${T}/tooling/e2e/ci/ios-batch.sh" "$@"
  }
  # slot <lane> [VAR=value...]: a slot's three steps, as the workflow runs them,
  # its drive attempted once.
  slot() {
    local lane="$1" out=success
    shift
    ib "$@" attempt "${lane}" "${UDID}" >>"${tmp}/all-output" 2>&1 || out=failure
    ib "$@" stop >>"${tmp}/all-output" 2>&1
    ib "$@" finish "${lane}" "${out}"
  }
  quiet() { "$@" >>"${tmp}/all-output" 2>&1 || true; }
  result() { cut -f1 "${tmp}/rt/ios-batch/$1/result" 2>/dev/null || echo none; }
  calls() { grep -E "$1" "${tmp}/calls" || true; }

  # --- 1. the manifest ---------------------------------------------------------
  fresh
  says "the committed manifest validates" 0 "lane1=ios-core-poll" ib plan ios-core
  is "the plan's caps, two attempts and what surrounds them" "$(printf 'lane%s\n' 1_attempt=30 1_step_cap=65 2_attempt=20 2_step_cap=45 3_attempt=45 3_step_cap=95)" \
    "$(grep _ "${tmp}/out")"
  local label mutation want
  while IFS='|' read -r label want mutation; do
    fresh
    jq "${mutation}" "${tmp}/lanes.json" > "${T}/tooling/e2e/lanes.json"
    says "refused: ${label}" 2 "${want}" ib plan ios-core
  done <<'ROWS'
no batches|no ios_batches|del(.ios_batches)
a batch of four lanes|holds 1 to 3 lanes|.ios_batches[0].lanes += [.ios_batches[0].lanes[0]]
a batch of none|holds 1 to 3 lanes|.ios_batches[0].lanes = []
a lane twice|duplicate id|.ios_batches[0].lanes[1].id = "ios-core-poll"
an Android lane's id|duplicate id|.ios_batches[0].lanes[1].id = "core-poll"
an id with a space|bad id|.ios_batches[0].lanes[0].id = "a b"
an id that does not say iOS|bad id|.ios_batches[0].lanes[0].id = "other-core"
no reason for a lane|no why|del(.ios_batches[0].lanes[0].why)
a scenario outside integration_test|scenario must be|.ios_batches[0].lanes[0].scenario = "test/x_test.dart"
a scenario that does not exist|does not exist|.ios_batches[0].lanes[0].scenario = "integration_test/gone_test.dart"
no word on the recorder|recorder must be|del(.ios_batches[0].lanes[0].recorder)
a fractional attempt|attempt_min must be|.ios_batches[0].lanes[0].attempt_min = 1.5
no HAVEN_LIVE_SYNC|must declare HAVEN_LIVE_SYNC|del(.ios_batches[0].lanes[0].env.HAVEN_LIVE_SYNC)
a public relay|not loopback|.ios_batches[0].lanes[0].env.HAVEN_E2E_RELAY = "wss://relay.example.com"
a row turning the scan off|not a define of the app|.ios_batches[0].lanes[0].env.HAVEN_LOGSCAN = "false"
an env value that is more than one word|plain one-line|.ios_batches[0].lanes[0].env.HAVEN_E2E_X = "a $(id)"
a floor above the skeleton|drive_floor must be|.ios_batches[0].lanes[1].drive_floor = 40
an unknown field|unknown field|.ios_batches[0].lanes[0].retries = 3
a lane the pinned list lacks|PINNED_IOS_LANE_IDS|.ios_batches[0].lanes[0].id = "ios-other"
a batch no workflow calls|no workflow runs it|.ios_batches[0].id = "ios-other"
ROWS
  fresh
  jq '.ios_batches[0].lanes |= .[:1]' "${tmp}/lanes.json" > "${T}/tooling/e2e/lanes.json"
  sed 's/^readonly PINNED_IOS_LANE_IDS=.*/readonly PINNED_IOS_LANE_IDS="ios-core-poll"/' "${PINNED_IDS_FILE}" > "${T}/scripts/ci/check_all_jobs_passed.sh"
  says "a batch of one lane plans" 0 "lane1=ios-core-poll" ib plan ios-core
  is "an unused slot is empty, its caps numbers" "$(printf 'lane3=\nlane3_attempt=1\nlane3_step_cap=1')" "$(grep '^lane3' "${tmp}/out")"
  says "a batch of one lane renders" 0 - ib render "${tmp}/one.yml"
  is "with one slot, one drive" 1 "$(grep -c 'command: .*run-ios-sim-scenario' "${tmp}/one.yml")"
  cp "${PINNED_IDS_FILE}" "${T}/scripts/ci/"
  says "an unused slot's finish is green" 0 "holds no lane" ib finish "" skipped
  for f in 's/job_cap: .*/job_cap: 361/' 's/job_cap: .*/job_cap: soon/' '/job_cap: /d'; do
    sed "${f}" "${REPO_ROOT}/.github/workflows/ci.yml" > "${T}/.github/workflows/ci.yml"
    says "refused: a caller with '${f}'" 2 "is not a number up to 360" ib plan ios-core
  done
  sed 's/batch: ios-core/batch: ios-typo/' "${REPO_ROOT}/.github/workflows/ci.yml" > "${T}/.github/workflows/ci.yml"
  says "refused: a caller of a batch the manifest lacks" 2 "the manifest does not hold" ib plan ios-core
  cp "${REPO_ROOT}/.github/workflows/ci.yml" "${T}/.github/workflows/"

  # --- 2. each lane against the workflow whose lanes these are -------------------
  compare_with_old_jobs

  # --- 3. a batch, green ---------------------------------------------------------
  local lane
  fresh
  for lane in ios-core-poll ios-bg-mirror ios-core-live; do
    says "${lane} passes" 0 "lane ${lane}: pass" slot "${lane}"
    is "${lane} starts with nothing of the lane before" "" "$(cat "${tmp}/leftovers")"
    is "${lane} leaves no needle" "" "$(ls "${tmp}/host/haven-soak/needles")"
  done
  says "a green batch is green" 0 "| ios-core-live | pass |" ib verdict ios-core
  is "the summary has the table" 3 "$(grep -c '| pass |' "${tmp}/summary")"
  is "a recorder's lane stages its transcript, its window of the log and its servers' logs" \
    "$(printf '%s\n' flutter-ios-test.e2e_combined.log relay-gated.log relay.log sim-unified-full.log sim-unified.log wire-proxy.log wire-summary.log)" "$(ls "${tmp}/rt/lanes/ios-core-live")"
  is "the mirror stages no server's log" "$(printf '%s\n' flutter-ios-test.ios_bg_mirror_test.log sim-unified-full.log sim-unified.log)" "$(ls "${tmp}/rt/lanes/ios-bg-mirror")"
  is "each recorder's lane has a sentinel of its own" 2 "$(cat "${tmp}/rt/ios-batch"/ios-core-*/sentinel | grep -E '^HAVEN_WIRE_SENTINEL:[0-9a-f]{32}$' | sort -u | grep -c .)"
  is "the simulator is asked by its UDID, never as 'booted'" "" "$(calls '^simctl .*booted')"
  is "the reset installs nothing" "" "$(calls '^simctl install ')"
  is "a lane's window of the log starts where the lane did" 2 \
    "$(calls '^log show' | tail -n 2 | grep -cF -- "--start $(cat "${tmp}/rt/ios-batch/ios-core-live/start")")"

  # --- 4. a red lane stays its own ----------------------------------------------
  fresh
  quiet slot ios-core-poll FAKE_DRIVE=1 FAKE_WORD=genuine
  is "a red drive's journal is not judged, the recorder's own account is" check-proxy-sidecar-summary.sh \
    "$(calls '^check-' | cut -d' ' -f1)"
  is "its logs are scanned and staged all the same" 7 "$(ls "${tmp}/rt/lanes/ios-core-poll" | grep -c .)"
  says "the lane after a red one passes" 0 "ios-bg-mirror: pass" slot ios-bg-mirror
  quiet slot ios-core-live
  says "a batch with a red lane is red and names it" 1 "::error title=ios-core-poll::product" ib verdict ios-core
  is "and only it" 1 "$(grep -c '^::error' "${tmp}/out")"
  while IFS='|' read -r label want mutation; do
    fresh
    # shellcheck disable=SC2086
    quiet slot ios-core-poll ${mutation}
    is "${label}: ${want}" "${want}" "$(result ios-core-poll)"
  done <<'ROWS'
the runner's infrastructure verdict|infra|FAKE_DRIVE=1 FAKE_WORD=infrastructure
a launch stall twice|unproven|FAKE_DRIVE=1 FAKE_WORD=retryable
an attempt that was killed|unproven|FAKE_DRIVE=1 FAKE_WORD=unproven
a runner that refused its arguments|harness|FAKE_DRIVE=2
a failure with no verdict recorded|unproven|FAKE_DRIVE=1
a wire violation|product|FAKE_RC=check-wire-planes.sh=1
a canary on the wire|product|FAKE_RC=check-wire-canaries.dart=1
a journal that proved too little|unproven|FAKE_RC=check-wire-correlation.sh=4
a broken recorder|unproven|FAKE_RC=check-proxy-sidecar-summary.sh=3
a violation beside a broken instrument|product|FAKE_RC=check-wire-journal.sh=1 FAKE_LOG=empty
an identifier in a log|product|FAKE_SCAN=1
a scan that could not see|unproven|FAKE_SCAN=3
a scan below its floor|unproven|FAKE_SCAN=4
a simulator's log from before the lane|unproven|FAKE_LOG=early
an empty simulator's log|unproven|FAKE_LOG=empty
an identifier in the logs of a drive that failed|product|FAKE_DRIVE=1 FAKE_SCAN=1
ROWS
  fresh; quiet slot ios-core-poll FAKE_SCAN=1
  is "a leak leaves only the notice to upload" LEAK_DETECTED.txt "$(ls "${tmp}/rt/lanes/ios-core-poll")"
  fresh; quiet slot ios-core-poll FAKE_LOG=early
  is "a log with another lane's lines is not staged" "" "$(ls "${tmp}/rt/lanes/ios-core-poll" | grep '^sim-' || true)"

  # --- 5. a reset that is not proven done ------------------------------------------
  while IFS='|' read -r label want mutation; do
    fresh
    says "${label}: refused" 3 "reset: ${want}" ib "${mutation}" attempt ios-bg-mirror "${UDID}"
    says "${label}: the retry step's second attempt does not reset again" 3 "was not proven done" ib attempt ios-bg-mirror "${UDID}"
    quiet ib finish ios-bg-mirror failure
    is "${label}: nothing was driven, the lane is unproven" "unproven " "$(result ios-bg-mirror) $(calls '^run-ios-sim')"
  done <<'ROWS'
an app that stays|Haven and its container gone: refused|FAKE_SIM=uninstall=1
no list of apps|Haven and its container gone: could not tell|FAKE_SIM=listapps=empty
a list that never comes|Haven and its container gone: could not tell|FAKE_SIM=listapps=hang
a keychain that is not emptied|the keychain emptied: refused|FAKE_SIM=keychain=1
a keychain command that hangs|the keychain emptied: could not tell|FAKE_SIM=keychain=hang
permissions that stay|every app's permissions reset: refused|FAKE_SIM=privacy=1
a location that stays|the simulated location cleared: refused|FAKE_SIM=location=1
a server that still answers|the last lane's servers gone: refused|FAKE_PORTS=7790
ROWS
  fresh
  echo Shutdown > "${tmp}/sim/state"
  says "a simulator that is not booted: refused" 3 "the simulator is Booted: refused" ib attempt ios-bg-mirror "${UDID}"
  # An attempt killed inside the reset left `begun`.
  fresh
  mkdir -p "${tmp}/rt/ios-batch/ios-bg-mirror"; echo begun > "${tmp}/rt/ios-batch/ios-bg-mirror/reset"
  says "a reset that was cut off is not proven" 3 "was not proven done" ib attempt ios-bg-mirror "${UDID}"
  fresh
  quiet ib FAKE_DRIVE=1 attempt ios-bg-mirror "${UDID}"
  says "after a proven reset a second attempt drives" 0 - ib attempt ios-bg-mirror "${UDID}"
  is "without another reset" 1 "$(calls '^simctl keychain' | grep -c .)"
  fresh
  quiet slot ios-core-poll FAKE_SIM=keychain=1
  says "the lane after an unproven one passes" 0 "ios-bg-mirror: pass" slot ios-bg-mirror

  # --- 6. a lane that did not run, a simulator that is lost ---------------------------
  fresh
  says "a skipped lane is red" 1 "not-run" ib finish ios-core-poll skipped
  says "a lane that left no result is red" 1 "::error title=ios-core-live::not-run: it left no result" ib verdict ios-core
  fresh
  says "a lane that lost the simulator is red for it" 1 "the simulator was lost during it" slot ios-core-poll FAKE_LOSE=1
  says "the lane after it, on the simulator booted again, passes" 0 "ios-bg-mirror: pass" slot ios-bg-mirror
  fresh
  quiet slot ios-core-poll FAKE_LOSE=1 FAKE_SIM="boot=1 bootstatus=1"
  is "a lane whose simulator cannot be booted again is red" product "$(result ios-core-poll)"
  : > "${tmp}/calls"
  says "and no later lane is tried" 3 "could not be booted again after an earlier lane" ib attempt ios-bg-mirror "${UDID}"
  quiet ib finish ios-bg-mirror failure
  is "or asks the simulator anything; it did not run" "not-run " "$(result ios-bg-mirror) $(calls .)"

  # --- 7. what the guards read --------------------------------------------------------
  while IFS='|' read -r label want mutation; do
    fresh
    awk "${mutation}" "${tmp}/workflow.yml" > "${T}/${WORKFLOW_REL}"
    says "render refuses ${label}" 2 "${want}" ib render "${tmp}/r.yml"
  done <<'ROWS'
a finish whose failure is lost|not the text render knows|{ if (/ios-batch.sh finish/) $0 = $0 "; true"; print }
a drive that may fail|not the text render knows|{ print; if (/^        id: lane2$/) print "        continue-on-error: true" }
a stop that can be skipped|not the text render knows|{ if (/stop its servers/) s = 1; if (s && /if: always/) { s = 0; next } print }
another upload path|not the text render knows|{ sub(/runner.temp }}.lanes/, "runner.temp }}"); print }
a needle discard that discards nothing|not the text render knows|{ if (/run: rm -f/) $0 = "        run: true"; print }
a step after the verdict|not the text render knows|{ print } END { print "      - run: true" }
a job cap of its own|must hold this line once|{ if (/^    timeout-minutes:/) $0 = "    timeout-minutes: 360"; print }
a second job|must hold one job|{ if (/^  batch:$/) print "  other:"; print }
a workflow with no slot|holds no lane slot|/name: Lane 1/ { exit } { print }
ROWS
  fresh
  rm -f "${T:?}/${WORKFLOW_REL:?}"
  says "render refuses a missing workflow" 2 "does not exist" ib render "${tmp}/r.yml"
  fresh

  # --- 8. what is printed, and what a Mac can run ---------------------------------------
  is "no line says which simulator it is" "" "$(grep -F "${UDID}" "${tmp}/all-output" || true)"
  # /bin/bash 3.2, and BSD tools; the self-test itself runs on Linux.
  awk '/^self_test\(\) \{$/ || /^compare_with_old_jobs\(\) \{$/ { off = 1 } !off && !/^ *#/ { print } /^}$/ { off = 0 }' \
    "${BATCH_DIR}/ios-batch.sh" > "${tmp}/script"
  is "nothing bash 3.2 or a Mac's tools lack" "" \
    "$(grep -nE 'mapfile|readarray|(declare|local|typeset) -[a-zA-Z]*[An]|\$\{[A-Za-z_]+(,|\^)|&>>|\|&|(^|[ (])(timeout|sha256sum|tac|nproc|gdate) |sed -i|date -d|grep -[a-zA-Z]*P|readlink -f|wait -n' "${tmp}/script" || true)"
  is "every simulator command is bounded" "" "$(grep -n 'xcrun simctl' "${tmp}/script" | grep -v ios_sim_bounded || true)"

  if (( failures > 0 || cases != SELF_TEST_CASES )); then
    echo "ios-batch.sh: self-test FAILED (${failures} failed, ${cases} of ${SELF_TEST_CASES} cases ran)" >&2
    return 1
  fi
  echo "ios-batch.sh: self-test passed (${cases}/${cases})."
}

# compare_with_old_jobs — each lane against its step of e2e-ios.yml, by running
# both under the stubs: a rewording that changes nothing passes, a lost line
# does not. Reads self_test's locals. Gone with that file.
compare_with_old_jobs() {
  local old_file="${REPO_ROOT}/.github/workflows/e2e-ios.yml" lane live n old d
  # step <regex>: the first step of the old job that matches, on this path.
  step() {
    awk -v re="$1" '
      function flush() { if (step ~ re && !done) { printf "%s", step; done = 1 } step = "" }
      /^ *(#|$)/ { next } /^    steps:$/ { on = 1; next } !on { next }
      /^      - / { flush() } { step = step $0 "\n" } END { flush() }' <<<"${old}"
  }
  # folded <step> <key>: a `>-` value on one line; run_of <step>: its run: text.
  folded() { awk -v k="          $2: >-" '$0 == k { f = 1; next } f && !/^            / { exit } f { sub(/^ +/, ""); printf "%s ", $0 }' <<<"$1"; }
  run_of() { awk '/^        run: \|$/ { f = 1; next } /^        run: / { sub(/^ *run: /, ""); print; exit } f { sub(/^          /, ""); print }' <<<"$1" | sed "s|/tmp/flutter-ios-test|${tmp}/host/flutter-ios-test|g"; }
  number() { sed -nE "s/^ *$2: ([0-9]+)\$/\1/p" <<<"$1" | head -n 1; }
  # env_of <text> <indent>: its env: entries, comments and quotes gone.
  env_of() { awk -v i="$2" '$0 == i "env:" { f = 1; next } f && index($0, i "  ") != 1 { exit } f { sub(/^ +/, ""); sub(/: */, "="); gsub(/"/, ""); print }' <<<"$1"; }
  # sinks: `class=file` for each sink named on stdin.
  sinks() {
    grep -oE '(ios|drive|relay|proxy|diag)=/[^ )]+' \
      | awk -F= '{ n = split($2, p, ","); for (i = 1; i <= n; i++) { sub(/.*\//, "", p[i]); print $1 "=" p[i] } }' | LC_ALL=C sort -u
  }

  while IFS='|' read -r lane live n; do
    old="$(awk '/^jobs:$/ { on = 1 } on' "${old_file}" | grep -v '^ *#' \
      | sed -E "s/\\$\{\{ inputs[.]live_sync \}\}/${live}/g
          s/\\$\{\{ inputs[.]live_sync && ([0-9]+) \|\| ([0-9]+) \}\}/\\$([[ "${live}" == true ]] && echo 1 || echo 2)/g")"
    d="$(step "${n}")"
    fresh
    says "${lane}: one attempt, green" 0 - ib attempt "${lane}" "${UDID}"
    # The mirror's differences, each a line of the plan's §8.12: it is no
    # recorder's lane, so its profile is `host`; its transcript stands alone, so
    # it carries a floor of its own; and it rotates needles, since no core lane
    # leaves it any.
    is "${lane}: the environment the drive sees" \
      "$({ env_of "$(sed -n '/^    env:$/,/^    steps:$/p' <<<"${old}")" "    "; env_of "${d}" "        "; } \
         | awk -F= '{ v[$1] = $0 } END { for (k in v) print v[k] }' \
         | if [[ "${lane}" == ios-bg-mirror ]]; then sed '/^HAVEN_WIRE_SENTINEL=/d; s/PROFILE=proxy/PROFILE=host/'; echo HAVEN_LOGSCAN_DRIVE_FLOOR=4; else cat; fi \
         | grep '^HAVEN_' | sed 's/^HAVEN_WIRE_SENTINEL=.*/HAVEN_WIRE_SENTINEL=minted/' | LC_ALL=C sort)" \
      "$(sed 's/^HAVEN_WIRE_SENTINEL=HAVEN_WIRE_SENTINEL:.*/HAVEN_WIRE_SENTINEL=minted/' "${tmp}/drive-env")"
    want="$(calls '^(start|rotate|run)-')"
    [[ "${lane}" != ios-bg-mirror ]] || want="$(grep -v '^rotate-' <<<"${want}")"
    : > "${tmp}/calls"
    ( cd "${T}"; export FAKE="${tmp}" FAKE_CALLS="${tmp}/calls" HAVEN_LIVE_SYNC="${live}"
      d="$(folded "${d}" command)"
      bash -c "${d//'${{ steps.sim.outputs.udid }}'/${UDID}}" ) || true
    is "${lane}: the servers and the drive" "$(calls .)" "${want}"
    is "${lane}: attempt, step cap and attempts" "$(number "${d}" timeout_minutes) $(number "${d}" timeout-minutes) $(number "${d}" max_attempts)" \
      "$(ib plan ios-core | awk -F= -v l="${lane}" '$2 == l { k = $1; next } k && $1 == k "_attempt" { a = $2 } k && $1 == k "_step_cap" { print a, $2, 2; exit }')"

    # The oracles of a passed drive, and the arguments the run itself supplies.
    if [[ "${lane}" != ios-bg-mirror ]]; then
      quiet ib finish "${lane}" success
      want="$(calls '^check-' | sed "s|${tmp}/host|/tmp|g")"
      fresh
      quiet ib attempt "${lane}" "${UDID}"
      : > "${tmp}/calls"
      ( cd "${T}"; export FAKE_CALLS="${tmp}/calls" PATH="${tmp}/bin:${PATH}" GITHUB_ENV="${tmp}/github-env" HAVEN_WIRE_PROXY_RUN_DIR="${tmp}/host" \
          HAVEN_WIRE_SENTINEL="$(cat "${tmp}/rt/ios-batch/${lane}/sentinel")" WIRE_UPSTREAM=ws://127.0.0.1:7777 WIRE_GATED_UPSTREAM=ws://127.0.0.1:7778
        : > "${GITHUB_ENV}"
        bash -c "$(run_of "$(step 'drive-log evidence')")"
        while IFS= read -r d; do export "${d?}"; done < "${GITHUB_ENV}"
        bash -c "$(run_of "$(step 'check-proxy-sidecar-summary')")"
        bash -c "$(run_of "$(step 'name: Assert wire privacy')")" ) > /dev/null 2>&1 || true
      # A sentinel is minted for each run.
      is "${lane}: the oracles and their arguments" "$(calls . | sed -E 's/SENTINEL:[0-9a-f]+/minted/')" "$(sed -E 's/SENTINEL:[0-9a-f]+/minted/' <<<"${want}")"
    fi
  done <<'ROWS'
ios-core-poll|false|name: Run e2e_combined on
ios-core-live|true|name: Run e2e_combined on
ios-bg-mirror|false|name: Run iOS background-mirror
ROWS

  # The two exports, the typed sinks and the uploads of the old job, by the two
  # lanes that share them.
  fresh
  quiet slot ios-core-poll
  quiet slot ios-bg-mirror
  is "the simulator's log is exported by the same two queries" \
    "$(run_of "$(step 'name: Collect simulator')" | sed -e ':a' -e '/\\$/N; s/\\\n *//; ta' | sed 's/ 2>.*//' | sed -nE "s/^ *log show --archive [^ ]+ ([^|>]*[^ |>]).*/\1/p" | tr -d "'" | LC_ALL=C sort)" \
    "$(calls '^log show' | sed -E 's/^log show --archive [^ ]+ --start [^ ]+ [^ ]+ //' | LC_ALL=C sort -u)"
  # The fixed-name transcript is a copy of the last drive's own.
  is "every sink the old scan names is scanned, under its class" \
    "$(step 'name: Scan captured' | sinks | grep -vx 'drive=flutter-ios-test.log')" "$(calls '^scan-logs' | sinks)"
  is "every file the old job uploads is staged" \
    "$(step 'uses: actions/upload-artifact' | sed -nE 's|^ +/tmp/([^ ]+)$|\1|p' | grep -vx flutter-ios-test.log | LC_ALL=C sort)" \
    "$(ls "${tmp}/rt/lanes/ios-core-poll" "${tmp}/rt/lanes/ios-bg-mirror" | grep '[.]log$' | LC_ALL=C sort -u)"
  is "a lane's stop is the old job's stops" "$(run_of "$(step 'name: Stop the recording')"; run_of "$(step 'name: Tear down')")" "$(stop_cmds)"
  : > "${tmp}/calls"
  quiet ib prebuild ios-core
  is "the cold build is the old job's" "$(run_of "$(step 'prebuild-ios-app[.]sh')" | sed -E 's/^bash .*ci.//')" "$(calls '^prebuild-')"
}

main() {
  local verb="${1:-}"
  [[ $# -eq 0 ]] || shift
  case "${verb}:$#" in
    plan:1) cmd_plan "$@" ;;
    prebuild:1) cmd_prebuild "$@" ;;
    attempt:2) cmd_attempt "$@" ;;
    stop:0) cmd_stop ;;
    finish:2) cmd_finish "$@" ;;
    verdict:1) cmd_verdict "$@" ;;
    render:1) cmd_render "$@" ;;
    --self-test:0) self_test ;;
    *) die "usage: plan <batch> | prebuild <batch> | attempt <lane> <udid> | stop | finish <lane> <outcome> | verdict <batch> | render <file> | --self-test" ;;
  esac
}
main "$@"
