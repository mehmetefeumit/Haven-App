#!/usr/bin/env bash
# DRILL, never merge. launch-never-up-drill.sh <udid> <xctestrun> <drop|split>
# Repeats leg_upgrade with released builds (v0.1.20 installed over v0.1.19 and
# over itself) and says, for every run, which host processes waited on a
# connect, and for a launch that never came up, what the host was doing.
# Released builds and a throwaway identity only; no line of the app's own log.
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
LIB="${HERE}/.launch-drill-lib.sh"
sed '/^case "\${1:-}" in$/,$d' "${HERE}/run-launch-gate-ios.sh" >"${LIB}"
# shellcheck disable=SC1090
source "${LIB}"

UDID="$1" XCTESTRUN="$2" ARM="$3"
readonly LOOP_SECS=1500 MAX_FAILS=2 SLOW_SECS=75
FAILS=0 RUNS=0

mask() {
  python3 -I -c '
import re, sys
for l in sys.stdin:
    l = re.sub(r"[0-9A-Fa-f]{8}-(?:[0-9A-Fa-f]{4}-){3}[0-9A-Fa-f]{12}", "<uuid>", l.rstrip("\n"))
    l = re.sub(r"\b\d{1,3}(?:\.\d{1,3}){3}\b", "<ip>", l)
    l = re.sub(r"\b(?:npub1|nsec1)[a-z0-9]+", "<key>", l)
    l = re.sub(r"\b(?:0x)?[0-9A-Fa-f]{12,}\b", "<hex>", l)
    l = re.sub(r"/(?:[^\s/:]+/)+([^\s/:]+)", r"\1", l)
    print(l[:260])
'
}

# The gate's three rules, or: the same ports dropped for the runner user (the
# Actions runner and the simulator's apps) and refused at once for every other
# user. Both arms block everything.
load_egress_rules() {
  local me; me="$(id -un)"
  BLOCKED_SINCE="${SECONDS}"
  {
    if [[ "${ARM}" == split ]]; then
      printf 'block drop out quick proto tcp from any to any port %s user %s flags S/SA\n' 443 "${me}" 80 "${me}"
      printf 'block drop out quick proto udp from any to any port 443 user %s\n' "${me}"
      printf 'block return out quick proto tcp from any to any port %s flags S/SA\n' 443 80
      printf 'block return out quick proto udp from any to any port 443\n'
    else
      printf 'block drop out quick proto tcp from any to any port %s flags S/SA\n' 443 80
      printf 'block drop out quick proto udp from any to any port 443\n'
    fi
  } >"${WORK}/rules"
  sudo pfctl -a "${PF_ANCHOR}" -f "${WORK}/rules" 2>&1 | grep -iE 'error|syntax' && return 3
  local want have
  want="$(wc -l <"${WORK}/rules" | tr -d ' ')"
  have="$(sudo pfctl -a "${PF_ANCHOR}" -sr 2>/dev/null | grep -c '^block')" || have=0
  (( want == have )) || { GATE_REASON="${have} rules in force, ${want} wanted"; return 3; }
}

# Every 3 s: the processes with a connect waiting, by name, user and port.
monitor() { # <file>
  local out="$1"
  while :; do
    sudo lsof -nP -iTCP -sTCP:SYN_SENT 2>/dev/null \
      | awk 'NR>1 { n=$9; sub(/.*:/,"",n); print "syn " $1 " user=" $3 " port=" n }' >>"${out}" || true
    printf 'load %s\n' "$(sysctl -n vm.loadavg)" >>"${out}"
    printf 'mem %s swap %s\n' "$(sysctl -n kern.memorystatus_vm_pressure_level)" "$(sysctl -n vm.swapusage | awk '{print $6}')" >>"${out}"
    ps -Ao pcpu=,ucomm= -r 2>/dev/null | head -6 | awk '{ $1=int($1/10)*10; print "cpu " $0 }' >>"${out}" || true
    sleep 3
  done
}

# How long the host takes to settle after the boot, with the network open and
# no Haven build installed: the 1-minute load and the busiest processes.
settle() {
  local from="${SECONDS}" load
  while (( SECONDS - from < 1200 )); do
    load="$(sysctl -n vm.loadavg | awk '{print int($2)}')"
    echo "SETTLE $(( SECONDS - from ))s load=${load} top: $(ps -Ao pcpu=,ucomm= -r | head -5 | tr -s ' ' | tr '\n' ';')"
    (( load >= 12 )) || break
    sleep 20
  done
}

