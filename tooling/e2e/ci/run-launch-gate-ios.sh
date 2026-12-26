#!/usr/bin/env bash
#
# The iOS launch gate's runner (docs/LAUNCH_GATE.md): the candidate simulator
# app, started from the OS through its production main(), offline.
#
#   fresh    uninstall (keychain reset), install the candidate, onboard
#            (intro -> create -> a terminal screen), cold relaunch: the same
#            terminal screen and, when setup is held, the name the first run
#            saved — restored through the Keychain identity it is keyed by.
#   upgrade  the previous release's simulator build (its GitHub Release asset
#            app-ios-simulator.zip + .sha256), onboarded in its own words;
#            the candidate installed over it with its data kept; the same
#            terminal screen and the same name.
#   baseline the upgrade leg from a fixed older release (BASELINE_TAG), run
#            when the previous release is newer than it.
#
# The XCUITest bundle (tooling/e2e/ios-launch-gate) does the driving; this
# script installs, blocks egress, picks which test method each xcodebuild run
# executes (-only-testing) and classifies what came back.
#
# Offline, because a release build knows only production relays: pf drops new
# TCP 80/443 and UDP 443 from the host the simulator shares (an anchor under
# com.apple, a pf enable token kept and released, the rules and the anchor's
# reach asserted). A probe that must not connect must fail at both ends of every
# stretch of block, and the block is released on every exit (and again by the
# workflow's `if: always()` step through --release-egress).
#
# The block opens for EGRESS_OPEN_SECS between legs, and only there: jobs that
# hold it for the whole drive lose contact with GitHub far more often than
# others on the same image (docs/LAUNCH_GATE.md). No Haven build meets an
# opening: the rules are lifted only once the app is uninstalled and the
# simulator, still answering, lists no Haven build and runs none, and they are
# back and probed before the next install.
#
# Dropped, not refused: the Actions runner shares this host, and its Listener
# cancels the job when a run-service lease renewal fails after a good one
# (actions/runner#4635: a null dereference in the retry path) or its broker
# poll fails ten times running. A refused connect fails each attempt at once,
# so the renewal gives up 20-60 s into a refusal. A dropped SYN hangs each
# attempt for a minute or more, so the renewal needs about 320 s of unbroken
# block and the broker close to an hour (each of its ten errors is five
# attempts), where a passing run's longest block, one leg's, takes an estimated
# 3-5 min: a slow run can still be cancelled, far more rarely. The workflow then
# reads the runner's own log with runner-cancel-cause.sh, which reports which of
# the lines those paths write it holds. Revert to `block return` once hosted
# runners ship the fix for #4635.
#
# The predecessor is the newest by version of the non-draft, non-prerelease
# releases with a plain vMAJOR.MINOR.PATCH tag below the candidate's (a pull
# request rules out nothing by version), not yanked for ios or all in
# scripts/ci/launch_gate_yanked_releases.txt, that carries app-ios-simulator.zip
# and its .sha256: a release whose iOS gate failed never reached TestFlight, so
# the release before it is what iOS users upgrade from. It is looked up and
# downloaded before egress is blocked, as is the baseline's build, fetched by
# its tag with the same checksum and unpacking checks.
#
# Usage:
#   run-launch-gate-ios.sh <simulator-udid> <candidate Runner.app> <.xctestrun>
#   run-launch-gate-ios.sh --release-egress   undo a block a killed run left
#   run-launch-gate-ios.sh --self-test        hermetic; no simulator, no Xcode
#
# Environment:
#   HAVEN_LAUNCH_GATE_CANDIDATE_TAG  the tag being released ('' outside a tag)
#   GITHUB_REPOSITORY, GH_TOKEN      the release lookup
#   HAVEN_LOGSCAN                    'true' runs the identifier scanner in the
#                                    gate over the summary (logscan-gate.sh)
#
# Output: /tmp/launch-gate-ios/launch-gate-summary.log, the one file a lane
# uploads, written by this script alone (legs, verdicts, the allowlisted lines
# of each xcodebuild transcript and, for a failed leg, the main thread of an
# app left running and its process state in fixed words, crash-report fields
# and frames, and the termination records the simulator logged) and passed
# through the log-privacy gate before it is echoed. Transcripts, result
# bundles, samples, log exports and the downloaded build stay in an owner-only
# work directory deleted on exit.
#
# Exit: 0 every leg passed; 1 the candidate failed (product); 3 infrastructure
# (a second attempt runs only when this one started no test case); 4 the
# previous release's build, or the baseline's, failed as the upgrade source
# (docs/LAUNCH_GATE.md says when to yank or re-pin it); 5 the fresh legs passed
# and no iOS predecessor build exists to upgrade from; 2 misuse, a missing or
# malformed yanked-release list, or a yanked baseline. Written for bash 3.2,
# macOS's /bin/bash, whichever bash PATH resolves.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
readonly SCRIPT_DIR
REPO_ROOT="$(cd "${SCRIPT_DIR}/../../.." && pwd)"
readonly REPO_ROOT
# shellcheck source=tooling/e2e/ci/logscan-gate.sh
source "${SCRIPT_DIR}/logscan-gate.sh"

readonly BUNDLE_ID='com.oblivioustech.haven'
readonly TEST_TARGET='LaunchGateUITests/LaunchGateUITests'
readonly ASSET_ZIP='app-ios-simulator.zip'
readonly PF_ANCHOR='com.apple/haven-launch-gate'
# The last release whose iOS build stored the identity key through
# flutter_secure_storage_darwin 0.2.0. Every later build reads such a Keychain
# item only through darwin's legacy fallback, and once the previous release is
# itself an 11.x build the upgrade leg no longer stores one
# (check_release_launch_gated.sh G14).
readonly BASELINE_TAG='v0.1.19'
readonly NEEDLE_DIR=/tmp/haven-soak/needles
readonly OUT_DIR=/tmp/launch-gate-ios
readonly SUMMARY_LOG=/tmp/launch-gate-ios/launch-gate-summary.log
readonly REPORT=/tmp/ios-logscan/launch-gate.ndjson
# One xcodebuild run: the runner app's install and launch, then one test,
# which XCTest itself stops at TEST_ALLOWANCE_SECS.
readonly TEST_SECS="${HAVEN_LAUNCH_GATE_TEST_SECS:-900}"
readonly TEST_ALLOWANCE_SECS=600
readonly KILL_GRACE_SECS="${HAVEN_LAUNCH_GATE_KILL_GRACE_SECS:-30}"
# How long ReportCrash may take to write a failed leg's report.
readonly IPS_SETTLE_SECS="${HAVEN_LAUNCH_GATE_IPS_SETTLE_SECS:-30}"
# A failed leg's `sample`, simulator-log read and launch of Settings, an
# opening's app list, and the uninstall at exit: a wedged simulator can hold
# any of them past the attempt's timeout.
readonly DIAG_SECS="${HAVEN_LAUNCH_GATE_DIAG_SECS:-25}"
readonly DIAG_GRACE_SECS=2
readonly PROBE_SECS=10
# The Listener renews its lease every 60 s, and an attempt already hanging when
# the block lifts can take about 90 s to be made again. No assertion rests on it.
readonly EGRESS_OPEN_SECS="${HAVEN_LAUNCH_GATE_EGRESS_OPEN_SECS:-120}"
readonly APP_GONE_SECS="${HAVEN_LAUNCH_GATE_APP_GONE_SECS:-10}"
readonly STATE_DIR="${HAVEN_LAUNCH_GATE_STATE_DIR:-/tmp/haven-launch-gate-ios-state}"
readonly DIAG_DIR="${HAVEN_LAUNCH_GATE_DIAG_DIR:-${HOME}/Library/Logs/DiagnosticReports}"
readonly YANKED_LIST="${HAVEN_LAUNCH_GATE_YANKED:-${REPO_ROOT}/scripts/ci/launch_gate_yanked_releases.txt}"

# ARB key -> the TEST_RUNNER_ variable the UI test reads (xcodebuild strips the
# prefix). The first three are required of every build driven.
readonly LABEL_KEYS='onboardingWelcomeCta:GATE_WELCOME_CTA
onboardingCreateIdentityCta:GATE_CREATE_CTA
commonSettings:GATE_MAP
locationDisclosureNotNow:GATE_DISCLOSURE_NOT_NOW
onboardingFinishSetupError:GATE_SETUP_HELD
onboardingCreateIdentityError:GATE_CREATE_ERROR
onboardingDisplayNameError:GATE_NAME_ERROR'

WORK=""
TEST_STARTED=0
FINAL_RC=0
GATE_REASON=""
BLOCKED_SINCE=0
# Why run_test's last run failed, when the app's launch never came up. Not
# GATE_REASON, which holds an unusable source's reason while the other legs run.
LAUNCH_REASON=""

note() { printf '%s\n' "$*" >>"${SUMMARY_LOG}"; }

# ---------------------------------------------------------------------------
# Bounded runs. macOS has no coreutils `timeout`.
# ---------------------------------------------------------------------------

# run_bounded <secs> <grace secs> <log> <cmd>... — the command's status, or 124
# when it was still running at <secs> (SIGTERM, then SIGKILL after <grace
# secs>; 124 even when the SIGTERM ends it). No `shift`: the lane budget reads
# the bound from the caller's argument.
run_bounded() {
  local secs="$1" grace_secs="$2" log="$3" pid rc=0
  "${@:4}" >>"${log}" 2>&1 &
  pid=$!
  local deadline=$(( SECONDS + secs ))
  while (( SECONDS < deadline )); do
    kill -0 "${pid}" 2>/dev/null || break
    sleep 1
  done
  # The last poll's sleep can carry the clock past the deadline after the
  # command exited: only one still running now has outlived its bound.
  if ! kill -0 "${pid}" 2>/dev/null; then
    wait "${pid}" || rc=$?
    return "${rc}"
  fi
  kill -TERM "${pid}" 2>/dev/null || true
  local grace=$(( SECONDS + grace_secs ))
  while (( SECONDS < grace )); do
    kill -0 "${pid}" 2>/dev/null || break
    sleep 1
  done
  kill -KILL "${pid}" 2>/dev/null || true
  wait "${pid}" 2>/dev/null || true
  return 124
}

# ---------------------------------------------------------------------------
# Labels from an ARB
# ---------------------------------------------------------------------------

# arb_env <arb file> — NUL-separated TEST_RUNNER_GATE_*=<label> for the keys the
# ARB has; rc 3 when a required key is absent or a label is not literal text.
arb_env() {
  python3 -I -c '
import json, sys
pairs = [line.split(":") for line in sys.argv[2].splitlines()]
with open(sys.argv[1], encoding="utf-8") as f:
    arb = json.load(f)
out = []
for i, (key, var) in enumerate(pairs):
    value = arb.get(key)
    if value is None and i >= 3:
        continue
    if not isinstance(value, str) or not value or "{" in value or "\n" in value:
        print("no literal label for " + key, file=sys.stderr)
        sys.exit(3)
    out.append("TEST_RUNNER_" + var + "=" + value)
sys.stdout.write("".join(v + "\0" for v in out))
' "$1" "${LABEL_KEYS}"
}

# ---------------------------------------------------------------------------
# Egress
# ---------------------------------------------------------------------------

# 0 when the probe did not connect, which is what a block must do. A dropped
# SYN is never answered: curl gives up at PROBE_SECS.
probe_blocked() { # <url>
  ! curl -sS --max-time "${PROBE_SECS}" -o /dev/null "$1" >/dev/null 2>&1
}

block_egress_pf() {
  local out token
  out="$(sudo pfctl -E 2>&1)" || { GATE_REASON="pfctl -E failed"; return 3; }
  token="$(sed -n 's/^Token : \([0-9][0-9]*\)$/\1/p' <<<"${out}")"
  [[ -n "${token}" ]] || { GATE_REASON="pfctl -E returned no enable token"; return 3; }
  printf '%s\n' "${token}" >"${STATE_DIR}/pf.token"
  load_egress_rules
}

load_egress_rules() {
  local rules info main
  BLOCKED_SINCE="${SECONDS}"
  printf '%s\n' \
    'block drop out quick proto tcp from any to any port 443 flags S/SA' \
    'block drop out quick proto tcp from any to any port 80 flags S/SA' \
    'block drop out quick proto udp from any to any port 443' \
    | sudo pfctl -a "${PF_ANCHOR}" -f - >/dev/null 2>&1 \
    || { GATE_REASON="pf refused the anchor's rules"; return 3; }
  rules="$(sudo pfctl -a "${PF_ANCHOR}" -sr 2>/dev/null)" || rules=""
  grep -qE '^block drop out quick proto tcp .*port = (443|https) flags S/SA' <<<"${rules}" \
    && grep -qE '^block drop out quick proto tcp .*port = (80|http|www) flags S/SA' <<<"${rules}" \
    && grep -qE '^block drop out quick proto udp .*port = (443|https)' <<<"${rules}" \
    || { GATE_REASON="the pf anchor does not hold the three drop rules"; return 3; }
  info="$(sudo pfctl -s info 2>/dev/null)" || info=""
  grep -q '^Status: Enabled' <<<"${info}" || { GATE_REASON="pf is not enabled"; return 3; }
  # Rules in an anchor the main ruleset never evaluates block nothing.
  main="$(sudo pfctl -sr 2>/dev/null)" || main=""
  grep -qF 'anchor "com.apple/*"' <<<"${main}" \
    || { GATE_REASON="the main pf ruleset does not evaluate com.apple/*"; return 3; }
}

block_egress() {
  mkdir -p "${STATE_DIR}"
  chmod 0700 "${STATE_DIR}"
  block_egress_pf || return $?
  egress_still_blocked || return $?
  note "egress: blocked (pf); a probe that must not connect did not"
}

egress_still_blocked() {
  probe_blocked https://github.com/ || { GATE_REASON="egress is not blocked: the probe connected"; return 3; }
}

# The simulator app's process: a host process, named by the device it runs on.
app_pid() {
  pgrep -f "/Devices/${UDID}/data/Containers/Bundle/Application/[^/]+/Runner\.app/Runner( |\$)"
}

# 0 only when the simulator answers, lists no Haven build and runs none:
# uninstall_app reads any failure of get_app_container as an app that is gone,
# which a simulator that stopped answering gives too. Asked again until
# APP_GONE_SECS, because the list and the process may outlast the uninstall by a
# moment; one pass must show it all.
no_haven_installed() {
  local rc reason="" apps="${WORK}/apps" deadline=$(( SECONDS + APP_GONE_SECS ))
  while (( SECONDS < deadline )); do
    : >"${apps}"
    if ! run_bounded "${DIAG_SECS}" "${DIAG_GRACE_SECS}" "${apps}" xcrun simctl listapps "${UDID}" \
      || ! grep -qF '"com.apple.Preferences"' "${apps}"; then
      reason="the simulator would not list its apps after an uninstall"
    # Quoted, because the gate's own UI-test runner carries the id as a prefix.
    elif grep -qF "\"${BUNDLE_ID}\"" "${apps}"; then
      reason="the simulator still lists a Haven build after an uninstall"
    else
      rc=0
      app_pid >/dev/null 2>&1 || rc=$?
      # 1 is "no such process"; any other failure is an error, not an absence.
      (( rc != 1 )) || return 0
      reason="no Haven process could be shown gone after an uninstall"
    fi
    sleep 1
  done
  GATE_REASON="${reason}"
  return 3
}

