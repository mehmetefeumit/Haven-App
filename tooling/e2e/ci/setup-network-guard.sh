#!/usr/bin/env bash
#
# CI network-egress guard for the hermetic Android E2E lanes (the core,
# profile and location-provider-toggle rows of tooling/e2e/lanes.json, and
# launch-gate-android).
#
# Workstream C proves, from the relay's side, that only expected data leaves
# the device. This is the complement: it records every destination the runner
# contacts during the drive, so a host we never intended to contact is at
# least SEEN. A wire oracle that inspects the traffic we know about says
# nothing about a host we never intended to contact. It fails a lane only when
# it cannot see (rc 3), never on a destination — see "NO ENFORCE MODE" below.
#
# =============================================================================
# WHAT THIS SCRIPT DID BEFORE C7, AND WHY THAT WAS NOT ENOUGH
# =============================================================================
#
# It installed exactly five rules: ACCEPT `-o lo`, ACCEPT ESTABLISHED/RELATED,
# ACCEPT `-d 172.16.0.0/12`, then REJECT `tcp --dport 80` and REJECT
# `tcp --dport 443`. There was no LOG target anywhere and no ip6tables chain.
# Three consequences, all of them silence:
#
#   * Egress to ANY other destination passed. TCP 8080, 9735, a relay on
#     :4848, DNS or NTP over UDP, QUIC/HTTP-3 on UDP 443 — none of it was
#     touched. "Rejects 80/443" is a statement about two ports, not about
#     egress.
#   * Egress over IPv6 was entirely unguarded, including ports 80 and 443:
#     the chain lived in `iptables` only, and `ip6tables` appears nowhere in
#     this repo.
#   * Nothing was recorded either way. A clean run and a run that dialled a
#     CDN on port 8080 produced byte-identical evidence: none. So the guard
#     could not answer the question it exists to answer, and no one could
#     tell whether it was even working.
#
# =============================================================================
# WHAT IT DOES NOW: OBSERVE
# =============================================================================
#
# Two LOG rules sit at the top of the chain, before every verdict rule, so
# they see traffic regardless of what happens to it afterwards. `-j LOG` is
# non-terminating; adding it changes no packet's fate.
#
#   HAVEN_EGRESS_EXT:   every NEW flow leaving on a non-loopback interface.
#                       UNRATE-LIMITED — this is the finding, and a sampled
#                       finding is not a finding.
#   HAVEN_EGRESS_LO:    every NEW flow on `lo`, rate-limited to 20/min with a
#                       burst of 40. This is NOT a finding; it is the liveness
#                       proof (see ANTI-VACUITY). Loopback is where all of a
#                       hermetic lane's real traffic lives, so it is high
#                       volume and low information, and sampling it is the
#                       right trade.
#
# `--ctstate NEW` means one line per connection ATTEMPT, not per packet: a
# 10 MB download is one line, not seven thousand. `--log-uid` records the
# UID/GID of the originating socket.
#
# Verdict rules: TCP 80/443 blocked for every UID, as before C7, and nothing
# else; DROPped since 2026-12-12, no longer refused with a reset. The Actions
# runner's Listener shares this host; a refused connect failed its lease
# renewal at once, and a renewal that fails after a good one abandons the job
# (actions/runner#4635). That fits, but no log confirms, the 4 of 485 guarded
# jobs that ended in "The operation was canceled." 65-101 s into the block. A
# REJECT also reset a live connection on an INVALID-state packet,
# which falls past the ESTABLISHED accept; a DROP lets TCP recover. A dropped
# SYN hangs each attempt 60 s or more (100 s on Linux by the runner's source),
# so a renewal gives up only after about 320 s of unbroken block (483 s by the
# source), against a longest green block of 437 s; the bounds and the
# acceptance are in docs/CI_HARDENING_BACKLOG.md, "The Android guarded lanes
# cancelled mid-drive by the runner itself". Revert to `REJECT --reject-with
# tcp-reset` once hosted runners ship the #4635 fix. Each retransmitted SYN is
# a NEW flow again with its own EXT line, so a TCP 80/443 row's count may grow;
# its destination and mark do not. `teardown` then prints
# runner-cancel-cause.sh's one-line reading.
#
# `report` classifies each external flow against
# `egress-allowlist.txt` by class and socket UID, and ends with every class
# on no line of it — printed, never failed on.
#
# Why per-UID and per-class, not per-host: ten green nightlies (runs
# 44449611837..46101572354) showed the AVD's own Google traffic on TCP 80/443,
# QUIC, 5228, ICMP and its TCP-7 ping fallback to ~60 rotating anycast
# addresses per run, all under the runner's UID, while the system daemons'
# destinations change with the runner pool (one of the ten resolved via
# 10.0.0.2 and timed from 169.254.169.123 instead of Azure's 168.63.129.16).
# No address list survives that; the classes and the UID split do.
#
# ## NO ENFORCE MODE, and what would have to be true first
#
# An enforce mode (REJECT, and fail the report on, every flow of the runner's
# UID outside the list) was built for the core lane's poll variant and dropped
# before it merged (2026-12), because it was both:
#
#   FRAGILE  the list came from ten nightlies, and a scan of 17 later runs of
#            the same lane found a class it lacked in 4 of them: the guest's
#            NTP sync to time.google.com, UDP 123 to 216.239.35.0/28 (runs
#            46201065355, 46801079459, 46201288814, 46152882063). Every
#            system-image or runner-image update can add another, so the lane
#            would go red with nothing wrong.
#   BLIND    TCP 80/443 and UDP 443 to ANY address had to be background
#            classes (the AVD opens them every run), so the app dialling a
#            production relay over wss/443 was refused at the host and the
#            lane stayed green — the one leak that matters.
#
# Both follow from the attribution ceiling below: from the host, the app's
# sockets ARE the emulator's. "The app contacts no other host" is judged
# inside the guest, on the app's own UID, by app-egress-gate.sh — on
# the core rows only, as an oracle of their own (`app-egress-verdict`): guest
# `iptables`/`ip6tables` counting rules keyed on `--uid-owner`, allowing
# `-o lo` and the lane's ports on 10.0.2.2. In an E2E build that is all the app
# should dial: the build passes no STADIA_API_KEY, so the map never requests a
# tile (`haven/lib/src/pages/map/map_page.dart:767` and
# `services/tile_prefetch_service.dart:106` gate on
# `TileProviderConfig.apiKeyConfigured`, `constants/tiles.dart:140-144`, false
# for the placeholder key). THIS guard still fails nothing on an egress
# destination, on any lane, and `install` refuses a HAVEN_EGRESS_MODE other
# than `observe`, so a lane cannot believe it enforces here.
#
# ## NOT a "move to logging-only": the existing enforcement is KEPT
#
# The backlog item says "move to logging-only first". Taken literally that
# means removing today's block of TCP 80/443, which would let an accidental
# CDN / Blossom / public-relay call actually SUCCEED where today it never
# connects — a privacy REGRESSION shipped in the name of a privacy
# improvement, and a direct hit on CLAUDE.md Security Rule 10. So observe mode
# is strictly additive: the pre-C7 block survives (a DROP since 2026-12-12,
# see "Verdict rules" above), and the
# logging-only posture applies to the NEWLY OBSERVED surface (every port and
# protocol other than TCP 80/443), which was previously unguarded AND
# unrecorded. Nothing that was blocked yesterday is permitted today.
#
# =============================================================================
# ATTRIBUTION CEILING — READ THIS BEFORE QUOTING THE OUTPUT
# =============================================================================
#
# The observation is at UID/GID granularity, and on a GitHub-hosted runner
# that DOES NOT separate the app from the emulator or from the toolchain.
#
#   * iptables cannot attribute to a PID. `xt_owner`'s `--pid-owner` and
#     `--sid-owner` matches were removed from the kernel long ago; only
#     `--uid-owner` / `--gid-owner` survive, and `--log-uid` is their
#     read-only equivalent.
#   * The Android emulator uses QEMU SLIRP userspace networking: it proxies
#     GUEST TCP/UDP through HOST sockets owned by `qemu-system-x86_64`. That
#     process runs as the same `runner` UID as `flutter drive`, `adb`, and
#     Gradle. So one UID covers the app's traffic, the AVD's own traffic
#     (GMS check-in, captive-portal probes, guest DNS) and the build
#     toolchain's traffic, indistinguishably.
#   * The only reliable split `--log-uid` gives is root (system daemons:
#     dockerd, chrony, unattended-upgrades, systemd-resolved's upstream
#     queries) vs non-root (everything this lane runs).
#
# Therefore: "destination X was contacted during the drive window" is the
# strongest claim this instrument supports. "HAVEN contacted X" is NOT, and
# must never be written on the strength of this log alone. An unattributable
# baseline is still useful — it bounds the total set of destinations, which
# is exactly what an allow-list needs — but presenting it as an app-behaviour
# claim would be the same category error this repo keeps catching elsewhere.
#
# Two things do narrow it, and both are recorded rather than assumed:
#
#   1. TIME. The guard is installed inside the drive step, AFTER the AVD has
#      finished booting (`reactivecircus/android-emulator-runner` boots before
#      it runs `script:`), and torn down straight after. So the window is the
#      drive, not the job: boot-time GMS chatter is out of frame, and so is
#      every `flutter pub get` / Gradle / cargo fetch, which all run in
#      earlier steps.
#   2. DESTINATION. Classification in the report is by destination, not by
#      process, and the report says so on its own face.
#
# Separating the AVD's traffic from Haven's needs the emulator running under
# its own UID (the emulator-runner action gives no such hook) or a guest-side
# rule set keyed on the app's UID: app-egress-gate.sh, on the core rows only
# (see NO ENFORCE MODE above). This guard's log is never that claim.
#
# =============================================================================
# ANTI-VACUITY — this guard's failure mode is silence, so it proves it can see
# =============================================================================
#
# Three gates run at INSTALL time, before the drive starts, so a blind lane
# fails immediately instead of running to green having watched nothing:
#
#   G1  RULE READ-BACK. `iptables -S` must show the chain with both LOG rules
#       present, and the OUTPUT jump must exist. `iptables -A` exiting 0 is
#       not proof — the same "the exit code is worthless" trap `pm grant`
#       needed in the B-series lanes.
#   G2  LOOPBACK PROBE. A datagram is sent to 127.0.0.1 and a
#       HAVEN_EGRESS_LO line must appear in the kernel log within
#       PROBE_TIMEOUT. This is what G1 cannot give: it proves the rule
#       MATCHES TRAFFIC and that the line REACHES the reader. A chain that is
#       present but never consulted (wrong table, jump at the wrong position,
#       a DROP above it) passes G1 and fails G2.
#   G3  UNEXPECTED-DESTINATION PROBE. A datagram is sent to 192.0.2.1
#       (RFC 5737 TEST-NET-1 — documentation-only, guaranteed never routed on
#       the public internet, so the probe cannot reach anything) and a
#       HAVEN_EGRESS_EXT line naming it must appear. This is the literal
#       demand: a deliberate egress to an unexpected destination shows up in
#       the log.
#
# And at REPORT time:
#
#   G4  NON-EMPTY. A missing, empty, or LO-less capture is a lane FAILURE
#       with its own exit code (3), never a pass. This is A4's lesson
#       verbatim — "nothing to scan" was reported as "nothing leaked" — and
#       the exit-code convention is deliberately the SAME one
#       `scan-logs-for-secrets.sh` established rather than a new one:
#         0 clean/observed  1 violation  2 usage  3 UNOBSERVABLE.
#       Note which stream carries the gate: an EMPTY EXTERNAL set is a
#       perfectly healthy result for a hermetic lane and must never fail,
#       so the liveness gate is on the LOOPBACK stream, which is non-empty
#       on any run where the drive talked to adb, the emulator console, the
#       VM service or the relay — i.e. any run at all.
#   G5  COUNTER READ-BACK. The chain's LOG-rule packet counters are read back
#       before teardown and must be non-zero, cross-checking G4 against the
#       kernel's own accounting rather than against our parse of a text log.
#
# =============================================================================
# WHERE THE LOG GOES, AND WHAT UPLOADING IT DISCLOSES
# =============================================================================
#
# `-j LOG` writes to the kernel ring buffer. The ring is finite (~128 KB-1 MB)
# and WILL wrap on a long lane, so `install` starts a background follower
# (`dmesg --follow-new`) draining it to a file; `report` also takes a final
# `dmesg` snapshot and merges, so a follower that died still degrades to
# whatever the ring retained rather than to nothing.
#
#   $EGRESS_DIR/egress-raw.log       merged, de-duplicated kernel lines
#   $EGRESS_DIR/egress-summary.txt   aggregated PROTO / DST / PORT / UID +
#                                    counts, each flow's mark, and the
#                                    closing summary of unlisted classes
#
# `report` echoes the summary to stdout (so it is in the lane's own log) and
# appends it to `$GITHUB_STEP_SUMMARY` (so a nightly's baseline is readable
# from the job page without downloading anything). Both files are uploaded as
# an artifact on EVERY outcome, not just failure: the whole point of observing
# is to accumulate a baseline from GREEN runs, and an artifact that only
# appears on red would never produce one.
#
# ## Disclosure review of the uploaded artifact
#
# `-j LOG` records IP and transport HEADERS ONLY. No payload byte is ever
# copied, so no pubkey, event id, coordinate, display name or ciphertext can
# appear by construction. What IS in there:
#
#   * DST — public infrastructure addresses (Azure resolver, Ubuntu mirrors,
#     Google connectivity-check endpoints, GitHub) plus loopback and the
#     Docker bridge. Nothing user-specific; there is no user.
#   * SRC — the ephemeral runner's own address. Already visible in every
#     GitHub Actions run and destroyed with the VM.
#   * SPT/DPT/PROTO — ports. UID/GID — `0` and `1001`.
#
# So nothing needs stripping, and this file says so explicitly rather than
# leaving it to inference. It is nonetheless run through
# `scan-logs-for-secrets.sh` before upload, because that is this repo's
# standing rule for anything an artifact carries and because it costs one
# step; the same scanner's rc-3 then also covers the "artifact went missing"
# case. The one field deliberately dropped is `MAC=` (L2 addresses), which
# the OUTPUT chain does not emit anyway; the parser ignores it either way.
#
# =============================================================================
# SCOPE: THE iOS HALF IS SKIPPED, AND THE STATED REASON IS ONLY HALF TRUE
# =============================================================================
#
# Skipped, per the backlog item. The first clause is exactly right:
# the iOS lanes run on GitHub's macOS images (`xcode-27` since 2026-11-28),
# which have `pf`, not iptables, and no equivalent hook in the lane.
#
# The second clause — "hermeticity is already enforced in-process" — is TRUE
# FOR THE RELAY PLANES AND ONLY THOSE. Verified: `TestUser.bootstrapProcess`
# (`haven/integration_test/e2e/_lib/test_user.dart:118-137`) rejects any
# non-loopback URL in BOTH the circle pool and the profile pool with a
# `StateError` before the bridge is initialised, and then read-back-verifies
# that the override propagated (`:240-247`) instead of trusting the setter.
# `e2e_profile_sharing.dart:346` applies the same test to its Blossom base
# URL. That is a genuine in-process control, and it fails closed.
#
# What it does NOT cover, on iOS or anywhere: anything that reaches the
# network WITHOUT going through the relay/Blossom URL resolvers — map tiles,
# platform telemetry, a future SDK. On Android those are blocked (TCP
# 80/443) or at least SEEN (everything else) by this script, never
# attributed to the app.
# On iOS they are neither blocked nor recorded. So "hermeticity is already
# enforced in-process" should be read as "the relay and profile planes
# cannot leave loopback", which is the important half but not the whole
# claim, and the iOS lanes remain UNINSTRUMENTED for egress outside those
# planes. Recorded here so the next person does not inherit the stronger
# reading.
#
# A macOS counterpart is possible but is not small: `pf` (passwordless sudo
# works on the hosted runners) can `block out log ... user <uid>` and its
# matches are readable only through `tcpdump -i pflog0` running for the whole
# drive, and the simulator's processes run as the runner's own UID beside
# Xcode, the runner agent and every toolchain fetch, so the rule set would
# have to be measured from scratch exactly as this one was. Not built.
#
# =============================================================================
# USAGE
# =============================================================================
#
#   bash tooling/e2e/ci/setup-network-guard.sh                 # = install
#   bash tooling/e2e/ci/setup-network-guard.sh install
#   bash tooling/e2e/ci/setup-network-guard.sh report
#   bash tooling/e2e/ci/setup-network-guard.sh teardown
#   bash tooling/e2e/ci/setup-network-guard.sh --self-test
#
# Exit codes (same convention as scan-logs-for-secrets.sh, deliberately):
#   0 = installed / observed (whatever destinations were seen)
#   1 = the capture did not pass the secret scan, or a self-test failure
#   2 = usage error (including a HAVEN_EGRESS_MODE other than `observe`)
#   3 = UNOBSERVABLE — the guard could not be installed, could not prove it
#       sees traffic, or produced no capture. This run proves NOTHING about
#       egress; it is not a clean run.
#
# Environment:
#   HAVEN_EGRESS_MODE   unset or `observe`; `install` refuses anything else
#   STRFRY_PORT         host port strfry listens on (default 7777)
#   SKIP_GUARD          "1" skips installation entirely (local dev override)
#   EGRESS_DIR          output directory (default /tmp/haven-egress)
#   HAVEN_EGRESS_ALLOWLIST  path to the allow-list (default: alongside this
#                       script)

