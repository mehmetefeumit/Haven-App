#!/usr/bin/env bash
#
# In-guest egress gate for the core lanes (the `core-poll` and `core-live` rows
# of tooling/e2e/lanes.json): on the AVD, the app reaches the
# lane's own relays and nothing else, and a run in which it did not is red.
#
# setup-network-guard.sh watches the runner from the HOST, where every guest
# socket is the emulator's (one UID, QEMU's), so it can only observe; its "NO
# ENFORCE MODE" section records the two measured reasons (a guest NTP class in
# 4 of 17 runs, and port 443 the host cannot tell apart). This gate is the
# rule it names as the precondition: inside the guest, keyed on the app's UID.
#
# ## What it judges
#
# Every packet whose socket belongs to an app UID (AID_APP_START..AID_APP_END,
# 10000..19999, android_filesystem_config.h) that NO package held when the gate
# armed. On this lane the harness installs one package after that, the app, so
# the judged UIDs are the app's — however many the lane gives it: `flutter
# drive` uninstalls the app when it ends (flutter_tools drive_service.dart
# stop()), a retried attempt installs it again, and a fresh install may get
# another UID. Keying on the one UID read at arm time would go blind on a retry;
# keying on what did not exist at arm time cannot. The app is resolved from its
# installed package on both sides: a UID it holds at arm time is judged, and at
# collect time every package holding a judged UID must be the app, and the app,
# if still installed, must hold a judged UID — else the counts cannot be called
# the app's (rc 3).
#
# Allowed: guest loopback (`-o lo`: the VM service, the driver's forward) and
# TCP to the host alias 10.0.2.2 on the ports of the lane's own HAVEN_E2E_*
# URLs — the variables the APK build compiles in, read from the environment, so
# there is no second list; a comma-separated list of URLs is read element by
# element. Such a URL on any other host is refused (rc 2): the
# gate never allows a host the guest could reach the internet through. IPv6 has
# loopback only. Everything else a judged socket sends is counted by family and
# class (tcp/80, tcp/443, tcp/other, udp/53, udp/123, udp/443, udp/other,
# other), never by destination.
#
# ## What it cannot see
#
#   * A hostname LOOKUP. The app's queries are sent by the DNS resolver in
#     netd. Since API 30 the resolver chowns each plaintext query socket to the
#     asking app's UID (DnsResolver resolv_tag_socket), but `-m owner` matches
#     the socket FILE's credentials (xt_owner reads f_cred->fsuid), which stay
#     netd's — measured on a 6.18 kernel: a socket created as root and fchown'd
#     to a UID never matched `--uid-owner` for it; one created under the UID
#     did. So a lookup is not seen. The connection the app then makes to the
#     address it got IS seen (the app's own socket); a lookup that fails leaves
#     nothing to see.
#   * Work the app hands to another UID: a browser url_launcher opens,
#     DownloadManager, a system service. Their traffic is theirs, and is the
#     host guard's to observe.
#   * A send the kernel refuses before the OUTPUT hook (no route): no packet.
#
# ## Count-only, by decision
#
# Nothing is rejected. A refused dial changes the product under test — it fails
# fast where a real one would time out, so it moves retries and timing and can
# mask or cause other reds — while a counter changes nothing. The host guard
# keeps its TCP 80/443 block (a DROP, so the runner's own connections are not
# refused) for containment. The gate is the final assertion:
# the counters are read once, after the drive, and any judged packet outside
# the allowed set is red. No timing is involved in the verdict.
#
# ## Fail closed, and say which kind of red
#
# Exit codes (scan-logs-for-secrets.sh's convention, as the host guard's):
#   0  the app's packets reached only the lane's own endpoints
#   1  the app sent packets elsewhere (the counts, never a destination)
#   2  usage: a bad subcommand, an endpoint URL the gate refuses, no endpoint,
#      a drive rc that is not a number
#   3  the check could not be installed or read, or cannot vouch for what it
#      read — infrastructure: the run proves nothing about egress either way
#
# `arm` records an infrastructure failure, prints it as one, and exits 0, so
# the drive (the product verdict) still runs; `verdict`, its own workflow step,
# is then red with rc 3 and the reason. `collect` runs inside the drive step,
# while the emulator is alive, writes the verdict file, and exits with the
# drive's rc (HAVEN_DRIVE_RC), so the drive step stays the product's verdict;
# after a failed arm it removes whatever the arm left. A verdict step that
# finds no verdict file is rc 3 and says which: the gate was never armed (the
# drive step did not start), or it armed and the step ended before collect.
#
# Anti-vacuity: a run whose judged UIDs sent nothing to the lane's endpoints is
# rc 3 (the owner match never saw the app, so its silence proves nothing), and
# the counters must balance (judged = loopback + allowed + elsewhere, elsewhere
# = the sum of its classes) in one snapshot, or they were misread (rc 3).
#
# ## Platform (the core rows boot api-34 google_apis x86_64)
#
#   * `adb root` works on google_apis (userdebug) images and not on
#     google_play/user builds; run-b8-clock-skew.sh and run-android-resume.sh
#     use it on the same image. It restarts adbd, so it runs before the
#     harness starts its logcat. A refusal is rc 3, naming adb root.
#   * iptables, ip6tables and their -restore twins are on the system image
#     (netd drives them); the owner match is in Android's mandatory kernel
#     config (kernel/configs android-base.config: NETFILTER_XT_MATCH_OWNER,
#     IP6_NF_FILTER). Both are probed at arm time, per family, and a missing
#     one is rc 3 naming it.
#   * netd's chains are never flushed or reordered. The gate adds its own
#     chains and one jump at the head of OUTPUT (so it counts before any of
#     netd's verdicts), in one iptables-restore --noflush per family, reads
#     both back, and removes all of it after reading the counters: the jump,
#     then one --noflush commit that declares every gate chain (creating or
#     emptying it) and deletes it. Ten iptables processes at arm and ten at
#     collect on a clean run. Both commits were run with iptables 1.8.10 on a
#     6.18 kernel: legacy (Android's) on IPv4, nf_tables on both families (that
#     kernel has no legacy IPv6 table). A jump that is no longer
#     first at collect time (netd re-inserted ahead of it) is rc 3: packets
#     may have bypassed the count.
#   * `iptables-restore` reads `-X` and `-I` lines and, under --noflush,
#     flushes a declared chain that exists (as above); a refusal is rc 3.
#   * `pm list packages -U -u` prints `package:<name> uid:<uid>[,<uid>…]`
#     (pm's own help); a listing without `package:android` or without any held
#     app UID is rc 3, so a changed format cannot pass as "nothing held".
#   * `iptables -nvxL` prints exact packet counts in field 1 and the target in
#     field 3, the whole table in one read; a chain missing from that read, or
#     counts that do not balance, are rc 3.
#   Each of these is first tested by the lane's first CI run, and each one
#   failing reads as rc 3 with its name, never as clean.
#
# ## Rule 15
#
# Counters hold no destination, and the gate prints none: counts, classes,
# families, the lane's own allowed ports, and reasons. The raw iptables and
# package listings are parsed in memory and never printed. Nothing is uploaded;
# the state and verdict files stay on the runner.
#
# Usage:
#   app-egress-gate.sh arm                        before the drive
#   HAVEN_DRIVE_RC=<rc> app-egress-gate.sh collect   after it, same step
#   app-egress-gate.sh verdict                    a workflow step of its own
#   app-egress-gate.sh --self-test                stubbed adb, no device

set -euo pipefail

readonly DEVICE="emulator-5554"
readonly PKG="com.oblivioustech.haven"
readonly AID_APP_START=10000
readonly AID_APP_END=19999
readonly HOST_ALIAS="10.0.2.2"
# `adb root` and each `id -u` read while adbd restarts. Measured: b8's whole
# root phase on this image — `adb root`, adbd's restart, `id` and three
# `settings` calls — took 1.16-3.17 s over 13 green main runs of ci.yml
# (2026-10-28..12-06, e.g. job 145887886951: 2.87 s).
readonly ADB_SECS="${HAVEN_APP_EGRESS_ADB_SECS:-8}"
# How long adbd may take to come back as root after `adb root`.
readonly ROOT_WAIT_SECS="${HAVEN_APP_EGRESS_ROOT_WAIT_SECS:-12}"
# One guest batch: a `pm list packages` and ten iptables processes on a clean
# run (the self-test counts them). No lane has timed an in-guest iptables
# batch, so this is what the lane's deadline had left, not a measured multiple.
readonly GUEST_SECS="${HAVEN_APP_EGRESS_GUEST_SECS:-20}"
readonly STATE_DIR="${HAVEN_APP_EGRESS_DIR:-/tmp/haven-app-egress}"
readonly STATE_FILE="${STATE_DIR}/state"
readonly VERDICT_FILE="${STATE_DIR}/verdict"