# Only the anchor's rules go: pf stays enabled under the same token, and
# without rules it passes everything. Nothing needs its states flushed: a
# connection belongs to its process, and no Haven process is alive.
reopen_egress_between_legs() {
  local lasted host=reached
  egress_still_blocked || return 3
  uninstall_app "${UDID}" || return 3
  no_haven_installed || return 3
  lasted=$(( SECONDS - BLOCKED_SINCE ))
  sudo pfctl -a "${PF_ANCHOR}" -F rules >/dev/null 2>&1 \
    || { GATE_REASON="pf would not lift the anchor's rules between legs"; return 3; }
  sleep "${EGRESS_OPEN_SECS}"
  # Said, never judged: a network that is down is not the gate's failure, but an
  # opening that opened nothing must not count as one.
  if probe_blocked https://github.com/; then host="not reached"; fi
  load_egress_rules || return 3
  egress_still_blocked || return 3
  note "egress: opened ${EGRESS_OPEN_SECS} s between legs, host ${host}, no Haven build installed, after ${lasted} s blocked; blocked again"
}

release_egress() {
  if [[ -f "${STATE_DIR}/pf.token" ]]; then
    sudo pfctl -a "${PF_ANCHOR}" -F all >/dev/null 2>&1 || true
    sudo pfctl -X "$(cat "${STATE_DIR}/pf.token")" >/dev/null 2>&1 || true
    rm -f "${STATE_DIR}/pf.token"
  fi
}

# ---------------------------------------------------------------------------
# The previous release's simulator build, and the baseline's
# ---------------------------------------------------------------------------

PREV_TAG=""
PREV_APP=""
BASE_APP=""
declare -a PREV_ENV=()
declare -a BASE_ENV=()
declare -a CAND_ENV=()

# resolve_previous — 0 with PREV_TAG/PREV_APP/PREV_ENV set; 5 no predecessor
# build; 4 the predecessor's build is unusable; 3 the lookup failed; 2 the
# yanked list is missing or malformed.
resolve_previous() {
  local releases yanked="" tag reason rc=0
  [[ -f "${YANKED_LIST}" ]] || { GATE_REASON="the yanked-release list is missing"; return 2; }
  local platform
  while read -r tag platform reason; do
    [[ -z "${tag}" || "${tag}" == \#* ]] && continue
    [[ "${tag}" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ && "${platform}" =~ ^(android|ios|all)$ && -n "${reason}" ]] \
      || { GATE_REASON="the yanked-release list has a line that is not '<vMAJOR.MINOR.PATCH> <android|ios|all> <reason>'"; return 2; }
    [[ "${platform}" == android ]] || yanked="${yanked} ${tag}"
  done <"${YANKED_LIST}"
  releases="$(gh api "repos/${GITHUB_REPOSITORY}/releases?per_page=100" 2>/dev/null)" \
    || { GATE_REASON="the release list could not be read"; return 3; }
  tag="$(python3 -I -c '
import json, re, sys
releases, cand, yanked = json.loads(sys.argv[1]), sys.argv[2], set(sys.argv[3].split())
def ver(t):
    m = re.fullmatch(r"v(\d+)\.(\d+)\.(\d+)", t)
    return tuple(int(x) for x in m.groups()) if m else None
limit = ver(cand) if cand else None
eligible = [r for r in releases
            if not r.get("draft") and not r.get("prerelease") and ver(r.get("tag_name", ""))
            and r["tag_name"] != cand and r["tag_name"] not in yanked
            and (limit is None or ver(r["tag_name"]) < limit)]
pair = {sys.argv[4], sys.argv[4] + ".sha256"}
carrying = [r for r in eligible if pair <= {a.get("name") for a in r.get("assets", [])}]
if not carrying:
    sys.exit(5)
print(max(carrying, key=lambda r: ver(r["tag_name"]))["tag_name"])
' "${releases}" "${HAVEN_LAUNCH_GATE_CANDIDATE_TAG:-}" "${yanked}" "${ASSET_ZIP}")" || rc=$?
  case "${rc}" in
    0) ;;
    5) note "upgrade: no iOS predecessor build (no eligible release carries ${ASSET_ZIP} and its checksum)"; return 5 ;;
    *) GATE_REASON="the predecessor could not be chosen"; return 3 ;;
  esac
  PREV_TAG="${tag}"
  fetch_source "${tag}" previous || return $?
  PREV_APP="${SOURCE_APP}"
  PREV_ENV=("${LOADED_ENV[@]}")
  note "upgrade: source ${tag}"
}

# resolve_baseline — 0 with BASE_APP/BASE_ENV set; 5 no baseline leg, because
# the upgrade leg already starts from BASELINE_TAG or a release before it, or
# there is no usable upgrade source; 4 the baseline's build is unusable; 3 its
# download failed; 2 it is yanked for iOS. After resolve_previous.
resolve_baseline() { # <resolve_previous rc>
  local tag platform reason
  while read -r tag platform reason; do
    if [[ "${tag}" == "${BASELINE_TAG}" && "${platform}" =~ ^(ios|all)$ ]]; then
      GATE_REASON="the baseline ${BASELINE_TAG} is yanked for iOS: re-pin BASELINE_TAG"
      return 2
    fi
  done <"${YANKED_LIST}"
  if (( $1 == 4 )); then
    note "baseline: skipped (the upgrade source ${PREV_TAG} is unusable)"
    return 5
  fi
  if (( $1 != 0 )); then
    note "baseline: skipped (no upgrade source)"
    return 5
  fi
  if [[ "${PREV_TAG}" == "${BASELINE_TAG}" ]]; then
    note "baseline: skipped (${BASELINE_TAG} is the previous release: the upgrade leg covers it)"
    return 5
  fi
  if ! version_above "${PREV_TAG}" "${BASELINE_TAG}"; then
    note "baseline: skipped (${BASELINE_TAG} is not older than the upgrade source ${PREV_TAG})"
    return 5
  fi
  fetch_source "${BASELINE_TAG}" baseline || return $?
  BASE_APP="${SOURCE_APP}"
  BASE_ENV=("${LOADED_ENV[@]}")
  note "upgrade: baseline ${BASELINE_TAG}"
}

# version_above <vA.B.C> <vX.Y.Z> — 0 when the first is the later version.
version_above() {
  local IFS=. i
  local -a a b
  read -r -a a <<<"${1#v}"
  read -r -a b <<<"${2#v}"
  for i in 0 1 2; do
    (( a[i] == b[i] )) || { (( a[i] > b[i] )); return; }
  done
  return 1
}

# fetch_source <tag> <name> — 0 with SOURCE_APP and LOADED_ENV set from <tag>'s
# simulator asset and English ARB; 4 the build is unusable; 3 a download failed.
SOURCE_APP=""
fetch_source() {
  local tag="$1" dl="${WORK}/$2" line
  mkdir -p "${dl}"
  gh release download "${tag}" --repo "${GITHUB_REPOSITORY}" --dir "${dl}" \
    --pattern "${ASSET_ZIP}" --pattern "${ASSET_ZIP}.sha256" >/dev/null 2>&1 \
    || { GATE_REASON="${tag}'s simulator asset could not be downloaded"; return 3; }
  line="$(cat "${dl}/${ASSET_ZIP}.sha256")"
  [[ "${line:0:64}" =~ ^[0-9a-f]{64}$ && "${line:64}" == "  ${ASSET_ZIP}" ]] \
    || { GATE_REASON="${tag}'s checksum file does not name ${ASSET_ZIP} alone"; return 4; }
  # release-build.yml verified the pair before attaching it, so a mismatch
  # here is the download's.
  (cd "${dl}" && shasum -a 256 -c "${ASSET_ZIP}.sha256" >/dev/null 2>&1) \
    || { GATE_REASON="${tag}'s ${ASSET_ZIP} does not match its checksum as downloaded"; return 3; }
  ditto -x -k "${dl}/${ASSET_ZIP}" "${dl}/x" >/dev/null 2>&1 \
    || { GATE_REASON="${tag}'s ${ASSET_ZIP} does not unpack"; return 4; }
  SOURCE_APP="${dl}/x/Runner.app"
  [[ "$(cd "${dl}/x" && ls)" == "Runner.app" ]] && simulator_app_ok "${SOURCE_APP}" \
    || { GATE_REASON="${tag}'s ${ASSET_ZIP} is not one simulator Runner.app"; return 4; }
  git -C "${REPO_ROOT}" fetch --quiet --depth=1 origin "+refs/tags/${tag}:refs/tags/${tag}" >/dev/null 2>&1 \
    && git -C "${REPO_ROOT}" show "${tag}:haven/lib/l10n/app_en.arb" >"${dl}.arb" 2>/dev/null \
    || { GATE_REASON="${tag}'s English ARB could not be read"; return 3; }
  load_env "${dl}.arb" \
    || { GATE_REASON="${tag}'s ARB lacks a label the journey needs"; return 4; }
}

# simulator_app_ok <Runner.app> — Haven's bundle id, built for the simulator.
simulator_app_ok() {
  [[ -f "$1/Info.plist" ]] || return 1
  python3 -I -c '
import plistlib, sys
with open(sys.argv[1] + "/Info.plist", "rb") as f:
    p = plistlib.load(f)
sys.exit(0 if p.get("CFBundleIdentifier") == sys.argv[2] and p.get("DTPlatformName") == "iphonesimulator" else 1)
' "$1" "${BUNDLE_ID}"
}

# load_env <arb> — LOADED_ENV from arb_env, which always yields the three
# required labels.
LOADED_ENV=()
load_env() {
  local item out="${WORK}/labels"
  arb_env "$1" >"${out}" || return 1
  LOADED_ENV=()
  while IFS= read -r -d '' item; do LOADED_ENV+=("${item}"); done <"${out}"
  rm -f "${out}"
}

# ---------------------------------------------------------------------------
# Installs
# ---------------------------------------------------------------------------

installed_executable_sha() { # <udid>
  local container exe
  container="$(xcrun simctl get_app_container "$1" "${BUNDLE_ID}" app 2>/dev/null)" || return 1
  exe="$(bundle_executable "${container}")"
  shasum -a 256 "${container}/${exe}" | cut -d' ' -f1
}

bundle_executable() {
  python3 -I -c '
import plistlib, sys
with open(sys.argv[1] + "/Info.plist", "rb") as f:
    print(plistlib.load(f).get("CFBundleExecutable", "Runner"))
' "$1"
}

# The Keychain outlives an uninstall; reset it so every leg creates its own
# identity rather than finding the last leg's.
uninstall_app() { # <udid>
  xcrun simctl uninstall "$1" "${BUNDLE_ID}" >/dev/null 2>&1 || true
  if xcrun simctl get_app_container "$1" "${BUNDLE_ID}" app >/dev/null 2>&1; then
    GATE_REASON="the simulator still holds the app after an uninstall"; return 3
  fi
  xcrun simctl keychain "$1" reset >/dev/null 2>&1 \
    || { GATE_REASON="the simulator's keychain could not be reset"; return 3; }
}

# ---------------------------------------------------------------------------
# One xcodebuild run of one test method
# ---------------------------------------------------------------------------

# Crash reports present now, so a leg names only its own.
ips_mark() { # <file>
  ls "${DIAG_DIR}"/Runner*.ips 2>/dev/null | sort >"$1" || true
}

# New Runner crash reports (bug_type 309) since <mark>, one path per line.
ips_new_crashes() { # <mark>
  local f
  ls "${DIAG_DIR}"/Runner*.ips 2>/dev/null | sort | comm -13 "$1" - | while IFS= read -r f; do
    python3 -I -c '
import json, sys
with open(sys.argv[1], encoding="utf-8", errors="replace") as f:
    head = json.loads(f.readline())
sys.exit(0 if str(head.get("bug_type")) == "309" else 1)
' "${f}" 2>/dev/null && printf '%s\n' "${f}"
  done
  return 0
}

# The exception, its first code (an EXC_BAD_ACCESS's second is the faulting
# address), who terminated the process (namespace, code, the terminating
# process's name) and the crashed and main threads' frames (image basename +
# symbol) of each report: no path, address, process id, timestamp, device or
# incident id.
ips_summary() { # <report>...
  python3 -I -c '
import json, os, re, sys
for n, path in enumerate(sys.argv[1:], 1):
    with open(path, encoding="utf-8", errors="replace") as f:
        f.readline()
        try:
            body = json.loads(f.read())
        except ValueError:
            print("crash report %d: body unreadable" % n)
            continue
    exc = body.get("exception") or {}
    print("crash report %d: %s %s" % (n, exc.get("type", "?"), exc.get("signal", "")))
    code = re.match(r"(0x[0-9a-fA-F]{1,16})(?:,|$)", str(exc.get("codes", "")))
    if code:
        print("  exception code: " + code.group(1))
    term = body.get("termination") or {}
    if term:
        code = term.get("code")
        by = str(term.get("byProc", ""))
        print("  termination: namespace %s, code %s%s" % (
            term.get("namespace", "?") if re.fullmatch(r"[A-Z_]{1,32}", str(term.get("namespace", ""))) else "?",
            hex(code) if isinstance(code, int) else "?",
            ", by " + by if re.fullmatch(r"[A-Za-z0-9_.-]{1,40}", by) else ""))
    images = body.get("usedImages") or []
    def image(i):
        if isinstance(i, int) and 0 <= i < len(images):
            img = images[i]
            return img.get("name") or os.path.basename(img.get("path") or "") or "?"
        return "?"
    def frames(label, fs):
        print("  " + label)
        for k, fr in enumerate(fs[:32]):
            print("    #%02d %s %s" % (k, image(fr.get("imageIndex")), fr.get("symbol", "?")))
    threads = body.get("threads") or []
    i = body.get("faultingThread")
    if isinstance(i, int) and 0 <= i < len(threads):
        frames("crashed thread", threads[i].get("frames") or [])
    main = next((k for k, t in enumerate(threads) if t.get("queue") == "com.apple.main-thread"), 0)
    if threads and main != i:
        frames("main thread", threads[main].get("frames") or [])
    if body.get("lastExceptionBacktrace"):
        frames("last exception backtrace", body["lastExceptionBacktrace"])
' "$@"
}

# Frame lines (stdin) as the log-privacy gate can read them, because a summary
# the gate flags is deleted unread, evidence and all: a Rust symbol printed
# demangled with its hash, as `sample` prints one, loses its `::h<16 hex>`; a
# Swift argument-label list `(a:b:)` is written `(a b)`, so a `name:` label
# does not read as a name assigned a value; and any unbroken run long enough to
# pass for base64 is cut.
frame_names() {
  python3 -I -c '
import re, sys
for line in sys.stdin:
    line = re.sub(r"::h[0-9a-f]{16}\b", "", line.rstrip("\n"))
    line = re.sub(r"\(((?:[A-Za-z_][A-Za-z0-9_]*:)+)\)", lambda m: "(" + m.group(1)[:-1].replace(":", " ") + ")", line)
    print(re.sub(r"[A-Za-z0-9+/_$]{32,}", lambda m: m.group(0)[:24] + "…", line))
'
}

# The app's process in fixed words: one spawned and never resumed, or stuck
# exiting, is not one that ran and stalled. One -o per keyword, because macOS's
# ps takes everything after an `=` as that column's header.
process_state() { # <leg> <pid>
  local stat etime cputime state age='a minute or more' cpu='no CPU time'
  read -r stat etime cputime <<<"$(ps -o stat= -o etime= -o time= -p "$2" 2>/dev/null)" || true
  case "${stat}" in
    '') note "leg $1: the app's process state could not be read"; return 0 ;;
    Z*|*E*) state='exiting' ;;
    T*) state='suspended' ;;
    *) state='running' ;;
  esac
  [[ "${etime}" != 00:* ]] || age='under a minute'
  [[ "${cputime}" != *[1-9]* ]] || cpu='some CPU time'
  note "leg $1: the app's process was ${state}, ${age} old, and had used ${cpu}"
}

