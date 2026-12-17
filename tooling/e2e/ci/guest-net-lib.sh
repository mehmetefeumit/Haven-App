#!/usr/bin/env bash
# shellcheck disable=SC2034  # the GN_* results are read by the sourcing scripts
#
# The guest network of the Android lane runners. SOURCED, never run.
#
# One definition, because both runners that turn the emulator's Wi-Fi off
# (run-single-avd-scenario.sh, run-kp-rotation.sh) decide from these predicates
# whether there is another network to keep, and a parser corrected in one and
# not the other would have them disagree about the same routing table. The
# predicates are pure text inspection and take no device.
#
# Below them, the two steps that do take one: guest_net_settle, the settle
# every runner that drives behind the egress guard runs before its drive
# (run-single-avd-scenario.sh, run-b6-location-provider-toggle.sh), and
# guest_net_reach, a TCP connect from the guest. The runners' --self-tests pin
# all of it.

# wifi_is_off <settings-output> — exit 0 iff the guest reports Wi-Fi OFF.
#
# `settings get global wifi_on` answers `0` or `1`, `null` when the key was
# never written, and adb noise ("device offline", "error: closed") when the
# shell raced the device. ONLY a literal `0` is off. `null` is "the platform has
# no opinion", which is not evidence the second network is gone — treating it as
# off would report success for a disable that never happened, in precisely the
# case that needs catching.
wifi_is_off() {
  [[ "$(printf '%s' "${1:-}" | tr -d '\r' | head -n 1)" == "0" ]]
}

# -----------------------------------------------------------------
# guest_can_route_to <text> <ipv4> [<iface-glob>] — exit 0 iff <text> (the
# guest's /proc/net/route) carries a route that covers <ipv4> on an interface
# that is not loopback and, when <iface-glob> is given, does not match it.
#
# The glob is how a runner asks whether a network OTHER than Wi-Fi reaches the
# relay (`'wlan*'`) before it turns Wi-Fi off, and whether one still does after.
# In CI run 41322563075 cellular never registered on a cold boot, Wi-Fi held the
# only routes, and an unconditional disable left the guest with no network at
# all — while a read moments later still found the wlan0 route the kernel had
# not yet cleared, and called the guest ready.
#
# `sys.boot_completed=1` is the ONLY readiness signal the emulator action waits
# for, and it is not the one that matters here. It fires while the guest's
# network is still coming up: on a COLD boot the interface has to come up and
# take its lease afterwards, and until it does the guest has no route to the
# relay at all. A `connect()` to the host-loopback alias then fails instantly
# with ENETUNREACH (errno 101) rather than blocking, so nothing in the app
# retries it — in CI run 30925179141 the e2e_android live-sync lane's
# `setUpAll` died on exactly that, two seconds into the drive, while its
# sibling poll lane won the same race on the same cold boot.
#
# WHAT THIS CAN AND CANNOT PROVE. It is a NECESSARY-not-sufficient smoke
# signal, and the difference has cost two CI runs in opposite directions.
#
# Not sufficient: `/proc/net/route` is the legacy MAIN table, and Android does
# not route app sockets through it. netd installs each network's routes into its
# own table and picks the table from the socket's fwmark, so the main table can
# carry a covering route while the app's default network has none. In CI run
# 31667128290 it did exactly that — see the Wi-Fi note at run-single-avd-
# scenario.sh's guest-network wait — and this predicate read READY at 0s against
# a default network that returned ENETUNREACH for the whole boot. Widening the
# predicate cannot fix that: the file simply does not carry the answer.
#
# Not a hard gate either: demanding `Destination == 00000000` with a non-null
# gateway asks a different and wrong question. On the api-34 google_apis image
# the guest settles with on-link routes and no default route in main at all:
#
#   eth0   0000000A / 000000FF  ->  10.0.0.0/8    RTF_UP
#   wlan0  0002000A / 00FFFFFF  ->  10.0.2.0/24   RTF_UP
#
# In CI run 30964250098 rejecting that table failed five lanes (e2e_android poll
# + live-sync, e2e_integration, e2e_relay_management, e2e_profile_android) on
# every boot: not a race, a gate that could never pass.
#
# So it stays permissive AND stays advisory (warn-and-drive, in the runner). It
# catches the guest that has no route to the relay at all; it does not certify
# one that has.
#
# It has to be `/proc/net/route`: it exists on every Android image, needs no
# toybox applet, and reports the kernel's own routing state rather than a
# framework's opinion of it. Format is one route per line, tab-separated, with
# addresses as LITTLE-ENDIAN hex:
#
#   Iface  Destination  Gateway   Flags  RefCnt  Use  Metric  Mask  ...
#   wlan0  00000000     0202000A  0003   0       0    0       00000000
#
# Loopback is excluded (it is up from the first instant and would make this
# vacuous), and RTF_UP (0x1) must be set — a route on a downed interface routes
# nothing.
#
# Deliberately pure bash rather than awk arithmetic: `strtonum()` and `and()`
# are gawk extensions, and `/usr/bin/awk` on the Ubuntu runners is mawk, which
# has neither. Bash's own `$(( ))` has the bitwise operators and is always
# present, so the predicate cannot silently degrade on a different runner image.