readonly RC_OK=0
readonly RC_VIOLATION=1
readonly RC_USAGE=2
readonly RC_UNOBSERVABLE=3

readonly CLASSES="T80 T443 TCP U53 U123 U443 UDP OTHER"
readonly CHAINS="HAVEN_EG_ENTRY HAVEN_EG_JUDGE HAVEN_EG_LO HAVEN_EG_OK HAVEN_EG_DENY HAVEN_EG_T80 HAVEN_EG_T443 HAVEN_EG_TCP HAVEN_EG_U53 HAVEN_EG_U123 HAVEN_EG_U443 HAVEN_EG_UDP HAVEN_EG_OTHER HAVEN_EG_PROBE"

SELF_PATH="${BASH_SOURCE[0]}"
readonly SELF_PATH

log() { echo "[app-egress] $*"; }
err() { echo "[app-egress] $*" >&2; }

class_label() {
  case "$1" in
    T80) echo tcp/80 ;; T443) echo tcp/443 ;; TCP) echo tcp/other ;;
    U53) echo udp/53 ;; U123) echo udp/123 ;; U443) echo udp/443 ;;
    UDP) echo udp/other ;; OTHER) echo other ;;
  esac
}

gadb() { timeout "${ADB_SECS}" adb -s "${DEVICE}" "$@"; }
# One guest batch (the probe, the install, the read and removal).
gbatch() { timeout "${GUEST_SECS}" adb -s "${DEVICE}" shell "$1"; }

# allowed_ports — the ports of every HAVEN_E2E_* URL on the host alias, one per
# line, sorted; rc 2 with a reason for a URL the gate refuses or for none. A
# value may be a comma-separated list of URLs (the Blossom server list); each
# element is held to the same rule.
allowed_ports() {
  local name value url rest host port ports=""
  local -a urls
  while IFS= read -r name; do
    value="${!name}"
    [[ "${value}" =~ ^(ws|wss|http|https):// ]] || continue
    IFS=, read -r -a urls <<<"${value}"
    for url in "${urls[@]}"; do
      if [[ ! "${url}" =~ ^(ws|wss|http|https):// ]]; then
        err "ERROR: ${name} lists an element that is not a ws(s) or http(s) URL; the gate allows only a host and port the lane states."
        return "${RC_USAGE}"
      fi
      rest="${url#*://}"
      rest="${rest%%/*}"
      host="${rest%:*}"
      port="${rest##*:}"
      if [[ "${host}" == "${rest}" || ! "${port}" =~ ^[0-9]+$ ]]; then
        err "ERROR: ${name} names no explicit port; the gate allows only a port the lane states."
        return "${RC_USAGE}"
      fi
      case "${host}" in
        "${HOST_ALIAS}") ports+="${port}"$'\n' ;;
        127.0.0.1 | localhost) ;;
        *)
          err "ERROR: ${name} is not on the host alias or guest loopback; the gate allows no other host."
          return "${RC_USAGE}"
          ;;
      esac
    done
  done < <(compgen -e | grep -E '^HAVEN_E2E_[A-Z0-9_]+$' || true)
  if [[ -z "${ports}" ]]; then
    err "ERROR: no HAVEN_E2E_* URL on the host alias is set; with nothing allowed, the gate could never see the app."
    return "${RC_USAGE}"
  fi
  sort -nu <<<"${ports%$'\n'}"
}

# app_uids <listing> <package-regex-mode> — from `pm list packages -U -u`
# output: `held` prints every app-range UID held by a package other than the
# app; `app` the app's; `all` "<package> <uid>" for every app-range UID.
app_uids() {
  awk -v mode="$2" -v pkg="${PKG}" -v lo="${AID_APP_START}" -v hi="${AID_APP_END}" '
    { sub(/\r$/, "") }
    /^package:/ {
      name = $1; sub(/^package:/, "", name)
      for (i = 2; i <= NF; i++) {
        if ($i !~ /^uid:/) continue
        n = split(substr($i, 5), u, ",")
        for (j = 1; j <= n; j++) {
          if (u[j] !~ /^[0-9]+$/ || u[j] + 0 < lo || u[j] + 0 > hi) continue
          if (mode == "all") print name, u[j] + 0
          else if (mode == "app" && name == pkg) print u[j] + 0
          else if (mode == "held" && name != pkg) print u[j] + 0
        }
      }
    }' <<<"$1" | sort -u
}

# pm_refusal <guest reply> — why pm's listing failed: its exit code and a fixed
# phrase, or the class of the first platform exception it named. The rest of
# pm's text is never printed (Rule 15).
pm_refusal() {
  local said why=""
  said="$(section "$1" @pm @pm-rc)"
  case "${said}" in
    *"Can't find service"*) why="no package service" ;;
    *"Failure calling service"*) why="the call to the package service failed" ;;
    *) why="$(grep -m1 -oE '(java|android)(\.[a-z]+)+\.[A-Z][A-Za-z]*(Exception|Error)' <<<"${said}" | head -n 1 || true)" ;;
  esac
  echo "pm exit $(marker "$1" @pm-rc), ${why:-no known reason}"
}

# judged_ranges <held uids, one per line> — the app range minus them, as
# iptables owner ranges ("a-b", or "a" alone).
judged_ranges() {
  awk -v lo="${AID_APP_START}" -v hi="${AID_APP_END}" '
    NF { held[$1 + 0] = 1 }
    END {
      start = -1
      for (u = lo; u <= hi + 1; u++) {
        if (u <= hi && !(u in held)) { if (start < 0) start = u; continue }
        if (start >= 0) { print (start == u - 1 ? start : start "-" (u - 1)); start = -1 }
      }
    }' <<<"$1"
}

# restore_rules <family> <ranges> <ports> — the iptables-restore input.
restore_rules() {
  local fam="$1" ranges="$2" ports="$3" c r p
  echo '*filter'
  # Declaring the probe chain flushes it (--noflush), so the -X below removes
  # it in the same commit.
  for c in ${CHAINS}; do echo ":${c} - [0:0]"; done
  for r in ${ranges}; do echo "-A HAVEN_EG_ENTRY -m owner --uid-owner ${r} -j HAVEN_EG_JUDGE"; done
  # A jump to an empty chain counts and comes back; the RETURN after it ends
  # the packet's walk, so each judged packet lands in exactly one counter.
  echo "-A HAVEN_EG_JUDGE -o lo -j HAVEN_EG_LO"
  echo "-A HAVEN_EG_JUDGE -o lo -j RETURN"
  if [[ "${fam}" == iptables ]]; then
    for p in ${ports}; do
      echo "-A HAVEN_EG_JUDGE -d ${HOST_ALIAS}/32 -p tcp --dport ${p} -j HAVEN_EG_OK"
      echo "-A HAVEN_EG_JUDGE -d ${HOST_ALIAS}/32 -p tcp --dport ${p} -j RETURN"
    done
  fi
  echo "-A HAVEN_EG_JUDGE -j HAVEN_EG_DENY"
  local match
  for c in T80:'-p tcp --dport 80' T443:'-p tcp --dport 443' TCP:'-p tcp' \
           U53:'-p udp --dport 53' U123:'-p udp --dport 123' U443:'-p udp --dport 443' UDP:'-p udp'; do
    match="${c#*:}"
    echo "-A HAVEN_EG_DENY ${match} -j HAVEN_EG_${c%%:*}"
    echo "-A HAVEN_EG_DENY ${match} -j RETURN"
  done
  echo "-A HAVEN_EG_DENY -j HAVEN_EG_OTHER"
  echo "-X HAVEN_EG_PROBE"
  echo "-I OUTPUT 1 -j HAVEN_EG_ENTRY"
  echo 'COMMIT'
}