set -euo pipefail

readonly STRFRY_PORT="${STRFRY_PORT:-7777}"
# The UID the emulator, and so every guest socket, runs as (the caller's;
# iptables alone goes through sudo).
RUNNER_UID="$(id -u)"
readonly RUNNER_UID
readonly CHAIN="HAVEN_E2E_GUARD"
readonly EGRESS_DIR="${EGRESS_DIR:-/tmp/haven-egress}"

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
readonly SCRIPT_DIR
SELF_PATH="${BASH_SOURCE[0]}"
readonly SELF_PATH
readonly ALLOWLIST="${HAVEN_EGRESS_ALLOWLIST:-${SCRIPT_DIR}/egress-allowlist.txt}"

# Named exit codes, so the "unobservable != clean" distinction cannot be
# collapsed by an accidental `return 0` in a later edit (scan-logs-for-secrets.sh
# established this convention; C7 reuses it rather than inventing a second one).
readonly RC_OK=0
readonly RC_VIOLATION=1
readonly RC_USAGE=2
readonly RC_UNOBSERVABLE=3

readonly LOG_PREFIX_EXT='HAVEN_EGRESS_EXT: '
readonly LOG_PREFIX_LO='HAVEN_EGRESS_LO: '

# RFC 5737 TEST-NET-1. Reserved for documentation, never routed on the public
# internet, so probing it cannot contact anything real — while still being, to
# every rule in the chain, an ordinary unexpected external destination.
readonly PROBE_EXT_ADDR='192.0.2.1'
readonly PROBE_LO_ADDR='127.0.0.1'
# Discard port. Nothing listens; a UDP datagram is emitted unconditionally by
# the kernel and traverses OUTPUT, which is all the probe needs. No listener,
# no handshake, no timeout.
readonly PROBE_PORT='9'
readonly PROBE_TIMEOUT="${HAVEN_EGRESS_PROBE_TIMEOUT:-15}"
# The teardown's bound on runner-cancel-cause.sh, which reads a few log pages in
# well under a second.
readonly RUNNER_DIAG_SECS=10

readonly RAW_LOG="${EGRESS_DIR}/egress-raw.log"
readonly SUMMARY="${EGRESS_DIR}/egress-summary.txt"
readonly FOLLOWER_LOG="${EGRESS_DIR}/.follower.log"
readonly FOLLOWER_PID="${EGRESS_DIR}/.follower.pid"
readonly STATE_FILE="${EGRESS_DIR}/.state.env"

# ---------------------------------------------------------------------------
# Small helpers
# ---------------------------------------------------------------------------

log() { echo "[egress-guard] $*"; }
err() { echo "[egress-guard] $*" >&2; }

# `-w 5` on every call: the b9 lane installs its own chain (HAVEN_B9_OUTAGE)
# and a concurrent invocation otherwise dies on the xtables lock. The pre-C7
# version had no `-w` and was one scheduling accident away from a spurious red.
ipt() { sudo iptables -w 5 "$@"; }
ipt6() { sudo ip6tables -w 5 "$@"; }

have_ip6tables() { command -v ip6tables >/dev/null 2>&1; }

# Read the kernel ring buffer. `dmesg` is restricted to root on many kernels
# (kernel.dmesg_restrict=1); try unprivileged first so the self-test can run
# without sudo, then escalate.
#
# HAVEN_EGRESS_NO_SNAPSHOT=1 suppresses the read entirely. That is what makes
# `--self-test` hermetic: without it, a self-test running on a machine whose
# ring buffer happens to hold real HAVEN_EGRESS lines would silently score its
# fixtures against someone else's traffic.
read_dmesg() {
  [[ "${HAVEN_EGRESS_NO_SNAPSHOT:-}" == "1" ]] && return 0
  dmesg 2>/dev/null || sudo dmesg 2>/dev/null || true
}

# ---------------------------------------------------------------------------
# Allow-list parsing.
#
# Emits normalized "cidr proto port kind" lines on stdout. Refuses, loudly,
# the shapes that would blind the report's summary of unlisted classes: a line
# that matches every flow (a default route, or a background line over every
# address on more than one protocol and port), and an IPv6 CIDR narrower than
# /128 (which this matcher cannot evaluate and must not guess at).
# ---------------------------------------------------------------------------
parse_allowlist() {
  local file="$1" line cidr proto port lineno=0 bad=0
  if [[ ! -f "${file}" ]]; then
    err "ERROR: allow-list not found: ${file}"
    return 1
  fi
  while IFS= read -r line || [[ -n "${line}" ]]; do
    lineno=$(( lineno + 1 ))
    line="${line%%#*}"
    # shellcheck disable=SC2001
    line="$(echo "${line}" | sed 's/^[[:space:]]*//; s/[[:space:]]*$//')"
    [[ -z "${line}" ]] && continue
    # Split with `read`, NOT `set -- ${line}`. Unquoted word-splitting also
    # PATHNAME-EXPANDS, and the `*` this format uses for "any proto / any port"
    # is a glob: on an unlucky working directory every wildcard line silently
    # became a 31-field line naming files in the cwd. `read` does not glob.
    local kind='' extra=''
    read -r cidr proto port kind extra <<< "${line}"
    if [[ -z "${cidr}" || -z "${proto}" || -z "${port}" || -n "${extra}" ]]; then
      err "ERROR: ${file}:${lineno}: expected 3 fields (cidr proto port) and an optional" \
          "'background', got '${line}'"
      bad=1
      continue
    fi
    case "${kind}" in
      '') kind=allow ;;
      background) ;;
      *)
        err "ERROR: ${file}:${lineno}: the fourth field may only be 'background', got '${kind}'"
        bad=1
        continue
        ;;
    esac
    proto="$(echo "${proto}" | tr '[:lower:]' '[:upper:]')"
    # A default route is refused on an accept line, where it names everything.
    # A background line names one class the AVD opens every run, which may be
    # to any address, but never every protocol or every port.
    case "${cidr}" in
      0.0.0.0/0 | ::/0 | '*')
        if [[ "${kind}" == allow ]]; then
          err "ERROR: ${file}:${lineno}: a default route ('${cidr}') matches every flow;" \
              "the report could then never show a class it has not seen before."
          bad=1
          continue
        fi
        if [[ "${cidr}" != 0.0.0.0/0 || "${proto}" == '*' \
              || ( "${proto}" != ICMP && "${port}" == '*' ) ]]; then
          err "ERROR: ${file}:${lineno}: a background line spanning every address must be" \
              "0.0.0.0/0 with one protocol and one port, got '${line}'"
          bad=1
          continue
        fi
        ;;
    esac
    # IPv6 entries: only /128 (or a bare address) can be evaluated here.
    if [[ "${cidr}" == *:* && "${cidr}" == */* && "${cidr##*/}" != "128" ]]; then
      err "ERROR: ${file}:${lineno}: IPv6 CIDR '${cidr}' is not /128;" \
          "this matcher does not do IPv6 prefix arithmetic and refuses to guess."
      bad=1
      continue
    fi
    case "${proto}" in TCP | UDP | ICMP | '*') ;; *)
      err "ERROR: ${file}:${lineno}: proto must be TCP|UDP|ICMP|*, got '${proto}'"
      bad=1
      continue
      ;;
    esac
    if [[ "${port}" != '*' && ! "${port}" =~ ^[0-9]{1,5}$ ]]; then
      err "ERROR: ${file}:${lineno}: port must be a number or *, got '${port}'"
      bad=1
      continue
    fi
    echo "${cidr} ${proto} ${port} ${kind}"
  done < "${file}"
  return "${bad}"
}