# A stalled launch writes no crash report, and a test that fails on it can
# leave it running: a one-second sample of the simulator app (a host process)
# says where its main thread is held. Its heaviest path, leaf last, as image
# basename + symbol: no address, offset, path or process id.
app_main_thread() { # <leg>
  local pid rc=0 out="${WORK}/$1.sample"
  pid="$(app_pid | head -n 1)" || pid=""
  if [[ ! "${pid}" =~ ^[0-9]+$ ]]; then
    note "leg $1: the app was not running after the test"
    return 0
  fi
  process_state "$1" "${pid}"
  # Which of the three it was tells a read that never finished from a refusal.
  run_bounded "${DIAG_SECS}" "${DIAG_GRACE_SECS}" /dev/null sample "${pid}" 1 -mayDie -file "${out}" || rc=$?
  if (( rc == 124 )); then
    note "leg $1: the app was running after the test; sample was still running after ${DIAG_SECS} s"
    return 0
  elif (( rc != 0 )); then
    note "leg $1: the app was running after the test; sample exited ${rc}"
    return 0
  elif [[ ! -s "${out}" ]]; then
    note "leg $1: the app was running after the test; sample wrote nothing"
    return 0
  fi
  note "leg $1: the app was running after the test; its main thread's heaviest path, leaf last:"
  python3 -I -c '
import re, sys
thread = re.compile(r"^\s*\d+\s+Thread_\d+")
frame = re.compile(r"^(\s*[+!:| ]*\s*)\d+\s+(.*?)\s+\(in ([^)]*)\)")
path, inside, depth = [], False, -1
with open(sys.argv[1], encoding="utf-8", errors="replace") as f:
    for line in f:
        if thread.match(line):
            if inside:
                break
            inside = "com.apple.main-thread" in line
            continue
        m = frame.match(line) if inside else None
        if not m:
            if path:
                break
            continue
        if len(m.group(1)) <= depth:
            break
        depth = len(m.group(1))
        path.append((m.group(3), re.sub(r"\s*\[?0x[0-9a-fA-F]+\]?", "", m.group(2))))
if not path:
    print("  no main-thread call graph in the sample")
for k, (image, symbol) in enumerate(path[-40:]):
    print("    #%02d %s %s" % (k, image, symbol))
' "${out}" | frame_names >>"${SUMMARY_LOG}"
}

# What the simulator's own daemons logged about the app ending since <since>
# (RunningBoard's terminate and exit contexts, launchd_sim's exit status, a
# watchdog): a process the system ended writes no crash report. Fixed phrases
# with the codes, names and durations they carry, never a log line itself, a
# process id, an identity or a timestamp.
termination_records() { # <leg> <since, local "YYYY-MM-DD HH:MM:SS">
  local rc=0 out="${WORK}/$1.termination"
  : >"${out}"
  run_bounded "${DIAG_SECS}" "${DIAG_GRACE_SECS}" "${out}" xcrun simctl spawn "${UDID}" log show \
    --start "$2" --info --style ndjson \
    --predicate "process != \"Runner\" AND eventMessage CONTAINS \"${BUNDLE_ID}\"" || rc=$?
  if (( rc == 124 )); then
    note "leg $1: the simulator's log was still being read after ${DIAG_SECS} s"
    return 0
  elif (( rc != 0 )); then
    note "leg $1: the simulator's log read exited ${rc}"
    return 0
  fi
  python3 -I -c '
import json, os, re, sys
name = re.compile(r"[A-Za-z0-9_.-]{1,40}")
def phrases(msg):
    out = []
    m = re.search(r"exited due to (SIG[A-Z]{2,8})", msg)
    if m:
        by = re.search(r"sent by ([A-Za-z0-9_.-]{1,40})\[\d+\]", msg)
        ran = re.search(r"ran for (\d+)ms", msg)
        out.append("exited on " + m.group(1) + (", sent by " + by.group(1) if by else "")
                   + (", after %s ms" % ran.group(1) if ran else ""))
    m = re.search(r"exited with (?:abnormal )?code:? ?(-?\d+)", msg)
    if m:
        out.append("exited with code " + m.group(1))
    for reason in sorted(set(re.findall(r"\bOS_REASON_[A-Z_]{2,40}\b", msg))):
        out.append("reason " + reason)
    m = re.search(r"RBSTerminateContext\|([^>]*)", msg)
    if m:
        ctx, parts = m.group(1), []
        for key in ("domain", "code"):
            v = re.search(r"\b" + key + r":(0x[0-9A-Fa-f]{1,16}|\d{1,10})\b", ctx)
            if v:
                parts.append(key + " " + v.group(1))
        why = re.search(r"explanation:([A-Za-z][A-Za-z -]{0,60})", ctx)
        if why:
            parts.append("(" + why.group(1).strip() + ")")
        event = re.search(r"WatchdogEvent: ([A-Za-z-]{1,40})", msg)
        if event:
            parts.append("watchdog event " + event.group(1))
        out.append("terminated with context " + " ".join(parts))
    m = re.search(r"RBSProcessExitContext\| ([a-z]{1,20})", msg)
    if m:
        status = re.search(r"domain:([a-z]{1,20})\((\d+)\) code:([A-Za-z0-9_]{1,40})\((-?\d+)\)", msg)
        out.append("process exit " + m.group(1) + (
            "; domain %s(%s) code %s(%s)" % status.groups() if status else ""))
    m = re.search(r"termination reported by launchd \((-?\d+), (-?\d+), (-?\d+)\)", msg)
    if m:
        out.append("termination reported by launchd (%s, %s, %s)" % m.groups())
    m = re.search(r"exhausted real \(wall clock\) time allowance of ([0-9]{1,4}\.[0-9]{1,3}|[0-9]{1,4}) seconds", msg)
    if m:
        out.append("exhausted its wall-clock allowance of %s s" % m.group(1))
    if "Timed-out waiting for process" in msg:
        out.append("timed out waiting for the process to invalidate an assertion")
    if "Assertion did invalidate due to timeout" in msg:
        out.append("an assertion expired")
    return out
seen = []
with open(sys.argv[1], encoding="utf-8", errors="replace") as f:
    for raw in f:
        try:
            rec = json.loads(raw)
        except ValueError:
            continue
        if not isinstance(rec, dict):
            continue
        proc = os.path.basename(str(rec.get("processImagePath") or ""))
        proc = proc if name.fullmatch(proc) else "?"
        for p in phrases(str(rec.get("eventMessage") or "")):
            line = "  %s: %s" % (proc, p)
            if line not in seen:
                seen.append(line)
if not seen:
    print("  none")
for line in seen[:24]:
    print(line)
' "${out}" >"${out}.summary"
  note "leg $1: termination records the simulator logged for the app during the leg:"
  cat "${out}.summary" >>"${SUMMARY_LOG}"
}

# The transcript lines a summary may keep: test-case progress, XCTest failure
# and xcodebuild error lines, the result banners, the terminal marker and the
# word naming a missed name restore.
# Paths are cut to their last component and UUIDs (the simulator's) dropped.
# A line is cut at 640 characters: a failure names what was on screen after
# its reason (LaunchGateUITests.swift `seen()`), up to about 510 in all.
transcript_lines() { # <transcript>
  python3 -I -c '
import re, sys
uuid = re.compile(r"\b[0-9A-Fa-f]{8}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{12}\b")
path = re.compile(r"(?<![\w.])/(?:[^\s/:\x27\"]+/)+([^\s/:\x27\"]+)")
keep = re.compile(r"^\s*Test [Cc]ase \x27.*\x27 (started|passed|failed)|: error: |^\*\* TEST .*\*\*$|^\s*Executed \d+ tests?,|LAUNCH-GATE-TERMINAL (SETUP_HELD|MAP)$|LAUNCH-GATE-RESTORE (LATE|EMPTY|REPLACED|UNCHANGED)$|^Testing failed:")
tail = False
with open(sys.argv[1], encoding="utf-8", errors="replace") as f:
    for raw in f:
        line = raw.rstrip("\n")
        if "LAUNCH-GATE-NAME-DIGEST" in line:
            continue
        if keep.search(line) or (tail and line.startswith("\t")):
            tail = line.startswith("Testing failed:") or (tail and line.startswith("\t"))
            print("  | " + uuid.sub("<uuid>", path.sub(r"\1", line))[:640])
        else:
            tail = False
' "$1"
}

# run_test <leg> <method> <env assignment>... — 0 passed; 1 the test failed;
# 3 no test case started, or neither the app nor the simulator's own Settings
# would launch. LAUNCH_REASON is set when the app's launch never came up, and
# is then the caller's reason. Writes the transcript to ${WORK}/<leg>.log.
run_test() {
  local leg="$1" method="$2" rc=0 started=0 passed=0 failed=0
  shift 2
  LAUNCH_REASON=""
  local log="${WORK}/${leg}.log" mark="${WORK}/${leg}.ips-mark" crashes since diagnose=0
  : >"${log}"
  ips_mark "${mark}"
  since="$(date '+%Y-%m-%d %H:%M:%S')"
  run_bounded "${TEST_SECS}" "${KILL_GRACE_SECS}" "${log}" env "$@" xcodebuild test-without-building \
    -xctestrun "${XCTESTRUN}" -destination "id=${UDID}" \
    -only-testing:"${TEST_TARGET}/${method}" -parallel-testing-enabled NO \
    -test-timeouts-enabled YES -maximum-test-execution-time-allowance "${TEST_ALLOWANCE_SECS}" \
    -resultBundlePath "${WORK}/${leg}.xcresult" || rc=$?
  local pat="(-\[LaunchGateUITests\.LaunchGateUITests ${method}\]|LaunchGateUITests\.${method}\(\))"
  grep -qE "Test [Cc]ase '${pat}' started" "${log}" && started=1
  grep -qE "Test [Cc]ase '${pat}' passed" "${log}" && passed=1
  grep -qE "Test [Cc]ase '${pat}' failed" "${log}" && failed=1
  (( started )) && TEST_STARTED=1
  note "leg ${leg}: ${method} (xcodebuild rc ${rc})"
  transcript_lines "${log}" >>"${SUMMARY_LOG}"
  (( started )) && (( ! passed || failed || rc != 0 )) && diagnose=1
  # First, while a stalled app may still be running.
  (( diagnose )) && app_main_thread "${leg}"
  # A failed leg's report can land a moment after the process died.
  crashes="$(ips_new_crashes "${mark}")"
  if [[ -z "${crashes}" ]] && (( diagnose )); then
    local deadline=$(( SECONDS + IPS_SETTLE_SECS ))
    while (( SECONDS < deadline )); do
      crashes="$(ips_new_crashes "${mark}")"
      [[ -z "${crashes}" ]] || break
      sleep 1
    done
  fi
  if [[ -n "${crashes}" ]]; then
    local -a reports=()
    while IFS= read -r f; do reports+=("${f}"); done <<<"${crashes}"
    note "leg ${leg}: the app crashed"
    ips_summary "${reports[@]}" | frame_names >>"${SUMMARY_LOG}"
  elif (( diagnose )); then
    note "leg ${leg}: no crash report for the app within ${IPS_SETTLE_SECS} s"
  fi
  (( diagnose )) && termination_records "${leg}" "${since}"
  [[ -z "${crashes}" ]] || return 1
  if (( passed && ! failed && rc == 0 )); then return 0; fi
  if (( ! started )); then
    note "leg ${leg}: no test case started"
    return 3
  fi
  (( rc == 124 )) && note "leg ${leg}: xcodebuild outlived its ${TEST_SECS} s bound"
  # XCTest gave up on the launch itself, nothing crashed and the process is
  # still there: the app and the simulator look alike from here, unless the
  # simulator cannot launch its own Settings either.
  if grep -qE ': error: .*(does not have a process ID|Timed out attempting to launch app)' "${log}" \
    && app_pid >/dev/null 2>&1; then
    LAUNCH_REASON="leg ${leg}: the app's launch never came up, and the simulator could not launch its own Settings either"
    run_bounded "${DIAG_SECS}" "${DIAG_GRACE_SECS}" /dev/null xcrun simctl launch "${UDID}" com.apple.Preferences || return 3
    LAUNCH_REASON="leg ${leg}: the app's launch never came up, with its process there, no crash report and the simulator able to launch its own Settings: cause unproven, so do not yank or re-pin on this run alone"
  fi
  return 1
}

# The caller's reason for a failed run_test, unless run_test has its own.
run_failed() { # <reason>
  GATE_REASON="${LAUNCH_REASON:-$1}"
}

marker() { # <leg> <name> — the value a passed test printed after "LAUNCH-GATE-<name> "
  sed -n "s/.*LAUNCH-GATE-$2 \([A-Za-z0-9_]*\)\$/\1/p" "${WORK}/$1.log" | tail -n 1
}

# ---------------------------------------------------------------------------
# Legs
# ---------------------------------------------------------------------------

leg_fresh() {
  local rc=0 terminal
  uninstall_app "${UDID}" || return 3
  xcrun simctl install "${UDID}" "${CANDIDATE}" >/dev/null 2>&1 \
    || { GATE_REASON="the simulator refused to install the candidate"; return 1; }
  run_test fresh testFreshInstallThenColdRelaunch ${CAND_ENV[@]+"${CAND_ENV[@]}"} || rc=$?
  case "${rc}" in
    0) terminal="$(marker fresh TERMINAL)"
       note "leg fresh: PASS (terminal ${terminal:-unknown}; cold relaunch restored it)" ;;
    3) run_failed "the fresh leg's test never started" ;;
    *) run_failed "the candidate failed the fresh install and cold relaunch" ;;
  esac
  return "${rc}"
}

