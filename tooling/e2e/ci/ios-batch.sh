#!/usr/bin/env bash
#
# The one entry point of .github/workflows/e2e-ios-batches.yml: a batch of iOS
# lanes, one after another, on one simulator and one warm build of the app
# (docs/CI_RESTRUCTURE_PLAN.md Appendix B, §8.12).
#
# A batch and its lanes are the `ios_batches` of tooling/e2e/lanes.json. This
# script only sequences existing scripts: a lane's drive is the runner every
# iOS lane uses (run-ios-sim-scenario.sh) or the lane's own, which prepares the
# simulator and calls that one; its oracles are the Android lanes'
# (wire-oracles-lib.sh), its scan is scan-logs.sh.
#
# <batch> is a batch's id, or a lane's, which is then a batch of that lane alone
# (e2e-nightly.yml's filter).
#
#   plan <batch>             the slots' lane ids and caps, for GITHUB_OUTPUT;
#                            the architecture to build for goes to GITHUB_ENV
#   servers <batch>          the relay, the recorder and the other servers of the
#                            batch's lanes, built
#   configure <batch>        the project made ready for Xcode, before the boot
#   prebuild <batch>         the one cold build, before the first lane; one for
#                            both architectures is checked to hold them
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
#   infra      the runner's own IOS-SIM-INFRA verdict, or the simulator was gone
#              before any app of the lane ran on it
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
# The app of the simulator's own that a reset grants location, and takes it back
# from by name (location_permission).
readonly CANARY_ID=com.apple.Maps
readonly SLOTS=3
# GitHub's own limit on a job.
readonly MAX_JOB_CAP=360
# Two attempts and what surrounds them: the arithmetic every iOS lane's step
# cap already followed.
readonly STEP_CAP_OVER_ATTEMPTS=5
# The relays of the profile pool.
readonly PROFILE_PORTS="7778 7779 7780"
# Every port a lane's servers listen on: the relays (7777, 7778 gated), that
# pool, the recorder, and the Blossom servers with the first one's media port.
readonly LANE_PORTS="7777 ${PROFILE_PORTS} 7788 7789 7790 7791 7792 3000 3001 3002"
readonly SIM_LOG_FULL_CAP_BYTES=67108864
readonly SIM_LOG_LIFECYCLE_CAP_BYTES=16777216
# A script's own line that sets a simulated location.
readonly SETS_LOCATION_RE='^[^#]*simctl location[ ].*[ ]set[ ]'
# Wall-clock bounds, in seconds. A simulator that stopped answering must cost a
# lane its verdict, not the job. The self-test's copy of this file has its own
# HOST_TMP and shorter waits.
RESET_SECS=30
GONE_SECS=10
# The reads of the simulator's log together, so that one slow read may use what
# the others leave; a lane with no oracles has their time as well (log_budget).
# The self-test holds the sum of what `finish` can wait for below its step's cap.
LOG_SECS=360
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
lanes_of() { jq -r --arg b "$1" '.ios_batches[] | if .id == $b then .lanes[].id else .lanes[].id | select(. == $b) end' "${MANIFEST}"; }
field() { jq -r ".$2" <<<"$1"; }
has_recorder() { [[ "$(field "$1" servers)" == recorder ]]; }
has_lifecycle_log() { [[ "$(field "$1" lifecycle_log)" == true ]]; }
two_archs() { jq -e --arg b "$1" 'any(.ios_batches[]; any(.id, .lanes[].id; . == $b) and .two_archs == true)' "${MANIFEST}" >/dev/null; }
# The cap of the batch's cold build, in minutes. Beside the simulator it took 17
# to 23 for one architecture (four batches) and 34.7 for two (run 52298948447).
prebuild_cap_of() { if two_archs "$1"; then echo 55; else echo 35; fi; }
step_cap_of() { echo $(( 2 * $(field "$1" attempt_min) + STEP_CAP_OVER_ATTEMPTS )); }
# The name run-ios-sim-scenario.sh keeps a scenario's transcript under.
transcript_of() {
  local slug
  slug="$(field "$1" scenario)"; slug="${slug##*/}"
  echo "flutter-ios-test.${slug%.dart}.log"
}
# The transcripts a lane's own runner keeps beside that one, by name.
logs_of() { jq -r '.logs[]?' <<<"$1"; }

# callers — every `<workflow> <batch> <job_cap>` that calls the batch workflow;
# `?` for an input that is not written beside the call, and `*` for the batch
# that a run plans for itself, which is one lane.
callers() {
  local f
  for f in "${REPO_ROOT}"/.github/workflows/*.yml; do
    awk -v f="${f##*/}" -v call="uses: ./${WORKFLOW_REL}" '
      function out() { if (on) print f, (b == "" ? "?" : b), (c == "" ? "?" : c); on = 0; b = c = "" }
      /^  [A-Za-z0-9_-]+:/ { out() }
      /^[[:space:]]*#/ { next }
      index($0, call) { on = 1 }
      on && $1 == "batch:" { b = $0 ~ /^ *batch: \$\{\{ needs\.lane-plan\.outputs\.ios \}\}$/ ? "*" : $2 }
      on && $1 == "job_cap:" { c = $2 }
      END { out() }' "${f}"
  done
}