# A new simulator that has never booted, booted with the network open, so every
# round of the storm arm starts where the gate starts.
new_simulator() {
  local from="${SECONDS}" kind
  release_egress
  kind="$(xcrun simctl list devices --json | python3 -I -c '
import json, sys
for rt, ds in json.load(sys.stdin)["devices"].items():
    for d in ds:
        if d["udid"] == sys.argv[1]: print(d["deviceTypeIdentifier"], rt)
' "${UDID}")"
  run_bounded 90 5 /dev/null xcrun simctl shutdown "${UDID}" || true
  # shellcheck disable=SC2086
  UDID="$(xcrun simctl create "drill-${i}" ${kind})"
  run_bounded 120 5 /dev/null xcrun simctl boot "${UDID}" || true
  run_bounded 480 5 /dev/null xcrun simctl bootstatus "${UDID}" -b || { GATE_REASON="round ${i}: the new simulator did not boot"; exit 3; }
  echo "BOOT round ${i} took $(( SECONDS - from ))s load $(sysctl -n vm.loadavg) $(df -h / | tail -1 | awk '{print $4}') free"
}

# While a launch hangs, not after it: once, 75 s in, if XCTest has not yet seen
# the app idle.
watch_hang() { # <leg> <run>
  sleep 75
  if grep -q 'to idle' "${WORK}/$1.log" 2>/dev/null; then return 0; fi
  {
    echo "blocked in the kernel, by process:"
    ps -Ao state=,ucomm= | awk '$1 ~ /^U/ {print $2}' | sort | uniq -c | sort -rn | head -20
    echo "processes $(ps -A | wc -l) threads $(ps -AM | wc -l)"
    iostat -d -w 1 -c 4
  } >"${WORK}/live-$2" 2>&1
  sudo spindump -notarget 3 10 -file "${WORK}/live-spin-$2" >/dev/null 2>&1 || true
}

hang_state() { # <run>
  [[ -s "${WORK}/live-$1" ]] || { echo "--- no capture while it hung"; return 0; }
  echo "--- while it hung, 75 s in"
  mask <"${WORK}/live-$1"
  sudo python3 -I - "${WORK}/live-spin-$1" <<'P' | mask || true
import re, sys
want = {"Runner","syspolicyd","trustd","amfid","taskgated","launchd_sim","SpringBoard","testmanagerd","runningboardd","debugserver","logd","diagnosticd","lsd","installd","xcodebuild","LaunchGateUITests-Runner","backboardd"}
try: t = open(sys.argv[1], errors="replace").read()
except OSError: sys.exit("no spindump")
for part in re.split(r"(?m)^(?=Process: )", t)[1:]:
    name = part.split("[")[0].replace("Process:", "").strip()
    if name in want or "CoreSim" in name:
        print("\n".join(part.splitlines()[:90])); print()
P
}

stamp() { python3 -I -c 'import time; print("%.2f" % time.time())'; }

# Every install and uninstall of a leg, with the host clock before and after.
xcrun() {
  local rc=0 from
  if [[ "${1:-} ${2:-}" == "simctl install" || "${1:-} ${2:-}" == "simctl uninstall" ]]; then
    from="$(stamp)"
    command xcrun "$@" || rc=$?
    echo "${from} $2-called" >>"${WORK}/marks"; echo "$(stamp) $2-returned" >>"${WORK}/marks"
    return "${rc}"
  fi
  command xcrun "$@"
}