# teardown_rules — the iptables-restore input that removes every gate chain,
# present or not: declaring a chain creates it or, under --noflush, flushes
# it, so every -X after the declarations finds an empty, unreferenced chain.
teardown_rules() {
  local c
  echo '*filter'
  for c in ${CHAINS}; do echo ":${c} - [0:0]"; done
  for c in ${CHAINS}; do echo "-X ${c}"; done
  echo 'COMMIT'
}

# The guest-side removal, run by collect (and by collect after a failed arm).
# The jump goes first, in fixed passes: a chain OUTPUT still jumps to cannot
# be deleted. Four iptables processes per family on a clean run.
guest_teardown() {
  local line
  printf 'for t in iptables ip6tables; do\n'
  printf '  for i in 1 2 3 4; do $t -w -D OUTPUT -j HAVEN_EG_ENTRY 2>/dev/null || break; done\n'
  printf '  printf %s' "'%s\\n'"
  while IFS= read -r line; do printf " '%s'" "${line}"; done < <(teardown_rules)
  printf ' | $t-restore -w --noflush 2>/dev/null\n'
  printf '  if $t -w -n -L HAVEN_EG_ENTRY >/dev/null 2>&1; then echo "@left $t"; fi\n'
  printf 'done\n'
}

guest_probe() {
  cat <<'EOF'
echo "@uid $(id -u)"
for t in iptables ip6tables iptables-restore ip6tables-restore; do
  if command -v "$t" >/dev/null 2>&1; then echo "@have $t"; fi
done
echo "@pm"
pm list packages -U -u 2>&1
echo "@pm-rc $?"
echo "@end"
EOF
}

# Five iptables processes per family: the chain and owner-match probes (the
# probe chain is removed by the rule set's own commit), the rule set, and the
# two read-backs. No teardown first: the AVD is fresh and armed once, and a
# leftover from an earlier arm fails the probe or the read-back (rc 3).
guest_install() {
  local ranges="$1" ports="$2" fam line
  cat <<EOF
for t in iptables ip6tables; do
  \$t -w -N HAVEN_EG_PROBE 2>/dev/null; echo "@chain \$t \$?"
  \$t -w -A HAVEN_EG_PROBE -m owner --uid-owner ${AID_APP_END} 2>/dev/null; echo "@owner \$t \$?"
done
EOF
  for fam in iptables ip6tables; do
    printf 'printf %s' "'%s\\n'"
    while IFS= read -r line; do printf " '%s'" "${line}"; done < <(restore_rules "${fam}" "${ranges}" "${ports}")
    printf ' | %s-restore -w --noflush 2>/dev/null; echo "@restore %s $?"\n' "${fam}" "${fam}"
  done
  cat <<'EOF'
for t in iptables ip6tables; do
  echo "@S $t"; $t -w -S OUTPUT 2>/dev/null; echo "@S-rc $t $?"
  echo "@E $t"; $t -w -S HAVEN_EG_ENTRY 2>/dev/null; echo "@E-rc $t $?"
done
echo "@end"
EOF
}

guest_collect() {
  cat <<'EOF'
echo "@uid $(id -u)"
for t in iptables ip6tables; do echo "@L $t"; $t -w -nvxL 2>/dev/null; echo "@L-rc $t $?"; done
echo "@pm"
pm list packages -U -u 2>&1
echo "@pm-rc $?"
EOF
  guest_teardown
  echo 'echo "@end"'
}

# section <out> <open-marker> <close-marker-prefix> — the lines between them.
section() {
  awk -v from="$2" -v upto="$3" '
    { sub(/\r$/, "") }
    $0 == from { on = 1; next }
    on && index($0, upto) == 1 { exit }
    on { print }' <<<"$1"
}

# marker <out> <prefix> — the value after "<prefix> " on its line, or nothing.
marker() {
  awk -v p="$2 " '{ sub(/\r$/, "") } index($0, p) == 1 { print substr($0, length(p) + 1); exit }' <<<"$1"
}

ended() { [[ "$(tr -d '\r' <<<"$1" | tail -n 1)" == "@end" ]]; }

become_root() {
  gadb root >/dev/null 2>&1 || true
  local deadline=$(( SECONDS + ROOT_WAIT_SECS ))
  ROOT_UID=""
  while (( SECONDS < deadline )); do
    ROOT_UID="$(gadb shell id -u 2>/dev/null | tr -d '\r' || true)"
    [[ "${ROOT_UID}" == 0 ]] && return 0
    sleep 1
  done
  return 1
}

write_state() {
  mkdir -p "${STATE_DIR}"
  printf '%s\n' "$@" > "${STATE_FILE}.tmp"
  mv "${STATE_FILE}.tmp" "${STATE_FILE}"
}

state_get() {
  [[ -f "${STATE_FILE}" ]] || return 0
  sed -n "s/^$1=//p" "${STATE_FILE}" | head -n 1
}

arm_failed() {
  write_state "status=failed" "reason=$1"
  err "ERROR: the app egress check could not be installed: $1. Infrastructure, not a verdict about the app: the drive still runs, and the app-egress-verdict oracle in \`Finish the lane\` will be red (rc 3)."
}

do_arm() {
  local ports out fam held app ranges n
  ports="$(allowed_ports)" || return "${RC_USAGE}"
  rm -f "${STATE_FILE}" "${VERDICT_FILE}"

  if ! become_root; then
    arm_failed "adb root was refused or adbd did not come back as root within ${ROOT_WAIT_SECS}s (last uid read: ${ROOT_UID:-none}); the image must be a userdebug one (google_apis)"
    return 0
  fi

  out="$(gbatch "$(guest_probe)" 2>/dev/null)" || true
  ended "${out}" || { arm_failed "the guest's tool and package read did not complete"; return 0; }
  [[ "$(marker "${out}" @uid)" == 0 ]] || { arm_failed "the guest shell is not root after adb root"; return 0; }
  for fam in iptables ip6tables iptables-restore ip6tables-restore; do
    grep -qxF "@have ${fam}" <<<"$(tr -d '\r' <<<"${out}")" || { arm_failed "the guest has no ${fam}"; return 0; }
  done
  [[ "$(marker "${out}" @pm-rc)" == 0 ]] || { arm_failed "the guest's package list could not be read ($(pm_refusal "${out}"))"; return 0; }
  out="$(section "${out}" @pm @pm-rc)"
  held="$(app_uids "${out}" held)"
  app="$(app_uids "${out}" app)"
  if [[ -z "${held}" ]] || ! grep -qE '^package:android uid:' <<<"$(tr -d '\r' <<<"${out}")"; then
    arm_failed "the package UIDs could not be resolved (pm list packages -U named no app UID, or not the framework's), so the app cannot be told from the image's own apps"
    return 0
  fi
  ranges="$(judged_ranges "${held}")"
  n="$(grep -c . <<<"${ranges}")"

  out="$(gbatch "$(guest_install "${ranges}" "${ports}")" 2>/dev/null)" || true
  ended "${out}" || { arm_failed "the guest's rule install did not complete"; return 0; }
  local s
  for fam in iptables ip6tables; do
    [[ "$(marker "${out}" "@chain ${fam}")" == 0 ]] || { arm_failed "${fam} refused to create a chain (or one was left by an earlier arm)"; return 0; }
    [[ "$(marker "${out}" "@owner ${fam}")" == 0 ]] || { arm_failed "${fam} has no owner match (-m owner --uid-owner)"; return 0; }
    [[ "$(marker "${out}" "@restore ${fam}")" == 0 ]] || { arm_failed "${fam}-restore refused the gate's rule set"; return 0; }
    s="$(section "${out}" "@S ${fam}" "@S-rc ${fam}")"
    if [[ "$(grep -m1 '^-A OUTPUT ' <<<"${s}" || true)" != "-A OUTPUT -j HAVEN_EG_ENTRY" \
          || "$(grep -cx -- '-A OUTPUT -j HAVEN_EG_ENTRY' <<<"${s}" || true)" != 1 ]]; then
      arm_failed "${fam}'s OUTPUT chain does not start with the gate's one jump after the install"
      return 0
    fi
    if [[ "$(section "${out}" "@E ${fam}" "@E-rc ${fam}" | grep -cE -- '^-A HAVEN_EG_ENTRY -m owner --uid-owner [0-9-]+ -j HAVEN_EG_JUDGE$' || true)" != "${n}" ]]; then
      arm_failed "${fam}'s read-back does not hold the ${n} owner rule(s) installed"
      return 0
    fi
  done

  write_state "status=armed" "held=$(tr '\n' ' ' <<<"${held}")" "ports=$(tr '\n' ' ' <<<"${ports}")"
  log "armed on IPv4 and IPv6: judging every app UID no package held before this point" \
      "($([[ -n "${app}" ]] && echo 'the app was installed and is judged' || echo 'the app was not installed yet'));" \
      "allowed: guest loopback, and TCP to the host alias on port(s) ${ports//$'\n'/ }"
}