# leg_upgrade <leg> <source tag> <source Runner.app> [<source env>...] — the
# source onboarded as test run <leg>-source, then the candidate over it as <leg>.
leg_upgrade() {
  local leg="$1" tag="$2" app="$3" rc=0 terminal digest salt want got
  shift 3
  uninstall_app "${UDID}" || return 3
  xcrun simctl install "${UDID}" "${app}" >/dev/null 2>&1 \
    || { GATE_REASON="the simulator refused to install ${tag}'s build"; return 3; }
  xcrun simctl privacy "${UDID}" grant location "${BUNDLE_ID}" >/dev/null 2>&1 \
    || { GATE_REASON="the location grant for the upgrade source failed"; return 3; }
  salt="$(openssl rand -hex 16)" || salt=""
  [[ "${salt}" =~ ^[0-9a-f]{32}$ ]] || { GATE_REASON="no salt could be drawn"; return 3; }
  run_test "${leg}-source" testOnboardUpgradeSource "$@" "TEST_RUNNER_GATE_NAME_SALT=${salt}" || rc=$?
  case "${rc}" in
    0) ;;
    3) run_failed "the upgrade source's test never started"; return 3 ;;
    *) run_failed "${tag}'s build did not onboard offline: it cannot be the upgrade source"; return 4 ;;
  esac
  terminal="$(marker "${leg}-source" TERMINAL)"
  digest="$(marker "${leg}-source" NAME-DIGEST)"
  [[ "${terminal}" =~ ^(SETUP_HELD|MAP)$ && "${digest}" =~ ^[0-9a-f]{64}$ ]] \
    || { GATE_REASON="the upgrade source's test passed without reporting its terminal and digest"; return 1; }
  note "leg ${leg}-source: PASS (${tag}, terminal ${terminal})"

  xcrun simctl install "${UDID}" "${CANDIDATE}" >/dev/null 2>&1 \
    || { GATE_REASON="the simulator refused to install the candidate over ${tag}"; return 1; }
  want="$(shasum -a 256 "${CANDIDATE}/$(bundle_executable "${CANDIDATE}")" | cut -d' ' -f1)"
  got="$(installed_executable_sha "${UDID}")" || got=""
  [[ -n "${got}" && "${got}" == "${want}" ]] \
    || { GATE_REASON="after the upgrade the simulator does not run the candidate's executable"; return 1; }
  rc=0
  run_test "${leg}" testUpgradedCandidateRelaunch ${CAND_ENV[@]+"${CAND_ENV[@]}"} \
    "TEST_RUNNER_GATE_NAME_SALT=${salt}" "TEST_RUNNER_GATE_EXPECT_TERMINAL=${terminal}" \
    "TEST_RUNNER_GATE_EXPECT_NAME_DIGEST=${digest}" || rc=$?
  case "${rc}" in
    0) note "leg ${leg}: PASS (over ${tag}: terminal ${terminal} and the name kept)" ;;
    3) run_failed "the upgraded candidate's test never started" ;;
    *) run_failed "the candidate failed after the upgrade from ${tag}" ;;
  esac
  return "${rc}"
}

# ---------------------------------------------------------------------------
# Exit: release egress, record the verdict, gate the summary, then echo it.
# ---------------------------------------------------------------------------

finish() {
  local gate_rc=0 retry=0
  FINAL_RC="$1"
  # The onboarded app goes before the network returns. Best effort, because the
  # verdict is already decided.
  if [[ -f "${STATE_DIR}/pf.token" ]]; then
    run_bounded "${DIAG_SECS}" "${DIAG_GRACE_SECS}" /dev/null xcrun simctl uninstall "${UDID}" "${BUNDLE_ID}" || true
  fi
  release_egress
  if [[ -n "${WORK}" ]]; then rm -rf "${WORK}"; fi
  note "verdict: rc ${FINAL_RC}${GATE_REASON:+ — ${GATE_REASON}}"
  mkdir -p "$(dirname "${REPORT}")"
  logscan_gate host "${NEEDLE_DIR}" -- --sink diag=/tmp/launch-gate-ios/launch-gate-summary.log --report "${REPORT}" || gate_rc=$?
  if (( gate_rc == 1 )); then
    FINAL_RC=1
    GATE_REASON="the log-privacy gate found a leak in the summary and deleted it unread"
  elif (( gate_rc != 0 )); then
    rm -f "${SUMMARY_LOG}"
    if (( FINAL_RC == 0 || FINAL_RC == 5 )); then FINAL_RC=3; fi
    GATE_REASON="the log-privacy gate could not vouch for the summary (rc ${gate_rc}); it was deleted unread"
  elif (( FINAL_RC == 3 && ! TEST_STARTED )); then
    retry=1
  fi
  printf 'rc=%s retry=%s\n' "${FINAL_RC}" "${retry}" >"${STATE_DIR}/verdict"
  if (( gate_rc == 0 )); then cat "${SUMMARY_LOG}"; fi
  case "${FINAL_RC}" in
    0) ;;
    5) echo "::notice::iOS launch gate: the fresh legs passed; no iOS predecessor build to upgrade from (expected until a release carries ${ASSET_ZIP})" ;;
    *) echo "::error::iOS launch gate failed (rc ${FINAL_RC}): ${GATE_REASON:-see the summary above}" >&2 ;;
  esac
}

on_exit() {
  finish "$?"
  exit "${FINAL_RC}"
}

main() {
  if [[ $# -ne 3 ]]; then
    echo "usage: $0 <simulator-udid> <candidate Runner.app> <.xctestrun> | --release-egress | --self-test" >&2
    return 2
  fi
  UDID="$1" CANDIDATE="${2%/}" XCTESTRUN="$3"
  [[ -f "${XCTESTRUN}" ]] || { echo "ERROR: no .xctestrun at the given path" >&2; return 2; }

  mkdir -p "${STATE_DIR}"
  chmod 0700 "${STATE_DIR}"
  # The retry gate: a second attempt runs only after an infrastructure failure
  # in which no test case started, so no assertion is ever re-rolled.
  if [[ -f "${STATE_DIR}/verdict" ]]; then
    local prev
    prev="$(cat "${STATE_DIR}/verdict")"
    if [[ "${prev}" != *"retry=1"* ]]; then
      echo "iOS launch gate: refusing another attempt; the previous one ended '${prev}', not an infrastructure failure before any test case started" >&2
      prev="${prev#rc=}"
      return "${prev%% *}"
    fi
    echo "iOS launch gate: attempt after an infrastructure failure in which no test case started"
    rm -f "${STATE_DIR}/verdict"
  fi

  mkdir -p "${OUT_DIR}"
  : >"${SUMMARY_LOG}"
  WORK="$(mktemp -d)"
  chmod 0700 "${WORK}"
  trap on_exit EXIT
  trap 'exit 3' TERM INT

  simulator_app_ok "${CANDIDATE}" \
    || { GATE_REASON="the candidate is not a simulator build of ${BUNDLE_ID}"; return 2; }
  local booted
  booted="$(xcrun simctl list devices --json 2>/dev/null | python3 -I -c '
import json, sys
for devs in json.load(sys.stdin)["devices"].values():
    for d in devs:
        if d.get("udid") == sys.argv[1]:
            print(d.get("state", ""))
' "${UDID}")" || booted=""
  [[ "${booted}" == Booted ]] || { GATE_REASON="the simulator is not booted"; return 3; }
  load_env "${REPO_ROOT}/haven/lib/l10n/app_en.arb" \
    || { GATE_REASON="the candidate's ARB lacks a label the journey needs: update the gate with the product"; return 1; }
  CAND_ENV=("${LOADED_ENV[@]}")

  local prev_rc=0 base_rc=0
  resolve_previous || prev_rc=$?
  if (( prev_rc == 2 || prev_rc == 3 )); then return "${prev_rc}"; fi
  resolve_baseline "${prev_rc}" || base_rc=$?
  if (( base_rc == 2 || base_rc == 3 )); then return "${base_rc}"; fi

  block_egress || return $?

  local rc=0
  leg_fresh || rc=$?
  (( rc == 0 )) || return "${rc}"
  if (( prev_rc == 0 )); then
    reopen_egress_between_legs || return 3
    leg_upgrade upgrade "${PREV_TAG}" "${PREV_APP}" ${PREV_ENV[@]+"${PREV_ENV[@]}"} || rc=$?
    (( rc == 0 )) || return "${rc}"
  fi
  if (( base_rc == 0 )); then
    reopen_egress_between_legs || return 3
    leg_upgrade baseline "${BASELINE_TAG}" "${BASE_APP}" ${BASE_ENV[@]+"${BASE_ENV[@]}"} || rc=$?
    (( rc == 0 )) || return "${rc}"
  fi
  # A pass, or rc 4/5, is offline only if the last block held to its end too.
  egress_still_blocked || return 3
  # An unusable baseline build, like an unusable predecessor, is named after
  # the legs that could run.
  (( base_rc != 4 )) || return 4
  return "${prev_rc}"
}

# ---------------------------------------------------------------------------
# --self-test: every external tool is a stub over a fake simulator; the
# xcodebuild stub plays the transcript each fixture asks for.
# ---------------------------------------------------------------------------
run_self_test() {
  local tmp ran=0 fail=0
  local -r SELF_TEST_FIXTURES=138
  tmp="$(mktemp -d)"
  # shellcheck disable=SC2064
  trap "rm -rf '${tmp}' '${OUT_DIR}'" RETURN
  mkdir -p "${tmp}/bin" "${tmp}/sim" "${tmp}/diag" "${tmp}/assets"

  # --- stubs -------------------------------------------------------------
  cat >"${tmp}/bin/sudo" <<'EOF'
#!/usr/bin/env bash
exec "$@"
EOF
  cat >"${tmp}/bin/xcrun" <<'EOF'
#!/usr/bin/env bash
sim="${FAKE_SIM}"
[[ "$1" == simctl ]] || exit 9
shift
case "$1" in
  list) printf '{"devices":{"rt":[{"udid":"UDID-1","state":"%s"}]}}\n' "${FAKE_SIM_STATE:-Booted}" ;;
  listapps)
    # The gate's own UI-test runner stays installed, its id Haven's plus a
    # suffix. FAKE_LISTAPPS=fail lists the same and exits 1; =empty lists
    # nothing and exits 0; =late still names Haven once after an uninstall;
    # =hang never answers.
    [[ "${FAKE_LISTAPPS:-}" != empty ]] || exit 0
    [[ "${FAKE_LISTAPPS:-}" != hang ]] || read -r _ <"${sim}/never"
    echo "listapps with the UI-test runner" >>"${sim}/events"
    printf '    "com.apple.Preferences" =     {\n    "com.oblivioustech.haven.launchgate.uitests.xctrunner" =     {\n'
    if [[ -d "${sim}/app" ]] || { [[ "${FAKE_LISTAPPS:-}" == late && ! -e "${sim}/listed" ]] && : >"${sim}/listed"; }; then
      printf '    "com.oblivioustech.haven" =     {\n'
    fi
    [[ "${FAKE_LISTAPPS:-}" != fail ]] ;;
  uninstall)
    if [[ -n "${FAKE_UNINSTALL_HANG:-}" && -d "${sim}/app" ]]; then
      echo "uninstall held" >>"${sim}/events"
      read -r -t 20 _ <>"${sim}/never"
      echo "uninstall outlived its bound" >>"${sim}/events"
    fi
    [[ -n "${FAKE_UNINSTALL_KEEPS:-}" ]] || rm -rf "${sim}/app"
    echo uninstall >>"${sim}/events" ;;
  install)
    [[ -e "${sim}/blocked" ]] || echo "OPEN at an install" >>"${sim}/events"
    [[ "${FAKE_INSTALL_FAIL:-}" != "$(cat "$3/which")" ]] || exit 1
    rm -rf "${sim}/app"; cp -R "$3" "${sim}/app"
    echo "install $(cat "$3/which")" >>"${sim}/events"
    [[ -z "${FAKE_INSTALL_SKEW:-}" ]] || echo skew >>"${sim}/app/Runner" ;;
  get_app_container) [[ -d "${sim}/app" && -z "${FAKE_NO_CONTAINER:-}" ]] || exit 1; echo "${sim}/app" ;;
  privacy) echo "privacy $3 $4" >>"${sim}/events" ;;
  launch)
    # FAKE_SETTINGS=fail refuses the launch; =hang never answers.
    [[ "$*" == "launch UDID-1 com.apple.Preferences" ]] || exit 9
    echo "settings launch" >>"${sim}/events"
    [[ "${FAKE_SETTINGS:-}" != hang ]] || read -r _ <"${sim}/never"
    [[ "${FAKE_SETTINGS:-}" != fail ]] ;;
  keychain) [[ "$3" == reset && -z "${FAKE_KEYCHAIN_FAIL:-}" ]] || exit 1; echo "keychain reset" >>"${sim}/events" ;;
  spawn)
    [[ "$2" == UDID-1 && "$3" == log && "$4" == show ]] || exit 9
    echo "log show ${*:5}" >>"${sim}/events"
    [[ -z "${FAKE_DIAG_HANG:-}" ]] || read -r _ <"${sim}/never"
    [[ -z "${FAKE_SIM_LOG:-}" ]] || cat "${FAKE_SIM_LOG}"
    exit "${FAKE_DIAG_EXIT:-0}" ;;
  *) exit 9 ;;
esac
EOF
  # FAKE_APP_PID: the pid a running simulator app answers with, while the app
  # is installed; FAKE_APP_SURVIVES=always|once: after an uninstall too, or for
  # one read. FAKE_PGREP_RC: a pgrep that fails. FAKE_DIAG_EXIT: the status
  # `sample` and `log show` exit with, after writing what they read.
  cat >"${tmp}/bin/pgrep" <<'EOF'
#!/usr/bin/env bash
echo "pgrep $*" >>"${FAKE_SIM}/events"
[[ -z "${FAKE_PGREP_RC:-}" ]] || exit "${FAKE_PGREP_RC}"
[[ "$1" == -f && $# == 2 ]] || exit 2
# The command lines a pattern is matched against, as simulator processes carry
# them: the gate's UI-test runner, always there, and the app XCTest launched.
apps="/Users/runner/Library/Developer/CoreSimulator/Devices/UDID-1/data/Containers/Bundle/Application"
! grep -qE -- "$2" <<<"${apps}/B1/LaunchGateUITests-Runner.app/LaunchGateUITests-Runner" || { echo 77; exit 0; }
[[ -n "${FAKE_APP_PID:-}" ]] || exit 1
grep -qE -- "$2" <<<"${apps}/A1/Runner.app/Runner -AppleLanguages (en) -AppleLocale en_US" || exit 1
if [[ ! -d "${FAKE_SIM}/app" ]]; then
  case "${FAKE_APP_SURVIVES:-}" in
    always) ;;
    once) [[ ! -e "${FAKE_SIM}/lingered" ]] || exit 1; : >"${FAKE_SIM}/lingered" ;;
    *) exit 1 ;;
  esac
fi
echo "${FAKE_APP_PID}"
EOF
  # The app's state, age and CPU time as macOS's ps prints them, or FAKE_PS.
  cat >"${tmp}/bin/ps" <<'EOF'
#!/usr/bin/env bash
[[ "$*" == "-o stat= -o etime= -o time= -p ${FAKE_APP_PID}" ]] || exit 9
printf '%s\n' "${FAKE_PS-Ss   02:41   0:01.27}"
EOF
  cat >"${tmp}/bin/sample" <<'EOF'
#!/usr/bin/env bash
echo "sample $1" >>"${FAKE_SIM}/events"
[[ -z "${FAKE_DIAG_HANG:-}" ]] || read -r _ <"${FAKE_SIM}/never"
out=""
while (( $# )); do [[ "$1" == -file ]] && out="$2"; shift; done
cp "${FAKE_SAMPLE}" "${out}"
exit "${FAKE_DIAG_EXIT:-0}"
EOF
  cat >"${tmp}/bin/xcodebuild" <<'EOF'
#!/usr/bin/env bash
method=""
for a in "$@"; do [[ "${a}" == -only-testing:* ]] && method="${a##*/}"; done
env | grep '^TEST_RUNNER_GATE_' | sort >"${FAKE_SIM}/env.${method}"
which="$(cat "${FAKE_SIM}/app/which" 2>/dev/null)"
echo "xcodebuild ${method} on ${which}" >>"${FAKE_SIM}/events"
[[ -e "${FAKE_SIM}/blocked" ]] || echo "OPEN at an xcodebuild run" >>"${FAKE_SIM}/events"
mode="${FAKE_XCB_MODE:-pass}"
[[ "${FAKE_XCB_ONLY:-${method}}" == "${method}" ]] || mode=pass
[[ "${method}" == testUpgradedCandidateRelaunch && -n "${FAKE_XCB_UPGRADE_MODE:-}" ]] && mode="${FAKE_XCB_UPGRADE_MODE}"
# FAKE_XCB_FAIL_ON: fail, or FAKE_XCB_FAIL_AS, while that source is installed;
# FAKE_XCB_FAIL_OVER: fail the candidate's relaunch over that source.
over="$(sed -n 's/^install \(previous-.*\)$/\1/p' "${FAKE_SIM}/events" | tail -n 1)"
[[ -n "${FAKE_XCB_FAIL_ON:-}" && "${which}" == "${FAKE_XCB_FAIL_ON}" ]] && mode="${FAKE_XCB_FAIL_AS:-fail}"
[[ -n "${FAKE_XCB_FAIL_OVER:-}" && "${method}" == testUpgradedCandidateRelaunch && "${over}" == "${FAKE_XCB_FAIL_OVER}" ]] && mode=fail
case "${mode}" in
  nostart)
    printf 'Testing failed:\n\tTest runner never began executing tests after launching.  Check device logs for (%s-EF0123456789)\n** TEST EXECUTE FAILED **\n' 'ABCDEF01-2345-6789-ABCD'
    exit 65 ;;
  hang) printf "Test Case '-[LaunchGateUITests.LaunchGateUITests %s]' started.\n" "${method}"; read -r _ <"${FAKE_SIM}/never" ;;