# What the simulator's daemons logged about the app over the round, on one
# clock with this script's installs and tests. Read after the uninstall, with
# the network open: no build is there to use it, and a slow read holds nothing.
timeline() { # <since>
  echo "--- timeline, round ${i}"
  : >"${WORK}/round.ndjson"
  run_bounded 240 5 "${WORK}/round.ndjson" xcrun simctl spawn "${UDID}" log show --start "$1" --info --style ndjson \
    --predicate "process IN {\"SpringBoard\",\"runningboardd\",\"testmanagerd\",\"launchd_sim\",\"installd\",\"installcoordinationd\",\"lsd\"} AND eventMessage CONTAINS \"${BUNDLE_ID}\"" || echo "log rc $?"
  python3 -I - "${WORK}/round.ndjson" "${WORK}/marks" <<'P' | mask || true
import datetime, json, os, re, sys
rows = []
for l in open(sys.argv[2]):
    t, what = l.split(None, 1); rows.append((float(t), "SCRIPT", what.strip()))
keep = re.compile(r"terminat|exit|launch|bootstrap|creat|install|placeholder|process (?:state|handle)|kill|pid", re.I)
last = None
for l in open(sys.argv[1], errors="replace"):
    try: r = json.loads(l)
    except ValueError: continue
    m = str(r.get("eventMessage") or "").replace("\n", " ")
    if not keep.search(m): continue
    t = datetime.datetime.strptime(r["timestamp"], "%Y-%m-%d %H:%M:%S.%f%z").timestamp()
    row = (os.path.basename(str(r.get("processImagePath") or "?")), m[:200])
    if row == last: continue
    last = row; rows.append((t,) + row)
rows.sort(key=lambda r: r[0])
marks = [r[0] for r in rows if r[1] == "SCRIPT"]
n = 0
for t, who, what in rows:
    # Only the seconds around an install or a test's start and end matter.
    if who != "SCRIPT" and not any(-3 <= t - k <= 45 for k in marks): continue
    n += 1
    if n > 420: print("cut"); break
    print("%8.2f %-20s %s" % (t - rows[0][0], who, what))
P
}

host_state() { # <since>
  echo "--- processes, by CPU"
  ps -Ao pcpu,pmem,stat,user,etime,comm -r | head -25 | mask || true
  vm_stat | head -9 || true
  echo "--- disk"; df -h / | tail -1
  echo "--- spindump, the processes that take part in a launch"
  run_bounded 150 5 /dev/null sudo spindump -notarget 3 10 -file "${WORK}/spin.txt" || echo "spindump rc $?"
  sudo python3 -I - "${WORK}/spin.txt" <<'P' | mask || true
import re, sys
want = {"Runner","syspolicyd","trustd","amfid","taskgated","launchd_sim","SpringBoard","testmanagerd","runningboardd","sample","debugserver","logd","lsd","installd"}
try: t = open(sys.argv[1], errors="replace").read()
except OSError: sys.exit("no spindump")
for part in re.split(r"(?m)^(?=Process: )", t)[1:]:
    name = part.split("[")[0].replace("Process:", "").strip()
    if name in want or "CoreSimulator" in name:
        print("\n".join(part.splitlines()[:70])); print()
P
  echo "--- host log: launch, policy and trust daemons"
  : >"${WORK}/host.log"
  run_bounded 180 5 "${WORK}/host.log" sudo log show --start "$1" --info --style compact \
    --predicate 'process IN {"syspolicyd","trustd","amfid","taskgated","CoreSimulatorService","com.apple.CoreSimulator.CoreSimulatorService","launchd_sim"}' || echo "log rc $?"
  wc -l <"${WORK}/host.log"
  awk '{print $4}' "${WORK}/host.log" | cut -d'[' -f1 | sort | uniq -c | sort -rn | head -12 || true
  grep -iE 'oblivioustech|time.?out|timed|fail|error|unreach|assess|notariz|ticket|scan|malware|slow|waiting|deny' "${WORK}/host.log" | head -220 | mask || true
  echo "--- simulator log: launch daemons, never the app"
  : >"${WORK}/sim.log"
  run_bounded 180 5 "${WORK}/sim.log" xcrun simctl spawn "${UDID}" log show --start "$1" --info --style compact \
    --predicate 'process IN {"SpringBoard","runningboardd","testmanagerd","launchd_sim","lsd","installd","trustd"} AND eventMessage CONTAINS "oblivioustech"' || echo "log rc $?"
  wc -l <"${WORK}/sim.log"
  head -160 "${WORK}/sim.log" | mask || true
}