_ipv4_to_int() {
  local a b c d
  IFS=. read -r a b c d <<< "$1"
  [[ "${a}${b}${c}${d}" =~ ^[0-9]+$ ]] || return 1
  echo $(( (a << 24) | (b << 16) | (c << 8) | d ))
}

# ipv4_in_cidr <ip> <cidr-or-ip>
_ipv4_in_cidr() {
  local ip="$1" cidr="$2" net bits ipi neti mask
  if [[ "${cidr}" != */* ]]; then
    [[ "${ip}" == "${cidr}" ]]
    return
  fi
  net="${cidr%/*}"
  bits="${cidr#*/}"
  [[ "${bits}" =~ ^[0-9]{1,2}$ ]] || return 1
  (( bits > 32 )) && return 1
  ipi="$(_ipv4_to_int "${ip}")" || return 1
  neti="$(_ipv4_to_int "${net}")" || return 1
  (( bits == 0 )) && return 0
  mask=$(( (0xFFFFFFFF << (32 - bits)) & 0xFFFFFFFF ))
  (( (ipi & mask) == (neti & mask) ))
}

# allowlist_kind <dst> <proto> <port> — reads parse_allowlist's lines on stdin
# and prints the kind (`allow` or `background`) of the matching line, `allow`
# winning over `background`; returns 1 when no line matches.
allowlist_kind() {
  local dst="$1" proto="$2" port="$3" cidr aproto aport akind found=''
  while read -r cidr aproto aport akind; do
    [[ -z "${cidr}" ]] && continue
    if [[ "${aproto}" != '*' && "${aproto}" != "${proto}" ]]; then continue; fi
    if [[ "${aport}" != '*' && "${aport}" != "${port}" ]]; then continue; fi
    if [[ "${dst}" == *:* ]]; then
      # IPv6: exact match only, by construction (see parse_allowlist).
      [[ "${dst}" == "${cidr}" || "${dst}" == "${cidr%/128}" ]] || continue
    else
      _ipv4_in_cidr "${dst}" "${cidr}" || continue
    fi
    if [[ "${akind}" == allow ]]; then
      echo allow
      return 0
    fi
    found=background
  done
  [[ -n "${found}" ]] || return 1
  echo "${found}"
}

# ---------------------------------------------------------------------------
# Rule installation
# ---------------------------------------------------------------------------

# The conntrack match module name differs between builds; `-m conntrack` is
# current, `-m state` is the legacy alias the pre-C7 script used. Probe rather
# than assume: picking the wrong one makes every rule below fail to install,
# and the read-back gate would then fail the whole lane for a cosmetic reason.
#
# The probe runs in a THROWAWAY chain. Probing inside ${CHAIN} would be
# circular — the chain does not exist yet at detection time, so every probe
# would fail and the fallback would always win.
CT_MATCH=(-m conntrack --ctstate)
readonly CT_PROBE_CHAIN="HAVEN_E2E_CTPROBE"
detect_ct_match() {
  ipt -F "${CT_PROBE_CHAIN}" >/dev/null 2>&1 || ipt -N "${CT_PROBE_CHAIN}" >/dev/null 2>&1 || true
  if ipt -A "${CT_PROBE_CHAIN}" -m conntrack --ctstate NEW -j ACCEPT >/dev/null 2>&1; then
    CT_MATCH=(-m conntrack --ctstate)
  else
    CT_MATCH=(-m state --state)
  fi
  ipt -F "${CT_PROBE_CHAIN}" >/dev/null 2>&1 || true
  ipt -X "${CT_PROBE_CHAIN}" >/dev/null 2>&1 || true
}

install_chain() {
  local ipt_cmd="$1" family="$2"
  local lo_net_v4=() ct=("${CT_MATCH[@]}")

  if "${ipt_cmd}" -L "${CHAIN}" -n >/dev/null 2>&1; then
    "${ipt_cmd}" -F "${CHAIN}"
  else
    "${ipt_cmd}" -N "${CHAIN}"
  fi

  # --- OBSERVATION (rules 1-2). Non-terminating; they change no verdict, and
  # they come FIRST so they see traffic that a later rule drops. ---
  #
  # LO is rate-limited: it is the liveness proof, not the finding, and a
  # hermetic lane's loopback volume would otherwise wrap the ring buffer and
  # push out the EXT lines that matter.
  "${ipt_cmd}" -A "${CHAIN}" -o lo "${ct[@]}" NEW \
    -m limit --limit 20/min --limit-burst 40 \
    -j LOG --log-prefix "${LOG_PREFIX_LO}" --log-uid --log-level 4
  # EXT is NOT rate-limited. Completeness where it matters.
  "${ipt_cmd}" -A "${CHAIN}" ! -o lo "${ct[@]}" NEW \
    -j LOG --log-prefix "${LOG_PREFIX_EXT}" --log-uid --log-level 4

  # --- VERDICT (rules 3+). ---
  "${ipt_cmd}" -A "${CHAIN}" -o lo -j ACCEPT
  "${ipt_cmd}" -A "${CHAIN}" "${ct[@]}" ESTABLISHED,RELATED -j ACCEPT

  # The pre-C7 verdict rules: Docker bridge ACCEPT, then TCP 80 and 443
  # blocked. Everything else falls off the end of the chain and returns to
  # OUTPUT's policy (ACCEPT) — observed, not blocked.
  if [[ "${family}" == "v4" ]]; then
    lo_net_v4=(-d 172.16.0.0/12)
    "${ipt_cmd}" -A "${CHAIN}" "${lo_net_v4[@]}" -j ACCEPT
  fi
  # DROP, never REJECT: the runner's Listener shares this host, and a refused
  # connect fails its lease renewal at once, which cancels the job
  # (actions/runner#4635; "Verdict rules" in the header). Back to `REJECT
  # --reject-with tcp-reset` once hosted runners ship the fix. verify_verdict
  # reads it back.
  "${ipt_cmd}" -A "${CHAIN}" -p tcp --dport 80 -j DROP
  "${ipt_cmd}" -A "${CHAIN}" -p tcp --dport 443 -j DROP

  # Jump from OUTPUT. Delete any stale jump first so a reused runner is
  # idempotent.
  "${ipt_cmd}" -D OUTPUT -j "${CHAIN}" 2>/dev/null || true
  "${ipt_cmd}" -I OUTPUT 1 -j "${CHAIN}"
}

# ---------------------------------------------------------------------------
# G1 — rule read-back. `iptables -A` exiting 0 proves the CLI parsed the
# arguments, not that the rule is in the table and reachable.
# ---------------------------------------------------------------------------
verify_installed() {
  local ipt_cmd="$1" label="$2" dump fail=0
  dump="$("${ipt_cmd}" -S "${CHAIN}" 2>/dev/null || true)"
  if [[ -z "${dump}" ]]; then
    err "G1 FAIL (${label}): chain ${CHAIN} is absent after install."
    return 1
  fi
  grep -qF -- "--log-prefix \"${LOG_PREFIX_LO}\"" <<< "${dump}" \
    || grep -qF -- "--log-prefix ${LOG_PREFIX_LO}" <<< "${dump}" \
    || { err "G1 FAIL (${label}): loopback LOG rule missing from ${CHAIN}."; fail=1; }
  grep -qF -- "--log-prefix \"${LOG_PREFIX_EXT}\"" <<< "${dump}" \
    || grep -qF -- "--log-prefix ${LOG_PREFIX_EXT}" <<< "${dump}" \
    || { err "G1 FAIL (${label}): external LOG rule missing from ${CHAIN}."; fail=1; }
  "${ipt_cmd}" -C OUTPUT -j "${CHAIN}" >/dev/null 2>&1 \
    || { err "G1 FAIL (${label}): OUTPUT does not jump to ${CHAIN}."; fail=1; }
  return "${fail}"
}

# G1, the verdict: exactly one DROP of TCP 80 and one of 443, both below both
# LOG rules, and no other DROP or any REJECT in the chain. A REJECT back in it
# would refuse the runner's own connections again; a verdict above a LOG rule
# would hide what it blocks. `-m tcp` is how iptables prints `--dport`.
verify_verdict() {
  local ipt_cmd="$1" label="$2" line n=0 logs=0 d80=0 d443=0 bad=0
  while IFS= read -r line; do
    n=$(( n + 1 ))
    if [[ "${line}" == *" -j LOG "* ]]; then
      logs=$(( logs + 1 ))
    elif [[ "${line}" =~ ^-A\ ${CHAIN}\ -p\ tcp\ (-m\ tcp\ )?--dport\ (80|443)\ -j\ DROP$ ]]; then
      (( logs >= 2 )) || bad=1
      if [[ "${BASH_REMATCH[2]}" == 80 ]]; then d80=$(( d80 + 1 )); else d443=$(( d443 + 1 )); fi
    elif [[ "${line}" == *" -j DROP"* || "${line}" == *" -j REJECT"* ]]; then
      bad=1
    fi
  done < <("${ipt_cmd}" -S "${CHAIN}" 2>/dev/null || true)
  if (( n == 0 || bad || d80 != 1 || d443 != 1 )); then
    err "G1 FAIL (${label}): TCP 80/443 did not read back as dropped, once each, below both LOG rules."
    return 1
  fi
}

# ---------------------------------------------------------------------------
# Probes (G2/G3). A UDP datagram is used rather than a TCP connect: the kernel
# emits it unconditionally, so no listener, no handshake and no timeout are
# involved, and the OUTPUT chain sees it either way.
# ---------------------------------------------------------------------------
send_probe() {
  local addr="$1" port="$2"
  # bash's /dev/udp (Ubuntu builds enable net redirections). `nc` is the
  # fallback so a stripped bash cannot silently turn the gate into a no-op.
  if (printf 'haven-egress-probe' > "/dev/udp/${addr}/${port}") 2>/dev/null; then
    return 0
  fi
  if command -v nc >/dev/null 2>&1; then
    printf 'haven-egress-probe' | nc -u -w 1 "${addr}" "${port}" >/dev/null 2>&1 || true
    return 0
  fi
  return 1
}

# await_log <prefix> <needle> — poll the kernel log for a matching line.
#
# The needle is matched against the captured lines, never piped into `grep -q`:
# quitting on the match SIGPIPEs a writer with lines still to send, and pipefail
# reads that 141 as "not found" — a healthy guard failing its own probe gate.
await_log() {
  local prefix="$1" needle="$2" deadline=$(( SECONDS + PROBE_TIMEOUT ))
  while (( SECONDS < deadline )); do
    if grep -qaF -- "${needle}" <<<"$(read_dmesg | grep -aF -- "${prefix}")"; then
      return 0
    fi
    sleep 1
  done
  return 1
}

# Self-diagnosis for a failed probe gate.
#
# "No line appeared" has exactly two causes and they need opposite fixes, so
# the gate reports WHICH rather than making the next person reproduce the
# triage by hand. The kernel's own per-rule packet counter is the
# discriminator, and it is authoritative in a way our text parse is not:
#
#   counter > 0  → the rule MATCHED the probe; the packet was seen and the
#                  chain is correct. What failed is the READ — the kernel log
#                  is not reaching this process (kernel.dmesg_restrict with no
#                  working sudo, a seccomp/container policy, or netfilter's
#                  refusal to emit syslog from a netns owned by a non-initial
#                  user namespace, which is what makes this un-testable under
#                  `unshare -r`).
#   counter == 0 → the rule did NOT match. The chain is present (G1 passed) but
#                  is not on the path the probe took: wrong table, a jump
#                  inserted below a terminating rule, or a match expression
#                  that never fires.
diagnose_probe_failure() {
  local prefix="$1" pkts
  pkts="$(ipt -L "${CHAIN}" -n -v -x 2>/dev/null \
    | awk -v p="${prefix%%: *}" '$0 ~ p { s += $1 } END { print s + 0 }')"
  if [[ "${pkts}" != "0" ]]; then
    err "  DIAGNOSIS: the rule DID match (${pkts} packet(s) counted for" \
        "${prefix%%: *}), so the chain is correct and the KERNEL LOG IS NOT"
    err "  READABLE from here. Check kernel.dmesg_restrict (currently" \
        "$(cat /proc/sys/kernel/dmesg_restrict 2>/dev/null || echo '?')) and that"
    err "  'sudo dmesg' works for this user."
  else
    err "  DIAGNOSIS: the rule matched ZERO packets, so the probe never reached" \
        "it. The chain exists but is not on the path the packet took."
  fi
}

# ---------------------------------------------------------------------------
# Ring-buffer follower. The ring wraps; the follower is what makes the capture
# survive a long lane. `report` also snapshots, so a dead follower degrades to
# "whatever the ring still holds" rather than to nothing.
# ---------------------------------------------------------------------------
start_follower() {
  local mode_flag=""
  if dmesg --help 2>&1 | grep -q -- '--follow-new'; then
    mode_flag="--follow-new"
  elif dmesg --help 2>&1 | grep -q -- '--follow'; then
    mode_flag="--follow"
  else
    log "NOTE: dmesg has no --follow; relying on the report-time snapshot alone." \
        "A long lane may lose early lines to ring wrap."
    return 0
  fi
  # setsid+nohup so the follower outlives the emulator-runner step that starts
  # it and is still draining when the separate `report` step runs.
  setsid nohup sudo dmesg "${mode_flag}" >> "${FOLLOWER_LOG}" 2>/dev/null &
  echo $! > "${FOLLOWER_PID}"
  disown 2>/dev/null || true
  log "Ring-buffer follower started (dmesg ${mode_flag}, pid $(cat "${FOLLOWER_PID}"))."
}

stop_follower() {
  local pid
  [[ -f "${FOLLOWER_PID}" ]] || return 0
  pid="$(cat "${FOLLOWER_PID}" 2>/dev/null || true)"
  [[ -n "${pid}" ]] || return 0
  # The follower runs under sudo, so its children need sudo to die.
  sudo kill "${pid}" 2>/dev/null || kill "${pid}" 2>/dev/null || true
  sudo pkill -f 'dmesg --follow' 2>/dev/null || true
  rm -f "${FOLLOWER_PID}"
}

# ---------------------------------------------------------------------------
# install
# ---------------------------------------------------------------------------
do_install() {
  # Refused before anything else: a lane that asks to enforce must not run
  # green believing it did (see NO ENFORCE MODE in this file's header).
  if [[ "${HAVEN_EGRESS_MODE:-observe}" != observe ]]; then
    err "ERROR: HAVEN_EGRESS_MODE='${HAVEN_EGRESS_MODE}', but this guard only observes." \
        "Enforcing needs the app's own UID inside the guest; see NO ENFORCE MODE in ${SELF_PATH}."
    return "${RC_USAGE}"
  fi

  if [[ "${SKIP_GUARD:-}" == "1" ]]; then
    log "SKIP_GUARD=1 — skipping iptables rules AND observation (local dev mode)."
    mkdir -p "${EGRESS_DIR}"
    printf 'skipped=1\n' > "${STATE_FILE}"
    return "${RC_OK}"
  fi

  if ! command -v iptables >/dev/null 2>&1; then
    err "UNOBSERVABLE: iptables not found; the egress guard cannot be installed," \
        "so this run can prove nothing about egress."
    return "${RC_UNOBSERVABLE}"
  fi
  if ! sudo -n true 2>/dev/null; then
    err "UNOBSERVABLE: no passwordless sudo; iptables rules cannot be installed."
    return "${RC_UNOBSERVABLE}"
  fi

  # Validated before the drive, not at the report: an invalid list found only
  # after a long drive would throw away the run's classification.
  if ! parse_allowlist "${ALLOWLIST}" >/dev/null; then
    err "UNOBSERVABLE: ${ALLOWLIST} is invalid (see errors above)."
    return "${RC_UNOBSERVABLE}"
  fi

  mkdir -p "${EGRESS_DIR}"
  : > "${FOLLOWER_LOG}"

  log "Installing egress guard: observe, strfry port=${STRFRY_PORT}."
  log "  TCP 80/443 dropped (blocked as before, never refused); everything else" \
      "is RECORDED but permitted."

  detect_ct_match
  log "  conntrack match: ${CT_MATCH[*]}"

  install_chain ipt v4

  local v6_state="absent"
  if have_ip6tables; then
    # IPv6 egress bypassed the pre-C7 guard entirely, ports 80/443 included.
    # Best-effort: a runner without the ip6 tables loaded must not redden the
    # lanes, and the report states which family it covered.
    if install_chain ipt6 v6 2>/dev/null; then
      v6_state="installed"
    else
      v6_state="failed"
      log "  NOTE: ip6tables chain could not be installed; IPv6 egress is" \
          "neither blocked nor observed on this runner."
    fi
  else
    log "  NOTE: ip6tables absent; IPv6 egress is neither blocked nor observed."
  fi

  # --- G1: read-back. ---
  if ! verify_installed ipt "IPv4" || ! verify_verdict ipt "IPv4"; then
    err "UNOBSERVABLE: the IPv4 chain did not read back as installed."
    return "${RC_UNOBSERVABLE}"
  fi
  if [[ "${v6_state}" == "installed" ]] \
     && ! { verify_installed ipt6 "IPv6" && verify_verdict ipt6 "IPv6"; }; then
    err "UNOBSERVABLE: the IPv6 chain did not read back as installed."
    return "${RC_UNOBSERVABLE}"
  fi
  log "G1 ok: both LOG rules present, TCP 80/443 dropped below them, and OUTPUT" \
      "jumps to ${CHAIN}."

  start_follower

  # --- G2: does the chain actually SEE traffic, and does the line reach us? ---
  if ! send_probe "${PROBE_LO_ADDR}" "${PROBE_PORT}"; then
    err "UNOBSERVABLE: could not emit the loopback probe (no /dev/udp, no nc)."
    return "${RC_UNOBSERVABLE}"
  fi
  if ! await_log "${LOG_PREFIX_LO}" "DST=${PROBE_LO_ADDR}"; then
    err "G2 FAIL: a deliberate loopback datagram to ${PROBE_LO_ADDR}:${PROBE_PORT}" \
        "did NOT appear in the kernel log within ${PROBE_TIMEOUT}s."
    err "  Either way the guard is BLIND, and a blind guard that returns 0 is the"
    err "  exact failure this gate exists for."
    diagnose_probe_failure "${LOG_PREFIX_LO}"
    return "${RC_UNOBSERVABLE}"
  fi
  log "G2 ok: loopback traffic is observed."

  # --- G3: does a deliberate UNEXPECTED destination appear? ---
  if ! send_probe "${PROBE_EXT_ADDR}" "${PROBE_PORT}"; then
    err "UNOBSERVABLE: could not emit the external probe."
    return "${RC_UNOBSERVABLE}"
  fi
  if ! await_log "${LOG_PREFIX_EXT}" "DST=${PROBE_EXT_ADDR}"; then
    err "G3 FAIL: a deliberate egress to the unexpected destination" \
        "${PROBE_EXT_ADDR}:${PROBE_PORT} did NOT appear in the kernel log."
    err "  This guard's entire job is to notice exactly that, so it is not"
    err "  installed in any useful sense. Failing loudly rather than watching"
    err "  the drive with an instrument known not to work."
    diagnose_probe_failure "${LOG_PREFIX_EXT}"
    return "${RC_UNOBSERVABLE}"
  fi
  log "G3 ok: a deliberate egress to an unexpected destination (${PROBE_EXT_ADDR})" \
      "was recorded."

  {
    printf 'skipped=0\n'
    printf 'v6=%s\n' "${v6_state}"
    printf 'probe_ext=%s\n' "${PROBE_EXT_ADDR}"
    printf 'runner_uid=%s\n' "${RUNNER_UID}"
    printf 'installed_epoch=%s\n' "$(date +%s)"
    # G5's precondition, written only on the path that really touched the
    # kernel. `report` cross-checks its text parse against the chain's packet
    # counters ONLY when this marker is present, so the hermetic --self-test
    # (which fabricates a state file without it) cannot be scored against
    # whatever chains happen to exist on the machine running it.
    printf 'chain_installed=1\n'
  } > "${STATE_FILE}"

  log "Rules installed (IPv4):"
  ipt -L "${CHAIN}" -n -v --line-numbers
  log "Done. Observation is live; run '${SELF_PATH} report' after the drive."
  return "${RC_OK}"
}

# ---------------------------------------------------------------------------
# Parsing + reporting
# ---------------------------------------------------------------------------

# Turn merged kernel lines into "STREAM PROTO DST PORT UID" records.
# Tolerant of both the `[  123.456]` and `--time-format iso` prefixes because
# the follower and the snapshot may not agree on which is in force.
parse_records() {
  local file="$1"
  awk '
    /HAVEN_EGRESS_(EXT|LO):/ {
      stream = /HAVEN_EGRESS_EXT:/ ? "EXT" : "LO"
      proto = ""; dst = ""; dpt = "-"; uid = "-"
      for (i = 1; i <= NF; i++) {
        if ($i ~ /^PROTO=/) { proto = substr($i, 7) }
        else if ($i ~ /^DST=/) { dst = substr($i, 5) }
        else if ($i ~ /^DPT=/) { dpt = substr($i, 5) }
        else if ($i ~ /^UID=/) { uid = substr($i, 5) }
      }
      if (dst == "") next
      if (proto == "") proto = "?"
      print stream, proto, dst, dpt, uid
    }
  ' "${file}"
}

# Merge follower + snapshot, de-duplicating on the message body (the leading
# timestamp differs between the two sources). Distinct flows keep distinct
# lines because the kernel stamps each with its own IP ID and source port.
merge_capture() {
  local snapshot="${EGRESS_DIR}/.snapshot.log"
  read_dmesg > "${snapshot}" 2>/dev/null || true
  {
    [[ -f "${FOLLOWER_LOG}" ]] && cat "${FOLLOWER_LOG}"
    cat "${snapshot}"
  } 2>/dev/null \
    | grep -a 'HAVEN_EGRESS_' \
    | sed -E 's/^(\[[^]]*\]|[0-9T:,+.-]+)[[:space:]]*//' \
    | awk '!seen[$0]++' \
    > "${RAW_LOG}" || true
  rm -f "${snapshot}"
}

# G5 — the kernel's own accounting, cross-checking our text parse.
log_rule_packets() {
  local counts
  counts="$(ipt -L "${CHAIN}" -n -v -x 2>/dev/null | awk '/LOG/ {s += $1} END {print s + 0}')"
  echo "${counts:-0}"
}

do_report() {
  mkdir -p "${EGRESS_DIR}"

  if [[ -f "${STATE_FILE}" ]] && grep -q '^skipped=1$' "${STATE_FILE}"; then
    log "SKIP_GUARD was set at install time; no observation was made."
    return "${RC_OK}"
  fi
  if [[ ! -f "${STATE_FILE}" ]]; then
    err "UNOBSERVABLE: no install state at ${STATE_FILE} — 'report' ran without a" \
        "successful 'install'. Nothing was recorded, so this run carries NO" \
        "evidence about egress."
    return "${RC_UNOBSERVABLE}"
  fi

  stop_follower
  merge_capture

  # --- G4: the capture must exist and be non-empty. ---
  if [[ ! -s "${RAW_LOG}" ]]; then
    err "UNOBSERVABLE: ${RAW_LOG} is absent or empty. The guard installed and" \
        "passed its probes, so an empty capture means the recorder died mid-lane."
    err "  An empty egress log is NOT an empty egress set — cf. backlog A4,"
    err "  where 'nothing to scan' was reported as 'nothing leaked'."
    return "${RC_UNOBSERVABLE}"
  fi

  local records lo_count ext_count
  records="$(parse_records "${RAW_LOG}")"
  lo_count="$(grep -c '^LO ' <<< "${records}" || true)"
  ext_count="$(grep -c '^EXT ' <<< "${records}" || true)"

  # The liveness gate is on the LOOPBACK stream, deliberately. An empty
  # EXTERNAL set is the HEALTHY result for a hermetic lane, so failing on it
  # would invert the guard; but a run whose loopback stream is empty saw
  # nothing at all, because every one of these lanes talks to adb, the
  # emulator console, the VM service and the relay over loopback continuously.
  #
  # It also CANNOT false-red on a quiet lane, which is what makes it safe to
  # make fatal: the follower is started BEFORE the G2 probe, so a successful
  # install has already deposited its own loopback record in this stream. A
  # zero here therefore never means "the lane was quiet" — it means records
  # that provably existed at install time are no longer in the capture, i.e.
  # the recorder died or its output was lost.
  if (( lo_count == 0 )); then
    err "UNOBSERVABLE: the capture holds ${ext_count} external record(s) but ZERO" \
        "loopback records. Every lane that installs this guard drives adb, the"
    err "  emulator console and the relay over loopback throughout, so a zero"
    err "  there means the recorder stopped, not that the lane went quiet."
    return "${RC_UNOBSERVABLE}"
  fi

  # --- G5: cross-check against the kernel's own counters. ---
  # Runs only when THIS script installed the chain (see chain_installed in
  # do_install). Two failures are distinguished, because they mean different
  # things: a chain that vanished (someone tore it down before the report, so
  # the capture's coverage of the drive is unknown) and a chain whose LOG rules
  # matched nothing (contradicting a non-empty capture, i.e. the chain was
  # reinstalled mid-lane and the counters restarted).
  local kernel_packets="not-cross-checked"
  if grep -q '^chain_installed=1$' "${STATE_FILE}"; then
    if ! ipt -L "${CHAIN}" -n >/dev/null 2>&1; then
      err "UNOBSERVABLE: install recorded chain_installed=1 but ${CHAIN} is gone." \
          "Something removed the guard before the report ran, so the capture's"
      err "  coverage of the drive cannot be established."
      return "${RC_UNOBSERVABLE}"
    fi
    kernel_packets="$(log_rule_packets)"
    if [[ "${kernel_packets}" == "0" ]]; then
      err "UNOBSERVABLE: the chain's LOG rules report 0 matched packets, which" \
          "contradicts a non-empty capture. The chain was probably reinstalled or"
      err "  flushed mid-lane, so the capture does not cover the drive."
      return "${RC_UNOBSERVABLE}"
    fi
  fi

  local allow_lines runner_uid
  allow_lines="$(parse_allowlist "${ALLOWLIST}" || true)"
  runner_uid="$(sed -n 's/^runner_uid=//p' "${STATE_FILE}")"
  runner_uid="${runner_uid:-${RUNNER_UID}}"

  # Aggregate EXTERNAL destinations. Loopback is summarised by count only —
  # it is the liveness proof, and enumerating it would bury the finding.
  local agg
  local -A unlisted_dsts=() unlisted_flows=()
  agg="$(grep '^EXT ' <<< "${records}" \
    | awk '{ key = $2 " " $3 " " $4 " " $5; c[key]++ } END { for (k in c) print c[k], k }' \
    | sort -k3,3 -k4,4n -k1,1nr || true)"

  {
    echo "# Haven E2E egress observation"
    echo "#"
    echo "# window:          the flutter-drive step only (guard installed after AVD"
    echo "#                  boot, removed before artifact upload)"
    echo "# attribution:     UID/GID only. On a GitHub-hosted runner the emulator"
    echo "#                  (QEMU SLIRP proxies guest sockets), flutter drive, adb"
    echo "#                  and Gradle all share one UID, so NO line below can be"
    echo "#                  attributed to the Haven app specifically. Read every"
    echo "#                  row as 'contacted during the drive', never as 'Haven"
    echo "#                  contacted'."
    echo "# ipv6 chain:      $(grep '^v6=' "${STATE_FILE}" | cut -d= -f2)"
    echo "# loopback recs:   ${lo_count} (rate-limited to 20/min; liveness proof, not a census)"
    echo "# external recs:   ${ext_count} (complete: the EXT LOG rule is unrate-limited)"
    echo "# kernel LOG pkts: ${kernel_packets}"
    echo "# runner uid:      ${runner_uid}"
    echo "#"
    echo "# marks: allowed (an accept line: the lane's own destinations) |"
    echo "# background (the runner UID on a background line: a class the AVD opens"
    echo "# on its own) | other-uid (a system daemon's socket, not the emulator's) |"
    echo "# UNLISTED (the runner UID or no socket, on no line). Nothing here fails"
    echo "# the lane; the UNLISTED classes are summarised at the end."
    echo "#"
    echo "# The install-time probe to ${PROBE_EXT_ADDR} (RFC 5737 TEST-NET-1) is"
    echo "# expected below: it is this guard proving it can see an unexpected"
    echo "# destination. Its absence would have failed the lane at install."
    echo "#"
    echo "# count proto destination port uid mark"
    if [[ -z "${agg}" ]]; then
      echo "(no external destinations observed)"
    else
      local c proto dst port uid mark kind cls
      while read -r c proto dst port uid; do
        [[ -z "${c}" ]] && continue
        kind="$(allowlist_kind "${dst}" "${proto}" "${port}" <<< "${allow_lines}" || true)"
        if [[ "${kind}" == allow ]]; then
          mark="allowed"
        elif [[ "${dst}" == "${PROBE_EXT_ADDR}" ]]; then
          mark="self-probe"
        elif [[ "${uid}" != "${runner_uid}" && "${uid}" =~ ^[0-9]+$ ]]; then
          # A socket of another user: never the emulator, so never the app.
          mark="other-uid"
        elif [[ "${kind}" == background ]]; then
          mark="background"
        else
          # The runner's UID (the emulator's, so possibly the app's), or no
          # socket to name one.
          mark="UNLISTED"
          cls="${proto}/${port} uid ${uid}"
          unlisted_dsts["${cls}"]=$(( ${unlisted_dsts["${cls}"]:-0} + 1 ))
          unlisted_flows["${cls}"]=$(( ${unlisted_flows["${cls}"]:-0} + c ))
        fi
        printf '%6s %-5s %-39s %-6s %-6s %s\n' "${c}" "${proto}" "${dst}" "${port}" "${uid}" "${mark}"
      done <<< "${agg}"
    fi
    # The evidence base for egress-allowlist.txt: one line per class, so a
    # nightly's new class is readable from the job page without the artifact.
    echo
    if (( ${#unlisted_dsts[@]} == 0 )); then
      echo "observed, not failing: no class off ${ALLOWLIST##*/} — every external flow"
      echo "is on a line of it, the self-probe, or another uid's socket."
    else
      echo "observed, not failing: ${#unlisted_dsts[@]} class(es) on no line of ${ALLOWLIST##*/};"
      echo "this guard cannot attribute a flow to the app — the emulator and the app share a uid:"
      while read -r cls; do
        printf '  %-22s %s destination(s), %s flow(s)\n' "${cls}" \
          "${unlisted_dsts["${cls}"]}" "${unlisted_flows["${cls}"]}"
      done < <(printf '%s\n' "${!unlisted_dsts[@]}" | sort)
    fi
  } > "${SUMMARY}"

  cat "${SUMMARY}"

  if [[ -n "${GITHUB_STEP_SUMMARY:-}" ]]; then
    {
      echo "### Egress observation"
      echo
      echo '```'
      cat "${SUMMARY}"
      echo '```'
    } >> "${GITHUB_STEP_SUMMARY}" || true
  fi

  # Secret scan of what we are about to upload.
  #
  # `-j LOG` copies IP/transport HEADERS only, so no payload byte — no pubkey,
  # coordinate, event id or ciphertext — can reach these files by construction,
  # and the disclosure review in this file's header concludes nothing needs
  # stripping. It is scanned anyway because "anything an artifact carries gets
  # scanned" is this repo's standing rule, and a per-artifact exemption argued
  # from first principles is exactly the kind of reasoning that goes stale.
  #
  # Run HERE, on the success path only, rather than as a separate workflow step:
  # G4 has just established that these files exist and are non-empty, so the
  # scanner can never be handed nothing — which keeps its rc-3 ("no evidence")
  # reserved for real capture failures instead of firing as a duplicate red
  # every time the report itself already declared the run unobservable.
  local scanner="${SCRIPT_DIR}/scan-logs-for-secrets.sh"
  if [[ -x "${scanner}" || -f "${scanner}" ]]; then
    local scan_rc=0
    bash "${scanner}" "${RAW_LOG}" "${SUMMARY}" || scan_rc=$?
    if (( scan_rc != 0 )); then
      err ""
      err "ERROR: the egress capture did not pass the secret scan (rc=${scan_rc})." \
          "Refusing to treat it as publishable."
      return "${RC_VIOLATION}"
    fi
  fi

  return "${RC_OK}"
}

do_teardown() {
  stop_follower
  ipt -D OUTPUT -j "${CHAIN}" 2>/dev/null || true
  ipt -F "${CHAIN}" 2>/dev/null || true
  ipt -X "${CHAIN}" 2>/dev/null || true
  if have_ip6tables; then
    ipt6 -D OUTPUT -j "${CHAIN}" 2>/dev/null || true
    ipt6 -F "${CHAIN}" 2>/dev/null || true
    ipt6 -X "${CHAIN}" 2>/dev/null || true
  fi
  log "Egress guard removed (if it was present)."
  # Which of the runner's cancel lines its Listener logged while the guard was
  # up (docs/LAUNCH_GATE.md "Offline"). After the removal, bounded, and its
  # status ignored: nothing it does can keep the guard up or fail the step.
  timeout -k 2 "${RUNNER_DIAG_SECS}" bash "${SCRIPT_DIR}/runner-cancel-cause.sh" </dev/null || true
  return "${RC_OK}"
}

# ---------------------------------------------------------------------------
# --self-test — hermetic. No iptables, no sudo, no network, no toolchain, so it
# runs in the toolchain-free repo-guards job alongside every other harness
# self-test.
#
# It exercises the parts that decide a VERDICT: the allow-list parser, the CIDR
# matcher, the kernel-line parser, the probe wait's match, the report's exit
# codes, the rule set install_chain writes, the verdict read-back (alone and in
# `install`, against a stubbed iptables), and the teardown's removal and its
# call to runner-cancel-cause.sh. That the kernel takes the rules and they
# match traffic is proven at install time by G1-G3 on the real runner, which
# is the only place it can be proven.
# ---------------------------------------------------------------------------
expect_rc() {
  local want="$1" desc="$2"
  shift 2
  local got=0
  ( "$@" ) >/dev/null 2>&1 || got=$?
  if [[ "${got}" != "${want}" ]]; then
    echo "SELF-TEST FAIL: ${desc} — expected rc=${want}, got rc=${got}" >&2
    return 1
  fi
  return 0
}

self_test() {
  local tmp fail=0
  tmp="$(mktemp -d)"
  # shellcheck disable=SC2064
  trap "rm -rf '${tmp}'" RETURN

  # ---- CIDR matcher ----
  _ipv4_in_cidr 127.0.0.53 127.0.0.0/8 || { echo "SELF-TEST FAIL: 127.0.0.53 not in 127.0.0.0/8" >&2; fail=1; }
  _ipv4_in_cidr 172.17.0.2 172.16.0.0/12 || { echo "SELF-TEST FAIL: 172.17.0.2 not in 172.16.0.0/12" >&2; fail=1; }
  ! _ipv4_in_cidr 172.32.0.1 172.16.0.0/12 || { echo "SELF-TEST FAIL: 172.32.0.1 matched 172.16.0.0/12" >&2; fail=1; }
  ! _ipv4_in_cidr 8.8.8.8 127.0.0.0/8 || { echo "SELF-TEST FAIL: 8.8.8.8 matched loopback" >&2; fail=1; }
  _ipv4_in_cidr 10.0.2.2 10.0.2.2 || { echo "SELF-TEST FAIL: bare-address match" >&2; fail=1; }
  # /32 and the boundary cases, where an off-by-one shift silently widens the net.
  _ipv4_in_cidr 1.2.3.4 1.2.3.4/32 || { echo "SELF-TEST FAIL: /32 exact" >&2; fail=1; }
  ! _ipv4_in_cidr 1.2.3.5 1.2.3.4/32 || { echo "SELF-TEST FAIL: /32 over-matched" >&2; fail=1; }
  _ipv4_in_cidr 192.0.2.255 192.0.2.0/24 || { echo "SELF-TEST FAIL: /24 upper edge" >&2; fail=1; }
  ! _ipv4_in_cidr 192.0.3.0 192.0.2.0/24 || { echo "SELF-TEST FAIL: /24 over-matched" >&2; fail=1; }

  # ---- allow-list parser: the refusals that keep the unlisted summary honest ----
  local al="${tmp}/al.txt"
  printf '%s\n' '0.0.0.0/0 * *' > "${al}"
  if parse_allowlist "${al}" >/dev/null 2>&1; then
    echo "SELF-TEST FAIL: a default route was accepted into the allow-list" >&2
    echo "  (that single line hides every class from the unlisted summary)" >&2
    fail=1
  fi
  printf '%s\n' '2001:db8::/32 * *' > "${al}"
  if parse_allowlist "${al}" >/dev/null 2>&1; then
    echo "SELF-TEST FAIL: a non-/128 IPv6 CIDR was accepted (matcher cannot evaluate it)" >&2
    fail=1
  fi
  printf '%s\n' '1.2.3.0/24 tcp' > "${al}"
  if parse_allowlist "${al}" >/dev/null 2>&1; then
    echo "SELF-TEST FAIL: a 2-field line was accepted" >&2
    fail=1
  fi
  printf '%s\n' '1.2.3.0/24 sctp *' > "${al}"
  if parse_allowlist "${al}" >/dev/null 2>&1; then
    echo "SELF-TEST FAIL: an unknown proto was accepted" >&2
    fail=1
  fi
  # Background lines: every address is admitted only with one protocol and one
  # port, because such a line labels a class of attempts and a wider one would
  # label every attempt as background.
  local bad_bg
  for bad_bg in '0.0.0.0/0 * * background' '0.0.0.0/0 TCP * background' \
      '::/0 TCP 443 background' '1.2.3.4 TCP 443 bogus'; do
    printf '%s\n' "${bad_bg}" > "${al}"
    if parse_allowlist "${al}" >/dev/null 2>&1; then
      echo "SELF-TEST FAIL: '${bad_bg}' was accepted into the allow-list" >&2
      fail=1
    fi
  done
  printf '%s\n' '0.0.0.0/0 TCP 443 background' '0.0.0.0/0 ICMP * background' > "${al}"
  [[ "$(parse_allowlist "${al}" 2>/dev/null)" == $'0.0.0.0/0 TCP 443 background\n0.0.0.0/0 ICMP * background' ]] \
    || { echo "SELF-TEST FAIL: a narrow background line over every address was refused" >&2; fail=1; }
  # The REAL checked-in allow-list must parse: install refuses an invalid one
  # (rc 3), which would redden every lane that installs the guard.
  if ! parse_allowlist "${SCRIPT_DIR}/egress-allowlist.txt" >/dev/null; then
    echo "SELF-TEST FAIL: the checked-in egress-allowlist.txt does not parse" >&2
    fail=1
  fi

  # ---- allowlist_kind ----
  local lines
  lines="$(printf '%s\n' '127.0.0.0/8 * * allow' '172.16.0.0/12 * * allow' '10.1.2.3 TCP 7777 allow' \
    '0.0.0.0/0 TCP 443 background' '10.1.2.3 * * background')"
  [[ "$(allowlist_kind 127.0.0.1 UDP 53 <<< "${lines}")" == allow ]] || { echo "SELF-TEST FAIL: loopback not permitted" >&2; fail=1; }
  [[ "$(allowlist_kind 10.1.2.3 TCP 7777 <<< "${lines}")" == allow ]] \
    || { echo "SELF-TEST FAIL: an accept line lost to a background line that also matches" >&2; fail=1; }
  [[ "$(allowlist_kind 93.184.216.34 TCP 443 <<< "${lines}")" == background ]] \
    || { echo "SELF-TEST FAIL: TCP 443 anywhere not classed background" >&2; fail=1; }
  ! allowlist_kind 93.184.216.34 TCP 8443 <<< "${lines}" >/dev/null \
    || { echo "SELF-TEST FAIL: a public address on an unlisted port matched a line" >&2; fail=1; }
  ! allowlist_kind 10.1.2.4 UDP 7777 <<< "${lines}" >/dev/null \
    || { echo "SELF-TEST FAIL: a neighbouring address matched an exact line" >&2; fail=1; }
  ! allowlist_kind 2001:db8::1 TCP 443 <<< "${lines}" >/dev/null \
    || { echo "SELF-TEST FAIL: an IPv6 address matched the IPv4 background line" >&2; fail=1; }

  # ---- kernel-line parser, against REAL iptables LOG output shapes ----
  local kmsg="${tmp}/kmsg.log"
  printf '%s\n' \
    '[ 1234.567890] HAVEN_EGRESS_LO: IN= OUT=lo SRC=127.0.0.1 DST=127.0.0.1 LEN=48 TOS=0x00 PREC=0x00 TTL=64 ID=1 DF PROTO=UDP SPT=40001 DPT=9 LEN=28 UID=1001 GID=1001' \
    '[ 1234.600000] HAVEN_EGRESS_EXT: IN= OUT=eth0 SRC=10.1.0.4 DST=192.0.2.1 LEN=48 TOS=0x00 PREC=0x00 TTL=64 ID=2 DF PROTO=UDP SPT=40002 DPT=9 LEN=28 UID=1001 GID=1001' \
    '[ 1240.000000] HAVEN_EGRESS_EXT: IN= OUT=eth0 SRC=10.1.0.4 DST=140.82.121.4 LEN=60 TOS=0x00 PREC=0x00 TTL=64 ID=3 DF PROTO=TCP SPT=54321 DPT=443 WINDOW=64240 RES=0x00 SYN URGP=0 UID=1001 GID=1001' \
    '2026-08-05T00:00:01,000000+00:00 HAVEN_EGRESS_EXT: IN= OUT=eth0 SRC=10.1.0.4 DST=168.63.129.16 LEN=68 PROTO=UDP SPT=33001 DPT=53 LEN=48 UID=101 GID=103' \
    '[ 1241.000000] kernel: unrelated line that must be ignored' \
    > "${kmsg}"
  local parsed
  parsed="$(parse_records "${kmsg}")"
  [[ "$(grep -c '^EXT ' <<< "${parsed}")" == "3" ]] \
    || { echo "SELF-TEST FAIL: expected 3 EXT records, got $(grep -c '^EXT ' <<< "${parsed}")" >&2; fail=1; }
  [[ "$(grep -c '^LO ' <<< "${parsed}")" == "1" ]] \
    || { echo "SELF-TEST FAIL: expected 1 LO record" >&2; fail=1; }
  grep -q '^EXT TCP 140.82.121.4 443 1001$' <<< "${parsed}" \
    || { echo "SELF-TEST FAIL: TCP/443 record not parsed correctly" >&2; fail=1; }
  grep -q '^EXT UDP 168.63.129.16 53 101$' <<< "${parsed}" \
    || { echo "SELF-TEST FAIL: iso-timestamp UDP record not parsed correctly" >&2; fail=1; }
  # The unrelated kernel line must NOT become a record — a parser that matches
  # loosely would manufacture destinations and make the baseline unusable.
  [[ "$(wc -l <<< "${parsed}")" == "4" ]] \
    || { echo "SELF-TEST FAIL: parser produced $(wc -l <<< "${parsed}") records, want 4" >&2; fail=1; }

  # ---- probe wait, against a ring far larger than a pipe ----
  # The needle is the FIRST of ~1.2 MB of prefix lines, so a reader that quits
  # on it leaves the writer more than a pipe's worth to send: that SIGPIPE is
  # certain, not a race. Each case runs the real await_log in a child with a
  # 1 s PROBE_TIMEOUT (readonly here), so the miss costs one poll.
  local ring="${tmp}/ring.log"
  awk -v p="${LOG_PREFIX_EXT}" \
    'BEGIN { print p "needle"; for (i = 0; i < 40000; i++) print p "filler " i }' > "${ring}"
  _await_case() { # _await_case <needle>
    bash -c "set -euo pipefail; $(declare -f await_log)
      read_dmesg() { cat '${ring}'; }; PROBE_TIMEOUT=1
      await_log '${LOG_PREFIX_EXT}' '$1'"
  }
  _await_case needle \
    || { echo "SELF-TEST FAIL: the probe wait missed its needle among megabytes of prefix lines" >&2; fail=1; }
  ! _await_case absent \
    || { echo "SELF-TEST FAIL: the probe wait reported a needle the ring does not hold" >&2; fail=1; }

  # ---- report verdicts, end to end, through the real do_report ----
  # Each case gets its own EGRESS_DIR so state cannot leak between them.
  # Each case runs the REAL `main` in a child shell, like scan-logs-for-secrets.sh
  # does — the A4 defect lived in `main`'s arg loop, not in the function a
  # reach-in test would have called, and the same hole is available here.
  # HAVEN_EGRESS_NO_SNAPSHOT keeps it hermetic: no dmesg, no iptables, no sudo.
  _report_case() {
    local case_dir="$1" al_file="$2"
    ( set +e
      env EGRESS_DIR="${case_dir}" \
          HAVEN_EGRESS_ALLOWLIST="${al_file}" \
          HAVEN_EGRESS_NO_SNAPSHOT=1 \
          GITHUB_STEP_SUMMARY= \
          bash "${SELF_PATH}" report
      echo "rc=$?" )
  }

  local case_al="${tmp}/case-al.txt"
  printf '%s\n' '127.0.0.0/8 * *' '168.63.129.16 UDP 53' > "${case_al}"

  # (a) No install state at all → UNOBSERVABLE, never "clean".
  local d_a="${tmp}/case-a"
  mkdir -p "${d_a}"
  [[ "$(_report_case "${d_a}" "${case_al}" | tail -1)" == "rc=3" ]] \
    || { echo "SELF-TEST FAIL: report without install state did not return 3" >&2; fail=1; }

  # (b) Installed, but the capture is EMPTY → UNOBSERVABLE (backlog A4).
  local d_b="${tmp}/case-b"
  mkdir -p "${d_b}"
  printf 'skipped=0\nv6=absent\nrunner_uid=1001\n' > "${d_b}/.state.env"
  : > "${d_b}/.follower.log"
  [[ "$(_report_case "${d_b}" "${case_al}" | tail -1)" == "rc=3" ]] \
    || { echo "SELF-TEST FAIL: empty capture did not return 3" >&2; fail=1; }

  # (c) Capture holds EXT records but ZERO loopback records → UNOBSERVABLE.
  # This is the subtle one: external-only looks like a rich result, but every
  # lane here drives adb/console/relay over loopback continuously, so zero
  # loopback means the recorder stopped rather than the lane going quiet.
  local d_c="${tmp}/case-c"
  mkdir -p "${d_c}"
  printf 'skipped=0\nv6=absent\nrunner_uid=1001\n' > "${d_c}/.state.env"
  grep 'HAVEN_EGRESS_EXT' "${kmsg}" > "${d_c}/.follower.log"
  [[ "$(_report_case "${d_c}" "${case_al}" | tail -1)" == "rc=3" ]] \
    || { echo "SELF-TEST FAIL: loopback-less capture did not return 3" >&2; fail=1; }

  # (d) Healthy capture, unlisted destination → 0 (recorded, never failed on).
  local d_d="${tmp}/case-d"
  mkdir -p "${d_d}"
  printf 'skipped=0\nv6=absent\nrunner_uid=1001\n' > "${d_d}/.state.env"
  cp "${kmsg}" "${d_d}/.follower.log"
  [[ "$(_report_case "${d_d}" "${case_al}" | tail -1)" == "rc=0" ]] \
    || { echo "SELF-TEST FAIL: the report failed on an unlisted destination" >&2; fail=1; }
  grep -q 'UNLISTED' "${d_d}/egress-summary.txt" \
    || { echo "SELF-TEST FAIL: the report did not RECORD the unlisted destination" >&2; fail=1; }
  # The self-probe must be labelled as such, not counted as a finding.
  grep -q "${PROBE_EXT_ADDR}.*self-probe" "${d_d}/egress-summary.txt" \
    || { echo "SELF-TEST FAIL: the install probe was not labelled self-probe" >&2; fail=1; }
  # ...and the allow-listed resolver must be labelled allowed.
  grep -q '168.63.129.16.*allowed' "${d_d}/egress-summary.txt" \
    || { echo "SELF-TEST FAIL: an allow-listed destination was not marked allowed" >&2; fail=1; }

  # (e)-(h) Attribution and the closing summary. A background line names the
  # runner UID's flow on that class only; another UID's socket is never the
  # emulator's; a flow with no socket is not excused by lacking one. None of
  # it fails the report: every case is rc 0, and the closing summary lists
  # exactly the UNLISTED classes.
  local bg_al="${tmp}/bg-al.txt"
  printf '%s\n' '127.0.0.0/8 * *' '0.0.0.0/0 TCP 443 background' > "${bg_al}"
  _attr_case() { # _attr_case <dir> <extra kernel line or ''>; prints the report's last line
    mkdir -p "$1"
    printf 'skipped=0\nv6=absent\nrunner_uid=1001\n' > "$1/.state.env"
    { cat "${kmsg}"; [[ -z "$2" ]] || printf '%s\n' "$2"; } > "$1/.follower.log"
    _report_case "$1" "${bg_al}" | tail -1
  }
  local ntp_line='HAVEN_EGRESS_EXT: IN= OUT=eth0 SRC=10.1.0.4 DST=216.239.35.4 LEN=76 PROTO=UDP SPT=123 DPT=123 LEN=56'
  local s_e="${tmp}/case-e/egress-summary.txt" s_f="${tmp}/case-f/egress-summary.txt"
  local s_g="${tmp}/case-g/egress-summary.txt" s_h="${tmp}/case-h/egress-summary.txt"
  [[ "$(_attr_case "${tmp}/case-e" '')" == "rc=0" ]] \
    || { echo "SELF-TEST FAIL: a capture of listed and other-uid classes did not report rc 0" >&2; fail=1; }
  grep -q '140.82.121.4.*background' "${s_e}" \
    || { echo "SELF-TEST FAIL: the runner UID's TCP 443 was not labelled background" >&2; fail=1; }
  grep -q '168.63.129.16.*other-uid' "${s_e}" \
    || { echo "SELF-TEST FAIL: a system daemon's flow was not labelled other-uid" >&2; fail=1; }
  grep -q '^observed, not failing: no class off ' "${s_e}" \
    || { echo "SELF-TEST FAIL: a capture with nothing unlisted did not say so" >&2; fail=1; }
  [[ "$(_attr_case "${tmp}/case-f" "${ntp_line} UID=1001 GID=1001")" == "rc=0" ]] \
    || { echo "SELF-TEST FAIL: the runner UID on an unlisted class failed the report" >&2; fail=1; }
  grep -q '216.239.35.4.*UNLISTED' "${s_f}" \
    || { echo "SELF-TEST FAIL: the runner UID on an unlisted class was not labelled UNLISTED" >&2; fail=1; }
  grep -q '^observed, not failing: 1 class(es) on no line of bg-al.txt;$' "${s_f}" \
    && grep -q '^this guard cannot attribute a flow to the app — the emulator and the app share a uid:$' "${s_f}" \
    && grep -qE '^  UDP/123 uid 1001 +1 destination\(s\), 1 flow\(s\)$' "${s_f}" \
    || { echo "SELF-TEST FAIL: the closing summary did not list the unlisted class with its caveat" >&2; fail=1; }
  [[ "$(_attr_case "${tmp}/case-g" "${ntp_line} UID=988 GID=988")" == "rc=0" ]] \
    || { echo "SELF-TEST FAIL: another UID's unlisted flow failed the report" >&2; fail=1; }
  grep -q '216.239.35.4.*other-uid' "${s_g}" && grep -q '^observed, not failing: no class off ' "${s_g}" \
    || { echo "SELF-TEST FAIL: another UID's flow was summarised as the emulator's" >&2; fail=1; }
  [[ "$(_attr_case "${tmp}/case-h" "${ntp_line}")" == "rc=0" ]] \
    || { echo "SELF-TEST FAIL: a flow with no socket UID failed the report" >&2; fail=1; }
  grep -qE '^  UDP/123 uid - +1 destination\(s\), 1 flow\(s\)$' "${s_h}" \
    || { echo "SELF-TEST FAIL: a flow with no socket UID was left out of the closing summary" >&2; fail=1; }

  # ---- the rules install_chain writes, through a recording ipt_cmd ----
  # The whole set in order: both LOG rules first, then the accepts, then TCP 80
  # and 443 DROPped, then the jump. A REJECT, a verdict above a LOG rule or a
  # missing port is a different line or order.
  local rec="${tmp}/rec.txt"
  _rec() { printf '%q ' "$@" >> "${rec}"; echo >> "${rec}"; [[ "$1" != -L ]]; }
  _want() { printf '%q ' "$@"; echo; }
  local fam want
  for fam in v4 v6; do
    : > "${rec}"
    ( CT_MATCH=(-m conntrack --ctstate); install_chain _rec "${fam}" ) >/dev/null 2>&1
    want="$(
      _want -L "${CHAIN}" -n
      _want -N "${CHAIN}"
      _want -A "${CHAIN}" -o lo -m conntrack --ctstate NEW -m limit --limit 20/min --limit-burst 40 \
        -j LOG --log-prefix "${LOG_PREFIX_LO}" --log-uid --log-level 4
      _want -A "${CHAIN}" ! -o lo -m conntrack --ctstate NEW \
        -j LOG --log-prefix "${LOG_PREFIX_EXT}" --log-uid --log-level 4
      _want -A "${CHAIN}" -o lo -j ACCEPT
      _want -A "${CHAIN}" -m conntrack --ctstate ESTABLISHED,RELATED -j ACCEPT
      [[ "${fam}" == v6 ]] || _want -A "${CHAIN}" -d 172.16.0.0/12 -j ACCEPT
      _want -A "${CHAIN}" -p tcp --dport 80 -j DROP
      _want -A "${CHAIN}" -p tcp --dport 443 -j DROP
      _want -D OUTPUT -j "${CHAIN}"
      _want -I OUTPUT 1 -j "${CHAIN}")"
    [[ "$(cat "${rec}")" == "${want}" ]] \
      || { echo "SELF-TEST FAIL: install_chain ${fam} did not write the rule set, TCP 80/443 dropped below both LOG rules" >&2; fail=1; }
  done

  # ---- the verdict read-back, on `-S` dumps as iptables prints them ----
  local dump_ok
  dump_ok="$(printf '%s\n' "-N ${CHAIN}" \
    "-A ${CHAIN} -o lo -m conntrack --ctstate NEW -m limit --limit 20/min --limit-burst 40 -j LOG --log-prefix \"${LOG_PREFIX_LO}\" --log-uid" \
    "-A ${CHAIN} ! -o lo -m conntrack --ctstate NEW -j LOG --log-prefix \"${LOG_PREFIX_EXT}\" --log-uid" \
    "-A ${CHAIN} -o lo -j ACCEPT" \
    "-A ${CHAIN} -m conntrack --ctstate RELATED,ESTABLISHED -j ACCEPT" \
    "-A ${CHAIN} -d 172.16.0.0/12 -j ACCEPT" \
    "-A ${CHAIN} -p tcp -m tcp --dport 80 -j DROP" \
    "-A ${CHAIN} -p tcp -m tcp --dport 443 -j DROP")"
  local dump_case=''
  _dump() { [[ "$1 $2" == "-S ${CHAIN}" ]] && printf '%s\n' "${dump_case}"; }
  _verdict_case() { # <want 0|1> <label> <dump>
    local got=0
    dump_case="$3"
    verify_verdict _dump test >/dev/null 2>&1 || got=1
    [[ "${got}" == "$1" ]] || { echo "SELF-TEST FAIL: verdict read-back: $2 (rc ${got})" >&2; fail=1; }
  }
  local d80="-A ${CHAIN} -p tcp -m tcp --dport 80 -j DROP" d443="-A ${CHAIN} -p tcp -m tcp --dport 443 -j DROP"
  _verdict_case 0 "the installed set as iptables prints it was refused" "${dump_ok}"
  _verdict_case 0 "the set without iptables' '-m tcp' was refused" "${dump_ok//-m tcp /}"
  _verdict_case 1 "a REJECT of TCP 443 passed" \
    "${dump_ok/"${d443}"/-A ${CHAIN} -p tcp -m tcp --dport 443 -j REJECT --reject-with tcp-reset}"
  _verdict_case 1 "a missing TCP 443 rule passed" "$(grep -vF -- "${d443}" <<<"${dump_ok}")"
  _verdict_case 1 "a DROP above the LOG rules passed" \
    "$(printf '%s\n' "-N ${CHAIN}" "${d80}"; grep -vF -e "${d80}" -e "-N ${CHAIN}" <<<"${dump_ok}")"
  _verdict_case 1 "an extra REJECT passed" "$(printf '%s\n' "${dump_ok}" "-A ${CHAIN} -p udp -m udp --dport 443 -j REJECT --reject-with icmp-port-unreachable")"
  _verdict_case 1 "an extra DROP passed" "$(printf '%s\n' "${dump_ok}" "-A ${CHAIN} -p udp -m udp --dport 443 -j DROP")"
  _verdict_case 1 "a TCP 443 DROP twice passed" "$(printf '%s\n' "${dump_ok}" "${d443}")"
  _verdict_case 1 "an absent chain passed" ''

  # ---- install's read-back, end to end, against a recording iptables ----
  # A child runs the real `install` with sudo, iptables, ip6tables and dmesg
  # stubbed: the stub keeps each chain's rules and prints them back for `-S`,
  # FAKE_IPT_SED rewrites the dump of family FAKE_IPT_SED_FAM, and
  # FAKE_IPT_REFUSE fails that family's `-N`. A run that passes G1 goes on to
  # G2, which sends its one datagram to 127.0.0.1's discard port and, with no
  # kernel log to read, ends rc 3: only the G1 line is judged there.
  local stub="${tmp}/stub"
  mkdir -p "${stub}"
  cat > "${stub}/sudo" <<'STUB'
#!/usr/bin/env bash
[[ "$1" == -n ]] && shift
exec "$@"
STUB
  printf '%s\n' '#!/usr/bin/env bash' 'exit 0' > "${stub}/dmesg"
  printf '%s\n' '#!/usr/bin/env bash' 'exit 1' > "${stub}/pgrep"
  cat > "${stub}/iptables" <<'STUB'
#!/usr/bin/env bash
fam=v4; [[ "${0##*/}" == ip6tables ]] && fam=v6
d="${FAKE_IPT_DIR}/${fam}"; mkdir -p "${d}"
[[ "$1" == -w ]] && shift 2
op="$1" chain="$2"; shift 2
if [[ "${chain}" == OUTPUT ]]; then
  j="${d}/OUTPUT.jumps"; touch "${j}"
  case "${op}" in
    -I) shift; [[ -e "${d}/chain.${2:-}" ]] || exit 1; printf '%s\n' "$*" >> "${j}" ;;
    -C) grep -qxF -- "$*" "${j}" ;;
    -D) grep -qxF -- "$*" "${j}" || exit 1; grep -vxF -- "$*" "${j}" > "${j}.new"; mv "${j}.new" "${j}" ;;
  esac
  exit