esac
printf "Test Suite 'All tests' started at 2026-11-14 10:00:00.000.\n"
printf "Test Case '-[LaunchGateUITests.LaunchGateUITests %s]' started.\n" "${method}"
printf '    t =     1.00s Tap "Get Started" Button\n'
case "${method}" in
  testFreshInstallThenColdRelaunch) echo "LAUNCH-GATE-TERMINAL SETUP_HELD" ;;
  testOnboardUpgradeSource)
    echo "LAUNCH-GATE-TERMINAL SETUP_HELD"
    echo "LAUNCH-GATE-NAME-DIGEST ${FAKE_DIGEST:-$(printf 'ab%.0s' {1..32})}" ;;
esac
if [[ "${mode}" == fail || "${mode}" == crash || "${mode}" == screen || "${mode}" == gone || "${mode}" == timedout ]]; then
  if [[ "${mode}" == crash || -n "${FAKE_CRASH:-}" ]]; then
    exc='{"type":"EXC_CRASH","signal":"SIGABRT","codes":"0x0000000000000000, 0x0000000000000000"}'
    [[ -z "${FAKE_EXC:-}" ]] || exc="${FAKE_EXC}"
    { printf '{"bug_type":"309","app_name":"Runner","timestamp":"2026-11-14 10:00:01.00 +0000"}\n'
      printf '{"procPath":"/Users/runner/Library/Developer/CoreSimulator/Devices/%s-EF0123456789/data/Containers/Bundle/Application/X/Runner.app/Runner","pid":4242,"exception":%s,"termination":{"namespace":"SIGNAL","code":6,"byProc":"Runner","byPid":4242,"indicator":"Abort trap: 6"},"faultingThread":1,"threads":[{"queue":"com.apple.main-thread","frames":[{"imageIndex":0,"symbol":"mach_msg2_trap"},{"imageIndex":2,"symbol":"UIApplicationMain"},{"imageIndex":3,"symbol":"$s6Runner11AppDelegateC11application_29didFinishLaunchingWithOptionsSbSo13UIApplicationC_tF"}]},{"frames":[{"imageIndex":0,"symbol":"__pthread_kill"},{"imageIndex":1,"symbol":"rust_panic"}]}],"usedImages":[{"name":"libsystem_kernel.dylib","path":"/usr/lib/system/libsystem_kernel.dylib"},{"path":"/Users/runner/x/rust_lib_haven.framework/rust_lib_haven"},{"name":"UIKitCore"},{"name":"Runner"}]}\n' 'ABCDEF01-2345-6789-ABCD' "${exc}"
    } >"${FAKE_DIAG}/Runner-2026-11-14-100001.ips"
    printf '{"bug_type":"409"}\n{}\n' >"${FAKE_DIAG}/Runner-2026-11-14-100002.ips"
  fi
  [[ -z "${FAKE_RESTORE:-}" ]] || printf 'LAUNCH-GATE-RESTORE %s\n' "${FAKE_RESTORE}"
  if [[ "${mode}" == gone ]]; then
    printf "/Users/runner/work/Haven-App/tooling/e2e/ios-launch-gate/LaunchGateUITests/LaunchGateUITests.swift:107: error: -[LaunchGateUITests.LaunchGateUITests %s] : Application 'com.oblivioustech.haven' does not have a process ID\n" "${method}"
  elif [[ "${mode}" == timedout ]]; then
    printf "/Users/runner/work/Haven-App/tooling/e2e/ios-launch-gate/LaunchGateUITests/LaunchGateUITests.swift:107: error: -[LaunchGateUITests.LaunchGateUITests %s] : Failed to launch com.oblivioustech.haven: Timed out attempting to launch app.\n" "${method}"
  elif [[ "${mode}" == screen ]]; then
    printf "/Users/runner/work/Haven-App/tooling/e2e/ios-launch-gate/LaunchGateUITests/LaunchGateUITests.swift:274: error: -[LaunchGateUITests.LaunchGateUITests %s] : failed: caught error: \"onboardingCreateIdentityCta was not shown within 90 s at the upgraded candidate's first launch; on screen: keys [commonSettings, locationDisclosureNotNow, onboardingCreateIdentityCta, onboardingCreateIdentityError, onboardingDisplayNameError, onboardingFinishSetupError, onboardingWelcomeCta], labelled elements; app runningBackgroundSuspended\"\n" "${method}"
  else
    printf "/Users/runner/work/Haven-App/tooling/e2e/ios-launch-gate/LaunchGateUITests/LaunchGateUITests.swift:120: error: -[LaunchGateUITests.LaunchGateUITests %s] : failed: caught error: \"the app showed onboardingCreateIdentityError at the onboarding journey\"\n" "${method}"
  fi
  printf "Test Case '-[LaunchGateUITests.LaunchGateUITests %s]' failed (3.000 seconds).\n" "${method}"
  printf '** TEST EXECUTE FAILED **\n'
  exit 65
fi
printf "Test Case '-[LaunchGateUITests.LaunchGateUITests %s]' passed (3.000 seconds).\n" "${method}"
printf '\t Executed 1 test, with 0 failures (0 unexpected) in 3.000 (3.001) seconds\n'
printf '** TEST EXECUTE SUCCEEDED **\n'
EOF
  cat >"${tmp}/bin/pfctl" <<'EOF'
#!/usr/bin/env bash
st="${FAKE_SIM}"
# Each enable takes a token of its own, the first ending in 551. Lifting the
# rules, between legs or at the end, says so when an app is still installed.
lift() {
  rm -f "${st}/blocked"
  [[ ! -d "${st}/app" ]] || echo "OPEN with an app installed" >>"${st}/events"
}
case "$*" in
  -E)
    echo "pf enabled" >&2; echo enabled >>"${st}/events"
    [[ -n "${FAKE_PF_NO_TOKEN:-}" ]] || echo "Token : 18446744073709$(( 550 + $(grep -c '^enabled$' "${st}/events") ))" >&2 ;;
  "-a com.apple/haven-launch-gate -f -")
    # FAKE_PF_NO_RELOAD: a second load that reports success and loads nothing.
    if [[ -n "${FAKE_PF_NO_RELOAD:-}" ]] && grep -qx opened "${st}/events"; then cat >/dev/null; exit 0; fi
    sed -E 's/port ([0-9]+)/port = \1/' >"${st}/pf.rules"; cat "${st}/pf.rules" >>"${st}/pf.loads"; touch "${st}/blocked" ;;
  "-a com.apple/haven-launch-gate -sr") cat "${st}/pf.rules" ;;
  "-s info") echo "Status: Enabled for 0 days" ;;
  -sr) [[ -n "${FAKE_PF_NO_ANCHOR:-}" ]] || echo 'anchor "com.apple/*" all' ;;
  "-a com.apple/haven-launch-gate -F rules")
    # FAKE_PF_FLUSH=fail refuses; =noop reports success and lifts nothing.
    [[ "${FAKE_PF_FLUSH:-}" != fail ]] || exit 1
    [[ "${FAKE_PF_FLUSH:-}" != noop ]] || exit 0
    : >"${st}/pf.rules"; echo opened >>"${st}/events"; lift ;;
  "-a com.apple/haven-launch-gate -F all") echo flushed >>"${st}/events"; lift ;;
  "-X "*) echo "released $2" >>"${st}/events" ;;
  *) exit 9 ;;
esac
EOF
  # FAKE_CURL_LEAK=always connects every probe; =late every probe after the
  # first; =reload every one after the third, so after the first opening's
  # reload. A blocked probe times out (28), as at a dropped SYN; one without its
  # own bound would wait on that SYN past the step, so it counts as connected.
  cat >"${tmp}/bin/curl" <<'EOF'
#!/usr/bin/env bash
echo probe >>"${FAKE_SIM}/probes"
case "${FAKE_CURL_LEAK:-}" in
  always) exit 0 ;;
  late) [[ "$(wc -l <"${FAKE_SIM}/probes")" -gt 1 ]] && exit 0 ;;
  reload) [[ "$(wc -l <"${FAKE_SIM}/probes")" -gt 3 ]] && exit 0 ;;
esac
[[ " $* " == *" --max-time 10 "* ]] || exit 0
[[ -e "${FAKE_SIM}/blocked" ]] && exit 28
exit 0
EOF
  cat >"${tmp}/bin/gh" <<'EOF'
#!/usr/bin/env bash
case "$1" in
  api) cat "${FAKE_RELEASES}" ;;
  release)
    tag="$3" dir=""
    while (( $# )); do [[ "$1" == --dir ]] && dir="$2"; shift; done
    cp "${FAKE_ASSETS}/${tag}/"* "${dir}/" ;;
esac
EOF
  cat >"${tmp}/bin/git" <<'EOF'
#!/usr/bin/env bash
shift 2
case "$1" in
  fetch) exit 0 ;;
  show) cat "${FAKE_PREV_ARB}" ;;
esac
EOF
  cat >"${tmp}/bin/ditto" <<'EOF'
#!/usr/bin/env bash
python3 -I -c 'import sys, zipfile; zipfile.ZipFile(sys.argv[1]).extractall(sys.argv[2])' "$3" "$4"
EOF
  chmod +x "${tmp}/bin/"*
  mkfifo "${tmp}/sim/never"

  # (0) run_bounded itself, on a clock its `sleep` moves a minute past the
  #     bound: in a shell of its own, so this script never sets SECONDS
  #     (check_e2e_lane_budget.sh then reads no wall-clock loop in it). The
  #     command is held on a FIFO, so the first poll finds it running; with
  #     RELEASE_ONCE that poll's sleep lets it exit and waits until it is gone.
  mkfifo "${tmp}/release"
  _bounded() { # [env assignments...] — RC from run_bounded 2 1 on a command that returns 7
    RC=0
    env RELEASE="${tmp}/release" "$@" bash -c "set -euo pipefail; $(declare -f run_bounded)"'
      held() { read -r _ <"${RELEASE}"; return "$1"; }
      sleep() {
        if [[ -n "${RELEASE_ONCE:-}" ]]; then
          RELEASE_ONCE=""
          printf "\n" >"${RELEASE}"
          while kill -0 "$!" 2>/dev/null; do :; done
        fi
        SECONDS=$(( SECONDS + 60 ))
      }
      run_bounded 2 1 /dev/null held 7' || RC=$?
  }
  _bounded RELEASE_ONCE=1
  ran=$((ran + 1))
  if (( RC == 7 )); then
    printf '  PASS a command that exited in the poll that crossed its bound keeps its own status\n'
  else
    printf 'SELF-TEST FAIL: a command that exited in the poll that crossed its bound keeps its own status (got rc %s)\n' "${RC}" >&2; fail=1
  fi
  _bounded
  ran=$((ran + 1))
  if (( RC == 124 )); then
    printf '  PASS a command still running past its bound is stopped as 124\n'
  else
    printf 'SELF-TEST FAIL: a command still running past its bound is stopped as 124 (got rc %s)\n' "${RC}" >&2; fail=1
  fi

  # --- fixtures ----------------------------------------------------------
  # A `sample` report of a launch held on the main thread, in its own layout:
  # a header naming the process, its path and pid, then a call graph per
  # thread whose frames carry offsets and addresses, Swift's demangled with
  # their argument labels and Rust's demangled with their hash.
  local dev='ABCDEF01-2345-6789-ABCD''-EF0123456789' inst='0F1E2D3C-4B5A-6978-8796''-A5B4C3D2E1F0'
  sed "s/@DEVICE@/${dev}/g" >"${tmp}/sample.txt" <<'EOF'
Analysis of sampling Runner (pid 4242) every 1 millisecond
Process:         Runner [4242]
Path:            /Users/runner/Library/Developer/CoreSimulator/Devices/@DEVICE@/data/Containers/Bundle/Application/X/Runner.app/Runner

Call graph:
    812 Thread_77001   DispatchQueue_1: com.apple.main-thread  (serial)
    + 812 start  (in dyld) + 6076  [0x18c7c2b4c]
    +   812 main  (in Runner) + 120  [0x100c3e1a4]  AppDelegate.swift:24
    +     812 UIApplicationMain  (in UIKitCore) + 148  [0x18e1a0f30]
    +       810 Runner.SecureStore.read(name:value:)  (in Runner) + 88  [0x100c3f0a8]  SecureStore.swift:12
    +       ! 810 haven_core::storage_reset::reset_pre_v2_storage::h0123456789abcdef  (in rust_lib_haven) + 52  [0x10a000b00]
    +       !   810 SecItemCopyMatching  (in Security) + 300  [0x18f000a10]
    +       !     810 mach_msg2_trap  (in libsystem_kernel.dylib) + 8  [0x18cb1e3b4]
    +       2 CFRunLoopRun  (in CoreFoundation) + 64  [0x18d00c100]
    812 Thread_77002
    + 812 start_wqthread  (in libsystem_pthread.dylib) + 8  [0x18cb5a0fc]