# validate — every rule a batch must meet, one line per violation.
validate() {
  local id scenario runner last got want wf batch cap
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
        (if (.two_archs // false | type) != "boolean" then err($b; "two_archs must be true or false") else empty end),
        (if (keys - ["id", "why", "two_archs", "lanes"] | length) > 0 then err($b; "unknown field") else empty end),
        (if (.lanes | length) < 1 or (.lanes | length) > $slots then err($b; "a batch holds 1 to \($slots) lanes, the workflow\u0027s slots") else empty end),
        (.lanes[] | (.id // "?") as $id |
          (if ($id | test(idre) | not) then err($id; "bad id") else empty end),
          (if (.why // "") == "" then err($id; "no why") else empty end),
          (if (.scenario // "" | test("^integration_test/[A-Za-z0-9_/]+\\.dart$") | not) then err($id; "scenario must be integration_test/….dart") else empty end),
          (if (.servers // "" | tostring | test("^(none|relay|recorder|profile)$") | not) then err($id; "servers must be none, relay, recorder or profile") else empty end),
          (if (.runner // "run-x.sh" | tostring | test("^run-[a-z0-9-]+\\.sh$") | not) then err($id; "runner must be a run-….sh of tooling/e2e/ci") else empty end),
          (if (.logs // [] | tostring | test("^\\[(\"[a-z0-9-]+\\.log\",?)*\\]$") | not) then err($id; "logs must be a list of plain .log names") else empty end),
          (if (.lifecycle_log // false | type) != "boolean" then err($id; "lifecycle_log must be true or false") else empty end),
          (if (.attempt_min | type) != "number" or .attempt_min < 1 or (.attempt_min | floor) != .attempt_min then err($id; "attempt_min must be a positive integer") else empty end),
          (if (.env | type) != "object" then err($id; "env must be an object")
           else
             (if (.env.HAVEN_LIVE_SYNC // "" | tostring | test("^(true|false)$") | not) then err($id; "env must declare HAVEN_LIVE_SYNC as true or false") else empty end),
             (.env | to_entries[] |
               (if (.key | test("^HAVEN_(E2E_[A-Z0-9_]+|B4_GEO_[A-Z_]+|BGP_AUTH_TIER|LIVE_SYNC)$") | not) then err($id; "env key \(.key) is not a define of the app: the scan, the recorder and the paths are this script\u0027s own") else empty end),
               (if (.value | type) != "string" or (.value | test("^[A-Za-z0-9:/.,_-]+$") | not) then err($id; "env \(.key) must be a plain one-line string")
                elif (.value | contains("://")) and (.value | split(",") | all(test("^(ws|http)://(localhost|127\\.0\\.0\\.1):[0-9]{2,5}$")) | not) then err($id; "env \(.key) names an address that is not loopback: no lane may reach a public host")
                else empty end))
           end),
          (if (keys - ["id", "why", "scenario", "runner", "env", "servers", "logs", "lifecycle_log", "drive_floor", "attempt_min"] | length) > 0 then err($id; "unknown field") else empty end)))
    end' "${MANIFEST}" 2>/dev/null || echo "manifest: ios_batches does not parse"
  while IFS=$'\t' read -r id last scenario runner; do
    [[ -f "${REPO_ROOT}/haven/${scenario}" ]] || echo "${id}: haven/${scenario} does not exist"
    [[ -n "${runner}" ]] || continue
    runner="${REPO_ROOT}/tooling/e2e/ci/${runner}"
    # The row's scenario is what is built and whose verdict is read, and the
    # shared runner is what scans a transcript before it is echoed.
    { grep -qxF "readonly SCENARIO_FILE=\"${scenario}\"" "${runner}" \
      && grep -qxF 'readonly SIM_RUNNER="${SCRIPT_DIR}/run-ios-sim-scenario.sh"' "${runner}"; } 2>/dev/null \
      || echo "${id}: ${runner##*/} does not drive ${scenario} through run-ios-sim-scenario.sh"
    # What `attempt` gives such a lane a checkpoint of its own for.
    grep -qE '^ *ios_sim_checkpoint "\$\{SIM_UDID\}" \|\| (exit|return) \$\?$' "${runner}" 2>/dev/null \
      || echo "${id}: ${runner##*/} does not ask for the simulator between its own build and its first app (ios_sim_checkpoint)"
    # `simctl location` can set a location and clear it, but not say whether one
    # is set, so that the reset cleared it could never be proven.
    [[ "${last}" == true ]] || ! grep -qE "${SETS_LOCATION_RE}" "${runner}" 2>/dev/null \
      || echo "${id}: ${runner##*/} sets a simulated location, which no reset can prove gone: the lane must be the last of its batch"
  done < <(jq -r '.ios_batches[]?.lanes | length as $n | to_entries[]? | [.value.id, .key == $n - 1, .value.scenario, .value.runner // ""] | @tsv' "${MANIFEST}" 2>/dev/null)

  got="$(jq -r '.ios_batches[]?.lanes[]?.id' "${MANIFEST}" 2>/dev/null | LC_ALL=C sort | tr '\n' ' ')"
  want="$(sed -n 's/^readonly PINNED_IOS_LANE_IDS="\([^"]*\)"$/\1/p' "${PINNED_IDS_FILE}" | tr ' ' '\n' | LC_ALL=C sort | tr '\n' ' ')"
  [[ -n "${want}" && "${got}" == "${want}" ]] \
    || echo "manifest: iOS lane ids (${got% }) differ from PINNED_IOS_LANE_IDS in check_all_jobs_passed.sh (${want% })"

  got="$(callers)"
  while read -r wf batch cap; do
    [[ -n "${wf}" ]] || continue
    # One lane takes no longer than the batch that holds it.
    if [[ "${batch}" == "*" ]]; then
      awk -v cap="${cap}" '$2 != "*" && $3 > cap + 0 { exit 1 }' <<<"${got}" || echo "${wf}: job_cap '${cap}' for one planned lane is below a batch's"
    else [[ -n "$(jq -r --arg b "${batch}" '.ios_batches[] | select(.id == $b) | .id' "${MANIFEST}" 2>/dev/null)" ]] || echo "${wf}: calls the batch '${batch}', which the manifest does not hold"; fi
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
  # The relays behind the recorder. The needles are sealed during the drive, and
  # with these the seal exempts the addresses the recorder's own log names; the
  # oracles read them after it. Not in lane_env: the guards take a relay address
  # among a lane's defines for one the app is pointed at.
  ! has_recorder "$1" || export WIRE_UPSTREAM=ws://127.0.0.1:7777 WIRE_GATED_UPSTREAM=ws://127.0.0.1:7778
}

# drive_cmd <row> <udid> — an attempt's command.
drive_cmd() {
  local servers="" drive runner=""
  # What a lane's own runner calls; naming it is also what tells
  # check_e2e_step_timeout_ordering.sh that the step drives a simulator.
  [[ "$(field "$1" runner)" == null ]] || runner="test -f tooling/e2e/ci/run-ios-sim-scenario.sh && "
  [[ "$(field "$1" servers)" == none ]] || servers="bash tooling/e2e/ci/start-local-relay.sh 7777 && "
  case "$(field "$1" servers)" in
    recorder) servers="${servers}bash tooling/e2e/ci/start-local-relay.sh 7778 gated && " ;;
    profile) servers="${servers}bash tooling/e2e/ci/start-profile-relays.sh native ${PROFILE_PORTS} && bash tooling/e2e/ci/start-local-blossom.sh 3000 --profile primal --cdn-port 3001 --control && bash tooling/e2e/ci/start-local-blossom.sh 3002 --profile reference --control && " ;;
  esac
  drive="$(jq -r '.runner // "run-ios-sim-scenario.sh \(.scenario)"' <<<"$1")"
  # The recorder's needles are each drive's own. Every other lane's are the same
  # constants for each attempt, so the manifest of the first stays for the scan,
  # whatever becomes of the second.
  ! has_recorder "$1" || servers="${servers}bash tooling/e2e/ci/rotate-needle-dir.sh && ${WIRE_START} && "
  echo "${runner}${servers}bash tooling/e2e/ci/${drive} $2"
}

stop_cmds() {
  echo "${WIRE_STOP}"
  echo "bash tooling/e2e/ci/stop-local-relay.sh"
  echo "bash tooling/e2e/ci/stop-local-relay.sh gated"
  echo "bash tooling/e2e/ci/stop-profile-relays.sh native ${PROFILE_PORTS}"
  echo "bash tooling/e2e/ci/stop-local-blossom.sh 3000 3002"
}

# build_cmd <batch> <--config-only|--build-only> — half of the batch's cold
# build, which is its first lane's.
build_cmd() {
  local row
  row="$(lane_of "$(lanes_of "$1" | head -n 1)")"
  echo "HAVEN_LIVE_SYNC=$(jq -r '.env.HAVEN_LIVE_SYNC' <<<"${row}") bash tooling/e2e/ci/prebuild-ios-app.sh $2 $(field "${row}" scenario)"
}

# servers_cmd <batch> — builds what its lanes' servers run, before the attempts.
servers_cmd() {
  printf '%s' "cargo build --release --manifest-path tooling/e2e/local-relay/Cargo.toml"
  ! jq -e --arg b "$1" 'any(.ios_batches[] | (select(.id == $b) | .lanes[]), (.lanes[] | select(.id == $b)); .servers == "profile")' "${MANIFEST}" >/dev/null \
    || printf '%s' " && cargo build --release --manifest-path tooling/e2e/local-blossom/Cargo.toml"
  echo
}

# archs_cmd — the proof that a cold build for both architectures was one, before
# the drive, whose own build narrows the app. In a debug build Runner is a stub
# and its code is in Runner.debug.dylib. check_ios_simulator_arch.sh holds the
# text.
archs_cmd() {
  cat <<'SH'
app=haven/build/ios/iphonesimulator/Runner.app
for f in haven/build/ios/Debug-iphonesimulator/rust_lib_haven/librust_lib_haven.a \
         "${app}/Frameworks/rust_lib_haven.framework/rust_lib_haven" \
         "${app}/Runner" "${app}/Runner.debug.dylib"; do
  archs=" $(lipo -archs "${f}" || true) "
  echo "${f}:${archs}"
  [[ "${archs}" == *" arm64 "* && "${archs}" == *" x86_64 "* ]] \
    || { echo "::error::${f##*/} is missing, or was not built for both arm64 and x86_64"; exit 1; }
done
SH
}

# scan_cmd <row> — the scan of what a lane staged, each file under its class.
# The recorder's summary is named only when there is one.
scan_cmd() {
  local s='${STAGE}' f drive servers="" lifecycle=""
  drive="${s}/$(transcript_of "$1")"
  for f in $(logs_of "$1"); do drive="${drive},${s}/${f}"; done
  ! has_lifecycle_log "$1" || lifecycle="${s}/sim-lifecycle.log,"
  case "$(field "$1" servers)" in
    relay) servers="--sink relay=${s}/relay.log " ;;
    profile)
      servers="--sink relay=${s}/relay.log"
      for f in ${PROFILE_PORTS}; do servers="${servers},${s}/relay-profile-${f}.log"; done
      servers="${servers} --sink diag=${s}/blossom-primary.log,${s}/blossom-fallback.log " ;;
    recorder) servers="--sink relay=${s}/relay.log,${s}/relay-gated.log --sink proxy=${s}/wire-proxy.log " ;;
  esac
  echo "bash tooling/e2e/ci/scan-logs.sh --manifest-dir /tmp/haven-soak/needles" \
    "--sink ios=${s}/sim-unified.log,${lifecycle}${s}/sim-unified-full.log --sink drive=${drive}" \
    "${servers}--report \"\${LANE_STATE}/logscan.ndjson\""
}

# ---------------------------------------------------------------------------
# plan, prebuild, stop
# ---------------------------------------------------------------------------

cmd_plan() { # <batch>
  local n=0 id row
  require_valid
  [[ -n "$(lanes_of "$1")" ]] || die "no batch '$1' in the manifest"
  echo "prebuild_cap=$(prebuild_cap_of "$1")"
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
  # Flutter hands this to every xcodebuild as ARCHS: the simulator is arm64, and
  # the x86_64 slice nothing runs is built by one lane, whose batch says so. Not
  # the workflow's own env, which cannot leave it out, and an empty value would
  # reach Xcode as `ARCHS=`.
  two_archs "$1" || echo FLUTTER_XCODE_ARCHS=arm64 >> "${GITHUB_ENV:-/dev/null}"
}

cmd_servers() { # <batch>
  require_valid
  cd "${REPO_ROOT}"
  bash -c "$(servers_cmd "$1")"
}

cmd_build() { # <batch> <--config-only|--build-only>
  require_valid
  cd "${REPO_ROOT}"
  bash -c "$(build_cmd "$1" "$2")"
  if [[ "$2" == --build-only ]] && two_archs "$1"; then bash -c "$(archs_cmd)"; fi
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

# builds_gone — no drive of the lane before still runs: one that outlived a
# killed attempt would build and install over the next lane.
builds_gone() {
  local rc deadline=$(( SECONDS + GONE_SECS ))
  while :; do
    rc=0
    pgrep -f 'flutter_tools[.]snapshot|xcodebuild' >/dev/null 2>&1 || rc=$?
    (( rc != 1 )) || { said "the last lane's flutter and xcodebuild gone" 0; return; }
    (( rc == 0 && SECONDS < deadline )) || break
    sleep 1
  done
  if (( rc == 0 )); then
    echo "reset: the last lane's flutter and xcodebuild gone: refused (one still runs)"
  else
    echo "reset: the last lane's flutter and xcodebuild gone: could not tell (pgrep exit ${rc})"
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
  local left f own
  own="$(jq -r '.ios_batches[].lanes[].logs[]?' "${MANIFEST}")"
  for f in ${own}; do rm -f "${HOST_TMP:?}/${f}" || true; done
  rm -rf "${HOST_TMP:?}"/flutter-ios-test.* "${HOST_TMP:?}"/haven-local-relay* \
    "${HOST_TMP:?}"/haven-local-blossom* "${HOST_TMP:?}"/haven-wire-* "${HOST_TMP:?}"/ios-logscan \
    "${HOST_TMP:?}"/haven-soak/needles/* 2>/dev/null || true
  left="$(find "${HOST_TMP}/" -maxdepth 1 \( -name 'flutter-ios-test.*' -o -name 'haven-local-relay*' \
      -o -name 'haven-local-blossom*' -o -name 'haven-wire-*' -o -name ios-logscan \) 2>/dev/null | wc -l)$(
    find "${HOST_TMP}/haven-soak/needles" -type f 2>/dev/null | wc -l)$(
    for f in ${own}; do [[ ! -e "${HOST_TMP}/${f}" ]] || echo "${f}"; done)"
  if [[ "${left//[[:space:]]/}" == 00 ]]; then said "the last lane's logs, journal and needles gone" 0; return; fi
  echo "reset: the last lane's logs, journal and needles gone: refused (some are still there)"
  return 1
}

# location_grants <udid> — the line and the number of every app that has an
# answer to the location question in the store of the simulator's location
# daemon: 2 is While Using, 4 Always. One that was never asked has 0, no number
# or no entry. run-b7-ios-auth-tier.sh prints the same store.
location_grants() {
  plutil -p "${HOME}/Library/Developer/CoreSimulator/Devices/$1/data/Library/Caches/locationd/clients.plist" 2>/dev/null \
    | awk '/^  "/ { client = $0 } /^    "Authorization" => / && $3 != 0 { print client, $3 }'
}

# location_permission <udid> <granted|undetermined> — the canary has been
# granted location, or neither it nor Haven has an answer. simctl can grant and
# reset a permission but not tell one, so the store is read. The canary is what
# makes its silence mean something: a store that has moved, or changed its form,
# would show no grant of Haven's either, and a reset that did nothing would exit
# 0 as well. Asked until GONE_SECS, since the daemon writes it in its own time.
location_permission() {
  local what grants deadline=$(( SECONDS + GONE_SECS )) told=0 fault
  if [[ "$2" == granted ]]; then
    what="the canary's location permission seen"; fault="refused (the store shows no such grant)"
  else
    what="location permission not determined"; fault="refused (the store still holds the canary's or Haven's)"
  fi
  while :; do
    told=0
    if grants="$(location_grants "$1")"; then
      told=1
      if [[ "$2" == granted ]]; then
        ! grep -qF "${CANARY_ID}" <<<"${grants}" || { said "${what}" 0; return; }
      else
        grep -qF -e "${CANARY_ID}" -e "${BUNDLE_ID}" <<<"${grants}" || { said "${what}" 0; return; }
      fi
    fi
    (( SECONDS < deadline )) || break
    sleep 1
  done
  (( told )) || fault="could not tell (the location daemon's store was not read)"
  echo "reset: ${what}: ${fault}"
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
  builds_gone || ok=1
  ports_closed || ok=1
  host_files_gone || ok=1
  remove_app "$1"
  app_gone "$1" || ok=1
  sim_step "the keychain emptied" keychain "$1" reset || ok=1
  sim_step "the canary granted location" privacy "$1" grant location "${CANARY_ID}" || ok=1
  location_permission "$1" granted || ok=1
  # Location by the canary's name: without one, `reset all` and `reset location`
  # exit 0 on Xcode 27 and leave every app's answer to it (run 52276149342).
  # Haven's went with the app, above, and the proof below looks for both. What
  # `reset all` does to the other permissions is not measured.
  sim_step "every app's other permissions reset" privacy "$1" reset all || ok=1
  sim_step "the canary's location permission reset" privacy "$1" reset location "${CANARY_ID}" || ok=1
  location_permission "$1" undetermined || ok=1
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
    # A simulator that died since the last lane, or beside the cold build, is
    # booted again here, before any app of this lane runs on it.
    if ! ios_sim_checkpoint "$2"; then
      echo gone > "${dir}/reset"
    elif lane_reset "$2"; then
      echo "HAVEN_WIRE_SENTINEL:$(openssl rand -hex 16)" > "${dir}/sentinel"
      date '+%Y-%m-%d %H:%M:%S' > "${dir}/start"
      echo proven > "${dir}/reset"
    fi
  fi
  if [[ "$(cat "${dir}/reset")" == gone ]]; then
    echo "::error::lane $1 is not driven: the simulator was gone before any app of it ran."
    exit 3
  fi
  if [[ "$(cat "${dir}/reset")" != proven ]]; then
    echo "::error::lane $1 is not driven: the reset before it was not proven done (the \`reset:\` lines say which step), so it could not be told from the lane before."
    exit 3
  fi
  # A lane's own runner builds first and then asks for the simulator itself.
  # Nothing of the lane has run on it when that build ends, so one that died
  # beside it is booted again, as in a job of its own. Once: a second attempt
  # follows an app that may have run.
  if [[ ! -f "${dir}/driven" && "$(field "${row}" runner)" != null ]]; then ios_sim_fresh_checkpoint; fi
  export_lane_env "${row}" "${dir}"
  : > "${dir}/driven"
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

# in_window <start> <file> <fewest entries> — the export has that many entries,
# and none is from before the lane: a sink that spans two lanes is searched for
# one lane's needles only.
in_window() {
  # Bytes, not characters: the full export's cut can split one.
  LC_ALL=C awk -v start="$1" -v fewest="$3" '
    /^[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9] [0-9][0-9]:[0-9][0-9]:[0-9][0-9]\.[0-9]+[+-][0-9][0-9][0-9][0-9] / {
      n++; if (substr($0, 1, 19) < start) early = 1
    }
    END { exit !(n >= fewest && !early) }' "$2"
}

# read_log <what> <command...> — one step of reading the simulator's log. One
# that was cut off or failed may have left a part, and a part that names nothing
# would pass for a clean whole.
read_log() {
  local what="$1" left=$(( log_deadline - SECONDS )) rc=0
  shift
  if (( left > 0 )); then ios_sim_bounded "${left}" "$@" || rc=$?; else rc=124; fi
  case "${rc}" in
    0) return 0 ;;
    124) echo "::error::${what} was cut off: the reads of it have ${log_secs} s together, so this lane's log may not be whole." >&2 ;;
    *) echo "::error::${what} failed (exit ${rc}), so this lane's log may not be whole." >&2 ;;
  esac
  return 3
}
app_export() { # <archive> <start>
  log show --archive "$1" --start "$2" --style syslog --info --debug \
    --predicate 'subsystem == "frb_user" OR process == "Runner"' 2>/dev/null
}
full_export() { # <archive> <start>
  log show --archive "$1" --start "$2" --style syslog 2>/dev/null | tail -c "${SIM_LOG_FULL_CAP_BYTES}"
}
# What ends a backgrounded app is never written by the app: the daemons' lines
# that name it, which the full export's cap can lose
# (e2e-ios-background-publish.yml says why).
lifecycle_export() { # <archive> <start>
  log show --archive "$1" --start "$2" --style syslog --info \
    --predicate 'process != "Runner" AND eventMessage CONTAINS "oblivioustech"' 2>/dev/null \
    | tail -c "${SIM_LOG_LIFECYCLE_CAP_BYTES}"
}
# log_budget <row> — the seconds the reads have together.
log_budget() {
  if has_recorder "$1"; then echo "${LOG_SECS}"; else
    echo $(( LOG_SECS + ($(wc -w <<<"${WIRE_ORACLES}") + 1) * ORACLE_SECS ))
  fi
}

# collect <row> <dir> <stage> — the lane's logs. 3 when the simulator's log may
# not be whole, or is not this lane's window alone; the latter is not staged.
collect() {
  local archive="${HOST_TMP}/sim.logarchive" start f transcript rc=0 log_secs log_deadline
  log_secs="$(log_budget "$1")"
  log_deadline=$(( SECONDS + log_secs ))
  start="$(cat "$2/start")"
  rm -rf "${archive:?}"
  # The lane's part of the device's log alone: the third lane's job is hours
  # old, and a whole archive could outlast the bound.
  read_log "collecting the simulator's log" bash -c 'exec xcrun simctl spawn "$1" log collect --start "$2" --output "$3" >/dev/null 2>&1' \
    _ "$(cat "$2/udid")" "${start}" "${archive}" || rc=3
  read_log "reading the app's lines of it" app_export "${archive}" "${start}" > "$3/sim-unified.log" || rc=3
  read_log "reading all of it" full_export "${archive}" "${start}" > "$3/sim-unified-full.log" || rc=3
  if has_lifecycle_log "$1"; then
    read_log "reading the system's lines about the app" lifecycle_export "${archive}" "${start}" > "$3/sim-lifecycle.log" || rc=3
    [[ -s "$3/sim-lifecycle.log" ]] || echo "sim-lifecycle: no daemon line named the app here" > "$3/sim-lifecycle.log"
  fi
  rm -rf "${archive:?}"
  for f in sim-unified.log sim-unified-full.log sim-lifecycle.log; do
    [[ -e "$3/${f}" ]] || continue
    # The system may have said nothing of the app.
    if ! in_window "${start}" "$3/${f}" "$([[ "${f}" == sim-lifecycle.log ]] && echo 0 || echo 1)"; then
      rm -f "$3/${f}"
      echo "::error::${f} is empty or holds entries from before this lane, so it cannot be judged by this lane's needles; it is not kept."
      rc=3
    fi
  done
  f="$(transcript_of "$1")"
  # The runner copies its transcript when an attempt ends, so a newer original
  # is that of a later attempt that was killed.
  transcript="${HOST_TMP}/${f}"
  [[ ! "${DRIVE_LOG}" -nt "${transcript}" ]] || transcript="${DRIVE_LOG}"
  cp "${transcript}" "$3/${f}" 2>/dev/null || true
  for f in $(logs_of "$1"); do cp "${HOST_TMP}/${f}" "$3/${f}" 2>/dev/null || true; done
  [[ "$(field "$1" servers)" == none ]] \
    || cp "${HOST_TMP}/haven-local-relay.log" "$3/relay.log" 2>/dev/null || true
  if has_recorder "$1"; then
    cp "${HOST_TMP}/haven-local-relay-gated.log" "$3/relay-gated.log" 2>/dev/null || true
    cp "${HOST_TMP}/haven-wire-proxy.log" "$3/wire-proxy.log" 2>/dev/null || true
    oracle_bounded bash tooling/e2e/ci/summarize-wire-journal.sh "${WIRE_JOURNAL}" "$3/wire-summary.log" || true
  elif [[ "$(field "$1" servers)" == profile ]]; then
    for f in ${PROFILE_PORTS}; do cp "${HOST_TMP}/haven-local-relay-profile-${f}.log" "$3/relay-profile-${f}.log" 2>/dev/null || true; done
    cp "${HOST_TMP}/haven-local-blossom-3000.log" "$3/blossom-primary.log" 2>/dev/null || true
    cp "${HOST_TMP}/haven-local-blossom-3002.log" "$3/blossom-fallback.log" 2>/dev/null || true
  fi
  return "${rc}"
}

# seal_late — the needles of a lane none of whose attempts left a manifest: what
# the test declared, if it got that far, and otherwise the constants. Without
# them the scan reads the logs for key material alone, and they are the evidence
# of why the drive ended so early.
seal_late() (
  local dir="${HOST_TMP}/haven-soak/needles" profile=host word
  local -a more=()
  # shellcheck source=tooling/e2e/ci/logscan-gate.sh
  source "${BATCH_DIR}/logscan-gate.sh"
  ! compgen -G "${dir}/*.needles.decl" >/dev/null || profile=proxy
  # `host` for the lane's own endpoints alone: the floors it adds for `proxy` are
  # an Android drive's.
  # Blossom under the address it binds, as run-ios-sim-scenario.sh's own seal.
  HAVEN_E2E_BLOSSOM_URLS="${HAVEN_E2E_BLOSSOM_URLS:-}"
  HAVEN_E2E_BLOSSOM_URLS="${HAVEN_E2E_BLOSSOM_URLS//localhost/127.0.0.1}"
  while IFS= read -r word; do more+=("${word}"); done < <(logscan_android_seal_args host)
  [[ -z "${HAVEN_B4_GEO_LAT:-}" ]] || more+=(--host-decl "coordinate=${HAVEN_B4_GEO_LAT},${HAVEN_B4_GEO_LON}")
  RELAY_URL="${HAVEN_E2E_RELAY}" logscan_seal "${profile}" "${dir}" ${more[@]+"${more[@]}"}
)

# drive_class <row> <dir> <outcome> — what the drive says, by its code and the
# verdict its runner recorded.
drive_class() {
  local rc
  rc="$(cat "$2/drive.rc" 2>/dev/null || echo none)"
  if [[ "$3" == success && "${rc}" == 0 ]]; then echo pass; return; fi
  case "$(ios_retry_verdict_field "$(HAVEN_IOS_RETRY_STATE_DIR="$2/retry" ios_retry_verdict_file "$(field "$1" scenario)")" 1)" in
    infrastructure) echo infra ;;
    # A lane's own runner records every failure, its refusals (exit 2) too.
    genuine) if [[ "${rc}" == 2 ]]; then echo harness; else echo product; fi ;;
    absent) if [[ "${rc}" == 2 ]]; then echo harness; else echo unproven; fi ;;
    *) echo unproven ;;
  esac
}

cmd_finish() { # <lane> <outcome>
  local row dir="${STATE}/$1" stage class detail driven=idle oracle_rc=0 scan_rc=0 window_rc=0 bound_rc=0 late_rc=""
  local -a summary=()
  if [[ -z "$1" ]]; then echo "this slot holds no lane"; return 0; fi
  row="$(lane_of "$1")"
  mkdir -p -m 0700 "${dir}"
  if [[ -f "${STATE}/sim.down" ]]; then
    class=not-run; detail="infrastructure: the simulator could not be booted again after an earlier lane"
  elif [[ "$2" == skipped || ! -f "${dir}/reset" ]]; then
    class=not-run; detail="its step did not run"
  elif [[ "$(cat "${dir}/reset")" == gone ]]; then
    class=infra; detail="the simulator was gone before any app of it ran, so nothing was driven"
  elif [[ "$(cat "${dir}/reset")" != proven ]]; then
    class=unproven; detail="the reset before it was not proven done, so nothing was driven"
  else
    cd "${REPO_ROOT}"
    export_lane_env "${row}" "${dir}"
    # The oracles' name for the recorder's journal.
    export WIRE_JOURNAL="${HOST_TMP}/haven-wire-journal.ndjson"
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
    if ! compgen -G "${HOST_TMP}/haven-soak/needles/*.needles.json" >/dev/null; then
      late_rc=0
      seal_late || late_rc=$?
    fi
    STAGE="${stage}" LANE_STATE="${dir}" bash -c "$(scan_cmd "${row}")"' "$@"' _ ${summary[@]+"${summary[@]}"} || scan_rc=$?
    if (( scan_rc == 1 )); then
      rm -rf "${stage:?}"
      mkdir -p "${stage}"
      echo "Logs withheld: the log-privacy gate tripped on them." > "${stage}/LEAK_DETECTED.txt"
    elif [[ "${late_rc:-0}" != 0 || "${scan_rc}" != [034] ]]; then
      # No needles, or a scanner that did not do its work or was killed at it:
      # these were read for key material and maybe for no identifier.
      rm -rf "${stage:?}"
      mkdir -p "${stage}"
      echo "Logs withheld: they could not be searched for identifiers." > "${stage}/NOT_SCANNED.txt"
    fi
    mv "${stage}" "${OUT}/$1"
    # A late seal is for the logs' sake. The drive proved no more for it than
    # one without needles does: the scan's own code for that.
    [[ -z "${late_rc}" || "${scan_rc}" != 0 ]] || scan_rc=4
    (( scan_rc != 0 )) || scan_rc="${window_rc}"
    rm -f "${HOST_TMP:?}"/haven-soak/needles/*.needles.decl "${HOST_TMP:?}"/haven-soak/needles/*.needles.json "${HOST_TMP:?}"/haven-soak/needles/*.canaries.json
    detail="drive ${class} (rc $(cat "${dir}/drive.rc" 2>/dev/null || echo none)), oracles rc ${oracle_rc}, scan rc ${scan_rc}"
    if (( oracle_rc == 1 || scan_rc == 1 )); then class=product
    elif [[ "${class}" == pass ]] && (( oracle_rc != 0 || scan_rc != 0 )); then class=unproven; fi
  fi
  if [[ -f "${dir}/udid" && ! -f "${STATE}/sim.down" ]]; then
    # A lane's own runner may have stopped before it had the simulator.
    [[ ! -f "${dir}/driven" ]] || ! ios_sim_handed_over || driven=driven
    ios_sim_lane_boundary "$(cat "${dir}/udid")" "${driven}" || bound_rc=$?
    (( bound_rc != 3 )) || : > "${STATE}/sim.down"
    if [[ "${bound_rc}" != 0 && "${driven}" == driven ]]; then class=product; detail="${detail}; the simulator was lost during it"; fi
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
readonly PLAN_LINE='        run: bash tooling/e2e/ci/ios-batch.sh plan "${HAVEN_BATCH}" >> "${GITHUB_OUTPUT}"'
readonly SERVERS_LINE='        run: bash tooling/e2e/ci/ios-batch.sh servers "${HAVEN_BATCH}"'
readonly CONFIGURE_LINE='        run: bash tooling/e2e/ci/ios-batch.sh configure "${HAVEN_BATCH}"'
readonly BOOT_LINE='        run: bash tooling/e2e/ci/boot-ios-sim.sh "iPhone 17"'
readonly PREBUILD_CAP_LINE='        timeout-minutes: ${{ fromJSON(steps.plan.outputs.prebuild_cap) }}'
readonly PREBUILD_LINE='        run: bash tooling/e2e/ci/ios-batch.sh prebuild "${HAVEN_BATCH}"'

indent() { sed "s/^/$1/"; }

# render_batch <file> <batch> <job cap> — the workflow's one job as that batch
# runs it: its caps, each slot's environment and commands written in, and the
# slots it does not use gone.
render_batch() {
  local file="$1" batch="$2" cap="$3" line n=0 row="" id="" skip=0 blk="          " quoted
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
        # What `plan` leaves in GITHUB_ENV, before anything is built.
        two_archs "${batch}" || echo '      FLUTTER_XCODE_ARCHS: arm64'
        # What a runner infers from a recorder's exports; the lane without one
        # says `host` in its own step.
        ! jq -e --arg b "${batch}" 'any(.ios_batches[] | select(.id == $b) | .lanes[]; .servers == "recorder")' "${MANIFEST}" >/dev/null \
          || echo '      HAVEN_LOGSCAN_PROFILE: proxy' ;;
      "${SERVERS_LINE}") echo "        run: $(servers_cmd "${batch}")" ;;
      "${CONFIGURE_LINE}") echo "        run: $(build_cmd "${batch}" --config-only)" ;;
      "${PREBUILD_CAP_LINE}") echo "        timeout-minutes: $(prebuild_cap_of "${batch}")" ;;
      "${PREBUILD_LINE}")
        echo "        run: $(build_cmd "${batch}" --build-only)"
        if two_archs "${batch}"; then
          printf '%s\n' '      - name: Check that both simulator architectures were built' '        run: |'
          archs_cmd | indent "${blk}"
        fi ;;
      # The quotes come from a variable: bash 5.2 expands nothing between literal ones here.
      *"steps.plan.outputs.lane${n} != ''"*) quoted="'${id}'"; echo "${line/steps.plan.outputs.lane${n}/${quoted}}" ;;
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
  for n in '  batch:' '    timeout-minutes: ${{ inputs.job_cap }}' '      HAVEN_BATCH: ${{ inputs.batch }}' "${PLAN_LINE}" "${SERVERS_LINE}" "${CONFIGURE_LINE}" "${BOOT_LINE}" "${PREBUILD_CAP_LINE}" "${PREBUILD_LINE}"; do
    [[ "$(grep -cxF -- "${n}" <<<"${code}")" == 1 ]] || die "${WORKFLOW_REL} must hold this line once: ${n}"
  done
  # The plan says which architectures the rest builds, and the boot ends by
  # asking Xcode about the configured project.
  [[ "$(grep -xF -e "${PLAN_LINE}" -e "${CONFIGURE_LINE}" -e "${BOOT_LINE}" -e "${PREBUILD_LINE}" <<<"${code}")" == "$(printf '%s\n' "${PLAN_LINE}" "${CONFIGURE_LINE}" "${BOOT_LINE}" "${PREBUILD_LINE}")" ]] \
    || die "${WORKFLOW_REL} must plan, then configure the app, then boot, then build"
  ! grep -q 'continue-on-error' <<<"${code}" || die "${WORKFLOW_REL}: a step before the lanes is continue-on-error"
  {
    sed -n '1,/^jobs:$/p' "${workflow}"
    while read -r batch cap; do
      render_batch "${workflow}" "${batch}" "${cap}"
    done < <(callers | awk '$2 != "*" { print $2, $3 }' | sort -u)
  } > "${out}"
  if grep -nE '^[^#]*(steps\.plan\.outputs\.|ios-batch\.sh (attempt|servers|configure|prebuild|stop))' "${out}" >&2 \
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
  readonly SELF_TEST_CASES=439
  readonly UDID=SIM-UDID-4711
  readonly PINS="${REPO_ROOT}/tooling/e2e/ios-lanes.pins.txt"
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
  sed -e "s|^HOST_TMP=.*|HOST_TMP='${tmp}/host'|" -e 's/^RESET_SECS=.*/RESET_SECS=2/' -e 's/^LOG_SECS=.*/LOG_SECS=5/' -e 's/^GONE_SECS=.*/GONE_SECS=1/' \
    "${BATCH_DIR}/ios-batch.sh" > "${T}/tooling/e2e/ci/ios-batch.sh"
  cp "${BATCH_DIR}"/{ios-sim-lib,ios-flake-lib,drive-log-lib,wire-oracles-lib}.sh "${BATCH_DIR}"/{logscan-gate,host-needles}.sh "${T}/tooling/e2e/ci/"
  cp "${MANIFEST}" "${T}/tooling/e2e/lanes.json"
  cp "${REPO_ROOT}/${WORKFLOW_REL}" "${REPO_ROOT}"/.github/workflows/{ci,e2e-nightly}.yml "${T}/.github/workflows/"
  cp "${PINNED_IDS_FILE}" "${T}/scripts/ci/"
  local f want
  while IFS= read -r f; do mkdir -p "${T}/haven/$(dirname "${f}")"; : > "${T}/haven/${f}"; done \
    < <(jq -r '.ios_batches[].lanes[].scenario' "${MANIFEST}")
  # A lane's own runner: the lines of the real one that `validate` reads, its
  # transcripts, its checkpoint between a build (FAKE_BUILD=dies: the simulator
  # dies beside it) and the shared runner, and the location the real one sets,
  # set last so that the drive finds only what the lane before left.
  while IFS=$'\t' read -r f want; do
    { printf '%s\n' '#!/usr/bin/env bash' 'SCRIPT_DIR="$(dirname "$0")"; SIM_UDID="$1"' 'echo "${0##*/} $*" >> "${FAKE_CALLS}"'
      grep -E '^readonly (SCENARIO_FILE|SIM_RUNNER)=' "${BATCH_DIR}/${f}" || true
      printf '%s\n' 'source "${SCRIPT_DIR}/ios-sim-lib.sh"' \
        '[[ "${FAKE_BUILD:-}" != dies ]] || echo Shutdown > "${FAKE}/sim/state"' \
        'record() { w=genuine; (( $1 != 3 )) || w=infrastructure; printf "%s\t1\tr\n" "$w" > "${HAVEN_IOS_RETRY_STATE_DIR}/haven-ios-retry-verdict-${SCENARIO_FILE//\//-}"; }' \
        "trap 'record \$?' EXIT"
      grep -E '^ *ios_sim_checkpoint "' "${BATCH_DIR}/${f}" | sed 's/return/exit/' || true
      printf '%s\n' 'trap - EXIT' "touch ${want}" 'rc=0; bash "${SIM_RUNNER}" "${SCENARIO_FILE}" "$1" || rc=$?'
      grep -oE 'xcrun simctl location .* set "[^"]*"' "${BATCH_DIR}/${f}" | sed 's|$| >/dev/null 2>\&1|' || true
      echo 'exit "${rc}"'
    } > "${T}/tooling/e2e/ci/${f}"
  done < <(jq -r --arg host "${tmp}/host/" '.ios_batches[].lanes[] | select(.runner) | [.runner, (.logs | map($host + .) | join(" "))] | @tsv' "${MANIFEST}")
  # A runner that differs from the auth tier's in this alone.
  grep -v 'ios_sim_checkpoint' "${T}/tooling/e2e/ci/run-b7-ios-auth-tier.sh" > "${T}/tooling/e2e/ci/run-blind.sh"
  cp "${T}/tooling/e2e/lanes.json" "${tmp}/lanes.json"
  cp "${T}/${WORKFLOW_REL}" "${tmp}/workflow.yml"

  # Every other script: one line per call, and the code FAKE_RC names for it.
  local stub='#!/usr/bin/env bash
n="${0##*/}"
echo "${n} $*${HAVEN_WIRE_PROXY_ROUTES:+ ${HAVEN_WIRE_PROXY_ROUTES}}" >> "${FAKE_CALLS}"
[[ " ${FAKE_RC:-} " =~ " ${n}="([0-9]+)" " ]] && exit "${BASH_REMATCH[1]}"
exit 0'
  for f in {start,stop}-{local-relay,profile-relays,local-blossom,wire-proxy} prebuild-ios-app boot-ios-sim \
           check-proxy-sidecar-summary check-wire-journal check-wire-planes check-wire-correlation; do
    printf '%s\n' "${stub}" > "${T}/tooling/e2e/ci/${f}.sh"
  done
  cat > "${T}/tooling/e2e/ci/rotate-needle-dir.sh" <<'SH'
#!/usr/bin/env bash
echo "rotate-needle-dir.sh" >> "${FAKE_CALLS}"
rm -f "${FAKE}"/host/haven-soak/needles/*
SH
  cat > "${T}/tooling/e2e/ci/summarize-wire-journal.sh" <<'SH'
#!/usr/bin/env bash
echo "summarize-wire-journal.sh ${1##*/}" >> "${FAKE_CALLS}"
echo summary > "$2"
SH
  # The scanner's seal: the real one's arguments, and a manifest that is the
  # values it was given, one a line.
  mkdir -p "${T}/tooling/logscan/target/release"
  cat > "${T}/tooling/logscan/target/release/haven-logscan" <<SH
#!/usr/bin/env bash
bash "${BATCH_DIR}/fixtures/fake-haven-logscan.sh" "\$@" || exit \$?
echo "haven-logscan \$*" >> "\${FAKE_CALLS}"
shift
while [[ \$# -gt 0 ]]; do
  case "\$1" in
    --host-decl) values="\${values:-}\${2#*=}
" ;;
    --decl) values="\${values:-}\$(cat "\$2")
" ;;
    --out) out="\$2" ;;
  esac
  shift 2
done
printf '%s' "\${values}" > "\${out}"
SH
  # The scan: a manifest's values in a file are a leak; with no manifest, or a
  # file that is not there, it cannot judge.
  cat > "${T}/tooling/e2e/ci/scan-logs.sh" <<'SH'
#!/usr/bin/env bash
echo "scan-logs.sh $*" >> "${FAKE_CALLS}"
rc="${FAKE_SCAN:-0}"
m="$(ls "${FAKE}"/host/haven-soak/needles/*.needles.json 2>/dev/null)" || { (( rc )) || rc=4; }
for a in "$@"; do
  [[ "$a" == *=/* ]] || continue
  for p in $(tr , ' ' <<<"${a#*=}"); do
    if [[ ! -f "$p" ]]; then (( rc == 1 )) || rc=3
    elif [[ -n "$m" ]] && grep -qFf "$m" "$p"; then rc=1; fi
  done
done
exit "${rc}"
SH
  # A drive: what it can see of the lane before, then what it leaves itself.
  cat > "${T}/tooling/e2e/ci/run-ios-sim-scenario.sh" <<'SH'
#!/usr/bin/env bash
echo "run-ios-sim-scenario.sh $*" >> "${FAKE_CALLS}"
env > "${FAKE}/drive-env"
ls "${FAKE}/host" "${FAKE}/host/haven-soak/needles" 2>/dev/null | grep -E '^(flutter-ios|haven-wire|haven-local|ios-logscan|last-)' > "${FAKE}/leftovers"
for f in haven keychain location; do [[ ! -e "${FAKE}/sim/$f" ]] || echo "$f" >> "${FAKE}/leftovers"; done
[[ ! -s "${FAKE}/sim/privacy" ]] || echo privacy >> "${FAKE}/leftovers"
s="${1##*/}"
printf '%s\n' 'wire-journal sentinel acked as 1 conn=c-1' 'announced MLS group id #2' > "${FAKE}/host/flutter-ios-test.log"
[[ -n "${FAKE_KILLED:-}" ]] || cp "${FAKE}/host/flutter-ios-test.log" "${FAKE}/host/flutter-ios-test.${s%.dart}.log"
printf 'aa\nbb\n' > "${FAKE}/host/ids"
echo "${FAKE}/host/ids" > "${FAKE}/host/haven-wire-proxy.mlsgroupidpath"
mkdir -p "${FAKE}/host/haven-soak/needles"
for f in haven-local-relay{,-gated,-profile-7778,-profile-7779,-profile-7780}.log haven-local-blossom-{3000,3002}.log haven-wire-proxy.log haven-wire-journal.ndjson; do
  echo x > "${FAKE}/host/$f"
done
[[ -n "${FAKE_KILLED:-}" ]] || echo "what this drive minted" > "${FAKE}/host/haven-soak/needles/last-run.needles.json"
[[ -z "${FAKE_DECLARED:-}" ]] || echo "${FAKE_DECLARED}" > "${FAKE}/host/haven-soak/needles/run.needles.decl"
touch "${FAKE}/sim/haven" "${FAKE}/sim/keychain"
echo com.oblivioustech.haven > "${FAKE}/sim/privacy"
if [[ -n "${FAKE_LOSE:-}" ]]; then echo Shutdown > "${FAKE}/sim/state"; fi
if [[ -n "${FAKE_WORD:-}" ]]; then
  printf '%s\t1\tr\n' "${FAKE_WORD}" > "${HAVEN_IOS_RETRY_STATE_DIR}/haven-ios-retry-verdict-${1//\//-}"
fi
exit "${FAKE_DRIVE:-0}"
SH
  # The simulator. FAKE_SIM is `<verb>=<code>`, `<verb>=hang` or `listapps=empty`;
  # sim/privacy holds the apps it has granted location. FAKE_GRANTS is a command
  # that lies about them: `none` grants nothing, `kept` resets nothing and
  # `haven` is an uninstall that leaves Haven's, all with exit 0. Otherwise as
  # measured on Xcode 27 (run 52276149342): a reset that names an app, and an
  # uninstall, take that app's away; a reset that names none exits 0 and takes
  # none.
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
ungrant() { left="$(grep -vxF -- "$1" "${FAKE}/sim/privacy")"; printf '%s' "${left:+${left}
}" > "${FAKE}/sim/privacy"; }
case "$1" in
  listapps)
    [[ " ${FAKE_SIM:-} " == *" listapps=empty "* ]] || echo '"com.apple.Preferences" = {'
    [[ ! -e "${FAKE}/sim/haven" ]] || echo '"com.oblivioustech.haven" = {' ;;
  uninstall)
    (( rc )) || rm -f "${FAKE:?}/sim/haven"
    [[ "${rc}" != 0 || "${FAKE_GRANTS:-}" == haven ]] || ungrant "$3" ;;
  keychain) (( rc )) || rm -f "${FAKE:?}/sim/keychain" ;;
  privacy)
    case "${rc}:$3:${FAKE_GRANTS:-}" in
      0:grant:none | 0:reset:kept) ;;
      0:grant:*) echo "$5" >> "${FAKE}/sim/privacy" ;;
      0:reset:*) [[ -z "${5:-}" ]] || ungrant "$5" ;;
    esac ;;
  location)
    if [[ "$3" == set ]]; then : > "${FAKE}/sim/location"; elif (( ! rc )); then rm -f "${FAKE:?}/sim/location"; fi
    [[ -z "${FAKE_DIES:-}" ]] || echo Shutdown > "${FAKE}/sim/state" ;;
  boot) (( rc )) || echo Booted > "${FAKE}/sim/state" ;;
  spawn) [[ "$*" != *'log collect'* ]] || echo archive > "${*: -1}" ;;
esac
exit "${rc}"
SH
  # The location daemon's store, in the form run-b7-ios-auth-tier.sh prints from
  # an Xcode 27 simulator; another app of the system has an answer of its own.
  cat > "${tmp}/bin/plutil" <<'SH'
#!/usr/bin/env bash
[[ "$*" == "-p ${HOME}/Library/Developer/CoreSimulator/Devices/${FAKE_UDID}/data/Library/Caches/locationd/clients.plist" && "${FAKE_STORE:-}" != unread ]] || exit 1
echo '{'
{ echo com.apple.other 4; echo com.apple.never 0; sed 's/$/ 2/' "${FAKE}/sim/privacy" 2>/dev/null; } | while read -r id n; do
  printf '  "i%s:" => {\n    "Authorization" => %s\n    "BundleId" => "%s"\n  }\n' "${id}" "${n}" "${id}"
done
echo '}'
SH
  cat > "${tmp}/bin/log" <<'SH'
#!/usr/bin/env bash
echo "log $*" >> "${FAKE_CALLS}"
[[ "${FAKE_LOG:-}" != empty ]] || exit 0
[[ "$*" != *oblivioustech* || "${FAKE_DAEMONS:-}" != silent ]] || exit 0
echo 'Timestamp                       (process)[PID]'
[[ "${FAKE_LOG:-}" != early ]] || echo '2001-01-01 00:00:00.000001+0000  localhost Runner[1]: another lane'
echo "$(date '+%Y-%m-%d %H:%M:%S').000001+0000  localhost Runner[1]: ${FAKE_SAYS:-a line}"
[[ "${FAKE_LOG:-}" != hang ]] || exec /bin/sleep 20
[[ "${FAKE_LOG:-}" != fails ]] || exit 1
SH
  # Whether a build of the lane before still runs; for the rest, the real one.
  printf '%s\n' '#!/usr/bin/env bash' '[[ "$*" != *xcodebuild* ]] || exit "${FAKE_PGREP:-1}"' "exec '$(command -v pgrep)' \"\$@\"" > "${tmp}/bin/pgrep"
  printf '%s\n' '#!/usr/bin/env bash' '[[ " ${FAKE_PORTS:-} " == *" ${*: -1} "* ]]' > "${tmp}/bin/nc"
  printf '%s\n' "${stub}" | sed 's|^n=.*|n="${1##*/}"; shift|' > "${tmp}/bin/dart"
  printf '%s\n' "${stub}" | tee "${tmp}/bin/cargo" > "${tmp}/bin/flutter"
  printf '%s\n' '#!/usr/bin/env bash' 'echo "lipo $*" >> "${FAKE_CALLS}"; echo "${FAKE_ARCHS:-x86_64 arm64}"' > "${tmp}/bin/lipo"
  printf '%s\n' '#!/usr/bin/env bash' '[[ "$1" != --env ]] || echo HAVEN_FLUTTER_VERSION=pinned >> "${GITHUB_ENV}"' > "${T}/scripts/ci/check_flutter_pinned.sh"
  # ios_sim_bounded looks once a second; a stub has answered long before.
  printf '%s\n' '#!/bin/sh' 'exec /bin/sleep 0.02' > "${tmp}/bin/sleep"
  printf '%s\n' '#!/bin/sh' 'echo "System-wide memory free percentage: 40%"' > "${tmp}/bin/memory_pressure"
  chmod +x "${tmp}"/bin/* "${T}/tooling/logscan/target/release/haven-logscan"

  fresh() { # a new job, on a Mac and a simulator that hold another run's things
    rm -rf "${tmp:?}"/{host,sim,rt,sim-state,calls,summary}
    mkdir -p "${tmp}/host/haven-soak/needles" "${tmp}/sim" "${tmp}/rt" "${tmp}/sim-state"
    echo Booted > "${tmp}/sim/state"
    echo com.oblivioustech.haven > "${tmp}/sim/privacy"
    touch "${tmp}/calls" "${tmp}"/sim/{haven,keychain,location} "${tmp}"/host/{b7-ios-always.log,flutter-ios-test.log,haven-wire-journal.ndjson,haven-local-relay.log,haven-local-blossom-3000.log} \
      "${tmp}/host/haven-soak/needles/last-run.canaries.json"
    cp "${tmp}/lanes.json" "${T}/tooling/e2e/lanes.json"
    cp "${tmp}/workflow.yml" "${T}/${WORKFLOW_REL}"
  }
  ib() { # ib [VAR=value...] <verb> [args]: the script under test
    local -a v=()
    while [[ "$1" == *=* ]]; do v+=("$1"); shift; done
    # BARE=1 keeps out what the shell this runs in has set.
    env ${BARE:+-i} -u HAVEN_LANE_REPO_ROOT HOME="${HOME}" PATH="${tmp}/bin:${PATH}" RUNNER_TEMP="${tmp}/rt" HAVEN_IOS_SIM_STATE_DIR="${tmp}/sim-state" \
      GITHUB_STEP_SUMMARY="${tmp}/summary" FAKE="${tmp}" FAKE_CALLS="${tmp}/calls" FAKE_UDID="${UDID}" \
      ${v[@]+"${v[@]}"} bash "${T}/tooling/e2e/ci/ios-batch.sh" "$@"
  }
  # slot <lane> [VAR=value...]: a slot's three steps, as the workflow runs them,
  # its drive attempted once.
  slot() {
    local lane="$1" out=success
    shift
    ib "$@" attempt "${lane}" "${UDID}" >"${tmp}/last-attempt" 2>&1 || out=failure
    cat "${tmp}/last-attempt" >> "${tmp}/all-output"
    ib "$@" stop >>"${tmp}/all-output" 2>&1
    ib "$@" finish "${lane}" "${out}"
  }
  quiet() { "$@" >>"${tmp}/all-output" 2>&1 || true; }
  result() { cut -f1 "${tmp}/rt/ios-batch/$1/result" 2>/dev/null || echo none; }
  calls() { grep -E "$1" "${tmp}/calls" || true; }

  # --- 1. the manifest ---------------------------------------------------------
  fresh
  says "the committed manifest validates" 0 "lane1=ios-core-poll" ib plan ios-core
  is "the plan's caps, two attempts and what surrounds them" "$(printf '%s\n' prebuild_cap=35 lane1_{attempt=30,step_cap=65} lane2_{attempt=20,step_cap=45} lane3_{attempt=45,step_cap=95})" \
    "$(grep _ "${tmp}/out")"
  local label mutation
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
no word on the servers|servers must be|del(.ios_batches[0].lanes[0].servers)
servers it does not know|servers must be|.ios_batches[0].lanes[0].servers = true
a runner that is a command|runner must be|.ios_batches[1].lanes[0].runner = "run-b7-ios-auth-tier.sh x; true"
a runner that does not exist|does not drive|.ios_batches[1].lanes[0].runner = "run-gone.sh"
a runner of another scenario|does not drive|.ios_batches[1].lanes[0].runner = "run-b4-ios-real-gps.sh"
a runner that never asks for the simulator|does not ask for the simulator|.ios_batches[1].lanes[0].runner = "run-blind.sh"
a transcript that is a path|logs must be|.ios_batches[1].lanes[0].logs = ["../x.log"]
a lane after one that sets a location|the lane must be the last of its batch|.ios_batches[1].lanes |= reverse
a fractional attempt|attempt_min must be|.ios_batches[0].lanes[0].attempt_min = 1.5
no HAVEN_LIVE_SYNC|must declare HAVEN_LIVE_SYNC|del(.ios_batches[0].lanes[0].env.HAVEN_LIVE_SYNC)
a public relay|not loopback|.ios_batches[0].lanes[0].env.HAVEN_E2E_RELAY = "wss://relay.example.com"
a row turning the scan off|not a define of the app|.ios_batches[0].lanes[0].env.HAVEN_LOGSCAN = "false"
an env value that is more than one word|plain one-line|.ios_batches[0].lanes[0].env.HAVEN_E2E_X = "a $(id)"
an unknown field|unknown field|.ios_batches[0].lanes[0].retries = 3
a lane the pinned list lacks|PINNED_IOS_LANE_IDS|.ios_batches[0].lanes[0].id = "ios-other"
a word for a log|lifecycle_log must be|.ios_batches[0].lanes[0].lifecycle_log = "yes"
a word for an architecture|two_archs must be|.ios_batches[0].two_archs = "x86_64"
a batch no workflow calls|no workflow runs it|.ios_batches[0].id = "ios-other"
ROWS
  fresh
  says "a batch of one lane plans" 0 "lane1=ios-profile-sharing" ib plan ios-profile
  is "an unused slot is empty, its caps numbers" "$(printf 'lane3=\nlane3_attempt=1\nlane3_step_cap=1')" "$(grep '^lane3' "${tmp}/out")"
  says "a batch of one lane renders" 0 - ib render "${tmp}/all.yml"
  awk '/^  [a-z]/ { on = $0 == "  batch-ios-profile:" } on' "${tmp}/all.yml" > "${tmp}/one.yml"
  is "whose condition names its lane" 1 "$(grep -cF "&& 'ios-profile-sharing' != '' }}" "${tmp}/one.yml")"
  is "with one slot, one drive" 1 "$(grep -c 'command: .*run-ios-sim-scenario' "${tmp}/one.yml")"
  is "the servers each batch builds before its attempts" "$(printf 'cargo build --release --manifest-path tooling/e2e/%s/Cargo.toml\n' local-relay local-relay local-blossom)" \
    "$(: > "${tmp}/calls"; ib servers ios-core; ib servers ios-profile; calls .)"
  says "a cold build that lost an architecture is red" 1 "was not built for both arm64 and x86_64" ib FAKE_ARCHS=arm64 prebuild ios-profile
  says "an unused slot's finish is green" 0 "holds no lane" ib finish "" skipped
  for f in 's/job_cap: .*/job_cap: 361/' 's/job_cap: .*/job_cap: soon/' '/job_cap: /d'; do
    sed "${f}" "${REPO_ROOT}/.github/workflows/ci.yml" > "${T}/.github/workflows/ci.yml"
    says "refused: a caller with '${f}'" 2 "is not a number up to 360" ib plan ios-core
  done
  sed 's/batch: ios-core/batch: ios-typo/' "${REPO_ROOT}/.github/workflows/ci.yml" > "${T}/.github/workflows/ci.yml"
  says "refused: a caller of a batch the manifest lacks" 2 "the manifest does not hold" ib plan ios-core
  cp "${REPO_ROOT}/.github/workflows/ci.yml" "${T}/.github/workflows/"

  # A lane's id is a batch of that lane alone, built and judged as in its own.
  fresh
  says "a lane planned by itself" 0 - ib GITHUB_ENV="${tmp}/env-live" plan ios-core-live
  is "is one slot, with its own caps" "$(printf '%s\n' prebuild_cap=35 lane1=ios-core-live lane1_attempt=45 lane1_step_cap=95 lane2= lane2_attempt=1 lane2_step_cap=1 lane3= lane3_attempt=1 lane3_step_cap=1)" "$(cat "${tmp}/out")"
  is "is built for the one architecture" FLUTTER_XCODE_ARCHS=arm64 "$(cat "${tmp}/env-live")"
  says "a lane of the batch for two architectures" 0 "prebuild_cap=55" ib GITHUB_ENV="${tmp}/env-profile" plan ios-profile-sharing
  is "stays one for both" "" "$(cat "${tmp}/env-profile" 2>/dev/null || true)"
  is "each has its own servers, no other lane's" "$(printf 'cargo build --release --manifest-path tooling/e2e/%s/Cargo.toml\n' local-relay local-relay local-blossom)" \
    "$(: > "${tmp}/calls"; ib servers ios-core-live; ib servers ios-profile-sharing; calls .)"
  is "its cold build is for its own defines" "HAVEN_LIVE_SYNC=true bash tooling/e2e/ci/prebuild-ios-app.sh --build-only integration_test/e2e/e2e_combined.dart" \
    "$(build_cmd ios-core-live --build-only)"
  quiet slot ios-core-live
  says "and its verdict asks for that lane alone" 0 "| ios-core-live | pass |" ib verdict ios-core-live
  is "in a table of one" 1 "$(grep -c '^| ios-' "${tmp}/out")"
  sed 's/job_cap: .*/job_cap: 356/' "${REPO_ROOT}/.github/workflows/e2e-nightly.yml" > "${T}/.github/workflows/e2e-nightly.yml"
  says "refused: a cap for one planned lane below a batch's" 2 "is below a batch's" ib plan ios-core
  sed 's/job_cap: .*/job_cap: soon/' "${REPO_ROOT}/.github/workflows/e2e-nightly.yml" > "${T}/.github/workflows/e2e-nightly.yml"
  says "refused: one that is no number" 2 "is not a number up to 360" ib plan ios-core
  sed 's/lane-plan[.]outputs[.]ios/lane-plan.outputs.typed/' "${REPO_ROOT}/.github/workflows/e2e-nightly.yml" > "${T}/.github/workflows/e2e-nightly.yml"
  says "refused: a batch from anywhere but the plan" 2 "the manifest does not hold" ib plan ios-core
  cp "${REPO_ROOT}/.github/workflows/e2e-nightly.yml" "${T}/.github/workflows/"
  sed 's/batch: ios-core$/batch: ios-core-live/' "${REPO_ROOT}/.github/workflows/ci.yml" > "${T}/.github/workflows/ci.yml"
  says "refused: one lane in the place of its batch" 2 "the manifest does not hold" ib plan ios-core
  cp "${REPO_ROOT}/.github/workflows/ci.yml" "${T}/.github/workflows/"

  # A sourced helper that set one would be read by no lane's rule.
  is "these scripts alone set a simulated location" "$(printf '%s\n' run-b4-ios-real-gps.sh run-ios-bg-publish.sh)" \
    "$(cd "${BATCH_DIR}"; grep -lE "${SETS_LOCATION_RE}" -- *.sh | grep -vx ios-batch.sh)"

  # --- 2. each lane against the workflow whose lane it was, and against its pins ----
  compare_with_old_jobs
  held_to_pins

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
  is "and so does what is collected for it" 1 "$(calls 'log collect' | tail -n 1 | grep -cF -- "--start $(cat "${tmp}/rt/ios-batch/ios-core-live/start")")"
  fresh
  for lane in ios-auth-tier ios-real-gps; do
    says "${lane} passes" 0 "lane ${lane}: pass" slot "${lane}"
    is "${lane} starts with nothing of the lane before" "" "$(cat "${tmp}/leftovers")"
    is "${lane} was granted nothing before it ran" "location permission not determined: done" \
      "$(sed 's/^reset: //' "${tmp}/last-attempt" | grep '^location permission')"
  done
  says "a green location batch is green" 0 "| ios-real-gps | pass |" ib verdict ios-location
  is "a lane with a runner of its own stages that one's transcripts beside the shared one's" \
    "$(printf '%s\n' b7-ios-always.log b7-ios-wheninuse.log flutter-ios-test.b7_ios_auth_tier_test.log relay.log sim-unified-full.log sim-unified.log)" "$(ls "${tmp}/rt/lanes/ios-auth-tier")"
  fresh
  says "ios-profile-sharing passes" 0 "lane ios-profile-sharing: pass" slot ios-profile-sharing
  is "and starts with nothing of the lane before" "" "$(cat "${tmp}/leftovers")"
  fresh
  says "ios-bg-publish-when-in-use-poll passes, though the system said nothing of the app" 0 "pass" slot ios-bg-publish-when-in-use-poll FAKE_DAEMONS=silent
  is "which its log then says" "sim-lifecycle: no daemon line named the app here" "$(cat "${tmp}/rt/lanes/ios-bg-publish-when-in-use-poll/sim-lifecycle.log")"
  fresh
  quiet slot ios-bg-publish-when-in-use-poll FAKE_LOG=early
  is "and one that holds a line from before the lane is not kept, as the other two are not" "" \
    "$(ls "${tmp}/rt/lanes/ios-bg-publish-when-in-use-poll" | grep '^sim-')"
  fresh
  quiet slot ios-bg-mirror
  is "the app is ended and removed before its log is read, so it writes nothing after" "run terminate terminate uninstall spawn" \
    "$(calls . | sed -nE 's/^run-ios.*/run/p; s/^simctl (terminate|uninstall|spawn) .*/\1/p' | sed -n '/^run$/,$p' | xargs)"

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
a lane's own runner that refused|harness|FAKE_DRIVE=2 FAKE_WORD=genuine
a failure with no verdict recorded|unproven|FAKE_DRIVE=1
a wire violation|product|FAKE_RC=check-wire-planes.sh=1
a canary on the wire|product|FAKE_RC=check-wire-canaries.dart=1
a journal that proved too little|unproven|FAKE_RC=check-wire-correlation.sh=4
a broken recorder|unproven|FAKE_RC=check-proxy-sidecar-summary.sh=3
a violation beside a broken instrument|product|FAKE_RC=check-wire-journal.sh=1 FAKE_LOG=empty
an identifier in a log|product|FAKE_SCAN=1
a scan that could not see|unproven|FAKE_SCAN=3
a scan below its floor|unproven|FAKE_SCAN=4
a drive that passed and sealed no needles|unproven|FAKE_KILLED=1
a simulator's log from before the lane|unproven|FAKE_LOG=early
an empty simulator's log|unproven|FAKE_LOG=empty
a collection of the log cut off at its bound|unproven|FAKE_SIM=spawn=hang
a collection of the log that failed|unproven|FAKE_SIM=spawn=1
a log cut off at the bound|unproven|FAKE_LOG=hang
a reading of the log that failed|unproven|FAKE_LOG=fails
an identifier in a log that could not be read whole|product|FAKE_LOG=fails FAKE_SCAN=1
an identifier in the logs of a drive that failed|product|FAKE_DRIVE=1 FAKE_SCAN=1
ROWS
  fresh; quiet slot ios-core-poll FAKE_SCAN=1
  is "a leak leaves only the notice to upload" LEAK_DETECTED.txt "$(ls "${tmp}/rt/lanes/ios-core-poll")"
  fresh; quiet slot ios-core-poll FAKE_LOG=early
  is "a log with another lane's lines is not staged" "" "$(ls "${tmp}/rt/lanes/ios-core-poll" | grep '^sim-' || true)"

  fresh
  says "a log that was cut off is said to be" 1 "was cut off:" slot ios-core-poll FAKE_LOG=hang
  is "a read that used the budget up leaves none for the next" 1 "$(calls '^log show' | grep -c .)"
  is "and what there is of it is scanned and staged" 1 "$(ls "${tmp}/rt/lanes/ios-core-poll" | grep -c '^sim-')"
  fresh
  quiet ib FAKE_DRIVE=1 FAKE_WORD=retryable attempt ios-real-gps "${UDID}"
  echo "the first attempt's" > "${tmp}/host/flutter-ios-test.b4_ios_real_gps_test.log"
  touch -t 202001010000 "${tmp}/host/flutter-ios-test.b4_ios_real_gps_test.log"
  quiet ib FAKE_DRIVE=1 FAKE_KILLED=1 attempt ios-real-gps "${UDID}"
  quiet ib finish ios-real-gps failure
  is "a killed second attempt's transcript is staged, not the first's" 0 "$(grep -c "the first attempt's" "${tmp}/rt/lanes/ios-real-gps/flutter-ios-test.b4_ios_real_gps_test.log")"

  # A second attempt that sealed no needles. The first one's are the same
  # constants, so they still judge the lane; a recorder's lane has none left, and
  # `finish` seals the constants for the logs.
  for lane in ios-real-gps ios-core-poll; do
    fresh
    quiet ib FAKE_DRIVE=1 FAKE_WORD=retryable attempt "${lane}" "${UDID}"
    quiet ib FAKE_DRIVE=1 FAKE_KILLED=1 FAKE_WORD=unproven attempt "${lane}" "${UDID}"
    quiet ib finish "${lane}" failure
    if [[ "${lane}" == ios-real-gps ]]; then want=0; else want=1; fi
    is "${lane}: a killed second attempt's logs are judged and kept" "unproven ${want} 1" \
      "$(result "${lane}") $(calls '^haven-logscan seal' | grep -c .) $(ls "${tmp}/rt/lanes/${lane}" | grep -cx sim-unified.log)"
  done
  is "that seal exempts every address the lane and the recorder's log name" \
    "$(printf 'ws://%s\n' 127.0.0.1:77{77,78,88,89,90,91,92} localhost:77{88,89,90,91,92})" \
    "$(calls '^haven-logscan seal' | grep -oE 'exempt-endpoint ws://(localhost|127)[^ ]*' | cut -d' ' -f2 | LC_ALL=C sort -u)"
  # The runner's own gate, over the environment its drive had, for the seal that
  # `finish` made instead of it.
  exempted() { calls '^haven-logscan seal' | grep -oE 'exempt-endpoint [^ ]+' | LC_ALL=C sort -u; }
  own_seal() ( # <runner> <its gate's function>
    while IFS= read -r label; do export "${label?}"; done < <(grep -E '^HAVEN_' "${tmp}/drive-env")
    # shellcheck source=tooling/e2e/ci/logscan-gate.sh
    source "${BATCH_DIR}/logscan-gate.sh"
    logscan_gate() { logscan_seal "$1" "${tmp}/host" "${@:3:$#-7}"; }
    eval "$(sed -n "/^$2() {/,/^}/p" "${BATCH_DIR}/$1")"
    FAKE_CALLS="${tmp}/calls" HAVEN_LOGSCAN_BIN="${T}/tooling/logscan/target/release/haven-logscan" RELAY_URL="${HAVEN_E2E_RELAY}" \
      BGP_DRIVE_FLOOR=4 "$2" "${tmp}/none.log" "${tmp}/none.log"
  )
  for lane in 'ios-profile-sharing run-ios-sim-scenario.sh scan_log_or_contain' 'ios-bg-publish-when-in-use-poll run-ios-bg-publish.sh bgp_scan_or_contain'; do
    fresh
    quiet slot "${lane%% *}" FAKE_KILLED=1 FAKE_DRIVE=1
    want="$(exempted)"
    : > "${tmp}/calls"
    # shellcheck disable=SC2086
    quiet own_seal ${lane#* }
    is "${lane%% *}: the late seal exempts what its runner's own does" "$(exempted)" "${want:-nothing was sealed}"
  done
  # No attempt sealed any: what the logs are searched for, and what is kept.
  local alice b4
  alice="$(sed -n "s/^readonly HN_COORD_ALICE='\(.*\)'\$/\1/p" "${BATCH_DIR}/host-needles.sh")"
  b4="$(sed -n "s/^readonly HN_COORD_B4='\(.*\)'\$/\1/p" "${BATCH_DIR}/host-needles.sh")"
  while IFS='|' read -r lane label want mutation; do
    mutation="${mutation/@ALICE@/${alice}}"; mutation="${mutation/@B4@/${b4}}"
    fresh
    # shellcheck disable=SC2086
    quiet slot "${lane}" FAKE_KILLED=1 FAKE_DRIVE=1 ${mutation}
    is "no needles sealed, ${label}" "${want}" \
      "$(result "${lane}") $(ls "${tmp}/rt/lanes/${lane}" | grep -xE 'sim-unified.log|.*[.]txt')"
  done <<'ROWS'
ios-core-poll|nothing declared: the logs are kept|unproven sim-unified.log|
ios-core-poll|a constant in the logs: a leak|product LEAK_DETECTED.txt|FAKE_SAYS=@ALICE@
ios-real-gps|the lane's own coordinate in the logs: a leak|product LEAK_DETECTED.txt|FAKE_SAYS=@B4@
ios-core-poll|what the test declared in the logs: a leak|product LEAK_DETECTED.txt|FAKE_DECLARED=minted FAKE_SAYS=minted
ios-core-poll|and none can be: the logs are withheld|unproven NOT_SCANNED.txt|FAKE_SEAL_RC=3
ios-core-poll|a scanner that does not work: the logs are withheld|unproven NOT_SCANNED.txt|FAKE_SCAN=2
ios-core-poll|a scanner that was killed: the logs are withheld|unproven NOT_SCANNED.txt|FAKE_SCAN=137
ROWS
  fresh; quiet slot ios-core-poll FAKE_SCAN=2
  is "sealed or not, a scanner that does not work leaves only the notice to upload" NOT_SCANNED.txt "$(ls "${tmp}/rt/lanes/ios-core-poll")"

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
permissions that stay|every app's other permissions reset: refused|FAKE_SIM=privacy=1
a canary that keeps its grant|the canary's location permission reset: refused|FAKE_SIM=privacy=1
a reset that says it did|location permission not determined: refused|FAKE_GRANTS=kept
an uninstall that leaves Haven's|location permission not determined: refused|FAKE_GRANTS=haven
a store that is not there|location permission not determined: could not tell|FAKE_STORE=unread
a store that shows no grant|the canary's location permission seen: refused|FAKE_GRANTS=none
a location that stays|the simulated location cleared: refused|FAKE_SIM=location=1
a server that still answers|the last lane's servers gone: refused|FAKE_PORTS=7790
a Blossom server that still answers|the last lane's servers gone: refused|FAKE_PORTS=3002
a build of a killed attempt|the last lane's flutter and xcodebuild gone: refused|FAKE_PGREP=0
no list of processes|the last lane's flutter and xcodebuild gone: could not tell|FAKE_PGREP=3
a simulator that dies meanwhile|the simulator is Booted: refused|FAKE_DIES=1
ROWS
  is "a simulator that died with nothing driven is booted again" Booted "$(cat "${tmp}/sim/state")"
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

  # Between the two lanes the proof is there for.
  fresh
  quiet ib attempt ios-auth-tier "${UDID}"
  quiet ib FAKE_GRANTS=haven finish ios-auth-tier success
  : > "${tmp}/calls"
  says "the grant of the lane before, kept: the lane after it is refused by name" 3 "reset: location permission not determined: refused" \
    ib FAKE_GRANTS=haven attempt ios-real-gps "${UDID}"
  is "and drives nothing" "" "$(calls '^run-')"

  # --- 6. a lane that did not run, a simulator that is lost ---------------------------
  fresh
  says "a skipped lane is red" 1 "not-run" ib finish ios-core-poll skipped
  says "a lane that left no result is red" 1 "::error title=ios-core-live::not-run: it left no result" ib verdict ios-core
  fresh
  says "a lane that lost the simulator is red for it" 1 "the simulator was lost during it" slot ios-core-poll FAKE_LOSE=1
  says "the lane after it, on the simulator booted again, passes" 0 "ios-bg-mirror: pass" slot ios-bg-mirror
  fresh
  echo Shutdown > "${tmp}/sim/state"
  says "a simulator that died beside the cold build is booted again, and the lane passes" 0 "ios-core-poll: pass" slot ios-core-poll
  fresh
  echo Shutdown > "${tmp}/sim/state"
  says "one that cannot be booted again is no fault of the lane" 1 "infra: the simulator was gone before any app of it ran" slot ios-core-poll FAKE_SIM="boot=1 bootstatus=1"
  is "which drove nothing, on either attempt" "" "$(quiet ib attempt ios-core-poll "${UDID}"; calls '^run-ios-sim')"
  is "nor is it said to have run an app" "" "$(tail -n 40 "${tmp}/out" | grep -E 'IOS-SIM-LOST|ran an app on it' || true)"
  is "and no lane follows" "$(printf 'ios-bg-mirror not-run')" "$(quiet slot ios-bg-mirror; echo "ios-bg-mirror $(result ios-bg-mirror)")"
  fresh
  quiet slot ios-core-poll FAKE_LOSE=1 FAKE_SIM="boot=1 bootstatus=1"
  is "a lane whose simulator cannot be booted again is red" product "$(result ios-core-poll)"
  : > "${tmp}/calls"
  says "and no later lane is tried" 3 "could not be booted again after an earlier lane" ib attempt ios-bg-mirror "${UDID}"
  quiet ib finish ios-bg-mirror failure
  is "or asks the simulator anything; it did not run" "not-run " "$(result ios-bg-mirror) $(calls .)"

  # A lane's own runner, whose first app comes after a build of its own.
  fresh
  says "a simulator that dies in the runner's own build is booted again, and the lane passes" 0 "ios-auth-tier: pass" slot ios-auth-tier FAKE_BUILD=dies
  is "by the runner's checkpoint, which was the first since the reset" 1 "$(grep -c "at the lane's first checkpoint" "${tmp}/last-attempt")"
  fresh
  quiet slot ios-auth-tier FAKE_BUILD=dies FAKE_SIM="boot=1 bootstatus=1"
  is "one that then does not boot is no fault of the lane, which ran no app" infra "$(result ios-auth-tier)"
  fresh
  quiet ib FAKE_LOSE=1 FAKE_DRIVE=1 FAKE_WORD=retryable attempt ios-auth-tier "${UDID}"
  says "one that died after the lane's app ran is lost, not booted for a second attempt" 1 "IOS-SIM-LOST" ib attempt ios-auth-tier "${UDID}"
  is "and nothing more is driven" 1 "$(calls '^run-ios-sim' | grep -c .)"
  is "nor booted" "" "$(calls '^simctl boot')"
  quiet ib finish ios-auth-tier failure
  is "the loss is the lane's" product "$(result ios-auth-tier)"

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
an app configured after the boot|must plan, then configure the app|/ios-batch.sh configure/ { c = $0; next } { print } /boot-ios-sim.sh/ { print c }
a cold build with a cap of its own|must hold this line once|{ sub(/[$][{][{] fromJSON.steps.plan.outputs.prebuild_cap. }}/, "35"); print }
a plan that is not made before the build|must plan, then configure the app|/ios-batch.sh plan/ { c = $0; next } { print } /ios-batch.sh prebuild/ { print c }
a boot that does not wait for Xcode|must hold this line once|{ sub(/"iPhone 17"/, "& no-flutter-build"); print }
a second job|must hold one job|{ if (/^  batch:$/) print "  other:"; print }
a workflow with no slot|holds no lane slot|/name: Lane 1/ { exit } { print }
ROWS
  fresh
  rm -f "${T:?}/${WORKFLOW_REL:?}"
  says "render refuses a missing workflow" 2 "does not exist" ib render "${tmp}/r.yml"
  fresh

  # --- 8. what finish may wait for -------------------------------------------------------
  # The app's three commands, every oracle and the journal's summary, the log's
  # reads and a re-boot; a minute is left for the scan (36 s at most in the old
  # jobs). A finish killed at its cap would leave a lane with no result.
  local waits
  while IFS= read -r lane; do
    waits=$(( 3 * RESET_SECS + $(if has_recorder "$(lane_of "${lane}")"; then wc -w <<<"${WIRE_ORACLES} summary"; else echo 0; fi) * ORACLE_SECS + $(log_budget "$(lane_of "${lane}")") + SIM_CKPT_PRICE_SECS + 60 ))
    is "${lane}: finish's own bounds, ${waits} s, fit its step's cap" 1 \
      "$(( waits <= 60 * $(grep -B1 'ios-batch.sh finish' "${tmp}/workflow.yml" | sed -nE 's/^ *timeout-minutes: ([0-9]+)$/\1/p' | sort -n | head -n 1) ))"
  done < <(jq -r '.ios_batches[].lanes[].id' "${MANIFEST}")
  # Half as long again as the slowest of each, in seconds.
  is "the cold build's cap has room, for one architecture and for two" "1 1" \
    "$(( 60 * $(prebuild_cap_of ios-core) >= 1342 * 3 / 2 )) $(( 60 * $(prebuild_cap_of ios-profile) >= 2082 * 3 / 2 ))"
  # The workflow's own caps, the unused slots' too, and the 5.4 minutes it
  # declares without one, rounded up.
  local batch cap
  while read -r _ batch cap; do
    waits=$(( $(sed -nE 's/^        timeout-minutes: ([0-9]+)$/\1/p' "${tmp}/workflow.yml" | paste -sd+ -) + 6 + $(prebuild_cap_of "${batch}") ))
    while IFS= read -r lane; do waits=$(( waits + $(step_cap_of "$(lane_of "${lane}")") )); done < <(lanes_of "${batch}")
    is "${batch}: its job's cap is the sum of its steps'" "${waits}" "${cap}"
  done < <(callers | awk '$2 != "*"')
  # The old poll leg took 448 s for the same reads once in 25 jobs.
  is "the lanes that read the log four times have the time for it" 1 "$(( $(log_budget "$(lane_of ios-bg-publish-when-in-use-poll)") > 448 ))"

  # --- 9. what is printed, and what a Mac can run ---------------------------------------
  is "no line says which simulator it is" "" "$(grep -F "${UDID}" "${tmp}/all-output" || true)"
  # /bin/bash 3.2, and BSD tools; the self-test itself runs on Linux.
  awk '/^self_test\(\) \{$/ || /^(compare_with_old_jobs|held_to_pins)\(\) \{$/ { off = 1 } !off && !/^ *#/ { print } /^}$/ { off = 0 }' \
    "${BATCH_DIR}/ios-batch.sh" > "${tmp}/script"
  is "nothing bash 3.2 or a Mac's tools lack" "" \
    "$(grep -nE 'mapfile|readarray|(declare|local|typeset) -[a-zA-Z]*[An]|\$\{[A-Za-z_]+(,|\^)|&>>|\|&|(^|[ (])(timeout|sha256sum|tac|nproc|gdate) |sed -i|date -d|grep -[a-zA-Z]*P|readlink -f|wait -n' "${tmp}/script" || true)"
  is "every simulator command is bounded" "" "$(sed -e ':a' -e '/\\$/N; s/\\\n *//; ta' "${tmp}/script" | grep -n 'xcrun simctl' | grep -vE 'ios_sim_bounded|read_log' || true)"

  if (( failures > 0 || cases != SELF_TEST_CASES )); then
    echo "ios-batch.sh: self-test FAILED (${failures} failed, ${cases} of ${SELF_TEST_CASES} cases ran)" >&2
    return 1
  fi
  echo "ios-batch.sh: self-test passed (${cases}/${cases})."
}

# held_to_pins — what each lane and each batch's job does, by this script run
# under the stubs and its own rendering, against ${PINS}. Reads self_test's
# locals.
held_to_pins() {
  local id batch job got
  local -a env_in
  # step <regex>: the first step of ${job} that matches.
  step() {
    awk -v re="$1" '
      function flush() { if (step ~ re && !done) { printf "%s", step; done = 1 } step = "" }
      /^    steps:$/ { on = 1; next } !on { next }
      /^      - / { flush() } { step = step $0 "\n" } END { flush() }' <<<"${job}"
  }
  run_of() { awk '/^        run: \|$/ { f = 1; next } /^        run: / { sub(/^ *run: /, ""); print; exit } f { sub(/^          /, ""); print }' <<<"$1"; }
  number() { sed -nE "s/^ *$2: ([0-9]+)( .*)?\$/\1/p" <<<"$1" | head -n 1; }
  # env_of <text> <indent>: its env: entries, quotes gone.
  env_of() { awk -v i="$2" '$0 == i "env:" { f = 1; next } f && index($0, i "  ") != 1 { exit } f { sub(/^ +/, ""); sub(/: */, "="); gsub(/"/, ""); print }' <<<"$1"; }
  # drive_env <job>: what the job gives the lanes' steps, as NAME=value lines:
  # its env, and what every run step before them leaves in GITHUB_ENV, each of
  # them run under the stubs. A lane's own `attempt` sets the rest.
  drive_env() {
    local f r
    local -a e=()
    rm -rf "${tmp:?}/steps"; mkdir "${tmp}/steps"; : > "${tmp}/github-env"
    awk -v d="${tmp}/steps" '
      function flush() { if (step ~ /id: lane1\n/) exit; if (step != "") printf "%s", step > sprintf("%s/%02d", d, ++n); step = "" }
      /^    steps:$/ { on = 1; next } !on { next }
      /^      - / { flush() } { step = step $0 "\n" }' <<<"$1"
    while IFS= read -r f; do e+=("${f}"); done < <(env_of "$1" "    ")
    for f in "${tmp}"/steps/*; do
      r="$(run_of "$(cat "${f}")")"
      [[ -z "${r}" ]] || ( cd "${T}"; env ${e[@]+"${e[@]}"} PATH="${tmp}/bin:${PATH}" FAKE_CALLS=/dev/null RUNNER_TEMP="${tmp}/rt" \
        GITHUB_WORKSPACE="${T}" GITHUB_OUTPUT=/dev/null GITHUB_ENV="${tmp}/github-env" bash -c "${r//\/tmp\/haven-soak/${tmp}/host/haven-soak}" >/dev/null 2>&1 ) \
        || bad "${batch}: a step before the lanes fails under the stubs: $(head -n 1 "${f}")"
    done
    { env_of "$1" "    "; cat "${tmp}/github-env"; } \
      | awk '{ k = $0; sub(/=.*/, "", k); v[k] = $0 } END { for (k in v) print v[k] }'
  }
  # plain: the paths and values of this run as words that hold on any machine.
  plain() { sed -E "s|${tmp}/host|/tmp|g; s|${tmp}/rt|<runner temp>|g; s|${T}|<repository>|g; s|${tmp}|<test>|g; s|${UDID}|<udid>|g; s/HAVEN_WIRE_SENTINEL:[0-9a-f]{32}/<sentinel>/g"; }
  pins_of() { # pins_of <id> <kind>: its lines, the blank one between blocks dropped
    awk -v id="$1" -v kind="$2]" '
      /^\[/ { on = 0; blank = 0; n = split(substr($1, 2), l, ","); for (i = 1; i <= n; i++) if ($2 == kind && (l[i] == id || l[i] == "*")) on = 1; next }
      !on { next } blank { print ""; blank = 0 } /^$/ { blank = 1; next } { print }' "${PINS}"
  }
  held() { # held <id> <kind> <text>: what does nothing is pinned as `none`
    local want
    printf '%s %s\n* %s\n' "$1" "$2" "$2" >> "${tmp}/held"
    want="$(pins_of "$1" "$2")"
    # A set, and a lane's lines are in more blocks than one.
    [[ "$2" != env ]] || want="$(LC_ALL=C sort <<<"${want}")"
    is "$1: $2: as ${PINS##*/} has it (<)" "${want:-an entry for $1 and $2}" "${3:-none}"
  }

  : > "${tmp}/held"
  ib render "${tmp}/rendered.yml" >/dev/null
  while IFS= read -r batch; do
    fresh
    job="$(awk -v j="  batch-${batch}:" '/^  [a-z]/ { on = $0 == j } on && !/^ *(#|$)/' "${tmp}/rendered.yml")"
    drive_env "$(sed "s/\${{ inputs[.]batch }}/${batch}/g" "${tmp}/workflow.yml" | sed '1,/^jobs:$/d' | grep -vE '^ *(#|$)')" > "${tmp}/new-env"
    # The actions before the lanes, with their inputs; any of them could set the
    # environment too. Which release of one is check_actions_pinned.sh's to hold.
    held "${batch}" setup "$(cat "${tmp}"/steps/* | awk '/^      - / { on = 0 } /^(      - |        )uses: / { on = 1 } /^        (env|run|id|name|if): ?/ { on = 0 } on' \
      | sed -E 's/ *#.*//; s/^(      - |        )uses: ([^@]+)@.*/\2/; s/^        with:$//; s/^          /  /; /^$/d')"
    fresh
    quiet ib configure "${batch}"
    quiet ib prebuild "${batch}"
    held "${batch}" build "$(calls '^(prebuild-|lipo )' | plain)"
    held "${batch}" stops "$(stop_cmds)"
    held "${batch}" scripts "$({ echo "${job}"; declare -f collect; } | grep -oE '(tooling|scripts)/[a-z0-9/_-]+[.](sh|dart)' | LC_ALL=C sort -u)"

    env_in=()
    while IFS= read -r got; do env_in+=("${got}"); done < "${tmp}/new-env"
    while IFS= read -r id; do
      got="$(step "name: Lane [0-9]+ — ${id}\n")"
      held "${id}" caps "attempt $(number "${got}" timeout_minutes) min, $(number "${got}" max_attempts) attempts, step $(number "${got}" timeout-minutes) min, job $(number "${job}" timeout-minutes) min"
      fresh
      BARE=1 says "${id}: one attempt, green" 0 "${id}: pass" slot "${id}" "HAVEN_LANE=${id}" "${env_in[@]}"
      # The names a shell sets, and those of the test.
      held "${id}" env "$(grep -vE '^(_|HOME|SHLVL|PWD|OLDPWD|PATH|RUNNER_TEMP|GITHUB_STEP_SUMMARY|FAKE[A-Z_]*|HAVEN_(BATCH|LANE|IOS_SIM_STATE_DIR|IOS_RETRY_STATE_DIR))=' "${tmp}/drive-env" | plain | LC_ALL=C sort)"
      held "${id}" drive "$(calls '^(start|rotate|run)-' | plain)"
      held "${id}" oracles "$(calls '^check-' | plain)"
      held "${id}" logs "$(calls '^log show' | sed -E 's/^log show --archive [^ ]+ (--start [^ ]+ [^ ]+ )?//' | LC_ALL=C sort -u; sed -nE 's/^readonly (SIM_LOG_[A-Z]+_CAP_BYTES=)/\1/p' "${BATCH_DIR}/ios-batch.sh")"
      held "${id}" sinks "$(calls '^scan-logs' | grep -oE '(ios|drive|relay|proxy|diag)=/[^ )]+' \
        | awk -F= '{ n = split($2, p, ","); for (i = 1; i <= n; i++) { sub(/.*\//, "", p[i]); print $1 "=" p[i] } }' | LC_ALL=C sort -u)"
      held "${id}" files "$(ls "${tmp}/rt/lanes/${id}")"
    done < <(lanes_of "${batch}")
  done < <(jq -r '.ios_batches[].id' "${MANIFEST}")
  is "every block of ${PINS##*/} is held to a lane or a batch" "" \
    "$(sed -nE 's/^\[([^ ]+) ([a-z]+)\]$/\1 \2/p' "${PINS}" | awk '{ n = split($1, l, ","); for (i = 1; i <= n; i++) print l[i], $2 }' | grep -vxF -f "${tmp}/held" || true)$(grep '^\[' "${PINS}" | grep -vE '^\[[^ ]+ [a-z]+\]$' || true)"
}

# compare_with_old_jobs — each lane against its step of the workflow it runs
# beside, by running both under the stubs: a rewording that changes nothing
# passes, a lost line does not. Reads self_test's locals. A row goes with its
# file, the function with the last.
compare_with_old_jobs() {
  local batch file lanes lane live n old new d old_cmd new_actions
  local -a old_env new_env
  # old_job <file>[:<job>] <live or leg>: an old workflow's jobs, or the one
  # named, its live-sync input or its matrix resolved.
  old_job() {
    local tier="" live="$2" IFS=$'\t'
    if [[ "$2" == *-* ]]; then read -r _ tier live < <(legs_of "$1" | grep "^$2	"); fi
    awk -v j="  ${1#*:}:" '/^jobs:$/ { on = 1; print; next } /^  [a-z0-9_-]+:$/ { on = j ~ /[.]yml:$/ || $0 == j } on' "${REPO_ROOT}/.github/workflows/${1%:*}" | grep -v '^ *#' \
      | sed -E "s/\\$\{\{ (inputs|matrix)[.]live_sync \}\}/${live}/g; s/\\$\{\{ matrix[.]tier \}\}/${tier}/g; s/\\$\{\{ matrix[.]leg \}\}/$2/g
          s/\\$\{\{ (inputs[.]live_sync|matrix[.]live_sync == 'true') && ([0-9]+) \|\| ([0-9]+) \}\}/\\$([[ "${live}" == true ]] && echo 2 || echo 3)/g"
  }
  # legs_of <file>: the rows of its matrix, as leg, tier and live_sync.
  legs_of() {
    sed -nE 's/^ +(- leg|tier|live_sync): "?([a-z-]+)"?$/\2/p' "${REPO_ROOT}/.github/workflows/$1" | paste - - -
  }
  scripts_of() { grep -oE '(tooling|scripts)/[a-z0-9/_-]+[.](sh|dart)' | LC_ALL=C sort -u; }
  # step <regex> [job]: the first step that matches, of the old job on this path.
  step() {
    awk -v re="$1" '
      function flush() { if (step ~ re && !done) { printf "%s", step; done = 1 } step = "" }
      /^ *(#|$)/ { next } /^    steps:$/ { on = 1; next } !on { next }
      /^      - / { flush() } { step = step $0 "\n" } END { flush() }' <<<"${2:-${old}}"
  }
  # folded <step> <key>: a `>-` value on one line; run_of <step>: its run: text.
  folded() { awk -v k="          $2: >-" '$0 == k { f = 1; next } f && !/^            / { exit } f { sub(/^ +/, ""); printf "%s ", $0 }' <<<"$1"; }
  run_of() { awk '/^        run: \|$/ { f = 1; next } /^        run: / { sub(/^ *run: /, ""); print; exit } f { sub(/^          /, ""); print }' <<<"$1" | sed "s|/tmp/flutter-ios-test|${tmp}/host/flutter-ios-test|g"; }
  # stubbed <script>: a step's text, run in the tree under the stubs.
  stubbed() { ( cd "${T}"; PATH="${tmp}/bin:${PATH}" FAKE="${tmp}" FAKE_CALLS="${tmp}/calls" FAKE_UDID="${UDID}" bash -c "$1" ) > /dev/null 2>&1; }
  number() { sed -nE "s/^ *$2: ([0-9]+)\$/\1/p" <<<"$1" | head -n 1; }
  # env_of <text> <indent>: its env: entries, comments and quotes gone.
  env_of() { awk -v i="$2" '$0 == i "env:" { f = 1; next } f && index($0, i "  ") != 1 { exit } f { sub(/^ +/, ""); sub(/: */, "="); gsub(/"/, ""); print }' <<<"$1"; }
  # drive_env <job> <step>: what the step that matches starts with, as NAME=value
  # lines: the job's env, what every run step before it leaves in GITHUB_ENV,
  # each of them run under the stubs, and its own env.
  drive_env() {
    local f r
    local -a e=()
    rm -rf "${tmp:?}/steps"; mkdir "${tmp}/steps"; : > "${tmp}/github-env"
    awk -v re="$2" -v d="${tmp}/steps" '
      function flush() { if (step ~ re) exit; if (step != "") printf "%s", step > sprintf("%s/%02d", d, ++n); step = "" }
      /^    steps:$/ { on = 1; next } !on { next }
      /^      - / { flush() } { step = step $0 "\n" }' <<<"$1"
    while IFS= read -r f; do e+=("${f}"); done < <(env_of "$1" "    ")
    for f in "${tmp}"/steps/*; do
      r="$(run_of "$(cat "${f}")")"
      [[ -z "${r}" ]] || ( cd "${T}"; env ${e[@]+"${e[@]}"} PATH="${tmp}/bin:${PATH}" FAKE_CALLS=/dev/null RUNNER_TEMP="${tmp}/rt" \
        GITHUB_WORKSPACE="${T}" GITHUB_OUTPUT=/dev/null GITHUB_ENV="${tmp}/github-env" bash -c "${r//\/tmp\/haven-soak/${tmp}/host/haven-soak}" >/dev/null 2>&1 ) \
        || bad "a step before the drive fails under the stubs: $(head -n 1 "${f}")"
    done
    { env_of "$1" "    "; cat "${tmp}/github-env"; env_of "$(step "$2" "$1")" "        " | sed '/\${{ env[.]/d'; } \
      | awk '{ k = $0; sub(/=.*/, "", k); v[k] = $0 } END { for (k in v) print v[k] }'
  }
  # actions: the actions among the steps drive_env has just run, with their
  # inputs; any of them could set the environment too.
  actions() {
    # shellcheck disable=SC2046
    cat $(grep -LF 'uses: Swatinem/rust-cache@' "${tmp}"/steps/*) | awk '/^      - / { on = 0 } /^        uses: / { on = 1 } /^        (env|run|id|name|if): ?/ { on = 0 } on' | sed 's/ *#.*//'
  }
  # whole_env: the environment the stubbed drive found, without what differs
  # between any two shells, and with the sentinel each run mints as one word.
  whole_env() { grep -vE '^(_|SHLVL|PWD|OLDPWD)=' "${tmp}/drive-env" | sed -E 's/SENTINEL:[0-9a-f]{32}$/minted/' | LC_ALL=C sort; }
  # sinks: `class=file` for each sink named on stdin.
  sinks() {
    grep -oE '(ios|drive|relay|proxy|diag)=/[^ )]+' \
      | awk -F= '{ n = split($2, p, ","); for (i = 1; i <= n; i++) { sub(/.*\//, "", p[i]); print $1 "=" p[i] } }' | LC_ALL=C sort -u
  }

  while IFS='|' read -r batch file lane live n; do
    old="$(old_job "${file}" "${live}")"
    d="$(step "${n}")"
    fresh
    new="$(sed -E "s/\\$\{\{ inputs[.]batch \}\}/${batch}/g; s/\\$\{\{ steps[.]plan[.]outputs[.]lane1 \}\}/${lane}/g" "${tmp}/workflow.yml" | awk '/^jobs:$/ { on = 1 } on' | grep -v '^ *#')"
    old_env=(); new_env=()
    drive_env "${new}" 'id: lane1' > "${tmp}/new-env"
    new_actions="$(actions)"
    drive_env "${old}" "${n}" > "${tmp}/old-env"
    [[ "${lane}" == ios-core-live || "${lane}" == ios-bg-mirror ]] \
      || is "${lane}: the actions before a lane are the old job's, but for the cargo cache" "$(actions)" "${new_actions}"
    while IFS= read -r d; do new_env+=("${d}"); done < "${tmp}/new-env"
    while IFS= read -r d; do old_env+=("${d}"); done < "${tmp}/old-env"
    d="$(step "${n}")"
    fresh
    says "${lane}: one attempt, green" 0 - ib "${new_env[@]}" attempt "${lane}" "${UDID}"
    whole_env | grep -vE '^HAVEN_(BATCH|LANE|IOS_RETRY_STATE_DIR)=' > "${tmp}/new-env"
    want="$(calls '^(start|rotate|run)-|^simctl location [^ ]+ set ')"
    : > "${tmp}/calls"
    old_cmd="$(folded "${d}" command)"
    ( cd "${T}"; env -u HAVEN_LANE_REPO_ROOT "${old_env[@]}" PATH="${tmp}/bin:${PATH}" RUNNER_TEMP="${tmp}/rt" HAVEN_IOS_SIM_STATE_DIR="${tmp}/sim-state" \
        GITHUB_STEP_SUMMARY="${tmp}/summary" FAKE="${tmp}" FAKE_CALLS="${tmp}/calls" FAKE_UDID="${UDID}" \
        bash -c "${old_cmd//'${{ steps.sim.outputs.udid }}'/${UDID}}" ) || true
    # The mirror's differences, each a line of the plan's §8.12: it is no
    # recorder's lane, so its profile is `host` and nothing of a recorder or a
    # drive before it reaches it; its transcript stands alone, so it carries a
    # floor of its own.
    is "${lane}: the whole environment the drive starts with" \
      "$(whole_env | if [[ "${lane}" == ios-bg-mirror ]]; then
           sed -E '/^(HAVEN_WIRE_SENTINEL|WIRE_UPSTREAM|WIRE_GATED_UPSTREAM|HARNESS_CONN|ANNOUNCED_MLS_GROUP_IDS)=/d; s/PROFILE=proxy/PROFILE=host/'; echo HAVEN_LOGSCAN_DRIVE_FLOOR=4
         else cat; fi | LC_ALL=C sort)" "$(cat "${tmp}/new-env")"
    # The runner's own look at the simulator is no part of either.
    is "${lane}: the servers and the drive" "$(calls . | grep -v '^simctl list ')" "${want}"
    is "${lane}: attempt, step cap and attempts" "$(number "${d}" timeout_minutes) $(number "${d}" timeout-minutes) $(number "${d}" max_attempts)" \
      "$(ib plan "${batch}" | awk -F= -v l="${lane}" '$2 == l { k = $1; next } k && $1 == k "_attempt" { a = $2 } k && $1 == k "_step_cap" { print a, $2, 2; exit }')"

    # The oracles of a passed drive, and the arguments the run itself supplies.
    if [[ "${lane}" == ios-core-* ]]; then
      quiet ib finish "${lane}" success
      want="$(calls '^check-' | sed "s|${tmp}/host|/tmp|g")"
      fresh
      quiet ib attempt "${lane}" "${UDID}"
      : > "${tmp}/calls"
      ( cd "${T}"; export FAKE_CALLS="${tmp}/calls" PATH="${tmp}/bin:${PATH}" GITHUB_ENV="${tmp}/github-env" HAVEN_WIRE_PROXY_RUN_DIR="${tmp}/host" "${old_env[@]}"
        : > "${GITHUB_ENV}"
        bash -c "$(run_of "$(step 'drive-log evidence')")"
        while IFS= read -r d; do export "${d?}"; done < "${GITHUB_ENV}"
        bash -c "$(run_of "$(step 'check-proxy-sidecar-summary')")"
        bash -c "$(run_of "$(step 'name: Assert wire privacy')")" ) > /dev/null 2>&1 || true
      # A sentinel is minted for each run.
      is "${lane}: the oracles and their arguments" "$(calls . | sed -E 's/SENTINEL:[0-9a-f]+/minted/')" "$(sed -E 's/SENTINEL:[0-9a-f]+/minted/' <<<"${want}")"
    fi
  done <<'ROWS'
ios-core|e2e-ios.yml|ios-core-poll|false|name: Run e2e_combined on
ios-core|e2e-ios.yml|ios-core-live|true|name: Run e2e_combined on
ios-core|e2e-ios.yml|ios-bg-mirror|false|name: Run iOS background-mirror
ios-location|e2e-ios-auth-tier.yml|ios-auth-tier|false|name: Run the iOS auth-tier lane
ios-location|e2e-ios-real-gps.yml|ios-real-gps|false|name: Run the iOS real-GPS lane
ios-profile|e2e-profile.yml:e2e_profile_ios|ios-profile-sharing|false|name: Run e2e_profile_sharing on
ios-bgp-when-in-use-live-sync|e2e-ios-background-publish.yml|ios-bg-publish-when-in-use-live-sync|when-in-use-live-sync|name: Run the iOS background-publish
ios-bgp-always-live-sync|e2e-ios-background-publish.yml|ios-bg-publish-always-live-sync|always-live-sync|name: Run the iOS background-publish
ios-bgp-when-in-use-poll|e2e-ios-background-publish.yml|ios-bg-publish-when-in-use-poll|when-in-use-poll|name: Run the iOS background-publish
ROWS
  is "every leg of the old background-publish job has its lane" "$(legs_of e2e-ios-background-publish.yml | cut -f1 | LC_ALL=C sort)" \
    "$(jq -r '.ios_batches[].lanes[].id' "${MANIFEST}" | sed -n 's/^ios-bg-publish-//p' | LC_ALL=C sort)"

  # What is around the drives of each old job, against the lanes that share it.
  ib render "${tmp}/rendered.yml" >/dev/null
  while IFS='|' read -r batch file live lanes; do
    old="$(old_job "${file}" "${live}")"
    fresh
    for lane in ${lanes}; do quiet slot "${lane}"; done
    want="$(for lane in ${lanes}; do ls "${tmp}/rt/lanes/${lane}"; done | LC_ALL=C sort -u)"
    queries() { calls '^log show' | sed -E 's/^log show --archive [^ ]+ (--start [^ ]+ [^ ]+ )?//' | LC_ALL=C sort -u; }
    d="$(queries)"; new="$(calls '^scan-logs' | sinks)"
    # The old job's own two steps, on what the same drives leave with no reset
    # between them.
    fresh
    rm -rf "${tmp:?}/kept"
    for lane in ${lanes}; do quiet ib attempt "${lane}" "${UDID}"; cp -R "${tmp}/host/." "${tmp}/kept"; done
    cp -R "${tmp}/kept/." "${tmp}/host"
    : > "${tmp}/calls"
    old_cmd="$(env_of "$(step 'name: Collect simulator')" "        ")"
    for n in 'name: Collect simulator' 'name: Scan captured'; do
      stubbed "${old_cmd//$'\n'/;};$(run_of "$(step "${n}")" | sed "s|${tmp}/host/|/tmp/|g; s|/tmp/|${tmp}/host/|g")" || bad "${file}: '${n}' fails under the stubs"
    done
    is "${file}: the simulator's log is exported by the same queries" "$(queries)" "${d}"
    is "${file}: and cut to the same sizes" "${old_cmd}" \
      "$(sed -nE 's/^readonly (SIM_LOG_[A-Z]+_CAP_BYTES=)/\1/p' "${BATCH_DIR}/ios-batch.sh" | grep -xF "${old_cmd}")"
    # The fixed-name transcript is a copy of the last drive's own.
    n="$(for lane in ${lanes}; do transcript_of "$(lane_of "${lane}")"; done | tail -n 1)"
    is "${file}: every sink its scan names is scanned, under its class" \
      "$(calls '^scan-logs' | sinks | sed "s/flutter-ios-test[.]log\$/${n}/" | LC_ALL=C sort -u)" "${new}"
    is "${file}: every file it uploads is staged" \
      "$(cd "${tmp}/host"; for d in $(step 'uses: actions/upload-artifact' | sed -nE 's|^ +/tmp/([^ ]+)$|\1|p'); do echo ${d}; done | tr ' ' '\n' \
         | sed "s/^flutter-ios-test[.]log\$/${n}/" | LC_ALL=C sort -u)" "${want}"
    is "${file}: what it stops, its lanes stop" "" \
      "$(grep -oE 'bash tooling/e2e/ci/stop-.*' <<<"${old}" | grep -vxF "$(stop_cmds)" || true)"
    # Its uploads, sinks and drives are above; this is for a step beside them.
    is "${file}: no script it runs is missing from the batch's job" "" \
      "$(LC_ALL=C comm -23 <(scripts_of <<<"${old}") <({ awk -v j="  batch-${batch}:" '/^  [a-z]/ { on = $0 == j } on' "${tmp}/rendered.yml"; declare -f collect; } | scripts_of))"
    # The cold build is made for the batch's first lane; the others' targets are
    # built warm by their own drives, which built after it in the old job too.
    [[ "$(lanes_of "${batch}" | head -n 1)" == "${lanes%% *}" ]] || continue
    : > "${tmp}/calls"
    quiet ib configure "${batch}"
    quiet ib prebuild "${batch}"
    new="$(calls '^(prebuild-|lipo )')"
    : > "${tmp}/calls"
    stubbed "$(run_of "$(step 'name: Check that both')")" || bad "${file}: its architecture check fails under the stubs"
    want="$(run_of "$(step 'prebuild-ios-app[.]sh')" | sed -E 's/^bash .*ci.//')"
    is "${file}: the cold build is its own, in two halves, and checked alike" \
      "$(sed 's/ / --config-only /p; s/ --config-only / --build-only /' <<<"${want}"; calls '^lipo ')" "${new}"
  done <<'ROWS'
ios-core|e2e-ios.yml|false|ios-core-poll ios-bg-mirror
ios-location|e2e-ios-auth-tier.yml|false|ios-auth-tier
ios-location|e2e-ios-real-gps.yml|false|ios-real-gps
ios-profile|e2e-profile.yml:e2e_profile_ios|false|ios-profile-sharing
ios-bgp-when-in-use-live-sync|e2e-ios-background-publish.yml|when-in-use-live-sync|ios-bg-publish-when-in-use-live-sync
ios-bgp-always-live-sync|e2e-ios-background-publish.yml|always-live-sync|ios-bg-publish-always-live-sync
ios-bgp-when-in-use-poll|e2e-ios-background-publish.yml|when-in-use-poll|ios-bg-publish-when-in-use-poll
ROWS

  # The script itself: each half is what it says, and together they are the whole.
  for d in "" --config-only --build-only; do
    : > "${tmp}/calls"
    HAVEN_LIVE_SYNC=false FAKE_CALLS="${tmp}/calls" PATH="${tmp}/bin:${PATH}" \
      bash "${REPO_ROOT}/tooling/e2e/ci/prebuild-ios-app.sh" ${d} integration_test/x_test.dart > /dev/null 2>&1 || echo failed >> "${tmp}/calls"
    calls . > "${tmp}/half${d}"
  done
  is "the build's two halves make the whole, configured first" "$(cat "${tmp}/half")" "$(cat "${tmp}/half--config-only" "${tmp}/half--build-only")"
  is "and only the first is the config pass" "1 0" "$(grep -c -- --config-only "${tmp}/half--config-only") $(grep -c -- --config-only "${tmp}/half--build-only")"
}

main() {
  local verb="${1:-}"
  [[ $# -eq 0 ]] || shift
  case "${verb}:$#" in
    plan:1) cmd_plan "$@" ;;
    servers:1) cmd_servers "$1" ;;
    configure:1) cmd_build "$1" --config-only ;;
    prebuild:1) cmd_build "$1" --build-only ;;
    attempt:2) cmd_attempt "$@" ;;
    stop:0) cmd_stop ;;
    finish:2) cmd_finish "$@" ;;
    verdict:1) cmd_verdict "$@" ;;
    render:1) cmd_render "$@" ;;
    --self-test:0) self_test ;;
    *) die "usage: plan <batch> | servers <batch> | configure <batch> | prebuild <batch> | attempt <lane> <udid> | stop | finish <lane> <outcome> | verdict <batch> | render <file> | --self-test" ;;
  esac
}
main "$@"