fi
c="${d}/chain.${chain}"
case "${op}" in
  -N) [[ "${FAKE_IPT_REFUSE:-}" != "${fam}" && ! -e "${c}" ]] && : > "${c}" ;;
  -F) [[ -e "${c}" ]] && : > "${c}" ;;
  -X) [[ -e "${c}" ]] && rm -f "${c}" ;;
  -L) [[ -e "${c}" ]] ;;
  -A) [[ -e "${c}" ]] || exit 1
      line="-A ${chain}"; for a in "$@"; do [[ "${a}" == *' '* ]] && a="\"${a}\""; line+=" ${a}"; done
      printf '%s\n' "${line}" >> "${c}" ;;
  -S) [[ -e "${c}" ]] || exit 1
      echo "-N ${chain}"
      if [[ "${FAKE_IPT_SED_FAM:-}" == "${fam}" ]]; then sed -E "${FAKE_IPT_SED}" "${c}"; else cat "${c}"; fi ;;
  *) exit 1 ;;
esac
STUB
  cp "${stub}/iptables" "${stub}/ip6tables"
  chmod +x "${stub}"/*
  local reject443='s/--dport 443 -j DROP$/--dport 443 -j REJECT --reject-with tcp-reset/'
  _install_case() { # <label> <want G1 line 0|1> <want stderr fixed string or ''> [env...]
    local label="$1" want_g1="$2" want_err="$3" out rc=0
    shift 3
    rm -rf "${tmp}/inst"; mkdir -p "${tmp}/inst/ipt"
    out="$(env PATH="${stub}:${PATH}" EGRESS_DIR="${tmp}/inst/egress" FAKE_IPT_DIR="${tmp}/inst/ipt" \
      HAVEN_EGRESS_NO_SNAPSHOT=1 HAVEN_EGRESS_PROBE_TIMEOUT=0 "$@" bash "${SELF_PATH}" install 2>&1)" || rc=$?
    local g1=0
    grep -q '^\[egress-guard\] G1 ok: ' <<<"${out}" && g1=1
    if [[ "${rc}" != 3 || "${g1}" != "${want_g1}" ]] \
       || { [[ -n "${want_err}" ]] && ! grep -qF -- "${want_err}" <<<"${out}"; }; then
      echo "SELF-TEST FAIL: install read-back: ${label} (rc ${rc})" >&2; fail=1
    fi
  }
  _install_case "an IPv4 TCP 443 that reads back as REJECT was installed" 0 \
    'G1 FAIL (IPv4): TCP 80/443 did not read back' FAKE_IPT_SED_FAM=v4 FAKE_IPT_SED="${reject443}"
  _install_case "an IPv6 TCP 443 that reads back as REJECT was installed" 0 \
    'G1 FAIL (IPv6): TCP 80/443 did not read back' FAKE_IPT_SED_FAM=v6 FAKE_IPT_SED="${reject443}"
  _install_case "an IPv6 chain that never installed was read back" 1 '' \
    FAKE_IPT_REFUSE=v6 FAKE_IPT_SED_FAM=v6 FAKE_IPT_SED="${reject443}"
  _install_case "a healthy install did not pass G1" 1 ''

  # ---- teardown: the guard goes first, then the runner's cancel reading ----
  # Each case runs a copy of this script beside its own runner-cancel-cause.sh
  # with the iptables stub holding an installed guard in both families: the
  # real reader (no Listener here, so "not found"), one that fails noisily, one
  # that hangs (the copy's bound cut to 1 s; the case's own 60 s bound only
  # catches a teardown that never returns), and none at all.
  _teardown_case() { # <label> <reader: real|fail|hang|none> <want last line or ''>
    local label="$1" kind="$2" want="$3" d="${tmp}/td" out rc=0 bad=0
    rm -rf "${d}"; mkdir -p "${d}/ipt/v4" "${d}/ipt/v6" "${d}/egress"
    sed 's/^readonly RUNNER_DIAG_SECS=10$/readonly RUNNER_DIAG_SECS=1/' "${SELF_PATH}" > "${d}/setup-network-guard.sh"
    grep -q '^readonly RUNNER_DIAG_SECS=1$' "${d}/setup-network-guard.sh" || bad=1
    for fam in v4 v6; do
      printf '%s\n' "-A ${CHAIN} -p tcp --dport 443 -j DROP" > "${d}/ipt/${fam}/chain.${CHAIN}"
      printf '%s\n' "-j ${CHAIN}" > "${d}/ipt/${fam}/OUTPUT.jumps"
    done
    case "${kind}" in
      real) cp "${SCRIPT_DIR}/runner-cancel-cause.sh" "${d}/" ;;
      none) ;;
      *) cat > "${d}/runner-cancel-cause.sh" <<READER
#!/usr/bin/env bash
if [[ -e "${d}/ipt/v4/chain.${CHAIN}" || -e "${d}/ipt/v6/chain.${CHAIN}" || -s "${d}/ipt/v4/OUTPUT.jumps" || -s "${d}/ipt/v6/OUTPUT.jumps" ]]; then
  echo up > "${d}/reader-saw"; else echo gone > "${d}/reader-saw"; fi
echo "reader noise" >&2
[[ "${kind}" == fail ]] && exit 7
exec sleep 600
READER
    esac
    out="$(env PATH="${stub}:${PATH}" EGRESS_DIR="${d}/egress" FAKE_IPT_DIR="${d}/ipt" \
      timeout 60 bash "${d}/setup-network-guard.sh" teardown 2>/dev/null)" || rc=$?
    [[ "${rc}" == 0 ]] || bad=1
    for fam in v4 v6; do
      [[ ! -e "${d}/ipt/${fam}/chain.${CHAIN}" && ! -s "${d}/ipt/${fam}/OUTPUT.jumps" ]] || bad=1
    done
    [[ -z "${want}" || "${out##*$'\n'}" == "${want}" ]] || bad=1
    [[ "${kind}" == real || "${kind}" == none || "$(cat "${d}/reader-saw" 2>/dev/null)" == gone ]] || bad=1
    (( bad == 0 )) || { echo "SELF-TEST FAIL: teardown: ${label} (rc ${rc})" >&2; fail=1; }
  }
  _teardown_case "the guard was not removed, or the reading not printed last" real 'runner diag: not found'
  _teardown_case "a failing reader failed the teardown or ran before the removal" fail \
    '[egress-guard] Egress guard removed (if it was present).'
  _teardown_case "a hanging reader held the teardown or ran before the removal" hang \
    '[egress-guard] Egress guard removed (if it was present).'
  _teardown_case "a missing reader failed the teardown" none ''

  # (i) A lane that asks to enforce is refused before anything is touched.
  expect_rc 2 "HAVEN_EGRESS_MODE=enforce at install" \
    env HAVEN_EGRESS_MODE=enforce EGRESS_DIR="${tmp}/case-i" bash "${SELF_PATH}" install || fail=1
  [[ ! -e "${tmp}/case-i" ]] \
    || { echo "SELF-TEST FAIL: a refused HAVEN_EGRESS_MODE still wrote install state" >&2; fail=1; }

  # (j) Usage error stays distinct from every verdict.
  expect_rc 2 "unknown subcommand" bash "${SELF_PATH}" not-a-subcommand || fail=1

  if (( fail )); then
    echo "setup-network-guard: SELF-TEST FAILED" >&2
    return 1
  fi
  echo "setup-network-guard: self-test passed (CIDR matcher, allow-list refusals," \
       "kernel-line parser, the probe wait over a ring larger than a pipe, and all" \
       "report verdicts: unobservable/observed, attribution by UID, the closing summary of" \
       "unlisted classes, and the refusal of HAVEN_EGRESS_MODE=enforce; the rule set with" \
       "TCP 80/443 dropped below both LOG rules, its read-back in install for each family" \
       "installed, and a teardown that removes the guard before the runner's cancel reading," \
       "whatever that reader does)."
  return 0
}

# ---------------------------------------------------------------------------
main() {
  local cmd="${1:-install}"
  case "${cmd}" in
    install) do_install ;;
    report) do_report ;;
    teardown) do_teardown ;;
    --self-test) self_test ;;
    -h | --help)
      sed -n '/^# USAGE/,/^# *HAVEN_EGRESS_ALLOWLIST/p' "${SELF_PATH}"
      exit "${RC_OK}"
      ;;
    *)
      err "Usage: $0 [install|report|teardown|--self-test]"
      exit "${RC_USAGE}"
      ;;
  esac
}

main "$@"