# _le_hex_to_u32 <8-hex-chars> — decode one little-endian /proc/net/route field.
_le_hex_to_u32() {
  local h="$1"
  [[ "${h}" =~ ^[0-9A-Fa-f]{8}$ ]] || return 1
  printf '%u' $(( (16#${h:6:2} << 24) | (16#${h:4:2} << 16) \
                | (16#${h:2:2} << 8)  |  16#${h:0:2} ))
}

# _ipv4_to_u32 <a.b.c.d> — 1 if the argument is not a dotted-quad IPv4.
# Octets must be `0` or start with a non-zero digit. Bash arithmetic reads a
# leading-zero literal as OCTAL, so a permissive pattern would decode
# `010.0.2.2` as 8.0.2.2 and quietly wait for a route to a network nobody asked
# about — and `08`/`09` would emit a raw `value too great for base` instead.
# Rejecting the form outright is the honest answer: it is not a spelling this
# harness accepts, and "cannot evaluate" is a verdict the caller already handles.
_ipv4_to_u32() {
  local ip="$1" a b c d oct='(0|[1-9][0-9]*)'
  IFS=. read -r a b c d <<<"${ip}"
  [[ "${a}" =~ ^${oct}$ && "${b}" =~ ^${oct}$ \
  && "${c}" =~ ^${oct}$ && "${d}" =~ ^${oct}$ ]] || return 1
  (( a <= 255 && b <= 255 && c <= 255 && d <= 255 )) || return 1
  printf '%u' $(( (a << 24) | (b << 16) | (c << 8) | d ))
}

guest_can_route_to() {
  local table="$1" target="$2" skip="${3:-}" tgt iface dest gw flags mask dnum mnum
  tgt="$(_ipv4_to_u32 "${target}")" || return 1
  while read -r iface dest gw flags _ _ _ mask _; do
    [[ -z "${iface}" || "${iface}" == "Iface" || "${iface}" == "lo" ]] && continue
    # Unquoted on the right: the glob is a pattern, not a literal name.
    # shellcheck disable=SC2053
    [[ -n "${skip}" && "${iface}" == ${skip} ]] && continue
    # Anything that is not three well-formed hex fields is adb noise ("device
    # offline", "cat: ... No such file"), i.e. not-ready — never a match.
    [[ "${dest}" =~ ^[0-9A-Fa-f]{8}$ && "${mask}" =~ ^[0-9A-Fa-f]{8}$ \
    && "${flags}" =~ ^[0-9A-Fa-f]+$ ]] || continue
    (( 16#${flags} & 1 )) || continue                  # RTF_UP
    dnum="$(_le_hex_to_u32 "${dest}")" || continue
    mnum="$(_le_hex_to_u32 "${mask}")" || continue
    # `if …; then return 0; fi` rather than `(( … )) && return 0`: the latter is
    # a failing command at the end of a loop body whenever the row does not
    # match, which is only safe because every current caller happens to invoke
    # this from an `if` condition (where errexit is suspended). Spelling the
    # branch out keeps it safe from any caller.
    if (( (tgt & mnum) == (dnum & mnum) )); then
      return 0
    fi
  done <<<"${table}"
  return 1
}

# -----------------------------------------------------------------
# THE SETTLED GUEST NETWORK: one network is not yet a network that stays.
#
# The egress guard (setup-network-guard.sh) blocks the host's outbound TCP
# 80/443, and SLIRP carries the guest's traffic through host sockets, so once
# it is installed (after boot, when cellular has already validated) every
# NetworkMonitor probe fails and the network drops to unvalidated. The runs
# below were refused with a reset; since 2026-12-12 the guard drops, so each
# probe fails only at its own timeout and the ninth failure comes later still,
# the same escalation more slowly. Telephony's
# DataStallRecoveryManager reads a validated mobile network going unvalidated
# as a data stall and escalates: a data-call refresh at once, then, at the first
# validation failure 180 s or more later, a CLEANUP that tears the data network
# down and brings up a new one, which fails validation the same way. Every
# socket opened on the old network dies with it, silently. NetworkMonitor backs
# off 2, 4 ... 128 s, so that gate first opens at the ninth failure, +258 s:
#
#   run 44564452934  18:17:01.382  [100 CELLULAR] validation failed   (first)
#                    18:21:19.114  [100 CELLULAR] validation failed   (ninth)
#                    18:21:19.125  [100 CELLULAR] ... CONNECTED to DISCONNECTED
#                    18:21:22.182  [101 CELLULAR] ... CONNECTING to CONNECTED
#   run 44690188907  07:22:56.423 first, 07:27:13.119 ninth, .132 DISCONNECTED,
#                    07:27:16.185 [102 CELLULAR] CONNECTED
#
# So a runner settles the guest before it drives: `captive_portal_mode` 0 makes
# NetworkMonitor validate without probing, and because each network reads that
# setting once, when it is created, mobile data is cycled to replace the
# cellular network. The state to wait for is the one nothing moves the guest
# out of: the default network is cellular, CONNECTED and VALIDATED, and no other
# network has the INTERNET capability to take the default from it.

# guest_net_summary <dumpsys-connectivity> — one line per network listed under
# `Current Networks:`, `net <id> <transports> <state> validated=<0|1>
# internet=<0|1> lingering=<0|1>`, then `default <id|none|?>` (`?`: no
# `Active default network:` line was read).
#
# Only ids, transport and state names and flags leave this function, never a
# record's link properties (addresses, DNS servers), so the summary is what a
# runner prints. VALIDATED counts only as a whole token of the Capabilities
# list: a record keeps `firstValidated=` once a network has ever validated, and
# its score's policy is spelled `IS_VALIDATED`. POSIX awk, for the reason
# guest_can_route_to avoids gawk.
guest_net_summary() {
  printf '%s\n' "${1:-}" | LC_ALL=C awk '
    { sub(/\r$/, "") }
    /^Active default network: / { def = $4; next }
    /^Current Networks:/ { insec = 1; next }
    insec && /^[^ \t]/ { insec = 0 }
    insec && /^[ \t]*NetworkAgentInfo[{ ]/ {
      if (!match($0, /network\{[0-9]+\}/)) next
      id = substr($0, RSTART + 8, RLENGTH - 9)
      state = "?"
      if (match($0, /ni\{[^}]*\}/)) {
        if (split(substr($0, RSTART + 3, RLENGTH - 4), w, " ") >= 2) state = w[2]
      }
      tr = "?"; caps = ""
      if (match($0, /Transports: [A-Z_|]+/)) tr = substr($0, RSTART + 12, RLENGTH - 12)
      if (match($0, /Capabilities: [A-Z_&]+/)) caps = "&" substr($0, RSTART + 14, RLENGTH - 14) "&"
      printf "net %s %s %s validated=%d internet=%d lingering=%d\n", id, tr, state,
        (index(caps, "&VALIDATED&") > 0), (index(caps, "&INTERNET&") > 0),
        (index($0, " lingering") > 0)
    }
    END { print "default " (def == "" ? "?" : def) }'
}

# guest_net_is_down <summary> — exit 0 iff the guest has no default network and
# no network that could become one: proof the old network is gone before a new
# one is asked for.
guest_net_is_down() {
  grep -qxF 'default none' <<<"${1:-}" || return 1
  ! grep -qE '^net .* internet=1 ' <<<"${1:-}"
}

# guest_net_settled <summary> — exit 0 iff the default network is cellular,
# CONNECTED, VALIDATED and not lingering, and the only network with the
# INTERNET capability. Unparsed output, a default on Wi-Fi, an unvalidated or
# half-up network, or a second internet network is not settled.
guest_net_settled() {
  local summary="${1:-}" def line others
  def="$(sed -n 's/^default \([0-9][0-9]*\)$/\1/p' <<<"${summary}")"
  [[ -n "${def}" ]] || return 1
  line="$(grep -E "^net ${def} " <<<"${summary}" || true)"
  [[ "${line}" =~ ^net\ [0-9]+\ ([A-Z_|]+)\ CONNECTED\ validated=1\ internet=1\ lingering=0$ ]] \
    || return 1
  [[ "|${BASH_REMATCH[1]}|" == *'|CELLULAR|'* ]] || return 1
  # No pipeline: under pipefail an early-exiting `grep -q` turns a match into
  # SIGPIPE upstream, and the negation would read that as "no other network".
  others="$(grep -vE "^net ${def} " <<<"${summary}" || true)"
  ! grep -qE '^net .* internet=1 ' <<<"${others}"
}

# =================================================================
# THE SETTLE, driven: the state above, established on a device.
#
# Why each step is there is run-single-avd-scenario.sh's guest-network note
# (Wi-Fi's racy default route, cellular that never registers) and the section
# above (the egress guard and telephony's data-stall recovery). One sequence
# for every runner, so a correction reaches them all.

# The bounds, in seconds: a route outside Wi-Fi to appear (cellular coming up),
# Wi-Fi and mobile data to go down together, and a validated default network
# after `svc data enable` (both observed replacements took 3.05 s from teardown
# to CONNECTED).
readonly GUEST_NET_TIMEOUT_SECS="${GUEST_NET_TIMEOUT_SECS:-120}"
readonly GUEST_NET_DOWN_SECS="${GUEST_NET_DOWN_SECS:-20}"
readonly NET_SETTLE_SECS="${NET_SETTLE_SECS:-16}"

# What guest_net_restore puts back: captive_portal_mode as the guest had it
# before the settle changed it (empty until then), and 1 while the settle holds
# mobile data down — a run that dies there would leave the next target of a
# multi-target caller with no route, failing for our cause.
GN_CAPTIVE_PREV=""
GN_DATA_OFF_PENDING=0

# guest_net_routes <device> — the guest's /proc/net/route. `|| true`d because
# adb itself fails while the device is still settling ("device offline"); an
# unreadable table is simply not-ready, which guest_can_route_to reports.
guest_net_routes() {
  adb -s "$1" shell cat /proc/net/route 2>&1 | tr -d '\r' || true
}

# guest_net_read <device> — guest_net_summary of the guest's ConnectivityService.
guest_net_read() {
  guest_net_summary "$(adb -s "$1" shell dumpsys connectivity 2>&1 || true)"
}

_gn_setting() {  # <device> <name> — one global setting, first line
  adb -s "$1" shell settings get global "$2" 2>/dev/null | tr -d '\r' | head -n 1 || true
}

# guest_net_settle <device> <relay-ipv4> — bring the guest to the settled state.
#
#   0  settled; GN_SETTLED_NET is the default network's id.
#   1  a step did not take; GN_MSG says which, in fixed words. Infrastructure.
#   2  no route outside Wi-Fi covered <relay-ipv4> within GUEST_NET_TIMEOUT_SECS
#      (cellular never came up); nothing was changed, so Wi-Fi is still the
#      guest's one network — disabling it would leave none.
#
# GN_STATE is the last guest_net_summary read. READ BACK, NEVER ASSUMED: `svc`
# and `settings put` exit 0 whether or not they took effect.
guest_net_settle() {
  local device="$1" ip="$2" cellular=0 route_waited=0 down_waited=0 settle_waited=0 wifi_on mode
  GN_MSG=""
  GN_STATE=""
  GN_SETTLED_NET=""
  echo "Waiting for a non-Wi-Fi guest route to ${ip} on ${device} (up to ${GUEST_NET_TIMEOUT_SECS}s)..."
  while (( route_waited < GUEST_NET_TIMEOUT_SECS )); do
    if guest_can_route_to "$(guest_net_routes "${device}")" "${ip}" 'wlan*'; then
      cellular=1
      break
    fi
    sleep 2
    route_waited=$(( route_waited + 2 ))
  done
  if (( cellular == 0 )); then
    GN_MSG="no route outside Wi-Fi covered the relay within ${GUEST_NET_TIMEOUT_SECS}s"
    return 2
  fi
  echo "A non-Wi-Fi route covers ${ip} after ${route_waited}s;" \
       "disabling guest Wi-Fi on ${device} and replacing the cellular network" \
       "with one that stays..."
  GN_CAPTIVE_PREV="$(_gn_setting "${device}" captive_portal_mode)"
  adb -s "${device}" shell settings put global captive_portal_mode 0 >/dev/null 2>&1 || true
  mode="$(_gn_setting "${device}" captive_portal_mode)"
  if [[ "${mode}" != 0 ]]; then
    GN_MSG="captive_portal_mode read back '${mode:-<unreadable>}', not 0, so the next network would probe through the egress guard and fail validation."
    return 1
  fi
  adb -s "${device}" shell svc wifi disable >/dev/null 2>&1 || true
  GN_DATA_OFF_PENDING=1
  adb -s "${device}" shell svc data disable >/dev/null 2>&1 || true
  wifi_on="$(_gn_setting "${device}" wifi_on)"
  GN_STATE="$(guest_net_read "${device}")"
  while (( down_waited < GUEST_NET_DOWN_SECS )) \
        && ! { wifi_is_off "${wifi_on}" && guest_net_is_down "${GN_STATE}"; }; do
    sleep 2
    down_waited=$(( down_waited + 2 ))
    wifi_on="$(_gn_setting "${device}" wifi_on)"
    GN_STATE="$(guest_net_read "${device}")"
  done
  if ! wifi_is_off "${wifi_on}" || ! guest_net_is_down "${GN_STATE}"; then
    GN_MSG="within ${GUEST_NET_DOWN_SECS}s of disabling Wi-Fi and mobile data the guest did not reach no-network (wifi_on=${wifi_on:-<unreadable>})."
    return 1
  fi
  echo "  Wi-Fi off (wifi_on=0) and no network left after ${down_waited}s; re-enabling mobile data..."
  adb -s "${device}" shell svc data enable >/dev/null 2>&1 || true
  GN_DATA_OFF_PENDING=0
  GN_STATE="$(guest_net_read "${device}")"
  while (( settle_waited < NET_SETTLE_SECS )) && ! guest_net_settled "${GN_STATE}"; do
    sleep 2
    settle_waited=$(( settle_waited + 2 ))
    GN_STATE="$(guest_net_read "${device}")"
  done
  if ! guest_net_settled "${GN_STATE}"; then
    GN_MSG="within ${NET_SETTLE_SECS}s of re-enabling mobile data the default network was not a validated cellular network alone."
    return 1
  fi
  GN_SETTLED_NET="$(sed -n 's/^default //p' <<<"${GN_STATE}")"
  echo "GUEST-NET-SETTLED: the drive starts on default network ${GN_SETTLED_NET}" \
       "(cellular, validated, the only internet network) after ${settle_waited}s."
}

# guest_net_restore <device> — undo what guest_net_settle left owed: mobile data
# it was holding down, and the probing setting it changed. For a caller's EXIT
# trap; best-effort.
guest_net_restore() {
  if (( GN_DATA_OFF_PENDING == 1 )); then
    adb -s "$1" shell svc data enable >/dev/null 2>&1 || true
  fi
  if [[ "${GN_CAPTIVE_PREV}" =~ ^[0-9]+$ ]]; then
    adb -s "$1" shell settings put global captive_portal_mode "${GN_CAPTIVE_PREV}" \
      >/dev/null 2>&1 || true
  elif [[ -n "${GN_CAPTIVE_PREV}" ]]; then
    adb -s "$1" shell settings delete global captive_portal_mode >/dev/null 2>&1 || true
  fi
}

# =================================================================
# THE GUEST REACHES THE RELAY: a TCP connect from inside the guest.
#
# Every predicate above reads the guest's own account of its network, and the
# guest can be wrong: in CI run 31667128290 the default network had no route
# while the main table carried one. A connect from the guest, through netd's
# default network as an app socket goes, is the question itself. The probe is
# toybox `nc`: `-w` bounds the connect, `-q 1` ends the session a second after
# stdin's EOF, so a connect that completes exits 0.
#
# THE PROBE IS NOT KNOWN TO EXIST on every image this runs on: nothing in this
# repository has run `nc` in a guest before, and the toybox behaviour assumed
# here is unverified. So a pass names what it found, and only a probe that ran
# and printed `connect:` (toybox's connect error, `connect: <errno text>`) counts
# as the guest failing to reach the relay — with its colon, since the usage text
# an unknown option prints says "connection". `Timeout` is NOT one: where `-q`
# ends the session through the same alarm as `-w`, a connect that completed
# prints it, and a precondition must never turn a healthy run red; the failure
# this barrier is for is an immediate connect error. A guest with no `nc`, or
# one whose `nc` failed any other way, is no verdict (rc 3): the caller drives
# as it did before the barrier existed, and says so.

readonly GUEST_REACH_SECS="${GUEST_REACH_SECS:-30}"
readonly GUEST_REACH_ADB_SECS="${GUEST_REACH_ADB_SECS:-10}"

# guest_net_reach_verdict — one pass's output on stdin -> open | shut | none |
# odd | unread. Only a whole line the guest's own shell printed is an answer;
# anything else adb brought back (an error, a stray line) is unread.
guest_net_reach_verdict() {
  local line
  line="$(tr -d '\r' | grep -xE 'haven-reach-(open|shut|none|odd)' | head -n 1 || true)"
  line="${line:-haven-reach-unread}"
  echo "${line#haven-reach-}"
}

# guest_net_reach_pass <relay-ipv4> <port> — the shell one pass runs in the
# guest; it prints exactly one haven-reach-* line.
guest_net_reach_pass() {
  printf '%s' "if ! command -v nc >/dev/null 2>&1; then echo haven-reach-none;" \
    " elif e=\$(nc -w 3 -q 1 $1 $2 </dev/null 2>&1 >/dev/null); then echo haven-reach-open;" \
    " else case \"\$e\" in *connect:*) echo haven-reach-shut ;; *) echo haven-reach-odd ;; esac; fi"
}

# guest_net_reach <device> <relay-ipv4> <port> — within GUEST_REACH_SECS, one
# bounded pass per second until a connect from the guest completes. The caller
# passes a literal IPv4 and a port: both reach the device's shell.
#
#   0  a connect completed.
#   1  none did; GN_MSG says what the last pass read.
#   3  no verdict: the guest has no probe this can trust (GN_MSG says why).
guest_net_reach() {
  local device="$1" ip="$2" port="$3" start out verdict=unread pass
  pass="$(guest_net_reach_pass "${ip}" "${port}")"
  GN_MSG=""
  start="$(date +%s)"
  while (( $(date +%s) - start < GUEST_REACH_SECS )); do
    out="$(timeout "${GUEST_REACH_ADB_SECS}" adb -s "${device}" shell "${pass}" 2>/dev/null)" || true
    verdict="$(guest_net_reach_verdict <<<"${out}")"
    case "${verdict}" in
      open)
        GN_MSG="a TCP connect from the guest to the relay completed after $(( $(date +%s) - start )) s"
        return 0 ;;
      none)
        GN_MSG="the guest has no nc to connect with"
        return 3 ;;
      odd)
        GN_MSG="the guest's nc failed without a connect error"
        return 3 ;;
    esac
    sleep 1
  done
  case "${verdict}" in
    shut) GN_MSG="no TCP connect from the guest to the relay completed within ${GUEST_REACH_SECS} s: the last one failed to connect" ;;
    *) GN_MSG="no TCP connect from the guest to the relay completed within ${GUEST_REACH_SECS} s: adb brought back no answer on the last pass" ;;
  esac
  return 1
}