# The gate's run_test, watched.
eval "$(declare -f run_test | sed '1s/run_test/gate_run_test/')"
run_test() {
  local leg="$1" rc=0 began="${SECONDS}" since mon took hang
  since="$(date '+%Y-%m-%d %H:%M:%S')"
  : >"${WORK}/mon"
  monitor "${WORK}/mon" & mon=$!
  RUNS=$(( RUNS + 1 ))
  watch_hang "${leg}" "${RUNS}" & hang=$!
  echo "$(stamp) test-${leg}-called" >>"${WORK}/marks"
  gate_run_test "$@" || rc=$?
  echo "$(stamp) test-${leg}-returned rc=${rc}" >>"${WORK}/marks"
  kill "${mon}" 2>/dev/null || true; wait "${mon}" 2>/dev/null || true
  took=$(( SECONDS - began ))
  if [[ -e "${WORK}/live-${RUNS}" ]]; then echo "  captured while no idle was seen after 75 s"
  else kill "${hang}" 2>/dev/null || true; fi
  wait "${hang}" 2>/dev/null || true
  echo "RUN ${ARM} #${RUNS} ${leg} rc=${rc} took=${took}s case=$(sed -nE 's/.*(passed|failed) \(([0-9.]+) seconds\).*/\1:\2/p' "${WORK}/${leg}.log" | head -1)"
  grep '^syn ' "${WORK}/mon" | sort | uniq -c | sort -rn | head -14 || true
  echo "  busiest: $(grep '^cpu ' "${WORK}/mon" | awk '{n=$2; $1="";$2=""; t[$0]+=n} END{for(k in t) print t[k], k}' | sort -rn | head -7 | tr -s ' ' | tr '\n' ';')"
  echo "  max load $(awk '/^load/{print $3}' "${WORK}/mon" | sort -n | tail -1); memory pressure levels $(awk '/^mem/{print $2}' "${WORK}/mon" | sort -u | tr '\n' ' '); swap $(awk '/^mem/{print $4}' "${WORK}/mon" | sort -u | tail -1)"
  if (( rc != 0 || took > SLOW_SECS || RUNS <= 2 )); then
    echo "  launch steps:"
    grep -E '^ *t = +[0-9.]+s +(Open|Launch|Setting up|Terminat|Wait for (com\.|oblivious)|Requesting|Checking|Start Test)' "${WORK}/${leg}.log" | head -30 | mask || true
  fi
  if (( rc != 0 )); then
    FAILS=$(( FAILS + 1 ))
    echo "::group::host state after failure ${FAILS}"
    hang_state "${RUNS}" || true
    echo "::endgroup::"
  fi
  rm -rf "${WORK:?}/${leg:?}.xcresult"
  return "${rc}"
}

bye() {
  xcrun simctl uninstall "${UDID}" "${BUNDLE_ID}" >/dev/null 2>&1 || true
  release_egress
  echo "TOTAL ${ARM}: ${RUNS} runs, ${FAILS} failed; reason: ${GATE_REASON:-none}"
  rm -rf "${WORK:?}"
}

mkdir -p "${STATE_DIR}" "${OUT_DIR}"; chmod 0700 "${STATE_DIR}"
: >"${SUMMARY_LOG}"
WORK="$(mktemp -d)"
trap bye EXIT
trap 'exit 3' TERM INT
resolve_previous
resolve_baseline 0
CANDIDATE="${PREV_APP}" CAND_ENV=("${PREV_ENV[@]}")
echo "cores $(sysctl -n hw.ncpu) memory $(( $(sysctl -n hw.memsize) / 1073741824 )) GB"
if [[ "${ARM}" == settle ]]; then settle; fi
block_egress
echo "rules in force:"; sudo pfctl -a "${PF_ANCHOR}" -sr 2>/dev/null

i=0
LOOP_FROM="${SECONDS}"
while (( SECONDS - LOOP_FROM < LOOP_SECS && FAILS < MAX_FAILS )); do
  i=$(( i + 1 )); rc=0
  if [[ "${ARM}" == storm ]] && (( i > 1 )); then
    new_simulator
    block_egress || { echo "block failed: ${GATE_REASON}"; exit 3; }
  fi
  : >"${SUMMARY_LOG}"; : >"${WORK}/marks"; ROUND_SINCE="$(date '+%Y-%m-%d %H:%M:%S')"
  if (( i % 2 )); then
    leg_upgrade baseline "${BASELINE_TAG}" "${BASE_APP}" "${BASE_ENV[@]}" || rc=$?
  else
    leg_upgrade upgrade "${PREV_TAG}" "${PREV_APP}" "${PREV_ENV[@]}" || rc=$?
  fi
  if (( rc != 0 )); then
    echo "ITERATION ${i} rc=${rc}: ${GATE_REASON}"; mask <"${SUMMARY_LOG}"
  fi
  uninstall_app "${UDID}" || { echo "round ${i}: ${GATE_REASON}"; exit 3; }
  release_egress
  timeline "${ROUND_SINCE}"
  if (( rc == 0 )) && [[ "${ARM}" != storm ]]; then
    reopen_egress_between_legs || { echo "opening failed: ${GATE_REASON}"; exit 3; }
  fi
done