Total number in stack (recursive counted multiple, when >=5):
EOF
  # What the simulator's daemons log as an app is ended (`log show --style
  # ndjson`): each record names the app's identity, a pid and its container.
  sed -e "s/@DEVICE@/${dev}/g" -e "s/@INSTANCE@/${inst}/g" >"${tmp}/sim-log.ndjson" <<'EOF'
{"processImagePath":"/Library/Developer/CoreSimulator/Volumes/iOS/usr/libexec/runningboardd","eventMessage":"[app<application.com.oblivioustech.haven.@DEVICE@(501)>:4242] Terminating with context: <RBSTerminateContext| domain:10 code:0x8BADF00D explanation:scene-create watchdog transgression: app<com.oblivioustech.haven(@INSTANCE@)>:4242 exhausted real (wall clock) time allowance of 19.97 seconds | WatchdogEvent: scene-create | reportType:CrashLog maxTerminationResistance:Interactive>"}
{"processImagePath":"/Library/Developer/CoreSimulator/Volumes/iOS/usr/libexec/runningboardd","eventMessage":"[app<application.com.oblivioustech.haven.@DEVICE@(501)>:4242] Process exited: <RBSProcessExitContext| specific, status:<RBSProcessExitStatus| domain:signal(2) code:SIGKILL(9)>>."}
{"processImagePath":"/Library/Developer/CoreSimulator/Volumes/iOS/sbin/launchd_sim","eventMessage":"[UIKitApplication:com.oblivioustech.haven[4f1d][rb-legacy] [4242]] exited due to SIGKILL | sent by runningboardd[77], ran for 146151ms"}
{"processImagePath":"/Library/Developer/CoreSimulator/Volumes/iOS/sbin/launchd_sim","eventMessage":"[UIKitApplication:com.oblivioustech.haven[4f1d][rb-legacy] [4242]] termination reason: OS_REASON_RUNNINGBOARD | <RBSTerminateContext| code:0x8BADF00D>"}
{"count":4,"finished":1}
EOF
  _app() { # <dir> <which>
    mkdir -p "$1"
    printf '%s' "$2" >"$1/which"
    printf '%s-executable' "$2" >"$1/Runner"
    python3 -I -c '
import plistlib, sys
with open(sys.argv[1] + "/Info.plist", "wb") as f:
    plistlib.dump({"CFBundleIdentifier": "com.oblivioustech.haven", "CFBundleExecutable": "Runner", "DTPlatformName": "iphonesimulator"}, f)
' "$1"
  }
  _app "${tmp}/candidate/Runner.app" candidate
  : >"${tmp}/LaunchGate.xctestrun"
  _asset() { # <tag> [corrupt]
    local d="${tmp}/assets/$1"
    mkdir -p "${d}"
    _app "${tmp}/build-$1/Runner.app" "previous-$1"
    (cd "${tmp}/build-$1" && python3 -I -c '
import os, sys, zipfile
with zipfile.ZipFile(sys.argv[1], "w") as z:
    for root, _, files in os.walk("Runner.app"):
        for name in files:
            z.write(os.path.join(root, name))
' "${d}/${ASSET_ZIP}")
    (cd "${d}" && shasum -a 256 "${ASSET_ZIP}" >"${ASSET_ZIP}.sha256")
    [[ -z "${2:-}" ]] || printf 'x' >>"${d}/${ASSET_ZIP}"
  }
  _asset v0.1.17
  _asset v0.1.19
  _asset v0.1.20
  _asset v0.1.21
  _asset v0.1.18 corrupt
  # The baseline's asset as a corrupt download, and with a checksum file that
  # names another file; the predecessor's with such a checksum file.
  cp -R "${tmp}/assets" "${tmp}/assets-badbase"
  printf 'x' >>"${tmp}/assets-badbase/v0.1.19/${ASSET_ZIP}"
  cp -R "${tmp}/assets" "${tmp}/assets-badsum"
  sed -i.bak "s/${ASSET_ZIP}\$/other.zip/" "${tmp}/assets-badsum/v0.1.19/${ASSET_ZIP}.sha256"
  rm -f "${tmp}/assets-badsum/v0.1.19/${ASSET_ZIP}.sha256.bak"
  cp -R "${tmp}/assets" "${tmp}/assets-badprev"
  sed -i.bak "s/${ASSET_ZIP}\$/other.zip/" "${tmp}/assets-badprev/v0.1.20/${ASSET_ZIP}.sha256"
  rm -f "${tmp}/assets-badprev/v0.1.20/${ASSET_ZIP}.sha256.bak"
  _releases() { # <json body>
    printf '%s' "$1" >"${tmp}/releases.json"
  }
  local z='[{"name":"app-ios-simulator.zip"},{"name":"app-ios-simulator.zip.sha256"}]'
  local standard='[
    {"tag_name":"v0.1.22","draft":false,"prerelease":true,"published_at":"2026-11-10T00:00:00Z","assets":'"${z}"'},
    {"tag_name":"v0.1.20","draft":false,"prerelease":false,"published_at":"2026-11-01T00:00:00Z","assets":'"${z}"'},
    {"tag_name":"v0.1.21","draft":false,"prerelease":false,"published_at":"2026-11-05T00:00:00Z","assets":'"${z}"'},
    {"tag_name":"v0.1.19","draft":false,"prerelease":false,"published_at":"2026-10-28T00:00:00Z","assets":'"${z}"'},
    {"tag_name":"v0.1.13","draft":false,"prerelease":false,"published_at":"2026-10-01T00:00:00Z","assets":[]}]'
  # v0.1.21 (ios) is out; v0.1.20 (android only) stays in.
  _yank() { printf '# <tag> <platform> <reason>\n%s\n' "$@" >"${tmp}/yanked.txt"; }
  _yank 'v0.1.21 ios crashed at every process start' 'v0.1.20 android crashed at every Android start'
  python3 -I -c '
import json, sys
arb = json.load(open(sys.argv[1], encoding="utf-8"))
arb.pop("onboardingFinishSetupError", None)
arb["onboardingWelcomeCta"] = "Begin (previous)"
json.dump(arb, open(sys.argv[2], "w", encoding="utf-8"))
' "${REPO_ROOT}/haven/lib/l10n/app_en.arb" "${tmp}/previous.arb"

  # --- the harness ---------------------------------------------------------
  # The gate runs for real with the scanner faked: the seal through the tree's
  # one fake haven-logscan, the scan through a fake scan-logs.sh that records
  # its argv, prints a marker (so a fixture sees what was echoed before it) and
  # contains a staged leak by deleting its sinks.
  cat >"${tmp}/bin/fake-scan-logs" <<'EOF2'
