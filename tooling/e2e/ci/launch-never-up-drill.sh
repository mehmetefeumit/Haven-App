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
readonly LOOP_SECS=1000 MAX_FAILS=1 SLOW_SECS=75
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
  local leg="$1" rc=0 began="${SECONDS}" since mon took
  since="$(date '+%Y-%m-%d %H:%M:%S')"
  : >"${WORK}/mon"
  monitor "${WORK}/mon" & mon=$!
  gate_run_test "$@" || rc=$?
  kill "${mon}" 2>/dev/null || true; wait "${mon}" 2>/dev/null || true
  took=$(( SECONDS - began )); RUNS=$(( RUNS + 1 ))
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
    host_state "${since}" || true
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
  : >"${SUMMARY_LOG}"
  if (( i % 2 )); then
    leg_upgrade baseline "${BASELINE_TAG}" "${BASE_APP}" "${BASE_ENV[@]}" || rc=$?
  else
    leg_upgrade upgrade "${PREV_TAG}" "${PREV_APP}" "${PREV_ENV[@]}" || rc=$?
  fi
  if (( rc != 0 )); then
    echo "ITERATION ${i} rc=${rc}: ${GATE_REASON}"; mask <"${SUMMARY_LOG}"
    xcrun simctl terminate "${UDID}" "${BUNDLE_ID}" >/dev/null 2>&1 || true
  fi
  if (( rc == 0 )); then
    reopen_egress_between_legs || { echo "opening failed: ${GATE_REASON}"; exit 3; }
  fi
done