# counters <out> <family> — "<target> <packets>" for the gate's targets, plus
# "HOOK_FIRST <0|1>": whether OUTPUT's first rule is still the gate's jump.
counters() {
  awk -v fam="$2" '
    { sub(/\r$/, "") }
    $1 == "@L" && $2 == fam { on = 1; next }
    $1 == "@L-rc" && $2 == fam { on = 0; next }
    !on { next }
    $1 == "Chain" { chain = $2; first = (chain == "OUTPUT"); next }
    $1 ~ /^[0-9]+$/ && NF >= 3 {
      if (first) { hook = ($3 == "HAVEN_EG_ENTRY"); first = 0 }
      if ($3 ~ /^HAVEN_EG_/) sum[$3] += $1
    }
    END {
      print "HOOK_FIRST", hook + 0
      for (t in sum) print t, sum[t]
    }' <<<"$1"
}

write_verdict() {
  mkdir -p "${STATE_DIR}"
  printf 'rc=%s\nreason=%s\n' "$1" "$2" > "${VERDICT_FILE}.tmp"
  mv "${VERDICT_FILE}.tmp" "${VERDICT_FILE}"
}

# judge — read the guest once, tear the gate down, and write the verdict.
judge() {
  local status reason out fam c v held listing pkg uid foreign=0 app_held=0 app_judged=0
  local deny_total=0 ok4=0 detail="" moved="" bad=""
  local script=""
  status="$(state_get status)"
  case "${status}" in
    armed) script="$(guest_collect)" ;;
    # An arm that failed part way may have left chains or the probe behind.
    failed) script="$(guest_teardown)"$'\necho "@end"' ;;
  esac
  out=""
  [[ -z "${script}" ]] || out="$(gbatch "${script}" 2>/dev/null)" || true
  if [[ "${status}" != armed ]]; then
    reason="$(state_get reason)"
    write_verdict "${RC_UNOBSERVABLE}" "the check was never installed: ${reason:-arm did not run (an earlier command in the drive step failed)}"
    return 0
  fi
  if ! ended "${out}"; then
    write_verdict "${RC_UNOBSERVABLE}" "the counters could not be read: the guest read did not complete"
    return 0
  fi
  if [[ "$(marker "${out}" @uid)" != 0 ]]; then
    write_verdict "${RC_UNOBSERVABLE}" "the counters could not be read: the guest shell is no longer root"
    return 0
  fi
  grep -q '^@left ' <<<"$(tr -d '\r' <<<"${out}")" \
    && err "WARN: the gate's chains could not all be removed from the guest (the emulator is discarded with the step)."

  declare -A n=()
  for fam in iptables ip6tables; do
    if [[ "$(marker "${out}" "@L-rc ${fam}")" != 0 ]]; then
      write_verdict "${RC_UNOBSERVABLE}" "the counters could not be read: ${fam} -L failed"
      return 0
    fi
    while read -r c v; do n["${fam}:${c}"]="${v}"; done < <(counters "${out}" "${fam}")
    local judged="${n[${fam}:HAVEN_EG_JUDGE]:-}" lo="${n[${fam}:HAVEN_EG_LO]:-0}" ok="${n[${fam}:HAVEN_EG_OK]:-0}"
    local deny="${n[${fam}:HAVEN_EG_DENY]:-}" sum=0
    if [[ -z "${judged}" || -z "${deny}" || -z "${n[${fam}:HAVEN_EG_ENTRY]:-}" ]]; then
      write_verdict "${RC_UNOBSERVABLE}" "the counters could not be read: ${fam}'s listing lacks the gate's chains"
      return 0
    fi
    for c in ${CLASSES}; do sum=$(( sum + ${n[${fam}:HAVEN_EG_${c}]:-0} )); done
    if (( judged != lo + ok + deny || deny != sum )); then
      write_verdict "${RC_UNOBSERVABLE}" "the counters could not be read: ${fam}'s do not balance (judged ${judged} != loopback ${lo} + allowed ${ok} + elsewhere ${deny}, or elsewhere != its classes ${sum})"
      return 0
    fi
    [[ "${n[${fam}:HOOK_FIRST]}" == 1 ]] || moved+="${moved:+ and }${fam}"
    deny_total=$(( deny_total + deny ))
    [[ "${fam}" != iptables ]] || ok4="${ok}"
    for c in ${CLASSES}; do
      v="${n[${fam}:HAVEN_EG_${c}]:-0}"
      (( v == 0 )) || detail+="${detail:+, }$([[ "${fam}" == iptables ]] && echo v4 || echo v6) $(class_label "${c}") ${v}"
    done
  done

  if [[ "$(marker "${out}" @pm-rc)" != 0 ]]; then
    write_verdict "${RC_UNOBSERVABLE}" "the package list could not be read ($(pm_refusal "${out}")), so the judged UIDs cannot be attributed to the app"
    return 0
  fi
  held=" $(state_get held) "
  listing="$(section "${out}" @pm @pm-rc)"
  while read -r pkg uid; do
    [[ -n "${pkg}" ]] || continue
    if [[ "${held}" == *" ${uid} "* ]]; then
      [[ "${pkg}" != "${PKG}" ]] || app_held=1
    elif [[ "${pkg}" == "${PKG}" ]]; then
      app_judged=1
    else
      foreign=$(( foreign + 1 ))
    fi
  done < <(app_uids "${listing}" all)
  (( foreign == 0 )) || bad="${foreign} package(s) other than the app hold a UID the check judged, so the counts cannot be called the app's"
  (( app_held == 0 || app_judged == 1 )) || bad="the app holds a UID another package held when the check armed, so it was never judged"

  if [[ -n "${bad}" ]]; then
    write_verdict "${RC_UNOBSERVABLE}" "${bad}${detail:+ (counted elsewhere: ${detail})}"
  elif (( deny_total > 0 )); then
    write_verdict "${RC_VIOLATION}" "the app sent ${deny_total} packet(s) to destinations outside the lane's own endpoints: ${detail}. Destinations are not recorded (Rule 15); reproduce with the same build and read the guest's own logs for what dialled"
  elif [[ -n "${moved}" ]]; then
    write_verdict "${RC_UNOBSERVABLE}" "the gate's jump was no longer first in ${moved}'s OUTPUT at the end, so something may have decided packets before it"
  elif (( ok4 == 0 )); then
    write_verdict "${RC_UNOBSERVABLE}" "the check saw none of the app's traffic to the lane's own relays, so its silence proves nothing (did the drive reach the app?)"
  else
    write_verdict "${RC_OK}" "the app's ${ok4} packet(s) off the guest reached only the lane's own endpoints, on IPv4 and IPv6"
  fi
}

# print_verdict [annotate] — the verdict file as one line; `annotate` makes a
# red one a workflow error, which only the verdict step does.
print_verdict() {
  local rc reason mark=""
  rc="$(sed -n 's/^rc=//p' "${VERDICT_FILE}" | head -n 1)"
  reason="$(sed -n 's/^reason=//p' "${VERDICT_FILE}" | head -n 1)"
  [[ "${1:-}" != annotate ]] || mark="::error::"
  case "${rc}" in
    0) log "clean: ${reason}." ;;
    1) echo "${mark}app egress: ${reason}." ;;
    *) rc="${RC_UNOBSERVABLE}"
       echo "${mark}app egress check could not be installed or read: ${reason}. Infrastructure, not a verdict about the app: this run proves nothing about egress." ;;
  esac
  return "${rc}"
}

