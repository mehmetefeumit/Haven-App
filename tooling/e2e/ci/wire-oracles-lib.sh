# shellcheck shell=bash
#
# The recording proxy of a core lane, and the oracles that judge its journal:
# one text for the Android lanes (lane.sh) and the iOS batches (ios-batch.sh),
# so the two platforms cannot come to judge the wire differently. Sourced,
# never run; the self-tests of both callers cover it. Written for bash 3.2 (the
# Macs' /bin/bash).
#
# A caller provides `oracle_bounded <command...>`, which runs an oracle with
# that platform's time bound, and before wire_evidence sets
#   DRIVE_LOG     the transcript of the drive the journal records
#   WIRE_RUN_DIR  where start-wire-proxy.sh left its files

# The oracles over the recorder's journal, which only a passed drive filled,
# after the recorder's own account of itself, which every outcome owes.
readonly WIRE_ORACLES="proxy-sidecar wire-journal wire-planes wire-correlation wire-canaries"
# The recorder's routes: the app's ports, and the two relays behind them.
readonly WIRE_START="HAVEN_WIRE_PROXY_ROUTES='7788=ws://127.0.0.1:7777,7789=ws://127.0.0.1:7777,7790=ws://127.0.0.1:7778;gate-read=1059,7791=ws://127.0.0.1:7778,7792=ws://127.0.0.1:7777' bash tooling/e2e/ci/start-wire-proxy.sh"
readonly WIRE_STOP="bash tooling/e2e/ci/stop-wire-proxy.sh"

# worse_rc <a> <b> — the graver of two oracle codes: a violation, then a journal
# that proved too little, then an instrument that could not see, then any other.
worse_rc() {
  local rc
  for rc in 1 4 3; do
    if [[ "$1" == "${rc}" || "$2" == "${rc}" ]]; then echo "${rc}"; return; fi
  done
  if [[ "$1" != 0 ]]; then echo "$1"; else echo "$2"; fi
}

# wire_oracle_cmd <name> — each oracle's command, the one text `finish` runs
# (with what only the run knows added, run_wire_oracle) and `render` shows. One
# line each, since check_wire_oracle_lane_reachable.sh reads an invocation as a
# line.
#   wire-journal      C2-C4: the closed-world allow-list, the tags, the routing
#                     id. Two publishers and two connections are the floor of a
#                     run in which the app itself sent.
#   wire-planes       C8: every frame on a relay plane its route's roles allow.
#   wire-correlation  C5: what a pool operator can join. A kind's pool is the
#                     relays it may reach: a kind 445 never reaches the gated
#                     inbox store.
#   wire-canaries     C6: every value the run declared, in every encoding.
wire_oracle_cmd() {
  local read='--journal "${WIRE_JOURNAL}" --sentinel "${HAVEN_WIRE_SENTINEL}"' kind
  case "$1" in
    proxy-sidecar) echo 'bash tooling/e2e/ci/check-proxy-sidecar-summary.sh /tmp/haven-wire-proxy.log' ;;
    wire-journal) echo "bash tooling/e2e/ci/check-wire-journal.sh ${read} --min-distinct-publishers 2 --min-distinct-conns 2" ;;
    wire-planes)
      echo "bash tooling/e2e/ci/check-wire-planes.sh ${read}" \
        "--plane inbox=127.0.0.1:7788 --plane keypackage=127.0.0.1:7788 --plane inbox=127.0.0.1:7790 --plane keypackage=127.0.0.1:7790" \
        "--plane inbox=127.0.0.1:7791 --plane keypackage=127.0.0.1:7791 --plane location=127.0.0.1:7789 --plane discovery=127.0.0.1:7792" ;;
    wire-correlation)
      echo "bash tooling/e2e/ci/check-wire-correlation.sh ${read}$(
        for kind in 0 5 445 1059 10002 10050 30443; do
          printf ' --pool "%s=${WIRE_UPSTREAM}%s"' "${kind}" "$([[ "${kind}" == 445 ]] || echo ',${WIRE_GATED_UPSTREAM}')"
        done)" ;;
    wire-canaries) echo 'dart tooling/e2e/ci/check-wire-canaries.dart --journal "${WIRE_JOURNAL}" --manifest /tmp/haven-soak/needles/*.canaries.json --sentinel "${HAVEN_WIRE_SENTINEL}"' ;;
    *) return 2 ;;
  esac
}