#!/usr/bin/env bash
printf '%s\n' "$@" >"${FAKE_SIM}/../gate.argv"
echo "FAKE-GATE-RAN"
if [[ "${FAKE_GATE_RC:-0}" == 1 ]]; then
  while (( $# )); do [[ "$1" == --sink ]] && rm -f "${2#*=}"; shift; done
fi
exit "${FAKE_GATE_RC:-0}"
EOF2
  chmod +x "${tmp}/bin/fake-scan-logs"
  _run() { # [env assignments...] — a first attempt; sets OUT and RC
    rm -rf "${tmp}/state"
    _attempt "$@"
  }
  _attempt() { # [env assignments...] — an attempt that keeps the state directory
    rm -rf "${tmp}/sim/app" "${tmp}/sim/blocked" "${tmp}/sim/probes" "${tmp}/sim/lingered" "${tmp}/sim/listed" "${tmp}/sim/pf."* "${tmp}/sim/env."* "${tmp}/diag/"* "${tmp}/gate.argv" "${tmp}/seal.argv"
    : >"${tmp}/sim/events"
    RC=0
    OUT="$(env PATH="${tmp}/bin:${PATH}" FAKE_SIM="${tmp}/sim" FAKE_DIAG="${tmp}/diag" \
      FAKE_SAMPLE="${tmp}/sample.txt" \
      FAKE_RELEASES="${tmp}/releases.json" FAKE_ASSETS="${tmp}/assets" FAKE_PREV_ARB="${tmp}/previous.arb" \
      HAVEN_LAUNCH_GATE_STATE_DIR="${tmp}/state" HAVEN_LAUNCH_GATE_DIAG_DIR="${tmp}/diag" \
      HAVEN_LAUNCH_GATE_YANKED="${tmp}/yanked.txt" \
      HAVEN_LAUNCH_GATE_TEST_SECS=3 HAVEN_LAUNCH_GATE_KILL_GRACE_SECS=1 HAVEN_LAUNCH_GATE_IPS_SETTLE_SECS=1 \
      HAVEN_LAUNCH_GATE_DIAG_SECS=2 HAVEN_LAUNCH_GATE_EGRESS_OPEN_SECS=0 HAVEN_LAUNCH_GATE_APP_GONE_SECS=2 \
      HAVEN_LOGSCAN=true HAVEN_LOGSCAN_BIN="${LOGSCAN_FAKE_BIN}" SCAN_LOGS="${tmp}/bin/fake-scan-logs" \
      FAKE_SEAL_ARGV="${tmp}/seal.argv" GITHUB_RUN_ID=launch-gate-self-test GITHUB_RUN_ATTEMPT=1 \
      GITHUB_REPOSITORY=example/haven HAVEN_LAUNCH_GATE_CANDIDATE_TAG="${CAND_TAG:-}" \
      "$@" bash "${BASH_SOURCE[0]}" UDID-1 "${tmp}/candidate/Runner.app" "${tmp}/LaunchGate.xctestrun" 2>&1)" || RC=$?
  }
  _case() { # <label> <want rc> <ERE that OUT, events or the summary must hold>...
    local label="$1" want="$2" ok=1 re
    shift 2
    ran=$((ran + 1))
    [[ "${RC}" == "${want}" ]] || ok=0
    for re in "$@"; do
      { printf '%s\n' "${OUT}"; cat "${tmp}/sim/events"; } | grep -E -- "${re}" >/dev/null || { ok=0; echo "  missing: ${re}" >&2; }
    done
    if (( ok )); then printf '  PASS %s (rc=%s)\n' "${label}" "${RC}"
    else printf 'SELF-TEST FAIL: %s (want rc %s, got %s)\n%s\n' "${label}" "${want}" "${RC}" "${OUT}" >&2; fail=1; fi
  }
  _absent() { # <label> <fixed string> — the run's output, the echoed summary included, never holds it
    ran=$((ran + 1))
    if grep -F -- "$2" >/dev/null <<<"${OUT}"; then
      printf 'SELF-TEST FAIL: %s\n' "$1" >&2; fail=1
    else printf '  PASS %s\n' "$1"; fi
  }

  _events() { # <label> <awk program> — the run's events, exit 0 as they must be
    ran=$((ran + 1))
    if awk "$2" "${tmp}/sim/events"; then printf '  PASS %s\n' "$1"
    else printf 'SELF-TEST FAIL: %s\n' "$1" >&2; cat "${tmp}/sim/events" >&2; fail=1; fi
  }
  _no_settings() { # <label> — the simulator was never asked to launch Settings
    _events "$1, Settings never launched" '/^settings launch$/{ bad = 1 } END { exit bad }'
  }
  # What makes the run offline: no install, no xcodebuild run and no installed
  # app ever met an open network, over exactly <n> openings.
  _offline() { # <label> <openings>
    _events "$1" '/^OPEN /{ bad = 1 } /^opened$/{ n++ } /^flushed$/{ f++ } END { exit !(!bad && f == 1 && n == '"$2"') }'
  }
  _refused() { # <label> <reason ERE> <openings> — an opening ends rc 3, nothing installed after the fresh leg
    _case "$1" 3 '^leg fresh: PASS' "iOS launch gate failed \(rc 3\): .*$2" '^flushed$' 'released 18446744073709551'
    _events "$1, before any upgrade source" \
      '/^install /{ i++ } /^xcodebuild /{ x++ } /^opened$/{ n++ } END { exit !(i == 1 && x == 1 && n == '"$3"') }'
  }

  # (1) The whole gate, upgrading from the newest eligible release: the
  #     prerelease and the yanked tag are skipped, the candidate is installed
  #     over the source, and each build is driven in its own labels.
  _releases "${standard}"
  _run
  _case "fresh, relaunch, upgrade and baseline pass" 0 \
    '^leg fresh: PASS \(terminal SETUP_HELD' '^upgrade: source v0.1.20$' \
    '^leg upgrade: PASS \(over v0.1.20' 'install previous-v0.1.20' \
    'xcodebuild testOnboardUpgradeSource on previous-v0.1.20' \
    'xcodebuild testUpgradedCandidateRelaunch on candidate' 'privacy grant location' \
    '^upgrade: baseline v0.1.19$' '^leg baseline-source: PASS \(v0.1.19, terminal SETUP_HELD\)$' \
    '^leg baseline: PASS \(over v0.1.19: terminal SETUP_HELD and the name kept\)$' \
    'xcodebuild testOnboardUpgradeSource on previous-v0.1.19' \
    '^egress: blocked \(pf\)' 'released 18446744073709551'
  ran=$((ran + 1))
  if [[ "$(grep -E '^(install|xcodebuild) ' "${tmp}/sim/events" | tr '\n' '|')" == "install candidate|xcodebuild testFreshInstallThenColdRelaunch on candidate|install previous-v0.1.20|xcodebuild testOnboardUpgradeSource on previous-v0.1.20|install candidate|xcodebuild testUpgradedCandidateRelaunch on candidate|install previous-v0.1.19|xcodebuild testOnboardUpgradeSource on previous-v0.1.19|install candidate|xcodebuild testUpgradedCandidateRelaunch on candidate|" ]]; then
    printf '  PASS the baseline is its own upgrade, after the previous release'"'"'s\n'
  else
    printf 'SELF-TEST FAIL: the baseline is its own upgrade, after the previous release'"'"'s\n' >&2; fail=1
  fi
  # `leg` spans a leg's first install to its last run: the reset falls before
  # it, after the last leg's, and never inside it, where it would take the
  # source's identity with it.
  _events "each leg starts from a reset keychain" '
    /^keychain reset$/ { if (leg) bad = 1; reset = 1 }
    /^install / && !leg { leg = 1; legs++; if (!reset) bad = 1; reset = 0 }
    /^xcodebuild test(FreshInstall|UpgradedCandidate)/ { leg = 0 }
    END { exit !(legs == 3 && !bad) }'
  # A pgrep belongs to an opening when the rules are lifted right after it.
  _events "a passing leg neither samples the app nor reads the simulator log" '
    /^(sample|log show)/ || (prev ~ /^pgrep / && !/^opened$/) { bad = 1 }
    /^pgrep / { n++ }
    { prev = $0 }
    END { exit !(n == 2 && !bad) }'
  # (1b) The openings: two for three legs, each reported, with the block up and
  #      proven at every install and run, one token throughout.
  _offline "three legs open the block twice, never to a Haven build" 2
  _case "each opening is reported with the block it ended" 0 \
    '^egress: opened 0 s between legs, host reached, no Haven build installed, after [0-9]+ s blocked; blocked again$'
  _absent "an opening that opened says so" 'host not reached'
  _case "a UI-test runner left installed does not stop an opening" 0 '^listapps with the UI-test runner$' '^opened$'
  _events "the one pf token taken is the one released" \
    '/^enabled$/{ e++ } /^released /{ r++ } /^released 18446744073709551$/{ t++ } END { exit !(e == 1 && r == 1 && t == 1) }'
  ran=$((ran + 1))
  if grep -q 'GATE_WELCOME_CTA=Begin (previous)' "${tmp}/sim/env.testOnboardUpgradeSource" \
     && ! grep -q 'GATE_SETUP_HELD' "${tmp}/sim/env.testOnboardUpgradeSource" \
     && grep -q 'GATE_WELCOME_CTA=Get Started' "${tmp}/sim/env.testUpgradedCandidateRelaunch" \
     && grep -q 'GATE_EXPECT_TERMINAL=SETUP_HELD' "${tmp}/sim/env.testUpgradedCandidateRelaunch" \
     && grep -qE 'GATE_EXPECT_NAME_DIGEST=(ab){32}$' "${tmp}/sim/env.testUpgradedCandidateRelaunch"; then
    printf '  PASS each build is driven in its own ARB labels, the digest carried across\n'
  else
    printf 'SELF-TEST FAIL: the upgrade legs were not handed the right labels\n' >&2; fail=1
  fi

  # (1a) The anchor holds the three drop rules and nothing else: a refused
  #      connect is what lets the runner cancel its job (the header).
  ran=$((ran + 1))
  if [[ "$(cat "${tmp}/sim/pf.rules")" == "$(printf '%s\n' \
       'block drop out quick proto tcp from any to any port = 443 flags S/SA' \
       'block drop out quick proto tcp from any to any port = 80 flags S/SA' \
       'block drop out quick proto udp from any to any port = 443')" ]]; then
    printf '  PASS the anchor drops new TCP 443 and 80 and UDP 443, and does nothing else\n'
  else
    printf 'SELF-TEST FAIL: the anchor does not hold exactly the three drop rules\n' >&2; fail=1
  fi
  ran=$((ran + 1))
  if [[ "$(cat "${tmp}/sim/pf.loads")" == "$(for _ in 1 2 3; do cat "${tmp}/sim/pf.rules"; done)" ]]; then
    printf '  PASS each opening loads the same three rules back\n'
  else
    printf 'SELF-TEST FAIL: a reload does not hold exactly the three drop rules\n' >&2; fail=1
  fi

  # (2) THE PIN (check_logscan_wired_everywhere.sh RUNNER_PINS).
  ran=$((ran + 1))
  if [[ "$(printf '%s\n' "${OUT}" | grep -nE '^(FAKE-GATE-RAN|leg fresh: )' | head -n 1)" == *FAKE-GATE-RAN* ]] \
     && grep -qx -- 'diag=/tmp/launch-gate-ios/launch-gate-summary.log' "${tmp}/gate.argv" \
     && grep -qx -- 'none' "${tmp}/seal.argv"; then
    printf '  PASS %s\n' "the summary is echoed only after the log-privacy gate"
  else
    printf 'SELF-TEST FAIL: %s\n' "the summary is echoed only after the log-privacy gate" >&2; fail=1
  fi

  # (3) What the summary never carries: the salted digest, a transcript's
  #     activity lines, absolute paths, the simulator's UUID.
  _absent "the salted digest never reaches the summary" "$(printf 'ab%.0s' {1..32})"
  _absent "XCTest activity lines are not kept" 'Tap "Get Started"'
  _absent "the suite's absolute start time is not kept" '2026-11-14 10:00:00'

  # (4) A leak the gate contained: nothing is echoed.
  _run FAKE_GATE_RC=1
  _case "a contained leak fails the lane and echoes no summary" 1 'found a leak in the summary'
  _absent "a contained summary is not printed" 'leg fresh: PASS'
  _run FAKE_GATE_RC=3
  _case "a gate that cannot vouch fails the lane" 3 'could not vouch for the summary \(rc 3\)'
  _absent "an unvouched summary is not printed" 'leg fresh: PASS'
  ran=$((ran + 1))
  if [[ -e "${SUMMARY_LOG}" ]]; then
    printf 'SELF-TEST FAIL: an unvouched summary is deleted, not left for the upload\n' >&2; fail=1
  else printf '  PASS an unvouched summary is deleted, not left for the upload\n'; fi

  # (5) The candidate fails the journey: product, attributed, no retry.
  _run FAKE_XCB_MODE=fail FAKE_XCB_ONLY=testFreshInstallThenColdRelaunch
  _case "a failed fresh leg is a product failure" 1 \
    '\| LaunchGateUITests.swift:120: error: .*onboardingCreateIdentityError' \
    '::error::iOS launch gate failed \(rc 1\): the candidate failed the fresh install' 'rc=1 retry=0|verdict: rc 1'
  _absent "a failure line keeps no directory" '/Users/runner/work'
  _offline "a failed fresh leg opens nothing, and its app is gone before the release" 0

  # (6) A crash: the report's exception and frames, nothing that names the run.
  _run FAKE_XCB_MODE=crash FAKE_XCB_ONLY=testFreshInstallThenColdRelaunch
  _case "a crash is summarised from its report" 1 '^leg fresh: the app crashed$' \
    '^crash report 1: EXC_CRASH SIGABRT$' '^  exception code: 0x0000000000000000$' \
    '^  termination: namespace SIGNAL, code 0x6, by Runner$' \
    '^  crashed thread$' '#00 libsystem_kernel.dylib __pthread_kill' '#01 rust_lib_haven rust_panic' \
    '^  main thread$' '#01 UIKitCore UIApplicationMain' '^    #02 Runner \$s6Runner11AppDelegateC1…$'
  _absent "a crash summary carries no device UUID" 'ABCDEF01-2345-6789-ABCD-''EF0123456789'
  _absent "a crash summary carries no terminating pid" '4242'
  _absent "a frame long enough to pass for base64 is cut" 'didFinishLaunching'
  _run FAKE_XCB_MODE=crash FAKE_XCB_ONLY=testFreshInstallThenColdRelaunch \
    FAKE_EXC='{"type":"EXC_BAD_ACCESS","signal":"SIGSEGV","codes":"0x0000000000000001, 0x00000001045a8000","subtype":"KERN_INVALID_ADDRESS at 0x00000001045a8000"}'
  _case "an access fault keeps its first code" 1 '^crash report 1: EXC_BAD_ACCESS SIGSEGV$' '^  exception code: 0x0000000000000001$'
  _absent "an access fault's address never reaches the summary" '1045a8000'

  # (6b) A launch that stalled: the app left running is sampled, and the
  #      summary keeps its main thread's heaviest path as image + symbol.
  _run FAKE_XCB_UPGRADE_MODE=screen FAKE_APP_PID=4242
  _case "a stalled app's main thread is summarised from a sample" 1 \
    'pgrep -f /Devices/UDID-1/data/Containers/Bundle/Application/' '^sample 4242$' \
    '^leg upgrade: the app was running after the test; its main thread.s heaviest path, leaf last:$' \
    '^    #00 dyld start$' '^    #03 Runner Runner\.SecureStore\.read\(name value\)$' \
    '^    #04 rust_lib_haven haven_core::storage_reset::reset_pre_v2_storage$' \
    '^    #05 Security SecItemCopyMatching$' '^    #06 libsystem_kernel.dylib mach_msg2_trap$' \
    '^leg upgrade: no crash report for the app within 1 s$' '^leg upgrade: termination records .*:$' '^  none$' \
    'log show --start [0-9-]+ [0-9:]+ --info --style ndjson --predicate process != "Runner" AND eventMessage CONTAINS "com.oblivioustech.haven"'
  _absent "a sample keeps no address" '0x18'
  _absent "a sample keeps no source line" 'AppDelegate.swift:24'
  _absent "a sample keeps no other thread" 'start_wqthread'
  _absent "a sample keeps no sibling off the heaviest path" 'CFRunLoopRun'
  _absent "a Rust frame keeps no hash" 'h0123456789abcdef'
  _absent "a Swift label list reads as no name assigned a value" 'name:'
  _absent "a sample keeps no pid" '4242'

  # (6c) A launch the system ended: no report and no process, so the summary
  #      carries the simulator's termination records in fixed phrases.
  _run FAKE_XCB_UPGRADE_MODE=gone FAKE_SIM_LOG="${tmp}/sim-log.ndjson"
  _case "a vanished app's termination is read from the simulator's log" 1 \
    'LaunchGateUITests.swift:107: error: .*does not have a process ID' \
    '^leg upgrade: the app was not running after the test$' \
    '^  runningboardd: terminated with context domain 10 code 0x8BADF00D \(scene-create watchdog transgression\) watchdog event scene-create$' \
    '^  runningboardd: exhausted its wall-clock allowance of 19.97 s$' \
    '^  runningboardd: process exit specific; domain signal\(2\) code SIGKILL\(9\)$' \
    '^  launchd_sim: exited on SIGKILL, sent by runningboardd, after 146151 ms$' \
    '^  launchd_sim: reason OS_REASON_RUNNINGBOARD$' '^  launchd_sim: terminated with context code 0x8BADF00D$'
  _absent "a termination record keeps no pid" '4242'
  _absent "a termination record keeps no identity" 'application.com.oblivioustech'
  _absent "a termination record keeps no device UUID" 'ABCDEF01-2345'
  _absent "a termination record keeps no app-instance UUID" '0F1E2D3C-4B5A'

  # (6d) A wedged simulator holds the sample and the log read: each is cut at
  #      its bound and said still running, and the leg's verdict is what it was.
  _run FAKE_XCB_MODE=fail FAKE_XCB_ONLY=testOnboardUpgradeSource FAKE_APP_PID=4242 FAKE_DIAG_HANG=1
  _case "diagnostics a wedged simulator holds are bounded and leave the verdict alone" 4 \
    '^sample 4242$' '^log show ' \
    '^leg upgrade-source: the app was running after the test; sample was still running after 2 s$' \
    '^leg upgrade-source: the simulator.s log was still being read after 2 s$' \
    'did not onboard offline: it cannot be the upgrade source'
  _no_settings "a journey failure on a wedged simulator is still the source's"

  # (6e) A sample and a log read that exit non-zero say their status, over a
  #      sample written or none; one that exits 0 having written nothing says so.
  _run FAKE_XCB_MODE=fail FAKE_XCB_ONLY=testFreshInstallThenColdRelaunch FAKE_APP_PID=4242 FAKE_DIAG_EXIT=3
  _case "a sample and a log read that exit non-zero say their status" 1 \
    '^sample 4242$' '^log show ' \
    '^leg fresh: the app was running after the test; sample exited 3$' \
    '^leg fresh: the simulator.s log read exited 3$'
  _absent "a sample that exited non-zero is not summarised" 'heaviest path'
  _run FAKE_XCB_MODE=fail FAKE_XCB_ONLY=testFreshInstallThenColdRelaunch FAKE_APP_PID=4242 FAKE_SAMPLE=/dev/null FAKE_DIAG_EXIT=5
  _case "a sample that exits non-zero having written nothing says its status" 1 \
    '^leg fresh: the app was running after the test; sample exited 5$' \
    '^leg fresh: the simulator.s log read exited 5$'
  _run FAKE_XCB_MODE=fail FAKE_XCB_ONLY=testFreshInstallThenColdRelaunch FAKE_APP_PID=4242 FAKE_SAMPLE=/dev/null
  _case "a sample that exits 0 having written nothing says so" 1 \
    '^sample 4242$' '^leg fresh: the app was running after the test; sample wrote nothing$' \
    '^leg fresh: termination records .*:$' '^  none$'

  # (6e2) A launch that never came up, with the app's process there and no crash
  #       report: its class stays and its cause is called unproven. Only a
  #       simulator that cannot launch its own Settings either is
  #       infrastructure, which admits no second attempt.
  local unproven='able to launch its own Settings: cause unproven, so do not yank or re-pin on this run alone'
  local neither='launch never came up, and the simulator could not launch its own Settings either'
  local blamed='cannot be the upgrade source'
  _run FAKE_XCB_MODE=timedout FAKE_XCB_ONLY=testFreshInstallThenColdRelaunch FAKE_APP_PID=4242
  _case "a candidate whose launch never came up is rc 1, its cause unproven" 1 '^settings launch$' \
    "failed \(rc 1\): leg fresh: the app's launch never came up, .*${unproven}" \
    "^leg fresh: the app's process was running, a minute or more old, and had used some CPU time$"
  _absent "a process state keeps no raw reading" '02:41'
  _run FAKE_XCB_UPGRADE_MODE=gone FAKE_APP_PID=4242 FAKE_PS='T    00:41   0:00.00'
  _case "an upgraded candidate whose launch never came up is rc 1, its cause unproven" 1 \
    "failed \(rc 1\): leg upgrade: .*${unproven}" \
    "^leg upgrade: the app's process was suspended, under a minute old, and had used no CPU time$"
  # With its reads held as well: they alone never make it infrastructure.
  _run FAKE_XCB_MODE=gone FAKE_XCB_ONLY=testOnboardUpgradeSource FAKE_APP_PID=4242 FAKE_DIAG_HANG=1 FAKE_PS='?Es  02:41   0:00.30'
  _case "a source whose launch never came up is rc 4, its cause unproven" 4 '^settings launch$' \
    "failed \(rc 4\): leg upgrade-source: .*${unproven}" "^leg upgrade-source: the app's process was exiting, "
  _absent "a source whose launch never came up is not called unusable" "${blamed}"
  _run FAKE_XCB_FAIL_ON=previous-v0.1.19 FAKE_XCB_FAIL_AS=gone FAKE_APP_PID=4242 FAKE_PS=
  _case "a baseline whose launch never came up is rc 4, its cause unproven" 4 '^leg upgrade: PASS \(over v0.1.20' \
    "failed \(rc 4\): leg baseline-source: .*${unproven}" "^leg baseline-source: the app's process state could not be read$"
  _absent "a baseline whose launch never came up is not called unusable" "${blamed}"
  _run FAKE_XCB_MODE=gone FAKE_XCB_ONLY=testFreshInstallThenColdRelaunch FAKE_APP_PID=4242 FAKE_SETTINGS=fail
  _case "a simulator that cannot launch Settings either is infrastructure" 3 "failed \(rc 3\): leg fresh: .*${neither}"
  _attempt
  _case "a second attempt after it is refused" 3 "refusing another attempt; the previous one ended 'rc=3 retry=0'"
  _events "a refused attempt runs nothing" 'END { exit NR != 0 }'
  _run FAKE_XCB_UPGRADE_MODE=gone FAKE_APP_PID=4242 FAKE_SETTINGS=fail
  _case "an upgraded candidate on such a simulator is infrastructure" 3 "failed \(rc 3\): leg upgrade: .*${neither}"
  _run FAKE_XCB_MODE=gone FAKE_XCB_ONLY=testOnboardUpgradeSource FAKE_APP_PID=4242 FAKE_SETTINGS=hang
  _case "a Settings launch that hangs is cut, and is infrastructure" 3 "failed \(rc 3\): leg upgrade-source: .*${neither}"
  _attempt
  _case "a second attempt after a hung Settings launch is refused" 3 "refusing another attempt; the previous one ended 'rc=3 retry=0'"
  _run FAKE_XCB_MODE=gone FAKE_XCB_ONLY=testFreshInstallThenColdRelaunch FAKE_APP_PID=4242 FAKE_CRASH=1 FAKE_SETTINGS=fail
  _case "a crash under the launch message is a product failure" 1 '^leg fresh: the app crashed$' \
    'failed \(rc 1\): the candidate failed the fresh install'
  _no_settings "a crash under the launch message is the app's"
  _run FAKE_XCB_MODE=gone FAKE_XCB_ONLY=testOnboardUpgradeSource FAKE_SETTINGS=fail
  _case "a source gone after the launch message is unusable" 4 \
    '^leg upgrade-source: the app was not running after the test$' "did not onboard offline: it ${blamed}"
  _no_settings "a source gone after the launch message is the source's"

  # (6f) The opening's proofs, each failed in turn: rc 3 with the block
  #      released, and nothing installed after it. A check that fails before the
  #      rules are lifted opens nothing.
  _run FAKE_CURL_LEAK=late
  _refused "a block that gave way in the first leg is infrastructure" 'egress is not blocked' 0
  _run FAKE_UNINSTALL_KEEPS=1
  _refused "an app that survives the uninstall keeps the block" 'still holds the app after an uninstall' 0
  _run FAKE_UNINSTALL_KEEPS=1 FAKE_NO_CONTAINER=1
  _refused "an app only the app list still names keeps the block" 'still lists a Haven build' 0
  _run FAKE_LISTAPPS=fail
  _refused "an app list that fails keeps the block" 'would not list its apps' 0
  _run FAKE_LISTAPPS=empty
  _refused "an app list without Preferences keeps the block" 'would not list its apps' 0
  _run FAKE_LISTAPPS=hang
  _refused "an app list that never answers is cut, and keeps the block" 'would not list its apps' 0
  _run FAKE_LISTAPPS=late HAVEN_LAUNCH_GATE_APP_GONE_SECS=60
  _case "an app list that lags the uninstall does not stop an opening" 0 '^opened$' '^leg baseline: PASS' '^verdict: rc 0$'
  _run FAKE_APP_PID=4242 FAKE_APP_SURVIVES=always
  _refused "a process that survives the uninstall keeps the block" 'no Haven process could be shown gone' 0
  _run FAKE_PGREP_RC=2
  _refused "a process read that fails keeps the block" 'no Haven process could be shown gone' 0
  _run FAKE_APP_PID=4242 FAKE_APP_SURVIVES=once HAVEN_LAUNCH_GATE_APP_GONE_SECS=60
  _case "a process that ends a moment after the uninstall does not stop an opening" 0 '^opened$' '^leg baseline: PASS'
  _run FAKE_PF_FLUSH=fail
  _refused "rules that will not lift are infrastructure" 'would not lift the anchor' 0
  _run FAKE_PF_FLUSH=noop
  _case "an opening that opened nothing says so and leaves the verdict alone" 0 \
    '^egress: opened 0 s between legs, host not reached, ' '^leg baseline: PASS'
  _run FAKE_PF_NO_RELOAD=1
  _refused "rules that do not reload are infrastructure" 'does not hold the three drop rules' 1
  _run FAKE_CURL_LEAK=reload
  _refused "a probe that connects after the reload is infrastructure" 'egress is not blocked' 1

  # (7) The runner never started: infrastructure, and a second attempt is
  #     admitted; a product failure admits none.
  _run FAKE_XCB_MODE=nostart
  _case "a test that never started is infrastructure" 3 '^leg fresh: no test case started$' '\| Testing failed:' '\| .*Test runner never began'
  _absent "an infrastructure line keeps no UUID" 'ABCDEF01-2345'
  _attempt
  _case "a second attempt runs after no test started" 0 'attempt after an infrastructure failure' '^leg upgrade: PASS'
  _run FAKE_XCB_MODE=fail FAKE_XCB_ONLY=testFreshInstallThenColdRelaunch
  _attempt
  _case "a second attempt after a product failure is refused" 1 'refusing another attempt'

  # (8) A test that hangs is stopped by the bound and is a product failure.
  _run FAKE_XCB_MODE=hang FAKE_XCB_ONLY=testFreshInstallThenColdRelaunch
  _case "a hung test is stopped at its bound" 1 'xcodebuild outlived its 3 s bound'

  # (9) No predecessor asset: the fresh legs ran and the outcome is named.
  _releases '[{"tag_name":"v0.1.20","draft":false,"prerelease":false,"published_at":"2026-11-01T00:00:00Z","assets":[]}]'
  _run
  _case "no predecessor asset is rc 5 after the fresh legs" 5 '^leg fresh: PASS' \
    'no iOS predecessor build \(no eligible release carries app-ios-simulator.zip and its checksum\)' '::notice::iOS launch gate'
  _offline "no predecessor opens nothing, and the app is gone before the release" 0
  # The one uninstall that meets an app here is the exit's.
  _run FAKE_UNINSTALL_HANG=1
  _case "an uninstall a wedged simulator holds at exit leaves the verdict alone" 5 '^uninstall held$' '^flushed$' '::notice::iOS launch gate'
  _events "the exit's uninstall is cut at its bound" '/outlived its bound/{ bad = 1 } END { exit bad }'

  # (10) The candidate's own tag and later versions are never the source, and
  #      the baseline runs only below the upgrade source.
  _releases "${standard}"
  CAND_TAG=v0.1.20 _run
  _case "a release run never upgrades from itself" 0 '^upgrade: source v0.1.19$' \
    '^baseline: skipped \(v0.1.19 is the previous release: the upgrade leg covers it\)$' '^leg upgrade: PASS \(over v0.1.19'
  _absent "a baseline that is the previous release is not run twice" 'leg baseline'
  _offline "two legs open the block once" 1
  CAND_TAG=v0.1.19 _run
  _case "a candidate at the baseline neither upgrades from itself nor runs it" 5 'no iOS predecessor build' \
    '^baseline: skipped \(no upgrade source\)$'
  _releases '[{"tag_name":"v0.1.19","draft":false,"prerelease":false,"published_at":"2026-10-28T00:00:00Z","assets":'"${z}"'},
    {"tag_name":"v0.1.17","draft":false,"prerelease":false,"published_at":"2026-10-20T00:00:00Z","assets":'"${z}"'}]'
  CAND_TAG=v0.1.19 _run
  _case "a source older than the baseline runs no baseline" 0 '^upgrade: source v0.1.17$' \
    '^baseline: skipped \(v0.1.19 is not older than the upgrade source v0.1.17\)$'
  _absent "no baseline leg below its tag" 'leg baseline'
  _releases "${standard}"

  # (10b) The yanked list: ios and all exclude, android does not; a line
  #       without a platform or a reason, or no list at all, is refused before
  #       anything is installed.
  _yank 'v0.1.21 crashed at every process start'
  _run
  _case "a yanked line without a platform is refused" 2 "not '<vMAJOR.MINOR.PATCH> <android|ios|all> <reason>'"
  _yank 'v0.1.21 ios'
  _run
  _case "a yanked line without a reason is refused" 2 "not '<vMAJOR.MINOR.PATCH> <android|ios|all> <reason>'"
  _yank 'v0.1.21 all crashed everywhere'
  _run
  _case "a release yanked for all is skipped" 0 '^upgrade: source v0.1.20$'
  _yank 'v0.1.21 android crashed on Android only'
  _run
  _case "a release yanked for android only is still the iOS source" 0 '^upgrade: source v0.1.21$' '^leg upgrade: PASS \(over v0.1.21'
  _yank 'v0.1.21 ios crashed at every process start' 'v0.1.20 android crashed at every Android start'
  rm -f "${tmp}/yanked.txt"
  _run
  _case "a missing yanked list is refused" 2 'yanked-release list is missing'
  _yank 'v0.1.21 ios crashed at every process start' 'v0.1.20 android crashed at every Android start'

  # (11) A download that does not match its checksum is infrastructure; a
  #      build that fails its own onboarding is rc 4 — after the candidate's
  #      fresh legs passed.
  _releases '[{"tag_name":"v0.1.18","draft":false,"prerelease":false,"published_at":"2026-11-01T00:00:00Z","assets":'"${z}"'}]'
  _run
  _case "a corrupt predecessor download is infrastructure" 3 "v0.1.18's app-ios-simulator.zip does not match its checksum as downloaded"
  _releases "${standard}"
  # (11b) The source is the newest eligible release CARRYING the pair: a newer
  #       one without it, or with half of it, is passed over, not rc 5.
  _yank 'v0.1.13 ios placeholder so the list is not empty'
  _releases '[{"tag_name":"v0.1.22","draft":false,"prerelease":false,"published_at":"2026-11-09T00:00:00Z","assets":[]},
    {"tag_name":"v0.1.21","draft":false,"prerelease":false,"published_at":"2026-11-05T00:00:00Z","assets":[{"name":"app-ios-simulator.zip"}]},
    {"tag_name":"v0.1.20","draft":false,"prerelease":false,"published_at":"2026-11-01T00:00:00Z","assets":'"${z}"'}]'
  _run
  _case "a newer release without the asset pair is passed over" 0 '^upgrade: source v0.1.20$' '^leg upgrade: PASS \(over v0.1.20'
  _yank 'v0.1.21 ios crashed at every process start' 'v0.1.20 android crashed at every Android start'
  _releases "${standard}"
  _run FAKE_XCB_MODE=fail FAKE_XCB_ONLY=testOnboardUpgradeSource
  _case "a predecessor that cannot onboard is rc 4" 4 'did not onboard offline: it cannot be the upgrade source'
  _run FAKE_ASSETS="${tmp}/assets-badprev"
  _case "an unusable predecessor build is rc 4, its baseline skipped as such" 4 '^leg fresh: PASS' \
    "v0.1.20's checksum file does not name app-ios-simulator.zip alone" \
    '^baseline: skipped \(the upgrade source v0.1.20 is unusable\)$'

  # (11c) The baseline: yanked for iOS it is refused before anything runs, for
  #       Android alone it still runs; a corrupt download is infrastructure
  #       before any leg; an unusable build, or one that cannot onboard, is rc
  #       4 after the upgrade leg passed; the candidate failing over it is a
  #       product failure.
  _yank 'v0.1.21 ios crashed at every process start' 'v0.1.19 ios a bad baseline'
  _run
  _case "a baseline yanked for iOS is refused" 2 'the baseline v0.1.19 is yanked for iOS: re-pin BASELINE_TAG'
  _absent "a yanked baseline runs no leg" 'leg fresh'
  _yank 'v0.1.21 ios crashed at every process start' 'v0.1.19 android crashed on Android only'
  _run
  _case "a baseline yanked for Android alone still runs on iOS" 0 '^leg baseline: PASS \(over v0.1.19'
  _yank 'v0.1.21 ios crashed at every process start' 'v0.1.20 android crashed at every Android start'
  _run FAKE_ASSETS="${tmp}/assets-badbase"
  _case "a corrupt baseline download is infrastructure" 3 "v0.1.19's app-ios-simulator.zip does not match its checksum as downloaded"
  _absent "a corrupt baseline download runs no leg" 'leg fresh'
  _run FAKE_ASSETS="${tmp}/assets-badsum"
  _case "an unusable baseline build is rc 4, after the legs before it" 4 '^leg upgrade: PASS \(over v0.1.20' \
    "v0.1.19's checksum file does not name app-ios-simulator.zip alone" 'released 18446744073709551'
  _run FAKE_XCB_FAIL_ON=previous-v0.1.19
  _case "a baseline that cannot onboard is rc 4" 4 '^leg upgrade: PASS \(over v0.1.20' \
    "v0.1.19's build did not onboard offline: it cannot be the upgrade source"
  _run FAKE_XCB_FAIL_OVER=previous-v0.1.19
  _case "a candidate failing over the baseline is a product failure" 1 '^leg upgrade: PASS \(over v0.1.20' \
    'failed after the upgrade from v0.1.19'
  _absent "a failed baseline leg is not called a pass" 'leg baseline: PASS'

  # (12) The upgrade must put the candidate's bytes on the simulator.
  _run FAKE_INSTALL_SKEW=1
  _case "an upgrade that does not run the candidate fails" 1 'does not run the candidate'\''s executable'

  # (13) The upgraded candidate fails: product.
  _run FAKE_XCB_UPGRADE_MODE=fail FAKE_RESTORE=UNCHANGED
  _case "a candidate failing after the upgrade is a product failure, its missed restore named" 1 \
    'failed after the upgrade from v0.1.20' '^  \| LAUNCH-GATE-RESTORE UNCHANGED$'
  _offline "a failed upgrade leg opens nothing after it, and its app is gone before the release" 1
  # Only the four fixed words cross: anything else on that line could be the name.
  _run FAKE_XCB_UPGRADE_MODE=fail FAKE_RESTORE='Quiet Wanderer'
  _absent "a restore line that is not one fixed word is not kept" 'Quiet Wanderer'
  # (13a) A failed wait's account of the screen reaches the summary whole,
  #       however many keys it names.
  _run FAKE_XCB_UPGRADE_MODE=screen
  _case "a failed wait keeps what was on screen, uncut" 1 \
    '^  \| LaunchGateUITests\.swift:274: error: .* at the upgraded candidate.s first launch; on screen: keys \[commonSettings, .*, onboardingWelcomeCta\], labelled elements; app runningBackgroundSuspended"$'

  # (13b) Infrastructure, not the source's fault: the simulator refuses the
  #       source's install, or the keychain cannot be reset.
  _run FAKE_INSTALL_FAIL=previous-v0.1.20
  _case "a source the simulator will not install is infrastructure" 3 "refused to install v0.1.20's build"
  _run FAKE_KEYCHAIN_FAIL=1
  _case "a keychain that cannot be reset is infrastructure" 3 'keychain could not be reset'

  # (14) Egress: no token, an anchor pf never evaluates, a probe that
  #      connects — each is infrastructure, and the block is released.
  _run FAKE_PF_NO_TOKEN=1
  _case "pf without an enable token is infrastructure" 3 'no enable token'
  _run FAKE_PF_NO_ANCHOR=1
  _case "an anchor the main ruleset skips is infrastructure" 3 'does not evaluate com.apple'
  _run FAKE_CURL_LEAK=always
  _case "a probe that connects is infrastructure, and pf is released" 3 'egress is not blocked' '^flushed$' 'released 18446744073709551'
  _releases '[{"tag_name":"v0.1.20","draft":false,"prerelease":false,"published_at":"2026-11-01T00:00:00Z","assets":[]}]'
  _run FAKE_CURL_LEAK=late
  _case "a block that gave way during the legs fails even with no predecessor" 3 '^leg fresh: PASS' 'egress is not blocked'
  _releases "${standard}"

  # (16) The workflow's belt: --release-egress undoes what a killed run left.
  mkdir -p "${tmp}/state"
  printf '4242\n' >"${tmp}/state/pf.token"
  : >"${tmp}/sim/events"
  RC=0
  OUT="$(env PATH="${tmp}/bin:${PATH}" FAKE_SIM="${tmp}/sim" HAVEN_LAUNCH_GATE_STATE_DIR="${tmp}/state" \
    bash "${BASH_SOURCE[0]}" --release-egress 2>&1)" || RC=$?
  _case "--release-egress releases a block a killed run left" 0 '^flushed$' '^released 4242$'

  if (( ran != SELF_TEST_FIXTURES )); then
    printf 'SELF-TEST FAIL: ran %d fixtures, pinned %d\n' "${ran}" "${SELF_TEST_FIXTURES}" >&2
    fail=1
  fi
  if (( fail )); then echo "run-launch-gate-ios.sh --self-test: FAILED" >&2; return 1; fi
  echo "run-launch-gate-ios.sh --self-test: all ${ran} fixtures passed"
}