do_collect() {
  local drive_rc="${HAVEN_DRIVE_RC:-}"
  if [[ ! "${drive_rc}" =~ ^[0-9]+$ ]]; then
    err "ERROR: collect needs HAVEN_DRIVE_RC, the drive's exit code, to pass through."
    return "${RC_USAGE}"
  fi
  judge
  print_verdict || true
  return "${drive_rc}"
}

do_verdict() {
  if [[ ! -f "${VERDICT_FILE}" ]]; then
    case "$(state_get status)" in
      armed) write_verdict "${RC_UNOBSERVABLE}" "no verdict was written: the gate armed, but the drive step ended before the counters were read (its deadline, or a cancelled step)" ;;
      failed) write_verdict "${RC_UNOBSERVABLE}" "the check was never installed: $(state_get reason); and the drive step ended before collect ran" ;;
      *) write_verdict "${RC_UNOBSERVABLE}" "the gate was never armed: the drive step did not start (an earlier step failed or the emulator never booted) or ended before arm, so there are no counters to read" ;;
    esac
  fi
  local rc=0
  print_verdict annotate || rc=$?
  if [[ -n "${GITHUB_STEP_SUMMARY:-}" ]]; then
    echo "App egress (in-guest, app UID): rc ${rc} — $(sed -n 's/^reason=//p' "${VERDICT_FILE}" | head -n 1)" >> "${GITHUB_STEP_SUMMARY}"
  fi
  return "${rc}"
}

# ---------------------------------------------------------------------------
# --self-test: a fake `adb` runs each guest script under `sh -c`, as adbd does,
# with fake id/pm/iptables answering from files; nothing touches a device or
# this machine's firewall.
# ---------------------------------------------------------------------------
self_test() {
  local tmp fail=0
  SELF_TMP="$(mktemp -d)"
  trap 'rm -rf "${SELF_TMP}"' EXIT
  tmp="${SELF_TMP}"
  local fb="${tmp}/bin" gb="${tmp}/guest"
  mkdir -p "${fb}" "${gb}"

  cat > "${fb}/adb" <<'EOF'
#!/usr/bin/env bash
[[ "$1" == -s ]] && shift 2
case "$1" in
  root) [[ -f "${FAKE}/root-refused" ]] && { echo "adbd cannot run as root in production builds"; exit 1; }
        echo "restarting adbd as root"; exit 0 ;;
  # The guest PATH never reaches this machine's own iptables (sbin).
  shell) shift; PATH="${FAKE_GUEST}:/usr/bin:/bin" exec sh -c "$*" ;;
esac
exit 1
EOF
  cat > "${gb}/id" <<'EOF'
#!/bin/sh
if [ -f "${FAKE}/root-refused" ]; then echo 2000; else echo 0; fi
EOF
  cat > "${gb}/pm" <<'EOF'
#!/bin/sh
[ -f "${FAKE}/pm-refuses" ] && { cat "${FAKE}/pm-refuses" >&2; exit 255; }
[ -f "${FAKE}/pm-warns" ] && cat "${FAKE}/pm-warns" >&2
cat "${FAKE}/pm.out"
EOF
  # iptables: -N/-A probes, -S read-back from what restore installed, -nvxL
  # from a per-family fixture, the jump deleted once; every call logged.
  cat > "${gb}/iptables" <<'EOF'
#!/bin/sh
fam="$(basename "$0")"
args="$*"
echo "${fam} ${args}" >> "${FAKE}/calls"
case "${args}" in
  *"-D OUTPUT -j HAVEN_EG_ENTRY"*) [ -f "${FAKE}/restored-${fam}" ] && [ ! -f "${FAKE}/dropped-${fam}" ] \
                                    && { : > "${FAKE}/dropped-${fam}"; exit 0; }; exit 1 ;;
  *"-N HAVEN_EG_PROBE"*) [ -f "${FAKE}/no-chain-${fam}" ] && exit 1; exit 0 ;;
  *"-A HAVEN_EG_PROBE -m owner"*) [ -f "${FAKE}/no-owner-${fam}" ] && { echo "Couldn't load match 'owner'" >&2; exit 2; }; exit 0 ;;
  *"-S OUTPUT"*) echo "-P OUTPUT ACCEPT"
                 [ -f "${FAKE}/restored-${fam}" ] && [ ! -f "${FAKE}/hook-not-first-${fam}" ] && echo "-A OUTPUT -j HAVEN_EG_ENTRY"
                 echo "-A OUTPUT -j oem_out"; exit 0 ;;
  *"-S HAVEN_EG_ENTRY"*) grep '^-A HAVEN_EG_ENTRY ' "${FAKE}/restored-${fam}" 2>/dev/null; exit 0 ;;
  *"-nvxL"*) [ -f "${FAKE}/L-fail" ] && exit 1; cat "${FAKE}/L.${fam}"; exit 0 ;;
  *"-L HAVEN_EG_ENTRY"*) exit 1 ;;
esac
exit 0
EOF
  cp "${gb}/iptables" "${gb}/ip6tables"
  cat > "${gb}/iptables-restore" <<'EOF'
#!/bin/sh
fam="$(basename "$0" -restore)"
echo "${fam}-restore $*" >> "${FAKE}/calls"
in="$(cat)"
case "${in}" in
  *"-X HAVEN_EG_ENTRY"*) printf '%s\n' "${in}" > "${FAKE}/teardown-${fam}" ;;
  *) printf '%s\n' "${in}" > "${FAKE}/restored-${fam}" ;;