# oracle_verdict <label> <rc> — what an oracle's code means, as an annotation.
oracle_verdict() {
  case "$2" in
    0) echo "::notice::oracle $1: clean" ;;
    1) echo "::error::oracle $1: VIOLATION (rc=1) — a privacy finding." ;;
    2) echo "::error::oracle $1: USAGE (rc=2) — this lane invoked the oracle wrong; the wiring is broken, not the app." ;;
    3) echo "::error::oracle $1: UNUSABLE (rc=3) — the instrument or its inputs broke. This run proves NOTHING either way; do not read it as a pass." ;;
    4) echo "::error::oracle $1: META-FLOOR (rc=4) — the journal parsed but the scenario proved too little. Not a pass." ;;
    *) echo "::error::oracle $1: undocumented exit code $2 — the contract is a closed set {0,1,2,3,4}; treat the oracle itself as broken." ;;
  esac
}

# wire_evidence — what a passed drive left for the journal's oracles, read once
# into the WIRE_* names run_wire_oracle adds to their commands. What a channel
# that broke would have told an oracle (which connection is the harness's own,
# which MLS group ids must never show) makes that oracle's own verdict 3 at the
# least: the argument is never dropped quietly.
wire_evidence() {
  local conn announced sidecar id n=0
  WIRE_EXCL=() WIRE_MLS=() WIRE_EXPECT=() WIRE_WAIVER=() WIRE_CONN_RC=0 WIRE_MLS_RC=0
  # The connection the harness itself opened, whose probes are not Haven's
  # traffic: counted, they alone could meet the floors of a run in which the
  # app sent nothing.
  conn="$(LC_ALL=C grep -aoE 'wire-journal sentinel acked.*conn=[A-Za-z0-9_-]+' "${DRIVE_LOG}" 2>/dev/null | tail -n 1 | sed -E 's/.*conn=//' || true)"
  if [[ -n "${conn}" ]]; then WIRE_EXCL=(--exclude-conn "${conn}")
  else
    WIRE_CONN_RC=3
    echo "::error::the harness's connection id is not in the drive log, so its own probes cannot be told from the app's traffic."
  fi
  # The MLS group ids the drive announced to the recorder, for the check that
  # none of them ever left the device (Security Rule 4), and how many it
  # announced, or a sidecar that lost some would still read clean.
  sidecar="$(head -n 1 "${WIRE_RUN_DIR}/haven-wire-proxy.mlsgroupidpath" 2>/dev/null || true)"
  while IFS= read -r id; do
    WIRE_MLS+=(--mls-group-id "${id}")
    n=$(( n + 1 ))
  done < <(tr -d ' \t\r\v\f' 2>/dev/null < "${sidecar:-/nonexistent}" | grep -v '^$' || true)
  if (( n == 0 )); then
    WIRE_MLS_RC=3
    echo "::error::the recorder holds no announced MLS group id, so Security Rule 4 would be judged against an empty set."
  else
    echo "::notice::${n} MLS group id(s) declared from the recorder's sidecar (values withheld)."
  fi
  announced="$(LC_ALL=C grep -aoE 'announced MLS group id #[0-9]+' "${DRIVE_LOG}" 2>/dev/null | sed -E 's/.*#//' | sort -n | tail -n 1 || true)"
  if [[ -n "${announced}" ]]; then WIRE_EXPECT=(--expect-mls-group-ids "${announced}")
  else
    WIRE_MLS_RC=3
    echo "::error::the drive log does not say how many MLS group ids were announced, so the recorder's set cannot be checked for completeness."
  fi
  [[ "${HAVEN_LIVE_SYNC}" == true ]] \
    || WIRE_WAIVER=(--c51-precondition-not-asserted "on the poll path the app holds one circle at a time (each INV scenario starts from a wiped store); the two-circles-at-once scenarios (M11) are live-sync only")
}

# run_wire_oracle <name> — one oracle over what wire_evidence read, with its
# verdict said; returns its code, or the graver one of a channel it needed. The
# recorder's own account takes nothing from the drive and needs no evidence.
run_wire_oracle() {
  local name="$1" rc=0 cmd
  local -a more=()
  cmd="$(wire_oracle_cmd "${name}")" || return 2
  case "${name}" in
    wire-journal | wire-planes) more=(${WIRE_EXCL[@]+"${WIRE_EXCL[@]}"}) ;;
    wire-correlation) more=(${WIRE_EXCL[@]+"${WIRE_EXCL[@]}"} ${WIRE_MLS[@]+"${WIRE_MLS[@]}"} ${WIRE_EXPECT[@]+"${WIRE_EXPECT[@]}"} ${WIRE_WAIVER[@]+"${WIRE_WAIVER[@]}"}) ;;
  esac
  oracle_bounded bash -c "${cmd}"' "$@"' _ ${more[@]+"${more[@]}"} </dev/null || rc=$?
  case "${name}" in
    wire-journal | wire-planes | wire-correlation) rc="$(worse_rc "${rc}" "${WIRE_CONN_RC}")" ;;
  esac
  [[ "${name}" != wire-correlation ]] || rc="$(worse_rc "${rc}" "${WIRE_MLS_RC}")"
  oracle_verdict "${name}" "${rc}"
  return "${rc}"
}