# DRILL, never merge: on a healthy simulator, with the gate's own block up, the
# launch run_test makes must succeed inside its bound, and process_state must
# read a live simulator process through macOS's ps.
drill_settings() { # <udid>
  local pid rc=0 from
  UDID="$1"
  mkdir -p "${OUT_DIR}"
  : >"${SUMMARY_LOG}"
  WORK="$(mktemp -d)"
  trap release_egress EXIT
  block_egress || { echo "::error::drill: ${GATE_REASON}" >&2; return 1; }
  from="${SECONDS}"
  run_bounded "${DIAG_SECS}" "${DIAG_GRACE_SECS}" "${WORK}/out" xcrun simctl launch "${UDID}" com.apple.Preferences || rc=$?
  echo "drill: the launch of Settings ended ${rc} after $(( SECONDS - from )) s, its bound ${DIAG_SECS} s"
  (( rc == 0 )) || { echo "::error::drill: a healthy simulator did not launch Settings" >&2; return 1; }
  egress_still_blocked || { echo "::error::drill: ${GATE_REASON}" >&2; return 1; }
  pid="$(sed -n 's/^com\.apple\.Preferences: \([0-9][0-9]*\)$/\1/p' "${WORK}/out")"
  process_state drill "${pid}"
  cat "${SUMMARY_LOG}"
  grep -qE "process was running, under a minute old, and had used some CPU time$" "${SUMMARY_LOG}" \
    || { echo "::error::drill: the state of a process just launched was not read" >&2; return 1; }
}

case "${1:-}" in
  --drill-settings) drill_settings "$2" ;;
  --self-test) run_self_test ;;
  --release-egress) release_egress ;;
  *) main "$@" ;;
esac