esac
[ -f "${FAKE}/restore-fails-${fam}" ] && exit 1
exit 0
EOF
  cp "${gb}/iptables-restore" "${gb}/ip6tables-restore"
  chmod +x "${fb}/adb" "${gb}"/*

  local real_path="${PATH}"
  # One case: a fresh fake device, the lane's env, arm, collect, verdict.
  # fixture <dir> <family> <judged> <lo> <ok> <hook-first 0|1> [CLASS=n ...]
  fixture() {
    local d="$1" fam="$2" judged="$3" lo="$4" ok="$5" hook="$6" deny=0 kv
    shift 6
    local -A cls=()
    for kv in "$@"; do cls["${kv%%=*}"]="${kv#*=}"; deny=$(( deny + ${kv#*=} )); done
    {
      echo "Chain INPUT (policy ACCEPT 0 packets, 0 bytes)"
      echo "    pkts      bytes target     prot opt in     out     source               destination"
      echo "      40     2400 bw_INPUT   0    --  *      *       0.0.0.0/0            0.0.0.0/0"
      echo ""
      echo "Chain OUTPUT (policy ACCEPT 0 packets, 0 bytes)"
      echo "    pkts      bytes target     prot opt in     out     source               destination"
      if [[ "${hook}" == 1 ]]; then
        echo "     900    54000 HAVEN_EG_ENTRY  0    --  *      *       0.0.0.0/0            0.0.0.0/0"
        echo "     900    54000 oem_out    0    --  *      *       0.0.0.0/0            0.0.0.0/0"
      else
        echo "     900    54000 oem_out    0    --  *      *       0.0.0.0/0            0.0.0.0/0"
        echo "     900    54000 HAVEN_EG_ENTRY  0    --  *      *       0.0.0.0/0            0.0.0.0/0"
      fi
      # A planted destination on a netd rule: must never reach any output.
      echo "       7      420 RETURN     6    --  *      *       0.0.0.0/0            203.0.113.77         tcp dpt:443"
      echo ""
      echo "Chain HAVEN_EG_ENTRY (1 references)"
      echo "    pkts      bytes target     prot opt in     out     source               destination"
      echo "       0        0 HAVEN_EG_JUDGE  0    --  *      *       0.0.0.0/0            0.0.0.0/0            owner UID match 10140"
      echo "  ${judged}    99999 HAVEN_EG_JUDGE  0    --  *      *       0.0.0.0/0            0.0.0.0/0            owner UID match 10200-19999"
      echo ""
      echo "Chain HAVEN_EG_JUDGE (2 references)"
      echo "    pkts      bytes target     prot opt in     out     source               destination"
      echo "  ${lo}     100 HAVEN_EG_LO  0    --  *      lo      0.0.0.0/0            0.0.0.0/0"
      echo "  ${lo}     100 RETURN     0    --  *      lo      0.0.0.0/0            0.0.0.0/0"
      echo "  ${ok}     100 HAVEN_EG_OK  6    --  *      *       0.0.0.0/0            10.0.2.2             tcp dpt:7788"
      echo "  ${ok}     100 RETURN     6    --  *      *       0.0.0.0/0            10.0.2.2             tcp dpt:7788"
      echo "  ${deny}     100 HAVEN_EG_DENY  0    --  *      *       0.0.0.0/0            0.0.0.0/0"
      echo ""
      echo "Chain HAVEN_EG_DENY (1 references)"
      echo "    pkts      bytes target     prot opt in     out     source               destination"
      local c
      for c in ${CLASSES}; do
        echo "  ${cls[${c}]:-0}     100 HAVEN_EG_${c}  0    --  *      *       0.0.0.0/0            0.0.0.0/0"
      done
    } > "${d}/L.${fam}"
  }
  # run_case <label> <want-rc> <want-regex> <setup-fn> [env...] — arm, collect
  # (whose rc must be the drive rc, 5), verdict.
  run_case() {
    local label="$1" want="$2" re="$3" setup="$4" d out rc crc
    shift 4
    d="${tmp}/case-${label// /-}"
    mkdir -p "${d}"
    cat > "${d}/pm.out" <<'PM'
package:android uid:1000
package:com.android.shell uid:2000
package:com.google.android.gms uid:10120
package:com.example.planted.vendor uid:10121,1010121
package:com.android.webview uid:10140
PM
    fixture "${d}" iptables 50 10 40 1
    fixture "${d}" ip6tables 3 3 0 1
    "${setup}" "${d}"
    rc=0
    out="$(
      env -i PATH="${fb}:${real_path}" FAKE="${d}" FAKE_GUEST="${gb}" HOME="${tmp}" \
        HAVEN_APP_EGRESS_DIR="${d}/state" HAVEN_APP_EGRESS_ROOT_WAIT_SECS=1 \
        HAVEN_E2E_RELAY=ws://10.0.2.2:7788 HAVEN_E2E_LOCATION_RELAY=ws://10.0.2.2:7789 \
        HAVEN_E2E_NO_BACKGROUND=true "$@" \
        bash -c '
          bash "$0" arm || exit "$?"
          [ -f "${FAKE}/after-arm" ] && . "${FAKE}/after-arm"
          HAVEN_DRIVE_RC=5 bash "$0" collect; c=$?
          [ "$c" = 5 ] || { echo "COLLECT-RC $c"; exit 99; }
          bash "$0" verdict' "${SELF_PATH}" 2>&1
    )" || rc=$?
    if [[ "${rc}" != "${want}" ]] || ! grep -qE -- "${re}" <<<"${out}"; then
      echo "SELF-TEST FAIL (${label}): wanted rc ${want} and /${re}/, got rc ${rc}:" >&2
      sed 's/^/    | /' <<<"${out}" >&2
      fail=1
      return 0
    fi
    # Rule 15: nothing the guest listed is ever printed.
    if grep -qE '203\.0\.113\.77|planted|10120|10121' <<<"${out}$(cat "${d}/state/verdict" 2>/dev/null)"; then
      echo "SELF-TEST FAIL (${label}): a destination, package or UID from the guest reached the output" >&2
      fail=1
    fi
    LAST_DIR="${d}"
  }

  nothing() { :; }
  run_case "clean" 0 'clean: the app.s 40 packet' nothing
  # The whole rule set, verbatim: held UIDs (the app's excepted) are never
  # judged; only loopback and the lane's ports on the host alias, over IPv4,
  # are allowed; every other packet lands in one class; the jump heads OUTPUT.
  local judged_head allowed4 classes_tail
  judged_head='*filter
:HAVEN_EG_ENTRY - [0:0]
:HAVEN_EG_JUDGE - [0:0]
:HAVEN_EG_LO - [0:0]
:HAVEN_EG_OK - [0:0]
:HAVEN_EG_DENY - [0:0]
:HAVEN_EG_T80 - [0:0]
:HAVEN_EG_T443 - [0:0]
:HAVEN_EG_TCP - [0:0]
:HAVEN_EG_U53 - [0:0]
:HAVEN_EG_U123 - [0:0]
:HAVEN_EG_U443 - [0:0]
:HAVEN_EG_UDP - [0:0]
:HAVEN_EG_OTHER - [0:0]
:HAVEN_EG_PROBE - [0:0]
-A HAVEN_EG_ENTRY -m owner --uid-owner 10000-10119 -j HAVEN_EG_JUDGE
-A HAVEN_EG_ENTRY -m owner --uid-owner 10122-10139 -j HAVEN_EG_JUDGE
-A HAVEN_EG_ENTRY -m owner --uid-owner 10141-19999 -j HAVEN_EG_JUDGE
-A HAVEN_EG_JUDGE -o lo -j HAVEN_EG_LO
-A HAVEN_EG_JUDGE -o lo -j RETURN'
  allowed4='
-A HAVEN_EG_JUDGE -d 10.0.2.2/32 -p tcp --dport 7788 -j HAVEN_EG_OK
-A HAVEN_EG_JUDGE -d 10.0.2.2/32 -p tcp --dport 7788 -j RETURN
-A HAVEN_EG_JUDGE -d 10.0.2.2/32 -p tcp --dport 7789 -j HAVEN_EG_OK
-A HAVEN_EG_JUDGE -d 10.0.2.2/32 -p tcp --dport 7789 -j RETURN'
  classes_tail='
-A HAVEN_EG_JUDGE -j HAVEN_EG_DENY
-A HAVEN_EG_DENY -p tcp --dport 80 -j HAVEN_EG_T80
-A HAVEN_EG_DENY -p tcp --dport 80 -j RETURN
-A HAVEN_EG_DENY -p tcp --dport 443 -j HAVEN_EG_T443
-A HAVEN_EG_DENY -p tcp --dport 443 -j RETURN
-A HAVEN_EG_DENY -p tcp -j HAVEN_EG_TCP
-A HAVEN_EG_DENY -p tcp -j RETURN
-A HAVEN_EG_DENY -p udp --dport 53 -j HAVEN_EG_U53
-A HAVEN_EG_DENY -p udp --dport 53 -j RETURN
-A HAVEN_EG_DENY -p udp --dport 123 -j HAVEN_EG_U123
-A HAVEN_EG_DENY -p udp --dport 123 -j RETURN
-A HAVEN_EG_DENY -p udp --dport 443 -j HAVEN_EG_U443
-A HAVEN_EG_DENY -p udp --dport 443 -j RETURN
-A HAVEN_EG_DENY -p udp -j HAVEN_EG_UDP
-A HAVEN_EG_DENY -p udp -j RETURN
-A HAVEN_EG_DENY -j HAVEN_EG_OTHER
-X HAVEN_EG_PROBE
-I OUTPUT 1 -j HAVEN_EG_ENTRY
COMMIT'
  if [[ "$(cat "${LAST_DIR}/restored-iptables")" != "${judged_head}${allowed4}${classes_tail}" \
     || "$(cat "${LAST_DIR}/restored-ip6tables")" != "${judged_head}${classes_tail}" ]]; then
    echo "SELF-TEST FAIL (rule set): the restored rules are not the judged ranges, the lane's ports and the head-of-OUTPUT jump" >&2
    fail=1
  fi
  # The removal: the jump deleted, then one commit that empties and deletes
  # every gate chain, on both families.
  local want_td="*filter" ch
  for ch in ENTRY JUDGE LO OK DENY T80 T443 TCP U53 U123 U443 UDP OTHER PROBE; do want_td+=$'\n'":HAVEN_EG_${ch} - [0:0]"; done
  for ch in ENTRY JUDGE LO OK DENY T80 T443 TCP U53 U123 U443 UDP OTHER PROBE; do want_td+=$'\n'"-X HAVEN_EG_${ch}"; done
  want_td+=$'\n'"COMMIT"
  if [[ "$(cat "${LAST_DIR}/teardown-iptables")" != "${want_td}" \
     || "$(cat "${LAST_DIR}/teardown-ip6tables")" != "${want_td}" \
     || ! -f "${LAST_DIR}/dropped-iptables" || ! -f "${LAST_DIR}/dropped-ip6tables" ]]; then
    echo "SELF-TEST FAIL (removal): collect did not delete the jump and every gate chain on both families" >&2
    fail=1
  fi
  # The cost on a clean run, in iptables processes: arm five per family (two
  # probes, the rule set, two read-backs), collect five (the counters, the jump
  # deleted and not found again, the removal, the check that it is gone).
  local arm_calls all_calls
  all_calls="$(grep -c . "${LAST_DIR}/calls")"
  arm_calls="$(grep -n -m1 -- '-nvxL' "${LAST_DIR}/calls" | cut -d: -f1)"
  arm_calls=$(( ${arm_calls:-0} - 1 ))
  if [[ "${arm_calls}" != 10 || "$(( all_calls - arm_calls ))" != 10 ]]; then
    echo "SELF-TEST FAIL (cost): wanted 10 iptables processes at arm and 10 at collect, got ${arm_calls} and $(( all_calls - arm_calls ))" >&2
    fail=1
  fi

  v4_443() { fixture "$1" iptables 53 10 40 1 T443=3; }
  run_case "v4 violation" 1 'sent 3 packet.* v4 tcp/443 3\.' v4_443
  v6_udp() { fixture "$1" ip6tables 4 3 0 1 UDP=1; }
  run_case "v6 violation" 1 'sent 1 packet.* v6 udp/other 1\.' v6_udp
  refused() { : > "$1/root-refused"; }
  run_case "adb root refused" 3 'could not be installed or read: the check was never installed: adb root was refused' refused
  no_owner() { : > "$1/no-owner-ip6tables"; }
  run_case "owner match missing" 3 'never installed: ip6tables has no owner match' no_owner
  no_chain() { : > "$1/no-chain-iptables"; }
  run_case "chain refused" 3 'never installed: iptables refused to create a chain' no_chain
  restore_fails() { : > "$1/restore-fails-iptables"; }
  run_case "restore refused" 3 'never installed: iptables-restore refused' restore_fails
  # What a failed arm left (the probe chain) is removed by collect all the same.
  if [[ ! -f "${LAST_DIR}/teardown-iptables" || ! -f "${LAST_DIR}/teardown-ip6tables" ]]; then
    echo "SELF-TEST FAIL (failed arm): collect did not remove what the failed arm left" >&2
    fail=1
  fi
  no_tool() { mv "${gb}/ip6tables-restore" "${tmp}/hidden"; }
  run_case "no ip6tables-restore" 3 'never installed: the guest has no ip6tables-restore' no_tool
  mv "${tmp}/hidden" "${gb}/ip6tables-restore"
  l_fails() { echo ': > "${FAKE}/L-fail"' > "$1/after-arm"; }
  run_case "counters unreadable" 3 'counters could not be read: iptables -L failed' l_fails
  unbalanced() { fixture "$1" iptables 51 10 40 1; }
  run_case "counters unbalanced" 3 "counters could not be read: iptables's do not balance" unbalanced
  no_uids() { printf 'package:android\npackage:com.google.android.gms\n' > "$1/pm.out"; }
  run_case "uid not resolvable" 3 'package UIDs could not be resolved' no_uids
  # pm's own words carry a package and a UID here: only the exception's class
  # may be printed (run_case refuses the rest).
  pm_throws() { printf '%s\n' "Exception occurred while executing 'list':" 'java.lang.RuntimeException: android.os.DeadSystemException: com.example.planted.vendor 10121' > "$1/pm-refuses"; }
  run_case "pm throws" 3 "package list could not be read \(pm exit 255, java\.lang\.RuntimeException\)\. Infra" pm_throws
  pm_warns() { echo 'WARNING: com.example.planted.vendor uid:10199' > "$1/pm-warns"; }
  run_case "pm warns and lists" 0 'clean: the app.s 40 packet' pm_warns
  if [[ "$(cat "${LAST_DIR}/restored-iptables")" != "${judged_head}${allowed4}${classes_tail}" ]]; then
    echo "SELF-TEST FAIL (pm warns and lists): a line that is no package row changed the judged UIDs" >&2
    fail=1
  fi
  no_service() { echo "cmd: Can't find service: package" > "$1/pm-refuses"; }
  run_case "no package service" 3 'could not be read \(pm exit 255, no package service\)' no_service
  call_fails() { echo 'cmd: Failure calling service package: Failed transaction (2147483646)' > "$1/pm-refuses"; }
  run_case "package service call fails" 3 'could not be read \(pm exit 255, the call to the package service failed\)' call_fails
  pm_odd() { echo 'Error: com.example.planted.vendor' > "$1/pm-refuses"; }
  run_case "pm refuses unexplained" 3 'could not be read \(pm exit 255, no known reason\)' pm_odd
  late() { echo 'cp "${FAKE}/refuse-late" "${FAKE}/pm-refuses"' > "$1/after-arm"; echo "cmd: Can't find service: package" > "$1/refuse-late"; }
  run_case "pm refuses at collect" 3 'could not be read \(pm exit 255, no package service\), so the judged UIDs' late
  # Installed at arm (its UID judged), reinstalled under another: both judged.
  reinstalled() {
    printf 'package:%s uid:10190\n' "${PKG}" >> "$1/pm.out"
    printf 'sed -i "s/^package:%s uid:10190$/package:%s uid:10195/" "${FAKE}/pm.out"\n' "${PKG}" "${PKG}" > "$1/after-arm"
  }
  run_case "app reinstalled mid-lane" 0 'clean:' reinstalled
  if ! grep -qx -- '-A HAVEN_EG_ENTRY -m owner --uid-owner 10141-19999 -j HAVEN_EG_JUDGE' "${LAST_DIR}/restored-iptables"; then
    echo "SELF-TEST FAIL (reinstall): the app's own UID at arm time must stay judged" >&2
    fail=1
  fi
  took_held() { printf 'sed -i "s/^package:com.android.webview uid:10140$/package:%s uid:10140/" "${FAKE}/pm.out"\n' "${PKG}" > "$1/after-arm"; }
  run_case "app on a held uid" 3 'app holds a UID another package held' took_held
  foreign() { printf 'printf "package:com.example.late uid:10300\\n" >> "${FAKE}/pm.out"\n' > "$1/after-arm"; }
  run_case "foreign package judged" 3 'other than the app hold a UID the check judged' foreign
  vacuous() { fixture "$1" iptables 10 10 0 1; }
  run_case "vacuous" 3 'saw none of the app.s traffic' vacuous
  moved() { fixture "$1" ip6tables 3 3 0 0; }
  run_case "hook moved" 3 "jump was no longer first in ip6tables" moved
  run_case "public endpoint refused" 2 'not on the host alias or guest loopback' nothing \
    HAVEN_E2E_DISCOVERY_RELAY=wss://relay.example.org:443
  run_case "endpoint without a port" 2 'names no explicit port' nothing HAVEN_E2E_DISCOVERY_RELAY=ws://10.0.2.2
  run_case "endpoint list" 0 'host alias on port\(s\) 3000 3002 7788 7789$' nothing \
    HAVEN_E2E_BLOSSOM_URLS=http://10.0.2.2:3000,http://10.0.2.2:3002
  run_case "endpoint list with a public element" 2 'BLOSSOM_URLS is not on the host alias' nothing \
    HAVEN_E2E_BLOSSOM_URLS=http://10.0.2.2:3000,https://blossom.example.org:443
  run_case "endpoint list with a bare element" 2 'BLOSSOM_URLS lists an element that is not a ws\(s\) or http\(s\) URL' nothing \
    HAVEN_E2E_BLOSSOM_URLS=http://10.0.2.2:3000,10.0.2.2:3001

  # No endpoint at all, collect without a drive rc, and no verdict file.
  local d="${tmp}/bare" rc out
  mkdir -p "${d}"
  rc=0; env -i PATH="${real_path}" HAVEN_APP_EGRESS_DIR="${d}" bash "${SELF_PATH}" arm >/dev/null 2>&1 || rc=$?
  [[ "${rc}" == 2 ]] || { echo "SELF-TEST FAIL (no endpoint): wanted rc 2, got ${rc}" >&2; fail=1; }
  rc=0; env -i PATH="${real_path}" HAVEN_APP_EGRESS_DIR="${d}" bash "${SELF_PATH}" collect >/dev/null 2>&1 || rc=$?
  [[ "${rc}" == 2 ]] || { echo "SELF-TEST FAIL (collect without HAVEN_DRIVE_RC): wanted rc 2, got ${rc}" >&2; fail=1; }
  # A verdict with no verdict file is rc 3, never clean, and says why: the
  # drive never started (nothing armed), or it ended after arm, before collect.
  rc=0; out="$(env -i PATH="${real_path}" HAVEN_APP_EGRESS_DIR="${d}" bash "${SELF_PATH}" verdict 2>&1)" || rc=$?
  if [[ "${rc}" != 3 ]] || ! grep -q 'the gate was never armed: the drive step did not start' <<<"${out}"; then
    echo "SELF-TEST FAIL (drive never started): wanted rc 3 saying the gate was never armed, got ${rc}" >&2; fail=1
  fi
  local s
  for s in armed failed; do
    rm -rf "${d}"; mkdir -p "${d}"
    printf 'status=%s\nreason=adb root was refused\n' "${s}" > "${d}/state"
    rc=0; out="$(env -i PATH="${real_path}" HAVEN_APP_EGRESS_DIR="${d}" bash "${SELF_PATH}" verdict 2>&1)" || rc=$?
    if [[ "${rc}" != 3 ]] \
       || { [[ "${s}" == armed ]] && ! grep -q 'the gate armed, but the drive step ended before the counters were read' <<<"${out}"; } \
       || { [[ "${s}" == failed ]] && ! grep -q 'never installed: adb root was refused; and the drive step ended before collect' <<<"${out}"; }; then
      echo "SELF-TEST FAIL (no verdict after a ${s} arm): wanted rc 3 naming it, got ${rc}" >&2; fail=1
    fi
  done
  rc=0; bash "${SELF_PATH}" nonsense >/dev/null 2>&1 || rc=$?
  [[ "${rc}" == 2 ]] || { echo "SELF-TEST FAIL (usage): wanted rc 2, got ${rc}" >&2; fail=1; }

  # The lanes' wiring, as `lane.sh render` writes each row: arm after the host
  # guard and before the drive, collect after it with the drive's rc, in the
  # drive step; the verdict after the wire oracles, in a step nothing before it
  # can skip and whose red skips nothing after it.
  local wf="${SELF_TMP}/lanes.yml" row order
  if ! bash "$(dirname "${SELF_PATH}")/lane.sh" render "${wf}"; then
    echo "SELF-TEST FAIL (wiring): the lanes do not render" >&2; fail=1
  fi
  for row in core-poll core-live; do
    sed -n "/^  lane-${row}:\$/,/^  [a-z]/p" "${wf}" > "${SELF_TMP}/row.yml"
    order="$(steps_order "${SELF_TMP}/row.yml")"
    if [[ "${order}" != ok ]]; then
      echo "SELF-TEST FAIL (wiring order, ${row}): ${order}" >&2
      fail=1
    fi
  done
  # The check itself: a verdict ahead of the oracles, an unconditioned step
  # after it, a verdict on success(), and a drive that never collects are each
  # refused.
  local cond="        if: \${{ !cancelled() && steps.checkout.outcome == 'success' }}"
  local drive=$'      - name: Drive\n          script: bash -c \'bash tooling/e2e/ci/setup-network-guard.sh install && bash tooling/e2e/ci/app-egress-gate.sh arm && bash tooling/e2e/ci/run-single-avd-scenario.sh a.dart=a.apk; HAVEN_DRIVE_RC=$? bash tooling/e2e/ci/app-egress-gate.sh collect\''
  local oracle=$'      - name: Oracles\n          bash tooling/e2e/ci/check-wire-journal.sh --journal j'
  local verdict=$'      - name: Verdict\n          bash tooling/e2e/ci/app-egress-gate.sh verdict'
  local later='      - name: Upload failure artifacts'
  local wo="${SELF_TMP}/order.yml"
  printf '%s\n' "${drive}" "${oracle}" "${verdict}" "${cond}" "${later}" '        if: failure()' > "${wo}"
  [[ "$(steps_order "${wo}")" == ok ]] || { echo "SELF-TEST FAIL (order check): refused a correct order" >&2; fail=1; }
  printf '%s\n' "${drive}" "${verdict}" "${cond}" "${oracle}" > "${wo}"
  [[ "$(steps_order "${wo}")" == *"must follow"* ]] || { echo "SELF-TEST FAIL (order check): passed a verdict ahead of the oracles" >&2; fail=1; }
  printf '%s\n' "${drive}" "${oracle}" "${verdict}" "${cond}" "${later}" > "${wo}"
  [[ "$(steps_order "${wo}")" == *"has no if:"* ]] || { echo "SELF-TEST FAIL (order check): passed a later step a red verdict would skip" >&2; fail=1; }
  printf '%s\n' "${drive}" "${oracle}" "${verdict}" '        if: success()' > "${wo}"
  [[ "$(steps_order "${wo}")" == *"must run on !cancelled()"* ]] || { echo "SELF-TEST FAIL (order check): passed a verdict on success()" >&2; fail=1; }
  printf '%s\n' "${drive%%; HAVEN*}'" "${oracle}" "${verdict}" "${cond}" > "${wo}"
  [[ "$(steps_order "${wo}")" == *"is missing"* ]] || { echo "SELF-TEST FAIL (order check): passed a drive that never collects" >&2; fail=1; }

  if (( fail )); then
    echo "app-egress-gate: SELF-TEST FAILED" >&2
    return 1
  fi
  echo "app-egress-gate: self-test passed (clean run; the rule set judges every app UID no other package held, the app's own included, allows the lane's ports on the host alias over IPv4 only and heads OUTPUT; a counted violation on v4 and on v6 is rc 1 with family and class and no destination, package or UID printed; adb root refused, a missing owner match, a refused chain or rule set, a missing tool, unreadable or unbalanced counters, unresolvable UIDs, the app on a held UID, a foreign package on a judged one, a moved hook and a run that never saw the app are each rc 3 with their reason; a reinstall under a new UID stays judged; a public, portless or non-URL endpoint, in a list or alone, and no endpoint are rc 2, a list on the host alias is allowed; collect removes everything with ten iptables processes, as arm installs with ten, and cleans up after a failed arm; collect passes the drive's rc through; a missing verdict is rc 3 naming a drive that never started or one that ended before collect; the lane's wiring, and the verdict step after the wire oracles with nothing after it unconditioned)."
}

# steps_order <workflow> — "ok", or what is wrong with where the verdict step
# sits among the job's steps (one job; steps at six spaces, keys at eight).
steps_order() {
  awk -v cond="if: \${{ !cancelled() && steps.checkout.outcome == 'success' }}" '
    /^      - name: / { n++; name[n] = substr($0, 15); next }
    n && /^        if: / { ifs[n] = substr($0, 9) }
    /setup-network-guard\.sh install && bash tooling\/e2e\/ci\/app-egress-gate\.sh arm && .*bash tooling\/e2e\/ci\/run-single-avd-scenario\.sh [^;\047]*; HAVEN_DRIVE_RC=[$]\? bash tooling\/e2e\/ci\/app-egress-gate\.sh collect\047$/ { drive = NR }
    /^ +bash tooling\/e2e\/ci\/check-wire-/ { oracle = NR }
    /^ +bash tooling\/e2e\/ci\/app-egress-gate\.sh verdict$/ { verdict = NR; at = n }
    END {
      if (!drive || !oracle || !verdict) { print "the drive that arms and collects, the wire oracles or the verdict is missing"; exit }
      if (verdict < drive || verdict < oracle) { print "the verdict must follow the drive and the wire oracles"; exit }
      if (ifs[at] != cond) { print "the verdict step must run on !cancelled() after a checkout, whatever failed before it"; exit }
      for (i = at + 1; i <= n; i++)
        if (!(i in ifs)) { print "step \"" name[i] "\" after the verdict has no if: and a red verdict would skip it"; exit }
      print "ok"
    }' "$1"
}

main() {
  case "${1:-}" in
    arm) do_arm ;;
    collect) do_collect ;;
    verdict) do_verdict ;;
    --self-test) self_test ;;
    *)
      err "Usage: $0 arm | collect (with HAVEN_DRIVE_RC) | verdict | --self-test"
      return "${RC_USAGE}"
      ;;
  esac
}

main "$@"
